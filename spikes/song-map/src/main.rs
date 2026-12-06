//! Throwaway spike that maps one song's content (video, music, timeline, pictograms, lyrics,
//! scoring data) on the user's own disc dump.
//!
//! Writes its findings into an output folder. They describe copyrighted game data, so the
//! folder is the private `plan/research/` and nothing it writes is ever committed.

mod binarized;
mod objects;
mod partition;
mod search;
mod songs;
mod store;

use std::{
    env,
    fs::File,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use archive_survey::{disc::DataPartition, hexdump::hexdump};

use crate::{
    objects::{survey_bins, write_chunks, write_strings},
    search::{Hit, search_keys},
    songs::survey_songs,
    store::{Catalog, read_entry},
};

const USAGE: &str = "usage: song-map <command> <disc image> <output folder> [arguments]
  wog <song>                    keys of <song>.wog and where each key occurs
  find <key>...                 where each hex key occurs in the main archive
  dump [archive:]<name|key> [offset len]
                                hex dump of an entry's unpacked data into the output folder
  chunks <name|key>...          object chunks of binarized files into the output folder
  bins                          chunk survey and chunk key index of every .bin file
  strings <name|key>...         printable text in the chunks of binarized files
  raw <name|key>...             an entry's unpacked data as is (small text files only)
  songs                         every song's worlds, partition, classifiers and media
  exe <hex bytes>               offsets of a byte pattern in the game's ELF";
const MAIN_ARCHIVE: &str = "MJ.bf";
const ELF_PATH: &str = "LynWiiRetail.elf";
/// The most hits printed per key; the rest are counted.
const MAX_HITS_SHOWN: usize = 12;
/// Shortest printable run kept by `strings`.
const MIN_STRING_LEN: usize = 5;
/// Largest entry `raw` copies out; it is meant for script sources and configs.
const MAX_RAW_LEN: usize = 64 * 1024;

fn main() -> Result<()> {
    let mut args = env::args().skip(1);
    let command = args.next().unwrap_or_default();
    let (Some(disc_path), Some(out_dir)) = (
        args.next().map(PathBuf::from),
        args.next().map(PathBuf::from),
    ) else {
        bail!("{USAGE}");
    };
    let rest: Vec<String> = args.collect();
    let mut disc = DataPartition::open(&disc_path)?;
    match (command.as_str(), rest.as_slice()) {
        ("wog", [song]) => wog(&mut disc, song),
        ("find", keys) if !keys.is_empty() => {
            let keys = keys
                .iter()
                .map(|key| parse_key(key))
                .collect::<Result<Vec<_>>>()?;
            find(&mut disc, &keys)
        }
        ("dump", [name]) => dump(&mut disc, &out_dir, name, None),
        ("dump", [name, offset, len]) => {
            let range = (parse_number(offset)?, parse_number(len)?);
            dump(&mut disc, &out_dir, name, Some(range))
        }
        ("chunks", names) if !names.is_empty() => chunks(&mut disc, &out_dir, names),
        ("bins", []) => bins(&mut disc, &out_dir),
        ("strings", names) if !names.is_empty() => strings(&mut disc, &out_dir, names),
        ("raw", names) if !names.is_empty() => raw(&mut disc, &out_dir, names),
        ("exe", [pattern]) => exe(&mut disc, pattern),
        ("songs", []) => {
            let mut out = create(&out_dir, "m04-songs.tsv")?;
            survey_songs(&mut disc, &mut out)?;
            out.flush()?;
            Ok(())
        }
        _ => bail!("{USAGE}"),
    }
}

/// Prints a song's key list, then where each of its keys occurs.
fn wog(disc: &mut DataPartition, song: &str) -> Result<()> {
    let mut file = disc.open_file(MAIN_ARCHIVE)?;
    let catalog = Catalog::read(&mut file)?;
    let name = format!("{song}.wog");
    let record = catalog.lookup(&name)?;
    let entry = read_entry(&mut file, record)?;
    println!(
        "{name}: key {:08x}, data {} bytes, {} references",
        entry.key,
        entry.data.len(),
        entry.references.len()
    );
    for reference in &entry.references {
        let target = catalog
            .by_key(reference.key)
            .map_or("(not a file)", |record| record.name.as_str());
        println!(
            "  {:08x} {:08x} {:08x}  {target}",
            reference.key, reference.word_1, reference.word_2
        );
    }
    let keys: Vec<u32> = entry
        .references
        .iter()
        .map(|reference| reference.key)
        .collect();
    let hits = search_keys(&mut file, &catalog, &keys)?;
    print_hits(&keys, &hits);
    Ok(())
}

/// Prints where each key occurs in the main archive.
fn find(disc: &mut DataPartition, keys: &[u32]) -> Result<()> {
    let mut file = disc.open_file(MAIN_ARCHIVE)?;
    let catalog = Catalog::read(&mut file)?;
    for &key in keys {
        let target = catalog
            .by_key(key)
            .map_or("(not a file)", |record| record.name.as_str());
        println!("{key:08x}: {target}");
    }
    let hits = search_keys(&mut file, &catalog, keys)?;
    print_hits(keys, &hits);
    Ok(())
}

fn print_hits(keys: &[u32], hits: &[Hit]) {
    for &key in keys {
        let for_key: Vec<_> = hits.iter().filter(|hit| hit.key == key).collect();
        println!("== {key:08x}: {} hits", for_key.len());
        for hit in for_key.iter().take(MAX_HITS_SHOWN) {
            let order = if hit.big_endian { "be" } else { "le" };
            let context: String = hit
                .context
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            println!(
                "  {} {} +{:#x} ({order}) {context}",
                hit.entry, hit.section, hit.offset
            );
        }
    }
}

/// Writes a hex dump of an entry's unpacked data, whole or a range of it. The entry is in the
/// main archive unless the name starts with another archive's name and a colon.
fn dump(
    disc: &mut DataPartition,
    out_dir: &Path,
    name_or_key: &str,
    range: Option<(usize, usize)>,
) -> Result<()> {
    let (archive, name_or_key) = name_or_key
        .split_once(':')
        .unwrap_or((MAIN_ARCHIVE, name_or_key));
    let mut file = disc.open_file(archive)?;
    let catalog = Catalog::read(&mut file)?;
    let record = catalog.lookup(name_or_key)?;
    let entry = read_entry(&mut file, record)?;
    let (start, len) = range.unwrap_or((0, entry.data.len()));
    let end = (start + len).min(entry.data.len());
    let bytes = entry.data.get(start..end).unwrap_or_default();
    let name = format!("m04-dump-{}.txt", entry.name);
    let mut out = create(out_dir, &name)?;
    writeln!(
        out,
        "{} key {:08x} kind {} unpacked {} references {:?}",
        entry.name,
        entry.key,
        entry.header.kind.label(),
        entry.data.len(),
        entry.references
    )?;
    write!(out, "{}", hexdump(bytes, start as u64))?;
    out.flush()?;
    println!("{name}: {} bytes dumped", bytes.len());
    Ok(())
}

/// Writes the chunk listing of each named binarized file.
fn chunks(disc: &mut DataPartition, out_dir: &Path, names: &[String]) -> Result<()> {
    let mut file = disc.open_file(MAIN_ARCHIVE)?;
    let catalog = Catalog::read(&mut file)?;
    for name in names {
        let record = catalog.lookup(name)?;
        let entry = read_entry(&mut file, record)?;
        let mut out = create(out_dir, &format!("m04-chunks-{}.txt", entry.name))?;
        let summary = write_chunks(&entry, &catalog, &mut out)?;
        out.flush()?;
        println!("{}: {summary:?}", entry.name);
    }
    Ok(())
}

/// Surveys every binarized file and indexes every chunk key.
fn bins(disc: &mut DataPartition, out_dir: &Path) -> Result<()> {
    let mut file = disc.open_file(MAIN_ARCHIVE)?;
    let catalog = Catalog::read(&mut file)?;
    let mut files = create(out_dir, "m04-bins.tsv")?;
    let mut index = create(out_dir, "m04-chunk-index.tsv")?;
    let mut summary = create(out_dir, "m04-bins-summary.txt")?;
    survey_bins(&mut file, &catalog, &mut files, &mut index, &mut summary)?;
    files.flush()?;
    index.flush()?;
    summary.flush()?;
    Ok(())
}

/// Writes the printable text found in each named binarized file into one listing.
fn strings(disc: &mut DataPartition, out_dir: &Path, names: &[String]) -> Result<()> {
    let mut file = disc.open_file(MAIN_ARCHIVE)?;
    let catalog = Catalog::read(&mut file)?;
    let mut out = create(out_dir, "m04-strings.tsv")?;
    for name in names {
        let record = catalog.lookup(name)?;
        let entry = read_entry(&mut file, record)?;
        let count = write_strings(&entry, MIN_STRING_LEN, &mut out)?;
        println!("{}: {count} strings", entry.name);
    }
    out.flush()?;
    Ok(())
}

/// Writes each named entry's unpacked data unchanged, to read small text files such as script
/// sources.
fn raw(disc: &mut DataPartition, out_dir: &Path, names: &[String]) -> Result<()> {
    let mut file = disc.open_file(MAIN_ARCHIVE)?;
    let catalog = Catalog::read(&mut file)?;
    for name in names {
        let record = catalog.lookup(name)?;
        let entry = read_entry(&mut file, record)?;
        if entry.data.len() > MAX_RAW_LEN {
            bail!(
                "{} has {} bytes; raw copies are for small files",
                entry.name,
                entry.data.len()
            );
        }
        let mut out = create(out_dir, &format!("m04-raw-{}", entry.name))?;
        out.write_all(&entry.data)?;
        out.flush()?;
        println!("{}: {} bytes", entry.name, entry.data.len());
    }
    Ok(())
}

/// Prints every offset of a byte pattern in the game's ELF, to locate tables the engine
/// keeps in code rather than in data files.
fn exe(disc: &mut DataPartition, pattern: &str) -> Result<()> {
    let needle = (0..pattern.len())
        .step_by(2)
        .map(|index| {
            pattern
                .get(index..index + 2)
                .and_then(|pair| u8::from_str_radix(pair, 16).ok())
                .with_context(|| format!("{pattern} is not hex bytes"))
        })
        .collect::<Result<Vec<_>>>()?;
    let elf = disc.read_file(ELF_PATH)?;
    let offsets: Vec<String> = elf
        .windows(needle.len())
        .enumerate()
        .filter(|(_, window)| *window == needle.as_slice())
        .map(|(offset, _)| format!("{offset:#x}"))
        .collect();
    println!(
        "{ELF_PATH}: {} matches {}",
        offsets.len(),
        offsets.join(" ")
    );
    Ok(())
}

fn create(out_dir: &Path, name: &str) -> Result<BufWriter<File>> {
    let path = out_dir.join(name);
    let file = File::create(&path).with_context(|| format!("creating {}", path.display()))?;
    Ok(BufWriter::new(file))
}

fn parse_key(text: &str) -> Result<u32> {
    u32::from_str_radix(text.trim_start_matches("0x"), 16)
        .with_context(|| format!("{text} is not a hex key"))
}

fn parse_number(text: &str) -> Result<usize> {
    let parsed = match text.strip_prefix("0x") {
        Some(hex) => usize::from_str_radix(hex, 16),
        None => text.parse(),
    };
    parsed.with_context(|| format!("{text} is not a number"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_number_hex_and_decimal_agree() {
        assert_eq!(parse_number("0x40").ok(), Some(64));
        assert_eq!(parse_number("64").ok(), Some(64));
        assert!(parse_number("x").is_err());
    }

    #[test]
    fn test_parse_key_with_or_without_prefix() {
        assert_eq!(parse_key("29104e4f").ok(), Some(0x2910_4e4f));
        assert_eq!(parse_key("0x29104e4f").ok(), Some(0x2910_4e4f));
    }
}
