//! Signed separation for pairs that include a cylinder or cone. A curved
//! surface has no finite set of separating axes, so these pairs use support
//! mappings. GJK gives the distance while the shapes are clearly apart. Near
//! contact and in penetration the pair is first moved apart along the best
//! known direction, so that GJK again measures a well-conditioned distance,
//! and the direction it returns can only increase the separation. Repeating
//! this converges on the axis of least penetration around the starting
//! direction. The reported gap is always the exact separation along the
//! reported normal. A sphere or capsule enters as its point or segment
//! core, which keeps its radius exact. All coordinates are taken relative
//! to one of the two shapes, so accuracy does not depend on world position.
use super::*;
use convex::Hull;
use curved::Frustum;

/// Distance at which a touching or overlapping pair is measured, in metres.
const NEAR: f64 = 1e-3;
const GJK_STEPS: usize = 128;
const ASCENT_STEPS: usize = 48;
/// Overlap of the cores beyond which several starting directions are tried.
const DEEP: f64 = 0.01;
const DEEP_STARTS: usize = 6;

#[derive(Clone, Copy)]
enum Core<'a> {
    Segment(V, V),
    Box(Obb),
    Tri([V; 3]),
    Hull(&'a Hull, V, Q),
    Frustum(Frustum),
}

#[derive(Clone, Copy)]
struct Solid<'a> {
    core: Core<'a>,
    radius: f64,
}

impl<'a> Solid<'a> {
    fn new(source: Primitive<'a>, origin: V) -> Self {
        let (core, radius) = match source {
            Primitive::Round(r) => (Core::Segment(r.a - origin, r.b - origin), r.r),
            Primitive::Poly(Poly::Box(b)) => (Core::Box(b.shifted(-origin)), 0.),
            Primitive::Poly(Poly::Tri(t)) => (Core::Tri(t.map(|p| p - origin)), 0.),
            Primitive::Hull(c) => (
                Core::Hull(c.hull.expect("validated convex"), c.p - origin, c.q),
                0.,
            ),
            Primitive::Curved(f) => (Core::Frustum(f.shifted(-origin)), 0.),
        };
        Self { core, radius }
    }
    fn local(hull: &'a Hull, origin: V) -> Self {
        let core = match hull.curve() {
            Some(f) => Core::Frustum(f.shifted(-origin)),
            None => Core::Hull(hull, -origin, Q::IDENTITY),
        };
        Self { core, radius: 0. }
    }
    fn center(&self) -> V {
        match self.core {
            Core::Segment(a, b) => (a + b) * 0.5,
            Core::Box(b) => b.world(V::ZERO),
            Core::Tri([a, b, c]) => (a + b + c) / 3.,
            Core::Hull(h, p, q) => p + q * h.centroid(),
            Core::Frustum(f) => f.c,
        }
    }
    /// A furthest point of the core along d. Ties keep the first candidate.
    fn support(&self, d: V) -> V {
        match self.core {
            Core::Segment(a, b) => {
                if d.dot(b - a) > 0. {
                    b
                } else {
                    a
                }
            }
            Core::Box(b) => b.support(d),
            Core::Tri(points) => furthest(points.into_iter(), d),
            Core::Hull(h, p, q) => p + q * furthest(h.points.iter().copied(), q.conjugate() * d),
            Core::Frustum(f) => f.support(d),
        }
    }
    /// Unit face normals and axes that can carry a flat contact.
    fn axes(&self, mut visit: impl FnMut(V)) {
        match self.core {
            Core::Segment(..) => {}
            Core::Box(b) => b.axes().into_iter().for_each(visit),
            Core::Tri([a, b, c]) => visit((b - a).cross(c - a).normalize()),
            Core::Hull(h, _, q) => h.faces.iter().for_each(|f| visit(q * f.normal)),
            Core::Frustum(f) => visit(f.a),
        }
    }
    fn curved(&self) -> bool {
        matches!(self.core, Core::Frustum(_))
    }
}

fn furthest(mut points: impl Iterator<Item = V>, d: V) -> V {
    let mut best = points.next().expect("nonempty support set");
    let mut reach = best.dot(d);
    for p in points {
        let x = p.dot(d);
        if x > reach {
            reach = x;
            best = p;
        }
    }
    best
}

/// A point of the Minkowski difference with the points that produced it.
#[derive(Clone, Copy, Default)]
struct Vertex {
    w: V,
    a: V,
    b: V,
}

