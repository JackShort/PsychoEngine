//! Rate-limited, critically damped gaze layer (`Attention`, `AttentionPlan`,
//! `AttentionStyle`, `AttentionMember`) with spatial budget scheduling,
//! heading-history bearing reconstruction, and `gazeState` inspection.

use crate::bindings::{ActorJointCache, apply_attention_to_cache};
use crate::impl_bin_struct;
use crate::math::{
    ActorPose, UP, V2, V3, V4, actor_pose, axis_angle_quat, fnv1a_32, hash_u32, len_sq, norm_quat,
    qinv, qmul, qnorm, quat_from_mat4, rot, signed_angle_2d, sqrt_f32, sub,
};
use crate::schedule::{self, HeadingHistory};
use crate::schema::{
    AttentionComponent, AttentionMemberComponent, AttentionPlanComponent, AttentionStyleComponent,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::f32::consts::FRAC_PI_2;
use world::Result;
use world::arcade::Presentation;
use world::physics::Physics;

/// Per-actor gaze filter and marker observation state (persisted for shared-style members).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GazeFilterState {
    pub sample_tick: u32,
    pub source_tick: u32,
    pub observed_tick: u32,
    pub history_tick: u32,
    pub requested: V2,
    pub motion: V4,
    pub history: V2,
    pub incoming: V3,
    pub prior: V3,
    pub solved: V3,
}

impl_bin_struct!(GazeFilterState {
    sample_tick,
    source_tick,
    observed_tick,
    history_tick,
    requested,
    motion,
    history,
    incoming,
    prior,
    solved
});

impl GazeFilterState {
    fn from_individual(a: &AttentionComponent, fresh: bool) -> Self {
        Self {
            sample_tick: a.sample_tick,
            source_tick: if fresh { a.source_tick } else { 0 },
            observed_tick: a.observed_tick,
            history_tick: a.history_tick,
            requested: a.requested,
            motion: a.motion,
            history: a.history,
            incoming: a.incoming,
            prior: a.prior,
            solved: a.solved,
        }
    }

    fn commit_to_individual(&self, a: &mut AttentionComponent, tick: u32, watch: bool, fresh: bool) {
        if fresh {
            a.history_tick = self.history_tick;
            a.history = self.history;
        }
        if self.sample_tick == tick {
            a.sample_tick = self.sample_tick;
            a.requested = self.requested;
        }
        a.motion = self.motion;
        a.source_tick = self.source_tick;
        if watch {
            a.incoming = self.incoming;
        }
    }
}

/// Unbounded deterministic shared-style gaze roster (`BTreeMap` replaces 256-slot hash table).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GazeRoster {
    pub rows: BTreeMap<String, GazeFilterState>,
}

impl_bin_struct!(GazeRoster { rows });

impl GazeRoster {
    pub fn inspect(
        &self,
        args: &Value,
        attentions: &BTreeMap<String, AttentionComponent>,
        members: &BTreeMap<String, AttentionMemberComponent>,
    ) -> Value {
        let actor = args.get("actor").and_then(Value::as_str).unwrap_or("");
        if let Some(m) = members.get(actor) {
            let filter = self.rows.get(actor).cloned().unwrap_or_default();
            return json!({
                "found": m.cadence > 0,
                "shared": true,
                "style": m.style,
                "cadence": m.cadence,
                "capture": m.capture,
                "sampleTick": filter.sample_tick,
                "sourceTick": filter.source_tick,
                "observedTick": filter.observed_tick,
                "historyTick": filter.history_tick,
                "motion": filter.motion,
                "requested": filter.requested,
                "history": filter.history,
                "incoming": filter.incoming,
                "solved": filter.solved,
                "prior": filter.prior,
            });
        }
        if let Some(a) = attentions.get(actor) {
            return json!({
                "found": a.cadence > 0,
                "shared": false,
                "style": null,
                "cadence": a.cadence,
                "capture": a.capture,
                "sampleTick": a.sample_tick,
                "sourceTick": a.source_tick,
                "observedTick": a.observed_tick,
                "historyTick": a.history_tick,
                "motion": a.motion,
                "requested": a.requested,
                "history": a.history,
                "incoming": a.incoming,
                "solved": a.solved,
                "prior": a.prior,
            });
        }
        json!({
            "found": false,
            "shared": false,
            "style": null,
            "cadence": 0,
            "capture": false,
            "sampleTick": 0,
            "sourceTick": 0,
            "observedTick": 0,
            "historyTick": 0,
            "motion": [0.0, 0.0, 0.0, 0.0],
            "requested": [0.0, 0.0],
            "history": [0.0, 0.0],
            "incoming": [0.0, 0.0, 0.0],
            "solved": [0.0, 0.0, 0.0],
            "prior": [0.0, 0.0, 0.0],
        })
    }
}

