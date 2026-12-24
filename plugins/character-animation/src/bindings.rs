//! Joint pose cache (`PoseProvider` backing store), `PoseInput`, `Attachments`,
//! `sampleBone`, and compact `presentation` queries.

use crate::impl_bin_struct;
use crate::math::{
    ActorPose, IDENTITY, V3, V4, actor_pose, norm_quat, qinv, qmul, quat_from_mat4, row, xyz,
};
use crate::schema::{
    AttachmentsComponent, DialogueComponent, MAX_RIG_CHAINS, MAX_RIG_JOINTS, MoverComponent,
    PoseInputComponent, PostureComponent, RigComponent, RoleComponent,
};
use glam::{Mat4, Quat, Vec3};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use world::Result;
use world::arcade::Presentation;
use world::physics::Physics;

pub const BONE_READY: u32 = 1;
pub const BONE_MISSING: u32 = 2;

/// World-space solved joint matrices for one actor across consecutive fixed ticks.
/// Backs `world::plugin::services::PoseProvider` (`pe-cloth`, `pe-vfx`, `pe-crowds`)
/// and `sampleBone` / `Attention` capture queries.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ActorJointCache {
    pub tick: u32,
    pub previous_tick: u32,
    pub current: Vec<Mat4>,
    pub previous: Vec<Mat4>,
    pub flags: Vec<u32>,
}

impl_bin_struct!(ActorJointCache {
    tick,
    previous_tick,
    current,
    previous,
    flags
});

impl ActorJointCache {
    pub fn matrix(&self, joint: u32) -> Option<Mat4> {
        self.current.get(joint as usize).copied()
    }

    pub fn previous_matrix(&self, joint: u32) -> Option<Mat4> {
        self.previous
            .get(joint as usize)
            .copied()
            .or_else(|| self.current.get(joint as usize).copied())
    }

    /// Update joint matrices for `tick`, shifting the previous tick's matrices to `previous`.
    pub fn publish(&mut self, tick: u32, matrices: Vec<Mat4>) {
        if self.tick != tick && !self.current.is_empty() {
            self.previous = std::mem::take(&mut self.current);
            self.previous_tick = self.tick;
        } else if self.previous.is_empty() {
            self.previous = matrices.clone();
            self.previous_tick = tick.saturating_sub(1);
        }
        self.flags.resize(matrices.len(), 0);
        self.current = matrices;
        self.tick = tick;
    }

    /// Ensure at least `index + 1` slots exist (synthesizing from `fallback` if missing).
    pub fn ensure_slot(&mut self, index: usize, tick: u32, fallback: Mat4) {
        if self.tick != tick {
            if !self.current.is_empty() {
                self.previous = self.current.clone();
                self.previous_tick = self.tick;
            }
            self.tick = tick;
        }
        if self.current.len() <= index {
            self.current.resize(index + 1, fallback);
            self.previous.resize(index + 1, fallback);
            self.flags.resize(index + 1, 0);
        }
    }
}

/// Rebuild the live world-space joint cache for every `Posture` actor referencing a `Rig`.
pub fn publish_posture_poses(
    tick: u32,
    rigs: &BTreeMap<String, RigComponent>,
    postures: &BTreeMap<String, PostureComponent>,
    physics: &Physics,
    poses: &BTreeMap<String, Presentation>,
    pose_cache: &mut BTreeMap<String, ActorJointCache>,
) {
    for (actor_id, posture) in postures {
        let Some(rig_id) = posture.rig.as_deref() else {
            continue;
        };
        let Some(rig) = rigs.get(rig_id) else {
            continue;
        };
        let n = (rig.joints as usize).min(MAX_RIG_JOINTS);
        if n == 0 {
            continue;
        }
        let root = actor_pose(actor_id, physics, poses).unwrap_or(ActorPose::IDENTITY);
        let mut mats = Vec::with_capacity(n);
        for j in 0..n {
            let local_pos = posture
                .achieved
                .get(j)
                .copied()
                .or_else(|| rig.bind.get(j).copied())
                .map(xyz)
                .unwrap_or([0.0; 3]);
            let local_rot = posture
                .orientation
                .get(j)
                .copied()
                .or_else(|| rig.frame.get(j).copied())
                .unwrap_or(IDENTITY);
            mats.push(root.joint_world_matrix(local_pos, local_rot));
        }
        pose_cache.entry(actor_id.clone()).or_default().publish(tick, mats);
    }
}

