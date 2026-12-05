//! Throwaway spike that reverses the BIGfile archives on the user's own disc dump.
//!
//! Writes its findings into an output folder. They describe copyrighted game data, so the
//! folder is the private `plan/research/` and nothing it writes is ever committed.

mod archive;
mod classify;
mod disc;
mod dwarf;
mod format;
mod hexdump;
mod report;
mod walk;

use std::{
    env,
    fs::File,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};

use crate::{
    archive::{Index, read_at, read_index},
    disc::DataPartition,
    hexdump::{hexdump, printable},
    walk::{ARCHIVES, walk_disc},
};

const USAGE: &str =
    "usage: archive-survey <walk|probe|dwarf|index|sample> <disc image> <output folder>";
const PROBE_HEAD_LEN: u64 = 64 * 1024;
const PROBE_TAIL_LEN: u64 = 512;
const ENTRY_HEAD_LEN: usize = 32;
const SAMPLE_WHOLE_LEN: u64 = 8 * 1024;
const SAMPLE_HEAD_LEN: u64 = 1024;
const SAMPLE_TAIL_LEN: u64 = 256;
/// Entries dumped whole (or head and tail) to work out the per-entry layout.
const SAMPLES: [(&str, &str); 13] = [
    ("MJ.bf", "SwapList_PS3.swp"),
    ("MJ.bf", "UserFlags.cfg"),
    ("MJ.bf", "Messages.fcg"),
    ("MJ.bf", "Global Library.grp"),
    ("MJ.bf", "CRV_DefaultFadeIn.crv"),
    ("MJ.bf", "AnotherPartOfMe.wog"),
    ("MJ.bf", "AnotherPartOfMe.bik"),
    ("MJ.bf", "MJ_Music_WannaBe_MainMenu.wav"),
    ("MJ.bf", "28017c5f.bin"),
    ("MJ.bf", "DontStop_Training_Video.mo"),
    ("MJ.wii.bik.bf0", "0b905b29.bik"),
    ("MJ.wii.bik.bf0", "a2212666.wav"),
    ("MJ.wii.bik.bf1", "0c50463c.wav"),
];
const ELF_PATH: &str = "LynWiiRetail.elf";
/// Type name prefixes of the archive (BIGfile) and loader (LOA) modules.
const DWARF_PREFIXES: [&str; 2] = ["BIG_", "LOA_"];

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let command = args.next().unwrap_or_default();
    let (Some(disc_path), Some(out_dir)) = (
        args.next().map(PathBuf::from),
        args.next().map(PathBuf::from),
    ) else {
        bail!("{USAGE}");
    };
    let mut disc = DataPartition::open(&disc_path)?;
    match command.to_str() {
        Some("walk") => walk(&mut disc, &out_dir),
        Some("probe") => probe(&mut disc, &out_dir),
        Some("dwarf") => {
            let elf = disc.read_file(ELF_PATH)?;
            let mut out = create(&out_dir, "m03-dwarf.txt")?;
            dwarf::dump_layouts(&elf, &DWARF_PREFIXES, &mut out)?;
            out.flush()?;
            Ok(())
        }
        Some("index") => dump_indexes(&mut disc, &out_dir),
        Some("sample") => dump_samples(&mut disc, &out_dir),
        _ => bail!("{USAGE}"),
    }
}

fn create(out_dir: &Path, name: &str) -> Result<BufWriter<File>> {
    let path = out_dir.join(name);
    let file = File::create(&path).with_context(|| format!("creating {}", path.display()))?;
    Ok(BufWriter::new(file))
}

