//! Collision-aware collective steering, dynamic open-addressing spatial hash grid,
//! swept-horizon obstacle avoidance, `NavProvider` / `WaterField` / `Terrain` coupling,
//! stall/reversal diagnostics, and GPU figure buffer preparation.
//!
//! Zero `static mut` globals: all spatial-index storage lives inside `SpatialGrid`
//! owned by `CrowdsState` and rebuilt deterministically on `post_physics` / `restore`.

use crate::controller;
use crate::formation;
use crate::math::{
    DT, Row, V, Z, ZERO, add, canon_row, canon_v3, cos_f32, dot, flat, floor_i32, forward, length,
    limit, mul, noise, ramp, rotate, rotate_inv, row, side, sin_f32, sqrt_f32, sub, unit,
};
use crate::schema::{
    STATUS_APPROACH, STATUS_ARRIVED, STATUS_ASSIGNED, STATUS_CLOSED, STATUS_IDLE,
    STATUS_INVALIDATED, STATUS_MOVING, STATUS_OCCUPIED, STATUS_OVERSIZE, STATUS_PASSAGE,
    STATUS_PLANNING, STATUS_QUEUED, STATUS_REGROUP, STATUS_RETIRED, STATUS_REVERSAL, STATUS_STUCK,
    STATUS_UNREACHABLE, STATUS_YIELDING,
};
use crate::service;
use crate::sim::{CrowdsState, Group, Member};
use glam::Vec3;
use world::physics::{BodyAction, BodyKind, Shape};
use world::plugin::TickCtx;
use world::plugin::services::{NavProvider, WaterField};

#[derive(Clone, Copy, Debug, Default)]
pub struct AgentSnap {
    pub pos: V,
    pub vel: V,
    pub radius: f32,
    pub half: f32,
    pub priority: f32,
    pub cell: [i32; 3],
    pub fixed: u32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct WallSnap {
    pub actor_key: u32,
    pub translation: V,
    pub rotation: Row,
    pub velocity: V,
    /// `1` = Sphere, `2` = Box, `3` = Capsule.
    pub shape_kind: u8,
    pub dimensions: V,
    pub margin: f32,
    pub weight: f32,
}

#[derive(Clone, Debug)]
pub struct SpatialGrid {
    pub scale: f32,
    pub observers_only: bool,
    pub planar: bool,
    pub mask: usize,
    pub head: Vec<u32>,
    pub next: Vec<u32>,
    pub agents: Vec<AgentSnap>,
    pub walls: Vec<WallSnap>,
}

impl Default for SpatialGrid {
    fn default() -> Self {
        Self::with_capacity(256)
    }
}

impl SpatialGrid {
    pub fn with_capacity(max_members: usize) -> Self {
        let cap = max_members.max(1);
        let table = (cap * 4).next_power_of_two().max(1024);
        Self {
            scale: 1.0,
            observers_only: false,
            planar: true,
            mask: table - 1,
            head: vec![0; table],
            next: vec![0; cap + 1],
            agents: vec![AgentSnap::default(); cap + 1],
            walls: Vec::new(),
        }
    }

    pub fn clear_bins(&mut self) {
        self.head.fill(0);
        self.next.fill(0);
    }

    /// Odd-stride open-addressing probe over the power-of-two table.
    #[inline]
    pub fn slot(&self, cell: [i32; 3]) -> usize {
        let [x, y, z] = cell;
        let mut hash = (x.wrapping_mul(73_856_093)
            ^ y.wrapping_mul(19_349_663)
            ^ z.wrapping_mul(83_492_791)) as usize;
        let stride = (hash >> 10) | 1;
        loop {
            let k = hash & self.mask;
            let id = self.head[k] as usize;
            if id == 0 || self.agents[id].cell == cell {
                return k;
            }
            hash = hash.wrapping_add(stride);
        }
    }

    pub fn nearest(&self, id: usize, g: &Group, m: &mut Member) -> u32 {
        if g.volume != 0 {
            self.nearest_kind::<true>(id, g, m)
        } else {
            self.nearest_kind::<false>(id, g, m)
        }
    }

