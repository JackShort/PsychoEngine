//! The simplest physics shape that follows a solid. Boxes, balls, capsules and
//! cylinders enclose it. A hull keeps to the solid's own corners. Whatever is
//! chosen states how far it strays from the solid at worst.
use super::{
    file::{number, numbers},
    pieces,
};
use crate::kernel::{check::body::Body, doc::ColliderKind, solid::Solid};
use glam::{DAffine3, DMat3, DQuat, DVec2, DVec3};
use manifold_rust::{linalg::Vec3, manifold::Manifold};
use serde_json::{Value, json};

/// `Auto` accepts a shape that strays less than this share of the part's
/// diagonal: 5 cm for a one metre cube.
pub const LOOSE: f64 = 0.03;
/// Beyond this a hull closes an opening, so `Auto` uses several.
const OPENING: f64 = 0.12;
/// In something large, a smaller share is still room to stand or sit in. A
/// hull that strays further than this many metres and holds more than `HOLLOW`
/// times the solid is split too, as for the cab of a car. No plain shape is
/// tried then, because a few samples can miss every window.
const ROOM: f64 = 0.05;
const HOLLOW: f64 = 2.;
/// Corners in one hull. The engine allows 64.
pub const CORNERS: usize = 32;
/// The engine's smallest half size.
const LEAST: f64 = 1e-3;

#[derive(Clone, Debug, PartialEq)]
pub enum Form {
    Box { half: DVec3 },
    Sphere { radius: f64 },
    /// Along Y. `half` leaves out the round ends.
    Capsule { radius: f64, half: f64 },
    /// Along Y.
    Cylinder { radius: f64, half: f64 },
    Convex(Hull),
}
#[derive(Clone, Debug, PartialEq)]
pub struct Fit {
    pub form: Form,
    /// Turns and moves the form into the part's space.
    pub place: DAffine3,
    /// The furthest its surface lies from the solid, in metres.
    pub error: f64,
}
impl Fit {
    pub fn json(&self) -> Value {
        let shape = match &self.form {
            Form::Box { half } => json!({"type": "box", "halfExtents": numbers(half.to_array())}),
            Form::Sphere { radius } => json!({"type": "sphere", "radius": number(*radius)}),
            Form::Capsule { radius, half } => {
                json!({"type": "capsule", "radius": number(*radius), "halfHeight": number(*half)})
            }
            Form::Cylinder { radius, half } => {
                json!({"type": "cylinder", "radius": number(*radius), "halfHeight": number(*half)})
            }
            Form::Convex(h) => json!({"type": "convex",
                "vertices": h.points.iter().map(|p| numbers(p.to_array())).collect::<Value>(), "triangles": h.triangles}),
        };
        let (_, rotation, translation) = self.place.to_scale_rotation_translation();
        json!({"shape": shape, "translation": numbers(translation.to_array()),
            "rotation": numbers(rotation.normalize().to_array()), "error": number((self.error * 1e5).round() / 1e5)})
    }
}

