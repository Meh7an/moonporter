//! Wire format v0 of the MoonPorter phone link.
//!
//! The Kotlin client (`android/app/.../wire/Wire.kt`) implements the same format, and both sides
//! run the same test vectors (`vectors/wire-v0.txt`). Every packet is one UDP datagram,
//! little-endian, with a 12-byte header: `magic "MP" (2) | version (1) | kind (1) | session u32 |
//! seq u32`.
//!
//! Bodies, by kind:
//! - 1 Hello (phone to PC): `code u32 | name_len u8 | name utf-8` (name at most 32 bytes).
//! - 2 Welcome (PC to phone): `accepted u8` (0 or 1); the header session is the one the PC
//!   assigned.
//! - 3 Samples (phone to PC): `sent_ns u64 | count u8 | count x sample`, count at most 50. A
//!   sample is `sensor u8 | timestamp_ns u64 | x f32 | y f32 | z f32` (21 bytes). Sensor 0 is the
//!   accelerometer in m/s^2 with gravity, sensor 1 the gyroscope in rad/s, both in the Android
//!   device frame. Timestamps and `sent_ns` are the phone's elapsed-realtime clock in nanoseconds.
//! - 4 Ping (PC to phone): `id u32 | pc_ns u64`.
//! - 5 Pong (phone to PC): `id u32 | pc_ns u64 (echoed) | phone_ns u64`.
//! - 6 Bye (either way): no body.
//!
//! The session is 0 until the PC assigns one in Welcome. Seq counts per sender and wraps.

use thiserror::Error;

/// The only wire version this crate speaks.
pub const VERSION: u8 = 0;
/// Size of the header every packet starts with.
pub const HEADER_LEN: usize = 12;
/// Size of one encoded sample.
pub const SAMPLE_LEN: usize = 21;
/// Most samples one Samples packet may carry; keeps a packet far below a 1500-byte MTU.
pub const MAX_SAMPLES_PER_PACKET: usize = 50;
/// Longest device name a Hello may carry, in UTF-8 bytes.
pub const MAX_NAME_BYTES: usize = 32;

const MAGIC: [u8; 2] = *b"MP";
const KIND_HELLO: u8 = 1;
const KIND_WELCOME: u8 = 2;
const KIND_SAMPLES: u8 = 3;
const KIND_PING: u8 = 4;
const KIND_PONG: u8 = 5;
const KIND_BYE: u8 = 6;

/// A sensor the phone streams.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sensor {
    /// Accelerometer in m/s^2, gravity included.
    Accelerometer,
    /// Gyroscope in rad/s.
    Gyroscope,
}

impl Sensor {
    fn id(self) -> u8 {
        match self {
            Sensor::Accelerometer => 0,
            Sensor::Gyroscope => 1,
        }
    }

    fn from_id(id: u8) -> Option<Sensor> {
        match id {
            0 => Some(Sensor::Accelerometer),
            1 => Some(Sensor::Gyroscope),
            _ => None,
        }
    }
}

/// One sensor reading with the phone's own timestamp.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample {
    pub sensor: Sensor,
    pub timestamp_ns: u64,
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

/// The kind-specific part of a packet.
#[derive(Debug, Clone, PartialEq)]
pub enum Body {
    Hello { code: u32, name: String },
    Welcome { accepted: bool },
    Samples { sent_ns: u64, samples: Vec<Sample> },
    Ping { id: u32, pc_ns: u64 },
    Pong { id: u32, pc_ns: u64, phone_ns: u64 },
    Bye,
}

/// One decoded datagram.
#[derive(Debug, Clone, PartialEq)]
pub struct Packet {
    pub session: u32,
    pub seq: u32,
    pub body: Body,
}

/// Why a datagram or a packet to encode is rejected.
///
/// [`WireError::vector_name`] gives the name used in the error column of the test vectors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum WireError {
    #[error("datagram ends before the packet does")]
    Truncated,
    #[error("magic bytes are not \"MP\"")]
    BadMagic,
    #[error("unsupported wire version {found}")]
    BadVersion { found: u8 },
    #[error("unknown packet kind {kind}")]
    UnknownKind { kind: u8 },
    #[error("{extra} bytes after the end of the packet")]
    TrailingBytes { extra: usize },
    #[error("sample count {count} is above the limit of {MAX_SAMPLES_PER_PACKET}")]
    BadCount { count: usize },
    #[error("unknown sensor id {id}")]
    BadSensor { id: u8 },
    #[error("device name is too long or not UTF-8")]
    BadName,
    #[error("flag byte {value} is neither 0 nor 1")]
    BadFlag { value: u8 },
}

