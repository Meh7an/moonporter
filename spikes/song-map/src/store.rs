//! Reads whole entries of one archive: the data section unpacked, and the key references.

use std::{
    collections::HashMap,
    io::{Read, Seek},
};

use anyhow::{Context, Result, anyhow, bail};
use archive_survey::{
    archive::{Index, read_at, read_index},
    format::{ENTRY_HEADER_LEN, EntryHeader, FileRecord},
    walk::{REFERENCE_LEN, unpack},
};

/// One key reference of an entry: the key and the two words stored with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reference {
    pub key: u32,
    pub word_1: u32,
    pub word_2: u32,
}

/// One entry read whole.
#[derive(Debug)]
pub struct Entry {
    pub name: String,
    pub key: u32,
    pub header: EntryHeader,
    /// The data section, unpacked; for a shadow stub, the path block.
    pub data: Vec<u8>,
    pub references: Vec<Reference>,
}

/// An archive's index with lookups by name and by key.
#[derive(Debug)]
pub struct Catalog {
    pub index: Index,
    by_name: HashMap<String, usize>,
    by_key: HashMap<u32, usize>,
}

impl Catalog {
    /// Reads the archive's index and builds the lookups.
    ///
    /// # Errors
    ///
    /// Fails when the index cannot be read.
    pub fn read(file: &mut (impl Read + Seek)) -> Result<Self> {
        let index = read_index(file)?;
        let mut by_name = HashMap::new();
        let mut by_key = HashMap::new();
        for (position, file) in index.files.iter().enumerate() {
            by_name.insert(file.record.name.clone(), position);
            by_key.insert(file.record.key, position);
        }
        Ok(Self {
            index,
            by_name,
            by_key,
        })
    }

    /// The record of the file with this name.
    pub fn by_name(&self, name: &str) -> Option<&FileRecord> {
        self.by_name
            .get(name)
            .map(|&position| &self.index.files[position].record)
    }

    /// The record of the file with this key.
    pub fn by_key(&self, key: u32) -> Option<&FileRecord> {
        self.by_key
            .get(&key)
            .map(|&position| &self.index.files[position].record)
    }

    /// Every file record, in table order.
    pub fn records(&self) -> impl Iterator<Item = &FileRecord> {
        self.index.files.iter().map(|file| &file.record)
    }

    /// Finds a record by name, or by key when `name_or_key` is eight hex digits.
    ///
    /// # Errors
    ///
    /// Fails when no file matches.
    pub fn lookup(&self, name_or_key: &str) -> Result<&FileRecord> {
        let by_key = u32::from_str_radix(name_or_key, 16)
            .ok()
            .filter(|_| name_or_key.len() == 8)
            .and_then(|key| self.by_key(key));
        by_key
            .or_else(|| self.by_name(name_or_key))
            .ok_or_else(|| anyhow!("no file named or keyed {name_or_key}"))
    }
}

/// Reads one entry whole and unpacks its data section.
///
/// # Errors
///
/// Fails when a read fails, the entry header does not parse, or unpacking fails.
pub fn read_entry(file: &mut (impl Read + Seek), record: &FileRecord) -> Result<Entry> {
    let head = read_at(file, record.position, ENTRY_HEADER_LEN)?;
    let header = EntryHeader::parse(&head).context("entry header")?;
    let payload = read_at(
        file,
        record.position + ENTRY_HEADER_LEN as u64,
        usize::try_from(header.payload_len())?,
    )?;
    let (stored, references) = payload.split_at(header.packed_len as usize);
    let data = if header.is_compressed() {
        unpack(&header, stored).map_err(|reason| anyhow!("unpacking {}: {reason}", record.name))?
    } else {
        stored.to_vec()
    };
    Ok(Entry {
        name: record.name.clone(),
        key: record.key,
        header,
        data,
        references: parse_references(references)?,
    })
}

/// Splits a key-reference section into its 12-byte items.
///
/// # Errors
///
/// Fails when the section is not a whole number of items.
pub fn parse_references(bytes: &[u8]) -> Result<Vec<Reference>> {
    if !bytes.len().is_multiple_of(REFERENCE_LEN) {
        bail!(
            "{} bytes of key references are not whole {REFERENCE_LEN}-byte items",
            bytes.len()
        );
    }
    let (items, _) = bytes.as_chunks::<REFERENCE_LEN>();
    Ok(items
        .iter()
        .map(|item| Reference {
            key: le_word(item, 0),
            word_1: le_word(item, 4),
            word_2: le_word(item, 8),
        })
        .collect())
}

fn le_word(bytes: &[u8; REFERENCE_LEN], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_references_two_items_split_into_words() {
        let mut bytes = Vec::new();
        for word in [0x2910_4e4f_u32, 1, 2, 0x0b90_37af, 3, 4] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        let references = parse_references(&bytes).expect("whole items parse");
        assert_eq!(
            references,
            [
                Reference {
                    key: 0x2910_4e4f,
                    word_1: 1,
                    word_2: 2
                },
                Reference {
                    key: 0x0b90_37af,
                    word_1: 3,
                    word_2: 4
                },
            ]
        );
    }

    #[test]
    fn test_parse_references_partial_item_is_rejected() {
        assert!(parse_references(&[0; 13]).is_err());
    }
}