    fn nearest_kind<const VOLUME: bool>(&self, id: usize, g: &Group, m: &mut Member) -> u32 {
        let a = &self.agents[id];
        let [x, y, z] = a.cell;
        const EMPTY: u64 = (f32::MAX.to_bits() as u64) << 32;
        let mut ranks = [EMPTY; 8];
        let radius = g.radii[1];
        let radius2 = radius * radius;
        let mut checks = 0u32;
        let mut candidates = 0u32;
        let vertical: &[i32] = if self.planar { &[0] } else { &[0, -1, 1] };

        'scan: for &dy in vertical {
            for dz in [0, -1, 1] {
                for dx in [0, -1, 1] {
                    let cell = [x + dx, y + dy, z + dz];
                    let mut q = self.head[self.slot(cell)];
                    while q != 0 {
                        let j = q as usize;
                        q = self.next[j];
                        if j == id || j == m.partner as usize {
                            continue;
                        }
                        let b = &self.agents[j];
                        checks += 1;
                        if checks > 30 {
                            candidates += 1;
                            break 'scan;
                        }
                        let d = sub(a.pos, b.pos);
                        let r = if VOLUME {
                            dot(d, d)
                        } else {
                            if d[1].abs() > a.half + b.half {
                                continue;
                            }
                            d[0] * d[0] + d[2] * d[2]
                        };
                        if r > radius2 {
                            continue;
                        }
                        candidates += 1;
                        let rank = ((r.to_bits() as u64) << 32) | j as u64;
                        if rank >= ranks[7] {
                            continue;
                        }
                        let mut k = (candidates as usize - 1).min(7);
                        while k > 0 && rank < ranks[k - 1] {
                            ranks[k] = ranks[k - 1];
                            k -= 1;
                        }
                        ranks[k] = rank;
                    }
                }
            }
        }
        m.near = [
            ranks[0] as u32,
            ranks[1] as u32,
            ranks[2] as u32,
            ranks[3] as u32,
            ranks[4] as u32,
            ranks[5] as u32,
            ranks[6] as u32,
            ranks[7] as u32,
        ];
        m.lost = candidates.saturating_sub(8) + u32::from(checks > 30);
        checks
    }
}

fn turn(facing: V, want: V, step: f32) -> V {
    let c = dot(facing, want).clamp(-1.0, 1.0);
    if step >= core::f32::consts::PI || c >= cos_f32(step) {
        return want;
    }
    let mut tangent = sub(want, mul(facing, c));
    if dot(tangent, tangent) < 1e-8 {
        tangent = if facing[1].abs() > 0.95 {
            Z
        } else {
            side(facing)
        };
    }
    unit(add(
        mul(facing, cos_f32(step)),
        mul(unit(tangent), sin_f32(step)),
    ))
}

fn is_active_status(s: u32) -> bool {
    matches!(
        s,
        STATUS_MOVING
            | STATUS_APPROACH
            | STATUS_PASSAGE
            | STATUS_REGROUP
            | STATUS_ASSIGNED
            | STATUS_STUCK
            | STATUS_YIELDING
            | STATUS_REVERSAL
    )
}

#[inline]
fn physical(d: V, volume: bool) -> V {
    if volume { d } else { flat(d) }
}

fn interests(grid: &SpatialGrid, m: &Member, g: &Group, id: usize, want: V, tick: u32) -> V {
    let [flee, follow, orbit, wander] = g.influences;
    let [rf, rfollow, ro, rw] = g.distances;
    let speed = g.limits[0];
    let mut result = mul(want, g.seek);
    if flee != 0.0 || orbit != 0.0 {
        let d = physical(sub(m.pos, g.interest), g.volume != 0);
        let n = length(d);
        let u = unit(d);
        result = add(
            result,
            mul(
                u,
                speed
                    * (flee * ramp(1.0 - n / rf.max(0.001))
                        + orbit.abs() * ((ro - n) / ro.max(0.001)).clamp(-1.0, 1.0)),
            ),
        );
        result = add(result, mul(side(u), orbit * speed));
    }
    if follow != 0.0 && g.follow != 0 && (g.follow as usize) < grid.agents.len() {
        let other = grid.agents[g.follow as usize];
        let d = sub(other.pos, m.pos);
        let gap = length(d) - rfollow;
        result = add(
            result,
            mul(
                add(other.vel, mul(unit(d), gap.clamp(-speed, speed))),
                follow,
            ),
        );
    }
    if wander != 0.0 {
        let seed = noise(g.seed ^ (id as u32).wrapping_mul(0x91bd_ef31)) * core::f32::consts::TAU;
        let t = tick as f32 * DT * rw + seed;
        let d = [
            sin_f32(t),
            if g.volume != 0 {
                sin_f32(1.25 * t + seed) * 0.5
            } else {
                0.0
            },
            cos_f32(t * 0.63 + seed),
        ];
        result = add(result, mul(d, wander * speed));
    }
    limit(result, speed)
}

