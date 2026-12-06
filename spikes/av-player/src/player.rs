//! The throwaway player: an SDL3 window, wgpu video and cpal music, with the audio clock as master.

use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use archive_survey::disc::DataPartition;
use ffmpeg_next::frame;
use sdl3::{event::Event, keyboard::Keycode};

use crate::{
    audio,
    bink::BinkStream,
    media,
    render::Renderer,
    song::{self, Song},
    timing::{Series, frame_for_time},
};

const WINDOW_SIZE: (u32, u32) = (1280, 720);
/// How long the music may run past its end before the player stops by itself.
const END_GRACE_SECONDS: f64 = 0.25;
/// One 25 fps frame, the budget the decode time and the final drift are judged against.
const FRAME_BUDGET_MS: f64 = 40.0;
const TAIL_SECONDS: f64 = 10.0;
const PROGRESS_SECONDS: f64 = 30.0;

/// What the command line asked for.
#[derive(Debug, Default)]
pub struct Options {
    /// Where the video's first frame sits relative to the music's first sample.
    pub video_offset_seconds: f64,
    /// Stop after this much music, instead of playing the whole song.
    pub seconds: Option<f64>,
    /// A file that also receives the summary.
    pub report: Option<PathBuf>,
}

/// Plays one song until the music ends, the window closes or Escape is pressed.
///
/// # Errors
///
/// Fails when media cannot be loaded or a device, window or surface cannot be set up.
pub fn play(disc: &mut DataPartition, song: &Song, options: &Options) -> Result<()> {
    let video_bytes = media::read_media(disc, song.video_key)?;
    let music = song::load_music(disc, song)?;
    let mut stream = BinkStream::open(video_bytes)?;
    let rate = stream.frame_rate();
    let fps = f64::from(rate.numerator()) / f64::from(rate.denominator());

    let sdl = sdl3::init().context("starting SDL")?;
    let video = sdl.video().context("starting SDL video")?;
    let window = video
        .window("MoonPorter A/V spike", WINDOW_SIZE.0, WINDOW_SIZE.1)
        .resizable()
        .build()
        .context("creating the window")?;
    let mut renderer = Renderer::new(&window, (stream.width(), stream.height()))?;
    let mut pump = sdl.event_pump().context("starting the event pump")?;

    let mut frame = frame::Video::empty();
    anyhow::ensure!(stream.next_frame(&mut frame)?, "the video has no frames");
    renderer.upload(&frame)?;
    renderer.draw()?;
    let audio = audio::start(&music)?;
    let music_seconds = audio.total_frames as f64 / f64::from(audio.rate);
    let stop_at = options
        .seconds
        .map_or(music_seconds, |s| s.min(music_seconds));
    println!(
        "playing {} (video offset {:.0} ms)",
        song.name,
        options.video_offset_seconds * 1000.0
    );

    let mut stats = Stats::default();
    let mut shown = 0_u64;
    let mut decoded = 1_u64;
    let mut video_ended = false;
    let mut next_progress = PROGRESS_SECONDS;
    'run: loop {
        for event in pump.poll_iter() {
            match event {
                Event::Quit { .. }
                | Event::KeyDown {
                    keycode: Some(Keycode::Escape),
                    ..
                } => break 'run,
                _ => {}
            }
        }
        let (width, height) = window.size_in_pixels();
        renderer.resize(width, height);

        let Some(position) = audio.clock.position() else {
            renderer.draw()?;
            continue;
        };
        stats.note_clock(position, audio.clock.now());
        let target = frame_for_time(position, options.video_offset_seconds, fps);
        if target > shown && !video_ended {
            let first_new = decoded;
            while decoded <= target {
                let tick = Instant::now();
                if !stream.next_frame(&mut frame)? {
                    video_ended = true;
                    stats.video_frames = Some(decoded);
                    break;
                }
                stats.decode.push(millis(tick.elapsed()));
                decoded += 1;
            }
            if decoded > first_new {
                let tick = Instant::now();
                renderer.upload(&frame)?;
                stats.upload.push(millis(tick.elapsed()));
                stats.dropped += decoded - first_new - 1;
                shown = decoded - 1;
            }
        } else {
            stats.repeated += 1;
        }

        if !video_ended && let Some(now) = audio.clock.position() {
            let lag = (now - options.video_offset_seconds - shown as f64 / fps) * 1000.0;
            stats.lag.push(lag);
        }
        let tick = Instant::now();
        renderer.draw()?;
        stats.draw.push(millis(tick.elapsed()));
        stats.presents += 1;
        if position >= next_progress {
            next_progress += PROGRESS_SECONDS;
            println!(
                "  {position:.0} s: frame {shown}, {} dropped, audio clock {:+.1} ms against \
                 the system clock",
                stats.dropped,
                stats.clock_slip_ms().unwrap_or_default()
            );
        }
        if position >= stop_at + END_GRACE_SECONDS {
            break;
        }
    }
    let lines = stats.report(fps);
    for line in &lines {
        println!("{line}");
    }
    if let Some(path) = &options.report {
        fs::write(path, lines.join("\n") + "\n")
            .with_context(|| format!("writing {}", path.display()))?;
    }
    Ok(())
}

