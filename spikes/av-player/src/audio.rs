//! cpal output of the decoded music, with the playback position exposed as the master clock.

use std::sync::Arc;

use anyhow::{Context, Result, bail};
use cpal::{
    OutputCallbackInfo, SampleFormat, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};

use crate::{clock::SharedClock, resample, song::Music};

const CHANNELS_MIN: u16 = 2;

/// A running output stream and the clock it drives.
pub struct AudioOutput {
    _stream: cpal::Stream,
    pub clock: SharedClock,
    /// The device's rate in frames per second.
    pub rate: u32,
    /// Length of the music in output frames.
    pub total_frames: u64,
}

/// Resamples the music to the default output device's rate and starts playing it.
///
/// # Errors
///
/// Fails when there is no usable output device or the stream cannot be built or started.
pub fn start(music: &Music) -> Result<AudioOutput> {
    let device = cpal::default_host()
        .default_output_device()
        .context("no default audio output device")?;
    let supported = device
        .default_output_config()
        .context("reading the default output config")?;
    if supported.sample_format() != SampleFormat::F32 {
        bail!(
            "the output device uses {:?}, not f32",
            supported.sample_format()
        );
    }
    let config: StreamConfig = supported.into();
    let channels = usize::from(config.channels);
    if config.channels < CHANNELS_MIN {
        bail!("the output device has {} channel(s)", config.channels);
    }
    let rate = config.sample_rate;
    println!(
        "audio: {} channels at {rate} Hz on {}",
        config.channels,
        device
            .description()
            .map_or_else(|_| "an unnamed device".to_owned(), |d| d.to_string())
    );

    let samples = Arc::new(resample::upsample_stereo(
        &music.samples,
        music.sample_rate,
        rate,
    )?);
    let total_frames = (samples.len() / 2) as u64;
    let clock = SharedClock::new(rate);
    let callback_clock = clock.clone();
    let mut position = 0_u64;
    let stream = device
        .build_output_stream(
            config,
            move |data: &mut [f32], info: &OutputCallbackInfo| {
                let timestamp = info.timestamp();
                let latency = timestamp.playback.duration_since(timestamp.callback);
                callback_clock.anchor(position, latency);
                for frame in data.chunks_exact_mut(channels) {
                    let at = usize::try_from(position)
                        .unwrap_or(usize::MAX)
                        .saturating_mul(2);
                    frame.fill(0.0);
                    if let (Some(left), Some(right)) = (samples.get(at), samples.get(at + 1)) {
                        frame[0] = *left;
                        frame[1] = *right;
                    }
                    position += 1;
                }
            },
            |error| eprintln!("audio stream error: {error}"),
            None,
        )
        .context("building the output stream")?;
    stream.play().context("starting the output stream")?;
    Ok(AudioOutput {
        _stream: stream,
        clock,
        rate,
        total_frames,
    })
}
