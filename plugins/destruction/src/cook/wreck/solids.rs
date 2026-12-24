//! The closed bodies that a model is made of: blocks, slabs, frames and panes.
use super::Corner;
use glam::Vec3;
use std::{collections::HashMap, f32::consts::TAU};

pub(super) fn root(parent: &mut [u32], mut i: u32) -> u32 {
    while parent[i as usize] != i {
        parent[i as usize] = parent[parent[i as usize] as usize];
        i = parent[i as usize];
    }
    i
}
/// Names a place exactly.
pub(super) fn bits(p: Vec3) -> [u32; 3] {
    (p + 0.).to_array().map(f32::to_bits)
}
/// Gives points within half a millimetre of each other one number.
#[derive(Default)]
pub(super) struct Weld {
    cells: HashMap<[i32; 3], Vec<u32>>,
    pub points: Vec<Vec3>,
}
impl Weld {
    const NEAR: f32 = 0.0005;
    pub fn add(&mut self, p: Vec3) -> u32 {
        let at = (p / 0.002).floor().as_ivec3();
        let low = ((p - Self::NEAR) / 0.002).floor().as_ivec3();
        let high = ((p + Self::NEAR) / 0.002).floor().as_ivec3();
        for z in low.z..=high.z {
            for y in low.y..=high.y {
                for x in low.x..=high.x {
                    let known = self.cells.get(&[x, y, z]).into_iter().flatten();
                    if let Some(&i) = known.into_iter().find(|&&i| self.points[i as usize].distance_squared(p) <= Self::NEAR * Self::NEAR) {
                        return i;
                    }
                }
            }
        }
        let i = self.points.len() as u32;
        self.points.push(p);
        self.cells.entry(at.to_array()).or_default().push(i);
        i
    }
}
#[derive(Clone, Copy)]
pub(super) struct Solid {
    pub lo: Vec3,
    pub hi: Vec3,
    pub closed: bool,
    pub paint: [f32; 4],
    /// Taken from its largest triangle, like the material. An average would point nowhere.
    pub uv: [f32; 2],
    pub piece: u32,
}
/// Which triangles go on into each other across the edge `a` to `b`. Where several solids share an
/// edge, each is followed around its own inside, so blocks that touch stay apart. The flag tells
/// whether every triangle found its neighbour.
fn across(a: Vec3, b: Vec3, sides: &[(u32, bool)], triangles: &[[Corner; 3]], join: &mut impl FnMut(u32, u32)) -> bool {
    if let [x, y] = sides {
        join(x.0, y.0);
        return x.1 != y.1;
    }
    let along = (b - a).normalize_or(Vec3::Y);
    let level = |t: u32| {
        // The corner furthest from the edge tells which way the triangle lies.
        let far = |c: &Corner| (c.p - a).reject_from_normalized(along);
        let t = &triangles[t as usize];
        t.iter().map(far).max_by(|p, q| p.length_squared().total_cmp(&q.length_squared())).unwrap()
    };
    let u = level(sides[0].0).normalize_or(along.any_orthonormal_vector());
    let v = along.cross(u);
    let mut around: Vec<(f32, bool, u32)> = sides
        .iter()
        .map(|&(t, forward)| {
            let d = level(t);
            let mut angle = d.dot(v).atan2(d.dot(u)).rem_euclid(TAU);
            if angle > TAU - 1e-3 {
                angle -= TAU;
            }
            // Seen along the edge, the inside of a triangle that runs with it lies before it.
            ((angle * 1e3).round(), !forward, t)
        })
        .collect();
    // An inside ends before the next one begins at the same angle.
    around.sort_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)).then(x.2.cmp(&y.2)));
    let n = around.len();
    let mut met = 0;
    for i in (0..n).filter(|&i| around[i].1) {
        let mut depth = 1;
        for k in 1..n {
            let other = around[(i + k) % n];
            depth += if other.1 { 1 } else { -1 };
            if depth == 0 {
                join(around[i].2, other.2);
                met += 2;
                break;
            }
        }
    }
    met == n
}
/// The solid of each triangle, and the solids. Those that were built inside out are turned, and
/// corners that nearly meet are moved together, so that later steps can compare them exactly.
pub(super) fn find(triangles: &mut [[Corner; 3]], pieces: &[u32]) -> (Vec<u32>, Vec<Solid>) {
    let mut weld = Weld::default();
    let ids: Vec<[u32; 3]> = triangles.iter().map(|t| t.map(|c| weld.add(c.p))).collect();
    for (t, i) in triangles.iter_mut().zip(&ids) {
        for (c, &i) in t.iter_mut().zip(i) {
            c.p = weld.points[i as usize];
        }
    }
    let mut edges: Vec<([u32; 2], u32, bool)> = Vec::with_capacity(ids.len() * 3);
    for (i, t) in ids.iter().enumerate() {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            if a != b {
                edges.push(([a.min(b), a.max(b)], i as u32, a < b));
            }
        }
    }
    edges.sort_unstable();
    let mut parent: Vec<u32> = (0..ids.len() as u32).collect();
    let mut open = vec![];
    for run in edges.chunk_by(|x, y| x.0 == y.0) {
        let sides: Vec<(u32, bool)> = run.iter().map(|e| (e.1, e.2)).collect();
        let [a, b] = run[0].0.map(|i| weld.points[i as usize]);
        let whole = across(a, b, &sides, &*triangles, &mut |x, y| {
            let (x, y) = (root(&mut parent, x), root(&mut parent, y));
            parent[x.max(y) as usize] = x.min(y);
        });
        if !whole {
            open.extend(sides.iter().map(|s| s.0));
        }
    }
    let mut number = HashMap::new();
    let mut solids: Vec<Solid> = vec![];
    let mut sizes: Vec<[f32; 2]> = vec![];
    let mut owner = Vec::with_capacity(ids.len());
    for (t, corners) in triangles.iter().enumerate() {
        let next = solids.len() as u32;
        let i = *number.entry(root(&mut parent, t as u32)).or_insert(next);
        if i == next {
            solids.push(Solid { lo: Vec3::MAX, hi: Vec3::MIN, closed: true, paint: [0.; 4], uv: [0.; 2], piece: 0 });
            sizes.push([0., -1.]);
        }
        let (s, [total, widest]) = (&mut solids[i as usize], &mut sizes[i as usize]);
        let area = (corners[1].p - corners[0].p).cross(corners[2].p - corners[0].p).length() + 1e-9;
        for c in corners {
            s.lo = s.lo.min(c.p);
            s.hi = s.hi.max(c.p);
            for k in 0..4 {
                s.paint[k] += c.paint[k] * area / 3.;
            }
        }
        *total += area;
        if area > *widest {
            *widest = area;
            s.uv = corners[0].uv;
            s.piece = pieces[t];
        }
        owner.push(i);
    }
    for (s, a) in solids.iter_mut().zip(&sizes) {
        s.paint = s.paint.map(|v| v / a[0]);
    }
    for t in open {
        solids[owner[t as usize] as usize].closed = false;
    }
    let mut volume = vec![0f64; solids.len()];
    for (t, &i) in triangles.iter().zip(&owner) {
        let [p, q, r] = t.map(|c| (c.p - solids[i as usize].lo).as_dvec3());
        volume[i as usize] += p.dot(q.cross(r));
    }
    for (t, &i) in triangles.iter_mut().zip(&owner) {
        if volume[i as usize] < 0. && solids[i as usize].closed {
            t.swap(1, 2);
        }
    }
    (owner, solids)
}
