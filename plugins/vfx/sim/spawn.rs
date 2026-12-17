use super::*;

#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(super) fn path(points: &[Vec4], distance: f32) -> Vec3 {
    for segment in points.windows(2) {
        let a = segment[0];
        let b = segment[1];
        if distance <= b[3] {
            let length = b[3] - a[3];
            let t = if length <= 0. {
                0.
            } else {
                ((distance - a[3]) / length).clamp(0., 1.)
            };
            return mix(xyz(a), xyz(b), t);
        }
    }
    xyz(points[points.len() - 1])
}

#[inline(always)]
pub(super) fn velocity(e: &Emitter, seed: u32) -> Vec3 {
    core::array::from_fn(|d| {
        e.velocity[d] + (2. * random(seed, 8 + d as u32) - 1.) * e.spread[d]
    })
}
#[inline(always)]
pub(super) fn salt(plan: &Plan, ei: usize, seed: u32) -> u32 {
    hash(seed ^ if plan.members[ei] == 0 {plan.emitters[ei].key} else {plan.emitter_salts[ei]})
}
#[inline(always)]
pub(super) fn shape(plan: &Plan, ei: usize, e: &Emitter, seed: u32) -> Vec3 {
    match e.shape {
        0 => e.a,
        1 => mix(e.a, e.b, random(seed, 0)),
        2 => core::array::from_fn(|j| e.a[j] + (e.b[j] - e.a[j]) * random(seed, j as u32)),
        _ => complex(plan, ei, e, seed),
    }
}
#[inline(never)]
fn complex(plan: &Plan, ei: usize, e: &Emitter, seed: u32) -> Vec3 {
    let u = random(seed, 0);
    let v = random(seed, 1);
    let w = random(seed, 2);
    match e.shape {
        3 => {
            let y = u * 2. - 1.;
            let r = root(1. - y * y);
            let (s, c) = sincos(TAU * v);
            add(e.a, scale([c * r, y, s * r], cube_root(w) * e.radius))
        }
        4 => {
            let (s, c) = sincos(TAU * v);
            add(e.a, scale([c, 0., s], e.radius * root(u)))
        }
        5 => {
            let (s, c) = sincos(TAU * v);
            let axis = unit(sub(e.b, e.a));
            let basis = if axis[1].abs() < 0.9 {
                [0., 1., 0.]
            } else {
                [1., 0., 0.]
            };
            let x = unit(cross(axis, basis));
            let y = cross(axis, x);
            let t = cube_root(w);
            add(
                mix(e.a, e.b, t),
                scale(add(scale(x, c), scale(y, s)), e.radius * t * root(u)),
            )
        }
        _ => {
            let pts = &plan.points[ei][..e.point_count as usize];
            let last = pts.len() - 1;
            if e.shape == 6 {
                return path(pts, u * pts[last][3]);
            }
            if e.shape == 7 {
                return xyz(*pts.iter().find(|p| u < p[3]).unwrap_or(&pts[last]));
            }
            let tri = pts
                .chunks_exact(3)
                .find(|a| u < a[0][3])
                .unwrap_or(&pts[last - 2..]);
            mix(xyz(tri[0]), mix(xyz(tri[1]), xyz(tri[2]), w), root(v))
        }
    }
}

