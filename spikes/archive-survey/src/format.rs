//! The BIGfile container (magic `ABE\0`, version 5) as the spike understands it.
//!
//! Layout, in our own words:
//! - A fixed header of 0x14D8 bytes at offset 0.
//! - A chain of file tables. Each starts with a 12-byte table header (capacity, position of
//!   the next table) followed by `capacity` file records of 200 bytes.
//! - A chain of directory tables with the same 12-byte table header and 100-byte records.
//! - The entries, addressed by absolute position and stored length. Each is a 32-byte entry
//!   header, the payload, and zero padding whose last byte is the low byte of the stored
//!   length.
//!
//! All integers are little-endian. 64-bit positions are stored as two 32-bit words, high word
//! first, so the engine's 32-bit byte swap on the Wii yields a big-endian 64-bit value.

use std::fmt;

/// The archive magic, `ABE` and a zero byte.
pub const MAGIC: [u8; 4] = *b"ABE\0";
/// The only container version this spike has seen.
pub const VERSION: u32 = 5;
/// Length of the fixed archive header.
pub const HEADER_LEN: usize = 0x14d8;
/// Length of the header in front of each file or directory table.
pub const TABLE_HEADER_LEN: usize = 12;
/// Length of one file record.
pub const FILE_RECORD_LEN: usize = 200;
/// Length of one directory record.
pub const DIR_RECORD_LEN: usize = 100;
/// The handle value that means "no file", "no directory" or "no next table".
pub const NO_HANDLE: u32 = u32::MAX;
/// Length of the header in front of every entry's payload.
pub const ENTRY_HEADER_LEN: usize = 32;
/// The marker that starts the path held by a shadow stub.
pub const SHADOW_PREFIX: &str = "<$shadow$>/";

const NAME_LEN: usize = 64;
const USER_LEN: usize = 16;

/// Why a header or record could not be parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormatError {
    /// The bytes end before the structure does.
    Truncated { needed: usize, available: usize },
    /// The archive does not start with `ABE\0`.
    BadMagic([u8; 4]),
    /// The archive has a container version this spike does not know.
    UnknownVersion(u32),
    /// A block header declares more blocks than its bytes can hold.
    BlockCount(u32),
}

impl fmt::Display for FormatError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated { needed, available } => {
                write!(
                    formatter,
                    "needs {needed} bytes, only {available} available"
                )
            }
            Self::BadMagic(magic) => write!(formatter, "bad magic {magic:02x?}"),
            Self::UnknownVersion(version) => write!(formatter, "unknown version {version}"),
            Self::BlockCount(count) => write!(formatter, "implausible block count {count}"),
        }
    }
}

impl std::error::Error for FormatError {}

/// The fixed archive header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    /// An edit counter kept by the authoring tool.
    pub tick: u32,
    /// Number of file tables in the chain.
    pub file_table_count: u32,
    /// Number of directory tables in the chain.
    pub dir_table_count: u32,
    /// Position of the first file table.
    pub first_file_table: u64,
    /// Position of the first directory table.
    pub first_dir_table: u64,
    /// File records across all file tables.
    pub max_files: u32,
    /// Directory records across all directory tables.
    pub max_dirs: u32,
    /// File records in use.
    pub file_count: u32,
    /// Directory records in use.
    pub dir_count: u32,
    /// Head of the free file record list, or [`NO_HANDLE`].
    pub first_free_file: u32,
    /// Head of the free directory record list, or [`NO_HANDLE`].
    pub first_free_dir: u32,
}

impl Header {
    /// Parses the fixed header at the start of an archive.
    ///
    /// # Errors
    ///
    /// Fails when the bytes are too short, the magic is wrong, or the version is unknown.
    pub fn parse(bytes: &[u8]) -> Result<Self, FormatError> {
        let fields = Fields::new(bytes, HEADER_LEN)?;
        let magic = fields.array::<4>(0x00);
        if magic != MAGIC {
            return Err(FormatError::BadMagic(magic));
        }
        let version = fields.u32(0x04);
        if version != VERSION {
            return Err(FormatError::UnknownVersion(version));
        }
        Ok(Self {
            tick: fields.u32(0x08),
            file_table_count: fields.u32(0x0c),
            dir_table_count: fields.u32(0x10),
            first_file_table: fields.position(0x14),
            first_dir_table: fields.position(0x1c),
            max_files: fields.u32(0x24),
            max_dirs: fields.u32(0x28),
            file_count: fields.u32(0x2c),
            dir_count: fields.u32(0x30),
            first_free_file: fields.u32(0x34),
            first_free_dir: fields.u32(0x38),
        })
    }
}

