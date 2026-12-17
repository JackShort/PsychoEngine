//! Typed keyframes for film-only pose projection. Resolve labels against
//! cooked data, then transmit only bounded values and stable node addresses.
use super::*;
type Rig = evaluator::Rig;

fn enabled() -> bool {
    true
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PoseTrack {
    #[serde(default = "primary")]
    pub(super) part: String,
    #[serde(default = "enabled")]
    inherit: bool,
    #[serde(default)]
    layers: Vec<Layer>,
    #[serde(default)]
    joints: Vec<Joint>,
    #[serde(default)]
    look: Vec<Look>,
    #[serde(default)]
    ik: Vec<Ik>,
    #[serde(default)]
    morphs: Vec<Morph>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Layer {
    clip: String,
    #[serde(default)]
    mask: Option<String>,
    #[serde(default)]
    seconds: Option<Track>,
    #[serde(default)]
    weight: Option<Track>,
    #[serde(default = "enabled")]
    looping: bool,
    #[serde(default)]
    additive: bool,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Joint {
    node: String,
    #[serde(default)]
    translation: Option<Track>,
    #[serde(default)]
    rotation: Option<Track>,
    #[serde(default)]
    scale: Option<Track>,
    #[serde(default)]
    weight: Option<Track>,
    #[serde(default)]
    additive: bool,
    #[serde(default = "enabled")]
    after_ik: bool,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Look {
    node: String,
    target: Track,
    #[serde(default)]
    axis: Option<[f32; 3]>,
    #[serde(default)]
    limit: Option<f32>,
    #[serde(default)]
    weight: Option<Track>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Ik {
    root: String,
    joint: String,
    end: String,
    target: Track,
    #[serde(default)]
    pole: Option<Track>,
    #[serde(default)]
    weight: Option<Track>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Morph {
    node: String,
    target: String,
    weight: Track,
    #[serde(default)]
    mix: Option<Track>,
}

fn index(part: &Part, rig: &Rig, label: &str) -> Result<usize> {
    if let Some(role) = label.strip_prefix("role:") {
        return part
            .roles
            .get(role)
            .copied()
            .filter(|&i| i < rig.nodes.len())
            .with_context(|| format!("unknown prepared role {role}"));
    }
    rig.node_index(label)
        .with_context(|| format!("unknown or ambiguous rig node {label}"))
}

impl PoseTrack {
    pub(super) fn has_animation(&self) -> bool {
        !self.inherit
            || !self.layers.is_empty()
            || !self.look.is_empty()
            || !self.ik.is_empty()
            || !self.morphs.is_empty()
    }
    pub fn validate(&self, range: [u32; 2]) -> Result<()> {
        let opt = |t: &Option<Track>, dim| -> Result<()> {
            if let Some(t) = t {
                t.validate(range, dim)?;
            }
            Ok(())
        };
        let name = |s: &str| -> Result<()> {
            ensure!(
                !s.is_empty() && s.len() <= 256,
                "empty or oversized rig label"
            );
            Ok(())
        };
        ensure!(
            self.has_animation() || !self.joints.is_empty(),
            "empty pose track"
        );
        ensure!(
            self.part.len() <= 320
                && self.layers.len() <= 8
                && self.look.len() <= 8
                && self.ik.len() <= 8
                && self.joints.len() <= 128
                && self.morphs.len() <= 64,
            "oversized pose track"
        );
        for v in &self.layers {
            name(&v.clip)?;
            if let Some(mask) = &v.mask {
                name(mask)?;
            }
            opt(&v.seconds, 1)?;
            opt(&v.weight, 1)?;
        }
        for v in &self.joints {
            name(&v.node)?;
            ensure!(
                v.translation.is_some() || v.rotation.is_some() || v.scale.is_some(),
                "joint {} has no transform",
                v.node
            );
            opt(&v.translation, 3)?;
            opt(&v.rotation, 4)?;
            opt(&v.scale, 3)?;
            opt(&v.weight, 1)?;
        }

        for v in &self.look {
            name(&v.node)?;
            v.target.validate(range, 3)?;
            opt(&v.weight, 1)?;
        }
        for v in &self.ik {
            for label in [&v.root, &v.joint, &v.end] {
                name(label)?;
            }
            v.target.validate(range, 3)?;
            opt(&v.pole, 3)?;
            opt(&v.weight, 1)?;
        }
        for v in &self.morphs {
            name(&v.node)?;
            name(&v.target)?;
            v.weight.validate(range, 1)?;
            opt(&v.mix, 1)?;
        }
        Ok(())
    }
    pub(super) fn resolve(&self, part: &Part, rig: &Rig) -> Result<()> {
        let editable = |label: &str| -> Result<usize> {
            let i = index(part, rig, label)?;
            ensure!(
                rig.nodes[i].matrix.is_none(),
                "node {label} uses a fixed matrix and cannot receive TRS controls"
            );
            Ok(i)
        };
        for v in &self.layers {
            ensure!(
                rig.clip_index(&v.clip).is_some(),
                "unknown animation layer clip {}",
                v.clip
            );
            if let Some(mask) = &v.mask {
                index(part, rig, mask)?;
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
            let tip = index(part, rig, &v.end)?;
            ensure!(
                rig.nodes[joint].parent == Some(root) && rig.nodes[tip].parent == Some(joint),
                "IK needs a consecutive root, joint and end chain"
            );
        }
        for v in &self.morphs {
            let node = index(part, rig, &v.node)?;
            ensure!(
                rig.morph_index(node, &v.target).is_some(),
                "unknown or ambiguous morph {} on {}",
                v.target,
                v.node
            );
        }
        Ok(())
    }
    pub(super) fn sample(
        &self,
        part: &Part,
        model: &art::visual::Model,
        frame: f64,
        elapsed: f64,
    ) -> Result<film::Pose> {
        let node =
            |name: &str| -> Result<String> { Ok(format!("#{}", index(part, &model.rig, name)?)) };
        let vector = |t: &Track| t.value(frame).truncate().as_vec3().to_array();
        let weight = |t: &Option<Track>| t.as_ref().map_or(1., |t| t.value(frame).x as f32);
        let mut controls = film::Pose {
            asset: model.source.clone(),
            part: self.part.clone(),
            inherit: self.inherit,
            layers: Vec::new(),
            look: Vec::new(),
            ik: Vec::new(),
            morphs: Vec::new(),
            joints: Vec::new(),
        };
        for v in &self.layers {
            controls.layers.push(visual::Layer {
                clip: v.clip.clone(),
                seconds: v.seconds.as_ref().map_or(elapsed, |t| t.value(frame).x) as f32,
                speed: 1.,
                looping: v.looping,
                additive: v.additive,
                mask: v.mask.as_deref().map(node).transpose()?,
                weight: weight(&v.weight),
            });
        }
        for v in &self.joints {
            controls.joints.push(film::Joint {
                node: index(part, &model.rig, &v.node)? as u32,
                after_ik: v.after_ik,
                additive: v.additive,
                weight: weight(&v.weight),
                translation: v.translation.as_ref().map(vector),
                scale: v.scale.as_ref().map(vector),
                rotation: v
                    .rotation
                    .as_ref()
                    .map(|t| t.value(frame).normalize().as_vec4().to_array()),
            });
        }
        for v in &self.look {
            let base = visual::Look::default();
            controls.look.push(visual::Look {
                node: node(&v.node)?,
                target: vector(&v.target),
                weight: weight(&v.weight),
                axis: v.axis.unwrap_or(base.axis),
                limit: v.limit.unwrap_or(base.limit),
            });
        }
        for v in &self.ik {
            controls.ik.push(visual::Ik {
                root: node(&v.root)?,
                joint: node(&v.joint)?,
                end: node(&v.end)?,
                target: vector(&v.target),
                pole: v.pole.as_ref().map(vector),
                weight: weight(&v.weight),
            });
        }
        for v in &self.morphs {
            controls.morphs.push(visual::MorphControl {
                node: node(&v.node)?,
                target: v.target.clone(),
                weight: v.weight.value(frame).x as f32,
                mix: weight(&v.mix),
            });
        }
        Ok(controls)
    }
}
