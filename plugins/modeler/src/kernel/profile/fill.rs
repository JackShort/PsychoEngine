//! Triangles for flat areas. Every outline point is used and none is added, so
//! caps meet walls edge to edge. Ear clipping on exact integers gives a valid
//! start, then edges are flipped until no triangle can be fatter (Lawson 1977).
use super::{
    Area,
    check::{Cell, cell, side, touch},
};
use crate::kernel::fault::{Fault, Result};
use glam::DVec2;
use std::{
    cmp::Reverse,
    collections::{BinaryHeap, HashMap},
};

/// Indices count through the outer ring, then each hole in order. Triangles
/// are counter-clockwise.
pub fn triangulate(area: &Area) -> Result<Vec<[u32; 3]>> {
    let points: Vec<DVec2> = area.rings().flat_map(|r| r.points.iter().copied()).collect();
    let cells: Vec<Cell> = points.iter().map(|&p| cell(p)).collect();
    if points.len() > 20_000 {
        return Err(Fault::new("outline_too_detailed", format!("The outline has {} points. The limit is 20000.", points.len()))
            .fix("use fewer segments"));
    }
    let n = area.outer.len();
    let convex = area.holes.is_empty() && (0..n).all(|i| side(cells[i], cells[(i + 1) % n], cells[(i + 2) % n]) > 0);
    let mut out = if convex { halve(n) } else { clip(&cells, bridge(area, &cells)?)? };
    flip(&points, &cells, &mut out);
    Ok(out)
}

/// Cut off every second corner until nothing is left. This keeps triangles of
/// a round cap as large and as even as they can be.
fn halve(n: usize) -> Vec<[u32; 3]> {
    let mut ring: Vec<u32> = (0..n as u32).collect();
    let mut out = vec![];
    while ring.len() > 2 {
        let mut rest = vec![];
        for i in (0..ring.len()).step_by(2) {
            rest.push(ring[i]);
            if i + 1 < ring.len() {
                let end = ring[(i + 2) % ring.len()];
                if end != ring[i] {
                    out.push([ring[i], ring[i + 1], end]);
                }
            }
        }
        ring = rest;
    }
    out
}

fn broken(why: &str) -> Box<Fault> {
    Fault::new("outline_unfillable", format!("The outline could not be filled: {why}."))
        .fix("move points that nearly touch another edge further away")
}

/// Join holes to the outer ring, giving one ring that visits some points twice.
fn bridge(area: &Area, cells: &[Cell]) -> Result<Vec<u32>> {
    let mut ring: Vec<u32> = (0..area.outer.len() as u32).collect();
    let mut holes: Vec<Vec<u32>> = vec![];
    let mut at = ring.len() as u32;
    for h in &area.holes {
        holes.push((at..at + h.len() as u32).collect());
        at += h.len() as u32;
    }
    // The rightmost hole always sees the outer ring.
    for h in &mut holes {
        let far = (0..h.len()).max_by_key(|&i| (cells[h[i] as usize], Reverse(i))).unwrap_or(0);
        h.rotate_left(far);
    }
    holes.sort_by_key(|h| Reverse(cells[h[0] as usize]));
    for i in 0..holes.len() {
        let start = holes[i][0];
        let m = cells[start as usize];
        let far = |p: Cell| (0..2).map(|k| (i128::from(p[k]) - i128::from(m[k])).pow(2)).sum::<i128>();
        let mut order: BinaryHeap<Reverse<(i128, usize)>> = ring.iter().enumerate().map(|(k, &v)| Reverse((far(cells[v as usize]), k))).collect();
        let clear = |k: usize| {
            let v = cells[ring[k] as usize];
            let l = ring.len();
            let (a, b) = (cells[ring[(k + l - 1) % l] as usize], cells[ring[(k + 1) % l] as usize]);
            // Inside the corner at v.
            let inside = if side(a, v, b) > 0 {
                side(a, v, m) > 0 && side(v, b, m) > 0
            } else {
                side(a, v, m) > 0 || side(v, b, m) > 0
            };
            let (low, high) = ([0, 1].map(|k| m[k].min(v[k])), [0, 1].map(|k| m[k].max(v[k])));
            let beside = |p: Cell, q: Cell| (0..2).any(|k| p[k].max(q[k]) < low[k] || p[k].min(q[k]) > high[k]);
            let free = |list: &[u32]| {
                (0..list.len()).all(|j| {
                    let (p, q) = (cells[list[j] as usize], cells[list[(j + 1) % list.len()] as usize]);
                    if beside(p, q) {
                        true
                    } else if p == v || q == v || p == m || q == m {
                        // Sharing an end is fine unless the edge runs along the bridge.
                        let other = if p == v || p == m { q } else { p };
                        other == v || other == m || side(m, v, other) != 0 || !touch(m, v, other, other)
                    } else {
                        !touch(m, v, p, q)
                    }
                })
            };
            inside && free(&ring) && holes[i..].iter().all(|h| free(h))
        };
        let nearest = std::iter::from_fn(|| order.pop().map(|Reverse((_, k))| k));
        let k = { nearest }.find(|&k| clear(k)).ok_or_else(|| broken("a hole has no clear way to the outer edge"))?;
        let v = ring[k];
        let mut insert = holes[i].clone();
        insert.extend([start, v]);
        ring.splice(k + 1..k + 1, insert);
    }
    Ok(ring)
}

