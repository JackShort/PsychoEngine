//! Bounded read-only queries over the committed coarse representation.
use super::*;
#[derive(Copy, Clone, Default)]
struct Sample {
    inside: u32,
    mask: u32,
    wet: u32,
    y: f32,
    depth: f32,
    v: V,
    rho: f32,
    d: f32,
    heat: f32,
    occupancy: f32,
    pressure: f32,
    bed: f32,
    solid: u32,
    clipped: u32,
}
fn sample(a: Domain, l: &Layer, d: &Display, point: V) -> Sample {
    let mut s = Sample::default();
    if a.id == 0 {
        return s;
    }
    let x = a.local(point);
    if !a.inside(x) {
        return s;
    }
    s.inside = 1;
    if a.mode == 1 {
        return s;
    }
    let c = d.cell[a.index(x)];
    s.solid = (c.solid != 0.) as u32;
    s.clipped = (l.stats.clipped != 0) as u32;
    s.mask = channels(a.solver);
    if a.solver >= SHALLOW {
        s.rho = l.mat.rho
    }
    if c.solid != 0. {
        s.mask = POINT;
        return s;
    }
    s.pressure = c.p;
    if a.solver == SHALLOW {
        s.depth = c.d;
        s.bed = c.bed + a.base();
        s.y = s.bed + s.depth;
        s.v = add(a.frame, rot(a.q, c.v));
        let b = l.boundary;
        if b.provider >= 3 {
            let axis = if b.face < 2 { 0 } else { 2 };
            let distance = if b.face % 2 == 0 {
                x[axis]
            } else {
                a.size[axis] - x[axis]
            };
            let weight = sat(1. - distance / a.dx[axis]);
            s.y += (b.height - s.y) * weight;
            s.depth = (s.y - s.bed).max(0.);
            s.v = add(s.v, mul(sub(b.velocity, s.v), weight));
        }
        s.wet = (s.depth > 1e-6 && point[1] >= s.bed && point[1] <= s.y) as u32;
    } else {
        let st = a.stencil(x);
        for j in 0..st.n {
            let c = d.cell[st.i[j]];
            let b = st.w[j];
            if c.solid == 0. {
                s.v = add(s.v, mul(c.v, b));
                s.d += c.d * b;
                s.heat += c.h * b;
            }
        }
        s.v = add(a.frame, rot(a.q, s.v));
        if a.solver >= FLIP {
            s.occupancy = s.d;
            s.d = 0.;
            s.heat = 0.;
            if a.delay > 0 {
                s.mask |= DEPTH;
                s.bed = a.base();
                s.depth = l.ledger.reservoir as f32 / (a.size[0] * a.size[2]);
                s.y = s.bed + s.depth;
                if s.depth > 0. && x[1] <= s.depth {
                    s.occupancy = 1.;
                    s.mask &= !FLOW;
                    s.v = ZERO
                }
            }
            s.wet = (s.occupancy > 1e-4) as u32;
        }
    }
    s
}
fn samples(a: Domain, l: &Layer, d: &Display, batch: bool) {
    let mut s = [Sample::default(); 4];
    if batch {
        let points: [V; 4] = arg("points");
        for j in 0..4 {
            s[j] = sample(a, l, d, points[j])
        }
    } else {
        s[0] = sample(a, l, d, v("point"))
    }
    macro_rules! field {
        ($name:literal,$x:ident) => {
            if batch {
                out($name, s.map(|r| r.$x))
            } else {
                out($name, s[0].$x)
            }
        };
    }
    field!("inside", inside);
    field!("available", mask);
    field!("wet", wet);
    field!("surfaceY", y);
    field!("depthM", depth);
    field!("flow", v);
    field!("density", rho);
    field!("concentration", d);
    field!("heat", heat);
    field!("occupancy", occupancy);
    field!("pressure", pressure);
    field!("bedY", bed);
    field!("solid", solid);
    field!("clipped", clipped);
}
fn head(a: Domain, time: u32) {
    flag("found", a.id != 0);
    out("region", a.id);
    out("material", a.material);
    out("solver", a.solver);
    out("mode", a.mode);
    out("tick", a.time);
    out("age", time.saturating_sub(a.time));
    out("resolution", a.shape.map(|x| x as f32));
    out("spacing", a.dx);
}
fn transmission(x: f32) -> f32 {
    // Padé (1,1) on a 256th of the segment, then repeated squaring.
    let a = x.clamp(0., 80.) / 512.;
    let mut t = (1. - a) / (1. + a);
    for _ in 0..8 {
        t *= t
    }
    t
}
fn channel_bytes() -> u32 {
    core::mem::size_of::<[Display; N]>() as u32
}
impl State {
    /// Bytes the channels publish now. The two detail channels stay empty,
    /// and out of this count, until a region turns the detailed layer on.
    fn published_bytes(&self) -> u32 {
        let detail = if self.detail.iter().any(|d| d.on()) {
            detail::BYTES
        } else {
            0
        };
        channel_bytes() + (N * 64) as u32 + detail
    }
    pub fn query(&self, t: u32) -> bool {
        if t == key("validate") {
            let result = self.validate();
            let a = result.unwrap_or_default();
            let e = result.err().unwrap_or((0, 0, 0));
            flag("accepted", e.0 == 0);
            out("code", e.0);
            out("field", e.1);
            out("limit", e.2);
            out("work", a.work);
            out("cells", a.cells as u32);
            out("capacity", a.count as u32);
            out("substeps", a.substeps);
            out("available", channels(u("solver")));
            out("stateBytes", MEMORY as u32);
            out("channelBytes", self.published_bytes());
            out("fieldBytes", channel_bytes());
            out("lightBytes", (N * 64) as u32);
            return true;
        }
        if t == key("detailInfo") {
            self.detail_info();
            return true;
        }
        if t == key("radiation") {
            self.radiation();
            return true;
        }
        if t == key("transfer") {
            let id = u("event");
            let (r, terms) = self
                .sent
                .iter()
                .position(|r| r.event == id && id != 0)
                .map(|i| (self.sent[i], self.terms[i]))
                .unwrap_or_default();
            flag("found", r.event != 0);
            out("event", r.event);
            out("source", r.source);
            out("destination", r.destination);
            out("stamp", r.stamp);
            out("tick", r.tick);
            out("debited", r.debited);
            out("credited", r.credited);
            out("spill", r.spill);
            out("duplicates", r.duplicates);
            out("gate", terms.gate);
            out("requested", terms.requested);
            flag("spillAllowed", terms.spill_allowed != 0);
            return true;
        }
        if ![
            key("sample"),
            key("sampleBatch"),
            key("inspect"),
            key("volume"),
            key("profile"),
            key("slice"),
            key("fieldAt"),
            key("contact"),
            key("visibility"),
            key("flux"),
        ]
        .contains(&t)
        {
            return false;
        }
        let slot = self.slot(u("region"));
        let n = slot.unwrap_or(0);
        let l = &self.layer[n];
        let d = &self.display[n];
        let a = if slot.is_none() {
            Domain::default()
        } else {
            l.a
        };
        let valid = a.id != 0 && a.mode != 1;
        if t == key("fieldAt") {
            let id = u("id");
            let valid = valid && (id == 0 || l.fields.iter().any(|f| f.id == id));
            let (acc, h, b) = if valid {
                l.isolated(a.local(v("point")), ZERO, a.time, id)
            } else {
                (ZERO, 0., 0.)
            };
            out("acceleration", rot(a.q, acc));
            out("heat", h);
            out("density", b);
            out("tick", a.time);
            flag("found", valid);
            return true;
        }
        if t == key("visibility") {
            let start = v("start");
            let delta = sub(v("end"), start);
            let steps = u("steps");
            let ds = len(delta) / steps as f32;
            let mut tau = 0.;
            let ok = valid && a.solver < SHALLOW;
            if ok {
                for i in 0..steps {
                    tau += sample(
                        a,
                        l,
                        d,
                        add(start, mul(delta, (i as f32 + 0.5) / steps as f32)),
                    )
                    .d * l.mat.sigma
                        * ds;
                }
            }
            flag("found", slot.is_some());
            flag("available", ok);
            out("transmittance", transmission(tau));
            out("opticalDepth", tau);
            out("samples", if ok { steps } else { 0 });
            out("tick", a.time);
            return true;
        }
        if t == key("flux") {
            let axis = unit(v("axis"));
            let size = v("extent");
            let center = v("center");
            let tangent = unit(cross(
                axis,
                if axis[1].abs() < 0.9 {
                    [0., 1., 0.]
                } else {
                    [1., 0., 0.]
                },
            ));
            let other = cross(tangent, axis);
            let mut rate = 0.;
            let area = size[0] * size[1];
            let ok = valid && len(axis) > 0.9;
            if ok {
                for j in 0..16 {
                    let p = add(
                        center,
                        add(
                            mul(tangent, size[0] * (((j % 4) as f32 + 0.5) * 0.25 - 0.5)),
                            mul(other, size[1] * (((j / 4) as f32 + 0.5) * 0.25 - 0.5)),
                        ),
                    );
                    let s = sample(a, l, d, p);
                    let weight = if a.solver < SHALLOW {
                        s.d
                    } else if a.solver == SHALLOW {
                        s.wet as f32
                    } else {
                        s.occupancy
                    };
                    rate += dot(axis, s.v) * area / 16. * weight;
                }
            }
            flag("found", slot.is_some());
            flag("available", ok);
            out("rate", rate);
            out("area", area);
            out("samples", if ok { 16u32 } else { 0 });
            out("tick", a.time);
            return true;
        }
        if t == key("contact") {
            let id = u("id");
            let r = l
                .sensors
                .iter()
                .find(|x| valid && x.id == id && x.geo.missing == 0)
                .copied()
                .unwrap_or_default();
            let [x, y, z] = r.geo.half;
            flag("found", r.id != 0);
            out("id", r.id);
            out("tick", a.time);
            out("fraction", r.fraction);
            out("displaced", 8. * x * y * z * r.fraction);
            out("area", 8. * (x * y + x * z + y * z) * r.fraction);
            out("active", r.active);
            out("event", r.event);
            out("eventTick", r.stamp);
            out("enters", r.enters);
            out("exits", r.exits);
            out("samples", if r.id != 0 { 27u32 } else { 0 });
            return true;
        }
        head(a, self.time);
        if t == key("sample") || t == key("sampleBatch") {
            samples(a, l, d, t == key("sampleBatch"));
            return true;
        }
        let stats = if slot.is_some() {
            l.stats
        } else {
            Diagnostics::default()
        };
        if t == key("slice") {
            let start = u("start") as usize;
            let parcels = u("particles") != 0;
            let total = if parcels { a.count } else { a.cells };
            let end = (start + 16).min(total);
            let mut values = [[0.; 4]; 16];
            let mut detail = values;
            for i in start..end {
                let j = i - start;
                if parcels {
                    let x = d.parcel[i];
                    values[j] = pack(x.x, x.m);
                    detail[j] = pack(x.v, x.age)
                } else {
                    let x = d.cell[i];
                    values[j] = pack(x.v, x.d);
                    detail[j] = [x.h, x.p, x.bed, x.solid]
                }
            }
            out("count", end.saturating_sub(start) as u32);
            out("next", end as u32);
            flag("more", end < total);
            out("values", values);
            out("detail", detail);
            return true;
        }
        if t == key("volume") {
            let ok = valid && a.solver >= SHALLOW;
            let b = if ok { l.ledger } else { Ledger::default() };
            flag("liquid", ok);
            out("initial", b.initial as f32);
            out("contained", b.contained as f32);
            out("reservoir", b.reservoir as f32);
            out(
                "transit",
                if a.solver >= FLIP {
                    (b.contained - b.reservoir) as f32
                } else {
                    0.
                },
            );
            out("emitted", b.emitted as f32);
            out("returned", b.returned as f32);
            out("requested", b.requested as f32);
            out("admitted", b.admitted as f32);
            out("removed", b.removed as f32);
            out("overflow", b.overflow as f32);
            out("escaped", b.escaped as f32);
            out("displaced", b.displaced as f32);
            out("transferIn", b.transfer_in as f32);
            out("transferOut", b.transfer_out as f32);
            out("numericalLoss", b.loss as f32);
            out(
                "meanDepth",
                if a.solver == SHALLOW {
                    b.contained as f32 / (a.size[0] * a.size[2])
                } else {
                    0.
                },
            );
            out("particles", stats.particles);
            out("wetCells", stats.active);
            return true;
        }
        if t == key("inspect") {
            let source = u("source");
            let s = l
                .sources
                .iter()
                .find(|x| slot.is_some() && source != 0 && x.id == source)
                .copied()
                .unwrap_or_default();
            let m = if slot.is_some() {
                l.mat
            } else {
                Material::default()
            };
            let b = if slot.is_some() {
                l.boundary
            } else {
                Boundary::default()
            };
            out("center", a.center);
            out("size", a.size);
            out(
                "rotation",
                if slot.is_some() {
                    a.q
                } else {
                    [0., 0., 0., 1.]
                },
            );
            flag("active", slot.is_some());
            out("particleCapacity", a.count as u32);
            out("iterations", a.iterations);
            out("maxSubsteps", a.max_steps);
            out("interval", a.interval);
            out("maxSpeed", a.limit);
            out("work", a.work);
            out("channels", if valid { channels(a.solver) } else { 0 });
            flag("sourceFound", s.id != 0);
            out("flowM3s", s.rate);
            out("sourcePosition", s.geo.center);
            out("sourceVelocity", s.geo.velocity);
            out("sourceActive", s.active);
            out("drain", s.drain);
            out("sourceRequested", s.requested as f32);
            out("sourceAdmitted", s.admitted as f32);
            out("sourceRemoved", s.removed as f32);
            out("sourceOverflow", s.overflow as f32);
            out("density", m.rho);
            out("viscosity", m.nu);
            out("extinction", m.sigma);
            out("provider", b.provider);
            out("stamp", b.stamp);
            out("wind", b.wind);
            out("openFaces", a.open);
            out("frameVelocity", a.frame);
            flag("cached", a.cache_tick != 0);
            out("cacheTick", a.cache_tick);
            out(
                "surfaceOwner",
                if b.provider >= 3 {
                    b.provider
                } else if a.solver >= SHALLOW {
                    1
                } else {
                    0
                },
            );
            out(
                "buoyancyOwner",
                if b.provider >= 3 { b.provider } else { 0 },
            );
            return true;
        }
        out("activeCells", stats.active);
        out("solidCells", stats.solids);
        out("particleCount", stats.particles);
        out("reseeded", stats.reseeded);
        out("rejected", stats.rejected);
        out("substeps", a.substeps);
        out("clipped", stats.clipped);
        out("saturated", stats.saturated);
        out("residual", stats.residual);
        out("divergence", stats.divergence);
        out("maxVelocity", stats.peak);
        out("work", a.work);
        out("steps", stats.steps);
        out("stateBytes", MEMORY as u32);
        out("channelBytes", self.published_bytes());
        out("fieldBytes", channel_bytes());
        out("lightBytes", (N * 64) as u32);
        out("missingBody", stats.missing);
        out(
            "unavailable",
            if valid {
                127 & !channels(a.solver)
            } else {
                127
            },
        );
        true
    }
}
