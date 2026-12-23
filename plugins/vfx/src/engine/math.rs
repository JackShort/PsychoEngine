//! Fixed arithmetic on native, simulation Wasm and cook Wasm. No ambient
//! RNG, platform math imports, dynamic memory or data-dependent search.
use super::*;
pub const TAU: f32 = core::f32::consts::TAU;
pub fn finite<const N: usize>(a: [f32; N]) -> bool {
    a.iter().all(|v| v.is_finite())
}
#[inline]
pub fn xyz(a: Vec4) -> Vec3 {
    [a[0], a[1], a[2]]
}
#[inline]
pub fn add(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
#[inline]
pub fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
#[inline]
pub fn scale(a: Vec3, k: f32) -> Vec3 {
    [a[0] * k, a[1] * k, a[2] * k]
}
#[inline]
pub fn dot(a: Vec3, b: Vec3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
#[inline]
pub fn mix(a: Vec3, b: Vec3, t: f32) -> Vec3 {
    add(a, scale(sub(b, a), t))
}
#[inline]
pub fn product(a: Vec4, b: Vec4) -> Vec4 {
    [a[0] * b[0], a[1] * b[1], a[2] * b[2], a[3] * b[3]]
}
#[inline]
pub fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
pub fn root(x: f32) -> f32 {
    if x <= 0. {
        return 0.;
    }
    let mut a = f32::from_bits((x.to_bits() >> 1) + 0x1fc0_0000);
    for _ in 0..3 {
        a = 0.5 * (a + x / a)
    }
    a
}
pub fn cube_root(x: f32) -> f32 {
    if x <= 0. {
        return 0.;
    }
    let mut a = f32::from_bits(x.to_bits() / 3 + 0x2a50_0000);
    for _ in 0..4 {
        a = (2. * a + x / (a * a)) * (1. / 3.)
    }
    a
}
#[inline]
pub fn length(v: Vec3) -> f32 {
    root(dot(v, v))
}
#[cfg_attr(target_arch = "wasm32", inline(never))]
pub fn unit(v: Vec3) -> Vec3 {
    let q = dot(v, v);
    if q <= 1e-16 {
        [0.; 3]
    } else {
        scale(v, 1. / root(q))
    }
}
pub fn wrap(x: f32) -> f32 {
    let f = x - (x as i32) as f32;
    if f < 0. { f + 1. } else { f }
}
/// Trigonometry on a folded quadrant. Inputs are radians.
#[cfg_attr(target_arch = "wasm32", inline(never))]
pub fn sincos(radians: f32) -> (f32, f32) {
    fn sine(mut x: f32) -> f32 {
        if x > 0.5 {
            x -= 1.
        }
        if x > 0.25 {
            x = 0.5 - x
        } else if x < -0.25 {
            x = -0.5 - x
        }
        x *= TAU;
        let y = x * x;
        x * (1.
            + y * (-1. / 6.
                + y * (1. / 120. + y * (-1. / 5040. + y * (1. / 362880. - y / 39916800.)))))
    }
    let t = wrap(radians / TAU);
    (sine(t), sine(wrap(t + 0.25)))
}
// Orbit rotates position and velocity together. Keep the coordinates in
// registers across both calls instead of spilling temporary Wasm vectors.
#[inline(always)]
pub fn rotate(v: Vec3, axis: Vec3, (s, c): (f32, f32)) -> Vec3 {
    add(
        add(scale(v, c), scale(cross(axis, v), s)),
        scale(axis, dot(axis, v) * (1. - c)),
    )
}

#[inline]
pub fn hash(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846ca68b);
    x ^ (x >> 16)
}
#[inline]
pub fn random(seed: u32, stream: u32) -> f32 {
    (hash(seed ^ stream.wrapping_mul(0x9e3779b9)) >> 8) as f32 * (1. / 16_777_216.)
}

/// Transform local-space particles by the change in owner transform. A
/// singular previous basis is handled as translation only.
#[cfg_attr(target_arch = "wasm32", inline(never))]
pub fn local(previous: &Anchor, current: &Anchor, v: Vec3, point: bool) -> Vec3 {
    let q = if point { sub(v, previous.position) } else { v };
    let [a, b, c] = previous.axes;
    let det = dot(a, cross(b, c));
    let x = if previous.axes == current.axes || det.abs() < 1e-8 {
        q
    } else {
        current.vector(scale(
            [
                dot(q, cross(b, c)),
                dot(q, cross(c, a)),
                dot(q, cross(a, b)),
            ],
            1. / det,
        ))
    };
    if point { add(x, current.position) } else { x }
}
#[cfg_attr(target_arch = "wasm32", inline(never))]
pub fn curve(c: &plan::Curve, age: f32) -> Vec4 {
    let n = c.count as usize;
    let start = c.x[0];
    let end = c.x[n - 1];
    let mut t = age;
    if (age < start || age > end) && end > start && c.mode & 6 != 0 {
        let u = (age - start) / (end - start);
        let v = if c.mode & 4 != 0 {
            1. - (2. * wrap(u * 0.5) - 1.).abs()
        } else {
            wrap(u)
        };
        t = start + (end - start) * v;
    }
    if t <= start {
        return c.y[0];
    }
    if t >= end {
        return c.y[n - 1];
    }
    for j in 1..n {
        if t < c.x[j] {
            let a = c.y[j - 1];
            if c.mode & 1 != 0 {
                return a;
            }
            let f = (t - c.x[j - 1]) / (c.x[j] - c.x[j - 1]);
            let b = c.y[j];
            return core::array::from_fn(|i| a[i] + (b[i] - a[i]) * f);
        }
    }
    c.y[n - 1]
}
