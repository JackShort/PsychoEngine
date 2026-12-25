//! Repeatable patterns in space. Every sum fades out the waves that the image
//! cannot hold, so a small texture turns smooth instead of grainy.
use glam::{IVec3, Vec2, Vec3};
use std::ops::{Add, Deref, Div, Mul, Sub};

/// A place in a pattern. In an image that repeats it also says how far away
/// the pattern starts again along each axis, and patterns are stretched a
/// little so that they meet themselves there. Zero never repeats.
#[derive(Clone, Copy, Debug, Default)]
pub struct Spot {
    pub at: Vec3,
    pub turn: Vec3,
}
impl From<Vec3> for Spot {
    fn from(at: Vec3) -> Self {
        Self { at, turn: Vec3::ZERO }
    }
}
impl Deref for Spot {
    type Target = Vec3;
    fn deref(&self) -> &Vec3 {
        &self.at
    }
}
impl Add<Vec3> for Spot {
    type Output = Self;
    fn add(self, o: Vec3) -> Self {
        Self { at: self.at + o, ..self }
    }
}
impl Add<f32> for Spot {
    type Output = Self;
    fn add(self, o: f32) -> Self {
        Self { at: self.at + o, ..self }
    }
}
impl Sub<Vec3> for Spot {
    type Output = Self;
    fn sub(self, o: Vec3) -> Self {
        Self { at: self.at - o, ..self }
    }
}
impl Sub<f32> for Spot {
    type Output = Self;
    fn sub(self, o: f32) -> Self {
        Self { at: self.at - o, ..self }
    }
}
impl Mul<f32> for Spot {
    type Output = Self;
    fn mul(self, k: f32) -> Self {
        Self { at: self.at * k, turn: self.turn * k }
    }
}
impl Mul<Vec3> for Spot {
    type Output = Self;
    fn mul(self, k: Vec3) -> Self {
        Self { at: self.at * k, turn: self.turn * k }
    }
}
impl Div<f32> for Spot {
    type Output = Self;
    fn div(self, k: f32) -> Self {
        Self { at: self.at / k, turn: self.turn / k }
    }
}
impl Spot {
    /// The same place in cells of size one, a whole number of them to a turn
    /// that `step` divides, and that number. Zero cells never repeat.
    pub fn snap(self, step: i32) -> (Vec3, IVec3) {
        if self.turn == Vec3::ZERO {
            return (self.at, IVec3::ZERO);
        }
        let count = |t: f32| if t > 0. { ((t / step as f32).round() as i32).max(1) * step } else { 0 };
        let n = IVec3::new(count(self.turn.x), count(self.turn.y), count(self.turn.z));
        let fit = |k: usize| if n[k] > 0 { self.at[k] * (n[k] as f32 / self.turn[k]) } else { self.at[k] };
        (Vec3::new(fit(0), fit(1), fit(2)), n)
    }
    /// A place made of two of the axes, then `z`.
    pub fn plane(self, a: usize, b: usize, z: f32) -> Self {
        Self { at: Vec3::new(self.at[a], self.at[b], z), turn: Vec3::new(self.turn[a], self.turn[b], 0.) }
    }
}
/// The cell that stands for `i` when `n` of them make a turn.
pub fn around(i: i32, n: i32) -> i32 {
    if n > 0 { i.rem_euclid(n) } else { i }
}
pub fn wrap(i: IVec3, n: IVec3) -> IVec3 {
    if n == IVec3::ZERO { i } else { IVec3::new(around(i.x, n.x), around(i.y, n.y), around(i.z, n.z)) }
}

fn mix(mut h: u32) -> u32 {
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297a_2d39);
    h ^ (h >> 15)
}
pub fn cell(p: IVec3, seed: u32) -> u32 {
    let h = (p.x as u32).wrapping_mul(0x9e37_79b1) ^ (p.y as u32).wrapping_mul(0x85eb_ca77) ^ (p.z as u32).wrapping_mul(0xc2b2_ae3d);
    mix(h ^ seed.wrapping_mul(0x27d4_eb2f))
}
fn unit(h: u32) -> f32 {
    (h >> 8) as f32 * (1. / 16_777_216.)
}
/// One value from 0 to 1 for a number.
pub fn random(i: u32, seed: u32) -> f32 {
    unit(cell(IVec3::new(i as i32, 17, 5), seed))
}
pub fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

