//! Separation requests, damage accumulation modes, restoration clearance via
//! `world::Physics::query` (`PhysicsQuery::Overlap`), and bounded material response.

use crate::graph::{BitSet, Flags, Graph, Poses, quat_from_arr, transform};
use crate::requests::{arg_bitset, arg_bool, arg_f32, arg_u32, arg_vec3};
use crate::sim::CollectionRuntime;
use crate::timeline;
use crate::{AUTHORITY, BLOCKED, BUSY, CONFLICT, MALFORMED, MISSING, NO_MATCH, RANGE, Reply};
use glam::Vec3;
use serde_json::{Value, json};
use world::physics::{PhysicsQuery, QueryFilter, Shape};
use world::{Physics, Terrain};

#[inline]
pub fn sqrt_f32(x: f32) -> f32 {
    if x <= 0.0 { 0.0 } else { libm::sqrtf(x) }
}

pub fn connection(rt: Option<&CollectionRuntime>, bond_key: u32) -> Value {
    let found = rt.filter(|r| r.has_collection()).and_then(|r| {
        let g = Graph::from_runtime(r);
        g.index(bond_key).map(|i| (r, i))
    });
    if let Some((rt, i)) = found {
        let failed = &rt.links.failed;
        let goal = &rt.links.goal;
        let edge_val = rt
            .links
            .edge
            .get(i)
            .map_or_else(|| json!(0), BitSet::to_json_compact);
        json!({
            "available": true,
            "failed": failed.has(i),
            "pending": failed.has(i) != goal.has(i),
            "input": rt.links.input.get(i).copied().unwrap_or(0.0),
            "weight": rt.links.weight.get(i).copied().unwrap_or(0.0),
            "retained": rt.links.retained.get(i).copied().unwrap_or(0.0),
            "threshold": rt.links.threshold.get(i).copied().unwrap_or(0.0),
            "cause": rt.links.cause.get(i).copied().unwrap_or(0),
            "at": rt.links.at.get(i).copied().unwrap_or(0),
            "material": rt.links.material.get(i).copied().unwrap_or(0),
            "edge": edge_val,
            "point": rt.links.centre.get(i).copied().unwrap_or([0.0; 3]),
        })
    } else {
        json!({
            "available": false,
            "failed": false,
            "pending": false,
            "input": 0.0,
            "weight": 0.0,
            "retained": 0.0,
            "threshold": 0.0,
            "cause": 0,
            "at": 0,
            "material": 0,
            "edge": 0,
            "point": [0.0, 0.0, 0.0],
        })
    }
}

#[derive(Clone, Debug, Default)]
pub struct Selection {
    pub bits: Flags,
    pub weights: Vec<f32>,
}

impl Selection {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_bonds(bonds: usize) -> Self {
        Self {
            bits: Flags::new(),
            weights: vec![0.0; bonds],
        }
    }

    pub fn mark(&mut self, i: usize, w: f32) {
        if w > 0.0 {
            self.bits.mark(i, true);
            if i >= self.weights.len() {
                self.weights.resize(i + 1, 0.0);
            }
            self.weights[i] = w;
        }
    }

    #[inline]
    pub fn weight(&self, i: usize) -> f32 {
        self.weights.get(i).copied().unwrap_or(0.0)
    }
}

/// Normalized shape distance metric:
/// `0` = uniform, `1` = sphere radius (`extent[0]`), `2` = box half-extents,
/// `3` = oriented slab half-axis, `4` = squared radial falloff.
pub fn distance(shape: u32, d: [f32; 3], extent: [f32; 3]) -> Result<f32, u32> {
    let dv = Vec3::from(d);
    let ev = Vec3::from(extent);
    Ok(match shape {
        0 => 0.0,
        1 if ev.x > 0.0 => sqrt_f32(dv.length_squared()) / ev.x,
        2 if extent.iter().all(|v| *v > 0.0) => (dv.x / ev.x)
            .abs()
            .max((dv.y / ev.y).abs())
            .max((dv.z / ev.z).abs()),
        3 if ev.length_squared() > 1.0e-12 => dv.dot(ev).abs() / ev.length_squared(),
        4 if ev.x > 0.0 => dv.length_squared() / (ev.x * ev.x),
        _ => return Err(RANGE),
    })
}

