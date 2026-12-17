//! Sparse, fixed-tick local contributions. Playback and the headless evaluator
//! consume the same immutable layers. Interpolation never changes a saved tick.
use super::evaluator::Local;
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap as Map;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct History {
    pub(crate) previous: Frame,
    pub(crate) current: Frame,
    /// Ephemeral exposure controls, never included in runtime states or saves.
    #[serde(skip)]
    directed: Option<Box<Directed>>,
}
type Directed = Map<(u32, u32, u32), Vec<super::film::Joint>>;
pub(crate) type Frame = Map<u32, Map<u32, Layers>>;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Layers {
    pub asset: u32,
    pub mesh: [u32; 8],
    pub tick: u32,
    pub before: Map<u32, Influence>,
    pub after: Map<u32, Influence>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub(crate) struct Influence {
    pub owner: u32,
    pub target: Local,
    pub weights: [f32; 3],
}

#[derive(Clone, Copy, Default)]
pub struct Blend<'a> {
    pub(crate) base: bool,
    previous: Option<&'a Layers>,
    current: Option<&'a Layers>,
    alpha: f32,
    directed: &'a [super::film::Joint],
}

pub(crate) fn layers(frame: &Frame, entity: u32, part: u32, asset: u32) -> Option<&Layers> {
    frame.get(&entity)?.get(&part).filter(|e| e.asset == asset)
}

impl History {
    pub fn is_empty(&self) -> bool {
        self.current.is_empty() && self.previous.is_empty() && self.directed.is_none()
    }
    /// Retain only the queried actor's influences for a bounded camera track.
    pub fn actor(&self, id: u32) -> Self {
        let select = |f: &Frame| f.get(&id).map(|v| (id, v.clone())).into_iter().collect();
        Self {
            previous: select(&self.previous),
            current: select(&self.current),
            directed: None,
        }
    }
    pub fn direct(&mut self, id: &str, pose: &super::film::Pose) {
        use crate::plugins::simulation::key;
        if !pose.joints.is_empty() {
            self.directed.get_or_insert_with(Default::default).insert(
                (key(id), key(&pose.part), key(&pose.asset)),
                pose.joints.clone(),
            );
        }
    }
    pub(crate) fn advance(&mut self, locks: &crate::Locks) {
        self.directed = None;
        self.previous = std::mem::take(&mut self.current);
        // Freezing animation or a particular actor holds the last committed
        // layer and source tick. A normal frame releases unclaimed joints.
        if locks.has("animation") {
            self.current.clone_from(&self.previous);
        } else if !self.previous.is_empty() {
            for id in &locks.actors {
                let key = crate::plugins::simulation::key(id);
                if let Some(value) = self.previous.get(&key) {
                    self.current.insert(key, value.clone());
                }
            }
        }
    }

    /// Sample render-time controls. IDs use the same FNV-1a convention as the
    /// simulation SDK. The cooked model and active project were pinned at load.
    pub fn blend(&self, entity: u32, part: u32, asset: u32, alpha: f32) -> Blend<'_> {
        let alpha = alpha.clamp(0., 1.);
        Blend {
            base: false,
            alpha,
            directed: self
                .directed
                .as_ref()
                .and_then(|m| m.get(&(entity, part, asset)))
                .map(Vec::as_slice)
                .unwrap_or_default(),
            previous: if alpha < 1. {
                layers(&self.previous, entity, part, asset)
            } else {
                None
            },
            current: if alpha > 0. {
                layers(&self.current, entity, part, asset)
            } else {
                None
            },
        }
    }
}

impl<'a> Blend<'a> {
    pub(crate) fn exact(layers: Option<&'a Layers>, base: bool) -> Self {
        Self {
            base,
            previous: None,
            current: layers,
            alpha: 1.,
            directed: &[],
        }
    }
    pub(crate) fn active(&self) -> bool {
        self.previous.is_some() || self.current.is_some() || !self.directed.is_empty()
    }
    pub(crate) fn writes(&self, after: bool) -> bool {
        let owns =
            |layers: &Layers| !(if after { &layers.after } else { &layers.before }).is_empty();
        self.previous.is_some_and(owns)
            || self.current.is_some_and(owns)
            || self
                .directed
                .iter()
                .any(|j| j.after_ik == after && j.weight > 0.)
    }
    /// Compact actors retain at most 32 pivots. A sparse override only needs
    /// local decompositions at its directly edited pivots.
    pub(crate) fn retained_mask(&self, after: bool) -> u32 {
        let mut mask = 0u32;
        for frame in [self.previous, self.current].into_iter().flatten() {
            let nodes = if after { &frame.after } else { &frame.before };
            for &node in nodes.keys() {
                if node < 32 {
                    mask |= 1 << node
                }
            }
        }
        for j in self.directed {
            if j.after_ik == after && j.node < 32 && j.weight > 0. {
                mask |= 1 << j.node
            }
        }
        mask
    }
    pub(crate) fn apply(&self, locals: &mut [Local], after: bool) -> bool {
        let select = |layers: &'a Layers| if after { &layers.after } else { &layers.before };
        let old = self.previous.map(select);
        let new = self.current.map(select);
        let mut changed = false;
        if let Some(now) = new {
            for (index, target) in now {
                if let Some(dst) = locals.get_mut(*index as usize) {
                    mix(
                        dst,
                        old.and_then(|m| m.get(index)),
                        Some(target),
                        self.alpha,
                    );
                    changed = true;
                }
            }
        }
        if let Some(prior) = old {
            for (index, target) in prior {
                if new.is_some_and(|m| m.contains_key(index)) {
                    continue;
                }
                if let Some(dst) = locals.get_mut(*index as usize) {
                    mix(dst, Some(target), None, self.alpha);
                    changed = true;
                }
            }
        }
        for op in self.directed {
            if op.after_ik == after
                && op.weight > 0.
                && let Some(dst) = locals.get_mut(op.node as usize)
            {
                op.apply(dst);
                changed = true;
            }
        }
        changed
    }
}

fn rotate(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    if t <= 0. {
        return a;
    }
    if t >= 1. {
        return b;
    }
    Quat::from_array(a)
        .normalize()
        .slerp(Quat::from_array(b).normalize(), t)
        .normalize()
        .to_array()
}
fn vector(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    if t <= 0. {
        return a;
    }
    if t >= 1. {
        return b;
    }
    Vec3::from_array(a).lerp(Vec3::from_array(b), t).to_array()
}
/// Premultiply the two gains, interpolate the targets only over the
/// contributing interval, then apply the combined gain to the authored local.
/// This also handles a disappearing control without fading toward the origin.
fn mix(dst: &mut Local, old: Option<&Influence>, new: Option<&Influence>, alpha: f32) {
    let a = old.map_or(*dst, |v| v.target);
    let b = new.map_or(*dst, |v| v.target);
    for channel in 0..3 {
        let prior = old.map_or(0., |v| v.weights[channel] * (1. - alpha));
        let next = new.map_or(0., |v| v.weights[channel] * alpha);
        let gain = prior + next;
        if gain <= 0. {
            continue;
        }
        let t = next / gain;
        match channel {
            0 => {
                dst.translation = vector(
                    dst.translation,
                    vector(a.translation, b.translation, t),
                    gain,
                )
            }
            1 => dst.rotation = rotate(dst.rotation, rotate(a.rotation, b.rotation, t), gain),
            _ => dst.scale = vector(dst.scale, vector(a.scale, b.scale, t), gain),
        }
    }
}
#[cfg(test)]
mod tests;
