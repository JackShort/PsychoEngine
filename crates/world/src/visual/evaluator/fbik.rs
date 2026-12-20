//! Deterministic damped multi-effector Full-Body IK solver with bone angular
//! limits and cohesive pelvis shift/twist.
//!
//! Designed for two-handed prop/weapon grips, planted feet, and spine/torso
//! reach without limb-to-torso popping. Uses only portable `glam` / libm trig
//! (`Vec2::to_angle`, `Vec2::from_angle`) so native and WebAssembly builds agree
//! bit for bit.
use super::inertialize::quat_axis_angle;
use super::*;
use crate::visual::{BoneLimit, Fbik};

/// Enforce hinge or swing-twist angular limits relative to a bone's rest rotation.
pub(super) fn clamp_rotation_limits(
    q: Quat,
    rest: Quat,
    max_swing: Option<f32>,
    twist_axis: Option<[f32; 3]>,
    twist: Option<[f32; 2]>,
    hinge_axis: Option<[f32; 3]>,
    hinge: Option<[f32; 2]>,
) -> Quat {
    let mut delta = (rest.conjugate() * q).normalize();
    if delta.w < 0. {
        delta = -delta;
    }
    if let Some([lo, hi]) = hinge {
        let axis = hinge_axis
            .and_then(|a| Vec3::from_array(a).try_normalize())
            .unwrap_or(Vec3::X);
        let angle = 2. * glam::Vec2::new(delta.w, delta.xyz().dot(axis)).to_angle();
        let clamped = angle.clamp(lo, hi);
        return (rest * quat_axis_angle(axis, clamped)).normalize();
    }
    if max_swing.is_none() && twist.is_none() {
        return q.normalize();
    }
    let axis = twist_axis
        .and_then(|a| Vec3::from_array(a).try_normalize())
        .unwrap_or(Vec3::Y);
    let proj = delta.xyz().dot(axis);
    let twist_angle = 2. * glam::Vec2::new(delta.w, proj).to_angle();
    let raw_twist = quat_axis_angle(axis, twist_angle);
    let mut swing_q = (delta * raw_twist.conjugate()).normalize();
    if swing_q.w < 0. {
        swing_q = -swing_q;
    }
    let final_twist_angle = match twist {
        Some([lo, hi]) => twist_angle.clamp(lo, hi),
        None => twist_angle,
    };
    let final_twist = quat_axis_angle(axis, final_twist_angle);
    let final_swing = if let Some(limit) = max_swing {
        let sin_half = swing_q.xyz().length();
        let swing_angle = 2. * glam::Vec2::new(swing_q.w, sin_half).to_angle();
        if swing_angle > limit && sin_half > 1e-7 {
            quat_axis_angle(swing_q.xyz() / sin_half, limit)
        } else {
            swing_q
        }
    } else {
        swing_q
    };
    (rest * final_swing * final_twist).normalize()
}

struct ResolvedEffector {
    /// Chain node indices from chain base (closest to root) down to end-effector.
    chain: Vec<usize>,
    /// Target position in rig-local space.
    target: Vec3,
    /// Optional target rotation in rig-local space.
    rotation: Option<Quat>,
    /// Optional pole hint in rig-local space.
    pole: Option<Vec3>,
    weight: f32,
    rotation_weight: f32,
    pull: f32,
    priority: f32,
    /// Reach of the terminal limb sub-chain (used for stretch-based pelvis pull).
    limb_base: usize,
    limb_reach: f32,
    order: usize,
}

