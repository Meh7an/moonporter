//! Walks every entry of the archives, reads each one whole, unpacks it, and checks it against
//! the layout described in `format`.
//!
//! A hard read failure stops the walk. Anything that only contradicts the layout hypothesis
//! is recorded as a problem on the entry, so one run reports every surprise.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    io::{Read, Seek, SeekFrom},
};

use anyhow::{Context, Result, bail};

use crate::{
    archive::{Handled, Index, read_index},
    classify::{CLASSIFY_LEN, classify},
    disc::DataPartition,
    format::{
        BlockHeader, ENTRY_HEADER_LEN, EntryHeader, EntryKind, FileRecord, NO_HANDLE,
        SHADOW_PREFIX, is_padding_valid, shadow_key,
    },
};

/// The archives on the disc, main archive first.
pub const ARCHIVES: [&str; 3] = ["MJ.bf", "MJ.wii.bik.bf0", "MJ.wii.bik.bf1"];
/// The archive whose shadow stubs point into the others.
const MAIN_ARCHIVE: &str = "MJ.bf";
/// Bytes kept from the start of each entry's data for the report.
pub const HEAD_LEN: usize = 16;
/// Length of one key reference: the key, then two words whose meaning is open.
pub const REFERENCE_LEN: usize = 12;
const CHUNK_LEN: usize = 1024 * 1024;
const MAX_DIR_DEPTH: usize = 64;

/// What the walk found for one entry.
#[derive(Debug)]
pub struct EntryReport {
    pub handle: u32,
    pub name: String,
    pub key: u32,
    pub dir_path: String,
    pub position: u64,
    pub stored_len: u32,
    pub header: EntryHeader,
    pub padding_len: u64,
    pub class: String,
    pub head: Vec<u8>,
    /// Keys listed in the key-reference section.
    pub references: Vec<u32>,
    /// The key a shadow stub points at.
    pub shadow_target: Option<u32>,
    /// References whose key is in none of the archives.
    pub missing_references: usize,
    pub problems: Vec<String>,
}

impl EntryReport {
    /// The file name's extension, or an empty string.
    pub fn extension(&self) -> &str {
        self.name
            .rsplit_once('.')
            .map_or("", |(_, extension)| extension)
    }
}

/// What the walk found for one archive.
#[derive(Debug)]
pub struct ArchiveReport {
    pub name: &'static str,
    pub size: u64,
    /// Files in use according to the header.
    pub file_count: u32,
    /// Bytes taken by the header and every table.
    pub table_bytes: u64,
    /// Entries in position order.
    pub entries: Vec<EntryReport>,
}

impl ArchiveReport {
    /// Sum of the stored lengths of every entry.
    pub fn stored_total(&self) -> u64 {
        self.entries
            .iter()
            .map(|entry| u64::from(entry.stored_len))
            .sum()
    }

    /// Whether the header, tables and entries add up to the archive size.
    pub fn is_accounted(&self) -> bool {
        self.table_bytes + self.stored_total() == self.size
    }
}

/// Walks all archives of the disc and resolves shadow stubs and key references across them.
///
/// # Errors
///
/// Fails when an archive cannot be opened, its index does not parse, or a read fails.
pub fn walk_disc(disc: &mut DataPartition) -> Result<Vec<ArchiveReport>> {
    let mut reports = Vec::new();
    for name in ARCHIVES {
        let mut file = disc.open_file(name)?;
        let size = file.len();
        let report =
            walk_archive(name, &mut file, size).with_context(|| format!("walking {name}"))?;
        reports.push(report);
    }
    resolve_links(&mut reports);
    Ok(reports)
}

/// Reads the index of one archive, then every entry in position order.
///
/// # Errors
///
/// Fails when the index does not parse or a read fails.
pub fn walk_archive(
    name: &'static str,
    file: &mut (impl Read + Seek),
    size: u64,
) -> Result<ArchiveReport> {
    let index = read_index(file)?;
    let dir_paths = dir_paths(&index);
    let mut files: Vec<_> = index.files.iter().collect();
    files.sort_by_key(|entry| entry.record.position);
    let mut entries = Vec::with_capacity(files.len());
    for entry in files {
        let report = walk_entry(file, entry, &dir_paths)
            .with_context(|| format!("entry {} ({})", entry.handle, entry.record.name))?;
        entries.push(report);
    }
    Ok(ArchiveReport {
        name,
        size,
        file_count: index.header.file_count,
        table_bytes: index.regions.iter().map(|region| region.len).sum(),
        entries,
    })
}