/// Resolve a world-space joint `(position, rotation)` for driving a physical `Drive` body.
pub fn driving_pose(
    actor_id: &str,
    joint: usize,
    rigs: &BTreeMap<String, RigComponent>,
    postures: &BTreeMap<String, PostureComponent>,
    pose_cache: &BTreeMap<String, ActorJointCache>,
    physics: &Physics,
    poses: &BTreeMap<String, Presentation>,
) -> Option<(V3, V4)> {
    if let Some(cache) = pose_cache.get(actor_id)
        && let Some(m) = cache.current.get(joint)
    {
        return Some((m.w_axis.truncate().to_array(), quat_from_mat4(m)));
    }
    let posture = postures.get(actor_id)?;
    let rig = rigs.get(posture.rig.as_deref()?)?;
    if joint >= rig.joints as usize {
        return None;
    }
    let root = actor_pose(actor_id, physics, poses)?;
    let local_p = if posture.manual_base {
        posture.base.get(joint).copied()
    } else {
        rig.bind.get(joint).copied()
    }
    .map(xyz)?;
    let local_q = if posture.manual_base {
        posture.basis.get(joint).copied()
    } else {
        rig.frame.get(joint).copied()
    }
    .unwrap_or(IDENTITY);
    let world_p = root.world_point(local_p);
    let world_q = (root.rotation * norm_quat(local_q)).normalize().to_array();
    Some((world_p, world_q))
}

fn resolve_joint_matrix(
    cache: &ActorJointCache,
    node_key: u32,
    fallback_idx: usize,
) -> Option<(Mat4, Mat4, u32)> {
    let idx = if (node_key as usize) < cache.current.len() {
        node_key as usize
    } else if fallback_idx < cache.current.len() {
        fallback_idx
    } else {
        return None;
    };
    let cur = cache.current[idx];
    let prev = cache.previous.get(idx).copied().unwrap_or(cur);
    let flag = cache.flags.get(idx).copied().unwrap_or(0);
    Some((cur, prev, flag))
}

