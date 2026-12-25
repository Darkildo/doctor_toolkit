//! Arithmetic on sounds for the import: resampling, filters, loudness.
//! Samples are `f32`, full scale is 1, one vector per channel.

use rayon::prelude::*;

/// Channels of a sound apart from each other.
pub type Planes = Vec<Vec<f32>>;

pub fn planes_of(samples: &[i16], channels: usize) -> Planes {
    let channels = channels.max(1);
    (0..channels)
        .map(|c| {
            samples
                .iter()
                .skip(c)
                .step_by(channels)
                .map(|&v| f32::from(v) / 32768.0)
                .collect()
        })
        .collect()
}

/// 16-bit samples, channels interleaved, and how many had to be cut.
pub fn interleave(planes: &Planes) -> (Vec<i16>, usize) {
    let n = planes.iter().map(Vec::len).min().unwrap_or(0);
    let mut out = Vec::with_capacity(n * planes.len());
    let mut clipped = 0;
    for i in 0..n {
        for p in planes {
            let v = (p[i] * 32768.0).round();
            if !(-32768.0..=32767.0).contains(&v) && v.abs() > 32769.0 {
                clipped += 1;
            }
            out.push(v.clamp(-32768.0, 32767.0) as i16);
        }
    }
    (out, clipped)
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// Windowed-sinc conversion of one channel from rate `from` to `to`. The
/// weights are computed once for each of the `to / gcd` phases.
pub fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || input.is_empty() || from == 0 || to == 0 {
        return input.to_vec();
    }
    const CROSSINGS: f64 = 24.0;
    let g = gcd(from, to);
    let (up, down) = (u64::from(to / g), u64::from(from / g));
    let cutoff = (f64::from(to) / f64::from(from)).min(1.0) * 0.96;
    let half = (CROSSINGS / cutoff).ceil() as i64;
    let weights = |phase: u64| -> Vec<f32> {
        let frac = phase as f64 / up as f64;
        let mut w: Vec<f64> = (1 - half..=half)
            .map(|k| {
                let x = frac - k as f64;
                let r = x / half as f64;
                if r.abs() >= 1.0 {
                    return 0.0;
                }
                let arg = std::f64::consts::PI * x * cutoff;
                let sinc = if arg.abs() < 1e-9 {
                    1.0
                } else {
                    arg.sin() / arg
                };
                // Blackman window.
                let t = std::f64::consts::PI * r;
                sinc * (0.42 + 0.5 * t.cos() + 0.08 * (2.0 * t).cos())
            })
            .collect();
        let sum: f64 = w.iter().sum();
        w.iter_mut().for_each(|v| *v /= sum);
        w.into_iter().map(|v| v as f32).collect()
    };
    // A strange pair of rates would need a table larger than the sound.
    let table: Option<Vec<Vec<f32>>> =
        (up <= 4096).then(|| (0..up).into_par_iter().map(weights).collect());
    let n = ((input.len() as u64 * up) as f64 / down as f64).round() as usize;
    let last = input.len() as i64 - 1;
    (0..n)
        .into_par_iter()
        .with_min_len(4096)
        .map(|i| {
            let at = i as u64 * down;
            let (center, phase) = ((at / up) as i64, at % up);
            let own;
            let w: &[f32] = match &table {
                Some(t) => &t[phase as usize],
                None => {
                    own = weights(phase);
                    &own
                }
            };
            let first = center + 1 - half;
            if first >= 0 && center + half <= last {
                let s = &input[first as usize..=(center + half) as usize];
                s.iter().zip(w).map(|(a, b)| a * b).sum()
            } else {
                w.iter()
                    .enumerate()
                    .map(|(k, b)| input[(first + k as i64).clamp(0, last) as usize] * b)
                    .sum()
            }
        })
        .collect()
}

/// A second-order filter, normalised.
#[derive(Debug, Clone, Copy)]
pub struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
}

impl Biquad {
    fn new(b: [f64; 3], a0: f64, a: [f64; 2]) -> Self {
        Self {
            b: b.map(|v| v / a0),
            a: a.map(|v| v / a0),
        }
    }

    pub fn low_pass(rate: f64, frequency: f64, q: f64) -> Self {
        let w = 2.0 * std::f64::consts::PI * (frequency / rate).min(0.49);
        let (alpha, c) = (w.sin() / (2.0 * q), w.cos());
        Self::new(
            [(1.0 - c) / 2.0, 1.0 - c, (1.0 - c) / 2.0],
            1.0 + alpha,
            [-2.0 * c, 1.0 - alpha],
        )
    }