impl WireError {
    /// The name this error has in the test vectors.
    pub fn vector_name(&self) -> &'static str {
        match self {
            WireError::Truncated => "truncated",
            WireError::BadMagic => "bad_magic",
            WireError::BadVersion { .. } => "bad_version",
            WireError::UnknownKind { .. } => "unknown_kind",
            WireError::TrailingBytes { .. } => "trailing_bytes",
            WireError::BadCount { .. } => "bad_count",
            WireError::BadSensor { .. } => "bad_sensor",
            WireError::BadName => "bad_name",
            WireError::BadFlag { .. } => "bad_flag",
        }
    }
}

impl Body {
    fn kind(&self) -> u8 {
        match self {
            Body::Hello { .. } => KIND_HELLO,
            Body::Welcome { .. } => KIND_WELCOME,
            Body::Samples { .. } => KIND_SAMPLES,
            Body::Ping { .. } => KIND_PING,
            Body::Pong { .. } => KIND_PONG,
            Body::Bye => KIND_BYE,
        }
    }
}

impl Packet {
    /// Encodes the packet into one datagram payload.
    ///
    /// # Errors
    /// Returns [`WireError::BadName`] for a Hello name above 32 bytes and
    /// [`WireError::BadCount`] for more than 50 samples.
    pub fn encode(&self) -> Result<Vec<u8>, WireError> {
        let mut out = Vec::with_capacity(HEADER_LEN + 20);
        out.extend_from_slice(&MAGIC);
        out.push(VERSION);
        out.push(self.body.kind());
        out.extend_from_slice(&self.session.to_le_bytes());
        out.extend_from_slice(&self.seq.to_le_bytes());
        match &self.body {
            Body::Hello { code, name } => {
                let name = name.as_bytes();
                let len = u8::try_from(name.len())
                    .ok()
                    .filter(|len| usize::from(*len) <= MAX_NAME_BYTES)
                    .ok_or(WireError::BadName)?;
                out.extend_from_slice(&code.to_le_bytes());
                out.push(len);
                out.extend_from_slice(name);
            }
            Body::Welcome { accepted } => out.push(u8::from(*accepted)),
            Body::Samples { sent_ns, samples } => {
                let count = u8::try_from(samples.len())
                    .ok()
                    .filter(|count| usize::from(*count) <= MAX_SAMPLES_PER_PACKET)
                    .ok_or(WireError::BadCount {
                        count: samples.len(),
                    })?;
                out.extend_from_slice(&sent_ns.to_le_bytes());
                out.push(count);
                for sample in samples {
                    out.push(sample.sensor.id());
                    out.extend_from_slice(&sample.timestamp_ns.to_le_bytes());
                    out.extend_from_slice(&sample.x.to_le_bytes());
                    out.extend_from_slice(&sample.y.to_le_bytes());
                    out.extend_from_slice(&sample.z.to_le_bytes());
                }
            }
            Body::Ping { id, pc_ns } => {
                out.extend_from_slice(&id.to_le_bytes());
                out.extend_from_slice(&pc_ns.to_le_bytes());
            }
            Body::Pong {
                id,
                pc_ns,
                phone_ns,
            } => {
                out.extend_from_slice(&id.to_le_bytes());
                out.extend_from_slice(&pc_ns.to_le_bytes());
                out.extend_from_slice(&phone_ns.to_le_bytes());
            }
            Body::Bye => {}
        }
        Ok(out)
    }

