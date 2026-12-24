//! Triangle geometry behind every measurement. Closest points follow Ericson,
//! "Real-Time Collision Detection" (2005), sections 5.1.5 and 5.1.9.
use glam::DVec3;

pub type Tri = [DVec3; 3];

/// Which piece of a triangle a closest point lies on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feature {
    Face,
    /// From corner `k` to corner `k + 1`.
    Edge(u8),
    Corner(u8),
}

#[inline]
pub fn closest(p: DVec3, [a, b, c]: Tri) -> (DVec3, Feature) {
    let (ab, ac, ap) = (b - a, c - a, p - a);
    let (d1, d2) = (ab.dot(ap), ac.dot(ap));
    if d1 <= 0. && d2 <= 0. {
        return (a, Feature::Corner(0));
    }
    let bp = p - b;
    let (d3, d4) = (ab.dot(bp), ac.dot(bp));
    if d3 >= 0. && d4 <= d3 {
        return (b, Feature::Corner(1));
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0. && d1 >= 0. && d3 <= 0. {
        return (a + ab * (d1 / (d1 - d3)), Feature::Edge(0));
    }
    let cp = p - c;
    let (d5, d6) = (ab.dot(cp), ac.dot(cp));
    if d6 >= 0. && d5 <= d6 {
        return (c, Feature::Corner(2));
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0. && d2 >= 0. && d6 <= 0. {
        return (a + ac * (d2 / (d2 - d6)), Feature::Edge(2));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0. && d4 - d3 >= 0. && d5 - d6 >= 0. {
        return (b + (c - b) * ((d4 - d3) / ((d4 - d3) + (d5 - d6))), Feature::Edge(1));
    }
    let sum = va + vb + vc;
    if sum <= 0. {
        return (a, Feature::Corner(0));
    }
    (a + ab * (vb / sum) + ac * (vc / sum), Feature::Face)
}

/// Closest points of two segments.
pub fn segments(p1: DVec3, q1: DVec3, p2: DVec3, q2: DVec3) -> (DVec3, DVec3) {
    let (d1, d2, r) = (q1 - p1, q2 - p2, p1 - p2);
    let (a, e, f) = (d1.length_squared(), d2.length_squared(), d2.dot(r));
    let (s, t);
    if a <= 1e-30 && e <= 1e-30 {
        return (p1, p2);
    }
    if a <= 1e-30 {
        s = 0.;
        t = (f / e).clamp(0., 1.);
    } else {
        let c = d1.dot(r);
        if e <= 1e-30 {
            t = 0.;
            s = (-c / a).clamp(0., 1.);
        } else {
            let b = d1.dot(d2);
            let denominator = a * e - b * b;
            let mut s0 = if denominator > 1e-14 * a * e { ((b * f - c * e) / denominator).clamp(0., 1.) } else { 0. };
            let mut t0 = (b * s0 + f) / e;
            if t0 < 0. {
                t0 = 0.;
                s0 = (-c / a).clamp(0., 1.);
            } else if t0 > 1. {
                t0 = 1.;
                s0 = ((b - c) / a).clamp(0., 1.);
            }
            (s, t) = (s0, t0);
        }
    }
    (p1 + d1 * s, p2 + d2 * t)
}

/// Where segment `p q` passes through a triangle, as a fraction of the way.
/// None when either end is within `slack` of the plane, so faces that only
/// touch do not count.
pub fn pierce(p: DVec3, q: DVec3, tri: Tri, normal: DVec3, slack: f64) -> Option<f64> {
    let (dp, dq) = ((p - tri[0]).dot(normal), (q - tri[0]).dot(normal));
    if dp.abs() <= slack || dq.abs() <= slack || (dp > 0.) == (dq > 0.) {
        return None;
    }
    let t = dp / (dp - dq);
    let x = p + (q - p) * t;
    // Both triangles beside a shared edge may accept the point. The caller
    // merges equal fractions.
    (0..3)
        .all(|k| {
            let (a, b) = (tri[k], tri[(k + 1) % 3]);
            let side = (b - a).cross(x - a).dot(normal);
            side >= -1e-9 * (b - a).length()
        })
        .then_some(t)
}

/// A distance that two triangles are never nearer than: how far one lies on
/// one side of the other's plane, or their boxes from each other.
#[inline]
pub fn apart(a: Tri, b: Tri, na: DVec3, nb: DVec3) -> f64 {
    let side = |t: Tri, o: DVec3, n: DVec3| {
        let d = t.map(|p| (p - o).dot(n));
        d[0].min(d[1]).min(d[2]).max(-d[0].max(d[1]).max(d[2]))
    };
    let (low, high) = (a[0].min(a[1]).min(a[2]), a[0].max(a[1]).max(a[2]));
    let (from, to) = (b[0].min(b[1]).min(b[2]), b[0].max(b[1]).max(b[2]));
    let boxes = (from - high).max(low - to).max(DVec3::ZERO).length();
    // A little less, for rounding.
    side(b, a[0], na).max(side(a, b[0], nb)).max(boxes) - 1e-12
}

/// Smallest distance between two triangles and the points that realise it.
pub fn between(a: Tri, b: Tri, na: DVec3, nb: DVec3) -> (f64, DVec3, DVec3) {
    let mut best = (f64::INFINITY, a[0], b[0]);
    let mut keep = |p: DVec3, q: DVec3| {
        let d = p.distance_squared(q);
        if d < best.0 {
            best = (d, p, q);
        }
    };
    for p in a {
        keep(p, closest(p, b).0);
    }
    for q in b {
        keep(closest(q, a).0, q);
    }
    for i in 0..3 {
        for j in 0..3 {
            let (p, q) = segments(a[i], a[(i + 1) % 3], b[j], b[(j + 1) % 3]);
            keep(p, q);
        }
    }
    if best.0 > 0. {
        for k in 0..3 {
            for (s, t, n) in [(a, b, nb), (b, a, na)] {
                let (p, q) = (s[k], s[(k + 1) % 3]);
                if let Some(x) = pierce(p, q, t, n, 0.) {
                    let x = p + (q - p) * x;
                    return (0., x, x);
                }
            }
        }
    }
    (best.0.sqrt(), best.1, best.2)
}

/// Distance along a ray to a triangle, from either side. Moller and Trumbore,
/// "Fast, Minimum Storage Ray/Triangle Intersection" (1997).
pub fn ray(origin: DVec3, direction: DVec3, [a, b, c]: Tri) -> Option<f64> {
    let (e1, e2) = (b - a, c - a);
    let p = direction.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-18 {
        return None;
    }
    let s = origin - a;
    let u = s.dot(p) / det;
    let q = s.cross(e1);
    let v = direction.dot(q) / det;
    let slack = 1e-9;
    (u >= -slack && v >= -slack && u + v <= 1. + slack).then(|| e2.dot(q) / det)
}

/// Area two coplanar triangles share, and its middle. Clips one by the other
/// in their plane (Sutherland and Hodgman, 1974). `n` is the unit normal of `b`.
pub fn shared(a: Tri, b: Tri, n: DVec3) -> Option<(f64, DVec3)> {
    let mut poly = a.map(|p| p - n * (p - b[0]).dot(n)).to_vec();
    for k in 0..3 {
        let (from, to) = (b[k], b[(k + 1) % 3]);
        let inward = n.cross(to - from).normalize_or_zero();
        let side = |p: DVec3| (p - from).dot(inward);
        let mut next = Vec::with_capacity(poly.len() + 1);
        for i in 0..poly.len() {
            let (p, q) = (poly[i], poly[(i + 1) % poly.len()]);
            let (dp, dq) = (side(p), side(q));
            if dp >= 0. {
                next.push(p);
            }
            if (dp > 0. && dq < 0.) || (dp < 0. && dq > 0.) {
                next.push(p + (q - p) * (dp / (dp - dq)));
            }
        }
        poly = next;
        if poly.len() < 3 {
            return None;
        }
    }
    let mut sum = 0.;
    let mut middle = DVec3::ZERO;
    for i in 1..poly.len() - 1 {
        let area = (poly[i] - poly[0]).cross(poly[i + 1] - poly[0]).length() * 0.5;
        sum += area;
        middle += (poly[0] + poly[i] + poly[i + 1]) / 3. * area;
    }
    (sum > 0.).then(|| (sum, middle / sum))
}

#[cfg(test)]
mod tests {
    use super::*;
    const T: Tri = [DVec3::ZERO, DVec3::X, DVec3::Y];
    #[test]
    fn closest_points_name_their_feature() {
        assert_eq!(closest(DVec3::new(0.25, 0.25, 3.), T), (DVec3::new(0.25, 0.25, 0.), Feature::Face));
        assert_eq!(closest(DVec3::new(0.5, -1., 0.), T), (DVec3::new(0.5, 0., 0.), Feature::Edge(0)));
        assert_eq!(closest(DVec3::new(1., 1., 0.), T), (DVec3::new(0.5, 0.5, 0.), Feature::Edge(1)));
        assert_eq!(closest(DVec3::new(-1., 0.5, 0.), T), (DVec3::new(0., 0.5, 0.), Feature::Edge(2)));
        assert_eq!(closest(DVec3::new(-1., -1., 1.), T), (DVec3::ZERO, Feature::Corner(0)));
    }
    #[test]
    fn triangles_measure_apart_touching_and_crossing() {
        let up = |z: f64| T.map(|p| p + DVec3::new(0.1, 0.1, z));
        assert!((between(T, up(0.25), DVec3::Z, DVec3::Z).0 - 0.25).abs() < 1e-12);
        assert_eq!(between(T, up(0.), DVec3::Z, DVec3::Z).0, 0.);
        // Passes through the middle without any two edges meeting.
        let spike = [DVec3::new(0.2, 0.2, -1.), DVec3::new(0.21, 0.2, 1.), DVec3::new(0.2, 0.21, 1.)];
        let n = (spike[1] - spike[0]).cross(spike[2] - spike[0]).normalize();
        assert_eq!(between(T, spike, DVec3::Z, n).0, 0.);
    }
    #[test]
    fn shared_area_is_exact() {
        let square = |x: f64| [DVec3::new(x, 0., 0.), DVec3::new(x + 1., 0., 0.), DVec3::new(x, 1., 0.)];
        let (area, _) = shared(square(0.), square(0.5), DVec3::Z).unwrap();
        assert!((area - 0.125).abs() < 1e-12, "{area}");
        assert!(shared(square(0.), square(1.), DVec3::Z).is_none());
    }
}
