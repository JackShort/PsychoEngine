use super::*;
use plan::op;

#[cfg_attr(target_arch = "wasm32", inline(never))]
fn field(v: Vec3, points: &[Vec4], m: &plan::Module) -> Vec3 {
    let mut a = [0; 3];
    let mut b = [0; 3];
    let mut f = [0.; 3];
    let dim = [m.b[0] as usize, m.b[1] as usize, m.b[2] as usize];
    for i in 0..3 {
        let q = ((v[i] - m.a[i]) / m.a[3]).clamp(0., (dim[i] - 1) as f32);
        a[i] = q as usize;
        b[i] = (a[i] + 1).min(dim[i] - 1);
        f[i] = q - a[i] as f32
    }
    let at = |x: usize, y: usize, z: usize| xyz(points[(z * dim[1] + y) * dim[0] + x]);
    let row = |y, z| mix(at(a[0], y, z), at(b[0], y, z), f[0]);
    let layer = |z| mix(row(a[1], z), row(b[1], z), f[1]);
    mix(layer(a[2]), layer(b[2]), f[2])
}
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn curl(position: Vec3, t: f32, frequency: f32) -> Vec3 {
    // Each component is a difference of periodic derivatives on the two
    // other axes. This is divergence-free, even without a finite-difference
    // stencil, and needs no dynamic field allocation.
    let (xs, xc) = sincos(position[0] * frequency + t);
    let (ys, yc) = sincos(position[1] * frequency - t);
    let (zs, zc) = sincos(position[2] * frequency + t * 0.73);
    [ys - zc, zs - xc, xs - yc]
}

/// Partition the ordered instruction list once for this emitter. Empty
/// phases can be skipped even when a different phase contains custom code.
#[derive(Clone, Copy, Default)]
pub(super) struct Stages {
    pub(super) birth: u32,
    motion: u32,
    pub(super) contacts: u32,
    appearance: u32,
}
impl Stages {
    pub(super) fn new(e: &Emitter) -> Self {
        let mut result = Self::default();
        for (i, op) in e.modules[..e.module_count as usize].iter().enumerate() {
            let group = match op.op {
                op::BIRTH | op::RESPONSE => &mut result.birth,
                op::COLLIDE => &mut result.contacts,
                op::OPACITY | op::SIZE | op::COLOR | op::STRETCH | op::ROTATION | op::TEMPERATURE => &mut result.appearance,
                _ => &mut result.motion,
            };
            *group |= 1 << i;
        }
        result
    }
    pub(super) fn appearance(self, e: &Emitter) -> impl Iterator<Item = &plan::Module> {
        select(e, self.appearance)
    }
    pub(super) fn births(self, e: &Emitter) -> impl Iterator<Item = &plan::Module> {
        select(e, self.birth)
    }
}
/// Consume set bits in declaration order.
fn select(e: &Emitter, mut mask: u32) -> impl Iterator<Item = &plan::Module> {
    core::iter::from_fn(move || {
        if mask == 0 {
            return None;
        }
        let i = mask.trailing_zeros() as usize;
        mask &= mask - 1;
        Some(&e.modules[i])
    })
}

#[inline(always)]
fn rotate_particle(b: &mut ir::Particle, center: Vec3, axis: Vec3, angle: f32) {
    let phase = sincos(angle);
    b.position = add(center, rotate(sub(b.position, center), axis, phase));
    b.velocity = rotate(b.velocity, axis, phase);
}

// Keep the original world orbit boundary. Passing two temporary vectors
// across the Wasm call would also charge users of earlier unframed effects.
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn orbit(m: &plan::Module, b: &mut ir::Particle, dt: f32, frame: Vec3) {
    let axis = unit(xyz(m.b));
    let center = add(xyz(m.a), frame);
    rotate_particle(b, center, axis, dt * m.a[3]);
}

impl Anchor {
    /// The basis carries scale, including inverse binds on skinned sources.
    /// Transform the direction with the basis and retain the authored m/s².
    /// A collapsed direction contributes nothing for this step.
    pub(super) fn acceleration(&self, a: Vec3) -> Vec3 {
        if self.axes == Self::WORLD.axes { return a }
        scale(unit(self.vector(a)), length(a))
    }
}

