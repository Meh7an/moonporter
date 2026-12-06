//! Decodes the first frames of one dancer video from memory and reports what came out.

use std::time::Instant;

use anyhow::{Context, Result};
use archive_survey::disc::DataPartition;
use ffmpeg_next::frame;

use crate::{bink::BinkStream, media, song::Song, timing::Series};

/// Reads the song's video, decodes up to `limit` frames and prints the format and timings.
///
/// # Errors
///
/// Fails when the video cannot be read or decoded.
pub fn probe(disc: &mut DataPartition, song: &Song, limit: usize) -> Result<()> {
    let started = Instant::now();
    let bytes = media::read_media(disc, song.video_key)?;
    println!(
        "read {} bytes of key {:08x} in {:.2?}",
        bytes.len(),
        song.video_key,
        started.elapsed()
    );

    let mut stream = BinkStream::open(bytes)?;
    println!(
        "stream {}x{}, {} fps, {} frames",
        stream.width(),
        stream.height(),
        stream.frame_rate(),
        stream.frame_count()
    );

    let mut frame = frame::Video::empty();
    let mut times = Series::default();
    for index in 0..limit {
        let tick = Instant::now();
        let decoded = stream.next_frame(&mut frame).context("decoding a frame")?;
        let spent = tick.elapsed();
        if !decoded {
            println!("stream ended after {index} frames");
            break;
        }
        times.push(spent.as_secs_f64() * 1000.0);
        if index == 0 {
            describe_first_frame(&frame);
        }
    }
    match times.summary() {
        Some(summary) => println!("decode: {summary}"),
        None => println!("decode: no frames"),
    }
    Ok(())
}

fn describe_first_frame(frame: &frame::Video) {
    println!(
        "first frame: format {:?}, {}x{}, range {:?}, space {:?}, pts {:?}",
        frame.format(),
        frame.width(),
        frame.height(),
        frame.color_range(),
        frame.color_space(),
        frame.pts()
    );
    for plane in 0..frame.planes() {
        let data = frame.data(plane);
        let min = data.iter().copied().min().unwrap_or(0);
        let max = data.iter().copied().max().unwrap_or(0);
        println!(
            "  plane {plane}: stride {}, {} bytes, min {min}, max {max}",
            frame.stride(plane),
            data.len()
        );
    }
}
