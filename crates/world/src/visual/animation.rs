//! Serializable animation playback. Simulation owns clip clocks, transitions,
//! marker crossings and root displacement. The renderer samples this state.
use crate::{Presentation, Project, Result};
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[path = "locomotion.rs"]
mod locomotion;
pub use locomotion::*;
#[path = "fades.rs"]
mod fades;
pub use fades::FadeHistory;
#[path = "graph.rs"]
pub mod graph;
#[path = "ragdoll.rs"]
pub mod ragdoll;

/// Allows signed, exaggerated expressions while bounding malformed input.
pub const MORPH_LIMIT: f32 = 32.;

/// Optional per-node corrective expression applied after animation layers.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MorphControl {
    pub node: String,
    pub target: String,
    pub weight: f32,
    #[serde(default = "full_mix")]
    pub mix: f32,
}
fn full_mix() -> f32 {
    1.
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Layer {
    pub clip: String,
    pub seconds: f32,
    pub speed: f32,
    pub looping: bool,
    pub weight: f32,
    pub additive: bool,
    pub mask: Option<String>,
}
impl Default for Layer {
    fn default() -> Self {
        Self {
            clip: String::new(),
            seconds: 0.,
            speed: 1.,
            looping: true,
            weight: 1.,
            additive: false,
            mask: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Look {
    pub node: String,
    pub axis: [f32; 3],
    pub target: [f32; 3],
    pub weight: f32,
    pub limit: f32,
}
impl Default for Look {
    fn default() -> Self {
        Self {
            node: String::new(),
            axis: [0., 0., 1.],
            target: [0.; 3],
            weight: 1.,
            limit: std::f32::consts::PI,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Ik {
    pub root: String,
    pub joint: String,
    pub end: String,
    pub target: [f32; 3],
    pub pole: Option<[f32; 3]>,
    pub weight: f32,
}
impl Default for Ik {
    fn default() -> Self {
        Self {
            root: String::new(),
            joint: String::new(),
            end: String::new(),
            target: [0.; 3],
            pole: None,
            weight: 1.,
        }
    }
}
pub const MAX_LAYERS: usize = 64;
pub const MAX_LOOK_TARGETS: usize = 64;
pub const MAX_IK_CHAINS: usize = 64;
pub const MAX_MORPH_CONTROLS: usize = 2048;
pub const MAX_FBIK_EFFECTORS: usize = 128;
pub const MAX_BONE_LIMITS: usize = 1024;
pub const MAX_CONSTRAINTS: usize = 256;
pub const MAX_INERTIALIZE_CHAIN: usize = 8;
pub const MAX_MOTION_CLIPS: usize = crate::visual::evaluator::MAX_CLIPS;
pub const MAX_CLIP_MARKERS: usize = 4096;
pub const MAX_MOTION_ROOT_SAMPLES_PER_CLIP: usize = 65_537;
pub const MAX_MOTION_ROOT_SAMPLES: usize = 1_048_576;

/// Transition style between clips/states.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TransitionMode {
    /// Traditional two-pose crossfade (evaluates outgoing and incoming clips).
    #[default]
    Blend,
    /// Velocity-preserving C² quintic inertialization (single-pose evaluation after cut).
    Inertialize,
}
impl TransitionMode {
    pub fn is_default(&self) -> bool {
        *self == Self::Blend
    }
}

/// One frozen clip sample at a cut boundary, used once to compute the initial
/// pose/velocity offset for inertialization.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CutSample {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip: Option<String>,
    pub seconds: f32,
    pub rate: f32,
    #[serde(default = "yes_bool", skip_serializing_if = "is_yes_bool")]
    pub looping: bool,
    #[serde(default = "full_mix", skip_serializing_if = "is_one_f32")]
    pub weight: f32,
    /// True when `seconds`/`rate` are in Presentation units (scaled by `Playback::speed`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub scaled: bool,
}

/// Serializable cut-boundary state for single-pose inertialization decay.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Inertialize {
    pub serial: u32,
    pub elapsed: f32,
    pub duration: f32,
    pub from: Vec<CutSample>,
    pub to: Vec<CutSample>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prior: Option<Box<Inertialize>>,
}

impl Inertialize {
    pub fn step(&mut self) -> bool {
        self.elapsed = advance(self.elapsed, 1.);
        self.elapsed < self.duration
    }
    pub fn chain(
        prior: Option<Box<Self>>,
        serial: u32,
        duration: f32,
        from: Vec<CutSample>,
        to: Vec<CutSample>,
    ) -> Box<Self> {
        fn trim(node: Option<Box<Inertialize>>, depth: usize) -> Option<Box<Inertialize>> {
            let mut n = node?;
            if depth == 0 || n.elapsed >= n.duration {
                return None;
            }
            n.prior = trim(n.prior, depth - 1);
            Some(n)
        }
        Box::new(Self {
            serial,
            elapsed: 0.,
            duration,
            from,
            to,
            prior: trim(prior, MAX_INERTIALIZE_CHAIN),
        })
    }
    /// A quantity that belongs to the clips, eased from the cut to `target`
    /// while the pose offset decays. Unknown clips count as the target.
    pub(crate) fn carry(&self, target: f32, sample: &impl Fn(&CutSample) -> Option<f32>) -> f32 {
        let total = self.from.iter().map(|s| s.weight).sum::<f32>();
        let mean = |target| {
            let sum = self.from.iter().map(|s| s.weight * sample(s).unwrap_or(target)).sum::<f32>();
            if total > 0. { sum / total } else { target }
        };
        let mut from = mean(target);
        if let Some(prior) = &self.prior {
            from = prior.carry(from, sample);
        }
        let t = (self.elapsed / self.duration.max(1e-8)).clamp(0., 1.);
        from + (target - from) * t * t * (3. - 2. * t)
    }
    pub(crate) fn subframe_from(current: Option<&Self>, old: Option<&Self>, t: f32) -> Option<Box<Self>> {
        if t >= 1. {
            return current.cloned().map(Box::new);
        }
        match (current, old) {
            (Some(now), Some(before)) if now.serial == before.serial => {
                let mut out = now.clone();
                out.elapsed = before.elapsed + (now.elapsed - before.elapsed) * t;
                Some(Box::new(out))
            }
            (Some(now), _) => {
                // Fresh cut on this tick (elapsed == 0): stay at 0 across the tick boundary.
                Some(Box::new(now.clone()))
            }
            (None, Some(before)) if advance(before.elapsed, 1.) >= before.duration => {
                let mut ended = before.clone();
                let next = advance(before.elapsed, 1.);
                ended.elapsed = before.elapsed + (next - before.elapsed) * t;
                (ended.elapsed < ended.duration).then(|| Box::new(ended))
            }
            (None, _) => None,
        }
    }
}

/// Multi-effector full-body IK configuration (`animation.fbik`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Fbik {
    #[serde(skip_serializing_if = "is_yes_bool")]
    pub enabled: bool,
    pub root: String,
    pub effectors: Vec<FbikEffector>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub limits: Vec<BoneLimit>,
    #[serde(skip_serializing_if = "is_default_fbik_iters")]
    pub iterations: u8,
    #[serde(skip_serializing_if = "is_default_fbik_damping")]
    pub damping: f32,
    #[serde(skip_serializing_if = "is_default_pelvis_shift")]
    pub pelvis_shift: f32,
    #[serde(skip_serializing_if = "is_default_pelvis_twist")]
    pub pelvis_twist: f32,
    #[serde(skip_serializing_if = "is_one_f32")]
    pub weight: f32,
    #[serde(skip_serializing_if = "is_default_fbik_tolerance")]
    pub tolerance: f32,
}
impl Default for Fbik {
    fn default() -> Self {
        Self {
            enabled: true,
            root: String::new(),
            effectors: vec![],
            limits: vec![],
            iterations: 10,
            damping: 0.65,
            pelvis_shift: 0.35,
            pelvis_twist: 0.5,
            weight: 1.,
            tolerance: 1e-3,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct FbikEffector {
    pub node: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chain_root: Option<String>,
    pub target: [f32; 3],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rotation: Option<[f32; 4]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pole: Option<[f32; 3]>,
    #[serde(skip_serializing_if = "is_one_f32")]
    pub weight: f32,
    #[serde(skip_serializing_if = "is_one_f32")]
    pub rotation_weight: f32,
    #[serde(skip_serializing_if = "is_one_f32")]
    pub pull: f32,
    #[serde(skip_serializing_if = "is_one_f32")]
    pub priority: f32,
}
impl Default for FbikEffector {
    fn default() -> Self {
        Self {
            node: String::new(),
            chain_root: None,
            target: [0.; 3],
            rotation: None,
            pole: None,
            weight: 1.,
            rotation_weight: 1.,
            pull: 1.,
            priority: 1.,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct BoneLimit {
    pub node: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub swing: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub twist_axis: Option<[f32; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub twist: Option<[f32; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hinge_axis: Option<[f32; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hinge: Option<[f32; 2]>,
    #[serde(skip_serializing_if = "is_zero_f32")]
    pub stiffness: f32,
}
impl Default for BoneLimit {
    fn default() -> Self {
        Self {
            node: String::new(),
            swing: None,
            twist_axis: None,
            twist: None,
            hinge_axis: None,
            hinge: None,
            stiffness: 0.,
        }
    }
}

/// Target for an `aim` constraint: either a world-space point or a rig node with optional local offset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ConstraintTarget {
    Point([f32; 3]),
    Node {
        node: String,
        #[serde(default, skip_serializing_if = "is_zero3")]
        offset: [f32; 3],
    },
}
impl Default for ConstraintTarget {
    fn default() -> Self {
        Self::Point([0.; 3])
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConstraintSpace {
    #[default]
    Local,
    Model,
}
impl ConstraintSpace {
    fn is_default(&self) -> bool {
        *self == Self::Local
    }
}

/// Declarative post-pose rig constraint (`animation.constraints`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Constraint {
    Aim {
        node: String,
        target: ConstraintTarget,
        #[serde(default = "axis_z", skip_serializing_if = "is_axis_z")]
        axis: [f32; 3],
        #[serde(default, skip_serializing_if = "Option::is_none")]
        up_axis: Option<[f32; 3]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        world_up: Option<[f32; 3]>,
        #[serde(default = "pi_limit", skip_serializing_if = "is_pi")]
        limit: f32,
        #[serde(default = "full_mix", skip_serializing_if = "is_one_f32")]
        weight: f32,
    },
    ParentSpace {
        node: String,
        /// Driving rig node name, or `"@world"` for world space.
        parent: String,
        #[serde(default, skip_serializing_if = "is_zero3")]
        offset_translation: [f32; 3],
        #[serde(default = "ident_quat", skip_serializing_if = "is_ident_quat")]
        offset_rotation: [f32; 4],
        #[serde(default = "yes_bool", skip_serializing_if = "is_yes_bool")]
        translate: bool,
        #[serde(default = "yes_bool", skip_serializing_if = "is_yes_bool")]
        rotate: bool,
        #[serde(default, skip_serializing_if = "is_false")]
        scale: bool,
        #[serde(default = "full_mix", skip_serializing_if = "is_one_f32")]
        weight: f32,
    },
    Twist {
        node: String,
        source: String,
        #[serde(default = "axis_y", skip_serializing_if = "is_axis_y")]
        axis: [f32; 3],
        #[serde(default = "half_f32")]
        factor: f32,
        #[serde(default = "yes_bool", skip_serializing_if = "is_yes_bool")]
        additive: bool,
        #[serde(default = "full_mix", skip_serializing_if = "is_one_f32")]
        weight: f32,
    },
    CopyTransform {
        node: String,
        source: String,
        #[serde(default, skip_serializing_if = "ConstraintSpace::is_default")]
        space: ConstraintSpace,
        #[serde(default = "yes_bool", skip_serializing_if = "is_yes_bool")]
        translate: bool,
        #[serde(default = "yes_bool", skip_serializing_if = "is_yes_bool")]
        rotate: bool,
        #[serde(default, skip_serializing_if = "is_false")]
        scale: bool,
        #[serde(default, skip_serializing_if = "is_false")]
        additive: bool,
        #[serde(default = "full_mix", skip_serializing_if = "is_one_f32")]
        weight: f32,
    },
    Clamp {
        node: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_translation: Option<[f32; 3]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_translation: Option<[f32; 3]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_scale: Option<[f32; 3]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_scale: Option<[f32; 3]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_swing: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        twist_axis: Option<[f32; 3]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        twist: Option<[f32; 2]>,
        #[serde(default = "full_mix", skip_serializing_if = "is_one_f32")]
        weight: f32,
    },
}

fn yes_bool() -> bool { true }
fn is_yes_bool(b: &bool) -> bool { *b }
fn is_false(b: &bool) -> bool { !*b }
fn is_zero_f32(x: &f32) -> bool { *x == 0. }
fn is_one_f32(x: &f32) -> bool { *x == 1. }
fn is_zero3(v: &[f32; 3]) -> bool { *v == [0.; 3] }
fn axis_y() -> [f32; 3] { [0., 1., 0.] }
fn is_axis_y(v: &[f32; 3]) -> bool { *v == [0., 1., 0.] }
fn axis_z() -> [f32; 3] { [0., 0., 1.] }
fn is_axis_z(v: &[f32; 3]) -> bool { *v == [0., 0., 1.] }
fn ident_quat() -> [f32; 4] { [0., 0., 0., 1.] }
fn is_ident_quat(q: &[f32; 4]) -> bool { *q == [0., 0., 0., 1.] }
fn half_f32() -> f32 { 0.5 }
fn pi_limit() -> f32 { std::f32::consts::PI }
fn is_pi(x: &f32) -> bool { *x == std::f32::consts::PI }
fn is_default_fbik_iters(n: &u8) -> bool { *n == 10 }
fn is_default_fbik_damping(x: &f32) -> bool { *x == 0.65 }
fn is_default_pelvis_shift(x: &f32) -> bool { *x == 0.35 }
fn is_default_pelvis_twist(x: &f32) -> bool { *x == 0.5 }
fn is_default_fbik_tolerance(x: &f32) -> bool { *x == 1e-3 }

fn valid_unit_quat(q: &[f32; 4]) -> bool {
    let v = Quat::from_array(*q);
    v.is_finite() && (0.98..=1.02).contains(&v.length_squared())
}
fn valid_nonzero_axis(a: &[f32; 3]) -> bool {
    valid_point(a) && Vec3::from_array(*a).length_squared() >= 1e-12
}
fn valid_angle_range(r: [f32; 2]) -> bool {
    let pi = std::f32::consts::PI;
    r[0].is_finite() && r[1].is_finite() && r[0] <= r[1] && r[0] >= -pi && r[1] <= pi
}

impl Fbik {
    pub fn validate(&mut self) -> Result<()> {
        if !self.enabled {
            return Ok(());
        }
        let pi = std::f32::consts::PI;
        if !valid_name(&self.root)
            || self.effectors.is_empty()
            || self.effectors.len() > MAX_FBIK_EFFECTORS
            || self.limits.len() > MAX_BONE_LIMITS
            || !(1..=32).contains(&self.iterations)
            || !(0.05..=1.0).contains(&self.damping)
            || !(0.0..=2.0).contains(&self.pelvis_shift)
            || !(0.0..=std::f32::consts::FRAC_PI_2).contains(&self.pelvis_twist)
            || !unit(self.weight)
            || !(1e-5..=0.1).contains(&self.tolerance)
        {
            return Err(format!(
                "fbik requires root, 1..={MAX_FBIK_EFFECTORS} effectors, 0..={MAX_BONE_LIMITS} limits, iterations 1..=32, damping 0.05..=1, pelvisShift 0..=2, pelvisTwist 0..=PI/2 and weight 0..=1"
            ));
        }
        let mut nodes = std::collections::BTreeSet::new();
        for eff in &mut self.effectors {
            if !valid_name(&eff.node)
                || !nodes.insert(eff.node.clone())
                || eff.chain_root.as_ref().is_some_and(|r| !valid_name(r))
                || !valid_point(&eff.target)
                || eff.pole.as_ref().is_some_and(|p| !valid_point(p))
                || eff.rotation.as_ref().is_some_and(|q| !valid_unit_quat(q))
                || !unit(eff.weight)
                || !unit(eff.rotation_weight)
                || !unit(eff.pull)
                || !(0.0..=10.0).contains(&eff.priority)
            {
                return Err(
                    "fbik effector requires unique node, finite target, unit rotation, weights 0..=1 and priority 0..=10"
                        .into(),
                );
            }
            if let Some(q) = eff.rotation.as_mut() {
                *q = Quat::from_array(*q).normalize().to_array();
            }
        }
        let mut limit_nodes = std::collections::BTreeSet::new();
        for lim in &self.limits {
            if !valid_name(&lim.node)
                || !limit_nodes.insert(lim.node.as_str())
                || lim.swing.is_some_and(|s| !(0.0..=pi).contains(&s))
                || lim.twist_axis.as_ref().is_some_and(|a| !valid_nonzero_axis(a))
                || lim.twist.is_some_and(|r| !valid_angle_range(r))
                || lim.hinge_axis.as_ref().is_some_and(|a| !valid_nonzero_axis(a))
                || lim.hinge.is_some_and(|r| !valid_angle_range(r))
                || !unit(lim.stiffness)
            {
                return Err(
                    "fbik limit requires unique node, swing 0..=PI, twist/hinge ranges within -PI..=PI, nonzero axes and stiffness 0..=1"
                        .into(),
                );
            }
        }
        Ok(())
    }
    fn interpolate(&mut self, old: &Self, t: f32) {
        if self.root != old.root {
            return;
        }
        let mix = |a: f32, b: f32| a + (b - a) * t;
        let xyz = |a: [f32; 3], b: [f32; 3]| Vec3::from_array(a).lerp(Vec3::from_array(b), t).to_array();
        self.weight = mix(old.weight, self.weight);
        for b in &mut self.effectors {
            let Some(a) = old.effectors.iter().find(|e| e.node == b.node) else {
                continue;
            };
            b.target = xyz(a.target, b.target);
            b.weight = mix(a.weight, b.weight);
            b.rotation_weight = mix(a.rotation_weight, b.rotation_weight);
            if let (Some(p), Some(q)) = (a.pole, b.pole) {
                b.pole = Some(xyz(p, q));
            }
            if let (Some(qa), Some(qb)) = (a.rotation, b.rotation) {
                b.rotation = Some(
                    Quat::from_array(qa)
                        .slerp(Quat::from_array(qb), t)
                        .normalize()
                        .to_array(),
                );
            }
        }
    }
}

impl Constraint {
    pub fn validate(&mut self) -> Result<()> {
        let pi = std::f32::consts::PI;
        match self {
            Self::Aim { node, target, axis, up_axis, world_up, limit, weight } => {
                let target_ok = match target {
                    ConstraintTarget::Point(p) => valid_point(p),
                    ConstraintTarget::Node { node: n, offset } => valid_name(n) && valid_point(offset),
                };
                if !valid_name(node)
                    || !target_ok
                    || !valid_nonzero_axis(axis)
                    || up_axis.as_ref().is_some_and(|a| !valid_nonzero_axis(a))
                    || world_up.as_ref().is_some_and(|a| !valid_nonzero_axis(a))
                    || !(0.0..=pi).contains(limit)
                    || !unit(*weight)
                {
                    return Err("aim constraint requires node, target, nonzero axis, limit 0..=PI and weight 0..=1".into());
                }
            }
            Self::ParentSpace { node, parent, offset_translation, offset_rotation, weight, .. } => {
                if !valid_name(node)
                    || !valid_name(parent)
                    || node == parent
                    || !valid_point(offset_translation)
                    || !valid_unit_quat(offset_rotation)
                    || !unit(*weight)
                {
                    return Err("parentSpace constraint requires distinct node and parent (or @world), finite offset, unit offsetRotation and weight 0..=1".into());
                }
                *offset_rotation = Quat::from_array(*offset_rotation).normalize().to_array();
            }
            Self::Twist { node, source, axis, factor, weight, .. } => {
                if !valid_name(node)
                    || !valid_name(source)
                    || !valid_nonzero_axis(axis)
                    || !(-2.0..=2.0).contains(factor)
                    || !unit(*weight)
                {
                    return Err("twist constraint requires node, source, nonzero axis, factor -2..=2 and weight 0..=1".into());
                }
            }
            Self::CopyTransform { node, source, weight, .. } => {
                if !valid_name(node) || !valid_name(source) || !unit(*weight) {
                    return Err("copyTransform constraint requires node, source and weight 0..=1".into());
                }
            }
            Self::Clamp {
                node,
                min_translation,
                max_translation,
                min_scale,
                max_scale,
                max_swing,
                twist_axis,
                twist,
                weight,
            } => {
                let pair_ok = |lo: Option<[f32; 3]>, hi: Option<[f32; 3]>, positive: bool| {
                    let check = |v: [f32; 3]| {
                        valid_point(&v) && (!positive || v.iter().all(|&x| x >= 1e-4 && x <= 1000.))
                    };
                    lo.is_none_or(check)
                        && hi.is_none_or(check)
                        && match (lo, hi) {
                            (Some(a), Some(b)) => (0..3).all(|i| a[i] <= b[i]),
                            _ => true,
                        }
                };
                if !valid_name(node)
                    || !pair_ok(*min_translation, *max_translation, false)
                    || !pair_ok(*min_scale, *max_scale, true)
                    || max_swing.is_some_and(|s| !(0.0..=pi).contains(&s))
                    || twist_axis.as_ref().is_some_and(|a| !valid_nonzero_axis(a))
                    || twist.is_some_and(|r| !valid_angle_range(r))
                    || !unit(*weight)
                {
                    return Err("clamp constraint requires node, ordered finite bounds, swing 0..=PI, twist within -PI..=PI and weight 0..=1".into());
                }
            }
        }
        Ok(())
    }
    fn interpolate(&mut self, old: &Self, t: f32) {
        let mix = |a: f32, b: f32| a + (b - a) * t;
        let xyz = |a: [f32; 3], b: [f32; 3]| Vec3::from_array(a).lerp(Vec3::from_array(b), t).to_array();
        match (old, self) {
            (
                Self::Aim { node: na, target: ta, weight: wa, .. },
                Self::Aim { node: nb, target: tb, weight: wb, .. },
            ) if na == nb => {
                *wb = mix(*wa, *wb);
                if let (ConstraintTarget::Point(pa), ConstraintTarget::Point(pb)) = (ta, tb) {
                    *pb = xyz(*pa, *pb);
                }
            }
            (
                Self::ParentSpace { node: na, parent: pa, offset_translation: ta, offset_rotation: ra, weight: wa, .. },
                Self::ParentSpace { node: nb, parent: pb, offset_translation: tb, offset_rotation: rb, weight: wb, .. },
            ) if na == nb && pa == pb => {
                *wb = mix(*wa, *wb);
                *tb = xyz(*ta, *tb);
                *rb = Quat::from_array(*ra).slerp(Quat::from_array(*rb), t).normalize().to_array();
            }
            (
                Self::Twist { node: na, source: sa, factor: fa, weight: wa, .. },
                Self::Twist { node: nb, source: sb, factor: fb, weight: wb, .. },
            ) if na == nb && sa == sb => {
                *fb = mix(*fa, *fb);
                *wb = mix(*wa, *wb);
            }
            (
                Self::CopyTransform { node: na, source: sa, weight: wa, .. },
                Self::CopyTransform { node: nb, source: sb, weight: wb, .. },
            ) if na == nb && sa == sb => {
                *wb = mix(*wa, *wb);
            }
            (
                Self::Clamp { node: na, weight: wa, .. },
                Self::Clamp { node: nb, weight: wb, .. },
            ) if na == nb => {
                *wb = mix(*wa, *wb);
            }
            _ => {}
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Transition {
    pub clip: Option<String>,
    pub seconds: f32,
    pub rate: f32,
    pub elapsed: f32,
    pub duration: f32,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Animation {
    pub fade: f32,
    #[serde(skip_serializing_if = "TransitionMode::is_default")]
    pub fade_mode: TransitionMode,
    pub rate: f32,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<Layer>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub look: Vec<Look>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ik: Vec<Ik>,
    /// Multi-effector full-body IK solve (pelvis shift/twist + bone angular limits).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fbik: Option<Box<Fbik>>,
    /// Declarative post-pose rig constraint stack (`aim`, `parentSpace`, `twist`, `copyTransform`, `clamp`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub constraints: Vec<Constraint>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub morphs: Vec<MorphControl>,
    /// Runtime facial expression controls and optional inline corrective rules.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expressions: Option<Box<crate::visual::evaluator::Expressions>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locomotion: Option<Box<Locomotion>>,
    /// An authored state machine that owns the base pose in place of `clip`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub graph: Option<Box<graph::Machine>>,
    /// A physics pose blended over everything else. See `ragdoll.rs`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ragdoll: Option<Box<ragdoll::Ragdoll>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transition: Option<Transition>,
    /// Active single-pose inertialization decay for plain/matching clip cuts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inertialize: Option<Box<Inertialize>>,
    #[serde(skip_serializing_if = "FadeHistory::is_empty")]
    pub history: FadeHistory,
}
impl Default for Animation {
    fn default() -> Self {
        Self {
            fade: 0.,
            fade_mode: TransitionMode::Blend,
            rate: 1.,
            layers: vec![],
            look: vec![],
            ik: vec![],
            fbik: None,
            constraints: vec![],
            morphs: vec![],
            expressions: None,
            locomotion: None,
            graph: None,
            ragdoll: None,
            transition: None,
            inertialize: None,
            history: FadeHistory::default(),
        }
    }
}
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct AnimationChange {
    pub fade: Option<f32>,
    pub fade_mode: Option<TransitionMode>,
    pub rate: Option<f32>,
    pub layers: Option<Vec<LayerInput>>,
    pub look: Option<Vec<Look>>,
    pub ik: Option<Vec<Ik>>,
    pub fbik: Option<Fbik>,
    pub constraints: Option<Vec<Constraint>>,
    pub morphs: Option<Vec<MorphControl>>,
    pub expressions: Option<crate::visual::evaluator::ExpressionsRequest>,
    pub locomotion: Option<LocomotionRequest>,
    pub graph: Option<graph::Request>,
    pub ragdoll: Option<ragdoll::Request>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Marker {
    pub name: String,
    pub time: f32,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MotionClip {
    pub seconds: f32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub markers: Vec<Marker>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub root: Vec<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locomotion: Option<GaitTrack>,
}
pub type Motion = BTreeMap<String, MotionClip>;

/// Omitted local time preserves the current clock of the same layer, even
/// when an agent updates its mask or weight on every simulation tick.
#[derive(Debug, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct LayerInput {
    pub clip: String,
    pub seconds: Option<f32>,
    pub speed: f32,
    pub looping: bool,
    pub weight: f32,
    pub additive: bool,
    pub mask: Option<String>,
}
impl Default for LayerInput {
    fn default() -> Self {
        Self {
            clip: String::new(),
            seconds: None,
            speed: 1.,
            looping: true,
            weight: 1.,
            additive: false,
            mask: None,
        }
    }
}

fn valid_name(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= crate::visual::MAX_CLIP_NAME
}
fn valid_point(p: &[f32; 3]) -> bool {
    p.iter().all(|v| v.abs() <= 100_000.)
}
fn unit(v: f32) -> bool {
    (0.0..=1.).contains(&v)
}

impl Animation {
    fn apply(&mut self, changes: AnimationChange) -> Result<()> {
        if let Some(rate) = changes.rate {
            self.rate = rate
        }
        if let Some(fade) = changes.fade {
            self.fade = fade
        }
        if let Some(fade_mode) = changes.fade_mode {
            self.fade_mode = fade_mode
        }
        if let Some(look) = changes.look {
            self.look = look
        }
        if let Some(ik) = changes.ik {
            self.ik = ik
        }
        if let Some(mut fbik) = changes.fbik {
            fbik.validate()?;
            if fbik.enabled {
                self.fbik = Some(Box::new(fbik));
            } else {
                self.fbik = None;
            }
        }
        if let Some(mut constraints) = changes.constraints {
            if constraints.len() > MAX_CONSTRAINTS {
                return Err(format!("animation budget is {MAX_CONSTRAINTS} rig constraints"));
            }
            for c in &mut constraints {
                c.validate()?;
            }
            self.constraints = constraints;
        }
        if let Some(morphs) = changes.morphs {
            self.morphs = morphs
        }
        if let Some(request) = changes.expressions {
            crate::visual::evaluator::Expressions::apply_request(request, &mut self.expressions)?;
        }
        if let Some(request) = changes.locomotion {
            request.validate()?;
            if request.enabled {
                self.locomotion.get_or_insert_with(Default::default).request = request;
            } else if self.locomotion.take().is_some() && changes.rate.is_none() {
                self.rate = 1.;
            }
        }
        if let Some(request) = changes.graph {
            request.apply(&mut self.graph)?;
        }
        if self.graph.is_some() && self.locomotion.is_some() {
            return Err(
                "animation.graph and animation.locomotion both own the base pose. Disable one before enabling the other"
                    .into(),
            );
        }
        // After the graph request, so a get-up state wins over `enter`.
        if let Some(request) = changes.ragdoll {
            request.apply(&mut self.ragdoll, &mut self.graph)?;
        }
        if let Some(layers) = changes.layers {
            self.layers = layers
                .into_iter()
                .enumerate()
                .map(|(i, l)| {
                    let old = self.layers.get(i).filter(|old| old.clip == l.clip);
                    Layer {
                        seconds: l.seconds.unwrap_or_else(|| old.map_or(0., |s| s.seconds)),
                        clip: l.clip,
                        speed: l.speed,
                        looping: l.looping,
                        weight: l.weight,
                        additive: l.additive,
                        mask: l.mask,
                    }
                })
                .collect();
        }
        if !(0.0..=32.).contains(&self.rate) || !(0.0..=60.).contains(&self.fade) {
            return Err(
                "animation requires a playback rate from 0 to 32 and a fade up to 60 seconds"
                    .into(),
            );
        }
        if self.layers.len() > MAX_LAYERS
            || self.look.len() > MAX_LOOK_TARGETS
            || self.ik.len() > MAX_IK_CHAINS
        {
            return Err(format!(
                "animation budget is {MAX_LAYERS} layers, {MAX_LOOK_TARGETS} look targets and {MAX_IK_CHAINS} two-bone IK chains"
            ));
        }
        if self.morphs.len() > MAX_MORPH_CONTROLS {
            return Err(format!(
                "animation budget is {MAX_MORPH_CONTROLS} morph controls"
            ));
        }
        let mut changed = std::collections::BTreeSet::new();
        for control in &self.morphs {
            if !valid_name(&control.node)
                || !valid_name(&control.target)
                || !unit(control.mix)
                || !(-MORPH_LIMIT..=MORPH_LIMIT).contains(&control.weight)
                || !changed.insert((&control.node, &control.target))
            {
                return Err(
                    "morphs need unique node and target names, a weight in -32..32 and mix in 0..1"
                        .into(),
                );
            }
        }
        for layer in &self.layers {
            if !valid_name(&layer.clip)
                || layer.mask.as_ref().is_some_and(|n| !valid_name(n))
                || !(-1e6..=1e6).contains(&layer.seconds)
                || !(-32.0..=32.).contains(&layer.speed)
                || !unit(layer.weight)
            {
                return Err("invalid layer name, weight, time, speed or mask".into());
            }
        }
        for aim in &self.look {
            if !valid_name(&aim.node)
                || !valid_point(&aim.axis)
                || Vec3::from_array(aim.axis).length_squared() < 1e-12
                || !valid_point(&aim.target)
                || !unit(aim.weight)
                || !(0.0..=std::f32::consts::PI).contains(&aim.limit)
            {
                return Err("look requires a node, a local nonzero axis, a world target, weight 0..1 and a limit up to PI radians".into());
            }
        }
        for chain in &self.ik {
            if ![&chain.root, &chain.joint, &chain.end]
                .into_iter()
                .all(|s| valid_name(s))
                || chain.root == chain.joint
                || chain.joint == chain.end
                || chain.root == chain.end
                || !valid_point(&chain.target)
                || chain.pole.as_ref().is_some_and(|v| !valid_point(v))
                || !unit(chain.weight)
            {
                return Err("IK requires distinct root, joint and end names, a world target, an optional pole and weight 0..1".into());
            }
        }
        Ok(())
    }
}
impl Transition {
    pub fn weight(&self) -> f32 {
        let t = (self.elapsed / self.duration.max(1e-8)).clamp(0., 1.);
        t * t * (3. - 2. * t)
    }
}

/// Advance animation playback clocks for all unlocked actors.
///
/// Parallelizes across disjoint mutable [`Presentation`] entries when actor
/// count exceeds threshold; results are bit-identical across all thread counts.
pub fn advance_animations(
    poses: &mut BTreeMap<String, Presentation>,
    locked: Option<&std::collections::BTreeSet<String>>,
) {
    let threshold = if cfg!(test) { 8 } else { 64 };
    if poses.len() >= threshold && crate::parallel::configured_threads() > 1 {
        let mut refs: Vec<&mut Presentation> = poses
            .iter_mut()
            .filter(|(id, _)| locked.is_none_or(|set| !set.contains(*id)))
            .map(|(_, pose)| pose)
            .collect();
        crate::parallel::par_for_each_mut_chunks(&mut refs, threshold, 16, |_, chunk| {
            for pose in chunk.iter_mut() {
                pose.advance_animation();
            }
        });
        return;
    }
    for (id, pose) in poses.iter_mut() {
        if locked.is_none_or(|set| !set.contains(id)) {
            pose.advance_animation();
        }
    }
}

/// Deterministically interpolate animation states for a batch of actors at
/// subframe fraction `t`, returning results in exact input index order.
pub fn interpolate_batch(pairs: &[(&Presentation, &Presentation)], t: f32) -> Vec<Option<Animation>> {
    let threshold = if cfg!(test) { 4 } else { 16 };
    crate::parallel::par_map_indexed(pairs, threshold, |_, &(current, old)| {
        interpolate(current, old, t)
    })
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
fn mix_point(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    Vec3::from_array(a).lerp(Vec3::from_array(b), t).to_array()
}
pub(super) fn mix_layers(last: &[Layer], now: &mut [Layer], t: f32) {
    for (a, b) in last.iter().zip(now) {
        if a.clip == b.clip && a.mask == b.mask {
            b.seconds = mix(a.seconds, b.seconds, t);
            b.weight = mix(a.weight, b.weight, t);
        }
    }
}
pub(super) fn mix_morphs(last: &[MorphControl], now: &mut [MorphControl], t: f32) {
    for b in now {
        if let Some(a) = last.iter().find(|a| a.node == b.node && a.target == b.target) {
            b.weight = mix(a.weight, b.weight, t);
            b.mix = mix(a.mix, b.mix, t);
        }
    }
}
pub(super) fn mix_look(last: &[Look], now: &mut [Look], t: f32) {
    for (a, b) in last.iter().zip(now) {
        if a.node == b.node {
            b.target = mix_point(a.target, b.target, t);
            b.weight = mix(a.weight, b.weight, t);
        }
    }
}
pub(super) fn mix_ik(last: &[Ik], now: &mut [Ik], t: f32) {
    for (a, b) in last.iter().zip(now) {
        if a.root == b.root && a.joint == b.joint && a.end == b.end {
            b.target = mix_point(a.target, b.target, t);
            b.weight = mix(a.weight, b.weight, t);
            if let (Some(p), Some(q)) = (a.pole, b.pole) {
                b.pole = Some(mix_point(p, q, t));
            }
        }
    }
}

pub fn interpolate(current: &Presentation, old: &Presentation, t: f32) -> Option<Animation> {
    let mut pose = current.animation.clone()?;
    pose.subframe(current, old, t);
    if let Some(machine) = pose.graph.as_deref_mut() {
        let before = old.animation.as_ref().and_then(|a| a.graph.as_deref());
        machine.subframe(before, t);
    }
    if let Some(ragdoll) = pose.ragdoll.as_deref_mut() {
        ragdoll.subframe(old.animation.as_ref().and_then(|a| a.ragdoll.as_deref()), t);
    }
    let Some(last) = &old.animation else {
        return Some(pose);
    };
    mix_layers(&last.layers, &mut pose.layers, t);
    mix_morphs(&last.morphs, &mut pose.morphs, t);
    mix_look(&last.look, &mut pose.look, t);
    mix_ik(&last.ik, &mut pose.ik, t);
    if let (Some(a), Some(b)) = (last.fbik.as_deref(), pose.fbik.as_deref_mut()) {
        b.interpolate(a, t);
    }
    for (a, b) in last.constraints.iter().zip(&mut pose.constraints) {
        b.interpolate(a, t);
    }
    if let (Some(a), Some(b)) = (last.expressions.as_deref(), pose.expressions.as_deref_mut()) {
        b.interpolate(a, t);
    }
    if let (Some(a), Some(b)) = (&last.locomotion, &mut pose.locomotion) {
        b.interpolate(a, t)
    }
    Some(pose)
}
/// Preserve exact integral tick boundaries through single-precision storage.
/// A fractional cursor or variable rate still advances from its explicit time.
fn advance(value: f32, rate: f32) -> f32 {
    if rate == 0. {
        return value;
    }
    let ticks = value as f64 * crate::HZ as f64;
    let nearest = ticks.round();
    let origin = if (nearest - ticks).abs() <= ticks.abs() * f32::EPSILON as f64 {
        nearest
    } else {
        ticks
    };
    ((origin + rate as f64) / crate::HZ as f64) as f32
}
impl Presentation {
    pub fn animate(
        &mut self,
        clip: Option<String>,
        seconds: Option<f32>,
        change: Option<AnimationChange>,
    ) -> Result<()> {
        let rate = self.animation.as_ref().map_or(1., |a| a.rate);
        if let Some(c) = change {
            let mut animation = self.animation.clone().unwrap_or_default();
            animation.apply(c)?;
            self.animation = Some(animation);
        }
        if let Some(v) = clip {
            let clip = (!v.is_empty()).then_some(v);
            if clip != self.clip {
                if let Some(a) = &mut self.animation {
                    let previous_looping = a.locomotion.as_ref().map(|g| g.previous_looping);
                    if let Some(gait) = a.locomotion.as_mut() {
                        gait.previous_looping = gait.looping;
                        gait.decision = None;
                    }
                    if a.fade > 0. && a.fade_mode == TransitionMode::Inertialize {
                        let serial = a.inertialize.as_deref().map_or(1, |i| i.serial.wrapping_add(1));
                        let from = vec![CutSample {
                            clip: self.clip.clone(),
                            seconds: self.seconds,
                            rate,
                            looping: previous_looping.unwrap_or(true),
                            weight: 1.,
                            scaled: true,
                        }];
                        let to = vec![CutSample {
                            clip: clip.clone(),
                            seconds: 0.,
                            rate: a.rate,
                            looping: a.locomotion.as_ref().map_or(true, |g| g.looping),
                            weight: 1.,
                            scaled: true,
                        }];
                        let prior = a.inertialize.take();
                        a.inertialize = Some(Inertialize::chain(prior, serial, a.fade, from, to));
                        a.transition = None;
                        a.history.clear();
                    } else {
                        let next = (a.fade > 0.).then(|| Transition {
                            clip: self.clip.clone(),
                            seconds: self.seconds,
                            rate,
                            elapsed: 0.,
                            duration: a.fade,
                        });
                        a.history.replace(&mut a.transition, next, previous_looping);
                        a.inertialize = None;
                    }
                }
                self.seconds = 0.;
                self.clip = clip;
            }
        }
        if let Some(v) = seconds {
            // A scripted indexed action can restart in place. Skipping
            // backwards over an interval must not reverse its movement or
            // play every crossed contact marker a second time.
            if let Some(gait) = self.animation.as_mut().and_then(|a| a.locomotion.as_mut()) {
                gait.jumped = true;
                gait.decision = None;
            }
            // A cut made on this tick leads to where the clip now starts.
            if let Some(cut) = self.animation.as_mut().and_then(|a| a.inertialize.as_deref_mut())
                && cut.elapsed == 0.
            {
                for to in &mut cut.to {
                    to.seconds = v;
                }
            }
            self.seconds = v
        }
        Ok(())
    }
    pub fn advance_animation(&mut self) {
        let rate = self.animation.as_ref().map_or(1., |a| a.rate);
        self.seconds = advance(self.seconds, rate);
        if let Some(a) = &mut self.animation {
            if let Some(gait) = a.locomotion.as_mut() {
                gait.jumped = false;
            }
            if let Some(t) = &mut a.transition {
                t.step();
                if t.elapsed >= t.duration {
                    a.transition = None;
                }
            }
            if a.inertialize.as_deref_mut().is_some_and(|i| !i.step()) {
                a.inertialize = None;
            }
            a.history.step(a.transition.is_some());
            if a.ragdoll.as_deref_mut().is_some_and(|r| !r.step()) {
                a.ragdoll = None;
            }
            for layer in &mut a.layers {
                layer.seconds = advance(layer.seconds, layer.speed);
            }
        }
    }
}

pub fn validate_motion(tracks: &Motion) -> Result<()> {
    let mut samples = 0usize;
    if tracks.len() > MAX_MOTION_CLIPS {
        return Err(format!("at most {MAX_MOTION_CLIPS} motion clips"));
    }
    locomotion::validate_tracks(tracks)?;
    for (key, track) in tracks {
        let n = track.root.len();
        samples += n;
        if !valid_name(key)
            || !(0.0..=86_400.).contains(&track.seconds)
            || track.markers.len() > MAX_CLIP_MARKERS
            || track
                .markers
                .iter()
                .any(|m| !crate::valid_id(&m.name) || !(0.0..=track.seconds).contains(&m.time))
            || n == 1
            || n > MAX_MOTION_ROOT_SAMPLES_PER_CLIP
            || samples > MAX_MOTION_ROOT_SAMPLES
            || track.root.iter().any(|p| !valid_point(p))
            || n > 0 && (track.seconds <= 0. || track.root[0] != [0.; 3])
        {
            return Err(format!(
                "invalid motion metadata or sample budget for {key}"
            ));
        }
    }
    Ok(())
}

#[derive(Debug, Clone)]
struct Binding {
    asset: String,
    offset: Vec3,
    scale: Vec3,
    rotation: Quat,
    speed: f32,
    looping: bool,
}
#[derive(Debug, Clone, Default)]
pub struct Timelines {
    clips: crate::Lent<BTreeMap<String, Motion>>,
    indexes: BTreeMap<String, std::sync::Arc<MotionIndex>>,
    graphs: BTreeMap<String, std::sync::Arc<graph::Compiled>>,
    actors: BTreeMap<String, Binding>,
    invalid: Option<String>,
}
impl Timelines {
    pub fn new(p: &Project) -> Self {
        let mut result = Self::default();
        result.compile_graphs(p);
        result.bind(p, &p.scene.entities);
        result
    }
    /// The same animations for another scene of `source`, as if made anew for it. What was read of a
    /// model stays, also while nothing shows it.
    pub(crate) fn follow(&self, source: &Project, entities: &[crate::Entity]) -> Self {
        let mut next = Self::default();
        if self.invalid.is_some() {
            next.compile_graphs(source);
        } else {
            next.clips = self.clips.clone();
            next.indexes = self.indexes.clone();
            next.graphs = self.graphs.clone();
        }
        next.bind(source, entities);
        next
    }
    /// What depends on the scene, for a comparison.
    #[cfg(test)]
    pub(crate) fn bound(&self) -> String {
        format!("{:?} {:?} {:?}", self.actors, self.graphs, self.invalid)
    }
    fn bind(&mut self, p: &Project, entities: &[crate::Entity]) {
        for e in entities {
            let Some(v) = &e.components.visual else {
                continue;
            };
            let Some(id) = &v.asset else { continue };
            let Some(value) = p.assets.get(id).and_then(|a| a.settings.get("motion")) else {
                continue;
            };
            if !self.clips.contains_key(id) {
                match serde_json::from_value::<Motion>(value.clone()) {
                    Ok(mut tracks) if validate_motion(&tracks).is_ok() => {
                        if let Ok(index) = MotionIndex::new(&tracks) {
                            self.indexes
                                .insert(id.clone(), std::sync::Arc::new(index));
                            // The runtime clock only needs duration, markers
                            // and root displacement. Keep the indexed poses
                            // once per asset, including across stage clones.
                            for clip in tracks.values_mut() {
                                clip.locomotion = None;
                            }
                        }
                        self.clips.insert(id.clone(), tracks);
                    }
                    _ => {
                        self.invalid = Some(format!("invalid motion metadata on {id}"));
                        break;
                    }
                }
            }
            self.actors.insert(
                e.id.clone(),
                Binding {
                    asset: id.clone(),
                    offset: Vec3::from_array(v.translation),
                    scale: Vec3::from_array(v.scale) * Vec3::from_array(v.size),
                    rotation: Quat::from_array(v.rotation).normalize(),
                    speed: v.speed,
                    looping: v.looping,
                },
            );
        }
    }
    pub fn has_actor(&self, id: &str) -> bool {
        self.actors.contains_key(id)
    }
    pub fn check(&self) -> Result<()> {
        if let Some(error) = &self.invalid {
            return Err(error.clone());
        }
        Ok(())
    }
    pub fn decorate(
        &self,
        id: &str,
        actor: &mut Value,
        old: Option<&Presentation>,
        pose: &Presentation,
    ) -> Result<()> {
        if let Some(error) = &self.invalid {
            return Err(error.clone());
        }
        // Gameplay reads the blend. The bones stay out of its frame.
        if let Some(view) = actor
            .pointer_mut("/animation/ragdoll")
            .and_then(Value::as_object_mut)
        {
            view.remove("bones");
            view.remove("nodeRegions");
        }
        let Some(binding) = self.actors.get(id) else {
            return Ok(());
        };
        let tracks = &self.clips[&binding.asset];
        let old = old.unwrap_or(pose);
        if let Some(machine) = pose
            .animation
            .as_ref()
            .and_then(|a| a.graph.as_deref())
            .filter(|m| !m.state.is_empty())
        {
            // A frozen actor repeats its cursor. Report each step once.
            let stepped = old.animation.as_ref().and_then(|a| a.graph.as_deref()) != Some(machine);
            let moved = if stepped {
                Vec3::from_array(machine.root)
            } else {
                Vec3::ZERO
            };
            let local = binding.rotation * (binding.scale * moved);
            let world = Quat::from_array(pose.rotation) * (Vec3::from_array(pose.scale) * local);
            let duration = pose
                .clip
                .as_ref()
                .and_then(|k| tracks.get(k))
                .map_or(0., |c| c.seconds);
            actor["clipTime"] = json!(pose.seconds);
            actor["clipDuration"] = json!(duration);
            actor["clipEnded"] = json!(machine.ended);
            actor["rootDelta"] = json!(world.to_array());
            let fired: Vec<&str> = machine
                .events
                .iter()
                .filter(|_| stepped)
                .map(|e| e.name.as_str())
                .collect();
            actor["markers"] = json!(fired);
            if !stepped
                && let Some(view) = actor
                    .pointer_mut("/animation/graph")
                    .and_then(Value::as_object_mut)
            {
                view.remove("events");
                view.remove("root");
            }
            return Ok(());
        }
        let mut displacement = Vec3::ZERO;
        let mut events = vec![];
        let mut elapsed = 0.;
        let mut duration = 0.;
        let mut ended = false;
        let gait = pose
            .animation
            .as_ref()
            .and_then(|a| a.locomotion.as_deref());
        let jumped = gait.is_some_and(|g| g.jumped);
        let changed = old.clip != pose.clip || jumped;
        if let Some(c) = pose.clip.as_ref().and_then(|k| tracks.get(k)) {
            let looping = gait.map_or(binding.looping, |g| g.looping);
            let start = binding.clock(
                c,
                if jumped {
                    pose.seconds
                } else if changed {
                    0.
                } else {
                    old.seconds
                },
            );
            let end = binding.clock(c, pose.seconds);
            duration = c.seconds;
            elapsed = c.time(end, looping);
            ended = !looping
                && if binding.speed < 0. {
                    end <= 0.
                } else {
                    end >= duration
                };
            displacement = c.delta(start, end, looping);
            let entered = changed
                && (!jumped
                    || start == 0. && (old.clip != pose.clip || old.seconds != pose.seconds));
            events = c.crossings(start, end, looping, entered);
        }
        if let Some((a, t)) = pose.animation.as_ref().and_then(|a| Some((a, a.transition.as_ref()?))) {
            let mut previous = Vec3::ZERO;
            if let Some(c) = t.clip.as_ref().and_then(|k| tracks.get(k)) {
                let then = if changed {
                    old.seconds
                } else {
                    old.animation
                        .as_ref()
                        .and_then(|a| a.transition.as_ref())
                        .map_or(t.seconds, |s| s.seconds)
                };
                previous = c.delta(
                    binding.clock(c, then),
                    binding.clock(c, t.seconds),
                    gait.map_or(binding.looping, |g| g.previous_looping),
                );
            }
            // Use matching recorded clocks, including paused and restored
            // actors. Only the active destination contributes markers.
            let previous = a.history.carry(previous, |source| {
                let to = &source.clip;
                let c = tracks.get(to.clip.as_ref()?)?;
                let old = old.animation.as_ref()?;
                let from = old.history.sources().iter().map(|s| &s.clip)
                    .chain(old.transition.as_ref())
                    .find(|p| p.clip == to.clip && p.rate == to.rate
                        && (p.seconds == to.seconds || advance(p.seconds, p.rate) == to.seconds))?;
                Some(c.delta(
                    binding.clock(c, from.seconds),
                    binding.clock(c, to.seconds),
                    source.looping.unwrap_or(binding.looping),
                ))
            }, Vec3::lerp);
            displacement = previous.lerp(displacement, t.weight());
        }
        let local = binding.rotation * (binding.scale * displacement);
        let world = Quat::from_array(pose.rotation) * (Vec3::from_array(pose.scale) * local);
        actor["clipTime"] = json!(elapsed);
        actor["clipDuration"] = json!(duration);
        actor["clipEnded"] = json!(ended);
        actor["rootDelta"] = json!(world.to_array());
        actor["markers"] = json!(events);
        Ok(())
    }

    /// Evaluate non-empty marker lists for a batch of actors in exact canonical
    /// input order (parallel on native when above threshold).
    pub fn evaluate_markers_batch(
        &self,
        actors: &[&str],
        poses: &BTreeMap<String, Presentation>,
        previous: &BTreeMap<String, Presentation>,
    ) -> Result<Vec<(String, Value)>> {
        self.check()?;
        let threshold = if cfg!(test) { 4 } else { 16 };
        let eval_one = |id: &str| -> Result<Option<(String, Value)>> {
            if !self.has_actor(id) {
                return Ok(None);
            }
            let Some(pose) = poses.get(id) else {
                return Ok(None);
            };
            let mut tmp = json!({});
            if let Some(a) = &pose.animation {
                tmp["animation"] = json!(a);
            }
            self.decorate(id, &mut tmp, previous.get(id), pose)?;
            let markers = tmp
                .get("markers")
                .filter(|v| v.as_array().is_some_and(|a| !a.is_empty()))
                .cloned();
            Ok(markers.map(|m| (id.to_owned(), m)))
        };
        let results = crate::parallel::par_try_map_indexed(actors, threshold, |_, &id| eval_one(id))?;
        Ok(results.into_iter().flatten().collect())
    }
}
impl Binding {
    fn clock(&self, c: &MotionClip, seconds: f32) -> f32 {
        let start = if self.speed < 0. && !self.looping {
            c.seconds
        } else {
            0.
        };
        start + seconds * self.speed
    }
}
impl MotionClip {
    fn time(&self, t: f32, looping: bool) -> f32 {
        if looping && self.seconds > 0. {
            t.rem_euclid(self.seconds)
        } else {
            t.clamp(0., self.seconds)
        }
    }
    fn root_at(&self, t: f32, looping: bool) -> Vec3 {
        if self.root.len() < 2 || self.seconds <= 0. {
            return Vec3::ZERO;
        }
        let end = self.root.len() - 1;
        let index = (self.time(t, looping) / self.seconds) * end as f32;
        let i = (index.floor() as usize).min(end - 1);
        let p = Vec3::from_array(self.root[i]).lerp(
            Vec3::from_array(self.root[i + 1]),
            (index - i as f32).clamp(0., 1.),
        );
        if looping {
            p + Vec3::from_array(self.root[end]) * (t / self.seconds).floor()
        } else {
            p
        }
    }
    fn delta(&self, from: f32, to: f32, looping: bool) -> Vec3 {
        self.root_at(to, looping) - self.root_at(from, looping)
    }
    fn crossings(&self, from: f32, to: f32, looping: bool, entered: bool) -> Vec<&str> {
        let repeated = looping && self.seconds > 0.;
        let clamp = |t: f32| if repeated { t } else { self.time(t, false) };
        let a = clamp(from) as f64;
        let b = clamp(to) as f64;
        let reverse = b < a;
        let period = self.seconds as f64;
        let mut events = Vec::new();
        for m in &self.markers {
            let t = m.time as f64;
            if entered && t == a {
                events.push((t, m.name.as_str()));
            }
            if a == b {
                continue;
            }
            if !repeated {
                if a < t && t <= b || b <= t && t < a {
                    events.push((t, m.name.as_str()));
                }
                continue;
            }
            // Half-open intervals in playback direction prevent duplicate
            // footfalls on exact tick boundaries and across loop seams.
            let cycle = if reverse {
                ((a - t) / period).ceil() - 1.
            } else {
                ((a - t) / period).floor() + 1.
            };
            for i in 0..crate::visual::graph::MAX_FIRED {
                let at = t + (cycle + if reverse { -(i as f64) } else { i as f64 }) * period;
                if (!reverse && at > b) || (reverse && at < b) {
                    break;
                }
                events.push((at, m.name.as_str()));
            }
        }
        events.sort_by(|x, y| {
            if reverse {
                y.0.total_cmp(&x.0)
            } else {
                x.0.total_cmp(&y.0)
            }
        });
        events
            .into_iter()
            .take(crate::visual::graph::MAX_FIRED)
            .map(|(_, name)| name)
            .collect()
    }
}

/// Only inputs that can alter the scripted simulation belong in replay IDs.
/// Existing poses without motion tracks keep their original clip identifier.
pub fn signature(project: &Project, visual: Option<&super::Visual>) -> Option<String> {
    let v = visual?;
    let motion = v
        .asset
        .as_ref()
        .and_then(|id| project.assets.get(id))
        .and_then(|asset| asset.settings.get("motion"));
    if v.visible && motion.is_none() {
        return v.clip.clone();
    }
    if motion
        .and_then(Value::as_object)
        .is_some_and(|m| m.values().any(|c| c.get("locomotion").is_some()))
    {
        return Some(crate::fingerprint(&(
            &v.clip,
            v.visible,
            v.speed,
            v.looping,
            v.size,
            v.scale,
            v.rotation,
            v.translation,
            motion,
        )));
    }
    Some(crate::fingerprint(&(
        &v.clip, v.visible, v.speed, v.looping, v.size, v.scale, v.rotation, motion,
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn command(v: Value) -> AnimationChange {
        serde_json::from_value(v).unwrap()
    }
    #[test]
    fn clocks_fades_and_independent_layer_time_are_replayable() {
        let mut pose = Presentation {
            clip: Some("move".into()),
            ..Default::default()
        };
        for _ in 0..3600 {
            pose.advance_animation();
        }
        assert_eq!(pose.seconds, 60.);
        pose.animate(
            Some("rest".into()),
            None,
            Some(command(json!({
                "fade":0.5,"rate":0.5,"layers":[{"clip":"wave","speed":2.0}],
                "look":[{"node":"head","target":[1,2,3]}],
                "morphs":[{"node":"face","target":"smile","weight":0.2}]
            }))),
        )
        .unwrap();
        assert_eq!(pose.seconds, 0.);
        for _ in 0..15 {
            pose.advance_animation();
        }
        let a = pose.animation.as_ref().unwrap();
        let from = a.transition.as_ref().unwrap();
        assert_eq!(from.clip.as_deref(), Some("move"));
        assert_eq!(from.seconds, 60.25);
        assert_eq!(from.weight(), 0.5);
        assert_eq!(a.layers[0].seconds, 0.5);
        assert_eq!(pose.seconds, 0.125);
        let old = pose.clone();
        pose.animate(
            None,
            None,
            Some(command(json!({
                "rate":0,"layers":[{"clip":"wave","weight":0.3}],
                "look":[{"node":"head","target":[3,2,3]}],
                "morphs":[{"node":"face","target":"smile","weight":0.8,"mix":0.5}]
            }))),
        )
        .unwrap();
        let mixed = pose.sample(&old, 0.5).animation.unwrap();
        assert_eq!(mixed.look[0].target, [2., 2., 3.]);
        assert_eq!((mixed.morphs[0].weight, mixed.morphs[0].mix), (0.5, 0.75));
        assert_eq!(mixed.layers[0].seconds, 0.5);
        assert!((mixed.layers[0].weight - 0.65).abs() < 1e-5);
        for _ in 0..15 {
            pose.advance_animation();
        }
        assert!(pose.animation.as_ref().unwrap().transition.is_none());
        assert_eq!(pose.seconds, 0.125);
        let before = pose.clone();
        for invalid in [
            json!({"layers":[{"clip":"bad","weight":-1}]}),
            json!({"look":[{"node":"neck","axis":[0,0,0]}]}),
            json!({"ik":[{"root":"arm","joint":"arm","end":"hand"}]}),
            json!({"rate":-2}),
            json!({"morphs":[{"node":"face","target":"blink","weight":33}]}),
            json!({"morphs":[{"node":"face","target":"blink","weight":1,"mix":2}]}),
            json!({"morphs":[{"node":"face","target":"blink","weight":1},{"node":"face","target":"blink","weight":0}]}),
        ] {
            assert!(pose.animate(None, None, Some(command(invalid))).is_err());
            assert_eq!(before, pose);
        }
    }
    fn motion() -> MotionClip {
        MotionClip {
            seconds: 1.,
            markers: vec![
                Marker {
                    name: "left".into(),
                    time: 0.25,
                },
                Marker {
                    name: "right".into(),
                    time: 0.75,
                },
            ],
            root: vec![[0., 0., 0.], [2., 0., 0.], [3., 0., 0.]],
            locomotion: None,
        }
    }
    #[test]
    fn marker_edges_and_wrapped_root_displacement() {
        let c = motion();
        assert_eq!(c.crossings(0., 0.25, true, false), ["left"]);
        assert!(c.crossings(0.25, 0.5, true, false).is_empty());
        assert_eq!(
            c.crossings(0.5, 1.85, true, false),
            ["right", "left", "right"]
        );
        assert_eq!(
            c.crossings(0.5, -0.75, true, false),
            ["left", "right", "left"]
        );
        assert!(c.crossings(0.85, 2.25, false, false).is_empty());
        assert!(c.delta(0.75, 1.25, true).abs_diff_eq(Vec3::X * 1.5, 1e-6));
        assert!(
            c.delta(0., -0.25, true)
                .abs_diff_eq(Vec3::NEG_X * 0.5, 1e-6)
        );
        assert_eq!(c.delta(1., 1.25, false), Vec3::ZERO);
        assert_eq!(c.crossings(0., 1000., true, false).len(), crate::visual::graph::MAX_FIRED);
    }
    #[test]
    fn motion_is_visible_in_psychoscript_and_survives_seek_and_restore() {
        let mut p = crate::fixtures::example();
        p.game.play = Some(crate::Play::default());
        p.game.terrain = Some(crate::Terrain::default());
        p.kits.clear();
        p.game.requirements.clear();
        p.scene=serde_json::from_value(json!({"schema":1,"scene":p.game.scene,"entities":[
            {"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,4,7]},"Camera":{"target":[0,0,0],"fov":45}}},
            {"id":"actor","name":"Actor","components":{"Driver":{},"Visual":{"kind":"model","asset":"rig","clip":"move","scale":[2,1,1]}}}
        ]})).unwrap();
        p.assets.insert(
            "rig".into(),
            serde_json::from_value(
                json!({"format":"model","source":"rig.model","license":"Test","digest":"test",
            "settings":{"motion":{"move":motion()}}}),
            )
            .unwrap(),
        );
        let src = r#"function step(f){
            const pose=f.actors.actor
            const count=(f.state.count||0)+pose.markers.length
            const x=(f.state.x||0)+pose.rootDelta[0]
            return {state:{count,x},actors:{actor:{translation:[x,0,0],animation:{look:[{node:"head",target:[0,1,5]}]}}}}
        } return {step}"#;
        p.scripts.insert(p.game.rules.clone(), src.into());
        let mut run = crate::Run::new(&p, &crate::cook_rules(src).unwrap(), 119, 0).unwrap();
        run.advance(62).unwrap();
        let saved = run.recording();
        run.advance(59).unwrap();
        let frame = run.state.play.as_ref().unwrap();
        assert_eq!(frame.state["count"], 4);
        assert!((frame.poses["actor"].translation[0] - 12.).abs() < 1e-5);
        let digest = run.state.digest();
        run.seek(25).unwrap();
        run.advance(96).unwrap();
        assert_eq!(run.state.digest(), digest);
        run.restore(&saved).unwrap();
        run.advance(59).unwrap();
        assert_eq!(run.state.digest(), digest);
    }

    #[test]
    fn fbik_and_constraints_validate_interpolate_and_reject_invalid_inputs() {
        let mut pose = Presentation::default();
        pose.animate(
            None,
            None,
            Some(command(json!({
                "fbik": {
                    "root": "pelvis",
                    "iterations": 12,
                    "damping": 0.7,
                    "pelvisShift": 0.3,
                    "pelvisTwist": 0.4,
                    "effectors": [{"node": "hand_l", "target": [0, 1, 1], "weight": 0.2}],
                    "limits": [{"node": "spine", "swing": 0.5}]
                },
                "constraints": [
                    {"type": "aim", "node": "head", "target": [0, 2, 4], "weight": 0.2},
                    {"type": "parentSpace", "node": "prop", "parent": "hand_r", "offsetTranslation": [0, 0, 0], "weight": 0.4},
                    {"type": "twist", "node": "twist_l", "source": "hand_l", "factor": 0.2, "weight": 1.0},
                    {"type": "copyTransform", "node": "m", "source": "hand_l", "space": "model", "weight": 0.5},
                    {"type": "clamp", "node": "head", "maxSwing": 0.6, "weight": 1.0}
                ]
            }))),
        )
        .unwrap();
        let old = pose.clone();
        pose.animate(
            None,
            None,
            Some(command(json!({
                "fbik": {
                    "root": "pelvis",
                    "effectors": [{"node": "hand_l", "target": [2, 1, 1], "weight": 1.0}]
                },
                "constraints": [
                    {"type": "aim", "node": "head", "target": [2, 2, 4], "weight": 1.0},
                    {"type": "parentSpace", "node": "prop", "parent": "hand_r", "offsetTranslation": [0, 1, 0], "weight": 1.0},
                    {"type": "twist", "node": "twist_l", "source": "hand_l", "factor": 0.8, "weight": 1.0},
                    {"type": "copyTransform", "node": "m", "source": "hand_l", "space": "model", "weight": 1.0},
                    {"type": "clamp", "node": "head", "maxSwing": 0.6, "weight": 1.0}
                ]
            }))),
        )
        .unwrap();
        let mid = pose.sample(&old, 0.5).animation.unwrap();
        let fbik = mid.fbik.as_ref().unwrap();
        assert_eq!(fbik.effectors[0].target, [1., 1., 1.]);
        assert!((fbik.effectors[0].weight - 0.6).abs() < 1e-5);
        match &mid.constraints[0] {
            Constraint::Aim { target: ConstraintTarget::Point(p), weight, .. } => {
                assert_eq!(*p, [1., 2., 4.]);
                assert!((*weight - 0.6).abs() < 1e-5);
            }
            _ => panic!("expected Aim"),
        }
        match &mid.constraints[2] {
            Constraint::Twist { factor, .. } => assert!((*factor - 0.5).abs() < 1e-5),
            _ => panic!("expected Twist"),
        }
        // Disable fbik cleanly.
        pose.animate(None, None, Some(command(json!({"fbik": {"enabled": false}})))).unwrap();
        assert!(pose.animation.as_ref().unwrap().fbik.is_none());
        // Reject malformed fbik & constraints atomically.
        let before = pose.clone();
        for bad in [
            json!({"fbik": {"root": "pelvis", "effectors": []}}),
            json!({"fbik": {"root": "pelvis", "iterations": 99, "effectors": [{"node": "hand_l", "target": [0, 0, 0]}]}}),
            json!({"fbik": {"root": "pelvis", "effectors": [{"node": "hand_l", "target": [0, 0, 0], "rotation": [0, 0, 0, 2]}]}}),
            json!({"constraints": [{"type": "aim", "node": "head", "target": [0, 0, 0], "axis": [0, 0, 0]}]}),
            json!({"constraints": [{"type": "parentSpace", "node": "a", "parent": "a"}]}),
            json!({"constraints": [{"type": "twist", "node": "a", "source": "b", "factor": 5.0}]}),
            json!({"constraints": [{"type": "clamp", "node": "a", "minTranslation": [2, 0, 0], "maxTranslation": [1, 0, 0]}]}),
        ] {
            assert!(pose.animate(None, None, Some(command(bad.clone()))).is_err(), "{bad}");
            assert_eq!(pose, before);
        }
    }

    #[test]
    fn expressions_validate_interpolate_and_reject_invalid_rules() {
        let mut pose = Presentation::default();
        pose.animate(
            None,
            None,
            Some(command(json!({
                "expressions": {
                    "controls": {"smileL": 0.2, "blinkL": 0.4},
                    "rules": [{
                        "name": "smile_blink_corr",
                        "inputs": [{"source": "smileL"}, {"source": "blinkL"}],
                        "morphs": [{"node": "head", "target": "smileL_blinkL", "weight": 1.0}]
                    }]
                }
            }))),
        )
        .unwrap();
        let old = pose.clone();
        pose.animate(
            None,
            None,
            Some(command(json!({
                "expressions": {
                    "controls": {"smileL": 0.8}
                }
            }))),
        )
        .unwrap();
        let mid = pose.sample(&old, 0.5).animation.unwrap();
        let expr = mid.expressions.as_ref().unwrap();
        assert!((expr.controls["smileL"] - 0.5).abs() < 1e-5);
        assert!((expr.controls["blinkL"] - 0.2).abs() < 1e-5);
        assert_eq!(expr.rules.len(), 1);
        pose.animate(None, None, Some(command(json!({"expressions": {"enabled": false}})))).unwrap();
        assert!(pose.animation.as_ref().unwrap().expressions.is_none());
        let before = pose.clone();
        for bad in [
            json!({"expressions": {"controls": {"bad": 99.0}}}),
            json!({"expressions": {"rules": [{"name": "empty", "inputs": []}]}}),
            json!({"expressions": {"rules": [{"name": "bad_q", "inputs": [{"source": "a"}], "joints": [{"node": "jaw", "rotation": [0, 0, 0, 3]}]}]}}),
            json!({"expressions": {"rules": [{"name": "bad_clamp", "inputs": [{"source": "a"}], "clamp": [1.0, 0.0]}]}}),
        ] {
            assert!(pose.animate(None, None, Some(command(bad.clone()))).is_err(), "{bad}");
            assert_eq!(pose, before);
        }
    }

    #[test]
    fn lifted_layers_ik_constraints_fbik_morphs_and_motion_clip_caps_validate() {
        let mut pose = Presentation::default();
        let layers: Vec<_> = (0..24)
            .map(|i| json!({"clip": format!("layer_{i}"), "weight": 0.5}))
            .collect();
        let look: Vec<_> = (0..16)
            .map(|i| json!({"node": format!("look_{i}"), "target": [0, 1, 2]}))
            .collect();
        let ik: Vec<_> = (0..16)
            .map(|i| json!({"root": format!("r_{i}"), "joint": format!("j_{i}"), "end": format!("e_{i}"), "target": [0, 0, 1]}))
            .collect();
        let constraints: Vec<_> = (0..64)
            .map(|i| json!({"type": "twist", "node": format!("tw_{i}"), "source": format!("src_{i}"), "factor": 0.5}))
            .collect();
        let effectors: Vec<_> = (0..32)
            .map(|i| json!({"node": format!("eff_{i}"), "target": [0, 1, 0]}))
            .collect();
        let limits: Vec<_> = (0..128)
            .map(|i| json!({"node": format!("lim_{i}"), "swing": 0.5}))
            .collect();
        let morphs: Vec<_> = (0..300)
            .map(|i| json!({"node": "head", "target": format!("shape_{i}"), "weight": 0.5}))
            .collect();
        pose.animate(
            None,
            None,
            Some(command(json!({
                "layers": layers,
                "look": look,
                "ik": ik,
                "constraints": constraints,
                "fbik": {
                    "root": "pelvis",
                    "effectors": effectors,
                    "limits": limits
                },
                "morphs": morphs
            }))),
        )
        .unwrap();
        let anim = pose.animation.as_ref().unwrap();
        assert_eq!(anim.layers.len(), 24);
        assert_eq!(anim.look.len(), 16);
        assert_eq!(anim.ik.len(), 16);
        assert_eq!(anim.constraints.len(), 64);
        assert_eq!(anim.fbik.as_ref().unwrap().effectors.len(), 32);
        assert_eq!(anim.fbik.as_ref().unwrap().limits.len(), 128);
        assert_eq!(anim.morphs.len(), 300);

        // Chained inertialization holds up to MAX_INERTIALIZE_CHAIN (8) prior cuts.
        let mut chain = None;
        for serial in 1..=7u32 {
            chain = Some(Inertialize::chain(chain, serial, 0.5, vec![], vec![]));
        }
        let mut depth = 0usize;
        let mut cursor = chain.as_deref();
        while let Some(node) = cursor {
            depth += 1;
            cursor = node.prior.as_deref();
        }
        assert_eq!(depth, 7);

        // Motion metadata accepts > 256 clips cleanly.
        let mut tracks = Motion::new();
        for i in 0..320 {
            tracks.insert(
                format!("clip_{i}"),
                MotionClip {
                    seconds: 1.0,
                    ..Default::default()
                },
            );
        }
        validate_motion(&tracks).unwrap();
    }
}