fn collective(grid: &SpatialGrid, id: usize, m: &mut Member, g: &mut Group, want: V) -> V {
    let mut alignment = ZERO;
    let mut center = ZERO;
    let mut weight = 0.0f32;
    let [space, radius, horizon, _] = g.radii;
    let [separate, cohere, align, avoid] = g.weights;
    let speed = g.limits[0];
    let volume = g.volume != 0;
    let mut correction = ZERO;
    let a = &grid.agents[id];
    for &peer in &m.near {
        if peer == 0 || (peer as usize) >= grid.agents.len() {
            break;
        }
        let b = &grid.agents[peer as usize];
        let delta = physical(sub(b.pos, a.pos), volume);
        let n = length(delta).max(0.00001);
        let axis = mul(delta, 1.0 / n);
        let hit = a.radius + b.radius;
        let preferred = hit + space;
        let share = if b.fixed != 0 {
            1.0
        } else {
            b.priority / (a.priority + b.priority).max(1e-6)
        };
        g.overlap = g.overlap.max(hit - n);
        g.soft = g.soft.max(preferred - n);
        if align != 0.0 || cohere != 0.0 {
            let w = ramp(1.0 - n / radius.max(0.05));
            center = add(center, mul(delta, w));
            alignment = add(alignment, mul(b.vel, w));
            weight += w;
        }
        if n < preferred {
            let gap = (preferred - n) / space.max(0.01);
            let critical = (hit + 0.012 - n).max(0.0) * 30.0;
            correction = sub(
                correction,
                mul(axis, share * (critical + speed * separate * gap.min(1.0))),
            );
        }
        if horizon <= 0.0 || avoid == 0.0 {
            continue;
        }
        let relative = physical(sub(want, b.vel), volume);
        let approach = dot(relative, axis);
        if approach <= 0.0 {
            continue;
        }
        let time = (n * approach / dot(relative, relative).max(1e-6)).min(horizon);
        let clearance = sub(delta, mul(relative, time));
        let predicted = length(clearance);
        let safe = hit + space * 0.7;
        if predicted < safe {
            m.conflicts += 1;
            let w = share * avoid * ramp(1.0 - time / (horizon + 0.15));
            let head = if predicted < 0.04 || dot(axis, clearance) > 0.92 * predicted {
                if dot(want, b.vel) < -0.2 * dot(want, want) {
                    side(axis)
                } else {
                    mul(axis, -1.0)
                }
            } else {
                mul(clearance, -1.0 / predicted)
            };
            let demand = ((safe - predicted) / (time + 0.09)).min(speed);
            correction = add(correction, mul(head, w * demand * 1.85));
            let slow = (approach - (n - hit).max(0.0) / horizon).max(0.0);
            correction = sub(correction, mul(axis, w * slow * 0.75));
        }
    }
    if weight > 0.00001 {
        correction = add(
            correction,
            mul(center, cohere * speed / (radius.max(0.1) * weight)),
        );
        correction = add(
            correction,
            mul(sub(mul(alignment, 1.0 / weight), a.vel), align),
        );
    }
    correction
}

fn boundaries(grid: &SpatialGrid, m: &mut Member, g: &Group, want: V) -> V {
    let horizon = g.radii[2].max(0.15);
    let mut adjust = ZERO;
    for wall in &grid.walls {
        let offset = rotate_inv(sub(m.pos, wall.translation), wall.rotation);
        let velocity = rotate_inv(sub(want, wall.velocity), wall.rotation);
        let mut nearest = offset;
        let mut distance = f32::MAX;
        let mut t = 0.0f32;
        for sample in 0..=4 {
            let time = horizon * sample as f32 * 0.25;
            let at = add(offset, mul(velocity, time));
            let mut delta = at;
            let mut support = 0.0f32;
            if wall.shape_kind == 2 {
                // Box
                for j in 0..3 {
                    let d = wall.dimensions[j];
                    delta[j] -= at[j].clamp(-d, d);
                }
            } else {
                support = wall.dimensions[0];
                if wall.shape_kind == 3 {
                    // Capsule
                    let y = wall.dimensions[1];
                    delta[1] -= at[1].clamp(-y, y);
                }
            }
            let depth = length(delta) - support;
            if depth < distance {
                distance = depth;
                nearest = delta;
                t = time;
            }
        }
        let threshold = m.radius + wall.margin + g.radii[0];
        if distance < threshold {
            let mut normal = physical(rotate(nearest, wall.rotation), g.volume != 0);
            if length(normal) < 0.01 {
                normal = physical(sub(m.pos, wall.translation), g.volume != 0);
            }
            if length(normal) < 0.01 {
                normal = side(m.facing);
            }
            let n = unit(normal);
            let brake = (-dot(n, want)).max(0.0);
            let push = (threshold - distance) / (0.12 + t);
            let mut correction = mul(n, (brake + push) * wall.weight);
            if brake > 0.4 && length(side(n)) > 0.2 && g.gate.id == 0 {
                correction = add(
                    correction,
                    mul(side(n), 0.38 * g.limits[0] * wall.weight),
                );
            }
            adjust = add(adjust, correction);
            m.hit = wall.actor_key;
            m.conflicts += 1;
        }
    }
    adjust
}

/// Optional `NavProvider` + `WaterField` boundary steering for grounded agents.
/// Keeps walkers inside walkable regions and out of deep water without breaking open-space parity.
fn service_avoidance(
    m: &mut Member,
    g: &Group,
    requested: V,
    nav: Option<&dyn NavProvider>,
    water: Option<&dyn WaterField>,
    terrain: &world::Terrain,
    seconds: f32,
    wade_depth: f32,
) -> V {
    if g.volume != 0 || length(flat(requested)) < 0.02 {
        return requested;
    }
    let speed = length(flat(requested));
    let dir = unit(flat(requested));
    let probe_dist = (m.radius + speed * 0.25).clamp(0.35, 1.5);
    let foot_y = m.pos[1] - m.half;
    // A walker in a room below a landscape with holes is not on its ground.
    let below = terrain.under(m.pos.into(), m.half * 0.5);

    let is_safe = |probe_dir: V| -> bool {
        let p = add(m.pos, mul(probe_dir, probe_dist));
        let ground = if below { None } else { terrain.ground(p[0], p[2]) };
        let mut ground_y = ground.unwrap_or(foot_y);
        if let Some(n) = nav {
            // A deck or stairs above the ground are floors of their own.
            let from = Vec3::new(m.pos[0], foot_y, m.pos[2]);
            match n.floor(from, Vec3::new(p[0], ground_y, p[2])) {
                Some(y) => ground_y = y,
                None => return false,
            }
        }
        if let Some(w) = water {
            if let Some(sample) = w.sample(Vec3::new(p[0], ground_y, p[2]), seconds) {
                if !sample.is_waterfall && (sample.height - ground_y) > wade_depth {
                    return false;
                }
            }
        }
        true
    };

    if is_safe(dir) {
        return requested;
    }

    m.conflicts += 1;
    let right = side(dir);
    let left = mul(right, -1.0);
    let diag_r = unit(add(dir, right));
    let diag_l = unit(add(dir, left));
    for cand in [diag_r, diag_l, right, left] {
        if is_safe(cand) {
            return mul(cand, speed * 0.8);
        }
    }
    ZERO
}

