//! Rebuild the emitter topology at a committed tick. Both plans and the
//! checkpoint belong to the same guest. No old or new presentation is read.
use super::*;

pub const NO_PREVIOUS_INPUT: u32 = 1;
pub const BAD_PLAN: u32 = 2;
pub const BAD_STATE: u32 = 3;
pub const SYSTEM_CHANGED: u32 = 4;
pub const EFFECT_MISSING: u32 = 5;
pub const CONTROL_MISSING: u32 = 6;
pub const CONTROL_CHANGED: u32 = 7;
pub const ENUM_UNVERIFIABLE: u32 = 8;
pub const OUT_OF_RANGE: u32 = 9;
pub const CHOICE_REMOVED: u32 = 10;

#[derive(Clone, Copy, Debug, Default)]
pub struct Report {
    pub status: u32,
    pub reason: u32,
    pub tick: u32,
    pub failed_handle: u32,
    pub failed_key: u32,
    pub kept_instances: u32,
    pub paused_instances: u32,
    pub kept_parameters: u32,
    pub initialized_parameters: u32,
    pub snapped_parameters: u32,
    pub cleared_particles: u32,
    pub cleared_groups: u32,
    pub cleared_child_requests: u32,
    pub cancelled_bursts: u32,
    pub cancelled_births: u32,
}

