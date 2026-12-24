//! Separation requests, damage accumulation modes, restoration clearance via
//! `world::Physics::query` (`PhysicsQuery::Overlap`), and bounded material response.

use crate::graph::{Graph, Poses, quat_from_arr, transform};
use crate::requests::{arg_bool, arg_f32, arg_set, arg_u32, arg_vec3};
use crate::sets::{Flags, PartSet, Size};
use crate::sim::CollectionRuntime;
use crate::timeline;
use crate::{
    AUTHORITY, B, BLOCKED, BUSY, CONFLICT, MALFORMED, MAX_PARTS, MISSING, NO_MATCH, RANGE, Reply,
};
use glam::Vec3;
use serde_json::{Value, json};
use world::physics::{PhysicsQuery, QueryFilter, Shape};
use world::{Physics, Terrain};

#[inline]
pub fn sqrt_f32(x: f32) -> f32 {
    if x <= 0.0 { 0.0 } else { libm::sqrtf(x) }
}

pub fn connection(rt: Option<&CollectionRuntime>, bond_key: u32) -> Value {
    let found = rt
        .filter(|r| r.has_collection())
        .and_then(|r| r.graph().index(bond_key).map(|i| (r, i)));
    if let Some((rt, i)) = found {
        let (failed, goal) = (&rt.links.failed, &rt.links.goal);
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
            "edge": rt.links.edge.get(i).copied().unwrap_or_default().to_json(),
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

/// Bonds that a pulse loads, each with its share.
#[derive(Clone, Debug)]
pub struct Selection {
    pub bits: Flags,
    pub weights: Vec<f32>,
}

impl Selection {
    /// Nothing selected out of `bonds`. The rows are never fewer than those of a small assembly.
    pub fn new(bonds: usize) -> Self {
        let rows = bonds.max(B);
        Self {
            bits: Flags::sized(rows),
            weights: vec![0.0; rows],
        }
    }

    pub fn mark(&mut self, i: usize, w: f32) {
        if i < self.weights.len() && w > 0.0 {
            self.bits.mark(i, true);
            self.weights[i] = w;
        }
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
    let group = arg_set(args, "group")?;
    let bond = arg_u32(args, "bond");
    let shape = arg_u32(args, "shape");
    let p = arg_vec3(args, "point");
    let ext = arg_vec3(args, "extent");
    let falloff = arg_f32(args, "falloff");
    let world_space = arg_bool(args, "world");

    if !group.within(&g.bits) || !(0.0..=1.0).contains(&falloff) || shape > 4 {
        return Err(RANGE);
    }
    let poses = if world_space {
        Some(Poses::read(rt, g, &g.owners(&rt.dispatch.now), physics))
    } else {
        None
    };
    let mut selected = Selection::new(g.b);
    let failed = &rt.links.goal;
    let anywhere = group.is_empty();
    for i in 0..g.b {
        let mat_i = rt.links.material.get(i).copied().unwrap_or(0);
        if failed.has(i)
            || (material != 0 && material != mat_i)
            || (bond != 0 && g.bonds[i] != bond)
        {
            continue;
        }
        let ends = g.edge[i].ok_or(MALFORMED)?.map(|part| part as usize);
        if !anywhere && !ends.iter().any(|part| group.has(*part)) {
            continue;
        }
        let member = ends[0];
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
            let g = r.graph();
            match select(r, &g, args, physics) {
                Ok(s) => (s, 0),
                Err(code) => (Selection::new(g.b), code),
            }
        }
        _ => (
            Selection::new(rt.map_or(B, |rt| Size::of(&rt.collection).bonds)),
            crate::ABSENT,
        ),
    };
    json!({
        "affected": picked.bits,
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
    /// What one bond gets if no body is missing for what then breaks.
    struct Hit {
        bond: usize,
        amount: f32,
        retained: f32,
        threshold: f32,
    }
    let links = &rt.links;
    let mut goal = links.goal.clone();
    let mut hits = Vec::with_capacity(selection.bits.count() as usize);
    let mut breaks = false;
    for i in selection.bits.iter().take_while(|i| *i < g.b) {
        if goal.has(i) {
            continue;
        }
        let amount = loads.map_or(uniform, |all| all[i]);
        let applied = amount * selection.weights[i];
        let (mut retained, mut threshold) = (links.retained[i], links.threshold[i]);
        let broken = match mode {
            0 => {
                retained = (retained * links.retention[i] + applied).min(1.0e8);
                retained >= threshold
            }
            1 => applied * (0.5 + 0.5 * links.brittle[i]) >= threshold,
            2 => {
                let whole = applied >= threshold;
                threshold = (threshold - applied).max(0.00001);
                whole || retained >= threshold
            }
            3 => true,
            4 => {
                retained = (retained - applied).max(0.0);
                false
            }
            _ => return Reply::fail(RANGE),
        };
        goal.mark(i, broken);
        breaks |= broken;
        hits.push(Hit {
            bond: i,
            amount,
            retained,
            threshold,
        });
    }
    if hits.is_empty() {
        return Reply::fail(NO_MATCH);
    }
    if breaks {
        if let Err(code) = g.preflight(rt, &goal, &rt.dispatch.goal_pins, false) {
            return Reply::fail(code);
        }
        rt.links.goal = goal;
    }
    let links = &mut rt.links;
    for Hit {
        bond,
        amount,
        retained,
        threshold,
    } in &hits
    {
        links.at[*bond] = tick;
        links.input[*bond] = *amount;
        links.weight[*bond] = selection.weights[*bond];
        links.cause[*bond] = cause;
        links.retained[*bond] = *retained;
        links.threshold[*bond] = *threshold;
    }
    Reply::ok(hits.len() as u32, tick + u32::from(breaks))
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
    group: &PartSet,
    physics: &Physics,
    terrain: &Terrain,
) -> Result<(), u32> {
    shifted(rt, g, group, [0.0; 3], physics, terrain)
}

pub fn shifted(
    rt: &CollectionRuntime,
    g: &Graph,
    group: &PartSet,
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
    let owners = g.owners(&rt.dispatch.now);
    let (p0, q) = transform(rt, physics);
    let p = p0 + Vec3::from(shift);
    let mask = rt.collection.mask;
    let layer = rt.collection.layer;
    let q_arr = q.to_array();

    const CLEARANCE_OVERLAP_LIMIT: usize = 4096;
    let limit = CLEARANCE_OVERLAP_LIMIT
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
                limit,
                hit_regions: false,
                subtick: None,
            },
        };
        let hits = physics.query(terrain, &query).map_err(|_| RANGE)?;
        for hit in &hits {
            if hit.penetration <= 0.0001 {
                continue;
            }
            let own = g.slot(&hit.id).is_some_and(|slot| {
                g.row(slot).is_none() || owners.parts(slot).any(|part| group.has(part))
            });
            if !own {
                return Err(BLOCKED);
            }
        }
        if hits.len() >= limit && physics.len() > limit {
            return Err(BLOCKED);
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
    let mut goal = rt.links.goal.clone();
    let mut pins = rt.dispatch.goal_pins.clone();
    let mut mask = PartSet::sized(g.n);
    let mut cause = 0u32;
    let mut restore = false;
    let mut group = match arg_set(args, "group") {
        Ok(group) => group,
        Err(code) => return Reply::fail(code),
    };
    group.fit(g.n);

    match method {
        "detach" => {
            let bond = arg_u32(args, "bond");
            if group.is_empty() == (bond == 0) || !group.within(&g.bits) {
                return Reply::fail(RANGE);
            }
            cause = arg_u32(args, "cause");
            if bond != 0 {
                let Some(i) = g.index(bond) else {
                    return Reply::fail(NO_MATCH);
                };
                goal.mark(i, true);
            } else {
                pins.remove(&group);
                for part in group.iter() {
                    for [bond, _] in g
                        .links(part)
                        .iter()
                        .filter(|[_, other]| !group.has(*other as usize))
                    {
                        goal.mark(*bond as usize, true);
                    }
                }
            }
        }
        "anchor" => {
            if !g.valid(&group) || g.free {
                return Reply::fail(RANGE);
            }
            if arg_bool(args, "release") {
                pins.remove(&group);
            } else {
                if !group.within(&rt.dispatch.supported) {
                    return Reply::fail(CONFLICT);
                }
                pins.add(&group);
            }
        }
        "connect" => {
            let Some(i) = g.index(arg_u32(args, "bond")) else {
                return Reply::fail(NO_MATCH);
            };
            let supported = |part: u32| rt.dispatch.supported.has(part as usize);
            if !g.edge[i].is_some_and(|ends| ends.into_iter().all(supported)) {
                return Reply::fail(CONFLICT);
            }
            goal.mark(i, false);
        }
        "restore" => {
            mask = if group.is_empty() {
                g.bits.clone()
            } else {
                group
            };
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
            for part in mask.iter() {
                for [bond, other] in g.links(part) {
                    let other = *other as usize;
                    if !mask.has(other) && !rt.dispatch.supported.has(other) {
                        return Reply::fail(CONFLICT);
                    }
                    goal.mark(*bond as usize, false);
                }
            }
            pins.remove(&mask);
            let mut anchors = rt.collection.original.clone();
            anchors.keep(&mask);
            pins.add(&anchors);
            if let Err(code) = clearance(rt, g, &mask, physics, terrain) {
                return Reply::fail(code);
            }
            restore = true;
        }
        _ => return Reply::fail(RANGE),
    }

    let bonds = goal.changed(&rt.links.goal);
    let anchors = pins.changed(&rt.dispatch.goal_pins);
    let count = if restore {
        mask.count()
    } else {
        bonds.count() + anchors.count()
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
            .is_ok_and(|next| mask.within(&next.supported))
        {
            return Reply::fail(CONFLICT);
        }
        rt.links.goal = goal;
        rt.dispatch.goal_pins = pins;
        rt.dispatch.restoring = mask;
        return Reply::ok(count, tick + 1);
    }
    for i in bonds.iter().take_while(|i| *i < g.b) {
        rt.links.at[i] = tick;
        rt.links.input[i] = 0.0;
        rt.links.weight[i] = 1.0;
        rt.links.cause[i] = cause;
        if !goal.has(i) {
            rt.links.retained[i] = 0.0;
            rt.links.threshold[i] = rt.links.original[i];
        }
    }
    rt.links.goal = goal;
    for i in anchors.iter().take_while(|i| *i < g.n) {
        rt.dispatch.pin_cause[i] = cause;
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
        let Ok(group) = arg_set(args, "group") else {
            return Reply::fail(RANGE);
        };
        let part = group.first().unwrap_or(MAX_PARTS);
        if group.count() != 1 || part >= rt.collection.count as usize {
            return Reply::fail(RANGE);
        }
        if !rt.dispatch.impulse_part.is_empty() {
            return Reply::fail(BUSY);
        }
        let vec = arg_vec3(args, "vector");
        if !vec
            .iter()
            .all(|v| v.is_finite() && (-1.0e6..=1.0e6).contains(v))
        {
            return Reply::fail(RANGE);
        }
        let future = rt.dispatch.effective == tick;
        let support = if future {
            &rt.dispatch.next_supported
        } else {
            &rt.dispatch.supported
        };
        if support.has(part) {
            return Reply::fail(AUTHORITY);
        }
        rt.dispatch.impulse_part.clear();
        rt.dispatch.impulse_part.mark(part, true);
        rt.dispatch.impulse_point = arg_vec3(args, "point");
        rt.dispatch.impulse = vec;
        return Reply::ok(1, tick);
    }
    let g = rt.graph();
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
    group: &PartSet,
    tick: u32,
    physics: &Physics,
    terrain: &Terrain,
) -> Result<(), u32> {
    clearance(rt, g, group, physics, terrain)?;
    for i in 0..g.b {
        if !g.touches(i, group) {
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