fn walk_entry(
    file: &mut (impl Read + Seek),
    entry: &Handled<FileRecord>,
    dir_paths: &HashMap<u32, String>,
) -> Result<EntryReport> {
    let record = &entry.record;
    let stored = u64::from(record.stored_len);
    let Some(room) = stored.checked_sub(ENTRY_HEADER_LEN as u64) else {
        bail!("stored length {stored} is shorter than the entry header");
    };
    file.seek(SeekFrom::Start(record.position))?;
    let header = EntryHeader::parse(&read_vec(file, ENTRY_HEADER_LEN as u64)?)?;
    let dir_path = dir_paths
        .get(&record.parent_dir)
        .cloned()
        .unwrap_or_else(|| format!("<dir {}>", record.parent_dir));
    let mut report = EntryReport {
        handle: entry.handle,
        name: record.name.clone(),
        key: record.key,
        dir_path,
        position: record.position,
        stored_len: record.stored_len,
        header,
        padding_len: 0,
        class: String::new(),
        head: Vec::new(),
        references: Vec::new(),
        shadow_target: None,
        missing_references: 0,
        problems: Vec::new(),
    };

    let payload_len = header.payload_len();
    if payload_len > room {
        report.problems.push(format!(
            "payload of {payload_len} bytes overruns the stored length {stored}"
        ));
        report.class = "overrun".to_owned();
        drain(file, room)?;
        return Ok(report);
    }

    read_data_section(file, &mut report)?;
    let references = read_vec(file, u64::from(header.refs_len))?;
    read_references(&references, &mut report);
    report.padding_len = room - payload_len;
    let padding = read_vec(file, report.padding_len)?;
    if !is_padding_valid(&padding, record.stored_len) {
        report
            .problems
            .push("padding is not zeros ending in the length byte".to_owned());
    }
    if record.word_74 != header.unpacked_len {
        report.problems.push(format!(
            "record says unpacked {} but the entry header says {}",
            record.word_74, header.unpacked_len
        ));
    }
    check_key_naming(&mut report);
    Ok(report)
}

/// Reads the data section, unpacking it when compressed, and classifies it.
fn read_data_section(file: &mut (impl Read + Seek), report: &mut EntryReport) -> Result<()> {
    let header = report.header;
    let packed_len = u64::from(header.packed_len);
    let data = if header.kind == EntryKind::Shadow {
        let block = read_vec(file, packed_len)?;
        read_shadow_path(&block, report);
        report.class = "shadow-stub".to_owned();
        return Ok(());
    } else if header.is_compressed() {
        let packed = read_vec(file, packed_len)?;
        match unpack(&header, &packed) {
            Ok(unpacked) => unpacked,
            Err(reason) => {
                report.problems.push(format!("unpack failed: {reason}"));
                report.class = "unpack-failed".to_owned();
                return Ok(());
            }
        }
    } else {
        read_head(file, packed_len, CLASSIFY_LEN)?
    };
    if let EntryKind::Other(word) = header.kind {
        report.problems.push(format!("unknown entry kind {word}"));
    }
    if !header.is_compressed() && header.packed_len != header.unpacked_len {
        report.problems.push(format!(
            "stored raw but packed {} differs from unpacked {}",
            header.packed_len, header.unpacked_len
        ));
    }
    report.class = if data.is_empty() && header.refs_len > 0 {
        "key-list".to_owned()
    } else {
        classify(&data)
    };
    report.head = data[..data.len().min(HEAD_LEN)].to_vec();
    Ok(())
}

