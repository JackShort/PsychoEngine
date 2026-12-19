//! The animated pose a linked ragdoll starts from. A linked actor whose model
//! carries a pose binding (`plugin.animation.bind`) is evaluated as the
//! simulation's plugin host evaluates it, less plugin joint writes, so its
//! bodies start on the bones it shows and move as they moved. Without a
//! binding the bodies start from the skeleton's rest pose.
use crate::visual::evaluator::{Key, Playback, Pose, Rig};
use crate::visual::placement;
use crate::{Presentation, Project, Result};
use glam::Mat4;
use std::collections::BTreeMap;
use std::sync::Arc;

/// One linked actor's model, checked when the stage is built.
pub(crate) struct Model {
    rig: Rig,
    keys: Vec<Key>,
    anchor: placement::Anchor,
    direct: bool,
    fit: Mat4,
    clip: Option<usize>,
    looping: bool,
    speed: f32,
    /// The rig node of each link part, in link order.
    nodes: Vec<usize>,
}

impl std::fmt::Debug for Model {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Model").field("rigNodes", &self.rig.nodes.len()).field("nodes", &self.nodes).finish()
    }
}

pub(crate) type Models = BTreeMap<String, Arc<Model>>;

/// Models for the linked actors that have a pose binding.
pub(crate) fn prepare(p: &Project) -> Result<Models> {
    let mut models = Models::new();
    let Some(play) = p.game.play.as_ref() else { return Ok(models) };
    let mut total = 0;
    for link in &play.physics.ragdolls {
        let fail = |e: String| format!("ragdolls.{}: {e}", link.actor);
        let Some(entity) = p.by_id(&link.actor) else { continue };
        let Some(visual) = entity.components.visual.as_ref() else { continue };
        let Some(id) = visual.asset.as_deref() else { continue };
        let Some(source) = p.assets.get(id) else { continue };
        if source.settings.get(crate::plugins::simulation::bones::asset::FIELD).is_none() {
            continue;
        }
        let (rig, keys, correction) =
            crate::plugins::simulation::bones::binding(source, &mut total).map_err(|e| fail(format!("model {id}: {e}")))?;
        let anchor = placement::Anchor::new(p, entity).map_err(fail)?;
        let direct = anchor.controller.as_deref() == Some(entity.id.as_str());
        let fit = placement::fit(placement::local(Mat4::IDENTITY, visual), visual.size, correction.as_ref());
        if !fit.is_finite() {
            return Err(fail(format!("model {id} has a nonfinite placement")));
        }
        let clip = match visual.clip.as_deref() {
            Some(name) => Some(
                rig.clips.iter().position(|c| c.name == name).ok_or_else(|| fail(format!("model {id} has no clip {name}")))?,
            ),
            None => None,
        };
        let nodes = link
            .parts
            .iter()
            .map(|part| rig.node_index(&part.node).ok_or_else(|| fail(format!("model {id} has no node {}", part.node))))
            .collect::<Result<Vec<_>>>()?;
        let model = Model { rig, keys, anchor, direct, fit, clip, looping: visual.looping, speed: visual.speed, nodes };
        models.insert(link.actor.clone(), Arc::new(model));
    }
    Ok(models)
}

impl Model {
    /// World-space pose of each linked node, in link order, as the model is
    /// shown with these presentations at this tick.
    pub(crate) fn bones(&self, poses: &BTreeMap<String, Presentation>, tick: u32) -> Result<Vec<super::ragdoll::BonePose>> {
        let source = self.anchor.controller.as_ref().and_then(|id| poses.get(id));
        let fallback = Presentation {
            visible: self.anchor.visible,
            seconds: tick as f32 / crate::HZ as f32,
            ..Default::default()
        };
        let state = source.unwrap_or(&fallback);
        let parent = match source {
            Some(_) => placement::driven(state, self.anchor.relative),
            None => self.anchor.fallback,
        };
        let model = parent * self.fit;
        let (clip, animation, looping, _) =
            placement::select(&self.rig, state, self.direct, source.is_some(), true, self.clip, self.looping);
        let mut pose = Pose::default();
        let playback = Playback { clip, animation, looping, seconds: state.seconds, speed: self.speed, model };
        self.rig.controlled(&self.keys, playback, &mut pose);
        self.nodes
            .iter()
            .map(|&n| {
                let world = model * *pose.world.get(n).ok_or("the animated pose lacks a linked node")?;
                let (_, rotation, translation) = world.to_scale_rotation_translation();
                if !world.is_finite() || !rotation.is_finite() {
                    return Err("the animated pose of a linked node is not finite".into());
                }
                Ok((translation.to_array(), rotation.normalize().to_array()))
            })
            .collect()
    }
}
