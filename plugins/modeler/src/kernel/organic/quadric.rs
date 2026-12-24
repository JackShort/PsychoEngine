//! Take away the triangles that matter least, after Garland and Heckbert,
//! "Surface Simplification Using Quadric Error Metrics" (1997). Every point
//! remembers the planes it stands for, and the edge whose loss strays least
//! from them goes first. Sharp edges survive because losing them is dear, so
//! they need no fixing, and the specks of a rough surface do not block it.
use super::web::{Web, prev};
use glam::{DMat3, DVec3};
use std::{cmp::Reverse, collections::BinaryHeap};

/// Planes that hold a paint line in place, against those of the surface.
const PAINT: f64 = 4.;
/// Pull towards the points that were there. It settles flat places, where no
/// position is better than another, and so spreads the points evenly.
const STAY: f64 = 2e-3;
/// Shape of a triangle from 0 to 1, below which it is a needle.
const NEEDLE: f64 = 0.25;

/// Squared distance to a set of planes: `x.a.x - 2 b.x + c`.
#[derive(Clone, Copy)]
struct Quadric {
    a: DMat3,
    b: DVec3,
    c: f64,
    /// Area of the planes.
    weight: f64,
}
impl Quadric {
    const NONE: Self = Self { a: DMat3::ZERO, b: DVec3::ZERO, c: 0., weight: 0. };
    fn plane(n: DVec3, p: DVec3, weight: f64) -> Self {
        let (d, m) = (n.dot(p), n * weight);
        Self { a: DMat3::from_cols(m * n.x, m * n.y, m * n.z), b: m * d, c: weight * d * d, weight }
    }
    fn point(p: DVec3, weight: f64) -> Self {
        Self { a: DMat3::from_diagonal(DVec3::splat(weight)), b: p * weight, c: weight * p.length_squared(), weight: 0. }
    }
    fn add(&mut self, o: &Self) {
        self.a += o.a;
        self.b += o.b;
        self.c += o.c;
        self.weight += o.weight;
    }
    fn at(&self, p: DVec3) -> f64 {
        (p.dot(self.a * p) - 2. * p.dot(self.b) + self.c).max(0.)
    }
    fn best(&self) -> Option<DVec3> {
        let size = self.a.col(0).x + self.a.col(1).y + self.a.col(2).z;
        (self.a.determinant() > 1e-9 * size * size * size).then(|| self.a.inverse() * self.b).filter(|p| p.is_finite())
    }
}

/// Collapse edges until at most `most` triangles are left. False if the shape
/// allows no fewer.
pub fn simplify(web: &mut Web, most: usize) -> bool {
    simplify_where(web, most, |_, _| true)
}
/// The same, but only by steps whose new triangles all pass `fits`. It gets
/// a triangle that is there now and the corners it would have.
pub fn simplify_where(web: &mut Web, most: usize, mut fits: impl FnMut(u32, [DVec3; 3]) -> bool) -> bool {
    // Numbers near zero keep their digits.
    let middle = web.points.iter().sum::<DVec3>() / web.points.len().max(1) as f64;
    web.points.iter_mut().for_each(|p| *p -= middle);
    let mut q = vec![Quadric::NONE; web.points.len()];
    for t in (0..web.triangles.len() as u32).filter(|&t| web.is_live(t)) {
        let cross = web.cross(t);
        let area = cross.length() * 0.5;
        let n = cross.normalize_or_zero();
        for k in 0..3 {
            let h = t * 3 + k;
            let (u, v) = (web.from(h), web.to(h));
            q[u as usize].add(&Quadric::plane(n, web.point(u), area));
            q[u as usize].add(&Quadric::point(web.point(u), area * STAY));
            if web.fixed[h as usize] {
                let along = web.point(v) - web.point(u);
                let side = Quadric::plane(along.cross(n).normalize_or_zero(), web.point(u), along.length_squared() * PAINT);
                q[u as usize].add(&side);
                q[v as usize].add(&side);
            }
        }
    }
    let mut stamp = vec![0u32; web.points.len()];
    let mut done = false;
    // A second look with looser rules, for what the first one left.
    for needle in [NEEDLE, NEEDLE * 0.4] {
        let mut open = BinaryHeap::new();
        for h in (0..web.halves()).filter(|&h| web.is_live(h / 3) && web.from(h) < web.to(h)) {
            offer(web, &q, &stamp, h, &mut open);
        }
        while web.len() > most {
            let Some(Reverse((_, h, was))) = open.pop() else { break };
            if !web.is_live(h / 3) || [web.from(h), web.to(h)].map(|v| stamp[v as usize]) != was {
                continue;
            }
            let Some((h, at, _)) = plan(web, &q, h) else { continue };
            let (kept, gone) = (web.from(h), web.to(h));
            if !web.may_collapse(h) || !sound(web, h, at, needle) || !around(web, h, at).all(|(t, c)| fits(t, c.map(|p| p + middle))) {
                continue;
            }
            web.collapse(h, at);
            let add = q[gone as usize];
            q[kept as usize].add(&add);
            stamp[kept as usize] += 1;
            for e in web.ring(kept) {
                offer(web, &q, &stamp, e, &mut open);
            }
        }
        done = web.len() <= most;
        if done {
            break;
        }
    }
    web.points.iter_mut().for_each(|p| *p += middle);
    done
}