/// The header in front of a file or directory table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableHeader {
    /// Records in this table.
    pub capacity: u32,
    /// Position of the next table in the chain, if any.
    pub next: Option<u64>,
}

impl TableHeader {
    /// Parses a table header.
    ///
    /// # Errors
    ///
    /// Fails when the bytes are too short.
    pub fn parse(bytes: &[u8]) -> Result<Self, FormatError> {
        let fields = Fields::new(bytes, TABLE_HEADER_LEN)?;
        // Only the first word of the next-table position is written by the authoring tool;
        // the second keeps the tool's uninitialised-memory fill.
        let next = fields.u32(0x04);
        Ok(Self {
            capacity: fields.u32(0x00),
            next: (next != NO_HANDLE).then_some(u64::from(next)),
        })
    }

    /// Length of the whole table, header included, for records of `record_len` bytes.
    pub fn table_len(self, record_len: usize) -> usize {
        TABLE_HEADER_LEN + self.capacity as usize * record_len
    }
}

/// One file record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRecord {
    /// File name, up to 64 bytes.
    pub name: String,
    /// Owner name kept by the authoring tool, usually empty.
    pub user: String,
    /// Handle of the directory that holds the file.
    pub parent_dir: u32,
    /// Handle of the neighbouring file in the same directory, or [`NO_HANDLE`].
    pub sibling: u32,
    /// Bytes the entry occupies in the archive.
    pub stored_len: u32,
    /// Modification time as a Windows FILETIME.
    pub file_time: u64,
    /// The 32-bit asset key.
    pub key: u32,
    /// Absolute position of the entry data in the archive.
    pub position: u64,
    /// Flags kept with the file.
    pub flags: u16,
    /// Flags at +0x72, meaning unknown.
    pub flags_2: u16,
    /// Word at +0x74; for most entries the length once unpacked.
    pub word_74: u32,
    /// Word at +0x78, meaning unknown.
    pub word_78: u32,
    /// Word at +0x7C, meaning unknown.
    pub word_7c: u32,
    /// Word at +0x80, meaning unknown; looks like a hash.
    pub word_80: u32,
    /// Word at +0x84, meaning unknown.
    pub word_84: u32,
    /// Trailing 64-byte text field, usually empty.
    pub comment: String,
}

impl FileRecord {
    /// Parses one 200-byte file record.
    ///
    /// # Errors
    ///
    /// Fails when the bytes are too short.
    pub fn parse(bytes: &[u8]) -> Result<Self, FormatError> {
        let fields = Fields::new(bytes, FILE_RECORD_LEN)?;
        Ok(Self {
            name: fields.text(0x00, NAME_LEN),
            user: fields.text(0x40, USER_LEN),
            parent_dir: fields.u32(0x50),
            sibling: fields.u32(0x54),
            stored_len: fields.u32(0x58),
            file_time: fields.u64_le(0x5c),
            key: fields.u32(0x64),
            position: fields.position(0x68),
            flags: fields.u16(0x70),
            flags_2: fields.u16(0x72),
            word_74: fields.u32(0x74),
            word_78: fields.u32(0x78),
            word_7c: fields.u32(0x7c),
            word_80: fields.u32(0x80),
            word_84: fields.u32(0x84),
            comment: fields.text(0x88, NAME_LEN),
        })
    }

    /// Whether the record describes a file; unused records have no name.
    pub fn is_used(&self) -> bool {
        !self.name.is_empty()
    }
}

/// One directory record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirRecord {
    /// Directory name, up to 64 bytes.
    pub name: String,
    /// Handle of the parent directory, or [`NO_HANDLE`] for the root.
    pub parent: u32,
    /// Handle of the first subdirectory, or [`NO_HANDLE`].
    pub first_subdir: u32,
    /// Handle of the next directory with the same parent, or [`NO_HANDLE`].
    pub next: u32,
    /// Handle of the first file in the directory, or [`NO_HANDLE`].
    pub first_file: u32,
    /// Flags kept with the directory.
    pub flags: u16,
    /// Run-time flags; meaningless on disc.
    pub volatile_flags: u16,
    /// Revision counter kept by the authoring tool.
    pub revision: u32,
}

