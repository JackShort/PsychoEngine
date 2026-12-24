//! What one piece shows: strands, barbs, veins and grain, drawn from numbers.
//! A picture is white with shades of grey, so that one picture serves every
//! colour, and clear between the strands. V runs from the root to the tip.
use super::{Kind, Reader, place::Dice};
use crate::kernel::preview::material::encode;
use rayon::prelude::*;
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex},
};

/// Texels along one drawing, and drawings along one side of the picture.
const EDGE: usize = 256;
pub const ACROSS: usize = 2;
/// An opacity below this is clear.
pub const CUTOFF: f32 = 0.5;

#[derive(Debug)]
pub struct Picture {
    pub edge: usize,
    /// Light and opacity.
    texels: Vec<[u8; 2]>,
    /// The mean light of what is not clear, exact and as squares.
    means: [f32; 2],
    /// Whether anything is clear.
    pub cut: bool,
}
impl Picture {
    /// Drawings are the same for every coat of a kind, so each is made once.
    pub fn of(kind: Kind) -> Arc<Self> {
        static MADE: LazyLock<Mutex<HashMap<Kind, Arc<Picture>>>> = LazyLock::new(Mutex::default);
        let made = |m: &HashMap<_, Arc<_>>| m.get(&kind).cloned();
        if let Some(p) = made(&MADE.lock().unwrap_or_else(|e| e.into_inner())) {
            return p;
        }
        let new = Arc::new(Self::draw(kind));
        MADE.lock().unwrap_or_else(|e| e.into_inner()).entry(kind).or_insert(new).clone()
    }
    fn draw(kind: Kind) -> Self {
        let drawings: Vec<Canvas> = (0..ACROSS * ACROSS).into_par_iter().map(|k| draw(kind, k as u64)).collect();
        let edge = EDGE * ACROSS;
        let mut texels = vec![[0; 2]; edge * edge];
        let (mut sum, mut count) = ([0f64; 2], 0f64);
        for (k, d) in drawings.iter().enumerate() {
            for (i, &(light, clear)) in d.texels.iter().enumerate() {
                let (x, y) = (i % EDGE + k % ACROSS * EDGE, i / EDGE + k / ACROSS * EDGE);
                let light = light.clamp(0., 1.);
                texels[y * edge + x] = [(encode(light) * 255.).round() as u8, (clear * 255.).round() as u8];
                if clear >= CUTOFF {
                    let root = f64::from(encode(light));
                    (sum, count) = ([sum[0] + f64::from(light), sum[1] + root * root], count + 1.);
                }
            }
        }
        let cut = texels.iter().any(|t| t[1] < 128);
        Self { edge, texels, means: sum.map(|s| (s / count.max(1.)) as f32), cut }
    }
    pub fn mean(&self, reader: Reader) -> f32 {
        self.means[usize::from(reader == Reader::Squares)]
    }
    /// Light, linear, and opacity at a place, smooth between texels.
    pub fn at(&self, uv: [f32; 2]) -> [f32; 2] {
        let e = self.edge as f32;
        let (x, y) = ((uv[0] * e - 0.5).clamp(0., e - 1.001), (uv[1] * e - 0.5).clamp(0., e - 1.001));
        let (i, j) = (x as usize, y as usize);
        let (fx, fy) = (x - i as f32, y - j as f32);
        let t = |i: usize, j: usize| self.texels[j * self.edge + i].map(|b| f32::from(b) / 255.);
        let mix = |a: [f32; 2], b: [f32; 2], f: f32| [a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f];
        let [light, clear] = mix(mix(t(i, j), t(i + 1, j), fx), mix(t(i, j + 1), t(i + 1, j + 1), fx), fy);
        [light * light, clear]
    }
    /// With four channels where something is clear, and three elsewhere.
    pub fn png(&self) -> Vec<u8> {
        use crate::kernel::finish::image;
        if self.cut {
            image::rgba(self.edge, &self.texels.iter().flat_map(|t| [t[0], t[0], t[0], t[1]]).collect::<Vec<_>>())
        } else {
            image::rgb(self.edge, &self.texels.iter().flat_map(|t| [t[0]; 3]).collect::<Vec<_>>())
        }
    }
}