    pub fn high_pass(rate: f64, frequency: f64, q: f64) -> Self {
        let w = 2.0 * std::f64::consts::PI * (frequency / rate).min(0.49);
        let (alpha, c) = (w.sin() / (2.0 * q), w.cos());
        Self::new(
            [(1.0 + c) / 2.0, -(1.0 + c), (1.0 + c) / 2.0],
            1.0 + alpha,
            [-2.0 * c, 1.0 - alpha],
        )
    }

    pub fn run(&self, samples: &mut [f32]) {
        let (mut s1, mut s2) = (0f64, 0f64);
        for v in samples {
            let x = f64::from(*v);
            let y = self.b[0] * x + s1;
            s1 = self.b[1] * x - self.a[0] * y + s2;
            s2 = self.b[2] * x - self.a[1] * y;
            *v = y as f32;
        }
    }
}

/// The sound as a small loudspeaker of a radio gives it: mono, from 400 to
/// 3200 Hz, 4 dB down. Measured on the second pair of the songs of the car
/// radio (`docs/formats/audio.md` §16.1).
pub fn small_speaker(planes: &[Vec<f32>], rate: u32) -> Vec<f32> {
    let n = planes.iter().map(Vec::len).min().unwrap_or(0);
    let gain = db_gain(-4.0) as f32 / planes.len().max(1) as f32;
    let mut mono: Vec<f32> = (0..n)
        .map(|i| planes.iter().map(|p| p[i]).sum::<f32>() * gain)
        .collect();
    let rate = f64::from(rate);
    // Butterworth of the fourth and of the eighth order.
    for q in [0.541, 1.307] {
        Biquad::high_pass(rate, 400.0, q).run(&mut mono);
    }
    for q in [0.510, 0.601, 0.900, 2.563] {
        Biquad::low_pass(rate, 3200.0, q).run(&mut mono);
    }
    mono
}

/// Whether the channel pair `b` is the small loudspeaker version that the
/// game mixes in with pair `a`: nearly nothing below 200 Hz while `a` has it.
pub fn is_small_speaker(a: &[f32], b: &[f32], rate: u32) -> bool {
    // The share of the sound below 200 Hz.
    let low = |s: &[f32]| -> Option<f64> {
        let all = energy(s);
        if all < 1e-9 {
            return None;
        }
        let mut s = s.to_vec();
        for q in [0.541, 1.307] {
            Biquad::low_pass(f64::from(rate), 200.0, q).run(&mut s);
        }
        Some(energy(&s) / all)
    };
    match (low(a), low(b)) {
        (Some(a), Some(b)) => b < 0.01 && b < a * 0.1,
        _ => false,
    }
}

/// Mean square.
pub fn energy(samples: &[f32]) -> f64 {
    samples
        .iter()
        .map(|&v| f64::from(v) * f64::from(v))
        .sum::<f64>()
        / samples.len().max(1) as f64
}

pub fn peak(planes: &[Vec<f32>]) -> f64 {
    f64::from(
        planes
            .iter()
            .flatten()
            .fold(0f32, |m, v| if v.abs() > m { v.abs() } else { m }),
    )
}

pub fn db_gain(db: f64) -> f64 {
    10f64.powf(db / 20.0)
}

pub fn gain_db(gain: f64) -> f64 {
    20.0 * gain.max(1e-9).log10()
}

/// Integrated loudness of one or two channels, LUFS (ITU-R BS.1770: the
/// K filter, blocks of 400 ms, two gates). A sound shorter than a block is
/// one block. `None` for silence.
pub fn loudness(planes: &[Vec<f32>], rate: u32) -> Option<f64> {
    let n = planes.iter().map(Vec::len).min().unwrap_or(0);
    if n == 0 || rate == 0 {
        return None;
    }
    let weighted: Vec<Vec<f32>> = planes
        .par_iter()
        .map(|p| {
            let mut p = p[..n].to_vec();
            for f in k_filter(f64::from(rate)) {
                f.run(&mut p);
            }
            p
        })
        .collect();
    let block = (rate as usize * 2 / 5).min(n).max(1);
    let step = (block / 4).max(1);
    let powers: Vec<f64> = (0..=(n - block) / step)
        .map(|k| {
            weighted
                .iter()
                .map(|p| energy(&p[k * step..k * step + block]))
                .sum()
        })
        .collect();
    let lufs = |p: f64| -0.691 + 10.0 * p.max(1e-12).log10();
    let mean = |gate: f64| -> Option<f64> {
        let kept: Vec<f64> = powers.iter().copied().filter(|&p| lufs(p) > gate).collect();
        (!kept.is_empty()).then(|| kept.iter().sum::<f64>() / kept.len() as f64)
    };
    let first = mean(-70.0)?;
    mean(lufs(first) - 10.0).map(lufs)
}

