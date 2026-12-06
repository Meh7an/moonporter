//! Bink 1 video decoded by FFmpeg from bytes held in memory.

use std::io::Cursor;

use anyhow::{Context, Result, anyhow};
use ffmpeg_next::{
    Rational, codec,
    error::EAGAIN,
    format::{self, context::StreamIo},
    frame, media,
};

/// A demuxed and decoded Bink video, read from memory.
pub struct BinkStream {
    input: format::context::Input,
    decoder: codec::decoder::Video,
    stream_index: usize,
    frame_rate: Rational,
    frame_count: i64,
    flushed: bool,
}

impl BinkStream {
    /// Opens a Bink file held in memory.
    ///
    /// # Errors
    ///
    /// Fails when FFmpeg cannot demux the bytes or has no decoder for the stream.
    pub fn open(bytes: Vec<u8>) -> Result<Self> {
        let io = StreamIo::from_read_seek(Cursor::new(bytes)).context("creating the memory IO")?;
        let input = format::input_from_stream(io, Some("bink"), None)
            .context("opening the Bink demuxer")?;
        let stream = input
            .streams()
            .best(media::Type::Video)
            .ok_or_else(|| anyhow!("no video stream"))?;
        let stream_index = stream.index();
        let frame_rate = stream.avg_frame_rate();
        let frame_count = stream.frames();
        let decoder = codec::context::Context::from_parameters(stream.parameters())
            .context("building the decoder context")?
            .decoder()
            .video()
            .context("opening the video decoder")?;
        Ok(Self {
            input,
            decoder,
            stream_index,
            frame_rate,
            frame_count,
            flushed: false,
        })
    }

    /// The frame width in pixels.
    pub fn width(&self) -> u32 {
        self.decoder.width()
    }

    /// The frame height in pixels.
    pub fn height(&self) -> u32 {
        self.decoder.height()
    }

    /// The average frame rate the container reports.
    pub fn frame_rate(&self) -> Rational {
        self.frame_rate
    }

    /// The frame count the container reports.
    pub fn frame_count(&self) -> i64 {
        self.frame_count
    }

    /// Decodes the next frame into `frame`; returns false at the end of the stream.
    ///
    /// # Errors
    ///
    /// Fails when demuxing or decoding fails.
    pub fn next_frame(&mut self, frame: &mut frame::Video) -> Result<bool> {
        loop {
            match self.decoder.receive_frame(frame) {
                Ok(()) => return Ok(true),
                Err(ffmpeg_next::Error::Other { errno }) if errno == EAGAIN => {}
                Err(ffmpeg_next::Error::Eof) => return Ok(false),
                Err(error) => return Err(error).context("receiving a frame"),
            }
            self.feed_decoder()?;
        }
    }

    fn feed_decoder(&mut self) -> Result<()> {
        if self.flushed {
            return Ok(());
        }
        let stream_index = self.stream_index;
        let packet = self
            .input
            .packets()
            .find(|(stream, _)| stream.index() == stream_index);
        match packet {
            Some((_, packet)) => self
                .decoder
                .send_packet(&packet)
                .context("sending a packet"),
            None => {
                self.flushed = true;
                self.decoder.send_eof().context("flushing the decoder")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use ffmpeg_next::format::Pixel;

    use super::*;
    use crate::{media, song};

    #[test]
    fn test_open_garbage_is_rejected() {
        ffmpeg_next::init().expect("FFmpeg initialises");
        assert!(BinkStream::open(vec![0x55; 4096]).is_err());
    }

    #[test]
    fn test_decode_disc_beat_it_video_gives_alpha_frames_within_the_budget() {
        let Some(mut disc) = crate::testing::open_disc() else {
            return;
        };
        ffmpeg_next::init().expect("FFmpeg initialises");
        let song = song::find("beatit").expect("known");
        let bytes = media::read_media(&mut disc, song.video_key).expect("video reads");
        let mut stream = BinkStream::open(bytes).expect("video opens");
        assert_eq!((stream.width(), stream.height()), (640, 456));

        let mut frame = frame::Video::empty();
        let started = Instant::now();
        for _ in 0..100 {
            assert!(stream.next_frame(&mut frame).expect("decodes"));
        }
        let per_frame_ms = started.elapsed().as_secs_f64() * 10.0;
        assert_eq!(frame.format(), Pixel::YUVA420P);
        let alpha = frame.data(3);
        assert!(alpha.contains(&0) && alpha.contains(&255));
        assert!(per_frame_ms < 40.0, "{per_frame_ms} ms per frame");
    }
}
