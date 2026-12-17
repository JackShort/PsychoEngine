// Recover swept capsule contacts away from every particle. In the capsule
// frame a translating triangle sweeps past a stationary line segment. Each
// point on the spine reaches the offset face at an affine time. Clip the
// resulting segment by that time interval and the triangle's three edges.
// The axial domain is continuous, including both hemispherical cap centres.
// For deforming triangles use a constant mean displacement for detection,
// and the actual predicted positions for the separating plane projection.
use super::{Contact, Obstacle, Sheet, Surface, Work, record};
use crate::{indexed::VERTS, math::*, psy};

struct Interval(f32, f32);
impl Interval {
    // Intersect with (1-u)*a+u*b >= 0. Track the range rather than testing
    // a fixed collection of spine points, which can miss a narrow band.
    #[inline]
    fn trim(&mut self, a: f32, b: f32) -> bool {
        if a < 0. {
            if b < 0. {
                return false;
            }
            self.0 = self.0.max(a / (a - b));
        } else if b < 0. {
            self.1 = self.1.min(a / (a - b));
        }
        self.0 <= self.1
    }
}

// The offset half-planes in a fast clip meet at sharp corners. Real caps
// are round. Before accepting a grazing clip, compare the triangle to the
// finite swept spine, i.e. the parallelogram between ±axis and ±axis-delta.
// Reject if any separating axis has more than radius of clearance.
fn rim_overlap(tri: [V; 3], axis: V, delta: V, radius: f32) -> bool {
    // A vertex within the swept spine's radius proves overlap before
    // the edge and vertex separating-axis search. Both coefficients are
    // clamped. This is a real point of the parallelogram even when its
    // sides are skewed. A miss here never rejects a possible contact.
    let axial_scale = 1. / axis.sq().max(1e-12);
    let travel_scale = 1. / delta.sq().max(1e-12);
    for point in tri {
        let u = (point.dot(axis) * axial_scale).clamp(-1., 1.);
        let arm = point - axis * u;
        let t = (-arm.dot(delta) * travel_scale).clamp(0., 1.);
        if (arm + delta * t).sq() < radius * radius {
            return true;
        }
    }
    let radius2 = (radius + 1e-6) * (radius + 1e-6);
    let separated = |n: V| {
        let a = tri[0].dot(n);
        let b = tri[1].dot(n);
        let c = tri[2].dot(n);
        let travel = -delta.dot(n);
        let half = axis.dot(n).abs();
        let gap = (a.min(b).min(c) - travel.max(0.)).max(travel.min(0.) - a.max(b).max(c)) - half;
        gap > 0. && gap * gap > radius2 * n.sq()
    };
    let distance = |v: V, p: V, e: V| {
        let r = v - p;
        r - e * (r.dot(e) / e.sq().max(1e-12)).clamp(0., 1.)
    };
    let [a, b, c] = tri;
    if separated(axis.cross(delta)) || separated((b - a).cross(c - a)) {
        return false;
    }
    let bottom = axis * (-1.);
    let exit = delta * (-1.);
    for (p, q) in [(a, b), (b, c), (c, a)] {
        let edge = q - p;
        if separated(edge.cross(axis)) || separated(edge.cross(delta)) {
            return false;
        }
        // The remaining closest pairs have a vertex and a closed edge.
        // Clamping the segment parameter includes all vertex pairs.
        for tip in [axis, bottom] {
            if separated(distance(p, tip, exit))
                || separated(distance(tip, p, edge))
                || separated(distance(tip + exit, p, edge))
            {
                return false;
            }
        }
        for root in [bottom, bottom + exit] {
            if separated(distance(p, root, axis * 2.)) {
                return false;
            }
        }
    }
    true
}

#[inline(always)]
fn outside(a: f32, b: f32, c: f32, movement: f32, half: f32, radius: f32) -> bool {
    // The hull of the translated triangle projects to one interval per
    // world axis. Preserve the final clip's tolerance at both endpoints.
    let r = half.abs() + radius + (1. + movement.abs()) * 2e-5;
    let hi = r - movement.min(0.);
    let lo = -r - movement.max(0.);
    (a > hi && b > hi && c > hi) || (a < lo && b < lo && c < lo)
}