fn dispatch(state: &mut CrowdsState, id: usize) -> (V, u32) {
    let gi = state.members[id].group as usize;
    let g = state.groups[gi];
    if state.members[id].enabled == 0 {
        return (state.members[id].pos, STATUS_RETIRED);
    }
    {
        let m = &mut state.members[id];
        if m.order != g.order {
            m.order = g.order;
            m.cell = 0;
            m.next = 0;
            m.field = 0;
            m.crossed = 0;
            m.stall = 0;
            m.last_remaining = 0.0;
            m.sample = state.tick;
        }
        m.hit = 0;
        m.columns = g.columns;
        m.conflicts = 0;
    }
    if g.paused != 0 {
        return (state.members[id].pos, STATUS_CLOSED);
    }
    if state.members[id].booking.point != 0 {
        let (goal, status) = service::aim(state, id);
        if status == STATUS_ASSIGNED && g.field != 0 && g.active != 0 {
            let (next, phase) = state
                .planner
                .route(&mut state.members[id], &state.groups[gi], goal);
            if phase != STATUS_MOVING {
                return (next, phase);
            }
            if state.members[id].next != 0 {
                return (next, STATUS_MOVING);
            }
        }
        return (goal, status);
    }
    if state.members[id].group == 0 || (g.active == 0 && state.members[id].personal == 0) {
        return (state.members[id].pos, STATUS_IDLE);
    }
    let dest = formation::destination(state, id);
    let delta = physical(sub(dest, state.members[id].pos), g.volume != 0);
    let err = length(delta);
    state.members[id].error = err;
    state.members[id].remaining = err;
    if g.field != 0 && state.members[id].personal == 0 {
        return state
            .planner
            .route(&mut state.members[id], &state.groups[gi], dest);
    }
    if g.gate.id != 0 {
        return formation::aim(state, id, dest);
    }
    (dest, STATUS_MOVING)
}

