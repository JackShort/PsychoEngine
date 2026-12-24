//! XPBD solver on arbitrary indexed triangle meshes (anisotropic warp/weft/shear,
//! 4-vertex hinge bending, tearable stitches, 5 anchor modes, skeletal bones, and contacts).

use crate::air::{combine_wind, sample_air};
use crate::collision;
use crate::contact::Obstacle;
use crate::indexed::{DeformationPacket, Edit, Sheet, SheetLayout};
use crate::records::{Data, EntityClothRecords};
use crate::rig::{self, BoneHistory, BonePose};
use crate::schema::{
    EntityPose, Metrics, PanelFabric, pack_vec4, rotate_xyzw, sqrt_f32, vec_len, vec_limit,
    vec_unit,
};
use glam::Vec3;
use std::collections::BTreeMap;
use world::physics::{BodyAction, BodyKind};
use world::plugin::services::{AtmosphereField, PoseProvider};
use world::{Physics, Result, Stage};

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
    goal: Vec3,
    normal: Vec3,
    point: Vec3,
    multiplier: Vec3,
    strength: f32,
    gain: f32,
}

pub struct Work {
    pub x: Vec<Vec3>,
    pub inverse: Vec<f32>,
    pub materials: Vec<[f32; 4]>,
    loads: Vec<Vec3>,
    mount: Vec<Vec3>,
    pin: Vec<Pin>,
    drive_nodes: Vec<usize>,
    drive_count: usize,
    links: Vec<Link>,
    folds: Vec<Bend>,
    lambda: Vec<Vec3>,
    center: Vec<Vec3>,
    pub around: Vec<Vec<u32>>,
    pub collisions: collision::World,
}

impl Work {
    fn new(
        n: usize,
        edges: usize,
        bends: usize,
        mounts: usize,
        seams: usize,
        self_contact: bool,
    ) -> Self {
        let words = n.div_ceil(32);
        Self {
            x: vec![Vec3::ZERO; n],
            inverse: vec![0.0; n],
            materials: vec![[0.0; 4]; n],
            loads: vec![Vec3::ZERO; n],
            mount: vec![Vec3::ZERO; n],
            pin: vec![Pin::default(); n],
            drive_nodes: vec![0; n],
            drive_count: 0,
            links: vec![Link::default(); edges],
            folds: vec![Bend::default(); bends],
            lambda: vec![Vec3::ZERO; seams],
            center: vec![Vec3::ZERO; mounts],
            around: if self_contact {
                vec![vec![0u32; words]; n]
            } else {
                Vec::new()
            },
            collisions: collision::World::new(n),
        }
    }
}

pub struct SurfaceStepCtx<'a> {
    pub tick: u32,
    pub dt: f32,
    pub seconds: f32,
    pub gravity: Vec3,
    pub wind_coupling: f32,
    pub stage: &'a Stage,
    pub atmo: Option<&'a dyn AtmosphereField>,
    pub pose_provider: Option<&'a dyn PoseProvider>,
    pub records: &'a BTreeMap<String, EntityClothRecords>,
    pub extra_colliders: &'a [Obstacle],
}

pub fn authorized(
    owner: &str,
    id: &str,
    records: &BTreeMap<String, EntityClothRecords>,
    physics: &Physics,
) -> bool {
    let permit = owner == id || records.get(id).is_some_and(|r| r.reaction_accept);
    permit
        && physics
            .body(id)
            .is_some_and(|b| b.kind == BodyKind::Dynamic && b.enabled && !b.sensor)
        && physics.pose(id).is_some_and(|p| p.enabled)
}

fn deliver(
    owner: &str,
    id: &str,
    f: Vec3,
    t: Vec3,
    dt: f32,
    records: &BTreeMap<String, EntityClothRecords>,
    physics: &mut Physics,
) -> bool {
    if !authorized(owner, id, records, physics) {
        return false;
    }
    let _ = physics.apply(id, BodyAction::Impulse((f * dt).to_array()));
    let _ = physics.apply(id, BodyAction::AngularImpulse((t * dt).to_array()));
    true
}

