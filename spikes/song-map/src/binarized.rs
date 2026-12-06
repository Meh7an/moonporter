//! Splits the unpacked data of a binarized `.bin` file into object chunks.
//!
//! Layout, in our own words: a world's objects are written back to back, each as a chunk of
//! the marker 0xDEAFBEEF, the object's key, the length of its data, then the data. Words are
//! little-endian and chunks have no alignment. Some files put other bytes between or before the
//! chunks; the scan keeps those as gaps so they can be studied.

/// The word that starts every object chunk.
pub const CHUNK_MARKER: u32 = 0xdeaf_beef;
/// Marker, key and length.
pub const CHUNK_HEADER_LEN: usize = 12;

/// A run of a binarized file: one object chunk, or bytes that are not part of a chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Segment {
    /// An object chunk; `data_offset` and `len` locate its data.
    Chunk {
        offset: usize,
        key: u32,
        data_offset: usize,
        len: usize,
    },
    /// Bytes before, between or after chunks.
    Gap { offset: usize, len: usize },
}

impl Segment {
    /// The byte range the segment covers, header included.
    pub fn span(&self) -> (usize, usize) {
        match *self {
            Self::Chunk {
                offset,
                data_offset,
                len,
                ..
            } => (offset, data_offset + len),
            Self::Gap { offset, len } => (offset, offset + len),
        }
    }
}

/// Splits `bytes` into chunks and the gaps between them, covering every byte once.
///
/// A chunk is taken wherever the marker sits and its declared data fits in what is left, and
/// the scan then continues after the chunk's data, so a marker inside a chunk's data is never
/// mistaken for a chunk.
pub fn scan(bytes: &[u8]) -> Vec<Segment> {
    let mut segments = Vec::new();
    let mut position = 0;
    let mut gap_start = None;
    while position < bytes.len() {
        match chunk_at(bytes, position) {
            Some(chunk) => {
                if let Some(start) = gap_start.take() {
                    segments.push(Segment::Gap {
                        offset: start,
                        len: position - start,
                    });
                }
                position = chunk.span().1;
                segments.push(chunk);
            }
            None => {
                gap_start.get_or_insert(position);
                position += 1;
            }
        }
    }
    if let Some(start) = gap_start {
        segments.push(Segment::Gap {
            offset: start,
            len: bytes.len() - start,
        });
    }
    segments
}

/// The chunk starting at `offset`, if a marker sits there and the declared data fits.
pub fn chunk_at(bytes: &[u8], offset: usize) -> Option<Segment> {
    let header = bytes.get(offset..offset + CHUNK_HEADER_LEN)?;
    if le_word(header, 0) != CHUNK_MARKER {
        return None;
    }
    let len = le_word(header, 8) as usize;
    let data_offset = offset + CHUNK_HEADER_LEN;
    (data_offset + len <= bytes.len()).then_some(Segment::Chunk {
        offset,
        key: le_word(header, 4),
        data_offset,
        len,
    })
}

/// The little-endian word at `offset`; the caller has checked the slice is long enough.
pub fn le_word(bytes: &[u8], offset: usize) -> u32 {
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

    fn chunk(key: u32, data: &[u8]) -> Vec<u8> {
        let mut bytes = CHUNK_MARKER.to_le_bytes().to_vec();
        bytes.extend_from_slice(&key.to_le_bytes());
        bytes.extend_from_slice(&u32::try_from(data.len()).unwrap_or(0).to_le_bytes());
        bytes.extend_from_slice(data);
        bytes
    }

    #[test]
    fn test_scan_back_to_back_chunks_cover_everything() {
        let mut bytes = chunk(0x2910_4e13, &[1, 2, 3]);
        bytes.extend(chunk(0x2910_4e05, &[]));
        let segments = scan(&bytes);
        assert_eq!(
            segments,
            [
                Segment::Chunk {
                    offset: 0,
                    key: 0x2910_4e13,
                    data_offset: 12,
                    len: 3
                },
                Segment::Chunk {
                    offset: 15,
                    key: 0x2910_4e05,
                    data_offset: 27,
                    len: 0
                },
            ]
        );
    }

    #[test]
    fn test_scan_marker_inside_data_is_not_a_chunk() {
        let inner = chunk(7, &[9]);
        let bytes = chunk(1, &inner);
        let segments = scan(&bytes);
        assert_eq!(segments.len(), 1);
    }

    #[test]
    fn test_scan_prefix_and_trailer_become_gaps() {
        let mut bytes = vec![0x35, 0x00];
        bytes.extend(chunk(0x4bd0_014d, &[5; 4]));
        bytes.extend_from_slice(&[0xaa; 3]);
        let segments = scan(&bytes);
        assert_eq!(segments[0], Segment::Gap { offset: 0, len: 2 });
        assert_eq!(segments[2], Segment::Gap { offset: 18, len: 3 });
    }

    #[test]
    fn test_chunk_at_overlong_length_is_rejected() {
        let mut bytes = chunk(1, &[0; 4]);
        bytes[8] = 5;
        assert_eq!(chunk_at(&bytes, 0), None);
    }
}
