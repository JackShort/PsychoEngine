//! Deterministic math, quaternion helpers, FNV-1a IDs, and canonical float utilities.
//!
//! Uses `glam` (`scalar-math` + `libm`) and `libm` directly so headless simulation
//! and binary state snapshots remain bit-exact across x86_64, ARM64, and wasm32.

use glam::{Quat, Vec3};

pub type V = [f32; 3];
pub type Q = [f32; 4];
pub type Row = [f32; 4];

pub const ZERO: V = [0.0; 3];
pub const IDENTITY_Q: Q = [0.0, 0.0, 0.0, 1.0];

/// Stable nonzero 24-bit FNV-1a handle matching PsychoEngine Fluids recipes and `prepare.psy`.
pub fn fnv1a_24(name: &str) -> u32 {
    let h = name.bytes().fold(2_166_136_261u32, |h, c| {
        (h ^ c as u32).wrapping_mul(16_777_619)
    });
    (h & 0x00ff_ffff).max(1)
}

/// 32-bit FNV-1a field key matching the Fluids SDK rejection `(code, field, limit)` contract.
pub fn field_key(name: &str) -> u32 {
    name.bytes().fold(2_166_136_261u32, |h, c| {
        (h ^ c as u32).wrapping_mul(16_777_619)
    })
}

#[inline]
pub fn canon_f32(v: f32) -> f32 {
    if v == 0.0 { 0.0 } else { v }
}

#[inline]
pub fn canon_f64(v: f64) -> f64 {
    if v == 0.0 { 0.0 } else { v }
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
pub fn sqrt_f32(a: f32) -> f32 {
    if a <= 0.0 { 0.0 } else { libm::sqrtf(a) }
}

#[inline]
pub fn cbrt_f32(a: f32) -> f32 {
    if a <= 0.0 { 0.0 } else { libm::cbrtf(a) }
}

#[inline]
pub fn len(a: V) -> f32 {
    sqrt_f32(dot(a, a))
}

#[inline]
pub fn unit(a: V) -> V {
    let m = len(a);
    if m > 1e-9 {
        mul(a, 1.0 / m)
    } else {
        mul(a, 1.0 / 1e-9)
    }
}

#[inline]
pub fn inv_quat(q: Q) -> Q {
    [-q[0], -q[1], -q[2], q[3]]
}

#[inline]
pub fn rot(q: Q, x: V) -> V {
    let z = Vec3::new(q[0], q[1], q[2]);
    let v = Vec3::from_array(x);
    let t = z.cross(v) * 2.0;
    (v + t * q[3] + z.cross(t)).to_array()
}

#[inline]
pub fn mul_quat(a: Q, b: Q) -> Q {
    (Quat::from_array(a) * Quat::from_array(b)).to_array()
}

#[inline]
pub fn check_unit_quat(q: Q) -> bool {
    q.iter().all(|v| v.is_finite())
        && (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3] - 1.0).abs() < 0.0001
}

#[inline]
pub fn check_yaw_quat(q: Q) -> bool {
    check_unit_quat(q) && q[0].abs() + q[2].abs() <= 1e-5
}

#[inline]
pub fn pack(a: V, d: f32) -> Row {
    [a[0], a[1], a[2], d]
}

#[inline]
pub fn hash(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^ (x >> 16)
}

#[inline]
pub fn random(seed: u32) -> f32 {
    (hash(seed) >> 8) as f32 / 8_388_608.0 - 1.0
}

#[inline]
pub fn active_window(t: u32, start: u32, end: u32) -> bool {
    t >= start && (end == 0 || t <= end)
}

#[inline]
pub fn sat(x: f32) -> f32 {
    x.clamp(0.0, 1.0)
}

#[inline]
pub fn transmission(tau: f32) -> f32 {
    libm::expf(-tau.clamp(0.0, 80.0))
}