type Open = BinaryHeap<Reverse<(u64, u32, [u32; 2])>>;
fn offer(web: &Web, q: &[Quadric], stamp: &[u32], h: u32, open: &mut Open) {
    if let Some((_, _, cost)) = plan(web, q, h) {
        // Positive numbers sort by their bits.
        open.push(Reverse((cost.to_bits(), h, [web.from(h), web.to(h)].map(|v| stamp[v as usize]))));
    }
}

/// The half edge whose end would go, where its start would move, and the cost.
fn plan(web: &Web, q: &[Quadric], h: u32) -> Option<(u32, DVec3, f64)> {
    let line = web.fixed[h as usize];
    let (u, v) = (web.from(h), web.to(h));
    let mut sum = q[u as usize];
    sum.add(&q[v as usize]);
    let (p, r) = (web.point(u), web.point(v));
    // Points on a line may slide along it. Where lines meet they stay.
    let free = |v: u32| match web.held(v) {
        0 => true,
        2 => line,
        _ => false,
    };
    let (h, at) = match (free(u), free(v)) {
        (true, true) => {
            let best = sum.best().filter(|x| x.distance(p).max(x.distance(r)) < 1.5 * p.distance(r));
            let all = [best, Some((p + r) * 0.5), Some(p), Some(r)];
            (h, all.into_iter().flatten().min_by(|a, b| sum.at(*a).total_cmp(&sum.at(*b)))?)
        }
        (_, true) => (h, p),
        (true, false) => (web.twin(h), r),
        _ => return None,
    };
    // Between two edges that cost alike, take the one that leaves good shapes.
    let shape = worst(web, h, at).0.clamp(0.02, 1.);
    let area = q[u as usize].weight + q[v as usize].weight;
    Some((h, at, (sum.at(at) + 1e-4 * area * p.distance_squared(r)) / (shape * shape)))
}

/// One for an even triangle, zero for a line. `cross` is twice its area.
fn shape(cross: DVec3, a: DVec3, b: DVec3, c: DVec3) -> f64 {
    let sides = a.distance_squared(b) + b.distance_squared(c) + c.distance_squared(a);
    2. * 3f64.sqrt() * cross.length() / sides.max(1e-300)
}
/// The worst shape among the triangles that would be left around `at`, the
/// worst there now, and the most that one of them turns, as a cosine.
fn worst(web: &Web, h: u32, at: DVec3) -> (f64, f64, f64) {
    let dead = [h / 3, web.twin(h) / 3];
    let mut out = (1f64, 1f64, 1f64);
    for v in [web.from(h), web.to(h)] {
        for e in web.around(v).filter(|e| !dead.contains(&(e / 3))) {
            let (p, b, c) = (web.point(v), web.point(web.to(e)), web.point(web.from(prev(e))));
            let (was, now) = (web.cross(e / 3), (b - at).cross(c - at));
            out.0 = out.0.min(shape(now, at, b, c));
            out.1 = out.1.min(shape(was, p, b, c));
            out.2 = out.2.min(now.normalize_or_zero().dot(was.normalize_or_zero()));
        }
    }
    out
}

/// The triangles that would be left around `at`.
fn around(web: &Web, h: u32, at: DVec3) -> impl Iterator<Item = (u32, [DVec3; 3])> + '_ {
    let dead = [h / 3, web.twin(h) / 3];
    let ends = [web.from(h), web.to(h)].into_iter().flat_map(|v| web.around(v));
    ends.filter(move |e| !dead.contains(&(e / 3))).map(move |e| (e / 3, [at, web.point(web.to(e)), web.point(web.from(prev(e)))]))
}

/// No face may turn over or become a needle, unless there was a worse one.
fn sound(web: &Web, h: u32, at: DVec3, needle: f64) -> bool {
    let (new, old, turn) = worst(web, h, at);
    turn > 0.4 && new > needle.min(0.9 * old)
}
