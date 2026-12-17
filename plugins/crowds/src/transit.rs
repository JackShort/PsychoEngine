//! Explicit logical pedestrians in certified one-way strips.
//! Identity is permanent for the lifetime of a strip. A decorative instance has none.
//! Each lane advances front to back from its last committed spacing.
use super::*;
const LOGICAL: usize = 5000;
const STREAMS: usize = 8;
// Four equal rows of instance slots, each drawing the same short prefix.
// This private immutable table is outside the persistent world record.
const DRAW_LAYERS: usize = 4;
const DRAW_SLOTS: usize = (LOGICAL + 10000) / DRAW_LAYERS;
static DRAW_ROWS: [u32; DRAW_SLOTS] = {
    let mut table = [0; DRAW_SLOTS];
    let mut i = 0;
    while i < DRAW_SLOTS {
        table[i] = i as u32;
        i += 1;
    }
    table
};
const HEAD: usize = 8 + 5 * STREAMS;
const BASE: u32 = N as u32 + 1;
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Lane {
    first: u32,
    n: u32,
    columns: u32,
    created: u32,
    seed: u32,
    stride: u32,
    origin: V,
    heading: V,
    step: [f32; 2],
    travel: f32,
    speed: [f32; 2],
    accel: f32,
    radius: f32,
    tint: V,
    closed: u32,
    stop: f32,
    revision: u32,
    changed: u32,
    replans: u32,
    checked: u32,
    updated: u32,
    age: u32,
    held: u32,
    reached: u32,
    busiest: u32,
    least: f32,
}
include!("junction.rs");

