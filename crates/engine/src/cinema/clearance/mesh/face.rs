//! Continuous feature tests in double precision. Project the moving sphere
//! centre onto each triangular face and edge over the interval where the
//! projection lies on that feature. The remaining regions are the vertices.
use super::{DVec3, Plane, Sweep};
const EPS: f64 = 1e-10;

#[derive(Clone, Copy)]
pub(super) struct Triangle(pub [DVec3; 3]);

#[derive(Clone, Copy)]
struct Span(f64, f64);
impl Span {
    fn bound(&mut self, x: f64, v: f64) -> bool {
        if v.abs() < 1e-18 {
            return x >= -EPS;
        }
        let t = (-EPS - x) / v;
        if v > 0. {
            self.0 = self.0.max(t)
        } else {
            self.1 = self.1.min(t)
        }
        self.0 <= self.1
    }
    fn visit(&self, x: DVec3, v: DVec3, r: f64, best: &mut Sweep) {
        let speed = v.length_squared();
        let center = if speed > 1e-24 {
            -x.dot(v) / speed
        } else {
            self.0
        };
        let t = center.clamp(self.0, self.1);
        let min = (x + v * t).length() - r;
        best.enter(t, min);
        if min <= EPS {
            let offset = if speed > 1e-24 {
                ((r * r - (x + v * center).length_squared()).max(0.) / speed).sqrt()
            } else {
                0.
            };
            best.contact = best.contact.min((center - offset).clamp(self.0, self.1));
        }
    }
}
impl Triangle {
    pub fn sweep(&self, origin: DVec3, end: DVec3, radius: f64) -> Sweep {
        let mut best = Sweep::empty();
        let v = end - origin;
        let [a, b, c] = self.0;
        let normal = (b - a).cross(c - a).normalize_or_zero();
        let mut face = Span(0., 1.);
        let mut inside = normal.length_squared() > 0.;
        for (start, stop) in [(a, b), (b, c), (c, a)] {
            let edge = stop - start;
            let off = origin - start;
            Span(0., 1.).visit(off, v, radius, &mut best);
            let length = edge.length();
            if length <= 1e-14 {
                continue;
            }
            let axis = edge / length;
            let side = normal.cross(axis);
            inside &= face.bound(off.dot(side), v.dot(side));
            let along = off.dot(axis);
            let rate = v.dot(axis);
            let mut segment = Span(0., 1.);
            if segment.bound(along, rate) && segment.bound(length - along, -rate) {
                segment.visit(off - axis * along, v - axis * rate, radius, &mut best);
            }
        }
        if inside {
            face.visit(
                normal * (origin - a).dot(normal),
                normal * v.dot(normal),
                radius,
                &mut best,
            );
        }
        best
    }

    /// The boolean indicates an edge hit. A solid test retries those rays
    /// on a different axis to avoid counting one shared edge twice.
    pub fn hit(&self, a: DVec3, b: DVec3, coplanar: bool) -> Option<(f64, bool)> {
        let [p, q, r] = self.0;
        let ray = b - a;
        let e = q - p;
        let f = r - p;
        let n = e.cross(f);
        let d = n.dot(ray);
        let scale = n.length();
        if d.abs() <= 1e-13 * scale * ray.length() {
            if !coplanar || n.dot(a - p).abs() > EPS * scale {
                return None;
            }
            let t = self.sweep(a, b, 0.).contact;
            return (t <= 1.).then_some((t, true));
        }
        let t = n.dot(p - a) / d;
        if !(0.0..=1.).contains(&t) {
            return None;
        }
        let side = (a - p).cross(ray);
        let u = f.dot(side) / -d;
        let v = e.dot(side) / d;
        let margin = u.min(v).min(1. - u - v);
        (margin >= -EPS).then_some((t, margin <= 1e-8))
    }

    /// Separating axes of a finite rectangle and a triangle. Include planar
    /// edge normals so disjoint coplanar polygons never appear to overlap.
    pub fn intersects(&self, p: &Plane) -> bool {
        let [a, b, c] = self.0.map(|v| v - p.center);
        let outside = |axis: DVec3| {
            let limit = p.right.dot(axis).abs() + p.up.dot(axis).abs() + EPS * axis.length();
            let (x, y, z) = (a.dot(axis), b.dot(axis), c.dot(axis));
            x.min(y).min(z) > limit || x.max(y).max(z) < -limit
        };
        let n = p.right.cross(p.up);
        if outside(n) || outside((b - a).cross(c - a)) || outside(p.right) || outside(p.up) {
            return false;
        }
        for e in [b - a, c - b, a - c] {
            if outside(e.cross(p.right)) || outside(e.cross(p.up)) || outside(e.cross(n)) {
                return false;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn contacts_are_continuous_on_faces_edges_and_vertices() {
        let t = Triangle([DVec3::ZERO, DVec3::X, DVec3::Y]);
        for &(x, y, d) in &[
            (0.3, 0.3, 0.),
            (0., -0.3, 0.3),
            (-0.3, -0.4, 0.5),
            (0.4, -0.3, 0.3),
        ] {
            let a = DVec3::new(x, y, -1.);
            let b = DVec3::new(x, y, 1.);
            let sweep = t.sweep(a, b, 0.5);
            assert!((sweep.clearance - (d - 0.5)).abs() < 1e-8);
            let entry = (1. - (0.25_f64 - d * d).max(0.).sqrt()) * 0.5;
            assert!((sweep.contact - entry).abs() < 1e-8);
            assert_eq!(t.hit(a, b, false).is_some(), d == 0.);
            assert_eq!(t.hit(b, a, false).is_some(), d == 0.);
        }
        let pass = t.sweep(DVec3::new(-1., 0.3, 0.2), DVec3::new(1., 0.3, 0.2), 0.25);
        assert!((pass.contact - 0.425).abs() < 1e-8);
        assert!((pass.clearance + 0.05).abs() < 1e-8);
        let miss = t.sweep(DVec3::new(0.87, 0.87, -1.), DVec3::new(0.87, 0.87, 1.), 0.2);
        assert!(miss.contact.is_infinite() && miss.clearance > 0.3);
    }
    #[test]
    fn planar_rays_and_near_rectangles() {
        let t = Triangle([DVec3::ZERO, DVec3::X, DVec3::Y]);
        let mut p = Plane {
            center: DVec3::new(0.85, 0.85, 0.),
            right: DVec3::X * 0.2,
            up: DVec3::Y * 0.2,
        };
        assert!(!t.intersects(&p));
        p.center *= 0.5;
        assert!(t.intersects(&p));
        p.center.z = 0.001;
        assert!(!t.intersects(&p));
        assert!(
            t.hit(DVec3::new(-1., 0.2, 0.), DVec3::new(1., 0.2, 0.), true)
                .is_some()
        );
    }
}