/// A closed convex mesh.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hull {
    pub points: Vec<DVec3>,
    pub triangles: Vec<[u32; 3]>,
}
impl Hull {
    /// None when the points lie in one plane.
    pub fn new(points: &[DVec3]) -> Option<Self> {
        let list: Vec<Vec3> = points.iter().map(|p| Vec3::new(p.x, p.y, p.z)).collect();
        let m = Manifold::hull(&list);
        let imp = m.as_impl();
        let mut place = vec![u32::MAX; imp.vert_pos.len()];
        let mut out = Self::default();
        for h in imp.halfedge.chunks(3).filter(|h| h.iter().all(|h| h.paired_halfedge >= 0)) {
            out.triangles.push([0, 1, 2].map(|k| {
                let i = h[k].start_vert as usize;
                if place[i] == u32::MAX {
                    place[i] = out.points.len() as u32;
                    let p = &imp.vert_pos[i];
                    out.points.push(DVec3::new(p.x, p.y, p.z));
                }
                place[i]
            }));
        }
        (out.triangles.len() >= 4 && out.volume() > 1e-15).then_some(out)
    }
    fn corners(&self, t: [u32; 3]) -> [DVec3; 3] {
        t.map(|i| self.points[i as usize])
    }
    pub fn volume(&self) -> f64 {
        let o = self.points.first().copied().unwrap_or_default();
        let six: f64 = self
            .triangles
            .iter()
            .map(|&t| self.corners(t).map(|p| p - o))
            .map(|[a, b, c]| a.dot(b.cross(c)))
            .sum();
        six / 6.
    }
    fn planes(&self) -> Vec<(DVec3, f64)> {
        self.triangles
            .iter()
            .map(|&t| self.corners(t))
            .filter_map(|[a, b, c]| (b - a).cross(c - a).try_normalize().map(|n| (n, n.dot(a))))
            .collect()
    }
    #[cfg(test)]
    pub fn holds(&self, p: DVec3) -> bool {
        self.planes().iter().all(|(n, d)| n.dot(p) <= *d)
    }
    /// Keep at most `most` corners, those that matter most first. Stops early
    /// once nothing sticks out by more than `slack`. Returns what still does.
    pub fn simplify(self, most: usize, slack: f64) -> (Self, f64) {
        if self.points.len() <= most.min(12) {
            return (self, 0.);
        }
        let far = |from: DVec3| {
            let d = |p: &&DVec3| p.distance_squared(from);
            self.points.iter().max_by(|a, b| d(a).total_cmp(&d(b))).copied().unwrap_or_default()
        };
        // Four well spread corners, then always the one furthest outside.
        let a = far(self.points[0]);
        let b = far(a);
        let along = (b - a).normalize_or(DVec3::X);
        let off = |p: &&DVec3| (**p - a).reject_from(along).length_squared();
        let c = self.points.iter().max_by(|p, q| off(p).total_cmp(&off(q))).copied().unwrap_or_default();
        let n = (b - a).cross(c - a).normalize_or(DVec3::Y);
        let side = |p: &&DVec3| (**p - a).dot(n).abs();
        let d = self.points.iter().max_by(|p, q| side(p).total_cmp(&side(q))).copied().unwrap_or_default();
        let mut kept = vec![a, b, c, d];
        loop {
            let Some(hull) = Self::new(&kept) else { return (self, 0.) };
            let planes = hull.planes();
            let out = |p: &DVec3| planes.iter().map(|(n, d)| n.dot(*p) - d).fold(0., f64::max);
            let worst = self.points.iter().map(|p| (out(p), *p)).fold((0., a), |x, y| if y.0 > x.0 { y } else { x });
            if worst.0 <= slack || kept.len() >= most {
                return (hull, worst.0);
            }
            kept.push(worst.1);
        }
    }
    /// The furthest any of its surface lies outside the solid.
    pub fn stray(&self, body: &Body) -> f64 {
        let large = self.triangles.len() * 7;
        let step = large.div_ceil(700).max(1);
        let spots = self.triangles.iter().flat_map(|&t| {
            let [a, b, c] = self.corners(t);
            let m = (a + b + c) / 3.;
            [m, (a + b) * 0.5, (b + c) * 0.5, (c + a) * 0.5, (a + m) * 0.5, (b + m) * 0.5, (c + m) * 0.5]
        });
        worst(body, spots.step_by(step))
    }
    /// Whether some of its surface lies further than `room` outside the solid.
    /// Looks at spots closer together than `room`, up to a limit.
    pub fn opens(&self, body: &Body, room: f64) -> bool {
        self.triangles.iter().any(|&t| {
            let [a, b, c] = self.corners(t);
            let longest = (b - a).length().max((c - b).length()).max((a - c).length());
            let n = (longest / room).ceil().clamp(1., 48.) as usize;
            let at = |i: usize, j: usize| a + (b - a) * (i as f64 / n as f64) + (c - a) * (j as f64 / n as f64);
            (0..=n).any(|i| (0..=n - i).any(|j| body.nearest(at(i, j), f64::INFINITY).is_some_and(|n| n.signed > room)))
        })
    }
}

