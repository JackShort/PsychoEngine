// XPBD on an indexed triangle mesh. No constraint stencils depend on a
// rectangular grid. The two sides of each seam are separate at all times.
use crate::{Config, Metrics, collision, indexed::*, key, math::*, psy, records::*};

#[derive(Default, Copy, Clone)]
struct Link {
    a: usize,
    b: usize,
    l: f32,
    alpha: f32,
    axis: usize,
    lambda: f32,
}
#[derive(Default, Copy, Clone)]
struct Bend {
    a: usize,
    b: usize,
    c: usize,
    d: usize,
    h: f32,
    alpha: f32,
    lambda: f32,
}
#[derive(Default, Copy, Clone)]
struct Pin {
    index: usize,
    goal: V,
    normal: V,
    point: V,
    multiplier: V,
    strength: f32,
    gain: f32,
}
pub struct Work {
    pub x: [V; VERTS],
    pub inverse: [f32; VERTS],
    pub materials: [[f32; 4]; VERTS],
    loads: [V; VERTS],
    mount: [V; VERTS],
    pin: [Pin; VERTS],
    drive_nodes: [usize; VERTS],
    drive_count: usize,
    links: [Link; 256],
    folds: [Bend; 224],
    lambda: [V; 64],
    center: [V; 16],
    pub around: [[u32; 3]; VERTS],
    pub collisions: collision::World,
}
static mut WORK: Work = unsafe { core::mem::zeroed() };

#[inline(always)]
fn unit(x: V) -> V {
    x * (1. / x.len().max(1e-8))
}

pub fn authorized(owner: u32, id: u32) -> bool {
    let mut permit = 0u32;
    (owner == id || psy::get(id, key("ReactionBody"), key("accept"), &mut permit) && permit != 0)
        && psy::body(id).is_some_and(|b| {
            b.kind == psy::DYNAMIC && b.flags & (psy::ENABLED | psy::SENSOR) == psy::ENABLED
        })
}

fn deliver(owner: u32, id: u32, f: V, t: V, dt: f32) -> bool {
    if !authorized(owner, id) {
        return false;
    }
    psy::impulse(id, (f * dt).xyz());
    psy::angular_impulse(id, (t * dt).xyz());
    true
}

// Deterministic grain override in degrees. Fold into [-pi/2,pi/2] before
// evaluating sine and cosine polynomials. Warp is perpendicular to weft.
fn grain(degrees: f32) -> [f32; 2] {
    let a = if degrees > 270. {
        degrees - 360.
    } else if degrees > 90. {
        degrees - 180.
    } else {
        degrees
    };
    let x = a * 0.01745329252;
    let q = x * x;
    [
        1. - q * (0.5 - q * (1. / 24. - q * (1. / 720. - q / 40320.))),
        x * (1. - q * (1. / 6. - q * (1. / 120. - q * (1. / 5040. - q / 362880.)))),
    ]
}

fn height(a: V, b: V, c: V, d: V) -> f32 {
    unit((b - a).cross(c - a)).dot(d - a)
}

// Nonzero IDs address vertex regions or named links. Hinge indices are
// independent of link order. Match the shared edge in either orientation.
// Data::validate already checked all endpoints against the 96-vertex limit.
#[inline(never)]
fn bend_mask(d: &Data, region: u32) -> [u32; 7] {
    let (s, t) = (&d.surface, &d.textile);
    let mut selected = [0u32; 7];
    let mut adjacent = [[0u32; 3]; VERTS];
    for k in 0..s.edges as usize {
        if t.edge_group[k] == region {
            let a = s.links[2 * k] as usize;
            let b = s.links[2 * k + 1] as usize;
            adjacent[a][b / 32] |= 1 << (b % 32);
            adjacent[b][a / 32] |= 1 << (a % 32);
        }
    }
    for k in 0..s.bends as usize {
        let a = s.hinges[4 * k] as usize;
        let b = s.hinges[4 * k + 1] as usize;
        if (t.region[a] == region && t.region[b] == region)
            || (adjacent[a][b / 32] & (1 << (b % 32))) != 0
        {
            selected[k / 32] |= 1 << (k % 32);
        }
    }
    selected
}

