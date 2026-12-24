//! Convex solids share the solver's signed separation convention. Internal
//! triangulation diagonals never enter the normal-cone or clipping tests.
use super::*;
use convex::{Edge, Face, Hull};
use std::sync::OnceLock;

struct World<'a> {
    points: Vec<V>,
    faces: &'a [Face],
    normals: Vec<V>,
    edges: &'a [Edge],
}

impl<'a> World<'a> {
    fn new(source: Primitive<'a>) -> Self {
        match source {
            Primitive::Hull(c) => {
                let hull = c.hull.unwrap();
                Self::from_hull(hull, |v| c.p + c.q * v, |n| c.q * n)
            }
            Primitive::Poly(Poly::Box(b)) => {
                static UNIT: OnceLock<Hull> = OnceLock::new();
                let cube = UNIT.get_or_init(|| {
                    Hull::new(
                        &[
                            [-1., -1., -1.],
                            [1., -1., -1.],
                            [1., 1., -1.],
                            [-1., 1., -1.],
                            [-1., -1., 1.],
                            [1., -1., 1.],
                            [1., 1., 1.],
                            [-1., 1., 1.],
                        ],
                        &[
                            [0, 2, 1],
                            [0, 3, 2],
                            [4, 5, 6],
                            [4, 6, 7],
                            [0, 1, 5],
                            [0, 5, 4],
                            [3, 7, 6],
                            [3, 6, 2],
                            [0, 4, 7],
                            [0, 7, 3],
                            [1, 2, 6],
                            [1, 6, 5],
                        ],
                    )
                    .unwrap()
                });
                Self::from_hull(cube, |v| b.world(v * b.half), |n| b.vector(n))
            }
            Primitive::Poly(Poly::Tri(points)) => {
                static SIDES: OnceLock<[Face; 2]> = OnceLock::new();
                let faces = SIDES.get_or_init(|| {
                    [
                        Face {
                            ring: vec![0, 1, 2],
                            normal: V::ZERO,
                        },
                        Face {
                            ring: vec![0, 2, 1],
                            normal: V::ZERO,
                        },
                    ]
                });
                let [a, b, c] = points;
                let n = (b - a).cross(c - a).normalize();
                Self {
                    points: points.to_vec(),
                    faces,
                    normals: vec![n, -n],
                    edges: &[
                        Edge {
                            a: 0,
                            b: 1,
                            across: [2, 2],
                        },
                        Edge {
                            a: 1,
                            b: 2,
                            across: [0, 0],
                        },
                        Edge {
                            a: 2,
                            b: 0,
                            across: [1, 1],
                        },
                    ],
                }
            }
            Primitive::Round(_) | Primitive::Curved(_) => unreachable!(),
        }
    }
    fn from_hull(hull: &'a Hull, transform: impl Fn(V) -> V, rotate: impl Fn(V) -> V) -> Self {
        Self {
            points: hull.points.iter().copied().map(transform).collect(),
            faces: &hull.faces,
            normals: hull.faces.iter().map(|f| rotate(f.normal)).collect(),
            edges: &hull.edges,
        }
    }
    fn support(&self, dir: V) -> V {
        let mut best = self.points[0];
        let mut d = dir.dot(best);
        for &v in &self.points[1..] {
            let x = v.dot(dir);
            if x > d {
                d = x;
                best = v
            }
        }
        best
    }
    fn vertex(&self, face: usize) -> V {
        self.points[self.faces[face].ring[0]]
    }
    fn direction(&self, e: Edge) -> V {
        self.points[e.b] - self.points[e.a]
    }
    fn supports(&self, e: Edge, n: V) -> bool {
        e.across
            .iter()
            .all(|&v| (self.points[v] - self.points[e.a]).dot(n) <= EPS)
    }
}

#[derive(Copy, Clone)]
enum Feature {
    Face(bool, usize),
    Edges(Edge, Edge),
}
struct Axis {
    n: V,
    gap: f64,
    feature: Feature,
}

