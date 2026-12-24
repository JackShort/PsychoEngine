use super::*;

use receipts::{BURST, PLAY};
const RESUMING: u32 = 2;
pub(super) fn instance_seed(p: &Plan, first: usize, seed: u32) -> u32 {
    let base = if p.members[first] == 0 { p.seed } else { p.member_seeds[first] };
    if p.emitters[first].flags & plan::FIXED_SEED != 0 { base } else { base ^ hash(seed) }
}

impl State {
    pub fn play(&mut self, p: &Plan, request: u32, seed: u32, position: Vec3, owner: u32) -> Reply {
        self.start(p, 0, request, seed, position, owner)
    }
    pub fn start(&mut self, p: &Plan, effect: u32, request: u32, seed: u32, position: Vec3, owner: u32) -> Reply {
        self.start_inner(p, effect, request, seed, position, owner, 0)
    }
    fn start_inner(
        &mut self,
        p: &Plan,
        effect: u32,
        request: u32,
        seed: u32,
        position: Vec3,
        owner: u32,
        priority: u32,
    ) -> Reply {
        if priority > 255 {
            return reply(0, REJECTED);
        }
        if let Some(r) = self.recorded(request, PLAY, 0) {
            return r;
        }
        if !finite(position) || self.fault != 0 || !validate::valid(p) {
            return reply(0, REJECTED);
        }
        let Some(first) = p.members[..p.emitter_count as usize].iter().position(|k| *k == effect) else {
            return reply(0, REJECTED)
        };
        let (ix, evict_handle) = match self.instances.iter().position(|i| !i.active()) {
            Some(ix) => (ix, None),
            None if self.instances.len() < INSTANCES => (self.instances.len(), None),
            None => {
                // Significance Manager eviction: when all 256 GPU instance slots are occupied,
                // evict the least-significant eligible instance (FADING/DRAINING before PLAYING,
                // lowest priority <= incoming priority, lowest quality tier/score, oldest generation).
                // Higher-priority PLAYING instances are never evicted for lower-priority spawns.
                let victim = self
                    .instances
                    .iter()
                    .enumerate()
                    .filter(|(_, inst)| {
                        inst.active()
                            && (inst.phase != PLAYING || inst.quality.priority() <= priority)
                    })
                    .min_by_key(|(_, inst)| {
                        let lifecycle = match inst.phase {
                            FADING => 0u32,
                            DRAINING => 1u32,
                            _ => 2u32,
                        };
                        let score_bits =
                            if inst.quality.score.is_finite() && inst.quality.score >= 0.0 {
                                inst.quality.score.to_bits()
                            } else {
                                0u32
                            };
                        (
                            lifecycle,
                            inst.quality.priority(),
                            inst.quality.tier,
                            score_bits,
                            inst.handle >> 8,
                        )
                    })
                    .map(|(idx, inst)| (idx, inst.handle));
                let Some((victim_ix, victim_handle)) = victim else {
                    return reply(0, FULL);
                };
                (victim_ix, Some(victim_handle))
            }
        };
        if self.generation >= 0x00ff_ffff {
            return reply(0, FULL);
        }
        let handle = ((self.generation + 1) << 8) | ((ix as u32 + 1) & 255);
        if !self.remember(Receipt {
            id: request,
            handle,
            kind: PLAY,
            status: ACCEPTED,
            applied_tick: self.tick,
            ..Receipt::default()
        }) {
            return reply(0, FULL);
        }
        self.ensure_slots(p.total_slots() as usize);
        if let Some(victim_handle) = evict_handle {
            self.cancel_requests(victim_handle);
            self.clear(p, victim_handle);
        }
        self.generation += 1;
        let mut v = Instance {
            handle,
            request,
            effect,
            seed: instance_seed(p, first, seed),
            owner,
            phase: PLAYING,
            reset: 1,
            offset: position,
            current: Anchor::WORLD,
            previous: Anchor::WORLD,
            ..Instance::default()
        };
        v.current.position = position;
        v.previous.position = position;
        for (i, param) in p.params[..p.param_count as usize].iter().enumerate() {
            v.params[i] = param.default;
            v.targets[i] = param.default;
        }
        for a in &mut v.schedule {
            a.trail_break = 1
        }
        let configured =
            (if p.emitters[first].flags & plan::FIXED_QUALITY != 0 { 2 } else { 0 })
                | (priority << 24);
        v.quality = Quality {
            configured,
            tier: 3,
            multiplier: 1.,
            ..Quality::default()
        };
        if ix == self.instances.len() {
            self.instances.push(v);
        } else {
            self.instances[ix] = v;
        }
        reply(handle, ACCEPTED)
    }
    pub fn choose(&mut self,p:&Plan,handle:u32,key:u32,choice:u32)->Reply{
        if self.inspect(handle).is_none(){return reply(handle,EXPIRED)}
        let Some(k)=param(p,key) else{return reply(handle,REJECTED)};
        let mut entries=p.names(k).iter().enumerate().filter(|(_,item)|item[0]==choice);
        let Some((index,_))=entries.next() else{return reply(handle,REJECTED)};
        if entries.next().is_some(){return reply(handle,REJECTED)}
        self.set(p,handle,key,[index as f32,0.,0.,0.])
    }
    pub fn set(&mut self, p: &Plan, handle: u32, key: u32, value: Vec4) -> Reply {
        if self.inspect(handle).is_none() {
            return reply(handle, EXPIRED);
        }
        let Some(j) = param(p, key) else {
            return reply(handle, REJECTED);
        };
        let d = &p.params[j];
        if p.param_members[j] != self.instances[index(handle)].effect || d.binding != 0 || !validate::acceptable(d, value) {
            return reply(handle, REJECTED);
        }
        let v = &mut self.instances[index(handle)];
        v.targets[j] = value;
        if d.smooth == 0. || matches!(d.kind, 1..=3) {
            v.params[j] = value
        }
        reply(handle, ACCEPTED)
    }
    pub fn burst(&mut self, p: &Plan, handle: u32, request: u32, key: u32, count: u32) -> Reply {
        if let Some(r) = self.recorded(request, BURST, handle) {
            return r;
        }
        let Some(v) = self.inspect(handle) else {
            return reply(handle, EXPIRED);
        };
        let Some(j) = emitter(p, key) else {
            return reply(handle, REJECTED);
        };
        let limit = birth_budget(p);
        if count == 0 || count > limit || v.phase != PLAYING || p.members[j] != v.effect
            || requires_event(&p.emitters[j]) {
            return reply(handle, REJECTED);
        }
        let n = v.schedule[j].burst;
        if n > limit - count {
            return reply(handle, FULL);
        }
        if !self.remember(Receipt {
            id: request,
            handle,
            kind: BURST,
            status: QUEUED,
            emitter: key,
            requested: count,
            offset: n,
            ..Receipt::default()
        }) {
            return reply(handle, FULL);
        }
        self.instances[index(handle)].schedule[j].burst += count;
        reply(handle, QUEUED)
    }

