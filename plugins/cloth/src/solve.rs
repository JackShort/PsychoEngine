// XPBD multipliers live for one fixed step. Position, velocity, seam damage
// and measurements are part of the guest's persistent replayable state.
use crate::{Config, Metrics, Packet, Panel, air, contact::*, math::*, pattern::*, psy};

const SWEEPS: usize = 2;
struct Work {
    x: [V; N],
    w: [f32; N],
    loads: [V; N],
    mount: [V; N],
    links: [f32; EDGES],
    curves: [V; CURVES],
    seam: [V; ROWS],
    // Velocity consumes each normal and obstacle motion immediately.
    // Only maximum penetration survives to the published measurements.
    depth: [f32; N],
}
impl Work {
    #[inline(always)]
    fn project(&mut self, i: usize, d: V) {
        if self.w[i] == 0. {
            self.mount[i] += d;
        } else {
            self.x[i] += d * self.w[i];
        }
    }
    // Separate the hot sweeps from frame() so wasm32 can keep working
    // indices and scalar temporaries local to each projection loop.
    #[inline(never)]
    fn lengths(&mut self, p: &Panel, alpha: [f32; 3], reverse: bool) {
        for t in 0..EDGES {
            let k = if reverse { EDGES - t - 1 } else { t };
            let Link(i, j, axis) = LINKS[k];
            let sum = self.w[i] + self.w[j];
            if sum == 0. {
                continue;
            }
            let d = self.x[j] - self.x[i];
            let l = d.len().max(1e-7);
            let a = alpha[axis];
            let dl = (p.rest[k] - l - a * self.links[k]) / (sum + a);
            self.links[k] += dl;
            let gradient = d * (dl / l);
            self.project(i, gradient * (-1.));
            self.project(j, gradient);
        }
    }
    #[inline(never)]
    fn bending(&mut self, a: f32, reverse: bool) {
        // Vector second difference on three adjacent nodes. Keeping the
        // middle gradient -2 accounts for its fourfold inverse-mass term.
        for t in 0..CURVES {
            let k = if reverse { CURVES - t - 1 } else { t };
            let Link(i, j, h) = TRIPLES[k];
            let sum = self.w[i] + 4. * self.w[j] + self.w[h];
            if sum == 0. {
                continue;
            }
            let shape = self.x[i] - self.x[j] * 2. + self.x[h];
            let dl = (shape + self.curves[k] * a) * (-1. / (sum + a));
            self.curves[k] += dl;
            self.project(i, dl);
            self.project(j, dl * (-2.));
            self.project(h, dl);
        }
    }
    fn stitches(&mut self, p: &mut Panel, c: &Config, h2: f32) {
        let a = c.stitch / h2;
        for row in 0..ROWS {
            if p.broken & (1 << row) != 0 {
                continue;
            }
            let i = row * STRIDE + HALF;
            let j = i + 1;
            let sum = self.w[i] + self.w[j];
            if sum == 0. {
                continue;
            }
            let dl = (self.x[i] - self.x[j] - self.seam[row] * a) * (1. / (sum + a));
            self.seam[row] += dl;
            let tension = self.seam[row].len() / h2;
            p.m.tension = p.m.tension.max(tension);
            if c.break_load > 0. && tension > c.break_load {
                p.broken |= 1 << row;
                continue;
            }
            self.project(i, dl * (-1.));
            self.project(j, dl);
        }
    }
}