fn cross_axis(u: V, v: V) -> Option<V> {
    let n = u.cross(v);
    let d = n.length_squared();
    if d <= 1e-20 * u.length_squared() * v.length_squared() {
        None
    } else {
        Some(n / d.sqrt())
    }
}

const FACE_REL_BIAS: f64 = 0.98;
const FACE_ABS_BIAS: f64 = 1e-5;

pub(in crate::physics) fn part_gap(a: &Hull, b: &Hull) -> f64 {
    if a.curve().is_some() || b.curve().is_some() {
        return support::local_gap(a, b);
    }
    let left = World::from_hull(a, |v| v, |n| n);
    let right = World::from_hull(b, |v| v, |n| n);
    sat::<true>(&left, &right, None).gap
}

// Contact generation prefers stable face features across near-ties.
// Validation needs the actual maximum gap, even on a submillimetre seam.
// Its input is the untransformed f32 geometry promoted to f64.
fn sat<const VALIDATING: bool>(a: &World, b: &World, early_exit: Option<f64>) -> Axis {
    let face_tie = if VALIDATING { 0. } else { EPS };
    let edge_tie = if VALIDATING { 0. } else { 1e-9 };
    let mut best = Axis {
        gap: f64::NEG_INFINITY,
        n: V::ZERO,
        feature: Feature::Face(false, 0),
    };
    for (r, s, flip) in [(a, b, false), (b, a, true)] {
        for (i, &out) in r.normals.iter().enumerate() {
            let reference = if VALIDATING {
                r.support(out)
            } else {
                r.vertex(i)
            };
            let gap = (s.support(-out) - reference).dot(out);
            if gap > best.gap + face_tie {
                best = Axis {
                    gap,
                    n: if flip { out } else { -out },
                    feature: Feature::Face(flip, i),
                };
                if let Some(limit) = early_exit
                    && gap > limit
                {
                    return best;
                }
            }
        }
    }
    if best.gap > early_exit.unwrap_or(0.01) {
        return best;
    }
    let best_face_gap = best.gap;
    let face_threshold = FACE_REL_BIAS * best_face_gap + FACE_ABS_BIAS;
    for &u in a.edges {
        let axis_a = a.direction(u);
        for &v in b.edges {
            let Some(axis) = cross_axis(axis_a, b.direction(v)) else {
                continue;
            };
            // The two edges must support their shapes on opposite sides.
            // Reject internal axes before touching the full point arrays.
            for n in [axis, -axis] {
                if !a.supports(u, -n) || !b.supports(v, n) {
                    continue;
                }
                let gap = (a.points[u.a] - b.points[v.a]).dot(n);
                let pre_threshold = if !VALIDATING && best_face_gap <= 0.0 && gap <= 0.0 {
                    (best.gap + edge_tie).max(face_threshold)
                } else {
                    best.gap + edge_tie
                };
                if gap <= pre_threshold {
                    continue;
                }
                let actual = (a.support(-n) - b.support(n)).dot(n);
                let threshold = if !VALIDATING && best_face_gap <= 0.0 && actual <= 0.0 {
                    (best.gap + edge_tie).max(face_threshold)
                } else {
                    best.gap + edge_tie
                };
                if actual > threshold && (VALIDATING || gap - actual < 1e-8) {
                    best = Axis {
                        gap: actual,
                        n,
                        feature: Feature::Edges(u, v),
                    };
                    if let Some(limit) = early_exit
                        && actual > limit
                    {
                        return best;
                    }
                }
            }
        }
    }
    best
}