/// Each row resolves its own owner's committed pose. The emitter can carry
/// previous motion separately, and a world-space particle can still be
/// pulled towards a moving source. A failed binding has no usable pose.
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn instance_force(v: &Instance, m: &plan::Module, b: &mut ir::Particle, dt: f32) {
    if v.attachment_status != 0 { return }
    let frame = &v.current;
    let vector = xyz(m.a);
    if m.op == op::INSTANCE_GRAVITY {
        b.velocity = add(b.velocity, scale(frame.acceleration(vector), dt));
        return;
    }
    let center = frame.point(vector);
    let amount = dt * m.a[3];
    if m.op == op::INSTANCE_ATTRACT {
        b.velocity = add(b.velocity, scale(unit(sub(center, b.position)), amount));
        return;
    }
    let axis = frame.vector(xyz(m.b));
    if dot(axis, axis) <= 1e-16 { return }
    if m.op == op::INSTANCE_ORBIT {
        rotate_particle(b, center, unit(axis), amount);
    } else {
        let direction = unit(cross(axis, sub(b.position, center)));
        b.velocity = add(b.velocity, scale(direction, amount));
    }
}

impl State {
    fn follow_parent(&mut self, plan: &Plan, a: &mut Particle) {
        let ei = a.parent_emitter as usize;
        let e = &plan.emitters[ei];
        for j in 0..self.emitters[ei].live {
            if self.lookup_budget == 0 {
                inc(&mut self.emitters[ei].field_misses, 1);
                return;
            }
            self.lookup_budget -= 1;
            let p = &self.particles[slot(e, self.heads[ei], j)];
            if p.handle == a.handle && p.id == a.parent {
                a.body.position = add(a.body.position, sub(p.body.position, p.body.previous));
                return;
            }
        }
        a.flags &= !FOLLOWING
    }
    #[inline(never)]
    fn motion(
        &mut self,
        plan: &Plan,
        ei: usize,
        e: &Emitter,
        a: &mut Particle,
        stages: Stages,
        env: &mut impl Environment,
        mut hits: Option<&mut signals::Hits>,
    ) -> bool {
        a.body.previous = a.body.position;
        if a.flags & FOLLOWING != 0 {
            self.follow_parent(plan, a)
        }
        let frame = self.frame;
        let v = &self.instances[index(a.handle)];
        let b = &mut a.body;
        if e.flags & LOCAL != 0 {
            b.position = local(&v.previous, &v.current, b.position, true);
            b.velocity = local(&v.previous, &v.current, b.velocity, false);
            if e.teleport > 0. && length(v.movement()) > e.teleport && e.flags & BRIDGE == 0 {
                b.previous = b.position
            }
        }
        a.ticks = a.ticks.saturating_add(1);
        b.age = a.ticks as f32 * DT;
        if a.flags & STUCK != 0 {
            return true;
        }
        let mut path_position = None;
        for m in select(e, stages.motion) {
            let factor = v.factor(m.param);
            let dt = DT * factor;
            match m.op {
                op::GRAVITY => b.velocity = add(b.velocity, scale(xyz(m.a), dt)),
                op::DRAG => b.velocity = scale(b.velocity, 1. / (1. + (dt * m.a[0]).max(0.))),
                op::DRAG_CURVE => {
                    let t = (b.age / b.life).clamp(0., 1.);
                    let drag = curve(&plan.curves[v.curve_index(plan,m.curve)], t)[0];
                    b.velocity = scale(b.velocity, 1. / (1. + (dt * drag).max(0.)))
                }
                op::LIMIT => {
                    let max = (factor * m.a[0]).max(0.);
                    let q = dot(b.velocity, b.velocity);
                    if q > max * max {
                        b.velocity = scale(b.velocity, max / root(q))
                    }
                }
                op::ATTRACT => {
                    let direction = unit(sub(xyz(m.a), sub(b.position, frame)));
                    b.velocity = add(b.velocity, scale(direction, dt * m.a[3]))
                }

                op::VORTEX => {
                    let direction = unit(cross(xyz(m.b), sub(sub(b.position, frame), xyz(m.a))));
                    b.velocity = add(b.velocity, scale(direction, dt * m.a[3]))
                }
                op::NOISE => {
                    let f = curl(sub(b.position, frame), b.age * m.a[2], m.a[1]);
                    b.velocity = add(b.velocity, scale(f, dt * m.a[0]))
                }
                op::WIND => {
                    let wind = env.wind(b.position).unwrap_or_else(|| {
                        inc(&mut self.emitters[ei].field_misses, 1);
                        xyz(m.a)
                    });
                    b.velocity = mix(b.velocity, wind, (dt * m.a[3]).clamp(0., 1.))
                }
                op::ORBIT => orbit(m, b, dt, frame),
                op::INSTANCE_GRAVITY..=op::INSTANCE_ORBIT => instance_force(v, m, b, dt),
                op::FOLLOW => {
                    let pts = v.shape_points(plan,ei,e);
                    let len = pts[pts.len() - 1][3];
                    let mut d = m.a[1] * len + b.age * m.a[0] * factor;
                    if m.mode == 1 && len > 0. {
                        d = wrap(d / len) * len
                    }
                    path_position = Some(v.current.point(spawn::path(pts, d)))
                }
                op::FIELD => {
                    let mut start = m.mode.saturating_sub(1) as usize;
                    if plan.magic==plan::CHOICE_MAGIC{
                        start+=v.selected(plan,plan.choices.fields[ei][start])*(m.b[0]*m.b[1]*m.b[2]) as usize;
                    }
                    let f = field(sub(b.position, frame), &plan.points[ei][start..], m);
                    b.velocity = add(b.velocity, scale(f, dt))
                }
                op::CUSTOM => {
                    let before = b.attrs;
                    let program = &plan.programs[m.mode as usize];
                    let params = &v.params[..plan.param_count as usize];
                    if !Self::at_opening(frame, b, |b| {
                        ir::evaluate_bound(program, b, DT, a.ordinal, params)
                    }) {
                        inc(&mut self.emitters[ei].custom_errors, 1);
                        return false;
                    }
                    if let Some(batch) = hits.as_deref_mut() {
                        batch.record(plan, ei, m, before, b.attrs);
                    }
                }
                _ => {}
            }
        }
        if let Some(pos) = path_position {
            b.velocity = scale(sub(pos, b.previous), 60.);
            b.position = pos
        } else {
            // Semi-implicit Euler, exactly once after the ordered forces.
            b.position = add(b.position, scale(b.velocity, DT));
        }
        true
    }

