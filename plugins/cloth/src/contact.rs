//! Rigid body, analytical config collider, and terrain contact projection for cloth.

use crate::pattern::N;
use crate::schema::{
    ClothColliderConfig, EntityPose, PanelFabric, rotate_xyzw, unrotate_xyzw, vec_len,
};
use glam::{Quat, Vec3};
use world::physics::Shape;
use world::{Physics, Terrain};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum ObstacleShape {
    #[default]
    None = 0,
    Sphere = 1,
    Box = 2,
    Capsule = 3,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Contact {
    pub normal: Vec3,
    pub motion: Vec3,
    pub depth: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct Obstacle {
    pub center: Vec3,
    pub q: [f32; 4],
    pub half: Vec3,
    pub linear: Vec3,
    pub angular: Vec3,
    pub shape: ObstacleShape,
}

impl Default for Obstacle {
    fn default() -> Self {
        Self {
            center: Vec3::ZERO,
            q: [0.0, 0.0, 0.0, 1.0],
            half: Vec3::ZERO,
            linear: Vec3::ZERO,
            angular: Vec3::ZERO,
            shape: ObstacleShape::None,
        }
    }
}

impl Obstacle {
    pub fn read(physics: &Physics, id: Option<&str>) -> Self {
        Self::filtered(physics, id, 0, 0)
    }

    pub fn filtered(physics: &Physics, id: Option<&str>, layer: u32, mask: u32) -> Self {
        let Some(id) = id else {
            return Self::default();
        };
        let (Some(body), Some(pose)) = (physics.body(id), physics.pose(id)) else {
            return Self::default();
        };
        if !pose.enabled || !body.enabled || body.sensor {
            return Self::default();
        }
        if layer != 0 && (layer & body.mask == 0 || mask & body.layer == 0) {
            return Self::default();
        }
        let (shape, half) = match body.shape {
            Shape::Sphere { radius } => (ObstacleShape::Sphere, Vec3::new(radius, 0.0, 0.0)),
            Shape::Capsule {
                radius,
                half_height,
            } => (
                ObstacleShape::Capsule,
                Vec3::new(radius, half_height, 0.0),
            ),
            Shape::Box { half_extents } => (ObstacleShape::Box, Vec3::from_array(half_extents)),
            _ => return Self::default(),
        };
        Self {
            center: Vec3::from_array(pose.translation),
            q: pose.rotation,
            half,
            linear: Vec3::from_array(pose.velocity),
            angular: Vec3::from_array(pose.angular_velocity),
            shape,
        }
    }

    /// Build an analytical collider from `ClothConfig.colliders`, optionally tracking a scene entity.
    pub fn from_config(
        col: &ClothColliderConfig,
        pose_of: &impl Fn(&str) -> Option<EntityPose>,
    ) -> Self {
        match col {
            ClothColliderConfig::Sphere {
                follow,
                center,
                radius,
                ..
            } => {
                let mut c = Vec3::from_array(*center);
                let mut q = [0.0, 0.0, 0.0, 1.0];
                if let Some(id) = follow.as_deref()
                    && let Some(p) = pose_of(id)
                {
                    c = p.translation + rotate_xyzw(c, p.rotation);
                    q = p.rotation;
                }
                Self {
                    center: c,
                    q,
                    half: Vec3::new(*radius, 0.0, 0.0),
                    linear: Vec3::ZERO,
                    angular: Vec3::ZERO,
                    shape: ObstacleShape::Sphere,
                }
            }
            ClothColliderConfig::Capsule {
                follow,
                a,
                b,
                radius,
                ..
            } => {
                let mut pa = Vec3::from_array(*a);
                let mut pb = Vec3::from_array(*b);
                if let Some(id) = follow.as_deref()
                    && let Some(p) = pose_of(id)
                {
                    pa = p.translation + rotate_xyzw(pa, p.rotation);
                    pb = p.translation + rotate_xyzw(pb, p.rotation);
                }
                let mid = (pa + pb) * 0.5;
                let axis = pb - pa;
                let half_h = vec_len(axis) * 0.5;
                let q = if half_h > 1e-6 {
                    let dir = axis / (2.0 * half_h);
                    Quat::from_rotation_arc(Vec3::Y, dir).to_array()
                } else {
                    [0.0, 0.0, 0.0, 1.0]
                };
                Self {
                    center: mid,
                    q,
                    half: Vec3::new(*radius, half_h, 0.0),
                    linear: Vec3::ZERO,
                    angular: Vec3::ZERO,
                    shape: ObstacleShape::Capsule,
                }
            }
        }
    }

    #[inline(always)]
    pub fn project(&self, x: Vec3, margin: f32) -> Contact {
        let r = x - self.center;
        self.project_local(r, unrotate_xyzw(r, self.q), margin)
    }

    #[inline(always)]
    pub fn project_local(&self, r: Vec3, p: Vec3, margin: f32) -> Contact {
        let h = self.half;
        let (normal, depth) = match self.shape {
            ObstacleShape::None => return Contact::default(),
            ObstacleShape::Box => {
                let clamped = Vec3::new(
                    p.x.clamp(-h.x, h.x),
                    p.y.clamp(-h.y, h.y),
                    p.z.clamp(-h.z, h.z),
                );
                let d = p - clamped;
                if d.length_squared() >= margin * margin {
                    return Contact::default();
                }
                if d.length_squared() > 1e-12 {
                    let l = vec_len(d);
                    (d * (1.0 / l), margin - l)
                } else {
                    let a = h.x - p.x.abs();
                    let b = h.y - p.y.abs();
                    let c = h.z - p.z.abs();
                    if a <= b && a <= c {
                        (Vec3::new(1.0f32.copysign(p.x), 0.0, 0.0), a + margin)
                    } else if b < c {
                        (Vec3::new(0.0, 1.0f32.copysign(p.y), 0.0), b + margin)
                    } else {
                        (Vec3::new(0.0, 0.0, 1.0f32.copysign(p.z)), c + margin)
                    }
                }
            }
            ObstacleShape::Sphere | ObstacleShape::Capsule => {
                let half = if self.shape == ObstacleShape::Capsule {
                    h.y
                } else {
                    0.0
                };
                let d = p - Vec3::new(0.0, p.y.clamp(-half, half), 0.0);
                let radius = h.x + margin;
                if d.length_squared() >= radius * radius {
                    return Contact::default();
                }
                let l = vec_len(d);
                (
                    if l > 1e-6 {
                        d * (1.0 / l)
                    } else {
                        Vec3::Z
                    },
                    radius - l,
                )
            }
        };
        Contact {
            normal: rotate_xyzw(normal, self.q),
            motion: self.linear + self.angular.cross(r),
            depth,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct GroundSample {
    pub has_ground: bool,
    /// The cloth hangs in a room under the ground, which is a ceiling there.
    pub below: bool,
    pub height: f32,
    pub normal: Vec3,
}

impl GroundSample {
    /// The ground at a point that was at `from` when the tick began.
    #[inline]
    pub fn sample(terrain: &Terrain, from: Vec3, to: Vec3) -> Self {
        let Some((height, below)) = terrain.sheet(from, to) else {
            return Self::default();
        };
        let normal = terrain.normal(to.x, to.z);
        Self {
            has_ground: true,
            below,
            height,
            normal: if below { -normal } else { normal },
        }
    }
}

pub struct Environment {
    objects: Vec<Obstacle>,
    ground: [GroundSample; N],
}

impl Environment {
    pub fn load(
        c: &PanelFabric,
        owner: &str,
        x: &[Vec3; N],
        physics: &Physics,
        terrain: &Terrain,
        extra_colliders: &[Obstacle],
    ) -> Self {
        let mut ground = [GroundSample::default(); N];
        if c.terrain && terrain.has_ground() {
            for i in 0..N {
                ground[i] = GroundSample::sample(terrain, x[i], x[i]);
            }
        }
        let mut objects = Vec::with_capacity(3 + extra_colliders.len());
        let this = if c.collide_owner { Some(owner) } else { None };
        for id in [this, c.supports[0].as_deref(), c.supports[1].as_deref()] {
            let obstacle = Obstacle::read(physics, id);
            if obstacle.shape != ObstacleShape::None {
                objects.push(obstacle);
            }
        }
        objects.extend(
            extra_colliders
                .iter()
                .copied()
                .filter(|o| o.shape != ObstacleShape::None),
        );
        Self { objects, ground }
    }

    #[inline(always)]
    pub fn project(&self, q: &mut Vec3, i: usize, c: &PanelFabric) -> Contact {
        let mut hit = Contact::default();
        let floor = self.ground[i];
        if floor.has_ground {
            let (rest, depth) = if floor.below {
                let rest = floor.height - c.clearance;
                (rest, q.y - rest)
            } else {
                let rest = floor.height + c.clearance;
                (rest, rest - q.y)
            };
            if depth > 0.0 {
                hit = Contact {
                    normal: floor.normal,
                    motion: Vec3::ZERO,
                    depth,
                };
                q.y = rest;
            }
        }
        for o in &self.objects {
            let next = o.project(*q, c.clearance);
            if next.depth > 0.0 {
                *q += next.normal * next.depth;
                if next.depth > hit.depth {
                    hit = next;
                }
            }
        }
        hit
    }
}