/// The first shape is moved by shift. Its witness stays unmoved.
fn vertex(a: &Solid, b: &Solid, d: V, shift: V) -> Vertex {
    let pa = a.support(d);
    let pb = b.support(-d);
    Vertex {
        w: pa - pb + shift,
        a: pa,
        b: pb,
    }
}

#[derive(Clone, Copy, Default)]
struct Simplex {
    v: [Vertex; 4],
    n: usize,
}

/// Barycentric coordinates of the point of triangle abc nearest the origin.
fn nearest_on_triangle(a: V, b: V, c: V) -> [f64; 3] {
    let ab = b - a;
    let ac = c - a;
    let d1 = -ab.dot(a);
    let d2 = -ac.dot(a);
    if d1 <= 0. && d2 <= 0. {
        return [1., 0., 0.];
    }
    let d3 = -ab.dot(b);
    let d4 = -ac.dot(b);
    if d3 >= 0. && d4 <= d3 {
        return [0., 1., 0.];
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0. && d1 >= 0. && d3 <= 0. {
        let v = if d1 - d3 > 0. { d1 / (d1 - d3) } else { 0. };
        return [1. - v, v, 0.];
    }
    let d5 = -ab.dot(c);
    let d6 = -ac.dot(c);
    if d6 >= 0. && d5 <= d6 {
        return [0., 0., 1.];
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0. && d2 >= 0. && d6 <= 0. {
        let w = if d2 - d6 > 0. { d2 / (d2 - d6) } else { 0. };
        return [1. - w, 0., w];
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0. && d4 - d3 >= 0. && d5 - d6 >= 0. {
        let sum = (d4 - d3) + (d5 - d6);
        let w = if sum > 0. { (d4 - d3) / sum } else { 0. };
        return [0., 1. - w, w];
    }
    let sum = va + vb + vc;
    if sum <= 0. {
        // A sliver. Its longest edge already contains the nearest point.
        return [1., 0., 0.];
    }
    let v = vb / sum;
    let w = vc / sum;
    [1. - v - w, v, w]
}

impl Simplex {
    fn push(&mut self, v: Vertex) {
        self.v[self.n] = v;
        self.n += 1;
    }
    fn keep(&mut self, weights: [f64; 4]) -> Vertex {
        let mut out = Vertex::default();
        let mut count = 0;
        for i in 0..self.n {
            let k = weights[i];
            if k > 0. {
                let p = self.v[i];
                out.w += p.w * k;
                out.a += p.a * k;
                out.b += p.b * k;
                self.v[count] = p;
                count += 1;
            }
        }
        self.n = count;
        out
    }
    /// Reduce to the smallest face holding the point nearest the origin and
    /// return that point. None once a tetrahedron encloses the origin.
    fn nearest(&mut self) -> Option<Vertex> {
        let p = self.v.map(|v| v.w);
        let weights = match self.n {
            1 => [1., 0., 0., 0.],
            2 => {
                let d = p[1] - p[0];
                let t = -p[0].dot(d);
                let len = d.length_squared();
                if t <= 0. || len <= 0. {
                    [1., 0., 0., 0.]
                } else if t >= len {
                    [0., 1., 0., 0.]
                } else {
                    [1. - t / len, t / len, 0., 0.]
                }
            }
            3 => {
                let [u, v, w] = nearest_on_triangle(p[0], p[1], p[2]);
                [u, v, w, 0.]
            }
            _ => {
                // The origin is enclosed only when it is behind all four
                // faces of a tetrahedron with real volume. A flat one, as
                // four points of one rim or face make, encloses nothing.
                let size = p.iter().fold(0f64, |m, v| m.max(v.length_squared())).sqrt();
                let mut enclosed = true;
                let mut best = ([0.; 4], f64::INFINITY);
                for skip in 0..4 {
                    let [i, j, k] = [[1, 2, 3], [0, 2, 3], [0, 1, 3], [0, 1, 2]][skip];
                    let n = (p[j] - p[i]).cross(p[k] - p[i]);
                    let apex = (p[skip] - p[i]).dot(n);
                    let side = -p[i].dot(n);
                    if apex.abs() <= 1e-10 * size * n.length() || side * apex <= 0. {
                        enclosed = false;
                    }
                    let bary = nearest_on_triangle(p[i], p[j], p[k]);
                    let point = p[i] * bary[0] + p[j] * bary[1] + p[k] * bary[2];
                    let d2 = point.length_squared();
                    if d2 < best.1 {
                        let mut weights = [0.; 4];
                        weights[i] = bary[0];
                        weights[j] = bary[1];
                        weights[k] = bary[2];
                        best = (weights, d2);
                    }
                }
                if enclosed {
                    return None;
                }
                best.0
            }
        };
        Some(self.keep(weights))
    }
}

/// Distance between two cores after moving the first by shift. Unless they
/// touch or overlap, returns the nearest point of the difference with its
/// witnesses, the greatest separation found along any direction tried, and
/// that direction. The nearest point settles to rounding long before its
/// direction does, so the best direction is tracked on its own.
fn gjk(a: &Solid, b: &Solid, shift: V) -> Option<(Vertex, f64, V)> {
    let mut guess = a.center() + shift - b.center();
    if guess.length_squared() < 1e-24 {
        guess = V::X;
    }
    let mut simplex = Simplex::default();
    let mut near = vertex(a, b, guess, shift);
    simplex.push(near);
    let mut scale = near.w.length();
    let mut lower = f64::NEG_INFINITY;
    let mut normal = V::ZERO;
    for _ in 0..GJK_STEPS {
        let vv = near.w.length_squared();
        if vv <= 1e-28 * (1. + scale * scale) {
            return None;
        }
        let len = vv.sqrt();
        let next = vertex(a, b, -near.w, shift);
        scale = scale.max(next.w.length());
        let vw = near.w.dot(next.w);
        if vw / len > lower {
            lower = vw / len;
            normal = near.w / len;
        }
        if vv - vw <= 1e-14 * vv + 4e-16 * scale * len
            || simplex.v[..simplex.n].iter().any(|old| old.w == next.w)
            || simplex.n == 4
        {
            break;
        }
        simplex.push(next);
        let point = simplex.nearest()?;
        if point.w.length_squared() >= vv {
            break;
        }
        near = point;
    }
    Some((near, lower, normal))
}

/// The best separating direction found, pointing from b toward a, with the
/// signed gap along it and one surface point on each shape.
#[derive(Clone, Copy)]
struct Axis {
    n: V,
    gap: f64,
    pa: V,
    pb: V,
}

fn along(a: &Solid, b: &Solid, n: V) -> Axis {
    let pa = a.support(-n) - n * a.radius;
    let pb = b.support(n) + n * b.radius;
    Axis {
        n,
        gap: (pa - pb).dot(n),
        pa,
        pb,
    }
}

/// Starting directions for an overlapping pair: the flat features of both
/// shapes, the line of centres, the side of each curved shape that faces
/// the other, and a fixed set covering the sphere.
fn seeds(a: &Solid, b: &Solid, mut visit: impl FnMut(V)) {
    const H: f64 = std::f64::consts::FRAC_1_SQRT_2;
    const T: f64 = 0.5773502691896258;
    let between = a.center() - b.center();
    let mut both = |d: V| {
        if let Some(d) = d.try_normalize() {
            visit(d);
            visit(-d);
        }
    };
    a.axes(&mut both);
    b.axes(&mut both);
    both(between);
    for (s, toward) in [(a, between), (b, -between)] {
        if let Core::Frustum(f) = s.core {
            let radial = toward - f.a * toward.dot(f.a);
            both(radial);
            if let Some(u) = radial.try_normalize() {
                // The outward normal of the lateral surface on that side.
                both(u * (2. * f.h) + f.a * (f.r - f.top));
            }
        }
    }
    for d in [
        dvec3(1., 0., 0.),
        dvec3(0., 1., 0.),
        dvec3(0., 0., 1.),
        dvec3(H, H, 0.),
        dvec3(H, -H, 0.),
        dvec3(H, 0., H),
        dvec3(H, 0., -H),
        dvec3(0., H, H),
        dvec3(0., H, -H),
        dvec3(T, T, T),
        dvec3(T, T, -T),
        dvec3(T, -T, T),
        dvec3(T, -T, -T),
    ] {
        visit(d);
        visit(-d);
    }
}

fn solve(a: &Solid, b: &Solid) -> Axis {
    let radii = a.radius + b.radius;
    let finish = |near: Vertex, n: V, gap: f64| Axis {
        n,
        gap,
        pa: near.a - n * a.radius,
        pb: near.b + n * b.radius,
    };
    let apart = gjk(a, b, V::ZERO);
    let mut axis = match apart {
        Some((near, lower, n)) if lower > 0.5 * NEAR => {
            // The exact separation along a direction never exceeds the
            // distance, which keeps advancement conservative.
            finish(near, n, along(a, b, n).gap)
        }
        _ => {
            // Rank the starting directions, most separating first.
            let mut starts = Vec::<Axis>::with_capacity(48);
            if let Some((_, _, n)) = apart {
                starts.push(along(a, b, n));
            }
            seeds(a, b, |n| starts.push(along(a, b, n)));
            starts.sort_by(|x, y| y.gap.total_cmp(&x.gap));
            let climb = |mut best: Axis| {
                let mut last = None::<V>;
                for _ in 0..ASCENT_STEPS {
                    // Apart by NEAR along the current normal, so at least
                    // that far apart in every direction.
                    let shift = best.n * (NEAR - (best.gap + radii));
                    let Some((near, _, n)) = gjk(a, b, shift) else {
                        break;
                    };
                    let gap = along(a, b, n).gap;
                    if gap <= best.gap {
                        break;
                    }
                    let step = n - best.n;
                    let gained = gap - best.gap;
                    best = finish(near, n, gap);
                    if gained <= 1e-13 || step.length_squared() <= 1e-24 {
                        break;
                    }
                    // On a curved feature the steps shrink by a constant
                    // ratio. Jump to the limit that ratio predicts, and
                    // keep the jump only if it separates better.
                    let ratio = last.map_or(0., |old: V| step.dot(old) / old.length_squared());
                    last = Some(step);
                    if ratio > 0.05 && ratio < 0.9995 {
                        let ahead = (n + step * (ratio / (1. - ratio))).normalize();
                        let trial = along(a, b, ahead);
                        if trial.gap > best.gap {
                            best = trial;
                            last = None;
                        }
                    }
                }
                best
            };
            let mut best = climb(starts[0]);
            // A deep overlap can have several locally least directions.
            // Climb from a few well separated starts and keep the best.
            if best.gap + radii < -DEEP {
                let mut used = vec![starts[0].n];
                for start in &starts[1..] {
                    if used.len() == DEEP_STARTS {
                        break;
                    }
                    if used.iter().any(|n| n.dot(start.n) > 0.8) {
                        continue;
                    }
                    used.push(start.n);
                    let other = climb(*start);
                    if other.gap > best.gap {
                        best = other;
                    }
                }
            }
            best
        }
    };
    // Prefer the exact normal of a flat feature over its iterated estimate.
    // Polyhedral faces win over a cap of the curved shape.
    let mut snapped = false;
    for flat in [false, true] {
        for s in [a, b] {
            if snapped || s.curved() != flat {
                continue;
            }
            s.axes(|c| {
                let c = if c.dot(axis.n) < 0. { -c } else { c };
                if snapped || c.dot(axis.n) < 1. - 5e-9 {
                    return;
                }
                let exact = along(a, b, c);
                if exact.gap >= axis.gap - 1e-9 {
                    axis = exact;
                    snapped = true;
                }
            });
        }
    }
    axis
}

/// Points of a shape within a tolerance of its supporting plane, as a
/// point, a segment or a convex ring with the outward normal of its plane.
struct Feature {
    points: Vec<V>,
    flat: Option<V>,
    curved: bool,
}

fn feature(s: &Solid, d: V, tolerance: f64) -> Feature {
    let lift = d * s.radius;
    let mut flat = None;
    let points = match s.core {
        Core::Segment(a, b) => {
            let (x, y) = (a.dot(d), b.dot(d));
            if a != b && (x - y).abs() <= tolerance {
                vec![a + lift, b + lift]
            } else if y > x {
                vec![b + lift]
            } else {
                vec![a + lift]
            }
        }
        Core::Box(b) => {
            let axes = b.axes();
            let mut corner = b.world(V::ZERO);
            let mut free = [0usize; 3];
            let mut count = 0;
            for i in 0..3 {
                let t = d.dot(axes[i]);
                if t.abs() * 2. * b.half[i] <= tolerance {
                    free[count] = i;
                    count += 1;
                } else {
                    corner += axes[i] * (b.half[i] * t.signum());
                    if flat.is_none() {
                        flat = Some(axes[i] * t.signum());
                    }
                }
            }
            match count {
                0 => vec![corner],
                1 => {
                    let e = axes[free[0]] * b.half[free[0]];
                    vec![corner - e, corner + e]
                }
                2 => {
                    let e = axes[free[0]] * b.half[free[0]];
                    let f = axes[free[1]] * b.half[free[1]];
                    vec![corner - e - f, corner + e - f, corner + e + f, corner - e + f]
                }
                _ => vec![b.support(d)],
            }
        }
        Core::Tri(points) => {
            let reach = points.iter().map(|p| p.dot(d)).fold(f64::NEG_INFINITY, f64::max);
            let near: Vec<V> = points
                .into_iter()
                .filter(|p| reach - p.dot(d) <= tolerance)
                .collect();
            let n = (points[1] - points[0]).cross(points[2] - points[0]).normalize();
            flat = Some(if n.dot(d) < 0. { -n } else { n });
            near
        }
        Core::Hull(h, p, q) => {
            let local = q.conjugate() * d;
            let reach = h.points.iter().map(|v| v.dot(local)).fold(f64::NEG_INFINITY, f64::max);
            let near = |v: V| reach - v.dot(local) <= tolerance;
            let mut face = 0;
            for (i, f) in h.faces.iter().enumerate() {
                if f.normal.dot(local) > h.faces[face].normal.dot(local) {
                    face = i;
                }
            }
            let ring = &h.faces[face].ring;
            let world = |v: V| p + q * v;
            if ring.iter().all(|&i| near(h.points[i])) {
                flat = Some(q * h.faces[face].normal);
                ring.iter().map(|&i| world(h.points[i])).collect()
            } else {
                // An edge, as the two most distant points on the plane.
                let on: Vec<V> = h.points.iter().copied().filter(|v| near(*v)).collect();
                let mut pair = (on[0], on[0]);
                let mut span = 0.;
                for (i, &u) in on.iter().enumerate() {
                    for &v in &on[i + 1..] {
                        let d2 = u.distance_squared(v);
                        if d2 > span {
                            span = d2;
                            pair = (u, v);
                        }
                    }
                }
                if span > 0. {
                    vec![world(pair.0), world(pair.1)]
                } else {
                    vec![world(pair.0)]
                }
            }
        }
        Core::Frustum(f) => {
            let x = d.dot(f.a);
            let radial = d - f.a * x;
            let s = radial.length();
            let high = f.h * x + f.top * s;
            let low = -f.h * x + f.r * s;
            let (end, radius, value) = if x > 0. {
                (f.tip(), f.top, high)
            } else {
                (f.base(), f.r, low)
            };
            let u = if s > 1e-9 {
                radial / s
            } else {
                f.a.any_orthonormal_vector()
            };
            if radius > 0. && value >= high.max(low) - tolerance && 2. * radius * s <= tolerance {
                // A cap. Four rim points fixed on the body, so a resting
                // cap keeps the same contacts from step to step. Within
                // the tolerance any rim point is as deep as the deepest.
                let (across, side) = (f.x, f.a.cross(f.x));
                flat = Some(if x > 0. { f.a } else { -f.a });
                [across, side, -across, -side]
                    .into_iter()
                    .map(|w| end + w * radius)
                    .collect()
            } else if s > 1e-9 && (high - low).abs() <= tolerance {
                vec![f.base() + u * f.r, f.tip() + u * f.top]
            } else {
                vec![f.support(d)]
            }
        }
    };
    Feature {
        flat: flat.filter(|_| points.len() >= 3),
        points,
        curved: s.curved(),
    }
}

/// Clip a convex ring or segment to the prism over a reference ring.
fn clip(mut points: Vec<V>, reference: &[V], normal: V) -> Vec<V> {
    let center = reference.iter().copied().sum::<V>() / reference.len() as f64;
    let mut next = Vec::with_capacity(points.len() + reference.len());
    for (i, &a) in reference.iter().enumerate() {
        let b = reference[(i + 1) % reference.len()];
        let Some(mut side) = (b - a).cross(normal).try_normalize() else {
            continue;
        };
        if (a - center).dot(side) < 0. {
            side = -side;
        }
        next.clear();
        let closed = points.len() > 2;
        let mut last = points[points.len() - 1];
        let mut d0 = (last - a).dot(side);
        for (k, &current) in points.iter().enumerate() {
            let d1 = (current - a).dot(side);
            if (closed || k > 0) && (d0 > EPS) != (d1 > EPS) {
                next.push(last + (current - last) * (d0 / (d0 - d1)).clamp(0., 1.));
            }
            if d1 <= EPS {
                next.push(current);
            }
            last = current;
            d0 = d1;
        }
        std::mem::swap(&mut points, &mut next);
        if points.is_empty() {
            break;
        }
    }
    points
}

/// Witness points spanning the overlap of the two supporting features.
/// Each gap is measured at its own point, so a slightly tilted cap keeps
/// only the rim points inside the contact margin.
fn patch(a: &Solid, b: &Solid, axis: Axis, margin: f64, emit: &mut dyn FnMut(Contact)) {
    let n = axis.n;
    let tolerance = 2. * margin.max(0.) + 1e-7;
    let fa = feature(a, -n, tolerance);
    let fb = feature(b, n, tolerance);
    let mut count = 0;
    let mut push = |p: V, gap: f64| {
        if gap <= margin {
            count += 1;
            emit(Contact { p, n, gap });
        }
    };
    let single = |f: &Feature| f.points.len() == 1;
    if !single(&fa) && !single(&fb) {
        let use_a = match (fa.flat, fb.flat) {
            (Some(_), Some(_)) => fb.curved && !fa.curved,
            (Some(_), None) => true,
            _ => false,
        };
        let (reference, incident) = if use_a { (&fa, &fb) } else { (&fb, &fa) };
        if let Some(out) = reference.flat {
            let anchor = reference.points[0];
            for v in clip(incident.points.clone(), &reference.points, out) {
                let gap = (v - anchor).dot(out);
                push(v - out * (gap * 0.5), gap);
            }
        } else {
            // Two segments. Parallel lines share an interval, others a point.
            let (a0, a1, b0, b1) = (fa.points[0], fa.points[1], fb.points[0], fb.points[1]);
            let (ua, ub) = (a1 - a0, b1 - b0);
            let length = ub.length();
            let dir = ub / length;
            let (t0, t1) = ((a0 - b0).dot(dir), (a1 - b0).dot(dir));
            if ua.cross(ub).length_squared() <= 1e-6 * ua.length_squared() * ub.length_squared()
                && (t1 - t0).abs() > EPS
            {
                let (lo, hi) = (t0.min(t1).max(0.), t0.max(t1).min(length));
                if lo <= hi {
                    for t in [lo, hi] {
                        let xa = a0 + ua * ((t - t0) / (t1 - t0));
                        let xb = b0 + dir * t;
                        push((xa + xb) * 0.5, (xa - xb).dot(n));
                    }
                }
            } else {
                let (x, y) = segments(a0, a1, b0, b1);
                push((x + y) * 0.5, axis.gap);
            }
        }
    } else if single(&fa) && !single(&fb) {
        push(fa.points[0] - n * (axis.gap * 0.5), axis.gap);
    } else if single(&fb) && !single(&fa) {
        push(fb.points[0] + n * (axis.gap * 0.5), axis.gap);
    }
    if count == 0 && axis.gap <= margin {
        emit(Contact {
            p: (axis.pa + axis.pb) * 0.5,
            n,
            gap: axis.gap,
        });
    }
}

fn origin(a: Primitive, b: Primitive) -> V {
    match (a, b) {
        (Primitive::Curved(f), _) | (_, Primitive::Curved(f)) => f.c,
        _ => V::ZERO,
    }
}

pub(super) fn separate(a: Primitive, b: Primitive) -> Contact {
    let o = origin(a, b);
    let (a, b) = (Solid::new(a, o), Solid::new(b, o));
    let axis = solve(&a, &b);
    let mut p = (axis.pa + axis.pb) * 0.5;
    if axis.gap <= CAST_EPS {
        // Report the middle of a flat contact, not an arbitrary corner.
        let mut sum = V::ZERO;
        let mut count = 0.;
        patch(&a, &b, axis, CAST_EPS.max(axis.gap + CAST_EPS), &mut |c| {
            sum += c.p;
            count += 1.;
        });
        if count > 0. {
            p = sum / count;
        }
    }
    Contact {
        p: p + o,
        n: axis.n,
        gap: axis.gap,
    }
}

pub(super) fn manifold(a: Primitive, b: Primitive, margin: f64, emit: &mut dyn FnMut(Contact)) {
    let o = origin(a, b);
    let (a, b) = (Solid::new(a, o), Solid::new(b, o));
    let axis = solve(&a, &b);
    if axis.gap <= margin {
        patch(&a, &b, axis, margin, &mut |c| emit(Contact { p: c.p + o, ..c }));
    }
}

/// Signed gap between two prepared solids in one local frame.
pub(super) fn local_gap(a: &Hull, b: &Hull) -> f64 {
    let o = a.centroid();
    solve(&Solid::local(a, o), &Solid::local(b, o)).gap
}
