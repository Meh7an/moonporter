//! Finds where 32-bit keys occur inside the entries of an archive.
//!
//! The engine runs big-endian while the archive tables are little-endian, so a key may be
//! stored either way inside an entry's data; both orders are searched.

use std::{
    collections::HashMap,
    io::{Read, Seek},
};

use anyhow::{Context, Result};

use crate::store::{Catalog, read_entry};

/// Bytes of context kept on each side of a hit.
const HIT_CONTEXT: usize = 16;
/// Entries with this extension are raw video and never hold keys.
const SKIPPED_EXTENSION: &str = ".mo";

/// One place a key occurs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub key: u32,
    pub entry: String,
    /// `data` for the unpacked data section, `refs` for the key-reference section.
    pub section: &'static str,
    pub offset: usize,
    pub big_endian: bool,
    /// The bytes around the hit, from `HIT_CONTEXT` before to `HIT_CONTEXT` after its end.
    pub context: Vec<u8>,
}

/// Searches every entry's data and key references for the keys.
///
/// # Errors
///
/// Fails when an entry cannot be read or unpacked.
pub fn search_keys(
    file: &mut (impl Read + Seek),
    catalog: &Catalog,
    keys: &[u32],
) -> Result<Vec<Hit>> {
    let mut hits = Vec::new();
    for record in catalog.records() {
        if record.name.ends_with(SKIPPED_EXTENSION) {
            continue;
        }
        let entry = read_entry(file, record).with_context(|| format!("reading {}", record.name))?;
        hits.extend(
            find_in(&entry.data, keys)
                .into_iter()
                .map(|found| found.into_hit(&entry.name, "data", &entry.data)),
        );
        for (position, reference) in entry.references.iter().enumerate() {
            if keys.contains(&reference.key) {
                hits.push(Hit {
                    key: reference.key,
                    entry: entry.name.clone(),
                    section: "refs",
                    offset: position,
                    big_endian: false,
                    context: Vec::new(),
                });
            }
        }
    }
    Ok(hits)
}

/// A key found at an offset of a byte slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Found {
    key: u32,
    offset: usize,
    big_endian: bool,
}

impl Found {
    fn into_hit(self, entry: &str, section: &'static str, bytes: &[u8]) -> Hit {
        let start = self.offset.saturating_sub(HIT_CONTEXT);
        let end = (self.offset + 4 + HIT_CONTEXT).min(bytes.len());
        Hit {
            key: self.key,
            entry: entry.to_owned(),
            section,
            offset: self.offset,
            big_endian: self.big_endian,
            context: bytes[start..end].to_vec(),
        }
    }
}

/// Finds every offset where one of the keys is stored, little- or big-endian.
fn find_in(bytes: &[u8], keys: &[u32]) -> Vec<Found> {
    let mut patterns = HashMap::new();
    for &key in keys {
        patterns.insert(key.to_le_bytes(), (key, false));
        patterns.entry(key.to_be_bytes()).or_insert((key, true));
    }
    bytes
        .windows(4)
        .enumerate()
        .filter_map(|(offset, window)| {
            let window: [u8; 4] = window.try_into().ok()?;
            patterns.get(&window).map(|&(key, big_endian)| Found {
                key,
                offset,
                big_endian,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_find_in_both_byte_orders_are_found() {
        let key = 0x2910_4e4f_u32;
        let mut bytes = vec![0_u8; 3];
        bytes.extend_from_slice(&key.to_le_bytes());
        bytes.extend_from_slice(&[0; 5]);
        bytes.extend_from_slice(&key.to_be_bytes());
        let found = find_in(&bytes, &[key]);
        assert_eq!(
            found,
            [
                Found {
                    key,
                    offset: 3,
                    big_endian: false
                },
                Found {
                    key,
                    offset: 12,
                    big_endian: true
                },
            ]
        );
    }

    #[test]
    fn test_found_into_hit_context_is_clamped_to_the_slice() {
        let bytes = [1_u8, 2, 3, 4, 5, 6];
        let hit = Found {
            key: 0x0403_0201,
            offset: 0,
            big_endian: false,
        }
        .into_hit("x.bin", "data", &bytes);
        assert_eq!(hit.context, bytes);
    }
}
