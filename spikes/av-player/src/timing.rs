//! The audio-master clock maths and the statistics the spike logs.

use std::fmt;

/// The video frame that belongs on screen when the audio is at `audio_seconds`.
pub fn frame_for_time(audio_seconds: f64, offset_seconds: f64, fps: f64) -> u64 {
    let video_seconds = audio_seconds - offset_seconds;
    if video_seconds <= 0.0 {
        0
    } else {
        (video_seconds * fps).floor() as u64
    }
}

/// The song position that is audible `now` seconds after the epoch, given the last anchor: the
/// position of the first sample of a buffer and the time that sample reaches the speaker.
pub fn audible_seconds(anchor_frames: u64, anchor_time: f64, rate: u32, now: f64) -> f64 {
    anchor_frames as f64 / f64::from(rate) + (now - anchor_time)
}

/// A list of measurements in milliseconds.
#[derive(Debug, Default)]
pub struct Series {
    values: Vec<f64>,
}

impl Series {
    pub fn push(&mut self, value: f64) {
        self.values.push(value);
    }

    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// The first `count` values, as their own series.
    pub fn head(&self, count: usize) -> Series {
        Series {
            values: self.values[..count.min(self.values.len())].to_vec(),
        }
    }

    /// The values from `from` on, as their own series.
    pub fn tail(&self, from: usize) -> Series {
        Series {
            values: self.values[from.min(self.values.len())..].to_vec(),
        }
    }

    /// Minimum, mean, 99th percentile and maximum; `None` when empty.
    pub fn summary(&self) -> Option<Summary> {
        if self.values.is_empty() {
            return None;
        }
        let mut sorted = self.values.clone();
        sorted.sort_by(f64::total_cmp);
        let count = sorted.len();
        let mean = sorted.iter().sum::<f64>() / count as f64;
        Some(Summary {
            count,
            min: sorted[0],
            mean,
            p99: sorted[(count - 1) * 99 / 100],
            max: sorted[count - 1],
        })
    }
}

/// What a series came to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Summary {
    pub count: usize,
    pub min: f64,
    pub mean: f64,
    pub p99: f64,
    pub max: f64,
}

impl fmt::Display for Summary {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            out,
            "n={} min {:.2} mean {:.2} p99 {:.2} max {:.2} ms",
            self.count, self.min, self.mean, self.p99, self.max
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_frame_for_time_before_the_start_is_frame_zero() {
        assert_eq!(frame_for_time(-0.5, 0.0, 25.0), 0);
        assert_eq!(frame_for_time(0.1, 0.5, 25.0), 0);
    }

    #[test]
    fn test_frame_for_time_floors_to_the_current_frame() {
        assert_eq!(frame_for_time(1.0, 0.0, 25.0), 25);
        assert_eq!(frame_for_time(1.039, 0.0, 25.0), 25);
        assert_eq!(frame_for_time(1.041, 0.0, 25.0), 26);
        assert_eq!(frame_for_time(2.0, 0.5, 25.0), 37);
    }

    #[test]
    fn test_audible_seconds_extrapolates_from_the_anchor() {
        assert!((audible_seconds(48_000, 10.0, 48_000, 10.5) - 1.5).abs() < 1e-12);
        assert!((audible_seconds(0, 10.0, 48_000, 9.99) + 0.01).abs() < 1e-12);
    }

    #[test]
    fn test_series_summary_reports_the_spread() {
        let mut series = Series::default();
        for value in 1..=100 {
            series.push(f64::from(value));
        }
        let summary = series.summary().expect("not empty");
        assert_eq!(summary.count, 100);
        assert_eq!(summary.min, 1.0);
        assert_eq!(summary.max, 100.0);
        assert_eq!(summary.p99, 99.0);
        assert!((summary.mean - 50.5).abs() < 1e-12);
    }

    #[test]
    fn test_series_empty_has_no_summary() {
        assert!(Series::default().summary().is_none());
    }

    #[test]
    fn test_series_tail_keeps_the_last_values() {
        let mut series = Series::default();
        for value in 0..10 {
            series.push(f64::from(value));
        }
        let tail = series.tail(8).summary().expect("two values");
        assert_eq!((tail.min, tail.max), (8.0, 9.0));
        assert!(series.tail(99).summary().is_none());
    }

    #[test]
    fn test_series_head_keeps_the_first_values() {
        let mut series = Series::default();
        for value in 0..10 {
            series.push(f64::from(value));
        }
        let head = series.head(3).summary().expect("three values");
        assert_eq!((head.min, head.max, head.count), (0.0, 2.0, 3));
        assert_eq!(series.head(99).summary().expect("all").count, 10);
    }
}