fn grain(degrees: f32) -> [f32; 2] {
    let a = if degrees > 270.0 {
        degrees - 360.0
    } else if degrees > 90.0 {
        degrees - 180.0
    } else {
        degrees
    };
    let x = a * 0.01745329252;
    let q = x * x;
    [
        1.0 - q * (0.5 - q * (1.0 / 24.0 - q * (1.0 / 720.0 - q / 40320.0))),
        x * (1.0 - q * (1.0 / 6.0 - q * (1.0 / 120.0 - q * (1.0 / 5040.0 - q / 362880.0)))),
    ]
}

fn height(a: Vec3, b: Vec3, c: Vec3, d: Vec3) -> f32 {
    vec_unit((b - a).cross(c - a)).dot(d - a)
}

fn bend_mask(d: &Data, region: u32) -> Vec<usize> {
    let (s, t) = (&d.surface, &d.textile);
    let n = s.vertices as usize;
    let mut adjacent: Vec<Vec<usize>> = vec![Vec::new(); n];
    for k in 0..s.edges as usize {
        if t.edge_group[k] == region {
            let a = s.links[2 * k] as usize;
            let b = s.links[2 * k + 1] as usize;
            adjacent[a].push(b);
            adjacent[b].push(a);
        }
    }
    let mut selected = Vec::new();
    for k in 0..s.bends as usize {
        let a = s.hinges[4 * k] as usize;
        let b = s.hinges[4 * k + 1] as usize;
        if (t.region[a] == region && t.region[b] == region) || adjacent[a].contains(&b) {
            selected.push(k);
        }
    }
    selected
}

#[inline]
fn link_target(d: &Data, region: u32, k: usize, a: usize, b: usize) -> bool {
    let t = &d.textile;
    region == 0 || t.edge_group[k] == region || (t.region[a] == region && t.region[b] == region)
}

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
        8 => !bend_mask(d, region).is_empty(),
        _ => false,
    }
}

