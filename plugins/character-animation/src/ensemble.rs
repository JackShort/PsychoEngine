//! Shared normalized clip clocks and marker choreography for 2–64 participating `Role` actors.

use crate::math::{
    ActorPose, IDENTITY, V4, actor_pose, length, norm_quat, qinv, qmul, row, saturate,
    signed_angle_2d, smooth, sub, xyz,
};
use crate::schema::{EnsembleComponent, MAX_ENSEMBLE_PARTICIPANTS, RoleComponent};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use world::Result;
use world::arcade::Presentation;
use world::physics::Physics;

fn endpoint(
    actor: &str,
    owner: &str,
    offset: V4,
    q: V4,
    roles: &BTreeMap<String, RoleComponent>,
    physics: &Physics,
    poses: &BTreeMap<String, Presentation>,
) -> Option<ActorPose> {
    let mut anchor = actor_pose(owner, physics, poses)?;
    if let Some(role) = roles.get(actor) {
        let sock_pos = anchor.world_point(role.socket);
        anchor.translation = sock_pos.into();
        anchor.rotation = (anchor.rotation * norm_quat(role.socket_orientation)).normalize();
    }
    let final_pos = anchor.world_point(xyz(offset));
    anchor.translation = final_pos.into();
    anchor.rotation = (anchor.rotation * norm_quat(q)).normalize();
    Some(anchor)
}

fn marker_mask_bits(mask: f32, extra: f32) -> u64 {
    let lo = if mask.is_finite() && mask >= 0.0 {
        mask as u64
    } else {
        0
    };
    let hi = if extra.is_finite() && extra >= 0.0 {
        (extra as u64) << 32
    } else {
        0
    };
    lo | hi
}

const ENSEMBLE_MASK_WORDS: usize = MAX_ENSEMBLE_PARTICIPANTS.div_ceil(64);

fn marker_actor_bitset(mask: f32, extra: f32) -> [u64; ENSEMBLE_MASK_WORDS] {
    let mut words = [0u64; ENSEMBLE_MASK_WORDS];
    words[0] = marker_mask_bits(mask, extra);
    words
}

fn preflight(
    group_id: &str,
    ens: &EnsembleComponent,
    roles: &BTreeMap<String, RoleComponent>,
    physics: &Physics,
    poses: &BTreeMap<String, Presentation>,
) -> u32 {
    let n = ens.count as usize;
    if !(2..=MAX_ENSEMBLE_PARTICIPANTS).contains(&n) {
        return 1;
    }
    let span = ens.duration as f32;
    let mut lead = false;
    for i in 0..n {
        let Some(a) = ens.people.get(i).and_then(|o| o.as_deref()) else {
            return 2;
        };
        let Some(owner) = ens.anchors.get(i).and_then(|o| o.as_deref()) else {
            return 3;
        };
        if ens.people[..i].iter().any(|p| p.as_deref() == Some(a))
            || roles.get(a).and_then(|r| r.group.as_deref()) != Some(group_id)
        {
            return 2;
        }
        let Some(p) = actor_pose(a, physics, poses) else {
            return 2;
        };
        let offset = ens.offsets.get(i).copied().unwrap_or([0.0; 4]);
        let rotation = ens.rotations.get(i).copied().unwrap_or(IDENTITY);
        let Some(q) = endpoint(a, owner, offset, rotation, roles, physics, poses) else {
            return 3;
        };
        let [from, to, in_ticks, out_ticks] = ens.windows.get(i).copied().unwrap_or([0.0; 4]);
        let clip = ens.clips.get(i).copied().unwrap_or(0);
        let secs = ens.seconds.get(i).copied().unwrap_or(0.0);
        if clip == 0
            || secs <= 0.0
            || from < 0.0
            || to <= from
            || to > span
            || in_ticks < 0.0
            || out_ticks < 0.0
            || in_ticks + out_ticks > to - from
        {
            return 4;
        }
        if owner == a {
            lead = true;
            continue;
        }
        let movement = length(sub(p.translation.to_array(), q.translation.to_array()));
        let r = qmul(qinv(q.rotation.to_array()), p.rotation.to_array());
        let yaw = signed_angle_2d(
            [0.0, 1.0],
            [
                2.0 * (r[0] * r[2] + r[3] * r[1]),
                1.0 - 2.0 * (r[0] * r[0] + r[1] * r[1]),
            ],
        );
        if movement > ens.limits[0] || yaw.abs() > ens.limits[1] {
            return 5;
        }
    }
    for (j, &[at, name, mask, extra]) in ens.markers.iter().enumerate() {
        if name == 0.0 {
            continue;
        }
        let bits = marker_mask_bits(mask, extra);
        let mask_ok = bits >= 1 && (n >= 64 || bits < (1u64 << n));
        if at < 0.0
            || at > span
            || !mask_ok
            || ens.markers[..j].iter().any(|m| m[1] == name)
        {
            return 6;
        }
    }
    if !lead
        && ens.anchors.len() >= n
        && ens.people.len() >= n
        && ens.anchors[..n]
            .iter()
            .all(|owner| ens.people[..n].iter().any(|p| p == owner))
    {
        return 7;
    }
    0
}

