//! Offline, fixed sample-clock stereo DSP. The graph never clips between
//! operations. Delays, filters, detector and feedback histories start at rest.
use crate::{
    RATE,
    recipe::{EqKind, Filter},
    sound::Frame,
};

const FS: f64 = RATE as f64;

pub fn gain(db: f32) -> f32 {
    libm::exp2f(db * (1. / 6.020_6))
}

pub fn amplify(data: &mut [Frame], k: f32) {
    for [l, r] in data {
        *l *= k;
        *r *= k;
    }
}

pub fn normalize(data: &mut [Frame], target: f32) {
    let peak = data.iter().flatten().fold(0.0_f32, |a, v| a.max(v.abs()));
    if peak > 0. {
        let k = gain(target).min(32767. / 32768.) as f64 / peak as f64;
        for s in data.iter_mut().flatten() {
            *s = (*s as f64 * k) as f32;
        }
    }
}

/// Direct form II transposed with double precision history. `a0` is 1.
pub struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    z: [[f64; 2]; 2],
}

impl Biquad {
    pub fn new(b: [f64; 3], a: [f64; 2]) -> Self {
        Self {
            b,
            a,
            z: [[0.; 2]; 2],
        }
    }

    fn normalized(b: [f64; 3], a: [f64; 3]) -> Self {
        Self::new(b.map(|v| v / a[0]), [a[1] / a[0], a[2] / a[0]])
    }

    #[inline]
    pub fn tick(&mut self, frame: [f64; 2]) -> [f64; 2] {
        let mut out = [0.; 2];
        for i in 0..2 {
            let x = frame[i];
            let y = self.b[0] * x + self.z[0][i];
            self.z[0][i] = self.b[1] * x - self.a[0] * y + self.z[1][i];
            self.z[1][i] = self.b[2] * x - self.a[1] * y;
            out[i] = y;
        }
        out
    }

    pub fn apply(mut self, data: &mut [Frame]) {
        for f in data {
            *f = self.tick(f.map(f64::from)).map(|v| v as f32);
        }
    }

    fn shape(hz: f32, q: f32) -> (f64, f64) {
        let (s, c) = libm::sincos(std::f64::consts::TAU * hz as f64 / FS);
        (s / (2. * q as f64), c)
    }

    pub fn filter(kind: Filter, hz: f32, q: f32) -> Self {
        let (a, c) = Self::shape(hz, q);
        let b = match kind {
            Filter::Lowpass => [(1. - c) * 0.5, 1. - c, (1. - c) * 0.5],
            Filter::Highpass => [(1. + c) * 0.5, -1. - c, (1. + c) * 0.5],
            Filter::Bandpass => [a, 0., -a],
            Filter::Notch => [1., -2. * c, 1.],
        };
        Self::normalized(b, [1. + a, -2. * c, 1. - a])
    }

    pub fn equalizer(kind: EqKind, hz: f32, q: f32, db: f32) -> Self {
        let (a, c) = Self::shape(hz, q);
        let g = libm::pow(10., db as f64 / 40.);
        let h = g + 1.;
        let l = g - 1.;
        let d = 2. * g.sqrt() * a;
        match kind {
            EqKind::Peak => Self::normalized(
                [1. + a * g, -2. * c, 1. - a * g],
                [1. + a / g, -2. * c, 1. - a / g],
            ),
            EqKind::LowShelf => Self::normalized(
                [
                    g * (h - l * c + d),
                    2. * g * (l - h * c),
                    g * (h - l * c - d),
                ],
                [h + l * c + d, -2. * (l + h * c), h + l * c - d],
            ),
            EqKind::HighShelf => Self::normalized(
                [
                    g * (h + l * c + d),
                    -2. * g * (l + h * c),
                    g * (h + l * c - d),
                ],
                [h - l * c + d, 2. * (l - h * c), h - l * c - d],
            ),
        }
    }
}

/// Linked peak detector, soft knee in dB and independent exponential gain
/// attack and release. A hard knee and instantaneous attack are valid.
pub fn compress(
    data: &mut [Frame],
    threshold: f32,
    ratio: f32,
    attack_ms: f32,
    release_ms: f32,
    knee: f32,
    makeup: f32,
) {
    let smooth = |ms: f32| {
        if ms == 0. {
            1.
        } else {
            -libm::expm1f(-1000. / (ms * RATE as f32))
        }
    };
    let up = smooth(attack_ms);
    let down = smooth(release_ms);
    let slope = 1. - 1. / ratio;
    let min_level = gain(threshold - knee * 0.5);
    let mut reduction = 0.;
    for f in data {
        let peak = f[0].abs().max(f[1].abs());
        let target = if peak <= min_level {
            0.
        } else {
            let x = 20. * libm::log10f(peak) - threshold;
            if x >= knee * 0.5 || knee == 0. {
                x.max(0.) * slope
            } else {
                let y = x + knee * 0.5;
                slope * y * y / (2. * knee)
            }
        };
        let w = if target > reduction { up } else { down };
        reduction += (target - reduction) * w;
        let k = gain(makeup - reduction);
        f[0] *= k;
        f[1] *= k;
    }
}