pub fn select(
    rt: &CollectionRuntime,
    g: &Graph,
    args: &Value,
    physics: &Physics,
) -> Result<Selection, u32> {
    if !rt.has_collection() {
        return Err(crate::ABSENT);
    }
    let material = arg_u32(args, "material");
    let group = arg_bitset(args, "group");
    let bond = arg_u32(args, "bond");
    let shape = arg_u32(args, "shape");
    let p = arg_vec3(args, "point");
    let ext = arg_vec3(args, "extent");
    let falloff = arg_f32(args, "falloff");
    let world_space = arg_bool(args, "world");

    if !group.is_subset_of(&g.bits) || !(0.0..=1.0).contains(&falloff) || shape > 4 {
        return Err(RANGE);
    }
    let poses = if world_space {
        let owners = rt.now_owners();
        Some(Poses::read(rt, &owners, physics))
    } else {
        None
    };
    let mut selected = Selection::with_bonds(g.b);
    let failed = &rt.links.goal;
    for i in 0..g.b {
        let mat_i = rt.links.material.get(i).copied().unwrap_or(0);
        if failed.has(i)
            || (material != 0 && material != mat_i)
            || (!group.is_empty() && !group.intersects(&g.edge[i]))
            || (bond != 0 && g.bonds[i] != bond)
        {
            continue;
        }
        let Some(member) = g.edge[i].first() else {
            return Err(MALFORMED);
        };
        if member >= g.n {
            return Err(MALFORMED);
        }
        let loc = rt.links.centre.get(i).copied().unwrap_or([0.0; 3]);
        let point = poses
            .as_ref()
            .map(|view| view.world(member, loc))
            .unwrap_or(loc);
        let diff = (Vec3::from(point) - Vec3::from(p)).to_array();
        let r = distance(shape, diff, ext)?;
        if r <= 1.0 {
            selected.mark(i, 1.0 - r * falloff);
        }
    }
    if selected.bits.count() == 0 {
        return Err(NO_MATCH);
    }
    Ok(selected)
}

pub fn preview(rt: Option<&CollectionRuntime>, args: &Value, physics: &Physics) -> Value {
    let (picked, code) = match rt {
        Some(r) if r.has_collection() => {
            let g = Graph::from_runtime(r);
            match select(r, &g, args, physics) {
                Ok(s) => (s, 0),
                Err(code) => (Selection::with_bonds(g.b), code),
            }
        }
        _ => (Selection::new(), crate::ABSENT),
    };
    json!({
        "affected": picked.bits.to_words_padded(3),
        "weights": picked.weights,
        "selected": picked.bits.count(),
        "code": code,
    })
}

/// Apply one damage pulse across `selection` in mode `0..=4`.
pub fn pulse(
    rt: &mut CollectionRuntime,
    g: &Graph,
    selection: &Selection,
    amount: f32,
    mode: u32,
    cause: u32,
    tick: u32,
) -> Reply {
    accumulate(rt, g, selection, amount, None, mode, cause, tick)
}

