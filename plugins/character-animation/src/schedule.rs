//! Deterministic spatial budget scheduler for attention gaze layers.
//!
//! No camera state, real time, or frame rate affects selection. Supports reserved slots,
//! hysteresis margin, distance radius, disjoint partner pairs, and optional 2-epoch
//! root heading history for bearing reconstruction upon re-entry.

use crate::impl_bin_struct;
use crate::math::{
    ActorPose, V2, V3, V4, actor_pose, len_sq, rot, signed_angle_2d, smooth, sqrt_f32, sub,
};
use crate::schema::{AttentionPlanComponent, MAX_ATTENTION_CHANGES, MAX_ATTENTION_SLOTS};
use std::collections::{BTreeMap, BTreeSet};
use std::f32::consts::FRAC_PI_2;
use world::arcade::Presentation;
use world::physics::Physics;

#[derive(Clone, Debug, Default, PartialEq)]
struct Unit {
    first: String,
    second: Option<String>,
    cost: f32,
}

impl Unit {
    fn len(&self) -> usize {
        if self.second.is_some() { 2 } else { 1 }
    }

    fn append(&self, out: &mut Vec<String>) {
        out.push(self.first.clone());
        if let Some(sec) = &self.second {
            out.push(sec.clone());
        }
    }
}

#[derive(Default)]
struct Ranked {
    units: Vec<Unit>,
}

impl Ranked {
    fn visit(&mut self, unit: Unit, cap: usize) {
        let pos = self
            .units
            .iter()
            .position(|other| {
                unit.cost < other.cost || (unit.cost == other.cost && unit.first < other.first)
            })
            .unwrap_or(self.units.len());
        if pos < cap {
            self.units.insert(pos, unit);
            if self.units.len() > cap {
                self.units.truncate(cap);
            }
        }
    }

    fn pack(&self, slots: usize) -> Vec<String> {
        let mut actors = Vec::new();
        for unit in &self.units {
            if actors.len() + unit.len() <= slots {
                unit.append(&mut actors);
            }
        }
        actors
    }
}

fn build_pair_map(
    actors: &BTreeSet<String>,
    pairs: &[Option<String>],
) -> Result<BTreeMap<String, String>, i32> {
    let mut out = BTreeMap::new();
    for pair in pairs.chunks_exact(2) {
        let a = pair[0].as_deref().filter(|s| !s.is_empty());
        let b = pair[1].as_deref().filter(|s| !s.is_empty());
        match (a, b) {
            (None, None) => continue,
            (Some(x), Some(y)) if x != y => {
                if !actors.contains(x) || !actors.contains(y) {
                    return Err(78);
                }
                if out.contains_key(x) || out.contains_key(y) {
                    return Err(78);
                }
                out.insert(x.to_owned(), y.to_owned());
                out.insert(y.to_owned(), x.to_owned());
            }
            _ => return Err(78),
        }
    }
    Ok(out)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Window {
    pub active: Vec<String>,
    pub entering: Vec<String>,
    pub leaving: Vec<String>,
    pub epoch: u32,
    pub start: u32,
    pub fade: u32,
}

impl Window {
    pub fn visit(&self, tick: u32, mut use_actor: impl FnMut(&str, f32, bool) -> i32) -> i32 {
        let progress =
            smooth((tick.saturating_sub(self.start) as f32 + 1.0) / self.fade.max(1) as f32);
        for actor in &self.active {
            let fresh = self.epoch == 1 || self.entering.iter().any(|e| e == actor);
            let code = use_actor(
                actor,
                if fresh { progress } else { 1.0 },
                fresh && self.start == tick,
            );
            if code != 0 {
                return code;
            }
        }
        if progress < 1.0 {
            for actor in &self.leaving {
                let code = use_actor(actor, 1.0 - progress, false);
                if code != 0 {
                    return code;
                }
            }
        }
        0
    }

    fn load(plan: &AttentionPlanComponent) -> Self {
        let collect = |v: &[Option<String>]| -> Vec<String> {
            v.iter()
                .filter_map(|s| s.as_deref().filter(|t| !t.is_empty()).map(str::to_owned))
                .collect()
        };
        Self {
            active: collect(&plan.active),
            entering: collect(&plan.entering),
            leaving: collect(&plan.leaving),
            epoch: plan.epoch,
            start: plan.sample_tick,
            fade: plan.blend_ticks,
        }
    }

    fn store(&self, plan: &mut AttentionPlanComponent) {
        plan.active = self.active.iter().cloned().map(Some).collect();
        plan.entering = self.entering.iter().cloned().map(Some).collect();
        plan.leaving = self.leaving.iter().cloned().map(Some).collect();
        plan.epoch = self.epoch;
        plan.sample_tick = self.start;
        plan.blend_ticks = self.fade;
    }
}

/// Root pose sample retained from distance ranking for upright horizontal bearing reconstruction.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RootSample {
    pub position: V3,
    pub rotation: V4,
}

