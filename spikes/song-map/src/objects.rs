//! Reports on the object chunks of binarized `.bin` files: one file in detail, or every file
//! with an index of all chunk keys.

use std::{
    cmp::Reverse,
    collections::BTreeMap,
    io::{Read, Seek, Write},
};

use anyhow::{Context, Result};

use crate::{
    binarized::{Segment, le_word, scan},
    store::{Catalog, Entry, read_entry},
};

/// Data bytes shown per chunk in a detailed listing.
const CHUNK_HEAD_LEN: usize = 32;
/// Gap bytes shown per gap in a detailed listing.
const GAP_HEAD_LEN: usize = 48;
const BIN_EXTENSION: &str = ".bin";

/// Counts over one scanned file.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ScanSummary {
    pub chunks: usize,
    pub gaps: usize,
    pub gap_bytes: usize,
}

impl ScanSummary {
    fn of(segments: &[Segment]) -> Self {
        let mut summary = Self::default();
        for segment in segments {
            match segment {
                Segment::Chunk { .. } => summary.chunks += 1,
                Segment::Gap { len, .. } => {
                    summary.gaps += 1;
                    summary.gap_bytes += len;
                }
            }
        }
        summary
    }
}

/// Writes every segment of one binarized entry: chunk keys with the archive file they name,
/// and the head of each chunk's data or gap.
///
/// # Errors
///
/// Fails when the output cannot be written.
pub fn write_chunks(entry: &Entry, catalog: &Catalog, out: &mut impl Write) -> Result<ScanSummary> {
    let segments = scan(&entry.data);
    writeln!(
        out,
        "# {} ({} bytes): offset, key, length, archive file, data head",
        entry.name,
        entry.data.len()
    )?;
    for segment in &segments {
        match *segment {
            Segment::Chunk {
                offset,
                key,
                data_offset,
                len,
            } => {
                let file = catalog
                    .by_key(key)
                    .map_or("-", |record| record.name.as_str());
                let head = &entry.data[data_offset..data_offset + len.min(CHUNK_HEAD_LEN)];
                writeln!(
                    out,
                    "chunk\t{offset:#x}\t{key:08x}\t{len}\t{file}\t{}",
                    hex(head)
                )?;
            }
            Segment::Gap { offset, len } => {
                let head = &entry.data[offset..offset + len.min(GAP_HEAD_LEN)];
                writeln!(out, "gap\t{offset:#x}\t-\t{len}\t-\t{}", hex(head))?;
            }
        }
    }
    Ok(ScanSummary::of(&segments))
}

/// Scans every `.bin` entry. Writes one line per file to `files`, one line per chunk to
/// `index` (key, file, offset, length, first two data words), and a summary per key prefix to
/// `summary`.
///
/// # Errors
///
/// Fails when an entry cannot be read or an output cannot be written.
pub fn survey_bins(
    file: &mut (impl Read + Seek),
    catalog: &Catalog,
    files: &mut impl Write,
    index: &mut impl Write,
    summary: &mut impl Write,
) -> Result<()> {
    let mut by_prefix: BTreeMap<String, (usize, ScanSummary)> = BTreeMap::new();
    let mut first_words: BTreeMap<u32, usize> = BTreeMap::new();
    writeln!(
        files,
        "# name, unpacked, chunks, gaps, gap bytes, first gap head"
    )?;
    writeln!(
        index,
        "# chunk key, bin, offset, length, word 0, word 1, archive file"
    )?;
    for record in catalog.records() {
        if !record.name.ends_with(BIN_EXTENSION) {
            continue;
        }
        let entry = read_entry(file, record).with_context(|| format!("reading {}", record.name))?;
        let segments = scan(&entry.data);
        let counts = ScanSummary::of(&segments);
        let first_gap = segments.iter().find_map(|segment| match *segment {
            Segment::Gap { offset, len } => {
                Some(hex(&entry.data[offset..offset + len.min(GAP_HEAD_LEN)]))
            }
            Segment::Chunk { .. } => None,
        });
        writeln!(
            files,
            "{}\t{}\t{}\t{}\t{}\t{}",
            entry.name,
            entry.data.len(),
            counts.chunks,
            counts.gaps,
            counts.gap_bytes,
            first_gap.unwrap_or_default()
        )?;
        for segment in &segments {
            let Segment::Chunk {
                offset,
                key,
                data_offset,
                len,
            } = *segment
            else {
                continue;
            };
            let data = &entry.data[data_offset..data_offset + len];
            let word = |at: usize| data.get(at..at + 4).map(|bytes| le_word(bytes, 0));
            if let Some(first) = word(0) {
                *first_words.entry(first).or_default() += 1;
            }
            let file_name = catalog
                .by_key(key)
                .map_or("-", |record| record.name.as_str());
            writeln!(
                index,
                "{key:08x}\t{}\t{offset:#x}\t{len}\t{}\t{}\t{file_name}",
                entry.name,
                word(0).map_or("-".to_owned(), |value| format!("{value:08x}")),
                word(4).map_or("-".to_owned(), |value| format!("{value:08x}")),
            )?;
        }
        let prefix = entry.name.get(..3).unwrap_or_default().to_owned();
        let totals = by_prefix.entry(prefix).or_default();
        totals.0 += 1;
        totals.1.chunks += counts.chunks;
        totals.1.gaps += counts.gaps;
        totals.1.gap_bytes += counts.gap_bytes;
    }
    writeln!(summary, "# key prefix, files, chunks, gaps, gap bytes")?;
    for (prefix, (count, totals)) in &by_prefix {
        writeln!(
            summary,
            "{prefix}\t{count}\t{}\t{}\t{}",
            totals.chunks, totals.gaps, totals.gap_bytes
        )?;
    }
    writeln!(summary, "# first data word of chunks, count (top 60)")?;
    let mut words: Vec<_> = first_words.into_iter().collect();
    words.sort_by_key(|(_, count)| Reverse(*count));
    for (word, count) in words.iter().take(60) {
        writeln!(summary, "{word:08x}\t{count}")?;
    }
    Ok(())
}

