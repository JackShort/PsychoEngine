//! Deterministic spatial budget. The caller supplies its members and plan.
//! No camera state, real time or visible-frame length affects this schedule.
use crate::{geometry::*, *};
const MAX: usize = 32;
const CHANGES: usize = 8;
type Actors = [u32; MAX];
type Batch = [u32; CHANGES];

/// Sorted units cost one or two controls. Rank by distance to the closer
/// partner, tying on the smaller numeric entity key. Partners never compete.
#[derive(Clone, Copy, Default)]
struct Unit {
    first: u32,
    second: u32,
    cost: f32,
}
impl Unit {
    fn len(self) -> usize {
        if self.second == 0 { 1 } else { 2 }
    }
    fn append(self, out: &mut [u32], n: &mut usize) {
        out[*n] = self.first;
        if self.second != 0 {
            out[*n + 1] = self.second;
        }
        *n += self.len();
    }
}
#[derive(Default)]
struct Ranked {
    units: [Unit; MAX],
    count: usize,
}
impl Ranked {
    fn visit(&mut self, unit: Unit, cap: usize) {
        let mut j = self.count;
        while j > 0 {
            let other = self.units[j - 1];
            if unit.cost > other.cost || (unit.cost == other.cost && unit.first >= other.first) {
                break;
            }
            if j < cap {
                self.units[j] = other;
            }
            j -= 1;
        }
        if j < cap {
            self.units[j] = unit;
            self.count = (self.count + 1).min(cap);
        }
    }
    fn pack(&self, slots: usize) -> Actors {
        let mut actors = [0; MAX];
        let mut count = 0;
        for &unit in &self.units[..self.count] {
            if count + unit.len() <= slots {
                unit.append(&mut actors, &mut count);
            }
        }
        actors
    }
}

// O(1) expected lookup with at most 256 entries at a load of 1/2.
// Never depend on the enumeration being sorted or on persistent host handles.
const MEMBERS: usize = 256;
fn paired(actors: &[u32], pairs: &[u32; MEMBERS]) -> Result<[u32; MEMBERS], i32> {
    let mut out = [0; MEMBERS];
    if pairs.iter().all(|&v| v == 0) {
        return Ok(out);
    }
    let mut table = [0u16; MEMBERS * 2];
    let addr = |v: u32| v.wrapping_mul(0x9e37_79b9).wrapping_shr(23) as usize;
    for (i, actor) in actors.iter().copied().enumerate() {
        let mut k = addr(actor);
        while table[k] != 0 {
            k = (k + 1) & 511;
        }
        table[k] = (i + 1) as u16;
    }
    let mut connect = |actor: u32, partner: u32| -> Result<(), i32> {
        let mut k = addr(actor);
        while table[k] != 0 {
            let i = table[k] as usize - 1;
            if actors[i] == actor {
                if out[i] != 0 {
                    return Err(78);
                }
                out[i] = partner;
                return Ok(());
            }
            k = (k + 1) & 511;
        }
        Err(78)
    };
    for pair in pairs.chunks_exact(2) {
        let (a, b) = (pair[0], pair[1]);
        if a == 0 && b == 0 {
            continue;
        }
        if a == 0 || b == 0 || a == b {
            return Err(78);
        }
        connect(a, b)?;
        connect(b, a)?;
    }
    Ok(out)
}

#[derive(Default)]
pub struct Window {
    active: Actors,
    entering: Batch,
    leaving: Batch,
    epoch: u32,
    start: u32,
    fade: u32,
}
impl Window {
    pub fn visit(&self, tick: u32, mut use_actor: impl FnMut(u32, f32, bool) -> i32) -> i32 {
        let progress =
            smooth((tick.saturating_sub(self.start) as f32 + 1.) / self.fade.max(1) as f32);
        for &actor in &self.active {
            if actor == 0 {
                continue;
            }
            let fresh = self.epoch == 1 || self.entering.contains(&actor);
            let code = use_actor(
                actor,
                if fresh { progress } else { 1. },
                fresh && self.start == tick,
            );
            if code != 0 {
                return code;
            }
        }
        if progress < 1. {
            for &actor in &self.leaving {
                if actor == 0 {
                    continue;
                }
                let code = use_actor(actor, 1. - progress, false);
                if code != 0 {
                    return code;
                }
            }
        }
        0
    }
    fn load(id: u32, plan: u32) -> Self {
        Self {
            active: component(id, plan, "active"),
            entering: component(id, plan, "entering"),
            leaving: component(id, plan, "leaving"),
            epoch: component(id, plan, "epoch"),
            start: component(id, plan, "sampleTick"),
            fade: component(id, plan, "blendTicks"),
        }
    }
    fn store(&self, id: u32, plan: u32) {
        write(id, plan, "active", &self.active);
        write(id, plan, "entering", &self.entering);
        write(id, plan, "leaving", &self.leaving);
        write(id, plan, "epoch", &self.epoch);
        write(id, plan, "sampleTick", &self.start);
        write(id, plan, "blendTicks", &self.fade);
    }
}