/// One drawing. Places go from 0 to 1 both ways, and lengths are shares of the
/// height.
struct Canvas {
    /// Width against height.
    aspect: f32,
    /// Light and opacity.
    texels: Vec<(f32, f32)>,
}
impl Canvas {
    fn new(aspect: f32, light: f32, clear: f32) -> Self {
        Self { aspect, texels: vec![(light, clear); EDGE * EDGE] }
    }
    /// A line that gets thinner and changes its light on the way. What comes
    /// later lies on top.
    fn stroke(&mut self, line: &[[f32; 2]], radius: [f32; 2], light: [f32; 2]) {
        let (e, a) = (EDGE as f32, self.aspect);
        let texel = (1. + a) * 0.5 / e;
        let n = line.len() - 1;
        for (k, ends) in line.windows(2).enumerate() {
            let [p, q] = [ends[0], ends[1]].map(|p| [p[0] * a, p[1]]);
            let at = |f: f32| radius[0] + (radius[1] - radius[0]) * f;
            let (r0, r1) = (at(k as f32 / n as f32), at((k + 1) as f32 / n as f32));
            let most = r0.max(r1) + texel;
            let (dx, dy) = (q[0] - p[0], q[1] - p[1]);
            let whole = (dx * dx + dy * dy).max(1e-12);
            let low = |x: f32, y: f32, scale: f32| ((x.min(y) - most) / scale * e).floor().max(0.) as usize;
            let high = |x: f32, y: f32, scale: f32| (((x.max(y) + most) / scale * e).ceil().max(0.) as usize).min(EDGE);
            for y in low(p[1], q[1], 1.)..high(p[1], q[1], 1.) {
                for x in low(p[0], q[0], a)..high(p[0], q[0], a) {
                    let (px, py) = ((x as f32 + 0.5) / e * a - p[0], (y as f32 + 0.5) / e - p[1]);
                    let t = ((px * dx + py * dy) / whole).clamp(0., 1.);
                    let (ox, oy) = (px - dx * t, py - dy * t);
                    let (d, r) = ((ox * ox + oy * oy).sqrt(), r0 + (r1 - r0) * t);
                    let cover = ((r - d) / texel + 0.5).clamp(0., 1.);
                    if cover > 0. {
                        let along = (k as f32 + t) / n as f32;
                        // Round: darker toward its edges.
                        let round = 0.84 + 0.16 * (1. - (d / (r + texel)).powi(2)).max(0.).sqrt();
                        let new = (light[0] + (light[1] - light[0]) * along) * round;
                        let own = &mut self.texels[y * EDGE + x];
                        own.0 += (new - own.0) * cover;
                        own.1 = own.1.max(cover);
                    }
                }
            }
        }
    }
}

fn sin(x: f32) -> f32 {
    libm::sinf(x)
}
fn pow(x: f32, by: f32) -> f32 {
    libm::powf(x.max(0.), by)
}
fn line(steps: usize, at: impl Fn(f32) -> [f32; 2]) -> Vec<[f32; 2]> {
    (0..=steps).map(|k| at(k as f32 / steps as f32)).collect()
}

fn draw(kind: Kind, seed: u64) -> Canvas {
    let mut dice = Dice::new(seed + 1);
    match kind {
        Kind::Fur => strands(&mut dice, 0.5, 42, [0.0125, 0.0028], 0.45),
        Kind::Straw => strands(&mut dice, 0.3, 17, [0.013, 0.009], 0.18),
        Kind::Feathers => feather(&mut dice, 0.66, 72, 0.22),
        Kind::Down => feather(&mut dice, 0.78, 60, 1.),
        Kind::Leaves => leaf(&mut dice),
        Kind::Scales => scale(&mut dice),
        Kind::Shingles => shingle(&mut dice),
    }
}

/// Hairs or stalks from a common root. `apart` says how much they spread and
/// how much shorter those at the sides are.
fn strands(dice: &mut Dice, aspect: f32, count: usize, radius: [f32; 2], apart: f32) -> Canvas {
    let mut out = Canvas::new(aspect, 0.8, 0.);
    let mut all: Vec<_> = (0..count)
        .map(|i| {
            let u = (i as f32 + 0.5) / count as f32 * 2. - 1.;
            let x = 0.5 + u * (0.42 - 0.3 * apart) + dice.about(0.02);
            let lean = u * 0.38 * apart + dice.about(0.15 * apart + 0.01);
            let long = (1. - apart * u * u) * dice.between(0.72, 0.99);
            let (wave, phase) = (dice.about(0.06 * apart), dice.between(0., 6.));
            let line = line(12, |t| [x + lean * t * t.sqrt() + wave * sin(phase + 4. * t) * t, t * long]);
            (dice.next(), line, dice.between(0.72, 1.) as f32)
        })
        .collect();
    all.sort_by_key(|a| a.0);
    let root = 1. - 1.1 * apart.min(0.45);
    for (_, line, light) in all {
        out.stroke(&line, radius, [light * root, light]);
    }
    out
}