#[inline]
fn link_target(d: &Data, region: u32, k: usize, a: usize, b: usize) -> bool {
    let t = &d.textile;
    region == 0 || t.edge_group[k] == region || (t.region[a] == region && t.region[b] == region)
}

// Keep the prepared shape, wire types and 16-entry overwrite order. A
// selection with no physical target must not consume an override slot.
pub(crate) fn material_target(d: &Data, region: u32, property: u32) -> bool {
    let s = &d.surface;
    match property {
        1..=4 => region == 0 || d.textile.region[..s.vertices as usize].contains(&region),
        5..=7 | 9 => (0..s.edges as usize).any(|k| {
            link_target(
                d,
                region,
                k,
                s.links[2 * k] as usize,
                s.links[2 * k + 1] as usize,
            )
        }),
        8 if region == 0 => s.bends != 0,
        8 => bend_mask(d, region).iter().any(|&word| word != 0),
        _ => false,
    }
}
impl Work {
    fn material(&mut self, p: &mut Sheet, d: &Data, h2: f32) -> Result<(), i32> {
        let s = &d.surface;
        let t = &d.textile;
        let n = p.n as usize;
        self.materials[..n].copy_from_slice(&t.fabric[..n]);
        p.masses.fill(0.);
        // Edits are an ordered prefix. Resolve it once per sheet and apply
        // overwrites in authored order, skipping the vertex pass when empty.
        let end = p
            .edits
            .iter()
            .position(|m| m.property == 0)
            .unwrap_or(p.edits.len());
        let edits = &p.edits[..end];
        let mut bend = t.bend;
        let mut link_edits = [Edit::default(); 16];
        let mut count = 0;
        for m in edits {
            if m.property <= 4 {
                for i in 0..n {
                    if m.region == 0 || m.region == t.region[i] {
                        self.materials[i][m.property as usize - 1] = m.value;
                    }
                }
            } else if m.property == 8 {
                if m.region == 0 {
                    bend[..s.bends as usize].fill(m.value);
                } else {
                    for (word, mut set) in bend_mask(d, m.region).into_iter().enumerate() {
                        while set != 0 {
                            bend[32 * word + set.trailing_zeros() as usize] = m.value;
                            set &= set - 1;
                        }
                    }
                }
            } else {
                // Only directional stretch and grain can affect a link.
                link_edits[count] = *m;
                count += 1;
            }
        }
        for j in 0..s.triangles as usize {
            let a = s.faces[3 * j] as usize;
            let b = s.faces[3 * j + 1] as usize;
            let c = s.faces[3 * j + 2] as usize;
            let x = V::from(s.rest[a]);
            let portion = (V::from(s.rest[b]) - x).cross(V::from(s.rest[c]) - x).len() * (1. / 6.);
            if portion < 1e-10 {
                return Err(54);
            }
            p.masses[a] += portion * self.materials[a][0];
            p.masses[b] += portion * self.materials[b][0];
            p.masses[c] += portion * self.materials[c][0];
            if s.self_contact != 0 {
                for u in [a, b, c] {
                    for v in [a, b, c] {
                        self.around[u][v / 32] |= 1 << (v & 31);
                    }
                }
            }
        }
        for i in 0..n {
            let m = p.masses[i];
            if m < 1e-10 {
                return Err(54);
            }
            p.stats.mass += m;
            self.inverse[i] = 1. / m;
        }
        let directional = &link_edits[..count];
        for k in 0..s.edges as usize {
            let a = s.links[2 * k] as usize;
            let b = s.links[2 * k + 1] as usize;
            let [u, v] = s.directions[k];
            let mut g = t.grain[k];
            let mut comp = t.compliance[k];
            for m in directional {
                if link_target(d, m.region, k, a, b) {
                    if m.property == 9 {
                        g = grain(m.value);
                    }
                    if (5..=7).contains(&m.property) {
                        comp[m.property as usize - 5] = m.value;
                    }
                }
            }
            if !(0.0..=25.).contains(&comp[0])
                || !(0.0..=25.).contains(&comp[1])
                || !(0.0..=25.).contains(&comp[2])
            {
                return Err(44);
            }
            let x = u * g[0] + v * g[1];
            let x2 = (x * x).min(1.);
            let y2 = 1. - x2;
            let l = (V::from(s.rest[a]) - V::from(s.rest[b])).len();
            if l < 1e-7 {
                return Err(54);
            }
            self.links[k] = Link {
                a,
                b,
                l,
                lambda: 0.,
                axis: if x2 > 0.8 {
                    0
                } else if x2 < 0.2 {
                    1
                } else {
                    2
                },
                alpha: (x2 * x2 * comp[0] + y2 * y2 * comp[1] + 2. * x2 * y2 * comp[2]) / h2,
            };
        }
        for k in 0..s.bends as usize {
            let a = s.hinges[4 * k] as usize;
            let b = s.hinges[4 * k + 1] as usize;
            let c = s.hinges[4 * k + 2] as usize;
            let e = s.hinges[4 * k + 3] as usize;
            let alpha = bend[k];
            if !(0.0..=25.).contains(&alpha) {
                return Err(44);
            }
            self.folds[k] = Bend {
                a,
                b,
                c,
                d: e,
                alpha: alpha / h2,
                lambda: 0.,
                h: height(
                    V::from(s.rest[a]),
                    V::from(s.rest[b]),
                    V::from(s.rest[c]),
                    V::from(s.rest[e]),
                ),
            };
        }
        Ok(())
    }
    fn pins(
        &mut self,
        p: &mut Sheet,
        d: &Data,
        h2: f32,
        shift: V,
        reset: bool,
        frame: psy::Frame,
    ) -> Result<(), i32> {
        let a = &d.anchors;
        let origin = p.origin;
        p.pinned.fill(0);
        let mut rotations = [[0.; 4]; 16];
        let mut bones = [psy::BonePose::default(); 16];
        for k in 0..p.mounts as usize {
            let g = &mut p.bind[k];
            let pose = psy::pose(g.body).ok_or(55)?;
            self.center[k] = V::from(pose.translation) - origin;
            rotations[k] = pose.rotation;
            if g.space >= 2 && g.attached != 0 {
                let sample = crate::rig::sample(a, k, g.body, g.space)?;
                if sample.tick != frame.tick || sample.previous_tick != frame.tick.saturating_sub(1)
                {
                    return Err(79);
                }
                crate::rig::record(p.owner, a, k, g.body, g.space, sample);
                bones[k] = sample;
            }
            if g.queued != 0
                && !reset
                && g.attached != 0
                && !deliver(p.owner, g.body, g.reaction, g.torque, g.scale * frame.dt)
            {
                return Err(56);
            }
            g.queued = 0;
            g.count = 0;
            g.submitted = 0;
            g.error = 0.;
            g.application = ZERO;
            g.reaction = ZERO;
            g.torque = ZERO;
        }
        for i in 0..p.n as usize {
            let index = a.slots[i] as usize;
            if index == 0 {
                continue;
            }
            let k = index - 1;
            let group = p.bind[k];
            let strength = group.strength * a.weight[i];
            if group.attached == 0 || strength < 1e-6 {
                continue;
            }
            let pin = &mut self.pin[i];
            let offset = if group.relocated != 0 {
                group.point
            } else {
                ZERO
            };
            let local = V::from(a.local[i]) + offset;
            let normal = V::from(a.normal[i]);
            let (point, n) = if group.space == 1 {
                (local - origin - p.rebase, normal)
            } else if group.space >= 2 {
                let transform = &bones[k].current;
                (
                    crate::rig::point(transform, local) - origin,
                    crate::rig::normal(transform, normal),
                )
            } else {
                (
                    self.center[k] + local.rotate(rotations[k]),
                    normal.rotate(rotations[k]),
                )
            };
            pin.index = index;
            pin.point = point;
            pin.strength = strength;
            pin.normal = unit(n);
            if reset {
                p.target[i] = point;
            } else if group.space >= 2 && group.relocated == 0 {
                // The host synchronizes previous poses on explicit snaps.
                p.target[i] = crate::rig::point(&bones[k].previous, local) - origin;
            } else {
                p.target[i] += shift;
            }
            pin.gain = group.compliance / h2 + self.inverse[i] * (1. - strength) / strength;
            if group.mode == 0 && pin.gain < 1e-6 {
                self.inverse[i] = 0.;
                p.pinned[i] = 1;
                p.m.fixed += 1;
                if reset {
                    p.x[i] = point;
                }
            } else {
                // Compact the active drives in the exact public node order.
                self.drive_nodes[self.drive_count] = i;
                self.drive_count += 1;
            }
        }
        Ok(())
    }
    fn air(&mut self, p: &mut Sheet, d: &Data, c: &Config, frame: psy::Frame) {
        let s = &d.surface;
        let n = s.triangles as usize;
        let mut points = [[0.; 3]; 160];
        let mut weather = [psy::Weather::default(); 160];
        let spatial = c.climate != ZERO || c.advection > 0.;
        let baseline = c.wind.limit(48.);
        if spatial {
            for j in 0..n {
                let a = s.faces[j * 3] as usize;
                let b = s.faces[j * 3 + 1] as usize;
                let e = s.faces[j * 3 + 2] as usize;
                points[j] = (p.origin + (p.x[a] + p.x[b] + p.x[e]) * (1. / 3.)).xyz();
            }
            psy::weather(&points[..n], &mut weather[..n]);
            p.stats.samples = n as u32;
        }
        for i in 0..p.n as usize {
            self.loads[i] = V::from(frame.gravity) * p.masses[i];
        }
        let m = &mut p.m;
        for j in 0..n {
            let a = s.faces[j * 3] as usize;
            let b = s.faces[j * 3 + 1] as usize;
            let e = s.faces[j * 3 + 2] as usize;
            let (raw, wind) = if spatial {
                let w = &weather[j];
                let raw = c.wind + c.climate * w.wind + V::from(w.volume_velocity) * c.advection;
                (raw, raw.limit(48.))
            } else {
                (c.wind, baseline)
            };
            let rel = wind - (p.v[a] + p.v[b] + p.v[e]) * (1. / 3.);
            let cross = (p.x[b] - p.x[a]).cross(p.x[e] - p.x[a]);
            let magnitude = cross.len();
            let n = cross * (1. / magnitude.max(1e-9));
            let area = magnitude * 0.5;
            let rho = (self.materials[a][0] + self.materials[b][0] + self.materials[e][0]) / 3.;
            let vn = rel.dot(n);
            let tang = rel - n * vn;
            let vt = tang.len();
            let k = 0.6125 * c.pressure * vn.abs();
            let skin = 0.6125 * c.skin * vt;
            let normal = vn * k / (1. + frame.dt * k / rho);
            let slide = skin / (1. + frame.dt * skin / rho);
            // Lift points perpendicular to relative flow. Flipping winding
            // leaves the pressure and lift vectors unchanged.
            let mut force = n * normal + tang * slide;
            if s.lift != 0. {
                let airfoil = unit(n * rel.sq() - rel * vn);
                let lift = 0.6125 * s.lift * vn * vt;
                force += airfoil * lift;
            }
            let force = force * area;
            let share = force * (1. / 3.);
            self.loads[a] += share;
            self.loads[b] += share;
            self.loads[e] += share;
            if spatial {
                m.wind += wind * area;
                m.requested += raw * area;
                m.clipped |= u32::from(raw.sq() > 2304.);
            }
            m.air += force;
            m.area += area;
            m.pascals += normal.abs() * area;
        }
        let inv = 1. / m.area.max(1e-9);
        if spatial {
            m.wind = m.wind * inv;
            m.requested = m.requested * inv;
        } else {
            m.wind = baseline;
            m.requested = c.wind;
            m.clipped = u32::from(c.wind.sq() > 2304.);
        }
        m.pascals *= inv;
    }

