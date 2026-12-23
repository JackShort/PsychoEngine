//! Measurement of the final quantized stereo pair. Statistics include every
//! sample. The spectrogram uses an explicitly bounded set of analysis frames.
use crate::{
    RATE,
    dsp::Biquad,
    sound::{Clip, Frame},
    wav::Bake,
};
use serde_json::{Value, json};
use std::f64::consts::TAU;

pub const FFT: usize = 4096;
const HOP: usize = 512;
const MAX_WINDOWS: usize = 96;
const EDGES: [usize; 9] = [0, 80, 250, 500, 2000, 5000, 12000, 20000, 24000];

fn db(power: f64) -> Option<f64> {
    (power > 0.).then(|| 10. * libm::log10(power))
}

fn units(v: f64) -> f64 {
    10. * libm::log10(v) - 0.691
}

struct Loudness {
    shelf: Biquad,
    highpass: Biquad,
    sum: f64,
    pending: f64,
    count: usize,
    hops: Vec<f64>,
}

impl Loudness {
    const STEP: usize = RATE / 10;

    fn new() -> Self {
        Self {
            // Fixed 48 kHz K-weighting. Stereo L/R channel weights are 1.
            shelf: Biquad::new(
                [1.53512485958697, -2.69169618940638, 1.19839281085285],
                [-1.69065929318241, 0.73248077421585],
            ),
            highpass: Biquad::new([1., -2., 1.], [-1.99004745483398, 0.99007225036621]),
            sum: 0.,
            pending: 0.,
            count: 0,
            hops: vec![],
        }
    }

    fn observe(&mut self, f: [f64; 2]) {
        let [a, b] = self.highpass.tick(self.shelf.tick(f));
        self.pending += a * a + b * b;
        self.count += 1;
        if self.count.is_multiple_of(Self::STEP) {
            self.hops.push(self.pending);
            self.sum += self.pending;
            self.pending = 0.;
        }
    }

    fn report(&self) -> Value {
        let ungated = (self.sum + self.pending) / self.count as f64;
        let windows = self.hops.len().saturating_sub(3);
        let absolute = libm::pow(10., (-70. + 0.691) / 10.);
        let blocks: Vec<f64> = self
            .hops
            .windows(4)
            .map(|w| w.iter().sum::<f64>() / (4 * Self::STEP) as f64)
            .filter(|v| *v > absolute)
            .collect();
        let mut passed = 0;
        let mut final_energy = 0.;
        if !blocks.is_empty() {
            let relative = 0.1 * blocks.iter().sum::<f64>() / blocks.len() as f64;
            for b in &blocks {
                if *b > relative {
                    passed += 1;
                    final_energy += b;
                }
            }
        }
        json!({
            "lufs": (passed > 0).then(|| units(final_energy / passed as f64)),
            "ungatedLufs": (ungated > 0.).then(|| units(ungated)),
            "status": if windows == 0 { "shorterThanWindow" } else if passed == 0 { "belowGate" } else { "measured" },
            "windowFrames": 4 * Self::STEP,
            "hopFrames": Self::STEP,
            "gateLufs": -70,
            "relativeGateLu": -10,
            "windows": windows,
            "accepted": passed
        })
    }
}

pub struct Kernel {
    hann: Vec<f64>,
    reverse: Vec<usize>,
    roots: Vec<[f64; 2]>,
}

impl Default for Kernel {
    fn default() -> Self {
        Self::new()
    }
}

impl Kernel {
    pub fn new() -> Self {
        let hann = (0..FFT)
            .map(|i| 0.5 - 0.5 * libm::cos(TAU * i as f64 / (FFT - 1) as f64))
            .collect();
        let reverse = (0..FFT)
            .map(|i| i.reverse_bits() >> (usize::BITS - FFT.trailing_zeros()))
            .collect();
        let roots = (0..FFT / 2)
            .map(|i| {
                let (s, c) = libm::sincos(-TAU * i as f64 / FFT as f64);
                [c, s]
            })
            .collect();
        Self {
            hann,
            reverse,
            roots,
        }
    }

    /// Input is already in bit-reversed order. Pack L+iR into one transform.
    /// Combining mirror-bin powers recovers total stereo energy, including
    /// side-only signals that would vanish in a conventional mono sum.
    fn transform(&self, z: &mut [[f64; 2]]) {
        let mut n = 2;
        while n <= FFT {
            for block in z.chunks_exact_mut(n) {
                let (left, right) = block.split_at_mut(n / 2);
                for (i, (a, b)) in left.iter_mut().zip(right).enumerate() {
                    let [c, s] = self.roots[i * (FFT / n)];
                    let x = c * b[0] - s * b[1];
                    let y = s * b[0] + c * b[1];
                    *b = [a[0] - x, a[1] - y];
                    a[0] += x;
                    a[1] += y;
                }
            }
            n *= 2;
        }
    }