/// Walks every entry of every archive and writes the entry list and the type histogram.
fn walk(disc: &mut DataPartition, out_dir: &Path) -> Result<()> {
    let reports = walk_disc(disc)?;
    let mut entries = create(out_dir, "m03-entries.tsv")?;
    report::write_entries(&reports, &mut entries)?;
    entries.flush()?;
    let mut histogram = create(out_dir, "m03-histogram.txt")?;
    report::write_histogram(&reports, &mut histogram)?;
    histogram.flush()?;
    for report in &reports {
        let problems = report
            .entries
            .iter()
            .filter(|entry| !entry.problems.is_empty())
            .count();
        println!(
            "{}: {} entries, adds up {}, entries with problems {problems}",
            report.name,
            report.entries.len(),
            report.is_accounted()
        );
    }
    Ok(())
}

/// Dumps the head and tail of each archive, to read the header and index layout by eye.
fn probe(disc: &mut DataPartition, out_dir: &Path) -> Result<()> {
    let mut out = create(out_dir, "m03-probe.txt")?;
    for name in ARCHIVES {
        let mut file = disc.open_file(name)?;
        let size = file.len();
        let head_len = size.min(PROBE_HEAD_LEN);
        let tail_offset = size.saturating_sub(PROBE_TAIL_LEN);
        let head = read_at(&mut file, 0, usize::try_from(head_len)?)?;
        let tail = read_at(&mut file, tail_offset, usize::try_from(size - tail_offset)?)?;
        writeln!(out, "===== {name} ({size} bytes)")?;
        writeln!(out, "# head")?;
        write!(out, "{}", hexdump(&head, 0))?;
        writeln!(out, "# tail")?;
        write!(out, "{}", hexdump(&tail, tail_offset))?;
    }
    out.flush()?;
    Ok(())
}

/// Dumps every table record of each archive with the first bytes of each entry, then checks
/// that the header, tables and entries cover the archive with no overlap.
fn dump_indexes(disc: &mut DataPartition, out_dir: &Path) -> Result<()> {
    let mut out = create(out_dir, "m03-index.txt")?;
    for name in ARCHIVES {
        let mut file = disc.open_file(name)?;
        let size = file.len();
        let index = read_index(&mut file).with_context(|| format!("{name} index"))?;
        writeln!(out, "===== {name} ({size} bytes)")?;
        writeln!(out, "{:?}", index.header)?;
        for region in &index.regions {
            writeln!(out, "region\t{:#x}\t{:#x}", region.position, region.len)?;
        }
        writeln!(
            out,
            "# dirs: handle, name, parent, first_subdir, next, first_file, flags, volatile, rev"
        )?;
        for dir in &index.dirs {
            let record = &dir.record;
            writeln!(
                out,
                "dir\t{}\t{}\t{}\t{}\t{}\t{}\t{:#x}\t{:#x}\t{}",
                dir.handle,
                record.name,
                handle(record.parent),
                handle(record.first_subdir),
                handle(record.next),
                handle(record.first_file),
                record.flags,
                record.volatile_flags,
                record.revision,
            )?;
        }
        writeln!(
            out,
            "# files by position: handle, name, key, dir, sibling, position, stored, w74, flags, \
             flags2, w78, w7c, w80, w84, user, comment, head"
        )?;
        let mut files: Vec<_> = index.files.iter().collect();
        files.sort_by_key(|file| file.record.position);
        for entry in files {
            let record = &entry.record;
            let head_len = ENTRY_HEAD_LEN.min(record.stored_len as usize);
            let head = read_at(&mut file, record.position, head_len)?;
            let hex: String = head.iter().map(|byte| format!("{byte:02x}")).collect();
            let ascii: String = head.iter().map(|&byte| printable(byte)).collect();
            writeln!(
                out,
                "file\t{}\t{}\t{:08x}\t{}\t{}\t{:#x}\t{}\t{}\t{:#x}\t{:#x}\t{:#x}\t{:#x}\t{:#x}\
                 \t{}\t{}\t{}\t{hex}\t{ascii}",
                entry.handle,
                record.name,
                record.key,
                handle(record.parent_dir),
                handle(record.sibling),
                record.position,
                record.stored_len,
                record.word_74,
                record.flags,
                record.flags_2,
                record.word_78,
                record.word_7c,
                record.word_80,
                record.word_84,
                record.user,
                record.comment,
            )?;
        }
        write_coverage(&index, size, &mut out)?;
    }
    out.flush()?;
    Ok(())
}