/// Accumulate bond loads (`uniform` or per-bond `loads`), stage goal breaks after preflight.
#[allow(clippy::too_many_arguments)]
pub fn accumulate(
    rt: &mut CollectionRuntime,
    g: &Graph,
    selection: &Selection,
    uniform: f32,
    loads: Option<&[f32]>,
    mode: u32,
    cause: u32,
    tick: u32,
) -> Reply {
    rt.links.normalize_len(g.b);
    let mut goal = rt.links.goal.clone();
    let previous = goal.clone();

    let mut cause_buf = rt.links.cause.clone();
    let mut input_buf = rt.links.input.clone();
    let mut weight_buf = rt.links.weight.clone();
    let mut retained_buf = rt.links.retained.clone();
    let mut at_buf = rt.links.at.clone();
    let mut threshold_buf = rt.links.threshold.clone();

    let mut count = 0u32;
    for i in 0..g.b {
        if !selection.bits.has(i) || goal.has(i) {
            continue;
        }
        let w = selection.weight(i);
        at_buf[i] = tick;
        let amount = loads.map_or(uniform, |all| all.get(i).copied().unwrap_or(0.0));
        input_buf[i] = amount;
        weight_buf[i] = w;
        cause_buf[i] = cause;
        let applied = amount * w;
        let threshold = threshold_buf[i];
        let broken = match mode {
            0 => {
                let damage = (retained_buf[i] * rt.links.retention[i] + applied).min(1.0e8);
                retained_buf[i] = damage;
                damage >= threshold
            }
            1 => applied * (0.5 + 0.5 * rt.links.brittle[i]) >= threshold,
            2 => {
                threshold_buf[i] = (threshold - applied).max(0.00001);
                applied >= threshold || retained_buf[i] >= threshold_buf[i]
            }
            3 => true,
            4 => {
                retained_buf[i] = (retained_buf[i] - applied).max(0.0);
                false
            }
            _ => return Reply::fail(RANGE),
        };
        if broken {
            goal.mark(i, true);
        }
        count += 1;
    }
    if count == 0 {
        return Reply::fail(NO_MATCH);
    }
    if previous != goal {
        if let Err(code) = g.preflight(rt, &goal, &rt.dispatch.goal_pins, false) {
            return Reply::fail(code);
        }
        rt.links.goal = goal.clone();
    }
    rt.links.cause = cause_buf;
    rt.links.input = input_buf;
    rt.links.weight = weight_buf;
    rt.links.retained = retained_buf;
    rt.links.at = at_buf;
    rt.links.threshold = threshold_buf;
    Reply::ok(count, tick + u32::from(goal != previous))
}

fn field_cmd(
    rt: &mut CollectionRuntime,
    g: &Graph,
    args: &Value,
    request_id: u32,
    tick: u32,
    physics: &Physics,
) -> Reply {
    let pick = match select(rt, g, args, physics) {
        Ok(s) => s,
        Err(code) => return Reply::fail(code),
    };
    let amount = arg_f32(args, "amount");
    let mode = arg_u32(args, "mode");
    let cause = arg_u32(args, "cause");
    let delay = arg_u32(args, "delay");
    let duration = arg_u32(args, "duration").max(1);
    if !(0.0..=1.0e5).contains(&amount) || mode > 4 || delay > 36_000 || duration > 36_000 {
        return Reply::fail(RANGE);
    }
    if duration == 1 && delay == 0 {
        return pulse(rt, g, &pick, amount, mode, cause, tick);
    }
    timeline::enqueue(
        rt, request_id, tick, &pick, amount, mode, cause, delay, duration,
    )
}

/// Test each restoration slot for obstructions via `world::Physics::query` (`PhysicsQuery::Overlap`).
/// Ignores holders and members being restored, never unrelated bodies.
pub fn clearance(
    rt: &CollectionRuntime,
    g: &Graph,
    group: &BitSet,
    physics: &Physics,
    terrain: &Terrain,
) -> Result<(), u32> {
    shifted(rt, g, group, [0.0; 3], physics, terrain)
}

pub fn shifted(
    rt: &CollectionRuntime,
    g: &Graph,
    group: &BitSet,
    shift: [f32; 3],
    physics: &Physics,
    terrain: &Terrain,
) -> Result<(), u32> {
    if !g.valid(group) || g.free {
        return Err(RANGE);
    }
    if let Some(ref parent) = rt.collection.support
        && !physics.pose(parent).is_some_and(|x| x.enabled)
    {
        return Err(MISSING);
    }
    let owners = rt.now_owners();
    let (p0, q) = transform(rt, physics);
    let p = p0 + Vec3::from(shift);
    let mask = rt.collection.mask;
    let layer = rt.collection.layer;
    let q_arr = q.to_array();
    let query_limit = g
        .n
        .saturating_add(64)
        .min(physics.max_bodies().saturating_add(1))
        .max(1);

    for i in group.iter() {
        let half = rt.collection.radius.get(i).copied().unwrap_or([0.0; 3]);
        if half.iter().any(|v| *v < 0.001) {
            return Err(RANGE);
        }
        let local = rt.collection.local.get(i).copied().unwrap_or([0.0; 3]);
        let query = PhysicsQuery::Overlap {
            shape: Shape::Box {
                half_extents: half.map(|x| (x - 0.0005).max(0.001)),
            },
            translation: (p + q * Vec3::from(local)).to_array(),
            rotation: q_arr,
            filter: QueryFilter {
                layer,
                mask,
                ignore: None,
                sensors: false,
                terrain: false,
                limit: query_limit,
                hit_regions: false,
            },
        };
        let hits = physics.query(terrain, &query).map_err(|_| RANGE)?;
        if hits.len() >= query_limit {
            return Err(BLOCKED);
        }
        for hit in &hits {
            if hit.penetration <= 0.0001 {
                continue;
            }
            let own = (0..g.n).any(|j| {
                g.hold[j].as_deref() == Some(hit.id.as_str())
                    || (owners[j].as_deref() == Some(hit.id.as_str()) && group.has(j))
            });
            if !own {
                return Err(BLOCKED);
            }
        }
    }
    Ok(())
}

