//! LyN's `LySE` sound container: a short header, then a RIFF/WAVE with DSP ADPCM data.

use anyhow::{Result, anyhow, bail};

/// Where the RIFF block starts, after the `LySE` header.
const RIFF_OFFSET: usize = 0x14;
/// The format tag of Nintendo DSP ADPCM.
const TAG_DSP_ADPCM: u16 = 0x5050;

/// What a sound file's chunks say about its audio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SoundInfo {
    pub channels: u16,
    pub sample_rate: u32,
    /// Samples in each channel, from the `fact` chunk.
    pub samples: u32,
    /// Where the audio data starts in the file.
    pub data_offset: usize,
    /// Length of the audio data in bytes.
    pub data_len: usize,
}

/// Reads the format, length and data position of a DSP ADPCM sound file.
///
/// # Errors
///
/// Fails when the magic or a chunk is missing, or the codec is not DSP ADPCM.
pub fn parse(bytes: &[u8]) -> Result<SoundInfo> {
    if !bytes.starts_with(b"LySE") {
        bail!("not a LySE file");
    }
    let riff = &bytes[RIFF_OFFSET.min(bytes.len())..];
    if !riff.starts_with(b"RIFF") || riff.get(8..12) != Some(b"WAVE".as_slice()) {
        bail!("no RIFF/WAVE block at {RIFF_OFFSET:#x}");
    }
    let mut format = None;
    let mut samples = None;
    let mut position = RIFF_OFFSET + 12;
    while position + 8 <= bytes.len() {
        let id = &bytes[position..position + 4];
        let len = word(bytes, position + 4)? as usize;
        let body = position + 8;
        match id {
            b"fmt " => format = Some(parse_format(bytes, body)?),
            b"fact" => samples = Some(word(bytes, body)?),
            b"data" => {
                let (tag, channels, sample_rate) =
                    format.ok_or_else(|| anyhow!("data before fmt"))?;
                if tag != TAG_DSP_ADPCM {
                    bail!("format tag {tag:#x} is not DSP ADPCM");
                }
                let samples = samples.ok_or_else(|| anyhow!("data before fact"))?;
                let data_len = len.min(bytes.len() - body);
                return Ok(SoundInfo {
                    channels,
                    sample_rate,
                    samples,
                    data_offset: body,
                    data_len,
                });
            }
            _ => {}
        }
        position = body + len + (len & 1);
    }
    bail!("no data chunk")
}

fn parse_format(bytes: &[u8], body: usize) -> Result<(u16, u16, u32)> {
    let tag = half(bytes, body)?;
    let channels = half(bytes, body + 2)?;
    let sample_rate = word(bytes, body + 4)?;
    Ok((tag, channels, sample_rate))
}

fn half(bytes: &[u8], at: usize) -> Result<u16> {
    match bytes.get(at..at + 2) {
        Some(&[a, b]) => Ok(u16::from_le_bytes([a, b])),
        _ => bail!("truncated at {at:#x}"),
    }
}

fn word(bytes: &[u8], at: usize) -> Result<u32> {
    match bytes.get(at..at + 4) {
        Some(&[a, b, c, d]) => Ok(u32::from_le_bytes([a, b, c, d])),
        _ => bail!("truncated at {at:#x}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(id: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut bytes = id.to_vec();
        bytes.extend_from_slice(&u32::try_from(body.len()).expect("small").to_le_bytes());
        bytes.extend_from_slice(body);
        bytes
    }

    fn fmt_body(tag: u16, channels: u16, rate: u32) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&tag.to_le_bytes());
        body.extend_from_slice(&channels.to_le_bytes());
        body.extend_from_slice(&rate.to_le_bytes());
        body.extend_from_slice(&[0; 10]);
        body
    }

    /// A synthetic file: our own header filler, `fmt `, `fact` and `data` chunks.
    fn sound_file(tag: u16, data: &[u8]) -> Vec<u8> {
        let mut bytes = b"LySE".to_vec();
        bytes.resize(RIFF_OFFSET, 0);
        bytes.extend_from_slice(b"RIFF\0\0\0\0WAVE");
        bytes.extend_from_slice(&chunk(b"fmt ", &fmt_body(tag, 2, 32_000)));
        bytes.extend_from_slice(&chunk(b"fact", &[28, 0, 0, 0]));
        bytes.extend_from_slice(&chunk(b"data", data));
        bytes
    }

    #[test]
    fn test_parse_reads_format_samples_and_data_position() {
        let file = sound_file(TAG_DSP_ADPCM, &[7; 32]);
        let info = parse(&file).expect("parses");
        assert_eq!(info.channels, 2);
        assert_eq!(info.sample_rate, 32_000);
        assert_eq!(info.samples, 28);
        assert_eq!(info.data_len, 32);
        assert_eq!(&file[info.data_offset..], &[7; 32][..]);
    }

    #[test]
    fn test_parse_other_codec_is_rejected() {
        assert!(parse(&sound_file(0x0001, &[0; 8])).is_err());
    }

    #[test]
    fn test_parse_wrong_magic_is_rejected() {
        let mut file = sound_file(TAG_DSP_ADPCM, &[0; 8]);
        file[0] = b'X';
        assert!(parse(&file).is_err());
    }

    #[test]
    fn test_parse_data_longer_than_the_file_is_clamped() {
        let mut file = sound_file(TAG_DSP_ADPCM, &[0; 16]);
        file.truncate(file.len() - 6);
        assert_eq!(parse(&file).expect("parses").data_len, 10);
    }
}
