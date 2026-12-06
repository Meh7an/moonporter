//! Reads one raw media entry of the disc's shadow archives into memory.

use std::io::{Read, Seek};

use anyhow::{Context, Result, bail};
use archive_survey::{
    archive::{read_at, read_index},
    disc::DataPartition,
    format::{ENTRY_HEADER_LEN, EntryHeader, EntryKind},
};

/// The archives that hold streamed media, tried in order.
const SHADOW_ARCHIVES: [&str; 2] = ["MJ.wii.bik.bf0", "MJ.wii.bik.bf1"];

/// Reads the data section of the media file with this key.
///
/// # Errors
///
/// Fails when no shadow archive holds the key, an archive cannot be read, or the entry is not
/// stored raw.
pub fn read_media(disc: &mut DataPartition, key: u32) -> Result<Vec<u8>> {
    for archive in SHADOW_ARCHIVES {
        let mut file = disc.open_file(archive)?;
        let found = read_keyed(&mut file, key).with_context(|| format!("reading {archive}"))?;
        if let Some(bytes) = found {
            return Ok(bytes);
        }
    }
    bail!("no shadow archive holds key {key:08x}")
}

fn read_keyed(file: &mut (impl Read + Seek), key: u32) -> Result<Option<Vec<u8>>> {
    let index = read_index(file)?;
    let Some(entry) = index.files.iter().find(|entry| entry.record.key == key) else {
        return Ok(None);
    };
    let position = entry.record.position;
    let head = read_at(file, position, ENTRY_HEADER_LEN)?;
    let header = EntryHeader::parse(&head).context("entry header")?;
    if header.kind != EntryKind::Raw {
        bail!("entry {key:08x} is {}, not raw media", header.kind.label());
    }
    let len = usize::try_from(header.packed_len).context("entry length")?;
    let data = read_at(file, position + ENTRY_HEADER_LEN as u64, len)?;
    Ok(Some(data))
}