/// Pre-solve `PoseInput` sampling and `Attachments` socket propagation during `Animation`.
#[allow(clippy::too_many_arguments)]
pub fn update_inputs(
    tick: u32,
    rigs: &BTreeMap<String, RigComponent>,
    postures: &mut BTreeMap<String, PostureComponent>,
    roles: &mut BTreeMap<String, RoleComponent>,
    pose_inputs: &mut BTreeMap<String, PoseInputComponent>,
    attachments: &mut BTreeMap<String, AttachmentsComponent>,
    pose_cache: &BTreeMap<String, ActorJointCache>,
    physics: &Physics,
    poses: &BTreeMap<String, Presentation>,
) -> Result<()> {
    for (id, pi) in pose_inputs.iter_mut() {
        let Some(src_id) = pi.source.as_deref().filter(|s| !s.is_empty()) else {
            pi.status = BONE_MISSING;
            if pi.strict {
                return Err(format!("PoseInput {id}: missing source entity"));
            }
            continue;
        };
        let Some(root) = actor_pose(src_id, physics, poses) else {
            pi.status = BONE_MISSING;
            if pi.strict {
                return Err(format!("PoseInput {id}: missing pose for source {src_id}"));
            }
            continue;
        };
        let rig_joints = postures
            .get(id)
            .and_then(|p| p.rig.as_deref())
            .and_then(|r| rigs.get(r))
            .map(|r| r.joints as usize)
            .unwrap_or(0);
        if rig_joints == 0 {
            pi.status = 9;
            if pi.strict {
                return Err(format!("PoseInput {id}: missing Rig/Posture"));
            }
            continue;
        }
        let Some(cache) = pose_cache.get(src_id) else {
            // Synthesize bind pose on first tick if cache isn't yet populated.
            pi.status = BONE_READY;
            pi.observed = tick;
            pi.previous_tick = tick.saturating_sub(1);
            continue;
        };
        let mut current = Vec::with_capacity(rig_joints);
        let mut prior = Vec::with_capacity(rig_joints);
        let mut rotations = Vec::with_capacity(rig_joints);
        let mut local = Vec::with_capacity(rig_joints);
        let mut basis = Vec::with_capacity(rig_joints);
        let mut ok = true;
        for j in 0..rig_joints {
            let node = pi.nodes.get(j).copied().unwrap_or(j as u32);
            let Some((cur_m, prev_m, flag)) = resolve_joint_matrix(cache, node, j) else {
                ok = false;
                break;
            };
            let cur_p = cur_m.w_axis.truncate().to_array();
            let prev_p = prev_m.w_axis.truncate().to_array();
            let cur_q = quat_from_mat4(&cur_m);
            current.push(row(cur_p, flag as f32));
            prior.push(row(prev_p, 0.0));
            rotations.push(cur_q);
            local.push(row(root.local_point(cur_p), 0.0));
            basis.push(qmul(qinv(root.rotation.to_array()), cur_q));
        }
        if !ok {
            pi.status = BONE_MISSING;
            if pi.strict {
                return Err(format!("PoseInput {id}: missing joint matrices on {src_id}"));
            }
            continue;
        }
        pi.status = BONE_READY;
        pi.observed = cache.tick;
        pi.previous_tick = cache.previous_tick;
        pi.current = current;
        pi.prior = prior;
        pi.rotations = rotations;
        if pi.feed
            && let Some(posture) = postures.get_mut(id)
        {
            posture.manual_base = true;
            posture.base = local;
            posture.basis = basis;
        }
    }

    for (id, att) in attachments.iter_mut() {
        let Some(src_id) = att.source.as_deref().filter(|s| !s.is_empty()) else {
            att.status = BONE_MISSING;
            return Err(format!("Attachments {id}: missing source entity"));
        };
        let Some(root) = actor_pose(src_id, physics, poses) else {
            att.status = BONE_MISSING;
            return Err(format!("Attachments {id}: missing source pose {src_id}"));
        };
        let Some(cache) = pose_cache.get(src_id) else {
            att.status = BONE_MISSING;
            return Err(format!("Attachments {id}: missing joint cache on {src_id}"));
        };
        let n_nodes = att.nodes.len().min(MAX_RIG_CHAINS);
        let mut offsets = vec![[0.0; 4]; n_nodes];
        let mut rotations = vec![IDENTITY; n_nodes];
        let mut observed = cache.tick;
        for (j, &node) in att.nodes.iter().take(n_nodes).enumerate() {
            if j >= 32 || att.mask & (1u32 << j) == 0 {
                continue;
            }
            let Some((cur_m, _, _)) = resolve_joint_matrix(cache, node, j) else {
                att.status = BONE_MISSING;
                return Err(format!(
                    "Attachments {id}: missing socket node {node} on {src_id}"
                ));
            };
            let world_p = cur_m.w_axis.truncate().to_array();
            let world_q = quat_from_mat4(&cur_m);
            offsets[j] = row(root.local_point(world_p), 1.0);
            rotations[j] = qmul(qinv(root.rotation.to_array()), world_q);
            observed = cache.tick;
        }
        if att.role {
            if att.mask != 1 {
                att.status = 10;
                return Err(format!("Attachments {id}: role attachment requires mask == 1"));
            }
            let role = roles.entry(id.clone()).or_default();
            role.socket = xyz(offsets.first().copied().unwrap_or([0.0; 4]));
            role.socket_orientation = rotations.first().copied().unwrap_or(IDENTITY);
        } else if let Some(posture) = postures.get_mut(id) {
            posture.socket = offsets;
            posture.socket_rotation = rotations;
        }
        att.status = BONE_READY;
        att.observed = observed;
    }
    Ok(())
}