/// The furthest of some points from the solid. Points inside it count as zero.
fn worst(body: &Body, points: impl Iterator<Item = DVec3>) -> f64 {
    points.filter_map(|p| body.nearest(p, f64::INFINITY)).map(|n| n.signed).fold(0., f64::max)
}

/// Shapes for one collider. Empty for `None` and for a solid without volume.
pub fn fit(solid: &Solid, kind: ColliderKind) -> Vec<Fit> {
    if kind == ColliderKind::None || solid.is_empty() {
        return vec![];
    }
    let mut points: Vec<DVec3> = solid.points.clone();
    points.dedup();
    let Some(hull) = Hull::new(&points) else { return vec![] };
    let body = Body::new(solid);
    let diagonal = solid.bounds().map_or(0., |b| b.size().length());
    let frames = frames(&hull);
    let hulls = |hull: Hull| {
        let (hull, cut) = hull.simplify(CORNERS, diagonal * 2e-3);
        let error = hull.stray(&body).max(cut);
        Fit { form: Form::Convex(hull), place: DAffine3::IDENTITY, error }
    };
    let pieces = || {
        pieces::split(solid, &body, diagonal * LOOSE).into_iter().map(hulls).collect::<Vec<_>>()
    };
    match kind {
        ColliderKind::None => vec![],
        ColliderKind::Box => vec![cuboid(&hull, &frames, &body)],
        ColliderKind::Sphere => vec![ball(&hull, &body)],
        ColliderKind::Capsule => vec![capsule(&hull, &frames, &body)],
        ColliderKind::Hull => vec![hulls(hull)],
        ColliderKind::Hulls => pieces(),
        ColliderKind::Auto => {
            let room = (diagonal * LOOSE).max(ROOM);
            let hollow = hull.volume() > solid.volume().abs() * HOLLOW && hull.opens(&body, room);
            if hollow {
                let several = pieces();
                if several.len() > 1 {
                    return several;
                }
            }
            let good = |f: &Fit| f.error <= diagonal * LOOSE;
            for make in [
                &|| ball(&hull, &body),
                &|| cuboid(&hull, &frames, &body),
                &|| capsule(&hull, &frames, &body),
                &|| cylinder(&hull, &frames, &body),
            ] as [&dyn Fn() -> Fit; 4]
            {
                let f = make();
                if good(&f) {
                    return vec![f];
                }
            }
            let one = hulls(hull.clone());
            if !hollow && one.error > diagonal * OPENING {
                let several = pieces();
                if several.len() > 1 {
                    return several;
                }
            }
            vec![one]
        }
    }
}

