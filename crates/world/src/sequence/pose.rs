//! The keyed pose of an actor in a shot, the same in a film and in a running game. Its names are
//! looked up in the model, so what comes out holds numbers of bones and nothing else to find.
use crate::{
    Result,
    visual::{self, evaluator::Rig, film},
};
use glam::DVec4;
use serde::{Deserialize, Serialize};

/// A value with keys. A film and a game each have a type of their own for it.
pub trait Keyed {
    fn at(&self, frame: f64) -> DVec4;
    /// Whether all keys are in `range` and have `dim` numbers. Four of them are a rotation.
    fn check(&self, range: [u32; 2], dim: u8) -> Result<()>;
    /// The frames that have a key.
    fn frames(&self) -> Vec<u32>;
}

fn enabled() -> bool {
    true
}
/// The model of the entity itself.
pub const PRIMARY: &str = "Visual";
fn primary() -> String {
    PRIMARY.into()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[serde(bound(deserialize = "T: Deserialize<'de>"))]
pub struct PoseTrack<T> {
    #[serde(default = "primary")]
    pub part: String,
    #[serde(default = "enabled")]
    inherit: bool,
    #[serde(default = "Vec::new")]
    layers: Vec<Layer<T>>,
    #[serde(default = "Vec::new")]
    joints: Vec<Joint<T>>,
    #[serde(default = "Vec::new")]
    look: Vec<Look<T>>,
    #[serde(default = "Vec::new")]
    ik: Vec<Ik<T>>,
    #[serde(default = "Vec::new")]
    morphs: Vec<Morph<T>>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[serde(bound(deserialize = "T: Deserialize<'de>"))]
struct Layer<T> {
    clip: String,
    #[serde(default)]
    mask: Option<String>,
    #[serde(default)]
    seconds: Option<T>,
    #[serde(default)]
    weight: Option<T>,
    #[serde(default = "enabled")]
    looping: bool,
    #[serde(default)]
    additive: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[serde(bound(deserialize = "T: Deserialize<'de>"))]
struct Joint<T> {
    node: String,
    #[serde(default)]
    translation: Option<T>,
    #[serde(default)]
    rotation: Option<T>,
    #[serde(default)]
    scale: Option<T>,
    #[serde(default)]
    weight: Option<T>,
    #[serde(default)]
    additive: bool,
    #[serde(default = "enabled")]
    after_ik: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[serde(bound(deserialize = "T: Deserialize<'de>"))]
struct Look<T> {
    node: String,
    target: T,
    #[serde(default)]
    axis: Option<[f32; 3]>,
    #[serde(default)]
    limit: Option<f32>,
    #[serde(default)]
    weight: Option<T>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[serde(bound(deserialize = "T: Deserialize<'de>"))]
struct Ik<T> {
    root: String,
    joint: String,
    end: String,
    target: T,
    #[serde(default)]
    pole: Option<T>,
    #[serde(default)]
    weight: Option<T>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[serde(bound(deserialize = "T: Deserialize<'de>"))]
struct Morph<T> {
    node: String,
    target: String,
    weight: T,
    #[serde(default)]
    mix: Option<T>,
}

/// The number of a bone by its name, `#4` or `role:hand.L`. `role` gives the number for a role.
pub fn bone(rig: &Rig, label: &str, role: impl Fn(&str) -> Option<usize>) -> Result<usize> {
    if let Some(name) = label.strip_prefix("role:") {
        return role(name).filter(|&i| i < rig.nodes.len()).ok_or_else(|| format!("unknown prepared role {name}"));
    }
    rig.node_index(label).ok_or_else(|| format!("unknown or ambiguous rig node {label}"))
}

impl<T: Keyed> PoseTrack<T> {
    /// Whether it changes more than single joints.
    pub fn has_animation(&self) -> bool {
        !self.inherit
            || !self.layers.is_empty()
            || !self.look.is_empty()
            || !self.ik.is_empty()
            || !self.morphs.is_empty()
    }
    /// Everything with keys, and how many numbers each key has.
    fn tracks(&self) -> impl Iterator<Item = (&T, u8)> {
        let layers = self.layers.iter().flat_map(|v| [v.seconds.as_ref().zip(Some(1)), v.weight.as_ref().zip(Some(1))]);
        let joints = self.joints.iter().flat_map(|v| {
            [
                v.translation.as_ref().zip(Some(3)),
                v.rotation.as_ref().zip(Some(4)),
                v.scale.as_ref().zip(Some(3)),
                v.weight.as_ref().zip(Some(1)),
            ]
        });
        let look = self.look.iter().flat_map(|v| [Some((&v.target, 3)), v.weight.as_ref().zip(Some(1))]);
        let ik = self.ik.iter().flat_map(|v| [Some((&v.target, 3)), v.pole.as_ref().zip(Some(3)), v.weight.as_ref().zip(Some(1))]);
        let morphs = self.morphs.iter().flat_map(|v| [Some((&v.weight, 1)), v.mix.as_ref().zip(Some(1))]);
        layers.chain(joints).chain(look).chain(ik).chain(morphs).flatten()
    }
    /// Every name of a bone.
    pub fn bones(&self) -> impl Iterator<Item = &str> {
        let layers = self.layers.iter().filter_map(|v| v.mask.as_ref());
        let joints = self.joints.iter().map(|v| &v.node);
        let look = self.look.iter().map(|v| &v.node);
        let ik = self.ik.iter().flat_map(|v| [&v.root, &v.joint, &v.end]);
        let morphs = self.morphs.iter().map(|v| &v.node);
        layers.chain(joints).chain(look).chain(ik).chain(morphs).map(String::as_str)
    }
    /// The frames that have a key.
    pub fn frames(&self) -> impl Iterator<Item = u32> {
        self.tracks().flat_map(|(t, _)| t.frames())
    }
    pub fn validate(&self, range: [u32; 2]) -> Result<()> {
        if !self.has_animation() && self.joints.is_empty() {
            return Err("empty pose track".into());
        }
        if self.part.len() > 320
            || self.layers.len() > 8
            || self.look.len() > 8
            || self.ik.len() > 8
            || self.joints.len() > 128
            || self.morphs.len() > 64
        {
            return Err("oversized pose track".into());
        }
        let clips = self.layers.iter().map(|v| v.clip.as_str());
        let shapes = self.morphs.iter().map(|v| v.target.as_str());
        if self.bones().chain(clips).chain(shapes).any(|s| s.is_empty() || s.len() > 256) {
            return Err("empty or oversized rig label".into());
        }
        if let Some(v) = self.joints.iter().find(|v| v.translation.is_none() && v.rotation.is_none() && v.scale.is_none()) {
            return Err(format!("joint {} has no transform", v.node));
        }
        self.tracks().try_for_each(|(t, dim)| t.check(range, dim))
    }
    /// Whether the model has everything that the pose names. `bone` finds a bone by its name.
    pub fn resolve(&self, rig: &Rig, bone: impl Fn(&str) -> Result<usize>) -> Result<()> {
        let editable = |label: &str| -> Result<usize> {
            let i = bone(label)?;
            if rig.nodes[i].matrix.is_some() {
                return Err(format!("node {label} uses a fixed matrix and cannot receive TRS controls"));
            }
            Ok(i)
        };
        for v in &self.layers {
            if rig.clip_index(&v.clip).is_none() {
                return Err(format!("unknown animation layer clip {}", v.clip));
            }
            if let Some(mask) = &v.mask {
                bone(mask)?;
            }
        }
        for v in &self.joints {
            editable(&v.node)?;
        }
        for v in &self.look {
            editable(&v.node)?;
        }
        for v in &self.ik {
            let root = editable(&v.root)?;
            let joint = editable(&v.joint)?;
            let tip = bone(&v.end)?;
            if rig.nodes[joint].parent != Some(root) || rig.nodes[tip].parent != Some(joint) {
                return Err("IK needs a consecutive root, joint and end chain".into());
            }
        }
        for v in &self.morphs {
            if rig.morph_index(bone(&v.node)?, &v.target).is_none() {
                return Err(format!("unknown or ambiguous morph {} on {}", v.target, v.node));
            }
        }
        Ok(())
    }
    /// The pose at a frame, `elapsed` seconds after the shot began.
    pub fn sample(&self, asset: &str, bone: impl Fn(&str) -> Result<usize>, frame: f64, elapsed: f64) -> Result<film::Pose> {
        let node = |name: &str| -> Result<String> { Ok(format!("#{}", bone(name)?)) };
        let vector = |t: &T| t.at(frame).truncate().as_vec3().to_array();
        let weight = |t: &Option<T>| t.as_ref().map_or(1., |t| t.at(frame).x as f32);
        let mut pose = film::Pose {
            asset: asset.into(),
            part: self.part.clone(),
            inherit: self.inherit,
            layers: Vec::new(),
            look: Vec::new(),
            ik: Vec::new(),
            morphs: Vec::new(),
            joints: Vec::new(),
        };
        for v in &self.layers {
            pose.layers.push(visual::Layer {
                clip: v.clip.clone(),
                seconds: v.seconds.as_ref().map_or(elapsed, |t| t.at(frame).x) as f32,
                speed: 1.,
                looping: v.looping,
                additive: v.additive,
                mask: v.mask.as_deref().map(node).transpose()?,
                weight: weight(&v.weight),
            });
        }
        for v in &self.joints {
            pose.joints.push(film::Joint {
                node: bone(&v.node)? as u32,
                after_ik: v.after_ik,
                additive: v.additive,
                weight: weight(&v.weight),
                translation: v.translation.as_ref().map(vector),
                scale: v.scale.as_ref().map(vector),
                rotation: v.rotation.as_ref().map(|t| t.at(frame).normalize().as_vec4().to_array()),
            });
        }
        for v in &self.look {
            let base = visual::Look::default();
            pose.look.push(visual::Look {
                node: node(&v.node)?,
                target: vector(&v.target),
                weight: weight(&v.weight),
                axis: v.axis.unwrap_or(base.axis),
                limit: v.limit.unwrap_or(base.limit),
            });
        }
        for v in &self.ik {
            pose.ik.push(visual::Ik {
                root: node(&v.root)?,
                joint: node(&v.joint)?,
                end: node(&v.end)?,
                target: vector(&v.target),
                pole: v.pole.as_ref().map(vector),
                weight: weight(&v.weight),
            });
        }
        for v in &self.morphs {
            pose.morphs.push(visual::MorphControl {
                node: node(&v.node)?,
                target: v.target.clone(),
                weight: v.weight.at(frame).x as f32,
                mix: weight(&v.mix),
            });
        }
        Ok(pose)
    }
}

impl Keyed for super::Track {
    fn at(&self, frame: f64) -> DVec4 {
        self.value(frame)
    }
    fn check(&self, range: [u32; 2], dim: u8) -> Result<()> {
        self.validate(range, dim, dim == 4)
    }
    fn frames(&self) -> Vec<u32> {
        match self {
            Self::Constant(_) => vec![],
            Self::Animated(curve) => curve.keys.iter().map(|k| k.frame).collect(),
        }
    }
}
