// A registered pair of directed, planar strips has exactly one shared box.
// Limits come from the swept disks of the two full column arrays. Pairs
// arbitrate on the previous committed tick before either strip advances.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Arm {
    zone: u32,
    other: u32,
    closed: u32,
    grant: u32,
    trigger: f32,
    lo: f32,
    hi: f32,
    entered: u32,
    exited: u32,
    grants: u32,
    demand: u32,
    waiting: u32,
    oldest: u32,
    peak: u32,
    checks: u32,
}
impl Arm {
    fn ready(self) -> bool {
        self.demand > 0 && self.closed == 0
    }
    fn reset(&mut self) {
        self.demand = 0;
        self.waiting = 0;
        self.oldest = 0;
        self.checks = 0;
    }
    fn observe(&mut self, before: f32, record: &mut Row, clear: bool) {
        self.checks += 1;
        let after = record[0];
        if before <= self.lo && after > self.lo {
            self.entered += 1;
            record[3] = 0.;
        }
        if before < self.hi && after >= self.hi {
            self.exited += 1;
        }
        if after >= self.trigger && after <= self.lo && clear {
            self.demand += 1;
            if self.grant == 0 && record[1] < 0.018 {
                // While held, count waiting ticks in the otherwise unused
                // completion cell. Never expose a negative arrival timestamp.
                record[3] = (record[3] - 1.).max(-16_777_216.);
                self.oldest = self.oldest.max((-record[3]) as u32);
                self.peak = self.peak.max(self.oldest);
                self.waiting += 1;
                return;
            }
        }
        record[3] = 0.;
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Zone {
    pair: [u32; 2],
    center: V,
    clearance: f32,
    quantum: u32,
    owner: u32,
    token: u32,
    elapsed: u32,
    draining: u32,
    baseline: u32,
    previous: u32,
}
impl Zone {
    fn decide(&mut self, arms: &mut [Arm; STREAMS]) {
        let [a, b] = self.pair;
        let ia = (a - 1) as usize;
        let ib = (b - 1) as usize;
        let ready = [arms[ia].ready(), arms[ib].ready()];
        if self.owner != 0 {
            let own = &arms[(self.owner - 1) as usize];
            let contested = if self.owner == a { ready[1] } else { ready[0] };
            // Never interrupt a traveller already inside. Under contention
            // allow at least one admission per turn, even at very low speed.
            if !own.ready()
                || (contested && self.elapsed >= self.quantum && own.entered > self.baseline)
            {
                self.draining = 1;
            }
            if self.draining != 0 && own.entered == own.exited {
                self.previous = self.owner;
                self.owner = 0;
                self.draining = 0;
                self.elapsed = 0;
            }
        }
        if self.owner == 0 {
            self.owner = match ready {
                [true, true] if self.previous == a => b,
                [true, _] => a,
                [_, true] => b,
                _ => 0,
            };
            if self.owner != 0 {
                self.token += 1;
                let arm = &mut arms[(self.owner - 1) as usize];
                self.baseline = arm.entered;
                arm.grants += 1;
            }
        }
        if self.owner != 0 {
            self.elapsed = self.elapsed.saturating_add(1);
        }
        arms[ia].grant = (self.owner == a && self.draining == 0) as u32;
        arms[ib].grant = (self.owner == b && self.draining == 0) as u32;
    }
}

fn det(a: V, b: V) -> f32 {
    a[0] * b[2] - a[2] * b[0]
}
impl District {
    fn connect(&mut self, index: usize, other: usize, tick: u32) -> Ack {
        let i = index.min(other);
        let j = index.max(other);
        let pair = [i as u32 + 1, j as u32 + 1];
        if i == j {
            return Err((4, pair[0]));
        }
        for k in [i, j] {
            let l = &self.lanes[k];
            let id = k as u32 + 1;
            if l.n == 0 {
                return Err((1, id));
            }
            if self.arms[k].zone != 0 {
                return Err((15, id));
            }
            if l.stride != 1 {
                return Err((21, id));
            }
        }
        let a = &self.lanes[i];
        let b = &self.lanes[j];
        let delta = sub(b.origin, a.origin);
        let sine = det(a.heading, b.heading);
        if delta[1].abs() > 0.02 || sine.abs() < 0.1 {
            return Err((21, pair[0]));
        }
        let distance = [det(delta, b.heading) / sine, det(delta, a.heading) / sine];
        let center = add(a.origin, mul(a.heading, distance[0]));
        let cosine = dot(a.heading, b.heading).abs();
        let clearance = f("clearance");
        let Some(slot) = self.zones.iter().position(|z| z.pair[0] == 0) else {
            return Err((6, (STREAMS / 2) as u32));
        };
        // Each center at or beyond its stop and exit limits lies outside the
        // other strip expanded by both radii, clearance and arithmetic slop.
        let margin = clearance + a.radius + b.radius + 0.05;
        let width = |lane: &Lane| 0.5 * (lane.columns - 1) as f32 * lane.step[0];
        let widths = [width(a), width(b)];
        let mut arms = [Arm::default(); 2];
        for k in 0..2 {
            let id = pair[k];
            let l = &self.lanes[(id - 1) as usize];
            let half = (widths[1 - k] + widths[k] * cosine + margin) / sine.abs();
            let lo = distance[k] - half;
            let hi = distance[k] + half;
            if lo <= 0.01 || hi >= l.travel || (l.closed != 0 && l.stop >= lo) {
                return Err((22, id));
            }
            let trigger = (lo - 0.6 * l.speed[1]).max(lo * 0.2);
            // Progress and destination coordinates are monotonically ordered
            // within each column. Checking the two ends certifies its queue.
            for c in 0..l.columns {
                let back = c + ((l.n - 1 - c) / l.columns) * l.columns;
                let base = HEAD + (l.first - BASE) as usize;
                if self.records[base + c as usize][0] >= trigger
                    || self.records[base + back as usize][2] <= hi + 0.02
                {
                    return Err((22, id));
                }
            }
            arms[k] = Arm {
                zone: slot as u32 + 1,
                other: pair[1 - k],
                lo,
                hi,
                trigger,
                ..Default::default()
            };
        }
        self.zones[slot] = Zone {
            pair,
            center,
            clearance,
            quantum: u("quantum"),
            ..Default::default()
        };
        self.arms[i] = arms[0];
        self.arms[j] = arms[1];
        for k in [i, j] {
            let l = &mut self.lanes[k];
            l.revision += 1;
            l.changed = tick;
        }
        Ok(slot as u32 + 1)
    }
    fn report_arm(&self, index: usize, tick: u32) {
        let a = &self.arms[index];
        let zone = if a.zone == 0 {
            Zone::default()
        } else {
            self.zones[(a.zone - 1) as usize]
        };
        output("other", a.other);
        output("owner", zone.owner);
        output("token", zone.token);
        output("draining", zone.draining);
        output("quantum", zone.quantum);
        output("elapsed", zone.elapsed);
        output("center", zone.center);
        output("clearance", zone.clearance);
        output("section", [a.lo, a.hi]);
        output("open", (a.zone != 0 && a.closed == 0) as u32);
        output(
            "grant",
            (a.grant != 0 && a.closed == 0 && self.paused == 0) as u32,
        );
        output("inside", a.entered - a.exited);
        output("admitted", a.entered);
        output("exited", a.exited);
        output("grants", a.grants);
        output("demand", a.demand);
        output("waiting", a.waiting);
        output("oldest", a.oldest);
        output("peak", a.peak);
        output("checks", a.checks);
        output("tick", tick);
    }
}
