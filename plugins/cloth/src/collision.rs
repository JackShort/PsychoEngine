// Swept motion in each collider's local frame. Character support shapes
// are explicit. Optional scene casts cover other rigid and mesh geometry.
#[path = "coupled.rs"]
mod coupled;
#[path = "facet.rs"]
mod facet;

use crate::{
    Config,
    contact::{Contact, Obstacle},
    indexed::*,
    math::*,
    psy,
    records::Surface,
    surface::Work,
};

#[derive(Copy, Clone, Default)]
struct Motion {
    body: Obstacle,
    before: V,
    rotation: Quat,
}
pub struct World {
    shapes: [Motion; 3],
    group_normal: V,
    paired: [bool; VERTS],
    initial: [V; VERTS],
    ground: [psy::Surface; VERTS],
    pub hit: [Contact; VERTS],
    pub exchange: [V; VERTS],
}
fn rotation(a: Quat, b: Quat, t: f32) -> Quat {
    let dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    let mut q = [0.; 4];
    let mut n = 0.;
    for i in 0..4 {
        q[i] = a[i] * (1. - t) + b[i] * t.copysign(dot);
        n += q[i] * q[i];
    }
    q.map(|v| v / root(n).max(1e-8))
}
impl World {
    pub fn init(
        &mut self,
        p: &mut Sheet,
        c: &Config,
        s: &Surface,
        shift: V,
        reset: bool,
        tick: u32,
    ) -> Result<(), i32> {
        let ids = [
            if c.collide_owner != 0 { p.owner } else { 0 },
            c.supports[0],
            c.supports[1],
        ];
        for (i, id) in ids.into_iter().enumerate() {
            let mut shape = Obstacle::filtered(id, s.collision_group, s.collision_mask);
            if shape.shape == 0 {
                p.previous[i] = Tracked::default();
                continue;
            }
            shape.center -= p.origin;
            let old = p.previous[i];
            let history = old.id == id && !reset;
            let (mut last, mut q) = if history {
                (old.center + shift, old.rotation)
            } else {
                (shape.center, shape.q)
            };
            let mut start_tick = 0u32;
            let sample = psy::key("SupportStart");
            // A new support has no committed history. A project may attach
            // its actual pre-integration pose for this exact simulation tick.
            // Do not extrapolate from a post-contact velocity, sweep a
            // respawn or replace an already tracked trajectory.
            let seeded = i > 0
                && s.continuous != 0
                && !history
                && (!reset || p.tick == 0)
                && psy::get(id, sample, psy::key("tick"), &mut start_tick)
                && start_tick == tick;
            if seeded {
                let mut x = [0f32; 3];
                if !psy::get(id, sample, psy::key("translation"), &mut x)
                    || !psy::get(id, sample, psy::key("rotation"), &mut q)
                {
                    return Err(92);
                }
                last = V::from(x) - p.origin;
                let norm = q.iter().map(|v| v * v).sum::<f32>();
                if !(0.999..=1.001).contains(&norm) || (shape.center - last).sq() > 0.8001 * 0.8001
                {
                    return Err(92);
                }
            }
            if history || seeded {
                let measured = (shape.center - last) * 60.;
                if measured.sq() > 1e-8 {
                    shape.linear = measured.limit(48.);
                }
            }
            p.previous[i] = Tracked {
                id,
                center: shape.center,
                rotation: shape.q,
            };
            self.shapes[i] = Motion {
                body: shape,
                before: last,
                rotation: q,
            };
        }
        if s.continuous != 0 {
            coupled::begin(self, p);
        }
        Ok(())
    }
}

// Earliest ray/round cap intersection. Works on non-normalized displacements.
fn enter(a: V, d: V, r: f32) -> f32 {
    let q = d.sq();
    let b = d.dot(a);
    let c = a.sq() - r * r;
    let disc = b * b - q * c;
    if c < 0. || q < 1e-10 || b >= 0. || disc < 0. {
        return 2.;
    }
    (-b - root(disc)) / q
}
#[inline(always)]
fn past(start: f32, finish: f32, extent: f32) -> bool {
    (start > extent && finish > extent) || (start < -extent && finish < -extent)
}

