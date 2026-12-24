//! Swept rigid, analytical config collider, self, scene, and terrain contacts for indexed cloth.

use crate::contact::{Contact, GroundSample, Obstacle, ObstacleShape};
use crate::coupled;
use crate::facet;
pub use crate::indexed::Sheet;
use crate::indexed::Tracked;
use crate::records::{EntityClothRecords, Surface};
use crate::schema::{
    PanelFabric, quat_nlerp, rotate_xyzw, sqrt_f32, unrotate_xyzw, vec_len, vec_limit,
};
use crate::surface::{Work, authorized};
use glam::Vec3;
use std::collections::BTreeMap;
use world::physics::{BodyAction, PhysicsQuery, QueryFilter, Shape};
use world::{Physics, Result, Terrain};

#[derive(Copy, Clone, Debug, Default)]
pub(crate) struct Motion {
    pub body: Obstacle,
    pub before: Vec3,
    pub rotation: [f32; 4],
}

pub struct World {
    pub(crate) shapes: [Motion; 3],
    pub(crate) extra: Vec<Obstacle>,
    pub(crate) group_normal: Vec3,
    pub(crate) paired: Vec<bool>,
    pub(crate) initial: Vec<Vec3>,
    ground: Vec<GroundSample>,
    pub hit: Vec<Contact>,
    pub exchange: Vec<Vec3>,
}

impl World {
    pub fn new(n: usize) -> Self {
        Self {
            shapes: [Motion::default(); 3],
            extra: Vec::new(),
            group_normal: Vec3::ZERO,
            paired: vec![false; n],
            initial: vec![Vec3::ZERO; n],
            ground: vec![GroundSample::default(); n],
            hit: vec![Contact::default(); n],
            exchange: vec![Vec3::ZERO; n],
        }
    }
}

impl World {
    #[allow(clippy::too_many_arguments)]
    pub fn init(
        &mut self,
        p: &mut Sheet,
        c: &PanelFabric,
        s: &Surface,
        shift: Vec3,
        reset: bool,
        tick: u32,
        records: &BTreeMap<String, EntityClothRecords>,
        physics: &Physics,
        extra_colliders: &[Obstacle],
    ) -> Result<()> {
        self.extra.clear();
        for o in extra_colliders {
            if o.shape != ObstacleShape::None {
                let mut local = *o;
                local.center -= p.origin;
                self.extra.push(local);
            }
        }
        let ids: [Option<&str>; 3] = [
            if c.collide_owner {
                Some(p.owner.as_str())
            } else {
                None
            },
            c.supports[0].as_deref(),
            c.supports[1].as_deref(),
        ];
        for (i, id_opt) in ids.into_iter().enumerate() {
            let mut shape = Obstacle::filtered(physics, id_opt, s.collision_group, s.collision_mask);
            if shape.shape == ObstacleShape::None {
                p.previous[i] = Tracked::default();
                self.shapes[i] = Motion::default();
                continue;
            }
            let id = id_opt.unwrap();
            shape.center -= p.origin;
            let old = &p.previous[i];
            let history = old.id.as_deref() == Some(id) && !reset;
            let (mut last, mut q) = if history {
                (old.center + shift, old.rotation)
            } else {
                (shape.center, shape.q)
            };
            let support_start = records.get(id).and_then(|r| r.support_start);
            let seeded = i > 0
                && s.continuous
                && !history
                && (!reset || p.tick == 0)
                && support_start.is_some_and(|st| st.tick == tick);
            if seeded {
                let st = support_start.unwrap();
                last = Vec3::from_array(st.translation) - p.origin;
                q = st.rotation;
                let norm = q.iter().map(|v| v * v).sum::<f32>();
                if !(0.999..=1.001).contains(&norm)
                    || (shape.center - last).length_squared() > 0.8001 * 0.8001
                {
                    return Err(format!("cloth SupportStart on {id} has invalid pose or jump"));
                }
            }
            if history || seeded {
                let measured = (shape.center - last) * 60.0;
                if measured.length_squared() > 1e-8 {
                    shape.linear = vec_limit(measured, 48.0);
                }
            }
            p.previous[i] = Tracked {
                id: Some(id.to_string()),
                center: shape.center,
                rotation: shape.q,
            };
            self.shapes[i] = Motion {
                body: shape,
                before: last,
                rotation: q,
            };
        }
        if s.continuous {
            coupled::begin(self, p);
        }
        Ok(())
    }
}

