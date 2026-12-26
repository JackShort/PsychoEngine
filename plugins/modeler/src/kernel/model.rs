//! The evaluated model: solids in part space with everything the exporter,
//! the checks and the previews need. Angles are radians from here on.
use crate::kernel::{
    doc::{self, ColliderKind, JointKind},
    follow::{self, Follow},
    reach::{self, Reach},
    solid::{Bounds, Solid},
};
use glam::{DAffine3, DQuat, DVec3};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone, Debug, Default)]
pub struct Model {
    /// Parents come before children.
    pub parts: Vec<Part>,
    pub materials: Vec<doc::Material>,
    pub clips: Vec<Clip>,
    pub skeleton: Option<Skeleton>,
    /// Textures, once `finish` has made them.
    pub finish: Option<Arc<crate::kernel::finish::Finish>>,
    /// Where eyes looked before the model was bent, so that they turn with
    /// the head. None at rest.
    pub eyes: Option<Arc<crate::kernel::eye::Places>>,
}
impl Model {
    pub fn find(&self, name: &str) -> Option<usize> {
        self.parts.iter().position(|p| p.name == name)
    }
    /// Part-to-model transforms. `pose` maps part names to joint values in
    /// radians or metres. Missing parts stay at rest, and joints that follow
    /// another go where that one takes them.
    pub fn world(&self, pose: &BTreeMap<String, f64>) -> Vec<DAffine3> {
        let values = follow::values(&self.parts, |i| pose.get(&self.parts[i].name).copied().unwrap_or(0.));
        reach::world(&self.parts, |i, p| {
            let rest = DAffine3::from_translation(p.origin);
            match &p.joint {
                Some(j) if values[i] != 0. => rest * j.motion(values[i]),
                _ => rest,
            }
        })
    }
    /// The body each part belongs to. A joint starts a new one, and every fixed
    /// part without a parent stands on the same base. In a model with joints a
    /// part that reaches goes its own way too.
    pub fn bodies(&self) -> Vec<usize> {
        let (mut of, mut count, mut base) = (vec![], 0, None);
        let jointed = self.parts.iter().any(|p| p.joint.is_some());
        for p in &self.parts {
            let join = match (&p.joint, p.parent) {
                (Some(_), _) => None,
                (None, Some(_)) if jointed && p.reach.is_some() => None,
                (None, Some(parent)) => Some(of[parent]),
                (None, None) => base,
            };
            of.push(join.unwrap_or(count));
            if join.is_none() {
                if p.parent.is_none() && p.joint.is_none() {
                    base = Some(count);
                }
                count += 1;
            }
        }
        of
    }
    /// At rest, in model space.
    pub fn bounds(&self) -> Option<Bounds> {
        let world = self.world(&BTreeMap::new());
        self.parts
            .iter()
            .zip(world)
            .filter_map(|(p, m)| Bounds::of(p.solid.points.iter().map(|&x| m.transform_point3(x))))
            .reduce(Bounds::union)
    }
    pub fn triangles(&self) -> usize {
        self.parts.iter().map(|p| p.solid.triangles.len() + p.pelts.iter().map(|c| c.triangles()).sum::<usize>()).sum()
    }
}

#[derive(Clone, Debug)]
pub struct Part {
    pub name: String,
    pub parent: Option<usize>,
    /// The joint pivot, or the parent's origin for a fixed part, relative to
    /// the parent. Every part rests unrotated, so its axes match the model's.
    pub origin: DVec3,
    /// In part space, that is, relative to its own origin.
    pub solid: Arc<Solid>,
    /// Index into the model's materials for surfaces that name none.
    pub material: Option<u32>,
    pub joint: Option<Joint>,
    /// In place of a joint, for a part that stays between two others.
    pub reach: Option<Reach>,
    pub sockets: Vec<Socket>,
    pub decals: Vec<Decal>,
    /// Loose pieces that lie on the solid. Colliders, weight and checks read
    /// the solid alone.
    pub pelts: Vec<Arc<crate::kernel::coat::Pelt>>,
    pub colliders: Vec<Collider>,
    pub touches: Vec<String>,
    /// Kilograms that the recipe states.
    pub mass: Option<f64>,
    /// Digest of everything that shaped this part. Equal digests mean the part
    /// did not change.
    pub digest: String,
}

