//! The receiver's protocol state: pairing one phone, then logging its samples and measuring the
//! link. It never touches a socket, so tests drive it with synthetic packets.

use std::{fmt, net::SocketAddr};

use crate::{
    stats::{LossCounter, OffsetTracker, PingSample, Summary, to_signed},
    wire::{Body, Packet, Sample, Sensor},
};

const OFFSET_WINDOW: usize = 10;
const NS_PER_MS: f64 = 1_000_000.0;
const NS_PER_S: f64 = 1_000_000_000.0;

/// A sample together with the PC time it arrived at.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Received {
    pub sample: Sample,
    pub rx_ns: u64,
}

/// Protocol state for one receiver run.
#[derive(Debug)]
pub struct Link {
    code: u32,
    session: u32,
    phone: Option<SocketAddr>,
    phone_name: String,
    tx_seq: u32,
    next_ping_id: u32,
    loss: LossCounter,
    offsets: OffsetTracker,
    rtts_ns: Vec<i64>,
    samples: Vec<Received>,
    packet_arrivals_ns: Vec<u64>,
    latencies_ms: Vec<f64>,
    unsynced_samples: u64,
    ignored_packets: u64,
    finished: bool,
}

impl Link {
    /// Starts waiting for a phone that sends `code`; the PC will assign `session` to it.
    pub fn new(code: u32, session: u32) -> Link {
        Link {
            code,
            session,
            phone: None,
            phone_name: String::new(),
            tx_seq: 0,
            next_ping_id: 0,
            loss: LossCounter::default(),
            offsets: OffsetTracker::new(OFFSET_WINDOW),
            rtts_ns: Vec::new(),
            samples: Vec::new(),
            packet_arrivals_ns: Vec::new(),
            latencies_ms: Vec::new(),
            unsynced_samples: 0,
            ignored_packets: 0,
            finished: false,
        }
    }

    pub fn phone(&self) -> Option<SocketAddr> {
        self.phone
    }

    pub fn phone_name(&self) -> &str {
        &self.phone_name
    }

    /// True once the phone said goodbye.
    pub fn finished(&self) -> bool {
        self.finished
    }

    pub fn samples(&self) -> &[Received] {
        &self.samples
    }

    /// Builds the next ping for the paired phone.
    pub fn next_ping(&mut self, now_ns: u64) -> Packet {
        let id = self.next_ping_id;
        self.next_ping_id = self.next_ping_id.wrapping_add(1);
        self.packet(self.session, Body::Ping { id, pc_ns: now_ns })
    }

    /// Builds the goodbye for the paired phone.
    pub fn bye(&mut self) -> Packet {
        self.packet(self.session, Body::Bye)
    }

    /// Handles one decoded datagram from `from` that arrived at `rx_ns` on the PC clock, and
    /// returns the reply to send back to `from`, if any.
    pub fn handle(&mut self, from: SocketAddr, packet: &Packet, rx_ns: u64) -> Option<Packet> {
        match (self.phone, &packet.body) {
            (None, Body::Hello { code, name }) => Some(self.on_first_hello(from, *code, name)),
            (Some(phone), Body::Hello { code, .. }) if phone == from => {
                Some(self.welcome(*code == self.code))
            }
            (Some(phone), _) if phone != from => self.ignore(),
            (None, _) => self.ignore(),
            (Some(_), _) if packet.session != self.session => self.ignore(),
            (Some(_), Body::Samples { samples, .. }) => {
                self.loss.record(packet.seq);
                self.on_samples(samples, rx_ns);
                None
            }
            (
                Some(_),
                Body::Pong {
                    pc_ns, phone_ns, ..
                },
            ) => {
                self.loss.record(packet.seq);
                self.on_pong(*pc_ns, rx_ns, *phone_ns);
                None
            }
            (Some(_), Body::Bye) => {
                self.loss.record(packet.seq);
                self.finished = true;
                None
            }
            (Some(_), Body::Hello { .. } | Body::Welcome { .. } | Body::Ping { .. }) => {
                self.ignore()
            }
        }
    }

    fn on_first_hello(&mut self, from: SocketAddr, code: u32, name: &str) -> Packet {
        if code == self.code {
            self.phone = Some(from);
            self.phone_name = name.to_owned();
        }
        self.welcome(code == self.code)
    }

    fn welcome(&mut self, accepted: bool) -> Packet {
        let session = if accepted { self.session } else { 0 };
        self.packet(session, Body::Welcome { accepted })
    }

