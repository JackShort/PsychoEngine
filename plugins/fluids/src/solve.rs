//! One fixed clock. Controls and collider poses are read before injection.
//! Scratch arrays never affect a subsequent call until explicitly rewritten.
use super::*;
#[repr(C)]
pub struct Work {
    pub prev: [Cell; C],
    pub delta: [f32; C],
    pub pressure: [f32; C],
    pub div: [f32; C],
    pub wall: [V; C],
    pub curl: [V; C],
    pub mass: [f32; C],
    pub prior: [V; C],
    pub(crate) stencil: [super::project::Stencil; C],
}
static mut TEMP: Work = unsafe { core::mem::zeroed() };

impl Geom {
    pub fn update(&mut self, motion: bool, dt: f32) {
        if self.target != 0 {
            self.missing = 1;
            if let Some(pose) = psy::pose(self.target) {
                self.center = add(pose.translation, rot(pose.rotation, self.offset));
                self.q = pose.rotation;
                self.missing = 0;
                if motion {
                    self.velocity = if let Some(b) = psy::body(self.target) {
                        add(
                            b.velocity,
                            cross(b.angular_velocity, sub(self.center, b.translation)),
                        )
                    } else {
                        ZERO
                    }
                }
            }
        } else if motion {
            self.center = add(self.center, mul(self.velocity, dt))
        }
    }
    pub fn hit(&self, world: V, ball: bool) -> bool {
        let delta = sub(world, self.center);
        if ball {
            return dot(delta, delta) <= self.half[0] * self.half[0];
        }
        let x = rot(inv(self.q), delta);
        (0..3).all(|k| x[k].abs() <= self.half[k])
    }
}