    fn modify(&mut self, handle: u32, change: impl FnOnce(&mut Instance) -> u32) -> Reply {
        if self.inspect(handle).is_none() {
            return reply(handle, EXPIRED);
        }
        reply(handle, change(&mut self.instances[index(handle)]))
    }
    pub fn attach(&mut self, handle: u32, owner: u32, offset: Vec3) -> Reply {
        self.socket(handle, owner, Socket::default(), offset)
    }
    pub fn socket(&mut self, handle: u32, owner: u32, socket: Socket, offset: Vec3) -> Reply {
        self.modify(handle, |v| {
            if owner == 0 || !finite(offset) {
                return REJECTED;
            }
            v.offset = offset;
            v.owner = owner;
            v.socket = socket;
            v.skin = Skin::default();
            v.reset = 1;
            ACCEPTED
        })
    }
    pub fn detach(&mut self, handle: u32) -> Reply {
        self.modify(handle, |v| {
            if v.owner != 0 {
                if v.attachment_status != 0 || v.ticks == 0 {
                    return MISSING;
                }
                v.owner = 0;
                v.offset = v.current.position;
                v.socket = Socket::default();
                v.skin = Skin::default();
                v.reset = 1;
            }
            ACCEPTED
        })
    }
    pub fn place(&mut self, handle: u32, position: Vec3) -> Reply {
        self.modify(handle, |v| {
            if !finite(position) || v.owner != 0 {
                return REJECTED;
            }
            v.offset = position;
            ACCEPTED
        })
    }
    pub fn pause(&mut self, handle: u32) -> Reply {
        self.modify(handle, |v| {
            v.paused = 1;
            ACCEPTED
        })
    }
    pub fn resume(&mut self, handle: u32) -> Reply {
        self.modify(handle, |v| {
            // A stationary pause preserves strip continuity and the
            // fractional distance to the next birth. A different pose
            // observed on resume starts a fresh strip without catch-up.
            if v.paused != 0 && v.reset == 0 {
                v.reset = RESUMING
            }
            v.paused = 0;
            ACCEPTED
        })
    }
    pub fn surface(&mut self, handle: u32, surface: Surface) -> Reply {
        self.modify(handle, |v| {
            if !finite(surface.point)
                || !finite(surface.normal)
                || !finite(surface.velocity)
                || (surface.wet != 0 && surface.normal[1] <= 1e-6)
                || (v.has_surface != 0 && surface.tick < v.surface.tick)
            {
                return REJECTED;
            }
            v.surface = Surface {
                normal: unit(surface.normal),
                ..surface
            };
            v.has_surface = 1;
            ACCEPTED
        })
    }