impl State {
    pub(super) fn enqueue(&mut self, event: Pending) {
        let stat = &mut self.emitters[event.target as usize];
        if self.count >= EVENT_GROUPS as u32 {
            inc(&mut stat.queue_dropped, event.count);
            return;
        }
        self.pending[self.side as usize][self.count as usize] = event;
        self.count += 1;
        inc(&mut stat.queued, event.count);
        inc(
            &mut self.instances[index(event.handle)].pending,
            event.count,
        );
    }
    pub(super) fn signal(&mut self, e: &Emitter, ei: usize, p: &Particle, on: u32, normal: Vec3) {
        for r in &e.events[..e.event_count as usize] {
            if r.on != on {
                continue;
            }
            self.serial = self.serial.wrapping_add(1);
            self.emitters[ei].last_event_tick = self.tick;
            self.enqueue(Pending {
                handle: p.handle,
                target: r.target,
                count: r.count,
                tick: self.tick,
                parent: p.id,
                parent_emitter: ei as u32,
                event: on,
                ordinal: self.serial,
                point: p.body.position,
                normal,
                velocity: p.body.velocity,
                tint: p.tint,
                attrs: p.body.attrs,
                inherit: r.inherit,
                flags: r.flags,
            })
        }
    }
    pub(super) fn deliver(&mut self, p: &Plan, event: Pending) {
        let ei = event.target as usize;
        let stat = &mut self.emitters[ei];
        inc(&mut stat.delivered, event.count);
        stat.last_delivery_tick = self.tick;
        self.births(
            p,
            ei,
            index(event.handle),
            event.count,
            1.,
            0.,
            Some(&event),
        );
    }
    // An explicit priority affects birth admission only. Within each tier retain
    // prior event order, then authored emitter order and ascending instance slot.
    // Partition the bounded queue once. Do not rescan every event for every tier.
    pub(super) fn admit_by_priority(&mut self, p: &Plan, old:usize, prior:usize){
        let mut order=[0usize;INSTANCES];
        let mut len=0usize;
        for (ix,v) in self.instances.iter().enumerate(){
            if !v.active()||v.paused!=0{continue}
            let mut pos=len;
            while pos>0 && self.instances[order[pos-1]].quality.priority()<v.quality.priority(){
                order[pos]=order[pos-1];
                pos-=1;
            }
            order[pos]=ix;
            len+=1;
        }
        let mut first=[EVENT_GROUPS;256];
        let mut next=[EVENT_GROUPS;EVENT_GROUPS];
        for j in (0..prior).rev(){
            let event=&self.pending[old][j];
            if let Some(v)=self.inspect(event.handle).filter(|v|v.paused==0){
                let rank=v.quality.priority() as usize;
                next[j]=first[rank];
                first[rank]=j;
            }
        }
        let mut start=0;
        while start<len{
            let rank=self.instances[order[start]].quality.priority();
            let mut end=start+1;
            while end<len&&self.instances[order[end]].quality.priority()==rank{end+=1}
            let mut j=first[rank as usize];
            while j<prior{
                self.deliver(p,self.pending[old][j]);
                j=next[j];
            }
            for (ei,e) in emitters(p).iter().enumerate(){
                for &ix in &order[start..end]{
                    let v=&self.instances[ix];
                    if v.phase==PLAYING && v.attachment_status==0 && p.members[ei]==v.effect{
                        self.schedule(p,ei,e,ix)
                    }
                }
            }
            start=end;
        }
    }
    pub(super) fn emit(&mut self, p: &Plan, ei: usize, e: &Emitter) {
        for ix in 0..INSTANCES {
            let v = &self.instances[ix];
            if v.phase == PLAYING && v.paused == 0 && v.attachment_status == 0 && p.members[ei] == v.effect {
                self.schedule(p, ei, e, ix)
            }
        }
    }
    #[inline(never)]
    fn schedule(&mut self, p: &Plan, ei: usize, e: &Emitter, ix: usize) {
        let v = &mut self.instances[ix];
        {
            let distance = length(v.movement());
            let scale = v.factor(e.rate_param);
            let schedule = &mut v.schedule[ei];
            let teleport = e.teleport > 0. && distance > e.teleport && e.flags & BRIDGE == 0;
            if teleport {
                schedule.trail_break = 1;
                schedule.distance = 0.
            }
            let manual = core::mem::take(&mut schedule.burst);
            let mut burst = 0;
            let mut time_births = 0;
            let mut distance_births = 0;
            let mut span = (1., 0.);
            let mut along = (1., 0.);
            if v.ticks >= e.start {
                let mut j = v.ticks - e.start;
                if e.period != 0 {
                    j %= e.period
                }
                if e.duration == 0 || j < e.duration {
                    for b in &e.bursts[..e.burst_count as usize] {
                        if b[0] == j {
                            inc(&mut burst, b[1])
                        }
                    }
                    // Accumulate in particles/second, retaining the exact
                    // remainder after each integral multiple of 60.
                    let rate = (e.rate * scale).clamp(0., 60_000_000.);
                    let old = schedule.rate;
                    let total = old + rate;
                    time_births = (total / 60.) as u32;
                    schedule.rate = total - time_births as f32 * 60.;
                    if time_births > 0 && !teleport {
                        span = ((60. - old) / rate, 60. / rate)
                    }
                    if e.per_metre > 0. && !teleport {
                        let d = (e.per_metre * distance).clamp(0., 1_000_000.);
                        let old = schedule.distance;
                        let total = old + d;
                        distance_births = total as u32;
                        schedule.distance = total - distance_births as f32;
                        if distance_births > 0 {
                            along = ((1. - old) / d, 1. / d)
                        }
                    }
                }
            }
            if manual > 0 {
                let handle = v.handle;
                let before = self.emitters[ei].admitted;
                self.births(p, ei, ix, manual, 1., 0., None);
                self.resolve_bursts(handle, e, manual, self.emitters[ei].admitted - before);
            }
            if burst > 0 {
                self.births(p, ei, ix, burst, 1., 0., None)
            }
            let time_births = self.thin(e, ei, ix, time_births, &mut span);
            if time_births > 0 {
                self.births(p, ei, ix, time_births, span.0, span.1, None)
            }
            let distance_births = self.thin(e, ei, ix, distance_births, &mut along);
            if distance_births > 0 {
                self.births(p, ei, ix, distance_births, along.0, along.1, None)
            }
        }
    }