#[derive(Clone)]
struct GazeConfig {
    placement: [u32; 4],
    basis: V4,
    point: V3,
    target: Option<String>,
    limits: V2,
    response: V2,
    noise: f32,
    weight: f32,
}

impl From<&AttentionComponent> for GazeConfig {
    fn from(a: &AttentionComponent) -> Self {
        Self {
            placement: a.placement,
            basis: a.basis,
            point: a.point,
            target: a.target.clone(),
            limits: a.limits,
            response: a.response,
            noise: a.noise,
            weight: a.weight,
        }
    }
}

impl From<&AttentionStyleComponent> for GazeConfig {
    fn from(s: &AttentionStyleComponent) -> Self {
        Self {
            placement: s.placement,
            basis: s.basis,
            point: s.point,
            target: s.target.clone(),
            limits: s.limits,
            response: s.response,
            noise: s.noise,
            weight: s.weight,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn pursue(
    actor_id: &str,
    seed: u32,
    tick: u32,
    gain: f32,
    fresh: bool,
    watch: bool,
    history: &HeadingHistory,
    cfg: &GazeConfig,
    state: &mut GazeFilterState,
    period: u32,
    physics: &Physics,
    poses: &BTreeMap<String, Presentation>,
    pose_cache: &mut BTreeMap<String, ActorJointCache>,
) -> i32 {
    let [_part, _asset, node, tip] = cfg.placement;
    let root = actor_pose(actor_id, physics, poses).unwrap_or(ActorPose::IDENTITY);
    let (origin, base_world_rot) = if let Some(cache) = pose_cache.get(actor_id)
        && let Some(m) = cache.matrix(node)
    {
        (m.w_axis.truncate().to_array(), quat_from_mat4(&m))
    } else {
        (root.translation.to_array(), root.rotation.to_array())
    };
    let incoming_tip = if watch {
        if let Some(cache) = pose_cache.get(actor_id)
            && let Some(m) = cache.matrix(tip)
        {
            m.w_axis.truncate().to_array()
        } else {
            let tip_local = [0.0, 0.0, 0.2];
            root.world_point(tip_local)
        }
    } else {
        [0.0; 3]
    };

    let basis = qnorm(cfg.basis);
    let mut requested = state.requested;
    let mut motion = state.motion;
    let steps = if fresh {
        tick.saturating_sub(state.source_tick).clamp(1, 60)
    } else {
        1
    };
    let actor_key = fnv1a_32(actor_id);
    let mut bearing = None;
    if fresh || state.sample_tick == 0 || tick.wrapping_add(actor_key) % period == 0 {
        let objective = match cfg.target.as_deref().filter(|s| !s.is_empty()) {
            None => cfg.point,
            Some(target_id) => {
                let Some(owner) = actor_pose(target_id, physics, poses) else {
                    return 72;
                };
                owner.world_point(cfg.point)
            }
        };
        let face = qmul(base_world_rot, basis);
        let direction = rot(qinv(face), sub(objective, origin));
        let [x, y, z] = direction;
        let r = sqrt_f32(x * x + z * z);
        let mut yaw = signed_angle_2d([0.0, 1.0], [x, z]);
        if z < 0.0 && x.abs() < r * 0.14 && yaw * requested[0] < 0.0 {
            yaw = -yaw;
        }
        requested = [yaw, signed_angle_2d([0.0, 1.0], [y, r])];
        if fresh {
            if cfg.target.as_deref().is_none_or(str::is_empty) && yaw.abs() < FRAC_PI_2 {
                bearing = history.bearing(actor_id, tick, cfg.point);
            }
            let (span, delta) = bearing.unwrap_or((0, 0.0));
            state.history_tick = tick;
            state.history = [span as f32, delta];
        }
        state.sample_tick = tick;
        state.requested = requested;
    }

    let [yaw_lim, pitch_lim] = cfg.limits;
    let [frequency, speed] = cfg.response;
    let strength = cfg.noise;
    let h = frequency / world::HZ as f32;
    let damping = 1.0 / (1.0 + h * (1.0 + h * (0.5 + h / 6.0)));
    for skipped in (0..steps).rev() {
        let glance = hash_u32(seed ^ actor_key ^ hash_u32(tick.saturating_sub(skipped) / 31));
        let mut velocity = [0.0f32; 2];
        let mut goal = [0.0f32; 2];
        let mut direction = requested;
        if skipped > 0
            && let Some((span, delta)) = bearing
        {
            let phase = tick.saturating_sub(skipped).wrapping_add(actor_key) % period;
            let age = (skipped + phase).min(span);
            direction[0] += delta * (age as f32 / span as f32);
        }
        for k in 0..2 {
            let offset = ((glance >> (k * 16)) & 65_535) as f32 / 32_767.5 - 1.0;
            let limit = [yaw_lim, pitch_lim][k];
            goal[k] = (direction[k] + offset * strength).clamp(-limit, limit);
            let delta = goal[k] - motion[k];
            velocity[k] = (motion[2 + k] * (1.0 - h) + frequency * h * delta) * damping;
        }
        let max_scale = speed / sqrt_f32(len_sq(velocity)).max(1e-6);
        for k in 0..2 {
            let limit = [yaw_lim, pitch_lim][k];
            let next = (motion[k] + velocity[k] * max_scale.min(1.0) / world::HZ as f32)
                .clamp(-limit, limit);
            motion[2 + k] = (next - motion[k]) * world::HZ as f32;
            motion[k] = next;
        }
    }

    let seek = qmul(
        axis_angle_quat(UP, motion[0]),
        axis_angle_quat([1.0, 0.0, 0.0], -motion[1]),
    );
    let weight = (cfg.weight * gain).clamp(0.0, 1.0);
    if weight > 0.0 {
        let full_rot = qnorm(qmul(base_world_rot, qmul(qmul(basis, seek), qinv(basis))));
        let blended = crate::math::qmix(base_world_rot, full_rot, weight);
        apply_attention_to_cache(
            actor_id,
            node,
            tip,
            tick,
            norm_quat(blended),
            pose_cache,
            root,
        );
    }

    state.motion = motion;
    state.source_tick = tick;
    if watch {
        state.incoming = incoming_tip;
    }
    0
}

#[allow(clippy::too_many_arguments)]
fn apply_actor(
    actor_id: &str,
    gain: f32,
    fresh: bool,
    shared: bool,
    tick: u32,
    seed: u32,
    capture: bool,
    watchers: &mut u32,
    solved_this_tick: &mut BTreeSet<String>,
    attentions: &mut BTreeMap<String, AttentionComponent>,
    styles: &BTreeMap<String, AttentionStyleComponent>,
    members: &BTreeMap<String, AttentionMemberComponent>,
    history: &HeadingHistory,
    roster: &mut GazeRoster,
    physics: &Physics,
    poses: &BTreeMap<String, Presentation>,
    pose_cache: &mut BTreeMap<String, ActorJointCache>,
) -> i32 {
    let (watch, cadence, cfg) = if shared {
        let Some(m) = members.get(actor_id) else {
            return 81;
        };
        if capture && !m.capture {
            return 0;
        }
        let Some(style_id) = m.style.as_deref().filter(|s| !s.is_empty()) else {
            return 81;
        };
        let Some(s) = styles.get(style_id) else {
            return 81;
        };
        if m.cadence == 0 {
            return 81;
        }
        (m.capture, m.cadence, GazeConfig::from(s))
    } else {
        let Some(a) = attentions.get(actor_id) else {
            return 0;
        };
        if capture && !a.capture {
            return 0;
        }
        if a.cadence == 0 {
            return 81;
        }
        (a.capture, a.cadence, GazeConfig::from(a))
    };

    if !capture {
        *watchers += u32::from(watch);
    }
    if !solved_this_tick.insert(actor_id.to_owned()) {
        return 0;
    }

    let tip = cfg.placement[3];
    if capture {
        let (solved_p, prior_p, obs_tick) = if let Some(cache) = pose_cache.get(actor_id)
            && let Some(cur) = cache.matrix(tip)
        {
            let prev = cache.previous_matrix(tip).unwrap_or(cur);
            (
                cur.w_axis.truncate().to_array(),
                prev.w_axis.truncate().to_array(),
                cache.tick,
            )
        } else {
            let root = actor_pose(actor_id, physics, poses).unwrap_or(ActorPose::IDENTITY);
            let p = root.translation.to_array();
            (p, p, tick)
        };
        if shared {
            let entry = roster.rows.entry(actor_id.to_owned()).or_default();
            entry.solved = solved_p;
            entry.prior = prior_p;
            entry.observed_tick = obs_tick;
        } else if let Some(a) = attentions.get_mut(actor_id) {
            a.solved = solved_p;
            a.prior = prior_p;
            a.observed_tick = obs_tick;
        }
        0
    } else if shared {
        let state = roster.rows.entry(actor_id.to_owned()).or_default();
        pursue(
            actor_id, seed, tick, gain, fresh, watch, history, &cfg, state, cadence, physics,
            poses, pose_cache,
        )
    } else {
        let Some(a) = attentions.get_mut(actor_id) else {
            return 0;
        };
        let mut temp = GazeFilterState::from_individual(a, fresh);
        let code = pursue(
            actor_id, seed, tick, gain, fresh, watch, history, &cfg, &mut temp, cadence, physics,
            poses, pose_cache,
        );
        if code == 0 {
            temp.commit_to_individual(a, tick, watch, fresh);
        }
        code
    }
}

/// Run the spatial attention scheduler and damped gaze solver (`capture == false` in `Animation`,
/// `capture == true` in `PostPhysics`). Supports multiple `AttentionPlan` components keyed by
/// entity ID alongside planless individual `Attention` actors.
#[allow(clippy::too_many_arguments)]
pub fn update(
    tick: u32,
    seed: u32,
    capture: bool,
    plans: &mut BTreeMap<String, AttentionPlanComponent>,
    attentions: &mut BTreeMap<String, AttentionComponent>,
    styles: &BTreeMap<String, AttentionStyleComponent>,
    members: &BTreeMap<String, AttentionMemberComponent>,
    history: &mut HeadingHistory,
    roster: &mut GazeRoster,
    physics: &Physics,
    poses: &BTreeMap<String, Presentation>,
    pose_cache: &mut BTreeMap<String, ActorJointCache>,
) -> Result<()> {
    let mut solved_this_tick: BTreeSet<String> = BTreeSet::new();

    if plans.is_empty() {
        if !capture && !members.is_empty() {
            return Err(
                "character-animation: mixed AttentionMember without shared plan owner (code 79)"
                    .into(),
            );
        }
        if attentions.is_empty() {
            return Ok(());
        }
        let cast: BTreeSet<String> = attentions.keys().cloned().collect();
        let mut watchers = 0u32;
        for id in &cast {
            let code = apply_actor(
                id,
                1.0,
                false,
                false,
                tick,
                seed,
                capture,
                &mut watchers,
                &mut solved_this_tick,
                attentions,
                styles,
                members,
                history,
                roster,
                physics,
                poses,
                pose_cache,
            );
            if code != 0 {
                return Err(format!(
                    "character-animation: attention solver failed with status {code}"
                ));
            }
        }
        return Ok(());
    }

    let any_shared = plans.keys().any(|o| members.contains_key(o));
    let any_individual = plans.keys().any(|o| !members.contains_key(o));
    if !capture {
        if any_shared && !any_individual && !attentions.is_empty() {
            return Err(
                "character-animation: mixed Attention and AttentionMember layout (code 79)".into(),
            );
        }
        if !any_shared && !members.is_empty() {
            return Err(
                "character-animation: mixed AttentionMember without shared plan owner (code 79)"
                    .into(),
            );
        }
    }

    let shared_cast: BTreeSet<String> = if any_shared {
        members.keys().cloned().collect()
    } else {
        BTreeSet::new()
    };
    let individual_cast: BTreeSet<String> = if any_individual {
        attentions.keys().cloned().collect()
    } else {
        BTreeSet::new()
    };

    for (owner, plan) in plans.iter_mut() {
        if capture && plan.watchers == 0 {
            continue;
        }
        let shared = members.contains_key(owner);
        let cast = if shared {
            &shared_cast
        } else {
            &individual_cast
        };
        let window = match schedule::select(owner, plan, tick, cast, capture, history, physics, poses)
        {
            Ok(w) => w,
            Err(code) => {
                return Err(format!(
                    "character-animation: AttentionPlan scheduling failed with status {code}"
                ));
            }
        };

        let mut watchers = 0u32;
        let code = window.visit(tick, |actor_id, gain, fresh| {
            apply_actor(
                actor_id,
                gain,
                fresh,
                shared,
                tick,
                seed,
                capture,
                &mut watchers,
                &mut solved_this_tick,
                attentions,
                styles,
                members,
                history,
                roster,
                physics,
                poses,
                pose_cache,
            )
        });
        if code != 0 {
            return Err(format!(
                "character-animation: attention solver failed with status {code}"
            ));
        }
        if !capture {
            plan.watchers = watchers;
        }
    }
    Ok(())
}