fn enter(a: Vec3, d: Vec3, r: f32) -> f32 {
    let q = d.length_squared();
    let b = d.dot(a);
    let c = a.length_squared() - r * r;
    let disc = b * b - q * c;
    if c < 0.0 || q < 1e-10 || b >= 0.0 || disc < 0.0 {
        return 2.0;
    }
    (-b - sqrt_f32(disc)) / q
}

#[inline(always)]
fn past(start: f32, finish: f32, extent: f32) -> bool {
    (start > extent && finish > extent) || (start < -extent && finish < -extent)
}

fn sweep_round(a: Vec3, b: Vec3, half: f32, r: f32) -> Option<(Vec3, Vec3)> {
    let bound = r + 1e-5;
    if past(a.x, b.x, bound) || past(a.z, b.z, bound) || past(a.y, b.y, bound + half) {
        return None;
    }
    let d = b - a;
    let centre = Vec3::new(0.0, half, 0.0);
    let mut t = enter(a - centre, d, r);
    if half > 0.0 {
        t = t.min(enter(a + centre, d, r));
        let side = enter(Vec3::new(a.x, 0.0, a.z), Vec3::new(d.x, 0.0, d.z), r);
        if (a.y + d.y * side).abs() < half {
            t = t.min(side);
        }
    }
    if !(0.0..=1.0).contains(&t) {
        return None;
    }
    let pt = a + d * t;
    let normal = pt - Vec3::new(0.0, pt.y.clamp(-half, half), 0.0);
    Some((pt, normal * (1.0 / vec_len(normal).max(1e-9))))
}

fn sweep_box(a: Vec3, b: Vec3, h: Vec3) -> Option<(Vec3, Vec3)> {
    let mut lo = 0.0f32;
    let mut hi = 1.0f32;
    let mut normal = [0.0f32; 3];
    let from = a.to_array();
    let d = (b - a).to_array();
    let r = h.to_array();
    for i in 0..3 {
        if d[i].abs() < 1e-9 {
            if from[i].abs() > r[i] {
                return None;
            }
            continue;
        }
        let t0 = (-r[i] - from[i]) / d[i];
        let t1 = (r[i] - from[i]) / d[i];
        if t0.min(t1) >= lo {
            lo = t0.min(t1);
            normal = [0.0; 3];
            normal[i] = (-1.0f32).copysign(-d[i]);
        }
        hi = hi.min(t0.max(t1));
        if lo > hi {
            return None;
        }
    }
    if normal == [0.0; 3] {
        return None;
    }
    Some((a + (b - a) * lo, Vec3::from_array(normal)))
}

impl Motion {
    fn at(self, t: f32) -> Obstacle {
        Obstacle {
            center: self.before + (self.body.center - self.before) * t,
            q: quat_nlerp(self.rotation, self.body.q, t),
            ..self.body
        }
    }
}

fn swept(old: Obstacle, now: Obstacle, a: Vec3, end: Vec3, margin: f32) -> Option<Contact> {
    let start = unrotate_xyzw(a - old.center, old.q);
    let h = now.half;
    let (pt, n) = match now.shape {
        ObstacleShape::Box => sweep_box(start, end, h + Vec3::splat(margin)),
        ObstacleShape::Capsule => sweep_round(start, end, h.y, h.x + margin),
        ObstacleShape::Sphere => sweep_round(start, end, 0.0, h.x + margin),
        ObstacleShape::None => None,
    }?;
    let depth = (pt - end).dot(n);
    if depth <= 0.0 {
        return None;
    }
    Some(Contact {
        normal: rotate_xyzw(n, now.q),
        depth,
        motion: now.linear + now.angular.cross(rotate_xyzw(pt, now.q)),
    })
}

pub(crate) fn record(w: &mut Work, p: &mut Sheet, i: usize, hit: Contact) -> bool {
    if hit.depth <= 0.0 {
        return false;
    }
    if p.stats.contacts >= p.limit {
        if p.stats.exhausted == 0 {
            p.stats.first_rejected = i as u32;
            p.stats.exhausted = 1;
            p.stats.limiting = 4;
        }
        p.stats.rejections += 1;
        p.stats.residual = p.stats.residual.max(hit.depth);
        return false;
    }
    p.stats.contacts += 1;
    p.depth[i] = p.depth[i].max(hit.depth);
    if w.collisions.hit[i].depth < hit.depth {
        w.collisions.hit[i] = hit;
    }
    true
}