fn reconfigure(
    rt: &mut CollectionRuntime,
    g: &Graph,
    tick: u32,
    method: &str,
    args: &Value,
    physics: &Physics,
    terrain: &Terrain,
) -> Reply {
    rt.links.normalize_len(g.b);
    rt.dispatch.normalize_len(g.n);
    let mut goal = rt.links.goal.clone();
    let mut pins = rt.dispatch.goal_pins.clone();
    let before = goal.clone();
    let original = pins.clone();
    let mut mask = BitSet::new();
    let mut cause = 0u32;
    let mut restore = false;

    match method {
        "detach" => {
            let group = arg_bitset(args, "group");
            let bond = arg_u32(args, "bond");
            if group.is_empty() == (bond == 0) || !group.is_subset_of(&g.bits) {
                return Reply::fail(RANGE);
            }
            cause = arg_u32(args, "cause");
            if bond != 0 {
                let Some(i) = g.index(bond) else {
                    return Reply::fail(NO_MATCH);
                };
                goal.mark(i, true);
            } else {
                pins.difference_with(&group);
                for i in 0..g.b {
                    if g.edge[i].intersection(&group).count() == 1 {
                        goal.mark(i, true);
                    }
                }
            }
        }
        "anchor" => {
            let group = arg_bitset(args, "group");
            if !g.valid(&group) || g.free {
                return Reply::fail(RANGE);
            }
            if arg_bool(args, "release") {
                pins.difference_with(&group);
            } else {
                if !group.is_subset_of(&rt.dispatch.supported) {
                    return Reply::fail(CONFLICT);
                }
                pins.union_with(&group);
            }
        }
        "connect" => {
            let Some(i) = g.index(arg_u32(args, "bond")) else {
                return Reply::fail(NO_MATCH);
            };
            if !g.edge[i].is_subset_of(&rt.dispatch.supported) {
                return Reply::fail(CONFLICT);
            }
            goal.mark(i, false);
        }
        "restore" => {
            mask = arg_bitset(args, "group");
            if mask.is_empty() {
                mask = g.bits.clone();
            }
            if !g.valid(&mask) || g.free {
                return Reply::fail(RANGE);
            }
            if rt.dispatch.effective != 0
                || goal != rt.links.failed
                || pins != rt.dispatch.pins
                || !rt.dispatch.impulse_part.is_empty()
            {
                return Reply::fail(BUSY);
            }
            let kept = g.bits.difference(&mask);
            let outside = kept.difference(&rt.dispatch.supported);
            for i in 0..g.b {
                if g.edge[i].intersects(&mask) {
                    if g.edge[i].intersects(&outside) {
                        return Reply::fail(CONFLICT);
                    }
                    goal.mark(i, false);
                }
            }
            pins.difference_with(&mask);
            pins.union_with(&mask.intersection(&rt.collection.original));
            if let Err(code) = clearance(rt, g, &mask, physics, terrain) {
                return Reply::fail(code);
            }
            restore = true;
        }
        _ => return Reply::fail(RANGE),
    }

    let count = if restore {
        mask.count()
    } else {
        goal.changed(&before).count() + pins.symmetric_difference(&original).count()
    };
    if count == 0 {
        return Reply::fail(NO_MATCH);
    }
    if let Err(code) = g.preflight(rt, &goal, &pins, restore) {
        return Reply::fail(code);
    }
    if restore {
        if !g
            .solve(&goal, &pins)
            .is_ok_and(|next| mask.is_subset_of(&next.supported))
        {
            return Reply::fail(CONFLICT);
        }
        rt.links.goal = goal;
        rt.dispatch.goal_pins = pins;
        rt.dispatch.restoring = mask;
        return Reply::ok(count, tick + 1);
    }
    for i in 0..g.b {
        if before.has(i) != goal.has(i) {
            rt.links.at[i] = tick;
            rt.links.input[i] = 0.0;
            rt.links.weight[i] = 1.0;
            rt.links.cause[i] = cause;
            if !goal.has(i) {
                rt.links.retained[i] = 0.0;
                rt.links.threshold[i] = rt.links.original[i];
            }
        }
    }
    rt.links.goal = goal;
    if pins != original {
        let diff = pins.symmetric_difference(&original);
        for i in diff.iter() {
            if i < rt.dispatch.pin_cause.len() {
                rt.dispatch.pin_cause[i] = cause;
            }
        }
    }
    rt.dispatch.goal_pins = pins;
    Reply::ok(count, tick + 1)
}