/// Rotations worth trying: the model's own axes, then boxes that lie on one of
/// the hull's larger faces, turned to the smallest area. Freeman and Shapira
/// (1975) show that such a rectangle shares a side with the outline.
fn frames(hull: &Hull) -> Vec<DMat3> {
    let mut faces: Vec<(DVec3, f64)> = vec![];
    for &t in &hull.triangles {
        let [a, b, c] = hull.corners(t);
        let x = (b - a).cross(c - a);
        let (n, area) = (x.normalize_or_zero(), x.length());
        match faces.iter_mut().find(|f| f.0.dot(n) > 0.9999) {
            Some(f) => f.1 += area,
            None => faces.push((n, area)),
        }
    }
    faces.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut out = vec![DMat3::IDENTITY];
    for (n, _) in faces.into_iter().take(6) {
        let base = crate::kernel::solid::basis(n);
        let flat = |p: DVec3| DVec2::new(p.dot(base.x_axis), p.dot(base.z_axis));
        let mut best = (f64::INFINITY, 0.);
        for &t in hull.triangles.iter().take(400) {
            let c = hull.corners(t);
            for k in 0..3 {
                let edge = flat(c[(k + 1) % 3]) - flat(c[k]);
                if edge.length() < 1e-9 {
                    continue;
                }
                let way = edge.normalize();
                let (mut lo, mut hi) = (DVec2::INFINITY, DVec2::NEG_INFINITY);
                for p in &hull.points {
                    let p = flat(*p);
                    let p = DVec2::new(p.dot(way), way.perp_dot(p));
                    (lo, hi) = (lo.min(p), hi.max(p));
                }
                let area = (hi - lo).element_product();
                if area < best.0 * (1. - 1e-9) {
                    best = (area, way.y.atan2(way.x));
                }
            }
        }
        let x = base.x_axis * libm::cos(best.1) + base.z_axis * libm::sin(best.1);
        out.push(DMat3::from_cols(x, n, x.cross(n)));
    }
    out
}
fn extent(hull: &Hull, m: &DMat3) -> (DVec3, DVec3) {
    let back = m.transpose();
    hull.points.iter().map(|&p| back * p).fold((DVec3::INFINITY, DVec3::NEG_INFINITY), |(a, b), p| (a.min(p), b.max(p)))
}
fn place(m: &DMat3, centre: DVec3) -> DAffine3 {
    let q = DQuat::from_mat3(m).normalize();
    DAffine3::from_rotation_translation(q, *m * centre)
}

fn cuboid(hull: &Hull, frames: &[DMat3], body: &Body) -> Fit {
    let size = |m: &DMat3| {
        let (lo, hi) = extent(hull, m);
        (hi - lo).element_product()
    };
    // Turned only for a clear gain. The model's own axes read better.
    let first = size(&frames[0]);
    let (volume, turned) =
        frames.iter().map(|m| (size(m), m)).fold((first, &frames[0]), |a, b| if b.0 < a.0 * 0.999 { b } else { a });
    let m = if volume < first * 0.95 { turned } else { &frames[0] };
    let (lo, hi) = extent(hull, m);
    let place = place(m, (lo + hi) * 0.5);
    let half = ((hi - lo) * 0.5).max(DVec3::splat(LEAST));
    let grid = || (0..=6).map(|i| f64::from(i) / 3. - 1.);
    let spots = grid().flat_map(|u| grid().map(move |v| (u, v))).flat_map(|(u, v)| {
        [-1., 1.].into_iter().flat_map(move |s| [DVec3::new(s, u, v), DVec3::new(u, s, v), DVec3::new(u, v, s)])
    });
    let error = worst(body, spots.map(|p| place.transform_point3(p * half)));
    Fit { form: Form::Box { half }, place, error }
}

/// Badoiu and Clarkson, "Smaller core-sets for balls" (2003): step toward the
/// furthest point by ever smaller amounts.
fn ball(hull: &Hull, body: &Body) -> Fit {
    let far = |c: DVec3| {
        let d = |p: &&DVec3| p.distance_squared(c);
        hull.points.iter().max_by(|a, b| d(a).total_cmp(&d(b))).copied().unwrap_or(c)
    };
    let mut c = hull.points.iter().sum::<DVec3>() / hull.points.len() as f64;
    for i in 1..=300 {
        c += (far(c) - c) / f64::from(i + 1);
    }
    let radius = far(c).distance(c).max(LEAST);
    let error = worst(body, sphere(200).map(|d| c + d * radius));
    Fit { form: Form::Sphere { radius }, place: DAffine3::from_translation(c), error }
}
fn sphere(n: u32) -> impl Iterator<Item = DVec3> {
    (0..n).map(move |k| {
        let y = 1. - (f64::from(k) + 0.5) / f64::from(n) * 2.;
        let (r, a) = ((1. - y * y).sqrt(), f64::from(k) * 2.399_963_229_728_653);
        DVec3::new(libm::cos(a) * r, y, libm::sin(a) * r)
    })
}

