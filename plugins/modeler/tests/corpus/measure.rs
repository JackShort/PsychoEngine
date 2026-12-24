//! Measurements of a finished bevel that do not know how it was made.
use glam::{DVec2, DVec3};
use pe_modeler::kernel::{
    edges::{Chain, chains},
    solid::{Bounds, Solid, SurfaceKind},
};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, Default)]
pub struct Measured {
    pub open: usize,
    pub shared: usize,
    pub degenerate: usize,
    /// Pairs of triangles that pass through or lie on each other.
    pub crossings: usize,
    pub volume: f64,
    /// Volume before, less the sections swept along the edges.
    pub expected_volume: f64,
    /// Volume the bevel moves, counting added and removed alike.
    pub moved: f64,
    /// Largest distance of a bevel point from the ideal section, away from
    /// corners, as a share of the width.
    pub strip_error: f64,
    /// The same at corners, where the ideal is only a guide.
    pub corner_error: f64,
    pub triangles: usize,
    /// New triangles whose height is under 2% of their longest side.
    pub thin: usize,
    pub added: usize,
}

pub fn measure(before: &Solid, picked: &[Chain], after: &Solid, width: f64, segments: u32) -> Measured {
    let closure = after.closure();
    let ideal = Ideal::new(before, picked, width, segments);
    let mut out = Measured {
        open: closure.open,
        shared: closure.shared,
        degenerate: closure.degenerate,
        crossings: crossings(after).len(),
        volume: after.volume(),
        expected_volume: before.volume() - ideal.removed(false),
        moved: ideal.removed(true),
        triangles: after.triangles.len(),
        ..Measured::default()
    };
    let old: HashSet<[[i64; 3]; 3]> = (0..before.triangles.len()).map(|t| key(before.corners(t))).collect();
    let mut seen = HashSet::new();
    let fresh = |s: usize| after.surfaces[s].kind == SurfaceKind::Bevel && after.surfaces[s].name == "bevel";
    // A shape that was beveled before keeps its old bevel surface first.
    let kept = before.surfaces.iter().filter(|s| s.name == "bevel").count();
    let new: Vec<usize> = (0..after.surfaces.len()).filter(|&s| fresh(s)).skip(kept).collect();
    for t in 0..after.triangles.len() {
        if !old.contains(&key(after.corners(t))) {
            out.added += 1;
            out.thin += usize::from(is_thin(after.corners(t)));
        }
        if !new.contains(&(after.owner[t] as usize)) {
            continue;
        }
        for i in after.triangles[t] {
            if seen.insert(i) {
                let (error, corner) = ideal.error(after.points[i as usize]);
                let slot = if corner { &mut out.corner_error } else { &mut out.strip_error };
                *slot = slot.max(error / width);
            }
        }
    }
    out
}
fn key(c: [DVec3; 3]) -> [[i64; 3]; 3] {
    let mut k = c.map(|p| (p * 1e6).round().to_array().map(|x| x as i64));
    k.sort_unstable();
    k
}
fn is_thin([a, b, c]: [DVec3; 3]) -> bool {
    let longest = a.distance(b).max(b.distance(c)).max(c.distance(a));
    (b - a).cross(c - a).length() / longest < 0.02 * longest
}

/// The section a bevel should have along every chosen edge.
struct Ideal {
    sides: Vec<Side>,
    width: f64,
    segments: u32,
}
struct Side {
    start: DVec3,
    along: DVec3,
    length: f64,
    /// Unit directions into the two faces, square to the edge.
    left: DVec3,
    right: DVec3,
    /// Angle between the two faces, through the solid when convex.
    angle: f64,
    convex: bool,
    /// Whether each end is a corner of the shape.
    corner: [bool; 2],
}
impl Ideal {
    fn new(s: &Solid, picked: &[Chain], width: f64, segments: u32) -> Self {
        // A corner is where chains end or meet.
        let mut ends: HashMap<u32, usize> = HashMap::new();
        for c in chains(s) {
            for e in &c.edges {
                for v in e.ends {
                    *ends.entry(v).or_default() += 1;
                }
            }
        }
        let mut sides = vec![];
        for e in picked.iter().flat_map(|c| &c.edges) {
            let [a, b] = e.ends.map(|i| s.points[i as usize]);
            let along = (b - a).normalize();
            let left = s.normal(e.left as usize).cross(along);
            let right = -s.normal(e.right as usize).cross(along);
            sides.push(Side {
                start: a,
                along,
                length: a.distance(b),
                left,
                right,
                angle: left.cross(right).length().atan2(left.dot(right)),
                convex: e.convex,
                corner: e.ends.map(|v| ends[&v] != 2),
            });
        }
        Self { sides, width, segments }
    }
    fn removed(&self, gross: bool) -> f64 {
        {
            self.sides
                .iter()
                .map(|e| {
                    let (w, half) = (self.width, e.angle / 2.);
                    // The kite between edge and centre, less the inscribed fan.
                    let r = w * half.tan();
                    let step = (std::f64::consts::PI - e.angle) / f64::from(self.segments);
                    let area = if self.segments == 1 {
                        w * w * e.angle.sin() / 2.
                    } else {
                        w * r - f64::from(self.segments) * r * r * step.sin() / 2.
                    };
                    if e.convex || gross { area * e.length } else { -area * e.length }
                })
                .sum::<f64>()
        }
    }
    /// Distance from the nearest ideal section, and whether a corner is close.
    fn error(&self, p: DVec3) -> (f64, bool) {
        let mut best = f64::MAX;
        let mut near = f64::MAX;
        for e in &self.sides {
            let q = p - e.start;
            let s = q.dot(e.along);
            for (i, at) in [0., e.length].into_iter().enumerate() {
                if e.corner[i] {
                    near = near.min(p.distance(e.start + e.along * at));
                }
            }
            // Past its ends a side still guides its neighbours on a curve.
            if s < -self.width || s > e.length + self.width {
                continue;
            }
            let flat = q - e.along * s;
            let x = flat.dot(e.left);
            let up = (e.right - e.left * e.left.dot(e.right)).normalize_or_zero();
            let v = DVec2::new(x, flat.dot(up));
            let l = DVec2::new(1., 0.) * self.width;
            let r = DVec2::new(e.angle.cos(), e.angle.sin()) * self.width;
            let d = if self.segments == 1 {
                let t = ((v - l).dot(r - l) / (r - l).length_squared()).clamp(0., 1.);
                v.distance(l + (r - l) * t)
            } else {
                let radius = self.width * (e.angle / 2.).tan();
                let centre = DVec2::new(self.width, radius);
                let arc = (v.distance(centre) - radius).abs();
                // The full circle continues past both ends of the arc.
                let inside = (v - centre).dot((l + r) / 2. - centre) >= -1e-9;
                if inside { arc } else { v.distance(l).min(v.distance(r)) }
            };
            best = best.min(d);
        }
        (best, near < self.width * 3.)
    }
}

