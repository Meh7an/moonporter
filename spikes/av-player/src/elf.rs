//! Reads the engine's DSP ADPCM coefficient table out of the user's own `LynWiiRetail.elf`.

use anyhow::{Context, Result, bail};

use crate::adpcm::{CoefTable, TABLE_BYTES};

/// File offset of the table in the shipped ELF, found by M0.4. The importer should find it by
/// symbol instead; the spike only checks that what it reads has the shape of a table.
const TABLE_OFFSET: usize = 0x005c_8be0;

/// Reads the coefficient table from the bytes of the ELF.
///
/// # Errors
///
/// Fails when the file is too short or the bytes at the known offset do not look like a table.
pub fn read_coefficients(elf: &[u8]) -> Result<CoefTable> {
    if !elf.starts_with(b"\x7fELF") {
        bail!("not an ELF file");
    }
    let bytes: &[u8; TABLE_BYTES] = elf
        .get(TABLE_OFFSET..TABLE_OFFSET + TABLE_BYTES)
        .context("the ELF ends before the coefficient table")?
        .try_into()?;
    let table = CoefTable::from_be_bytes(bytes);
    if !table.is_plausible() {
        bail!("the bytes at {TABLE_OFFSET:#x} do not look like a coefficient table");
    }
    Ok(table)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn elf_with_table(pairs: [[i16; 2]; 8]) -> Vec<u8> {
        let mut bytes = vec![0_u8; TABLE_OFFSET + TABLE_BYTES];
        bytes[..4].copy_from_slice(b"\x7fELF");
        for (index, value) in pairs.iter().flatten().enumerate() {
            let at = TABLE_OFFSET + index * 2;
            bytes[at..at + 2].copy_from_slice(&value.to_be_bytes());
        }
        bytes
    }

    #[test]
    fn test_read_coefficients_plausible_table_is_returned() {
        let pairs = [[1000_i16, -500]; 8];
        let table = read_coefficients(&elf_with_table(pairs)).expect("reads");
        assert_eq!(table, CoefTable::new(pairs));
    }

    #[test]
    fn test_read_coefficients_garbage_is_rejected() {
        let pairs = [[-1_i16, 1]; 8];
        assert!(read_coefficients(&elf_with_table(pairs)).is_err());
    }

    #[test]
    fn test_read_coefficients_short_file_is_rejected() {
        let mut elf = elf_with_table([[0; 2]; 8]);
        elf.truncate(TABLE_OFFSET + 4);
        assert!(read_coefficients(&elf).is_err());
    }

    #[test]
    fn test_read_coefficients_not_an_elf_is_rejected() {
        let mut elf = elf_with_table([[0; 2]; 8]);
        elf[0] = 0;
        assert!(read_coefficients(&elf).is_err());
    }
}
