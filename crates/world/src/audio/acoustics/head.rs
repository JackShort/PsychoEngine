//! Structural head-related transfer function after Brown and Duda, "A
//! structural model for binaural sound synthesis" (IEEE Trans. Speech and
//! Audio Processing, 1998). A rigid sphere supplies the interaural delay and
//! a one-pole, one-zero head shadow per ear. Five pinna reflections whose
//! delays depend on azimuth and elevation supply the height cue. It needs no
//! measured data set, is continuous in direction and costs two short filters
//! and twelve delay taps per voice.
use super::*;
#[cfg(target_arch = "x86_64")]
use crate::audio::lanes::Four;

pub const TAPS: usize = 5;
const LINE: usize = 256;
/// Reflection gain, then A, B and D of the pinna delay
/// `A cos(θ/2) sin(D (90° − φ)) + B` in 44.1 kHz samples.
const PINNA: [[f32; 4]; TAPS] = [
    [0.5, 1., 2., 1.],
    [-1., 5., 4., 0.5],
    [0.5, 5., 7., 0.5],
    [-0.25, 5., 11., 0.5],
    [0.25, 5., 13., 0.5],
];
const RESCALE: f32 = HZ / 44100.;
/// High-frequency gain of the shadowed ear and the angle of deepest shadow.
const ALPHA_MIN: f32 = 0.1;
const THETA_MIN: f32 = 150.;
/// Extra high-frequency loss directly behind, standing in for the pinna flange.
const REAR: f32 = 0.3;

/// Direction-dependent values of one control point. Delays are in samples.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ears {
    pub delay: [f32; 2],
    pub alpha: [f32; 2],
    pub pinna: [f32; TAPS],
}

/// `x`, `y` and `z` are the unit direction to the source along the listener's
/// right, up and forward axes. Index 0 is the left ear.
pub fn ears(x: f32, y: f32, z: f32, radius: f32, c: f32) -> Ears {
    let travel = radius / c * HZ;
    let right = arc(x);
    let ear = |theta: f32, cos: f32| {
        let delay = if cos > 0. {
            1. - cos
        } else {
            1. + theta - std::f32::consts::FRAC_PI_2
        };
        let shade = Vec2::from_angle(theta * (180. / THETA_MIN)).x;
        let alpha = (1. + ALPHA_MIN / 2.) + (1. - ALPHA_MIN / 2.) * shade;
        (travel * delay, alpha * (1. - REAR * (-z).max(0.)))
    };
    let (dl, al) = ear(std::f32::consts::PI - right, -x);
    let (dr, ar) = ear(right, x);
    let half_azimuth = Vec2::from_angle(0.5 * vec2(z, x).to_angle()).x;
    let polar = std::f32::consts::FRAC_PI_2 - vec2((x * x + z * z).sqrt(), y).to_angle();
    Ears {
        delay: [dl, dr],
        alpha: [al, ar],
        pinna: PINNA.map(|[_, a, b, d]| {
            RESCALE * (a * half_azimuth * Vec2::from_angle(d * polar).y + b)
        }),
    }
}

/// Bilinear head-shadow coefficients shared by both ears of one listener.
#[derive(Clone, Copy, Debug)]
pub struct Shadow {
    k0: f32,
    k1: f32,
    a1: f32,
}
impl Shadow {
    pub fn new(radius: f32, c: f32) -> Self {
        let w = c / radius;
        Self {
            k0: w / (w + HZ),
            k1: HZ / (w + HZ),
            a1: (w - HZ) / (w + HZ),
        }
    }
}