    pub fn stop(&mut self, p: &Plan, handle: u32, mode: u32, fade_ticks: u32) -> Reply {
        if self.inspect(handle).is_none() {
            return reply(handle, EXPIRED);
        }
        if mode != CLEAR && mode != DRAIN && (mode != FADE || fade_ticks == 0) {
            return reply(handle, REJECTED);
        }
        self.cancel_requests(handle);
        if mode == CLEAR {
            self.clear(p, handle);
            return reply(handle, ACCEPTED);
        }
        self.modify(handle, |v| {
            v.paused = 0;
            v.phase = if mode == DRAIN { DRAINING } else { FADING };
            v.fade_total = fade_ticks;
            v.fade_left = fade_ticks;
            for s in &mut v.schedule {
                s.burst = 0
            }
            ACCEPTED
        })
    }
    pub(super) fn clear(&mut self, p: &Plan, handle: u32) {
        for (i, e) in emitters(p).iter().enumerate() {
            let mut kept = 0;
            let head = self.heads[i];
            let live = self.emitters[i].live;
            for j in 0..live {
                let src = slot(e, head, j);
                if self.particles[src].handle != handle {
                    self.relocate(src, slot(e, head, kept));
                    kept += 1
                }
            }
            inc(&mut self.emitters[i].deaths, live - kept);
            self.emitters[i].live = kept;
        }
        let q = &mut self.pending[self.side as usize];
        let mut kept = 0;
        for k in 0..q.len() {
            if q[k].handle != handle {
                q[kept] = q[k];
                kept += 1
            } else {
                let n = &mut self.emitters[q[k].target as usize].queued;
                *n = n.saturating_sub(q[k].count);
            }
        }
        q.truncate(kept);
        self.count = kept as u32;
        self.instances[index(handle)].phase = 0;
    }

    pub(super) fn prepare(&mut self, p: &Plan, env: &mut impl Environment) {
        for ix in 0..self.instances.len() {
            if self.instances[ix].active() {
                self.resolve(ix, p, env)
            }
        }
    }
    #[inline(never)]
    fn resolve(&mut self, ix: usize, p: &Plan, env: &mut impl Environment) {
        let v = &mut self.instances[ix];
        {
            v.pending = 0;
            v.live = 0;
            if v.paused != 0 {
                return;
            }
            let base = binding::sample(env, v.owner, &v.socket, &v.skin);
            v.previous = v.current;
            match base {
                Ok((mut a, stamp)) if finite(a.position) && a.axes.iter().all(|b| finite(*b)) => {
                    v.attachment_tick = stamp.unwrap_or(self.tick);
                    v.attachment_status = 0;
                    a.position = a.point(v.offset);
                    v.current = a;
                }
                err => {
                    v.attachment_status = err
                        .err()
                        .filter(|&code| code != 0)
                        .unwrap_or(binding::UNAVAILABLE);
                    v.reset = 1;
                    for i in 0..p.emitter_count as usize {
                        if p.members[i] == v.effect {inc(&mut self.emitters[i].missing_attachments, 1)}
                    }
                }
            }
            if v.reset == RESUMING && v.previous.position == v.current.position
                && v.previous.axes == v.current.axes {
                v.reset = 0;
            }
            if v.reset != 0 {
                v.previous = v.current;
                for s in &mut v.schedule {
                    s.trail_break = 1;
                    s.distance = 0.
                }
                if v.attachment_status == 0 {
                    v.reset = 0
                }
            }
            let travelled = length(v.movement());
            v.speed = travelled * 60.;
            v.distance += travelled;
            for (i, d) in p.params[..p.param_count as usize].iter().enumerate() {
                if p.param_members[i] != v.effect {continue}
                if matches!(d.binding,4|5) {
                    if let Some(wind) = env.wind(v.current.position).filter(|w| finite(*w)){
                        let speed = length(wind);
                        let input = if d.binding==4 {[wind[0],wind[1],wind[2],speed]}else{[speed,0.,0.,0.]};
                        for j in 0..validate::arity(d.kind){
                            v.targets[i][j]=input[j].clamp(d.min[j],d.max[j])
                        }
                    } else {
                        v.targets[i]=d.default;
                        for (ei,_) in emitters(p).iter().enumerate(){
                            if p.members[ei]==v.effect {inc(&mut self.emitters[ei].field_misses,1)}
                        }
                    }
                } else if d.binding != 0 {
                    let n = match d.binding {
                        1 => v.ticks as f32 * DT,
                        2 => v.speed,
                        _ => v.distance,
                    };
                    v.targets[i][0] = n.clamp(d.min[0], d.max[0]);
                }
                if d.smooth > 0. && !matches!(d.kind, 1..=3) {
                    let k = DT / (d.smooth + DT);
                    for j in 0..validate::arity(d.kind) {
                        v.params[i][j] += (v.targets[i][j] - v.params[i][j]) * k;
                    }
                } else if d.binding != 0 {
                    v.params[i] = v.targets[i]
                }
            }
        }
    }
}

