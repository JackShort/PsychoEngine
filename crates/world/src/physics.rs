//! A fixed-rate rigid-body world. Authoring data uses metres, kg, seconds,
//! world-space vectors and XYZW quaternions. Public inputs are checked before
//! mutation. Stepping stages the entire tick and publishes only on success.
use crate::{Blocks, Lent, Result, Shared, Terrain, valid_id};
use glam::{DQuat as Q, DVec3 as V, dvec3};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

mod broad;
mod broad_tree;
mod checkpoint;
mod cells;
mod controller;
mod convex;
mod curved;
pub use convex::{CompoundProperties, ConvexProperties, MassFrame, PartProperties};
mod geometry;
mod inertia_frame;
mod joints;
pub use joints::JointReading;
pub mod hit_region;
pub mod ragdoll;
pub(crate) mod animated;
mod mass;
pub use mass::{MassProperties, Keep};
mod mesh;
pub(crate) use mesh::SharedBody;
pub(crate) use mesh::Ready;
pub(crate) use mesh::text;
mod motion;
mod notes;
mod pieces;
pub use pieces::Remains;
mod planar;
pub use planar::Plane;
mod query;
mod rest;
mod solids;
pub use solids::{Solid, Solids};
mod solver_types;
mod contact_solver;
mod joint_solver;
mod joint_gradient;
mod joint_tree;
mod graph;
mod wide;
mod solver;
mod stream;
pub use solver::{set_threads, threads};
#[cfg(test)]
pub(crate) fn parallel_splits() -> (usize, usize) {
    (solver::SPLITS.with(std::cell::Cell::get), solver::island_splits())
}
mod wheel;
pub use controller::{CharacterMove, Movement};
pub use query::{Hit, Nearby, PhysicsQuery, QueryFilter, QueryIndex};
pub(crate) use query::{FrameQueries,ScanStats};
pub use wheel::{MAX_WHEELS, Wheel, WheelContact};