/// Pairs of triangles that cross or overlap. Neighbours that only share an
/// edge or a corner are fine.
pub fn crossings(s: &Solid) -> Vec<[usize; 2]> {
    let n = s.triangles.len();
    let boxes: Vec<Bounds> = (0..n).map(|t| Bounds::of(s.corners(t)).unwrap()).collect();
    let mut order: Vec<usize> = (0..n).collect();
    // Sweep along the longest side of the model.
    let size = s.bounds().map_or(DVec3::ONE, |b| b.size());
    let axis = (0..3).max_by(|&a, &b| size[a].total_cmp(&size[b])).unwrap();
    order.sort_by(|&a, &b| boxes[a].min[axis].total_cmp(&boxes[b].min[axis]));
    let mut out = vec![];
    for (i, &a) in order.iter().enumerate() {
        for &b in &order[i + 1..] {
            if boxes[b].min[axis] > boxes[a].max[axis] {
                break;
            }
            let apart = boxes[a].min.cmpgt(boxes[b].max).any() || boxes[b].min.cmpgt(boxes[a].max).any();
            if !apart && meet(s, a, b) {
                out.push([a.min(b), a.max(b)]);
            }
        }
    }
    out.sort_unstable();
    out
}
const TOUCH: f64 = 1e-9;
fn meet(s: &Solid, a: usize, b: usize) -> bool {
    let (ca, cb) = (s.corners(a), s.corners(b));
    let (na, nb) = (s.normal(a), s.normal(b));
    if na == DVec3::ZERO || nb == DVec3::ZERO {
        return false;
    }
    let off = cb.map(|p| (p - ca[0]).dot(na));
    if off.iter().all(|&d| d > TOUCH) || off.iter().all(|&d| d < -TOUCH) {
        return false;
    }
    if off.iter().all(|d| d.abs() < TOUCH) {
        return overlap(ca, cb, na);
    }
    let shared = |p: DVec3, c: &[DVec3; 3]| c.iter().any(|q| q.distance(p) < TOUCH);
    let pierce = |from: &[DVec3; 3], to: &[DVec3; 3], n: DVec3| {
        (0..3).any(|k| {
            let (p, q) = (from[k], from[(k + 1) % 3]);
            if shared(p, to) || shared(q, to) {
                return false;
            }
            let (dp, dq) = ((p - to[0]).dot(n), (q - to[0]).dot(n));
            if !(dp > TOUCH && dq < -TOUCH || dp < -TOUCH && dq > TOUCH) {
                return false;
            }
            let x = p + (q - p) * (dp / (dp - dq));
            (0..3).all(|j| {
                let (u, v) = (to[j], to[(j + 1) % 3]);
                n.cross((v - u).normalize()).dot(x - u) > TOUCH
            })
        })
    };
    pierce(&ca, &cb, nb) || pierce(&cb, &ca, na)
}
/// Whether two triangles in one plane share some area.
fn overlap(a: [DVec3; 3], b: [DVec3; 3], n: DVec3) -> bool {
    let mut poly = b.to_vec();
    for k in 0..3 {
        let (u, v) = (a[k], a[(k + 1) % 3]);
        let side = |p: DVec3| n.cross((v - u).normalize()).dot(p - u);
        let mut next = vec![];
        for i in 0..poly.len() {
            let (p, q) = (poly[i], poly[(i + 1) % poly.len()]);
            let (dp, dq) = (side(p), side(q));
            if dp >= 0. {
                next.push(p);
            }
            if dp * dq < 0. {
                next.push(p + (q - p) * (dp / (dp - dq)));
            }
        }
        poly = next;
    }
    let area = (2..poly.len()).map(|i| (poly[i - 1] - poly[0]).cross(poly[i] - poly[0])).sum::<DVec3>().length();
    area > 1e-10
}