impl State {
    /// Creation-time overrides are all checked before reserving a receipt,
    /// allocating a handle, or touching the pool. Smoothing only applies to
    /// subsequent changes from the seeded initial value.
    pub fn play_set(
        &mut self,
        p: &Plan,
        request: u32,
        seed: u32,
        position: Vec3,
        owner: u32,
        count: u32,
        keys: [u32; 4],
        values: [Vec4; 4],
    ) -> Reply {
        self.start_set(p,0,request,seed,position,owner,count,keys,values)
    }
    pub fn start_priority(&mut self,p:&Plan,effect:u32,request:u32,seed:u32,position:Vec3,owner:u32,
        priority:u32,count:u32,keys:[u32;4],values:[Vec4;4])->Reply{
        if priority > 255 || count > 4 {
            return reply(0, REJECTED);
        }
        let mut overrides = [(0u32, [0.0f32; 4]); 4];
        for j in 0..count as usize {
            overrides[j] = (keys[j], values[j]);
        }
        self.start_priority_slice(
            p,
            effect,
            request,
            seed,
            position,
            owner,
            priority,
            &overrides[..count as usize],
        )
    }
    pub fn start_set(&mut self, p:&Plan, effect:u32, request:u32, seed:u32, position:Vec3, owner:u32,
        count:u32, keys:[u32;4], values:[Vec4;4]) -> Reply {
        if count > 4 {
            return reply(0, REJECTED);
        }
        let mut overrides = [(0u32, [0.0f32; 4]); 4];
        for j in 0..count as usize {
            overrides[j] = (keys[j], values[j]);
        }
        self.start_set_slice(
            p,
            effect,
            request,
            seed,
            position,
            owner,
            &overrides[..count as usize],
        )
    }
    /// Atomic creation supporting all up to 16 plan parameters without truncating at 4.
    pub fn start_set_slice(
        &mut self,
        p: &Plan,
        effect: u32,
        request: u32,
        seed: u32,
        position: Vec3,
        owner: u32,
        overrides: &[(u32, Vec4)],
    ) -> Reply {
        self.start_priority_slice(p, effect, request, seed, position, owner, 0, overrides)
    }
    /// Atomic prioritized creation supporting all up to 16 plan parameters without truncating at 4.
    pub fn start_priority_slice(
        &mut self,
        p: &Plan,
        effect: u32,
        request: u32,
        seed: u32,
        position: Vec3,
        owner: u32,
        priority: u32,
        overrides: &[(u32, Vec4)],
    ) -> Reply {
        if priority > 255 || overrides.len() > 16 || p.param_count > 16 {
            return reply(0, REJECTED);
        }
        let mut slots = [0usize; 16];
        for (j, &(key, value)) in overrides.iter().enumerate() {
            let Some(k) = param(p, key) else {
                return reply(0, REJECTED);
            };
            let d = &p.params[k];
            if p.param_members[k] != effect
                || overrides[..j].iter().any(|&(prev, _)| prev == key)
                || d.binding != 0
                || !validate::acceptable(d, value)
            {
                return reply(0, REJECTED);
            }
            slots[j] = k;
        }
        let answer = self.start_inner(p, effect, request, seed, position, owner, priority);
        if answer.status == ACCEPTED {
            let instance = &mut self.instances[index(answer.handle)];
            for (j, &(_, value)) in overrides.iter().enumerate() {
                instance.params[slots[j]] = value;
                instance.targets[slots[j]] = value;
            }
        }
        answer
    }
}
