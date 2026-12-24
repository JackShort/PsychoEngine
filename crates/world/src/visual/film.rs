//! Per-exposure animation edits. They operate exclusively on a private
//! presentation sample. Runtime poses, guest state and saves stay pristine.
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
    fn apply(&self, p: &mut Presentation) -> Result<()> {
        self.validate()?;
        if !self.inherit {
            p.animation = None;
        }
        if self.layers.is_empty()
            && self.look.is_empty()
            && self.ik.is_empty()
            && self.morphs.is_empty()
        {
            return Ok(());
        }
        let v = p.animation.get_or_insert_with(Animation::default);
        v.layers.extend_from_slice(&self.layers);
        v.look.extend_from_slice(&self.look);
        v.ik.extend_from_slice(&self.ik);
        v.morphs.extend_from_slice(&self.morphs);
        Ok(())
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
