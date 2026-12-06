//! Reads a song's dance partition: the chunk that holds its beat markers, move and pictogram
//! models, and timed layers (lyrics, pictograms, moves, events).
//!
//! Layout, in our own words. Words are little-endian u32 or f32; a string is a length word
//! followed by that many bytes, zero-padded.
//! - Word 0: length of the rest of the chunk. Word 1: length of the header from word 1 on.
//!   The header holds a float, the partition name, four words with the sample rate as the
//!   fourth, the score steps (a count, then a name and a threshold each) and two dates.
//! - Then three sections, each starting with its own length (counting the length word):
//!   - markers: a word, the marker count, then per marker the position in samples, the
//!     position in seconds and a name;
//!   - models: the model count, then per model its length, kind and name, then kind-specific
//!     data (pictogram models have none, move models have score parameters);
//!   - layers: the layer count, then per layer its length, kind, instance count and name,
//!     then its instances. Each instance starts with its length, kind and time in seconds.
//! - Record length words can be four bytes short; see `Reader::record`.

use anyhow::{Context, Result, bail, ensure};

/// Layer and instance kinds seen in the partitions.
pub const KIND_LYRIC: u32 = 0;
pub const KIND_PICTO: u32 = 1;
pub const KIND_MOVE: u32 = 2;
pub const KIND_EVENT: u32 = 3;

/// A timed beat or bar marker.
#[derive(Debug, Clone, PartialEq)]
pub struct Marker {
    pub sample: u32,
    pub seconds: f32,
    pub name: String,
}

/// A pictogram, move or event model that instances refer to by index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Model {
    pub kind: u32,
    pub name: String,
}

/// One timed instance of a layer.
#[derive(Debug, Clone, PartialEq)]
pub struct Instance {
    pub kind: u32,
    pub time: f32,
    /// The model index for pictogram, move and event instances.
    pub model: Option<u32>,
    /// The text of a lyric instance.
    pub text: Option<String>,
}

/// A named track of instances.
#[derive(Debug, Clone, PartialEq)]
pub struct Layer {
    pub kind: u32,
    pub name: String,
    pub instances: Vec<Instance>,
}

/// A parsed partition.
#[derive(Debug, Clone, PartialEq)]
pub struct Partition {
    pub name: String,
    pub sample_rate: u32,
    pub score_steps: Vec<(String, u32)>,
    pub markers: Vec<Marker>,
    pub models: Vec<Model>,
    pub layers: Vec<Layer>,
}

/// Whether a chunk's data starts the way a partition does: the rest length, then a header
/// length that leaves room for the three sections.
pub fn looks_like_partition(data: &[u8]) -> bool {
    let mut reader = Reader::new(data);
    match (reader.u32(), reader.u32()) {
        (Ok(rest), Ok(header)) => {
            rest as usize + 4 == data.len() && (0x40..0x200).contains(&header)
        }
        _ => false,
    }
}

/// Parses a partition chunk's data.
///
/// # Errors
///
/// Fails when a length runs past the data or a section does not end where its length says.
pub fn parse(data: &[u8]) -> Result<Partition> {
    let mut reader = Reader::new(data);
    let rest = reader.u32()? as usize;
    ensure!(
        rest + 4 == data.len(),
        "rest length {rest} for {} bytes",
        data.len()
    );
    let header_len = reader.u32()? as usize;
    let markers_at = 4 + header_len;
    reader.f32()?;
    let name = reader.string().context("partition name")?;
    reader.skip(12)?;
    let sample_rate = reader.u32()?;
    reader.skip(4)?;
    let step_count = reader.u32()?;
    let mut score_steps = Vec::new();
    for _ in 0..step_count {
        let step = reader.string().context("score step name")?;
        score_steps.push((step, reader.u32()?));
    }
    ensure!(
        reader.position <= markers_at,
        "header fields run past the header length"
    );

    reader.position = markers_at;
    let (markers, models_at) = reader.section(|reader| {
        reader.skip(4)?;
        let count = reader.u32()?;
        (0..count)
            .map(|_| {
                Ok(Marker {
                    sample: reader.u32()?,
                    seconds: reader.f32()?,
                    name: reader.string()?,
                })
            })
            .collect::<Result<Vec<_>>>()
    })?;

    reader.position = models_at;
    let (models, layers_at) = reader.section(|reader| {
        let count = reader.u32()?;
        (0..count)
            .map(|_| {
                reader.record(|reader| {
                    Ok(Model {
                        kind: reader.u32()?,
                        name: reader.string()?,
                    })
                })
            })
            .collect::<Result<Vec<_>>>()
    })?;

    reader.position = layers_at;
    let (layers, end) = reader.section(|reader| {
        let count = reader.u32()?;
        (0..count)
            .map(|_| reader.record(read_layer))
            .collect::<Result<Vec<_>>>()
    })?;
    ensure!(end <= data.len(), "layer section runs past the chunk");
    Ok(Partition {
        name,
        sample_rate,
        score_steps,
        markers,
        models,
        layers,
    })
}