/// Hex-dumps the sample entries: whole when small, else their head and tail.
fn dump_samples(disc: &mut DataPartition, out_dir: &Path) -> Result<()> {
    let mut out = create(out_dir, "m03-samples.txt")?;
    for (archive_name, entry_name) in SAMPLES {
        let mut file = disc.open_file(archive_name)?;
        let index = read_index(&mut file).with_context(|| format!("{archive_name} index"))?;
        let Some(entry) = index
            .files
            .iter()
            .find(|file| file.record.name == entry_name)
        else {
            writeln!(out, "===== {archive_name} / {entry_name}: not found")?;
            continue;
        };
        let record = &entry.record;
        let position = record.position;
        let len = u64::from(record.stored_len);
        writeln!(
            out,
            "===== {archive_name} / {entry_name} at {position:#x}, {len} bytes, w74 {}",
            record.word_74
        )?;
        if len <= SAMPLE_WHOLE_LEN {
            let bytes = read_at(&mut file, position, usize::try_from(len)?)?;
            write!(out, "{}", hexdump(&bytes, 0))?;
        } else {
            let head = read_at(&mut file, position, usize::try_from(SAMPLE_HEAD_LEN)?)?;
            let tail_offset = len - SAMPLE_TAIL_LEN;
            let tail = read_at(
                &mut file,
                position + tail_offset,
                usize::try_from(SAMPLE_TAIL_LEN)?,
            )?;
            write!(out, "{}", hexdump(&head, 0))?;
            writeln!(out, "...")?;
            write!(out, "{}", hexdump(&tail, tail_offset))?;
        }
    }
    out.flush()?;
    Ok(())
}

/// Writes every gap and overlap between the header, the tables and the entries, then the
/// totals that must add up to the archive size.
fn write_coverage(index: &Index, size: u64, out: &mut impl Write) -> Result<()> {
    let mut spans: Vec<(u64, u64, String)> = index
        .regions
        .iter()
        .map(|region| (region.position, region.len, "table".to_owned()))
        .collect();
    spans.extend(index.files.iter().map(|file| {
        let record = &file.record;
        (
            record.position,
            u64::from(record.stored_len),
            record.name.clone(),
        )
    }));
    spans.sort_by_key(|span| span.0);
    let mut cursor = 0_u64;
    let mut gap_total = 0_u64;
    for (position, len, label) in &spans {
        if *position > cursor {
            writeln!(
                out,
                "gap\t{cursor:#x}\t{:#x}\tbefore {label}",
                position - cursor
            )?;
            gap_total += position - cursor;
        } else if *position < cursor {
            writeln!(
                out,
                "overlap\t{position:#x}\t{:#x}\t{label}",
                cursor - position
            )?;
        }
        cursor = cursor.max(position + len);
    }
    if cursor < size {
        writeln!(out, "gap\t{cursor:#x}\t{:#x}\tat the end", size - cursor)?;
        gap_total += size - cursor;
    }
    let table_total: u64 = index.regions.iter().map(|region| region.len).sum();
    let entry_total: u64 = index
        .files
        .iter()
        .map(|file| u64::from(file.record.stored_len))
        .sum();
    writeln!(
        out,
        "coverage\tsize {size}\ttables {table_total}\tentries {entry_total}\tgaps {gap_total}\t\
         end {cursor}\tfiles {}\tdirs {}",
        index.files.len(),
        index.dirs.len(),
    )?;
    Ok(())
}

fn handle(value: u32) -> String {
    if value == format::NO_HANDLE {
        "-".to_owned()
    } else {
        value.to_string()
    }
}
