//! The audio device's playback position, shared between the audio callback and the video loop.

use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use crate::timing::audible_seconds;

#[derive(Debug, Clone, Copy)]
struct Anchor {
    /// Output frames handed to the device before the buffer this anchor describes.
    frames: u64,
    /// Seconds after the epoch at which the first sample of that buffer is audible.
    time: f64,
}

#[derive(Debug)]
struct Inner {
    epoch: Instant,
    rate: u32,
    anchor: Mutex<Option<Anchor>>,
}

/// The song position that is audible right now, extrapolated from the latest audio callback.
#[derive(Debug, Clone)]
pub struct SharedClock {
    inner: Arc<Inner>,
}

impl SharedClock {
    /// Creates a clock for a device running at `rate` output frames per second.
    pub fn new(rate: u32) -> Self {
        Self {
            inner: Arc::new(Inner {
                epoch: Instant::now(),
                rate,
                anchor: Mutex::new(None),
            }),
        }
    }

    /// Seconds since the clock was created.
    pub fn now(&self) -> f64 {
        self.inner.epoch.elapsed().as_secs_f64()
    }

    /// Records, from the audio callback, how far playback has got and how soon this buffer
    /// reaches the speaker. A contended lock keeps the previous anchor, which is only stale by
    /// one buffer.
    pub fn anchor(&self, frames: u64, audible_in: Duration) {
        let time = self.now() + audible_in.as_secs_f64();
        if let Ok(mut guard) = self.inner.anchor.try_lock() {
            *guard = Some(Anchor { frames, time });
        }
    }

    /// The audible song position in seconds, or `None` before the first callback. It is
    /// negative while the first buffer is still on its way to the speaker.
    pub fn position(&self) -> Option<f64> {
        let anchor = (*self.inner.anchor.lock().ok()?)?;
        Some(audible_seconds(
            anchor.frames,
            anchor.time,
            self.inner.rate,
            self.now(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_position_before_the_first_callback_is_unknown() {
        assert!(SharedClock::new(48_000).position().is_none());
    }

    #[test]
    fn test_position_after_an_anchor_starts_at_the_anchor_minus_latency() {
        let clock = SharedClock::new(48_000);
        clock.anchor(48_000, Duration::from_millis(100));
        let position = clock.position().expect("anchored");
        assert!((0.85..1.0).contains(&position), "got {position}");
    }

    #[test]
    fn test_clone_shares_the_anchor() {
        let clock = SharedClock::new(48_000);
        let other = clock.clone();
        clock.anchor(0, Duration::ZERO);
        assert!(other.position().is_some());
    }
}