/// Something drawn on a part's surface.
#[derive(Clone, Debug)]
pub struct Decal {
    /// The middle in part space, turned and offset already.
    pub frame: crate::kernel::place::Frame,
    pub look: crate::kernel::doc::Decal,
}
#[derive(Clone, Debug)]
pub struct Joint {
    pub kind: JointKind,
    /// Unit vector in part space at rest, which is also model space.
    pub axis: DVec3,
    /// Radians for turning joints, metres for a slider. A ball leans as far
    /// one way as the other.
    pub limits: Option<[f64; 2]>,
    /// Metres along the axis for one turn. 0 for all but a screw.
    pub pitch: f64,
    /// Moves with another joint and has no value of its own. The limits are
    /// then what the other one lets it do.
    pub follows: Option<Follow>,
    pub physics: serde_json::Map<String, serde_json::Value>,
}
impl Joint {
    pub fn motion(&self, value: f64) -> DAffine3 {
        match self.kind {
            JointKind::Slider => DAffine3::from_translation(self.axis * value),
            _ => DAffine3::from_translation(self.axis * self.climb(value)) * DAffine3::from_axis_angle(self.about(), value),
        }
    }
    /// What a value turns the part about. A ball leans, so that is X, or Z for
    /// a ball whose own axis is X.
    pub fn about(&self) -> DVec3 {
        if self.kind == JointKind::Ball { crate::kernel::solid::basis(self.axis).x_axis } else { self.axis }
    }
    /// How far a turn carries a screw along its axis.
    pub fn climb(&self, turn: f64) -> f64 {
        self.pitch * turn / std::f64::consts::TAU
    }
}

/// A frame in part space: +Y along the normal, the way a prop stands on it.
#[derive(Clone, Debug)]
pub struct Socket {
    pub name: String,
    pub frame: DAffine3,
    pub accepts: Vec<String>,
}
#[derive(Clone, Debug)]
pub struct Collider {
    pub kind: ColliderKind,
    /// In part space. None uses the part's solid.
    pub solid: Option<Arc<Solid>>,
}

#[derive(Clone, Debug)]
pub struct Clip {
    pub name: String,
    pub seconds: f64,
    pub looping: bool,
    pub tracks: Vec<Track>,
}
/// Local transforms over time for one part or bone, already combined with its
/// rest pose.
#[derive(Clone, Debug)]
pub struct Track {
    pub target: Target,
    pub keys: Vec<Key>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Part(usize),
    Bone(usize),
}
#[derive(Clone, Copy, Debug)]
pub struct Key {
    pub time: f64,
    pub translation: DVec3,
    pub rotation: DQuat,
    pub scale: DVec3,
}
impl Track {
    /// What a player shows: straight lines, and the short way round.
    pub fn at(&self, time: f64) -> DAffine3 {
        let i = self.keys.partition_point(|k| k.time <= time);
        let (Some(a), Some(b)) = (self.keys.get(i.saturating_sub(1)), self.keys.get(i.min(self.keys.len().saturating_sub(1)))) else {
            return DAffine3::IDENTITY;
        };
        let x = if b.time > a.time { ((time - a.time) / (b.time - a.time)).clamp(0., 1.) } else { 0. };
        let turn = slerp(a.rotation, b.rotation, x);
        DAffine3::from_scale_rotation_translation(a.scale.lerp(b.scale, x), turn, a.translation.lerp(b.translation, x))
    }
}
/// The short way from one turn to another, the same on every platform.
pub(in crate::kernel) fn slerp(a: DQuat, b: DQuat, x: f64) -> DQuat {
    let dot = a.dot(b);
    let (b, dot) = if dot < 0. { (-b, -dot) } else { (b, dot) };
    if dot > 0.999_999 {
        return (a * (1. - x) + b * x).normalize();
    }
    let angle = libm::acos(dot);
    (a * libm::sin((1. - x) * angle) + b * libm::sin(x * angle)).normalize()
}

#[derive(Clone, Debug, Default)]
pub struct Skeleton {
    pub bones: Vec<Bone>,
    /// For each skinned part, four influences for every solid point.
    pub weights: BTreeMap<usize, Vec<[(u16, f32); 4]>>,
    /// Points of each part that no bone reaches properly.
    pub loose: BTreeMap<usize, Vec<u32>>,
}
#[derive(Clone, Debug)]
pub struct Bone {
    pub name: String,
    pub parent: Option<usize>,
    /// In model space.
    pub head: DVec3,
    pub tail: DVec3,
}