impl DirRecord {
    /// Parses one 100-byte directory record.
    ///
    /// # Errors
    ///
    /// Fails when the bytes are too short.
    pub fn parse(bytes: &[u8]) -> Result<Self, FormatError> {
        let fields = Fields::new(bytes, DIR_RECORD_LEN)?;
        Ok(Self {
            name: fields.text(0x00, NAME_LEN),
            parent: fields.u32(0x40),
            first_subdir: fields.u32(0x44),
            next: fields.u32(0x48),
            first_file: fields.u32(0x4c),
            flags: fields.u16(0x50),
            volatile_flags: fields.u16(0x52),
            revision: fields.u32(0x54),
        })
    }

    /// Whether the record describes a directory; unused records have no name.
    pub fn is_used(&self) -> bool {
        !self.name.is_empty()
    }
}

/// How an entry's payload is stored, from the entry header's fourth word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    /// Kind 0: LZO1X when the packed length is below the unpacked one, else raw; may carry a
    /// key-reference section.
    Plain,
    /// Kind 2: raw media, packed and unpacked lengths equal.
    Raw,
    /// Kind 3: a stub whose data lives in a shadow archive; the payload is a path block.
    Shadow,
    /// Kind 4: binarized data, a block header followed by LZO1X blocks, stored with room to
    /// unpack in place.
    Binarized,
    /// A kind this spike has not seen.
    Other(u32),
}

impl EntryKind {
    fn from_word(word: u32) -> Self {
        match word {
            0 => Self::Plain,
            2 => Self::Raw,
            3 => Self::Shadow,
            4 => Self::Binarized,
            other => Self::Other(other),
        }
    }

    /// A short label for reports.
    pub fn label(self) -> String {
        match self {
            Self::Plain => "plain".to_owned(),
            Self::Raw => "raw".to_owned(),
            Self::Shadow => "shadow".to_owned(),
            Self::Binarized => "binarized".to_owned(),
            Self::Other(word) => format!("kind{word}"),
        }
    }
}

/// The 32-byte header in front of every entry's payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EntryHeader {
    /// Length of the data section as stored.
    pub packed_len: u32,
    /// Length of the data section once unpacked; for a stub, the length of the shadow data.
    pub unpacked_len: u32,
    /// Length of the key-reference section that follows the data section.
    pub refs_len: u32,
    /// How the payload is stored.
    pub kind: EntryKind,
}

impl EntryHeader {
    /// Parses an entry header.
    ///
    /// # Errors
    ///
    /// Fails when the bytes are too short.
    pub fn parse(bytes: &[u8]) -> Result<Self, FormatError> {
        let fields = Fields::new(bytes, ENTRY_HEADER_LEN)?;
        Ok(Self {
            packed_len: fields.u32(0x00),
            unpacked_len: fields.u32(0x04),
            refs_len: fields.u32(0x08),
            kind: EntryKind::from_word(fields.u32(0x0c)),
        })
    }

    /// Whether the data section is LZO1X-compressed.
    pub fn is_compressed(&self) -> bool {
        match self.kind {
            EntryKind::Binarized => true,
            EntryKind::Plain => self.packed_len < self.unpacked_len,
            EntryKind::Raw | EntryKind::Shadow | EntryKind::Other(_) => false,
        }
    }

    /// Bytes of payload after the entry header: data section plus key references.
    pub fn payload_len(&self) -> u64 {
        u64::from(self.packed_len) + u64::from(self.refs_len)
    }
}

/// The header of a binarized payload: a version word, a block count, then the packed length
/// of each LZO1X block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockHeader {
    /// Always 1 so far.
    pub version: u32,
    /// Packed length of each block, in order.
    pub block_lens: Vec<u32>,
}

impl BlockHeader {
    /// Parses a block header at the start of a binarized payload.
    ///
    /// # Errors
    ///
    /// Fails when the bytes are too short for the declared block count.
    pub fn parse(bytes: &[u8]) -> Result<Self, FormatError> {
        let fields = Fields::new(bytes, 8)?;
        let count = fields.u32(0x04);
        let max_count = (bytes.len() - 8) / 4;
        if count as usize > max_count {
            return Err(FormatError::BlockCount(count));
        }
        let fields = Fields::new(bytes, 8 + count as usize * 4)?;
        Ok(Self {
            version: fields.u32(0x00),
            block_lens: (0..count as usize)
                .map(|index| fields.u32(8 + index * 4))
                .collect(),
        })
    }

    /// Length of the header itself.
    pub fn byte_len(&self) -> usize {
        8 + self.block_lens.len() * 4
    }
}