fn plane(tri: [V; 3], delta: V, axis: V, radius: f32) -> Option<(V, f32)> {
    let [a, b, c] = tri;
    // Bound the identical centre-motion approximation used by the exact
    // clip below. Keep individual contact callbacks and final projection.
    if outside(a.0, b.0, c.0, delta.0, axis.0, radius)
        || outside(a.2, b.2, c.2, delta.2, axis.2, radius)
        || outside(a.1, b.1, c.1, delta.1, axis.1, radius)
    {
        return None;
    }
    let raw = (b - a).cross(c - a);
    if raw.sq() < 1e-14 {
        return None;
    }
    let unit = raw * (1. / raw.len());
    let normal = unit * 1f32.copysign(unit.dot(a));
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
    // If the interval begins in contact, retain the original side even
    // when the spine crosses the plane in this very substep.
    let d = distance - radius.min(distance);
    let t0 = (d + axial) / advance;
    let t1 = (d - axial) / advance;
    let mut domain = Interval(0., 1.);
    if !domain.trim(t0 + 1e-5, t1 + 1e-5) || !domain.trim(1.00001 - t0, 1.00001 - t1) {
        return None;
    }
    let lo = axis * (-1.) - delta * t0;
    let hi = axis - delta * t1;
    // Components normal to the face drop out of the three edge tests.
    let mut centre = Interval(domain.0, domain.1);
    let mut direct = true;
    let eps = raw.len() * 1e-5;
    for (x, y) in [(a, b), (b, c), (c, a)] {
        let side = unit.cross(y - x);
        // Include grazing side contacts and the terminal footprint. A
        // centreline-only clip can leave the neighbouring facet crossing
        // a cap during diagonal travel, even after the witness clears.
        direct = direct && centre.trim((lo - x).dot(side) + eps, (hi - x).dot(side) + eps);
        let skin = radius * side.len() + eps;
        let slide = (-delta.dot(side)).max(0.);
        if !domain.trim(
            (lo - x).dot(side) + skin + slide * (1. - t0).max(0.),
            (hi - x).dot(side) + skin + slide * (1. - t1).max(0.),
        ) {
            return None;
        }
    }
    if !direct && !rim_overlap(tri, axis, delta, radius) {
        return None;
    }
    Some((normal, extent))
}

pub fn capsule(
    w: &mut Work,
    p: &mut Sheet,
    s: &Surface,
    from: Obstacle,
    to: Obstacle,
    id: u32,
    h: f32,
) {
    let count = p.n as usize;
    let radius = to.half.0;
    let axis = V(0., to.half.1, 0.).rotate(to.q);
    let mut prior = [ZERO; VERTS];
    let mut motion = [ZERO; VERTS];
    // An inclined long capsule can cover a large world-space AABB.
    // Project once per vertex onto the axis transverse to its travel.
    // A face translates by its actual mean displacement below, so the
    // projection bound is exact for the same clip used in plane().
    let side = axis.cross(to.center - from.center);
    let side = if side.sq() > 1e-10 {
        side * (1. / side.len())
    } else {
        ZERO
    };
    let width = axis.dot(side).abs();
    let mut cross_track = [0f32; VERTS];
    let mut peak = 0f32;
    let same = from.q == to.q;
    // Both samples live in axes of the final capsule. The stored motion
    // is immutable during projection, so one face does not hide the next.
    for i in 0..count {
        let rel = p.x[i] - from.center;
        prior[i] = if same {
            rel
        } else {
            rel.unrotate(from.q).rotate(to.q)
        };
        cross_track[i] = prior[i].dot(side);
        motion[i] = w.x[i] - to.center - prior[i];
        peak = peak.max(motion[i].sq());
    }
    // The particle path remains active even when no fast crossing is possible.
    if peak < 0.25 * radius * radius {
        return;
    }
    let feedback = s.return_impulse > 0.
        && id != 0
        && p.authority != 0
        && crate::surface::authorized(p.owner, id);
    let mut reaction = ZERO;
    let mut mass = 0.;
    let mut touched = [false; VERTS];
    for f in 0..s.triangles as usize {
        let ids = [0, 1, 2].map(|j| s.faces[f * 3 + j] as usize);
        let [a, b, c] = ids;
        let delta = (motion[a] + motion[b] + motion[c]) * (1. / 3.);
        if delta.sq() < 0.25 * radius * radius {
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
        // Use a common support plane. Projecting just the barycentric
        // witness can still leave an adjacent point inside the capsule.
        for i in ids {
            let arm = w.x[i] - to.center;
            let depth = offset - arm.dot(normal);
            if depth <= 1e-6 {
                continue;
            }
            if w.inverse[i] == 0. {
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
            w.collisions.paired[i] |= id != 0;
            if feedback {
                let m = p.masses[i];
                let relative = (w.x[i] - p.x[i]) * (1. / h) - local;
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
    if feedback && mass > 0. {
        // The rigid endpoint has already integrated. Feed back one reduced
        // mass impulse for the accepted patch, once per support and substep.
        let body = psy::body(id).unwrap().mass;
        let impulse = (reaction * (s.return_impulse * body / (body + mass))).limit(150.);
        psy::impulse(id, impulse.xyz());
        // A rigid endpoint is fixed for the position solve. Share the
        // reduced normal speed for the velocity solve. Full transfer then
        // conserves linear momentum for a free patch and normal impact.
        let correction = impulse * (1. / body);
        for (i, active) in touched.iter().enumerate().take(count) {
            if *active {
                w.collisions.exchange[i] += correction;
            }
        }
    }
}
