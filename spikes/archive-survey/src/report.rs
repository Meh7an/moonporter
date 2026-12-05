//! Writes the walk results: one line per entry, then the type histogram with the accounting.

use std::{collections::BTreeMap, io::Write};

use anyhow::Result;

use crate::{
    format::{ENTRY_HEADER_LEN, EntryKind},
    walk::{ArchiveReport, EntryReport},
};

/// Bytes a binarized entry keeps beyond its unpacked length: entry header plus trailer room.
const BINARIZED_OVERHEAD: u64 = 96;
/// Leading-byte patterns listed per extension for entries with no known magic.
const TOP_HEADS: usize = 12;
const HEAD_PATTERN_LEN: usize = 4;

/// Entries, stored bytes and unpacked bytes of one histogram bucket.
#[derive(Debug, Default)]
struct Bucket {
    entries: u64,
    stored: u64,
    unpacked: u64,
}

impl Bucket {
    fn add(&mut self, entry: &EntryReport) {
        self.entries += 1;
        self.stored += u64::from(entry.stored_len);
        self.unpacked += u64::from(entry.header.unpacked_len);
    }
}

/// Writes one tab-separated line per entry.
///
/// # Errors
///
/// Fails when the output cannot be written.
pub fn write_entries(reports: &[ArchiveReport], out: &mut impl Write) -> Result<()> {
    writeln!(
        out,
        "archive\thandle\tdir\tname\tkey\tposition\tstored\tkind\tpacked\tunpacked\trefs_len\t\
         padding\tclass\treferences\tmissing_refs\thead\tproblems"
    )?;
    for report in reports {
        for entry in &report.entries {
            let head = if entry.header.kind == EntryKind::Shadow {
                String::from_utf8_lossy(&entry.head).into_owned()
            } else {
                hex(&entry.head)
            };
            writeln!(
                out,
                "{}\t{}\t{}\t{}\t{:08x}\t{:#x}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{head}\t{}",
                report.name,
                entry.handle,
                entry.dir_path,
                entry.name,
                entry.key,
                entry.position,
                entry.stored_len,
                entry.header.kind.label(),
                entry.header.packed_len,
                entry.header.unpacked_len,
                entry.header.refs_len,
                entry.padding_len,
                entry.class,
                entry.references.len(),
                entry.missing_references,
                entry.problems.join("; "),
            )?;
        }
    }
    Ok(())
}

/// Writes the accounting per archive, the type histogram, and every problem.
///
/// # Errors
///
/// Fails when the output cannot be written.
pub fn write_histogram(reports: &[ArchiveReport], out: &mut impl Write) -> Result<()> {
    write_accounting(reports, out)?;

    let mut by_type: BTreeMap<(&str, &str, String, &str), Bucket> = BTreeMap::new();
    let mut by_class: BTreeMap<&str, Bucket> = BTreeMap::new();
    for report in reports {
        for entry in &report.entries {
            let kind = entry.header.kind.label();
            by_type
                .entry((report.name, entry.extension(), kind, &entry.class))
                .or_default()
                .add(entry);
            by_class.entry(&entry.class).or_default().add(entry);
        }
    }
    writeln!(
        out,
        "\n# by archive, extension, kind, class: entries, stored bytes, unpacked bytes"
    )?;
    for ((archive, extension, kind, class), bucket) in &by_type {
        writeln!(
            out,
            "{archive}\t.{extension}\t{kind}\t{class}\t{}\t{}\t{}",
            bucket.entries, bucket.stored, bucket.unpacked
        )?;
    }
    writeln!(
        out,
        "\n# by class, all archives: entries, stored bytes, unpacked bytes (a stub's unpacked \
         bytes are its shadow entry's)"
    )?;
    for (class, bucket) in &by_class {
        writeln!(
            out,
            "{class}\t{}\t{}\t{}",
            bucket.entries, bucket.stored, bucket.unpacked
        )?;
    }

    write_compression(reports, out)?;
    write_binary_heads(reports, out)?;
    write_problems(reports, out)?;
    Ok(())
}