impl Rig {
    pub(super) fn solve_fbik(
        &self,
        out: &mut Pose,
        fbik: &Fbik,
        inverse: Mat4,
        stats: &mut PoseStats,
    ) {
        if !fbik.enabled || !(fbik.weight > 0.) || fbik.effectors.is_empty() || !inverse.is_finite() {
            return;
        }
        let Some(root_idx) = self
            .node_index(&fbik.root)
            .filter(|&i| self.nodes[i].matrix.is_none())
        else {
            stats.unresolved += fbik.effectors.len();
            return;
        };
        let inv_rot = inverse.to_scale_rotation_translation().1;

        // Index optional angular limits by rig node index.
        let mut limits: BTreeMap<usize, &BoneLimit> = BTreeMap::new();
        for lim in &fbik.limits {
            if let Some(i) = self.node_index(&lim.node) {
                limits.insert(i, lim);
            } else {
                stats.unresolved += 1;
            }
        }

        // Resolve every effector chain from tip up to `chain_root` (or `fbik.root`).
        let mut effectors = Vec::with_capacity(fbik.effectors.len());
        let mut touched = std::collections::BTreeSet::new();
        touched.insert(root_idx);
        for (order, eff) in fbik.effectors.iter().enumerate() {
            if !(eff.weight > 0.) && !(eff.rotation.is_some() && eff.rotation_weight > 0.) {
                continue;
            }
            let Some(end_idx) = self.node_index(&eff.node) else {
                stats.unresolved += 1;
                continue;
            };
            let stop_idx = match eff.chain_root.as_deref() {
                Some(name) => match self.node_index(name) {
                    Some(i) => i,
                    None => {
                        stats.unresolved += 1;
                        continue;
                    }
                },
                None => root_idx,
            };
            let mut chain = vec![end_idx];
            let mut cur = end_idx;
            let mut reached = cur == stop_idx;
            while !reached {
                let Some(p) = self.nodes[cur].parent else {
                    break;
                };
                chain.push(p);
                cur = p;
                if cur == stop_idx {
                    reached = true;
                }
            }
            if !reached || chain.len() < 2 || chain.iter().any(|&n| self.nodes[n].matrix.is_some()) {
                stats.unresolved += 1;
                continue;
            }
            chain.reverse(); // [chain_root .. end_idx]
            let target = inverse.transform_point3(Vec3::from_array(eff.target));
            if !target.is_finite() {
                stats.unresolved += 1;
                continue;
            }
            let pole = eff.pole.map(|p| inverse.transform_point3(Vec3::from_array(p)));
            let rotation = eff.rotation.map(|q| (inv_rot * Quat::from_array(q)).normalize());
            let limb_start = chain.len().saturating_sub(3);
            let limb_base = chain[limb_start];
            let mut limb_reach = 0f32;
            for pair in chain[limb_start..].windows(2) {
                let a = out.world[pair[0]].w_axis.truncate();
                let b = out.world[pair[1]].w_axis.truncate();
                limb_reach += a.distance(b);
            }
            for &n in &chain {
                touched.insert(n);
            }
            effectors.push(ResolvedEffector {
                chain,
                target,
                rotation,
                pole,
                weight: eff.weight,
                rotation_weight: eff.rotation_weight,
                pull: eff.pull,
                priority: eff.priority,
                limb_base,
                limb_reach,
                order,
            });
        }
        if effectors.is_empty() {
            return;
        }
        // Lower-priority effectors solve first; higher-priority effectors (e.g. planted feet)
        // solve last so they win shared ancestor joints deterministically.
        effectors.sort_by(|a, b| a.priority.total_cmp(&b.priority).then_with(|| a.order.cmp(&b.order)));

        // Snapshot untouched local poses so final `fbik.weight` blends smoothly.
        let saved: Vec<(usize, Local)> = touched.iter().map(|&i| (i, out.local[i])).collect();
        let root_parent = self.nodes[root_idx].parent;
        let root_pos0 = out.world[root_idx].w_axis.truncate();
        let root_rot0 = Quat::from_array(out.local[root_idx].rotation);
        let root_parent_inv = root_parent.map_or(Mat4::IDENTITY, |p| out.world[p].inverse());
        let root_parent_rot = root_parent.map_or(Quat::IDENTITY, |p| out.world[p].to_scale_rotation_translation().1);

        let damping = fbik.damping.clamp(0.05, 1.);

        for _iter in 0..fbik.iterations {
            // 1. Cohesive pelvis shift & twist across all active pulling effectors.
            if fbik.pelvis_shift > 0. || fbik.pelvis_twist > 0. {
                let root_pos = out.world[root_idx].w_axis.truncate();
                let mut shift_sum = Vec3::ZERO;
                let mut shift_w = 0f32;
                let mut torque_sum = Vec3::ZERO;
                let mut torque_w = 0f32;

                for eff in &effectors {
                    let w = eff.weight * eff.pull * eff.priority;
                    if !(w > 0.) {
                        continue;
                    }
                    let base_pos = out.world[eff.limb_base].w_axis.truncate();
                    let end_idx = *eff.chain.last().unwrap();
                    let end_pos = out.world[end_idx].w_axis.truncate();
                    let to_target = eff.target - base_pos;
                    let dist = to_target.length();
                    let stretch = if dist > eff.limb_reach * 0.99 && dist > 1e-6 {
                        to_target * (1. - (eff.limb_reach * 0.99) / dist)
                    } else {
                        Vec3::ZERO
                    };
                    let soft_pull = (eff.target - end_pos) * 0.35;
                    shift_sum += (stretch + soft_pull) * w;
                    shift_w += w;

                    let cur_rel = end_pos - root_pos;
                    let tgt_rel = eff.target - root_pos;
                    if cur_rel.length_squared() > 1e-6 && tgt_rel.length_squared() > 1e-6 {
                        let a = cur_rel.normalize();
                        let b = tgt_rel.normalize();
                        let cross = a.cross(b);
                        let sin_a = cross.length();
                        if sin_a > 1e-6 {
                            let angle = angle_from_dot(a.dot(b));
                            torque_sum += (cross / sin_a) * (angle * w);
                            torque_w += w;
                        }
                    }
                }

                let mut root_changed = false;
                if fbik.pelvis_shift > 0. && shift_w > 0. {
                    let step = (shift_sum / (shift_w + 0.5)) * (damping * 0.6);
                    let next_world = root_pos + step;
                    let offset = (next_world - root_pos0).clamp_length_max(fbik.pelvis_shift);
                    let clamped_world = root_pos0 + offset;
                    let local_pos = root_parent_inv.transform_point3(clamped_world);
                    if local_pos.is_finite() {
                        out.local[root_idx].translation = local_pos.to_array();
                        root_changed = true;
                    }
                }
                if fbik.pelvis_twist > 0. && torque_w > 0. {
                    let rot_vec = (torque_sum / (torque_w + 0.5)) * (damping * 0.35);
                    let angle = rot_vec.length();
                    if angle > 1e-6 {
                        let local_axis = (root_parent_rot.conjugate() * (rot_vec / angle)).normalize_or(Vec3::Y);
                        let cur_q = Quat::from_array(out.local[root_idx].rotation);
                        let cand = (quat_axis_angle(local_axis, angle) * cur_q).normalize();
                        // Clamp total pelvis rotation angle from initial root_rot0.
                        let mut rel = (root_rot0.conjugate() * cand).normalize();
                        if rel.w < 0. {
                            rel = -rel;
                        }
                        let sin_half = rel.xyz().length();
                        let total_angle = 2. * glam::Vec2::new(rel.w, sin_half).to_angle();
                        let clamped = if total_angle > fbik.pelvis_twist && sin_half > 1e-7 {
                            (root_rot0 * quat_axis_angle(rel.xyz() / sin_half, fbik.pelvis_twist)).normalize()
                        } else {
                            cand
                        };
                        let clamped = if let Some(lim) = limits.get(&root_idx) {
                            clamp_rotation_limits(
                                clamped,
                                Quat::from_array(self.nodes[root_idx].rest.rotation),
                                lim.swing,
                                lim.twist_axis,
                                lim.twist,
                                lim.hinge_axis,
                                lim.hinge,
                            )
                        } else {
                            clamped
                        };
                        out.local[root_idx].rotation = clamped.to_array();
                        root_changed = true;
                    }
                }
                if root_changed {
                    self.compose(out, root_idx);
                }
            }

            // 2. Damped CCD pass with angular limits & pole guidance for every effector.
            let mut max_err = 0f32;
            for eff in &effectors {
                let end_idx = *eff.chain.last().unwrap();
                if eff.weight > 0. {
                    // Optional pole alignment on the terminal limb triplet (shoulder->elbow->hand / hip->knee->foot).
                    if let Some(pole) = eff.pole
                        && eff.chain.len() >= 3
                    {
                        let n = eff.chain.len();
                        let base_i = eff.chain[n - 3];
                        let mid_i = eff.chain[n - 2];
                        let a = out.world[base_i].w_axis.truncate();
                        let b = out.world[mid_i].w_axis.truncate();
                        let c = out.world[end_idx].w_axis.truncate();
                        if let Some(axis) = (c - a).try_normalize() {
                            let cur_dir = ((b - a) - axis * (b - a).dot(axis)).try_normalize();
                            let want_dir = ((pole - a) - axis * (pole - a).dot(axis)).try_normalize();
                            if let (Some(u), Some(v)) = (cur_dir, want_dir) {
                                let angle = angle_from_dot(u.dot(v));
                                let sign = if u.cross(v).dot(axis) < 0. { -1. } else { 1. };
                                let step_angle = sign * angle * damping * 0.5 * eff.weight;
                                if step_angle.abs() > 1e-5 {
                                    let p_rot = self.nodes[base_i]
                                        .parent
                                        .map_or(Quat::IDENTITY, |p| out.world[p].to_scale_rotation_translation().1);
                                    let local_axis = (p_rot.conjugate() * axis).normalize_or(Vec3::Y);
                                    let cur_q = Quat::from_array(out.local[base_i].rotation);
                                    let mut next_q = (quat_axis_angle(local_axis, step_angle) * cur_q).normalize();
                                    if let Some(lim) = limits.get(&base_i) {
                                        next_q = clamp_rotation_limits(
                                            next_q,
                                            Quat::from_array(self.nodes[base_i].rest.rotation),
                                            lim.swing,
                                            lim.twist_axis,
                                            lim.twist,
                                            lim.hinge_axis,
                                            lim.hinge,
                                        );
                                    }
                                    out.local[base_i].rotation = next_q.to_array();
                                    self.compose(out, base_i);
                                }
                            }
                        }
                    }

                    // Tip-to-base damped CCD with exact bone-length preservation and angular limits.
                    for &joint_i in eff.chain[..eff.chain.len() - 1].iter().rev() {
                        let pivot = out.world[joint_i].w_axis.truncate();
                        let tip = out.world[end_idx].w_axis.truncate();
                        let (Some(from_dir), Some(to_dir)) = (
                            (tip - pivot).try_normalize(),
                            (eff.target - pivot).try_normalize(),
                        ) else {
                            continue;
                        };
                        let angle = angle_from_dot(from_dir.dot(to_dir));
                        if angle < 1e-6 {
                            continue;
                        }
                        let stiffness = limits.get(&joint_i).map_or(0., |l| l.stiffness);
                        let factor = (damping * (1. - stiffness) * eff.weight).clamp(0., 1.);
                        if !(factor > 0.) {
                            continue;
                        }
                        let cross = from_dir.cross(to_dir);
                        let world_axis = cross
                            .try_normalize()
                            .unwrap_or_else(|| from_dir.any_orthonormal_vector());
                        let parent_rot = self.nodes[joint_i]
                            .parent
                            .map_or(Quat::IDENTITY, |p| out.world[p].to_scale_rotation_translation().1);
                        let local_axis = (parent_rot.conjugate() * world_axis).normalize_or(Vec3::Y);
                        let cur_q = Quat::from_array(out.local[joint_i].rotation);
                        let mut next_q = (quat_axis_angle(local_axis, angle * factor) * cur_q).normalize();
                        if let Some(lim) = limits.get(&joint_i) {
                            next_q = clamp_rotation_limits(
                                next_q,
                                Quat::from_array(self.nodes[joint_i].rest.rotation),
                                lim.swing,
                                lim.twist_axis,
                                lim.twist,
                                lim.hinge_axis,
                                lim.hinge,
                            );
                        }
                        out.local[joint_i].rotation = next_q.to_array();
                        self.compose(out, joint_i);
                    }
                    let err = out.world[end_idx].w_axis.truncate().distance(eff.target) * eff.weight;
                    max_err = max_err.max(err);
                }

                // Optional end-effector orientation goal.
                if let Some(want_rot) = eff.rotation
                    && eff.rotation_weight > 0.
                {
                    let parent_rot = self.nodes[end_idx]
                        .parent
                        .map_or(Quat::IDENTITY, |p| out.world[p].to_scale_rotation_translation().1);
                    let want_local = (parent_rot.conjugate() * want_rot).normalize();
                    let cur_q = Quat::from_array(out.local[end_idx].rotation);
                    let mut next_q = cur_q.slerp(want_local, eff.rotation_weight * damping).normalize();
                    if let Some(lim) = limits.get(&end_idx) {
                        next_q = clamp_rotation_limits(
                            next_q,
                            Quat::from_array(self.nodes[end_idx].rest.rotation),
                            lim.swing,
                            lim.twist_axis,
                            lim.twist,
                            lim.hinge_axis,
                            lim.hinge,
                        );
                    }
                    out.local[end_idx].rotation = next_q.to_array();
                    self.compose(out, end_idx);
                }
            }

            if max_err <= fbik.tolerance {
                break;
            }
        }

        // 3. Final weight blend against saved pre-FBIK pose.
        if fbik.weight < 1. {
            let mut min_node = self.nodes.len();
            for (i, before) in saved {
                out.local[i] = before.mix(out.local[i], fbik.weight);
                min_node = min_node.min(i);
            }
            if min_node < self.nodes.len() {
                self.compose(out, min_node);
            }
        }
        stats.fbik += effectors.len();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::visual::{Animation, BoneLimit, Fbik, FbikEffector};

    /// Humanoid mini-rig: pelvis -> spine -> left/right arms & legs.
    fn biped_rig() -> Rig {
        let node = |name: &str, parent, t: [f32; 3]| Node {
            name: name.into(),
            parent,
            rest: Local { translation: t, ..Default::default() },
            matrix: None,
        };
        Rig {
            nodes: vec![
                node("pelvis", None, [0., 1.0, 0.]),        // 0
                node("spine", Some(0), [0., 0.4, 0.]),      // 1
                node("arm_l", Some(1), [0.2, 0.0, 0.]),     // 2
                node("forearm_l", Some(2), [0.3, 0.0, 0.]), // 3
                node("hand_l", Some(3), [0.3, 0.0, 0.]),    // 4
                node("arm_r", Some(1), [-0.2, 0.0, 0.]),    // 5
                node("forearm_r", Some(5), [-0.3, 0.0, 0.]),// 6
                node("hand_r", Some(6), [-0.3, 0.0, 0.]),   // 7
                node("thigh_l", Some(0), [0.1, -0.1, 0.]),  // 8
                node("shin_l", Some(8), [0.0, -0.45, 0.]),  // 9
                node("foot_l", Some(9), [0.0, -0.45, 0.]),  // 10
            ],
            ..Default::default()
        }
    }

    #[test]
    fn multi_effector_fbik_reaches_two_handed_grip_with_pelvis_shift_and_limits() {
        let rig = biped_rig();
        // Both hands reach forward-right (+Z, +X) to hold a rifle, while left foot stays planted.
        let left_grip = [0.25, 1.35, 0.72];
        let right_grip = [0.15, 1.35, 0.58];
        let foot_anchor = [0.1, 0.0, 0.0];
        let fbik = Fbik {
            root: "pelvis".into(),
            iterations: 20,
            damping: 0.75,
            pelvis_shift: 0.35,
            pelvis_twist: 0.5,
            effectors: vec![
                FbikEffector {
                    node: "hand_l".into(),
                    chain_root: Some("spine".into()),
                    target: left_grip,
                    pole: Some([0.5, 1.1, 0.2]),
                    pull: 1.0,
                    priority: 1.0,
                    ..Default::default()
                },
                FbikEffector {
                    node: "hand_r".into(),
                    chain_root: Some("spine".into()),
                    target: right_grip,
                    pole: Some([-0.4, 1.1, 0.2]),
                    pull: 1.0,
                    priority: 1.0,
                    ..Default::default()
                },
                FbikEffector {
                    node: "foot_l".into(),
                    chain_root: Some("pelvis".into()),
                    target: foot_anchor,
                    pole: Some([0.1, 0.5, 0.5]),
                    pull: 0.5,
                    priority: 2.0,
                    ..Default::default()
                },
            ],
            limits: vec![
                BoneLimit {
                    node: "spine".into(),
                    swing: Some(0.45),
                    twist_axis: Some([0., 1., 0.]),
                    twist: Some([-0.4, 0.4]),
                    stiffness: 0.3,
                    ..Default::default()
                },
                BoneLimit {
                    node: "forearm_l".into(),
                    hinge_axis: Some([0., 1., 0.]),
                    hinge: Some([-2.2, 0.05]),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let anim = Animation {
            fbik: Some(Box::new(fbik)),
            ..Default::default()
        };
        let mut pose = Pose::default();
        let stats = rig.controlled(
            &[],
            Playback {
                clip: None,
                seconds: 0.,
                speed: 1.,
                looping: true,
                animation: Some(&anim),
                model: Mat4::IDENTITY,
            },
            &mut pose,
        );
        assert_eq!(stats.fbik, 3);
        let pos = |i: usize| pose.world[i].w_axis.truncate();
        // Pelvis shifted toward the forward reach, stayed within pelvis_shift = 0.35 m.
        let pelvis_shift = pos(0).distance(Vec3::new(0., 1., 0.));
        assert!(pelvis_shift > 0.01 && pelvis_shift <= 0.3501, "pelvis shift {pelvis_shift}");
        // Both hands converged close to their grip targets and left foot stayed planted.
        assert!(pos(4).distance(Vec3::from_array(left_grip)) < 0.05, "hand_l err {}", pos(4).distance(Vec3::from_array(left_grip)));
        assert!(pos(7).distance(Vec3::from_array(right_grip)) < 0.05, "hand_r err {}", pos(7).distance(Vec3::from_array(right_grip)));
        assert!(pos(10).distance(Vec3::from_array(foot_anchor)) < 0.04, "foot_l err {}", pos(10).distance(Vec3::from_array(foot_anchor)));
        // Bone lengths are preserved exactly!
        assert!((pos(2).distance(pos(3)) - 0.3).abs() < 1e-5);
        assert!((pos(3).distance(pos(4)) - 0.3).abs() < 1e-5);
        assert!((pos(8).distance(pos(9)) - 0.45).abs() < 1e-5);
        // Spine angular limit respected!
        let spine_angle = Quat::IDENTITY.angle_between(Quat::from_array(pose.local[1].rotation));
        assert!(spine_angle <= 0.65, "spine rotated {spine_angle}");
    }
}