    /// Decodes one datagram payload.
    ///
    /// # Errors
    /// Returns the [`WireError`] that says why the datagram is not a valid v0 packet.
    pub fn decode(bytes: &[u8]) -> Result<Packet, WireError> {
        if bytes.len() < HEADER_LEN {
            return Err(WireError::Truncated);
        }
        let mut reader = Reader { bytes, pos: 0 };
        if reader.array::<2>()? != MAGIC {
            return Err(WireError::BadMagic);
        }
        let version = reader.u8()?;
        if version != VERSION {
            return Err(WireError::BadVersion { found: version });
        }
        let kind = reader.u8()?;
        let session = reader.u32()?;
        let seq = reader.u32()?;
        let body = match kind {
            KIND_HELLO => decode_hello(&mut reader)?,
            KIND_WELCOME => decode_welcome(&mut reader)?,
            KIND_SAMPLES => decode_samples(&mut reader)?,
            KIND_PING => Body::Ping {
                id: reader.u32()?,
                pc_ns: reader.u64()?,
            },
            KIND_PONG => Body::Pong {
                id: reader.u32()?,
                pc_ns: reader.u64()?,
                phone_ns: reader.u64()?,
            },
            KIND_BYE => Body::Bye,
            kind => return Err(WireError::UnknownKind { kind }),
        };
        match reader.remaining() {
            0 => Ok(Packet { session, seq, body }),
            extra => Err(WireError::TrailingBytes { extra }),
        }
    }
}

fn decode_hello(reader: &mut Reader) -> Result<Body, WireError> {
    let code = reader.u32()?;
    let len = usize::from(reader.u8()?);
    if len > MAX_NAME_BYTES {
        return Err(WireError::BadName);
    }
    let name = std::str::from_utf8(reader.take(len)?).map_err(|_| WireError::BadName)?;
    Ok(Body::Hello {
        code,
        name: name.to_owned(),
    })
}

fn decode_welcome(reader: &mut Reader) -> Result<Body, WireError> {
    match reader.u8()? {
        0 => Ok(Body::Welcome { accepted: false }),
        1 => Ok(Body::Welcome { accepted: true }),
        value => Err(WireError::BadFlag { value }),
    }
}