fn gain(t: f32, w: V4) -> f32 {
    let [a, b, start, end] = w;
    if t < a || t >= b {
        return 0.0;
    }
    let attack = if start <= 0.0 {
        1.0
    } else {
        smooth((t - a) / start)
    };
    let decay = if end <= 0.0 {
        1.0
    } else {
        smooth((b - t) / end)
    };
    attack.min(decay)
}

/// Advance all active `Ensemble` groups during `PostPhysics`.
pub fn update(
    tick: u32,
    ensembles: &mut BTreeMap<String, EnsembleComponent>,
    roles: &mut BTreeMap<String, RoleComponent>,
    physics: &Physics,
    poses: &BTreeMap<String, Presentation>,
) -> Result<()> {
    for (group_id, ens) in ensembles.iter_mut() {
        if ens.status == 0 {
            continue;
        }
        let count = (ens.count as usize).min(MAX_ENSEMBLE_PARTICIPANTS);
        if ens.status == 3 || ens.status == 4 {
            for i in 0..count {
                if let Some(a) = ens.people.get(i).and_then(|o| o.as_deref())
                    && let Some(role) = roles.get_mut(a)
                    && role.raised != 0
                {
                    role.raised = 0;
                }
            }
            continue;
        }
        if ens.seen.len() < count {
            ens.seen.resize(count, 0);
        }
        if ens.held.len() < count {
            ens.held.resize(count, 0.0);
        }
        let words_per_actor = ens.markers.len().div_ceil(64);
        if words_per_actor > 0 && ens.seen_words.len() < count * words_per_actor {
            ens.seen_words.resize(count * words_per_actor, 0);
            for i in 0..count {
                ens.seen_words[i * words_per_actor] |= u64::from(ens.seen[i]);
            }
        }
        let duration = ens.duration.max(1) as f32;
        let now = ens.cursor.min(duration);
        let first = ens.seed == tick;
        let delay = tick.saturating_sub(ens.interrupt_tick) as f32;
        let stopping = ens.status == 2;
        let mut active = false;

        for i in 0..count {
            let Some(a) = ens.people.get(i).and_then(|o| o.clone()) else {
                return Err(format!("ensemble {group_id}: missing participant {i}"));
            };
            let Some(owner) = ens.anchors.get(i).and_then(|o| o.clone()) else {
                return Err(format!("ensemble {group_id}: missing anchor {i}"));
            };
            let offset = ens.offsets.get(i).copied().unwrap_or([0.0; 4]);
            let rotation = ens.rotations.get(i).copied().unwrap_or(IDENTITY);
            let Some(goal) = endpoint(&a, &owner, offset, rotation, roles, physics, poses) else {
                return Err(format!(
                    "ensemble {group_id}: unable to resolve anchor pose for {owner}"
                ));
            };
            let w = ens.windows.get(i).copied().unwrap_or([0.0; 4]);
            let amount = if stopping {
                let elapsed = (delay - offset[3]).max(0.0);
                ens.held[i].min(1.0 - smooth(elapsed / w[3].max(1.0)))
            } else {
                gain(now, w)
            };
            let owns = amount > 0.0;
            active |= owns;

            let mut raised = 0u32;
            if !stopping && words_per_actor > 0 {
                let actor_word = i / 64;
                let actor_bit = 1u64 << (i % 64);
                for (j, &[at, name, mask, extra]) in ens.markers.iter().enumerate() {
                    if name <= 0.0 || at > now {
                        continue;
                    }
                    let bitset = marker_actor_bitset(mask, extra);
                    if actor_word >= bitset.len() || bitset[actor_word] & actor_bit == 0 {
                        continue;
                    }
                    let word_idx = i * words_per_actor + (j / 64);
                    let marker_bit = 1u64 << (j % 64);
                    if ens.seen_words[word_idx] & marker_bit == 0 {
                        ens.seen_words[word_idx] |= marker_bit;
                        if j < 32 {
                            ens.seen[i] |= 1u32 << j;
                            raised |= 1u32 << j;
                        }
                        ens.events = ens.events.saturating_add(1);
                    }
                }
            }

            let role = roles.entry(a.clone()).or_default();
            let mut contacts = [[0.0; 4]; 4];
            for (out, t) in contacts.iter_mut().zip(role.contact) {
                if t[3] > 0.0 {
                    *out = row(goal.world_point(xyz(t)), amount * saturate(t[3]));
                }
            }
            if first {
                role.started = ens.epoch;
                role.released = 0;
            }
            if ens.held[i] > 0.0 && !owns {
                role.released = ens.epoch;
            }
            ens.held[i] = amount;
            role.index = i as u32;
            role.owner = if owns { Some(owner.clone()) } else { None };
            role.goal = goal.translation.to_array();
            role.orientation = goal.rotation.to_array();
            role.clip = ens.clips.get(i).copied().unwrap_or(0);
            role.seconds = ens.seconds.get(i).copied().unwrap_or(0.0) * (now / duration);
            role.lock = amount;
            role.driver = a == owner;
            role.active = owns;
            role.raised = raised;
            role.reached = contacts;
            role.source_tick = tick;
        }
        ens.phase = now / duration;
        if stopping {
            if !active {
                ens.status = 4;
            }
        } else if now >= duration {
            ens.status = 3;
        } else {
            ens.cursor = (now + ens.speed).min(duration);
        }
    }
    Ok(())
}

