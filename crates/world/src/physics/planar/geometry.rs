//! A two-dimensional narrow phase. A circle, stadium and oriented rectangle
//! are the Minkowski sums of a point, segment or rectangle and a disk.
//! Face normals and vertex-to-vertex axes cover both straight and round
//! features. Contacts and continuous casts use the same signed separation.
use super::*;

#[derive(Clone, Copy)]
struct Core {
    vertices: [V; 4],
    count: usize,
    radius: f64,
}
impl Core {
    fn new(c: Collider, plane: Plane) -> Self {
        let p = plane.project(c.p);
        let up = plane.upright();
        let mut vertices = [p; 4];
        let (count, radius) = match c.shape {
            Shape::Sphere { radius } => (1, f64::from(*radius)),
            Shape::Capsule {
                radius,
                half_height,
            } => {
                let h = (c.q * up) * f64::from(*half_height);
                vertices[0] -= h;
                vertices[1] += h;
                (2, f64::from(*radius))
            }
            Shape::Box { half_extents } => {
                let half = vec(*half_extents);
                let u = (c.q * V::X) * half.x;
                let v = (c.q * up) * half.dot(up).abs();
                vertices = [p - u - v, p + u - v, p + u + v, p - u + v];
                (4, 0.)
            }
            Shape::Mesh { .. }
            | Shape::Convex { .. }
            | Shape::Compound { .. }
            | Shape::Cylinder { .. }
            | Shape::Cone { .. } => {
                unreachable!("planar shapes were checked at authoring and restore")
            }
        };
        Self {
            vertices,
            count,
            radius,
        }
    }
    fn points(&self) -> &[V] {
        &self.vertices[..self.count]
    }
    fn interval(&self, n: V) -> (f64, f64) {
        let a = n.dot(self.vertices[0]);
        self.points()[1..].iter().fold((a, a), |(lo, hi), &p| {
            let d = n.dot(p);
            (lo.min(d), hi.max(d))
        })
    }
    fn faces(&self, plane: Plane, axis: &mut impl FnMut(V)) {
        // Opposing edges of a rectangle are parallel.
        for i in 0..self.count / 2 {
            axis((self.vertices[i + 1] - self.vertices[i]).cross(plane.normal()));
        }
    }
    fn feature(&self, n: V, t: V, d: f64, tolerance: f64) -> (f64, f64) {
        let mut lo = f64::INFINITY;
        let mut hi = f64::NEG_INFINITY;
        for &p in self.points() {
            if (n.dot(p) - d).abs() <= tolerance {
                let u = t.dot(p);
                lo = lo.min(u);
                hi = hi.max(u);
            }
        }
        (lo, hi)
    }
    fn bounds(&self) -> Bounds {
        self.points()[1..]
            .iter()
            .fold(Bounds::point(self.vertices[0]), |b, &p| b.with(p))
            .grow(self.radius)
    }
}

#[derive(Clone, Copy)]
struct Separator {
    n: V,
    gap: f64,
    low: f64,
    high: f64,
}
impl Separator {
    fn new(a: &Core, b: &Core, plane: Plane) -> Self {
        let mut best = Self {
            n: V::ZERO,
            gap: f64::NEG_INFINITY,
            low: 0.,
            high: 0.,
        };
        let mut test = |axis: V| {
            let len2 = axis.length_squared();
            if len2 < 1e-24 {
                return;
            }
            let n = axis / len2.sqrt();
            let (al, ah) = a.interval(n);
            let (bl, bh) = b.interval(n);
            let (n, low, high) = if al - bh >= bl - ah {
                (n, al, bh)
            } else {
                (-n, -ah, -bl)
            };
            let gap = low - high - (a.radius + b.radius);
            if gap > best.gap + 1e-12 {
                best = Self { n, gap, low, high };
            }
        };
        a.faces(plane, &mut test);
        b.faces(plane, &mut test);
        if a.radius + b.radius > 0. {
            for &u in a.points() {
                for &v in b.points() {
                    test(u - v);
                }
            }
        }
        if best.n == V::ZERO {
            // Coincident circles and zero-length capsule cores.
            let low = a.vertices[0].x;
            let high = b.vertices[0].x;
            best = Self {
                n: V::X,
                gap: low - high - (a.radius + b.radius),
                low,
                high,
            };
        }
        best
    }
    fn endpoints(self, a: &Core, b: &Core, plane: Plane, margin: f64) -> [Contact; 2] {
        let t = plane.normal().cross(self.n);
        // Retain both witnesses of nearly parallel faces within the contact
        // skin. The solver can then balance torques on thin stacks.
        let tolerance = (margin * 0.5).max(1e-10);
        let (u, v) = a.feature(self.n, t, self.low, tolerance);
        let (i, j) = b.feature(self.n, t, self.high, tolerance);
        let (mut lo, mut hi) = (u.max(i), v.min(j));
        if lo > hi {
            lo = (lo + hi) * 0.5;
            hi = lo;
        }
        let mid = (self.low - a.radius + self.high + b.radius) * 0.5;
        [lo, hi].map(|k| Contact {
            n: self.n,
            p: self.n * mid + t * k,
            gap: self.gap,
        })
    }
}

