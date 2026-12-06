//! Windowed-sinc upsampling of interleaved stereo audio to the output device's rate.

use anyhow::{Result, bail};

/// Lobes of the Lanczos window on each side of the sample.
const LOBES: i64 = 8;
const TAPS: usize = 2 * LOBES as usize;

/// Upsamples interleaved 16-bit stereo to interleaved `f32` at a higher or equal rate.
///
/// The kernel is exact for the rational ratio, so a 32 kHz to 48 kHz conversion uses three
/// phases and no interpolation between table entries.
///
/// # Errors
///
/// Fails when the target rate is below the source rate, which would need a low-pass first.
pub fn upsample_stereo(input: &[i16], from: u32, to: u32) -> Result<Vec<f32>> {
    if from == 0 || to < from {
        bail!("cannot resample {from} Hz to {to} Hz");
    }
    let divisor = gcd(from, to);
    let phases = usize::try_from(to / divisor)?;
    let table = kernel_table(phases, divisor, to);
    let frames_in = i64::try_from(input.len() / 2)?;
    let frames_out = u64::try_from(frames_in)? * u64::from(to) / u64::from(from);
    let mut out = Vec::with_capacity(usize::try_from(frames_out)? * 2);
    for n in 0..frames_out {
        let numerator = n * u64::from(from);
        let source = i64::try_from(numerator / u64::from(to))?;
        let phase = usize::try_from(numerator % u64::from(to) / u64::from(divisor))?;
        let weights = &table[phase * TAPS..(phase + 1) * TAPS];
        let (mut left, mut right) = (0.0_f32, 0.0_f32);
        for (tap, weight) in weights.iter().enumerate() {
            let index = source + tap as i64 - (LOBES - 1);
            if (0..frames_in).contains(&index) {
                let at = usize::try_from(index)? * 2;
                left += weight * f32::from(input[at]);
                right += weight * f32::from(input[at + 1]);
            }
        }
        out.push(left / 32768.0);
        out.push(right / 32768.0);
    }
    Ok(out)
}

fn kernel_table(phases: usize, divisor: u32, to: u32) -> Vec<f32> {
    let mut table = Vec::with_capacity(phases * TAPS);
    for phase in 0..phases {
        let fraction = f64::from(divisor) * phase as f64 / f64::from(to);
        let weights: Vec<f64> = (0..TAPS)
            .map(|tap| lanczos(fraction - (tap as i64 - (LOBES - 1)) as f64))
            .collect();
        let sum: f64 = weights.iter().sum();
        table.extend(weights.iter().map(|weight| (weight / sum) as f32));
    }
    table
}

fn lanczos(x: f64) -> f64 {
    if x == 0.0 {
        return 1.0;
    }
    if x.abs() >= LOBES as f64 {
        return 0.0;
    }
    let pi_x = std::f64::consts::PI * x;
    LOBES as f64 * pi_x.sin() * (pi_x / LOBES as f64).sin() / (pi_x * pi_x)
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine_stereo(rate: u32, hz: f64, frames: usize) -> Vec<i16> {
        (0..frames)
            .flat_map(|n| {
                let value = (2.0 * std::f64::consts::PI * hz * n as f64 / f64::from(rate)).sin();
                let sample = (value * 16000.0) as i16;
                [sample, sample]
            })
            .collect()
    }

    #[test]
    fn test_upsample_output_length_follows_the_rate_ratio() {
        let input = sine_stereo(32_000, 440.0, 3200);
        let out = upsample_stereo(&input, 32_000, 48_000).expect("upsamples");
        assert_eq!(out.len(), 4800 * 2);
    }

    #[test]
    fn test_upsample_constant_signal_stays_constant_away_from_the_edges() {
        let input = vec![8192_i16; 2 * 1000];
        let out = upsample_stereo(&input, 32_000, 44_100).expect("upsamples");
        for frame in out.as_chunks::<2>().0.iter().skip(20).take(1000) {
            assert!((frame[0] - 0.25).abs() < 1e-4, "got {}", frame[0]);
        }
    }

    #[test]
    fn test_upsample_sine_matches_the_analytic_tone() {
        let input = sine_stereo(32_000, 1000.0, 6400);
        let out = upsample_stereo(&input, 32_000, 48_000).expect("upsamples");
        let worst = out
            .as_chunks::<2>()
            .0
            .iter()
            .enumerate()
            .skip(50)
            .take(6000)
            .map(|(n, frame)| {
                let want = 16000.0 / 32768.0
                    * (2.0 * std::f64::consts::PI * 1000.0 * n as f64 / 48_000.0).sin();
                (f64::from(frame[0]) - want).abs()
            })
            .fold(0.0, f64::max);
        assert!(worst < 2e-3, "worst error {worst}");
    }

    #[test]
    fn test_upsample_lower_target_rate_is_rejected() {
        assert!(upsample_stereo(&[0; 8], 48_000, 32_000).is_err());
    }
}
