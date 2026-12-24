//! Foliage bend volumes: boxes that press flexible leaves down under an
//! object and let them rise again once it goes. The state is visual. It moves
//! no body and no query sees it, but it lives in `Arcade` and eases by tick,
//! so pause, seek, replay and checkpoints all show the same leaves.
use super::Presentation;
use crate::{BendVolume, Project, Result, valid_id};
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// GPU uniform row count for simultaneously rendered bend volumes.
pub const MAX_BENDS: usize = 64;
/// Maximum authored and runtime bend volumes held in a level; the renderer
/// prioritizes up to `MAX_BENDS` nearest/active rows cleanly.
pub const MAX_SCENE_BENDS: usize = 4096;
const DT: f32 = 1. / 60.;

fn unit() -> [f32; 4] {
    [0., 0., 0., 1.]
}
fn is_unit(q: &[f32; 4]) -> bool {
    *q == unit()
}
fn is_true(v: &bool) -> bool {
    *v
}
fn quat(raw: [f32; 4]) -> Result<[f32; 4]> {
    let q = Quat::from_array(raw);
    if !q.is_finite() || q.length_squared() < 1e-6 {
        return Err("rotation is not a quaternion".into());
    }
    Ok(q.normalize().to_array())
}

/// World position of the centre of the underside, and the box's rotation.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BendPose {
    pub at: [f32; 3],
    #[serde(default = "unit", skip_serializing_if = "is_unit")]
    pub turn: [f32; 4],
}
impl BendPose {
    fn under(actor: &Presentation, at: [f32; 3], turn: [f32; 4]) -> Self {
        let q = Quat::from_array(actor.rotation).normalize();
        Self {
            at: (Vec3::from_array(actor.translation) + q * Vec3::from_array(at)).to_array(),
            turn: (q * Quat::from_array(turn)).normalize().to_array(),
        }
    }
    fn between(&self, old: &Self, alpha: f32) -> Self {
        if alpha >= 1. || self == old {
            return *self;
        }
        Self {
            at: Vec3::from_array(old.at).lerp(Vec3::from_array(self.at), alpha).to_array(),
            turn: Quat::from_array(old.turn).slerp(Quat::from_array(self.turn), alpha).normalize().to_array(),
        }
    }
}