impl Work {
    fn material(&mut self, p: &mut Sheet, d: &Data, h2: f32) -> Result<()> {
        let s = &d.surface;
        let t = &d.textile;
        let n = p.n as usize;
        self.materials[..n].copy_from_slice(&t.fabric[..n]);
        p.masses.fill(0.0);
        let mut bend = t.bend[..s.bends as usize].to_vec();
        let mut link_edits: Vec<Edit> = Vec::new();
        for m in &p.edits {
            if m.property == 0 {
                continue;
            }
            if m.property <= 4 {
                for i in 0..n {
                    if m.region == 0 || m.region == t.region[i] {
                        self.materials[i][m.property as usize - 1] = m.value;
                    }
                }
            } else if m.property == 8 {
                if m.region == 0 {
                    bend.fill(m.value);
                } else {
                    for k in bend_mask(d, m.region) {
                        bend[k] = m.value;
                    }
                }
            } else {
                link_edits.push(*m);
            }
        }
        for j in 0..s.triangles as usize {
            let a = s.faces[3 * j] as usize;
            let b = s.faces[3 * j + 1] as usize;
            let c = s.faces[3 * j + 2] as usize;
            let x = Vec3::from_array(s.rest[a]);
            let portion =
                vec_len((Vec3::from_array(s.rest[b]) - x).cross(Vec3::from_array(s.rest[c]) - x))
                    * (1.0 / 6.0);
            if portion < 1e-10 {
                return Err("cloth indexed triangle is degenerate".into());
            }
            p.masses[a] += portion * self.materials[a][0];
            p.masses[b] += portion * self.materials[b][0];
            p.masses[c] += portion * self.materials[c][0];
            if s.self_contact {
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
                return Err("cloth indexed vertex mass below threshold".into());
            }
            p.stats.mass += m;
            self.inverse[i] = 1.0 / m;
        }
        let directional = &link_edits[..];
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
            if !(0.0..=25.0).contains(&comp[0])
                || !(0.0..=25.0).contains(&comp[1])
                || !(0.0..=25.0).contains(&comp[2])
            {
                return Err("cloth indexed compliance out of [0, 25]".into());
            }
            let x = u * g[0] + v * g[1];
            let x2 = (x * x).min(1.0);
            let y2 = 1.0 - x2;
            let l = vec_len(Vec3::from_array(s.rest[a]) - Vec3::from_array(s.rest[b]));
            if l < 1e-7 {
                return Err("cloth indexed link length below threshold".into());
            }
            self.links[k] = Link {
                a,
                b,
                l,
                lambda: 0.0,
                axis: if x2 > 0.8 {
                    0
                } else if x2 < 0.2 {
                    1
                } else {
                    2
                },
                alpha: (x2 * x2 * comp[0] + y2 * y2 * comp[1] + 2.0 * x2 * y2 * comp[2]) / h2,
            };
        }
        for k in 0..s.bends as usize {
            let a = s.hinges[4 * k] as usize;
            let b = s.hinges[4 * k + 1] as usize;
            let c = s.hinges[4 * k + 2] as usize;
            let e = s.hinges[4 * k + 3] as usize;
            let alpha = bend[k];
            if !(0.0..=25.0).contains(&alpha) {
                return Err("cloth indexed bend compliance out of [0, 25]".into());
            }
            self.folds[k] = Bend {
                a,
                b,
                c,
                d: e,
                alpha: alpha / h2,
                lambda: 0.0,
                h: height(
                    Vec3::from_array(s.rest[a]),
                    Vec3::from_array(s.rest[b]),
                    Vec3::from_array(s.rest[c]),
                    Vec3::from_array(s.rest[e]),
                ),
            };
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn pins(
        &mut self,
        p: &mut Sheet,
        d: &Data,
        h2: f32,
        shift: Vec3,
        reset: bool,
        ctx: &SurfaceStepCtx<'_>,
        pose_of: &impl Fn(&str) -> Option<EntityPose>,
        bone_history: &mut BoneHistory,
        physics: &mut Physics,
    ) -> Result<()> {
        let a = &d.anchors;
        let origin = p.origin;
        p.pinned.fill(0);
        let mounts = p.mounts as usize;
        let mut rotations = vec![[0.0, 0.0, 0.0, 1.0]; mounts];
        let mut bones = vec![BonePose::default(); mounts];
        for k in 0..mounts {
            let g = &mut p.bind[k];
            let pose = pose_of(&g.body)
                .ok_or_else(|| format!("cloth anchor target entity {:?} has no pose", g.body))?;
            self.center[k] = pose.translation - origin;
            rotations[k] = pose.rotation;
            if g.space >= 2 && g.attached {
                let sample = rig::sample(
                    a,
                    k,
                    &g.body,
                    g.space,
                    ctx.tick,
                    ctx.pose_provider,
                    bone_history,
                )?;
                bones[k] = sample;
            }
            if g.queued
                && !reset
                && g.attached
                && !deliver(
                    &p.owner,
                    &g.body,
                    g.reaction,
                    g.torque,
                    g.scale * ctx.dt,
                    ctx.records,
                    physics,
                )
            {
                return Err(format!(
                    "cloth manual reaction delivery rejected for body {:?}",
                    g.body
                ));
            }
            g.queued = false;
            g.count = 0;
            g.submitted = false;
            g.error = 0.0;
            g.application = Vec3::ZERO;
            g.reaction = Vec3::ZERO;
            g.torque = Vec3::ZERO;
        }
        for i in 0..p.n as usize {
            let index = a.slots[i] as usize;
            if index == 0 {
                continue;
            }
            let k = index - 1;
            let group = &p.bind[k];
            let strength = group.strength * a.weight[i];
            if !group.attached || strength < 1e-6 {
                continue;
            }
            let pin = &mut self.pin[i];
            let offset = if group.relocated {
                group.point
            } else {
                Vec3::ZERO
            };
            let local = Vec3::from_array(a.local[i]) + offset;
            let normal = Vec3::from_array(a.normal[i]);
            let (point, n) = if group.space == 1 {
                (local - origin - p.rebase, normal)
            } else if group.space >= 2 {
                let transform = &bones[k].current;
                (
                    rig::point(transform, local) - origin,
                    rig::normal(transform, normal),
                )
            } else {
                (
                    self.center[k] + rotate_xyzw(local, rotations[k]),
                    rotate_xyzw(normal, rotations[k]),
                )
            };
            pin.index = index;
            pin.point = point;
            pin.strength = strength;
            pin.normal = vec_unit(n);
            if reset {
                p.target[i] = point;
            } else if group.space >= 2 && !group.relocated {
                p.target[i] = rig::point(&bones[k].previous, local) - origin;
            } else {
                p.target[i] += shift;
            }
            pin.gain = group.compliance / h2 + self.inverse[i] * (1.0 - strength) / strength;
            if group.mode == 0 && pin.gain < 1e-6 {
                self.inverse[i] = 0.0;
                p.pinned[i] = 1;
                p.m.fixed += 1;
                if reset {
                    p.x[i] = point;
                }
            } else {
                self.drive_nodes[self.drive_count] = i;
                self.drive_count += 1;
            }
        }
        Ok(())
    }

    fn air(&mut self, p: &mut Sheet, d: &Data, c: &PanelFabric, ctx: &SurfaceStepCtx<'_>) {
        let s = &d.surface;
        let n_tris = s.triangles as usize;
        let spatial = c.climate != Vec3::ZERO || c.advection > 0.0;
        let baseline = vec_limit(c.wind, 48.0);
        if spatial {
            p.stats.samples = n_tris as u32;
        }
        for i in 0..p.n as usize {
            self.loads[i] = ctx.gravity * p.masses[i];
        }
        let m = &mut p.m;
        for j in 0..n_tris {
            let a = s.faces[j * 3] as usize;
            let b = s.faces[j * 3 + 1] as usize;
            let e = s.faces[j * 3 + 2] as usize;
            let (raw, wind) = if spatial {
                let pt = p.origin + (p.x[a] + p.x[b] + p.x[e]) * (1.0 / 3.0);
                let sample = sample_air(pt, ctx.seconds, ctx.stage, ctx.atmo);
                let raw = combine_wind(c, sample, ctx.wind_coupling);
                (raw, vec_limit(raw, 48.0))
            } else {
                (c.wind, baseline)
            };
            let rel = wind - (p.v[a] + p.v[b] + p.v[e]) * (1.0 / 3.0);
            let cross = (p.x[b] - p.x[a]).cross(p.x[e] - p.x[a]);
            let magnitude = vec_len(cross);
            let n = cross * (1.0 / magnitude.max(1e-9));
            let area = magnitude * 0.5;
            let rho = (self.materials[a][0] + self.materials[b][0] + self.materials[e][0]) / 3.0;
            let vn = rel.dot(n);
            let tang = rel - n * vn;
            let vt = vec_len(tang);
            let k = 0.6125 * c.pressure * vn.abs();
            let skin = 0.6125 * c.skin * vt;
            let normal = vn * k / (1.0 + ctx.dt * k / rho);
            let slide = skin / (1.0 + ctx.dt * skin / rho);
            let mut force = n * normal + tang * slide;
            if s.lift != 0.0 {
                let airfoil = vec_unit(n * rel.length_squared() - rel * vn);
                let lift = 0.6125 * s.lift * vn * vt;
                force += airfoil * lift;
            }
            let force = force * area;
            let share = force * (1.0 / 3.0);
            self.loads[a] += share;
            self.loads[b] += share;
            self.loads[e] += share;
            if spatial {
                m.wind += wind * area;
                m.requested += raw * area;
                m.clipped |= u32::from(raw.length_squared() > 2304.0);
            }
            m.air += force;
            m.area += area;
            m.pascals += normal.abs() * area;
        }
        let inv = 1.0 / m.area.max(1e-9);
        if spatial {
            m.wind *= inv;
            m.requested *= inv;
        } else {
            m.wind = baseline;
            m.requested = c.wind;
            m.clipped = u32::from(c.wind.length_squared() > 2304.0);
        }
        m.pascals *= inv;
    }

    #[inline(always)]
    fn add(&mut self, i: usize, force: Vec3) {
        if self.inverse[i] == 0.0 {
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
            if sum == 0.0 {
                continue;
            }
            let d = self.x[b] - self.x[a];
            let dist = vec_len(d).max(1e-7);
            let delta = (l - dist - alpha * lambda) / (sum + alpha);
            self.links[k].lambda += delta;
            let force = d * (delta / dist);
            self.add(a, -force);
            self.add(b, force);
        }
    }

    fn bend(&mut self, n: usize, reverse: bool) {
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
            let e2 = e.length_squared();
            if e2 < 1e-12 {
                continue;
            }
            let cross = e.cross(q);
            let l = vec_len(cross);
            if l < 1e-9 {
                continue;
            }
            let normal = cross * (1.0 / l);
            let wc = (e.cross(r).dot(cross) / (l * l)).clamp(-8.0, 8.0);
            let wb = ((e.dot(r) - wc * e.dot(q)) / e2).clamp(-8.0, 8.0);
            let wa = 1.0 - wc - wb;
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
            if sum <= 0.0 {
                continue;
            }
            let alpha = d.stitches.compliance[k] / h2;
            let dl = (self.x[i] - self.x[j] - self.lambda[k] * alpha) * (1.0 / (sum + alpha));
            self.lambda[k] += dl;
            s.tension = s.tension.max(vec_len(self.lambda[k]) / h2);
            self.add(i, -dl);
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
                    let l = vec_len(rel);
                    if l <= g.distance {
                        continue;
                    }
                    rel * (1.0 - g.distance / l)
                }
                3 => {
                    let radius = d.anchors.params[k][2];
                    let center = pin.goal - pin.normal * (d.anchors.params[k][3] + radius);
                    let diff = self.x[i] - center;
                    let len = vec_len(diff);
                    if len >= radius {
                        continue;
                    }
                    if len < 1e-7 {
                        pin.normal * radius
                    } else {
                        diff * (radius / len - 1.0)
                    }
                }
                _ => rel,
            };
            let gain = pin.gain;
            let dl = (correction - pin.multiplier * gain) * (1.0 / (self.inverse[i] + gain));
            pin.multiplier += dl;
            self.x[i] += dl * self.inverse[i];
            self.mount[i] -= dl;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn integrate(
        &mut self,
        p: &mut Sheet,
        d: &Data,
        c: &PanelFabric,
        ctx: &SurfaceStepCtx<'_>,
        physics: &mut Physics,
        phase: u32,
        h: f32,
        h2: f32,
    ) {
        let n = p.n as usize;
        let f = (phase + 1) as f32 / p.substeps as f32;
        self.mount.fill(Vec3::ZERO);
        if phase > 0 {
            self.lambda.fill(Vec3::ZERO);
            for e in &mut self.links[..d.surface.edges as usize] {
                e.lambda = 0.0;
            }
            for e in &mut self.folds[..d.surface.bends as usize] {
                e.lambda = 0.0;
            }
        }
        for i in 0..n {
            let bind = &mut self.pin[i];
            if bind.index != 0 {
                bind.goal = p.target[i] + (bind.point - p.target[i]) * f;
                bind.multiplier = Vec3::ZERO;
            }
            if self.inverse[i] == 0.0 {
                self.x[i] = bind.goal;
            } else {
                let decay = 1.0 / (1.0 + h * self.materials[i][3]);
                let delta = p.v[i] * (h * decay) + self.loads[i] * (h2 * self.inverse[i]);
                if delta.length_squared() > 0.25 {
                    p.stats.clipped = 1;
                }
                self.x[i] = p.x[i] + vec_limit(delta, 0.5);
            }
        }
        for sweep in 0..p.iterations {
            self.lengths(d.surface.edges as usize, sweep & 1 != 0);
            self.bend(d.surface.bends as usize, sweep & 1 != 0);
            self.drives(p, d);
            self.stitches(p, d, h2);
        }
        collision::resolve(
            self,
            p,
            c,
            &d.surface,
            phase,
            h,
            ctx.records,
            physics,
            &ctx.stage.terrain,
        );
        let ratio = 1.0 / p.substeps as f32;
        for i in 0..n {
            let mut velocity = (self.x[i] - p.x[i]) * (1.0 / h);
            let pin = &self.pin[i];
            if pin.index != 0 {
                let group = &mut p.bind[pin.index - 1];
                let mut load = self.mount[i] * (1.0 / h2);
                if self.inverse[i] == 0.0 {
                    load += self.loads[i] - (velocity - p.v[i]) * (p.masses[i] / h);
                }
                let averaged = load * ratio;
                group.reaction += averaged;
                group.torque += (self.x[i] - self.center[pin.index - 1]).cross(averaged);
                group.application += self.x[i] * ratio;
                if phase == 0 {
                    group.count += 1;
                }
                let error = vec_len(self.x[i] - pin.goal);
                group.error = group.error.max(error);
                if self.inverse[i] == 0.0 {
                    p.stats.pin_error = p.stats.pin_error.max(error);
                }
            }
            let hit = self.collisions.hit[i];
            if hit.depth > 0.0 {
                let rel = velocity - hit.motion;
                let normal = rel.dot(hit.normal);
                let tangent = rel - hit.normal * normal;
                let slip = (self.materials[i][2] * hit.depth / (h * vec_len(tangent).max(1e-6)))
                    .min(1.0);
                velocity = hit.motion
                    + hit.normal * normal.max(0.0)
                    + tangent * (1.0 - slip)
                    + self.collisions.exchange[i];
            }
            if velocity.length_squared() > 2304.0 {
                p.stats.clipped = 1;
            }
            p.v[i] = vec_limit(velocity, 48.0);
            p.x[i] = self.x[i];
            if phase + 1 == p.substeps {
                p.target[i] = pin.point;
            }
        }
    }

