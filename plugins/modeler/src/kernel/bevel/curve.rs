//! The section of a bevel. A section is a curve from one trimmed surface to
//! the other, held by the point where their tangents meet. It is an affine
//! mix of those three points, so a skewed or mitred section still lies on the
//! same swept surface and a section between points of one plane stays in it.
use glam::DVec3;
use libm::{cos, sin, tan};
use std::f64::consts::{FRAC_PI_2, PI};

#[derive(Clone, Copy, Debug)]
pub struct Curve {
    pub start: DVec3,
    /// Where the two tangents meet: the edge itself between flat faces.
    pub apex: DVec3,
    pub end: DVec3,
    /// 0 is straight, 1 round, -1 scooped.
    pub shape: f64,
    /// Direction of the edge, or zero when the section is square to it. A
    /// section set aslant is the square one, sheared along the edge.
    pub along: DVec3,
    /// Where a section is set aslant, for scoops.
    pub bend: Bend,
}
#[derive(Clone, Copy, Debug, Default)]
pub struct Bend {
    /// Directions of the edge before and after the section, or zero.
    pub ways: [DVec3; 2],
    /// Normal of the plane between them, or zero when unknown.
    pub mitre: DVec3,
}
impl Curve {
    pub fn at(&self, t: f64) -> DVec3 {
        if t <= 0. {
            return self.start;
        }
        if t >= 1. {
            return self.end;
        }
        // Up to 120 degrees the shares of a scoop add up to 2 at most.
        let blunt = |d: DVec3| d != DVec3::ZERO && cos(self.angle(d) / 2.) < 0.5;
        if self.shape < 0. && self.bend.ways.into_iter().any(blunt) {
            let [p, q] = self.bend.ways.map(|d| self.scoop(d, t));
            return self.start.lerp(self.end, t).lerp((p + q) / 2., -self.shape);
        }
        let [a, b] = weights(self.angle(self.along), t, self.shape);
        self.apex + (self.start - self.apex) * a + (self.end - self.apex) * b
    }
    /// The scoop of a blunt edge, turned around the apex from the distance of
    /// one end to that of the other. As a mix of the three points its shares
    /// add up to many times one, and an end a little off its place moves the
    /// middle of the section by several widths.
    fn scoop(&self, along: DVec3, t: f64) -> DVec3 {
        let (a, b) = (self.start - self.apex, self.end - self.apex);
        let (x, y) = (a.dot(along), b.dot(along));
        let (u, v) = (a - along * x, b - along * y);
        let half = self.angle(along) / 2.;
        let (s, c) = (sin(half), cos(half));
        if c < 0.02 {
            return self.start.lerp(self.end, t);
        }
        let p = between(u.normalize_or_zero(), v.normalize_or_zero(), t) * (u.length() + (v.length() - u.length()) * t);
        // How far along the edge the mitre plane passes a point of the square
        // section. What the ends miss it by is shared out between them.
        let slope = self.bend.mitre.dot(along);
        let lean = |p: DVec3| if slope.abs() > 0.02 { -p.dot(self.bend.mitre) / slope } else { 0. };
        let (x, y) = (x - lean(u), y - lean(v));
        let turn = half * (1. - 2. * t);
        let sum = 1. + (cos(turn) / c - 1.) * (c / (1. - c)).min(1.).powi(3);
        self.apex + p + along * (lean(p) + (x + y) / 2. * sum + (x - y) / 2. * sin(turn) / s)
    }
    /// Direction of travel.
    pub fn tangent(&self, t: f64) -> DVec3 {
        const H: f64 = 1e-5;
        (self.at((t + H).min(1.)) - self.at((t - H).max(0.))).normalize_or_zero()
    }
    /// The angle between the two sides, seen along `way`.
    fn angle(&self, way: DVec3) -> f64 {
        let [u, v] = [self.start, self.end].map(|p| (p - self.apex) - way * (p - self.apex).dot(way));
        u.cross(v).length().atan2(u.dot(v))
    }
}