fn sweep_round(a: V, b: V, half: f32, r: f32) -> Option<(V, V)> {
    // The same local linear sweep drives both the exact ray and its bound.
    // Reject a pair of endpoints only when one common separating slab exists.
    let bound = r + 1e-5;
    if past(a.0, b.0, bound) || past(a.2, b.2, bound) || past(a.1, b.1, bound + half) {
        return None;
    }
    let d = b - a;
    let centre = V(0., half, 0.);
    let mut t = enter(a - centre, d, r);
    if half > 0. {
        t = t.min(enter(a + centre, d, r));
        let side = enter(V(a.0, 0., a.2), V(d.0, 0., d.2), r);
        if (a.1 + d.1 * side).abs() < half {
            t = t.min(side);
        }
    }
    if !(0.0..=1.).contains(&t) {
        return None;
    }
    let pt = a + d * t;
    let normal = pt - V(0., pt.1.clamp(-half, half), 0.);
    Some((pt, normal * (1. / normal.len().max(1e-9))))
}
fn sweep_box(a: V, b: V, h: V) -> Option<(V, V)> {
    let mut lo = 0f32;
    let mut hi = 1f32;
    let mut normal = [0.; 3];
    let from = a.xyz();
    let d = (b - a).xyz();
    let r = h.xyz();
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
            normal = [0.; 3];
            normal[i] = (-1f32).copysign(-d[i]);
        }
        hi = hi.min(t0.max(t1));
        if lo > hi {
            return None;
        }
    }
    if normal == [0.; 3] {
        return None;
    }
    Some((a + (b - a) * lo, V::from(normal)))
}
impl Motion {
    fn at(self, t: f32) -> Obstacle {
        Obstacle {
            center: self.before + (self.body.center - self.before) * t,
            q: rotation(self.rotation, self.body.q, t),
            ..self.body
        }
    }
}
fn swept(old: Obstacle, now: Obstacle, a: V, end: V, margin: f32) -> Option<Contact> {
    let start = (a - old.center).unrotate(old.q);
    let h = now.half;
    let (pt, n) = match now.shape {
        psy::BOX => sweep_box(start, end, h + V(margin, margin, margin)),
        psy::CAPSULE => sweep_round(start, end, h.1, h.0 + margin),
        _ => sweep_round(start, end, 0., h.0 + margin),
    }?;
    let depth = (pt - end).dot(n);
    if depth <= 0. {
        return None;
    }
    Some(Contact {
        normal: n.rotate(now.q),
        depth,
        motion: now.linear + now.angular.cross(pt.rotate(now.q)),
    })
}

