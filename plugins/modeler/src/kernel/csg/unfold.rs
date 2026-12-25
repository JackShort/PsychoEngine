//! Cancel neighbours that lie back to back. A mesh with fine relief has a few
//! such folds among a hundred thousand triangles, so what is known about edges
//! is kept up to date from step to step instead of being worked out again.
use super::mesh::{Edges, next, start, twins};
use glam::DVec3;
use std::collections::BTreeSet;

/// When the far corner of one neighbour is inside the other, turning their
/// shared edge leaves only the difference. Otherwise two sides cross, and all
/// four triangles there meet at a new point.
pub fn unfold(points: &mut Vec<DVec3>, triangles: &mut Vec<[u32; 3]>, owner: &mut Vec<u32>, near: f64) {
    let Some(mut sheet) = Sheet::new(points, triangles, owner) else { return };
    let mut fewest = sheet.back.len();
    let mut best = None;
    // On slivers a step can leave as many folds as it found, so only a mesh
    // with fewer of them counts, and the search for one is short.
    let mut patience = 8;
    while fewest > 0 && patience > 0 && sheet.step(near) {
        if !sheet.sound {
            break;
        }
        let count = sheet.back.len();
        patience -= 1;
        if count < fewest {
            (fewest, patience) = (count, 8);
            best = Some((sheet.points.clone(), sheet.triangles.clone(), sheet.owner.clone()));
        }
    }
    if let Some(best) = best {
        (*points, *triangles, *owner) = best;
    }
}

/// Which pairs of neighbours lie back to back.
fn back(a: DVec3, b: DVec3) -> bool {
    a.normalize_or_zero().dot(b.normalize_or_zero()) < -1. + 1e-10
}
fn cross(points: &[DVec3], t: [u32; 3]) -> DVec3 {
    let [a, b, c] = t.map(|i| points[i as usize]);
    (b - a).cross(c - a)
}
/// How many pairs of neighbours lie back to back.
pub fn folded(points: &[DVec3], triangles: &[[u32; 3]], twin: &[u32]) -> usize {
    let normal: Vec<DVec3> = triangles.iter().map(|&t| cross(points, t).normalize_or_zero()).collect();
    let back = |(h, w): (usize, &u32)| normal[h / 3].dot(normal[*w as usize / 3]) < -1. + 1e-10;
    twin.iter().enumerate().filter(|&(h, &w)| h < w as usize && back((h, &w))).count()
}

/// Triangles by number, each with new corners and its owner, and a new point.
type Plan = (Vec<(usize, [u32; 3], u32)>, Option<DVec3>);

struct Sheet {
    points: Vec<DVec3>,
    triangles: Vec<[u32; 3]>,
    owner: Vec<u32>,
    twin: Vec<u32>,
    edges: Edges,
    /// Half edges where a step may be possible.
    folds: BTreeSet<usize>,
    /// The lower half edge of every pair that lies back to back.
    back: BTreeSet<usize>,
    /// Every edge still has one triangle on each side.
    sound: bool,
}
impl Sheet {
    fn new(points: &[DVec3], triangles: &[[u32; 3]], owner: &[u32]) -> Option<Self> {
        let twin = twins(triangles)?;
        let way: Vec<DVec3> = triangles.iter().map(|&t| cross(points, t)).collect();
        let (mut folds, mut lying) = (BTreeSet::new(), BTreeSet::new());
        for (h, &w) in twin.iter().enumerate() {
            let (n, m) = (way[h / 3], way[w as usize / 3]);
            // Few pairs turn by more than a right angle.
            if n.dot(m) < 0. {
                if facing(n, m) {
                    folds.insert(h);
                }
                if h < w as usize && back(n, m) {
                    lying.insert(h);
                }
            }
        }
        let (points, triangles, owner) = (points.to_vec(), triangles.to_vec(), owner.to_vec());
        let edges = Edges::new(&triangles);
        Some(Self { points, triangles, owner, twin, edges, folds, back: lying, sound: true })
    }

