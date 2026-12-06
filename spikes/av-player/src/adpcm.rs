//! Nintendo DSP ADPCM: 8-byte frames of 14 samples, one coefficient pair per frame.

use anyhow::{Result, bail};

/// Bytes in one frame: a header byte, then 14 nibbles.
pub const FRAME_BYTES: usize = 8;
/// Samples one frame decodes to.
pub const FRAME_SAMPLES: usize = 14;
/// Coefficient pairs a table holds.
pub const PAIRS: usize = 8;
/// Bytes of a table as the ELF stores it: 16 big-endian `i16` values.
pub const TABLE_BYTES: usize = PAIRS * 4;

/// The fixed coefficient pairs every channel decodes with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoefTable {
    pairs: [[i16; 2]; PAIRS],
}

impl CoefTable {
    /// Builds a table from pairs, in index order.
    #[cfg(test)]
    pub fn new(pairs: [[i16; 2]; PAIRS]) -> Self {
        Self { pairs }
    }

    /// Reads a table stored as big-endian `i16` values, pair by pair.
    pub fn from_be_bytes(bytes: &[u8; TABLE_BYTES]) -> Self {
        let mut pairs = [[0_i16; 2]; PAIRS];
        let (chunks, _) = bytes.as_chunks::<4>();
        for (pair, chunk) in pairs.iter_mut().zip(chunks) {
            pair[0] = i16::from_be_bytes([chunk[0], chunk[1]]);
            pair[1] = i16::from_be_bytes([chunk[2], chunk[3]]);
        }
        Self { pairs }
    }

    /// Whether every pair has the shape of a predictor: a positive first coefficient and a
    /// non-positive second one, both within the fixed-point range.
    pub fn is_plausible(&self) -> bool {
        self.pairs
            .iter()
            .all(|[first, second]| (0..0x4000).contains(first) && (-0x4000..=0).contains(second))
    }
}

/// The two previous output samples of one channel.
#[derive(Debug, Default, Clone, Copy)]
pub struct History {
    last: i16,
    before: i16,
}

/// Decodes one frame, advancing the channel's history.
///
/// # Errors
///
/// Fails when the frame's coefficient index is outside the table.
pub fn decode_frame(
    frame: &[u8; FRAME_BYTES],
    table: &CoefTable,
    history: &mut History,
) -> Result<[i16; FRAME_SAMPLES]> {
    let header = frame[0];
    let index = usize::from(header >> 4);
    let Some([first, second]) = table.pairs.get(index).copied() else {
        bail!("frame names coefficient pair {index}, the table has {PAIRS}");
    };
    let scale = 1_i32 << (header & 0x0f);
    let mut out = [0_i16; FRAME_SAMPLES];
    for (position, sample) in out.iter_mut().enumerate() {
        let byte = frame[1 + position / 2];
        let nibble = if position % 2 == 0 {
            byte >> 4
        } else {
            byte & 0x0f
        };
        let delta = i32::from(sign_extend(nibble)) * scale;
        let predicted = i32::from(first) * i32::from(history.last)
            + i32::from(second) * i32::from(history.before);
        let value = ((delta << 11) + 1024 + predicted) >> 11;
        let clamped = i16::try_from(value.clamp(i32::from(i16::MIN), i32::from(i16::MAX)))
            .unwrap_or_default();
        history.before = history.last;
        history.last = clamped;
        *sample = clamped;
    }
    Ok(out)
}

/// Decodes a stereo stream, frame by frame, into interleaved left/right samples.
///
/// `data` holds one 8-byte frame per channel in turn; `samples` is the length of each channel.
///
/// # Errors
///
/// Fails when the data is shorter than `samples` needs or a frame is invalid.
pub fn decode_stereo(data: &[u8], table: &CoefTable, samples: usize) -> Result<Vec<i16>> {
    let frames = samples.div_ceil(FRAME_SAMPLES);
    let needed = frames * FRAME_BYTES * 2;
    if data.len() < needed {
        bail!(
            "{samples} samples need {needed} bytes, the data has {}",
            data.len()
        );
    }
    let mut out = Vec::with_capacity(frames * FRAME_SAMPLES * 2);
    let mut left = History::default();
    let mut right = History::default();
    let (pairs, _) = data[..needed].as_chunks::<{ FRAME_BYTES * 2 }>();
    for pair in pairs {
        let (left_bytes, right_bytes) = pair.split_at(FRAME_BYTES);
        let left_frame: &[u8; FRAME_BYTES] = left_bytes.try_into()?;
        let right_frame: &[u8; FRAME_BYTES] = right_bytes.try_into()?;
        let left_out = decode_frame(left_frame, table, &mut left)?;
        let right_out = decode_frame(right_frame, table, &mut right)?;
        for (l, r) in left_out.into_iter().zip(right_out) {
            out.push(l);
            out.push(r);
        }
    }
    out.truncate(samples * 2);
    Ok(out)
}

