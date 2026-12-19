//! The pose side of a ragdoll. Physics owns bodies and constraints and is
//! not referenced here. This module takes world-space bone transforms from
//! whoever simulates them, blends them over the animated pose, and blends
//! back out through a get-up state. The supplied pose is part of the saved
//! animation state, so seek, restore and replay need no physics history.
use super::*;

#[cfg(test)]
#[path = "ragdoll/tests.rs"]
mod tests;

pub const MAX_BONES: usize = 128;

/// World-space transform of one simulated bone on one tick.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bone {
    /// A rig node by unique name, or by `#index`.
    pub node: String,
    /// World rotation of the node's own frame, as a unit XYZW quaternion.
    pub rotation: [f32; 4],
    /// World position of the node's origin in metres. Leave it out to keep
    /// the animated offset from the parent, which preserves bone lengths.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translation: Option<[f32; 3]>,
}

/// The one interface a physics simulation implements to drive ragdolls.
/// Call [`supply`] with it once per tick after bodies have moved.
pub trait PoseSource {
    /// Write this tick's bones for `actor` into `out` and return true.
    /// Return false to leave the actor's last supplied pose in place.
    fn bones(&self, actor: &str, out: &mut Vec<Bone>) -> bool;
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    /// Physics drives the bones. The weight eases in over `blendIn`.
    #[default]
    Simulated,
    /// The last physics pose is frozen and eases out over `blendOut`.
    Recovering,
}

/// How to leave a ragdoll: which state to play, chosen by how the body lies.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GetUp {
    /// A supplied bone that tells which way the body faces, usually the pelvis.
    pub node: String,
    /// The bone's local axis that points out of the chest.
    #[serde(default = "forward")]
    pub axis: [f32; 3],
    /// The bone's local axis that runs along the spine toward the head.
    #[serde(default = "upward")]
    pub spine: [f32; 3],
    /// Graph state to enter when the chest faces the sky.
    #[serde(default)]
    pub up: Option<String>,
    /// Graph state to enter when the chest faces the ground.
    #[serde(default)]
    pub down: Option<String>,
}
fn forward() -> [f32; 3] {
    [0., 0., 1.]
}
fn upward() -> [f32; 3] {
    [0., 1., 0.]
}

/// Where the body came to rest, for gameplay to move the actor's root.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Recovery {
    pub face_up: bool,
    /// The get-up state entered on the graph, when one was named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    /// World position of the reference bone, when it carried one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<[f32; 3]>,
    /// World XZ direction from hips to head along the ground.
    pub heading: [f32; 2],
}

/// What gameplay sends under `animation.ragdoll`.
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    /// `true` starts or continues the ragdoll. `false` starts the recovery.
    pub active: Option<bool>,
    /// This tick's pose, when gameplay supplies it instead of a `PoseSource`.
    pub bones: Option<Vec<Bone>>,
    pub blend_in: Option<f32>,
    pub blend_out: Option<f32>,
    pub get_up: Option<GetUp>,
    /// `false` drops the ragdoll at once with no blend.
    pub enabled: Option<bool>,
}

/// Saved with the actor. `weight` is the share of the physics pose.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Ragdoll {
    pub phase: Phase,
    pub weight: f32,
    /// Seconds since the current phase began.
    pub elapsed: f32,
    pub blend_in: f32,
    pub blend_out: f32,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub bones: Vec<Bone>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recovery: Option<Recovery>,
}
impl Default for Ragdoll {
    fn default() -> Self {
        Self {
            phase: Phase::Simulated,
            weight: 1.,
            elapsed: 0.,
            blend_in: 0.,
            blend_out: 0.4,
            bones: vec![],
            recovery: None,
        }
    }
}