fn decode_samples(reader: &mut Reader) -> Result<Body, WireError> {
    let sent_ns = reader.u64()?;
    let count = usize::from(reader.u8()?);
    if count > MAX_SAMPLES_PER_PACKET {
        return Err(WireError::BadCount { count });
    }
    let mut samples = Vec::with_capacity(count);
    for _ in 0..count {
        let id = reader.u8()?;
        let sensor = Sensor::from_id(id).ok_or(WireError::BadSensor { id })?;
        samples.push(Sample {
            sensor,
            timestamp_ns: reader.u64()?,
            x: reader.f32()?,
            y: reader.f32()?,
            z: reader.f32()?,
        });
    }
    Ok(Body::Samples { sent_ns, samples })
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn remaining(&self) -> usize {
        self.bytes.len() - self.pos
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8], WireError> {
        let end = self.pos.checked_add(len).ok_or(WireError::Truncated)?;
        let slice = self.bytes.get(self.pos..end).ok_or(WireError::Truncated)?;
        self.pos = end;
        Ok(slice)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], WireError> {
        self.take(N)?.try_into().map_err(|_| WireError::Truncated)
    }

    fn u8(&mut self) -> Result<u8, WireError> {
        Ok(u8::from_le_bytes(self.array()?))
    }

    fn u32(&mut self) -> Result<u32, WireError> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    fn u64(&mut self) -> Result<u64, WireError> {
        Ok(u64::from_le_bytes(self.array()?))
    }

    fn f32(&mut self) -> Result<f32, WireError> {
        Ok(f32::from_le_bytes(self.array()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VECTORS: &str = include_str!("../vectors/wire-v0.txt");

    fn hex_to_bytes(hex: &str) -> Vec<u8> {
        let digits: Vec<u8> = hex
            .bytes()
            .filter(|byte| !byte.is_ascii_whitespace())
            .collect();
        digits
            .chunks(2)
            .map(|pair| {
                let text = std::str::from_utf8(pair).expect("vector hex is ASCII");
                u8::from_str_radix(text, 16).expect("vector hex digits are valid")
            })
            .collect()
    }

    fn sample(sensor: Sensor, timestamp_ns: u64, x: f32, y: f32, z: f32) -> Sample {
        Sample {
            sensor,
            timestamp_ns,
            x,
            y,
            z,
        }
    }

    fn expected(name: &str) -> Packet {
        let (session, seq, body) = match name {
            "hello" => (
                0,
                1,
                Body::Hello {
                    code: 123_456,
                    name: "Test".to_owned(),
                },
            ),
            "welcome_accepted" => (0xA1B2_C3D4, 7, Body::Welcome { accepted: true }),
            "welcome_rejected" => (0, 0, Body::Welcome { accepted: false }),
            "samples" => (
                0xA1B2_C3D4,
                0x0001_0203,
                Body::Samples {
                    sent_ns: 1_000_000_000,
                    samples: vec![
                        sample(Sensor::Accelerometer, 999_000_000, 0.0, 0.0, 9.5),
                        sample(Sensor::Gyroscope, 999_500_000, 1.5, -2.0, 0.25),
                    ],
                },
            ),
            "samples_empty" => (
                1,
                0,
                Body::Samples {
                    sent_ns: 0,
                    samples: Vec::new(),
                },
            ),
            "ping" => (
                0xA1B2_C3D4,
                8,
                Body::Ping {
                    id: 5,
                    pc_ns: 2_000_000_000,
                },
            ),
            "pong" => (
                0xA1B2_C3D4,
                9,
                Body::Pong {
                    id: 5,
                    pc_ns: 2_000_000_000,
                    phone_ns: 5_000_000_000,
                },
            ),
            "bye" => (0xA1B2_C3D4, 10, Body::Bye),
            other => panic!("vector {other} has no expected packet in the test"),
        };
        Packet { session, seq, body }
    }

    fn vector_lines() -> impl Iterator<Item = Vec<&'static str>> {
        VECTORS
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .map(|line| line.split('|').map(str::trim).collect())
    }

    #[test]
    fn test_vectors_valid_decode_and_encode_to_expected_packets() {
        let mut checked = 0;
        for fields in vector_lines().filter(|fields| fields[0] == "ok") {
            let bytes = hex_to_bytes(fields[2]);
            let packet = expected(fields[1]);
            assert_eq!(
                Packet::decode(&bytes),
                Ok(packet.clone()),
                "decode {}",
                fields[1]
            );
            assert_eq!(packet.encode(), Ok(bytes), "encode {}", fields[1]);
            checked += 1;
        }
        assert_eq!(checked, 8);
    }

    #[test]
    fn test_vectors_invalid_are_rejected_with_the_named_error() {
        let mut checked = 0;
        for fields in vector_lines().filter(|fields| fields[0] == "err") {
            let bytes = hex_to_bytes(fields[3]);
            let error = Packet::decode(&bytes).expect_err(fields[2]);
            assert_eq!(error.vector_name(), fields[1], "vector {}", fields[2]);
            checked += 1;
        }
        assert_eq!(checked, 12);
    }

    #[test]
    fn test_encode_name_over_limit_returns_bad_name() {
        let packet = Packet {
            session: 0,
            seq: 0,
            body: Body::Hello {
                code: 1,
                name: "x".repeat(MAX_NAME_BYTES + 1),
            },
        };
        assert_eq!(packet.encode(), Err(WireError::BadName));
    }

    #[test]
    fn test_encode_too_many_samples_returns_bad_count() {
        let samples = vec![sample(Sensor::Gyroscope, 1, 0.0, 0.0, 0.0); MAX_SAMPLES_PER_PACKET + 1];
        let packet = Packet {
            session: 0,
            seq: 0,
            body: Body::Samples {
                sent_ns: 0,
                samples,
            },
        };
        assert!(matches!(
            packet.encode(),
            Err(WireError::BadCount { count: 51 })
        ));
    }

    #[test]
    fn test_roundtrip_full_samples_packet_fits_one_mtu() {
        let samples =
            vec![sample(Sensor::Accelerometer, 42, 1.0, 2.0, 3.0); MAX_SAMPLES_PER_PACKET];
        let packet = Packet {
            session: 9,
            seq: u32::MAX,
            body: Body::Samples {
                sent_ns: 7,
                samples,
            },
        };
        let bytes = packet.encode().expect("a full packet encodes");
        assert_eq!(
            bytes.len(),
            HEADER_LEN + 9 + MAX_SAMPLES_PER_PACKET * SAMPLE_LEN
        );
        assert!(bytes.len() < 1400);
        assert_eq!(Packet::decode(&bytes), Ok(packet));
    }
}