/// Reads the shadow key from a stub's path, such as `<$shadow$>/1f/a0/1fd001a0.$hd$.bik`:
/// the file name up to its first dot is the key in hex.
pub fn shadow_key(path: &str) -> Option<u32> {
    let rest = path.strip_prefix(SHADOW_PREFIX)?;
    let file_name = rest.rsplit('/').next()?;
    let stem = file_name.split('.').next()?;
    u32::from_str_radix(stem, 16).ok()
}

/// Whether trailing padding is zeros ending in the low byte of the stored length, which is how
/// the authoring tool pads entries. Empty padding passes.
pub fn is_padding_valid(padding: &[u8], stored_len: u32) -> bool {
    match padding.split_last() {
        None => true,
        Some((&last, rest)) => {
            last == stored_len.to_le_bytes()[0] && rest.iter().all(|&byte| byte == 0)
        }
    }
}

/// Fixed-offset little-endian reads over a slice already checked to be long enough.
struct Fields<'a> {
    bytes: &'a [u8],
}

impl<'a> Fields<'a> {
    fn new(bytes: &'a [u8], needed: usize) -> Result<Self, FormatError> {
        match bytes.get(..needed) {
            Some(bytes) => Ok(Self { bytes }),
            None => Err(FormatError::Truncated {
                needed,
                available: bytes.len(),
            }),
        }
    }

    fn array<const N: usize>(&self, offset: usize) -> [u8; N] {
        let mut out = [0_u8; N];
        out.copy_from_slice(&self.bytes[offset..offset + N]);
        out
    }

    fn u16(&self, offset: usize) -> u16 {
        u16::from_le_bytes(self.array(offset))
    }

    fn u32(&self, offset: usize) -> u32 {
        u32::from_le_bytes(self.array(offset))
    }

    fn u64_le(&self, offset: usize) -> u64 {
        u64::from_le_bytes(self.array(offset))
    }

    /// A 64-bit position stored as high word then low word.
    fn position(&self, offset: usize) -> u64 {
        (u64::from(self.u32(offset)) << 32) | u64::from(self.u32(offset + 4))
    }

    /// A zero-terminated string; bytes after the terminator are the tool's memory fill.
    fn text(&self, offset: usize, len: usize) -> String {
        let field = &self.bytes[offset..offset + len];
        let end = field.iter().position(|&byte| byte == 0).unwrap_or(len);
        String::from_utf8_lossy(&field[..end]).into_owned()
    }
}

/// Byte writers shared by the tests that build synthetic headers, records and archives.
#[cfg(test)]
pub mod test_bytes {
    /// Copies `value` into `bytes` at `offset`.
    pub fn put(bytes: &mut [u8], offset: usize, value: &[u8]) {
        bytes[offset..offset + value.len()].copy_from_slice(value);
    }

