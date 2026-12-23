//! Deterministic `glam` (`scalar-math` + `libm`) math and pose frame utilities.
//!
//! Eliminates all legacy `#![no_std]` bit-hack square roots and polynomial trig
//! approximations in favor of exact cross-target `libm` and `glam` operations.

use crate::codec::{BinDecode, BinEncode, BinReader, BinWriter};
use glam::{Mat4, Quat, Vec2, Vec3};
use std::collections::BTreeMap;
use std::f32::consts::{PI, TAU};
use world::Result;
use world::arcade::Presentation;
use world::physics::Physics;

pub type V2 = [f32; 2];
pub type V3 = [f32; 3];
pub type V4 = [f32; 4];

pub const IDENTITY: V4 = [0.0, 0.0, 0.0, 1.0];
pub const UP: V3 = [0.0, 1.0, 0.0];
pub const FORWARD: V3 = [0.0, 0.0, 1.0];

/// World-space actor root transform (translation, unit rotation, positive scale).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ActorPose {
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

impl Default for ActorPose {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl ActorPose {
    pub const IDENTITY: Self = Self {
        translation: Vec3::ZERO,
        rotation: Quat::IDENTITY,
        scale: Vec3::ONE,
    };

    pub fn from_arrays(translation: V3, rotation: V4, scale: V3) -> Self {
        Self {
            translation: Vec3::from_array(translation),
            rotation: norm_quat(rotation),
            scale: Vec3::from_array(scale),
        }
    }

    /// Transform a point from actor-local fitted metres into world space.
    pub fn world_point(&self, local: V3) -> V3 {
        let scaled = Vec3::from_array(local) * self.scale;
        (self.translation + self.rotation * scaled).to_array()
    }

    /// Transform a world-space point into actor-local fitted metres.
    pub fn local_point(&self, world: V3) -> V3 {
        let delta = self.rotation.inverse() * (Vec3::from_array(world) - self.translation);
        [
            delta.x / self.scale.x.max(1e-4),
            delta.y / self.scale.y.max(1e-4),
            delta.z / self.scale.z.max(1e-4),
        ]
    }

