//! Solids of revolution with exact curved surfaces. A cylinder and a cone
//! are both the convex hull of two coaxial discs, so one support mapping,
//! one ray test and one set of volume moments serve either shape. Only
//! elementary operations and square roots are used, on native and wasm32.
use super::*;

/// The convex hull of a base disc of radius `r` at `c - a * h` and a top
/// disc of radius `top` at `c + a * h`. A cone has a zero top radius.
#[derive(Clone, Copy, Debug)]
pub(super) struct Frustum {
    pub c: V,
    /// Unit axis from the base disc toward the top disc.
    pub a: V,
    pub h: f64,
    pub r: f64,
    pub top: f64,
    /// A unit direction across the axis that turns with the body. Points
    /// placed on a rim from it stay put on the body from step to step.
    pub x: V,
}

impl Shape {
    /// Local placement of a cylinder or cone, None for every other shape.
    pub(super) fn frustum(&self) -> Option<Frustum> {
        let (radius, half_height, center, axis, cone) = match self {
            Self::Cylinder {
                radius,
                half_height,
                center,
                axis,
            } => (radius, half_height, center, axis, false),
            Self::Cone {
                radius,
                half_height,
                center,
                axis,
            } => (radius, half_height, center, axis, true),
            _ => return None,
        };
        let r = f64::from(*radius);
        let a = vec(axis.map(zero)).normalize();
        Some(Frustum {
            c: vec(center.map(zero)),
            a,
            h: f64::from(*half_height),
            r,
            top: if cone { 0. } else { r },
            x: a.any_orthonormal_vector(),
        })
    }
    /// Shapes that carry a prepared solid with derived mass properties.
    pub(crate) fn solid(&self) -> bool {
        matches!(
            self,
            Self::Convex { .. } | Self::Compound { .. } | Self::Cylinder { .. } | Self::Cone { .. }
        )
    }
    /// Corners of the local bounding box of a cylinder or cone. Other
    /// shapes return None.
    pub fn revolved_bounds(&self) -> Option<([f32; 3], [f32; 3])> {
        let f = self.frustum()?;
        let (min, max) = f.bounds();
        Some((arr(min), arr(max)))
    }
}

impl Shape {
    /// Greatest extent of a cylinder or cone along either sense of a local
    /// direction, measured from the body origin.
    pub fn revolved_reach(&self, direction: [f32; 3]) -> Option<f32> {
        let f = self.frustum()?;
        let d = vec(direction);
        Some(f.extent(d).max(f.extent(-d)) as f32)
    }
    /// The largest signed distance to the caps and the lateral surface
    /// of a cylinder or cone at a local point. Negative inside.
    pub fn revolved_distance(&self, point: [f64; 3]) -> Option<f64> {
        Some(self.frustum()?.outside(V::from_array(point)).0)
    }
}

pub(super) fn check(shape: &Shape) -> Result<Frustum> {
    let (Shape::Cylinder {
        radius,
        half_height,
        center,
        axis,
    }
    | Shape::Cone {
        radius,
        half_height,
        center,
        axis,
    }) = shape
    else {
        return Err("Expected a cylinder or cone".into());
    };
    let size = |x: &f32| (0.001..=1000.).contains(x);
    if !size(radius)
        || !size(half_height)
        || !bounded(*center, 1000.)
        || !bounded(*axis, 1.)
        || (vec(*axis).length_squared() - 1.).abs() >= 0.001
    {
        return Err(
            "Cylinder and cone require radius and halfHeight 0.001–1000 m, a local center within ±1000 m and a unit axis"
                .into(),
        );
    }
    Ok(shape.frustum().expect("matched a solid of revolution"))
}