fn millis(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

/// Everything the run measures.
#[derive(Debug, Default)]
struct Stats {
    decode: Series,
    upload: Series,
    draw: Series,
    lag: Series,
    presents: u64,
    dropped: u64,
    repeated: u64,
    /// Frames the video holds, once its end was reached.
    video_frames: Option<u64>,
    /// The first and the latest pair of (audio position, wall time), in seconds.
    first_clock: Option<(f64, f64)>,
    last_clock: Option<(f64, f64)>,
}

impl Stats {
    fn note_clock(&mut self, audio: f64, wall: f64) {
        self.first_clock.get_or_insert((audio, wall));
        self.last_clock = Some((audio, wall));
    }

    /// How far the audio device's clock moved against the system clock over the run, in ms.
    /// A video paced by the system clock would have drifted by this much.
    fn clock_slip_ms(&self) -> Option<f64> {
        let ((audio_a, wall_a), (audio_b, wall_b)) = (self.first_clock?, self.last_clock?);
        Some(((audio_b - audio_a) - (wall_b - wall_a)) * 1000.0)
    }

    fn report(&self, fps: f64) -> Vec<String> {
        let mut lines = vec!["--- A/V spike summary ---".to_owned()];
        lines.push(format!(
            "presents {}, frames dropped {}, repeated {}, video ended at frame {:?}",
            self.presents, self.dropped, self.repeated, self.video_frames
        ));
        lines.push(describe("decode", &self.decode));
        lines.push(describe("upload", &self.upload));
        lines.push(describe("draw (vsync)", &self.draw));
        lines.push(describe("lag, whole run", &self.lag));
        let window = (TAIL_SECONDS * fps) as usize;
        lines.push(describe("lag, first 10 s", &self.lag.head(window)));
        lines.push(describe(
            "lag, last 10 s",
            &self.lag.tail(self.lag.len().saturating_sub(window)),
        ));
        if let Some(slip) = self.clock_slip_ms() {
            lines.push(format!(
                "audio clock against system clock over the run: {slip:+.1} ms"
            ));
        }
        let decode_ok = self
            .decode
            .summary()
            .is_some_and(|summary| summary.max < FRAME_BUDGET_MS);
        let drift_ok = self
            .lag
            .tail(self.lag.len().saturating_sub(window))
            .summary()
            .is_some_and(|summary| summary.min > -FRAME_BUDGET_MS && summary.max < FRAME_BUDGET_MS);
        lines.push(format!(
            "decode under {FRAME_BUDGET_MS} ms for every frame: {}",
            verdict(decode_ok)
        ));
        lines.push(format!(
            "lag within one frame (+/-{FRAME_BUDGET_MS} ms) over the last 10 s: {}",
            verdict(drift_ok)
        ));
        lines
    }
}

fn describe(name: &str, series: &Series) -> String {
    match series.summary() {
        Some(summary) => format!("{name}: {summary}"),
        None => format!("{name}: no samples"),
    }
}

fn verdict(ok: bool) -> &'static str {
    if ok { "PASS" } else { "FAIL" }
}