// Project the incident polygon onto the reference plane's side halfspaces.
// One witness per surviving vertex, including true edge intersections.
fn clip(r: &World, s: &World, face: usize, mut emit: impl FnMut(V, f64)) -> bool {
    let side = r.normals[face];
    let ring = &r.faces[face].ring;
    let anchor = r.vertex(face);
    let closest = s.support(-side);
    let mut best = f64::INFINITY;
    let mut incident = 0;
    for (i, f) in s.faces.iter().enumerate() {
        let dot = side.dot(s.normals[i]);
        if dot < best
            && f.ring
                .iter()
                .any(|&v| (s.points[v] - closest).dot(side) <= EPS)
        {
            best = dot;
            incident = i;
        }
    }
    let mut polygon: Vec<_> = s.faces[incident]
        .ring
        .iter()
        .map(|&i| s.points[i])
        .collect();
    let mut next = Vec::with_capacity(polygon.len() + ring.len());
    let mut x = r.points[*ring.last().unwrap()];
    for &j in ring {
        let y = r.points[j];
        let outward = (y - x).cross(side).normalize();
        let mut a = *polygon.last().unwrap();
        let mut da = (a - x).dot(outward);
        next.clear();
        for &b in &polygon {
            let db = (b - x).dot(outward);
            if (da > EPS) != (db > EPS) {
                next.push(a + (b - a) * (da / (da - db)).clamp(0., 1.));
            }
            if db <= EPS {
                next.push(b);
            }
            a = b;
            da = db;
        }
        if next.is_empty() {
            return false;
        }
        std::mem::swap(&mut polygon, &mut next);
        x = y;
    }
    for p in polygon {
        let gap = side.dot(p - anchor);
        emit(p - side * (gap * 0.5), gap)
    }
    true
}

pub(super) fn poly(
    a: Primitive,
    b: Primitive,
    margin: f64,
    mut emit: Option<&mut dyn FnMut(Contact)>,
) -> Contact {
    let (a, b) = (World::new(a), World::new(b));
    let early_exit = emit.is_some().then(|| margin.max(CAST_EPS));
    let Axis { n, gap, feature } = sat::<false>(&a, &b, early_exit);
    // A separated axis can be advanced conservatively without a manifold.
    if gap > CAST_EPS && (emit.is_none() || gap > margin) {
        return Contact { n, gap, p: V::ZERO };
    }
    let p = match feature {
        Feature::Edges(u, v) => {
            let (x, y) = segments(a.points[u.a], a.points[u.b], b.points[v.a], b.points[v.b]);
            (x + y) * 0.5
        }
        Feature::Face(flip, i) => {
            let (r, s) = if flip { (&b, &a) } else { (&a, &b) };
            let mut deepest = Contact {
                n,
                p: V::ZERO,
                gap: f64::INFINITY,
            };
            if clip(r, s, i, |p, gap| {
                let c = Contact { p, n, gap };
                if gap < deepest.gap {
                    deepest = c
                }
                if let Some(f) = emit.as_mut() {
                    f(c)
                }
            }) {
                return deepest;
            }
            s.support(-r.normals[i]) - r.normals[i] * (0.5 * gap)
        }
    };
    let c = Contact { n, gap, p };
    if let Some(f) = emit {
        f(c)
    }
    c
}

