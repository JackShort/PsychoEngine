//! XPBD solver for procedural 7×8 split-leaf cloth panels.
//!
//! XPBD Lagrange multipliers live for one fixed step. Position, velocity,
//! seam damage, airflow state, and measurements are persisted deterministically.

use crate::air;
use crate::contact::{Environment, Obstacle};
use crate::flow::Flow;
use crate::pattern::{CURVES, EDGES, HALF, LINKS, Link, N, ROWS, STRIDE, TRIPLES, fixed, mass, shape};
use crate::schema::{
    EntityPose, Metrics, PanelFabric, pack_vec4, rotate_xyzw, sqrt_f32, vec_len, vec_limit,
};
use glam::Vec3;
use world::physics::{BodyAction, BodyKind};
use world::plugin::services::AtmosphereField;
use world::{Physics, Stage};

pub const PANEL_PACKET_WORDS: usize = 4 + 2 * N;
pub type PanelPacket = [[f32; 4]; PANEL_PACKET_WORDS];

/// Persistent simulation state for one procedural 7×8 split-leaf cloth panel.
#[derive(Clone, Debug)]
pub struct Panel {
    pub owner: String,
    pub tick: u32,
    pub broken: u32,
    pub pins: u32,
    pub origin: Vec3,
    pub pattern: [f32; 8],
    pub x: [Vec3; N],
    pub v: [Vec3; N],
    pub rest: [f32; EDGES],
    pub m: Metrics,
    pub flow: Flow,
}

impl Panel {
    pub fn new(owner: String) -> Self {
        Self {
            owner,
            tick: 0,
            broken: 0,
            pins: 0,
            origin: Vec3::ZERO,
            pattern: [0.0; 8],
            x: [Vec3::ZERO; N],
            v: [Vec3::ZERO; N],
            rest: [0.0; EDGES],
            m: Metrics::default(),
            flow: Flow::default(),
        }
    }
}

/// Shared per-tick environment passed into procedural panel stepping.
pub struct StepEnv<'a> {
    pub tick: u32,
    pub dt: f32,
    pub gravity: Vec3,
    pub seconds: f32,
    pub substeps: u32,
    pub iterations: u32,
    pub wind_coupling: f32,
    pub stage: &'a Stage,
    pub atmo: Option<&'a dyn AtmosphereField>,
    pub extra_colliders: &'a [Obstacle],
}

struct Work {
    x: [Vec3; N],
    w: [f32; N],
    loads: [Vec3; N],
    mount: [Vec3; N],
    links: [f32; EDGES],
    curves: [Vec3; CURVES],
    seam: [Vec3; ROWS],
    depth: [f32; N],
}

impl Work {
    #[inline(always)]
    fn project(&mut self, i: usize, d: Vec3) {
        if self.w[i] == 0.0 {
            self.mount[i] += d;
        } else {
            self.x[i] += d * self.w[i];
        }
    }

    fn lengths(&mut self, p: &Panel, alpha: [f32; 3], reverse: bool) {
        for t in 0..EDGES {
            let k = if reverse { EDGES - t - 1 } else { t };
            let Link(i, j, axis) = LINKS[k];
            let sum = self.w[i] + self.w[j];
            if sum == 0.0 {
                continue;
            }
            let d = self.x[j] - self.x[i];
            let l = vec_len(d).max(1e-7);
            let a = alpha[axis];
            let dl = (p.rest[k] - l - a * self.links[k]) / (sum + a);
            self.links[k] += dl;
            let gradient = d * (dl / l);
            self.project(i, -gradient);
            self.project(j, gradient);
        }
    }

    fn bending(&mut self, a: f32, reverse: bool) {
        for t in 0..CURVES {
            let k = if reverse { CURVES - t - 1 } else { t };
            let Link(i, j, h) = TRIPLES[k];
            let sum = self.w[i] + 4.0 * self.w[j] + self.w[h];
            if sum == 0.0 {
                continue;
            }
            let shape = self.x[i] - self.x[j] * 2.0 + self.x[h];
            let dl = (shape + self.curves[k] * a) * (-1.0 / (sum + a));
            self.curves[k] += dl;
            self.project(i, dl);
            self.project(j, dl * (-2.0));
            self.project(h, dl);
        }
    }

