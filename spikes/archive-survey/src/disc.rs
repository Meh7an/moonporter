//! Access to the files of the disc's data partition.

use std::{io::Read, path::Path};

use anyhow::{Context, Result, anyhow};
use nod::{
    common::PartitionKind,
    read::{DiscOptions, DiscReader, FileReader, PartitionMeta, PartitionOptions, PartitionReader},
};

const PRELOADER_THREADS: usize = 4;

/// The open data partition of the user's disc, with its file system table.
pub struct DataPartition {
    reader: Box<dyn PartitionReader>,
    meta: PartitionMeta,
}

impl DataPartition {
    /// Opens the disc image and its data partition.
    ///
    /// # Errors
    ///
    /// Fails when the image cannot be opened or has no readable data partition.
    pub fn open(path: &Path) -> Result<Self> {
        let options = DiscOptions {
            preloader_threads: PRELOADER_THREADS,
            ..DiscOptions::default()
        };
        let disc = DiscReader::new(path, &options)
            .with_context(|| format!("opening {}", path.display()))?;
        let mut reader = disc
            .open_partition_kind(PartitionKind::Data, &PartitionOptions::default())
            .context("opening the data partition")?;
        let meta = reader
            .meta()
            .context("reading the data partition metadata")?;
        Ok(Self { reader, meta })
    }

    /// Opens a file by its path in the partition's file system.
    ///
    /// # Errors
    ///
    /// Fails when the file system table is unreadable or has no such file.
    pub fn open_file(&mut self, path: &str) -> Result<FileReader<'_>> {
        let fst = self
            .meta
            .fst()
            .map_err(|reason| anyhow!("data partition file system table: {reason}"))?;
        let (_, node) = fst
            .find(path)
            .filter(|(_, node)| node.is_file())
            .ok_or_else(|| anyhow!("{path} is not a file on this disc"))?;
        self.reader
            .open_file(node)
            .with_context(|| format!("opening {path}"))
    }

    /// Reads a whole file into memory.
    ///
    /// # Errors
    ///
    /// Fails when the file cannot be opened or read.
    pub fn read_file(&mut self, path: &str) -> Result<Vec<u8>> {
        let mut reader = self.open_file(path)?;
        let mut bytes = Vec::new();
        reader
            .read_to_end(&mut bytes)
            .with_context(|| format!("reading {path}"))?;
        Ok(bytes)
    }
}