/// One volume: what the game asked for, then how far it has eased.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RuntimeBend {
    /// In world space, or in the space of `attach`.
    pub translation: [f32; 3],
    #[serde(default = "unit", skip_serializing_if = "is_unit")]
    pub rotation: [f32; 4],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attach: Option<String>,
    pub size: [f32; 3],
    pub edge: f32,
    pub strength: f32,
    pub flex: f32,
    pub ease_in: f32,
    pub ease_out: f32,
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub active: bool,
    /// Eased share of the press, 0 to 1, now and one tick ago.
    pub level: f32,
    pub previous_level: f32,
    pub pose: BendPose,
    pub previous_pose: BendPose,
}
fn yes() -> bool {
    true
}
impl RuntimeBend {
    fn new(v: &BendVolume, translation: [f32; 3], rotation: [f32; 4], attach: Option<String>) -> Self {
        let pose = BendPose { at: translation, turn: rotation };
        Self {
            translation,
            rotation,
            attach,
            size: v.size,
            edge: v.edge,
            strength: v.strength,
            flex: v.flex,
            ease_in: v.ease_in,
            ease_out: v.ease_out,
            active: v.active,
            level: 0.,
            previous_level: 0.,
            pose,
            previous_pose: pose,
        }
    }
    fn volume(&self) -> BendVolume {
        BendVolume {
            size: self.size,
            offset: [0.; 3],
            rotation: self.rotation,
            edge: self.edge,
            strength: self.strength,
            flex: self.flex,
            ease_in: self.ease_in,
            ease_out: self.ease_out,
            active: self.active,
        }
    }
    fn validate(&self) -> Result<()> {
        self.volume().check()?;
        for (at, turn) in [
            (self.translation, self.rotation),
            (self.pose.at, self.pose.turn),
            (self.previous_pose.at, self.previous_pose.turn),
        ] {
            if at.iter().any(|v| !v.is_finite() || v.abs() > 100_000.) {
                return Err("translation must be within ±100000 m".into());
            }
            let q = Quat::from_array(turn);
            if !q.is_finite() || !(0.999..=1.001).contains(&q.length_squared()) {
                return Err("rotation must be a unit quaternion".into());
            }
        }
        if self.attach.as_deref().is_some_and(|s| !valid_id(s)) {
            return Err("invalid attach actor ID".into());
        }
        if ![self.level, self.previous_level].iter().all(|v| (0.0..=1.).contains(v)) {
            return Err("invalid ease level".into());
        }
        Ok(())
    }
    /// Where the volume belongs this tick. None while its actor is hidden or gone.
    fn target(&self, actor: &impl Fn(&str) -> Option<Presentation>) -> Option<BendPose> {
        match &self.attach {
            Some(id) => actor(id).filter(|p| p.visible).map(|p| BendPose::under(&p, self.translation, self.rotation)),
            None => Some(BendPose { at: self.translation, turn: self.rotation }),
        }
    }
    fn ease(&mut self, press: bool) {
        self.previous_level = self.level;
        let span = if press { self.ease_in } else { self.ease_out };
        let step = if span <= DT { 1. } else { DT / span };
        self.level = (self.level + if press { step } else { -step }).clamp(0., 1.);
    }
    fn sample(&self, alpha: f32) -> BendSample {
        let t = self.previous_level + (self.level - self.previous_level) * alpha;
        let pose = self.pose.between(&self.previous_pose, alpha);
        BendSample { at: pose.at, turn: pose.turn, size: self.size, edge: self.edge, flex: self.flex, press: t * t * (3. - 2. * t) * self.strength }
    }
}