// Retain root transforms that the distance check already requested. On
// admission an upright rig can approximate the preceding horizontal bearing.
// No historical skeletal work, extra pose reads, or display-dependent input.
#[derive(Clone, Copy)]
#[repr(C)]
struct Root {
    id: u32,
    position: V3,
    rotation: V4,
}
impl Root {
    fn local_direction(self, point: V3) -> Option<[f32; 2]> {
        let front = rot(self.rotation, [0., 0., 1.]);
        let d = sub(point, self.position);
        let q = [
            d[0] * front[2] - d[2] * front[0],
            d[0] * front[0] + d[2] * front[2],
        ];
        if len_sq(q) < 0.000001 { None } else { Some(q) }
    }
}

#[repr(C)]
struct Epoch {
    tick: u32,
    count: u32,
    roots: [Root; MEMBERS],
}

#[repr(C)]
pub struct History {
    owner: u32,
    index: u32,
    records: [Epoch; 2],
}

impl History {
    fn begin(&mut self, id: u32, tick: u32, enabled: bool, reset: bool) {
        if !enabled {
            self.owner = 0;
            return;
        }
        if self.owner != id || reset {
            self.owner = id;
            self.records[0].tick = 0;
            self.records[1].tick = 0;
        }
        self.index ^= 1;
        let next = &mut self.records[self.index as usize];
        next.count = 0;
        next.tick = tick;
    }
    fn observe(&mut self, actor: u32, pose: &psy::Pose) {
        if self.owner == 0 {
            return;
        }
        let e = &mut self.records[self.index as usize];
        if (e.count as usize) < MEMBERS {
            e.roots[e.count as usize] = Root {
                id: actor,
                position: pose.translation,
                rotation: pose.rotation,
            };
            e.count += 1;
        }
    }
    pub fn bearing(&self, id: u32, tick: u32, point: V3) -> Option<(u32, f32)> {
        if self.owner == 0 {
            return None;
        }
        let current = &self.records[self.index as usize];
        let prior = &self.records[(self.index ^ 1) as usize];
        if current.tick != tick || prior.tick == 0 || prior.tick >= tick || tick - prior.tick > 60 {
            return None;
        }
        let i = current.roots[..current.count as usize]
            .iter()
            .position(|r| r.id == id)?;
        if i >= prior.count as usize || prior.roots[i].id != id {
            return None;
        }
        let now = current.roots[i].local_direction(point)?;
        let then = prior.roots[i].local_direction(point)?;
        let delta = matcher::angle(now, then);
        // The inferred branch is ambiguous for turns over a quarter revolution.
        if delta.abs() > core::f32::consts::FRAC_PI_2 {
            return None;
        }
        Some((tick - prior.tick, delta))
    }
}