/// A step from 0 to 1 between `a` and `b`, no steeper than the image can show:
/// `change` is how much `x` typically changes over one texel.
pub fn rim(a: f32, b: f32, x: f32, change: f32) -> f32 {
    let (middle, half) = ((a + b) * 0.5, ((b - a) * 0.5).hypot(change));
    smooth(middle - half, middle + half, x)
}

/// Gradient noise after Perlin (2002), about -1 to 1, one wave per unit.
pub fn wave(p: impl Into<Spot>, seed: u32) -> f32 {
    let (p, turn) = p.into().snap(1);
    let i = p.floor();
    let f = p - i;
    let i = i.as_ivec3();
    let u = f * f * f * (f * (f * 6. - 15.) + 10.);
    let corner = |x: i32, y: i32, z: i32| {
        let h = cell(wrap(i + IVec3::new(x, y, z), turn), seed);
        let d = f - Vec3::new(x as f32, y as f32, z as f32);
        // The twelve edges of a cube.
        let (a, b) = match h >> 28 & 3 {
            0 => (d.x, d.y),
            1 => (d.y, d.z),
            2 => (d.z, d.x),
            _ => (d.x, d.y),
        };
        (if h & 1 == 0 { a } else { -a }) + (if h & 2 == 0 { b } else { -b })
    };
    let x = |y, z| {
        let a = corner(0, y, z);
        a + (corner(1, y, z) - a) * u.x
    };
    let y = |z| {
        let a = x(0, z);
        a + (x(1, z) - a) * u.y
    };
    let a = y(0);
    (a + (y(1) - a) * u.z) * 0.97
}
/// How much of a wave of this length an image with this texel size can show.
pub fn holds(length: f32, texel: f32) -> f32 {
    smooth(1.6, 4., length / texel)
}
/// `octaves` waves, each half as long and `keep` as strong as the one before.
/// The first is `length` long. Lengths are metres and `texel` is one texel.
pub fn cloud(p: impl Into<Spot>, length: f32, octaves: u32, keep: f32, seed: u32, texel: f32) -> f32 {
    let p = p.into();
    let (mut sum, mut total, mut strength, mut length) = (0., 0., 1., length);
    for k in 0..octaves {
        let shown = holds(length, texel);
        if shown > 0. {
            sum += wave(p / length + Vec3::splat(k as f32 * 7.31), seed.wrapping_add(k * 101)) * strength * shown;
        }
        total += strength;
        strength *= keep;
        length *= 0.5;
    }
    sum / total * 1.6
}
/// How much a cloud typically changes over one texel.
pub fn change(length: f32, octaves: u32, keep: f32, texel: f32) -> f32 {
    let (mut sum, mut total, mut strength, mut length) = (0., 0., 1., length);
    for _ in 0..octaves {
        sum += (strength * holds(length, texel) / length).powi(2);
        total += strength;
        strength *= keep;
        length *= 0.5;
    }
    sum.sqrt() / total * 1.6 * texel
}
/// A cloud read as 0 to 1.
pub fn haze(p: impl Into<Spot>, length: f32, octaves: u32, keep: f32, seed: u32, texel: f32) -> f32 {
    (cloud(p, length, octaves, keep, seed, texel) * 0.5 + 0.5).clamp(0., 1.)
}