// Exact capsule/solid distance. Outside the solid, edge and corner normals
// come from the nearest pair, not a face expanded by the capsule radius.
// A spine crossing the solid uses the facets of hull minus segment.
pub(super) fn round(r: Round, c: Collider) -> Contact {
    let h = c.hull.unwrap();
    let inv = c.q.conjugate();
    let a = inv * (r.a - c.p);
    let b = inv * (r.b - c.p);
    let mut d = f64::NEG_INFINITY;
    let mut normal = V::ZERO;
    let (mut entry, mut exit) = (0f64, 1f64);
    let mut outside = false;
    for f in &h.faces {
        let origin = h.points[f.ring[0]];
        let x = (a - origin).dot(f.normal);
        let y = (b - origin).dot(f.normal);
        let gap = x.min(y);
        if gap > d {
            normal = f.normal;
            d = gap
        }
        if gap > EPS {
            outside = true
        }
        if x > 0. && y <= 0. {
            entry = entry.max(x / (x - y))
        }
        if y > 0. && x <= 0. {
            exit = exit.min(x / (x - y))
        }
    }
    let inside = !outside && entry <= exit + EPS;
    if inside && a == b {
        let n = c.q * normal;
        return Contact {
            n,
            gap: d - r.r,
            p: r.a - n * ((d + r.r) * 0.5),
        };
    }
    if inside {
        for &e in &h.edges {
            let origin = h.points[e.a];
            let Some(axis) = cross_axis(b - a, h.points[e.b] - origin) else {
                continue;
            };
            for n in [axis, -axis] {
                let gap = (a - origin).dot(n);
                if gap > d + EPS
                    && e.across
                        .iter()
                        .all(|&i| (h.points[i] - origin).dot(n) <= EPS)
                    && h.points.iter().all(|&v| (v - origin).dot(n) <= EPS)
                {
                    d = gap;
                    normal = n;
                }
            }
        }
    }
    // For an intersecting spine recover a witness at first separation,
    // then undo half its translation to obtain the requested midpoint.
    let offset = if inside {
        normal * (CAST_EPS - d)
    } else {
        V::ZERO
    };
    let spine = Round {
        a: a + offset,
        b: b + offset,
        r: 0.,
    };
    let mut nearest = Contact {
        gap: f64::INFINITY,
        ..Default::default()
    };
    for tri in &h.triangles {
        let t = round_triangle(spine, tri.map(|v| h.points[v]));
        if t.gap < nearest.gap {
            nearest = t
        }
    }
    let (n, dist) = if inside {
        (normal, d)
    } else {
        (nearest.n, nearest.gap)
    };
    Contact {
        n: c.q * n,
        gap: dist - r.r,
        p: c.p + c.q * (nearest.p - (offset + n * r.r) * 0.5),
    }
}

// Late in a grazing, rotating cast the global tip-speed bound can become
// arbitrarily loose. For a fixed normal, a point r relative to the rotation
// pivot satisfies
//   n·R(dt)r <= (n + dt * n×w)·r + 0.5 * |n×w| * |w×r| * dt².
// Maximize over every point of each body. This convex upper envelope of
// the closure is zero at dt=0, so testing the endpoint certifies the entire
// interval, even if the support vertex changes in between.
fn extent(m: Motion, q: Q, direction: V) -> f64 {
    let local = q.conjugate() * direction;
    let span = match m.collider.shape {
        Shape::Convex { .. } => m
            .collider
            .hull
            .unwrap()
            .points
            .iter()
            .map(|p| p.dot(local))
            .fold(f64::NEG_INFINITY, f64::max),
        Shape::Box { half_extents } => local.abs().dot(vec(*half_extents)),
        Shape::Capsule { half_height, .. } => local.y.abs() * f64::from(*half_height),
        Shape::Cylinder { .. } | Shape::Cone { .. } => m
            .collider
            .shape
            .frustum()
            .expect("solid of revolution")
            .extent(local),
        // Spherical radii are invariant. A mesh target is always fixed.
        Shape::Sphere { .. } | Shape::Mesh { .. } => 0.,
        Shape::Compound { .. } => unreachable!("casts use individual parts"),
    };
    span - m.center.dot(local)
}

// A face normal can rotate with the incident body. In that rotating frame
// the reference body stays fixed and the other pivot follows a curved
// path R(-wt)(offset + velocity*t). Bound its second derivative and that
// of each relatively rotating vertex over [0,dt]. Spherical radii drop
// out of both support differences because any rotation preserves them.
fn rotating_bound<'a>(
    anchor: Motion,
    other: Motion<'a>,
    axis: V,
    speed: f64,
    time: f64,
) -> impl Fn(f64) -> f64 + 'a {
    let w = anchor.spin;
    let velocity = other.travel - anchor.travel;
    let offset = other.pivot() - anchor.pivot() + velocity * time;
    let projection = w.cross(axis).length();
    let slope = axis.dot(velocity - w.cross(offset));
    let accel = projection
        * (w.cross(offset).length()
            + 2. * velocity.length()
            + w.length() * other.radius()
            + 2. * speed)
        + other.spin.length() * speed;
    let curvature = projection * w.cross(velocity).length();
    let tangent = axis.cross(other.spin - w);
    let q = other.at(time).q;
    let initial = extent(other, q, axis);
    move |step| {
        slope * step
            + (extent(other, q, axis + tangent * step) - initial)
            + 0.5 * (accel + curvature * step) * step * step
    }
}