/// Apply `PoseInput` joint write counters and optional `Presentation` sync after solve.
pub fn apply_outputs(
    rigs: &BTreeMap<String, RigComponent>,
    postures: &BTreeMap<String, PostureComponent>,
    pose_inputs: &mut BTreeMap<String, PoseInputComponent>,
    driven_counts: &BTreeMap<String, u32>,
) -> Result<()> {
    for (id, pi) in pose_inputs.iter_mut() {
        if pi.stage == 0 {
            continue;
        }
        if pi.status != BONE_READY {
            return Err(format!("PoseInput {id}: status {} not ready", pi.status));
        }
        if pi.source.as_deref() != Some(id.as_str()) || !pi.feed {
            return Err(format!(
                "PoseInput {id}: joint writes require source == self and feed == true"
            ));
        }
        let count = postures
            .get(id)
            .and_then(|p| p.rig.as_deref())
            .and_then(|r| rigs.get(r))
            .map(|r| r.joints as usize)
            .unwrap_or(0);
        let written = pi
            .weights
            .iter()
            .take(count)
            .filter(|&&w| w > 0.0)
            .count() as u32;
        pi.written = written;
        pi.controlled = driven_counts.get(id).copied().unwrap_or(0);
    }
    Ok(())
}

/// Optional per-tick capture of final solved joint poses during `PostPhysics`.
pub fn capture(
    rigs: &BTreeMap<String, RigComponent>,
    postures: &BTreeMap<String, PostureComponent>,
    pose_inputs: &mut BTreeMap<String, PoseInputComponent>,
    pose_cache: &BTreeMap<String, ActorJointCache>,
    physics: &Physics,
    poses: &BTreeMap<String, Presentation>,
) -> Result<()> {
    for (id, pi) in pose_inputs.iter_mut() {
        if !pi.capture {
            continue;
        }
        let Some(src_id) = pi.source.as_deref().filter(|s| !s.is_empty()) else {
            return Err(format!("PoseInput {id}: capture requires source entity"));
        };
        let Some(root) = actor_pose(src_id, physics, poses) else {
            return Err(format!("PoseInput {id}: capture missing source pose"));
        };
        let Some(cache) = pose_cache.get(src_id) else {
            return Err(format!("PoseInput {id}: capture missing joint cache"));
        };
        let count = postures
            .get(id)
            .and_then(|p| p.rig.as_deref())
            .and_then(|r| rigs.get(r))
            .map(|r| r.joints as usize)
            .unwrap_or(cache.current.len().min(MAX_RIG_JOINTS));
        let mut final_pose = Vec::with_capacity(count);
        let mut final_ori = Vec::with_capacity(count);
        for j in 0..count {
            let node = pi.nodes.get(j).copied().unwrap_or(j as u32);
            let Some((cur_m, _, flag)) = resolve_joint_matrix(cache, node, j) else {
                return Err(format!(
                    "PoseInput {id}: capture missing joint {node} on {src_id}"
                ));
            };
            let world_p = cur_m.w_axis.truncate().to_array();
            let world_q = quat_from_mat4(&cur_m);
            final_pose.push(row(root.local_point(world_p), flag as f32));
            final_ori.push(qmul(qinv(root.rotation.to_array()), world_q));
        }
        pi.final_pose = final_pose;
        pi.final_orientation = final_ori;
        pi.final_tick = cache.tick;
    }
    Ok(())
}

