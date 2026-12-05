//! Throwaway spike that maps the file system of the user's own disc dump.
//!
//! Writes its findings into an output folder. They describe copyrighted game data, so the
//! folder is the private `plan/research/` and nothing it writes is ever committed.

mod stats;
mod strings;

use std::{
    collections::BTreeMap,
    env,
    fs::File,
    io::{self, BufWriter, Read, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow, bail};
use nod::{
    common::{PartitionInfo, PartitionKind},
    read::{DiscOptions, DiscReader, PartitionOptions},
};

use crate::{
    stats::{ByteHistogram, ascii_preview, hex, is_text},
    strings::{file_extension, is_build_path, matched_keywords, printable_runs},
};

const USAGE: &str = "usage: disc-survey <disc image> <output folder>";
const PRELOADER_THREADS: usize = 4;
const CHUNK_LEN: usize = 1024 * 1024;
const HEAD_LEN: usize = 64 * 1024;
const MAGIC_LEN: usize = 16;
const TYPE_MAGIC_LEN: usize = 4;
const TEXT_PREVIEW_LEN: usize = 4096;
const MIN_STRING_LEN: usize = 5;
const MAX_EXTENSION_EXAMPLES: usize = 4;
const EXECUTABLE_EXTENSIONS: &[&str] = &["dol", "rel", "elf", "rso", "sel"];

/// The files the survey writes into the output folder.
#[derive(Debug)]
struct Outputs {
    report: BufWriter<File>,
    files: BufWriter<File>,
    texts: BufWriter<File>,
}

/// File counts and byte totals per extension and per leading magic.
#[derive(Debug, Default)]
struct TypeTotals {
    by_extension: BTreeMap<String, (u64, u64)>,
    by_magic: BTreeMap<String, (u64, u64)>,
}

/// An executable image whose strings are scanned after the walk.
#[derive(Debug)]
struct Executable {
    name: String,
    bytes: Vec<u8>,
}

/// What one pass over a file's bytes found.
#[derive(Debug)]
struct FileScan {
    len: u64,
    head: Vec<u8>,
    head_entropy: f64,
    full_entropy: f64,
    contents: Option<Vec<u8>>,
}

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1).map(PathBuf::from);
    let (Some(disc_path), Some(out_dir)) = (args.next(), args.next()) else {
        bail!("{USAGE}");
    };
    let options = DiscOptions {
        preloader_threads: PRELOADER_THREADS,
        ..DiscOptions::default()
    };
    let disc = DiscReader::new(&disc_path, &options)
        .with_context(|| format!("opening {}", disc_path.display()))?;

    let mut outputs = Outputs {
        report: create(&out_dir, "survey-disc.txt")?,
        files: create(&out_dir, "survey-files.tsv")?,
        texts: create(&out_dir, "survey-text-files.txt")?,
    };
    write_disc_summary(&disc, &mut outputs.report)?;
    writeln!(
        outputs.files,
        "partition\tkind\tpath\toffset\tsize\tmagic_hex\tmagic_ascii\thead_entropy\tentropy"
    )?;

    let mut totals = TypeTotals::default();
    let mut executables = Vec::new();
    for info in disc.partitions() {
        survey_partition(&disc, info, &mut outputs, &mut totals, &mut executables)?;
    }
    write_type_totals(&totals, &mut outputs.report)?;
    write_strings(&executables, &out_dir)?;

    for writer in [&mut outputs.report, &mut outputs.files, &mut outputs.texts] {
        writer.flush()?;
    }
    Ok(())
}

fn create(out_dir: &Path, name: &str) -> Result<BufWriter<File>> {
    let path = out_dir.join(name);
    let file = File::create(&path).with_context(|| format!("creating {}", path.display()))?;
    Ok(BufWriter::new(file))
}