pub fn select(
    id: u32,
    plan: u32,
    tick: u32,
    layer: u32,
    committed: bool,
    history: &mut History,
) -> Result<Window, i32> {
    let prior = Window::load(id, plan);
    if committed {
        return Ok(prior);
    }
    let step = component::<u32>(id, plan, "interval").max(prior.fade);
    if prior.epoch != 0 && tick.saturating_sub(prior.start) < step {
        return Ok(prior);
    }
    // Enumerate the complete cast only when ranking. Between windows the
    // planner consults the committed selection, including its fading tail.
    let mut ids = [0; MEMBERS + 1];
    let count = psy::members(layer, 0, &mut ids);
    if count > MEMBERS {
        return Err(70);
    }
    let actors = &ids[..count];
    let anchor = component::<u32>(id, plan, "anchor");
    let point = component::<V3>(id, plan, "point");
    let focus = if anchor == 0 {
        point
    } else {
        world(&psy::pose(anchor).ok_or(75)?, point)
    };
    let keep = component::<Batch>(id, plan, "keep");
    let slots = component::<u32>(id, plan, "slots") as usize;
    let exchanges = component::<u32>(id, plan, "changes") as usize;
    let margin = component::<f32>(id, plan, "margin");
    if slots > MAX || slots == 0 || exchanges > CHANGES || exchanges == 0 {
        return Err(76);
    }
    let radius = component::<f32>(id, plan, "radius");
    let pairs = component::<[u32; MEMBERS]>(id, plan, "pairs");
    let mates = paired(actors, &pairs)?;
    let enabled = component::<u32>(id, plan, "headingHistory") != 0;
    history.begin(id, tick, enabled, prior.epoch == 0);
    let mut best = Ranked::default();
    let mut retained = Ranked::default();
    let mut fixed = 0;
    let mut eligible = 0;
    let mut matched = 0;
    for (i, &actor) in actors.iter().enumerate() {
        let mate = mates[i];
        if mate != 0 && mate < actor {
            continue;
        }
        let already = prior.active.contains(&actor);
        if mate != 0 {
            if slots < 2 || exchanges < 2 {
                return Err(76);
            }
            if already != prior.active.contains(&mate) {
                return Err(78);
            }
        }
        let pinned = keep.contains(&actor) || (mate != 0 && keep.contains(&mate));
        let size = if mate == 0 { 1 } else { 2 };
        let score = if pinned {
            fixed += size;
            matched +=
                keep.contains(&actor) as usize + (mate != 0 && keep.contains(&mate)) as usize;
            -1.
        } else {
            let mut distance = |who| -> Result<f32, i32> {
                let pose = psy::pose(who).ok_or(75)?;
                history.observe(who, &pose);
                Ok(len_sq(sub(pose.translation, focus)))
            };
            let mut d = distance(actor)?;
            if mate != 0 {
                d = d.min(distance(mate)?);
            }
            // Cull distant newcomers before square root and top-k insertion.
            if !already && radius > 0. && d > radius * radius {
                continue;
            }
            (root(d) - if already { margin } else { 0. }).max(0.)
        };
        let unit = Unit {
            first: actor,
            second: mate,
            cost: score,
        };
        if radius <= 0. || score <= radius {
            eligible += size;
            best.visit(unit, slots);
        }
        if already {
            retained.visit(unit, MAX);
        }
    }
    if fixed > slots || matched != keep.iter().filter(|&&k| k != 0).count() {
        return Err(77);
    }
    let wanted = best.pack(slots);
    let mut next = Window {
        epoch: prior.epoch.saturating_add(1),
        start: tick,
        fade: component(id, plan, "fade"),
        ..Default::default()
    };
    if prior.epoch == 0 {
        next.active = wanted;
    } else {
        let mut old = 0;
        let mut active = 0;
        // A transfer consumes its full cost on each side. An unused odd
        // slot is preferable to a half-faded pair. Delayed retirements keep
        // their controls until a later ranking can transfer the whole unit.
        for &unit in retained.units[..retained.count].iter().rev() {
            if old + unit.len() <= exchanges && !wanted.contains(&unit.first) {
                unit.append(&mut next.leaving, &mut old);
            } else {
                unit.append(&mut next.active, &mut active);
            }
        }
        let mut new_count = 0;
        for &unit in &best.units[..best.count] {
            if !wanted.contains(&unit.first) || next.active[..active].contains(&unit.first) {
                continue;
            }
            if active + unit.len() <= slots && new_count + unit.len() <= exchanges {
                unit.append(&mut next.active, &mut active);
                unit.append(&mut next.entering, &mut new_count);
            }
        }
    }
    write(id, plan, "eligible", &(eligible as u32));
    next.store(id, plan);
    write(id, plan, "focus", &focus);
    write(id, plan, "population", &(actors.len() as u32));
    Ok(next)
}