/// Writes every printable ASCII run of at least `min_len` bytes found in the entry's chunks,
/// with the chunk key and the run's offset inside the chunk data.
///
/// # Errors
///
/// Fails when the output cannot be written.
pub fn write_strings(entry: &Entry, min_len: usize, out: &mut impl Write) -> Result<usize> {
    let mut count = 0;
    for segment in scan(&entry.data) {
        let (key, start, end) = match segment {
            Segment::Chunk {
                key,
                data_offset,
                len,
                ..
            } => (Some(key), data_offset, data_offset + len),
            Segment::Gap { offset, len } => (None, offset, offset + len),
        };
        let key = key.map_or("gap".to_owned(), |key| format!("{key:08x}"));
        for (offset, text) in printable_runs(&entry.data[start..end], min_len) {
            writeln!(out, "{}\t{key}\t{offset:#x}\t{text}", entry.name)?;
            count += 1;
        }
    }
    Ok(count)
}

/// Printable ASCII runs (space to tilde, plus tab) of at least `min_len` bytes, with offsets.
fn printable_runs(bytes: &[u8], min_len: usize) -> Vec<(usize, String)> {
    let mut runs = Vec::new();
    let mut start = None;
    for (index, &byte) in bytes.iter().chain(std::iter::once(&0)).enumerate() {
        let is_text = byte == b'\t' || (b' '..=b'~').contains(&byte);
        match (is_text, start) {
            (true, None) => start = Some(index),
            (false, Some(begin)) => {
                if index - begin >= min_len {
                    let text = String::from_utf8_lossy(&bytes[begin..index]).into_owned();
                    runs.push((begin, text));
                }
                start = None;
            }
            _ => {}
        }
    }
    runs
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_printable_runs_keeps_long_runs_with_offsets() {
        let bytes = b"\x01ab\x00Partition\x00xyz";
        assert_eq!(printable_runs(bytes, 4), [(4, "Partition".to_owned())]);
        assert_eq!(printable_runs(b"xyz", 3), [(0, "xyz".to_owned())]);
    }

    #[test]
    fn test_scan_summary_counts_chunks_and_gap_bytes() {
        let segments = [
            Segment::Gap { offset: 0, len: 2 },
            Segment::Chunk {
                offset: 2,
                key: 1,
                data_offset: 14,
                len: 0,
            },
            Segment::Gap { offset: 14, len: 5 },
        ];
        assert_eq!(
            ScanSummary::of(&segments),
            ScanSummary {
                chunks: 1,
                gaps: 2,
                gap_bytes: 7
            }
        );
    }
}
