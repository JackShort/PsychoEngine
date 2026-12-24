//! Physical reactions & active ragdoll puppet controller (`Puppet` + `Drive`).
//!
//! Drives core dynamic bodies directly via `world::Physics::apply` (PD springs, momentum
//! handoff impulses, passive parent-relative angular cone reactions), evaluates recovery
//! clearance via `PhysicsQuery::Ray` + `PhysicsQuery::Overlap`, and projects rigid body
//! poses cleanly into solved rig joints during `Animation`.

use crate::bindings::{ActorJointCache, driving_pose};
use crate::math::{
    ActorPose, FORWARD, IDENTITY, UP, V3, actor_pose, add, clamp_swing_quat, cross, dot,
    length, lerp, limited, normalized, qinv, qmix, qmul, rot, row, saturate, scale,
    signed_angle_2d, smooth, sub, turn, turn_vector, xyz,
};
use crate::schema::{
    DriveComponent, MAX_PUPPET_BODIES, MAX_RIG_JOINTS, PostureComponent, PuppetComponent,
    RigComponent,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use world::arcade::Presentation;
use world::physics::{
    BodyAction, BodyKind, GROUND_ID, Physics, PhysicsQuery, QueryFilter, Shape,
};
use world::{Result, Terrain};

fn body_inertia_world(physics: &Physics, id: &str, v: V3) -> V3 {
    let Some(body) = physics.body(id) else {
        return v;
    };
    let Some(pose) = physics.pose(id) else {
        return v;
    };
    let principal = body.principal_inertia();
    let local = rot(qinv(pose.rotation), v);
    rot(
        pose.rotation,
        std::array::from_fn(|k| principal[k] * local[k]),
    )
}

fn validate_puppet_bodies(
    puppet_id: &str,
    puppet: &PuppetComponent,
    drives: &BTreeMap<String, DriveComponent>,
    physics: &Physics,
    poses: &BTreeMap<String, Presentation>,
) -> bool {
    let n = puppet.count as usize;
    if n == 0
        || n > MAX_PUPPET_BODIES
        || puppet.bodies.len() < n
        || puppet.root as usize >= n
        || actor_pose(puppet_id, physics, poses).is_none()
    {
        return false;
    }
    for i in 0..n {
        let Some(body_id) = puppet.bodies[i].as_deref().filter(|s| !s.is_empty()) else {
            return false;
        };
        if puppet.bodies[..i]
            .iter()
            .any(|prev| prev.as_deref() == Some(body_id))
        {
            return false;
        }
        if drives
            .get(body_id)
            .and_then(|d| d.puppet.as_deref())
            != Some(puppet_id)
        {
            return false;
        }
        let Some(body) = physics.body(body_id) else {
            return false;
        };
        let Some(pose) = physics.pose(body_id) else {
            return false;
        };
        if body.kind != BodyKind::Dynamic || !pose.enabled {
            return false;
        }
    }
    true
}

#[allow(clippy::too_many_arguments)]
fn drive_body(
    puppet_id: &str,
    puppet: &PuppetComponent,
    body_id: &str,
    frame: ActorPose,
    tick: u32,
    weight: f32,
    entry: bool,
    dt: f32,
    drives: &mut BTreeMap<String, DriveComponent>,
    rigs: &BTreeMap<String, RigComponent>,
    postures: &BTreeMap<String, PostureComponent>,
    pose_cache: &BTreeMap<String, ActorJointCache>,
    physics: &mut Physics,
    poses: &BTreeMap<String, Presentation>,
) -> Result<()> {
    let drv_snapshot = drives
        .get(body_id)
        .ok_or_else(|| format!("Drive {body_id}: missing Drive component"))?
        .clone();
    let body_mass = physics
        .body(body_id)
        .ok_or_else(|| format!("Drive {body_id}: missing physics Body"))?
        .mass;
    let body_pose = physics
        .pose(body_id)
        .ok_or_else(|| format!("Drive {body_id}: missing physics Pose"))?
        .clone();

    let (end, target) = if drv_snapshot.follow_base {
        let Some((pos, q)) = driving_pose(
            puppet_id,
            drv_snapshot.joint as usize,
            rigs,
            postures,
            pose_cache,
            physics,
            poses,
        ) else {
            return Err(format!(
                "Drive {body_id}: followBase failed to sample joint {}",
                drv_snapshot.joint
            ));
        };
        let r = qmul(q, qinv(drv_snapshot.joint_rotation));
        (sub(pos, rot(r, drv_snapshot.offset)), r)
    } else {
        (
            frame.world_point(drv_snapshot.point),
            qmul(frame.rotation.to_array(), drv_snapshot.orientation),
        )
    };

    // Passive cone around the parent-space neutral orientation.
    let mut reaction = [0.0; 3];
    let mut violation = 0.0f32;
    if let Some(rel_id) = drv_snapshot.relative_to.as_deref().filter(|s| !s.is_empty()) {
        if rel_id == body_id
            || drives.get(rel_id).and_then(|d| d.puppet.as_deref()) != Some(puppet_id)
        {
            return Err(format!("Drive {body_id}: invalid relativeTo {rel_id}"));
        }
        let parent_pose = physics
            .pose(rel_id)
            .ok_or_else(|| format!("Drive {body_id}: missing parent body {rel_id}"))?
            .clone();
        let desired = qmul(parent_pose.rotation, drv_snapshot.rest);
        let q = qmul(body_pose.rotation, qinv(desired));
        let axis = scale(xyz(q), if q[3] < 0.0 { -1.0 } else { 1.0 });
        let [cone, k, c, bound] = drv_snapshot.cone;
        let angle = 2.0 * signed_angle_2d([0.0, 1.0], [length(axis), q[3].abs()]).abs();
        violation = (angle - cone).max(0.0);
        if violation > 0.0 && bound > 0.0 {
            let spin = sub(body_pose.angular_velocity, parent_pose.angular_velocity);
            let u = normalized(axis, UP);
            let torque_mag = (violation * k + c * dot(spin, u)).max(0.0);
            reaction = limited(body_inertia_world(physics, body_id, scale(u, -torque_mag)), bound);
            let _ = physics.apply(body_id, BodyAction::Torque(reaction));
            let _ = physics.apply(rel_id, BodyAction::Torque(scale(reaction, -1.0)));
        }
    }

    let [k, c, twist, brake] = drv_snapshot.stiffness;
    let [force_limit, torque_limit, v_max, w_max] = drv_snapshot.clamp;
    let v = if drv_snapshot.ready {
        scale(sub(end, drv_snapshot.animated), 1.0 / dt)
    } else {
        [0.0; 3]
    };
    let w = if drv_snapshot.ready {
        scale(turn_vector(drv_snapshot.previous, target), 1.0 / dt)
    } else {
        [0.0; 3]
    };
    let mut velocity = body_pose.velocity;
    let mut spin = body_pose.angular_velocity;
    let mut handoff = drv_snapshot.handoff;
    let mut handoff_spin = drv_snapshot.spin;
    if entry {
        let travel = add(
            puppet.linear,
            cross(puppet.angular, sub(end, frame.translation.to_array())),
        );
        velocity = limited(add(v, travel), v_max);
        spin = limited(add(w, puppet.angular), w_max);
        let lin_imp = scale(sub(velocity, body_pose.velocity), body_mass);
        let ang_imp = body_inertia_world(physics, body_id, sub(spin, body_pose.angular_velocity));
        let _ = physics.apply(body_id, BodyAction::Impulse(lin_imp));
        let _ = physics.apply(body_id, BodyAction::AngularImpulse(ang_imp));
        handoff = velocity;
        handoff_spin = spin;
    }

    let gain = 1.0 - weight;
    let f = scale(
        add(
            scale(sub(end, body_pose.translation), k),
            scale(sub(v, velocity), c),
        ),
        body_mass * gain,
    );
    let r = scale(
        add(
            scale(turn_vector(body_pose.rotation, target), twist),
            scale(sub(w, spin), brake),
        ),
        gain,
    );
    let force = limited(f, force_limit);
    let torque = limited(body_inertia_world(physics, body_id, r), torque_limit);
    if gain > 0.0 {
        let _ = physics.apply(body_id, BodyAction::Force(force));
        let _ = physics.apply(body_id, BodyAction::Torque(torque));
    }

    if let Some(drv) = drives.get_mut(body_id) {
        drv.reaction = reaction;
        drv.violation = violation;
        drv.handoff = handoff;
        drv.spin = handoff_spin;
        drv.force = force;
        drv.torque = torque;
        drv.weight = weight;
        drv.animated = end;
        drv.previous = target;
        drv.ready = true;
        drv.source_tick = tick;
    }
    Ok(())
}

fn clearance_check(
    puppet: &mut PuppetComponent,
    root_body_id: &str,
    physics: &Physics,
    terrain: &Terrain,
) -> u32 {
    let Some(body_pose) = physics.pose(root_body_id) else {
        return 1;
    };
    let [radius, half, raise] = puppet.clearance;
    let layer = puppet.world_mask;
    let ray = PhysicsQuery::Ray {
        origin: add(body_pose.translation, [0.0, 0.18, 0.0]),
        direction: [0.0, -1.0, 0.0],
        distance: raise + 1.55,
        filter: QueryFilter {
            layer: u32::MAX,
            mask: layer,
            ignore: Some(root_body_id.to_owned()),
            sensors: false,
            terrain: true,
            limit: 2,
            hit_regions: false,
            subtick: None,
        },
    };
    let Ok(hits) = physics.query(terrain, &ray) else {
        return 1;
    };
    let Some(floor) = hits.first() else {
        return 1;
    };
    if floor.normal[1] < 0.67 {
        return 1;
    }
    let contact = add(floor.point, [0.0, raise, 0.0]);
    let overlap = PhysicsQuery::Overlap {
        shape: Shape::Capsule {
            radius,
            half_height: half,
        },
        translation: add(floor.point, [0.0, radius + half + 0.025, 0.0]),
        rotation: IDENTITY,
        filter: QueryFilter {
            layer: u32::MAX,
            mask: layer,
            ignore: Some(root_body_id.to_owned()),
            sensors: false,
            terrain: false,
            limit: 2,
            hit_regions: false,
            subtick: None,
        },
    };
    if physics
        .query(terrain, &overlap)
        .is_ok_and(|ov| !ov.is_empty())
    {
        return 2;
    }
    let orientation = rot(body_pose.rotation, puppet.axis);
    let face_up = dot(orientation, floor.normal) > 0.0;
    let clip = puppet.recovery_clips[usize::from(!face_up)];
    if clip == 0 {
        return 3;
    }
    let along = rot(body_pose.rotation, UP);
    let direction = scale([along[0], 0.0, along[2]], if face_up { -1.0 } else { 1.0 });
    let heading = turn(FORWARD, normalized(direction, FORWARD));
    puppet.align = contact;
    puppet.heading = heading;
    puppet.face_up = face_up;
    puppet.support = if floor.id == GROUND_ID {
        None
    } else {
        Some(floor.id.clone())
    };
    puppet.clip = clip;
    0
}

/// Pre-physics puppet PD actuation and momentum handoff.
#[allow(clippy::too_many_arguments)]
pub fn update_pre_physics(
    tick: u32,
    dt: f32,
    puppets: &mut BTreeMap<String, PuppetComponent>,
    drives: &mut BTreeMap<String, DriveComponent>,
    rigs: &BTreeMap<String, RigComponent>,
    postures: &BTreeMap<String, PostureComponent>,
    pose_cache: &BTreeMap<String, ActorJointCache>,
    physics: &mut Physics,
    poses: &BTreeMap<String, Presentation>,
) -> Result<()> {
    for (puppet_id, puppet) in puppets.iter() {
        if !validate_puppet_bodies(puppet_id, puppet, drives, physics, poses) {
            return Err(format!("Puppet {puppet_id}: invalid dynamic Drive body configuration"));
        }
        let frame = actor_pose(puppet_id, physics, poses).unwrap();
        let progress = if puppet.span == 0 {
            1.0
        } else {
            smooth(tick.saturating_sub(puppet.start) as f32 / puppet.span as f32)
        };
        let n = puppet.count as usize;
        for index in 0..n {
            let body_id = puppet.bodies[index].as_deref().unwrap();
            let enter = puppet.start == tick
                && !puppet.body_prior(index)
                && puppet.body_active(index);
            let weight = if puppet.mode == 3 || puppet.mode == 5 {
                drives[body_id].weight
            } else {
                let blend = if puppet.body_active(index) {
                    puppet.strength
                } else {
                    0.0
                };
                let initial = drives[body_id].initial;
                saturate(initial + (blend - initial) * progress)
            };
            drive_body(
                puppet_id, puppet, body_id, frame, tick, weight, enter, dt, drives, rigs, postures,
                pose_cache, physics, poses,
            )?;
        }
    }
    Ok(())
}

/// Post-physics recovery clearance and solved physical body capture.
pub fn update_post_physics(
    tick: u32,
    puppets: &mut BTreeMap<String, PuppetComponent>,
    drives: &mut BTreeMap<String, DriveComponent>,
    physics: &Physics,
    terrain: &Terrain,
    poses: &BTreeMap<String, Presentation>,
) -> Result<()> {
    for (puppet_id, puppet) in puppets.iter_mut() {
        if !validate_puppet_bodies(puppet_id, puppet, drives, physics, poses) {
            return Err(format!("Puppet {puppet_id}: invalid dynamic Drive body configuration"));
        }
        let n = puppet.count as usize;
        let progress = if puppet.span == 0 {
            1.0
        } else {
            smooth(tick.saturating_sub(puppet.start) as f32 / puppet.span as f32)
        };
        let mode = puppet.mode;
        let mut recovery = 0u32;
        if mode == 3 {
            let root_body = puppet.bodies[puppet.root as usize].as_deref().unwrap().to_owned();
            recovery = clearance_check(puppet, &root_body, physics, terrain);
            puppet.blocked = recovery;
            if recovery == 0 {
                puppet.mode = 4;
                puppet.owner = 2;
                puppet.start = tick;
                puppet.clear_mask();
            } else {
                puppet.mode = 5;
            }
        }
        for index in 0..n {
            let body_id = puppet.bodies[index].as_deref().unwrap();
            let b = physics.pose(body_id).unwrap();
            if let Some(drv) = drives.get_mut(body_id) {
                let weight = drv.weight;
                if mode == 3 && recovery == 0 {
                    drv.frozen = b.translation;
                    drv.held = b.rotation;
                }
                let target = if mode == 4 { drv.frozen } else { b.translation };
                let rotation = if mode == 4 { drv.held } else { b.rotation };
                drv.solved = lerp(drv.animated, target, weight);
                drv.rotation = qmix(drv.previous, rotation, weight);
            }
        }
        puppet.sample_tick = tick;
        puppet.transition = progress;
        if (mode == 4 || (mode == 1 && !puppet.any_active())) && progress == 1.0 {
            puppet.mode = 0;
            puppet.owner = 0;
        }
    }
    Ok(())
}

/// Project active physical `Puppet`/`Drive` bodies onto solved `Posture` joints with cone clamping.
pub fn project_all(
    puppets: &BTreeMap<String, PuppetComponent>,
    drives: &mut BTreeMap<String, DriveComponent>,
    rigs: &BTreeMap<String, RigComponent>,
    postures: &mut BTreeMap<String, PostureComponent>,
    physics: &Physics,
    poses: &BTreeMap<String, Presentation>,
) -> Result<BTreeMap<String, u32>> {
    let mut driven_counts = BTreeMap::new();
    for (actor_id, puppet) in puppets {
        if puppet.count == 0 || puppet.mode == 0 {
            continue;
        }
        let Some(posture) = postures.get_mut(actor_id) else {
            continue;
        };
        let Some(rig) = posture.rig.as_deref().and_then(|r| rigs.get(r)) else {
            continue;
        };
        let count = (rig.joints as usize).min(MAX_RIG_JOINTS);
        if posture.achieved.len() < count || posture.orientation.len() < count {
            continue;
        }
        let frame = actor_pose(actor_id, physics, poses).unwrap_or(ActorPose::IDENTITY);
        let n = (puppet.count as usize)
            .min(MAX_PUPPET_BODIES)
            .min(puppet.bodies.len());
        let mut by_joint: Vec<Option<String>> = vec![None; count];
        for i in 0..n {
            let Some(body_id) = puppet.bodies[i].as_deref().filter(|s| !s.is_empty()) else {
                continue;
            };
            let Some(drv) = drives.get(body_id) else {
                continue;
            };
            let j = drv.joint as usize;
            if j >= count || by_joint[j].is_some() {
                return Err(format!("Puppet {actor_id}: duplicate or invalid Drive joint {j}"));
            }
            by_joint[j] = Some(body_id.to_owned());
        }

        let old = posture.achieved.clone();
        let basis = posture.orientation.clone();
        let mut active = 0u32;
        let mut owned = vec![false; count];
        for j in 0..count {
            let link = posture.achieved[j][3] as usize;
            if link > 0 && owned[link - 1] {
                let k = link - 1;
                let turn_q = qmul(posture.orientation[k], qinv(basis[k]));
                let here = add(
                    xyz(posture.achieved[k]),
                    rot(turn_q, sub(xyz(old[j]), xyz(old[k]))),
                );
                posture.achieved[j] = row(here, posture.achieved[j][3]);
                posture.orientation[j] = qmul(turn_q, basis[j]);
                owned[j] = true;
            }
            let Some(body_id) = by_joint[j].as_deref() else {
                continue;
            };
            let drv = drives[body_id].clone();
            if drv.weight <= 0.0 {
                continue;
            }
            let Some(body_pose) = physics.pose(body_id) else {
                return Err(format!("Puppet {actor_id}: missing physics pose for {body_id}"));
            };
            let at = if puppet.mode == 4 {
                drv.frozen
            } else {
                body_pose.translation
            };
            let direction = if puppet.mode == 4 {
                drv.held
            } else {
                body_pose.rotation
            };
            let origin = add(at, rot(direction, drv.offset));
            let turn_q = qmul(direction, drv.joint_rotation);
            let desired = qmix(
                posture.orientation[j],
                qmul(qinv(frame.rotation.to_array()), turn_q),
                drv.weight,
            );
            if let Some(parent_id) = drv.relative_to.as_deref().filter(|s| !s.is_empty())
                && link > 0
            {
                let k = link - 1;
                if by_joint[k].as_deref() != Some(parent_id) {
                    return Err(format!(
                        "Puppet {actor_id}: relativeTo parent {parent_id} mismatch at joint {j}"
                    ));
                }
                let parent_joint_rot = drives
                    .get(parent_id)
                    .map_or(IDENTITY, |p| p.joint_rotation);
                let parent_body = qmul(posture.orientation[k], qinv(parent_joint_rot));
                let neutral = qmul(qmul(parent_body, drv.rest), drv.joint_rotation);
                let (solved, hit) = clamp_swing_quat(neutral, desired, drv.cone[0]);
                posture.orientation[j] = solved;
                if let Some(d_mut) = drives.get_mut(body_id) {
                    d_mut.projected = hit;
                }
            } else {
                posture.achieved[j] = row(
                    lerp(xyz(posture.achieved[j]), frame.local_point(origin), drv.weight),
                    posture.achieved[j][3],
                );
                posture.orientation[j] = desired;
            }
            owned[j] = true;
            active += 1;
        }
        driven_counts.insert(actor_id.clone(), active);
    }
    Ok(driven_counts)
}

/// Handle `physical` and `recover` Psychoscript commands.
#[allow(clippy::too_many_arguments)]
pub fn handle_command(
    method: &str,
    args: &Value,
    tick: u32,
    puppets: &mut BTreeMap<String, PuppetComponent>,
    drives: &mut BTreeMap<String, DriveComponent>,
    physics: &Physics,
    poses: &BTreeMap<String, Presentation>,
) -> Result<Value> {
    let actor = args.get("actor").and_then(Value::as_str).unwrap_or("");
    let release = method == "recover";
    let Some(puppet) = puppets.get_mut(actor) else {
        return Ok(json!({"accepted": false, "code": 1}));
    };
    if !validate_puppet_bodies(actor, puppet, drives, physics, poses) {
        return Ok(json!({"accepted": false, "code": 1}));
    }
    let before_mask = puppet.mask;
    let before_words = puppet.mask_words.clone();
    let n = puppet.count as usize;
    let ticks = args
        .get("ticks")
        .and_then(Value::as_u64)
        .unwrap_or(if release { 30 } else { 6 }) as u32;
    if ticks > 600 || (release && ticks < 2) {
        return Err(format!("character-animation.{method}: ticks out of bounds"));
    }

    if release {
        if puppet.owner != 1 {
            return Ok(json!({"accepted": false, "code": 2}));
        }
        puppet.mode = 3;
    } else {
        let strength = args.get("strength").and_then(Value::as_f64).unwrap_or(1.0) as f32;
        let linear: V3 = match args.get("linear") {
            Some(v) => world::parse_json_value(v)
                .map_err(|e| format!("physical.linear: {e}"))?,
            None => [0.0; 3],
        };
        let angular: V3 = match args.get("angular") {
            Some(v) => world::parse_json_value(v)
                .map_err(|e| format!("physical.angular: {e}"))?,
            None => [0.0; 3],
        };
        if !strength.is_finite()
            || !(0.0..=1.0).contains(&strength)
            || !linear.iter().all(|x| x.is_finite() && x.abs() <= 200.0)
            || !angular.iter().all(|x| x.is_finite() && x.abs() <= 200.0)
        {
            return Err("character-animation.physical: parameter out of bounds".into());
        }

        let all_flag = args.get("all").and_then(Value::as_bool).unwrap_or(false);
        let bodies_list: Option<Vec<u32>> = match args.get("bodies") {
            Some(Value::Null) | None => None,
            Some(v) => Some(
                world::parse_json_value(v)
                    .map_err(|e| format!("physical.bodies: {e}"))?,
            ),
        };
        let words_len = n.div_ceil(64);
        let mut words = vec![0u64; words_len];
        let mut use_words = n > 32 || all_flag || bodies_list.is_some();
        if all_flag {
            for idx in 0..n {
                words[idx / 64] |= 1u64 << (idx % 64);
            }
        } else if let Some(indices) = bodies_list {
            for idx in indices {
                let idx = idx as usize;
                if idx >= n {
                    return Ok(json!({"accepted": false, "code": 3}));
                }
                words[idx / 64] |= 1u64 << (idx % 64);
            }
        } else {
            let mask_u64 = args.get("mask").and_then(Value::as_u64).unwrap_or(0);
            if mask_u64 > u32::MAX as u64 {
                return Ok(json!({"accepted": false, "code": 3}));
            }
            let mask = mask_u64 as u32;
            let full_mask_u32 = if n >= 32 {
                u32::MAX
            } else {
                (1u32 << n) - 1
            };
            if mask > full_mask_u32 {
                return Ok(json!({"accepted": false, "code": 3}));
            }
            words[0] = u64::from(mask);
            use_words = false;
        }

        let root_idx = puppet.root as usize;
        let root_active = (words[root_idx / 64] & (1u64 << (root_idx % 64))) != 0;
        let any_active = words.iter().any(|&w| w != 0);
        let all_active = (0..n).all(|idx| (words[idx / 64] & (1u64 << (idx % 64))) != 0);

        if (any_active && strength <= 0.0) || (root_active && (!all_active || strength < 1.0)) {
            return Ok(json!({"accepted": false, "code": 4}));
        }
        if puppet.owner == 1 && !root_active {
            return Ok(json!({"accepted": false, "code": 5}));
        }
        let full = root_active;
        if use_words {
            puppet.set_mask_words(words);
        } else {
            puppet.set_mask_u32(words[0] as u32);
        }
        puppet.strength = strength;
        puppet.owner = u32::from(full);
        puppet.mode = if full { 2 } else { 1 };
        puppet.blocked = 0;
        puppet.linear = linear;
        puppet.angular = angular;
    }

    for i in 0..n {
        if let Some(body_id) = puppet.bodies[i].as_deref()
            && let Some(drv) = drives.get_mut(body_id)
        {
            drv.initial = drv.weight;
        }
    }
    puppet.prior = before_mask;
    puppet.prior_words = before_words;
    puppet.start = tick;
    puppet.span = ticks;
    Ok(json!({"accepted": true, "code": 0}))
}

/// Handle `physicalState` Psychoscript query.
pub fn query_state(args: &Value, puppets: &BTreeMap<String, PuppetComponent>) -> Value {
    let actor = args.get("actor").and_then(Value::as_str).unwrap_or("");
    let Some(p) = puppets.get(actor) else {
        return json!({
            "mode": 0,
            "owner": 0,
            "mask": 0,
            "transition": 0.0,
            "faceUp": false,
            "clip": 0,
            "blocked": 0,
            "support": null,
            "align": [0.0, 0.0, 0.0],
            "heading": IDENTITY,
            "tick": 0,
        });
    };
    json!({
        "mode": p.mode,
        "owner": p.owner,
        "mask": p.mask,
        "transition": p.transition,
        "faceUp": p.face_up,
        "clip": p.clip,
        "blocked": p.blocked,
        "support": p.support,
        "align": p.align,
        "heading": p.heading,
        "tick": p.sample_tick,
    })
}