/// Unpacks an LZO1X data section to exactly the length the entry header gives.
///
/// # Errors
///
/// Fails, with the reason as text, when a block header or LZO1X stream is malformed or the
/// output length differs from the entry header's.
pub fn unpack(header: &EntryHeader, packed: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = vec![0_u8; header.unpacked_len as usize];
    let written = if header.kind == EntryKind::Binarized {
        let blocks = BlockHeader::parse(packed).map_err(|error| error.to_string())?;
        if blocks.version != 1 {
            return Err(format!("block header version {}", blocks.version));
        }
        let mut cursor = blocks.byte_len();
        let mut written = 0;
        for len in &blocks.block_lens {
            let end = cursor + *len as usize;
            let block = packed
                .get(cursor..end)
                .ok_or_else(|| format!("block of {len} bytes runs past the payload"))?;
            written += lzo::decompress_into(block, &mut out[written..])
                .map_err(|error| error.to_string())?;
            cursor = end;
        }
        if cursor != packed.len() {
            return Err(format!(
                "blocks cover {cursor} of {} payload bytes",
                packed.len()
            ));
        }
        written
    } else {
        lzo::decompress_into(packed, &mut out).map_err(|error| error.to_string())?
    };
    if written != out.len() {
        return Err(format!("unpacked {written} of {} bytes", out.len()));
    }
    Ok(out)
}

/// Reads the path in a stub's path block and checks it names the stub's own key.
fn read_shadow_path(block: &[u8], report: &mut EntryReport) {
    let end = block
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(block.len());
    let path = String::from_utf8_lossy(&block[..end]).into_owned();
    if block[end..].iter().any(|&byte| byte != 0) {
        report
            .problems
            .push("stub path block has bytes after the path".to_owned());
    }
    report.shadow_target = shadow_key(&path);
    match report.shadow_target {
        None => report
            .problems
            .push(format!("stub path {path:?} has no key")),
        Some(target) if target != report.key => report.problems.push(format!(
            "stub path key {target:08x} differs from the stub key"
        )),
        Some(target) => {
            let expected = format!(
                "{SHADOW_PREFIX}{:02x}/{:02x}/{target:08x}.",
                target >> 24,
                target & 0xff
            );
            if !path.starts_with(&expected) {
                report
                    .problems
                    .push(format!("stub path {path:?} is not under {expected:?}"));
            }
        }
    }
    report.head = path.into_bytes();
}

/// Splits the key-reference section into keys.
fn read_references(bytes: &[u8], report: &mut EntryReport) {
    if !bytes.len().is_multiple_of(REFERENCE_LEN) {
        report.problems.push(format!(
            "key references of {} bytes are not whole {REFERENCE_LEN}-byte items",
            bytes.len()
        ));
    }
    let (items, _) = bytes.as_chunks::<REFERENCE_LEN>();
    report.references = items
        .iter()
        .map(|item| u32::from_le_bytes([item[0], item[1], item[2], item[3]]))
        .collect();
}

/// Checks that a file named after a key in hex carries that key, and that a file in a key
/// directory tree sits under its first and last key byte.
fn check_key_naming(report: &mut EntryReport) {
    let stem = report.name.split('.').next().unwrap_or_default();
    let is_key_name = stem.len() == 8 && stem.chars().all(|char| char.is_ascii_hexdigit());
    if !is_key_name {
        return;
    }
    if u32::from_str_radix(stem, 16).ok() != Some(report.key) {
        report.problems.push(format!(
            "name {} differs from key {:08x}",
            report.name, report.key
        ));
    }
    let depth = report.dir_path.split('/').count();
    if depth > 1 {
        let expected = format!("/{:02x}/{:02x}", report.key >> 24, report.key & 0xff);
        if !report.dir_path.ends_with(&expected) {
            report.problems.push(format!(
                "dir {} is not the key tree {expected}",
                report.dir_path
            ));
        }
    }
}