/// Mono delay line with a third-order Lagrange read for the direct sound and
/// linear reads for the weaker reflections.
pub struct Binaural {
    line: [f32; LINE],
    cursor: usize,
    input: [f32; 2],
    output: [f32; 2],
}
impl Binaural {
    pub fn new() -> Self {
        Self {
            line: [0.; LINE],
            cursor: 0,
            input: [0.; 2],
            output: [0.; 2],
        }
    }
    /// Forget every sample so far.
    pub fn clear(&mut self) {
        *self = Self::new()
    }
    /// Take a sample without working out the ears.
    pub fn store(&mut self, x: f32) {
        self.line[self.cursor] = x;
        self.cursor = (self.cursor + 1) & (LINE - 1)
    }
    #[cfg(any(test, not(target_arch = "x86_64")))]
    fn tap(&self, back: usize) -> f32 {
        self.line[(self.cursor + LINE).wrapping_sub(back) & (LINE - 1)]
    }
    /// One ear and one tap after the other. In a browser this is the fast way.
    #[cfg(any(test, not(target_arch = "x86_64")))]
    #[inline(always)]
    fn each(&mut self, x: f32, e: &Ears, k: &Shadow) -> Vec2 {
        self.line[self.cursor] = x;
        let mut out = [0.; 2];
        for ear in 0..2 {
            // One sample of base delay keeps the earliest interpolation tap causal.
            let d = e.delay[ear] + 1.;
            let whole = d as usize;
            let f = d - whole as f32;
            let (a, b, c) = (f + 1., f - 1., f - 2.);
            // A source in line with the ears can round to just under one sample.
            // The tap ahead of the line then has a weight of about nothing.
            let mut sum = self.tap(whole.wrapping_sub(1)) * (-f * b * c * (1. / 6.))
                + self.tap(whole) * (a * b * c * 0.5)
                + self.tap(whole + 1) * (-a * f * c * 0.5)
                + self.tap(whole + 2) * (a * f * b * (1. / 6.));
            // A browser's build is made for size and would call an iterator.
            for i in 0..TAPS {
                let d = d + e.pinna[i];
                let whole = d as usize;
                let f = d - whole as f32;
                let near = self.tap(whole);
                sum += PINNA[i][0] * (near + (self.tap(whole + 1) - near) * f);
            }
            let alpha = e.alpha[ear];
            let y = (k.k0 + alpha * k.k1) * sum + (k.k0 - alpha * k.k1) * self.input[ear]
                - k.a1 * self.output[ear];
            self.input[ear] = sum;
            self.output[ear] = y;
            out[ear] = y;
        }
        self.cursor = (self.cursor + 1) & (LINE - 1);
        Vec2::from_array(out)
    }
    #[cfg(not(target_arch = "x86_64"))]
    #[inline(always)]
    pub fn process(&mut self, x: f32, e: &Ears, k: &Shadow) -> Vec2 {
        self.each(x, e, k)
    }
    /// Four samples, each so many before the newest.
    #[cfg(target_arch = "x86_64")]
    #[inline(always)]
    fn taps(&self, back: [i32; 4]) -> Four {
        Four::new(back.map(|back| self.line[(self.cursor as i32).wrapping_sub(back) as usize & (LINE - 1)]))
    }
    /// What `each` does, bit for bit. Lanes 0 and 1 are the ears. Lanes 2 and 3
    /// are the ears again, for the next reflection. Each ear adds up in the
    /// order of the taps.
    #[cfg(target_arch = "x86_64")]
    pub fn process(&mut self, x: f32, e: &Ears, k: &Shadow) -> Vec2 {
        self.line[self.cursor] = x;
        let (one, ears) = (Four::all(1.), |v: [f32; 2]| Four::new([v[0], v[1], v[0], v[1]]));
        // One sample of base delay keeps the earliest interpolation tap causal.
        let d = ears(e.delay) + one;
        let (whole, f) = d.split();
        let (a, b, c) = (f + one, f - one, f - Four::all(2.));
        let minus = Four::all(-1.);
        let (half, sixth) = (Four::all(0.5), Four::all(1. / 6.));
        // A source in line with the ears can round to just under one sample.
        // The tap ahead of the line then has a weight of about nothing.
        let mut sum = self.taps(whole.map(|w| w - 1)) * (minus * f * b * c * sixth)
            + self.taps(whole) * (a * b * c * half)
            + self.taps(whole.map(|w| w + 1)) * (minus * a * f * c * half)
            + self.taps(whole.map(|w| w + 2)) * (a * f * b * sixth);
        let reflected = |i: usize, j: usize| {
            let (whole, f) = (d + Four::new([e.pinna[i], e.pinna[i], e.pinna[j], e.pinna[j]])).split();
            let near = self.taps(whole);
            let gain = Four::new([PINNA[i][0], PINNA[i][0], PINNA[j][0], PINNA[j][0]]);
            gain * (near + (self.taps(whole.map(|w| w + 1)) - near) * f)
        };
        for (i, j) in [(0, 1), (2, 3)] {
            let pair = reflected(i, j);
            sum = sum + pair + pair.high();
        }
        sum = sum + reflected(4, 4);
        let (dull, bright) = (Four::all(k.k0), ears(e.alpha) * Four::all(k.k1));
        let y = (dull + bright) * sum + (dull - bright) * ears(self.input) - Four::all(k.a1) * ears(self.output);
        let ([l, r, ..], [sl, sr, ..]) = (y.get(), sum.get());
        self.input = [sl, sr];
        self.output = [l, r];
        self.cursor = (self.cursor + 1) & (LINE - 1);
        vec2(l, r)
    }
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::*;

    #[test]
    fn both_ears_at_once_hear_every_bit_that_each_heard() {
        for (radius, c) in [(0.0875, 343.), (0.15, 300.), (0.05, 1500.)] {
            let (mut wide, mut plain) = (Binaural::new(), Binaural::new());
            let (shadow, mut seed) = (Shadow::new(radius, c), 3u32);
            let mut turn = Vec3::ZERO;
            for i in 0..60_000 {
                seed = crate::mix(seed);
                // Around the head, through both poles and in line with the ears.
                turn += Vec3::new(0.0013, 0.0007, 0.0011);
                let v = Vec3::new(Vec2::from_angle(turn.x).x, Vec2::from_angle(turn.y).y, Vec2::from_angle(turn.z).y);
                let v = match i % 1000 {
                    0..10 => Vec3::X,
                    10..20 => Vec3::NEG_X,
                    20..30 => Vec3::Y,
                    _ => v.normalize_or(Vec3::Z),
                };
                let e = ears(v.x, v.y, v.z, radius, c);
                let x = if i / 700 % 5 == 4 { 0. } else { seed as f32 / 2147483648. - 1. };
                let (got, want) = (wide.process(x, &e, &shadow), plain.each(x, &e, &shadow));
                assert_eq!(got.to_array().map(f32::to_bits), want.to_array().map(f32::to_bits), "sample {i}");
            }
        }
    }
}