/// Shares of the start and the end, measured from the apex.
fn weights(angle: f64, t: f64, shape: f64) -> [f64; 2] {
    let straight = [1. - t, t];
    let half = angle / 2.;
    let (s, c) = (sin(half), cos(half));
    if shape == 0. || s < 1e-6 {
        return straight;
    }
    // A blunt edge makes the circle too large to compute with. A parabola is
    // the same curve there.
    let other = if c < 0.02 {
        if shape > 0. { [(1. - t) * (1. - t), t * t] } else { straight }
    } else if shape > 0. {
        // The circle that touches both tangents one unit from the apex.
        let a = (FRAC_PI_2 - half) * (1. - 2. * t);
        let (sum, gap) = (1. / (c * c) - tan(half) * cos(a) / c, sin(a) / c);
        [(sum + gap) / 2., (sum - gap) / 2.]
    } else {
        // The unit circle around the apex.
        let a = half * (1. - 2. * t);
        let (sum, gap) = (cos(a) / c, sin(a) / s);
        [(sum + gap) / 2., (sum - gap) / 2.]
    };
    let k = shape.abs().min(1.);
    [straight[0] + (other[0] - straight[0]) * k, straight[1] + (other[1] - straight[1]) * k]
}

/// A quarter turn or less between unit vectors, at constant speed.
pub fn between(a: DVec3, b: DVec3, t: f64) -> DVec3 {
    let angle = a.cross(b).length().atan2(a.dot(b));
    if !(1e-9..PI - 1e-9).contains(&angle) {
        return a.lerp(b, t).normalize_or(a);
    }
    (a * sin(angle * (1. - t)) + b * sin(angle * t)) / sin(angle)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_round_section_is_a_circle_tangent_to_both_faces() {
        for degrees in [20f64, 60., 90., 135., 170.] {
            let a = degrees.to_radians();
            let c = Curve { start: DVec3::X, apex: DVec3::ZERO, end: DVec3::new(a.cos(), a.sin(), 0.), shape: 1., along: DVec3::ZERO, bend: Bend::default() };
            let radius = (a / 2.).tan();
            let centre = DVec3::new(1., radius, 0.);
            for i in 0..=8 {
                let p = c.at(f64::from(i) / 8.);
                assert!((p.distance(centre) - radius).abs() < 1e-9 * radius.max(1.), "{degrees}: {p}");
            }
            assert!(c.tangent(1e-4).cross(DVec3::X).length() < 1e-2);
        }
    }
    #[test]
    fn a_slanted_section_lies_on_the_same_round() {
        let end = DVec3::new(-0.5, 0.75f64.sqrt(), 0.);
        let square = Curve { start: DVec3::X, apex: DVec3::ZERO, end, shape: 1., along: DVec3::Z, bend: Bend::default() };
        let slanted = Curve { start: DVec3::new(1., 0., 0.8), end: end - DVec3::Z * 0.3, ..square };
        for i in 0..=8 {
            let t = f64::from(i) / 8.;
            assert!((square.at(t) - slanted.at(t)).truncate().length() < 1e-12);
        }
    }
    #[test]
    fn a_scoop_keeps_its_distance_from_the_edge() {
        let c = Curve { start: DVec3::X, apex: DVec3::ZERO, end: DVec3::Y, shape: -1., along: DVec3::ZERO, bend: Bend::default() };
        assert!((0..=8).all(|i| (c.at(f64::from(i) / 8.).length() - 1.).abs() < 1e-12));
    }
    #[test]
    fn a_blunt_scoop_shrugs_off_an_end_out_of_place() {
        // An edge of 170 degrees, with both ends pushed along it by a fifth.
        let half = 85f64.to_radians();
        let side = |x: f64| DVec3::new(x * half.sin(), half.cos(), 0.2);
        let bend = Bend { ways: [DVec3::Z; 2], mitre: DVec3::ZERO };
        for bend in [bend, Bend { mitre: DVec3::Z, ..bend }] {
            let c = Curve { start: side(1.), apex: DVec3::ZERO, end: side(-1.), shape: -1., along: DVec3::Z, bend };
            for i in 0..=8 {
                let p = c.at(f64::from(i) / 8.);
                assert!((p.truncate().length() - 1.).abs() < 1e-9 && (0.19..0.41).contains(&p.z), "{p}");
            }
        }
    }
}
