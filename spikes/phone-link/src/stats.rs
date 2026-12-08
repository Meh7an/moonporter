//! Link statistics: distribution summaries, packet loss from sequence numbers, and the clock
//! offset between phone and PC from round-trip pings.

use std::collections::VecDeque;

/// Distribution of a list of measurements, all in the unit of the input.
#[derive(Debug, Clone, PartialEq)]
pub struct Summary {
    pub count: usize,
    pub min: f64,
    pub mean: f64,
    pub p50: f64,
    pub p95: f64,
    pub p99: f64,
    pub max: f64,
    pub std_dev: f64,
}

impl Summary {
    /// Summarises `values`; returns `None` for an empty list.
    pub fn from_values(values: &[f64]) -> Option<Summary> {
        let mut sorted = values.to_vec();
        sorted.sort_by(f64::total_cmp);
        let (min, max) = (*sorted.first()?, *sorted.last()?);
        let count = sorted.len();
        let mean = sorted.iter().sum::<f64>() / count as f64;
        let variance = sorted
            .iter()
            .map(|value| (value - mean).powi(2))
            .sum::<f64>()
            / count as f64;
        Some(Summary {
            count,
            min,
            mean,
            p50: percentile(&sorted, 50.0),
            p95: percentile(&sorted, 95.0),
            p99: percentile(&sorted, 99.0),
            max,
            std_dev: variance.sqrt(),
        })
    }
}

/// Nearest-rank percentile of an ascending, non-empty list.
fn percentile(sorted: &[f64], percent: f64) -> f64 {
    let rank = ((percent / 100.0) * sorted.len() as f64).ceil() as usize;
    sorted[rank.clamp(1, sorted.len()) - 1]
}

/// Counts lost packets from the sequence numbers that arrived.
#[derive(Debug, Default)]
pub struct LossCounter {
    first: Option<u32>,
    highest: u32,
    received: u64,
}

impl LossCounter {
    /// Records the sequence number of one packet that arrived.
    pub fn record(&mut self, seq: u32) {
        match self.first {
            None => {
                self.first = Some(seq);
                self.highest = seq;
            }
            Some(first) => {
                if seq.wrapping_sub(first) > self.highest.wrapping_sub(first) {
                    self.highest = seq;
                }
            }
        }
        self.received += 1;
    }

    /// How many packets the sender sent, judged from the first and highest sequence number.
    pub fn expected(&self) -> u64 {
        self.first
            .map_or(0, |first| u64::from(self.highest.wrapping_sub(first)) + 1)
    }

    pub fn received(&self) -> u64 {
        self.received
    }

    pub fn lost(&self) -> u64 {
        self.expected().saturating_sub(self.received)
    }
}

/// Round-trip time and clock offset from one ping, in nanoseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PingSample {
    pub rtt_ns: i64,
    /// Phone clock minus PC clock, assuming the reply took half the round trip.
    pub offset_ns: i64,
}

impl PingSample {
    /// Builds a sample from the PC send time, the PC receive time and the phone's timestamp.
    pub fn new(sent_pc_ns: u64, received_pc_ns: u64, phone_ns: u64) -> PingSample {
        let rtt_ns = to_signed(received_pc_ns) - to_signed(sent_pc_ns);
        let midpoint = to_signed(sent_pc_ns) + rtt_ns / 2;
        PingSample {
            rtt_ns,
            offset_ns: to_signed(phone_ns) - midpoint,
        }
    }
}

pub fn to_signed(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

/// Keeps the last few pings and offers the one with the lowest round trip, which has the least
/// queueing delay and so the most trustworthy offset.
#[derive(Debug)]
pub struct OffsetTracker {
    window: VecDeque<PingSample>,
    capacity: usize,
}

impl OffsetTracker {
    pub fn new(capacity: usize) -> OffsetTracker {
        OffsetTracker {
            window: VecDeque::with_capacity(capacity),
            capacity,
        }
    }

    pub fn push(&mut self, sample: PingSample) {
        if self.window.len() == self.capacity {
            self.window.pop_front();
        }
        self.window.push_back(sample);
    }

    /// The sample with the lowest round trip in the window.
    pub fn best(&self) -> Option<PingSample> {
        self.window
            .iter()
            .copied()
            .min_by_key(|sample| sample.rtt_ns)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_summary_empty_list_returns_none() {
        assert_eq!(Summary::from_values(&[]), None);
    }

    #[test]
    fn test_summary_known_values_returns_nearest_rank_percentiles() {
        let values: Vec<f64> = (1..=100).map(f64::from).collect();
        let summary = Summary::from_values(&values).expect("non-empty");
        assert_eq!(summary.count, 100);
        assert_eq!((summary.min, summary.max), (1.0, 100.0));
        assert_eq!((summary.p50, summary.p95, summary.p99), (50.0, 95.0, 99.0));
        assert!((summary.mean - 50.5).abs() < 1e-9);
        assert!((summary.std_dev - 28.866).abs() < 1e-3);
    }

    #[test]
    fn test_loss_counter_gaps_and_reorder_counts_missing_packets() {
        let mut loss = LossCounter::default();
        for seq in [10, 11, 13, 12, 15] {
            loss.record(seq);
        }
        assert_eq!((loss.expected(), loss.received(), loss.lost()), (6, 5, 1));
    }

    #[test]
    fn test_loss_counter_sequence_wraps_around_u32() {
        let mut loss = LossCounter::default();
        for seq in [u32::MAX - 1, u32::MAX, 0, 1] {
            loss.record(seq);
        }
        assert_eq!((loss.expected(), loss.lost()), (4, 0));
    }

    #[test]
    fn test_ping_sample_symmetric_delay_recovers_exact_offset() {
        // The phone clock runs 1 s ahead; each way takes 2 ms.
        let sent = 10_000_000;
        let phone_ns = sent + 2_000_000 + 1_000_000_000;
        let sample = PingSample::new(sent, sent + 4_000_000, phone_ns);
        assert_eq!(
            sample,
            PingSample {
                rtt_ns: 4_000_000,
                offset_ns: 1_000_000_000
            }
        );
    }

    #[test]
    fn test_offset_tracker_full_window_keeps_lowest_rtt_of_recent_samples() {
        let mut tracker = OffsetTracker::new(3);
        for (rtt_ns, offset_ns) in [(1_000, 1), (9_000, 2), (8_000, 3), (7_000, 4)] {
            tracker.push(PingSample { rtt_ns, offset_ns });
        }
        assert_eq!(
            tracker.best(),
            Some(PingSample {
                rtt_ns: 7_000,
                offset_ns: 4
            })
        );
    }
}
