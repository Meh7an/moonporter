//! Hex and ASCII rendering of raw bytes for the research notes.

use std::fmt::Write as _;

const ROW_LEN: usize = 16;

/// Renders bytes as rows of offset, hex and printable ASCII, with offsets starting at `base`.
pub fn hexdump(bytes: &[u8], base: u64) -> String {
    let mut out = String::new();
    let mut row_offset = base;
    for row in bytes.chunks(ROW_LEN) {
        // Writing into a String cannot fail.
        let _ = write!(out, "{row_offset:08x} ");
        for column in 0..ROW_LEN {
            match row.get(column) {
                Some(byte) => {
                    let _ = write!(out, " {byte:02x}");
                }
                None => out.push_str("   "),
            }
        }
        out.push_str("  ");
        out.extend(row.iter().map(|&byte| printable(byte)));
        out.push('\n');
        row_offset += ROW_LEN as u64;
    }
    out
}

/// Maps a byte to itself when it is printable ASCII, else to a dot.
pub fn printable(byte: u8) -> char {
    if byte.is_ascii_graphic() || byte == b' ' {
        char::from(byte)
    } else {
        '.'
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_hexdump_partial_row_pads_hex_column() {
        let dump = hexdump(b"ABE\0\x05", 0x10);
        let empty_columns = " ".repeat(11 * 3);
        assert_eq!(
            dump,
            format!("00000010  41 42 45 00 05{empty_columns}  ABE..\n")
        );
    }
}