    #[inline(always)]
    fn add(&mut self, i: usize, force: V) {
        if self.inverse[i] == 0. {
            self.mount[i] += force;
        } else {
            self.x[i] += force * self.inverse[i];
        }
    }
    fn lengths(&mut self, n: usize, reverse: bool) {
        for j in 0..n {
            let k = if reverse { n - 1 - j } else { j };
            let Link {
                a,
                b,
                l,
                alpha,
                lambda,
                ..
            } = self.links[k];
            let sum = self.inverse[a] + self.inverse[b];
            if sum == 0. {
                continue;
            }
            let d = self.x[b] - self.x[a];
            let dist = d.len().max(1e-7);
            let delta = (l - dist - alpha * lambda) / (sum + alpha);
            self.links[k].lambda += delta;
            let force = d * (delta / dist);
            self.add(a, force * (-1.));
            self.add(b, force);
        }
    }
    fn bend(&mut self, n: usize, reverse: bool) {
        // Signed distance of the opposite vertex to the first triangle.
        // Gradients include all four vertices so a rigid body transform
        // cannot inject an artificial bending force or moment.
        for j in 0..n {
            let k = if reverse { n - 1 - j } else { j };
            let Bend {
                a,
                b,
                c,
                d,
                h,
                alpha,
                lambda,
            } = self.folds[k];
            let e = self.x[b] - self.x[a];
            let q = self.x[c] - self.x[a];
            let r = self.x[d] - self.x[a];
            let e2 = e.sq();
            if e2 < 1e-12 {
                continue;
            }
            let cross = e.cross(q);
            let l = cross.len();
            if l < 1e-9 {
                continue;
            }
            let normal = cross * (1. / l);
            let wc = (e.cross(r).dot(cross) / (l * l)).clamp(-8., 8.);
            let wb = ((e.dot(r) - wc * e.dot(q)) / e2).clamp(-8., 8.);
            let wa = 1. - wc - wb;
            let sum = self.inverse[d]
                + self.inverse[a] * wa * wa
                + self.inverse[b] * wb * wb
                + self.inverse[c] * wc * wc;
            if sum < 1e-9 {
                continue;
            }
            let dl = (h - normal.dot(r) - alpha * lambda) / (sum + alpha);
            self.folds[k].lambda += dl;
            let force = normal * dl;
            self.add(a, force * (-wa));
            self.add(b, force * (-wb));
            self.add(c, force * (-wc));
            self.add(d, force);
        }
    }
    fn stitches(&mut self, p: &mut Sheet, d: &Data, h2: f32) {
        for k in 0..p.seams as usize {
            let s = &mut p.weld[k];
            if s.cause != 0 {
                continue;
            }
            let i = s.a as usize;
            let j = s.b as usize;
            let sum = self.inverse[i] + self.inverse[j];
            if sum <= 0. {
                continue;
            }
            let alpha = d.stitches.compliance[k] / h2;
            let dl = (self.x[i] - self.x[j] - self.lambda[k] * alpha) * (1. / (sum + alpha));
            self.lambda[k] += dl;
            s.tension = s.tension.max(self.lambda[k].len() / h2);
            self.add(i, dl * (-1.));
            self.add(j, dl);
        }
    }
    fn drives(&mut self, p: &mut Sheet, d: &Data) {
        for j in 0..self.drive_count {
            let i = self.drive_nodes[j];
            let pin = &mut self.pin[i];
            let k = pin.index - 1;
            let g = &p.bind[k];
            let rel = pin.goal - self.x[i];
            let correction = match g.mode {
                1 | 4 => {
                    let l = rel.len();
                    if l <= g.distance {
                        continue;
                    }
                    rel * (1. - g.distance / l)
                }
                3 => {
                    let radius = d.anchors.params[k][2];
                    let center = pin.goal - pin.normal * (d.anchors.params[k][3] + radius);
                    let diff = self.x[i] - center;
                    let len = diff.len();
                    if len >= radius {
                        continue;
                    }
                    if len < 1e-7 {
                        pin.normal * radius
                    } else {
                        diff * (radius / len - 1.)
                    }
                }
                _ => rel,
            };
            let gain = pin.gain;
            let dl = (correction - pin.multiplier * gain) * (1. / (self.inverse[i] + gain));
            pin.multiplier += dl;
            self.x[i] += dl * self.inverse[i];
            self.mount[i] -= dl;
        }
    }