impl Report {
    pub fn rejected(tick: u32, reason: u32, handle: u32, key: u32) -> Self {
        Self {
            status: REJECTED,
            tick,
            reason,
            failed_handle: handle,
            failed_key: key,
            ..Self::default()
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Controls {
    current: [Vec4; 16],
    targets: [Vec4; 16],
    fixed_quality: bool,
}

// A migration may keep 16 instances with 16 selections of up to 256
// labels each. Index the new plan once instead of scanning all labels
// for every current and target value. This scratch never enters a save.
struct ChoiceIndex {
    heads: [[u16; 128]; 16],
    links: [[u16; 256]; 16],
}
impl ChoiceIndex {
    fn fill(&mut self, p: &Plan) {
        for slot in 0..p.param_count as usize {
            for (n, identity) in p.names(slot).iter().enumerate() {
                let head = &mut self.heads[slot][identity[0] as usize & 127];
                self.links[slot][n] = *head;
                *head = n as u16 + 1;
            }
        }
    }
    fn locate(&self, p: &Plan, slot: usize, identity: [u32; 3]) -> Option<f32> {
        let mut found = None;
        let mut entry = self.heads[slot][identity[0] as usize & 127];
        while entry != 0 {
            let ordinal = entry as usize - 1;
            let new = p.names(slot)[ordinal];
            if new[0] == identity[0] {
                if new != identity || found.is_some() {
                    return None;
                }
                found = Some(ordinal as f32);
            }
            entry = self.links[slot][ordinal];
        }
        found
    }
}

impl Controls {
    fn prepare(
        &mut self,
        previous: &Plan,
        next: &Plan,
        labels: &ChoiceIndex,
        v: &Instance,
        report: &mut Report,
    ) -> Result<(), (u32, u32)> {
        if previous.key == 0 || previous.key != next.key {
            return Err((SYSTEM_CHANGED, previous.key));
        }
        if !previous.members[..previous.emitter_count as usize].contains(&v.effect) {
            return Err((BAD_STATE, v.effect));
        }
        let first = next.members[..next.emitter_count as usize]
            .iter()
            .position(|&key| key == v.effect)
            .ok_or((EFFECT_MISSING, v.effect))?;
        self.fixed_quality = next.emitters[first].flags & plan::FIXED_QUALITY != 0;

        // Match controls by qualified key and owner, never array index.
        for (i, d) in next.params[..next.param_count as usize].iter().enumerate() {
            self.current[i] = d.default;
            self.targets[i] = d.default;
            if next.param_members[i] == v.effect {
                report.initialized_parameters += 1;
            }
        }
        for (i, old) in previous.params[..previous.param_count as usize]
            .iter()
            .enumerate()
        {
            if previous.param_members[i] != v.effect {
                continue;
            }
            let Some(j) = param(next, old.key) else {
                // A derived value has no pending author input to preserve.
                if old.binding != 0 {
                    continue;
                }
                return Err((CONTROL_MISSING, old.key));
            };
            let new = &next.params[j];
            if next.param_members[j] != v.effect
                || old.kind != new.kind
                || old.binding != new.binding
            {
                return Err((CONTROL_CHANGED, old.key));
            }
            if old.binding != 0 {
                continue;
            }
            let remap=|mut value:Vec4|->Result<Vec4,(u32,u32)>{
                if plan::named(old.kind){
                    if previous.names(i).is_empty()||next.names(j).is_empty(){
                        return Err((ENUM_UNVERIFIABLE,old.key))
                    }
                    if !validate::acceptable(old,value){return Err((BAD_STATE,old.key))}
                    let identity=previous.names(i)[value[0] as usize];
                    value[0]=labels.locate(next,j,identity).ok_or((CHOICE_REMOVED,old.key))?;
                }
                Ok(value)
            };
            let (current, target) = (remap(v.params[i])?, remap(v.targets[i])?);
            if !validate::acceptable(new, current) || !validate::acceptable(new, target) {
                return Err((OUT_OF_RANGE, old.key));
            }
            self.targets[j] = target;
            self.current[j] = if new.smooth == 0. && current != target {
                // An unsmoothed manual parameter will never chase a target.
                report.snapped_parameters += 1;
                target
            } else {
                current
            };
            report.kept_parameters += 1;
            report.initialized_parameters -= 1;
        }
        Ok(())
    }

    fn apply(self, v: &mut Instance) {
        v.params = self.current;
        v.targets = self.targets;
        v.previous = v.current;
        v.reset = 1;
        v.ticks = 0;
        v.live = 0;
        v.pending = 0;
        v.distance = 0.;
        v.speed = 0.;
        v.surface = Surface::default();
        v.has_surface = 0;
        v.schedule.fill(Schedule {
            trail_break: 1,
            ..Schedule::default()
        });
        // Honor comfort across topology changes. Retain the reference-view
        // policy when both systems use adaptive quality.
        if self.fixed_quality || v.quality.configured & 3 == 2 {
            let reduced = v.quality.reduced();
            let priority = v.quality.priority();
            v.quality = Quality {
                tier: 3,
                multiplier: 1.,
                configured: (priority << 24) | (u32::from(reduced) << 8) | (u32::from(self.fixed_quality) << 1),
                ..Quality::default()
            };
        }
        v.quality.denied = 0;
        v.quality.changes = 0;
    }
}

impl State {
    pub fn reconfigure(&mut self, previous: &Plan, next: &Plan) -> Report {
        if !validate::valid(previous) || !validate::valid(next) {
            return Report::rejected(self.tick, BAD_PLAN, 0, 0);
        }
        if self.fault != 0
            || self.side > 1
            || self.count as usize != self.pending[self.side as usize].len()
            || self.count as usize > MAX_EVENT_GROUPS
            || self.next_receipt as usize > self.receipts.len().max(REQUESTS)
            || self.generation > 0x00ff_ffff
        {
            return Report::rejected(self.tick, BAD_STATE, 0, 0);
        }
        let mut report = Report {
            status: ACCEPTED,
            tick: self.tick,
            ..Report::default()
        };
        let mut labels = ChoiceIndex { heads: [[0; 128]; 16], links: [[0; 256]; 16] };
        if next.magic == plan::CHOICE_MAGIC {
            labels.fill(next);
        }
        let mut controls = vec![Controls::default(); self.instances.len()];
        for (ix, v) in self.instances.iter().enumerate() {
            if !v.active() {
                continue;
            }
            if v.handle >> 8 == 0
                || index(v.handle) != ix
                || v.handle >> 8 > self.generation
                || v.request == 0
                || v.paused > 1
                || !matches!(v.phase, PLAYING | DRAINING | FADING)
            {
                return Report::rejected(self.tick, BAD_STATE, v.handle, 0);
            }
            if let Err((reason, key)) = controls[ix].prepare(previous, next, &labels, v, &mut report) {
                return Report::rejected(self.tick, reason, v.handle, key);
            }
            report.kept_instances += 1;
            report.paused_instances += v.paused;
        }
        // All checks have completed. No mutation on any failure path above.
        report.cleared_groups = self.count;
        for group in &self.pending[self.side as usize][..self.count as usize] {
            inc(&mut report.cleared_child_requests, group.count);
        }
        for pool in &self.emitters {
            inc(&mut report.cleared_particles, pool.live);
        }
        for receipt in &mut self.receipts {
            if receipt.status == QUEUED {
                receipt.status = REJECTED;
                receipt.applied_tick = self.tick;
                receipt.dropped = receipt.requested;
                report.cancelled_bursts += 1;
                inc(&mut report.cancelled_births, receipt.requested);
            }
        }
        for (ix, v) in self.instances.iter_mut().enumerate() {
            if v.active() {
                controls[ix].apply(v)
            } else {
                *v = Instance::default()
            }
        }
        // Keep the committed tick guard, handle generation, event ordinal
        // and request history. Everything indexed by the old topology goes.
        self.budget = 0;
        self.lookup_budget = 0;
        self.side = 0;
        self.count = 0;
        self.emitters.fill(Stats::default());
        self.heads.fill(0);
        self.scene_casts.fill([0; 2]);
        for queue in &mut self.pending {
            queue.clear()
        }
        // An unused slot's ID is its generation token. Keep just that token
        // so restarting a seed cannot immediately reuse a retired particle
        // or native lamp ID. No live rows remain after this operation.
        self.ensure_slots(next.total_slots() as usize);
        for slot in &mut self.particles {
            *slot = Particle {
                id: slot.id,
                ..Particle::default()
            };
        }
        report
    }
}