fn triangle_projection(x: Vec3, a: Vec3, b: Vec3, c: Vec3, n: Vec3) -> Option<[f32; 3]> {
    let edge = b - a;
    let opp = c - a;
    let den = edge.cross(opp).dot(n);
    if den.abs() < 1e-10 {
        return None;
    }
    let y = (x - a).cross(opp).dot(n) / den;
    let z = edge.cross(x - a).dot(n) / den;
    let t = 1.0 - y - z;
    if t < -1e-4 || y < -1e-4 || z < -1e-4 {
        return None;
    }
    Some([t, y, z])
}

fn self_contact(w: &mut Work, p: &mut Sheet, s: &Surface) {
    let n = p.n as usize;
    let words = n.div_ceil(32);
    for stitch in &p.weld[..p.seams as usize] {
        if stitch.cause != 0 {
            continue;
        }
        let a = stitch.a as usize;
        let b = stitch.b as usize;
        for i in 0..words {
            let union = w.around[a][i] | w.around[b][i];
            w.around[a][i] = union;
            w.around[b][i] = union;
        }
    }
    let mut max_r = 0.0f32;
    for t in &w.materials[..n] {
        max_r = max_r.max(t[1]);
    }
    let mut node_low = vec![Vec3::ZERO; n];
    let mut node_high = vec![Vec3::ZERO; n];
    for i in 0..n {
        let u = w.x[i];
        let v = if s.continuous { p.x[i] } else { u };
        node_low[i] = u.min(v);
        node_high[i] = u.max(v);
    }
    for f in 0..s.triangles as usize {
        let a = s.faces[3 * f] as usize;
        let b = s.faces[3 * f + 1] as usize;
        let c = s.faces[3 * f + 2] as usize;
        let x = w.x[a];
        let y = w.x[b];
        let z = w.x[c];
        let q = (y - x).cross(z - x);
        if q.length_squared() < 1e-14 {
            continue;
        }
        let norm = q * (1.0 / vec_len(q));
        let skin = (w.materials[a][1] + w.materials[b][1] + w.materials[c][1]) * (1.0 / 3.0);
        let gap = Vec3::splat(max_r + skin);
        let low = x.min(y).min(z) - gap;
        let high = x.max(y).max(z) + gap;
        for i in 0..n {
            let l = node_low[i];
            let h = node_high[i];
            if l.x > high.x
                || h.x < low.x
                || l.y > high.y
                || h.y < low.y
                || l.z > high.z
                || h.z < low.z
            {
                continue;
            }
            let mask = &w.around[i];
            if mask[a / 32] & (1 << (a & 31)) != 0
                || mask[b / 32] & (1 << (b & 31)) != 0
                || mask[c / 32] & (1 << (c & 31)) != 0
            {
                continue;
            }
            let u = w.x[i];
            p.stats.checks += 1;
            let distance = (u - x).dot(norm);
            let old = (p.x[i] - p.x[a]).dot(norm);
            let side = 1.0f32.copysign(if old.abs() > 1e-6 { old } else { distance });
            let depth = w.materials[i][1] + skin - distance * side;
            if depth <= 0.0 {
                continue;
            }
            let Some([wa, wb, wc]) = triangle_projection(u, x, y, z, norm) else {
                continue;
            };
            let total = w.inverse[i]
                + w.inverse[a] * wa * wa
                + w.inverse[b] * wb * wb
                + w.inverse[c] * wc * wc;
            if total < 1e-10 {
                p.stats.residual = p.stats.residual.max(depth);
                continue;
            }
            let normal = norm * side;
            let motion = p.v[a] * wa + p.v[b] * wb + p.v[c] * wc;
            if !record(
                w,
                p,
                i,
                Contact {
                    normal,
                    motion,
                    depth,
                },
            ) {
                return;
            }
            let move_by = normal * (depth / total);
            w.x[i] += move_by * w.inverse[i];
            w.x[a] -= move_by * (wa * w.inverse[a]);
            w.x[b] -= move_by * (wb * w.inverse[b]);
            w.x[c] -= move_by * (wc * w.inverse[c]);
            p.stats.self_hits += 1;
            p.stats.sweeps += u32::from(old * distance < 0.0);
            let remain = w.materials[i][1] + skin
                - (w.x[i] - w.x[a] * wa - w.x[b] * wb - w.x[c] * wc).dot(normal);
            p.stats.residual = p.stats.residual.max(remain);
        }
    }
}