pub const GROUND_ID: &str = "@terrain";
pub const MAX_BODIES: usize = 8192;
pub const MAX_CONTACTS: usize = crate::budgets::SAFE_MAX_COUNT;
pub const MAX_JOINTS: usize = crate::budgets::SAFE_MAX_COUNT;
/// Every index of a mesh triangle is a u16.
pub const MAX_MESH_VERTICES: usize = 65_536;
pub const MAX_MESH_TRIANGLES: usize = 131_072;
/// Sentinel entry in `Body.triangle_surfaces` meaning "no per-triangle override; fall back to `Body.surface`".
pub const NO_SURFACE: u16 = u16::MAX;
const MAX_SURFACE_LEN: usize = 64;
const MAX_UV: f32 = 10_000.;
const SLEEP_TICKS: u16 = 36;
const MAX_SPEED: f32 = 10000.;
const MAX_SPIN: f32 = 1000.;
const MAX_POSITION: f32 = 100000.;
/// A body that falls or flies this far stops there. That leaves room for a
/// child or a camera beside it before their own limit at `MAX_POSITION`.
const EDGE: f32 = MAX_POSITION - 1000.;
/// Whether a body has come so far that it goes no farther.
pub(crate) fn at_edge(translation: &[f32; 3]) -> bool {
    translation.iter().any(|x| x.abs() >= EDGE)
}
const MAX_FORCE: f32 = 1.0e8;
const IDENTITY: [f32; 4] = [0., 0., 0., 1.];
pub(crate) const DEFAULT_CONTACT_HERTZ: f32 = 50.0;
pub(crate) const DEFAULT_CONTACT_DAMPING_RATIO: f32 = 10.0;
pub(crate) const DEFAULT_CONTACT_SPEED: f32 = 3.0;
pub(crate) const DEFAULT_SPECULATIVE_DISTANCE: f32 = 0.02;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BodyKind {
    Static,
    #[default]
    Dynamic,
    Kinematic,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Shape {
    Sphere {
        radius: f32,
    },
    Box {
        half_extents: [f32; 3],
    },
    /// A segment of length 2 * half_height on local Y, swept by a sphere.
    Capsule {
        radius: f32,
        half_height: f32,
    },
    /// A solid capped cylinder of length 2 * half_height. Its axis is a unit
    /// local direction through center. Both default to local Y at the origin.
    Cylinder {
        radius: f32,
        half_height: f32,
        #[serde(default, skip_serializing_if = "mass::centered")]
        center: [f32; 3],
        #[serde(default = "upward", skip_serializing_if = "upright")]
        axis: [f32; 3],
    },
    /// A solid right circular cone. Its base disc is centred half_height
    /// below center along the unit axis and its apex half_height above.
    Cone {
        radius: f32,
        half_height: f32,
        #[serde(default, skip_serializing_if = "mass::centered")]
        center: [f32; 3],
        #[serde(default = "upward", skip_serializing_if = "upright")]
        axis: [f32; 3],
    },
    /// A closed, outward-wound, filled convex polyhedron in local space.
    Convex {
        vertices: Vec<[f32; 3]>,
        triangles: Vec<[u16; 3]>,
    },
    /// Disjoint filled convex, cylinder or cone pieces in the common body frame.
    Compound { parts: Vec<Shape> },
    /// Local-space triangle soup for static and kinematic bodies.
    Mesh {
        vertices: Vec<[f32; 3]>,
        triangles: Vec<[u16; 3]>,
    },
}

/// A shape whose error says what to do about a middle it cannot have.
fn shape<'de, D: serde::Deserializer<'de>>(source: D) -> std::result::Result<Shape, D::Error> {
    Shape::deserialize(source).map_err(|e| {
        let text = e.to_string();
        if !text.starts_with("unknown field `center`") {
            return e;
        }
        serde::de::Error::custom(format!(
            "{text}. A box, sphere or capsule has its middle at its entity. To hold one elsewhere, put the Body on a child entity with a translation, or write the box as a convex shape. A cylinder and a cone have a `center`"
        ))
    })
}

impl Default for Shape {
    fn default() -> Self {
        Self::Sphere { radius: 0.5 }
    }
}

impl Shape {
    pub fn validate(&self) -> Result<()> {
        let size = |x: &f32| (0.001..=1000.).contains(x);
        match self {
            Self::Sphere { radius } if size(radius) => Ok(()),
            Self::Box { half_extents } if half_extents.iter().all(size) => Ok(()),
            Self::Capsule {
                radius,
                half_height,
            } if size(radius) && (0.0..=1000.).contains(half_height) => Ok(()),
            Self::Convex { .. }
            | Self::Compound { .. }
            | Self::Cylinder { .. }
            | Self::Cone { .. } => convex::prepare(self).map(drop),
            Self::Mesh {
                vertices,
                triangles,
            } => {
                if !(3..=MAX_MESH_VERTICES).contains(&vertices.len())
                    || !(1..=MAX_MESH_TRIANGLES).contains(&triangles.len())
                    || !vertices.iter().all(|v| bounded(*v, 10_000.))
                {
                    return Err(
                        "Mesh requires 3–65,536 local vertices (±10,000 m) and 1–131,072 triangles".into(),
                    );
                }
                for tri in triangles {
                    if tri.iter().any(|&i| usize::from(i) >= vertices.len()) {
                        return Err("Mesh index outside vertices".into());
                    }
                    let [a, b, c] = tri.map(|i| vec(vertices[usize::from(i)]));
                    if (b - a).cross(c - a).length_squared() < 1.0e-16 {
                        return Err("Mesh contains a degenerate triangle".into());
                    }
                }
                Ok(())
            }
            _ => {
                Err("Shape dimensions must be 0.001–1000 m. Capsule halfHeight may be zero".into())
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Body {
    pub kind: BodyKind,
    #[serde(deserialize_with = "shape")]
    pub shape: Shape,
    pub enabled: bool,
    pub sensor: bool,
    pub layer: u32,
    pub mask: u32,
    /// Bodies sharing a nonzero group never collide with each other,
    /// whatever their layers. A ragdoll's parts share one.
    #[serde(skip_serializing_if = "is_zero_group")]
    pub group: u32,
    pub terrain: bool,
    pub mass: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inertia: Option<[f32; 3]>,
    /// Unit XYZW from principal axes to body axes, about center_of_mass.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inertia_orientation: Option<[f32; 4]>,
    #[serde(skip_serializing_if = "mass::centered")]
    pub center_of_mass: [f32; 3],
    pub friction: f32,
    pub restitution: f32,
    pub gravity_scale: f32,
    pub linear_damping: f32,
    pub angular_damping: f32,
    pub velocity: [f32; 3],
    pub angular_velocity: [f32; 3],
    pub lock_rotation: bool,
    pub ccd: bool,
    pub can_sleep: bool,
    pub buoyancy: f32,
    /// Optional physical surface identifier (e.g. "wood", "stone", "metal").
    /// Applies to all shapes on this body unless overridden by a compound part
    /// or mesh triangle surface.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub surface: Option<String>,
    /// Optional per-part surface overrides for `Shape::Compound`.
    /// When non-empty, length must equal `parts.len()`. `None` falls back to `surface`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub part_surfaces: Vec<Option<String>>,
    /// Optional surface palette for `Shape::Mesh` (`triangleSurfaces` indexes into this).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub surfaces: Vec<String>,
    /// Optional per-triangle surface palette index for `Shape::Mesh` (length == `triangles.len()`).
    /// `65535` (`NO_SURFACE`) means no override and falls back to `surface`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub triangle_surfaces: Vec<u16>,
    /// Optional per-triangle piece/section index for `Shape::Mesh` (length == `triangles.len()`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub triangle_sections: Vec<u16>,
    /// Every section is a solid with vertices of its own, and sections follow each other in rising
    /// order. Each then gets its own collision tree. Solids may touch, but what rolls from one to
    /// the next can still catch on the joint a little.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub separate_sections: bool,
    /// Optional per-vertex UV coordinates for `Shape::Mesh` (length == `vertices.len()`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub uvs: Vec<[f32; 2]>,
    /// Optional ID of a moving reference frame body (ship, lift, train). Dynamic and
    /// kinematic bodies inside a frame simulate in its local SE(3) basis and gravity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<String>,
}

impl Default for Body {
    fn default() -> Self {
        Self {
            kind: BodyKind::Dynamic,
            shape: Shape::default(),
            enabled: true,
            sensor: false,
            layer: 1,
            mask: u32::MAX,
            group: 0,
            terrain: true,
            mass: 1.,
            inertia: None,
            inertia_orientation: None,
            center_of_mass: [0.; 3],
            friction: 0.6,
            restitution: 0.,
            gravity_scale: 1.,
            linear_damping: 0.,
            angular_damping: 0.,
            velocity: [0.; 3],
            angular_velocity: [0.; 3],
            lock_rotation: false,
            ccd: false,
            can_sleep: true,
            buoyancy: 0.,
            surface: None,
            part_surfaces: vec![],
            surfaces: vec![],
            triangle_surfaces: vec![],
            triangle_sections: vec![],
            separate_sections: false,
            uvs: vec![],
            frame: None,
        }
    }
}

impl Body {
    /// Local principal moments of inertia in kg·m², using the solver mass model.
    pub fn principal_inertia(&self) -> [f32; 3] {
        arr(motion::inertia(self))
    }
    pub fn validate(&self) -> Result<()> {
        self.validated_hull().map(drop)
    }
    fn validated_hull(&self) -> Result<Option<Box<convex::Hull>>> {
        let hull = convex::prepare(&self.shape)?;
        if hull.is_none() { self.shape.validate()?; }
        self.validate_around(hull.as_deref())?;
        Ok(hull)
    }
    /// All but the shape, which `hull` belongs to if it is a solid.
    fn validate_around(&self, hull: Option<&convex::Hull>) -> Result<()> {
        if self.inertia.is_some() || self.inertia_orientation.is_some() || self.center_of_mass != [0.;3] {
            if self.kind!=BodyKind::Dynamic {return Err("Only dynamic bodies can override mass properties".into())}
            MassProperties::of(self).validate()?;
        }
        // A triangle soup has no interior, so it has no mass properties,
        // buoyancy or penetration depth to drive a dynamic response.
        if matches!(self.shape, Shape::Mesh { .. }) && self.kind == BodyKind::Dynamic {
            return Err("Mesh collision shapes require a static or kinematic body".into());
        }
        self.validate_surfaces()?;
        if self.layer == 0
            || !(0.001..=1.0e6).contains(&self.mass)
            || !(0.0..=8.).contains(&self.friction)
            || !(0.0..=1.).contains(&self.restitution)
            || !(-100.0..=100.).contains(&self.gravity_scale)
            || !(0.0..=100.).contains(&self.buoyancy)
            || ![self.linear_damping, self.angular_damping]
                .iter()
                .all(|d| (0.0..=1000.).contains(d))
        {
            return Err("Expected nonzero layer, mass 0.001–1000000, friction 0–8, restitution 0–1, gravityScale ±100, buoyancy 0–100 and damping 0–1000".into());
        }
        if let Some(frame) = &self.frame {
            if !valid_id(frame) {
                return Err(format!("Invalid body reference frame identifier {frame:?}"));
            }
            if self.kind == BodyKind::Static {
                return Err("Static bodies cannot ride a moving reference frame".into());
            }
        }
        check_motion(self, self.velocity, self.angular_velocity)?;
        if let Some(h) = hull.filter(|_| self.inertia.is_none() && self.kind==BodyKind::Dynamic) {
            let (moments,_) = h.frame(self.mass,self.center_of_mass);
            MassProperties { inertia:Some(arr(moments)), ..Default::default() }.validate()?;
        }
        Ok(())
    }
    fn validate_surfaces(&self) -> Result<()> {
        if let Some(s) = &self.surface
            && !valid_surface(s)
        {
            return Err(format!("Invalid body surface identifier {s:?}"));
        }
        if !self.part_surfaces.is_empty() {
            let Shape::Compound { parts } = &self.shape else {
                return Err("Body partSurfaces requires a compound shape".into());
            };
            if self.part_surfaces.len() != parts.len() {
                return Err(format!(
                    "Body partSurfaces length ({}) must match compound parts ({})",
                    self.part_surfaces.len(),
                    parts.len()
                ));
            }
            for (i, part_surface) in self.part_surfaces.iter().enumerate() {
                if let Some(s) = part_surface
                    && !valid_surface(s)
                {
                    return Err(format!("Invalid compound partSurfaces[{i}] identifier {s:?}"));
                }
            }
        }
        let has_mesh_meta = !self.surfaces.is_empty()
            || !self.triangle_surfaces.is_empty()
            || !self.triangle_sections.is_empty()
            || self.separate_sections
            || !self.uvs.is_empty();
        if has_mesh_meta {
            let Shape::Mesh {
                vertices,
                triangles,
            } = &self.shape
            else {
                return Err(
                    "Body surfaces, triangleSurfaces, triangleSections and uvs require a mesh shape"
                        .into(),
                );
            };
            if self.surfaces.len() >= usize::from(NO_SURFACE) {
                return Err(format!(
                    "Mesh surfaces palette may contain at most {} entries",
                    usize::from(NO_SURFACE) - 1
                ));
            }
            for (i, s) in self.surfaces.iter().enumerate() {
                if !valid_surface(s) {
                    return Err(format!("Invalid mesh surfaces[{i}] identifier {s:?}"));
                }
            }
            if !self.surfaces.is_empty() && self.triangle_surfaces.is_empty() {
                return Err("Mesh surfaces palette requires triangleSurfaces matching triangles".into());
            }
            if !self.triangle_surfaces.is_empty() {
                if self.triangle_surfaces.len() != triangles.len() {
                    return Err(format!(
                        "Mesh triangleSurfaces length ({}) must match triangles ({})",
                        self.triangle_surfaces.len(),
                        triangles.len()
                    ));
                }
                for (i, &idx) in self.triangle_surfaces.iter().enumerate() {
                    if idx != NO_SURFACE && usize::from(idx) >= self.surfaces.len() {
                        return Err(format!(
                            "Mesh triangleSurfaces[{i}] index {idx} outside surfaces palette ({})",
                            self.surfaces.len()
                        ));
                    }
                }
            }
            if !self.triangle_sections.is_empty() && self.triangle_sections.len() != triangles.len()
            {
                return Err(format!(
                    "Mesh triangleSections length ({}) must match triangles ({})",
                    self.triangle_sections.len(),
                    triangles.len()
                ));
            }
            if !self.uvs.is_empty() {
                if self.uvs.len() != vertices.len() {
                    return Err(format!(
                        "Mesh uvs length ({}) must match vertices ({})",
                        self.uvs.len(),
                        vertices.len()
                    ));
                }
                if !self.uvs.iter().copied().all(valid_uv) {
                    return Err(format!(
                        "Mesh uvs must contain finite coordinates within ±{MAX_UV}"
                    ));
                }
            }
        }
        Ok(())
    }
}

/// A spring and damper on one joint coordinate, integrated implicitly so
/// any stiffness is stable at the fixed step. Lengths use N/m and N·s/m.
/// Angles use N·m/rad and N·m·s/rad.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Spring {
    pub stiffness: f32,
    pub damping: f32,
    /// The relaxed hinge angle in radians or slider travel in metres.
    #[serde(skip_serializing_if = "is_zero")]
    pub rest: f32,
    /// The largest force in N or torque in N·m. Zero leaves it unbounded.
    #[serde(skip_serializing_if = "is_zero")]
    pub max_force: f32,
}

impl Spring {
    fn validate(&self, rest: f32) -> Result<()> {
        if !(0.0..=MAX_FORCE).contains(&self.stiffness)
            || !(0.0..=MAX_FORCE).contains(&self.damping)
            || self.stiffness + self.damping <= 0.
            || !(0.0..=MAX_FORCE).contains(&self.max_force)
            || !(self.rest.abs() <= rest)
        {
            return Err("Expected spring stiffness and damping 0–100000000 with one of them positive, maxForce 0–100000000 and rest inside the joint's range".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum JointKind {
    #[default]
    Ball,
    Distance {
        distance: f32,
        /// Replace the rigid rod with a spring relaxed at `distance`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        spring: Option<Spring>,
    },
    Rope {
        length: f32,
    },
    /// The angle is the rotation of A relative to B about the axis. It is
    /// zero where B, turned by the shortest arc taking axisB onto axisA,
    /// has the orientation of A.
    Hinge {
        axis_a: [f32; 3],
        axis_b: [f32; 3],
        #[serde(default)]
        motor_speed: f32,
        #[serde(default)]
        max_torque: f32,
        /// Lower and upper angle in radians.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limits: Option<[f32; 2]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        spring: Option<Spring>,
    },
    Fixed {
        #[serde(default = "identity")]
        rotation: [f32; 4],
    },
    /// A slides along an axis fixed in B and keeps the rest `rotation`,
    /// which gives B in A's local frame. Travel is the offset of A's anchor
    /// from B's anchor along the axis.
    Slider {
        axis_b: [f32; 3],
        #[serde(default = "identity", skip_serializing_if = "is_identity")]
        rotation: [f32; 4],
        /// Lower and upper travel in metres.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limits: Option<[f32; 2]>,
        #[serde(default, skip_serializing_if = "is_zero")]
        motor_speed: f32,
        #[serde(default, skip_serializing_if = "is_zero")]
        max_force: f32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        spring: Option<Spring>,
    },
    /// A ball joint whose axes may lean apart by at most `swing` radians,
    /// with the remaining rotation about them limited by `twist`. Twist is
    /// measured like a hinge angle after removing the swing.
    ConeTwist {
        axis_a: [f32; 3],
        axis_b: [f32; 3],
        swing: f32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        twist: Option<[f32; 2]>,
        /// An angular spring toward `target`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        spring: Option<Spring>,
        /// B in A's local frame. Defaults to aligned axes with zero twist.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<[f32; 4]>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Joint {
    /// An optional stable name. Gameplay reads and retunes a named joint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub a: String,
    pub b: String,
    #[serde(default)]
    pub anchor_a: [f32; 3],
    #[serde(default)]
    pub anchor_b: [f32; 3],
    #[serde(default)]
    pub kind: JointKind,
    #[serde(default)]
    pub contacts: bool,
    /// When false, the joint is suspended without removing it or disabling its bodies.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub enabled: bool,
    /// Optional linear constraint force limit in newtons. Exceeding it disables the joint
    /// and emits a deterministic `joint.break` event.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub break_force: Option<f32>,
    /// Optional angular constraint torque limit in N·m. Exceeding it disables the joint
    /// and emits a deterministic `joint.break` event.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub break_torque: Option<f32>,
}

impl Default for Joint {
    fn default() -> Self {
        Self {
            id: None,
            a: String::new(),
            b: String::new(),
            anchor_a: [0.; 3],
            anchor_b: [0.; 3],
            kind: JointKind::default(),
            contacts: false,
            enabled: true,
            break_force: None,
            break_torque: None,
        }
    }
}

impl Joint {
    pub fn validate(&self) -> Result<()> {
        if self.a == self.b
            || self.id.as_deref().is_some_and(|id| !valid_id(id))
            || !valid_id(&self.a)
            || !valid_id(&self.b)
            || !bounded(self.anchor_a, 1000.)
            || !bounded(self.anchor_b, 1000.)
        {
            return Err(
                "Joint requires different body IDs, a valid optional id and local anchors within ±1000 m".into(),
            );
        }
        if self.break_force.is_some_and(|v| !v.is_finite() || v <= 0. || v > MAX_FORCE)
            || self.break_torque.is_some_and(|v| !v.is_finite() || v <= 0. || v > MAX_FORCE)
        {
            return Err(format!(
                "Joint breakForce and breakTorque must be positive finite values up to {MAX_FORCE}"
            ));
        }
        let axis = |v: [f32; 3]| bounded(v, 1.) && (vec(v).length_squared() - 1.).abs() < 0.001;
        let range = |r: Option<[f32; 2]>, most: f32| {
            r.is_none_or(|[low, high]| low <= high && low >= -most && high <= most)
        };
        // An angular range may sit anywhere within two turns, so limits can
        // be written relative to any rest pose. It spans at most one turn.
        let arc = |r: Option<[f32; 2]>| {
            range(r, 2. * TURN) && r.is_none_or(|[low, high]| high - low <= 2. * TURN)
        };
        let soft = |s: Option<Spring>, rest: f32| s.map_or(Ok(()), |s| s.validate(rest));
        const TURN: f32 = std::f32::consts::PI;
        let valid = match self.kind {
            JointKind::Ball => true,
            JointKind::Distance { distance, spring } => {
                soft(spring, 0.)?;
                (0.0..=10000.).contains(&distance)
            }
            JointKind::Rope { length } => (0.0..=10000.).contains(&length),
            JointKind::Hinge {
                axis_a,
                axis_b,
                motor_speed,
                max_torque,
                limits,
                spring,
            } => {
                soft(spring, TURN)?;
                axis(axis_a)
                    && axis(axis_b)
                    && motor_speed.abs() <= MAX_SPIN
                    && (0.0..=MAX_FORCE).contains(&max_torque)
                    && arc(limits)
            }
            JointKind::Fixed { rotation } => valid_rotation(rotation),
            JointKind::Slider {
                axis_b,
                rotation,
                limits,
                motor_speed,
                max_force,
                spring,
            } => {
                soft(spring, 10000.)?;
                axis(axis_b)
                    && valid_rotation(rotation)
                    && range(limits, 10000.)
                    && motor_speed.abs() <= MAX_SPEED
                    && (0.0..=MAX_FORCE).contains(&max_force)
            }
            JointKind::ConeTwist {
                axis_a,
                axis_b,
                swing,
                twist,
                spring,
                target,
            } => {
                soft(spring, 0.)?;
                axis(axis_a)
                    && axis(axis_b)
                    && (0.01..=TURN).contains(&swing)
                    && arc(twist)
                    && target.is_none_or(valid_rotation)
            }
        };
        if valid {
            Ok(())
        } else {
            Err("Invalid joint length, axis, limits, motor or rest rotation. Angle limits use radians within ±2π with lower ≤ upper spanning at most one turn, and a cone needs swing 0.01–π".into())
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct PhysicsConfig {
    /// An independent planar world using the same action and event API.
    /// Omit to keep unrestricted three-dimensional physics.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plane: Option<Plane>,
    pub gravity: [f32; 3],
    pub substeps: u8,
    pub iterations: u8,
    pub terrain_layer: u32,
    pub terrain_friction: f32,
    pub terrain_restitution: f32,
    /// Optional fallback surface identifier reported on `@terrain` hits when
    /// `terrain.surfaces` is not configured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terrain_surface: Option<String>,
    /// Contact stiffness frequency in Hz for soft-constraint contact solving.
    #[serde(skip_serializing_if = "is_default_contact_hertz")]
    pub contact_hertz: f32,
    /// Contact damping ratio for soft-constraint contact solving.
    #[serde(skip_serializing_if = "is_default_contact_damping_ratio")]
    pub contact_damping_ratio: f32,
    /// Maximum position-recovery push-out speed in m/s for overlapping contacts.
    #[serde(skip_serializing_if = "is_default_contact_speed")]
    pub contact_speed: f32,
    /// Speculative contact generation distance in metres.
    #[serde(skip_serializing_if = "is_default_speculative_distance")]
    pub speculative_distance: f32,
    pub joints: Vec<Joint>,
    /// Actors whose animated ragdolls these bodies simulate.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ragdolls: Vec<ragdoll::Link>,
    /// Actors whose animated skeletal bones carry gameplay hit regions.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hit_regions: Vec<hit_region::Link>,
}

impl Default for PhysicsConfig {
    fn default() -> Self {
        Self {
            plane: None,
            gravity: [0., -9.81, 0.],
            substeps: 4,
            iterations: 4,
            terrain_layer: 1,
            terrain_friction: 0.7,
            terrain_restitution: 0.,
            terrain_surface: None,
            contact_hertz: DEFAULT_CONTACT_HERTZ,
            contact_damping_ratio: DEFAULT_CONTACT_DAMPING_RATIO,
            contact_speed: DEFAULT_CONTACT_SPEED,
            speculative_distance: DEFAULT_SPECULATIVE_DISTANCE,
            joints: vec![],
            ragdolls: vec![],
            hit_regions: vec![],
        }
    }
}

impl PhysicsConfig {
    /// Authoring gravity restricted to the active physical dimensions.
    pub fn effective_gravity(&self) -> [f32; 3] {
        let mut gravity = self.gravity;
        if let Some(axis) = self.plane {
            gravity[axis.depth()] = 0.;
        }
        gravity
    }
    pub fn validate(&self) -> Result<()> {
        if !bounded(self.gravity, 1000.)
            || !(1..=8).contains(&self.substeps)
            || !(1..=32).contains(&self.iterations)
            || self.terrain_layer == 0
            || !(0.0..=8.).contains(&self.terrain_friction)
            || !(0.0..=1.).contains(&self.terrain_restitution)
            || self.joints.len() > MAX_JOINTS
        {
            return Err(format!("Expected gravity ±1000, 1–8 substeps, 1–32 iterations, nonzero terrainLayer, terrainFriction 0–8, terrainRestitution 0–1 and at most {MAX_JOINTS} joints"));
        }
        if !(1.0..=240.0).contains(&self.contact_hertz)
            || !(0.1..=100.0).contains(&self.contact_damping_ratio)
            || !(0.01..=100.0).contains(&self.contact_speed)
            || !(0.0..=1.0).contains(&self.speculative_distance)
        {
            return Err("Expected contactHertz 1–240, contactDampingRatio 0.1–100, contactSpeed 0.01–100 and speculativeDistance 0–1".into());
        }
        if let Some(s) = &self.terrain_surface
            && !valid_surface(s)
        {
            return Err(format!("Invalid terrainSurface identifier {s:?}"));
        }
        let mut names = std::collections::BTreeSet::new();
        for joint in &self.joints {
            joint.validate()?;
            if let Some(id) = &joint.id
                && !names.insert(id.as_str())
            {
                return Err(format!("Duplicate joint id {id}"));
            }
            if let Some(plane) = self.plane {
                plane.joint(joint)?;
            }
        }
        if self.ragdolls.len() > ragdoll::MAX_LINKS {
            return Err(format!("At most {} ragdolls", ragdoll::MAX_LINKS));
        }
        let (mut actors, mut bodies) = (std::collections::BTreeSet::new(), std::collections::BTreeSet::new());
        for link in &self.ragdolls {
            link.validate()?;
            if !actors.insert(link.actor.as_str()) || link.parts.iter().any(|p| !bodies.insert(p.body.as_str())) {
                return Err(format!("ragdolls.{}: an actor or body is linked twice", link.actor));
            }
        }
        if self.hit_regions.len() > hit_region::MAX_HIT_REGION_LINKS {
            return Err(format!("At most {} hitRegions links", hit_region::MAX_HIT_REGION_LINKS));
        }
        let mut hit_actors = std::collections::BTreeSet::new();
        for link in &self.hit_regions {
            link.validate()?;
            if !hit_actors.insert(link.actor.as_str()) {
                return Err(format!("hitRegions.{}: actor is linked twice", link.actor));
            }
            if let Some(plane) = self.plane {
                link.validate_planar(plane)?;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    content = "value",
    rename_all = "camelCase",
    deny_unknown_fields
)]
pub enum BodyAction {
    MassProperties(MassProperties),
    Velocity([f32; 3]),
    AngularVelocity([f32; 3]),
    Impulse([f32; 3]),
    AngularImpulse([f32; 3]),
    ImpulseAt {
        impulse: [f32; 3],
        point: [f32; 3],
    },
    Force([f32; 3]),
    ForceAt {
        force: [f32; 3],
        point: [f32; 3],
    },
    Torque([f32; 3]),
    Rotation([f32; 4]),
    Teleport {
        translation: [f32; 3],
        rotation: [f32; 4],
    },
    KinematicTarget {
        translation: [f32; 3],
        rotation: [f32; 4],
    },
    MoveAndSlide(CharacterMove),
    Wheel(Wheel),
    /// Attach this dynamic or kinematic body to a moving reference frame (`Some(id)`),
    /// or return it to world space (`None`), preserving world velocity.
    Frame(Option<String>),
    /// Update collision layer, mask, and/or non-colliding group at runtime.
    CollisionFilter {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        layer: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mask: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group: Option<u32>,
    },
    Enabled(bool),
    Wake,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OverlapPair {
    pub a: String,
    pub b: String,
    pub penetration: f32,
    pub point: [f32; 3],
    pub normal: [f32; 3],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Pose {
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
    pub velocity: [f32; 3],
    pub angular_velocity: [f32; 3],
    pub enabled: bool,
    pub sleeping: bool,
    pub grounded: bool,
    pub support: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub movement: Option<Movement>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wheels: Vec<WheelContact>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ContactPhase {
    Begin,
    Stay,
    End,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContactEvent {
    pub a: String,
    pub b: String,
    pub phase: ContactPhase,
    pub sensor: bool,
    pub point: [f32; 3],
    /// Unit normal pointing from the surface of b toward a.
    pub normal: [f32; 3],
    pub penetration: f32,
    pub impulse: f32,
    /// Total tangential friction impulse magnitude delivered across the tick in N·s.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub tangent_impulse: f32,
    /// Pre-solve closing speed along the contact normal in m/s (non-negative).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub closing_speed: f32,
    /// Pre-solve tangential relative speed at the deepest contact point in m/s.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub tangent_speed: f32,
    /// Zero-based compound part index on body `a`, when `a` is a compound shape.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part_a: Option<u16>,
    /// Zero-based compound part index on body `b`, when `b` is a compound shape.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part_b: Option<u16>,
    /// Resolved physical surface identifier on body `a`, if authored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface_a: Option<String>,
    /// Resolved physical surface identifier on body `b` (or `@terrain`), if authored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface_b: Option<String>,
}

/// Deterministic record of a joint that exceeded its `breakForce` or `breakTorque`
/// threshold during the most recent physics tick.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct JointBreakEvent {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub index: usize,
    pub a: String,
    pub b: String,
    pub force: f32,
    pub torque: f32,
}

/// One persisted contact point in a warm-start manifold.
///
/// Local anchors are expressed in each body's origin frame (`pose.translation`,
/// `pose.rotation`, i.e. `q^{-1} * (world_point - origin)`). For `@terrain`
/// (`b == GROUND_ID`), ground sits at the world origin with identity rotation,
/// so `local_b` is in world coordinates.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CachedPoint {
    /// Contact anchor in body A's local frame (relative to body A's origin).
    pub local_a: [f32; 3],
    /// Contact anchor in body B's local frame (relative to body B's origin,
    /// or world coordinates when `b == GROUND_ID`).
    pub local_b: [f32; 3],
    /// Stable feature key packing `(part, triangle, slot)`.
    pub feature: u64,
    /// Non-negative accumulated normal impulse from the last solve.
    pub normal_impulse: f32,
    /// World-space accumulated tangential friction impulse vector.
    /// Projected onto the active `(t, u)` tangent basis on warm-start so it is
    /// invariant to tangent-basis rotations.
    pub tangent_impulse: [f32; 3],
}

impl CachedPoint {
    /// Convert a world-space point into a body's local origin frame
    /// (`q^{-1} * (point - origin)`).
    #[allow(dead_code)]
    pub(super) fn to_local(point: V, origin: V, q: Q) -> [f32; 3] {
        arr(q.conjugate() * (point - origin))
    }
    /// Reconstruct body A's contact anchor in world space from its current
    /// origin and orientation.
    #[allow(dead_code)]
    pub(super) fn world_a(&self, origin: V, q: Q) -> V {
        origin + q * vec(self.local_a)
    }
    /// Reconstruct body B's contact anchor in world space from its current
    /// origin and orientation. For `@terrain`, pass `(V::ZERO, Q::IDENTITY)`.
    #[allow(dead_code)]
    pub(super) fn world_b(&self, origin: V, q: Q) -> V {
        origin + q * vec(self.local_b)
    }
}

/// Persisted warm-start contact manifold for one colliding body pair.
///
/// Pairs follow the canonical `ContactEvent` ordering (`a < b`, or
/// `b == GROUND_ID`). `points` contains between 1 and 4 contact points.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CachedManifold {
    pub a: String,
    pub b: String,
    /// Unit contact normal pointing from B toward A.
    pub normal: [f32; 3],
    pub points: Vec<CachedPoint>,
}

impl CachedManifold {
    #[allow(dead_code)]
    pub(super) fn key(&self) -> (&str, &str) {
        (&self.a, &self.b)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    body: SharedBody,
    pose: Pose,
    force: [f32; 3],
    torque: [f32; 3],
    quiet: u16,
    target: Option<([f32; 3], [f32; 4])>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    controller: Option<CharacterMove>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    wheels: Vec<Wheel>,
    /// Previous tick's `(linear_velocity, angular_velocity)` of `pose.frame` so
    /// framed dynamic bodies preserve frame-relative momentum across frame accelerations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    frame_motion: Option<([f32; 3], [f32; 3])>,
    /// How much water lifted a sleeping body with `buoyancy`, as a multiple of
    /// its weight. A change wakes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lift: Option<f32>,
}

crate::refill!(Entry { body, pose, force, torque, quiet, target, controller, wheels, frame_motion, lift });
crate::refill!(Pose {
    translation, rotation, velocity, angular_velocity, enabled, sleeping, grounded, support, frame, movement, wheels
});
crate::refill!(Movement { translation, rotation, displacement, grounded, support, normal, stepped, blocked, hits });
crate::refill!(Hit {
    id, sensor, point, normal, distance, fraction, penetration, surface, triangle, part, section, uv, region, bone
});
crate::refill!(SharedBody, CharacterMove, Wheel, WheelContact);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    config: Lent<PhysicsConfig>,
    #[serde(default, rename = "waterTick", skip_serializing_if = "Option::is_none")]
    water_tick: Option<u32>,
    bodies: Blocks<Entry>,
    #[serde(default, rename = "cellOwners", skip_serializing_if = "BTreeMap::is_empty")]
    cell_owners: Shared<String>,
    /// Bodies that came off an entity, see `pieces`.
    #[serde(default, rename = "pieceOwners", skip_serializing_if = "BTreeMap::is_empty")]
    piece_owners: Shared<String>,
    /// Monotonic revision per entity bumped when `replace_own` / `return_own` mutates its collider
    /// shape in place (used by navigation runtime rebaking to detect broken walls and rubble).
    #[serde(default, rename = "shapeVersions", skip_serializing_if = "BTreeMap::is_empty")]
    shape_versions: BTreeMap<String, u64>,
    /// Where the latest versions of a shape differ from the ones before, see `reshaped`.
    #[serde(default, rename = "shapeChanges", skip_serializing_if = "BTreeMap::is_empty")]
    shape_changes: BTreeMap<String, Vec<pieces::Change>>,
    events: Lent<Vec<ContactEvent>>,
    /// Joints broken during the most recent physics tick, in joint index order.
    #[serde(default, rename = "brokenJoints", skip_serializing_if = "Vec::is_empty")]
    broken_joints: Vec<JointBreakEvent>,
    /// The last solve's impulse on each joint as a world linear and angular
    /// vector, in joint order. It seeds the next tick's first solve, so a
    /// restored checkpoint continues exactly like the uninterrupted run.
    #[serde(default, rename = "jointImpulses", skip_serializing_if = "Vec::is_empty")]
    joint_impulses: Lent<Vec<[f32; 6]>>,
    /// Per-point contact warm-start manifolds in canonical `(a, b)` order.
    /// Seeds the next tick's first solve across ticks and restored checkpoints.
    /// Omitted when empty so existing serialized snapshots remain byte-identical.
    #[serde(default, rename = "contactImpulses", skip_serializing_if = "Vec::is_empty")]
    contact_impulses: Lent<Vec<CachedManifold>>,
    // Only a paused experiment can consume a callback batch without
    // replacing it with another solver step. Omit this in ordinary saves.
    #[serde(default, rename = "callbacksConsumed", skip_serializing_if = "std::ops::Not::not")]
    callbacks_consumed: bool,
    /// Optional project-configured body limit (`game.budgets.world.bodies`).
    /// Omitted when unconstrained (`UNLIMITED_COUNT`) to preserve v1 checkpoint byte parity.
    #[serde(default, rename = "bodyLimit", skip_serializing_if = "Option::is_none")]
    body_limit: Option<usize>,
    /// Optional project-configured limit on overlapping pairs
    /// (`game.budgets.world.pairs`). Omitted when it follows the body count.
    #[serde(default, rename = "pairLimit", skip_serializing_if = "Option::is_none")]
    pair_limit: Option<usize>,
    /// Derived non-serialized two-tree BVH broadphase cache. Ignored by serde
    /// and `PartialEq`, and reset to empty on `Clone`.
    #[serde(skip)]
    broad: broad_tree::DerivedBroadPhase,
    #[serde(skip)]
    fixed: query::FixedCache,
}

impl Snapshot {
    /// Every pair takes up to 4 kB, and bodies in one spot make a pair of every
    /// two of them. Bodies that lie on each other make only a few pairs each,
    /// so 64 for every body leaves them far below it.
    fn most_pairs(&self) -> usize {
        self.pair_limit.unwrap_or_else(|| {
            self.bodies
                .len()
                .saturating_mul(64)
                .max(crate::budgets::DEFAULT_WORLD_PAIRS)
        })
    }
    /// Look up a cached warm-start manifold by canonical pair `(a, b)`.
    #[allow(dead_code)]
    fn cached_manifold(&self, a: &str, b: &str) -> Option<&CachedManifold> {
        self.contact_impulses
            .binary_search_by(|m| m.key().cmp(&(a, b)))
            .ok()
            .map(|i| &self.contact_impulses[i])
    }
    #[allow(dead_code)]
    fn contact_impulses(&self) -> &[CachedManifold] {
        &self.contact_impulses
    }
    #[allow(dead_code)]
    fn set_contact_impulses(&mut self, manifolds: Vec<CachedManifold>) {
        self.contact_impulses = manifolds.into();
    }
}

/// A complete, ordered checkpoint. All scalar fields are finite by construction,
/// including after checkpoint restore, so equality is reflexive.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Snapshot")]
pub struct Physics(rest::State);

impl Eq for Physics {}

impl Physics {
    /// Joints may refer to bodies that are about to be inserted. Call validate
    /// after insertion, before publishing the initialized scene.
    pub fn new(mut config: PhysicsConfig) -> Result<Self> {
        config.validate()?;
        checkpoint::config(&mut config);
        Ok(Self(Snapshot { config: config.into(), ..Default::default() }.into()))
    }
    /// Construct a physics world with an explicit project-configured body cap.
    pub fn with_body_limit(mut config: PhysicsConfig, max_bodies: usize) -> Result<Self> {
        if max_bodies == 0 {
            return Err("physics body limit must be at least 1".into());
        }
        config.validate()?;
        checkpoint::config(&mut config);
        let state = Snapshot {
            config: config.into(),
            body_limit: (max_bodies < crate::budgets::UNLIMITED_COUNT).then_some(max_bodies),
            ..Default::default()
        };
        Ok(Self(state.into()))
    }
    /// The highest hit limit that a query may ask for: every body, and one
    /// more to notice when there are too many.
    pub fn most_hits(&self) -> usize {
        self.max_bodies().saturating_add(1)
    }
    /// Set the limit on overlapping pairs in one tick. None lets it follow the
    /// number of bodies, see [`Physics::most_pairs`].
    pub fn limit_pairs(mut self, pairs: Option<usize>) -> Self {
        self.0.pair_limit = pairs;
        self
    }
    /// Most pairs of overlapping bodies in one tick.
    pub fn most_pairs(&self) -> usize {
        self.0.most_pairs()
    }
    pub fn max_bodies(&self) -> usize {
        self.0.body_limit.unwrap_or(crate::budgets::UNLIMITED_COUNT)
    }
    /// Whether bodies, contacts and events are still those of the state this one came from.
    #[cfg(test)]
    pub(crate) fn shares(&self, o: &Self) -> bool {
        self.0.bodies.shares(&o.0.bodies)
            && self.0.events.shares(&o.0.events)
            && self.0.contact_impulses.shares(&o.0.contact_impulses)
    }
    pub fn is_empty(&self) -> bool {
        self.0.bodies.is_empty()
    }
    pub fn len(&self) -> usize {
        self.0.bodies.len()
    }
    pub fn config(&self) -> &PhysicsConfig {
        &self.0.config
    }
    pub fn body(&self, id: &str) -> Option<&Body> {
        self.0.bodies.get(id).map(|entry| &*entry.body)
    }
    pub fn pose(&self, id: &str) -> Option<&Pose> {
        self.0.bodies.get(id).map(|entry| &entry.pose)
    }
    pub fn poses(&self) -> impl ExactSizeIterator<Item = (&str, &Pose)> {
        self.0
            .bodies
            .iter()
            .map(|(id, entry)| (id.as_str(), &entry.pose))
    }
    /// Every body with its pose, in the order of the IDs.
    pub fn bodies(&self) -> impl ExactSizeIterator<Item = (&str, &Body, &Pose)> {
        self.0
            .bodies
            .iter()
            .map(|(id, entry)| (id.as_str(), &*entry.body, &entry.pose))
    }
    /// World-space axis-aligned bounding box `(min, max)` of a body in metres.
    pub fn bounds(&self, id: &str) -> Option<([f32; 3], [f32; 3])> {
        let entry = self.0.bodies.get(id)?;
        let b = geometry::Collider::from_entry(entry).bounds_in(self.0.config.plane);
        Some((arr(b.min), arr(b.max)))
    }
    /// Report every pair of enabled bodies (including static-static pairs) whose
    /// colliders penetrate deeper than `min_penetration` metres.
    pub fn overlapping_pairs(
        &self,
        min_penetration: f32,
        include_sensors: bool,
    ) -> Result<Vec<OverlapPair>> {
        let plane = self.0.config.plane;
        let threshold = -f64::from(min_penetration.max(0.0));
        let mut items: Vec<(&str, &Entry, geometry::Collider<'_>)> = Vec::new();
        let mut intervals: Vec<broad::Interval> = Vec::new();
        for (id, entry) in &self.0.bodies {
            if !entry.pose.enabled || (!include_sensors && entry.body.sensor) {
                continue;
            }
            let idx = items.len();
            let col = geometry::Collider::from_entry(entry);
            let b = col.bounds_in(plane);
            items.push((id.as_str(), entry, col));
            intervals.push((idx, b));
        }
        let mut out = Vec::new();
        broad::overlaps(&intervals, &[], |(i, _), (j, _)| {
            let (id_a, ea, ca) = items[i];
            let (id_b, eb, cb) = items[j];
            if (ea.body.layer & eb.body.mask) == 0 || (eb.body.layer & ea.body.mask) == 0 {
                return Ok(());
            }
            if ea.body.group != 0 && ea.body.group == eb.body.group {
                return Ok(());
            }
            let patch = geometry::contacts_in(ca, cb, 0.0, plane);
            if let Some(c) = patch.deepest()
                && c.gap < threshold
            {
                let (a, b, normal) = if id_a <= id_b {
                    (id_a.to_owned(), id_b.to_owned(), arr(c.n))
                } else {
                    (id_b.to_owned(), id_a.to_owned(), arr(-c.n))
                };
                out.push(OverlapPair {
                    a,
                    b,
                    penetration: zero((-c.gap) as f32),
                    point: arr(c.p),
                    normal,
                });
            }
            Ok(())
        })?;
        out.sort_by(|x, y| {
            y.penetration
                .total_cmp(&x.penetration)
                .then_with(|| x.a.cmp(&y.a))
                .then_with(|| x.b.cmp(&y.b))
        });
        Ok(out)
    }
    /// Import durable motion into an already validated destination body.
    /// The new world determines support, wheel hits and contact history.
    pub(crate) fn inherit_motion(
        &mut self,
        id: &str,
        old: &Pose,
        translation: [f32; 3],
        rotation: [f32; 4],
        stop: bool,
    ) -> Result<()> {
        check_transform(translation, rotation)?;
        if let Some(plane) = self.0.config.plane {
            plane.rotation(rotation)?;
            if !stop {
                plane.linear(old.velocity)?;
                plane.angular(old.angular_velocity)?;
            }
        }
        let done = self.0.act(id, |Entry { pose, .. }, _| {
            pose.translation = translation.map(zero);
            pose.rotation = rotation.map(zero);
            pose.enabled = old.enabled;
            pose.velocity = if stop { [0.; 3] } else { old.velocity };
            pose.angular_velocity = if stop { [0.; 3] } else { old.angular_velocity };
            Ok(())
        });
        self.0.invalidate_broad();
        done.unwrap_or_else(|| Err(format!("missing destination body {id}")))
    }
    pub fn events(&self) -> &[ContactEvent] {
        &self.0.events
    }
    pub fn broken_joints(&self) -> &[JointBreakEvent] {
        &self.0.broken_joints
    }
    #[allow(dead_code)]
    pub(crate) fn contact_impulses(&self) -> &[CachedManifold] {
        &self.0.contact_impulses
    }
    /// Count `(total, active_non_static, sleeping, static_bodies)` across enabled/authored bodies.
    pub fn body_counts(&self) -> (usize, usize, usize, usize) {
        let mut active = 0;
        let mut sleeping = 0;
        let mut static_bodies = 0;
        for entry in self.0.bodies.values() {
            if entry.body.kind == BodyKind::Static {
                static_bodies += 1;
            } else if !entry.pose.enabled || entry.pose.sleeping {
                sleeping += 1;
            } else {
                active += 1;
            }
        }
        (self.0.bodies.len(), active, sleeping, static_bodies)
    }
    /// The solver and inspectors retain the last solved pair history, while
    /// step() and behavior hooks see each batch only on the next script tick.
    pub(crate) fn pending_contacts(&self) -> &[ContactEvent] {
        if self.0.callbacks_consumed { &[] } else { self.events() }
    }
    pub(crate) fn consume_paused_contacts(&mut self) {
        self.0.callbacks_consumed = !self.0.events.is_empty();
    }
    pub fn insert(
        &mut self,
        id: &str,
        body: &Body,
        translation: [f32; 3],
        rotation: [f32; 4],
    ) -> Result<()> {
        self.place(id, body, translation, rotation, || SharedBody::new(body.clone()))
    }
    /// The same as `insert`, for a body that was made ahead of time.
    pub(crate) fn insert_made(
        &mut self,
        id: &str,
        body: &SharedBody,
        translation: [f32; 3],
        rotation: [f32; 4],
    ) -> Result<()> {
        self.place(id, body, translation, rotation, || Ok(body.clone()))
    }
    fn check_place(&self, body: &Body, translation: [f32; 3], rotation: [f32; 4]) -> Result<()> {
        check_transform(translation, rotation)?;
        self.0.config.plane.map_or(Ok(()), |plane| plane.body(body, rotation))
    }
    /// How a kinematic body gets to a place by the next tick. It sweeps there, unless that is
    /// farther than anything moves in one tick. Then it is there at once.
    pub(crate) fn lead(&self, id: &str, translation: [f32; 3], rotation: [f32; 4]) -> BodyAction {
        let far = self.pose(id).is_some_and(|p| {
            let way = vec(translation) - vec(p.translation);
            !bounded(arr(way * f64::from(crate::HZ)), MAX_SPEED)
        });
        if far { BodyAction::Teleport { translation, rotation } } else { BodyAction::KinematicTarget { translation, rotation } }
    }
    fn place(
        &mut self,
        id: &str,
        body: &Body,
        translation: [f32; 3],
        rotation: [f32; 4],
        made: impl FnOnce() -> Result<SharedBody>,
    ) -> Result<()> {
        let limit = self.max_bodies();
        if !valid_id(id) || self.0.bodies.contains_key(id) || self.len() >= limit {
            return Err(format!(
                "Expected a unique body ID and at most {limit} bodies, got {id:?}"
            ));
        }
        self.check_place(body, translation, rotation)?;
        let pose = Pose {
            translation: translation.map(zero),
            rotation: unit(rotation),
            velocity: body.velocity.map(zero),
            angular_velocity: body.angular_velocity.map(zero),
            enabled: body.enabled,
            sleeping: false,
            grounded: false,
            support: None,
            frame: body.frame.clone(),
            movement: None,
            wheels: vec![],
        };
        let entry = Entry {
            pose,
            body: made()?,
            force: [0.; 3],
            torque: [0.; 3],
            quiet: 0,
            target: None,
            controller: None,
            wheels: vec![],
            frame_motion: None,
            lift: None,
        };
        self.0.insert(id, entry);
        Ok(())
    }
    fn check_links(&self) -> Result<()> {
        for joint in &self.0.config.joints {
            let a = self
                .body(&joint.a)
                .ok_or_else(|| format!("Unknown joint body {}", joint.a))?;
            let b = self
                .body(&joint.b)
                .ok_or_else(|| format!("Unknown joint body {}", joint.b))?;
            if a.kind != BodyKind::Dynamic && b.kind != BodyKind::Dynamic {
                return Err("At least one end of a joint must be dynamic".into());
            }
        }
        for (id, entry) in &self.0.bodies {
            if let Some(fid) = &entry.pose.frame {
                if fid == id {
                    return Err(format!("Body {id} cannot use itself as a reference frame"));
                }
                if entry.body.kind == BodyKind::Static {
                    return Err(format!("Static body {id} cannot ride reference frame {fid}"));
                }
                let target = self
                    .0
                    .bodies
                    .get(fid)
                    .ok_or_else(|| format!("Unknown reference frame body {fid} for {id}"))?;
                if target.pose.frame.is_some() {
                    return Err(format!(
                        "Reference frame {fid} cannot itself ride another reference frame"
                    ));
                }
            }
        }
        Ok(())
    }
    pub fn apply(&mut self, id: &str, action: BodyAction) -> Result<()> {
        if let Some(owner)=self.cell_owner(id){
            return Err(format!("{id}: immutable cell collision owned by {owner}"))
        }
        let seed_motion = if let BodyAction::Frame(Some(ref fid)) = action {
            if fid == id {
                return Err(format!("Body {id} cannot use itself as a reference frame"));
            }
            let target = self
                .0
                .bodies
                .get(fid)
                .ok_or_else(|| format!("Unknown reference frame body {fid}"))?;
            if target.pose.frame.is_some() {
                return Err(format!(
                    "Reference frame {fid} cannot itself ride another reference frame"
                ));
            }
            Some((target.pose.velocity, target.pose.angular_velocity))
        } else {
            None
        };
        let is_enabled_action = matches!(
            action,
            BodyAction::Enabled(_) | BodyAction::CollisionFilter { .. }
        );
        let is_teleport_or_rot = matches!(
            action,
            BodyAction::Teleport { .. } | BodyAction::Rotation(_)
        );
        if let BodyAction::Frame(Some(fid)) = &action {
            // Only a full tick reports a frame that itself rides on another.
            if self.0.bodies.values().any(|e| e.pose.frame.as_deref() == Some(id)) {
                self.0.forget();
            }
            self.0.need(fid);
        }
        let is_static = self.body(id).is_some_and(|body| body.kind == BodyKind::Static);
        let done = self.0.act(id, |entry, config| {
            let was_frame = entry.pose.frame.clone();
            motion::apply(entry, action, config.plane)?;
            if entry.pose.frame != was_frame {
                entry.frame_motion = seed_motion;
            }
            Ok(())
        });
        done.ok_or_else(|| format!("Unknown body {id}"))??;
        if is_enabled_action {
            self.0.invalidate_broad();
        } else if is_teleport_or_rot {
            if is_static {
                self.0.mark_static_broad_dirty();
            } else {
                self.0.clear_broad_mobile_mode();
            }
        }
        Ok(())
    }
    pub fn step(&mut self, terrain: &Terrain, water_y: f32) -> Result<()> {
        let tick = self
            .0
            .water_tick
            .unwrap_or(0)
            .checked_add(1)
            .ok_or("Water clock overflow")?;
        self.step_at(terrain, water_y, tick)
    }
    /// Advance one fixed step ending at a declared global tick. Passing the
    /// match clock keeps wave phases aligned through restarts and transfers.
    pub fn step_at(&mut self, terrain: &Terrain, water_y: f32, tick: u32) -> Result<()> {
        self.step_using(terrain, water_y, tick, None)
    }
    /// Advance one fixed step using an optional compiled native `WaterField` directly
    /// (zero cloning, zero guest VM overhead).
    pub fn step_at_with_water(
        &mut self,
        terrain: &Terrain,
        water_y: f32,
        tick: u32,
        water: Option<&dyn crate::plugin::services::WaterField>,
    ) -> Result<()> {
        self.step_using(terrain, water_y, tick, water)
    }
    fn step_using(
        &mut self,
        terrain: &Terrain,
        water_y: f32,
        tick: u32,
        water: Option<&dyn crate::plugin::services::WaterField>,
    ) -> Result<()> {
        if tick > 0
            && water_y.is_finite()
            && let Some(need) = self.0.skip(terrain, water_y, water.map(|_| tick))
        {
            solver::rest(need);
            return Ok(());
        }
        if self.0.groups().is_some() {
            if tick > 0 && water_y.is_finite() && self.step_groups(terrain, water_y, tick, water).is_ok() {
                return Ok(());
            }
            // An error is rare. A full tick finds the one to report.
            self.0.forget();
        }
        self.check_links()?;
        if tick == 0 {
            return Err("Physics step must end at a positive tick".into());
        }
        if !water_y.is_finite() {
            return Err("Invalid water level".into());
        }
        if self.is_empty() {
            solver::rest(0);
            return Ok(());
        }
        let entries = self.0.bodies.iter().collect::<Vec<_>>();
        let moves = self.moves(terrain, &entries)?;
        let wheels = self.wheels(terrain, &entries)?;
        let (state, groups, watch) = self.0.parts();
        if let solver::Done::Tick(found) =
            solver::step(state, None, Some(watch), terrain, water_y, tick, &moves, &wheels, water)?
        {
            *groups = found;
            self.0.part_broken();
        }
        Ok(())
    }
    /// A tick that leaves out the groups that rest.
    fn step_groups(
        &mut self,
        terrain: &Terrain,
        water_y: f32,
        tick: u32,
        water: Option<&dyn crate::plugin::services::WaterField>,
    ) -> Result<()> {
        if let (_, Some(groups), _) = self.0.parts() {
            groups.refresh();
        }
        let (mut moves, mut wheels) = Default::default();
        // Only an action asks a body to walk or to drive.
        if let Some(groups) = self.0.groups().filter(|g| g.asked) {
            let entries = groups.entries(&self.0.bodies);
            (moves, wheels) = (self.moves(terrain, &entries)?, self.wheels(terrain, &entries)?);
        }
        for id in wheels.forces.keys() {
            self.0.touch(id);
        }
        while let (state, Some(groups), watch) = self.0.parts() {
            groups.asked = false;
            groups.refresh();
            let done = solver::step(state, Some(groups), Some(watch), terrain, water_y, tick, &moves, &wheels, water)?;
            if let solver::Done::Tick(found) = done {
                if let Some(found) = found {
                    *self.0.parts().1 = Some(found);
                }
                self.0.part_broken();
                return Ok(());
            }
        }
        Err("A body without a group was pushed".into())
    }
}

fn zero(x: f32) -> f32 {
    if x == 0. { 0. } else { x }
}
fn default_true() -> bool {
    true
}
fn is_true(x: &bool) -> bool {
    *x
}
fn identity() -> [f32; 4] {
    IDENTITY
}
fn is_identity(q: &[f32; 4]) -> bool {
    *q == IDENTITY
}
fn is_zero_group(x: &u32) -> bool {
    *x == 0
}
fn is_zero(x: &f32) -> bool {
    *x == 0.
}
fn is_default_contact_hertz(x: &f32) -> bool {
    *x == DEFAULT_CONTACT_HERTZ
}
fn is_default_contact_damping_ratio(x: &f32) -> bool {
    *x == DEFAULT_CONTACT_DAMPING_RATIO
}
fn is_default_contact_speed(x: &f32) -> bool {
    *x == DEFAULT_CONTACT_SPEED
}
fn is_default_speculative_distance(x: &f32) -> bool {
    *x == DEFAULT_SPECULATIVE_DISTANCE
}
fn upward() -> [f32; 3] {
    [0., 1., 0.]
}
fn upright(axis: &[f32; 3]) -> bool {
    *axis == upward()
}
fn vec(a: [f32; 3]) -> V {
    V::from_array(a.map(f64::from))
}
fn arr(v: V) -> [f32; 3] {
    v.to_array().map(|x| zero(x as f32))
}
fn quat(a: [f32; 4]) -> Q {
    Q::from_array(a.map(f64::from)).normalize()
}
fn unit(a: [f32; 4]) -> [f32; 4] {
    quat(a).to_array().map(|x| zero(x as f32))
}
fn bounded(a: [f32; 3], limit: f32) -> bool {
    a.iter().all(|v| v.abs() <= limit)
}
/// Check that every hit region finds its bone in the rig pinned to the model
/// of its actor. A run refuses to start without it.
pub fn check_hit_regions(p: &crate::Project) -> Result<()> {
    if p.game.play.as_ref().is_some_and(|play| !play.physics.hit_regions.is_empty()) {
        let cast = crate::arcade::Cast::new(p.uses_scene_graph(), &p.scene.entities);
        animated::Catalog::prepare(p, p, &cast, Default::default())?;
    }
    Ok(())
}
pub fn valid_surface(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_SURFACE_LEN
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}
pub(super) fn valid_uv(uv: [f32; 2]) -> bool {
    uv.iter().all(|v| v.abs() <= MAX_UV)
}
fn valid_rotation(q: [f32; 4]) -> bool {
    (Q::from_array(q.map(f64::from)).length_squared() - 1.).abs() < 0.001
}
fn check_transform(t: [f32; 3], r: [f32; 4]) -> Result<()> {
    if !bounded(t, MAX_POSITION) || !valid_rotation(r) {
        return Err(
            "Expected finite world position within ±100 km and a unit XYZW quaternion".into(),
        );
    }
    Ok(())
}
fn check_motion(body: &Body, v: [f32; 3], w: [f32; 3]) -> Result<()> {
    if !bounded(v, MAX_SPEED)
        || !bounded(w, MAX_SPIN)
        || (body.kind == BodyKind::Static && (v != [0.; 3] || w != [0.; 3]))
        || (body.lock_rotation && w != [0.; 3])
    {
        return Err("Expected velocity ±10000 m/s and spin ±1000 rad/s. Static bodies cannot move, locked bodies cannot spin".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod frame_tests;
// A locked body keeps its momentum for release. The solver sees an immovable
// collision surface in the meantime. Do not publish temporary body definitions.
impl Physics {
    pub(crate) fn set_gravity(&mut self, gravity: [f32; 3]) -> Result<()> {
        let mut next = self.0.config.clone();
        next.gravity = gravity;
        next.validate()?;
        checkpoint::config(&mut next);
        self.0.config = next;
        for entry in self
            .0
            .bodies
            .values_mut()
            .filter(|e| e.body.kind == BodyKind::Dynamic)
        {
            entry.quiet = 0;
            entry.lift = None;
            entry.pose.sleeping = false;
        }
        Ok(())
    }
    pub(crate) fn step_locked(
        &mut self,
        terrain: &Terrain,
        water_y: f32,
        tick: u32,
        locks: &crate::Locks,
        water: Option<&dyn crate::plugin::services::WaterField>,
    ) -> Result<()> {
        if locks.actors.is_empty() {
            return self.step_using(terrain, water_y, tick, water);
        }
        self.check_links()?;
        let mut scratch = self.clone();
        let mut keep = Vec::new();
        for key in &locks.actors {
            let Some(entry) = scratch.0.bodies.get_mut(key) else {
                continue;
            };
            if entry.body.kind == BodyKind::Static {
                continue;
            }
            keep.push((key.clone(), entry.clone()));
            let mut body = (*entry.body).clone();
            body.kind = BodyKind::Kinematic;
            body.inertia = None;
            body.inertia_orientation = None;
            body.center_of_mass = [0.; 3];
            body.velocity = [0.; 3];
            body.angular_velocity = [0.; 3];
            entry.body = SharedBody::new(body)?;
            entry.pose.velocity = [0.; 3];
            entry.pose.angular_velocity = [0.; 3];
            entry.pose.sleeping = false;
            entry.controller = None;
            entry.target = None;
            entry.wheels.clear();
            entry.force = [0.; 3];
            entry.torque = [0.; 3];
        }
        let entries = scratch.0.bodies.iter().collect::<Vec<_>>();
        let moves = scratch.moves(terrain, &entries)?;
        let wheels = scratch.wheels(terrain, &entries)?;
        solver::step(&mut scratch.0, None, None, terrain, water_y, tick, &moves, &wheels, water)?;
        for (key, entry) in keep {
            scratch.0.bodies.insert(key, entry);
        }
        scratch.0.broad.invalidate();
        *self = scratch;
        Ok(())
    }
}