    /// Take the first step that is possible.
    fn step(&mut self, near: f64) -> bool {
        let Some((changed, spot)) = self.folds.iter().find_map(|&h| self.plan(h, near)) else { return false };
        self.points.extend(spot);
        // The neighbours outside, whose own triangles stay.
        let mut touched: BTreeSet<usize> = BTreeSet::new();
        for &(t, ..) in changed.iter().filter(|c| c.0 < self.triangles.len()) {
            touched.extend((3 * t..3 * t + 3).flat_map(|h| [h, self.twin[h] as usize]));
        }
        for (t, corners, owner) in changed {
            if t < self.triangles.len() {
                self.owner[t] = owner;
            } else {
                self.owner.push(owner);
                self.twin.extend([0; 3]);
            }
            self.edges.put(&mut self.triangles, t, corners);
            touched.extend(3 * t..3 * t + 3);
        }
        for h in &touched {
            self.folds.remove(h);
            self.back.remove(h);
        }
        for &h in &touched {
            let (a, b) = (start(&self.triangles, h), start(&self.triangles, next(h)));
            let (Some(_), Some(u)) = (self.edges.only(a, b), self.edges.only(b, a)) else {
                self.sound = false;
                return true;
            };
            let k = (0..3).find(|&k| self.triangles[u][k] == b && self.triangles[u][(k + 1) % 3] == a).unwrap_or(0);
            self.twin[h] = (3 * u + k) as u32;
        }
        for &h in &touched {
            let w = self.twin[h] as usize;
            let (n, m) = (cross(&self.points, self.triangles[h / 3]), cross(&self.points, self.triangles[w / 3]));
            if facing(n, m) {
                self.folds.insert(h);
            }
            if back(n, m) {
                self.back.insert(h.min(w));
            }
        }
        true
    }

