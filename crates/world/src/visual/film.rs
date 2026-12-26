//! The pose that a shot lays over the animation of an actor. A film lays it over
//! a private sample, so runtime poses, guest state and saves stay pristine. A
//! sequence of a running game keeps it in `Presentation::staged`, beside the
//! animation of the script, and it is laid on where bones are worked out.
use super::{evaluator::Local, Animation, Ik, Layer, Look, MorphControl};
use crate::{Presentation, Result};
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Joint {
    pub node: u32,
    pub weight: f32,
    pub after_ik: bool,
    pub additive: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translation: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation: Option<[f32; 4]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<[f32; 3]>,
}
impl Joint {
    pub(super) fn apply(&self, local: &mut Local) {
        let w = self.weight;
        if let Some(v) = self.translation {
            let a = Vec3::from_array(local.translation);
            let b = Vec3::from_array(v);
            local.translation = if self.additive {
                a + b * w
            } else {
                a.lerp(b, w)
            }
            .to_array();
        }
        if let Some(v) = self.rotation {
            let a = Quat::from_array(local.rotation).normalize();
            let b = Quat::from_array(v).normalize();
            local.rotation = if self.additive {
                a * Quat::IDENTITY.slerp(b, w)
            } else {
                a.slerp(b, w)
            }
            .normalize()
            .to_array();
        }
        if let Some(v) = self.scale {
            let a = Vec3::from_array(local.scale);
            let b = Vec3::from_array(v);
            local.scale = a.lerp(if self.additive { a * b } else { b }, w).to_array();
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Pose {
    pub part: String,
    pub asset: String,
    pub inherit: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<Layer>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub look: Vec<Look>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ik: Vec<Ik>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub morphs: Vec<MorphControl>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub joints: Vec<Joint>,
}
impl Pose {
    pub fn validate(&self) -> Result<()> {
        let weight = |w: f32| (0.0..=1.).contains(&w);
        let point = |v: [f32; 3]| v.into_iter().all(|x| x.abs() <= 1e5);
        let valid = |label: &str| !label.is_empty() && label.len() <= 256;
        if !valid(&self.part)
            || !crate::valid_id(&self.asset)
            || self.joints.len() > 1024
            || self.layers.len() > super::MAX_LAYERS
            || self.look.len() > super::MAX_LOOK_TARGETS
            || self.ik.len() > super::MAX_IK_CHAINS
            || self.morphs.len() > super::MAX_MORPH_CONTROLS
        {
            return Err("invalid or oversized actor pose".into());
        }
        for v in &self.joints {
            if v.node as usize >= super::evaluator::MAX_NODES
                || !weight(v.weight)
                || v.translation.is_some_and(|x| !point(x))
                || v.scale
                    .is_some_and(|s| !s.into_iter().all(|x| (0.0001..=1000.).contains(&x)))
                || v.rotation.is_some_and(|r| {
                    !(0.999..=1.001).contains(&Quat::from_array(r).length_squared())
                })
            {
                return Err("invalid joint layer".into());
            }
        }

        if self.layers.iter().any(|l| {
            !valid(&l.clip)
                || !weight(l.weight)
                || l.seconds.abs() > 1e6
                || l.speed.abs() > 32.
                || l.mask.as_deref().is_some_and(|s| !valid(s))
        }) || self.look.iter().any(|l| {
            !valid(&l.node)
                || !weight(l.weight)
                || !point(l.target)
                || !(0.99..=1.01).contains(&Vec3::from_array(l.axis).length_squared())
                || !(0.0..=std::f32::consts::PI).contains(&l.limit)
        }) || self.ik.iter().any(|v| {
            !valid(&v.root)
                || !valid(&v.joint)
                || !valid(&v.end)
                || !weight(v.weight)
                || !point(v.target)
                || v.pole.is_some_and(|x| !point(x))
        }) || self.morphs.iter().any(|m| {
            !valid(&m.node)
                || !valid(&m.target)
                || m.weight.abs() > super::MORPH_LIMIT
                || !weight(m.mix)
        }) {
            return Err("invalid clip, aim, IK or morph contribution".into());
        }
        Ok(())
    }
    /// The nearest pose that is valid. Between two keys a curve can swing past both.
    pub(crate) fn bounded(mut self) -> Self {
        let weight = |w: &mut f32| *w = w.clamp(0., 1.);
        let point = |v: &mut [f32; 3]| *v = v.map(|x| x.clamp(-1e5, 1e5));
        for l in &mut self.layers {
            weight(&mut l.weight);
            l.seconds = l.seconds.clamp(-1e6, 1e6);
        }
        for j in &mut self.joints {
            weight(&mut j.weight);
            j.translation.iter_mut().for_each(point);
            j.scale.iter_mut().for_each(|v| *v = v.map(|x| x.clamp(0.0001, 1000.)));
        }
        self.look.iter_mut().for_each(|l| weight(&mut l.weight));
        self.ik.iter_mut().for_each(|v| weight(&mut v.weight));
        for m in &mut self.morphs {
            m.weight = m.weight.clamp(-super::MORPH_LIMIT, super::MORPH_LIMIT);
            weight(&mut m.mix);
        }
        self.places().for_each(point);
        self
    }
    /// All places in the world, for one that moves its origin.
    pub(crate) fn places(&mut self) -> impl Iterator<Item = &mut [f32; 3]> {
        let look = self.look.iter_mut().map(|l| &mut l.target);
        look.chain(self.ik.iter_mut().flat_map(|v| [Some(&mut v.target), v.pole.as_mut()]).flatten())
    }
    /// The pose between that of the tick before and this one.
    fn between(&self, old: &Self, t: f32) -> Self {
        let mut pose = self.clone();
        super::mix_layers(&old.layers, &mut pose.layers, t);
        super::mix_morphs(&old.morphs, &mut pose.morphs, t);
        super::mix_look(&old.look, &mut pose.look, t);
        super::mix_ik(&old.ik, &mut pose.ik, t);
        let mix = |a: Option<[f32; 3]>, b: &mut Option<[f32; 3]>| {
            if let (Some(a), Some(b)) = (a, b) {
                *b = Vec3::from_array(a).lerp(Vec3::from_array(*b), t).to_array();
            }
        };
        for (a, b) in old.joints.iter().zip(&mut pose.joints) {
            if (a.node, a.after_ik, a.additive) != (b.node, b.after_ik, b.additive) {
                continue;
            }
            b.weight = a.weight + (b.weight - a.weight) * t;
            mix(a.translation, &mut b.translation);
            mix(a.scale, &mut b.scale);
            if let (Some(a), Some(b)) = (a.rotation, &mut b.rotation) {
                *b = Quat::from_array(a).slerp(Quat::from_array(*b), t).normalize().to_array();
            }
        }
        pose
    }
    fn apply(&self, p: &mut Presentation) -> Result<()> {
        self.validate()?;
        self.lay(p);
        Ok(())
    }
    fn lay(&self, p: &mut Presentation) {
        if !self.inherit {
            p.animation = None;
            p.staged = None;
        }
        if self.layers.is_empty()
            && self.look.is_empty()
            && self.ik.is_empty()
            && self.morphs.is_empty()
        {
            return;
        }
        let v = p.animation.get_or_insert_with(Animation::default);
        v.layers.extend_from_slice(&self.layers);
        v.look.extend_from_slice(&self.look);
        v.ik.extend_from_slice(&self.ik);
        v.morphs.extend_from_slice(&self.morphs);
    }
}
impl Presentation {
    /// A copy as it is to be seen, with the pose of a running sequence laid over the animation.
    pub fn shown(&self) -> Self {
        let mut p = self.clone();
        p.stage(None, 1.);
        p
    }
    /// Lay the pose of a running sequence over the animation, between that of the tick before and
    /// this one. Its joints stay in `staged`, for [`super::joints::Blend::staged`].
    pub(crate) fn stage(&mut self, old: Option<&Pose>, t: f32) {
        let Some(mut pose) = self.staged.take() else { return };
        if let Some(old) = old.filter(|_| t < 1.) {
            *pose = pose.between(old, t);
        }
        pose.lay(self);
        if !pose.joints.is_empty() {
            let Pose { part, asset, joints, .. } = *pose;
            let (layers, look, ik, morphs) = Default::default();
            self.staged = Some(Box::new(Pose { part, asset, joints, inherit: true, layers, look, ik, morphs }));
        }
    }
}

/// The film evaluator and the player share the same ordering and typed
/// presentation overlay. Replacing a base clip detaches its old controller.
pub fn project(presentation: &Presentation, layer: &Value) -> Result<(Presentation, Option<Pose>)> {
    let mut output = serde_json::to_value(presentation).map_err(|e| e.to_string())?;
    for (k, v) in layer.as_object().ok_or("invalid presentation layer")? {
        if k == "pose" {
            continue;
        }
        if !matches!(
            k.as_str(),
            "translation"
                | "scale"
                | "rotation"
                | "tint"
                | "seconds"
                | "emission"
                | "opacity"
                | "clip"
        ) {
            return Err(format!("unsupported presentation track {k}"));
        }
        if k == "clip" || k == "seconds" {
            output.as_object_mut().unwrap().remove("animation");
        }
        output[k] = v.clone();
    }
    let mut result = serde_json::from_value(output).map_err(|e| e.to_string())?;
    let pose = layer
        .get("pose")
        .cloned()
        .map(serde_json::from_value::<Pose>)
        .transpose()
        .map_err(|e| e.to_string())?;
    if let Some(v) = &pose {
        v.apply(&mut result)?
    }
    Ok((result, pose))
}