fn seek(
    state: &mut CrowdsState,
    id: usize,
    nav: Option<&dyn NavProvider>,
    water: Option<&dyn WaterField>,
    terrain: &world::Terrain,
    seconds: f32,
) {
    let (target, mut activity) = dispatch(state, id);
    let face = service::face(state, id);
    let gi = state.members[id].group as usize;
    let tick = state.tick;
    let nav_on = state.config.avoidance.nav_coupling;
    let water_on = state.config.avoidance.water_coupling;
    let wade_depth = state.config.avoidance.wade_depth;
    let water_current_w = state.config.avoidance.water_current_weight;

    // Borrow fields distinctly so Rust borrow checker stays happy without cloning large buffers.
    let (grid, members, groups) = (&state.grid, &mut state.members, &mut state.groups);
    let m = &mut members[id];
    let g = &mut groups[gi];
    let volume = g.volume != 0;
    let [speed, acceleration, turn_rate, stop] = g.limits;
    let d = physical(sub(target, m.pos), volume);
    let distance = length(d);
    if m.booking.point != 0 && m.next == 0 {
        m.remaining = distance;
        m.error = distance;
    }
    let walking = is_active_status(activity)
        || activity == STATUS_OVERSIZE
        || activity == STATUS_QUEUED
        || activity == STATUS_CLOSED;
    let constrained = m.booking.point != 0
        || m.next != 0
        || g.gate.id != 0
        || matches!(
            activity,
            STATUS_INVALIDATED | STATUS_PLANNING | STATUS_UNREACHABLE
        );
    let threshold = if m.tier == 1 { 2.5 } else { 2.0 };
    let stride = if constrained || distance < threshold * speed {
        1
    } else {
        g.stride.max(1)
    };
    m.tier = if constrained {
        0
    } else if stride > 1 {
        2
    } else {
        1
    };
    if stride > 1
        && m.tick != 0
        && g.changed != tick
        && (tick + id as u32) % stride != 0
        && activity == m.status
    {
        m.age += 1;
        return;
    }
    g.updates += 1;
    let elapsed = DT * (m.age + 1) as f32;
    m.age = 0;
    m.target = target;
    m.tick = tick;
    let tol = if m.booking.seat != 0 {
        stop.min(0.045)
    } else {
        stop
    };
    if activity == STATUS_MOVING && m.next == 0 && distance <= tol {
        activity = STATUS_ARRIVED;
    }
    let should_stop = !walking || activity == STATUS_ARRIVED || distance <= tol;

    // Effective medium current (authored group current + optional live WaterField velocity when submerged).
    let mut medium_current = g.current;
    if volume && water_on && water_current_w > 0.0 {
        if let Some(wf) = water {
            if let Some(sample) = wf.sample(Vec3::from_array(m.pos), seconds) {
                if m.pos[1] <= sample.height {
                    medium_current = add(
                        medium_current,
                        mul(sample.velocity.to_array(), water_current_w),
                    );
                }
            }
        }
    }

    let mut requested = ZERO;
    if !should_stop && g.paused == 0 {
        let target_speed = speed
            .min(distance / DT)
            .min(sqrt_f32(2.0 * acceleration * (distance - tol * 0.65).max(0.0)));
        let mut intended = mul(unit(d), target_speed);
        if activity == STATUS_MOVING && m.booking.point == 0 {
            intended = interests(grid, m, g, id, intended, tick);
        }
        intended = add(limit(sub(intended, medium_current), speed), medium_current);
        let controller_wish = physical(intended, volume);
        if dot(controller_wish, m.wish) < -0.35 * speed * speed {
            m.reversals = if tick.saturating_sub(m.reversed) > 120 {
                1
            } else {
                m.reversals + 1
            };
            m.reversed = tick;
        }
        m.wish = controller_wish;

        let social = collective(grid, id, m, g, controller_wish);
        let walls = boundaries(grid, m, g, controller_wish);
        requested = add(controller_wish, add(social, walls));
        requested = add(limit(sub(requested, medium_current), speed), medium_current);

        if nav_on || water_on {
            requested = service_avoidance(
                m,
                g,
                requested,
                nav_on.then_some(nav).flatten(),
                water_on.then_some(water).flatten(),
                terrain,
                seconds,
                wade_depth,
            );
        }
    } else {
        m.wish = ZERO;
    }

    let deliberate = matches!(
        activity,
        STATUS_YIELDING
            | STATUS_QUEUED
            | STATUS_CLOSED
            | STATUS_OCCUPIED
            | STATUS_ASSIGNED
            | STATUS_PLANNING
            | STATUS_INVALIDATED
    );
    if !deliberate && is_active_status(activity) && m.remaining > tol {
        if tick.saturating_sub(m.sample) >= 60 {
            m.progress = m.last_remaining - m.remaining;
            m.last_remaining = m.remaining;
            m.sample = tick;
            if m.progress < 0.035 {
                m.stall += 60;
            } else {
                m.stall = 0;
            }
        }
        if m.stall >= 180 {
            activity = STATUS_STUCK;
        } else if m.stall >= 60 {
            let sign = if (id + g.seed as usize) % 2 == 0 {
                1.0
            } else {
                -1.0
            };
            let strength = if m.stall >= 120 { 0.6 } else { 0.24 };
            requested = add(
                mul(requested, 0.5),
                mul(side(m.facing), sign * strength * speed),
            );
            activity = STATUS_YIELDING;
        }
        if m.reversals >= 3 && tick.saturating_sub(m.reversed) < 60 {
            activity = STATUS_REVERSAL;
        }
    } else {
        m.last_remaining = m.remaining;
        m.sample = tick;
        m.stall = 0;
    }
    if m.last_remaining == 0.0 {
        m.last_remaining = m.remaining;
    }

    let previous = physical(
        if m.body_kind == 2 {
            m.request
        } else {
            grid.agents[id].vel
        },
        volume,
    );
    if volume {
        let lo = (g.bounds[0] - m.pos[1]).min(0.0);
        let hi = (g.bounds[1] - m.pos[1]).max(0.0);
        requested[1] = requested[1].clamp(
            -sqrt_f32(-2.0 * acceleration * lo),
            sqrt_f32(2.0 * acceleration * hi),
        );
    }
    let mut next = add(
        previous,
        limit(
            sub(physical(requested, volume), previous),
            acceleration * elapsed,
        ),
    );
    if activity == STATUS_INVALIDATED || activity == STATUS_UNREACHABLE {
        next = ZERO;
    }
    if volume {
        next[1] = next[1].clamp(
            (g.bounds[0] - m.pos[1]).min(0.0) / DT,
            (g.bounds[1] - m.pos[1]).max(0.0) / DT,
        );
    }
    let facing_target = if m.booking.seat != 0 && m.next == 0 && distance < 0.24 {
        face
    } else {
        next
    };
    if length(facing_target) > 0.025 {
        m.facing = turn(m.facing, unit(facing_target), turn_rate * elapsed);
    }
    m.request = canon_v3(next);
    m.correction = canon_v3(sub(next, m.wish));
    state.set_member_status(id, activity);
}