    fn ignore(&mut self) -> Option<Packet> {
        self.ignored_packets += 1;
        None
    }

    fn packet(&mut self, session: u32, body: Body) -> Packet {
        let seq = self.tx_seq;
        self.tx_seq = self.tx_seq.wrapping_add(1);
        Packet { session, seq, body }
    }

    fn on_samples(&mut self, samples: &[Sample], rx_ns: u64) {
        self.packet_arrivals_ns.push(rx_ns);
        let offset_ns = self.offsets.best().map(|best| best.offset_ns);
        for sample in samples {
            self.samples.push(Received {
                sample: *sample,
                rx_ns,
            });
            match offset_ns {
                Some(offset_ns) => {
                    // The sample happened at phone time `timestamp_ns`, which is PC time
                    // `timestamp_ns - offset_ns`.
                    let event_pc_ns = to_signed(sample.timestamp_ns) - offset_ns;
                    let latency_ns = to_signed(rx_ns) - event_pc_ns;
                    self.latencies_ms.push(latency_ns as f64 / NS_PER_MS);
                }
                None => self.unsynced_samples += 1,
            }
        }
    }

    fn on_pong(&mut self, sent_pc_ns: u64, rx_ns: u64, phone_ns: u64) {
        let sample = PingSample::new(sent_pc_ns, rx_ns, phone_ns);
        self.rtts_ns.push(sample.rtt_ns);
        self.offsets.push(sample);
    }

    /// Summarises everything measured so far.
    pub fn report(&self) -> Report {
        let by_sensor = |sensor: Sensor| -> SensorReport {
            let mut stamps: Vec<u64> = self
                .samples
                .iter()
                .filter(|received| received.sample.sensor == sensor)
                .map(|received| received.sample.timestamp_ns)
                .collect();
            stamps.sort_unstable();
            let intervals_ms: Vec<f64> = stamps
                .windows(2)
                .map(|pair| (pair[1] - pair[0]) as f64 / NS_PER_MS)
                .collect();
            let span_s = match (stamps.first(), stamps.last()) {
                (Some(first), Some(last)) => (last - first) as f64 / NS_PER_S,
                _ => 0.0,
            };
            SensorReport {
                count: stamps.len(),
                rate_hz: if span_s > 0.0 {
                    (stamps.len() - 1) as f64 / span_s
                } else {
                    0.0
                },
                interval_ms: Summary::from_values(&intervals_ms),
            }
        };
        let packet_gaps_ms: Vec<f64> = self
            .packet_arrivals_ns
            .windows(2)
            .map(|pair| (pair[1] - pair[0]) as f64 / NS_PER_MS)
            .collect();
        let rtts_ms: Vec<f64> = self
            .rtts_ns
            .iter()
            .map(|rtt| *rtt as f64 / NS_PER_MS)
            .collect();
        Report {
            phone_name: self.phone_name.clone(),
            packets_received: self.loss.received(),
            packets_expected: self.loss.expected(),
            packets_lost: self.loss.lost(),
            ignored_packets: self.ignored_packets,
            accelerometer: by_sensor(Sensor::Accelerometer),
            gyroscope: by_sensor(Sensor::Gyroscope),
            packet_gap_ms: Summary::from_values(&packet_gaps_ms),
            rtt_ms: Summary::from_values(&rtts_ms),
            latency_ms: Summary::from_values(&self.latencies_ms),
            unsynced_samples: self.unsynced_samples,
        }
    }
}

/// Rate and delivery interval of one sensor.
#[derive(Debug, Clone, PartialEq)]
pub struct SensorReport {
    pub count: usize,
    pub rate_hz: f64,
    pub interval_ms: Option<Summary>,
}

/// The measurements of one run.
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub phone_name: String,
    pub packets_received: u64,
    pub packets_expected: u64,
    pub packets_lost: u64,
    pub ignored_packets: u64,
    pub accelerometer: SensorReport,
    pub gyroscope: SensorReport,
    pub packet_gap_ms: Option<Summary>,
    pub rtt_ms: Option<Summary>,
    pub latency_ms: Option<Summary>,
    pub unsynced_samples: u64,
}

fn write_summary(
    f: &mut fmt::Formatter<'_>,
    label: &str,
    summary: &Option<Summary>,
) -> fmt::Result {
    match summary {
        Some(s) => writeln!(
            f,
            "  {label}: n={} min={:.2} mean={:.2} p50={:.2} p95={:.2} p99={:.2} max={:.2} sd={:.2} ms",
            s.count, s.min, s.mean, s.p50, s.p95, s.p99, s.max, s.std_dev
        ),
        None => writeln!(f, "  {label}: no data"),
    }
}

