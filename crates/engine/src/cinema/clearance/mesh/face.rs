//! Continuous feature tests in double precision. Project the moving sphere
//! centre onto each triangular face and edge over the interval where the
//! projection lies on that feature. The remaining regions are the vertices.
use super::{DVec3, Plane, Sweep};
const EPS: f64 = 1e-10;

#[derive(Clone, Copy)]
pub(super) struct Triangle(pub [DVec3; 3]);

impl Triangle {
    pub fn sweep(&self, origin: DVec3, end: DVec3, radius: f64) -> Sweep {
        art::camera::sweep_triangle(self.0, origin, end, radius)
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
