//! The songs the spike can play and how their media is loaded from the disc.

use anyhow::{Context, Result, bail};
use archive_survey::disc::DataPartition;

use crate::{adpcm, elf, lyse, media};

/// The ELF at the root of the data partition.
const ELF_PATH: &str = "LynWiiRetail.elf";

/// A song and the keys of its media in the shadow archives (from M0.4's song map).
#[derive(Debug)]
pub struct Song {
    pub name: &'static str,
    pub video_key: u32,
    pub music_key: u32,
}

const SONGS: [Song; 2] = [
    Song {
        name: "beatit",
        video_key: 0x2910_4e03,
        music_key: 0x2910_4e54,
    },
    Song {
        name: "anotherpartofme",
        video_key: 0x1fd0_01a0,
        music_key: 0x1fd0_01bc,
    },
];

/// Finds a song by name, ignoring case.
///
/// # Errors
///
/// Fails when the spike does not know the song.
pub fn find(name: &str) -> Result<&'static Song> {
    let found = SONGS
        .iter()
        .find(|song| song.name.eq_ignore_ascii_case(name));
    match found {
        Some(song) => Ok(song),
        None => bail!("unknown song {name}; known: beatit, anotherpartofme"),
    }
}

/// A song's music decoded to interleaved stereo samples.
#[derive(Debug)]
pub struct Music {
    pub samples: Vec<i16>,
    pub sample_rate: u32,
}

impl Music {
    /// Length of the music in seconds.
    pub fn seconds(&self) -> f64 {
        self.samples.len() as f64 / 2.0 / f64::from(self.sample_rate)
    }
}

/// Reads and decodes a song's music, taking the coefficient table from the disc's ELF.
///
/// # Errors
///
/// Fails when a file cannot be read, the sound is not stereo DSP ADPCM, or decoding fails.
pub fn load_music(disc: &mut DataPartition, song: &Song) -> Result<Music> {
    let file = media::read_media(disc, song.music_key)?;
    let info = lyse::parse(&file).context("parsing the music container")?;
    if info.channels != 2 {
        bail!("expected stereo music, found {} channels", info.channels);
    }
    let elf_bytes = disc.read_file(ELF_PATH)?;
    let table = elf::read_coefficients(&elf_bytes)?;
    let data = &file[info.data_offset..info.data_offset + info.data_len];
    let samples = adpcm::decode_stereo(data, &table, usize::try_from(info.samples)?)
        .context("decoding the music")?;
    Ok(Music {
        samples,
        sample_rate: info.sample_rate,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_find_known_song_ignores_case() {
        assert_eq!(find("BeatIt").expect("known").video_key, 0x2910_4e03);
    }

    #[test]
    fn test_find_unknown_song_is_rejected() {
        assert!(find("nope").is_err());
    }

    #[test]
    fn test_load_music_disc_beat_it_matches_the_header() {
        let Some(mut disc) = crate::testing::open_disc() else {
            return;
        };
        let song = find("beatit").expect("known");
        let music = load_music(&mut disc, song).expect("the music decodes");
        assert_eq!(music.sample_rate, 32_000);
        assert_eq!(music.samples.len(), 8_318_671 * 2);
        // A wrong coefficient table turns the signal into full-scale noise.
        let second = &music.samples[64_000..128_000];
        let energy: f64 = second.iter().map(|s| f64::from(*s).powi(2)).sum();
        let rms = (energy / second.len() as f64).sqrt();
        assert!((1_000.0..15_000.0).contains(&rms), "rms {rms}");
    }
}