pub(super) fn advance(
    a: Motion,
    b: Motion,
    time: f64,
    c: Contact,
    mut dt: f64,
    speeds: [f64; 2],
) -> f64 {
    fn bound<'a>(m: Motion<'a>, direction: V, speed: f64, time: f64) -> impl Fn(f64) -> f64 + 'a {
        let rotation = m.at(time).q;
        let tangent = direction.cross(m.spin);
        let accel = speed * tangent.length();
        let initial = if accel > 0. {
            extent(m, rotation, direction)
        } else {
            0.
        };
        move |step: f64| {
            if accel == 0. {
                return 0.;
            }
            extent(m, rotation, direction + tangent * step) - initial + 0.5 * accel * step * step
        }
    }
    let left = bound(a, -c.n, speeds[0], time);
    let right = bound(b, c.n, speeds[1], time);
    let anchored_a = (a.spin != V::ZERO && !matches!(b.collider.shape, Shape::Mesh { .. }))
        .then(|| rotating_bound(a, b, c.n, speeds[1], time));
    let anchored_b = (b.spin != V::ZERO && !matches!(a.collider.shape, Shape::Mesh { .. }))
        .then(|| rotating_bound(b, a, -c.n, speeds[0], time));
    let linear = (b.travel - a.travel).dot(c.n);
    let reserve = 1e-12 * (1. + a.radius() + b.radius());
    for _ in 0..10 {
        let next = (dt * 2.).min(1. - time);
        if next <= dt {
            break;
        }
        let cutoff = c.gap - reserve;
        if linear * next + (left(next) + right(next)) >= cutoff
            && anchored_a.as_ref().is_none_or(|f| f(next) >= cutoff)
            && anchored_b.as_ref().is_none_or(|f| f(next) >= cutoff)
        {
            break;
        }
        dt = next;
    }
    dt
}

// A ray through a filled hull has one interval. Clip it directly in the
// target's frame so a shallow or grazing ray never needs advancement.
pub(super) fn ray(a: Motion, b: Motion) -> Option<Cast> {
    let hull = b.collider.hull.unwrap();
    let inverse = b.collider.q.conjugate();
    let origin = inverse * (a.collider.p - b.collider.p);
    let travel = inverse * (a.travel - b.travel);
    let (mut enter, mut exit) = (0f64, 1f64);
    let mut entry_axis = V::ZERO;
    let mut nearest = f64::NEG_INFINITY;
    let mut near_axis = V::ZERO;
    for face in &hull.faces {
        let d = (origin - hull.points[face.ring[0]]).dot(face.normal);
        let rate = travel.dot(face.normal);
        if d > nearest {
            nearest = d;
            near_axis = face.normal;
        }
        if rate < 0. {
            let t = -d / rate;
            if t > enter {
                enter = t;
                entry_axis = face.normal;
            }
        } else if rate > 0. {
            exit = exit.min(-d / rate);
        } else if d > EPS {
            return None;
        }
    }
    if nearest <= EPS {
        let n = b.collider.q * near_axis;
        return Some(Cast {
            fraction: 0.,
            contact: Contact {
                n,
                gap: nearest,
                p: a.collider.p - n * (0.5 * nearest),
            },
            feature: super::Feature::NONE,
        });
    }
    if enter > exit + 1e-13 || entry_axis == V::ZERO {
        return None;
    }
    let fraction = enter.min(1.);
    Some(Cast {
        fraction,
        contact: Contact {
            n: b.collider.q * entry_axis,
            gap: 0.,
            p: a.collider.p + a.travel * fraction,
        },
        feature: super::Feature::NONE,
    })
}