/// A shaft with barbs. At `loose` 0 they lie side by side and close the vane,
/// at 1 each goes its own way as in down.
fn feather(dice: &mut Dice, aspect: f32, barbs: usize, loose: f32) -> Canvas {
    let mut out = Canvas::new(aspect, 0.8, 0.);
    for i in (0..barbs).rev() {
        for side in [-1., 1.] {
            let t = (i as f32 + 0.5) / barbs as f32;
            // Widest above the middle, and round at the tip.
            let wide = pow(sin(std::f32::consts::PI * pow(0.12 + 0.88 * t, 0.8).min(1.)), 0.55) * 0.47;
            let reach = wide * dice.between(1. - 0.55 * loose, 1.);
            let up = 0.16 + 0.1 * loose + (1. - t) * 0.03;
            let sag = dice.about(0.05 * loose + 0.004);
            let barb = line(9, |v| {
                let y = 0.04 + 0.93 * t + up * pow(v, 1.3) * (1. - 0.65 * t) + sag * sin(5. * v + i as f32) * v;
                [0.5 + side * reach * pow(v, 0.92), y.min(0.995)]
            });
            let light = dice.between(0.8, 1.);
            let radius = 0.0085 - 0.0025 * loose;
            out.stroke(&barb, [radius, radius * (0.75 - 0.35 * loose)], [light * (0.62 + 0.3 * t), light * (0.8 + 0.2 * t)]);
        }
    }
    out.stroke(&line(10, |t| [0.5, t * 0.95]), [0.0085, 0.0028], [0.95, 1.]);
    out
}

/// A pointed leaf with a rib and veins.
fn leaf(dice: &mut Dice) -> Canvas {
    let mut out = Canvas::new(0.55, 0.8, 0.);
    let half = |t: f32| 0.47 * pow(sin(std::f32::consts::PI * pow(t, 0.8)), 0.8);
    let shift = dice.between(0., 9.);
    for y in 0..EDGE {
        for x in 0..EDGE {
            let (u, t) = ((x as f32 + 0.5) / EDGE as f32 - 0.5, (y as f32 + 0.5) / EDGE as f32);
            let rim = half(t) * (1. + 0.05 * sin(t * 60. + shift));
            let vein = (((t - u.abs() * 0.55) * 9.).fract() - 0.5).abs() * 2.;
            let light = 0.72 + 0.1 * sin(u * 23. + shift) * sin(t * 17. - shift) + 0.14 * pow(vein, 6.);
            out.texels[y * EDGE + x] = (light, ((rim - u.abs()) * EDGE as f32 + 0.5).clamp(0., 1.));
        }
    }
    out.stroke(&line(8, |t| [0.5, t * 0.96]), [0.012, 0.003], [1., 0.9]);
    out
}

/// Rings of growth, and a paler rim.
fn scale(dice: &mut Dice) -> Canvas {
    let mut out = Canvas::new(1., 0.8, 1.);
    let shift = dice.between(0., 6.);
    for y in 0..EDGE {
        for x in 0..EDGE {
            let (u, t) = ((x as f32 + 0.5) / EDGE as f32 * 2. - 1., (y as f32 + 0.5) / EDGE as f32);
            let from = (u * u * 0.6 + t * t).sqrt();
            let ring = 0.5 + 0.5 * sin(from * 55. + 0.6 * sin(u * 5. + shift));
            let light = 0.74 + 0.045 * ring + 0.14 * pow(from.min(1.), 6.) - 0.05 * sin(u * 30. + shift) * (1. - t);
            out.texels[y * EDGE + x].0 = light;
        }
    }
    out
}

/// Split wood: grain from top to bottom, with a dark weathered end.
fn shingle(dice: &mut Dice) -> Canvas {
    let mut out = Canvas::new(0.5, 0.82, 1.);
    for _ in 0..90 {
        let (x, lean) = (dice.between(0., 1.), dice.about(0.03));
        let (from, long, phase) = (dice.between(-0.3, 0.8), dice.between(0.3, 1.2), dice.between(0., 6.));
        let light = dice.between(0.55, 1.);
        let grain = line(8, |t| [x + lean * t + 0.008 * sin(phase + 5. * t), from + long * t]);
        let radius = dice.between(0.002, 0.007);
        out.stroke(&grain, [radius, radius * 0.4], [light, light]);
    }
    for (i, t) in out.texels.iter_mut().enumerate() {
        let down = (i / EDGE) as f32 / EDGE as f32;
        t.0 *= 1. - 0.35 * pow(down, 12.);
    }
    out
}