    /// Writes a 64-bit position as the archives store it: high word, then low word.
    pub fn put_position(bytes: &mut [u8], offset: usize, position: u64) {
        let high = u32::try_from(position >> 32).unwrap_or(0);
        let low = u32::try_from(position & 0xffff_ffff).unwrap_or(0);
        put(bytes, offset, &high.to_le_bytes());
        put(bytes, offset + 4, &low.to_le_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::{
        test_bytes::{put, put_position},
        *,
    };

    fn synthetic_header() -> Vec<u8> {
        let mut bytes = vec![0_u8; HEADER_LEN];
        put(&mut bytes, 0x00, &MAGIC);
        put(&mut bytes, 0x04, &VERSION.to_le_bytes());
        put(&mut bytes, 0x08, &7_u32.to_le_bytes());
        put(&mut bytes, 0x0c, &1_u32.to_le_bytes());
        put(&mut bytes, 0x10, &1_u32.to_le_bytes());
        put_position(&mut bytes, 0x14, 0x14d8);
        put_position(&mut bytes, 0x1c, 0x1_0000_2000);
        put(&mut bytes, 0x24, &3_u32.to_le_bytes());
        put(&mut bytes, 0x28, &2_u32.to_le_bytes());
        put(&mut bytes, 0x2c, &2_u32.to_le_bytes());
        put(&mut bytes, 0x30, &1_u32.to_le_bytes());
        put(&mut bytes, 0x34, &NO_HANDLE.to_le_bytes());
        put(&mut bytes, 0x38, &NO_HANDLE.to_le_bytes());
        bytes
    }

    #[test]
    fn test_header_parse_synthetic_reads_every_field() {
        let header = Header::parse(&synthetic_header());
        let expected = Header {
            tick: 7,
            file_table_count: 1,
            dir_table_count: 1,
            first_file_table: 0x14d8,
            first_dir_table: 0x1_0000_2000,
            max_files: 3,
            max_dirs: 2,
            file_count: 2,
            dir_count: 1,
            first_free_file: NO_HANDLE,
            first_free_dir: NO_HANDLE,
        };
        assert_eq!(header, Ok(expected));
    }

    #[test]
    fn test_header_parse_wrong_magic_is_rejected() {
        let mut bytes = synthetic_header();
        put(&mut bytes, 0x00, b"BIG\0");
        assert_eq!(Header::parse(&bytes), Err(FormatError::BadMagic(*b"BIG\0")));
    }

    #[test]
    fn test_header_parse_other_version_is_rejected() {
        let mut bytes = synthetic_header();
        put(&mut bytes, 0x04, &4_u32.to_le_bytes());
        assert_eq!(Header::parse(&bytes), Err(FormatError::UnknownVersion(4)));
    }

    #[test]
    fn test_header_parse_short_input_is_truncated() {
        let bytes = synthetic_header();
        assert_eq!(
            Header::parse(&bytes[..0x100]),
            Err(FormatError::Truncated {
                needed: HEADER_LEN,
                available: 0x100
            })
        );
    }

    #[test]
    fn test_table_header_parse_no_next_ignores_fill_word() {
        let mut bytes = [0xaa_u8; TABLE_HEADER_LEN];
        put(&mut bytes, 0x00, &1000_u32.to_le_bytes());
        put(&mut bytes, 0x04, &NO_HANDLE.to_le_bytes());
        let table = TableHeader::parse(&bytes);
        assert_eq!(
            table,
            Ok(TableHeader {
                capacity: 1000,
                next: None
            })
        );
        assert_eq!(table.map(|table| table.table_len(200)), Ok(200_012));
    }

    #[test]
    fn test_file_record_parse_synthetic_reads_fields_and_strips_fill() {
        let mut bytes = [0xaa_u8; FILE_RECORD_LEN];
        put(&mut bytes, 0x00, b"song.bik\0");
        put(&mut bytes, 0x40, b"\0");
        put(&mut bytes, 0x50, &2_u32.to_le_bytes());
        put(&mut bytes, 0x54, &NO_HANDLE.to_le_bytes());
        put(&mut bytes, 0x58, &0x1234_u32.to_le_bytes());
        put(&mut bytes, 0x5c, &0x01cb_5a36_549e_0e68_u64.to_le_bytes());
        put(&mut bytes, 0x64, &0x0b90_5b29_u32.to_le_bytes());
        put_position(&mut bytes, 0x68, 0x4a8d0);
        put(&mut bytes, 0x70, &0x0800_u16.to_le_bytes());
        put(&mut bytes, 0x72, &0_u16.to_le_bytes());
        put(&mut bytes, 0x74, &0x1214_u32.to_le_bytes());
        put(&mut bytes, 0x88, b"\0");
        let record = FileRecord::parse(&bytes);
        let Ok(record) = record else {
            panic!("record did not parse: {record:?}");
        };
        assert_eq!(record.name, "song.bik");
        assert_eq!(record.user, "");
        assert_eq!(record.parent_dir, 2);
        assert_eq!(record.sibling, NO_HANDLE);
        assert_eq!(record.stored_len, 0x1234);
        assert_eq!(record.file_time, 0x01cb_5a36_549e_0e68);
        assert_eq!(record.key, 0x0b90_5b29);
        assert_eq!(record.position, 0x4a8d0);
        assert_eq!(record.flags, 0x0800);
        assert_eq!(record.word_74, 0x1214);
        assert_eq!(record.comment, "");
        assert!(record.is_used());
    }

    #[test]
    fn test_dir_record_parse_synthetic_reads_links() {
        let mut bytes = [0xaa_u8; DIR_RECORD_LEN];
        put(&mut bytes, 0x00, b"Root\0");
        put(&mut bytes, 0x40, &NO_HANDLE.to_le_bytes());
        put(&mut bytes, 0x44, &1_u32.to_le_bytes());
        put(&mut bytes, 0x48, &NO_HANDLE.to_le_bytes());
        put(&mut bytes, 0x4c, &5_u32.to_le_bytes());
        put(&mut bytes, 0x50, &0_u16.to_le_bytes());
        put(&mut bytes, 0x52, &0_u16.to_le_bytes());
        put(&mut bytes, 0x54, &9_u32.to_le_bytes());
        let record = DirRecord::parse(&bytes);
        assert_eq!(
            record,
            Ok(DirRecord {
                name: "Root".to_owned(),
                parent: NO_HANDLE,
                first_subdir: 1,
                next: NO_HANDLE,
                first_file: 5,
                flags: 0,
                volatile_flags: 0,
                revision: 9,
            })
        );
    }

    #[test]
    fn test_entry_header_parse_lzo_plain_is_compressed() {
        let mut bytes = [0xaa_u8; ENTRY_HEADER_LEN];
        put(&mut bytes, 0x00, &0x1423_u32.to_le_bytes());
        put(&mut bytes, 0x04, &0x697f_u32.to_le_bytes());
        put(&mut bytes, 0x08, &0_u32.to_le_bytes());
        put(&mut bytes, 0x0c, &0_u32.to_le_bytes());
        let header = EntryHeader::parse(&bytes);
        assert_eq!(
            header,
            Ok(EntryHeader {
                packed_len: 0x1423,
                unpacked_len: 0x697f,
                refs_len: 0,
                kind: EntryKind::Plain,
            })
        );
        assert_eq!(header.map(|header| header.is_compressed()), Ok(true));
    }

    #[test]
    fn test_entry_header_parse_equal_lengths_is_raw() {
        let mut bytes = [0_u8; ENTRY_HEADER_LEN];
        put(&mut bytes, 0x00, &16_u32.to_le_bytes());
        put(&mut bytes, 0x04, &16_u32.to_le_bytes());
        put(&mut bytes, 0x08, &8_u32.to_le_bytes());
        let header = EntryHeader::parse(&bytes);
        assert_eq!(header.as_ref().map(EntryHeader::is_compressed), Ok(false));
        assert_eq!(header.as_ref().map(EntryHeader::payload_len), Ok(24));
    }

    #[test]
    fn test_entry_header_parse_unknown_kind_is_kept() {
        let mut bytes = [0_u8; ENTRY_HEADER_LEN];
        put(&mut bytes, 0x0c, &9_u32.to_le_bytes());
        let header = EntryHeader::parse(&bytes);
        assert_eq!(header.map(|header| header.kind), Ok(EntryKind::Other(9)));
    }

    #[test]
    fn test_block_header_parse_two_blocks_reads_lengths() {
        let mut bytes = [0_u8; 16];
        put(&mut bytes, 0x00, &1_u32.to_le_bytes());
        put(&mut bytes, 0x04, &2_u32.to_le_bytes());
        put(&mut bytes, 0x08, &100_u32.to_le_bytes());
        put(&mut bytes, 0x0c, &40_u32.to_le_bytes());
        let header = BlockHeader::parse(&bytes);
        assert_eq!(
            header,
            Ok(BlockHeader {
                version: 1,
                block_lens: vec![100, 40],
            })
        );
        assert_eq!(header.as_ref().map(BlockHeader::byte_len), Ok(16));
    }

    #[test]
    fn test_block_header_parse_count_past_end_is_rejected() {
        let mut bytes = [0_u8; 12];
        put(&mut bytes, 0x00, &1_u32.to_le_bytes());
        put(&mut bytes, 0x04, &5_u32.to_le_bytes());
        assert_eq!(BlockHeader::parse(&bytes), Err(FormatError::BlockCount(5)));
    }

    #[test]
    fn test_shadow_key_stub_path_reads_hex_stem() {
        assert_eq!(
            shadow_key("<$shadow$>/1f/a0/1fd001a0.$hd$.bik"),
            Some(0x1fd0_01a0)
        );
        assert_eq!(shadow_key("/1f/a0/1fd001a0.$hd$.bik"), None);
        assert_eq!(shadow_key("<$shadow$>/1f/a0/song.$hd$.bik"), None);
    }

    #[test]
    fn test_is_padding_valid_checks_zeros_and_length_byte() {
        assert!(is_padding_valid(&[0, 0, 0xbc], 0x14bc));
        assert!(is_padding_valid(&[], 0x14bc));
        assert!(!is_padding_valid(&[0, 1, 0xbc], 0x14bc));
        assert!(!is_padding_valid(&[0, 0, 0xbd], 0x14bc));
    }

    #[test]
    fn test_file_record_parse_empty_name_is_unused() {
        let bytes = [0_u8; FILE_RECORD_LEN];
        let record = FileRecord::parse(&bytes);
        assert_eq!(record.map(|record| record.is_used()), Ok(false));
    }
}