pub(super) fn bounds(c: Collider, plane: Plane) -> Bounds {
    Core::new(c, plane).bounds()
}

fn reach(c: Collider, plane: Plane) -> f64 {
    // The round part is invariant under rotation.
    match c.shape {
        Shape::Sphere { .. } => 0.,
        Shape::Capsule { half_height, .. } => f64::from(*half_height),
        Shape::Box { half_extents } => plane.project(vec(*half_extents)).length(),
        Shape::Mesh { .. }
        | Shape::Convex { .. }
        | Shape::Compound { .. }
        | Shape::Cylinder { .. }
        | Shape::Cone { .. } => unreachable!("validated planar shape"),
    }
}

pub(super) fn envelope(m: Motion, plane: Plane) -> Bounds {
    let b = bounds(m.collider, plane);
    let r = reach(m.collider, plane)+m.center.length();
    b.union(b.translated(m.travel))
        .grow(m.spin.length().min(2.) * r)
}

pub(super) fn contacts(a: Collider, b: Collider, plane: Plane, margin: f64) -> Patch {
    let a = Core::new(a, plane);
    let b = Core::new(b, plane);
    let d = Separator::new(&a, &b, plane);
    let mut patch = Patch::default();
    if d.gap <= margin {
        for point in d.endpoints(&a, &b, plane, margin) {
            patch.add(point);
        }
    }
    patch
}

/// Narrow the angular closing bound by also observing in the rotating
/// frame. A near-hub collision on a long lever need not advance at tip speed.
fn orbit(a: Motion, b: Motion, t: f64, plane: Plane) -> f64 {
    let relative = a.travel - b.travel;
    let center = plane.project(b.pivot() - a.pivot() - relative * t);
    relative.length()
        + a.spin.cross(center).length()
        + (a.spin - b.spin).length() * (reach(b.collider, plane)+b.center.length())
}

pub(super) fn cast(a: Motion, b: Motion, plane: Plane) -> Option<Cast> {
    let travel = a.travel - b.travel;
    let spin_a = a.spin.length() * (reach(a.collider, plane)+a.center.length());
    let spin_b = b.spin.length() * (reach(b.collider, plane)+b.center.length());
    let mut fraction = 0.;
    for _ in 0..96 {
        let u = Core::new(a.at(fraction), plane);
        let v = Core::new(b.at(fraction), plane);
        let d = Separator::new(&u, &v, plane);
        if d.gap <= CAST_EPS {
            let [left, right] = d.endpoints(&u, &v, plane, CAST_EPS);
            let contact = Contact {
                p: (left.p + right.p) * 0.5,
                ..left
            };
            return Some(Cast {
                fraction,
                contact,
                feature: Feature::NONE,
            });
        }
        let mut closing = -travel.dot(d.n) + spin_a + spin_b;
        if spin_a > 0. {
            closing = closing.min(orbit(a, b, fraction, plane));
        }
        if spin_b > 0. {
            closing = closing.min(orbit(b, a, fraction, plane));
        }
        if closing <= EPS {
            return None;
        }
        fraction += d.gap / closing;
        if fraction > 1. + 1e-12 {
            return None;
        }
        fraction = fraction.min(1.);
    }
    None
}