fn write_disc_summary(disc: &DiscReader, report: &mut impl Write) -> Result<()> {
    let meta = disc.meta();
    let header = disc.header();
    writeln!(report, "format\t{}", meta.format)?;
    writeln!(report, "compression\t{}", meta.compression)?;
    writeln!(report, "block_size\t{:?}", meta.block_size)?;
    writeln!(report, "stored_decrypted\t{}", meta.decrypted)?;
    writeln!(report, "lossless\t{}", meta.lossless)?;
    writeln!(report, "disc_size\t{}", disc.disc_size())?;
    writeln!(report, "game_id\t{}", header.game_id_str())?;
    writeln!(report, "disc_num\t{}", header.disc_num)?;
    writeln!(report, "disc_version\t{}", header.disc_version)?;
    writeln!(report, "title\t{}", header.game_title_str())?;
    writeln!(report, "is_wii\t{}", header.is_wii())?;
    let encrypted = header.has_partition_encryption();
    writeln!(report, "partition_encryption\t{encrypted}")?;
    let hashed = header.has_partition_hashes();
    writeln!(report, "partition_hashes\t{hashed}")?;
    match disc.region() {
        Some(region) => writeln!(report, "region_block\t{}", hex(region))?,
        None => writeln!(report, "region_block\tnone")?,
    }
    Ok(())
}

fn survey_partition(
    disc: &DiscReader,
    info: &PartitionInfo,
    outputs: &mut Outputs,
    totals: &mut TypeTotals,
    executables: &mut Vec<Executable>,
) -> Result<()> {
    let mut partition = disc
        .open_partition(info.index, &PartitionOptions::default())
        .with_context(|| format!("opening partition {}", info.index))?;
    let meta = partition
        .meta()
        .with_context(|| format!("reading partition {} metadata", info.index))?;
    writeln!(
        outputs.report,
        "partition\t{}\t{}\tdata_size={}\tapploader={}\tdol={}\tfst={}\tticket={}\ttmd={}",
        info.index,
        info.kind,
        info.data_size(),
        meta.raw_apploader.len(),
        meta.raw_dol.len(),
        meta.raw_fst.len(),
        meta.raw_ticket.is_some(),
        meta.raw_tmd.is_some(),
    )?;
    if info.kind == PartitionKind::Data {
        executables.push(Executable {
            name: format!("partition {} main.dol", info.index),
            bytes: meta.raw_dol.to_vec(),
        });
    }

    let fst = meta
        .fst()
        .map_err(|reason| anyhow!("partition {} file system table: {reason}", info.index))?;
    for (_, node, path) in fst.iter().filter(|(_, node, _)| node.is_file()) {
        let extension = file_extension(&path).unwrap_or_default();
        let keep_contents = EXECUTABLE_EXTENSIONS.contains(&extension.as_str());
        let mut reader = partition
            .open_file(node)
            .with_context(|| format!("opening {path}"))?;
        let scan =
            scan_file(&mut reader, keep_contents).with_context(|| format!("reading {path}"))?;
        let size = u64::from(node.length());
        if scan.len != size {
            bail!("{path}: read {} bytes, the FST says {size}", scan.len);
        }
        let magic = &scan.head[..scan.head.len().min(MAGIC_LEN)];
        writeln!(
            outputs.files,
            "{}\t{}\t{path}\t{}\t{size}\t{}\t{}\t{:.3}\t{:.3}",
            info.index,
            info.kind,
            node.offset(true),
            hex(magic),
            ascii_preview(magic),
            scan.head_entropy,
            scan.full_entropy,
        )?;

        add_total(&mut totals.by_extension, extension, size);
        let type_magic = &magic[..magic.len().min(TYPE_MAGIC_LEN)];
        let magic_key = format!("{} {}", hex(type_magic), ascii_preview(type_magic));
        add_total(&mut totals.by_magic, magic_key, size);

        let whole_file_in_head = usize::try_from(size).is_ok_and(|size| size <= HEAD_LEN);
        if whole_file_in_head && is_text(&scan.head) {
            let preview = &scan.head[..scan.head.len().min(TEXT_PREVIEW_LEN)];
            writeln!(outputs.texts, "===== {path} ({size} bytes)")?;
            writeln!(outputs.texts, "{}", String::from_utf8_lossy(preview))?;
        }
        if let Some(bytes) = scan.contents {
            executables.push(Executable {
                name: format!("partition {} {path}", info.index),
                bytes,
            });
        }
    }
    Ok(())
}

