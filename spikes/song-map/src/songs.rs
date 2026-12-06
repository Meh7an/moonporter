//! Checks that every song has the shape traced for Beat It: a `.wog` whose world references
//! lead to binarized worlds holding one partition and the move classifiers, plus a Bink video
//! and a `LySE` music file in the shadow archives.

use std::io::Write;

use anyhow::{Context, Result};
use archive_survey::{archive::read_at, disc::DataPartition, format::ENTRY_HEADER_LEN};

use crate::{
    binarized::{Segment, scan},
    partition::{self, KIND_EVENT, KIND_LYRIC, KIND_MOVE, KIND_PICTO, Partition},
    store::{Catalog, read_entry},
};

const MAIN_ARCHIVE: &str = "MJ.bf";
const SHADOW_ARCHIVES: [&str; 2] = ["MJ.wii.bik.bf0", "MJ.wii.bik.bf1"];
/// The world group every song level includes.
const COMMON_LEVEL: &str = "_Common_Level.wog";
/// The reference type word of a world (as opposed to a world group).
const WORLD_REFERENCE: u32 = 1;
/// The type name every LiveMove classifier archive carries.
const CLASSIFIER_MARK: &[u8] = b"gaussianXMotionClassifierImpl";
/// Bytes read from the start of a streamed file to describe it.
const MEDIA_HEAD_LEN: usize = 0x60;
/// Worlds are stored in `.bin` files keyed by this prefix and the world key's low 20 bits.
const WORLD_BIN_PREFIX: u32 = 0xfff0_0000;
const LOW_KEY_MASK: u32 = 0x000f_ffff;

/// What one song's worlds hold.
#[derive(Debug, Default)]
struct SongMap {
    song: String,
    worlds: Vec<u32>,
    partitions: Vec<(u32, Partition)>,
    /// Chunks that look like a partition but did not parse, with the reason.
    failures: Vec<String>,
    classifiers: usize,
    video: Option<(u32, String)>,
    music: Option<(u32, String)>,
}

/// Writes one line per song with its worlds, partition, classifiers and media.
///
/// # Errors
///
/// Fails when an archive or entry cannot be read, or the output cannot be written.
pub fn survey_songs(disc: &mut DataPartition, out: &mut impl Write) -> Result<()> {
    let mut songs = map_worlds(disc)?;
    describe_media(disc, &mut songs)?;
    writeln!(
        out,
        "# song, worlds, partition key, name, rate, markers, models (picto/move/event), \
         layers (name:kind:count), lyrics, moves P1, last instance s, classifiers, video, music"
    )?;
    for song in &songs {
        let worlds: Vec<String> = song.worlds.iter().map(|key| format!("{key:08x}")).collect();
        let partitions = if song.partitions.is_empty() {
            format!("-\t-\t-\t-\t-\t-\t-\t-\t{}", song.failures.join(" | "))
        } else {
            song.partitions
                .iter()
                .map(|(key, partition)| describe_partition(*key, partition))
                .collect::<Vec<_>>()
                .join(" | ")
        };
        let media = |value: &Option<(u32, String)>| {
            value
                .as_ref()
                .map_or("-".to_owned(), |(key, text)| format!("{key:08x} {text}"))
        };
        writeln!(
            out,
            "{}\t{}\t{partitions}\t{}\t{}\t{}",
            song.song,
            worlds.join(","),
            song.classifiers,
            media(&song.video),
            media(&song.music)
        )?;
    }
    Ok(())
}