    fn spectrum(&self, data: &[Frame], dc: [f64; 2], images: bool) -> (Value, Vec<Vec<f32>>) {
        let n = data.len();
        let columns = n.div_ceil(HOP).clamp(1, MAX_WINDOWS);
        let spacing = RATE as f64 / FFT as f64;
        let mut grid = Vec::with_capacity(columns);
        let mut power = vec![0.0f64; FFT / 2 + 1];
        let mut z = vec![[0.; 2]; FFT];
        let mag = |v: [f64; 2]| v[0] * v[0] + v[1] * v[1];
        for col in 0..columns {
            let center = (2 * col + 1) * n / (2 * columns);
            let start = center.saturating_sub(FFT / 2);
            let end = (center + FFT / 2).min(n);
            let mut energy = 0.;
            let mut coherent = 0.;
            z.fill([0.; 2]);
            for (j, frame) in data[start..end].iter().enumerate() {
                let i = j + start + FFT / 2 - center;
                let w = self.hann[i];
                coherent += w;
                energy += w * w;
                z[self.reverse[i]] = [w * (frame[0] as f64 - dc[0]), w * (frame[1] as f64 - dc[1])];
            }
            self.transform(&mut z);
            let scale = 1. / (2. * FFT as f64 * energy * columns as f64);
            let amp = 1. / (coherent * coherent);
            let mut row = if images {
                Vec::with_capacity(power.len())
            } else {
                vec![]
            };
            for (i, p) in power.iter_mut().enumerate() {
                let e = if i == 0 || i == FFT / 2 {
                    mag(z[i])
                } else {
                    mag(z[i]) + mag(z[FFT - i])
                };
                *p += scale * e;
                if images {
                    row.push((e * amp) as f32);
                }
            }
            if images {
                grid.push(row);
            }
        }
        let mut strongest = 1;
        let mut total = 0.;
        let mut moment = 0.;
        let mut band = 0;
        let mut levels = [0.; EDGES.len() - 1];
        for (i, &p) in power.iter().enumerate().skip(1) {
            let hz = i as f64 * spacing;
            if p > power[strongest] {
                strongest = i;
            }
            if band + 1 < levels.len() && hz >= EDGES[band + 1] as f64 {
                band += 1;
            }
            levels[band] += p;
            total += p;
            moment += p * hz;
        }
        let rolloff = if total > 0. {
            let mut cumulative = 0.;
            (1..power.len())
                .find(|&i| {
                    cumulative += power[i];
                    cumulative >= total * 0.95
                })
                .map(|i| i as f64 * spacing)
        } else {
            None
        };
        let dominant = if n < 128 || total <= 1e-18 {
            None
        } else {
            let k = strongest;
            let mut delta = 0.;
            if k > 1 && k + 1 < power.len() {
                let [l, c, r] =
                    [power[k - 1], power[k], power[k + 1]].map(|p| libm::log(p.max(1e-30)));
                let h = l + r - 2. * c;
                if h < 0. {
                    delta = (0.5 * (l - r) / h).clamp(-0.5, 0.5);
                }
            }
            Some((k as f64 + delta) * spacing)
        };
        let bands: Vec<_> = levels
            .iter()
            .enumerate()
            .map(|(i, &p)| {
                json!({
                    "loHz": EDGES[i], "hiHz": EDGES[i + 1], "rmsDbfs": db(p)
                })
            })
            .collect();
        let result = json!({
            "window": "hann", "fftFrames": FFT, "windowCenters": "uniformMidpoints",
            "windows": columns, "binHz": spacing, "dcRemoved": true,
            "dominantHz": dominant, "centroidHz": (total > 0.).then(|| moment / total), "rolloff95Hz": rolloff,
            "bands": bands
        });
        (result, grid)
    }
}