/// Pre-physics tick: snapshot bodies & obstacles, advance districts/services/planner,
/// compute collective steering, and submit dynamic impulses + kinematic moves.
pub fn step(state: &mut CrowdsState, ctx: &mut TickCtx<'_>) -> world::Result<()> {
    state.tick = ctx.tick;
    let seconds = ctx.tick as f32 / world::HZ as f32;

    // Reset per-tick group diagnostics and compute spatial cell scale.
    state.grid.scale = 1.0;
    for g in &mut state.groups {
        g.checks = 0;
        g.updates = 0;
        g.overlap = 0.0;
        g.soft = 0.0;
        if g.count != 0 {
            state.grid.scale = state.grid.scale.max(g.radii[1]).max(2.0 * g.largest);
        }
    }

    state.grid.observers_only = state
        .ids
        .iter()
        .all(|&id| state.members[id as usize].owner == 2);

    let mut retired_any = false;
    if !state.grid.observers_only {
        let ids_copy = state.ids.clone();
        for &id in ids_copy.iter().rev() {
            let i = id as usize;
            if state.members[i].enabled == 0 {
                continue;
            }
            if state.members[i].owner == 2 {
                let m = &state.members[i];
                state.grid.agents[i] = AgentSnap {
                    pos: m.pos,
                    vel: m.velocity,
                    radius: m.radius,
                    half: m.half,
                    priority: m.priority,
                    cell: [0; 3],
                    fixed: 1,
                };
                continue;
            }
            let entity_id = state.members[i].entity_id.clone();
            let Some(pose) = ctx.physics.pose(&entity_id) else {
                continue;
            };
            let Some(body) = ctx.physics.body(&entity_id) else {
                continue;
            };
            if !pose.enabled {
                {
                    let m = &mut state.members[i];
                    m.enabled = 0;
                    m.request = ZERO;
                    m.accepted = ZERO;
                    m.personal = 0;
                }
                service::release(state, i, 9);
                state.set_member_status(i, STATUS_RETIRED);
                retired_any = true;
                continue;
            }
            let gi = state.members[i].group as usize;
            let g = &state.groups[gi];
            let m = &mut state.members[i];
            m.pos = pose.translation;
            m.old = m.pos;
            let fixed = u32::from(
                m.group == 0
                    || g.paused != 0
                    || (g.active == 0 && m.personal == 0 && m.booking.point == 0)
                    || m.booking.occupied != 0,
            );
            state.grid.agents[i] = AgentSnap {
                pos: m.pos,
                vel: if body.kind == BodyKind::Dynamic {
                    pose.velocity
                } else {
                    m.velocity
                },
                radius: m.radius,
                half: m.half,
                priority: m.priority,
                cell: [0; 3],
                fixed,
            };
        }
    }

    if retired_any {
        state.recensus();
        formation::schedule(state);
    }

    // Snapshot active obstacle bodies.
    state.grid.walls.clear();
    for obs in &state.obstacles {
        let Some(body) = ctx.physics.body(&obs.entity_id) else {
            continue;
        };
        let Some(pose) = ctx.physics.pose(&obs.entity_id) else {
            continue;
        };
        if !pose.enabled {
            continue;
        }
        let (shape_kind, dimensions) = match body.shape {
            Shape::Sphere { radius } => (1u8, [radius, 0.0, 0.0]),
            Shape::Box { half_extents } => (2u8, half_extents),
            Shape::Capsule {
                radius,
                half_height,
            } => (3u8, [radius, half_height, 0.0]),
            _ => continue,
        };
        state.grid.walls.push(WallSnap {
            actor_key: obs.actor_key,
            translation: pose.translation,
            rotation: pose.rotation,
            velocity: pose.velocity,
            shape_kind,
            dimensions,
            margin: obs.margin,
            weight: obs.weight,
        });
    }

    // Advance logical pedestrian strips & junctions.
    state.district.advance(state.tick);

    // Advance interaction point reservations & occupancy.
    service::step(state, ctx.physics);

    // Advance flow-field planner.
    state
        .planner
        .advance(state.tick, &state.members, &state.ids);

    if state.grid.observers_only {
        state.rebuild_gpu_district();
        return Ok(());
    }

    let nav = ctx.nav();
    let water = ctx.water();
    let terrain = &ctx.stage.terrain;

    let ids_len = state.ids.len();
    for j in 0..ids_len {
        let id = state.ids[j] as usize;
        if state.members[id].enabled == 0
            || state.members[id].group == 0
            || state.members[id].owner == 2
        {
            continue;
        }
        if state.tick == 1 {
            state.set_member_status(id, STATUS_PLANNING);
            continue;
        }
        seek(state, id, nav, water, terrain, seconds);

        let m = &state.members[id];
        if m.body_kind == 3 && m.owner == 0 {
            if let (Some(body), Some(pose)) = (
                ctx.physics.body(&m.entity_id),
                ctx.physics.pose(&m.entity_id),
            ) {
                if body.kind == BodyKind::Dynamic && pose.enabled {
                    let delta = physical(
                        sub(m.request, pose.velocity),
                        state.groups[m.group as usize].volume != 0,
                    );
                    if dot(delta, delta) > 1e-12 {
                        let impulse = mul(delta, body.mass);
                        ctx.physics
                            .apply(&m.entity_id, BodyAction::Impulse(impulse))?;
                    }
                }
            }
        }
    }

    for g in state.groups.iter_mut().skip(1) {
        if g.overlap > 0.001 {
            g.overlap_ticks += 1;
        }
    }

    controller::submit(state, ctx.physics)?;
    state.rebuild_gpu_district();
    Ok(())
}