/// Finds every song `.wog`, follows its world references and reads what the worlds hold.
fn map_worlds(disc: &mut DataPartition) -> Result<Vec<SongMap>> {
    let mut file = disc.open_file(MAIN_ARCHIVE)?;
    let catalog = Catalog::read(&mut file)?;
    let common_level = catalog.lookup(COMMON_LEVEL)?.key;
    let wogs: Vec<_> = catalog
        .records()
        .filter(|record| record.name.ends_with(".wog"))
        .cloned()
        .collect();
    let mut songs = Vec::new();
    for record in wogs {
        let entry = read_entry(&mut file, &record)?;
        if !entry
            .references
            .iter()
            .any(|reference| reference.key == common_level)
        {
            continue;
        }
        let song = record.name.trim_end_matches(".wog").to_owned();
        let mut map = SongMap {
            video: catalog
                .by_name(&format!("{song}.bik"))
                .map(|record| (record.key, String::new())),
            music: catalog
                .by_name(&format!("{song}.wav"))
                .map(|record| (record.key, String::new())),
            song,
            ..SongMap::default()
        };
        for reference in &entry.references {
            if reference.word_2 != WORLD_REFERENCE {
                continue;
            }
            map.worlds.push(reference.key);
            let bin_key = WORLD_BIN_PREFIX | (reference.key & LOW_KEY_MASK);
            let Some(bin) = catalog.by_key(bin_key) else {
                continue;
            };
            let world = read_entry(&mut file, bin)?;
            for segment in scan(&world.data) {
                let Segment::Chunk {
                    key,
                    data_offset,
                    len,
                    ..
                } = segment
                else {
                    continue;
                };
                let data = &world.data[data_offset..data_offset + len];
                if contains(data, CLASSIFIER_MARK) {
                    map.classifiers += 1;
                } else if partition::looks_like_partition(data) {
                    match partition::parse(data) {
                        Ok(parsed) => map.partitions.push((key, parsed)),
                        Err(error) => map.failures.push(format!("{key:08x}: {error:#}")),
                    }
                }
            }
        }
        songs.push(map);
    }
    songs.sort_by(|left, right| left.song.cmp(&right.song));
    Ok(songs)
}

/// Reads the head of each song's video and music in the shadow archives.
fn describe_media(disc: &mut DataPartition, songs: &mut [SongMap]) -> Result<()> {
    for archive in SHADOW_ARCHIVES {
        let mut file = disc.open_file(archive)?;
        let catalog = Catalog::read(&mut file)?;
        for song in songs.iter_mut() {
            for (media, describe) in [
                (&mut song.video, describe_bink as fn(&[u8]) -> String),
                (&mut song.music, describe_lyse as fn(&[u8]) -> String),
            ] {
                let Some((key, text)) = media else {
                    continue;
                };
                let Some(record) = catalog.by_key(*key) else {
                    continue;
                };
                let head = read_at(
                    &mut file,
                    record.position + ENTRY_HEADER_LEN as u64,
                    MEDIA_HEAD_LEN,
                )
                .with_context(|| format!("{archive} {key:08x}"))?;
                *text = describe(&head);
            }
        }
    }
    Ok(())
}

fn describe_partition(key: u32, partition: &Partition) -> String {
    let count = |kind| {
        partition
            .models
            .iter()
            .filter(|model| model.kind == kind)
            .count()
    };
    let pictos = count(KIND_PICTO);
    let moves = count(KIND_MOVE);
    let events = count(KIND_EVENT);
    let layers: Vec<String> = partition
        .layers
        .iter()
        .map(|layer| format!("{}:{}:{}", layer.name, layer.kind, layer.instances.len()))
        .collect();
    let lyrics: usize = partition
        .layers
        .iter()
        .filter(|layer| layer.kind == KIND_LYRIC)
        .map(|layer| layer.instances.len())
        .sum();
    let moves_p1 = partition
        .layers
        .iter()
        .find(|layer| layer.kind == KIND_MOVE)
        .map_or(0, |layer| layer.instances.len());
    let last = partition
        .layers
        .iter()
        .flat_map(|layer| &layer.instances)
        .map(|instance| instance.time)
        .fold(0.0_f32, f32::max);
    format!(
        "{key:08x}\t{}\t{}\t{}\t{pictos}/{moves}/{events}\t{}\t{lyrics}\t{moves_p1}\t{last:.1}",
        partition.name,
        partition.sample_rate,
        partition.markers.len(),
        layers.join(",")
    )
}

/// Bink header: frames, size, frame rate, flags, audio tracks.
fn describe_bink(head: &[u8]) -> String {
    let word = |offset| le_u32(head, offset).unwrap_or_default();
    let (frames, numerator, denominator) = (word(0x08), word(0x1c), word(0x20));
    let seconds = if numerator == 0 {
        0.0
    } else {
        f64::from(frames) * f64::from(denominator) / f64::from(numerator)
    };
    format!(
        "{} {}x{} {frames}f {numerator}/{denominator}fps {seconds:.1}s flags {:#x} tracks {}",
        String::from_utf8_lossy(head.get(..4).unwrap_or_default()),
        word(0x14),
        word(0x18),
        word(0x24),
        word(0x28)
    )
}

