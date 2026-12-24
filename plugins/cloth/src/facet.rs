//! Swept capsule-to-triangle collision recovery for indexed cloth meshes.

use crate::collision::{Sheet, record};
use crate::contact::{Contact, Obstacle};
use crate::records::{EntityClothRecords, Surface};
use crate::schema::{rotate_xyzw, unrotate_xyzw, vec_len, vec_limit};
use crate::surface::{Work, authorized};
use glam::Vec3;
use std::collections::BTreeMap;
use world::Physics;
use world::physics::BodyAction;

struct Interval(f32, f32);

impl Interval {
    #[inline]
    fn trim(&mut self, a: f32, b: f32) -> bool {
        if a < 0.0 {
            if b < 0.0 {
                return false;
            }
            self.0 = self.0.max(a / (a - b));
        } else if b < 0.0 {
            self.1 = self.1.min(a / (a - b));
        }
        self.0 <= self.1
    }
}

fn rim_overlap(tri: [Vec3; 3], axis: Vec3, delta: Vec3, radius: f32) -> bool {
    let axial_scale = 1.0 / axis.length_squared().max(1e-12);
    let travel_scale = 1.0 / delta.length_squared().max(1e-12);
    for point in tri {
        let u = (point.dot(axis) * axial_scale).clamp(-1.0, 1.0);
        let arm = point - axis * u;
        let t = (-arm.dot(delta) * travel_scale).clamp(0.0, 1.0);
        if (arm + delta * t).length_squared() < radius * radius {
            return true;
        }
    }
    let radius2 = (radius + 1e-6) * (radius + 1e-6);
    let separated = |n: Vec3| {
        let a = tri[0].dot(n);
        let b = tri[1].dot(n);
        let c = tri[2].dot(n);
        let travel = -delta.dot(n);
        let half = axis.dot(n).abs();
        let gap =
            (a.min(b).min(c) - travel.max(0.0)).max(travel.min(0.0) - a.max(b).max(c)) - half;
        gap > 0.0 && gap * gap > radius2 * n.length_squared()
    };
    let distance = |v: Vec3, p: Vec3, e: Vec3| {
        let r = v - p;
        r - e * (r.dot(e) / e.length_squared().max(1e-12)).clamp(0.0, 1.0)
    };
    let [a, b, c] = tri;
    if separated(axis.cross(delta)) || separated((b - a).cross(c - a)) {
        return false;
    }
    let bottom = -axis;
    let exit = -delta;
    for (p, q) in [(a, b), (b, c), (c, a)] {
        let edge = q - p;
        if separated(edge.cross(axis)) || separated(edge.cross(delta)) {
            return false;
        }
        for tip in [axis, bottom] {
            if separated(distance(p, tip, exit))
                || separated(distance(tip, p, edge))
                || separated(distance(tip + exit, p, edge))
            {
                return false;
            }
        }
        for root in [bottom, bottom + exit] {
            if separated(distance(p, root, axis * 2.0)) {
                return false;
            }
        }
    }
    true
}

#[inline(always)]
fn outside(a: f32, b: f32, c: f32, movement: f32, half: f32, radius: f32) -> bool {
    let r = half.abs() + radius + (1.0 + movement.abs()) * 2e-5;
    let hi = r - movement.min(0.0);
    let lo = -r - movement.max(0.0);
    (a > hi && b > hi && c > hi) || (a < lo && b < lo && c < lo)
}

fn plane(tri: [Vec3; 3], delta: Vec3, axis: Vec3, radius: f32) -> Option<(Vec3, f32)> {
    let [a, b, c] = tri;
    if outside(a.x, b.x, c.x, delta.x, axis.x, radius)
        || outside(a.z, b.z, c.z, delta.z, axis.z, radius)
        || outside(a.y, b.y, c.y, delta.y, axis.y, radius)
    {
        return None;
    }
    let raw = (b - a).cross(c - a);
    if raw.length_squared() < 1e-14 {
        return None;
    }
    let raw_len = vec_len(raw);
    let unit = raw * (1.0 / raw_len);
    let normal = unit * 1.0f32.copysign(unit.dot(a));
    let advance = -normal.dot(delta);
    if advance <= 1e-6 {
        return None;
    }
    let distance = normal.dot(a);
    let axial = normal.dot(axis);
    let extent = radius + axial.abs();
    if distance > advance + extent + 1e-6 {
        return None;
    }
    let d = distance - radius.min(distance);
    let t0 = (d + axial) / advance;
    let t1 = (d - axial) / advance;
    let mut domain = Interval(0.0, 1.0);
    if !domain.trim(t0 + 1e-5, t1 + 1e-5) || !domain.trim(1.00001 - t0, 1.00001 - t1) {
        return None;
    }
    let lo = -axis - delta * t0;
    let hi = axis - delta * t1;
    let mut centre = Interval(domain.0, domain.1);
    let mut direct = true;
    let eps = raw_len * 1e-5;
    for (x, y) in [(a, b), (b, c), (c, a)] {
        let side = unit.cross(y - x);
        direct = direct && centre.trim((lo - x).dot(side) + eps, (hi - x).dot(side) + eps);
        let skin = radius * vec_len(side) + eps;
        let slide = (-delta.dot(side)).max(0.0);
        if !domain.trim(
            (lo - x).dot(side) + skin + slide * (1.0 - t0).max(0.0),
            (hi - x).dot(side) + skin + slide * (1.0 - t1).max(0.0),
        ) {
            return None;
        }
    }
    if !direct && !rim_overlap(tri, axis, delta, radius) {
        return None;
    }
    Some((normal, extent))
}