fn sign_extend(nibble: u8) -> i8 {
    // Move the nibble to the top of the byte and shift back, so the sign bit spreads down.
    ((nibble << 4) as i8) >> 4
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A table of our own: pair 0 predicts nothing, pair 1 repeats the last sample, pair 2
    /// repeats the one before it.
    fn test_table() -> CoefTable {
        let mut pairs = [[0_i16; 2]; PAIRS];
        pairs[1] = [2048, 0];
        pairs[2] = [0, 2048];
        CoefTable::new(pairs)
    }

    fn frame(header: u8, nibbles: [u8; 7]) -> [u8; FRAME_BYTES] {
        let mut bytes = [0; FRAME_BYTES];
        bytes[0] = header;
        bytes[1..].copy_from_slice(&nibbles);
        bytes
    }

    #[test]
    fn test_decode_frame_no_prediction_scales_signed_nibbles() {
        let input = frame(0x02, [0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc, 0xde]);
        let out = decode_frame(&input, &test_table(), &mut History::default()).expect("frame");
        let want = [4, 8, 12, 16, 20, 24, 28, -32, -28, -24, -20, -16, -12, -8];
        assert_eq!(out, want);
    }

    #[test]
    fn test_decode_frame_first_coefficient_accumulates_from_history() {
        let mut history = History {
            last: 100,
            before: 0,
        };
        let input = frame(0x10, [0x11; 7]);
        let out = decode_frame(&input, &test_table(), &mut history).expect("frame");
        let want: Vec<i16> = (101..=114).collect();
        assert_eq!(out.to_vec(), want);
        assert_eq!(history.last, 114);
        assert_eq!(history.before, 113);
    }

    #[test]
    fn test_decode_frame_second_coefficient_alternates_the_two_samples() {
        let mut history = History {
            last: 10,
            before: 20,
        };
        let input = frame(0x20, [0; 7]);
        let out = decode_frame(&input, &test_table(), &mut history).expect("frame");
        let want = [20, 10, 20, 10, 20, 10, 20, 10, 20, 10, 20, 10, 20, 10];
        assert_eq!(out, want);
    }

    #[test]
    fn test_decode_frame_overflow_clamps_to_the_i16_range() {
        let mut history = History {
            last: 32760,
            before: 0,
        };
        let input = frame(0x14, [0x70, 0, 0, 0, 0, 0, 0]);
        let out = decode_frame(&input, &test_table(), &mut history).expect("frame");
        assert_eq!(out, [i16::MAX; FRAME_SAMPLES]);
    }

    #[test]
    fn test_decode_frame_negative_overflow_clamps_to_the_i16_range() {
        let mut history = History {
            last: -32760,
            before: 0,
        };
        let input = frame(0x14, [0x80, 0, 0, 0, 0, 0, 0]);
        let out = decode_frame(&input, &test_table(), &mut history).expect("frame");
        assert_eq!(out, [i16::MIN; FRAME_SAMPLES]);
    }

    #[test]
    fn test_decode_frame_index_outside_the_table_is_rejected() {
        let input = frame(0x80, [0; 7]);
        let result = decode_frame(&input, &test_table(), &mut History::default());
        assert!(result.is_err());
    }

    #[test]
    fn test_decode_stereo_interleaves_channels_and_trims_to_length() {
        let mut data = Vec::new();
        data.extend_from_slice(&frame(0x00, [0x11; 7]));
        data.extend_from_slice(&frame(0x01, [0x11; 7]));
        let out = decode_stereo(&data, &test_table(), 10).expect("stream");
        assert_eq!(out.len(), 20);
        for pair in out.as_chunks::<2>().0 {
            assert_eq!(pair, &[1, 2]);
        }
    }

    #[test]
    fn test_decode_stereo_short_data_is_rejected() {
        let data = [0_u8; FRAME_BYTES * 2 - 1];
        assert!(decode_stereo(&data, &test_table(), FRAME_SAMPLES).is_err());
    }

    #[test]
    fn test_coef_table_from_be_bytes_reads_pairs_in_order() {
        let mut bytes = [0_u8; TABLE_BYTES];
        bytes[0..4].copy_from_slice(&[0x01, 0x02, 0xff, 0xfe]);
        bytes[28..32].copy_from_slice(&[0x00, 0x07, 0x80, 0x00]);
        let table = CoefTable::from_be_bytes(&bytes);
        assert_eq!(table.pairs[0], [0x0102, -2]);
        assert_eq!(table.pairs[7], [7, i16::MIN]);
    }

    #[test]
    fn test_coef_table_is_plausible_rejects_a_positive_second_coefficient() {
        let mut pairs = [[1024_i16, -512]; PAIRS];
        assert!(CoefTable::new(pairs).is_plausible());
        pairs[3][1] = 5;
        assert!(!CoefTable::new(pairs).is_plausible());
    }
}
