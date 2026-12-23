//! Stereo-linked sample-rate conversion and waveform similarity overlap-add.
//! Only resampling changes the frequency scale. The time warp copies adjacent
//! source samples at unit speed and re-aligns grains on both channels together.
use crate::sound::Frame;
use std::f64::consts::PI;

const PHASES: usize = 256;

/// Blackman-windowed low-pass sinc. Recurrences avoid evaluating two
/// transcendentals for every coefficient. Unit DC gain at every phase.
fn kernels<const N: usize>(cutoff: f64) -> Vec<[f32; N]> {
    let mut table = Vec::with_capacity(PHASES + 1);
    let step = PI / (N / 2) as f64;
    let (ds, dc) = libm::sincos(PI * cutoff);
    let (dws, dwc) = libm::sincos(step);
    for p in 0..=PHASES {
        let mut x = 1. - (N / 2) as f64 - (p as f64 / PHASES as f64);
        let (mut s, mut c) = libm::sincos(x * PI * cutoff);
        let (mut ws, mut wc) = libm::sincos(x * step);
        let mut row = [0.; N];
        let mut sum = 0.;
        for y in &mut row {
            let sinc = if x == 0. { cutoff } else { s / (PI * x) };
            let window = 0.34 + 0.50 * wc + 0.16 * wc * wc;
            let z = sinc * window;
            *y = z as f32;
            sum += z;
            (s, c) = (s * dc + c * ds, c * dc - s * ds);
            (ws, wc) = (ws * dwc + wc * dws, wc * dwc - ws * dws);
            x += 1.;
        }
        for v in &mut row {
            *v /= sum as f32;
        }
        table.push(row);
    }
    table
}

#[inline(always)]
fn mirror(i: isize, n: usize) -> usize {
    let j = i.rem_euclid((2 * n) as isize) as usize;
    j.min(2 * n - 1 - j)
}

fn convert<const N: usize>(src: &[Frame], out: usize) -> Vec<Frame> {
    let ratio = src.len() as f64 / out as f64;
    // Keep a transition band below Nyquist when decimating.
    let cutoff = if ratio <= 1. { 1. } else { 0.935 / ratio };
    let table = kernels::<N>(cutoff);
    let mut dst = Vec::with_capacity(out);
    for j in 0..out {
        let p = (j as f64 + 0.5) * ratio - 0.5;
        let anchor = p.floor();
        let start = anchor as isize + 1 - (N / 2) as isize;
        let phi = (p - anchor) * PHASES as f64;
        let i = (phi as usize).min(PHASES - 1);
        let a = &table[i];
        let b = &table[i + 1];
        let f = (phi - i as f64) as f32;
        let mut pair = [0., 0.];
        let mut add = |k: usize, sample: Frame| {
            let w = a[k] + f * (b[k] - a[k]);
            pair[0] += sample[0] * w;
            pair[1] += sample[1] * w;
        };
        if start >= 0 && (start as usize) + N <= src.len() {
            for (k, &s) in src[start as usize..][..N].iter().enumerate() {
                add(k, s);
            }
        } else {
            for k in 0..N {
                add(k, src[mirror(start + k as isize, src.len())]);
            }
        }
        dst.push(pair);
    }
    dst
}

pub fn resample(src: &[Frame], out: usize) -> Vec<Frame> {
    if src.len() == out {
        return src.to_vec();
    }
    if src.len() > out * 2 {
        convert::<128>(src, out)
    } else {
        convert::<64>(src, out)
    }
}

/// Shared similarity keeps left/right timing coherent, even for anti-phase
/// signals. The soft displacement penalty bounds drift in stationary sections.
fn alignment(old: &[Frame], src: &[Frame], predicted: usize, max_start: usize) -> usize {
    let radius = (old.len() * 3 / 4).min(768);
    let left = predicted.saturating_sub(radius);
    let right = max_start.min(predicted + radius);
    let scale = 0.025 / ((radius * radius).max(1) as f32);
    let metric = |at: usize, stride: usize| {
        let other = &src[at..at + old.len()];
        let mut dot = 0.0f32;
        let mut norm = 1.0e-18f32;
        for i in (0..old.len()).step_by(stride) {
            let [x, y] = old[i];
            let [a, b] = other[i];
            dot += x * a + y * b;
            norm += x * x + y * y + a * a + b * b;
        }
        let d = at.abs_diff(predicted) as f32;
        2. * dot / norm - scale * d * d
    };
    let mut best = predicted;
    let mut score = metric(predicted, 7);
    for at in (left..=right).step_by(6) {
        let v = metric(at, 7);
        if v > score {
            score = v;
            best = at;
        }
    }
    let coarse = best;
    best = predicted;
    score = metric(predicted, 1);
    for at in coarse.saturating_sub(6).max(left)..=(coarse + 6).min(right) {
        let v = metric(at, 1);
        if v > score {
            score = v;
            best = at;
        }
    }
    best
}

fn grains(src: &[Frame], out: usize) -> Vec<Frame> {
    if src.len() == out {
        return src.to_vec();
    }
    let h = 1024.min(src.len() / 4).min(out / 4);
    debug_assert!(h >= 2);
    let weights: Vec<f32> = (0..h)
        .map(|i| (0.5 - 0.5 * libm::cos(PI * i as f64 / (h - 1) as f64)) as f32)
        .collect();
    let mut dst = vec![[0.; 2]; out];
    dst[..2 * h].copy_from_slice(&src[..2 * h]);
    let mut pos = h;
    while pos + h < out {
        let size = (out - pos).min(2 * h);
        let last = src.len() - size;
        let predicted = crate::sound::scaled(pos, out, src.len()).min(last);
        let offset = alignment(&dst[pos..pos + h], src, predicted, last);
        for j in 0..h {
            let a = &mut dst[pos + j];
            let b = src[offset + j];
            a[0] += weights[j] * (b[0] - a[0]);
            a[1] += weights[j] * (b[1] - a[1]);
        }
        dst[pos + h..pos + size].copy_from_slice(&src[offset + h..offset + size]);
        pos += h;
    }
    dst
}

pub fn stretch(src: &[Frame], out: usize) -> Vec<Frame> {
    if out > src.len() * 2 {
        grains(&grains(src, src.len() * 2), out)
    } else if src.len() > 2 * out {
        grains(&grains(src, src.len() / 2), out)
    } else {
        grains(src, out)
    }
}

pub fn pitch(src: &[Frame], semitones: f32) -> Vec<Frame> {
    let n = src.len();
    if semitones == 0. {
        return src.to_vec();
    }
    let k = libm::exp2((semitones.abs() as f64) / 12.);
    // Work through the shorter intermediate in either direction. No extra
    // input padding, no clock drift, and the output length is always exact.
    let short = (n as f64 / k).round() as usize;
    if semitones > 0. {
        stretch(&resample(src, short), n)
    } else {
        resample(&stretch(src, short), n)
    }
}