/// Handle Psychoscript `sampleBone` query.
pub fn query_sample_bone(
    args: &Value,
    pose_cache: &BTreeMap<String, ActorJointCache>,
    physics: &Physics,
    poses: &BTreeMap<String, Presentation>,
) -> Value {
    let actor = args.get("actor").and_then(Value::as_str).unwrap_or("");
    let node = args.get("node").and_then(Value::as_u64).unwrap_or(0) as u32;
    if let Some(cache) = pose_cache.get(actor)
        && let Some(cur) = cache.matrix(node)
    {
        let prev = cache.previous_matrix(node).unwrap_or(cur);
        let flag = cache.flags.get(node as usize).copied().unwrap_or(0);
        return json!({
            "found": true,
            "status": BONE_READY,
            "tick": cache.tick,
            "previousTick": cache.previous_tick,
            "current": cur.to_cols_array(),
            "previous": prev.to_cols_array(),
            "flags": flag,
        });
    }
    // Fallback to actor root matrix if node == 0 and actor has a pose.
    if node == 0
        && let Some(root) = actor_pose(actor, physics, poses)
    {
        let m = Mat4::from_scale_rotation_translation(
            root.scale,
            root.rotation,
            root.translation,
        );
        return json!({
            "found": true,
            "status": BONE_READY,
            "tick": 0,
            "previousTick": 0,
            "current": m.to_cols_array(),
            "previous": m.to_cols_array(),
            "flags": 0,
        });
    }
    let zero_m = [0.0f32; 16];
    json!({
        "found": false,
        "status": BONE_MISSING,
        "tick": 0,
        "previousTick": 0,
        "current": zero_m,
        "previous": zero_m,
        "flags": 0,
    })
}

/// Handle compact Psychoscript `presentation` query.
pub fn query_presentation(
    args: &Value,
    postures: &BTreeMap<String, PostureComponent>,
    pose_inputs: &BTreeMap<String, PoseInputComponent>,
    movers: &BTreeMap<String, MoverComponent>,
    dialogues: &BTreeMap<String, DialogueComponent>,
) -> Value {
    let actor = args.get("actor").and_then(Value::as_str).unwrap_or("");
    let p = postures.get(actor);
    let pi = pose_inputs.get(actor);
    let m = movers.get(actor);
    let d = dialogues.get(actor);
    let state = m.map(|x| x.state).unwrap_or_default();
    let controls = m.map(|x| x.input).unwrap_or_default();
    json!({
        "sourceTick": m.map_or(0, |x| x.source_tick),
        "solvedTick": p.map_or(0, |x| x.solved_tick),
        "status": pi.map_or(0, |x| x.status),
        "active": p.map_or(0, |x| x.active),
        "stage": pi.map_or(0, |x| x.stage),
        "feed": pi.is_some_and(|x| x.feed),
        "written": pi.map_or(0, |x| x.written),
        "clock": state[0],
        "motion": state[3],
        "rate": state[2][3],
        "fade": controls[4][2],
        "cut": controls[4][3] > 0.0,
        "voiceTick": d.map_or(0, |x| x.source_tick),
        "speaking": d.is_some_and(|x| x.active),
        "mouth": d.map_or([0.0; 4], |x| x.mouth),
        "expression": d.map_or([0.0; 4], |x| x.expression),
        "eyes": d.map_or([0.0; 4], |x| x.eyes),
        "gesture": d.map_or([0.0; 4], |x| x.gesture),
        "focus": d.map_or([0.0; 3], |x| x.focus),
    })
}