    #[inline(never)]
    pub(super) fn contacts(
        &mut self,
        plan: &Plan,
        ei: usize,
        e: &Emitter,
        a: &mut Particle,
        stages: Stages,
        env: &mut impl Environment,
    ) -> bool {
        if a.flags & STUCK != 0 {
            return true;
        }
        for m in select(e, stages.contacts) {
            let maximum=m.mode>>plan::LIMIT_SHIFT;
            if maximum!=0 && a.flags>>16>=maximum {continue}
            let plane = Surface {
                tick: self.tick, wet: 1, point: [0., m.a[0] + self.frame[1], 0.],
                normal: [0., 1., 0.], velocity: [0.; 3],
            };
            let sample = if m.mode & WATER != 0 {
                let v = &self.instances[index(a.handle)];
                let mut s = v.surface;
                if v.has_surface == 0 || s.tick > self.tick || self.tick - s.tick > 1 {
                    None
                } else {
                    s.point = add(s.point, scale(s.velocity, (self.tick - s.tick) as f32 * DT));
                    Some(s)
                }
            } else if m.mode & TERRAIN != 0 {
                env.terrain(a.body.previous,a.body.position)
            } else if m.mode & plan::SCENE != 0 {
                let before=env.cast_counts();
                let hit=env.sweep(a.body.previous,a.body.position,m,self.instances[index(a.handle)].owner);
                for (i,after) in env.cast_counts().into_iter().enumerate() {
                    inc(&mut self.scene_casts[ei][i],after.saturating_sub(before[i]));
                }
                hit
            } else if m.mode & plan::SDF != 0 {
                let mut selected=*m;
                if plan.magic==plan::CHOICE_MAGIC{
                    let head=((m.mode>>plan::GRID_SHIFT)&31) as usize;
                    let dims=plan.points[ei][head];
                    let stride=1+((dims[0]*dims[1]*dims[2]) as usize).div_ceil(4);
                    let v=&self.instances[index(a.handle)];
                    let choice=v.selected(plan,plan.choices.fields[ei][head]);
                    selected.mode+=((stride*choice) as u32)<<plan::GRID_SHIFT;
                }
                collision::sample(&plan.points[ei],&selected,sub(a.body.position,self.frame),self.tick)
                    .map(|hit|Surface{point:add(hit.point,self.frame),..hit})
            } else {Some(plane)};
            let surface = if let Some(hit) = sample {
                if hit.wet==0 {continue}
                hit
            } else {
                inc(&mut self.emitters[ei].surface_misses, 1);
                if m.mode & plan::PLANE_FALLBACK == 0 {continue}
                plane
            };
            let n = surface.normal;
            let radius = m.a[1].max(0.);
            let now = dot(sub(a.body.position, surface.point), n) - radius;
            if now > 0. {
                continue;
            }
            let shift = scale(surface.velocity, DT);
            let prior = dot(add(sub(a.body.previous, surface.point), shift), n) - radius;
            let rel = sub(a.body.velocity, surface.velocity);
            let speed = dot(rel, n);
            if prior <= 0. && speed >= 0. && now >= prior {
                continue;
            }
            let time = if prior > 0. {
                prior / (prior - now)
            } else {
                0.
            };
            let center = mix(a.body.previous, a.body.position, time);
            let surface_at = sub(surface.point, scale(shift, 1. - time));
            let contact = sub(center, scale(n, dot(sub(center, surface_at), n)));
            let first = a.flags & TOUCHED == 0;
            let stats = &mut self.emitters[ei];
            if first {
                inc(&mut stats.first_contacts, 1)
            }
            inc(&mut stats.contacts, 1);
            stats.last_contact = contact;
            stats.last_normal = n;
            stats.last_contact_tick = self.tick;
            a.flags |= TOUCHED;
            if maximum!=0 {a.flags+=1<<16;}
            a.body.position = contact;
            if e.event_count != 0 {
                if first {
                    self.signal(e, ei, a, 0, n)
                }
                self.signal(e, ei, a, 1, n);
            }
            let response = m.mode & 3;
            if response == 0 {
                return false;
            }
            a.body.position = add(add(contact, scale(n, radius)), scale(shift, 1. - time));
            if response == 3 {
                a.body.velocity = [0.; 3];
                a.flags |= STUCK;
                return true;
            }
            let tangent = sub(rel, scale(n, speed));
            let bounce = if response == 1 {
                (-speed).max(0.) * m.a[2].clamp(0., 1.)
            } else {
                0.
            };
            let out = add(scale(tangent, 1. - m.a[3].clamp(0., 1.)), scale(n, bounce));
            a.body.velocity = add(out, surface.velocity);
            a.body.position = add(a.body.position, scale(out, (1. - time) * DT));
        }
        true
    }