/// Cut off one corner after another that has nothing inside. The ring is a
/// linked list, and only corners that bend inward can be in the way, so they
/// are looked up on a grid.
pub fn clip(cells: &[Cell], ring: Vec<u32>) -> Result<Vec<[u32; 3]>> {
    let n = ring.len();
    let c = |k: usize| cells[ring[k] as usize];
    let (mut next, mut prev): (Vec<usize>, Vec<usize>) = (0..n).map(|k| ((k + 1) % n, (k + n - 1) % n)).unzip();
    let bends = |p: usize, k: usize, q: usize| side(c(p), c(k), c(q)) <= 0;
    let mut bent: Vec<bool> = (0..n).map(|k| bends(prev[k], k, next[k])).collect();
    let grid = Grid::new((0..n).map(c).collect());
    let mut out = Vec::with_capacity(n);
    let (mut at, mut left) = (0, n);
    while left > 3 {
        let mut tried = 0;
        while bent[at] || grid.any([c(prev[at]), c(at), c(next[at])], &bent) {
            at = next[at];
            tried += 1;
            if tried == left {
                return Err(broken("it has no simple inside"));
            }
        }
        let (p, q) = (prev[at], next[at]);
        out.push([ring[p], ring[at], ring[q]]);
        (next[p], prev[q], bent[at]) = (q, p, false);
        left -= 1;
        for k in [p, q] {
            bent[k] = bends(prev[k], k, next[k]);
        }
        // Step past the new edge, or one corner would collect every triangle.
        at = next[q];
    }
    // The last three from where the ring began.
    let gone = |k: usize| next[prev[k]] != k;
    let first = (0..n).find(|&k| !gone(k)).unwrap_or(0);
    let last = [first, next[first], next[next[first]]];
    if bends(last[0], last[1], last[2]) {
        return Err(broken("it has no simple inside"));
    }
    out.push(last.map(|k| ring[k]));
    Ok(out)
}