    fn births(
        &mut self,
        plan: &Plan,
        ei: usize,
        ix: usize,
        n: u32,
        start: f32,
        step: f32,
        event: Option<&Pending>,
    ) {
        let e = &plan.emitters[ei];
        let s = &mut self.emitters[ei];
        // A FIFO replacement may retire the contiguous oldest prefix only.
        // Stop at a higher-priority owner. Never skip over protected rows or
        // reorder surviving ribbon knots. Inspect no more than the remaining
        // birth budget, even for a very large scheduled burst.
        let replace = e.flags & REPLACE != 0;
        let free=e.capacity-s.live;
        let mut room=if replace{e.capacity}else{free};
        if replace && n.min(self.budget)>free{
            let priority=self.instances[ix].quality.priority();
            if self.instances.iter().any(|v|v.active()&&v.quality.priority()>priority){
                for offset in free..n.min(self.budget).min(e.capacity){
                    let particle=&self.particles[slot(e,self.heads[ei],offset-free)];
                    if self.instances[index(particle.handle)].quality.priority()>priority{
                        room=offset;
                        break;
                    }
                }
            }
        }
        let schedule = &mut self.instances[ix].schedule[ei];
        let first = schedule.ordinal;
        // A rejected birth still owns its ordinal. No failure can shift a
        // different emitter, any later module stream or an unrelated instance.
        schedule.ordinal = first.wrapping_add(n);
        inc(&mut s.requested, n);
        let eligible = n.min(room);
        let accepted = eligible.min(self.budget);
        inc(&mut s.dropped, n - eligible);
        inc(&mut s.birth_limited, eligible - accepted);
        self.budget -= accepted;
        // Missing knots must not turn into a long visible chord on
        // recovery. Replacement keeps the newest suffix, so its gap
        // precedes the batch. Drop keeps a prefix, the gap follows it.
        let lost = n > accepted && e.flags & BRIDGE == 0;
        if lost && (accepted == 0 || replace) {
            schedule.trail_break = 1;
        }
        if accepted == 0 {
            return;
        }
        // All newborns in this batch start at the same normalized age.
        // Resolve tint, width and lifetime curves once before shape sampling.
        let v = &self.instances[ix];
        let salt = salt(plan, ei, v.seed);
        let tint = match event {
            Some(parent) if parent.flags & 1 != 0 => product(e.tint, parent.tint),
            _ => e.tint,
        };
        let teleport =
            e.teleport > 0. && length(v.movement()) > e.teleport && e.flags & BRIDGE == 0;
        let mut template = Particle {
            body: ir::Particle {
                life: e.life,
                size: e.width,
                tint,
                attrs: signals::inherited(plan, e.attributes, event),
                ..ir::Particle::default()
            },
            handle: v.handle,
            born: self.tick,
            parent: event.map_or(0, |a| a.parent),
            parent_emitter: event.map_or(0, |a| a.parent_emitter),
            ..Particle::default()
        };
        if !output::appearance(plan, e, v, &mut template, update::Stages::new(e)) {
            inc(&mut self.emitters[ei].invalid_particles, accepted);
            self.instances[ix].schedule[ei].trail_break = 1;
            return;
        }
        // Every non-random point in an instantaneous burst uses
        // the same transformed sample. Preserve per-ordinal IDs and breaks.
        // A negative zero velocity can change sign under signed-zero noise.
        let shared_point = e.shape == 0 && start == 1. && step == 0. && e.spread == [0.; 3]
            && e.velocity.iter().all(|x| x.to_bits() != (-0.0f32).to_bits());
        let sample = shared_point.then(|| {
            birth_sample(plan, ei, v, hash(salt ^ first), event, 1., teleport)
        });
        for j in 0..accepted {
            let k = if replace { n - accepted + j } else { j };
            let ordinal = first.wrapping_add(k);
            let v = &self.instances[ix];
            let seed = hash(salt ^ ordinal);
            let mut flags = if v.schedule[ei].trail_break != 0 {
                BREAK
            } else {
                0
            };
            if event.is_some_and(|parent| parent.flags & 2 != 0) {
                flags |= FOLLOWING
            }
            let (position, velocity) = sample.unwrap_or_else(|| {
                let t = (start + k as f32 * step).clamp(0., 1.);
                birth_sample(plan, ei, v, seed, event, t, teleport)
            });
            let mut particle = Particle {
                body: ir::Particle {
                    position,
                    previous: position,
                    velocity,
                    ..template.body
                },
                origin: position,
                flags,
                ordinal,
                ..template
            };
            if !finite(position) || !finite(velocity) {
                inc(&mut self.emitters[ei].invalid_particles, 1);
                self.instances[ix].schedule[ei].trail_break = 1;
                continue;
            }
            self.instances[ix].schedule[ei].trail_break = 0;
            let stats = &mut self.emitters[ei];
            let head = &mut self.heads[ei];
            if stats.live == e.capacity {
                inc(&mut stats.recycled, 1);
                inc(&mut stats.deaths, 1);
                *head = (*head + 1) % e.capacity;
                stats.live -= 1;
            }
            let dst = slot(e, *head, stats.live);
            // One distinct ID per live particle, even after 32K rejected
            // births. The exponent bit keeps f32 transport normal. Generation
            // increments on reuse. Trail order comes from the packed rows.
            let old = self.particles[dst].id;
            particle.id = if old == 0 {
                0x0080_0000 | ((seed & 4095) << 11) | dst as u32
            } else {
                0x0080_0000 | ((old + 2048) & 0x007f_ffff)
            };
            self.particles[dst] = particle;
            stats.live += 1;
            inc(&mut stats.admitted, 1);
            if let Some(parent) = event {
                inc(&mut stats.child_births, 1);
                stats.last_child_tick = self.tick;
                stats.last_child = position;
                stats.last_parent = parent.parent;
            }
            if e.event_count > 0 {
                self.signal(e, ei, &particle, 3, [0.; 3])
            }
        }
        if lost && !replace {
            self.instances[ix].schedule[ei].trail_break = 1;
        }
    }
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
fn birth_sample(
    plan: &Plan,
    ei: usize,
    v: &Instance,
    seed: u32,
    event: Option<&Pending>,
    t: f32,
    teleport: bool,
) -> (Vec3, Vec3) {
    let e = &plan.emitters[ei];
    let local = shape(plan, ei, e, seed);
    let mut velocity = velocity(e, seed);
    let position = if let Some(parent) = event {
        velocity = add(velocity, scale(parent.velocity, parent.inherit));
        add(parent.point, local)
    } else {
        let old = v.previous.point(local);
        let now = v.current.point(local);
        let delta = sub(now, old);
        velocity = v.current.vector(velocity);
        if !teleport && e.inherit != 0. {
            velocity = add(velocity, scale(delta, 60. * e.inherit))
        }
        if teleport { now } else { mix(old, now, t) }
    };
    (position, velocity)
}