fn smooth(elapsed: f32, duration: f32) -> f32 {
    if duration <= 0. {
        return 1.;
    }
    let t = (elapsed / duration).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

/// Normalize and bound a supplied pose before it enters saved state.
pub fn check(bones: &mut [Bone]) -> Result<()> {
    if bones.len() > MAX_BONES {
        return Err(format!("a ragdoll pose takes at most {MAX_BONES} bones"));
    }
    let mut seen = std::collections::BTreeSet::new();
    for bone in bones.iter_mut() {
        let q = Quat::from_array(bone.rotation);
        if !valid_name(&bone.node)
            || !q.is_finite()
            || !(0.98..=1.02).contains(&q.length_squared())
            || bone.translation.as_ref().is_some_and(|p| !valid_point(p))
        {
            return Err(format!(
                "ragdoll bone {} needs a node name, a unit xyzw rotation and an optional world position within ±100000",
                bone.node
            ));
        }
        if !seen.insert(bone.node.as_str()) {
            return Err(format!("ragdoll bone {} is listed twice", bone.node));
        }
        // A unit rotation is stored as supplied, bit for bit.
        if (q.length_squared() - 1.).abs() > 1e-6 {
            bone.rotation = q.normalize().to_array();
        }
    }
    Ok(())
}

impl Ragdoll {
    fn eased(&self) -> f32 {
        match self.phase {
            Phase::Simulated => smooth(self.elapsed, self.blend_in),
            Phase::Recovering => 1. - smooth(self.elapsed, self.blend_out),
        }
    }

    /// One fixed tick. Returns false on the tick after the recovery
    /// reached zero, so the last subframes still ease toward it.
    pub(super) fn step(&mut self) -> bool {
        let done = self.phase == Phase::Recovering && self.weight <= 0.;
        self.elapsed = advance(self.elapsed, 1.);
        self.weight = self.eased();
        !done
    }

    fn release(&mut self, plan: Option<&GetUp>) -> Result<()> {
        let mut recovery = Recovery {
            face_up: true,
            state: None,
            position: None,
            heading: [0., 1.],
        };
        if let Some(plan) = plan {
            let axis = Vec3::from_array(plan.axis);
            let spine = Vec3::from_array(plan.spine);
            if !valid_name(&plan.node)
                || !valid_point(&plan.axis)
                || !valid_point(&plan.spine)
                || axis.length_squared() < 1e-12
                || spine.length_squared() < 1e-12
                || [&plan.up, &plan.down]
                    .into_iter()
                    .flatten()
                    .any(|s| !crate::valid_id(s))
            {
                return Err(
                    "ragdoll.getUp needs a node, nonzero axis and spine vectors and state IDs".into(),
                );
            }
            let bone = self
                .bones
                .iter()
                .find(|b| b.node == plan.node)
                .ok_or_else(|| format!("ragdoll.getUp.node {} is not a supplied bone", plan.node))?;
            let q = Quat::from_array(bone.rotation);
            recovery.face_up = (q * axis).y >= 0.;
            recovery.state = if recovery.face_up { &plan.up } else { &plan.down }.clone();
            recovery.position = bone.translation;
            let along = q * spine;
            let flat = glam::Vec2::new(along.x, along.z);
            if flat.length_squared() > 1e-10 {
                recovery.heading = flat.normalize().to_array();
            }
        }
        self.phase = Phase::Recovering;
        self.elapsed = 0.;
        self.weight = self.eased();
        self.recovery = Some(recovery);
        Ok(())
    }
}

impl Request {
    /// The graph slot receives the get-up state, so the state machine and
    /// the blend back to animation start on the same tick.
    pub(super) fn apply(
        self,
        slot: &mut Option<Box<Ragdoll>>,
        graph: &mut Option<Box<graph::Machine>>,
    ) -> Result<()> {
        if self.enabled == Some(false) {
            *slot = None;
            return Ok(());
        }
        if self.active == Some(true) {
            let restart = slot
                .as_ref()
                .is_none_or(|r| r.phase == Phase::Recovering);
            if restart {
                let old = slot.take();
                *slot = Some(Box::new(Ragdoll {
                    // A hit during the get-up starts from the frozen pose.
                    bones: old.map(|r| r.bones).unwrap_or_default(),
                    ..Default::default()
                }));
            }
        }
        let Some(ragdoll) = slot.as_deref_mut() else {
            // A script may keep sending `active:false` after the recovery.
            if self.bones.is_some() && self.active.is_none() {
                return Err("start the ragdoll with animation.ragdoll.active:true".into());
            }
            return Ok(());
        };
        for (value, target) in [
            (self.blend_in, &mut ragdoll.blend_in),
            (self.blend_out, &mut ragdoll.blend_out),
        ] {
            if let Some(seconds) = value {
                if !(0.0..=10.).contains(&seconds) {
                    return Err("ragdoll blendIn and blendOut take 0 to 10 seconds".into());
                }
                *target = seconds;
            }
        }
        if let Some(mut bones) = self.bones
            && ragdoll.phase == Phase::Simulated
        {
            check(&mut bones)?;
            ragdoll.bones = bones;
        }
        if self.active == Some(false) && ragdoll.phase == Phase::Simulated {
            ragdoll.release(self.get_up.as_ref())?;
            let state = ragdoll.recovery.as_ref().and_then(|r| r.state.clone());
            if let (Some(state), Some(machine)) = (state, graph.as_deref_mut()) {
                machine.enter = Some(graph::Enter {
                    state,
                    blend: 0.,
                    offset: 0.,
                });
            }
        } else {
            ragdoll.weight = ragdoll.eased();
        }
        Ok(())
    }
}

impl Ragdoll {
    /// Recover the pose between two ticks: bones move along the shortest
    /// path from their previous transforms and the weight follows.
    pub(super) fn subframe(&mut self, old: Option<&Self>, t: f32) {
        let before = old.map_or(0., |o| o.weight);
        self.weight = before + (self.weight - before) * t;
        let Some(old) = old else { return };
        for bone in &mut self.bones {
            let Some(last) = old.bones.iter().find(|b| b.node == bone.node) else {
                continue;
            };
            bone.rotation = Quat::from_array(last.rotation)
                .slerp(Quat::from_array(bone.rotation), t)
                .normalize()
                .to_array();
            if let (Some(a), Some(b)) = (last.translation, bone.translation.as_mut()) {
                *b = Vec3::from_array(a).lerp(Vec3::from_array(*b), t).to_array();
            }
        }
    }
}

/// Hand this tick's simulated bones to every actor whose ragdoll is live.
/// Frozen actors and recovering ragdolls keep the pose they have. Returns
/// the number of actors updated.
pub fn supply(
    poses: &mut BTreeMap<String, Presentation>,
    source: &dyn PoseSource,
    locks: &crate::Locks,
) -> Result<usize> {
    let mut updated = 0;
    let mut bones = vec![];
    for (id, pose) in poses {
        let Some(ragdoll) = pose
            .animation
            .as_mut()
            .and_then(|a| a.ragdoll.as_deref_mut())
            .filter(|r| r.phase == Phase::Simulated)
        else {
            continue;
        };
        if locks.actors.contains(id) || locks.has("animation") {
            continue;
        }
        bones.clear();
        if source.bones(id, &mut bones) {
            check(&mut bones).map_err(|e| format!("actors.{id}: {e}"))?;
            ragdoll.bones.clone_from(&bones);
            updated += 1;
        }
    }
    Ok(updated)
}

/// World-space bones of an evaluated pose, in the form [`PoseSource`]
/// returns them. Physics seeds its bodies from this on the tick a ragdoll
/// starts, so the first simulated pose is the animated one. Returns how
/// many names matched no single node.
pub fn capture<'a>(
    rig: &crate::visual::evaluator::Rig,
    pose: &crate::visual::evaluator::Pose,
    model: glam::Mat4,
    nodes: impl IntoIterator<Item = &'a str>,
    out: &mut Vec<Bone>,
) -> usize {
    let mut unresolved = 0;
    out.clear();
    for name in nodes {
        let Some(world) = rig.node_index(name).and_then(|i| pose.world.get(i)) else {
            unresolved += 1;
            continue;
        };
        let (_, rotation, translation) = (model * *world).to_scale_rotation_translation();
        out.push(Bone {
            node: name.to_string(),
            rotation: rotation.normalize().to_array(),
            translation: Some(translation.to_array()),
        });
    }
    unresolved
}