    #[inline(never)]
    pub(super) fn standard(
        &mut self,
        p: &Plan,
        ei: usize,
        e: &Emitter,
        src: usize,
        stages: Stages,
        env: &mut impl Environment,
    ) -> bool {
        let mut particle = self.particles[src];
        let ix = index(particle.handle);
        let ok = if matches!(p.magic,plan::EVENT_MAGIC|plan::CHOICE_MAGIC) && e.event_count != 0 {
            self.named_motion(p, ei, e, &mut particle, stages, env)
        } else {
            self.motion(p, ei, e, &mut particle, stages, env, None)
                && output::appearance(p, e, &self.instances[ix], &mut particle, stages)
        };
        if !ok
            || stages.contacts != 0 && !self.contacts(p, ei, e, &mut particle, stages, env)
            || particle.body.age >= particle.body.life
        {
            inc(&mut self.emitters[ei].deaths, 1);
            if !ok {
                inc(&mut self.emitters[ei].invalid_particles, 1)
            } else if e.event_count != 0 {
                self.signal(e, ei, &particle, 2, [0.; 3])
            }
            return false;
        }
        self.particles[src] = particle;
        true
    }
    #[inline(never)]
    fn named_motion(
        &mut self,
        p: &Plan,
        ei: usize,
        e: &Emitter,
        a: &mut Particle,
        stages: Stages,
        env: &mut impl Environment,
    ) -> bool {
        let mut hits = signals::Hits::default();
        if !self.motion(p, ei, e, a, stages, env, Some(&mut hits))
            || !output::appearance(p, e, &self.instances[index(a.handle)], a, stages)
        {
            return false;
        }
        // Publish only after a successful update. Contacts follow these events.
        hits.submit(self, e, ei, a);
        true
    }
    pub(super) fn advance(&mut self, p: &Plan, ei: usize, e: &Emitter, env: &mut impl Environment) {
        let stages = Stages::new(e);
        if self.linear(p, ei, e, stages, env) {
            return;
        }
        let head = self.heads[ei];
        let live = self.emitters[ei].live;
        let mut kept = 0;
        for j in 0..live {
            let src = slot(e, head, j);
            let ix = index(self.particles[src].handle);
            if self.instances[ix].paused == 0 && !self.standard(p, ei, e, src, stages, env) {
                continue;
            }
            self.relocate(src, slot(e, head, kept));
            kept += 1
        }
        self.emitters[ei].live = kept;
    }
}