fn write_sensor(f: &mut fmt::Formatter<'_>, label: &str, sensor: &SensorReport) -> fmt::Result {
    writeln!(
        f,
        "{label}: {} samples, {:.1} Hz",
        sensor.count, sensor.rate_hz
    )?;
    write_summary(f, "delivery interval", &sensor.interval_ms)
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "phone: {}", self.phone_name)?;
        writeln!(
            f,
            "packets from phone: {} received, {} expected, {} lost ({:.2} %), {} ignored",
            self.packets_received,
            self.packets_expected,
            self.packets_lost,
            if self.packets_expected > 0 {
                100.0 * self.packets_lost as f64 / self.packets_expected as f64
            } else {
                0.0
            },
            self.ignored_packets
        )?;
        write_sensor(f, "accelerometer", &self.accelerometer)?;
        write_sensor(f, "gyroscope", &self.gyroscope)?;
        writeln!(f, "link:")?;
        write_summary(f, "samples packet gap", &self.packet_gap_ms)?;
        write_summary(f, "round trip", &self.rtt_ms)?;
        write_summary(
            f,
            "sample latency (sensor event to PC receive)",
            &self.latency_ms,
        )?;
        writeln!(
            f,
            "  samples without a clock offset yet: {}",
            self.unsynced_samples
        )
    }
}

