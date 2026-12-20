//! Declarative post-pose rig constraints (`aim`, `parentSpace`, `twist`,
//! `copyTransform`, `clamp`) evaluated deterministically in declared order.
//!
//! PsychoEngine's lightweight, agent-readable Control Rig equivalent without a
//! visual node VM. Uses only portable `glam` / libm trig for bit-identical
//! native and WebAssembly evaluation.
use super::fbik::clamp_rotation_limits;
use super::inertialize::quat_axis_angle;
use super::*;
use crate::visual::{Constraint, ConstraintSpace, ConstraintTarget};

impl Rig {
    pub(super) fn apply_constraints(
        &self,
        out: &mut Pose,
        constraints: &[Constraint],
        inverse: Mat4,
        stats: &mut PoseStats,
    ) {
        if constraints.is_empty() || !inverse.is_finite() {
            return;
        }
        for constraint in constraints {
            let ok = match constraint {
                Constraint::Aim { node, target, axis, up_axis, world_up, limit, weight } => {
                    if !(*weight > 0.) {
                        continue;
                    }
                    self.constraint_aim(out, inverse, node, target, *axis, *up_axis, *world_up, *limit, *weight)
                }
                Constraint::ParentSpace {
                    node,
                    parent,
                    offset_translation,
                    offset_rotation,
                    translate,
                    rotate,
                    scale,
                    weight,
                } => {
                    if !(*weight > 0.) {
                        continue;
                    }
                    self.constraint_parent_space(
                        out,
                        inverse,
                        node,
                        parent,
                        *offset_translation,
                        *offset_rotation,
                        *translate,
                        *rotate,
                        *scale,
                        *weight,
                    )
                }
                Constraint::Twist { node, source, axis, factor, additive, weight } => {
                    if !(*weight > 0.) {
                        continue;
                    }
                    self.constraint_twist(out, node, source, *axis, *factor, *additive, *weight)
                }
                Constraint::CopyTransform {
                    node,
                    source,
                    space,
                    translate,
                    rotate,
                    scale,
                    additive,
                    weight,
                } => {
                    if !(*weight > 0.) {
                        continue;
                    }
                    self.constraint_copy_transform(
                        out,
                        node,
                        source,
                        *space,
                        *translate,
                        *rotate,
                        *scale,
                        *additive,
                        *weight,
                    )
                }
                Constraint::Clamp {
                    node,
                    min_translation,
                    max_translation,
                    min_scale,
                    max_scale,
                    max_swing,
                    twist_axis,
                    twist,
                    weight,
                } => {
                    if !(*weight > 0.) {
                        continue;
                    }
                    self.constraint_clamp(
                        out,
                        node,
                        *min_translation,
                        *max_translation,
                        *min_scale,
                        *max_scale,
                        *max_swing,
                        *twist_axis,
                        *twist,
                        *weight,
                    )
                }
            };
            if ok {
                stats.constraints += 1;
            } else {
                stats.unresolved += 1;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn constraint_aim(
        &self,
        out: &mut Pose,
        inverse: Mat4,
        node: &str,
        target: &ConstraintTarget,
        axis: [f32; 3],
        up_axis: Option<[f32; 3]>,
        world_up: Option<[f32; 3]>,
        limit: f32,
        weight: f32,
    ) -> bool {
        let Some(i) = self.node_index(node).filter(|&i| self.nodes[i].matrix.is_none()) else {
            return false;
        };
        let target_rig = match target {
            ConstraintTarget::Point(p) => inverse.transform_point3(Vec3::from_array(*p)),
            ConstraintTarget::Node { node: tnode, offset } => {
                let Some(ti) = self.node_index(tnode) else {
                    return false;
                };
                out.world[ti].transform_point3(Vec3::from_array(*offset))
            }
        };
        if !target_rig.is_finite() {
            return false;
        }
        let parent_m = self.nodes[i].parent.map_or(Mat4::IDENTITY, |p| out.world[p]);
        let parent_inv = parent_m.inverse();
        let to = parent_inv.transform_point3(target_rig) - Vec3::from_array(out.local[i].translation);
        let q = Quat::from_array(out.local[i].rotation);
        let from = q * (Vec3::from_array(out.local[i].scale) * Vec3::from_array(axis));
        let (Some(from_n), Some(to_n)) = (from.try_normalize(), to.try_normalize()) else {
            return false;
        };
        let swing = Quat::from_rotation_arc(from_n, to_n);
        let mut target_q = (swing * q).normalize();

        // Optional up-vector stabilization (roll alignment around the aim axis).
        if let Some(up_local) = up_axis.and_then(|u| Vec3::from_array(u).try_normalize()) {
            let ref_up_world = Vec3::from_array(world_up.unwrap_or([0., 1., 0.])).normalize_or(Vec3::Y);
            let ref_up_parent = parent_inv
                .transform_vector3(inverse.transform_vector3(ref_up_world))
                .try_normalize();
            let cur_up = target_q * up_local;
            if let (Some(want_up), Some(cur_proj)) = (
                ref_up_parent.and_then(|u| (u - to_n * u.dot(to_n)).try_normalize()),
                (cur_up - to_n * cur_up.dot(to_n)).try_normalize(),
            ) {
                let roll_angle = angle_from_dot(cur_proj.dot(want_up));
                let sign = if cur_proj.cross(want_up).dot(to_n) < 0. { -1. } else { 1. };
                target_q = (quat_axis_angle(to_n, sign * roll_angle) * target_q).normalize();
            }
        }

        let mut delta = (target_q * q.conjugate()).normalize();
        if delta.w < 0. {
            delta = -delta;
        }
        let sin_half = delta.xyz().length();
        let total_angle = 2. * glam::Vec2::new(delta.w, sin_half).to_angle();
        if total_angle > 1e-6 {
            let fraction = weight * (limit / total_angle).min(1.);
            let applied = if sin_half > 1e-7 {
                quat_axis_angle(delta.xyz() / sin_half, total_angle * fraction)
            } else {
                Quat::IDENTITY
            };
            out.local[i].rotation = (applied * q).normalize().to_array();
            self.compose(out, i);
        }
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn constraint_parent_space(
        &self,
        out: &mut Pose,
        inverse: Mat4,
        node: &str,
        parent: &str,
        offset_t: [f32; 3],
        offset_r: [f32; 4],
        do_t: bool,
        do_r: bool,
        do_s: bool,
        weight: f32,
    ) -> bool {
        let Some(i) = self.node_index(node).filter(|&i| self.nodes[i].matrix.is_none()) else {
            return false;
        };
        let driver_world = if parent == "@world" {
            inverse
        } else {
            let Some(pi) = self.node_index(parent) else {
                return false;
            };
            out.world[pi]
        };
        let offset = Mat4::from_rotation_translation(
            Quat::from_array(offset_r).normalize(),
            Vec3::from_array(offset_t),
        );
        let desired_model = driver_world * offset;
        let actual_parent = self.nodes[i].parent.map_or(Mat4::IDENTITY, |p| out.world[p]);
        let local_m = actual_parent.inverse() * desired_model;
        if !local_m.is_finite() {
            return false;
        }
        let (s, r, t) = local_m.to_scale_rotation_translation();
        if !r.is_finite() || !t.is_finite() || !s.is_finite() {
            return false;
        }
        let dst = &mut out.local[i];
        if do_t {
            dst.translation = Vec3::from_array(dst.translation).lerp(t, weight).to_array();
        }
        if do_r {
            dst.rotation = Quat::from_array(dst.rotation)
                .slerp(r.normalize(), weight)
                .normalize()
                .to_array();
        }
        if do_s {
            dst.scale = Vec3::from_array(dst.scale).lerp(s, weight).to_array();
        }
        self.compose(out, i);
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn constraint_twist(
        &self,
        out: &mut Pose,
        node: &str,
        source: &str,
        axis: [f32; 3],
        factor: f32,
        additive: bool,
        weight: f32,
    ) -> bool {
        let (Some(i), Some(si)) = (
            self.node_index(node).filter(|&i| self.nodes[i].matrix.is_none()),
            self.node_index(source),
        ) else {
            return false;
        };
        let Some(axis) = Vec3::from_array(axis).try_normalize() else {
            return false;
        };
        let src_rest = Quat::from_array(self.nodes[si].rest.rotation);
        let src_cur = Quat::from_array(out.local[si].rotation);
        let mut delta = (src_rest.conjugate() * src_cur).normalize();
        if delta.w < 0. {
            delta = -delta;
        }
        let twist_angle = 2. * glam::Vec2::new(delta.w, delta.xyz().dot(axis)).to_angle();
        let twist_q = quat_axis_angle(axis, twist_angle * factor);
        let cur = Quat::from_array(out.local[i].rotation);
        let base = if additive {
            cur
        } else {
            Quat::from_array(self.nodes[i].rest.rotation)
        };
        let target = (base * twist_q).normalize();
        out.local[i].rotation = cur.slerp(target, weight).normalize().to_array();
        self.compose(out, i);
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn constraint_copy_transform(
        &self,
        out: &mut Pose,
        node: &str,
        source: &str,
        space: ConstraintSpace,
        do_t: bool,
        do_r: bool,
        do_s: bool,
        additive: bool,
        weight: f32,
    ) -> bool {
        let (Some(i), Some(si)) = (
            self.node_index(node).filter(|&i| self.nodes[i].matrix.is_none()),
            self.node_index(source),
        ) else {
            return false;
        };
        let (src_s, src_r, src_t) = match space {
            ConstraintSpace::Local => (
                Vec3::from_array(out.local[si].scale),
                Quat::from_array(out.local[si].rotation),
                Vec3::from_array(out.local[si].translation),
            ),
            ConstraintSpace::Model => {
                let parent = self.nodes[i].parent.map_or(Mat4::IDENTITY, |p| out.world[p]);
                let m = parent.inverse() * out.world[si];
                if !m.is_finite() {
                    return false;
                }
                let (s, r, t) = m.to_scale_rotation_translation();
                (s, r.normalize(), t)
            }
        };
        let rest_src = self.nodes[si].rest;
        let dst = &mut out.local[i];
        if do_t {
            let cur = Vec3::from_array(dst.translation);
            let want = if additive && space == ConstraintSpace::Local {
                cur + (src_t - Vec3::from_array(rest_src.translation))
            } else if additive {
                cur + src_t
            } else {
                src_t
            };
            dst.translation = cur.lerp(want, weight).to_array();
        }
        if do_r {
            let cur = Quat::from_array(dst.rotation);
            let want = if additive && space == ConstraintSpace::Local {
                (cur * Quat::from_array(rest_src.rotation).conjugate() * src_r).normalize()
            } else if additive {
                (src_r * cur).normalize()
            } else {
                src_r
            };
            dst.rotation = cur.slerp(want, weight).normalize().to_array();
        }
        if do_s {
            let cur = Vec3::from_array(dst.scale);
            let want = if additive && space == ConstraintSpace::Local {
                let rs = Vec3::from_array(rest_src.scale);
                Vec3::new(
                    if rs.x.abs() > 1e-8 { cur.x * src_s.x / rs.x } else { cur.x },
                    if rs.y.abs() > 1e-8 { cur.y * src_s.y / rs.y } else { cur.y },
                    if rs.z.abs() > 1e-8 { cur.z * src_s.z / rs.z } else { cur.z },
                )
            } else if additive {
                cur * src_s
            } else {
                src_s
            };
            dst.scale = cur.lerp(want, weight).to_array();
        }
        self.compose(out, i);
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn constraint_clamp(
        &self,
        out: &mut Pose,
        node: &str,
        min_t: Option<[f32; 3]>,
        max_t: Option<[f32; 3]>,
        min_s: Option<[f32; 3]>,
        max_s: Option<[f32; 3]>,
        max_swing: Option<f32>,
        twist_axis: Option<[f32; 3]>,
        twist: Option<[f32; 2]>,
        weight: f32,
    ) -> bool {
        let Some(i) = self.node_index(node).filter(|&i| self.nodes[i].matrix.is_none()) else {
            return false;
        };
        let cur = out.local[i];
        let mut clamped = cur;
        for k in 0..3 {
            if let Some(lo) = min_t {
                clamped.translation[k] = clamped.translation[k].max(lo[k]);
            }
            if let Some(hi) = max_t {
                clamped.translation[k] = clamped.translation[k].min(hi[k]);
            }
            if let Some(lo) = min_s {
                clamped.scale[k] = clamped.scale[k].max(lo[k]);
            }
            if let Some(hi) = max_s {
                clamped.scale[k] = clamped.scale[k].min(hi[k]);
            }
        }
        if max_swing.is_some() || twist.is_some() {
            let q = clamp_rotation_limits(
                Quat::from_array(cur.rotation),
                Quat::from_array(self.nodes[i].rest.rotation),
                max_swing,
                twist_axis,
                twist,
                None,
                None,
            );
            clamped.rotation = q.to_array();
        }
        out.local[i] = cur.mix(clamped, weight);
        self.compose(out, i);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::visual::{Animation, Constraint, ConstraintSpace, ConstraintTarget};
    use std::f32::consts::{FRAC_PI_2, FRAC_PI_4};

    fn test_rig() -> Rig {
        let node = |name: &str, parent, t: [f32; 3]| Node {
            name: name.into(),
            parent,
            rest: Local { translation: t, ..Default::default() },
            matrix: None,
        };
        Rig {
            nodes: vec![
                node("root", None, [0., 0., 0.]),        // 0
                node("head", Some(0), [0., 1.6, 0.]),    // 1
                node("forearm", Some(0), [0.4, 1.2, 0.]),// 2
                node("twist", Some(2), [0.15, 0., 0.]),  // 3
                node("hand", Some(2), [0.3, 0., 0.]),    // 4
                node("prop", Some(0), [0., 0.5, 0.]),    // 5
                node("mirror", Some(0), [-0.4, 1.2, 0.]),// 6
            ],
            clips: vec![Clip {
                name: "pose".into(),
                length: 1.,
                channels: vec![
                    Channel { node: 4, path: Path::Rotation, curve: Curve::Step, first: 0, count: 1 },
                    Channel { node: 6, path: Path::Translation, curve: Curve::Step, first: 1, count: 1 },
                ],
            }],
            ..Default::default()
        }
    }

    #[test]
    fn all_five_post_pose_constraints_evaluate_deterministically_in_stack_order() {
        let rig = test_rig();
        let keys = vec![
            Key { time: 0., value: Quat::from_rotation_x(FRAC_PI_2).to_array() },
            Key { time: 0., value: [-2.0, 5.0, 0.0, 0.0] },
        ];
        let anim = Animation {
            constraints: vec![
                // 1. Aim head (+Z) toward world target +X with up stabilization.
                Constraint::Aim {
                    node: "head".into(),
                    target: ConstraintTarget::Point([5., 1.6, 0.]),
                    axis: [0., 0., 1.],
                    up_axis: Some([0., 1., 0.]),
                    world_up: Some([0., 1., 0.]),
                    limit: PI,
                    weight: 1.,
                },
                // 2. Twist bone receives 50% of hand's X-axis twist.
                Constraint::Twist {
                    node: "twist".into(),
                    source: "hand".into(),
                    axis: [1., 0., 0.],
                    factor: 0.5,
                    additive: false,
                    weight: 1.,
                },
                // 3. ParentSpace attaches prop to hand with local offset [0, 0.1, 0].
                Constraint::ParentSpace {
                    node: "prop".into(),
                    parent: "hand".into(),
                    offset_translation: [0., 0.1, 0.],
                    offset_rotation: [0., 0., 0., 1.],
                    translate: true,
                    rotate: true,
                    scale: false,
                    weight: 1.,
                },
                // 4. CopyTransform copies twist rotation to mirror in local space.
                Constraint::CopyTransform {
                    node: "mirror".into(),
                    source: "twist".into(),
                    space: ConstraintSpace::Local,
                    translate: false,
                    rotate: true,
                    scale: false,
                    additive: false,
                    weight: 1.,
                },
                // 5. Clamp mirror translation to [-1..1, 0..2, -1..1] and twist angle <= PI/6.
                Constraint::Clamp {
                    node: "mirror".into(),
                    min_translation: Some([-1., 0., -1.]),
                    max_translation: Some([1., 2., 1.]),
                    min_scale: None,
                    max_scale: None,
                    max_swing: None,
                    twist_axis: Some([1., 0., 0.]),
                    twist: Some([-0.5, 0.5]),
                    weight: 1.,
                },
            ],
            ..Default::default()
        };
        let mut pose = Pose::default();
        let stats = rig.controlled(
            &keys,
            Playback {
                clip: Some(0),
                seconds: 0.,
                speed: 1.,
                looping: true,
                animation: Some(&anim),
                model: Mat4::IDENTITY,
            },
            &mut pose,
        );
        assert_eq!((stats.constraints, stats.unresolved), (5, 0));
        // Head +Z now points along +X, +Y remains +Y.
        let head_fwd = pose.world[1].transform_vector3(Vec3::Z).normalize();
        let head_up = pose.world[1].transform_vector3(Vec3::Y).normalize();
        assert!(head_fwd.distance(Vec3::X) < 1e-5, "{head_fwd}");
        assert!(head_up.distance(Vec3::Y) < 1e-5, "{head_up}");
        // Twist bone rotated by 0.5 * FRAC_PI_2 = FRAC_PI_4 around X.
        let twist_q = Quat::from_array(pose.local[3].rotation);
        assert!(twist_q.angle_between(Quat::from_rotation_x(FRAC_PI_4)) < 1e-5);
        // Prop sits at hand world transform * [0, 0.1, 0].
        let want_prop = pose.world[4].transform_point3(Vec3::new(0., 0.1, 0.));
        assert!(pose.world[5].w_axis.truncate().distance(want_prop) < 1e-5);
        // Mirror translation clamped from [-2, 5, 0] to [-1, 2, 0] and rotation clamped from PI/4 (~0.785) to 0.5 rad!
        assert_eq!(pose.local[6].translation, [-1., 2., 0.]);
        let mirror_q = Quat::from_array(pose.local[6].rotation);
        assert!(mirror_q.angle_between(Quat::from_rotation_x(0.5)) < 1e-5);
    }
}