/// Optionally synchronize solved IK targets & gaze focus onto `Presentation.animation`.
pub fn sync_presentation(
    rigs: &BTreeMap<String, RigComponent>,
    postures: &BTreeMap<String, PostureComponent>,
    dialogues: &BTreeMap<String, DialogueComponent>,
    poses: &mut BTreeMap<String, Presentation>,
) {
    for (actor_id, posture) in postures {
        if posture.solved_tick == 0 {
            continue;
        }
        let Some(pres) = poses.get_mut(actor_id) else {
            continue;
        };
        let Some(rig_id) = posture.rig.as_deref() else {
            continue;
        };
        let Some(rig) = rigs.get(rig_id) else {
            continue;
        };
        let root = ActorPose::from_arrays(pres.translation, pres.rotation, pres.scale);
        let chains = rig.chains_vec();
        let poles = rig.poles_vec();
        let anim = pres.animation.get_or_insert_with(Default::default);
        anim.ik.clear();
        for j in 0..chains.len() {
            let target = posture.targets.get(j).copied().unwrap_or([0.0; 4]);
            if target[3] <= 0.0 {
                continue;
            }
            let c = chains[j];
            let a = c[0] as usize;
            let b = c[1] as usize;
            let e = c[2] as usize;
            let origin = posture.achieved.get(a).copied().map(xyz).unwrap_or([0.0; 3]);
            let pole_local = [
                origin[0] + poles[j][0],
                origin[1] + poles[j][1],
                origin[2] + poles[j][2],
            ];
            anim.ik.push(world::visual::Ik {
                root: format!("joint_{a}"),
                joint: format!("joint_{b}"),
                end: format!("joint_{e}"),
                target: root.world_point(xyz(target)),
                pole: Some(root.world_point(pole_local)),
                weight: target[3].clamp(0.0, 1.0),
            });
        }
    }
    for (actor_id, dlg) in dialogues {
        if dlg.source_tick == 0 {
            continue;
        }
        let Some(pres) = poses.get_mut(actor_id) else {
            continue;
        };
        let root = ActorPose::from_arrays(pres.translation, pres.rotation, pres.scale);
        let anim = pres.animation.get_or_insert_with(Default::default);
        if anim.look.is_empty() {
            let target_local = [
                dlg.focus[0] + dlg.gesture[2],
                1.6 + dlg.focus[1] + dlg.gesture[3],
                dlg.focus[2],
            ];
            anim.look.push(world::visual::Look {
                node: "head".to_string(),
                axis: [0.0, 0.0, 1.0],
                target: root.world_point(target_local),
                weight: dlg.head_weight.clamp(0.0, 1.0),
                limit: 1.2,
            });
        }
    }
}

/// Apply a gaze rotation onto a single joint in `pose_cache` (and optional marker descendant).
pub fn apply_attention_to_cache(
    actor_id: &str,
    node: u32,
    tip: u32,
    tick: u32,
    new_world_rot: Quat,
    pose_cache: &mut BTreeMap<String, ActorJointCache>,
    fallback_root: ActorPose,
) {
    let cache = pose_cache.entry(actor_id.to_owned()).or_default();
    let max_idx = (node.max(tip) as usize).min(MAX_RIG_JOINTS - 1);
    let root_mat = Mat4::from_scale_rotation_translation(
        fallback_root.scale,
        fallback_root.rotation,
        fallback_root.translation,
    );
    cache.ensure_slot(max_idx, tick, root_mat);

    let idx = node as usize;
    if idx >= cache.current.len() {
        return;
    }
    let old_mat = cache.current[idx];
    let old_pos = old_mat.w_axis.truncate();
    let old_rot = norm_quat(quat_from_mat4(&old_mat));
    let scale_vec = Vec3::new(
        old_mat.x_axis.truncate().length().max(1e-4),
        old_mat.y_axis.truncate().length().max(1e-4),
        old_mat.z_axis.truncate().length().max(1e-4),
    );
    let delta = (new_world_rot * old_rot.inverse()).normalize();
    cache.current[idx] = Mat4::from_scale_rotation_translation(scale_vec, new_world_rot, old_pos);

    if tip != node {
        let tip_idx = tip as usize;
        if tip_idx < cache.current.len() {
            let tip_mat = cache.current[tip_idx];
            let tip_pos = tip_mat.w_axis.truncate();
            let tip_rot = norm_quat(quat_from_mat4(&tip_mat));
            let tip_scale = Vec3::new(
                tip_mat.x_axis.truncate().length().max(1e-4),
                tip_mat.y_axis.truncate().length().max(1e-4),
                tip_mat.z_axis.truncate().length().max(1e-4),
            );
            let offset = if (tip_pos - old_pos).length_squared() < 1e-6 {
                old_rot * Vec3::new(0.0, 0.0, 0.2)
            } else {
                tip_pos - old_pos
            };
            let new_tip_pos = old_pos + delta * offset;
            let new_tip_rot = (delta * tip_rot).normalize();
            cache.current[tip_idx] =
                Mat4::from_scale_rotation_translation(tip_scale, new_tip_rot, new_tip_pos);
        }
    }
}