/// Post-physics tick: collect kinematic reports, update committed poses & gait phases,
/// rebuild spatial bins (with height-banded stacked-floor isolation), refresh neighbour
/// tables & observer social diagnostics, and pack GPU figure rows.
pub fn commit(state: &mut CrowdsState, ctx: &mut TickCtx<'_>) -> world::Result<()> {
    state.tick = ctx.tick;
    controller::collect(state, ctx.physics);

    state.grid.clear_bins();
    state.grid.scale = 1.0;
    state.grid.planar = !state.groups.iter().any(|g| g.count != 0 && g.volume != 0);
    for g in &state.groups {
        if g.count != 0 {
            state.grid.scale = state.grid.scale.max(g.radii[1]).max(2.0 * g.largest);
        }
    }

    let mut y_scale = state.grid.scale;
    if !state.grid.planar && state.groups.iter().any(|g| g.count != 0 && g.volume == 0) {
        let mut tallest = 0.0f32;
        for &id in &state.ids {
            let m = &state.members[id as usize];
            if m.enabled != 0 {
                tallest = tallest.max(m.half);
            }
        }
        y_scale = y_scale.max(2.0 * tallest);
    }

    let mut low_top = f32::MAX;
    let mut high_base = f32::MIN;
    let mut tallest = 0.0f32;
    let mut due: Vec<u32> = Vec::with_capacity(state.ids.len());
    let mut figures: Vec<Row> = Vec::with_capacity(1 + state.ids.len() * 4);
    figures.push([0.0; 4]);
    let mut fig_count = 0usize;

    let member_count = state.ids.len();
    for idx in 0..member_count {
        let id = state.ids[idx];
        let i = id as usize;
        if state.members[i].enabled == 0 {
            continue;
        }
        let gi = state.members[i].group as usize;
        let g = state.groups[gi];
        let owner = state.members[i].owner;
        if owner == 2 {
            if let Some(p) = ctx.poses.get(&state.members[i].entity_id) {
                let m = &mut state.members[i];
                m.old = m.pos;
                m.pos = p.translation;
                m.facing = forward(p.rotation);
            }
        } else if let Some(b) = ctx.physics.pose(&state.members[i].entity_id) {
            state.members[i].pos = b.translation;
        }

        let m = &mut state.members[i];
        m.accepted = canon_v3(sub(m.pos, m.old));
        if m.owner == 2 {
            let now = if dot(m.accepted, m.accepted) > 1e-9 {
                STATUS_MOVING
            } else {
                STATUS_IDLE
            };
            if m.status != now {
                m.status = now;
                m.since = state.tick;
            }
            let mon = m.monitor.max(1);
            if state.tick == 1 || (state.tick + id) % mon == 0 {
                m.tick = state.tick;
            }
            m.age = state.tick.saturating_sub(m.tick);
        }
        m.velocity = canon_v3(mul(m.accepted, 1.0 / DT));

        let cell = [
            floor_i32(m.pos[0] / state.grid.scale),
            if state.grid.planar {
                0
            } else {
                floor_i32(m.pos[1] / y_scale)
            },
            floor_i32(m.pos[2] / state.grid.scale),
        ];
        let k = state.grid.slot(cell);
        state.grid.agents[i] = AgentSnap {
            pos: m.pos,
            vel: m.velocity,
            radius: m.radius,
            half: m.half,
            priority: m.priority,
            cell,
            fixed: state.grid.agents[i].fixed,
        };
        if state.grid.planar && member_count > 30 {
            low_top = low_top.min(m.pos[1] + m.half);
            high_base = high_base.max(m.pos[1] - m.half);
            tallest = tallest.max(m.half);
        }
        state.grid.next[i] = state.grid.head[k];
        state.grid.head[k] = id;

        let delta = physical(m.accepted, g.volume != 0);
        let distance2 = dot(delta, delta);
        if distance2 > 1e-16 {
            let phase = m.phase + sqrt_f32(distance2) / (g.scale.max(0.02) * 1.48);
            m.phase = if phase < 1.0 { phase } else { phase % 1.0 };
        }
        if m.owner == 2 && m.age > 0 {
            continue;
        }
        if m.group != 0 {
            due.push(id);
        }

        let motion = if m.owner == 1 { m.request } else { m.velocity };
        m.motion_out = canon_row(row(motion, m.status as f32));
        m.pose_out = canon_row(row(m.facing, m.phase));

        if g.style == 0 || m.owner == 2 {
            continue;
        }
        fig_count += 1;
        let style_f = if g.style == 2 && m.booking.occupied != 0 && g.field != 0 {
            7.0
        } else {
            g.style as f32
        };
        figures.push(row(m.pos, style_f));
        figures.push(row(m.facing, m.phase));
        figures.push(row(g.tint, g.scale));
        figures.push(row(m.accepted, id as f32));
    }

    // Stacked multi-floor band isolation for large planar populations (>30 members).
    let stacked = low_top < high_base
        && (high_base - low_top > 2.0 * tallest
            || !state.ids.iter().any(|&id| {
                let i = id as usize;
                let a = &state.grid.agents[i];
                state.members[i].enabled != 0
                    && a.pos[1] - a.half <= low_top
                    && a.pos[1] + a.half >= high_base
            }));
    if stacked {
        let span = (2.0 * tallest).max(1e-6);
        state.grid.head.fill(0);
        let mut bands = 0u64;
        for &id in &state.ids {
            let i = id as usize;
            if state.members[i].enabled == 0 {
                continue;
            }
            let a = &mut state.grid.agents[i];
            a.cell[1] = floor_i32(a.pos[1] / span);
            bands |= 1u64 << ((a.cell[1] as u32) & 63);
            let cell = a.cell;
            let slot = state.grid.slot(cell);
            state.grid.next[i] = state.grid.head[slot];
            state.grid.head[slot] = id;
        }
        state.grid.planar = (bands & bands.rotate_left(1)) == 0;
    }

    // Refresh neighbour lists and observer social diagnostics.
    let (grid, members, groups) = (&state.grid, &mut state.members, &mut state.groups);
    for &id in &due {
        let i = id as usize;
        let m = &mut members[i];
        let g = &mut groups[m.group as usize];
        g.checks += grid.nearest(i, g, m);
        if m.owner == 2 {
            let mut count = 0u32;
            let mut conflicts = 0u32;
            let mut minimum = 1000.0f32;
            for &j in &m.near {
                if j == 0 {
                    break;
                }
                let a = &grid.agents[j as usize];
                let offset = physical(sub(a.pos, m.pos), g.volume != 0);
                let gap = length(offset) - m.radius - a.radius;
                minimum = minimum.min(gap);
                count += 1;
                if gap < 0.38 && dot(offset, sub(a.vel, m.velocity)) < 0.0 {
                    conflicts += 1;
                }
            }
            if count == 0 {
                minimum = 0.0;
            }
            m.conflicts = conflicts;
            m.social_out = canon_row([m.near[0] as f32, count as f32, minimum, conflicts as f32]);
        }
    }

    figures[0] = [fig_count as f32, state.tick as f32, 0.0, 0.0];
    state.gpu_figures = figures;
    state.rebuild_gpu_district();
    state.gpu_generation = state.gpu_generation.wrapping_add(1);
    Ok(())
}