/// A volume as one displayed frame sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BendSample {
    pub at: [f32; 3],
    pub turn: [f32; 4],
    pub size: [f32; 3],
    pub edge: f32,
    pub flex: f32,
    /// Eased strength, 0 to 1.
    pub press: f32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct RuntimeBends {
    pub items: BTreeMap<String, RuntimeBend>,
    /// Removed or relocated volumes easing out where they last pressed.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fading: Vec<RuntimeBend>,
}
impl RuntimeBends {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty() && self.fading.is_empty()
    }
    /// Authored volumes start pressed, so no leaf moves as a level opens.
    pub fn start(p: &Project, height: impl Fn(f32, f32) -> f32, poses: &BTreeMap<String, Presentation>) -> Result<Self> {
        let mut out = Self::default();
        for e in &p.scene.entities {
            let Some(v) = &e.components.bend_volume else { continue };
            // The volume follows the nearest actor at or above its entity.
            // Without one it stays where the scene puts it.
            let mut at = Vec3::from_array(v.offset);
            let mut turn = Quat::from_array(v.rotation).normalize();
            let mut attach = None;
            let mut node = Some(e);
            while let Some(e) = node {
                if poses.contains_key(&e.id) {
                    attach = Some(e.id.clone());
                    break;
                }
                let t = &e.components.transform;
                let q = Quat::from_array(t.rotation).normalize();
                at = q * at + Vec3::from_array(t.translation);
                turn = q * turn;
                node = e.parent.as_ref().and_then(|id| p.by_id(id));
                if node.is_none() {
                    at.y += height(t.translation[0], t.translation[2]);
                }
            }
            let mut bend = RuntimeBend::new(v, at.to_array(), turn.normalize().to_array(), attach);
            if let Some(pose) = bend.target(&|id| poses.get(id).cloned()) {
                (bend.pose, bend.previous_pose) = (pose, pose);
                if bend.active {
                    (bend.level, bend.previous_level) = (1., 1.);
                }
            }
            bend.validate().map_err(|m| format!("{}.BendVolume: {m}", e.id))?;
            out.items.insert(e.id.clone(), bend);
        }
        out.capacity()?;
        Ok(out)
    }
    fn capacity(&self) -> Result<()> {
        if self.items.len() > MAX_SCENE_BENDS {
            return Err(format!(
                "bends: at most {MAX_SCENE_BENDS} volumes, observed {} (remove one before adding another)",
                self.items.len()
            ));
        }
        Ok(())
    }
    pub fn validate(&self) -> Result<()> {
        self.capacity()?;
        if self.fading.len() > MAX_SCENE_BENDS {
            return Err("bends: too many fading volumes".into());
        }
        for (id, b) in &self.items {
            if !valid_id(id) {
                return Err(format!("bends: invalid id {id:?}"));
            }
            b.validate().map_err(|m| format!("bends.{id}: {m}"))?;
        }
        self.fading.iter().try_for_each(|b| b.validate().map_err(|m| format!("bends: {m}")))
    }
    fn fade(&mut self, bend: RuntimeBend) {
        if bend.level <= 0. && bend.previous_level <= 0. {
            return;
        }
        self.fading.push(bend);
        if self.fading.len() > MAX_SCENE_BENDS {
            let least = (0..self.fading.len()).min_by(|&a, &b| self.fading[a].level.total_cmp(&self.fading[b].level)).unwrap();
            self.fading.remove(least);
        }
    }
    pub(crate) fn apply(&mut self, changes: BendChanges, has_actor: impl Fn(&str) -> bool) -> Result<()> {
        if changes.clear {
            for (_, b) in std::mem::take(&mut self.items) {
                self.fade(b);
            }
        }
        for id in changes.remove {
            if !valid_id(&id) {
                return Err(format!("bends.remove: invalid id {id:?}"));
            }
            if let Some(b) = self.items.remove(&id) {
                self.fade(b);
            }
        }
        for (id, patch) in changes.set {
            if !valid_id(&id) {
                return Err(format!("bends.set: invalid id {id:?}"));
            }
            let fail = |m: String| format!("bends.set.{id}: {m}");
            if let Some(Some(actor)) = &patch.attach
                && !has_actor(actor)
            {
                return Err(fail(format!("unknown attach actor {actor}")));
            }
            let mut b = match self.items.get(&id) {
                Some(b) => b.clone(),
                None => {
                    let size = patch.size.ok_or_else(|| fail("a new volume needs a size".into()))?;
                    RuntimeBend::new(&BendVolume::sized(size), [0.; 3], unit(), None)
                }
            };
            if let Some(v) = patch.translation { b.translation = v }
            if let Some(v) = patch.rotation { b.rotation = quat(v).map_err(fail)? }
            if let Some(v) = patch.attach { b.attach = v }
            if let Some(v) = patch.size { b.size = v }
            if let Some(v) = patch.edge { b.edge = v }
            if let Some(v) = patch.strength { b.strength = v }
            if let Some(v) = patch.flex { b.flex = v }
            if let Some(v) = patch.ease_in { b.ease_in = v }
            if let Some(v) = patch.ease_out { b.ease_out = v }
            if let Some(v) = patch.active { b.active = v }
            b.validate().map_err(fail)?;
            self.items.insert(id, b);
        }
        self.capacity()
    }
    /// Follow the actors at the end of a tick and move every ease one step.
    pub(crate) fn advance(&mut self, actor: impl Fn(&str) -> Option<Presentation>) {
        if self.is_empty() {
            return;
        }
        for b in &mut self.fading {
            b.previous_pose = b.pose;
            b.ease(false);
        }
        self.fading.retain(|b| b.level > 0. || b.previous_level > 0.);
        let mut left = vec![];
        for b in self.items.values_mut() {
            let target = b.target(&actor);
            b.previous_pose = b.pose;
            if let Some(pose) = target {
                // A volume that jumps clear of its footprint presses afresh
                // there. The leaves it left rise where they are.
                let jump = Vec3::from_array(pose.at).distance(Vec3::from_array(b.pose.at));
                if b.level > 0. && jump > 0.5 * b.size[0].max(b.size[2]) + b.edge {
                    let mut old = b.clone();
                    old.ease(false);
                    left.push(old);
                    b.level = 0.;
                }
                if b.level <= 0. {
                    b.previous_pose = pose;
                }
                b.pose = pose;
            }
            b.ease(b.active && target.is_some());
        }
        for b in left {
            self.fade(b);
        }
    }
    /// Keep world positions through a floating-origin shift.
    pub(crate) fn shift(&mut self, delta: [f32; 3]) {
        for b in self.items.values_mut().chain(&mut self.fading) {
            for i in 0..3 {
                if b.attach.is_none() {
                    b.translation[i] += delta[i];
                }
                b.pose.at[i] += delta[i];
                b.previous_pose.at[i] += delta[i];
            }
        }
    }
    /// Volumes that press anything `alpha` of the way through the last tick.
    pub fn samples(&self, alpha: f32) -> Vec<BendSample> {
        let alpha = alpha.clamp(0., 1.);
        let mut rows = self.items.values().map(|b| b.sample(alpha)).filter(|s| s.press > 0.).collect::<Vec<_>>();
        let mut fading = self.fading.iter().map(|b| b.sample(alpha)).filter(|s| s.press > 0.).collect::<Vec<_>>();
        fading.sort_by(|a, b| b.press.total_cmp(&a.press));
        rows.extend(fading);
        rows.truncate(MAX_SCENE_BENDS);
        rows
    }
}