impl Frustum {
    pub fn cone(self) -> bool {
        self.top == 0.
    }
    pub fn placed(self, q: Q, p: V) -> Self {
        Self {
            c: p + q * self.c,
            a: q * self.a,
            x: q * self.x,
            ..self
        }
    }
    pub fn shifted(self, d: V) -> Self {
        Self {
            c: self.c + d,
            ..self
        }
    }
    pub fn base(self) -> V {
        self.c - self.a * self.h
    }
    pub fn tip(self) -> V {
        self.c + self.a * self.h
    }
    /// Axial coordinate and radial offset of a direction or relative point.
    fn split(self, d: V) -> (f64, V) {
        let x = d.dot(self.a);
        (x, d - self.a * x)
    }
    /// Support function about the frustum centre for any, not necessarily
    /// unit, direction. Returns the value and which disc attains it.
    fn reach(self, d: V) -> (f64, bool, V, f64) {
        let (x, radial) = self.split(d);
        // Rounding leaves a direction along the axis with a residue that
        // is itself along the axis. Clear it, so that the radial part is
        // either truly radial or absent.
        let mut radial = radial - self.a * radial.dot(self.a);
        let mut s = radial.length();
        if s <= 1e-13 * x.abs() {
            radial = V::ZERO;
            s = 0.;
        }
        let high = self.h * x + self.top * s;
        let low = -self.h * x + self.r * s;
        (high.max(low), high >= low, radial, s)
    }
    pub fn extent(self, d: V) -> f64 {
        self.c.dot(d) + self.reach(d).0
    }
    /// A furthest point along d. On a flat cap any point is extreme, so
    /// the disc centre stands for a direction along the axis.
    pub fn support(self, d: V) -> V {
        let (_, high, radial, s) = self.reach(d);
        let (end, radius) = if high {
            (self.tip(), self.top)
        } else {
            (self.base(), self.r)
        };
        if s > 0. && radius > 0. {
            end + radial * (radius / s)
        } else {
            end
        }
    }
    pub fn bounds(self) -> (V, V) {
        let mut min = self.c;
        let mut max = self.c;
        for (i, axis) in [V::X, V::Y, V::Z].into_iter().enumerate() {
            max[i] += self.reach(axis).0;
            min[i] -= self.reach(-axis).0;
        }
        (min, max)
    }
    /// Greatest distance of any point from the origin of this frame.
    pub fn radius(self) -> f64 {
        let mut best = 0f64;
        for (end, radius) in [(self.base(), self.r), (self.tip(), self.top)] {
            let (x, radial) = self.split(end);
            let y = radial.length() + radius;
            best = best.max(x * x + y * y);
        }
        best.sqrt()
    }
    /// Bound on the rate of change of the support function for a spin w
    /// about the origin of this frame. Spin about the axis moves no surface.
    pub fn turning(self, w: V) -> f64 {
        w.cross(self.c).length()
            + (self.h * self.h + self.r * self.r).sqrt() * w.cross(self.a).length()
    }
    /// Radius of the lateral surface at an axial coordinate, and the
    /// constant slope of that radius along the axis.
    fn taper(self) -> (f64, f64) {
        ((self.r + self.top) * 0.5, (self.top - self.r) / (2. * self.h))
    }
    /// The largest of the signed distances to the two cap planes and the
    /// lateral surface. Negative inside, like the faces of a polyhedron.
    pub fn outside(self, p: V) -> (f64, V) {
        let (y, radial) = self.split(p - self.c);
        let s = radial.length();
        let (k0, k1) = self.taper();
        let scale = 1. / (1. + k1 * k1).sqrt();
        let u = if s > 1e-300 {
            radial / s
        } else {
            self.a.any_orthonormal_vector()
        };
        let mut best = ((s - (k0 + k1 * y)) * scale, (u - self.a * k1) * scale);
        for (d, n) in [(y - self.h, self.a), (-y - self.h, -self.a)] {
            if d > best.0 {
                best = (d, n);
            }
        }
        best
    }
    /// Clip a segment origin + t * travel, t in [0, 1], to the solid. A
    /// start inside reports the nearest surface with fraction zero.
    pub fn ray(self, origin: V, travel: V) -> Option<(f64, V, f64)> {
        const EPS: f64 = 1e-10;
        let (nearest, axis) = self.outside(origin);
        if nearest <= EPS {
            return Some((0., axis, nearest));
        }
        let (y, radial) = self.split(origin - self.c);
        let (dy, lateral) = self.split(travel);
        let (mut enter, mut exit) = (0f64, 1f64);
        let mut normal = V::ZERO;
        for (d, rate, n) in [(y - self.h, dy, self.a), (-y - self.h, -dy, -self.a)] {
            if rate < 0. {
                let t = -d / rate;
                if t > enter {
                    enter = t;
                    normal = n;
                }
            } else if rate > 0. {
                exit = exit.min(-d / rate);
            } else if d > EPS {
                return None;
            }
        }
        if enter > exit + 1e-13 {
            return None;
        }
        // |radial + t * lateral|² <= (k0 + k1 * (y + t * dy))² on the
        // real nappe. The slab above already excludes the mirror cone.
        let (k0, k1) = self.taper();
        let width = k0 + k1 * y;
        let a = lateral.length_squared() - k1 * k1 * dy * dy;
        let b = radial.dot(lateral) - k1 * dy * width;
        let c = radial.length_squared() - width * width;
        let scale = lateral.length_squared() + k1 * k1 * dy * dy;
        let (lo, hi) = if a.abs() <= 1e-14 * scale {
            // Parallel to the slant, or along the axis of a cylinder.
            if b.abs() <= 1e-14 * scale.sqrt() * (radial.length() + width.abs()) {
                if c > 0. {
                    return None;
                }
                (f64::NEG_INFINITY, f64::INFINITY)
            } else if b < 0. {
                (-c / (2. * b), f64::INFINITY)
            } else {
                (f64::NEG_INFINITY, -c / (2. * b))
            }
        } else {
            let disc = b * b - a * c;
            if disc < 0. && a > 0. {
                return None;
            }
            // Stable roots without cancelling b against the radical.
            let root = disc.max(0.).sqrt();
            let q = -(b + if b < 0. { -root } else { root });
            let (t0, t1) = if q == 0. { (0., 0.) } else { (q / a, c / q) };
            let (first, second) = (t0.min(t1), t0.max(t1));
            if a > 0. {
                (first, second)
            } else if k1 * dy > 0. {
                // Steeper than the slant. The two roots bracket the apex
                // plane. Keep the side on which the radius is positive.
                (second, f64::INFINITY)
            } else {
                (f64::NEG_INFINITY, first)
            }
        };
        if lo > enter {
            enter = lo;
            let (_, radial) = self.split(origin + travel * lo - self.c);
            let s = radial.length();
            let u = if s > 1e-300 { radial / s } else { V::ZERO };
            normal = (u - self.a * k1).normalize_or_zero();
        }
        exit = exit.min(hi);
        if enter > exit + 1e-13 || normal == V::ZERO || enter > 1. {
            return None;
        }
        Some((enter.min(1.), normal, 0.))
    }
    /// Surface points that can first meet a height field or a plane: the
    /// exact lowest point, four points around each rim and the apex. A
    /// curved field also probes the cap centres and the lateral mid-lines.
    pub fn samples(self, curved: bool, mut visit: impl FnMut(V)) {
        visit(self.support(-V::Y));
        let (_, radial) = self.split(-V::Y);
        let (u, v) = match radial.try_normalize() {
            Some(u) if radial.length_squared() > 1e-12 => (u, self.a.cross(u)),
            _ => self.a.any_orthonormal_pair(),
        };
        for (end, radius) in [(self.base(), self.r), (self.tip(), self.top)] {
            if radius == 0. {
                visit(end);
                continue;
            }
            for d in [u, v, -u, -v] {
                visit(end + d * radius);
            }
            if curved {
                visit(end);
            }
        }
        if curved {
            let middle = (self.r + self.top) * 0.5;
            for d in [u, v, -u, -v] {
                visit(self.c + d * middle);
            }
        }
    }
    pub fn volume(self) -> f64 {
        let pi = std::f64::consts::PI;
        if self.cone() {
            pi * self.r * self.r * self.h * (2. / 3.)
        } else {
            pi * self.r * self.r * self.h * 2.
        }
    }
    pub fn centroid(self) -> V {
        if self.cone() {
            self.c - self.a * (self.h * 0.5)
        } else {
            self.c
        }
    }
    /// Second central moments per unit mass along and across the axis.
    pub fn variances(self) -> (f64, f64) {
        let height = 2. * self.h;
        if self.cone() {
            (3. * height * height / 80., 3. * self.r * self.r / 20.)
        } else {
            (self.h * self.h / 3., self.r * self.r / 4.)
        }
    }
    /// Distance from the centroid to the nearest bounding surface.
    pub fn depth(self) -> f64 {
        -self.outside(self.centroid()).0
    }
    /// An equal-volume prism or pyramid over a regular dodecagon. Only
    /// displaced-volume integrals use it. Contacts stay on the true surface.
    pub fn proxy(self) -> (Vec<V>, Vec<[usize; 3]>) {
        const SIDES: usize = 12;
        let half = 0.5;
        let root = 0.75f64.sqrt();
        let ring = [
            (1., 0.),
            (root, half),
            (half, root),
            (0., 1.),
            (-half, root),
            (-root, half),
            (-1., 0.),
            (-root, -half),
            (-half, -root),
            (0., -1.),
            (half, -root),
            (root, -half),
        ];
        // A regular dodecagon of circumradius R has area 3 R².
        let grow = (std::f64::consts::PI / 3.).sqrt();
        // (u, v, a) is right-handed, so the ring runs counterclockwise from above.
        let u = self.a.any_orthonormal_vector();
        let v = self.a.cross(u);
        let mut points = Vec::with_capacity(2 * SIDES);
        for (x, z) in ring {
            points.push(self.base() + (u * x + v * z) * (self.r * grow));
        }
        let mut triangles = Vec::with_capacity(4 * SIDES);
        // Seen from below, the base ring runs clockwise about the axis.
        for i in 1..SIDES - 1 {
            triangles.push([0, i + 1, i]);
        }
        if self.cone() {
            points.push(self.tip());
            for i in 0..SIDES {
                triangles.push([i, (i + 1) % SIDES, SIDES]);
            }
        } else {
            for (x, z) in ring {
                points.push(self.tip() + (u * x + v * z) * (self.top * grow));
            }
            for i in 1..SIDES - 1 {
                triangles.push([SIDES, SIDES + i, SIDES + i + 1]);
            }
            for i in 0..SIDES {
                let j = (i + 1) % SIDES;
                triangles.push([i, j, SIDES + j]);
                triangles.push([i, SIDES + j, SIDES + i]);
            }
        }
        (points, triangles)
    }
}

#[cfg(test)]
#[path = "curved_tests.rs"]
mod tests;
#[cfg(test)]
#[path = "curved_world_tests.rs"]
mod world_tests;
