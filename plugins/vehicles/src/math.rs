//! Portable deterministic rigid-body and vector math for `pe-vehicles`.
//!
//! Uses `glam` (`scalar-math` + `libm`) and `libm` elementary functions so
//! native ARM64, x86-64, and Wasm32 share identical reduction order.
//! Coordinate convention: metres, seconds, radians, +Y up, -Z forward, +X right.

use glam::{Mat3, Quat, Vec3};
use world::{Body, BodyKind, Physics};

pub type V = [f32; 3];
pub type Q = [f32; 4];

/// FNV-1a 32-bit identifier hash matching PsychoEngine's canonical entity key.
pub const fn entity_key(name: &str) -> u32 {
    let bytes = name.as_bytes();
    let mut value = 2166136261u32;
    let mut i = 0;
    while i < bytes.len() {
        value = (value ^ bytes[i] as u32).wrapping_mul(16777619);
        i += 1;
    }
    value
}

/// Canonical numeric support key for `@terrain`.
pub const GROUND_KEY: u32 = entity_key(world::physics::GROUND_ID);

/// Normalize negative zero to `+0.0` for canonical deterministic snapshots.
#[inline(always)]
pub fn norm_f32(x: f32) -> f32 {
    if x == 0.0 { 0.0 } else { x }
}

#[inline(always)]
pub fn norm_v(v: V) -> V {
    [norm_f32(v[0]), norm_f32(v[1]), norm_f32(v[2])]
}

#[inline(always)]
pub fn norm_q(q: Q) -> Q {
    [
        norm_f32(q[0]),
        norm_f32(q[1]),
        norm_f32(q[2]),
        norm_f32(q[3]),
    ]
}

#[inline(always)]
pub fn sqrt_f32(x: f32) -> f32 {
    if x <= 0.0 { 0.0 } else { libm::sqrtf(x) }
}

#[inline(always)]
pub fn sin_cos(a: f32) -> (f32, f32) {
    libm::sincosf(a)
}

/// Signed angle in `[-pi/2, pi/2]` for a nonnegative second argument `x`.
#[inline(always)]
pub fn angle(y: f32, x: f32) -> f32 {
    libm::atan2f(y, x.max(0.0))
}

#[inline(always)]
pub fn approach(x: f32, goal: f32, step: f32) -> f32 {
    x + (goal - x).clamp(-step, step)
}

#[inline(always)]
pub fn unit_or_zero(v: Vec3) -> Vec3 {
    let len = sqrt_f32(v.length_squared());
    if len <= 1e-6 { Vec3::ZERO } else { v / len }
}

#[inline(always)]
pub fn unit_safe(v: Vec3) -> Vec3 {
    v / sqrt_f32(v.length_squared()).max(1e-6)
}

#[inline(always)]
pub fn reject(v: Vec3, n: Vec3) -> Vec3 {
    v - n * v.dot(n)
}

/// Orthonormal 3x3 basis columns `[right, up, back]` built from a unit XYZW quaternion.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Axes(pub Mat3);

impl Default for Axes {
    fn default() -> Self {
        Self(Mat3::IDENTITY)
    }
}

impl Axes {
    pub fn of(q: Q) -> Self {
        let quat = Quat::from_array(q).normalize();
        Self(Mat3::from_quat(quat))
    }

    #[inline(always)]
    pub fn x_axis(&self) -> Vec3 {
        self.0.x_axis
    }

    #[inline(always)]
    pub fn y_axis(&self) -> Vec3 {
        self.0.y_axis
    }

    #[inline(always)]
    pub fn z_axis(&self) -> Vec3 {
        self.0.z_axis
    }

    #[inline(always)]
    pub fn world(&self, v: Vec3) -> Vec3 {
        self.0 * v
    }

    #[inline(always)]
    pub fn local(&self, v: Vec3) -> Vec3 {
        self.0.transpose() * v
    }
}

/// Authoritative mass-frame snapshot of a rigid body read directly from `world::Physics`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MassFrameData {
    pub mass: f32,
    pub inertia: V,
    pub center_of_mass: V,
    pub inertia_orientation: Q,
    pub auto_inertia: bool,
}

impl Default for MassFrameData {
    fn default() -> Self {
        Self {
            mass: 1.0,
            inertia: [1.0; 3],
            center_of_mass: [0.0; 3],
            inertia_orientation: [0.0, 0.0, 0.0, 1.0],
            auto_inertia: true,
        }
    }
}

impl MassFrameData {
    pub fn from_physics(physics: &Physics, id: &str) -> Option<Self> {
        let body = physics.body(id)?;
        let inertia = physics
            .principal_inertia(id)
            .unwrap_or_else(|| body.principal_inertia());
        let inertia_orientation = physics
            .principal_orientation(id)
            .unwrap_or_else(|| body.principal_orientation());
        Some(Self {
            mass: body.mass,
            inertia,
            center_of_mass: body.center_of_mass,
            inertia_orientation,
            auto_inertia: body.inertia.is_none(),
        })
    }
}