/// Deterministically rebuild the spatial grid & GPU packets after `restore()` without stepping.
pub fn rebuild_derived(state: &mut CrowdsState) {
    state.grid.clear_bins();
    state.grid.scale = 1.0;
    state.grid.planar = !state.groups.iter().any(|g| g.count != 0 && g.volume != 0);
    for g in &state.groups {
        if g.count != 0 {
            state.grid.scale = state.grid.scale.max(g.radii[1]).max(2.0 * g.largest);
        }
    }
    let mut y_scale = state.grid.scale;
    if !state.grid.planar && state.groups.iter().any(|g| g.count != 0 && g.volume == 0) {
        let mut tallest = 0.0f32;
        for &id in &state.ids {
            let m = &state.members[id as usize];
            if m.enabled != 0 {
                tallest = tallest.max(m.half);
            }
        }
        y_scale = y_scale.max(2.0 * tallest);
    }

    let mut figures: Vec<Row> = Vec::with_capacity(1 + state.ids.len() * 4);
    figures.push([0.0; 4]);
    let mut fig_count = 0usize;

    for &id in &state.ids {
        let i = id as usize;
        let m = &state.members[i];
        if m.enabled == 0 {
            continue;
        }
        let g = &state.groups[m.group as usize];
        let cell = [
            floor_i32(m.pos[0] / state.grid.scale),
            if state.grid.planar {
                0
            } else {
                floor_i32(m.pos[1] / y_scale)
            },
            floor_i32(m.pos[2] / state.grid.scale),
        ];
        let k = state.grid.slot(cell);
        let fixed = u32::from(
            m.owner == 2
                || m.group == 0
                || g.paused != 0
                || (g.active == 0 && m.personal == 0 && m.booking.point == 0)
                || m.booking.occupied != 0,
        );
        state.grid.agents[i] = AgentSnap {
            pos: m.pos,
            vel: m.velocity,
            radius: m.radius,
            half: m.half,
            priority: m.priority,
            cell,
            fixed,
        };
        state.grid.next[i] = state.grid.head[k];
        state.grid.head[k] = id;

        if g.style != 0 && m.owner != 2 {
            fig_count += 1;
            let style_f = if g.style == 2 && m.booking.occupied != 0 && g.field != 0 {
                7.0
            } else {
                g.style as f32
            };
            figures.push(row(m.pos, style_f));
            figures.push(row(m.facing, m.phase));
            figures.push(row(g.tint, g.scale));
            figures.push(row(m.accepted, id as f32));
        }
    }

    figures[0] = [fig_count as f32, state.tick as f32, 0.0, 0.0];
    state.gpu_figures = figures;
    state.rebuild_gpu_district();
    state.gpu_generation = state.gpu_generation.wrapping_add(1);
}
