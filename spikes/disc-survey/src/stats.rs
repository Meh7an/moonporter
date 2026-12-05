/// Counts how often each byte value occurs in a stream.
#[derive(Debug)]
pub(crate) struct ByteHistogram {
    counts: [u64; 256],
    total: u64,
}

impl ByteHistogram {
    pub(crate) fn new() -> Self {
        Self {
            counts: [0; 256],
            total: 0,
        }
    }

    pub(crate) fn update(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.counts[usize::from(byte)] += 1;
        }
        self.total += bytes.len() as u64;
    }

    pub(crate) fn total(&self) -> u64 {
        self.total
    }

    /// Shannon entropy in bits per byte: near 8 for compressed or encrypted data, low for
    /// tables and text. An empty stream has entropy 0.
    pub(crate) fn entropy(&self) -> f64 {
        if self.total == 0 {
            return 0.0;
        }
        let total = self.total as f64;
        self.counts
            .iter()
            .filter(|&&count| count > 0)
            .map(|&count| {
                let probability = count as f64 / total;
                -probability * probability.log2()
            })
            .sum()
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Shows printable ASCII as is and every other byte as a dot.
pub(crate) fn ascii_preview(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|&byte| {
            if byte.is_ascii_graphic() || byte == b' ' {
                char::from(byte)
            } else {
                '.'
            }
        })
        .collect()
}

/// Whether the bytes read as plain text: printable ASCII plus tabs and line breaks.
pub(crate) fn is_text(bytes: &[u8]) -> bool {
    !bytes.is_empty()
        && bytes
            .iter()
            .all(|&byte| byte.is_ascii_graphic() || matches!(byte, b' ' | b'\t' | b'\n' | b'\r'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entropy_of(bytes: &[u8]) -> f64 {
        let mut histogram = ByteHistogram::new();
        histogram.update(bytes);
        histogram.entropy()
    }

    #[test]
    fn test_entropy_empty_stream_is_zero() {
        assert_eq!(entropy_of(&[]), 0.0);
    }

    #[test]
    fn test_entropy_single_value_is_zero() {
        assert_eq!(entropy_of(&[7; 100]), 0.0);
    }

    #[test]
    fn test_entropy_two_equal_values_is_one_bit() {
        assert!((entropy_of(&[0, 1, 0, 1]) - 1.0).abs() < 1e-12);
    }

    #[test]
    fn test_entropy_every_byte_once_is_eight_bits() {
        let all: Vec<u8> = (0..=u8::MAX).collect();
        assert!((entropy_of(&all) - 8.0).abs() < 1e-12);
    }

    #[test]
    fn test_entropy_split_updates_match_one_update() {
        let mut split = ByteHistogram::new();
        split.update(b"abc");
        split.update(b"aab");
        assert_eq!(split.entropy(), entropy_of(b"abcaab"));
    }

    #[test]
    fn test_hex_pads_each_byte() {
        assert_eq!(hex(&[0x00, 0x0a, 0xff]), "000aff");
    }

    #[test]
    fn test_ascii_preview_masks_control_bytes() {
        assert_eq!(ascii_preview(b"RIFF\x00\x01 a"), "RIFF.. a");
    }

    #[test]
    fn test_is_text_accepts_lines_and_rejects_binary() {
        assert!(is_text(b"line one\r\n\tline two\n"));
        assert!(!is_text(b"text\x00"));
        assert!(!is_text(b""));
    }
}