/// Scattered points, one in each cell (Worley, 1996).
pub struct Cells {
    /// Distances to the nearest two points, in cells.
    pub near: f32,
    pub next: f32,
    /// A number for the nearest point's cell.
    pub id: u32,
}
impl Cells {
    /// Zero on the border between two cells and rising inward.
    pub fn border(&self) -> f32 {
        self.next - self.near
    }
    pub fn random(&self, seed: u32) -> f32 {
        unit(mix(self.id ^ seed.wrapping_mul(0x9e37_79b1)))
    }
}
/// `loose` moves points off a regular lattice, 0 to 1.
pub fn cells(p: impl Into<Spot>, loose: f32, seed: u32) -> Cells {
    let (p, turn) = p.into().snap(1);
    let i = p.floor().as_ivec3();
    let f = p - p.floor();
    let mut out = Cells { near: 9., next: 9., id: 0 };
    // How far the cells before, at and after this one are, along each axis.
    let gap = |x: f32| [x * x, 0., (1. - x) * (1. - x)];
    let (gx, gy, gz) = (gap(f.x), gap(f.y), gap(f.z));
    // This cell first, since the nearest points are mostly in it.
    for x in [0, -1, 1] {
        for y in [0, -1, 1] {
            for z in [0, -1, 1] {
                // Nothing in a cell this far away can matter any more.
                if (gx[(x + 1) as usize] + gy[(y + 1) as usize] + gz[(z + 1) as usize]) * 0.999 > out.next {
                    continue;
                }
                let o = IVec3::new(x, y, z);
                let h = cell(wrap(i + o, turn), seed);
                let r = Vec3::new((h & 1023) as f32, (h >> 10 & 1023) as f32, (h >> 20 & 1023) as f32) / 1023.;
                let d = (o.as_vec3() + Vec3::splat(0.5) + (r - 0.5) * loose - f).length_squared();
                if d < out.near {
                    out.next = out.near;
                    (out.near, out.id) = (d, h);
                } else if d < out.next {
                    out.next = d;
                }
            }
        }
    }
    (out.near, out.next) = (out.near.sqrt(), out.next.sqrt());
    out
}
/// Short straight marks in random directions on a surface. `p` lies along the
/// surface in x and y. Returns 0 to 1.
pub fn scratches(p: impl Into<Spot>, length: f32, width: f32, seed: u32, texel: f32) -> f32 {
    let mut out = 0f32;
    let (grid, turn) = (p.into() / length).snap(1);
    let grid = Vec2::new(grid.x, grid.y);
    let p = grid * length;
    let i = grid.floor();
    for x in -1..=1 {
        for y in -1..=1 {
            let c = i + Vec2::new(x as f32, y as f32);
            for k in 0..2 {
                let h = cell(IVec3::new(around(c.x as i32, turn.x), around(c.y as i32, turn.y), k), seed);
                let turn = unit(mix(h ^ 1)) * std::f32::consts::PI;
                let middle = (c + Vec2::new(unit(mix(h ^ 2)), unit(mix(h ^ 3)))) * length;
                let along = Vec2::new(libm::cosf(turn), libm::sinf(turn));
                let d = p - middle;
                let (a, b) = (d.dot(along), d.perp_dot(along));
                // A slight bend, as from a hand.
                let b = b + a * a / length * (unit(mix(h ^ 4)) - 0.5) * 0.7;
                let half = length * (0.15 + 0.4 * unit(mix(h ^ 5)));
                let wide = width.max(texel * 0.5);
                let line = (1. - b.abs() / wide).max(0.) * smooth(half, half * 0.6, a.abs());
                out = out.max(line * (width / wide) * (0.35 + 0.65 * unit(mix(h ^ 6))));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn noise_is_continuous_centred_and_uses_its_range() {
        let (mut lo, mut hi, mut sum) = (0f32, 0f32, 0f64);
        let n = 40_000;
        for i in 0..n {
            let p = Vec3::new(i as f32 * 0.137, i as f32 * 0.0713, i as f32 * 0.0291);
            let x = wave(p, 3);
            (lo, hi) = (lo.min(x), hi.max(x));
            sum += f64::from(x);
            assert!((wave(p + Vec3::splat(1e-3), 3) - x).abs() < 0.02);
        }
        assert!(lo < -0.7 && hi > 0.7 && lo >= -1.05 && hi <= 1.05, "{lo} {hi}");
        assert!((sum / f64::from(n)).abs() < 0.02);
    }
    #[test]
    fn waves_shorter_than_a_texel_disappear() {
        assert_eq!(cloud(Vec3::new(0.3, 0.7, 0.2), 0.01, 3, 0.5, 1, 0.05), 0.);
        assert!(cells(Vec3::new(4.2, 1.7, 9.9), 1., 0).border() >= 0.);
    }
}
