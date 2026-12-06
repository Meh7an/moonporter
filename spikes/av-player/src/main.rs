// Without the player feature only the music report is built, so the player's helpers look unused.
#![cfg_attr(not(feature = "player"), allow(dead_code))]

mod adpcm;
#[cfg(feature = "player")]
mod audio;
#[cfg(feature = "player")]
mod bink;
mod clock;
mod elf;
mod lyse;
mod media;
#[cfg(feature = "player")]
mod player;
#[cfg(feature = "player")]
mod probe;
#[cfg(feature = "player")]
mod render;
mod resample;
mod song;
#[cfg(test)]
mod testing;
mod timing;

use std::{env, path::PathBuf, time::Instant};

use anyhow::{Context, Result, bail};
use archive_survey::disc::DataPartition;

use crate::song::Song;

const USAGE: &str = "usage: av-player music|probe|play <disc> [song] [options]\n\
    music: decode the song's music and print its level\n\
    probe [frames]: decode the first frames of the video (needs --features player)\n\
    play [--offset-ms N] [--seconds N] [--report FILE]: play the song (needs --features player)";
const DEFAULT_PROBE_FRAMES: usize = 250;

fn main() -> Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    let (command, rest) = args.split_first().context(USAGE)?;
    let disc_path = rest.first().context(USAGE)?;
    let song = song::find(rest.get(1).map_or("beatit", String::as_str))?;
    let mut disc = DataPartition::open(&PathBuf::from(disc_path))?;
    match command.as_str() {
        "music" => report_music(&mut disc, song),
        #[cfg(feature = "player")]
        "probe" => {
            ffmpeg_next::init().context("initialising FFmpeg")?;
            let frames = match rest.get(2) {
                Some(text) => text.parse().context("frame count")?,
                None => DEFAULT_PROBE_FRAMES,
            };
            probe::probe(&mut disc, song, frames)
        }
        #[cfg(feature = "player")]
        "play" => {
            ffmpeg_next::init().context("initialising FFmpeg")?;
            let extra = rest.get(2..).unwrap_or_default();
            player::play(&mut disc, song, &parse_options(extra)?)
        }
        _ => bail!(USAGE),
    }
}

/// Decodes a song's music and reports its length and level, to judge the table and decoder.
fn report_music(disc: &mut DataPartition, song: &Song) -> Result<()> {
    let started = Instant::now();
    let music = song::load_music(disc, song)?;
    println!(
        "decoded {} samples ({:.2} s at {} Hz) in {:.2?}",
        music.samples.len() / 2,
        music.seconds(),
        music.sample_rate,
        started.elapsed()
    );
    let peak = music
        .samples
        .iter()
        .map(|sample| i32::from(*sample).abs())
        .max()
        .unwrap_or(0);
    let clipped = music
        .samples
        .iter()
        .filter(|sample| sample.unsigned_abs() >= 32_767)
        .count();
    println!("peak {peak}, clipped samples {clipped}");
    let second = usize::try_from(music.sample_rate)? * 2;
    for (index, window) in music.samples.chunks(second).take(8).enumerate() {
        let energy: f64 = window.iter().map(|s| f64::from(*s).powi(2)).sum();
        let rms = (energy / window.len() as f64).sqrt();
        println!("  second {index}: rms {rms:.0}");
    }
    Ok(())
}

#[cfg(feature = "player")]
fn parse_options(args: &[String]) -> Result<player::Options> {
    let mut options = player::Options::default();
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        let value = args
            .next()
            .with_context(|| format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--offset-ms" => {
                options.video_offset_seconds = value.parse::<f64>().context("offset")? / 1000.0;
            }
            "--seconds" => options.seconds = Some(value.parse().context("seconds")?),
            "--report" => options.report = Some(PathBuf::from(value)),
            other => bail!("unknown option {other}"),
        }
    }
    Ok(options)
}
