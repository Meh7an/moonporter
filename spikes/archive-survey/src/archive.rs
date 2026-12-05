//! Reads the header and the file and directory tables of one BIGfile archive.

use std::io::{Read, Seek, SeekFrom};

use anyhow::{Context, Result, bail};

use crate::format::{
    DIR_RECORD_LEN, DirRecord, FILE_RECORD_LEN, FileRecord, HEADER_LEN, Header, TABLE_HEADER_LEN,
    TableHeader,
};

/// Guards against a corrupt chain that loops back on itself.
const MAX_TABLES: usize = 64;

/// A region of the archive taken by the header or by one table.
#[derive(Debug, Clone, Copy)]
pub struct Region {
    pub position: u64,
    pub len: u64,
}

/// A record together with its handle, the index the other records use to refer to it.
#[derive(Debug, Clone)]
pub struct Handled<T> {
    pub handle: u32,
    pub record: T,
}

/// Everything the archive's tables say about its contents.
#[derive(Debug)]
pub struct Index {
    pub header: Header,
    pub files: Vec<Handled<FileRecord>>,
    pub dirs: Vec<Handled<DirRecord>>,
    /// The header and every table, in the order they were read.
    pub regions: Vec<Region>,
}

/// Reads the header and both table chains of an archive.
///
/// # Errors
///
/// Fails when a read fails or a structure does not parse.
pub fn read_index(file: &mut (impl Read + Seek)) -> Result<Index> {
    let header_bytes = read_at(file, 0, HEADER_LEN)?;
    let header = Header::parse(&header_bytes).context("archive header")?;
    let mut regions = vec![Region {
        position: 0,
        len: HEADER_LEN as u64,
    }];
    let files = read_chain(
        file,
        header.first_file_table,
        FILE_RECORD_LEN,
        &mut regions,
        FileRecord::parse,
    )
    .context("file tables")?;
    let dirs = read_chain(
        file,
        header.first_dir_table,
        DIR_RECORD_LEN,
        &mut regions,
        DirRecord::parse,
    )
    .context("directory tables")?;
    Ok(Index {
        header,
        files: files
            .into_iter()
            .filter(|file| file.record.is_used())
            .collect(),
        dirs: dirs
            .into_iter()
            .filter(|dir| dir.record.is_used())
            .collect(),
        regions,
    })
}

/// Reads every record of a table chain, used or not, numbering them across tables.
fn read_chain<T, E>(
    file: &mut (impl Read + Seek),
    first: u64,
    record_len: usize,
    regions: &mut Vec<Region>,
    parse: impl Fn(&[u8]) -> Result<T, E>,
) -> Result<Vec<Handled<T>>>
where
    E: std::error::Error + Send + Sync + 'static,
{
    let mut records = Vec::new();
    let mut next = Some(first);
    while let Some(position) = next {
        if regions.len() > MAX_TABLES {
            bail!("more than {MAX_TABLES} tables; the chain loops");
        }
        let table_bytes = read_at(file, position, TABLE_HEADER_LEN)?;
        let table = TableHeader::parse(&table_bytes)
            .with_context(|| format!("table header at {position:#x}"))?;
        let table_len = table.table_len(record_len);
        let bytes = read_at(file, position, table_len)?;
        for chunk in bytes[TABLE_HEADER_LEN..].chunks_exact(record_len) {
            let handle = u32::try_from(records.len())?;
            let record =
                parse(chunk).with_context(|| format!("record {handle} at {position:#x}"))?;
            records.push(Handled { handle, record });
        }
        regions.push(Region {
            position,
            len: table_len as u64,
        });
        next = table.next;
    }
    Ok(records)
}

/// Reads exactly `len` bytes at `position`.
///
/// # Errors
///
/// Fails when the range lies past the end of the stream or the read fails.
pub fn read_at(file: &mut (impl Read + Seek), position: u64, len: usize) -> Result<Vec<u8>> {
    file.seek(SeekFrom::Start(position))
        .with_context(|| format!("seeking to {position:#x}"))?;
    let mut bytes = vec![0_u8; len];
    file.read_exact(&mut bytes)
        .with_context(|| format!("reading {len} bytes at {position:#x}"))?;
    Ok(bytes)
}
