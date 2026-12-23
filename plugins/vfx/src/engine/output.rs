use super::*;
use plan::{op,METER_EMITTER,METER_ROW};

/// Reuse the GPU display indices before camera clipping. The hardware and
/// original fragment shader still decide which of these rows contribute.
pub fn sight(p: &Plan, rows: &[[u32;16]], indices: &mut [u32;SLOTS]) -> usize {
    let emitter = (p.flags >> METER_EMITTER) & 31;
    if emitter == 0 { return 0; }
    let row = (p.flags >> METER_ROW) & 4095;
    let mut n = 0;
    let mut local = 0;
    for (i,record) in rows.iter().enumerate() {
        if 1 + ((record[14] >> 16) & 255) != emitter { continue; }
        local += 1;
        if row == 0 || local == row {
            // Zero denotes an unbound or cleared channel to a camera probe.
            indices[n] = i as u32 + 1;
            n += 1;
        }
    }
    // An enabled but empty measurement needs a clipped instance for the
    // host to distinguish a measured zero from an unsubmitted draw.
    if n == 0 { indices[0] = u32::MAX; return 1; }
    n
}

/// Curves multiply the authored or custom-written baseline once. They never
/// multiply the previous frame's displayed alpha or size.
#[inline(never)]
pub(super) fn appearance(
    plan: &Plan,
    e: &Emitter,
    v: &Instance,
    p: &mut Particle,
    stages: update::Stages,
) -> bool {
    let b = &p.body;
    let mut tint = b.tint;
    let mut width = b.size * v.factor(e.width_param);
    let mut stretch = e.stretch;
    let mut rotation = b.rotation;
    if e.tint_param != 0 {
        tint = product(tint, v.params[e.tint_param as usize - 1])
    }
    let t = (b.age / b.life).clamp(0., 1.);
    for m in stages.appearance(e) {
        let x = if m.curve > 0 {
            curve(&plan.curves[v.curve_index(plan,m.curve)], t)
        } else {
            m.a
        };
        let factor = v.factor(m.param);
        match m.op {
            op::OPACITY => tint[3] *= x[0] * factor,
            op::SIZE => width *= x[0] * factor,
            op::COLOR => tint = product(tint, x.map(|k| k * factor)),
            op::ROTATION => rotation = x[0]*factor,
            op::TEMPERATURE => {
                let white = temperature_rgb(x[0]*factor);
                for i in 0..3 {tint[i]*=white[i]}
            }
            _ => stretch *= x[0] * factor,
        }
    }
    if !finite(tint)
        || !width.is_finite()
        || !rotation.is_finite()
        || !stretch.is_finite()
        || !finite(b.position)
        || !finite(b.velocity)
        || b.life <= 0.
        || !b.life.is_finite()
    {
        return false;
    }
    tint[3] = (tint[3] * v.fade()).clamp(0., 1.);
    p.tint = tint;
    p.width = width.max(0.);
    p.stretch = stretch.max(0.);
    p.body.rotation = rotation;
    true
}
#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(super) fn projected(instance: &Instance, a: &Particle, tick: u32, factor: f32) -> (Vec3, Vec3) {
    let b = &a.body;
    let mut position = b.position;
    let mut previous = b.previous;
    {
        // A presentation transform only. Never feed the expanded
        // radius back into next tick's integration or contacts.

        if factor != 1. {
            let relative = |point: Vec3, origin: Vec3| {
                let scaled = add(origin, scale(sub(point, origin), factor));
                if finite(scaled) { scaled } else { point }
            };
            position = relative(position, instance.current.position);
            previous = if a.born == tick {
                position
            } else {
                relative(previous, instance.previous.position)
            };
        }
    }

    (position, previous)
}
impl State {
    /// One quality record and sixteen parameter vectors per instance.
    /// Skip unused tails. No additional state enters the checkpoint.
    pub fn display(&self, plan:&Plan, out: &mut [[Vec4; 17]; INSTANCES]) -> usize {
        let mut count=0;
        for (i,v) in self.instances.iter().enumerate(){
            if v.active(){
                out[i][0]=[v.quality.reduced() as u32 as f32,1.,0.,0.];
                if plan.flags & plan::VISUAL_GRID != 0 {
                    out[i][0][2]=v.ticks as f32 * DT;
                    out[i][0][3]=plan.visual_owner(v.effect) as f32;
                }
                out[i][1..].copy_from_slice(&v.params);
                count=i+1;
            }
        }
        count
    }
    pub(super) fn finish(&mut self, p: &Plan) {
        for j in 0..INSTANCES {
            let v = &mut self.instances[j];
            if !v.active() || v.paused != 0 {
                continue;
            }
            if v.attachment_status == 0 {
                v.ticks = v.ticks.saturating_add(1)
            }
            if v.phase == FADING {
                v.fade_left = v.fade_left.saturating_sub(1);
                if v.fade_left == 0 {
                    let handle = v.handle;
                    self.clear(p, handle)
                }
            }
        }
        for (ei, e) in emitters(p).iter().enumerate() {
            let s = &mut self.emitters[ei];
            s.peak = s.peak.max(s.live);
            s.opacity = 0.;
            let mut spread2 = s.spread * s.spread;
            let mut first = s.max_life == 0.;
            for j in 0..s.live {
                let a = &self.particles[slot(e, self.heads[ei], j)];
                let pos = a.body.position;
                self.instances[index(a.handle)].live += 1;
                if first {
                    s.bounds_min = pos;
                    s.bounds_max = pos;
                    s.min_width = a.width;
                    s.min_life = a.body.life;
                    first = false;
                }
                for k in 0..3 {
                    s.bounds_min[k] = s.bounds_min[k].min(pos[k]);
                    s.bounds_max[k] = s.bounds_max[k].max(pos[k]);
                }
                s.min_life = s.min_life.min(a.body.life);
                s.max_life = s.max_life.max(a.body.life);
                s.min_width = s.min_width.min(a.width);
                s.max_width = s.max_width.max(a.width);
                s.opacity += a.tint[3];
                if a.tint[3] <= 0. {
                    inc(&mut s.zero_opacity, 1)
                }
                let [x, y, z] = sub(pos, a.origin);
                s.rise = s.rise.max(y);
                spread2 = spread2.max(x * x + z * z);
            }
            if s.live > 0 {
                s.opacity /= s.live as f32;
                s.spread = root(spread2)
            }
        }
        for v in &mut self.instances {
            if v.active() && v.paused == 0 && v.live == 0 && v.pending == 0 {
                let finished = emitters(p).iter().enumerate().all(|(ei, e)| {
                    if p.members[ei] != v.effect {return true}
                    let emits = e.rate != 0. || e.per_metre != 0. || e.burst_count != 0;
                    if !emits {
                        return true;
                    }
                    if e.period != 0 {
                        return false;
                    }
                    if e.duration != 0 {
                        return v.ticks >= e.start.saturating_add(e.duration);
                    }
                    e.rate == 0.
                        && e.per_metre == 0.
                        && e.bursts[..e.burst_count as usize]
                            .iter()
                            .all(|b| v.ticks > e.start.saturating_add(b[0]))
                });
                let scheduled = emitters(p)
                    .iter()
                    .enumerate().any(|(i, e)| p.members[i] == v.effect && (e.rate != 0. || e.per_metre != 0. || e.burst_count != 0));
                if v.phase != PLAYING || (finished && scheduled) {
                    v.phase = 0
                }
            }
        }
    }
    pub fn rows(&self, p: &Plan, out: &mut [[u32; 16]]) -> usize {
        self.pack(p, out, &mut [])
    }
    pub fn pack(&self, p: &Plan, out: &mut [[u32; 16]], extra: &mut [[u32; 4]]) -> usize {
        let mut n = 0;
        for (ei, e) in emitters(p).iter().enumerate() {
            let scale_slot = (e.flags >> 8) & 255;
            for j in 0..self.emitters[ei].live {
                if n == out.len() {
                    return n;
                }
                let a = &self.particles[slot(e, self.heads[ei], j)];
                let b = &a.body;
                let instance = &self.instances[index(a.handle)];
                let paused = (instance.paused & 1) << 28;
                let flags = paused
                    | instance.quality.render(e)
                    | (a.flags & BREAK)
                    | ((ei as u32) << 16)
                    | ((index(a.handle) as u32) << 24);
                let (position, previous) = if scale_slot != 0 {
                    projected(instance, a, self.tick, instance.factor(scale_slot))
                } else {
                    (b.position, b.previous)
                };
                let [x, y, z] = position;
                let [u, v, w] = b.velocity;
                let [r, g, blue, alpha] = instance.quality.tint(e,a);
                let mut row = [
                    x, y, z, b.age, u, v, w, b.life, r, g, blue, alpha, a.width, a.stretch, 0., 0.,
                ]
                .map(f32::to_bits);
                row[14] = flags;
                row[15] = a.id;
                out[n] = row;
                if let Some(prev) = extra.get_mut(n) {
                    let [x, y, z] = if paused == 0 { previous } else { position };
                    *prev = [x, y, z, b.rotation].map(f32::to_bits);
                }
                n += 1;
            }
        }
        n
    }
}