impl Layer {
    pub fn field(&self, local: V, velocity: V, t: u32) -> (V, f32, f32) {
        self.isolated(local, velocity, t, 0)
    }
    pub fn isolated(&self, local: V, velocity: V, t: u32, id: u32) -> (V, f32, f32) {
        let a = &self.a;
        if self.fields[0].id == 0 {
            return (ZERO, 0., 0.);
        }
        let p = a.world(local);
        let mut force = ZERO;
        let mut heat = 0.;
        let mut density = 0.;
        for b in &self.fields {
            if b.id == 0 {
                break;
            }
            if (id != 0 && b.id != id) || !active(t, b.start, b.end) {
                continue;
            }
            let x = sub(p, b.center);
            let mut r2 = 0.;
            for k in 0..3 {
                let z = x[k] / b.half[k];
                r2 += z * z
            }
            if r2 >= 1. {
                continue;
            }
            let gain = (1. - r2) / (1. + b.fall * r2);
            let k = b.k * gain;
            let effect = match b.kind {
                1 => mul(sub(b.vector, rot(a.q, velocity)), k),
                2 => mul(unit(x), k),
                3 => {
                    let swirl = cross(b.axis, x);
                    mul(swirl, k / len(swirl).max(0.05))
                }
                4 => {
                    let h = a.seed ^ b.id ^ hash(t / 6) ^ hash(a.index(local) as u32);
                    mul([random(h), random(h ^ 1441), random(h ^ 7483)], k)
                }
                5 => mul(b.vector, k),
                6 => mul(rot(a.q, velocity), -k),
                7 => {
                    heat = if b.oper == 2 { k } else { heat + k };
                    continue;
                }
                8 => {
                    density = if b.oper == 2 { k } else { density + k };
                    continue;
                }
                // Public field operation mirrored by shaders/field.wgsl.
                _ => mul(cross(b.axis, x), k),
            };
            force = if b.oper == 2 {
                effect
            } else {
                add(force, effect)
            };
        }
        (rot(inv(a.q), force), heat, density)
    }
    fn prepare(&mut self, d: &mut Display, w: &mut Work, t: u32, dt: f32) {
        self.stats.solids = 0;
        self.stats.missing = 0;
        self.ledger.displaced = 0.;
        let a = &self.a;
        for s in &mut self.colliders {
            if s.id == 0 {
                break;
            }
            s.geo.update(true, if t == a.start { 0. } else { dt });
            self.stats.missing += s.geo.missing;
        }
        let mut displaced = 0.;
        for i in 0..a.cells {
            let c = &mut d.cell[i];
            c.solid = 0.;
            w.wall[i] = ZERO;
            if self.colliders[0].id == 0 {
                continue;
            }
            let mut p = a.world(a.point(i));
            for (j, b) in self.colliders.iter().enumerate() {
                if b.id == 0 {
                    break;
                }
                if b.geo.missing != 0 {
                    continue;
                }
                if a.solver == SHALLOW {
                    p[1] = b.geo.center[1].clamp(a.base() + c.bed, a.base() + a.size[1])
                }
                if !b.geo.hit(p, b.geo.shape == 2) {
                    continue;
                }
                c.solid = (j + 1) as f32;
                self.stats.solids += 1;
                w.wall[i] = rot(inv(a.q), b.geo.velocity);
                if a.solver == SHALLOW {
                    displaced += c.d
                }
                c.d = 0.;
                c.h = 0.;
                c.v = w.wall[i];
                break;
            }
        }
        if displaced > 0. {
            self.ledger.displaced = displaced as f64 * a.area() as f64;
            let open = a.cells - self.stats.solids as usize;
            if open > 0 {
                for c in &mut d.cell[..a.cells] {
                    if c.solid == 0. {
                        c.d += displaced / open as f32
                    }
                }
            } else {
                self.ledger.escaped += self.ledger.displaced
            }
        }
    }
    fn inject(&mut self, d: &mut Display, t: u32, dt: f32) {
        let a = &self.a;
        let book = &mut self.ledger;
        if a.solver >= FLIP {
            for parcel in &mut d.parcel[..a.count] {
                if parcel.m <= 0. {
                    continue;
                }
                parcel.age += a.interval as f32;
                if a.delay > 0 && parcel.age >= a.delay as f32 {
                    book.returned += parcel.m as f64;
                    book.reservoir += parcel.m as f64;
                    parcel.m = 0.;
                }
            }
        }
        for s in &mut self.sources {
            if s.id == 0 {
                break;
            }
            s.geo.update(false, dt);
            self.stats.missing += s.geo.missing;
            s.active = 0;
            if !active(t, s.start, s.end) || s.rate == 0. || s.geo.missing != 0 {
                continue;
            }
            let age = t - s.start;
            if s.pulse != 0 && (age % s.pulse) as f32 >= s.pulse as f32 * s.duty {
                continue;
            }
            let ramp = if s.ramp == 0 {
                1.
            } else {
                sat((age + 1) as f32 / s.ramp as f32)
            };
            let amount = s.rate * dt * ramp;
            s.active = 1;
            s.requested += amount as f64;
            let p = a.local(s.geo.center);
            let velocity = rot(inv(a.q), s.geo.velocity);
            let mut used = 0.;
            if a.solver >= FLIP {
                if s.drain != 0 {
                    for parcel in &mut d.parcel[..a.count] {
                        if parcel.m <= 0. || !s.geo.hit(a.world(parcel.x), false) {
                            continue;
                        }
                        let removed = parcel.m.min(amount - used);
                        used += removed;
                        parcel.m -= removed;
                        if used >= amount {
                            break;
                        }
                    }
                    if a.delay != 0 {
                        let z = (amount - used).min(book.reservoir as f32);
                        book.reservoir = (book.reservoir - z as f64).max(0.);
                        used += z;
                    }
                } else {
                    let mut x = p;
                    if s.geo.shape == 2 || s.geo.shape == 3 {
                        let h = hash(a.seed ^ s.id ^ s.seed ^ hash(t));
                        let offset = [0, 1, 2].map(|j| {
                            if j == 1 && s.geo.shape == 3 {
                                0.
                            } else {
                                s.geo.half[j] * random(h ^ (17 * j as u32))
                            }
                        });
                        x = a.local(add(s.geo.center, rot(s.geo.q, offset)));
                    }
                    if a.planar() {
                        x[2] = 0.5 * a.size[2]
                    }
                    if a.inside(x) && d.cell[a.index(x)].solid == 0. {
                        if let Some(parcel) = d.parcel[..a.count].iter_mut().find(|p| p.m <= 0.) {
                            used = if s.supply == 1 {
                                amount.min(book.reservoir as f32)
                            } else {
                                amount
                            };
                            *parcel = Parcel {
                                x,
                                m: used,
                                v: velocity,
                                age: 0.,
                            };
                            if s.supply == 1 {
                                book.reservoir = (book.reservoir - used as f64).max(0.)
                            }
                            book.emitted += used as f64;
                        } else {
                            self.stats.rejected += 1
                        }
                    }
                }
            } else {
                let one = s.geo.shape == 1 || s.geo.shape == 4;
                let from = if one { a.index(p) } else { 0 };
                let to = if one {
                    from + (a.inside(p) as usize)
                } else {
                    a.cells
                };
                let mut indices = [0u16; C];
                let mut n = 0;
                for i in from..to {
                    if d.cell[i].solid != 0. {
                        continue;
                    }
                    if !one {
                        let mut q = a.world(a.point(i));
                        if a.solver == SHALLOW {
                            q[1] = s.geo.center[1]
                        }
                        if s.geo.shape == 3 {
                            q[1] = s.geo.center[1]
                        }
                        if !s.geo.hit(q, false) {
                            continue;
                        }
                    }
                    indices[n] = i as u16;
                    n += 1;
                }
                let unit = if a.solver == SHALLOW {
                    a.area()
                } else {
                    a.dv()
                };
                let share = amount / n.max(1) as f32;
                for &j in &indices[..n] {
                    let c = &mut d.cell[j as usize];
                    let quantity = c.d * unit;
                    if s.drain != 0 {
                        let take = share.min(quantity);
                        c.d = (c.d - take / unit).max(0.);
                        used += take;
                    } else {
                        let cap = if a.solver == SHALLOW {
                            a.size[1] - c.bed
                        } else {
                            1.
                        };
                        let fill = share.min((cap - c.d).max(0.) * unit);
                        let blend = if a.solver == SHALLOW {
                            fill / (quantity + fill).max(1e-9)
                        } else {
                            sat(share / unit)
                        };
                        let change = if a.solver == SHALLOW {
                            fill
                        } else {
                            fill * s.concentration
                        };
                        c.d = (c.d + change / unit).min(cap);
                        c.v = add(c.v, mul(sub(velocity, c.v), blend));
                        c.h = sat(c.h + share / unit * s.heat);
                        used += change;
                    }
                }
            }
            if s.drain != 0 {
                s.removed += used as f64;
                book.removed += used as f64
            } else {
                let overflow = (amount - used).max(0.) as f64;
                s.admitted += used as f64;
                s.overflow += overflow;
                book.overflow += overflow;
                book.requested += amount as f64;
                if s.supply == 0 {
                    book.admitted += used as f64
                }
            }
        }
    }
    fn finish(&mut self, d: &mut Display, t: u32, seq: &mut u32) {
        let a = self.a;
        let st = &mut self.stats;
        let b = &mut self.ledger;
        st.active = 0;
        st.particles = 0;
        st.peak = 0.;
        let mut volume = b.reservoir;
        for c in &d.cell[..a.cells] {
            if c.solid != 0. {
                continue;
            }
            if c.d > 1e-6 {
                st.active += 1
            }
            if a.solver == SHALLOW {
                volume += c.d as f64 * a.area() as f64
            }
            st.peak = st.peak.max(dot(c.v, c.v));
        }
        st.peak = sqrt(st.peak);
        for p in &d.parcel[..a.count] {
            if p.m > 0. {
                st.particles += 1;
                volume += p.m as f64
            }
        }
        b.contained = volume;
        if a.solver >= SHALLOW {
            b.loss = b.initial + b.admitted + b.transfer_in
                - b.removed
                - b.escaped
                - b.transfer_out
                - volume
        }
        for i in 0..INPUTS {
            let mut s = self.sensors[i];
            if s.id == 0 {
                break;
            }
            s.geo.update(false, 0.);
            if s.geo.missing != 0 {
                st.missing += 1;
                self.sensors[i] = s;
                continue;
            }
            let mut count = 0;
            for j in 0..27 {
                let offset = [0, 1, 2]
                    .map(|k| s.geo.half[k] * ((j / [1, 3, 9][k]) % 3) as f32 - s.geo.half[k]);
                let world = add(s.geo.center, rot(s.geo.q, offset));
                let local = a.local(world);
                if !a.inside(local) {
                    continue;
                }
                let c = &d.cell[a.index(local)];
                if c.solid != 0. {
                    continue;
                }
                let wet = if a.solver == SHALLOW {
                    c.d > 1e-6 && local[1] >= c.bed && local[1] <= c.bed + c.d
                } else {
                    c.d > 0.0001 || local[1] <= b.reservoir as f32 / (a.size[0] * a.size[2])
                };
                count += wet as u32;
            }
            s.fraction = count as f32 / 27.;
            if s.active == 0 && s.fraction >= s.enter || s.active != 0 && s.fraction <= s.exit {
                *seq = seq.saturating_add(1);
                s.event = *seq;
                s.stamp = t;
                s.active ^= 1;
                s.enters += s.active;
                s.exits += 1 - s.active;
            }
            self.sensors[i] = s;
        }
        self.a.time = t;
    }
    fn present(&self, d: &mut Display, t: u32) {
        let a = &self.a;
        let m = &self.mat;
        let h = &mut d.meta;
        h[0] = [a.id as f32, a.solver as f32, a.mode as f32, t as f32];
        h[1] = pack(a.center, a.material as f32);
        h[2] = pack(a.size, a.seed as f32);
        h[3] = pack(a.shape.map(|x| x as f32), a.count as f32);
        h[4] = a.q;
        h[5] = pack(m.tint, m.sigma);
        h[6] = pack(m.absorption, m.glow);
        h[7] = [m.ior, m.rough, m.scatter, m.nu];
        h[8] = [
            self.ledger.reservoir as f32 / (a.size[0] * a.size[2]),
            self.stats.particles as f32,
            a.delay as f32,
            a.time as f32,
        ];
        h[9] = pack(self.boundary.wind, self.boundary.stamp as f32);
        if let Some(f) = self
            .fields
            .iter()
            .find(|x| x.kind == 9 && active(a.time, x.start, x.end))
        {
            h[10] = pack(f.center, f.k);
            h[11] = pack(f.half, f.fall);
            h[12] = pack(f.axis, 1.);
        } else {
            h[12] = [0.; 4]
        }
        h[13] = pack(a.frame, self.stats.solids as f32);
    }
}
impl State {
    pub fn update(&mut self) {
        let t = psy::frame().tick;
        self.time = t;
        let w = unsafe { &mut *(&raw mut TEMP) };
        let mut active = false;
        for i in 0..N {
            let l = &mut self.layer[i];
            if l.a.id == 0 {
                continue;
            }
            if t != l.a.moved {
                l.a.frame = ZERO
            }
            let a = l.a;
            let d = &mut self.display[i];
            if a.cache_tick != 0 {
                active = true;
                continue;
            }
            if (t - a.start + 1) % a.interval == 0 {
                let dt = a.interval as f32 / 60.;
                d.meta[14] = [0.; 4];
                l.prepare(d, w, t, dt);
                l.inject(d, t, dt);
                for step in 0..a.substeps {
                    l.transport(d, w, t, dt / a.substeps as f32, step);
                    l.stats.steps += 1;
                }
                l.finish(d, t, &mut self.seq);
            }
            l.present(d, t);
            // Hand the region to the detailed passes. Zero otherwise.
            d.meta[15][0] = self.detail[i].on() as u32 as f32;
            active |= a.mode != 2;
        }
        self.radiate(t);
        self.publish_detail(t);
        if active {
            let packet = &self.display;
            unsafe {
                psy::raw::publish(
                    key("field") as usize,
                    packet.as_ptr() as usize,
                    core::mem::size_of_val(packet),
                    0,
                    0,
                );
            }
        }
    }
}