fn scene_contact(
    p: &Sheet,
    s: &Surface,
    i: usize,
    to: Vec3,
    radius: f32,
    physics: &Physics,
    terrain: &Terrain,
) -> Option<Contact> {
    let delta = to - p.x[i];
    let sweep = s.continuous && delta.length_squared() > 1e-12;
    let filter = QueryFilter {
        layer: s.collision_group,
        mask: s.collision_mask,
        ignore: Some(p.owner.clone()),
        sensors: false,
        terrain: false,
        limit: 1,
        hit_regions: false,
        subtick: None,
    };
    let query = if sweep {
        PhysicsQuery::Sweep {
            shape: Shape::Sphere { radius },
            translation: (p.origin + p.x[i]).to_array(),
            rotation: [0.0, 0.0, 0.0, 1.0],
            displacement: delta.to_array(),
            filter,
        }
    } else {
        PhysicsQuery::Overlap {
            shape: Shape::Sphere { radius },
            translation: (p.origin + to).to_array(),
            rotation: [0.0, 0.0, 0.0, 1.0],
            filter,
        }
    };
    let hits = physics.query(terrain, &query).ok()?;
    let hit = hits.first()?;
    let normal = Vec3::from_array(hit.normal);
    let depth = if sweep {
        hit.penetration
            .max(-delta.dot(normal) * (1.0 - hit.fraction))
    } else {
        hit.penetration
    };
    if depth <= 0.0 {
        return None;
    }
    Some(Contact {
        normal,
        depth,
        motion: Vec3::ZERO,
    })
}