/// Reads a whole file once, keeping its first bytes and its entropy, and its full contents
/// only when asked.
fn scan_file(reader: &mut impl Read, keep_contents: bool) -> io::Result<FileScan> {
    let mut chunk = vec![0_u8; CHUNK_LEN];
    let mut head = Vec::with_capacity(HEAD_LEN);
    let mut full = ByteHistogram::new();
    let mut contents = keep_contents.then(Vec::new);
    loop {
        let read = match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        let bytes = &chunk[..read];
        let head_room = HEAD_LEN - head.len();
        head.extend_from_slice(&bytes[..read.min(head_room)]);
        full.update(bytes);
        if let Some(contents) = contents.as_mut() {
            contents.extend_from_slice(bytes);
        }
    }
    let mut head_histogram = ByteHistogram::new();
    head_histogram.update(&head);
    Ok(FileScan {
        len: full.total(),
        head_entropy: head_histogram.entropy(),
        full_entropy: full.entropy(),
        head,
        contents,
    })
}

fn add_total(totals: &mut BTreeMap<String, (u64, u64)>, key: String, size: u64) {
    let (count, bytes) = totals.entry(key).or_default();
    *count += 1;
    *bytes += size;
}

fn write_type_totals(totals: &TypeTotals, report: &mut impl Write) -> Result<()> {
    writeln!(report, "\n# files and bytes per extension")?;
    for (extension, (count, bytes)) in &totals.by_extension {
        writeln!(report, "extension\t{extension}\t{count}\t{bytes}")?;
    }
    writeln!(report, "\n# files and bytes per leading magic")?;
    for (magic, (count, bytes)) in &totals.by_magic {
        writeln!(report, "magic\t{magic}\t{count}\t{bytes}")?;
    }
    Ok(())
}

/// Writes every printable string of each executable, then the ones that hint at the engine,
/// formats, codecs and build machine.
fn write_strings(executables: &[Executable], out_dir: &Path) -> Result<()> {
    let mut all = create(out_dir, "survey-exe-strings.txt")?;
    let mut flagged = create(out_dir, "survey-exe-keywords.txt")?;
    for executable in executables {
        let found = printable_runs(&executable.bytes, MIN_STRING_LEN);
        writeln!(all, "===== {} ({} strings)", executable.name, found.len())?;
        writeln!(flagged, "===== {}", executable.name)?;

        let mut extensions: BTreeMap<String, Vec<&str>> = BTreeMap::new();
        writeln!(flagged, "\n# build paths")?;
        for string in &found {
            writeln!(all, "{:08x}\t{}", string.offset, string.text)?;
            if is_build_path(&string.text) {
                writeln!(flagged, "{:08x}\t{}", string.offset, string.text)?;
            }
            if let Some(extension) = file_extension(&string.text) {
                extensions.entry(extension).or_default().push(&string.text);
            }
        }

        writeln!(flagged, "\n# extensions: count, then examples")?;
        for (extension, examples) in &extensions {
            let count = examples.len();
            let shown = examples[..count.min(MAX_EXTENSION_EXAMPLES)].join(" | ");
            writeln!(flagged, "{extension}\t{count}\t{shown}")?;
        }

        writeln!(flagged, "\n# keywords: category, keyword, string")?;
        for string in &found {
            for (category, keyword) in matched_keywords(&string.text) {
                writeln!(
                    flagged,
                    "{category}\t{keyword}\t{:08x}\t{}",
                    string.offset, string.text
                )?;
            }
        }
    }
    all.flush()?;
    flagged.flush()?;
    Ok(())
}