#[repr(C)]
pub struct District {
    balance: [[[u16; 2]; 256]; STREAMS],
    records: [Row; HEAD + LOGICAL],
    lanes: [Lane; STREAMS],
    n: u32,
    ambient: u32,
    paused: u32,
    arms: [Arm; STREAMS],
    zones: [Zone; STREAMS / 2],
    integrated: u32,
}
fn phase(column: u32, stride: u32, tick: u32) -> u32 {
    (tick + column) % stride
}
fn position(l: &Lane, i: u32, d: f32) -> V {
    let x = ((i % l.columns) as f32 - 0.5 * (l.columns - 1) as f32) * l.step[0];
    add(l.origin, add(mul(side(l.heading), x), mul(l.heading, d)))
}
impl District {
    pub fn pause(&mut self, value: u32) {
        self.paused = value;
    }
    pub fn command(&mut self, t: u32, tick: u32) -> Ack {
        if t == key("audience") {
            let count = u("count");
            let cols = u("columns");
            let origin = v("origin");
            let delta = v("step");
            if delta[0].abs() < 0.48 || delta[2].abs() < 0.52 {
                return Err((8, cols));
            }
            self.records[1] = row(origin, count as f32);
            self.records[2] = row(delta, cols as f32);
            self.records[3] = row(v("tint"), u("seated") as f32);
            self.ambient = count;
            self.records[4][0] = u("filmIds") as f32;
            return Ok(count);
        }
        let index = idx("stream") - 1;
        if t == key("junction") {
            return self.connect(index, idx("other") - 1, tick);
        }
        if t == key("admission") {
            let a = &mut self.arms[index];
            if a.zone == 0 {
                return Err((1, index as u32 + 1));
            }
            let closed = 1 - u("open");
            if a.closed != closed {
                a.closed = closed;
                let l = &mut self.lanes[index];
                l.revision += 1;
                l.replans += l.n - a.entered;
                l.changed = tick;
            }
            return Ok(self.lanes[index].revision);
        }
        let l = &mut self.lanes[index];
        if t == key("barrier") {
            if l.n == 0 {
                return Err((1, index as u32 + 1));
            }
            let closed = u("closed");
            let at = f("distance");
            if at < l.radius || at > l.travel {
                return Err((4, index as u32 + 1));
            }
            if self.arms[index].zone != 0 && closed != 0 && at >= self.arms[index].lo {
                return Err((22, index as u32 + 1));
            }
            if l.closed != closed || l.stop != at {
                l.closed = closed;
                l.stop = at;
                l.changed = tick;
                l.revision += 1;
                l.replans += l.n - l.reached
            }
            return Ok(l.revision);
        }
        if t == key("redirect") {
            let id = u("id");
            let goal = f("distance");
            if id < l.first || id >= l.first + l.n {
                return Err((1, id));
            }
            if self.arms[index].zone != 0 && goal <= self.arms[index].hi + 0.02 {
                return Err((22, id));
            }
            let local = id - l.first;
            let k = (id - BASE) as usize + HEAD;
            let gap = l.radius * 2. + 0.04;
            if goal < self.records[k][0]
                || local >= l.columns && goal > self.records[k - l.columns as usize][2] - gap
                || local + l.columns < l.n && goal < self.records[k + l.columns as usize][2] + gap
            {
                return Err((8, id));
            }
            self.records[k][2] = goal;
            self.records[k][3] = 0.;
            l.replans += 1;
            l.revision += 1;
            return Ok(id);
        }
        let n = u("count");
        let columns = u("columns");
        let stride = u("stride");
        let radius = f("radius");
        let step: [f32; 2] = input("spacing");
        let speed: [f32; 2] = input("speed");
        let travel = f("distance");
        let heading = unit(flat(v("direction")));
        if l.n != 0 {
            return Err((15, index as u32 + 1));
        }
        if self.n + n > LOGICAL as u32 {
            return Err((6, LOGICAL as u32));
        }
        if step[0] < radius * 2. + 0.04 || step[1] < radius * 2. + 0.04 || columns > n {
            return Err((8, columns));
        }
        if speed[0] > speed[1] || length(heading) < 0.99 {
            return Err((4, columns));
        }
        let first = self.n + BASE;
        *l = Lane {
            first,
            n,
            columns,
            created: tick,
            seed: u("seed"),
            stride,
            origin: v("origin"),
            heading,
            step,
            travel,
            speed,
            accel: f("acceleration"),
            radius,
            tint: v("tint"),
            revision: 1,
            changed: tick,
            least: step[1],
            ..Default::default()
        };
        let variability = (step[1] - 2. * radius - 0.04) * 0.62;
        for i in 0..n {
            let home = -((i / columns) as f32) * step[1];
            let jitter = noise((first + i) ^ l.seed) * variability;
            self.records[HEAD + (self.n + i) as usize] = [home, 0., home + travel + jitter, 0.];
        }
        self.records[5 + index / 4][index % 4] = u("filmIds") as f32;
        self.n += n;
        Ok(first)
    }
    pub fn advance(&mut self, tick: u32) {
        let active = (self.n + self.ambient) as usize;
        if active == 0 {
            // The last cosmetic seat can be removed while no stream exists.
            // Clear both committed channels instead of drawing a stale row.
            if self.records[0][1] > 0. {
                self.records[0] = [0.; 4];
                psy::publish(key("district"), &self.records[..0]);
                psy::publish(key("drawRows"), &DRAW_ROWS[..0]);
            }
            return;
        }
        self.integrated = tick;
        if self.paused == 0 {
            for z in &mut self.zones {
                if z.pair[0] != 0 {
                    z.decide(&mut self.arms);
                }
            }
        }
        self.records[0] = [self.n as f32, self.ambient as f32, tick as f32, 0.];
        for (index, l) in self.lanes.iter_mut().enumerate() {
            if l.n == 0 {
                continue;
            }
            let arm = &mut self.arms[index];
            let controlled = arm.zone != 0 && self.paused == 0;
            if controlled {
                arm.reset();
            }
            l.updated = 0;
            l.checked = 0;
            l.age = 0;
            l.held = 0;
            l.reached = 0;
            l.busiest = 0;
            let gap = 2. * l.radius + 0.04;
            let age = tick - l.created;
            for column in 0..l.columns {
                let lag = phase(column, l.stride, age).min(age);
                l.age = l.age.max(lag);
                let count = &mut self.balance[index][column as usize];
                if lag > 0 && self.paused == 0 {
                    l.held += count[0] as u32;
                    l.reached += count[1] as u32;
                    l.busiest = l.busiest.max(count[0] as u32);
                    continue;
                }
                let before = l.reached;
                let dt = l.stride.min(age.max(1)) as f32 * DT;
                let mut upper = 1e8;
                let mut i = column;
                let mut backlog = 0;
                while i < l.n {
                    let id = l.first + i;
                    let sample = &mut self.records[HEAD + (id - BASE) as usize];
                    if sample[3] <= 0. {
                        l.updated += 1;
                        let desired = sample[2];
                        let current = sample[0];
                        let mut goal = desired.min(upper);
                        if l.closed != 0 && current < l.stop {
                            goal = goal.min(l.stop - l.radius)
                        }
                        if controlled && arm.grant == 0 && current <= arm.lo {
                            goal = goal.min(arm.lo);
                        }
                        let max = l.speed[0]
                            + (l.speed[1] - l.speed[0]) * noise(l.seed ^ id.wrapping_mul(271));
                        let velocity = (sample[1] + dt * l.accel).min(max);
                        let advance = if self.paused != 0 {
                            0.
                        } else {
                            (velocity * dt).min((goal - current).max(0.))
                        };
                        sample[0] += advance;
                        if controlled && current < arm.hi {
                            // Clamp the endpoint against cancellation at the stop line.
                            if arm.grant == 0 && current <= arm.lo {
                                sample[0] = sample[0].min(arm.lo);
                            }
                            arm.observe(current, sample, l.closed == 0 || sample[0] >= l.stop);
                        }
                        sample[1] = advance / dt;
                        if desired - sample[0] <= 0.0001 {
                            sample[3] = tick as f32;
                            sample[1] = 0.;
                        }
                        if i >= l.columns {
                            l.checked += 1;
                            l.least = l.least.min(upper + gap - sample[0]);
                        }
                    }
                    if sample[3] > 0. {
                        l.reached += 1
                    } else if sample[1] < 0.018 {
                        l.held += 1;
                        backlog += 1
                    }
                    upper = sample[0] - gap;
                    i += l.columns;
                }
                *count = [backlog as u16, (l.reached - before) as u16];
                l.busiest = l.busiest.max(backlog);
            }
            let h = 8 + index * 5;
            self.records[h] = row(l.origin, (l.first - BASE) as f32);
            self.records[h + 1] = row(l.heading, l.n as f32);
            self.records[h + 2] = [l.step[0], l.columns as f32, l.stride as f32, age as f32];
            self.records[h + 3] = row(l.tint, l.radius);
            self.records[h + 4] = [l.closed as f32, l.stop, l.revision as f32, l.checked as f32];
        }
        psy::publish(key("district"), &self.records[..HEAD + self.n as usize]);
        let used = active.div_ceil(DRAW_LAYERS);
        psy::publish(key("drawRows"), &DRAW_ROWS[..used]);
    }
    pub fn query(&self, t: u32, tick: u32) {
        output("integrated", self.integrated);
        if t == key("crossing") {
            self.report_arm(idx("stream") - 1, tick);
            return;
        }
        let l = &self.lanes[idx("stream") - 1];
        if t == key("population") {
            output("count", l.n);
            output("first", l.first);
            output("columns", l.columns);
            output("tier", if l.stride > 1 { 3u32 } else { 2u32 });
            output("stride", l.stride);
            output("logical", self.n);
            output("ambient", self.ambient);
            output("revision", l.revision);
            output("replans", l.replans);
            output("checks", l.checked);
            output("updated", l.updated);
            output("age", l.age);
            output("waiting", l.held);
            output("arrived", l.reached);
            output("longest", l.busiest);
            output("minimum", l.least);
            output("tick", tick);
            return;
        }
        let mut ids = [0u32; 32];
        let mut positions = [ZERO; 32];
        let mut goals = [ZERO; 32];
        let mut data = [[0f32; 4]; 32];
        let mut held = [0u32; 32];
        let offset = u("offset");
        for j in 0..32 {
            let local = offset + j as u32;
            if local >= l.n {
                break;
            }
            let id = l.first + local;
            let q = self.records[HEAD + (id - BASE) as usize];
            let age = self.integrated.saturating_sub(l.created);
            ids[j] = id;
            held[j] = (-q[3]).max(0.) as u32;
            positions[j] = position(l, local, q[0]);
            goals[j] = position(l, local, q[2]);
            data[j] = [
                q[1],
                q[2] - q[0],
                phase(local % l.columns, l.stride, age).min(age) as f32,
                q[3].max(0.),
            ];
        }
        output("ids", ids);
        output("positions", positions);
        output("goals", goals);
        output("state", data);
        output("heldTicks", held);
        output("tick", tick);
    }
}
