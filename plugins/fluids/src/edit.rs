use super::*;
pub type Error = (u32, u32, u32);
type Edit = Result<(), Error>;
fn invalid(field: &str, max: u32) -> Error {
    (2, key(field), max)
}
fn missing(field: &str) -> Error {
    (3, key(field), 0)
}
fn capacity(field: &str, n: usize) -> Error {
    (4, key(field), n as u32)
}
fn check_q(q: Q) -> bool {
    (q.iter().map(|x| x * x).sum::<f32>() - 1.).abs() < 0.0001
}
fn orient() -> Result<Q, Error> {
    let q: Q = arg("rotation");
    if !check_q(q) || q[0].abs() + q[2].abs() > 1e-5 {
        return Err(invalid("rotation", 0));
    }
    Ok(q)
}
impl State {
    pub fn validate(&self) -> Result<Domain, Error> {
        let mut a = Domain {
            id: u("region"),
            solver: u("solver"),
            size: v("size"),
            count: u("particles") as usize,
            iterations: u("iterations"),
            interval: u("interval"),
            max_steps: u("maxSubsteps"),
            limit: f("maxSpeed"),
            ..Default::default()
        };
        let dims = v("resolution");
        let mut min = f32::MAX;
        a.cells = 1;
        for k in 0..3 {
            a.shape[k] = dims[k] as usize;
            let flat = (a.planar() && k == 2) || (a.solver == SHALLOW && k == 1);
            if dims[k] != a.shape[k] as f32
                || if flat {
                    a.shape[k] != 1
                } else {
                    a.shape[k] < 2
                }
            {
                return Err(invalid("resolution", if flat { 1 } else { 2 }));
            }
            a.stride[k] = a.cells;
            a.cells *= a.shape[k];
            a.dx[k] = a.size[k] / dims[k];
            if !flat {
                min = min.min(a.dx[k])
            }
        }
        if a.cells > C {
            return Err(capacity("resolution", C));
        }
        if a.count > P {
            return Err(capacity("particles", P));
        }
        if (a.solver >= FLIP) != (a.count > 0) {
            return Err(invalid("particles", P as u32));
        }
        if u("required") & !channels(a.solver) != 0 {
            return Err((5, key("required"), channels(a.solver)));
        }
        let ratio = a.limit * a.interval as f32 / (60. * min * 0.8);
        a.substeps = (ratio as u32 + (ratio > ratio as u32 as f32) as u32).max(1);
        if a.substeps > a.max_steps {
            return Err((6, key("maxSubsteps"), a.substeps));
        }
        // Reserved work estimates include four moving obstacles, four fields,
        // four emitters or drains and four contact samplers per region.
        let unit = if a.solver == SHALLOW {
            12600
        } else {
            let base = match a.solver {
                1 => 15600,
                2 => 18600,
                4 => 12200,
                _ => 14100,
            };
            base + a.iterations * 900
        };
        a.work = 88000 + a.substeps * (unit * a.cells as u32 + 8300 * a.count as u32);
        let mut aggregate = a.work;
        for l in &self.layer {
            if l.a.id != a.id {
                aggregate += l.a.work
            }
        }
        if aggregate > CEILING {
            return Err((7, key("work"), CEILING));
        }
        Ok(a)
    }
    fn create(&mut self) -> Edit {
        let mut a = self.validate()?;
        if self.slot(a.id).is_some() {
            return Err((8, key("region"), a.id));
        }
        let n = self
            .layer
            .iter()
            .position(|l| l.a.id == 0)
            .ok_or(capacity("region", N))?;
        a.q = orient()?;
        a.center = v("center");
        a.material = u("material");
        a.seed = u("seed");
        a.mode = u("mode");
        a.open = u("openFaces");
        a.terrain = u("terrain");
        a.slope = v("slope");
        a.gravity = rot(inv(a.q), v("gravity"));
        a.delay = u("returnTicks");
        a.start = psy::frame().tick;
        a.time = a.start;
        if a.mode == 1 && u("required") != 0 {
            return Err((5, key("required"), 0));
        }
        if a.terrain != 0 && a.solver != SHALLOW {
            return Err((5, key("terrain"), SHALLOW));
        }
        if a.planar() && a.open & 48 != 0 || a.solver == SHALLOW && a.open & 12 != 0 {
            return Err(invalid("openFaces", 0));
        }
        let initial = f("initialVolume");
        let area = a.size[0] * a.size[2];
        if a.delay > 0 && (a.solver < FLIP || a.interval != 1 || a.delay > a.count as u32) {
            return Err(invalid("returnTicks", a.count as u32));
        }
        if initial > 0. && (a.solver < SHALLOW || a.solver >= FLIP && a.delay == 0) {
            return Err(invalid("initialVolume", 0));
        }
        let h = initial / area;
        if h > a.size[1] {
            return Err(invalid("initialVolume", (area * a.size[1]) as u32));
        }
        let mut ground = [psy::Surface::default(); C];
        if a.terrain != 0 {
            let mut points = [[0.; 2]; C];
            for i in 0..a.cells {
                let p = a.world(a.point(i));
                points[i] = [p[0], p[2]]
            }
            psy::surface(&points[..a.cells], &mut ground[..a.cells]);
        }
        let concentration = f("initialConcentration");
        let heat = f("initialHeat");
        let mut bed = [0.; C];
        for i in 0..a.cells {
            let x = a.point(i);
            bed[i] = if a.terrain != 0 {
                if ground[i].ground == 0 {
                    return Err(missing("terrain"));
                }
                ground[i].height - a.base()
            } else {
                x[0] * a.slope[0] + x[2] * a.slope[2]
                    - a.size[0] * a.slope[0].min(0.)
                    - a.size[2] * a.slope[2].min(0.)
            };
            if bed[i] + h > a.size[1] || bed[i] < -a.size[1] {
                return Err(invalid("slope", 0));
            }
        }
        for i in 0..a.cells {
            self.display[n].cell[i] = Cell {
                d: if a.solver < SHALLOW {
                    concentration
                } else if a.solver == SHALLOW {
                    h
                } else {
                    0.
                },
                h: heat,
                bed: bed[i],
                ..Cell::default()
            };
        }
        let l = &mut self.layer[n];
        l.a = a;
        l.mat = Material {
            rho: 1000.,
            nu: 1e-6,
            drag: 0.05,
            dissipation: 0.15,
            cooling: 0.25,
            buoyancy: 3.,
            spin: 0.4,
            sigma: 1.,
            absorption: [0.35, 0.16, 0.08],
            tint: [0.13, 0.58, 0.74],
            scatter: 0.7,
            rough: 0.17,
            ior: 1.33,
            glow: 0.,
        };
        l.ledger.initial = initial as f64;
        l.ledger.contained = initial as f64;
        if a.solver >= FLIP {
            l.ledger.reservoir = initial as f64
        }
        Ok(())
    }
    pub fn command(&mut self, t: u32) -> Edit {
        if t == key("create") {
            return self.create();
        }
        if t == key("release") {
            return self.release();
        }
        let n = self.slot(u("region")).ok_or(missing("region"))?;
        if t == key("detail") {
            return self.configure_detail(n);
        }
        if t == key("nozzle") {
            return self.configure_nozzle(n);
        }
        let detailed = self.detail[n].on();
        let l = &mut self.layer[n];
        let a = l.a;
        if t == key("cacheFrame") {
            if a.mode != 1 {
                return Err((5, key("mode"), 1));
            }
            if detailed {
                return Err((5, key("detail"), 0));
            }
            let display = &mut self.display[n];
            // Decode fixed arrays before replacing a single frame. The
            // storage layout is part of this package's cache format.
            let mut rows = [[0.; 4]; 848];
            for (i, k) in ["first", "second", "third", "fourth"].iter().enumerate() {
                let slice: &mut [Row; 212] =
                    (&mut rows[i * 212..(i + 1) * 212]).try_into().unwrap();
                psy::param(key(k), slice);
            }
            for r in &rows {
                if r.iter().any(|v| v.abs() > 1.0e10) {
                    return Err(invalid("cacheFrame", 1));
                }
            }
            let h = rows[0];
            if h[0] != a.id as f32
                || h[1] != a.solver as f32
                || h[3] < 1.
                || rows[1][3] != a.material as f32
                || rows[2] != pack(a.size, a.seed as f32)
                || rows[3] != pack(a.shape.map(|k| k as f32), a.count as f32)
                || rows[5][3] < 0.
                || rows[5][3] > 200.
                || !(1.0..=3.0).contains(&rows[7][0])
                || !(0.0..=1.0).contains(&rows[7][1])
                || rows[11][3] < 0.
                || (rows[12][3] > 0.5 && rows[11][..3].iter().any(|v| *v < 0.001))
                || !check_q(rows[4])
                || rows[4][0].abs() + rows[4][2].abs() > 1e-5
            {
                return Err(invalid("cacheFrame", 1));
            }
            rows[0][2] = 1.;
            let mut active = 0;
            let mut solids = 0;
            let mut occupied = 0;
            for i in 0..a.cells {
                active += (rows[16 + 2 * i][3] > 1e-6) as u32;
                solids += (rows[17 + 2 * i][3] != 0.) as u32;
            }
            for i in 0..a.count {
                occupied += (rows[656 + 2 * i][3] > 0.) as u32
            }
            display.meta.copy_from_slice(&rows[..16]);
            for (i, c) in display.cell.iter_mut().enumerate() {
                let [x, y, z, d] = rows[16 + 2 * i];
                let [h, p, bed, solid] = rows[17 + 2 * i];
                *c = Cell {
                    v: [x, y, z],
                    d,
                    h,
                    p,
                    bed,
                    solid,
                }
            }
            for (i, p) in display.parcel.iter_mut().enumerate() {
                let [x, y, z, m] = rows[656 + 2 * i];
                let [u, v, w, age] = rows[657 + 2 * i];
                *p = Parcel {
                    x: [x, y, z],
                    m,
                    v: [u, v, w],
                    age,
                }
            }
            l.stats.active = active;
            l.stats.solids = solids;
            l.stats.particles = occupied;
            l.a.center = display.meta[1][..3].try_into().unwrap();
            l.a.q = display.meta[4];
            l.a.cache_tick = h[3] as u32;
            l.a.time = psy::frame().tick;
            return Ok(());
        }
        if a.cache_tick != 0 {
            return Err((5, key("cacheFrame"), 1));
        }
        if t == key("radiator") {
            return l.thermal.configure(&a);
        }
        if t == key("move") {
            if a.terrain != 0 {
                return Err(invalid("terrain", 0));
            }
            let q = orient()?;
            let c = v("center");
            l.a.frame = mul(sub(c, l.a.center), 60.);
            l.a.moved = psy::frame().tick;
            l.a.gravity = rot(inv(q), rot(a.q, a.gravity));
            l.a.q = q;
            l.a.center = c;
            return Ok(());
        }
        if t == key("material") {
            l.mat = Material {
                rho: f("density"),
                nu: f("viscosity"),
                drag: f("drag"),
                dissipation: f("dissipation"),
                cooling: f("cooling"),
                buoyancy: f("buoyancy"),
                spin: f("vorticity"),
                sigma: f("extinction"),
                absorption: v("absorption"),
                tint: v("tint"),
                scatter: f("scattering"),
                rough: f("roughness"),
                ior: f("ior"),
                glow: f("emission"),
            };
            return Ok(());
        }
        if t == key("setFlow") {
            let id = u("source");
            let s = l
                .sources
                .iter_mut()
                .find(|s| s.id == id)
                .ok_or(missing("source"))?;
            s.rate = f("flowM3s");
            return Ok(());
        }
        if t == key("boundary") {
            let face = u("face");
            let provider = u("provider");
            if provider > 2 && (a.solver != SHALLOW || a.open & (1 << face) == 0) {
                return Err(invalid("face", a.open));
            }
            if u("stamp") > psy::frame().tick {
                return Err(invalid("stamp", psy::frame().tick));
            }
            l.boundary = Boundary {
                face,
                height: f("height"),
                velocity: v("velocity"),
                provider,
                wind: v("wind"),
                stamp: u("stamp"),
            };
            return Ok(());
        }
        let id = u("id");
        let remove = u("remove") != 0;
        if t == key("collider") {
            let mut g = geometry(u("shape"))?;
            if !remove {
                if g.shape == 3 {
                    let body = psy::body(g.target).ok_or(missing("target"))?;
                    g.half = match body.shape {
                        psy::BOX => body.dimensions,
                        psy::SPHERE => [body.dimensions[0]; 3],
                        _ => return Err(invalid("shape", 2)),
                    };
                    g.shape = if body.shape == psy::BOX { 1 } else { 2 };
                }
                for k in 0..3 {
                    if a.shape[k] > 1 && 2. * g.half[k] < a.dx[k] {
                        return Err(invalid("half", k as u32));
                    }
                }
            }
            return insert(&mut l.colliders, Solid { id, geo: g }, remove, |x| {
                (0, x.id)
            });
        }
        if t == key("watch") {
            if a.solver < SHALLOW {
                return Err((5, key("solver"), SHALLOW));
            }
            let s = Sensor {
                id,
                geo: geometry(1)?,
                enter: f("enter"),
                exit: f("exit"),
                ..Default::default()
            };
            if s.enter <= s.exit {
                return Err(invalid("enter", 0));
            }
            return insert(&mut l.sensors, s, remove, |x| (0, x.id));
        }
        let start = u("start");
        let end = u("end");
        if end != 0 && end < start {
            return Err(invalid("end", start));
        }
        if t == key("field") {
            let axis = v("axis");
            if dot(axis, axis) < 1e-8 {
                return Err(invalid("axis", 0));
            }
            let item = Field {
                id,
                kind: u("kind"),
                oper: u("operation"),
                priority: u("priority"),
                start,
                end,
                axis: unit(axis),
                center: v("center"),
                half: v("half"),
                vector: v("vector"),
                k: f("strength"),
                fall: f("falloff"),
            };
            if !remove && item.kind == 9 && l.fields.iter().any(|x| x.kind == 9 && x.id != id) {
                return Err(capacity("kind", 1));
            }
            if item.kind >= 7 && item.kind <= 8 && a.solver >= SHALLOW {
                return Err((5, key("kind"), 6));
            }
            return insert(&mut l.fields, item, remove, |x| (x.priority, x.id));
        }
        let drain = t == key("drain");
        let mut item = Source {
            id,
            geo: geometry(u("shape"))?,
            drain: drain as u32,
            rate: f("flowM3s"),
            heat: f("heat"),
            concentration: f("concentration"),
            seed: u("seed"),
            start,
            end,
            ramp: u("rampTicks"),
            pulse: u("pulseTicks"),
            duty: f("duty"),
            supply: u("supply"),
            ..Default::default()
        };
        if item.supply != 0 && (drain || a.delay == 0) {
            return Err(invalid("supply", 0));
        }
        if !remove && a.delay != 0 && !drain && item.supply == 0 {
            return Err(invalid("supply", 1));
        }
        if !remove
            && a.delay != 0
            && l.sources
                .iter()
                .any(|s| s.id != 0 && s.id != id && s.supply != 0)
            && !drain
        {
            return Err(capacity("supply", 1));
        }
        if len(item.geo.velocity) > a.limit {
            return Err(invalid("velocity", a.limit as u32));
        }
        if let Some(old) = l.sources.iter().find(|x| x.id == id) {
            item.requested = old.requested;
            item.admitted = old.admitted;
            item.removed = old.removed;
            item.overflow = old.overflow;
        }
        insert(&mut l.sources, item, remove, |x| (0, x.id))
    }
    fn release(&mut self) -> Edit {
        let source = u("source");
        let destination = u("destination");
        let event = u("event");
        let stamp = u("stamp");
        let tick = psy::frame().tick;
        if event == 0 {
            return Err(invalid("event", 0));
        }
        let terms = ReleaseTerms {
            gate: u("gate"),
            requested: f("volume"),
            spill_allowed: u("spill"),
        };
        // Compare requested terms at public f32 precision. Different
        // requests can have identical outcomes after clipping to capacity.
        if let Some(slot) = self.sent.iter().position(|r| r.event == event) {
            let r = &mut self.sent[slot];
            if r.source != source
                || r.destination != destination
                || r.stamp != stamp
                || self.terms[slot] != terms
            {
                return Err((8, key("event"), event));
            }
            r.duplicates = r.duplicates.saturating_add(1);
            return Ok(());
        }
        if source == destination || stamp > tick {
            return Err(invalid("event", 0));
        }
        let slot = self
            .sent
            .iter()
            .position(|r| r.event == 0)
            .ok_or(capacity("event", self.sent.len()))?;
        let i = self.slot(source).ok_or(missing("source"))?;
        let j = self.slot(destination).ok_or(missing("destination"))?;
        let a = self.layer[i].a;
        let b = self.layer[j].a;
        if a.solver != SHALLOW || b.solver != SHALLOW || a.material != b.material {
            return Err((5, key("solver"), SHALLOW));
        }
        if a.interval != 1 || b.interval != 1 || a.mode == 1 || b.mode == 1 {
            return Err((5, key("interval"), 1));
        }
        let gate = terms.gate;
        if !self.layer[i].colliders.iter().any(|g| g.id == gate) {
            return Err(missing("gate"));
        }
        let mut available = 0.;
        let mut capacity = 0.;
        for c in &self.display[i].cell[..a.cells] {
            available += c.d as f64 * a.area() as f64
        }
        for c in &self.display[j].cell[..b.cells] {
            if c.solid == 0. {
                capacity += (b.size[1] - c.bed - c.d).max(0.) as f64 * b.area() as f64
            }
        }
        let requested = terms.requested as f64;
        let amt = if requested == 0. {
            available
        } else {
            requested.min(available)
        };
        let gain = amt.min(capacity);
        let debit = if terms.spill_allowed != 0 { amt } else { gain };
        for c in &mut self.display[i].cell[..a.cells] {
            c.d *= 1. - (debit / available.max(1e-12)) as f32
        }
        for c in &mut self.display[j].cell[..b.cells] {
            if c.solid == 0. {
                c.d += (b.size[1] - c.bed - c.d).max(0.) * (gain / capacity.max(1e-12)) as f32
            }
        }
        self.layer[i].ledger.transfer_out += debit;
        self.layer[j].ledger.transfer_in += gain;
        self.terms[slot] = terms;
        self.sent[slot] = Transfer {
            event,
            source,
            destination,
            stamp,
            tick,
            credited: gain as f32,
            debited: debit as f32,
            spill: (debit - gain) as f32,
            duplicates: 0,
        };
        insert(
            &mut self.layer[i].colliders,
            Solid {
                id: gate,
                ..Default::default()
            },
            true,
            |x| (0, x.id),
        )
    }
}
pub fn geometry(shape: u32) -> Result<Geom, Error> {
    let g = Geom {
        center: v("center"),
        offset: v("center"),
        half: v("half"),
        q: arg("rotation"),
        velocity: v("velocity"),
        target: u("target"),
        shape,
        missing: 0,
    };
    if !check_q(g.q) {
        return Err(invalid("rotation", 0));
    }
    if g.target != 0 && psy::pose(g.target).is_none() {
        return Err(missing("target"));
    }
    Ok(g)
}
fn insert<T: Copy + Default>(
    rows: &mut [T; INPUTS],
    x: T,
    remove: bool,
    k: impl Fn(T) -> (u32, u32),
) -> Edit {
    let id = k(x).1;
    if let Some(i) = rows.iter().position(|&p| k(p).1 == id) {
        for j in i + 1..INPUTS {
            rows[j - 1] = rows[j]
        }
        rows[INPUTS - 1] = T::default();
        if remove {
            return Ok(());
        }
    } else if remove {
        return Err(missing("id"));
    }
    if k(rows[INPUTS - 1]).1 != 0 {
        return Err(capacity("id", INPUTS));
    }
    let mut i = 0;
    while k(rows[i]).1 != 0 && k(rows[i]) < k(x) {
        i += 1
    }
    for j in (i + 1..INPUTS).rev() {
        rows[j] = rows[j - 1]
    }
    rows[i] = x;
    Ok(())
}