#[derive(Debug, Deserialize, Default)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct BendChanges {
    clear: bool,
    remove: Vec<String>,
    set: BTreeMap<String, BendPatch>,
}
#[derive(Debug, Deserialize, Default)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct BendPatch {
    translation: Option<[f32; 3]>,
    rotation: Option<[f32; 4]>,
    #[serde(deserialize_with = "super::deserialize_nullable")]
    attach: Option<Option<String>>,
    size: Option<[f32; 3]>,
    edge: Option<f32>,
    strength: Option<f32>,
    flex: Option<f32>,
    ease_in: Option<f32>,
    ease_out: Option<f32>,
    active: Option<bool>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_bends_support_up_to_4096_scene_volumes() {
        assert_eq!(MAX_BENDS, 64);
        assert_eq!(MAX_SCENE_BENDS, 4096);
        let mut bends = RuntimeBends::default();
        for i in 0..200 {
            let mut b = RuntimeBend::new(&BendVolume::sized([200., 64., 200.]), [i as f32 * 3., 0., 0.], unit(), None);
            b.level = 1.;
            b.previous_level = 1.;
            bends.items.insert(format!("b{i}"), b);
        }
        assert!(bends.validate().is_ok());
        assert_eq!(bends.samples(1.).len(), 200);
        for i in 200..MAX_SCENE_BENDS {
            let mut b = RuntimeBend::new(&BendVolume::sized([2., 1.5, 2.]), [i as f32 * 3., 0., 0.], unit(), None);
            b.level = 1.;
            b.previous_level = 1.;
            bends.items.insert(format!("b{i}"), b);
        }
        assert!(bends.validate().is_ok());
        assert_eq!(bends.samples(1.).len(), MAX_SCENE_BENDS);
        let extra = RuntimeBend::new(&BendVolume::sized([2., 1.5, 2.]), [200., 0., 0.], unit(), None);
        bends.items.insert("overflow".into(), extra);
        let err = bends.validate().unwrap_err();
        assert!(err.contains(&format!("at most {MAX_SCENE_BENDS} volumes")), "{err}");
    }
}