impl_bin_struct!(RootSample { position, rotation });

impl RootSample {
    fn local_direction(self, point: V3) -> Option<V2> {
        let front = rot(self.rotation, [0.0, 0.0, 1.0]);
        let d = sub(point, self.position);
        let q = [
            d[0] * front[2] - d[2] * front[0],
            d[0] * front[0] + d[2] * front[2],
        ];
        if len_sq(q) < 1e-6 { None } else { Some(q) }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct EpochRecord {
    pub tick: u32,
    pub roots: BTreeMap<String, RootSample>,
}

impl_bin_struct!(EpochRecord { tick, roots });

/// Two-epoch root pose history for optional `headingHistory` reconstruction (unbounded cast).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HeadingHistory {
    pub owner: Option<String>,
    pub index: u32,
    pub records: [EpochRecord; 2],
}

impl_bin_struct!(HeadingHistory {
    owner,
    index,
    records
});

impl HeadingHistory {
    fn begin(&mut self, owner: &str, tick: u32, enabled: bool, reset: bool) {
        let current_tick = self.records[self.index as usize].tick;
        if !enabled {
            if current_tick != tick {
                self.owner = None;
            }
            return;
        }
        if current_tick == tick && self.owner.is_some() {
            // Multiple AttentionPlans sampling on the same tick share this tick's epoch record.
            return;
        }
        if self.owner.is_none() || (reset && current_tick != tick) {
            self.owner = Some(owner.to_owned());
            self.records[0] = EpochRecord::default();
            self.records[1] = EpochRecord::default();
        }
        self.index ^= 1;
        let next = &mut self.records[self.index as usize];
        next.roots.clear();
        next.tick = tick;
    }

    fn observe(&mut self, actor: &str, pose: &ActorPose) {
        if self.owner.is_none() {
            return;
        }
        let e = &mut self.records[self.index as usize];
        e.roots.insert(
            actor.to_owned(),
            RootSample {
                position: pose.translation.to_array(),
                rotation: pose.rotation.to_array(),
            },
        );
    }