    fn finish(
        &self,
        p: &mut Sheet,
        d: &Data,
        c: &PanelFabric,
        ctx: &SurfaceStepCtx<'_>,
        physics: &mut Physics,
        normal: &mut [Vec3],
    ) -> Result<()> {
        let s = &d.surface;
        let m = &mut p.m;
        for k in 0..p.mounts as usize {
            let g = &mut p.bind[k];
            if g.count == 0 {
                continue;
            }
            g.application = p.origin + g.application * (1.0 / g.count as f32);
            if g.reaction.length_squared() > 2.5e9 || g.torque.length_squared() > 1e10 {
                p.stats.clipped = 1;
            }
            g.reaction = vec_limit(g.reaction, 50_000.0);
            g.torque = vec_limit(g.torque, 100_000.0);
            m.reaction += g.reaction;
            m.torque += g.torque + self.center[k].cross(g.reaction);
            if g.automatic && c.transfer > 0.0 && p.stats.teleported == 0 {
                if !deliver(
                    &p.owner,
                    &g.body,
                    g.reaction,
                    g.torque,
                    c.transfer * ctx.dt,
                    ctx.records,
                    physics,
                ) {
                    return Err(format!(
                        "cloth automatic reaction delivery rejected for body {:?}",
                        g.body
                    ));
                }
                g.submitted = true;
                m.transferred = 1;
            }
        }
        m.reaction = vec_limit(m.reaction, 50_000.0);
        m.torque = vec_limit(m.torque, 100_000.0);
        for k in 0..s.edges as usize {
            let e = self.links[k];
            let extension = (vec_len(p.x[e.a] - p.x[e.b]) / e.l - 1.0).max(0.0);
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
            m.kinetic += 0.5 * p.masses[i] * p.v[i].length_squared();
            m.speed = m.speed.max(p.v[i].length_squared());
            m.contacts += u32::from(p.depth[i] > 0.0);
            m.depth = m.depth.max(p.depth[i]);
            normal[i] = vec_unit(normal[i]);
        }
        m.speed = sqrt_f32(m.speed);
        m.center = p.origin + m.center * (1.0 / p.stats.mass.max(1e-10));
        for k in 0..p.seams as usize {
            let seam = &mut p.weld[k];
            seam.gap = vec_len(p.x[seam.a as usize] - p.x[seam.b as usize]);
            m.opening = m.opening.max(seam.gap);
            m.tension = m.tension.max(seam.tension);
            let threshold = d.stitches.load[k];
            if seam.cause == 0 {
                seam.over = if threshold > 0.0 && seam.tension > threshold {
                    seam.over + 1
                } else {
                    0
                };
            }
        }
        for k in 0..p.seams as usize {
            let weld = p.weld[k];
            if weld.over >= weld.duration && weld.cause == 0 {
                p.tear(k, ctx.tick, 2);
            }
        }
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
pub fn advance(
    p: &mut Sheet,
    c: &PanelFabric,
    d: &Data,
    ctx: &SurfaceStepCtx<'_>,
    pose: EntityPose,
    pose_of: &impl Fn(&str) -> Option<EntityPose>,
    bone_history: &mut BoneHistory,
    physics: &mut Physics,
    layout: SheetLayout,
    out: &mut DeformationPacket,
    normal: &mut [Vec3],
) -> Result<Vec3> {
    let s = &d.surface;
    let n = p.n as usize;
    let mut w = Work::new(
        n,
        s.edges as usize,
        s.bends as usize,
        p.mounts as usize,
        p.seams as usize,
        s.self_contact,
    );
    let h = ctx.dt / p.substeps as f32;
    let h2 = h * h;
    let origin = pose.translation + rotate_xyzw(c.offset, pose.rotation);
    let rebase = Vec3::from_array(s.rebase);
    let prior = p.origin + (p.rebase - rebase);
    let shift = prior - origin;
    let jump = p.tick != 0 && (p.restart || shift.length_squared() > s.teleport * s.teleport);
    let reset = p.tick == 0 || jump;
    p.restart = false;
    p.stats.teleported = u32::from(jump);
    p.origin = origin;
    p.rebase = rebase;
    p.m = Metrics::default();
    p.depth.fill(0.0);
    p.strain.fill(0.0);
    for st in &mut p.weld[..p.seams as usize] {
        st.tension = 0.0;
    }
    for i in 0..n {
        if reset {
            p.x[i] = rotate_xyzw(
                rotate_xyzw(Vec3::from_array(s.rest[i]), c.rotation),
                pose.rotation,
            );
            p.v[i] = Vec3::ZERO;
        } else {
            out[layout.off_before + i] = pack_vec4(p.x[i], 0.0).map(f32::to_bits);
            p.x[i] += shift;
        }
    }
    w.material(p, d, h2)?;
    w.pins(p, d, h2, shift, reset, ctx, pose_of, bone_history, physics)?;
    if reset {
        for i in 0..n {
            out[layout.off_before + i] = pack_vec4(p.x[i], 0.0).map(f32::to_bits);
        }
    }
    w.air(p, d, c, ctx);
    w.collisions.init(
        p,
        c,
        s,
        shift,
        reset,
        ctx.tick,
        ctx.records,
        physics,
        ctx.extra_colliders,
    )?;
    for phase in 0..p.substeps {
        w.integrate(p, d, c, ctx, physics, phase, h, h2);
    }
    w.finish(p, d, c, ctx, physics, normal)?;
    p.tick = ctx.tick;
    Ok(if reset { origin } else { prior })
}