#[allow(clippy::too_many_arguments)]
pub fn capsule(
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
    let count = p.n as usize;
    let radius = to.half.x;
    let axis = rotate_xyzw(Vec3::new(0.0, to.half.y, 0.0), to.q);
    let mut prior = vec![Vec3::ZERO; count];
    let mut motion = vec![Vec3::ZERO; count];
    let side = axis.cross(to.center - from.center);
    let side = if side.length_squared() > 1e-10 {
        side * (1.0 / vec_len(side))
    } else {
        Vec3::ZERO
    };
    let width = axis.dot(side).abs();
    let mut cross_track = vec![0.0f32; count];
    let mut peak = 0.0f32;
    let same = from.q == to.q;
    for i in 0..count {
        let rel = p.x[i] - from.center;
        prior[i] = if same {
            rel
        } else {
            rotate_xyzw(unrotate_xyzw(rel, from.q), to.q)
        };
        cross_track[i] = prior[i].dot(side);
        motion[i] = w.x[i] - to.center - prior[i];
        peak = peak.max(motion[i].length_squared());
    }
    if peak < 0.25 * radius * radius {
        return;
    }
    let feedback = s.return_impulse > 0.0
        && p.authority
        && support_id.is_some_and(|id| authorized(&p.owner, id, records, physics));
    let mut reaction = Vec3::ZERO;
    let mut mass = 0.0f32;
    let mut touched = vec![false; count];
    for f in 0..s.triangles as usize {
        let ids = [0, 1, 2].map(|j| s.faces[f * 3 + j] as usize);
        let [a, b, c] = ids;
        let delta = (motion[a] + motion[b] + motion[c]) * (1.0 / 3.0);
        if delta.length_squared() < 0.25 * radius * radius {
            continue;
        }
        let pad = w.materials[a][1]
            .min(w.materials[b][1])
            .min(w.materials[c][1]);
        p.stats.checks += 1;
        if outside(
            cross_track[a],
            cross_track[b],
            cross_track[c],
            delta.dot(side),
            width,
            radius + pad,
        ) {
            continue;
        }
        let Some((normal, offset)) = plane(ids.map(|i| prior[i]), delta, axis, radius + pad) else {
            continue;
        };
        for i in ids {
            let arm = w.x[i] - to.center;
            let depth = offset - arm.dot(normal);
            if depth <= 1e-6 {
                continue;
            }
            if w.inverse[i] == 0.0 {
                p.stats.residual = p.stats.residual.max(depth);
                continue;
            }
            let local = to.linear + to.angular.cross(arm);
            if !record(
                w,
                p,
                i,
                Contact {
                    normal,
                    depth,
                    motion: local,
                },
            ) {
                break;
            }
            w.collisions.paired[i] |= support_id.is_some();
            if feedback {
                let m = p.masses[i];
                let relative = (w.x[i] - p.x[i]) * (1.0 / h) - local;
                reaction -= normal * (m * (depth / h).max(-relative.dot(normal)));
                if !touched[i] {
                    touched[i] = true;
                    mass += m;
                }
            }
            p.stats.sweeps += 1;
            w.x[i] += normal * depth;
        }
        if p.stats.exhausted != 0 {
            break;
        }
    }
    if feedback
        && mass > 0.0
        && let Some(id) = support_id
        && let Some(body) = physics.body(id)
    {
        let body_mass = body.mass;
        let impulse = vec_limit(
            reaction * (s.return_impulse * body_mass / (body_mass + mass)),
            150.0,
        );
        let _ = physics.apply(id, BodyAction::Impulse(impulse.to_array()));
        let correction = impulse * (1.0 / body_mass);
        for (i, active) in touched.iter().enumerate().take(count) {
            if *active {
                w.collisions.exchange[i] += correction;
            }
        }
    }
}