/// Handle `enter`, `interrupt`, and `retime` Psychoscript commands.
pub fn handle_command(
    method: &str,
    args: &Value,
    tick: u32,
    ensembles: &mut BTreeMap<String, EnsembleComponent>,
    roles: &BTreeMap<String, RoleComponent>,
    physics: &Physics,
    poses: &BTreeMap<String, Presentation>,
) -> Result<Value> {
    let group_id = args.get("group").and_then(Value::as_str).unwrap_or("");
    let want = args
        .get("occurrence")
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    if !(1..=16_777_215).contains(&want) {
        return Err(format!(
            "character-animation.{method}: occurrence must be in [1, 16777215]"
        ));
    }
    let Some(ens) = ensembles.get_mut(group_id) else {
        return Ok(json!({"accepted": false, "code": 1}));
    };
    let code = match method {
        "enter" => {
            if want <= ens.epoch || ens.status == 1 || ens.status == 2 {
                8
            } else {
                let pf = preflight(group_id, ens, roles, physics, poses);
                if pf != 0 {
                    pf
                } else {
                    let count = (ens.count as usize).min(MAX_ENSEMBLE_PARTICIPANTS);
                    ens.cursor = 0.0;
                    ens.phase = 0.0;
                    ens.status = 1;
                    ens.epoch = want;
                    ens.seed = tick;
                    ens.interrupt_tick = 0;
                    ens.events = 0;
                    ens.seen = vec![0; count];
                    ens.seen_words = vec![0; count * ens.markers.len().div_ceil(64)];
                    ens.held = vec![0.0; count];
                    0
                }
            }
        }
        "interrupt" => {
            if ens.status != 1 || want != ens.epoch {
                9
            } else {
                ens.status = 2;
                ens.interrupt_tick = tick;
                0
            }
        }
        "retime" => {
            if ens.status != 1 || want != ens.epoch {
                9
            } else {
                let t = args.get("tick").and_then(Value::as_f64).unwrap_or(-1.0) as f32;
                let rate = args.get("speed").and_then(Value::as_f64).unwrap_or(1.0) as f32;
                if !t.is_finite()
                    || !(-1.0..=86_400.0).contains(&t)
                    || !rate.is_finite()
                    || !(0.0..=4.0).contains(&rate)
                {
                    return Err("character-animation.retime: invalid tick or speed".into());
                }
                if t > ens.duration as f32 {
                    10
                } else {
                    if t >= 0.0 {
                        ens.cursor = t;
                    }
                    ens.speed = rate;
                    0
                }
            }
        }
        _ => return Err(format!("unknown ensemble command {method}")),
    };
    Ok(json!({"accepted": code == 0, "code": code}))
}

/// Handle Psychoscript `phase` query.
pub fn query_phase(args: &Value, ensembles: &BTreeMap<String, EnsembleComponent>) -> Value {
    let group_id = args.get("group").and_then(Value::as_str).unwrap_or("");
    let Some(e) = ensembles.get(group_id) else {
        return json!({
            "playing": false,
            "status": 0,
            "cursor": 0.0,
            "phase": 0.0,
            "events": 0,
            "occurrence": 0,
            "participants": [null, null, null, null],
            "locks": [0.0, 0.0, 0.0, 0.0],
            "seen": [0, 0, 0, 0],
        });
    };
    json!({
        "playing": e.status == 1,
        "status": e.status,
        "cursor": e.cursor,
        "phase": e.phase,
        "events": e.events,
        "occurrence": e.epoch,
        "participants": e.people,
        "locks": e.held,
        "seen": e.seen,
    })
}