fn write_accounting(reports: &[ArchiveReport], out: &mut impl Write) -> Result<()> {
    writeln!(
        out,
        "# accounting: size = tables + entry headers + payloads + padding"
    )?;
    for report in reports {
        let entry_count = report.entries.len() as u64;
        let headers = entry_count * ENTRY_HEADER_LEN as u64;
        let payloads: u64 = report
            .entries
            .iter()
            .map(|entry| entry.header.payload_len())
            .sum();
        let padding: u64 = report.entries.iter().map(|entry| entry.padding_len).sum();
        let total = report.table_bytes + headers + payloads + padding;
        let problems = report
            .entries
            .iter()
            .filter(|entry| !entry.problems.is_empty())
            .count();
        writeln!(
            out,
            "{}\tsize {}\ttables {}\theaders {headers}\tpayloads {payloads}\tpadding {padding}\t\
             sum {total}\tadds up {}\tentries {entry_count} of {}\tentries with problems \
             {problems}",
            report.name,
            report.size,
            report.table_bytes,
            yes_no(total == report.size && report.is_accounted()),
            report.file_count,
        )?;
    }
    Ok(())
}

fn write_compression(reports: &[ArchiveReport], out: &mut impl Write) -> Result<()> {
    writeln!(
        out,
        "\n# compression: LZO1X entries, packed bytes, unpacked bytes; binarized entries \
         stored at unpacked + {BINARIZED_OVERHEAD}; key references"
    )?;
    for report in reports {
        let compressed: Vec<_> = report
            .entries
            .iter()
            .filter(|entry| entry.header.is_compressed())
            .collect();
        let packed: u64 = compressed
            .iter()
            .map(|entry| u64::from(entry.header.packed_len))
            .sum();
        let unpacked: u64 = compressed
            .iter()
            .map(|entry| u64::from(entry.header.unpacked_len))
            .sum();
        let binarized: Vec<_> = report
            .entries
            .iter()
            .filter(|entry| entry.header.kind == EntryKind::Binarized)
            .collect();
        let in_place = binarized
            .iter()
            .filter(|entry| {
                u64::from(entry.stored_len)
                    == u64::from(entry.header.unpacked_len) + BINARIZED_OVERHEAD
            })
            .count();
        let with_references = report
            .entries
            .iter()
            .filter(|entry| !entry.references.is_empty())
            .count();
        let references: usize = report
            .entries
            .iter()
            .map(|entry| entry.references.len())
            .sum();
        let missing: usize = report
            .entries
            .iter()
            .map(|entry| entry.missing_references)
            .sum();
        writeln!(
            out,
            "{}\tlzo1x {}\tpacked {packed}\tunpacked {unpacked}\tbinarized {} (in place {in_place})\t\
             entries with references {with_references}\treferences {references}\tmissing {missing}",
            report.name,
            compressed.len(),
            binarized.len(),
        )?;
    }
    Ok(())
}

fn write_binary_heads(reports: &[ArchiveReport], out: &mut impl Write) -> Result<()> {
    let mut heads: BTreeMap<(&str, String), u64> = BTreeMap::new();
    for report in reports {
        for entry in report
            .entries
            .iter()
            .filter(|entry| entry.class == "binary")
        {
            let pattern = hex(&entry.head[..entry.head.len().min(HEAD_PATTERN_LEN)]);
            *heads.entry((entry.extension(), pattern)).or_default() += 1;
        }
    }
    let mut by_extension: BTreeMap<&str, Vec<(String, u64)>> = BTreeMap::new();
    for ((extension, pattern), count) in heads {
        by_extension
            .entry(extension)
            .or_default()
            .push((pattern, count));
    }
    writeln!(
        out,
        "\n# entries classed binary: most common first {HEAD_PATTERN_LEN} bytes per extension"
    )?;
    for (extension, mut patterns) in by_extension {
        patterns.sort_by(|left, right| right.1.cmp(&left.1).then(left.0.cmp(&right.0)));
        let distinct = patterns.len();
        let shown: Vec<_> = patterns
            .iter()
            .take(TOP_HEADS)
            .map(|(pattern, count)| format!("{pattern} x{count}"))
            .collect();
        writeln!(
            out,
            ".{extension}\t{distinct} distinct\t{}",
            shown.join("  ")
        )?;
    }
    Ok(())
}

fn write_problems(reports: &[ArchiveReport], out: &mut impl Write) -> Result<()> {
    writeln!(out, "\n# problems")?;
    for report in reports {
        for entry in report
            .entries
            .iter()
            .filter(|entry| !entry.problems.is_empty())
        {
            writeln!(
                out,
                "{}\t{}\t{}",
                report.name,
                entry.name,
                entry.problems.join("; ")
            )?;
        }
    }
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn yes_no(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}