/// Optional analytic surface pass for velocity-aligned water line sprites.
/// Every row is derived from an actual live emitter/instance pair. No extra
/// simulation is performed for this channel or for additional views.
impl State {
    pub fn veils(&self, p: &Plan, out: &mut [[f32; 24]]) -> usize {
        out.fill([0.; 24]);
        let mut used = 0;
        for (ei, e) in emitters(p).iter().enumerate() {
            if e.shape != 1 || (e.render & 0xf101 != 0x1101 && (e.render>>16) & 0xf101 != 0x1101) || self.emitters[ei].live == 0 {
                continue;
            }
            used = used.max(self.veil_rows(ei, e, out));
        }
        used
    }
    #[inline(never)]
    fn veil_rows(&self, ei: usize, e: &Emitter, out: &mut [[f32; 24]]) -> usize {
        let mut count = [0u32; INSTANCES];
        let mut ages = [[f32::MAX, 0.]; INSTANCES];
        let mut sample = [0; INSTANCES];
        for j in 0..self.emitters[ei].live {
            let slot = slot(e, self.heads[ei], j);
            let a = &self.particles[slot];
            let i = index(a.handle);
            count[i] += 1;
            ages[i][1] = ages[i][1].max(a.body.age);
            if a.body.age < ages[i][0] {
                ages[i][0] = a.body.age;
                sample[i] = slot;
            }
        }
        let mut used = 0;
        for i in 0..INSTANCES {
            let dst = ei + EMITTERS * i;
            if count[i] == 0 || dst >= out.len() {
                continue;
            }
            let a = &self.particles[sample[i]];
            let v = &self.instances[i];
            if v.quality.render(e)&0xf101!=0x1101{continue}
            let rate = e.rate * v.factor(e.rate_param) * v.quality.rate(e);
            if a.width <= 0. || rate <= 0. || a.tint[3] <= 0. || v.attachment_status != 0 {
                continue;
            }
            let mut acceleration = [0.; 3];
            let mut ground = -1_000_000.0f32;
            for m in &e.modules[..e.module_count as usize] {
                if m.op == op::GRAVITY {
                    acceleration = add(acceleration, scale(xyz(m.a), v.factor(m.param)));
                } else if m.op == op::INSTANCE_GRAVITY {
                    acceleration = add(acceleration, scale(v.current.acceleration(xyz(m.a)), v.factor(m.param)));
                } else if m.op == op::COLLIDE {
                    if m.mode & WATER != 0 {
                        let s = v.surface;
                        if v.has_surface != 0
                            && s.wet != 0
                            && s.tick <= self.tick
                            && self.tick - s.tick <= 1
                        {
                            ground = ground
                                .max(s.point[1] + s.velocity[1] * (self.tick - s.tick) as f32 * DT)
                        }
                    } else if m.mode & (TERRAIN | plan::SCENE | plan::SDF) == 0 {
                        ground = ground.max(m.a[0] + self.frame[1])
                    }
                }
            }
            let start = v.current.point(e.a);
            let end = v.current.point(e.b);
            let mut initial = v.current.vector(e.velocity);
            if e.inherit != 0.
                && (e.teleport == 0. || v.speed * DT <= e.teleport || e.flags & BRIDGE != 0)
            {
                initial = add(initial, scale(v.movement(), 60. * e.inherit))
            }
            let mut row = [0.; 24];
            row[..3].copy_from_slice(&start);
            row[3] = rate;
            row[4..7].copy_from_slice(&end);
            row[7] = v.ticks as f32 * DT;
            row[8..11].copy_from_slice(&initial);
            row[11] = e.life;
            row[12..15].copy_from_slice(&acceleration);
            row[15] = ground;
            row[16..20].copy_from_slice(&a.tint);
            row[20] = count[i] as f32;
            row[21] = ages[i][0];
            row[22] = ages[i][1];
            row[23] = if v.paused == 0 { a.width } else { -a.width };
            out[dst] = row;
            used = dst + 1
        }
        used
    }
}
/// An artistic, linear-RGB white balance ramp. Knots are in Kelvin.
/// Used as a multiplier only. It leaves emissive intensity and alpha alone.
fn temperature_rgb(k:f32)->Vec3{
    const RAMP:[(f32,Vec3);6]=[
        (1000.,[1.,0.035,0.]), (1800.,[1.,0.17,0.01]), (2700.,[1.,0.42,0.13]),
        (4200.,[1.,0.70,0.46]), (6500.,[1.,1.,1.]), (12000.,[0.52,0.68,1.]),
    ];
    for w in RAMP.windows(2) {
        if k<=w[1].0 {
            let t=((k-w[0].0)/(w[1].0-w[0].0)).clamp(0.,1.);
            return mix(w[0].1,w[1].1,t)
        }
    }
    RAMP[5].1
}