/// Compare the wrap step and change of slope with natural motion within
/// the first and last two milliseconds. A periodic sine need not have two
/// identical end samples, so the raw step alone is not a click detector.
fn seam(data: &[Frame]) -> Value {
    let n = data.len();
    if n < 2 {
        return Value::Null;
    }
    let mut step = 0.0f64;
    let mut residual = 0.0f64;
    let mut energy = 0.;
    let width = (n - 1).min(RATE / 500);
    for c in 0..2 {
        let jump = (data[0][c] - data[n - 1][c]) as f64;
        let l = (data[n - 1][c] - data[n - 2][c]) as f64;
        let r = (data[1][c] - data[0][c]) as f64;
        step = step.max(jump.abs());
        residual = residual.max((jump - 0.5 * (l + r)).abs());
        for i in 0..width {
            let a = (data[i + 1][c] - data[i][c]) as f64;
            let b = (data[n - 1 - i][c] - data[n - 2 - i][c]) as f64;
            energy += a * a + b * b;
        }
    }
    let rms = (energy / (4 * width) as f64).sqrt();
    json!({"step": step, "residual": residual, "neighborRmsStep": rms,
        "relativeStep": (rms > 0.).then(|| step / rms), "windowFrames": width})
}

pub struct Measurement {
    pub report: Value,
    pub grid: Vec<Vec<f32>>,
}

pub fn measure(k: &Kernel, clip: &Clip, encoded: Bake, images: bool) -> Measurement {
    let n = clip.len();
    let mut loud = Loudness::new();
    let mut sum = [0.; 2];
    let mut energy = [0.; 2];
    let mut peak = [0.0f64; 2];
    let mut product = 0.;
    let mut rails = 0usize;
    for frame in &clip.data {
        let pair = frame.map(f64::from);
        loud.observe(pair);
        product += pair[0] * pair[1];
        for (i, x) in pair.into_iter().enumerate() {
            peak[i] = peak[i].max(x.abs());
            sum[i] += x;
            energy[i] += x * x;
            rails += usize::from(x == -1. || x == 32767. / 32768.);
        }
    }
    let dc = sum.map(|s| s / n as f64);
    let norm = (energy[0] * energy[1]).sqrt();
    let max = peak[0].max(peak[1]);
    let mean = (energy[0] + energy[1]) / (2 * n) as f64;
    let (spectrum, grid) = k.spectrum(&clip.data, dc, images);
    let loops: Vec<_> = clip
        .marks
        .loops
        .iter()
        .map(|r| {
            json!({
                "start": r.start, "end": r.end, "seam": seam(&clip.data[r.start..r.end])
            })
        })
        .collect();
    let report = json!({
        "frames": n, "seconds": n as f64 / RATE as f64, "sampleRate": RATE, "channels": 2,
        "peak": max, "peakDbfs": db(max * max), "rms": mean.sqrt(), "rmsDbfs": db(mean),
        "crestDb": if mean > 0. { db(max * max / mean) } else { None },
        "preEncodePeak": encoded.peak, "clippedSamples": encoded.clipped, "fullScaleSamples": rails,
        "channelPeak": peak, "channelRmsDbfs": energy.map(|v| db(v / n as f64)), "dc": dc,
        "stereoCorrelation": (norm > 0.).then(|| (product / norm).clamp(-1., 1.)),
        "loudness": loud.report(), "spectrum": spectrum, "seam": seam(&clip.data),
        "markers": clip.marks.markers, "loops": loops
    });
    Measurement { report, grid }
}

pub fn delta(a: &Clip, b: &Clip, before: &Value, after: &Value) -> Value {
    let n = a.len().min(b.len());
    let mut sum = 0.;
    let mut peak = 0.0f64;
    let mut xx = 0.;
    let mut yy = 0.;
    let mut xy = 0.;
    for (old, new) in a.data.iter().zip(&b.data) {
        for i in 0..2 {
            let x = old[i] as f64;
            let y = new[i] as f64;
            let e = y - x;
            sum += e * e;
            peak = peak.max(e.abs());
            xx += x * x;
            yy += y * y;
            xy += x * y;
        }
    }
    let change = |s: &str| -> Option<f64> {
        Some(after.pointer(s)?.as_f64()? - before.pointer(s)?.as_f64()?)
    };
    let rms = sum / (2 * n) as f64;
    json!({
        "frames": b.len() as i64 - a.len() as i64,
        "seconds": change("/seconds"), "peakDb": change("/peakDbfs"), "rmsDb": change("/rmsDbfs"),
        "loudnessLu": change("/loudness/lufs"), "clippedSamples": change("/clippedSamples"),
        "dominantHz": change("/spectrum/dominantHz"), "centroidHz": change("/spectrum/centroidHz"),
        "seamStep": change("/seam/step"), "seamResidual": change("/seam/residual"),
        "alignedFrames": n, "differencePeak": peak, "differenceRms": rms.sqrt(), "differenceRmsDbfs": db(rms),
        "correlation": (xx * yy > 0.).then(|| (xy / (xx * yy).sqrt()).clamp(-1., 1.))
    })
}