/// The K filter of BS.1770 at any rate: a high shelf and a high pass.
fn k_filter(rate: f64) -> [Biquad; 2] {
    let pi = std::f64::consts::PI;
    let (f0, g, q) = (
        1_681.974_450_955_533,
        3.999_843_853_973_347,
        0.707_175_236_955_419_6,
    );
    let k = (pi * f0 / rate).tan();
    let vh = 10f64.powf(g / 20.0);
    let vb = vh.powf(0.499_666_774_154_541_6);
    let a0 = 1.0 + k / q + k * k;
    let shelf = Biquad::new(
        [
            vh + vb * k / q + k * k,
            2.0 * (k * k - vh),
            vh - vb * k / q + k * k,
        ],
        a0,
        [2.0 * (k * k - 1.0), 1.0 - k / q + k * k],
    );
    let (f0, q) = (38.135_470_876_024_44, 0.500_327_037_323_877_3);
    let k = (pi * f0 / rate).tan();
    let a0 = 1.0 + k / q + k * k;
    // The numerator is not normalised in the standard.
    let pass = Biquad::new(
        [a0, -2.0 * a0, a0],
        a0,
        [2.0 * (k * k - 1.0), 1.0 - k / q + k * k],
    );
    [shelf, pass]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(rate: u32, frequency: f64, amplitude: f64, seconds: f64) -> Vec<f32> {
        (0..(seconds * f64::from(rate)) as usize)
            .map(|i| {
                let t = i as f64 / f64::from(rate);
                (amplitude * (2.0 * std::f64::consts::PI * frequency * t).sin()) as f32
            })
            .collect()
    }

    #[test]
    fn the_reference_tone_has_its_loudness_at_every_rate() {
        // BS.1770: 997 Hz at 0 dBFS in one channel is -3.01 LUFS.
        for rate in [22_050, 32_000, 44_100, 48_000] {
            let l = loudness(&[sine(rate, 997.0, 1.0, 3.0)], rate).unwrap();
            assert!((l + 3.01).abs() < 0.1, "{rate}: {l}");
        }
        let both = vec![sine(48_000, 997.0, 0.1, 3.0); 2];
        assert!((loudness(&both, 48_000).unwrap() + 20.0).abs() < 0.1);
        assert_eq!(loudness(&[vec![0.0; 48_000]], 48_000), None);
        // Silence around a sound does not make it quieter.
        let mut gated = vec![0f32; 96_000];
        gated.extend(sine(48_000, 997.0, 0.5, 2.0));
        let l = loudness(&[gated], 48_000).unwrap();
        assert!((l + 9.03).abs() < 0.6, "{l}");
        assert!(loudness(&[sine(48_000, 997.0, 0.5, 0.1)], 48_000).is_some());
    }

    #[test]
    fn resampling_keeps_what_fits_and_removes_what_does_not() {
        for (from, to) in [(44_100, 32_000), (48_000, 32_000), (22_050, 32_000)] {
            let out = resample(&sine(from, 1000.0, 0.5, 1.0), from, to);
            assert_eq!(out.len(), to as usize);
            let middle = &out[2000..out.len() - 2000];
            assert!((energy(middle).sqrt() - 0.5 / 2f64.sqrt()).abs() < 1e-3);
            // Against the exact tone.
            let want = sine(to, 1000.0, 0.5, 1.0);
            let error: Vec<f32> = middle
                .iter()
                .zip(&want[2000..])
                .map(|(a, b)| a - b)
                .collect();
            assert!(gain_db(energy(&error).sqrt()) < -70.0, "{from} -> {to}");
        }
        let high = resample(&sine(48_000, 20_000.0, 0.5, 1.0), 48_000, 32_000);
        assert!(gain_db(energy(&high[2000..30_000]).sqrt()) < -60.0);
    }

    #[test]
    fn the_small_loudspeaker_is_made_and_recognised() {
        let rate = 32_000;
        let mix = |fs: &[f64]| -> Vec<f32> {
            let parts: Vec<Vec<f32>> = fs.iter().map(|&f| sine(rate, f, 0.2, 2.0)).collect();
            (0..parts[0].len())
                .map(|i| parts.iter().map(|p| p[i]).sum())
                .collect()
        };
        let song = mix(&[80.0, 1000.0, 8000.0]);
        let small = small_speaker(&[song.clone(), song.clone()], rate);
        assert!(is_small_speaker(&song, &small, rate));
        assert!(!is_small_speaker(&song, &song, rate));
        // 1 kHz stays (4 dB down), the bass and the treble go.
        let level = |f: f64| {
            let one = sine(rate, f, 0.5, 2.0);
            let out = small_speaker(std::slice::from_ref(&one), rate);
            gain_db((energy(&out[8000..]) / energy(&one[8000..])).sqrt())
        };
        assert!((level(1000.0) + 4.0).abs() < 1.0);
        assert!(level(100.0) < -40.0 && level(6000.0) < -40.0);
    }
}