    /// Compose a character-local joint pose `(position, rotation)` into a world `Mat4`.
    pub fn joint_world_matrix(&self, local_pos: V3, local_rot: V4) -> Mat4 {
        let world_pos = Vec3::from_array(self.world_point(local_pos));
        let world_rot = (self.rotation * norm_quat(local_rot)).normalize();
        Mat4::from_scale_rotation_translation(self.scale, world_rot, world_pos)
    }
}

impl BinEncode for ActorPose {
    fn encode(&self, w: &mut BinWriter) {
        self.translation.encode(w);
        self.rotation.encode(w);
        self.scale.encode(w);
    }
}

impl BinDecode for ActorPose {
    fn decode(r: &mut BinReader<'_>) -> Result<Self> {
        Ok(Self {
            translation: Vec3::decode(r)?,
            rotation: Quat::decode(r)?,
            scale: Vec3::decode(r)?,
        })
    }
}

/// Resolve an entity's authoritative world root pose from `Physics` and `Presentation`.
pub fn actor_pose(
    id: &str,
    physics: &Physics,
    poses: &BTreeMap<String, Presentation>,
) -> Option<ActorPose> {
    if let Some(pres) = poses.get(id) {
        let (t, r) = if let Some(bp) = physics.pose(id) {
            (bp.translation, bp.rotation)
        } else {
            (pres.translation, pres.rotation)
        };
        return Some(ActorPose::from_arrays(t, r, pres.scale));
    }
    physics
        .pose(id)
        .map(|bp| ActorPose::from_arrays(bp.translation, bp.rotation, [1.0; 3]))
}

#[inline]
pub fn sq(x: f32) -> f32 {
    x * x
}

#[inline]
pub fn sqrt_f32(x: f32) -> f32 {
    if x <= 0.0 { 0.0 } else { libm::sqrtf(x) }
}

#[inline]
pub fn hypot_f32(x: f32, y: f32) -> f32 {
    sqrt_f32(x * x + y * y)
}

#[inline]
pub fn saturate(x: f32) -> f32 {
    x.clamp(0.0, 1.0)
}

#[inline]
pub fn smooth(x: f32) -> f32 {
    let t = saturate(x);
    t * t * (3.0 - 2.0 * t)
}

/// Deterministic sinusoidal wave with phase in cycles (`[0, 1) -> [0, TAU)`).
#[inline]
pub fn wave(phase: f32) -> f32 {
    let frac = phase - libm::floorf(phase);
    libm::sinf(frac * TAU)
}

/// Deterministic hash used for blinks, micro-saccades, glance noise, and cadence offsets.
#[inline]
pub fn hash_u32(mut seed: u32) -> u32 {
    seed ^= seed >> 16;
    seed = seed.wrapping_mul(0x7feb_352d);
    seed ^= seed >> 15;
    seed.wrapping_mul(0x846c_a68b) ^ (seed >> 16)
}

/// Deterministic FNV-1a 32-bit key for entity IDs (preserves seed mixing parity).
#[inline]
pub fn fnv1a_32(s: &str) -> u32 {
    let mut h = 2166136261u32;
    for b in s.bytes() {
        h ^= u32::from(b);
        h = h.wrapping_mul(16777619);
    }
    h
}

#[inline]
pub fn len_sq<const N: usize>(v: [f32; N]) -> f32 {
    v.iter().fold(0.0, |sum, &x| sum + x * x)
}

#[inline]
pub fn sub<const N: usize>(a: [f32; N], b: [f32; N]) -> [f32; N] {
    std::array::from_fn(|i| a[i] - b[i])
}

#[inline]
pub fn add(a: V3, b: V3) -> V3 {
    (Vec3::from_array(a) + Vec3::from_array(b)).to_array()
}

#[inline]
pub fn scale<const N: usize>(v: [f32; N], k: f32) -> [f32; N] {
    v.map(|x| x * k)
}

#[inline]
pub fn xyz(v: V4) -> V3 {
    [v[0], v[1], v[2]]
}

#[inline]
pub fn row(v: V3, w: f32) -> V4 {
    [v[0], v[1], v[2], w]
}

#[inline]
pub fn lerp<const N: usize>(a: [f32; N], b: [f32; N], k: f32) -> [f32; N] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * k)
}

#[inline]
pub fn normalized<const N: usize>(v: [f32; N], fallback: [f32; N]) -> [f32; N] {
    let n = len_sq(v);
    if n < 1e-6 {
        fallback
    } else {
        scale(v, 1.0 / sqrt_f32(n))
    }
}

#[inline]
pub fn dot(a: V3, b: V3) -> f32 {
    Vec3::from_array(a).dot(Vec3::from_array(b))
}

#[inline]
pub fn cross(a: V3, b: V3) -> V3 {
    Vec3::from_array(a).cross(Vec3::from_array(b)).to_array()
}

#[inline]
pub fn length(v: V3) -> f32 {
    sqrt_f32(dot(v, v))
}

#[inline]
pub fn limited(v: V3, max: f32) -> V3 {
    let n = dot(v, v);
    if n > max * max && n > 1e-8 {
        scale(v, max / sqrt_f32(n))
    } else {
        v
    }
}

#[inline]
pub fn norm_quat(q: V4) -> Quat {
    let n = len_sq(q);
    if !n.is_finite() || n < 1e-12 {
        Quat::IDENTITY
    } else {
        let inv = 1.0 / sqrt_f32(n);
        Quat::from_xyzw(q[0] * inv, q[1] * inv, q[2] * inv, q[3] * inv)
    }
}

#[inline]
pub fn qinv(q: V4) -> V4 {
    [-q[0], -q[1], -q[2], q[3]]
}

#[inline]
pub fn qmul(a: V4, b: V4) -> V4 {
    (Quat::from_array(a) * Quat::from_array(b)).to_array()
}

#[inline]
pub fn qnorm(q: V4) -> V4 {
    norm_quat(q).to_array()
}