/// Renders samples as CSV for fixtures: time in microseconds from the first sample, sensor
/// (`a` accelerometer, `g` gyroscope), then x, y and z.
pub fn to_csv(samples: &[Received]) -> String {
    let mut sorted: Vec<&Received> = samples.iter().collect();
    sorted.sort_by_key(|received| received.sample.timestamp_ns);
    let start_ns = sorted
        .first()
        .map_or(0, |received| received.sample.timestamp_ns);
    let mut out = String::from("t_us,sensor,x,y,z\n");
    for received in sorted {
        let sample = &received.sample;
        let sensor = match sample.sensor {
            Sensor::Accelerometer => 'a',
            Sensor::Gyroscope => 'g',
        };
        out.push_str(&format!(
            "{},{sensor},{:.4},{:.4},{:.4}\n",
            (sample.timestamp_ns - start_ns) / 1000,
            sample.x,
            sample.y,
            sample.z
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr};

    use super::*;

    const CODE: u32 = 123_456;
    const SESSION: u32 = 0xA1B2_C3D4;

    fn phone_addr(port: u16) -> SocketAddr {
        SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50)), port)
    }

    fn hello(code: u32) -> Packet {
        Packet {
            session: 0,
            seq: 0,
            body: Body::Hello {
                code,
                name: "Test".to_owned(),
            },
        }
    }

    fn paired_link() -> Link {
        let mut link = Link::new(CODE, SESSION);
        let reply = link.handle(phone_addr(4000), &hello(CODE), 0);
        assert!(matches!(
            reply,
            Some(Packet {
                body: Body::Welcome { accepted: true },
                ..
            })
        ));
        link
    }

    fn samples_packet(seq: u32, session: u32, stamps: &[(Sensor, u64)]) -> Packet {
        let samples = stamps
            .iter()
            .map(|(sensor, timestamp_ns)| Sample {
                sensor: *sensor,
                timestamp_ns: *timestamp_ns,
                x: 1.0,
                y: 2.0,
                z: 3.0,
            })
            .collect();
        Packet {
            session,
            seq,
            body: Body::Samples {
                sent_ns: 0,
                samples,
            },
        }
    }

    #[test]
    fn test_hello_right_code_is_welcomed_with_the_session() {
        let mut link = Link::new(CODE, SESSION);
        let reply = link
            .handle(phone_addr(4000), &hello(CODE), 0)
            .expect("a reply");
        assert_eq!(reply.session, SESSION);
        assert_eq!(reply.body, Body::Welcome { accepted: true });
        assert_eq!(link.phone(), Some(phone_addr(4000)));
        assert_eq!(link.phone_name(), "Test");
    }

    #[test]
    fn test_hello_wrong_code_is_rejected_without_the_session() {
        let mut link = Link::new(CODE, SESSION);
        let reply = link
            .handle(phone_addr(4000), &hello(CODE + 1), 0)
            .expect("a reply");
        assert_eq!(
            (reply.session, reply.body),
            (0, Body::Welcome { accepted: false })
        );
        assert_eq!(link.phone(), None);
    }

    #[test]
    fn test_second_phone_after_pairing_is_ignored() {
        let mut link = paired_link();
        assert_eq!(link.handle(phone_addr(4001), &hello(CODE), 0), None);
        assert_eq!(link.phone(), Some(phone_addr(4000)));
        assert_eq!(link.report().ignored_packets, 1);
    }

    #[test]
    fn test_samples_wrong_session_are_ignored() {
        let mut link = paired_link();
        let packet = samples_packet(1, SESSION + 1, &[(Sensor::Gyroscope, 10)]);
        assert_eq!(link.handle(phone_addr(4000), &packet, 20), None);
        assert!(link.samples().is_empty());
    }

    #[test]
    fn test_pong_then_samples_yield_latency_from_the_clock_offset() {
        let mut link = paired_link();
        // The phone clock runs 1 s ahead of the PC; each way takes 2 ms.
        let ping = link.next_ping(10_000_000);
        let Body::Ping { pc_ns, .. } = ping.body else {
            panic!("expected a ping")
        };
        let pong = Packet {
            session: SESSION,
            seq: 1,
            body: Body::Pong {
                id: 0,
                pc_ns,
                phone_ns: 10_000_000 + 2_000_000 + 1_000_000_000,
            },
        };
        link.handle(phone_addr(4000), &pong, 14_000_000);
        // An event at PC time 20 ms (phone time 1.02 s) arrives at PC time 25 ms.
        let packet = samples_packet(2, SESSION, &[(Sensor::Accelerometer, 1_020_000_000)]);
        link.handle(phone_addr(4000), &packet, 25_000_000);
        let report = link.report();
        let latency = report.latency_ms.expect("latency measured");
        assert!(
            (latency.mean - 5.0).abs() < 1e-9,
            "latency {}",
            latency.mean
        );
        assert!((report.rtt_ms.expect("rtt measured").mean - 4.0).abs() < 1e-9);
    }

    #[test]
    fn test_samples_before_any_pong_count_as_unsynced() {
        let mut link = paired_link();
        let packet = samples_packet(
            1,
            SESSION,
            &[(Sensor::Accelerometer, 5), (Sensor::Gyroscope, 6)],
        );
        link.handle(phone_addr(4000), &packet, 7);
        assert_eq!(link.report().unsynced_samples, 2);
    }

    #[test]
    fn test_report_rate_and_loss_from_a_synthetic_stream() {
        let mut link = paired_link();
        // 200 Hz accelerometer in packets of 10 samples; the packet with seq 3 never arrives.
        for seq in [1_u32, 2, 4, 5] {
            let base = u64::from(seq) * 50_000_000;
            let stamps: Vec<(Sensor, u64)> = (0..10)
                .map(|i| (Sensor::Accelerometer, base + i * 5_000_000))
                .collect();
            link.handle(
                phone_addr(4000),
                &samples_packet(seq, SESSION, &stamps),
                base,
            );
        }
        let report = link.report();
        assert_eq!(report.accelerometer.count, 40);
        // 40 samples between 50 ms and 295 ms: 39 intervals over 0.245 s.
        assert!((report.accelerometer.rate_hz - 39.0 / 0.245).abs() < 1e-6);
        assert_eq!(
            (
                report.packets_received,
                report.packets_expected,
                report.packets_lost
            ),
            (4, 5, 1)
        );
        assert_eq!(report.gyroscope.count, 0);
    }

    #[test]
    fn test_bye_from_the_paired_phone_finishes_the_run() {
        let mut link = paired_link();
        let bye = Packet {
            session: SESSION,
            seq: 9,
            body: Body::Bye,
        };
        assert_eq!(link.handle(phone_addr(4000), &bye, 1), None);
        assert!(link.finished());
    }

    #[test]
    fn test_to_csv_sorts_by_time_and_starts_at_zero() {
        let sample = |sensor, timestamp_ns| Received {
            sample: Sample {
                sensor,
                timestamp_ns,
                x: 0.5,
                y: -1.0,
                z: 9.5,
            },
            rx_ns: 0,
        };
        let csv = to_csv(&[
            sample(Sensor::Gyroscope, 3_000_000),
            sample(Sensor::Accelerometer, 1_000_000),
        ]);
        assert_eq!(
            csv,
            "t_us,sensor,x,y,z\n0,a,0.5000,-1.0000,9.5000\n2000,g,0.5000,-1.0000,9.5000\n"
        );
    }
}