#[allow(clippy::too_many_arguments)]
pub fn resolve(
    w: &mut Work,
    p: &mut Sheet,
    c: &PanelFabric,
    s: &Surface,
    phase: u32,
    h: f32,
    records: &BTreeMap<String, EntityClothRecords>,
    physics: &mut Physics,
    terrain: &Terrain,
) {
    if !c.terrain
        && !s.scene_contact
        && !s.self_contact
        && w.collisions.extra.is_empty()
        && w.collisions
            .shapes
            .iter()
            .all(|x| x.body.shape == ObstacleShape::None)
    {
        return;
    }
    w.collisions.hit.fill(Contact::default());
    w.collisions.exchange.fill(Vec3::ZERO);
    let n = p.n as usize;
    if s.self_contact {
        self_contact(w, p, s);
    }
    if c.terrain && terrain.has_ground() {
        for i in 0..n {
            w.collisions.ground[i] =
                GroundSample::sample(terrain, p.origin + p.x[i], p.origin + w.x[i]);
        }
    } else {
        w.collisions.ground.fill(GroundSample::default());
    }
    let mut start = [Obstacle::default(); 3];
    let mut end = start;
    for k in 0..3 {
        let m = w.collisions.shapes[k];
        if m.body.shape == ObstacleShape::None {
            continue;
        }
        start[k] = m.at(phase as f32 / p.substeps as f32);
        end[k] = m.at((phase + 1) as f32 / p.substeps as f32);
        let support_id = if k == 0 {
            None
        } else {
            c.supports[k - 1].as_deref()
        };
        if s.continuous && end[k].shape == ObstacleShape::Capsule {
            facet::capsule(w, p, s, start[k], end[k], support_id, h, records, physics);
        }
        if k > 0 {
            sphere_faces(w, p, s, start[k], end[k], support_id, h, records, physics);
        }
    }
    let extra_len = w.collisions.extra.len();
    for i in 0..n {
        if w.inverse[i] == 0.0 {
            continue;
        }
        let thickness = w.materials[i][1];
        if s.scene_contact {
            p.stats.checks += 1;
            if let Some(hit) = scene_contact(p, s, i, w.x[i], thickness, physics, terrain)
                && record(w, p, i, hit)
            {
                w.x[i] += hit.normal * hit.depth;
                p.stats.sweeps += u32::from(s.continuous);
            }
        }
        for k in 0..3 {
            if end[k].shape == ObstacleShape::None {
                continue;
            }
            p.stats.checks += 1;
            let arm = w.x[i] - end[k].center;
            let local = unrotate_xyzw(arm, end[k].q);
            let mut hit = end[k].project_local(arm, local, thickness);
            if s.continuous
                && let Some(sw) = swept(start[k], end[k], p.x[i], local, thickness)
                && sw.depth >= hit.depth
            {
                hit = sw;
                p.stats.sweeps += 1;
            }
            if record(w, p, i, hit) {
                w.collisions.paired[i] |= k != 0;
                w.x[i] += hit.normal * hit.depth;
            }
        }
        for ei in 0..extra_len {
            let obs = w.collisions.extra[ei];
            p.stats.checks += 1;
            let hit = obs.project(w.x[i], thickness);
            if record(w, p, i, hit) {
                w.x[i] += hit.normal * hit.depth;
            }
        }
        let g = w.collisions.ground[i];
        if g.has_ground {
            let depth = if g.below {
                w.x[i].y + thickness - (g.height - p.origin.y)
            } else {
                g.height - p.origin.y + thickness - w.x[i].y
            };
            if record(
                w,
                p,
                i,
                Contact {
                    normal: g.normal,
                    motion: Vec3::ZERO,
                    depth,
                },
            ) {
                w.x[i].y += if g.below { -depth } else { depth };
            }
        }
        if phase + 1 == p.substeps {
            for shape in &end {
                if shape.shape != ObstacleShape::None {
                    p.stats.residual = p
                        .stats
                        .residual
                        .max(shape.project(w.x[i], thickness).depth);
                }
            }
            for ei in 0..extra_len {
                let obs = w.collisions.extra[ei];
                p.stats.residual = p.stats.residual.max(obs.project(w.x[i], thickness).depth);
            }
        }
    }
    if s.continuous {
        if phase + 1 == p.substeps
            && w.collisions.group_normal != Vec3::ZERO
            && p.stats.exhausted == 0
            && p.stats.contacts > 0
        {
            coupled::finish(w, p, s, c, h, records, physics);
        }
        for shape in end {
            if shape.shape == ObstacleShape::Box {
                box_faces(w, p, s, shape);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn sphere_faces(
    w: &mut Work,
    p: &mut Sheet,
    s: &Surface,
    from: Obstacle,
    to: Obstacle,
    support_id: Option<&str>,
    h: f32,
    records: &BTreeMap<String, EntityClothRecords>,
    physics: &mut Physics,
) {
    if to.shape != ObstacleShape::Sphere {
        return;
    }
    let mut reaction = Vec3::ZERO;
    let feedback = s.return_impulse > 0.0
        && p.authority
        && support_id.is_some_and(|id| authorized(&p.owner, id, records, physics));
    let body_inv = if feedback {
        support_id
            .and_then(|id| physics.body(id))
            .map_or(0.0, |b| 1.0 / b.mass)
    } else {
        0.0
    };
    for k in 0..s.triangles as usize {
        let i = s.faces[k * 3] as usize;
        let j = s.faces[k * 3 + 1] as usize;
        let l = s.faces[k * 3 + 2] as usize;
        let a = w.x[i];
        let b = w.x[j];
        let c = w.x[l];
        let cross = (b - a).cross(c - a);
        if cross.length_squared() < 1e-13 {
            continue;
        }
        let n = cross * (1.0 / vec_len(cross));
        let d = (to.center - a).dot(n);
        let old = (from.center - p.x[i]).dot(n);
        let direction = if s.continuous { old } else { d };
        let normal = n * (-1.0f32).copysign(-direction);
        let extent = to.half.x + (w.materials[i][1] + w.materials[j][1] + w.materials[l][1]) / 3.0;
        let depth = extent + (to.center - a).dot(normal);
        if depth <= 0.0 {
            continue;
        }
        let crossing = old * d < 0.0 && s.continuous;
        let hit = if crossing {
            let factor = old / (old - d);
            (from.center - p.x[i]) * (1.0 - factor) + (to.center - a) * factor + a
        } else {
            to.center
        };
        p.stats.checks += 1;
        let Some([u, v, r]) = triangle_projection(hit, a, b, c, n) else {
            continue;
        };
        let total = u * u * w.inverse[i] + v * v * w.inverse[j] + r * r * w.inverse[l];
        if total < 1e-9 {
            continue;
        }
        let idx = if u >= v && u >= r {
            i
        } else if v >= r {
            j
        } else {
            l
        };
        if !record(
            w,
            p,
            idx,
            Contact {
                normal,
                depth,
                motion: to.linear,
            },
        ) {
            break;
        }
        let dl = normal * (depth / total);
        w.x[i] += dl * (u * w.inverse[i]);
        w.x[j] += dl * (v * w.inverse[j]);
        w.x[l] += dl * (r * w.inverse[l]);
        reaction -= dl * (total / (h * (total + body_inv)));
        p.stats.sweeps += u32::from(crossing);
        p.stats.residual = p
            .stats
            .residual
            .max((to.center - w.x[i] * u - w.x[j] * v - w.x[l] * r).dot(normal) + extent);
    }
    if feedback
        && reaction.length_squared() > 0.0
        && let Some(id) = support_id
    {
        let impulse = vec_limit(reaction * s.return_impulse, 150.0);
        let _ = physics.apply(id, BodyAction::Impulse(impulse.to_array()));
    }
}

#[derive(Default)]
struct Plane {
    n: Vec3,
    correction: f32,
    distance: f32,
}

impl Plane {
    fn axis(&mut self, axis: Vec3, xyz: [Vec3; 3], half: Vec3, margin: f32) -> bool {
        let squared = axis.length_squared();
        if squared < 1e-12 {
            return true;
        }
        let norm = axis * (1.0 / sqrt_f32(squared));
        let [a, b, c] = xyz.map(|v| v.dot(norm));
        let low = a.min(b).min(c);
        let high = a.max(b).max(c);
        let support =
            norm.x.abs() * half.x + norm.y.abs() * half.y + norm.z.abs() * half.z + margin;
        let depth = support - low.max(-high);
        if depth <= 1e-6 {
            return false;
        }
        if depth < self.correction {
            self.n = if low + high >= 0.0 { norm } else { -norm };
            self.distance = support;
            self.correction = depth;
        }
        true
    }
}

fn box_plane(xyz: [Vec3; 3], half: Vec3, margin: f32) -> Option<Plane> {
    let [a, b, c] = xyz;
    let x = half.x + margin;
    let y = half.y + margin;
    let z = half.z + margin;
    if a.x.min(b.x).min(c.x) >= x
        || a.x.max(b.x).max(c.x) <= -x
        || a.y.min(b.y).min(c.y) >= y
        || a.y.max(b.y).max(c.y) <= -y
        || a.z.min(b.z).min(c.z) >= z
        || a.z.max(b.z).max(c.z) <= -z
    {
        return None;
    }
    let mut plane = Plane {
        correction: f32::MAX,
        ..Default::default()
    };
    let axes = [Vec3::X, Vec3::Y, Vec3::Z];
    for dir in axes {
        if !plane.axis(dir, xyz, half, margin) {
            return None;
        }
    }
    if !plane.axis((b - a).cross(c - a), xyz, half, margin) {
        return None;
    }
    for edge in [b - a, c - b, a - c] {
        for dir in axes {
            if !plane.axis(edge.cross(dir), xyz, half, margin) {
                return None;
            }
        }
    }
    Some(plane)
}

fn box_faces(w: &mut Work, p: &mut Sheet, s: &Surface, shape: Obstacle) {
    let n = p.n as usize;
    let mut local = vec![Vec3::ZERO; n];
    for i in 0..n {
        local[i] = unrotate_xyzw(w.x[i] - shape.center, shape.q);
    }
    for f in 0..s.triangles as usize {
        let ids = [0, 1, 2].map(|c| s.faces[3 * f + c] as usize);
        let [a, b, c] = ids;
        let radius = w.materials[a][1]
            .min(w.materials[b][1])
            .min(w.materials[c][1]);
        let xyz = ids.map(|i| local[i]);
        p.stats.checks += 1;
        let Some(plane) = box_plane(xyz, shape.half, radius) else {
            continue;
        };
        let n = rotate_xyzw(plane.n, shape.q);
        for i in ids {
            let depth = plane.distance - local[i].dot(plane.n);
            if depth <= 1e-6 {
                continue;
            }
            if w.inverse[i] == 0.0 {
                p.stats.residual = p.stats.residual.max(depth);
                continue;
            }
            let hit = Contact {
                depth,
                normal: n,
                motion: shape.linear + shape.angular.cross(w.x[i] - shape.center),
            };
            if !record(w, p, i, hit) {
                return;
            }
            w.x[i] += n * depth;
            local[i] += plane.n * depth;
        }
    }
}