fn record(w: &mut Work, p: &mut Sheet, i: usize, hit: Contact) -> bool {
    if hit.depth <= 0. {
        return false;
    }
    if p.stats.contacts >= p.limit {
        if p.stats.exhausted == 0 {
            p.stats.first_rejected = i as u32;
            p.stats.exhausted = 1;
            p.stats.limiting = 4;
        }
        // Some loops stop on the first rejection. This is an observed
        // count only. The full unconstrained path must be measured again.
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

fn triangle_projection(x: V, a: V, b: V, c: V, n: V) -> Option<[f32; 3]> {
    let edge = b - a;
    let opp = c - a;
    let den = edge.cross(opp).dot(n);
    if den.abs() < 1e-10 {
        return None;
    }
    let y = (x - a).cross(opp).dot(n) / den;
    let z = edge.cross(x - a).dot(n) / den;
    let t = 1. - y - z;
    if t < -1e-4 || y < -1e-4 || z < -1e-4 {
        return None;
    }
    Some([t, y, z])
}
fn self_contact(w: &mut Work, p: &mut Sheet, s: &Surface) {
    // Exclude triangles sharing an incident edge with this vertex. Matched
    // vertices at intact seams are also one topological neighborhood.
    for stitch in &p.weld[..p.seams as usize] {
        if stitch.cause != 0 {
            continue;
        }
        let a = stitch.a as usize;
        let b = stitch.b as usize;
        for i in 0..3 {
            let union = w.around[a][i] | w.around[b][i];
            w.around[a][i] = union;
            w.around[b][i] = union;
        }
    }
    let n = p.n as usize;
    let mut max_r = 0f32;
    for t in &w.materials[..n] {
        max_r = max_r.max(t[1]);
    }
    let mut node_low = [ZERO; VERTS];
    let mut node_high = [ZERO; VERTS];
    for i in 0..n {
        let u = w.x[i];
        let v = if s.continuous != 0 { p.x[i] } else { u };
        node_low[i] = V(u.0.min(v.0), u.1.min(v.1), u.2.min(v.2));
        node_high[i] = V(u.0.max(v.0), u.1.max(v.1), u.2.max(v.2));
    }
    for f in 0..s.triangles as usize {
        let a = s.faces[3 * f] as usize;
        let b = s.faces[3 * f + 1] as usize;
        let c = s.faces[3 * f + 2] as usize;
        let x = w.x[a];
        let y = w.x[b];
        let z = w.x[c];
        let q = (y - x).cross(z - x);
        if q.sq() < 1e-14 {
            continue;
        }
        let norm = q * (1. / q.len());
        let skin = (w.materials[a][1] + w.materials[b][1] + w.materials[c][1]) * (1. / 3.);
        let gap = max_r + skin;
        let low = V(
            x.0.min(y.0).min(z.0) - gap,
            x.1.min(y.1).min(z.1) - gap,
            x.2.min(y.2).min(z.2) - gap,
        );
        let high = V(
            x.0.max(y.0).max(z.0) + gap,
            x.1.max(y.1).max(z.1) + gap,
            x.2.max(y.2).max(z.2) + gap,
        );
        for i in 0..n {
            let l = node_low[i];
            let h = node_high[i];
            if l.0 > high.0
                || h.0 < low.0
                || l.1 > high.1
                || h.1 < low.1
                || l.2 > high.2
                || h.2 < low.2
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
            let side = 1f32.copysign(if old.abs() > 1e-6 { old } else { distance });
            let depth = w.materials[i][1] + skin - distance * side;
            if depth <= 0. {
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
            p.stats.sweeps += u32::from(old * distance < 0.);
            let remain = w.materials[i][1] + skin
                - (w.x[i] - w.x[a] * wa - w.x[b] * wb - w.x[c] * wc).dot(normal);
            p.stats.residual = p.stats.residual.max(remain);
        }
    }
}

fn scene_contact(p: &Sheet, s: &Surface, i: usize, to: V, radius: f32) -> Option<Contact> {
    let delta = to - p.x[i];
    let sweep = s.continuous != 0 && delta.sq() > 1e-12;
    let query = psy::Query {
        kind: if sweep { psy::SWEEP } else { psy::OVERLAP },
        shape: psy::SPHERE,
        dimensions: [radius, 0., 0.],
        position: (p.origin + if sweep { p.x[i] } else { to }).xyz(),
        rotation: [0., 0., 0., 1.],
        displacement: if sweep { delta.xyz() } else { [0.; 3] },
        layer: s.collision_group,
        mask: s.collision_mask,
        ignore: p.owner,
        flags: 0,
    };
    let mut heads = [psy::Hit::default(); 1];
    if psy::cast(&query, &mut heads) == 0 {
        return None;
    }
    let hit = heads[0];
    let normal = V::from(hit.normal);
    let depth = if sweep {
        hit.penetration
            .max(-delta.dot(normal) * (1. - hit.fraction))
    } else {
        hit.penetration
    };
    if depth <= 0. {
        return None;
    }
    Some(Contact {
        normal,
        depth,
        motion: ZERO,
    })
}

pub fn resolve(w: &mut Work, p: &mut Sheet, c: &Config, s: &Surface, phase: u32, h: f32) {
    // Each sheet starts the tick with zeroed work. Collision controls
    // and shape membership remain fixed through its substeps.
    if c.terrain == 0
        && s.scene_contact == 0
        && s.self_contact == 0
        && w.collisions.shapes.iter().all(|x| x.body.shape == 0)
    {
        return;
    }
    w.collisions.hit.fill(Contact::default());
    w.collisions.exchange.fill(ZERO);
    let n = p.n as usize;
    if s.self_contact != 0 {
        self_contact(w, p, s);
    }
    if c.terrain != 0 {
        let mut points = [[0.; 2]; VERTS];
        for i in 0..n {
            points[i] = [p.origin.0 + w.x[i].0, p.origin.2 + w.x[i].2];
        }
        psy::surface(&points[..n], &mut w.collisions.ground[..n]);
    }
    let mut start = [Obstacle::default(); 3];
    let mut end = start;
    for k in 0..3 {
        let m = w.collisions.shapes[k];
        if m.body.shape == 0 {
            continue;
        }
        start[k] = m.at(phase as f32 / p.substeps as f32);
        end[k] = m.at((phase + 1) as f32 / p.substeps as f32);
        if s.continuous != 0 && end[k].shape == psy::CAPSULE {
            let id = if k == 0 { 0 } else { c.supports[k - 1] };
            facet::capsule(w, p, s, start[k], end[k], id, h);
        }
        if k > 0 {
            sphere_faces(w, p, s, start[k], end[k], c.supports[k - 1], h);
        }
    }
    for i in 0..n {
        if w.inverse[i] == 0. {
            continue;
        }
        let thickness = w.materials[i][1];
        if s.scene_contact != 0 {
            p.stats.checks += 1;
            if let Some(hit) = scene_contact(p, s, i, w.x[i], thickness) {
                if record(w, p, i, hit) {
                    w.x[i] += hit.normal * hit.depth;
                    p.stats.sweeps += s.continuous;
                }
            }
        }
        for k in 0..3 {
            if end[k].shape == 0 {
                continue;
            }
            p.stats.checks += 1;
            let arm = w.x[i] - end[k].center;
            let local = arm.unrotate(end[k].q);
            let mut hit = end[k].project_local(arm, local, thickness);
            if s.continuous != 0 {
                if let Some(swept) = swept(start[k], end[k], p.x[i], local, thickness) {
                    if swept.depth >= hit.depth {
                        hit = swept;
                        p.stats.sweeps += 1;
                    }
                }
            }
            if record(w, p, i, hit) {
                w.collisions.paired[i] |= k != 0;
                w.x[i] += hit.normal * hit.depth;
            }
        }
        let g = w.collisions.ground[i];
        if g.ground != 0 {
            let depth = g.height - p.origin.1 + thickness - w.x[i].1;
            if record(
                w,
                p,
                i,
                Contact {
                    normal: V::from(g.normal),
                    motion: ZERO,
                    depth,
                },
            ) {
                w.x[i].1 += depth;
            }
        }
        if phase + 1 == p.substeps {
            for shape in &end {
                if shape.shape != 0 {
                    p.stats.residual = p.stats.residual.max(shape.project(w.x[i], thickness).depth);
                }
            }
        }
    }
    if s.continuous != 0 {
        if phase + 1 == p.substeps
            && w.collisions.group_normal != ZERO
            && p.stats.exhausted == 0
            && p.stats.contacts > 0
        {
            coupled::finish(w, p, s, c, h);
        }
        for shape in end {
            if shape.shape == psy::BOX {
                box_faces(w, p, s, shape);
            }
        }
    }
}

// Sphere-to-face contact catches small props between widely spaced
// particles. Only the selected triangles participate. A true aperture
// therefore admits a ball without a hidden rectangular collision plane.
fn sphere_faces(
    w: &mut Work,
    p: &mut Sheet,
    s: &Surface,
    from: Obstacle,
    to: Obstacle,
    id: u32,
    h: f32,
) {
    if to.shape != psy::SPHERE {
        return;
    }
    let mut reaction = ZERO;
    let feedback =
        s.return_impulse > 0. && p.authority != 0 && crate::surface::authorized(p.owner, id);
    let body_inv = if feedback {
        1. / psy::body(id).unwrap().mass
    } else {
        0.
    };
    for k in 0..s.triangles as usize {
        let i = s.faces[k * 3] as usize;
        let j = s.faces[k * 3 + 1] as usize;
        let l = s.faces[k * 3 + 2] as usize;
        let a = w.x[i];
        let b = w.x[j];
        let c = w.x[l];
        let cross = (b - a).cross(c - a);
        if cross.sq() < 1e-13 {
            continue;
        }
        let n = cross * (1. / cross.len());
        let d = (to.center - a).dot(n);
        let old = (from.center - p.x[i]).dot(n);
        let direction = if s.continuous != 0 { old } else { d };
        let normal = n * (-1f32).copysign(-direction);
        let extent = to.half.0 + (w.materials[i][1] + w.materials[j][1] + w.materials[l][1]) / 3.;
        let depth = extent + (to.center - a).dot(normal);
        if depth <= 0. {
            continue;
        }
        let crossing = old * d < 0. && s.continuous != 0;
        let hit = if crossing {
            let factor = old / (old - d);
            (from.center - p.x[i]) * (1. - factor) + (to.center - a) * factor + a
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
        // This is a post-integration hook. Rigid positions are final for
        // this tick, so the cloth alone removes the overlap. Only the
        // velocity impulse uses the reduced mass of both participants.
        reaction -= dl * (total / (h * (total + body_inv)));
        p.stats.sweeps += u32::from(crossing);
        p.stats.residual = p
            .stats
            .residual
            .max((to.center - w.x[i] * u - w.x[j] * v - w.x[l] * r).dot(normal) + extent);
    }
    if feedback && reaction.sq() > 0. {
        psy::impulse(id, (reaction * s.return_impulse).limit(150.).xyz());
    }
}

// A triangle can cut across a box edge even when all three particles
// clear both faces. Test the facet in box space. The separating directions
// are the three box axes, the facet normal and the nine edge cross products.
// Use the least corrective common plane, so the entire triangle clears the
// obstacle, including points away from its centroid and edge midpoints.
#[derive(Default)]
struct Plane {
    n: V,
    correction: f32,
    distance: f32,
}
impl Plane {
    fn axis(&mut self, axis: V, xyz: [V; 3], half: V, margin: f32) -> bool {
        let squared = axis.sq();
        if squared < 1e-12 {
            return true;
        }
        let norm = axis * (1. / root(squared));
        let [a, b, c] = xyz.map(|v| v.dot(norm));
        let low = a.min(b).min(c);
        let high = a.max(b).max(c);
        let support =
            norm.0.abs() * half.0 + norm.1.abs() * half.1 + norm.2.abs() * half.2 + margin;
        let depth = support - low.max(-high);
        if depth <= 0.000001 {
            return false;
        }
        if depth < self.correction {
            self.n = if low + high >= 0. { norm } else { norm * (-1.) };
            self.distance = support;
            self.correction = depth;
        }
        true
    }
}
fn box_plane(xyz: [V; 3], half: V, margin: f32) -> Option<Plane> {
    let [a, b, c] = xyz;
    let x = half.0 + margin;
    let y = half.1 + margin;
    let z = half.2 + margin;
    if a.0.min(b.0).min(c.0) >= x
        || a.0.max(b.0).max(c.0) <= -x
        || a.1.min(b.1).min(c.1) >= y
        || a.1.max(b.1).max(c.1) <= -y
        || a.2.min(b.2).min(c.2) >= z
        || a.2.max(b.2).max(c.2) <= -z
    {
        return None;
    }
    let mut plane = Plane {
        correction: f32::MAX,
        ..Default::default()
    };
    let axes = [V(1., 0., 0.), V(0., 1., 0.), V(0., 0., 1.)];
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
    let mut local = [ZERO; VERTS];
    for i in 0..p.n as usize {
        local[i] = (w.x[i] - shape.center).unrotate(shape.q);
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
        let n = plane.n.rotate(shape.q);
        for i in ids {
            let depth = plane.distance - local[i].dot(plane.n);
            if depth <= 1e-6 {
                continue;
            }
            if w.inverse[i] == 0. {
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