/// Checks every shadow stub against the shadow archives, and counts key references that no
/// archive holds.
fn resolve_links(reports: &mut [ArchiveReport]) {
    let mut shadow_entries: BTreeMap<u32, Vec<(&'static str, u32)>> = BTreeMap::new();
    let mut all_keys = BTreeSet::new();
    for report in reports.iter() {
        for entry in &report.entries {
            all_keys.insert(entry.key);
            if report.name != MAIN_ARCHIVE {
                shadow_entries
                    .entry(entry.key)
                    .or_default()
                    .push((report.name, entry.header.unpacked_len));
            }
        }
    }

    let mut referenced = BTreeSet::new();
    for report in reports.iter_mut() {
        for entry in &mut report.entries {
            entry.missing_references = entry
                .references
                .iter()
                .filter(|key| !all_keys.contains(key))
                .count();
            let Some(target) = entry.shadow_target else {
                continue;
            };
            referenced.insert(target);
            match shadow_entries.get(&target).map(Vec::as_slice) {
                None | Some([]) => entry.problems.push(format!(
                    "shadow target {target:08x} is in no shadow archive"
                )),
                Some([(_, len)]) if *len != entry.header.unpacked_len => {
                    entry.problems.push(format!(
                        "stub expects {} bytes, the shadow entry holds {len}",
                        entry.header.unpacked_len
                    ));
                }
                Some([_]) => {}
                Some(many) => entry.problems.push(format!(
                    "shadow target {target:08x} is in {} archives",
                    many.len()
                )),
            }
        }
    }

    for report in reports.iter_mut() {
        if report.name == MAIN_ARCHIVE {
            continue;
        }
        for entry in &mut report.entries {
            if !referenced.contains(&entry.key) {
                entry
                    .problems
                    .push("no stub in the main archive points here".to_owned());
            }
        }
    }
}

/// Builds `Root/0b/29`-style paths for every directory.
fn dir_paths(index: &Index) -> HashMap<u32, String> {
    let by_handle: HashMap<u32, (&str, u32)> = index
        .dirs
        .iter()
        .map(|dir| (dir.handle, (dir.record.name.as_str(), dir.record.parent)))
        .collect();
    let mut paths = HashMap::new();
    for &handle in by_handle.keys() {
        let mut parts = Vec::new();
        let mut current = handle;
        while current != NO_HANDLE && parts.len() < MAX_DIR_DEPTH {
            let Some((name, parent)) = by_handle.get(&current) else {
                parts.push(format!("<dir {current}>"));
                break;
            };
            parts.push((*name).to_owned());
            current = *parent;
        }
        parts.reverse();
        paths.insert(handle, parts.join("/"));
    }
    paths
}

fn read_vec(file: &mut impl Read, len: u64) -> Result<Vec<u8>> {
    let mut bytes = vec![0_u8; usize::try_from(len)?];
    file.read_exact(&mut bytes)
        .with_context(|| format!("reading {len} bytes"))?;
    Ok(bytes)
}

/// Reads `len` bytes in chunks and keeps only the first `keep` of them.
fn read_head(file: &mut impl Read, len: u64, keep: usize) -> Result<Vec<u8>> {
    let mut head = Vec::with_capacity(keep);
    let mut chunk = vec![0_u8; CHUNK_LEN.min(usize::try_from(len)?)];
    let mut remaining = len;
    while remaining > 0 {
        let take = chunk.len().min(usize::try_from(remaining)?);
        file.read_exact(&mut chunk[..take])
            .with_context(|| format!("reading {take} bytes, {remaining} left"))?;
        let room = keep - head.len();
        head.extend_from_slice(&chunk[..take.min(room)]);
        remaining -= take as u64;
    }
    Ok(head)
}

fn drain(file: &mut impl Read, len: u64) -> Result<()> {
    read_head(file, len, 0).map(|_| ())
}

#[cfg(test)]
mod tests {
    use std::{env, io::Cursor, path::Path};

    use super::*;
    use crate::format::{
        DIR_RECORD_LEN, FILE_RECORD_LEN, HEADER_LEN, MAGIC, TABLE_HEADER_LEN, VERSION,
        test_bytes::{put, put_position},
    };

    /// An LZO1X stream that unpacks to `abc` repeated to 33 bytes: three literals, one match
    /// of 30 bytes at distance 3, then the end marker.
    const ABC_STREAM: [u8; 10] = [20, b'a', b'b', b'c', 0x3c, 0x08, 0x00, 0x11, 0x00, 0x00];
    const ABC_UNPACKED_LEN: u32 = 33;

    /// A literal-only LZO1X stream: one run of literals, then the end marker.
    fn lzo_literals(data: &[u8]) -> Vec<u8> {
        let mut stream = vec![u8::try_from(17 + data.len()).unwrap_or(u8::MAX)];
        stream.extend_from_slice(data);
        stream.extend_from_slice(&[0x11, 0, 0]);
        stream
    }

    /// One synthetic entry: name, key, kind, data section as stored, unpacked length, room
    /// to reserve after the payload.
    struct SyntheticEntry<'a> {
        name: &'a str,
        key: u32,
        kind: u32,
        stored_data: Vec<u8>,
        unpacked_len: u32,
        padding_len: usize,
    }

    /// Builds a one-directory archive holding `entries`, laid out as the disc archives are.
    fn build_archive(entries: &[SyntheticEntry<'_>]) -> Vec<u8> {
        let file_capacity = entries.len() + 1;
        let file_table = HEADER_LEN;
        let dir_table = file_table + TABLE_HEADER_LEN + file_capacity * FILE_RECORD_LEN;
        let data_start = dir_table + TABLE_HEADER_LEN + DIR_RECORD_LEN;
        let mut bytes = vec![0_u8; data_start];
        put(&mut bytes, 0x00, &MAGIC);
        put(&mut bytes, 0x04, &VERSION.to_le_bytes());
        put(&mut bytes, 0x0c, &1_u32.to_le_bytes());
        put(&mut bytes, 0x10, &1_u32.to_le_bytes());
        put_position(&mut bytes, 0x14, file_table as u64);
        put_position(&mut bytes, 0x1c, dir_table as u64);
        let count = u32::try_from(entries.len()).unwrap_or(u32::MAX);
        put(&mut bytes, 0x24, &(count + 1).to_le_bytes());
        put(&mut bytes, 0x28, &1_u32.to_le_bytes());
        put(&mut bytes, 0x2c, &count.to_le_bytes());
        put(&mut bytes, 0x30, &1_u32.to_le_bytes());
        put(&mut bytes, file_table, &(count + 1).to_le_bytes());
        put(&mut bytes, file_table + 4, &NO_HANDLE.to_le_bytes());
        put(&mut bytes, dir_table, &1_u32.to_le_bytes());
        put(&mut bytes, dir_table + 4, &NO_HANDLE.to_le_bytes());
        let root = dir_table + TABLE_HEADER_LEN;
        put(&mut bytes, root, b"Root\0");
        put(&mut bytes, root + 0x40, &NO_HANDLE.to_le_bytes());

        for (index, entry) in entries.iter().enumerate() {
            let position = bytes.len();
            let packed_len = u32::try_from(entry.stored_data.len()).unwrap_or(u32::MAX);
            let mut entry_bytes = vec![0_u8; ENTRY_HEADER_LEN];
            put(&mut entry_bytes, 0x00, &packed_len.to_le_bytes());
            put(&mut entry_bytes, 0x04, &entry.unpacked_len.to_le_bytes());
            put(&mut entry_bytes, 0x0c, &entry.kind.to_le_bytes());
            entry_bytes.extend_from_slice(&entry.stored_data);
            entry_bytes.extend(std::iter::repeat_n(0, entry.padding_len));
            let stored_len = u32::try_from(entry_bytes.len()).unwrap_or(u32::MAX);
            if let Some(last) = entry_bytes.last_mut().filter(|_| entry.padding_len > 0) {
                *last = stored_len.to_le_bytes()[0];
            }
            bytes.extend_from_slice(&entry_bytes);

            let record = file_table + TABLE_HEADER_LEN + index * FILE_RECORD_LEN;
            put(&mut bytes, record, entry.name.as_bytes());
            put(&mut bytes, record + 0x54, &NO_HANDLE.to_le_bytes());
            put(&mut bytes, record + 0x58, &stored_len.to_le_bytes());
            put(&mut bytes, record + 0x64, &entry.key.to_le_bytes());
            put_position(&mut bytes, record + 0x68, position as u64);
            put(&mut bytes, record + 0x74, &entry.unpacked_len.to_le_bytes());
        }
        bytes
    }

    fn walk_synthetic(entries: &[SyntheticEntry<'_>]) -> ArchiveReport {
        let bytes = build_archive(entries);
        let size = bytes.len() as u64;
        let report = walk_archive("synthetic", &mut Cursor::new(bytes), size);
        let Ok(report) = report else {
            panic!("synthetic archive did not walk: {report:?}");
        };
        report
    }

    #[test]
    fn test_walk_archive_synthetic_entries_unpack_and_account() {
        let mut binarized = Vec::new();
        let block = lzo_literals(b"BIKi binarized");
        binarized.extend_from_slice(&1_u32.to_le_bytes());
        binarized.extend_from_slice(&1_u32.to_le_bytes());
        binarized.extend_from_slice(&u32::try_from(block.len()).unwrap_or(0).to_le_bytes());
        binarized.extend_from_slice(&block);
        let entries = [
            SyntheticEntry {
                name: "Main.fcg",
                key: 0x0780_2a42,
                kind: 0,
                stored_data: ABC_STREAM.to_vec(),
                unpacked_len: ABC_UNPACKED_LEN,
                padding_len: 7,
            },
            SyntheticEntry {
                name: "Song_Training_Video.mo",
                key: 0x41d0_0063,
                kind: 2,
                stored_data: b"MOC5 video".to_vec(),
                unpacked_len: 10,
                padding_len: 96,
            },
            SyntheticEntry {
                name: "28017c5f.bin",
                key: 0x2801_7c5f,
                kind: 4,
                stored_data: binarized,
                unpacked_len: 14,
                padding_len: 64,
            },
        ];
        let report = walk_synthetic(&entries);
        assert!(report.is_accounted());
        assert_eq!(report.entries.len(), 3);
        let classes: Vec<_> = report.entries.iter().map(|entry| &entry.class).collect();
        assert_eq!(classes, ["text", "mobiclip", "bink1"]);
        for entry in &report.entries {
            assert!(
                entry.problems.is_empty(),
                "{}: {:?}",
                entry.name,
                entry.problems
            );
        }
    }

    #[test]
    fn test_walk_archive_corrupt_lzo_is_reported_not_fatal() {
        let mut stream = lzo_literals(b"some text that will not unpack");
        stream.truncate(stream.len() - 3);
        let entries = [SyntheticEntry {
            name: "Broken.fcg",
            key: 1,
            kind: 0,
            stored_data: stream,
            unpacked_len: 64,
            padding_len: 4,
        }];
        let report = walk_synthetic(&entries);
        assert_eq!(report.entries[0].class, "unpack-failed");
        assert_eq!(report.entries[0].problems.len(), 1);
    }

    #[test]
    fn test_walk_archive_key_named_file_with_other_key_is_reported() {
        let entries = [SyntheticEntry {
            name: "28017c5f.bin",
            key: 0x2801_7c60,
            kind: 2,
            stored_data: b"data".to_vec(),
            unpacked_len: 4,
            padding_len: 0,
        }];
        let report = walk_synthetic(&entries);
        assert_eq!(report.entries[0].problems.len(), 1);
    }

    /// Runs only with `MOONPORTER_DISC` set to the user's own disc image.
    #[test]
    fn test_walk_disc_every_entry_reads_and_every_byte_is_accounted() {
        let Some(disc_path) = env::var_os("MOONPORTER_DISC") else {
            eprintln!("skipped: set MOONPORTER_DISC to the disc image to run this test");
            return;
        };
        let mut disc = DataPartition::open(Path::new(&disc_path)).expect("the disc opens");
        let reports = walk_disc(&mut disc).expect("every archive walks");
        assert_eq!(reports.len(), ARCHIVES.len());
        for report in &reports {
            assert!(report.is_accounted(), "{} does not add up", report.name);
            assert_eq!(report.entries.len(), report.file_count as usize);
            let problems: Vec<_> = report
                .entries
                .iter()
                .filter(|entry| !entry.problems.is_empty())
                .map(|entry| format!("{}: {:?}", entry.name, entry.problems))
                .collect();
            assert!(problems.is_empty(), "{}: {problems:#?}", report.name);
        }
    }
}
