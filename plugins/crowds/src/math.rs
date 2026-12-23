//! Deterministic cross-platform math helpers backed by `glam` (`scalar-math` + `libm`)
//! and FNV-1a identifier hashing for `pe-crowds`.

use glam::{Quat, Vec3};

pub type V = [f32; 3];
pub type Row = [f32; 4];

pub const ZERO: V = [0.0; 3];
pub const Z: V = [0.0, 0.0, 1.0];
pub const DT: f32 = 1.0 / 60.0;

/// Normalize `-0.0` to `+0.0` for canonical deterministic snapshots and hashes.
#[inline]
pub fn canon_f32(x: f32) -> f32 {
    if x == 0.0 { 0.0 } else { x }
}

/// Normalize `-0.0` across a 3-component vector.
#[inline]
pub fn canon_v3(v: V) -> V {
    [canon_f32(v[0]), canon_f32(v[1]), canon_f32(v[2])]
}

/// Normalize `-0.0` across a 4-component row/quaternion.
#[inline]
pub fn canon_row(r: Row) -> Row {
    [
        canon_f32(r[0]),
        canon_f32(r[1]),
        canon_f32(r[2]),
        canon_f32(r[3]),
    ]
}

/// FNV-1a 32-bit hash over UTF-8 identifier (matches core engine `key()` tokens).
pub const fn fnv1a_key(name: &str) -> u32 {
    let bytes = name.as_bytes();
    let mut value = 2_166_136_261u32;
    let mut i = 0;
    while i < bytes.len() {
        value = (value ^ bytes[i] as u32).wrapping_mul(16_777_619);
        i += 1;
    }
    value
}

#[inline]
pub fn add(a: V, b: V) -> V {
    (Vec3::from_array(a) + Vec3::from_array(b)).to_array()
}

#[inline]
pub fn sub(a: V, b: V) -> V {
    (Vec3::from_array(a) - Vec3::from_array(b)).to_array()
}

#[inline]
pub fn mul(a: V, s: f32) -> V {
    (Vec3::from_array(a) * s).to_array()
}

#[inline]
pub fn dot(a: V, b: V) -> f32 {
    Vec3::from_array(a).dot(Vec3::from_array(b))
}

#[inline]
pub fn cross(a: V, b: V) -> V {
    Vec3::from_array(a).cross(Vec3::from_array(b)).to_array()
}

#[inline]
pub fn flat(a: V) -> V {
    [a[0], 0.0, a[2]]
}

#[inline]
pub fn side(a: V) -> V {
    [a[2], 0.0, -a[0]]
}

#[inline]
pub fn row(a: V, w: f32) -> Row {
    [a[0], a[1], a[2], w]
}

#[inline]
pub fn sqrt_f32(v: f32) -> f32 {
    if v <= 1e-16 { 0.0 } else { libm::sqrtf(v) }
}

#[inline]
pub fn sin_f32(v: f32) -> f32 {
    libm::sinf(v)
}

#[inline]
pub fn cos_f32(v: f32) -> f32 {
    libm::cosf(v)
}

#[inline]
pub fn floor_i32(x: f32) -> i32 {
    libm::floorf(x) as i32
}

#[inline]
pub fn length(a: V) -> f32 {
    sqrt_f32(dot(a, a))
}

#[inline]
pub fn unit(a: V) -> V {
    mul(a, 1.0 / length(a).max(1e-7))
}

#[inline]
pub fn limit(a: V, max_len: f32) -> V {
    let d = dot(a, a);
    if d > max_len * max_len {
        mul(a, max_len / sqrt_f32(d).max(1e-7))
    } else {
        a
    }
}

#[inline]
pub fn ramp(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}

#[inline]
pub fn smooth(v: f32) -> f32 {
    let x = ramp(v);
    x * x * (3.0 - 2.0 * x)
}

#[inline]
pub fn rotate(v: V, q: Row) -> V {
    let quat = Quat::from_array(q);
    (quat * Vec3::from_array(v)).to_array()
}

#[inline]
pub fn rotate_inv(v: V, q: Row) -> V {
    let quat = Quat::from_array([q[0], q[1], q[2], -q[3]]);
    (quat * Vec3::from_array(v)).to_array()
}

#[inline]
pub fn local(v: V, f: V) -> V {
    add(mul(side(f), v[0]), [f[0] * v[2], v[1], f[2] * v[2]])
}

/// Deterministic unit-interval hash noise `[0, 1)`.
#[inline]
pub fn noise(mut n: u32) -> f32 {
    n = (n ^ (n >> 16)).wrapping_mul(0x21f0_aaad);
    n = (n ^ (n >> 15)).wrapping_mul(0x735a_2d97);
    ((n ^ (n >> 15)) >> 8) as f32 / 16_777_216.0
}

/// Rotate local +Z forward vector by XYZW quaternion with canonical signed-zero cleanup.
#[inline]
pub fn forward(q: Row) -> V {
    let quat = Quat::from_array(q);
    let f = if quat.is_finite() && quat.length_squared() > 1e-8 {
        (quat.normalize() * Vec3::Z).to_array()
    } else {
        Z
    };
    canon_v3(f)
}

/// 2D horizontal determinant `a.x * b.z - a.z * b.x`.
#[inline]
pub fn det_xz(a: V, b: V) -> f32 {
    a[0] * b[2] - a[2] * b[0]
}