    fn integrate(
        &mut self,
        p: &mut Sheet,
        d: &Data,
        c: &Config,
        frame: psy::Frame,
        phase: u32,
        h: f32,
        h2: f32,
    ) -> Result<(), i32> {
        let n = p.n as usize;
        let f = (phase + 1) as f32 / p.substeps as f32;
        self.mount.fill(ZERO);
        if phase > 0 {
            self.lambda.fill(ZERO);
            for e in &mut self.links[..d.surface.edges as usize] {
                e.lambda = 0.;
            }
            for e in &mut self.folds[..d.surface.bends as usize] {
                e.lambda = 0.;
            }
        }
        for i in 0..n {
            let bind = &mut self.pin[i];
            if bind.index != 0 {
                bind.goal = p.target[i] + (bind.point - p.target[i]) * f;
                bind.multiplier = ZERO;
            }
            if self.inverse[i] == 0. {
                self.x[i] = bind.goal;
            } else {
                let decay = 1. / (1. + h * self.materials[i][3]);
                let delta = p.v[i] * (h * decay) + self.loads[i] * (h2 * self.inverse[i]);
                if delta.sq() > 0.25 {
                    p.stats.clipped = 1;
                }
                self.x[i] = p.x[i] + delta.limit(0.5);
            }
        }
        for sweep in 0..p.iterations {
            self.lengths(d.surface.edges as usize, sweep & 1 != 0);
            self.bend(d.surface.bends as usize, sweep & 1 != 0);
            self.drives(p, d);
            self.stitches(p, d, h2);
        }
        collision::resolve(self, p, c, &d.surface, phase, h);
        let ratio = 1. / p.substeps as f32;
        for i in 0..n {
            let mut velocity = (self.x[i] - p.x[i]) * (1. / h);
            let pin = &self.pin[i];
            if pin.index != 0 {
                let group = &mut p.bind[pin.index - 1];
                let mut load = self.mount[i] * (1. / h2);
                if self.inverse[i] == 0. {
                    load += self.loads[i] - (velocity - p.v[i]) * (p.masses[i] / h);
                }
                let averaged = load * ratio;
                group.reaction += averaged;
                group.torque += (self.x[i] - self.center[pin.index - 1]).cross(averaged);
                group.application += self.x[i] * ratio;
                if phase == 0 {
                    group.count += 1;
                }
                let error = (self.x[i] - pin.goal).len();
                group.error = group.error.max(error);
                if self.inverse[i] == 0. {
                    p.stats.pin_error = p.stats.pin_error.max(error);
                }
            }
            let hit = self.collisions.hit[i];
            if hit.depth > 0. {
                let rel = velocity - hit.motion;
                let normal = rel.dot(hit.normal);
                let tangent = rel - hit.normal * normal;
                let slip =
                    (self.materials[i][2] * hit.depth / (h * tangent.len().max(1e-6))).min(1.);
                velocity = hit.motion + hit.normal * normal.max(0.) + tangent * (1. - slip)
                    + self.collisions.exchange[i];
            }
            if velocity.sq() > 2304. {
                p.stats.clipped = 1;
            }
            p.v[i] = velocity.limit(48.);
            p.x[i] = self.x[i];
            if phase + 1 == p.substeps {
                p.target[i] = pin.point;
            }
        }
        let _ = frame;
        Ok(())
    }