    fn stitches(&mut self, p: &mut Panel, c: &PanelFabric, h2: f32) {
        let a = c.stitch / h2;
        for row in 0..ROWS {
            if p.broken & (1 << row) != 0 {
                continue;
            }
            let i = row * STRIDE + HALF;
            let j = i + 1;
            let sum = self.w[i] + self.w[j];
            if sum == 0.0 {
                continue;
            }
            let dl = (self.x[i] - self.x[j] - self.seam[row] * a) * (1.0 / (sum + a));
            self.seam[row] += dl;
            let tension = vec_len(self.seam[row]) / h2;
            p.m.tension = p.m.tension.max(tension);
            if c.break_load > 0.0 && tension > c.break_load {
                p.broken |= 1 << row;
                continue;
            }
            self.project(i, -dl);
            self.project(j, dl);
        }
    }
}

pub fn frame(
    p: &mut Panel,
    c: &PanelFabric,
    pose: EntityPose,
    env: &StepEnv<'_>,
    physics: &mut Physics,
    packet: &mut PanelPacket,
) {
    let substeps = env.substeps.max(1);
    let sweeps = env.iterations.max(1);
    let dt = env.dt / substeps as f32;
    let h2 = dt * dt;
    let center = pose.translation;
    let origin = center + rotate_xyzw(c.offset, pose.rotation);
    let pattern = [
        c.width, c.hem, c.height, c.camber, c.wrap, c.trail, c.pleat, c.ease,
    ];
    let reset = p.tick == 0
        || p.pattern != pattern
        || (p.origin - origin).length_squared() > (c.height + 2.0) * (c.height + 2.0);
    let mut w = Work {
        x: [Vec3::ZERO; N],
        w: [0.0; N],
        loads: [Vec3::ZERO; N],
        mount: [Vec3::ZERO; N],
        links: [0.0; EDGES],
        curves: [Vec3::ZERO; CURVES],
        seam: [Vec3::ZERO; ROWS],
        depth: [0.0; N],
    };
    p.m = Metrics::default();
    if reset {
        let mut rest = [Vec3::ZERO; N];
        for i in 0..N {
            let local = shape(c, i);
            p.x[i] = origin + rotate_xyzw(rotate_xyzw(local, c.rotation), pose.rotation);
            p.v[i] = Vec3::ZERO;
            rest[i] = Vec3::new(local.x * (1.0 + c.ease), local.y, local.z);
        }
        for (k, &Link(i, j, _)) in LINKS.iter().enumerate() {
            p.rest[k] = vec_len(rest[i] - rest[j]);
        }
        p.pattern = pattern;
    }
    p.origin = origin;
    p.pins = c.pins;
    air::integrate(
        c,
        &p.x,
        &p.v,
        &mut w.loads,
        &mut p.m,
        env.dt,
        env.seconds,
        env.stage,
        env.atmo,
        env.wind_coupling,
    );
    let decay = 1.0 / (1.0 + dt * c.damping);
    let mut anchor = [Vec3::ZERO; N];
    let mut masses = [0.0f32; N];
    for i in 0..N {
        let m = mass(c, i);
        masses[i] = m;
        w.loads[i] += env.gravity * m;
        if fixed(c.pins, i) {
            anchor[i] = origin + rotate_xyzw(rotate_xyzw(shape(c, i), c.rotation), pose.rotation);
            p.m.fixed += 1;
        } else {
            w.w[i] = 1.0 / m;
        }
        packet[5 + 2 * i] = pack_vec4(p.x[i], 0.0);
    }
    let obstacles = Environment::load(
        c,
        &p.owner,
        &p.x,
        physics,
        &env.stage.terrain,
        env.extra_colliders,
    );
    let alpha = [c.weft / h2, c.warp / h2, c.shear / h2];
    let inv_substeps = 1.0 / substeps as f32;
    for phase in 0..substeps {
        if phase > 0 {
            w.links.fill(0.0);
            w.curves.fill(Vec3::ZERO);
            w.seam.fill(Vec3::ZERO);
            w.mount.fill(Vec3::ZERO);
        }
        let frac = (phase + 1) as f32 * inv_substeps;
        for i in 0..N {
            if w.w[i] > 0.0 {
                w.x[i] =
                    p.x[i] + vec_limit(p.v[i] * (dt * decay) + w.loads[i] * (h2 * w.w[i]), 0.25);
            } else {
                w.x[i] = p.x[i].lerp(anchor[i], frac);
            }
        }
        for sweep in 0..sweeps {
            let reverse = sweep & 1 != 0;
            w.lengths(p, alpha, reverse);
            w.bending(c.bend / h2, reverse);
            w.stitches(p, c, h2);
        }
        for i in 0..N {
            let mut v;
            if w.w[i] == 0.0 {
                v = (w.x[i] - p.x[i]) * (1.0 / dt);
                let support = (w.loads[i] + w.mount[i] * (1.0 / h2)
                    - (v - p.v[i]) * (masses[i] / dt))
                    * inv_substeps;
                p.m.reaction += support;
                p.m.torque += (w.x[i] - center).cross(support);
            } else {
                let hit = obstacles.project(&mut w.x[i], i, c);
                v = (w.x[i] - p.x[i]) * (1.0 / dt);
                if hit.depth > 0.0 {
                    let rel = v - hit.motion;
                    let normal_speed = rel.dot(hit.normal);
                    let tangent = rel - hit.normal * normal_speed;
                    let slip = (c.friction * (hit.depth / dt) / vec_len(tangent).max(1e-6)).min(1.0);
                    v = hit.motion + hit.normal * normal_speed.max(0.0) + tangent * (1.0 - slip);
                    if hit.depth > w.depth[i] {
                        w.depth[i] = hit.depth;
                    }
                }
            }
            p.v[i] = vec_limit(v, 32.0);
            p.x[i] = w.x[i];
        }
    }
    for i in 0..N {
        p.m.contacts += u32::from(w.depth[i] > 0.0);
        p.m.depth = p.m.depth.max(w.depth[i]);
        p.m.kinetic += 0.5 * masses[i] * p.v[i].length_squared();
        p.m.speed = p.m.speed.max(p.v[i].length_squared());
        p.m.center += p.x[i];
        packet[4 + 2 * i] = pack_vec4(p.x[i], if w.w[i] == 0.0 { 1.0 } else { 0.0 });
        packet[5 + 2 * i][3] = w.depth[i];
    }
    p.m.speed = sqrt_f32(p.m.speed);
    p.m.center *= 1.0 / N as f32;
    for (k, &Link(i, j, axis)) in LINKS.iter().enumerate() {
        let stretch = vec_len(p.x[i] - p.x[j]) / p.rest[k].max(1e-7) - 1.0;
        p.m.strain[axis] = p.m.strain[axis].max(stretch);
    }
    for row in 0..ROWS {
        let i = row * STRIDE + HALF;
        p.m.opening = p.m.opening.max(vec_len(p.x[i] - p.x[i + 1]));
    }
    p.m.reaction = vec_limit(p.m.reaction, 50_000.0);
    p.m.torque = vec_limit(p.m.torque, 100_000.0);
    if c.transfer > 0.0
        && p.m.fixed > 0
        && physics
            .body(&p.owner)
            .is_some_and(|b| b.kind == BodyKind::Dynamic && b.enabled && !b.sensor)
        && physics.pose(&p.owner).is_some_and(|pose| pose.enabled)
    {
        let impulse = p.m.reaction * (c.transfer * env.dt);
        let twist = p.m.torque * (c.transfer * env.dt);
        let _ = physics.apply(&p.owner, BodyAction::Impulse(impulse.to_array()));
        let _ = physics.apply(&p.owner, BodyAction::AngularImpulse(twist.to_array()));
        p.m.transferred = 1;
    }
    p.tick = env.tick;
    packet[0] = [
        env.tick as f32,
        c.kind as f32,
        p.broken as f32,
        c.motif as f32,
    ];
    packet[1] = pack_vec4(c.tint, c.width);
    packet[2] = pack_vec4(c.trim, c.height);
    packet[3] = pack_vec4(p.m.wind, p.m.pascals);
}