/// First-order antiderivative antialiasing of x/sqrt(1+x²). Rationalizing
/// the divided difference avoids any near-zero denominator branch.
pub fn distort(data: &mut [Frame], drive_db: f32, mix: f32) {
    if mix == 0. || data.is_empty() {
        return;
    }
    let k = gain(drive_db);
    let mut prev = data[0].map(|v| v * k);
    let mut prev_root = prev.map(|x| (1. + x * x).sqrt());
    for f in data {
        for c in 0..2 {
            let x = f[c] * k;
            let root = (1. + x * x).sqrt();
            let y = (x + prev[c]) / (root + prev_root[c]);
            f[c] = f[c] * (1. - mix) + y * mix;
            prev[c] = x;
            prev_root[c] = root;
        }
    }
}

pub fn delay(data: &mut [Frame], delay_ms: f32, feedback: f32, mix: f32, ping_pong: bool) {
    if mix == 0. {
        return;
    }
    let d = delay_ms * 48.;
    let whole = d as usize;
    let frac = d - whole as f32;
    let size = whole + 2;
    let mut ring = vec![[0.; 2]; size];
    let mut at = 0;
    for f in data {
        let a = ring[(at + 2) % size];
        let b = ring[(at + 1) % size];
        let l = a[0] + frac * (b[0] - a[0]);
        let r = a[1] + frac * (b[1] - a[1]);
        ring[at] = if ping_pong {
            [
                (f[0] + f[1]) * 0.5 + feedback * r,
                (f[0] - f[1]) * 0.5 + feedback * l,
            ]
        } else {
            [f[0] + feedback * l, f[1] + feedback * r]
        };
        f[0] = f[0] * (1. - mix) + l * mix;
        f[1] = f[1] * (1. - mix) + r * mix;
        at += 1;
        if at == size {
            at = 0;
        }
    }
}

const INV_SQRT8: f32 = std::f32::consts::FRAC_1_SQRT_2 * 0.5;

fn scatter(mut x: [f32; 8]) -> [f32; 8] {
    for stride in [1, 2, 4] {
        for i in (0..8).step_by(2 * stride) {
            for j in i..i + stride {
                let a = x[j];
                let b = x[j + stride];
                x[j] = a + b;
                x[j + stride] = a - b;
            }
        }
    }
    x.map(|v| v * INV_SQRT8)
}

/// Stereo eight-line feedback delay network. The orthonormal matrix does
/// not add energy. Independent delay gains reach -60 dB in the requested
/// low-frequency decay time. Damping shortens the high-frequency decay.
pub fn reverb(data: &mut [Frame], decay: f32, damping: f32, predelay_ms: f32, mix: f32) {
    if mix == 0. {
        return;
    }
    const LENGTHS: [usize; 8] = [1187, 1361, 1483, 1607, 1709, 1847, 1999, 2131];
    let feedback = LENGTHS.map(|n| gain(-60. * n as f32 / (decay * RATE as f32)));
    let mut lines = LENGTHS.map(|n| vec![0.0f32; n]);
    let mut heads = [0usize; 8];
    let mut filtered = [0.0f32; 8];
    let pre = (predelay_ms * 48.).round() as usize;
    let mut initial = vec![[0.; 2]; pre + 961];
    let mut pos = 0;
    for f in data {
        let len = initial.len();
        initial[pos] = *f;
        let tap = |i| initial[(pos + len - pre - i) % len];
        let [l, r] = tap(0);
        // Sparse early arrivals precede the diffuse return. Their distinct
        // channel timings give a mono input a stereo field.
        let early_l = 0.31 * tap(319)[1] - 0.19 * tap(677)[0] + 0.13 * tap(859)[1];
        let early_r = 0.31 * tap(373)[0] - 0.19 * tap(617)[1] + 0.13 * tap(919)[0];
        pos += 1;
        if pos == len {
            pos = 0;
        }
        for i in 0..8 {
            let x = lines[i][heads[i]];
            filtered[i] += (x - filtered[i]) * (1. - damping);
        }
        let diffuse = scatter(filtered);
        for i in 0..8 {
            let source = if i & 1 == 0 { l + r } else { l - r };
            lines[i][heads[i]] = INV_SQRT8 * source + feedback[i] * diffuse[i];
            heads[i] += 1;
            if heads[i] == LENGTHS[i] {
                heads[i] = 0;
            }
        }
        f[0] = (1. - mix) * f[0] + mix * (early_l + 1.2 * diffuse[2]);
        f[1] = (1. - mix) * f[1] + mix * (early_r + 1.2 * diffuse[5]);
    }
}