/// `LySE` music: the RIFF format tag, channels and rate, and the sample count from `fact`.
fn describe_lyse(head: &[u8]) -> String {
    let Some(format) = find(head, b"fmt ") else {
        return "no fmt chunk".to_owned();
    };
    let tag = le_u16(head, format + 8).unwrap_or_default();
    let channels = le_u16(head, format + 10).unwrap_or_default();
    let rate = le_u32(head, format + 12).unwrap_or_default();
    let samples = find(head, b"fact")
        .and_then(|fact| le_u32(head, fact + 8))
        .unwrap_or_default();
    let seconds = if rate == 0 {
        0.0
    } else {
        f64::from(samples) / f64::from(rate)
    };
    format!("tag {tag:#06x} {channels}ch {rate}Hz {samples} samples {seconds:.1}s")
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    find(haystack, needle).is_some()
}

fn le_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    let slice = bytes.get(offset..offset + 2)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn le_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

#[cfg(test)]
mod tests {
    use std::{env, path::Path};

    use super::*;

    /// The songs on the supported disc.
    const SONG_COUNT: usize = 27;

    /// Runs only with `MOONPORTER_DISC` set to the user's own disc image.
    #[test]
    fn test_map_worlds_disc_every_song_has_partition_classifiers_and_media() {
        let Some(disc_path) = env::var_os("MOONPORTER_DISC") else {
            eprintln!("skipped: set MOONPORTER_DISC to the disc image to run this test");
            return;
        };
        let mut disc = DataPartition::open(Path::new(&disc_path)).expect("the disc opens");
        let mut songs = map_worlds(&mut disc).expect("every song world reads");
        describe_media(&mut disc, &mut songs).expect("every song's media reads");
        assert_eq!(songs.len(), SONG_COUNT);
        for song in &songs {
            let name = &song.song;
            assert!(song.failures.is_empty(), "{name}: {:?}", song.failures);
            let [(_, partition)] = song.partitions.as_slice() else {
                panic!("{name}: {} partitions", song.partitions.len());
            };
            assert_eq!(partition.sample_rate, 44_100, "{name}");
            let kinds: Vec<u32> = partition.layers.iter().map(|layer| layer.kind).collect();
            for kind in [KIND_LYRIC, KIND_PICTO, KIND_MOVE, KIND_EVENT] {
                assert!(kinds.contains(&kind), "{name}: no layer of kind {kind}");
            }
            let moves = partition
                .models
                .iter()
                .filter(|model| model.kind == KIND_MOVE)
                .count();
            assert!(
                song.classifiers >= moves,
                "{name}: {} classifiers",
                song.classifiers
            );
            let video = song.video.as_ref().map(|(_, text)| text.as_str());
            assert!(video.is_some_and(|text| text.starts_with("BIKi")), "{name}");
            let music = song.music.as_ref().map(|(_, text)| text.as_str());
            assert!(
                music.is_some_and(|text| text.starts_with("tag 0x5050")),
                "{name}"
            );
        }
    }

    #[test]
    fn test_describe_bink_reads_size_rate_and_length() {
        let mut head = vec![0_u8; MEDIA_HEAD_LEN];
        head[..4].copy_from_slice(b"BIKi");
        head[0x08..0x0c].copy_from_slice(&50_u32.to_le_bytes());
        head[0x14..0x18].copy_from_slice(&640_u32.to_le_bytes());
        head[0x18..0x1c].copy_from_slice(&456_u32.to_le_bytes());
        head[0x1c..0x20].copy_from_slice(&25_u32.to_le_bytes());
        head[0x20..0x24].copy_from_slice(&1_u32.to_le_bytes());
        let text = describe_bink(&head);
        assert!(text.starts_with("BIKi 640x456 50f 25/1fps 2.0s"), "{text}");
    }

    #[test]
    fn test_describe_lyse_reads_format_and_fact() {
        let mut head = b"LySE....RIFF....WAVEfmt ".to_vec();
        head.extend_from_slice(&18_u32.to_le_bytes());
        head.extend_from_slice(&0x5050_u16.to_le_bytes());
        head.extend_from_slice(&2_u16.to_le_bytes());
        head.extend_from_slice(&32_000_u32.to_le_bytes());
        head.extend_from_slice(&[0; 10]);
        head.extend_from_slice(b"fact");
        head.extend_from_slice(&16_u32.to_le_bytes());
        head.extend_from_slice(&64_000_u32.to_le_bytes());
        let text = describe_lyse(&head);
        assert_eq!(text, "tag 0x5050 2ch 32000Hz 64000 samples 2.0s");
    }
}
