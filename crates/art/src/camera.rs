//! Continuous feature tests in double precision. Project the moving sphere
//! centre onto each triangular face and edge over the interval where the
//! projection lies on that feature. The remaining regions are the vertices.
use glam::DVec3;
const EPS: f64 = 1e-10;

#[derive(Clone, Copy)]
pub struct Sweep {
    pub clearance: f64,
    pub contact: f64,
    pub t: f64,
}
impl Sweep {
    pub fn empty() -> Self {
        Self {
            clearance: f64::INFINITY,
            contact: f64::INFINITY,
            t: 0.,
        }
    }
    pub fn enter(&mut self, t: f64, d: f64) {
        if d < self.clearance {
            self.clearance = d;
            self.t = t;
        }
        if d <= 1e-9 {
            self.contact = self.contact.min(t);
        }
    }
}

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

/// Contact and minimum signed clearance along origin..end against a two-sided triangle.
pub fn sweep_triangle(points: [DVec3; 3], origin: DVec3, end: DVec3, radius: f64) -> Sweep {
    let mut best = Sweep::empty();
    let v = end - origin;
    let [a, b, c] = points;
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