    fn finish(
        &self,
        p: &mut Sheet,
        d: &Data,
        c: &Config,
        frame: psy::Frame,
        normal: &mut [V; VERTS],
    ) -> Result<(), i32> {
        let s = &d.surface;
        let m = &mut p.m;
        for k in 0..p.mounts as usize {
            let g = &mut p.bind[k];
            if g.count == 0 {
                continue;
            }
            g.application = p.origin + g.application * (1. / g.count as f32);
            if g.reaction.sq() > 2.5e9 || g.torque.sq() > 1e10 {
                p.stats.clipped = 1;
            }
            g.reaction = g.reaction.limit(50000.);
            g.torque = g.torque.limit(100000.);
            m.reaction += g.reaction;
            m.torque += g.torque + self.center[k].cross(g.reaction);
            if g.automatic != 0 && c.transfer > 0. && p.stats.teleported == 0 {
                if !deliver(p.owner, g.body, g.reaction, g.torque, c.transfer * frame.dt) {
                    return Err(56);
                }
                g.submitted = 1;
                m.transferred = 1;
            }
        }
        m.reaction = m.reaction.limit(50000.);
        m.torque = m.torque.limit(100000.);
        for k in 0..s.edges as usize {
            let e = self.links[k];
            let extension = ((p.x[e.a] - p.x[e.b]).len() / e.l - 1.).max(0.);
            p.strain[e.a] = p.strain[e.a].max(extension);
            p.strain[e.b] = p.strain[e.b].max(extension);
            m.strain[e.axis] = m.strain[e.axis].max(extension);
        }
        for j in 0..s.triangles as usize {
            let a = s.faces[j * 3] as usize;
            let b = s.faces[j * 3 + 1] as usize;
            let e = s.faces[j * 3 + 2] as usize;
            let area = (p.x[b] - p.x[a]).cross(p.x[e] - p.x[a]);
            normal[a] += area;
            normal[b] += area;
            normal[e] += area;
        }
        for i in 0..p.n as usize {
            m.center += p.x[i] * p.masses[i];
            m.kinetic += 0.5 * p.masses[i] * p.v[i].sq();
            m.speed = m.speed.max(p.v[i].sq());
            m.contacts += u32::from(p.depth[i] > 0.);
            m.depth = m.depth.max(p.depth[i]);
            normal[i] = unit(normal[i]);
        }
        m.speed = root(m.speed);
        m.center = p.origin + m.center * (1. / p.stats.mass);
        for k in 0..p.seams as usize {
            let seam = &mut p.weld[k];
            seam.gap = (p.x[seam.a as usize] - p.x[seam.b as usize]).len();
            m.opening = m.opening.max(seam.gap);
            m.tension = m.tension.max(seam.tension);
            let threshold = d.stitches.load[k];
            if seam.cause == 0 {
                seam.over = if threshold > 0. && seam.tension > threshold {
                    seam.over + 1
                } else {
                    0
                };
            }
        }
        // An overloaded weld completes this tick's impulse, then opens.
        // Its stored load never participates in the next substep.
        for k in 0..p.seams as usize {
            let weld = p.weld[k];
            if weld.over >= weld.duration && weld.cause == 0 {
                p.tear(k, frame.tick, 2);
            }
        }
        Ok(())
    }
}