/// Points in square buckets, about two in each.
struct Grid {
    points: Vec<Cell>,
    low: Cell,
    size: f64,
    wide: usize,
    /// Where each bucket starts in `order`, row after row.
    starts: Vec<u32>,
    order: Vec<u32>,
}
impl Grid {
    fn new(points: Vec<Cell>) -> Self {
        let edge = |k: usize, f: fn(i64, i64) -> i64| points.iter().map(|p| p[k]).reduce(f).unwrap_or(0);
        let (low, high) = ([edge(0, i64::min), edge(1, i64::min)], [edge(0, i64::max), edge(1, i64::max)]);
        let span = [0, 1].map(|k| (high[k] - low[k]) as f64 + 1.);
        let count = points.len() as f64 * 0.5 + 1.;
        // A long thin outline gets no more buckets than a square one.
        let size = (span[0] * span[1] / count).sqrt().max(span[0].max(span[1]) / count);
        let [wide, tall] = span.map(|s| (s / size) as usize + 1);
        let mut grid = Self { points, low, size, wide, starts: vec![0; wide * tall + 1], order: vec![] };
        let home: Vec<usize> = grid.points.iter().map(|&p| grid.row(p[1]) * wide + grid.column(p[0])).collect();
        home.iter().for_each(|&h| grid.starts[h + 1] += 1);
        (1..grid.starts.len()).for_each(|i| grid.starts[i] += grid.starts[i - 1]);
        let mut order: Vec<u32> = (0..home.len() as u32).collect();
        order.sort_by_key(|&i| home[i as usize]);
        grid.order = order;
        grid
    }
    fn column(&self, x: i64) -> usize {
        ((x - self.low[0]) as f64 / self.size) as usize
    }
    fn row(&self, y: i64) -> usize {
        ((y - self.low[1]) as f64 / self.size) as usize
    }
    /// Whether a wanted point other than its corners lies in the triangle.
    fn any(&self, [p, q, r]: [Cell; 3], wanted: &[bool]) -> bool {
        let y = [p[1], q[1], r[1]];
        let (first, last) = (self.row(y[0].min(y[1]).min(y[2])), self.row(y[0].max(y[1]).max(y[2])));
        (first..=last).any(|row| {
            // How far the triangle reaches within this row, and a little more.
            let (bottom, top) = ((row as f64 - 0.01) * self.size, (row as f64 + 1.01) * self.size);
            let local = |a: Cell| [(a[0] - self.low[0]) as f64, (a[1] - self.low[1]) as f64];
            let (mut from, mut to) = (f64::MAX, f64::MIN);
            for (a, b) in [(p, q), (q, r), (r, p)] {
                let (a, b) = (local(a), local(b));
                let (a, b) = if a[1] <= b[1] { (a, b) } else { (b, a) };
                if b[1] < bottom || a[1] > top {
                    continue;
                }
                for y in [a[1].max(bottom), b[1].min(top)] {
                    let x = if b[1] > a[1] { a[0] + (b[0] - a[0]) * ((y - a[1]) / (b[1] - a[1])).clamp(0., 1.) } else { a[0] };
                    (from, to) = (from.min(x), to.max(x));
                }
                if b[1] - a[1] < 1. {
                    (from, to) = (from.min(a[0].min(b[0])), to.max(a[0].max(b[0])));
                }
            }
            if from > to {
                return false;
            }
            let columns = [from / self.size - 0.01, to / self.size + 0.01].map(|x| (x.max(0.) as usize).min(self.wide - 1));
            let (a, b) = (self.starts[row * self.wide + columns[0]], self.starts[row * self.wide + columns[1] + 1]);
            self.order[a as usize..b as usize].iter().any(|&i| {
                let x = self.points[i as usize];
                wanted[i as usize] && x != p && x != q && x != r && side(p, q, x) >= 0 && side(q, r, x) >= 0 && side(r, p, x) >= 0
            })
        })
    }
}

fn flip(points: &[DVec2], cells: &[Cell], triangles: &mut [[u32; 3]]) {
    let mut owner: HashMap<(u32, u32), usize> = HashMap::with_capacity(triangles.len() * 3);
    for (i, t) in triangles.iter().enumerate() {
        for k in 0..3 {
            owner.insert((t[k], t[(k + 1) % 3]), i);
        }
    }
    let mut queue: Vec<(u32, u32)> = triangles.iter().flat_map(|t| (0..3).map(|k| (t[k], t[(k + 1) % 3]))).filter(|e| e.0 < e.1).collect();
    let mut budget = triangles.len() * 60 + 1000;
    while let Some((a, b)) = queue.pop() {
        let (Some(&i), Some(&j)) = (owner.get(&(a, b)), owner.get(&(b, a))) else { continue };
        let far = |t: [u32; 3]| t.into_iter().find(|&v| v != a && v != b);
        let (Some(c), Some(d)) = (far(triangles[i]), far(triangles[j])) else { continue };
        let at = |v: u32| cells[v as usize];
        // c is left of a to b and d is right. The other diagonal must be inside.
        if side(at(d), at(b), at(c)) <= 0 || side(at(c), at(a), at(d)) <= 0 {
            continue;
        }
        let angle = |v: u32| {
            let (p, q) = (points[a as usize] - points[v as usize], points[b as usize] - points[v as usize]);
            libm::atan2(p.perp_dot(q).abs(), p.dot(q))
        };
        if angle(c) + angle(d) <= std::f64::consts::PI + 1e-7 {
            continue;
        }
        budget -= 1;
        if budget == 0 {
            return;
        }
        for e in [(a, b), (b, a)] {
            owner.remove(&e);
        }
        triangles[i] = [d, b, c];
        triangles[j] = [c, a, d];
        for t in [i, j] {
            for k in 0..3 {
                let (p, q) = (triangles[t][k], triangles[t][(k + 1) % 3]);
                owner.insert((p, q), t);
                if (p, q) != (c, d) && (p, q) != (d, c) {
                    queue.push((p.min(q), p.max(q)));
                }
            }
        }
    }
}