    pub fn bearing(&self, actor: &str, tick: u32, point: V3) -> Option<(u32, f32)> {
        self.owner.as_ref()?;
        let current = &self.records[self.index as usize];
        let prior = &self.records[(self.index ^ 1) as usize];
        if current.tick != tick || prior.tick == 0 || prior.tick >= tick || tick - prior.tick > 60 {
            return None;
        }
        let now_root = current.roots.get(actor)?;
        let then_root = prior.roots.get(actor)?;
        let now = now_root.local_direction(point)?;
        let then = then_root.local_direction(point)?;
        let delta = signed_angle_2d(now, then);
        if delta.abs() > FRAC_PI_2 {
            return None;
        }
        Some((tick - prior.tick, delta))
    }
}

#[allow(clippy::too_many_arguments)]
pub fn select(
    owner_id: &str,
    plan: &mut AttentionPlanComponent,
    tick: u32,
    actors: &BTreeSet<String>,
    committed: bool,
    history: &mut HeadingHistory,
    physics: &Physics,
    poses: &BTreeMap<String, Presentation>,
) -> Result<Window, i32> {
    let prior = Window::load(plan);
    if committed {
        return Ok(prior);
    }
    let step = plan.interval.max(prior.fade);
    if prior.epoch != 0 && tick.saturating_sub(prior.start) < step {
        return Ok(prior);
    }

    let focus = match plan.anchor.as_deref().filter(|s| !s.is_empty()) {
        None => plan.point,
        Some(anchor) => {
            let p = actor_pose(anchor, physics, poses).ok_or(75)?;
            p.world_point(plan.point)
        }
    };

    let keep: Vec<&str> = plan
        .keep
        .iter()
        .filter_map(|k| k.as_deref().filter(|s| !s.is_empty()))
        .collect();
    let slots = plan.slots as usize;
    let exchanges = plan.changes as usize;
    let margin = plan.margin;
    if slots == 0 || slots > MAX_ATTENTION_SLOTS || exchanges == 0 || exchanges > MAX_ATTENTION_CHANGES
    {
        return Err(76);
    }
    let radius = plan.radius;
    let mates = build_pair_map(actors, &plan.pairs)?;
    history.begin(owner_id, tick, plan.heading_history, prior.epoch == 0);

    let mut best = Ranked::default();
    let mut retained = Ranked::default();
    let mut fixed = 0usize;
    let mut eligible = 0usize;
    let mut matched = 0usize;

    for actor in actors {
        let mate = mates.get(actor);
        if let Some(m) = mate
            && m.as_str() < actor.as_str()
        {
            continue;
        }
        let already = prior.active.iter().any(|a| a == actor);
        if let Some(m) = mate {
            if slots < 2 || exchanges < 2 {
                return Err(76);
            }
            if already != prior.active.iter().any(|a| a == m) {
                return Err(78);
            }
        }
        let actor_kept = keep.contains(&actor.as_str());
        let mate_kept = mate.is_some_and(|m| keep.contains(&m.as_str()));
        let pinned = actor_kept || mate_kept;
        let size = if mate.is_some() { 2 } else { 1 };
        let score = if pinned {
            fixed += size;
            matched += usize::from(actor_kept) + usize::from(mate_kept);
            -1.0
        } else {
            let mut distance = |who: &str| -> Result<f32, i32> {
                let pose = actor_pose(who, physics, poses).ok_or(75)?;
                history.observe(who, &pose);
                Ok(len_sq(sub(pose.translation.to_array(), focus)))
            };
            let mut d = distance(actor)?;
            if let Some(m) = mate {
                d = d.min(distance(m)?);
            }
            if !already && radius > 0.0 && d > radius * radius {
                continue;
            }
            (sqrt_f32(d) - if already { margin } else { 0.0 }).max(0.0)
        };
        let unit = Unit {
            first: actor.clone(),
            second: mate.cloned(),
            cost: score,
        };
        if radius <= 0.0 || score <= radius {
            eligible += size;
            best.visit(unit.clone(), slots);
        }
        if already {
            retained.visit(unit, MAX_ATTENTION_SLOTS);
        }
    }
    if fixed > slots || matched != keep.len() {
        return Err(77);
    }

    let wanted = best.pack(slots);
    let mut next = Window {
        epoch: prior.epoch.saturating_add(1),
        start: tick,
        fade: plan.fade,
        ..Default::default()
    };
    if prior.epoch == 0 {
        next.active = wanted;
    } else {
        for unit in retained.units.iter().rev() {
            if next.leaving.len() + unit.len() <= exchanges
                && !wanted.iter().any(|w| w == &unit.first)
            {
                unit.append(&mut next.leaving);
            } else {
                unit.append(&mut next.active);
            }
        }
        for unit in &best.units {
            if !wanted.iter().any(|w| w == &unit.first)
                || next.active.iter().any(|a| a == &unit.first)
            {
                continue;
            }
            if next.active.len() + unit.len() <= slots
                && next.entering.len() + unit.len() <= exchanges
            {
                unit.append(&mut next.active);
                unit.append(&mut next.entering);
            }
        }
    }
    plan.eligible = eligible as u32;
    next.store(plan);
    plan.focus = focus;
    plan.population = actors.len() as u32;
    Ok(next)
}