pub fn advance(
    p: &mut Sheet,
    c: &Config,
    d: &Data,
    frame: psy::Frame,
    pose: psy::Pose,
    out: &mut Packet,
    normal: &mut [V; VERTS],
) -> Result<V, i32> {
    let w = unsafe {
        let ptr = &raw mut WORK;
        core::ptr::write_bytes(ptr, 0, 1);
        &mut *ptr
    };
    let s = &d.surface;
    let n = p.n as usize;
    let h = frame.dt / p.substeps as f32;
    let h2 = h * h;
    let origin = V::from(pose.translation) + c.offset.rotate(pose.rotation);
    let rebase = V::from(s.rebase);
    let prior = p.origin + (p.rebase - rebase);
    let shift = prior - origin;
    let jump = p.tick != 0 && (p.restart != 0 || shift.sq() > s.teleport * s.teleport);
    let reset = p.tick == 0 || jump;
    p.restart = 0;
    p.stats.teleported = u32::from(jump);
    p.origin = origin;
    p.rebase = rebase;
    p.m = Metrics::default();
    p.depth.fill(0.);
    p.strain.fill(0.);
    for s in &mut p.weld[..p.seams as usize] {
        s.tension = 0.;
    }
    for i in 0..n {
        if reset {
            p.x[i] = V::from(s.rest[i]).rotate(c.rotation).rotate(pose.rotation);
            p.v[i] = ZERO;
        } else {
            out[104 + i] = p.x[i].packed(0.).map(f32::to_bits);
            p.x[i] += shift;
        }
    }
    w.material(p, d, h2)?;
    w.pins(p, d, h2, shift, reset, frame)?;
    if reset {
        for i in 0..n {
            out[104 + i] = p.x[i].packed(0.).map(f32::to_bits);
        }
    }
    w.air(p, d, c, frame);
    w.collisions.init(p, c, s, shift, reset, frame.tick)?;
    for phase in 0..p.substeps {
        w.integrate(p, d, c, frame, phase, h, h2)?;
    }
    w.finish(p, d, c, frame, normal)?;
    p.tick = frame.tick;
    Ok(if reset { origin } else { prior })
}
