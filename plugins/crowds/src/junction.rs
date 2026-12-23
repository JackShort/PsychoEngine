//! Planar two-way pedestrian crossing arbitration for paired one-way strips.
//!
//! Protected entry/exit limits derive from the swept disks of both full column arrays.
//! Pairs arbitrate on the committed tick before either strip advances, ensuring safe
//! draining and alternating contested turns.

use crate::math::{Row, V};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Arm {
    pub zone: u32,
    pub other: u32,
    pub closed: u32,
    pub grant: u32,
    pub trigger: f32,
    pub lo: f32,
    pub hi: f32,
    pub entered: u32,
    pub exited: u32,
    pub grants: u32,
    pub demand: u32,
    pub waiting: u32,
    pub oldest: u32,
    pub peak: u32,
    pub checks: u32,
}

impl Arm {
    #[inline]
    pub fn ready(self) -> bool {
        self.demand > 0 && self.closed == 0
    }

    pub fn reset(&mut self) {
        self.demand = 0;
        self.waiting = 0;
        self.oldest = 0;
        self.checks = 0;
    }

    pub fn observe(&mut self, before: f32, record: &mut Row, clear: bool) {
        self.checks += 1;
        let after = record[0];
        if before <= self.lo && after > self.lo {
            self.entered += 1;
            record[3] = 0.0;
        }
        if before < self.hi && after >= self.hi {
            self.exited += 1;
        }
        if after >= self.trigger && after <= self.lo && clear {
            self.demand += 1;
            if self.grant == 0 && record[1] < 0.018 {
                // While held, count waiting ticks negatively in the unused arrival slot.
                record[3] = (record[3] - 1.0).max(-16_777_216.0);
                self.oldest = self.oldest.max((-record[3]) as u32);
                self.peak = self.peak.max(self.oldest);
                self.waiting += 1;
                return;
            }
        }
        record[3] = 0.0;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Zone {
    pub pair: [u32; 2],
    pub center: V,
    pub clearance: f32,
    pub quantum: u32,
    pub owner: u32,
    pub token: u32,
    pub elapsed: u32,
    pub draining: u32,
    pub baseline: u32,
    pub previous: u32,
}

impl Zone {
    pub fn decide(&mut self, arms: &mut [Arm]) {
        let [a, b] = self.pair;
        if a == 0 || b == 0 {
            return;
        }
        let ia = (a - 1) as usize;
        let ib = (b - 1) as usize;
        let ready = [arms[ia].ready(), arms[ib].ready()];
        if self.owner != 0 {
            let own = &arms[(self.owner - 1) as usize];
            let contested = if self.owner == a { ready[1] } else { ready[0] };
            // Never interrupt a traveller already inside; under contention admit at least one.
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
        arms[ia].grant = u32::from(self.owner == a && self.draining == 0);
        arms[ib].grant = u32::from(self.owner == b && self.draining == 0);
    }
}