pub fn command(
    rt: &mut CollectionRuntime,
    method: &str,
    args: &Value,
    request_id: u32,
    tick: u32,
    physics: &Physics,
    terrain: &Terrain,
) -> Reply {
    if !rt.dispatch.restoring.is_empty() {
        return Reply::fail(BUSY);
    }
    if method == "cancel" {
        return timeline::cancel(rt, arg_u32(args, "field"), tick);
    }
    if method == "impulse" {
        let group = arg_bitset(args, "group");
        let valid_bits = BitSet::low(rt.collection.count as usize);
        if group.count() != 1 || !group.is_subset_of(&valid_bits) {
            return Reply::fail(RANGE);
        }
        if !rt.dispatch.impulse_part.is_empty() {
            return Reply::fail(BUSY);
        }
        let vec = arg_vec3(args, "vector");
        if !vec.iter().all(|v| v.is_finite() && (-1.0e6..=1.0e6).contains(v)) {
            return Reply::fail(RANGE);
        }
        let future = rt.dispatch.effective == tick;
        let support = if future {
            &rt.dispatch.next_supported
        } else {
            &rt.dispatch.supported
        };
        if group.intersects(support) {
            return Reply::fail(AUTHORITY);
        }
        rt.dispatch.impulse_part = group;
        rt.dispatch.impulse_point = arg_vec3(args, "point");
        rt.dispatch.impulse = vec;
        return Reply::ok(1, tick);
    }
    let g = Graph::from_runtime(rt);
    if method == "apply" {
        field_cmd(rt, &g, args, request_id, tick, physics)
    } else {
        reconfigure(rt, &g, tick, method, args, physics, terrain)
    }
}

/// Finalize a restoration at the committed handoff boundary.
pub fn finish_restore(
    rt: &mut CollectionRuntime,
    g: &Graph,
    group: &BitSet,
    tick: u32,
    physics: &Physics,
    terrain: &Terrain,
) -> Result<(), u32> {
    clearance(rt, g, group, physics, terrain)?;
    rt.links.normalize_len(g.b);
    for i in 0..g.b {
        if !g.edge[i].intersects(group) {
            continue;
        }
        rt.links.at[i] = tick;
        rt.links.input[i] = 0.0;
        rt.links.weight[i] = 1.0;
        rt.links.cause[i] = 0;
        rt.links.retained[i] = 0.0;
        rt.links.threshold[i] = rt.links.original[i];
    }
    timeline::restore(rt, g, group, tick);
    Ok(())
}

/// Helper for computing world-space center of mass of a physics body.
pub fn world_center_of_mass(
    translation: [f32; 3],
    rotation: [f32; 4],
    local_com: [f32; 3],
) -> [f32; 3] {
    let p = Vec3::from(translation);
    let q = quat_from_arr(rotation);
    (p + q * Vec3::from(local_com)).to_array()
}