fn read_layer(reader: &mut Reader<'_>) -> Result<Layer> {
    let kind = reader.u32()?;
    let count = reader.u32()?;
    let name = reader.string().context("layer name")?;
    let instances = (0..count)
        .map(|_| reader.record(read_instance))
        .collect::<Result<Vec<_>>>()
        .with_context(|| format!("layer {name}"))?;
    Ok(Layer {
        kind,
        name,
        instances,
    })
}

fn read_instance(reader: &mut Reader<'_>) -> Result<Instance> {
    let kind = reader.u32()?;
    let time = reader.f32()?;
    let (model, text) = if kind == KIND_LYRIC {
        reader.f32()?;
        (None, Some(reader.string()?))
    } else {
        (Some(reader.u32()?), None)
    };
    Ok(Instance {
        kind,
        time,
        model,
        text,
    })
}

/// Little-endian reads over a byte slice, failing instead of running past its end.
struct Reader<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, position: 0 }
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8]> {
        let end = self.position + len;
        let Some(bytes) = self.bytes.get(self.position..end) else {
            bail!(
                "{len} bytes at {:#x} run past {:#x}",
                self.position,
                self.bytes.len()
            );
        };
        self.position = end;
        Ok(bytes)
    }

    fn skip(&mut self, len: usize) -> Result<()> {
        self.take(len).map(|_| ())
    }

    fn u32(&mut self) -> Result<u32> {
        let bytes = self.take(4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn f32(&mut self) -> Result<f32> {
        self.u32().map(f32::from_bits)
    }

    /// A length word, then that many bytes holding zero-terminated text.
    fn string(&mut self) -> Result<String> {
        let len = self.u32()? as usize;
        let bytes = self.take(len)?;
        let end = bytes.iter().position(|&byte| byte == 0).unwrap_or(len);
        Ok(String::from_utf8_lossy(&bytes[..end]).into_owned())
    }

    /// Reads a length-prefixed section and returns its value and the position after it.
    fn section<T>(&mut self, read: impl FnOnce(&mut Self) -> Result<T>) -> Result<(T, usize)> {
        let start = self.position;
        let len = self.u32()? as usize;
        let value = read(self).with_context(|| format!("section at {start:#x}"))?;
        let end = start + len;
        ensure!(
            self.position <= end,
            "section at {start:#x} of {len} bytes was read to {:#x}",
            self.position
        );
        Ok((value, end))
    }

    /// Reads a length-prefixed record, then moves to its end, skipping fields not read.
    ///
    /// The authoring tool sized records as if each string took its text length rounded up to
    /// four, but stored the terminator too, so a record whose string length is a multiple of
    /// four runs four bytes past its length word. The record therefore ends at whichever comes
    /// later: the end of the fields read or the end the length word gives.
    fn record<T>(&mut self, read: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let start = self.position;
        let len = self.u32()? as usize;
        let value = read(self).with_context(|| format!("record at {start:#x}"))?;
        let end = self.position.max(start + len);
        ensure!(
            end <= self.bytes.len(),
            "record at {start:#x} ends past the data"
        );
        self.position = end;
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds byte strings the way the partition stores them.
    #[derive(Default)]
    struct Writer {
        bytes: Vec<u8>,
    }

    impl Writer {
        fn u32(&mut self, value: u32) -> &mut Self {
            self.bytes.extend_from_slice(&value.to_le_bytes());
            self
        }

        fn f32(&mut self, value: f32) -> &mut Self {
            self.u32(value.to_bits())
        }

        fn string(&mut self, text: &str) -> &mut Self {
            let padded = (text.len() + 1).next_multiple_of(4);
            self.u32(u32::try_from(padded).unwrap_or(0));
            self.bytes.extend_from_slice(text.as_bytes());
            self.bytes.resize(self.bytes.len() + padded - text.len(), 0);
            self
        }

        /// Wraps `body` in a length word that counts itself.
        fn sized(&mut self, body: &Writer) -> &mut Self {
            self.u32(u32::try_from(body.bytes.len() + 4).unwrap_or(0));
            self.bytes.extend_from_slice(&body.bytes);
            self
        }
    }

    fn synthetic_partition() -> Vec<u8> {
        let mut header = Writer::default();
        header
            .f32(6.0)
            .string("Song")
            .u32(4)
            .u32(1)
            .u32(0)
            .u32(44_100)
            .u32(0);
        header.u32(2).string("X").u32(1).string("Perfect").u32(100);
        header.bytes.resize(header.bytes.len() + 32, 0);

        let mut markers = Writer::default();
        markers.u32(1).u32(2);
        markers.u32(0).f32(0.0).string("b001");
        markers.u32(22_050).f32(0.5).string("b002");

        let mut picto = Writer::default();
        picto.u32(KIND_PICTO).string("Wave");
        let mut mv = Writer::default();
        mv.u32(KIND_MOVE).string("Wave").f32(1.0).f32(0.5);
        let mut models = Writer::default();
        models.u32(2).sized(&picto).sized(&mv);

        let mut lyric = Writer::default();
        lyric.u32(KIND_LYRIC).f32(1.5).f32(0.75).string("la la");
        let mut lyrics = Writer::default();
        lyrics.u32(KIND_LYRIC).u32(1).string("Lyrics").sized(&lyric);
        let mut step = Writer::default();
        step.u32(KIND_MOVE).f32(2.0).u32(1).f32(0.85).u32(0);
        let mut moves = Writer::default();
        moves.u32(KIND_MOVE).u32(1).string("Moves1").sized(&step);
        let mut layers = Writer::default();
        layers.u32(2).sized(&lyrics).sized(&moves);

        let mut after_rest = Writer::default();
        after_rest
            .sized(&header)
            .sized(&markers)
            .sized(&models)
            .sized(&layers);
        let mut data = Writer::default();
        data.u32(u32::try_from(after_rest.bytes.len()).unwrap_or(0));
        data.bytes.extend_from_slice(&after_rest.bytes);
        data.bytes
    }

    #[test]
    fn test_parse_synthetic_partition_reads_every_section() {
        let data = synthetic_partition();
        assert!(looks_like_partition(&data));
        let partition = parse(&data).expect("the synthetic partition parses");
        assert_eq!(partition.name, "Song");
        assert_eq!(partition.sample_rate, 44_100);
        assert_eq!(
            partition.score_steps,
            [("X".to_owned(), 1), ("Perfect".to_owned(), 100)]
        );
        assert_eq!(partition.markers.len(), 2);
        assert_eq!(partition.markers[1].sample, 22_050);
        assert_eq!(
            partition.models,
            [
                Model {
                    kind: KIND_PICTO,
                    name: "Wave".to_owned()
                },
                Model {
                    kind: KIND_MOVE,
                    name: "Wave".to_owned()
                },
            ]
        );
        assert_eq!(partition.layers.len(), 2);
        assert_eq!(
            partition.layers[0].instances[0].text.as_deref(),
            Some("la la")
        );
        assert_eq!(partition.layers[1].instances[0].model, Some(1));
        assert!((partition.layers[1].instances[0].time - 2.0).abs() < f32::EPSILON);
    }

    #[test]
    fn test_record_short_length_word_still_reads_whole_string() {
        let mut bytes = Writer::default();
        bytes.u32(16).u32(KIND_PICTO).string("Tape").u32(0xab);
        let mut reader = Reader::new(&bytes.bytes);
        let model = reader
            .record(|reader| {
                Ok(Model {
                    kind: reader.u32()?,
                    name: reader.string()?,
                })
            })
            .expect("the record reads");
        assert_eq!(model.name, "Tape");
        assert_eq!(reader.u32().ok(), Some(0xab));
    }

    #[test]
    fn test_parse_truncated_partition_fails() {
        let mut data = synthetic_partition();
        data.truncate(data.len() - 8);
        assert!(parse(&data).is_err());
    }

    #[test]
    fn test_looks_like_partition_rejects_other_chunks() {
        assert!(!looks_like_partition(&[
            0x30, 0x03, 0, 0, 0xde, 0xc0, 0xde, 0xc0
        ]));
        assert!(!looks_like_partition(&[1, 2]));
    }
}