/// Every frame with each of its axes standing along Y.
fn upright(frames: &[DMat3]) -> impl Iterator<Item = DMat3> + '_ {
    frames.iter().flat_map(|m| {
        [
            DMat3::from_cols(m.x_axis, m.y_axis, m.z_axis),
            DMat3::from_cols(m.y_axis, m.z_axis, m.x_axis),
            DMat3::from_cols(m.z_axis, m.x_axis, m.y_axis),
        ]
    })
}
/// Points in a frame moved to the middle of their extent, with the widest
/// distance from its Y axis.
fn around(hull: &Hull, m: &DMat3) -> (DVec3, Vec<DVec2>, f64) {
    let (lo, hi) = extent(hull, m);
    let centre = (lo + hi) * 0.5;
    let back = m.transpose();
    let points: Vec<DVec2> =
        hull.points.iter().map(|&p| back * p - centre).map(|p| DVec2::new(p.x.hypot(p.z), p.y)).collect();
    let radius = points.iter().map(|p| p.x).fold(LEAST, f64::max);
    (centre, points, radius)
}
fn smallest(fits: impl Iterator<Item = (f64, Fit)>) -> Option<Fit> {
    fits.fold(None, |best: Option<(f64, Fit)>, f| match best {
        Some(b) if b.0 <= f.0 * 1.001 => Some(b),
        _ => Some(f),
    })
    .map(|b| b.1)
}
fn capsule(hull: &Hull, frames: &[DMat3], body: &Body) -> Fit {
    let fits = upright(frames).map(|m| {
        let (mut centre, points, radius) = around(hull, &m);
        // Each point must lie under the round end nearest to it.
        let cap = |p: &DVec2| (radius * radius - p.x * p.x).max(0.).sqrt();
        let lo = points.iter().map(|p| p.y + cap(p)).fold(f64::INFINITY, f64::min);
        let hi = points.iter().map(|p| p.y - cap(p)).fold(f64::NEG_INFINITY, f64::max);
        let half = ((hi - lo) * 0.5).max(0.);
        centre.y += (lo + hi) * 0.5;
        let volume = std::f64::consts::PI * radius * radius * (half * 2. + radius * 4. / 3.);
        (volume, Fit { form: Form::Capsule { radius, half }, place: place(&m, centre), error: 0. })
    });
    let mut out = smallest(fits).unwrap_or_else(|| ball(hull, body));
    if let Form::Capsule { radius, half } = out.form {
        let at = out.place;
        let ends = sphere(160).map(|d| d * radius + DVec3::Y * half * d.y.signum());
        let side = sphere(64).map(|d| DVec3::new(d.x, 0., d.z).normalize_or(DVec3::X) * radius + DVec3::Y * d.y * half);
        out.error = worst(body, ends.chain(side).map(|p| at.transform_point3(p)));
    }
    out
}
fn cylinder(hull: &Hull, frames: &[DMat3], body: &Body) -> Fit {
    let fits = upright(frames).map(|m| {
        let (centre, points, radius) = around(hull, &m);
        let half = points.iter().map(|p| p.y.abs()).fold(LEAST, f64::max);
        (radius * radius * half, Fit { form: Form::Cylinder { radius, half }, place: place(&m, centre), error: 0. })
    });
    let mut out = smallest(fits).unwrap_or_else(|| ball(hull, body));
    if let Form::Cylinder { radius, half } = out.form {
        let at = out.place;
        let spots = sphere(120).flat_map(|d| {
            let ring = DVec3::new(d.x, 0., d.z).normalize_or(DVec3::X) * radius;
            let end = DVec3::Y * half * d.y.signum();
            [ring + DVec3::Y * d.y * half, ring + end, DVec3::new(d.x * radius, 0., d.z * radius) + end]
        });
        out.error = worst(body, spots.chain([DVec3::Y * half, DVec3::Y * -half]).map(|p| at.transform_point3(p)));
    }
    out
}
