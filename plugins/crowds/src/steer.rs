//! Stable spatial bins. Reads never touch another member's in-progress steering result.
use super::*;
const H: usize = 1024;
const OBSTACLES: usize = 32;
#[derive(Copy, Clone, Default)]
struct Agent {
    pos: V,
    vel: V,
    radius: f32,
    half: f32,
    priority: f32,
    cell: [i32; 3],
    fixed: u32,
}
#[derive(Copy, Clone, Default)]
struct Wall {
    body: psy::Body,
    margin: f32,
    weight: f32,
}
struct Grid {
    scale: f32,
    observers_only: bool,
    planar: bool,
    head: [u32; H],
    next: [u32; N + 1],
    a: [Agent; N + 1],
    walls: [Wall; OBSTACLES],
    n: usize,
}
static mut GRID: Grid = unsafe { core::mem::zeroed() };
const _: () = assert!(H.is_power_of_two() && H > N);
impl Grid {
    // At most N occupied cells. An odd probe increment covers the entire
    // power-of-two table, so every search ends at the requested cell or a vacancy.
    #[inline(always)]
    fn slot(&self, cell: [i32; 3]) -> usize {
        let [x, y, z] = cell;
        let mut hash = (x.wrapping_mul(73856093)
            ^ y.wrapping_mul(19349663)
            ^ z.wrapping_mul(83492791)) as usize;
        let stride = (hash >> 10) | 1;
        loop {
            let k = hash & (H - 1);
            let id = self.head[k] as usize;
            if id == 0 || self.a[id].cell == cell {
                return k;
            }
            hash = hash.wrapping_add(stride);
        }
    }
}
fn floor(x: f32) -> i32 {
    let i = x as i32;
    if (i as f32) > x {
        i.saturating_sub(1)
    } else {
        i
    }
}
impl Grid {
    fn snapshot(&mut self, w: &mut World) -> i32 {
        self.scale = 1.;
        for g in &mut w.group {
            g.checks = 0;
            g.updates = 0;
            g.overlap = 0.;
            g.soft = 0.;
            if g.count != 0 {
                self.scale = self.scale.max(g.radii[1]).max(2. * g.largest)
            }
        }
        // When every binding is observed, nobody reads the pre-step grid.
        // The post-step grid is still rebuilt from every committed root pose.
        self.observers_only = w.ids[..w.count as usize]
            .iter()
            .all(|&id| w.member[id as usize].owner == 2);
        let mut changed = false;
        if !self.observers_only {
            for i in (0..w.count as usize).rev() {
                let id = w.ids[i] as usize;
                let m = &mut w.member[id];
                if m.enabled == 0 {
                    continue;
                }
                if m.owner == 2 {
                    self.a[id] = Agent {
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
                let Some(body) = psy::body(m.actor) else {
                    return 43;
                };
                if body.flags & psy::ENABLED == 0 {
                    m.enabled = 0;
                    m.request = ZERO;
                    m.accepted = ZERO;
                    m.personal = 0;
                    psy::set(m.actor, key("Member"), key("status"), &RETIRED);
                    service::release(w, id, 9);
                    state(w, id, RETIRED);
                    changed = true;
                    continue;
                }
                let g = &w.group[m.group as usize];
                m.pos = body.translation;
                m.old = m.pos;
                let cell = [0; 3];
                let fixed = (m.group == 0
                    || g.paused != 0
                    || g.active == 0 && m.personal == 0 && m.booking.point == 0
                    || m.booking.occupied != 0) as u32;
                self.a[id] = Agent {
                    pos: m.pos,
                    vel: if body.kind == psy::DYNAMIC {
                        body.velocity
                    } else {
                        m.velocity
                    },
                    radius: m.radius,
                    half: m.half,
                    priority: m.priority,
                    cell,
                    fixed,
                };
            }
        }
        if changed {
            recensus(w);
            formation::schedule(w);
        }
        let mut actors = [0; OBSTACLES + 1];
        let n = psy::members(key("Obstacle"), 0, &mut actors);
        if n > OBSTACLES {
            return 46;
        }
        for &a in &actors[..n] {
            if let Some(body) = psy::body(a) {
                if body.flags & psy::ENABLED == 0 {
                    continue;
                }
                let mut obstacle = Wall {
                    body,
                    ..Default::default()
                };
                psy::get(a, key("Obstacle"), key("margin"), &mut obstacle.margin);
                psy::get(a, key("Obstacle"), key("weight"), &mut obstacle.weight);
                self.walls[self.n] = obstacle;
                self.n += 1
            }
        }
        0
    }
    fn nearest(&self, id: usize, g: &Group, m: &mut Member) -> u32 {
        if g.volume != 0 {
            self.nearest_kind::<true>(id, g, m)
        } else {
            self.nearest_kind::<false>(id, g, m)
        }
    }
    fn nearest_kind<const VOLUME: bool>(&self, id: usize, g: &Group, m: &mut Member) -> u32 {
        let a = &self.a[id];
        let [x, y, z] = a.cell;
        // Nonnegative finite squared distances sort in IEEE-754 bit order.
        // Preserve (distance, stable member ID) ties, with zero as the empty slot.
        const EMPTY: u64 = (f32::MAX.to_bits() as u64) << 32;
        let mut ranks = [EMPTY; 8];
        let radius = g.radii[1];
        let mut checks = 0;
        let mut candidates = 0u32;
        let volume = VOLUME;
        let radius2 = radius * radius;
        let vertical = &[0, -1, 1][..if self.planar { 1 } else { 3 }];
        'scan: for &dy in vertical {
            for dz in [0, -1, 1] {
                for dx in [0, -1, 1] {
                    let (cx, cy, cz) = (x + dx, y + dy, z + dz);
                    let cell = [cx, cy, cz];
                    let mut q = self.head[self.slot(cell)];
                    while q != 0 {
                        let j = q as usize;
                        q = self.next[j];
                        if j == id || j == m.partner as usize {
                            continue;
                        }
                        let b = &self.a[j];
                        checks += 1;
                        if checks > 30 {
                            candidates += 1;
                            break 'scan;
                        }
                        let d = sub(a.pos, b.pos);
                        // Upright capsules use horizontal distance and their own
                        // pair of half heights. Project before squaring, so a
                        // tall offset cannot erase a small difference in XZ.
                        let r = if volume {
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
                        // Only move occupied slots. An empty tail cannot outrank any candidate.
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
        m.lost = candidates.saturating_sub(8) + (checks > 30) as u32;
        checks
    }
}
fn turn(facing: V, want: V, step: f32) -> V {
    let c = dot(facing, want).clamp(-1., 1.);
    if step >= core::f32::consts::PI || c >= cos(step) {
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
    unit(add(mul(facing, cos(step)), mul(unit(tangent), sin(step))))
}
fn active(s: u32) -> bool {
    matches!(
        s,
        MOVING | APPROACH | PASSAGE | REGROUP | ASSIGNED | STUCK | YIELDING | REVERSAL
    )
}
fn physical(d: V, volume: bool) -> V {
    if volume { d } else { flat(d) }
}
fn interests(grid: &Grid, m: &Member, g: &Group, id: usize, want: V, tick: u32) -> V {
    let [flee, follow, orbit, wander] = g.influences;
    let [rf, rfollow, ro, rw] = g.distances;
    let speed = g.limits[0];
    let mut result = mul(want, g.seek);
    if flee != 0. || orbit != 0. {
        let d = physical(sub(m.pos, g.interest), g.volume != 0);
        let n = length(d);
        let u = unit(d);
        result = add(
            result,
            mul(
                u,
                speed * (flee * ramp(1. - n / rf) + orbit.abs() * ((ro - n) / ro).clamp(-1., 1.)),
            ),
        );
        result = add(result, mul(side(u), orbit * speed));
    }
    if follow != 0. && g.follow != 0 {
        let other = grid.a[g.follow as usize];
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
    if wander != 0. {
        let seed = noise(g.seed ^ (id as u32).wrapping_mul(0x91bdef31)) * 6.2831855;
        let t = tick as f32 * DT * rw + seed;
        let d = [
            sin(t),
            if g.volume != 0 {
                sin(1.25 * t + seed) * 0.5
            } else {
                0.
            },
            cos(t * 0.63 + seed),
        ];
        result = add(result, mul(d, wander * speed))
    }
    limit(result, speed)
}
fn collective(grid: &Grid, id: usize, m: &mut Member, g: &mut Group, want: V) -> V {
    let mut alignment = ZERO;
    let mut center = ZERO;
    let mut weight = 0.;
    let [space, radius, horizon, _] = g.radii;
    let [separate, cohere, align, avoid] = g.weights;
    let speed = g.limits[0];
    let volume = g.volume != 0;
    let mut correction = ZERO;
    let a = &grid.a[id];
    for &peer in &m.near {
        if peer == 0 {
            break;
        }
        let b = &grid.a[peer as usize];
        let delta = physical(sub(b.pos, a.pos), volume);
        let n = length(delta).max(0.00001);
        let axis = mul(delta, 1. / n);
        let hit = a.radius + b.radius;
        let preferred = hit + space;
        let share = if b.fixed != 0 {
            1.
        } else {
            b.priority / (a.priority + b.priority)
        };
        g.overlap = g.overlap.max(hit - n);
        g.soft = g.soft.max(preferred - n);
        if align != 0. || cohere != 0. {
            let w = ramp(1. - n / radius);
            center = add(center, mul(delta, w));
            alignment = add(alignment, mul(b.vel, w));
            weight += w;
        }
        if n < preferred {
            let gap = (preferred - n) / space.max(0.01);
            let critical = (hit + 0.012 - n).max(0.) * 30.;
            correction = sub(
                correction,
                mul(axis, share * (critical + speed * separate * gap.min(1.))),
            );
        }
        if horizon <= 0. || avoid == 0. {
            continue;
        }
        let relative = physical(sub(want, b.vel), volume);
        let approach = dot(relative, axis);
        if approach <= 0. {
            continue;
        }
        let time = (n * approach / dot(relative, relative).max(1e-6)).min(horizon);
        let clearance = sub(delta, mul(relative, time));
        let predicted = length(clearance);
        let safe = hit + space * 0.7;
        if predicted < safe {
            m.conflicts += 1;
            let weight = share * avoid * ramp(1. - time / (horizon + 0.15));
            let head = if predicted < 0.04 || dot(axis, clearance) > 0.92 * predicted {
                // Both partners prefer their own right when a conflict is head-on.
                if dot(want, b.vel) < -0.2 * dot(want, want) {
                    side(axis)
                } else {
                    mul(axis, -1.)
                }
            } else {
                mul(clearance, -1. / predicted)
            };
            let demand = ((safe - predicted) / (time + 0.09)).min(speed);
            correction = add(correction, mul(head, weight * demand * 1.85));
            let slow = (approach - (n - hit).max(0.) / horizon).max(0.);
            correction = sub(correction, mul(axis, weight * slow * 0.75))
        }
    }
    if weight > 0.00001 {
        correction = add(
            correction,
            mul(center, cohere * speed / (radius.max(0.1) * weight)),
        );
        correction = add(
            correction,
            mul(sub(mul(alignment, 1. / weight), a.vel), align),
        )
    }
    correction
}
fn boundaries(grid: &Grid, m: &mut Member, g: &Group, want: V) -> V {
    let horizon = g.radii[2].max(0.15);
    let mut adjust = ZERO;
    for wall in &grid.walls[..grid.n] {
        let body = &wall.body;
        let mut q = body.rotation;
        q[3] = -q[3];
        let offset = rotate(sub(m.pos, body.translation), q);
        let velocity = rotate(sub(want, body.velocity), q);
        let mut nearest = offset;
        let mut distance = f32::MAX;
        let mut t = 0.;
        // Evaluate the swept relative position against a body-space support region.
        for sample in 0..=4 {
            let time = horizon * sample as f32 * 0.25;
            let at = add(offset, mul(velocity, time));
            let mut delta = at;
            let mut support = 0.;
            if body.shape == psy::BOX {
                for j in 0..3 {
                    let d = body.dimensions[j];
                    delta[j] -= at[j].clamp(-d, d);
                }
            } else {
                support = body.dimensions[0];
                if body.shape == psy::CAPSULE {
                    let y = body.dimensions[1];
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
            let mut normal = physical(rotate(nearest, body.rotation), g.volume != 0);
            if length(normal) < 0.01 {
                normal = physical(sub(m.pos, body.translation), g.volume != 0)
            }
            if length(normal) < 0.01 {
                normal = side(m.facing)
            }
            let n = unit(normal);
            let brake = (-dot(n, want)).max(0.);
            let push = (threshold - distance) / (0.12 + t);
            let mut correction = mul(n, (brake + push) * wall.weight);
            if brake > 0.4 && length(side(n)) > 0.2 && g.gate.id == 0 {
                correction = add(correction, mul(side(n), 0.38 * g.limits[0] * wall.weight));
            }
            adjust = add(adjust, correction);
            m.hit = body.id;
            m.conflicts += 1;
        }
    }
    adjust
}
fn dispatch(w: &mut World, id: usize) -> (V, u32) {
    let m = &mut w.member[id];
    let g = &w.group[m.group as usize];
    if m.enabled == 0 {
        return (m.pos, RETIRED);
    }
    if m.order != g.order {
        m.order = g.order;
        m.cell = 0;
        m.next = 0;
        m.field = 0;
        m.crossed = 0;
        m.stall = 0;
        m.last_remaining = 0.;
        m.sample = w.tick;
    }
    m.hit = 0;
    m.columns = g.columns;
    m.conflicts = 0;
    if g.paused != 0 {
        return (m.pos, CLOSED);
    }
    if m.booking.point != 0 {
        let (goal, status) = service::aim(w, id);
        let m = &mut w.member[id];
        let g = &w.group[m.group as usize];
        if status == ASSIGNED && g.field != 0 && g.active != 0 {
            let (next, phase) = w.planner.route(m, g, goal);
            if phase != MOVING {
                return (next, phase);
            }
            if m.next != 0 {
                return (next, MOVING);
            }
        }
        return (goal, status);
    }
    if m.group == 0 || g.active == 0 && m.personal == 0 {
        return (m.pos, IDLE);
    }
    let dest = formation::destination(w, id);
    let m = &mut w.member[id];
    let delta = physical(sub(dest, m.pos), g.volume != 0);
    m.error = length(delta);
    m.remaining = m.error;
    if g.field != 0 && m.personal == 0 {
        return w.planner.route(m, g, dest);
    }
    if g.gate.id != 0 {
        return formation::aim(w, id, dest);
    }
    (dest, MOVING)
}
fn seek(w: &mut World, grid: &Grid, id: usize) {
    let (target, mut activity) = dispatch(w, id);
    let face = service::face(w, id);
    let m = &mut w.member[id];
    let g = &mut w.group[m.group as usize];
    let volume = g.volume != 0;
    let [speed, acceleration, turn_rate, stop] = g.limits;
    let d = physical(sub(target, m.pos), volume);
    let distance = length(d);
    if m.booking.point != 0 && m.next == 0 {
        m.remaining = distance;
        m.error = distance
    }
    let walking =
        active(activity) || activity == OVERSIZE || activity == QUEUED || activity == CLOSED;
    let constrained = m.booking.point != 0
        || m.next != 0
        || g.gate.id != 0
        || matches!(activity, INVALIDATED | PLANNING | UNREACHABLE);
    let threshold = if m.tier == 1 { 2.5 } else { 2. };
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
        && g.changed != w.tick
        && (w.tick + id as u32) % stride != 0
        && activity == m.status
    {
        m.age += 1;
        return;
    }
    g.updates += 1;
    let elapsed = DT * (m.age + 1) as f32;
    m.age = 0;
    m.target = target;
    m.tick = w.tick;
    let tol = if m.booking.seat != 0 {
        stop.min(0.045)
    } else {
        stop
    };
    if activity == MOVING && m.next == 0 && distance <= tol {
        activity = ARRIVED;
    }
    let should_stop = !walking || activity == ARRIVED || distance <= tol;
    let mut requested = ZERO;
    if !should_stop && g.paused == 0 {
        let target_speed = speed
            .min(distance / DT)
            .min(sqrt(2. * acceleration * (distance - tol * 0.65).max(0.)));
        let mut intended = mul(unit(d), target_speed);
        if activity == MOVING && m.booking.point == 0 {
            intended = interests(grid, m, g, id, intended, w.tick);
        }
        // Subtract the locally measured current before applying the swim/air speed limit.
        intended = add(limit(sub(intended, g.current), speed), g.current);
        let controller = physical(intended, volume);
        if dot(controller, m.wish) < -0.35 * speed * speed {
            m.reversals = if w.tick - m.reversed > 120 {
                1
            } else {
                m.reversals + 1
            };
            m.reversed = w.tick;
        }
        m.wish = controller;

        let social = collective(grid, id, m, g, controller);
        let walls = boundaries(grid, m, g, controller);
        requested = add(controller, add(social, walls));
        requested = add(limit(sub(requested, g.current), speed), g.current);
    } else {
        m.wish = ZERO;
    }
    let deliberate = matches!(
        activity,
        YIELDING | QUEUED | CLOSED | OCCUPIED | ASSIGNED | PLANNING | INVALIDATED
    );
    if !deliberate && active(activity) && m.remaining > tol {
        if w.tick - m.sample >= 60 {
            m.progress = m.last_remaining - m.remaining;
            m.last_remaining = m.remaining;
            m.sample = w.tick;
            if m.progress < 0.035 {
                m.stall += 60
            } else {
                m.stall = 0
            }
        }
        if m.stall >= 180 {
            activity = STUCK
        } else if m.stall >= 60 {
            let sign = if (id + g.seed as usize) % 2 == 0 {
                1.
            } else {
                -1.
            };
            let strength = if m.stall >= 120 { 0.6 } else { 0.24 };
            requested = add(
                mul(requested, 0.5),
                mul(side(m.facing), sign * strength * speed),
            );
            activity = YIELDING
        }
        if m.reversals >= 3 && w.tick - m.reversed < 60 {
            activity = REVERSAL
        }
    } else {
        m.last_remaining = m.remaining;
        m.sample = w.tick;
        m.stall = 0;
    }
    if m.last_remaining == 0. {
        m.last_remaining = m.remaining
    }
    // Controllers own command acceleration. Curb contacts may project a horizontal request
    // almost to zero for one tick. Feeding that back as desired speed can trap an actor on a riser.
    let previous = physical(
        if m.kind == psy::KINEMATIC {
            m.request
        } else {
            grid.a[id].vel
        },
        volume,
    );
    if volume {
        // Brake before the boundary and bound the final step independently of steering.
        let lo = (g.bounds[0] - m.pos[1]).min(0.);
        let hi = (g.bounds[1] - m.pos[1]).max(0.);
        requested[1] =
            requested[1].clamp(-sqrt(-2. * acceleration * lo), sqrt(2. * acceleration * hi));
    }
    let mut next = add(
        previous,
        limit(
            sub(physical(requested, volume), previous),
            acceleration * elapsed,
        ),
    );
    if activity == INVALIDATED || activity == UNREACHABLE {
        next = ZERO
    }
    if volume {
        next[1] = next[1].clamp(
            (g.bounds[0] - m.pos[1]).min(0.) / DT,
            (g.bounds[1] - m.pos[1]).max(0.) / DT,
        )
    }
    let facing = if m.booking.seat != 0 && m.next == 0 && distance < 0.24 {
        face
    } else {
        next
    };
    if length(facing) > 0.025 {
        m.facing = turn(m.facing, unit(facing), turn_rate * elapsed);
    }
    m.request = next;
    m.correction = sub(next, m.wish);
    state(w, id, activity)
}
pub fn step(w: &mut World) -> i32 {
    // Scratch is recreated by the SDK for every invocation.
    let grid = unsafe { &mut *(&raw mut GRID) };
    let status = grid.snapshot(w);
    if status != 0 {
        return status;
    }
    w.district.advance(w.tick);
    service::step(w);
    w.planner
        .advance(w.tick, &w.member, &w.ids[..w.count as usize]);
    if grid.observers_only {
        return 0;
    }
    for j in 0..w.count as usize {
        let id = w.ids[j] as usize;
        let m = &w.member[id];
        if m.enabled == 0 || m.group == 0 || m.owner == 2 {
            continue;
        }
        if w.tick == 1 {
            // Use the first completed core step to seed the spatial index.
            state(w, id, PLANNING);
            continue;
        }
        seek(w, grid, id);
        let m = &w.member[id];
        if m.kind == psy::DYNAMIC && m.owner == 0 {
            let Some(body) = psy::body(m.actor) else {
                return 43;
            };
            let delta = physical(
                sub(m.request, body.velocity),
                w.group[m.group as usize].volume != 0,
            );
            if dot(delta, delta) > 1e-12 {
                psy::apply(
                    m.actor,
                    psy::IMPULSE,
                    psy::Action {
                        vector: mul(delta, body.mass),
                        point: ZERO,
                    },
                );
            }
        }
    }
    for g in &mut w.group[1..] {
        if g.overlap > 0.001 {
            g.overlap_ticks += 1
        }
    }
    controller::submit(w)
}
pub fn commit(w: &mut World) -> i32 {
    let code = controller::collect(w);
    if code != 0 {
        return code;
    }
    let grid = unsafe { &mut *(&raw mut GRID) };
    grid.scale = 1.;
    grid.planar = !w.group.iter().any(|g| g.count != 0 && g.volume != 0);
    for g in &w.group {
        if g.count != 0 {
            grid.scale = grid.scale.max(g.radii[1]).max(2. * g.largest)
        }
    }
    // In a mixed population the horizontal metric can accept an
    // overlapping upright pair several vertical cells apart. Give only
    // Y the extra reach. Uniform ground and flight grids stay unchanged.
    let mut y_scale = grid.scale;
    if !grid.planar && w.group.iter().any(|g| g.count != 0 && g.volume == 0) {
        let mut tallest = 0f32;
        for &id in &w.ids[..w.count as usize] {
            let m = &w.member[id as usize];
            if m.enabled != 0 {
                tallest = tallest.max(m.half)
            }
        }
        y_scale = y_scale.max(2. * tallest);
    }
    let mut low_top = f32::MAX;
    let mut high_base = f32::MIN;
    let mut tallest = 0f32;
    let mut due = [0u32; N];
    let mut scheduled = 0;
    let mut rows = [[0f32; 4]; 1 + N * 4];
    let mut count = 0;
    for &id in &w.ids[..w.count as usize] {
        let m = &mut w.member[id as usize];
        if m.enabled == 0 {
            continue;
        }
        let g = &w.group[m.group as usize];
        if m.owner == 2 {
            let Some(p) = psy::pose(m.actor) else {
                return 48;
            };
            // Controller roots are read only. Preserve the interval start
            // just before the committed position replaces the previous pose.
            m.old = m.pos;
            m.pos = p.translation;
            m.facing = forward(p.rotation);
        } else {
            let Some(b) = psy::body(m.actor) else {
                return 43;
            };
            m.pos = b.translation;
        }
        m.accepted = sub(m.pos, m.old);
        if m.owner == 2 {
            let now = if dot(m.accepted, m.accepted) > 1e-9 {
                MOVING
            } else {
                IDLE
            };
            if m.status != now {
                m.status = now;
                m.since = w.tick
            }
            // A passive observer may publish a cheaper, staggered sample. The
            // controller and private movement integrate at full rate throughout.
            if w.tick == 1 || (w.tick + id) % m.monitor == 0 {
                m.tick = w.tick;
            }
            m.age = w.tick - m.tick;
        }
        m.velocity = mul(m.accepted, 1. / DT);
        let cell = [
            floor(m.pos[0] / grid.scale),
            if grid.planar {
                0
            } else {
                floor(m.pos[1] / y_scale)
            },
            floor(m.pos[2] / grid.scale),
        ];
        let k = grid.slot(cell);
        let i = id as usize;
        let a = &mut grid.a[i];
        a.cell = cell;
        a.pos = m.pos;
        a.half = m.half;
        a.radius = m.radius;
        // Only a planar population larger than the scan cap can
        // lose a peer to unrelated floors in the same XZ column.
        if grid.planar && w.count > 30 {
            low_top = low_top.min(m.pos[1] + m.half);
            high_base = high_base.max(m.pos[1] - m.half);
            tallest = tallest.max(m.half);
        }
        a.vel = m.velocity;
        grid.next[i] = grid.head[k];
        grid.head[k] = id;
        let delta = physical(m.accepted, g.volume != 0);
        let distance2 = dot(delta, delta);
        // Match sqrt's zero interval. A stationary stance keeps its phase.
        if distance2 > 1e-16 {
            let phase = m.phase + sqrt(distance2) / (g.scale * 1.48);
            m.phase = if phase < 1. { phase } else { phase % 1. };
        }
        if m.owner == 2 && m.age > 0 {
            continue;
        }
        if m.group != 0 {
            due[scheduled] = id;
            scheduled += 1;
        }
        let motion = if m.owner == 1 { m.request } else { m.velocity };
        psy::set(
            m.actor,
            key("Member"),
            key("motion"),
            &row(motion, m.status as f32),
        );
        psy::set(m.actor, key("Member"), key("pose"), &row(m.facing, m.phase));
        psy::set(m.actor, key("Member"), key("status"), &m.status);
        psy::set(m.actor, key("Member"), key("tick"), &w.tick);
        if g.style == 0 || m.owner == 2 {
            continue;
        }
        let j = 1 + count * 4;
        count += 1;
        rows[j] = row(
            m.pos,
            if g.style == 2 && m.booking.occupied != 0 && g.field != 0 {
                7.
            } else {
                g.style as f32
            },
        );
        rows[j + 1] = row(m.facing, m.phase);
        rows[j + 2] = row(g.tint, g.scale);
        rows[j + 3] = row(m.accepted, id as f32);
    }
    // Retain the single-floor stencil when a capsule connects
    // both extremes, as on a continuous grade. A gap wider than
    // a diameter cannot have such a connecting member.
    let stacked = low_top < high_base
        && (high_base - low_top > 2. * tallest
            || !w.ids[..w.count as usize].iter().any(|&id| {
                let i = id as usize;
                let a = &grid.a[i];
                w.member[i].enabled != 0
                    && a.pos[1] - a.half <= low_top
                    && a.pos[1] + a.half >= high_base
            }));
    if stacked {
        // Rebuild from this commit's coordinates after a teleport,
        // lift ride or action. A pair overlapping in height is in
        // either the same band or adjacent bands. Walk same-band
        // cells first, leaving the 30-visit and eight-peer caps fixed.
        let span = (2. * tallest).max(1e-6);
        grid.head.fill(0);
        let mut bands = 0u64;
        for &id in &w.ids[..w.count as usize] {
            let i = id as usize;
            if w.member[i].enabled == 0 {
                continue;
            }
            let a = &mut grid.a[i];
            a.cell[1] = floor(a.pos[1] / span);
            bands |= 1u64 << ((a.cell[1] as u32) & 63);
            let cell = a.cell;
            let slot = grid.slot(cell);
            grid.next[i] = grid.head[slot];
            grid.head[slot] = id;
        }
        // Adjacent occupied bands always set adjacent bits. Folding
        // into 64 bits can only cause extra visits. When all bands
        // are isolated we can keep the nine-cell XZ stencil.
        grid.planar = (bands & bands.rotate_left(1)) == 0;
    }
    for &id in &due[..scheduled] {
        let m = &mut w.member[id as usize];
        let g = &mut w.group[m.group as usize];
        g.checks += grid.nearest(id as usize, g, m);
        if m.owner == 2 {
            let mut count = 0u32;
            let mut conflicts = 0u32;
            let mut minimum = 1000f32;
            for &j in &m.near {
                if j == 0 {
                    break;
                }
                let a = &grid.a[j as usize];
                let offset = physical(sub(a.pos, m.pos), g.volume != 0);
                let gap = length(offset) - m.radius - a.radius;
                minimum = minimum.min(gap);
                count += 1;
                if gap < 0.38 && dot(offset, sub(a.vel, m.velocity)) < 0. {
                    conflicts += 1
                }
            }
            if count == 0 {
                minimum = 0.
            }
            m.conflicts = conflicts;
            psy::set(
                m.actor,
                key("Member"),
                key("social"),
                &[m.near[0] as f32, count as f32, minimum, conflicts as f32],
            );
        }
    }
    rows[0] = [count as f32, w.tick as f32, 0., 0.];
    psy::publish(key("figures"), &rows[..1 + count * 4]);
    0
}