/// Lightweight rigid-body snapshot for one simulation tick.
#[derive(Clone, Debug)]
pub struct BodySnapshot {
    pub id: String,
    pub kind: BodyKind,
    pub enabled: bool,
    pub sensor: bool,
    pub layer: u32,
    pub mask: u32,
    pub terrain: bool,
    pub translation: Vec3,
    pub rotation: Q,
    pub velocity: Vec3,
    pub angular_velocity: Vec3,
    pub mass: f32,
    pub axis_inertia: V,
    pub gravity_scale: f32,
    pub friction: f32,
    pub buoyancy: f32,
}

impl BodySnapshot {
    pub fn from_physics(physics: &Physics, id: &str) -> Option<Self> {
        let body: &Body = physics.body(id)?;
        let pose = physics.pose(id)?;
        let axis_inertia = physics
            .axis_inertia(id)
            .unwrap_or_else(|| body.principal_inertia());
        Some(Self {
            id: id.to_owned(),
            kind: body.kind,
            enabled: pose.enabled,
            sensor: body.sensor,
            layer: body.layer,
            mask: body.mask,
            terrain: body.terrain,
            translation: Vec3::from_array(pose.translation),
            rotation: pose.rotation,
            velocity: Vec3::from_array(pose.velocity),
            angular_velocity: Vec3::from_array(pose.angular_velocity),
            mass: body.mass,
            axis_inertia,
            gravity_scale: body.gravity_scale,
            friction: body.friction,
            buoyancy: body.buoyancy,
        })
    }

    pub fn world_point(&self, local: Vec3) -> Vec3 {
        self.translation + Axes::of(self.rotation).world(local)
    }
}

/// Velocity predictor for solving coupled tire impulses.
///
/// `world::Physics` alone integrates final body poses; static and kinematic
/// supports have zero inverse mass and zero inverse inertia.
#[derive(Default, Clone, Copy, Debug)]
pub struct Motion {
    pub inv_mass: f32,
    inv_inertia: Vec3,
    pub axes: Axes,
    inertial: Axes,
    pub x: Vec3,
    pub v: Vec3,
    pub w: Vec3,
}

impl Motion {
    pub fn from_physics(physics: &Physics, id: &str, active: bool) -> Option<Self> {
        let snap = BodySnapshot::from_physics(physics, id)?;
        let frame = if snap.kind == BodyKind::Dynamic {
            MassFrameData::from_physics(physics, id).unwrap_or(MassFrameData {
                mass: snap.mass,
                inertia: snap.axis_inertia,
                center_of_mass: [0.0; 3],
                inertia_orientation: [0.0, 0.0, 0.0, 1.0],
                auto_inertia: true,
            })
        } else {
            MassFrameData {
                mass: snap.mass,
                inertia: snap.axis_inertia,
                center_of_mass: [0.0; 3],
                inertia_orientation: [0.0, 0.0, 0.0, 1.0],
                auto_inertia: true,
            }
        };
        Some(Self::at_frame(&snap, active, &frame))
    }

    pub fn at_frame(b: &BodySnapshot, active: bool, frame: &MassFrameData) -> Self {
        let axes = Axes::of(b.rotation);
        let inertial = if !active || frame.inertia_orientation == [0.0, 0.0, 0.0, 1.0] {
            axes
        } else {
            let local_basis = Axes::of(frame.inertia_orientation);
            Axes(axes.0 * local_basis.0)
        };
        Self {
            inv_mass: if active { 1.0 / frame.mass } else { 0.0 },
            inv_inertia: if active {
                Vec3::new(
                    1.0 / frame.inertia[0].max(1e-7),
                    1.0 / frame.inertia[1].max(1e-7),
                    1.0 / frame.inertia[2].max(1e-7),
                )
            } else {
                Vec3::ZERO
            },
            axes,
            inertial,
            x: b.translation + axes.world(Vec3::from_array(frame.center_of_mass)),
            v: b.velocity,
            w: b.angular_velocity,
        }
    }

    #[inline(always)]
    pub fn at(&self, p: Vec3) -> Vec3 {
        self.v + self.w.cross(p - self.x)
    }

    #[inline(always)]
    pub fn angular(&self, torque: Vec3) -> Vec3 {
        let a = self.inertial.local(torque);
        self.inertial.world(a * self.inv_inertia)
    }

    pub fn impulse(&mut self, j: Vec3, p: Vec3) {
        self.v += j * self.inv_mass;
        self.w += self.angular((p - self.x).cross(j));
    }

    #[inline(always)]
    pub fn inverse(&self, p: Vec3, a: Vec3, b: Vec3) -> f32 {
        let r = p - self.x;
        self.inv_mass * a.dot(b) + r.cross(a).dot(self.angular(r.cross(b)))
    }
}

/// Simulation step timing and effective gravity.
#[derive(Clone, Copy, Debug)]
pub struct StepFrame {
    pub tick: u32,
    pub dt: f32,
    pub gravity: Vec3,
}