    /// The triangles that change at this fold, with their owners, and the
    /// point that is added.
    fn plan(&self, h: usize, near: f64) -> Option<Plan> {
        let (points, triangles, owner, twin) = (&self.points, &self.triangles, &self.owner, &self.twin);
        let at = |i: u32| points[i as usize];
        let w = twin[h] as usize;
        let (t, u) = (h / 3, w / 3);
        let (a, b, c) = (triangles[t][h % 3], triangles[t][(h + 1) % 3], triangles[t][(h + 2) % 3]);
        let d = triangles[u][(w + 2) % 3];
        if c == d {
            return None;
        }
        let up = cross(points, triangles[t]).normalize();
        let left = |p: u32, q: u32, x: u32| (at(q) - at(p)).normalize_or_zero().cross(at(x) - at(p)).dot(up);
        if left(b, c, d) >= -near && left(c, a, d) >= -near {
            if self.edges.first(c, d).is_some() || self.edges.first(d, c).is_some() {
                return None;
            }
            return Some((vec![(t, [a, d, c], owner[t]), (u, [d, b, c], owner[t])], None));
        }
        // Either `bc` crosses `ad`, or `ca` crosses `db`.
        let meets = |p: u32, q: u32, r: u32, s: u32| {
            let (from, to) = (left(p, q, r), left(p, q, s));
            let (low, high) = (left(r, s, p), left(r, s, q));
            let across = from.abs().min(to.abs()).min(low.abs()).min(high.abs()) > near && from * to < 0. && low * high < 0.;
            across.then(|| at(r) + (at(s) - at(r)) * (from / (from - to)))
        };
        let (first, second) = (meets(b, c, a, d), meets(c, a, d, b));
        let spot = first.or(second)?;
        let turn = if first.is_some() { 1 } else { 2 };
        let (over, under) = (twin[h - h % 3 + (h + turn) % 3] as usize, twin[w - w % 3 + (w + turn) % 3] as usize);
        let (e, f) = (over / 3, under / 3);
        // The far corners of the two neighbours across the sides that cross.
        let (g, k) = (triangles[e][(over + 2) % 3], triangles[f][(under + 2) % 3]);
        if e == f || [e, f].iter().any(|x| *x == t || *x == u) || g == k || [a, b, c, d].iter().any(|i| *i == g || *i == k) {
            return None;
        }
        let (x, n) = (points.len() as u32, triangles.len());
        let changed = if first.is_some() {
            [[a, x, c], [b, x, d], [c, x, g], [d, x, k], [x, b, g], [x, a, k]]
        } else {
            [[x, b, c], [x, a, d], [a, x, g], [b, x, k], [x, c, g], [x, d, k]]
        };
        let places = [t, u, e, f, n, n + 1];
        let own = [t, u, e, f, e, f].map(|i| owner[i]);
        Some((places.into_iter().zip(changed).zip(own).map(|((i, c), o)| (i, c, o)).collect(), Some(spot)))
    }
}
fn facing(n: DVec3, m: DVec3) -> bool {
    n.dot(m) < (1e-10 - 1.) * n.length() * m.length()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is kept up to date is what a fresh look finds.
    fn agrees(s: &Sheet) {
        let fresh = Sheet::new(&s.points, &s.triangles, &s.owner);
        assert_eq!(s.sound, fresh.is_some());
        if let Some(fresh) = fresh {
            assert_eq!(s.twin, fresh.twin);
            assert_eq!(s.folds, fresh.folds);
            assert_eq!(s.back, fresh.back);
            assert_eq!(s.back.len(), folded(&s.points, &s.triangles, &s.twin));
        }
    }
    #[test]
    fn every_step_leaves_what_a_fresh_look_finds() {
        // A flat pillow: two sheets of a grid with their borders joined. Corners
        // moved within the plane fold it over in many places.
        let mut x = 5u64;
        let mut roll = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 12) as f64 / (1u64 << 52) as f64 - 0.5
        };
        let (mut steps, mut broke) = (0, 0);
        for round in 0..60 {
            let n = 4 + round % 5;
            let id = |i: usize, j: usize, up: bool| if up && !i.is_multiple_of(n) && !j.is_multiple_of(n) { n * n + 2 * n + 1 + i * (n + 1) + j } else { i * (n + 1) + j } as u32;
            let mut points = vec![DVec3::ZERO; 2 * (n + 1) * (n + 1)];
            let mut triangles = vec![];
            for up in [false, true] {
                for i in 0..=n {
                    for j in 0..=n {
                        let p = DVec3::new(i as f64 + 1.3 * roll(), if up { 0.5 } else { 0. }, j as f64 + 1.3 * roll());
                        points[id(i, j, up) as usize] = p;
                        if i < n && j < n {
                            let [a, b, c, d] = [id(i, j, up), id(i + 1, j, up), id(i + 1, j + 1, up), id(i, j + 1, up)];
                            // The sheets share their border, so no edge inside
                            // may join two points of it.
                            let turned = (i, j) == (n - 1, 0) || (i, j) == (0, n - 1);
                            let flat = if turned { [[a, b, d], [b, c, d]] } else { [[a, b, c], [a, c, d]] };
                            triangles.extend(flat.map(|[p, q, r]| if up { [p, r, q] } else { [p, q, r] }));
                        }
                    }
                }
            }
            let owner: Vec<u32> = (0..triangles.len() as u32).collect();
            let mut sheet = Sheet::new(&points, &triangles, &owner).unwrap();
            for _ in 0..40 {
                agrees(&sheet);
                if !sheet.sound || !sheet.step(1e-9) {
                    break;
                }
                steps += 1;
            }
            agrees(&sheet);
            broke += usize::from(!sheet.sound);
        }
        println!("{steps} steps, {broke} meshes broke");
        assert!(steps > 100, "{steps}");
    }
}
