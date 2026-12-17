//! Commands are validated against a local candidate, then committed atomically.
//! Static descriptors serve patching, inspection and transitions alike.
use super::*;
type Ack = Result<(), (u32, u32, u32)>;
const BAD: u32 = 2;
const MISSING: u32 = 3;
const FULL: u32 = 4;
const DUP: u32 = 5;
const TICK: u32 = 6;
const UNSUP: u32 = 7;
fn err(code: u32, s: &str, limit: u32) -> Ack {
    Err((code, key(s), limit))
}
const FLOAT: u32 = 0;
const VEC: u32 = 1;
const QUAT: u32 = 2;
const UINT: u32 = 3;
const INT: u32 = 4;
const BOOL: u32 = 5;
#[derive(Clone, Copy)]
pub struct Def {
    k: u32,
    r: usize,
    c: usize,
    t: u32,
    lo: f32,
    hi: f32,
}
const fn spec(name: &str, r: usize, c: usize, t: u32, lo: f32, hi: f32) -> Def {
    Def {
        k: key(name),
        r,
        c,
        t,
        lo,
        hi,
    }
}
const REGION_FIELDS: &[Def] = &[
    spec("density", 9, 0, FLOAT, 0., 4.),
    spec("extinction", 9, 1, FLOAT, 0., 1.),
    spec("wind", 4, 0, VEC, -120., 120.),
    spec("coverage", 8, 3, FLOAT, 0., 1.),
    spec("rain", 8, 0, FLOAT, 0., 1.),
    spec("snow", 8, 1, FLOAT, 0., 1.),
    spec("direct", 9, 2, FLOAT, 0., 4.),
    spec("ambient", 9, 3, FLOAT, 0., 4.),
    spec("hail", 8, 2, FLOAT, 0., 1.),
    spec("gust", 5, 0, VEC, -120., 120.),
    spec("turbulence", 5, 3, FLOAT, 0., 120.),
    spec("scale", 6, 0, FLOAT, 0.1, 100000.),
    spec("period", 4, 3, FLOAT, 0.05, 3600.),
    spec("center", 1, 0, VEC, -100000., 100000.),
    spec("radii", 2, 0, VEC, 0.001, 100000.),
    spec("shape", 0, 1, UINT, 1., 3.),
    spec("rotation", 3, 0, QUAT, -1., 1.),
    spec("priority", 0, 3, INT, -32768., 32767.),
    spec("fade", 1, 3, FLOAT, 0., 100000.),
];
const CLOUD_FIELDS: &[Def] = &[
    spec("center", 1, 0, VEC, -100000., 100000.),
    spec("extent", 2, 0, VEC, 0.001, 100000.),
    spec("shape", 0, 1, UINT, 1., 4.),
    spec("seed", 5, 1, UINT, 0., U24 as f32),
    spec("coverage", 1, 3, FLOAT, 0., 1.),
    spec("density", 2, 3, FLOAT, 0., 4.),
    spec("anvil", 3, 0, FLOAT, 0., 1.),
    spec("erosion", 3, 1, FLOAT, 0., 1.),
    spec("softness", 3, 2, FLOAT, 0., 1.),
    spec("deformation", 3, 3, FLOAT, 0., 1.),
    spec("drift", 4, 0, VEC, -120., 120.),
    spec("shadow", 4, 3, FLOAT, 0., 1.),
    spec("procedural", 5, 0, BOOL, 0., 1.),
    spec("layer", 0, 3, UINT, 1., 2.),
];
const SURFACE_FIELDS: &[Def] = &[
    spec("center", 0, 0, VEC, -100000., 100000.),
    spec("radii", 1, 0, VEC, 0.001, 100000.),
    spec("rotation", 2, 0, QUAT, -1., 1.),
    spec("wetness", 3, 0, FLOAT, 0., 1.),
    spec("standing", 3, 1, FLOAT, 0., 1.),
    spec("snowCover", 3, 2, FLOAT, 0., 1.),
    spec("shelter", 1, 3, BOOL, 0., 1.),
];
pub const FLOW: &[Def] = &[
    spec("axis", 7, 0, VEC, -1., 1.),
    spec("radius", 6, 3, FLOAT, 0.001, 100000.),
    spec("radial", 6, 1, FLOAT, -120., 120.),
    spec("swirl", 6, 2, FLOAT, -120., 120.),
    spec("falloff", 7, 3, FLOAT, 0.05, 20.),
];
pub const PRECIP: &[Def] = &[
    spec("size", 10, 0, VEC, 0.0001, 2.),
    spec("speed", 11, 0, VEC, 0.01, 200.),
    spec("response", 12, 0, VEC, 0., 4.),
    spec("impact", 10, 3, FLOAT, 0., 1.),
    spec("splash", 11, 3, FLOAT, 0., 1.),
];
pub const FIELDS: [&[Def]; 3] = [REGION_FIELDS, CLOUD_FIELDS, SURFACE_FIELDS];
impl Def {
    fn get(&self, r: &[Row]) -> Vec3 {
        if self.t == VEC {
            xyz(r[self.r])
        } else {
            [r[self.r][self.c], 0., 0.]
        }
    }
    fn write(&self, r: &mut [Row], v: Vec3) {
        if self.t == VEC {
            r[self.r][..3].copy_from_slice(&v)
        } else {
            r[self.r][self.c] = v[0]
        }
    }
    fn patch(&self, r: &mut [Row]) {
        let k = self.k;
        match self.t {
            QUAT => r[self.r] = read(k),
            VEC => self.write(r, read(k)),
            INT => r[self.r][self.c] = read::<i32>(k) as f32,
            UINT | BOOL => r[self.r][self.c] = read::<u32>(k) as f32,
            _ => r[self.r][self.c] = read(k),
        }
    }
    pub fn inspect(&self, r: &[Row]) {
        let k = self.k;
        let v = r[self.r][self.c];
        match self.t {
            QUAT => result(k, &r[self.r]),
            VEC => result(k, &xyz(r[self.r])),
            INT => result(k, &(v as i32)),
            UINT | BOOL => result(k, &(v as u32)),
            _ => result(k, &v),
        }
    }
}
fn profile(r: &mut [Row]) {
    r[10] = [0.025, 0.05, 0.04, 1.];
    r[11] = [8., 2., 12., 1.];
    r[12] = [0.8, 1., 0.35, 0.];
}
const ROT: Row = [0., 0., 0., 1.];
fn init(g: usize, r: &mut [Row], id: u32) {
    r.fill([0.; 4]);
    r[0][id_at(g)] = id as f32;
    match g {
        REGION => {
            r[0][1] = if id == 0 { 0. } else { 1. };
            r[2] = [50., 50., 50., 0.];
            r[3] = ROT;
            r[4][3] = 6.;
            r[6] = [50., 0., 0., 50.];
            r[7] = [0., 1., 0., 1.];
            r[9] = [1., 0., 1., 1.];
            profile(r);
        }
        CLOUD => {
            r[0][1] = 3.;
            r[0][3] = 1.;
            r[1][3] = 0.85;
            r[2] = [100., 40., 100., 1.];
            r[3] = [0., 0.25, 0.2, 0.1];
            r[4][3] = 0.55;
            r[5][1] = 9.;
        }
        _ => {
            r[1] = [50., 50., 50., 0.];
            r[2] = ROT
        }
    }
}
fn valid(g: usize, r: &[Row]) -> Ack {
    if g == REGION {
        if shortest(xyz(r[2])) < 0.001 {
            return err(BAD, "radii", 0);
        }
        let f = if r[0][1] == 2. {
            r[2][0]
        } else {
            shortest(xyz(r[2]))
        };
        if r[1][3] > f {
            return err(BAD, "fade", f as u32);
        }
    } else if g == CLOUD {
        if shortest(xyz(r[2])) < 0.001 {
            return err(BAD, "extent", 0);
        }
    } else if shortest(xyz(r[1])) < 0.001 {
        return err(BAD, "radii", 0);
    }
    Ok(())
}
fn order(g: usize, r: &[Row]) -> (i32, u32) {
    let priority = match g {
        REGION => r[0][3],
        EVENT => r[1][0],
        _ => 0.,
    };
    (priority as i32, r[0][id_at(g)] as u32)
}
const REBUILD: u32 = 2 | 4 | 8 | 64 | 128 | 4096;
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Tween {
    pub field: u32,
    g: u32,
    id: u32,
    start: u32,
    end: u32,
    switch: u32,
    ease: u32,
    from: Vec3,
    to: Vec3,
}
impl State {
    fn configure(&mut self) -> Ack {
        let center = vec3("center");
        let span = vec3("span");
        let fade = num("fade");
        let input = vec3("resolution");
        let n = input.map(|v| v as u32);
        let lanes = uint("lanes");
        let axis = vec3("windAxis");
        if n[0] * n[1] * n[2] > 256 || n.map(|v| v as f32) != input {
            return err(BAD, "resolution", 256);
        }
        if fade > shortest(span) * 0.5 {
            return err(BAD, "fade", (shortest(span) * 0.5) as u32);
        }
        for i in 0..3 {
            let lo = center[i] - span[i] * 0.5;
            let hi = center[i] + span[i] * 0.5;
            if hi > 1e5 || lo < -1e5 || hi - lo < 0.01 || fade > (hi - lo) * 0.5 {
                return err(BAD, "span", 100000);
            }
        }
        let l = length(axis);
        if lanes & 4 != 0 && l < 0.00001 {
            return err(BAD, "windAxis", 1);
        }
        let rev = self.revision;
        // Reconfiguring during a flash must withdraw the previous packet.
        let previous_count = self.light_count;
        *self = unsafe { core::mem::zeroed() };
        self.light_count = previous_count;
        self.revision = rev;
        self.initialized = 1;
        self.active = 1;
        self.p[0] = row(center, 0.);
        self.p[1] = row(span, uint("seed") as f32);
        self.p[5] = row(input, fade);
        self.requested = n;
        self.resolution = n;
        self.mask = lanes;
        self.axis = if l > 0. { scale(axis, 1. / l) } else { [0.; 3] };
        self.n[0] = 1;
        init(REGION, &mut self.p[12..25], 0);
        self.p[14][3] = self.feature(0, 0) as f32;
        self.effects()
    }
    fn effects(&mut self) -> Ack {
        self.p[3] = [
            uint("effects") as f32,
            num("flashGain"),
            self.p[3][2],
            uint("layers") as f32,
        ];
        Ok(())
    }
    fn delete(&mut self, g: usize, i: usize) {
        let len = self.n[g] as usize;
        self.p.copy_within(at(g, i + 1)..at(g, len), at(g, i));
        self.p[at(g, len - 1)..at(g, len)].fill([0.; 4]);
        self.n[g] -= 1;
    }
    fn insert(&mut self, g: usize, r: &[Row]) {
        let len = self.n[g] as usize;
        let ord = order(g, r);
        let mut i = if g == REGION { 1 } else { 0 };
        while i < len && order(g, &self.p[at(g, i)..]) < ord {
            i += 1
        }
        let start = at(g, i);
        self.p.copy_within(start..at(g, len), at(g, i + 1));
        self.p[start..at(g, i + 1)].copy_from_slice(r);
        self.n[g] += 1;
    }
    pub fn cancel(&mut self, g: usize, id: u32, mask: u32) {
        for t in &mut self.transitions {
            if t.id == id && t.g == g as u32 && t.field & mask != 0 {
                *t = Tween::default()
            }
        }
    }
    fn remove(&mut self, g: usize) -> Ack {
        let k = uint("id");
        let Some(i) = self.find(g, k) else {
            return err(MISSING, "id", k);
        };
        self.delete(g, i);
        self.cancel(g, k, u32::MAX);
        self.detach(g, k);
        Ok(())
    }
    // Geometry ramps may overlap. Test the most restrictive combination of
    // moving radii, discrete shapes and fade endpoints without advancing time.
    fn path_valid(&self, g: usize, k: u32, selected: u32, r: &[Row]) -> Ack {
        valid(g, r)?;
        if g != REGION {
            return Ok(());
        }
        let mut only_sphere = r[0][1] == 2.;
        let mut fade = r[1][3];
        let mut radii = xyz(r[2]);
        for t in &self.transitions {
            if t.id != k || t.g != 0 || t.field & selected != 0 {
                continue;
            }
            match t.field {
                16384 => {
                    for i in 0..3 {
                        radii[i] = radii[i].min(t.to[i])
                    }
                }
                32768 => only_sphere &= t.to[0] == 2.,
                262144 => fade = fade.max(t.to[0]),
                _ => {}
            }
        }
        let bound = if only_sphere {
            radii[0]
        } else {
            shortest(radii)
        };
        if fade > bound {
            return err(BAD, "fade", bound as u32);
        }
        Ok(())
    }
    fn patch(&mut self, g: usize) -> Ack {
        let k = uint("id");
        let m = uint("mask");
        let clear = if g == REGION { uint("clear") } else { 0 };
        if (k == 0 && m > 8191) || m & clear != 0 {
            return err(BAD, "mask", 8191);
        }
        if self.controlled(g, k) & m != 0 {
            return err(BAD, "target", self.controlled(g, k));
        }
        let prev = self.find(g, k);
        if prev.is_none() && clear != 0 {
            return err(MISSING, "id", k);
        }
        if prev.is_none() && self.n[g] as usize >= CAP + (g == REGION) as usize {
            return err(FULL, "id", CAP as u32);
        }
        let mut candidate = [[0.; 4]; 13];
        let r = &mut candidate[..STRIDE[g]];
        if let Some(i) = prev {
            r.copy_from_slice(&self.p[at(g, i)..at(g, i + 1)])
        } else {
            init(g, r, k)
        }
        let mut changed = 0;
        for (i, d) in FIELDS[g].iter().enumerate() {
            let bit = 1u32 << i;
            if bit & m != 0 {
                let before = r[d.r];
                d.patch(r);
                if r[d.r] != before {
                    changed |= bit
                }
            }
        }
        if g == REGION {
            r[0][2] = ((((r[0][2] as u32) | m) & 8191) & !clear) as f32;
            r[2][3] = self.feature(k, 0) as f32;
            if clear != 0 {
                let mut base = [[0.; 4]; 13];
                init(REGION, &mut base, k);
                for (i, d) in REGION_FIELDS.iter().enumerate() {
                    if clear & (1 << i) != 0 {
                        d.write(r, d.get(&base))
                    }
                }
            }
        }
        self.path_valid(g, k, m, r)?;
        if g == CLOUD {
            r[0][2] = self.feature(k, r[5][1] as u32) as f32;
            if m & 1 != 0 || prev.is_none() {
                r[5][3] = psy::frame().tick as f32
            }
            if prev.is_none() || changed & REBUILD != 0 {
                self.rebuilds += 1;
                r[5][2] += 1.;
            }
        }
        self.cancel(g, k, m | clear);
        if k == 0 {
            self.p[12..25].copy_from_slice(r)
        } else {
            if let Some(i) = prev {
                self.delete(g, i)
            }
            self.insert(g, r)
        }
        Ok(())
    }
    fn profile(&mut self, is_flow: bool) -> Ack {
        let k = uint("id");
        let Some(i) = self.find(REGION, k) else {
            return err(MISSING, "id", k);
        };
        let b = at(REGION, i);
        let mut r = [[0.; 4]; 13];
        r.copy_from_slice(&self.p[b..b + 13]);
        for f in if is_flow { FLOW } else { PRECIP } {
            f.patch(&mut r)
        }
        if is_flow {
            let a = xyz(r[7]);
            let l = length(a);
            if l < 0.00001 {
                return err(BAD, "axis", 1);
            }
            if r[6][3] < 0.001 {
                return err(BAD, "radius", 0);
            }
            r[7] = row(scale(a, 1. / l), r[7][3]);
        } else {
            r[12][3] = 1.
        }
        self.p[b..b + 13].copy_from_slice(&r);
        Ok(())
    }
    fn transition(&mut self) -> Ack {
        let k = uint("id");
        let g = uint("cloud") as usize;
        let Some(i) = self.find(g, k) else {
            return err(MISSING, "id", k);
        };
        let f = uint("field");
        if self.controlled(g, k) & f != 0 {
            return err(BAD, "target", self.controlled(g, k));
        }
        let idx = f.trailing_zeros() as usize;
        if !f.is_power_of_two() || idx >= FIELDS[g].len() || (k == 0 && f > 4096) {
            return err(UNSUP, "field", f);
        }
        let d = FIELDS[g][idx];
        if d.t == QUAT {
            return err(UNSUP, "rotation", 4);
        }
        let target = vec3("value");
        let dim = if d.t == VEC { 3 } else { 1 };
        if target[..dim]
            .iter()
            .any(|&v| v < d.lo || v > d.hi || (d.t >= UINT && v != (v as i32) as f32))
        {
            return Err((BAD, d.k, d.hi as u32));
        }
        let now = psy::frame().tick;
        let end = now.saturating_add(uint("duration"));
        let switch = uint("switchTick");
        if end > U24 || (switch != 0 && (switch < now || switch > end || d.t < UINT)) {
            return err(TICK, "switchTick", end);
        }
        let b = at(g, i);
        let stride = STRIDE[g];
        let mut trial = [[0.; 4]; 13];
        trial[..stride].copy_from_slice(&self.p[b..b + stride]);
        d.write(&mut trial, target);
        self.path_valid(g, k, f, &trial)?;
        // A pending ramp of the same field is sampled at the interruption
        // tick before replacement. New ramps start from the committed value.
        let mut from = d.get(&self.p[b..]);
        let mut slot = None;
        for (j, t) in self.transitions.iter().enumerate() {
            if t.field == f && t.g == g as u32 && t.id == k {
                from = t.value(now);
                slot = Some(j);
                break;
            }
            if t.field == 0 || t.end < now {
                slot = Some(j)
            }
        }
        let Some(slot) = slot else {
            return err(FULL, "duration", CAP as u32);
        };
        let switch = if d.t < UINT {
            0
        } else if switch == 0 {
            end
        } else {
            switch
        };
        self.transitions[slot] = Tween {
            field: f,
            g: g as u32,
            id: k,
            start: now,
            end,
            switch,
            ease: uint("easing"),
            from,
            to: target,
        };
        Ok(())
    }
    pub fn advance(&mut self, tick: u32) {
        let mut anchored = 0u32;
        for j in 0..CAP {
            let t = self.transitions[j];
            if t.field == 0 {
                continue;
            }
            let g = t.g as usize;
            if let Some(i) = self.find(g, t.id) {
                let b = at(g, i);
                let d = FIELDS[g][t.field.trailing_zeros() as usize];
                let r = &mut self.p[b..b + STRIDE[g]];
                let value = t.value(tick);
                if g == CLOUD {
                    if t.field & REBUILD != 0 && d.get(r) != value {
                        r[5][2] += 1.;
                        self.rebuilds += 1;
                    }
                    if t.field == 1 {
                        anchored |= 1 << i
                    }
                } else if t.field <= 4096 {
                    r[0][2] = (r[0][2] as u32 | t.field) as f32
                }
                d.write(r, value);
                if g == CLOUD && t.field == 8 {
                    self.p[b][2] = self.feature(t.id, value[0] as u32) as f32;
                }
                if g == REGION && t.field == 131072 {
                    let mut tmp = [[0.; 4]; 13];
                    tmp.copy_from_slice(&self.p[b..b + 13]);
                    self.delete(g, i);
                    self.insert(g, &tmp);
                }
                self.dirty = 1;
            }
            if tick >= t.end {
                self.transitions[j] = Tween::default();
            }
        }
        for j in 0..self.n[CLOUD] as usize {
            let b = at(CLOUD, j);
            let drift = xyz(self.p[b + 4]);
            if self.controlled(CLOUD, self.p[b][0] as u32) == 0
                && anchored & (1 << j) == 0
                && drift != [0.; 3]
                && tick as f32 != self.p[b + 5][3]
            {
                let x = add(xyz(self.p[b + 1]), scale(drift, 1. / 60.));
                self.p[b + 1] = row(x, self.p[b + 1][3]);
                self.dirty = 1;
            }
        }
    }
    fn strike(&mut self) -> Ack {
        let k = uint("id");
        if self.find(EVENT, k).is_some() {
            return err(DUP, "id", k);
        }
        let t = psy::frame().tick;
        let start = uint("startTick");
        let start = if start == 0 { t } else { start };
        if start < t || start > U24 {
            return err(TICK, "startTick", t);
        }
        let point = vec3("point");
        let lumens = num("lightLumens");
        if lumens > 0. && point.iter().any(|x| x.abs() > 10000.) {
            return err(BAD, "point", 10000);
        }
        let distance = length(sub(vec3("listener"), point));
        let thunder = start.saturating_add((distance * 60. / num("speed") + 0.5) as u32);
        if thunder > U24 {
            return err(TICK, "listener", U24);
        }
        let seed = uint("seed");
        let base = self.feature(k, seed);
        let event_id = |tag: u32| ((hash(base ^ tag) & U24).max(1)) as f32;
        let mut r = [[0.; 4]; 5];
        r[0] = row(point, k as f32);
        r[1] = [start as f32, seed as f32, num("height"), 0.];
        r[2] = [
            num("intensity"),
            uint("attack") as f32,
            uint("decay") as f32,
            thunder as f32,
        ];
        r[3] = [event_id(0), event_id(8), event_id(9), uint("cue") as f32];
        r[4] = [base as f32, lumens, num("lightRadius"), 0.];
        if self.n[EVENT] as usize == CAP {
            let expire = (0..CAP).find(|&i| {
                let b = at(EVENT, i);
                let [_, a, d, th] = self.p[b + 2];
                (self.p[b + 1][0] + a + d).max(th) < t as f32
            });
            if let Some(i) = expire {
                self.delete(EVENT, i)
            } else {
                return err(FULL, "id", CAP as u32);
            }
        }
        self.insert(EVENT, &r);
        Ok(())
    }
    pub fn update_strikes(&mut self, tick: u32) {
        for j in 0..self.n[EVENT] as usize {
            let b = at(EVENT, j);
            let elapsed = tick as f32 - self.p[b + 1][0];
            let [v, a, d, _] = self.p[b + 2];
            let env = if elapsed < 0. {
                0.
            } else if elapsed < a {
                smooth(elapsed / a)
            } else {
                1. - smooth((elapsed - a) / d)
            };
            self.p[b + 1][3] = env * v * self.p[3][1] * self.active as f32;
        }
    }
    pub fn command(&mut self, token: u32) -> Ack {
        if token == key("configure") {
            return self.configure();
        }
        if self.initialized == 0 {
            return err(1, "configure", 0);
        }
        if token == key("attach") {
            return self.attach();
        }
        if token == key("enabled") {
            self.active = uint("active");
            return Ok(());
        }
        if token == key("effects") {
            return self.effects();
        }
        if token == key("setRegion") {
            return self.patch(REGION);
        }
        if token == key("setCloud") {
            return self.patch(CLOUD);
        }
        if token == key("setSurface") {
            return self.patch(SURFACE);
        }
        if token == key("removeRegion") {
            return self.remove(REGION);
        }
        if token == key("removeCloud") {
            return self.remove(CLOUD);
        }
        if token == key("removeSurface") {
            return self.remove(SURFACE);
        }
        if token == key("setFlow") {
            return self.profile(true);
        }
        if token == key("setPrecip") {
            return self.profile(false);
        }
        if token == key("transition") {
            return self.transition();
        }
        if token == key("strike") {
            return self.strike();
        }
        err(UNSUP, "method", 0)
    }
}
impl Tween {
    fn value(&self, tick: u32) -> Vec3 {
        if self.switch != 0 {
            return if tick >= self.switch {
                self.to
            } else {
                self.from
            };
        }
        if tick >= self.end {
            return self.to;
        }
        let f = (tick - self.start) as f32 / (self.end - self.start) as f32;
        add(
            self.from,
            scale(
                sub(self.to, self.from),
                if self.ease != 0 { smooth(f) } else { f },
            ),
        )
    }
}
