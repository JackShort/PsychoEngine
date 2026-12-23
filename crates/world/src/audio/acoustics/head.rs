//! Structural head-related transfer function after Brown and Duda, "A
//! structural model for binaural sound synthesis" (IEEE Trans. Speech and
//! Audio Processing, 1998). A rigid sphere supplies the interaural delay and
//! a one-pole, one-zero head shadow per ear. Five pinna reflections whose
//! delays depend on azimuth and elevation supply the height cue. It needs no
//! measured data set, is continuous in direction and costs two short filters
//! and twelve delay taps per voice.
use super::*;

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
    fn tap(&self, back: usize) -> f32 {
        self.line[(self.cursor + LINE).wrapping_sub(back) & (LINE - 1)]
    }
    pub fn process(&mut self, x: f32, e: &Ears, k: &Shadow) -> Vec2 {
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
            for (row, extra) in PINNA.iter().zip(e.pinna) {
                let d = d + extra;
                let whole = d as usize;
                let f = d - whole as f32;
                let near = self.tap(whole);
                sum += row[0] * (near + (self.tap(whole + 1) - near) * f);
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
}