pub fn frame(p: &mut Panel, c: &Config, pose: psy::Pose, f: psy::Frame, packet: &mut Packet) {
    let dt = f.dt * 0.5;
    let h2 = dt * dt;
    let center = V::from(pose.translation);
    let origin = center + c.offset.rotate(pose.rotation);
    let pattern = [
        c.width, c.hem, c.height, c.camber, c.wrap, c.trail, c.pleat, c.ease,
    ];
    let reset = p.tick == 0
        || p.pattern != pattern
        || (p.origin - origin).sq() > (c.height + 2.) * (c.height + 2.);
    let mut w = Work {
        x: [ZERO; N],
        w: [0.; N],
        loads: [ZERO; N],
        mount: [ZERO; N],
        links: [0.; EDGES],
        curves: [ZERO; CURVES],
        seam: [ZERO; ROWS],
        depth: [0.; N],
    };
    p.m = Metrics::default();
    if reset {
        let mut rest = [ZERO; N];
        for i in 0..N {
            let local = shape(c, i);
            p.x[i] = origin + local.rotate(c.rotation).rotate(pose.rotation);
            p.v[i] = ZERO;
            rest[i] = V(local.0 * (1. + c.ease), local.1, local.2);
        }
        for (k, &Link(i, j, _)) in LINKS.iter().enumerate() {
            p.rest[k] = (rest[i] - rest[j]).len();
        }
        p.pattern = pattern;
    }
    p.origin = origin;
    p.pins = c.pins;
    let gravity = V::from(f.gravity);
    air::integrate(c, &p.x, &p.v, &mut w.loads, &mut p.m, f.dt);
    let decay = 1. / (1. + dt * c.damping);
    let mut anchor = [ZERO; N];
    let mut masses = [0f32; N];
    for i in 0..N {
        let m = mass(c, i);
        masses[i] = m;
        w.loads[i] += gravity * m;
        if fixed(c.pins, i) {
            anchor[i] = origin + shape(c, i).rotate(c.rotation).rotate(pose.rotation);
            p.m.fixed += 1;
        } else {
            w.w[i] = 1. / m;
        }
        packet[5 + 2 * i] = p.x[i].packed(0.);
    }
    let obstacles = Environment::load(c, p.owner, &p.x);
    let alpha = [c.weft / h2, c.warp / h2, c.shear / h2];
    for phase in 0..2 {
        if phase == 1 {
            w.links.fill(0.);
            w.curves.fill(ZERO);
            w.seam.fill(ZERO);
            w.mount.fill(ZERO);
        }
        for i in 0..N {
            if w.w[i] > 0. {
                w.x[i] = p.x[i] + (p.v[i] * (dt * decay) + w.loads[i] * (h2 * w.w[i])).limit(0.25);
            } else {
                w.x[i] = if phase == 0 {
                    (anchor[i] + p.x[i]) * 0.5
                } else {
                    anchor[i]
                };
            }
        }
        for sweep in 0..SWEEPS {
            let reverse = sweep & 1 != 0;
            w.lengths(p, alpha, reverse);
            w.bending(c.bend / h2, reverse);
            w.stitches(p, c, h2);
        }
        for i in 0..N {
            let mut v;
            if w.w[i] == 0. {
                v = (w.x[i] - p.x[i]) * (1. / dt);
                let support =
                    (w.loads[i] + w.mount[i] * (1. / h2) - (v - p.v[i]) * (masses[i] / dt)) * 0.5;
                p.m.reaction += support;
                p.m.torque += (w.x[i] - center).cross(support);
            } else {
                let hit = obstacles.project(&mut w.x[i], i, c);
                v = (w.x[i] - p.x[i]) * (1. / dt);
                if hit.depth > 0. {
                    let rel = v - hit.motion;
                    let normal_speed = rel.dot(hit.normal);
                    let tangent = rel - hit.normal * normal_speed;
                    let slip = (c.friction * (hit.depth / dt) / tangent.len().max(1e-6)).min(1.);
                    v = hit.motion + hit.normal * normal_speed.max(0.) + tangent * (1. - slip);
                    if hit.depth > w.depth[i] {
                        w.depth[i] = hit.depth;
                    }
                }
            }
            p.v[i] = v.limit(32.);
            p.x[i] = w.x[i];
        }
    }
    for i in 0..N {
        p.m.contacts += u32::from(w.depth[i] > 0.);
        p.m.depth = p.m.depth.max(w.depth[i]);
        p.m.kinetic += 0.5 * masses[i] * p.v[i].sq();
        p.m.speed = p.m.speed.max(p.v[i].sq());
        p.m.center += p.x[i];
        packet[4 + 2 * i] = p.x[i].packed(if w.w[i] == 0. { 1. } else { 0. });
        packet[5 + 2 * i][3] = w.depth[i];
    }
    p.m.speed = root(p.m.speed);
    p.m.center = p.m.center * (1. / N as f32);
    for (k, &Link(i, j, axis)) in LINKS.iter().enumerate() {
        let stretch = (p.x[i] - p.x[j]).len() / p.rest[k] - 1.;
        p.m.strain[axis] = p.m.strain[axis].max(stretch);
    }
    for row in 0..ROWS {
        let i = row * STRIDE + HALF;
        p.m.opening = p.m.opening.max((p.x[i] - p.x[i + 1]).len());
    }
    p.m.reaction = p.m.reaction.limit(50000.);
    p.m.torque = p.m.torque.limit(100000.);
    if c.transfer > 0. && p.m.fixed > 0 {
        if let Some(body) = psy::body(p.owner) {
            if body.kind == psy::DYNAMIC
                && body.flags & psy::ENABLED != 0
                && body.flags & psy::SENSOR == 0
            {
                // The mount load is the mean of two substep forces. It acts
                // over the full simulation interval on the receiving body.
                let impulse = p.m.reaction * (c.transfer * f.dt);
                let twist = p.m.torque * (c.transfer * f.dt);
                psy::impulse(p.owner, impulse.xyz());
                psy::angular_impulse(p.owner, twist.xyz());
                p.m.transferred = 1;
            }
        }
    }
    p.tick = f.tick;
    packet[0] = [
        f.tick as f32,
        c.kind as f32,
        p.broken as f32,
        c.motif as f32,
    ];
    packet[1] = c.tint.packed(c.width);
    packet[2] = c.trim.packed(c.height);
    packet[3] = p.m.wind.packed(p.m.pascals);
}