#[inline]
pub fn qmix(a: V4, b: V4, t: f32) -> V4 {
    let qa = norm_quat(a);
    let mut qb = norm_quat(b);
    if qa.dot(qb) < 0.0 {
        qb = -qb;
    }
    let mixed = qa.lerp(qb, saturate(t));
    if mixed.length_squared() < 1e-12 {
        qa.to_array()
    } else {
        mixed.normalize().to_array()
    }
}

#[inline]
pub fn rot(q: V4, x: V3) -> V3 {
    (Quat::from_array(q) * Vec3::from_array(x)).to_array()
}

#[inline]
pub fn orthogonal(v: V3) -> V3 {
    let fallback = if v[1].abs() < 0.86 { UP } else { FORWARD };
    normalized(cross(v, fallback), [1.0, 0.0, 0.0])
}

#[inline]
pub fn turn(a: V3, b: V3) -> V4 {
    let first = normalized(a, UP);
    let end = normalized(b, UP);
    let w = 1.0 + dot(first, end);
    if w < 1e-5 {
        return row(orthogonal(first), 0.0);
    }
    qnorm(row(cross(first, end), w))
}

#[inline]
pub fn axis_angle_quat(axis: V3, radians: f32) -> V4 {
    let u = normalized(axis, UP);
    let half = 0.5 * radians;
    let s = libm::sinf(half);
    let c = libm::cosf(half);
    qnorm([u[0] * s, u[1] * s, u[2] * s, c])
}

#[inline]
pub fn limit_cone(axis: V3, want: V3, cos_max: f32) -> V3 {
    let z = dot(axis, want);
    if z >= cos_max {
        return want;
    }
    let side = normalized(sub(want, scale(axis, z)), orthogonal(axis));
    add(scale(axis, cos_max), scale(side, sqrt_f32(1.0 - cos_max * cos_max)))
}

/// Signed angle in radians from 2D direction `a` to `b` (`[-PI, PI]`), matching
/// the cross convention `a.y * b.x - a.x * b.y` so `+Z -> +X` is positive yaw.
#[inline]
pub fn signed_angle_2d(a: V2, b: V2) -> f32 {
    let va = Vec2::from_array(a);
    let vb = Vec2::from_array(b);
    let x = va.dot(vb);
    let y = a[1] * b[0] - a[0] * b[1];
    if x == 0.0 && y == 0.0 {
        0.0
    } else {
        libm::atan2f(y, x)
    }
}

/// Clamp a quaternion `goal` within `cone` radians of `reference`.
pub fn clamp_swing_quat(reference: V4, goal: V4, cone: f32) -> (V4, bool) {
    let half = 0.5 * cone.clamp(0.0, PI);
    let threshold = libm::cosf(half).clamp(0.0, 1.0);
    let r = qnorm(qmul(goal, qinv(reference)));
    if r[3].abs() >= threshold {
        return (goal, false);
    }
    let axis = normalized(xyz(r), UP);
    let sin_half = sqrt_f32(1.0 - threshold * threshold);
    let clipped = row(
        scale(axis, if r[3] < 0.0 { -sin_half } else { sin_half }),
        threshold,
    );
    (qnorm(qmul(clipped, reference)), true)
}

/// Extract unit quaternion from a column-major 4×4 matrix (ignoring scale).
pub fn quat_from_mat4(m: &Mat4) -> V4 {
    let x = m.x_axis.truncate().normalize_or(Vec3::X);
    let y = m.y_axis.truncate().normalize_or(Vec3::Y);
    let z = m.z_axis.truncate().normalize_or(Vec3::Z);
    Quat::from_mat3(&glam::Mat3::from_cols(x, y, z))
        .normalize()
        .to_array()
}

/// Convert a shortest-arc rotation difference `(from -> to)` into an angular displacement vector.
#[inline]
pub fn turn_vector(from: V4, to: V4) -> V3 {
    let q = qmul(to, qinv(from));
    scale(xyz(q), if q[3] < 0.0 { -2.0 } else { 2.0 })
}
