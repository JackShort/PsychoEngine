//! Divides triangles between cells and remembers the edges of every cut.
use super::{Corner, Triangle, cells::Cells};
use glam::Vec3;
use std::collections::BTreeMap;

/// A piece of the outline of a break. At either end a third cell may take over.
pub(super) struct Edge {
    pub ends: [Vec3; 2],
    pub third: [u32; 2],
}
pub(super) const NONE: u32 = u32::MAX;
/// The edges along which one solid is cut between two cells, as the first cell sees them.
pub(super) type Cuts = BTreeMap<(u32, u32, u32), Vec<Edge>>;

/// Halve the long edges of a triangle until none is left. Whether an edge is halved depends on
/// that edge alone, so neighbours agree and no gap opens.
pub(super) fn refine<T: Copy>(t: [T; 3], halves: &impl Fn(&T, &T) -> Option<T>, at: &impl Fn(&T) -> Vec3, depth: u32, out: &mut Vec<[T; 3]>) {
    let mid: [Option<T>; 3] = if depth == 0 { [None; 3] } else { std::array::from_fn(|k| halves(&t[k], &t[(k + 1) % 3])) };
    let mut go = |a, b, c| refine([a, b, c], halves, at, depth - 1, out);
    match mid {
        [None, None, None] => out.push(t),
        [Some(x), Some(y), Some(z)] => {
            go(t[0], x, z);
            go(x, t[1], y);
            go(z, y, t[2]);
            go(x, y, z);
        }
        _ if mid.iter().flatten().count() == 1 => {
            let k = mid.iter().position(Option::is_some).unwrap();
            let m = mid[k].unwrap();
            go(t[k], m, t[(k + 2) % 3]);
            go(m, t[(k + 1) % 3], t[(k + 2) % 3]);
        }
        _ => {
            // The corner between the two halved edges, then the quad beyond it.
            let k = (mid.iter().position(Option::is_none).unwrap() + 2) % 3;
            let (a, b, c) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
            let (m, n) = (mid[k].unwrap(), mid[(k + 2) % 3].unwrap());
            go(a, m, n);
            if at(&m).distance_squared(at(&c)) <= at(&b).distance_squared(at(&n)) {
                go(m, b, c);
                go(m, c, n);
            } else {
                go(m, b, n);
                go(b, c, n);
            }
        }
    }
}

/// Where the edge between two corners in different cells changes hands, the same from either end.
fn change(cells: &Cells, a: &Corner, b: &Corner, i: u32, j: u32) -> Corner {
    let key = |c: &Corner| c.p.to_array().map(f32::to_bits);
    let (a, b) = if key(a) <= key(b) { (a, b) } else { (b, a) };
    let x = cells.reach(a.p, i) - cells.reach(a.p, j);
    let y = cells.reach(b.p, i) - cells.reach(b.p, j);
    let t = if x == y { 0.5 } else { (x / (x - y)).clamp(0., 1.) };
    a.mix(b, if t == 0.5 { 0.500001 } else { t })
}
/// The point of a triangle that lies between three cells.
fn heart(cells: &Cells, t: &[Corner; 3], at: [u32; 3]) -> Corner {
    let r = t.map(|c| at.map(|s| cells.reach(c.p, s)));
    // Weights of the corners at which all three distances are equal.
    let d = |i: usize, j: usize| r[i][j] - r[i][0];
    let plane = |j: usize| Vec3::new(d(0, j), d(1, j), d(2, j));
    let w = plane(1).cross(plane(2));
    let w = w / (w.x + w.y + w.z);
    let w = if w.is_finite() && w.min_element() > 0.02 { w } else { Vec3::splat(1. / 3.) };
    t[0].mix(&t[1], w.y / (w.x + w.y)).mix(&t[2], w.z)
}

pub(super) struct Divided {
    pub triangles: Vec<Triangle>,
    pub cuts: Cuts,
}
/// `whole` names the cell of every solid that is not cut.
pub(super) fn divide(cells: &Cells, source: &[[Corner; 3]], owner: &[u32], pieces: &[u32], whole: &[Option<u32>], step: f32) -> Divided {
    let mut out = Divided { triangles: Vec::with_capacity(source.len() * 2), cuts: Cuts::new() };
    let mut small = vec![];
    let halves = |a: &Corner, b: &Corner| {
        let length = a.p.distance(b.p);
        (length > step && cells.border((a.p + b.p) * 0.5, length)).then(|| a.mix(b, 0.5))
    };
    for ((t, &solid), &piece) in source.iter().zip(owner).zip(pieces) {
        if let Some(cell) = whole[solid as usize] {
            out.triangles.push(Triangle { corners: *t, solid, piece, cell });
            continue;
        }
        small.clear();
        refine(*t, &halves, &|c| c.p, 14, &mut small);
        for &corners in &small {
            let at = corners.map(|c| cells.at(c.p));
            if at[0] == at[1] && at[1] == at[2] {
                out.triangles.push(Triangle { corners, solid, piece, cell: at[0] });
                continue;
            }
            let mut add = |c: [&Corner; 3], cell: u32| {
                if (c[1].p - c[0].p).cross(c[2].p - c[0].p).length_squared() > 1e-14 {
                    out.triangles.push(Triangle { corners: c.map(|c| *c), solid, piece, cell });
                }
            };
            // The face of a break runs the other way along the edge that it shares.
            let mut cut = |a: &Corner, b: &Corner, cell: u32, beyond: u32, third: [u32; 2]| {
                if cell < beyond && a.p != b.p {
                    out.cuts.entry((solid, cell, beyond)).or_default().push(Edge { ends: [b.p, a.p], third: [third[1], third[0]] });
                }
            };
            if at[0] != at[1] && at[1] != at[2] && at[2] != at[0] {
                let edge: [Corner; 3] = std::array::from_fn(|k| change(cells, &corners[k], &corners[(k + 1) % 3], at[k], at[(k + 1) % 3]));
                let heart = heart(cells, &corners, at);
                for k in 0..3 {
                    let (next, last) = (&edge[k], &edge[(k + 2) % 3]);
                    add([&corners[k], next, &heart], at[k]);
                    add([&corners[k], &heart, last], at[k]);
                    cut(next, &heart, at[k], at[(k + 1) % 3], [NONE, at[(k + 2) % 3]]);
                    cut(&heart, last, at[k], at[(k + 2) % 3], [at[(k + 1) % 3], NONE]);
                }
            } else {
                // One corner is alone in its cell.
                let k = (0..3).find(|&k| at[k] != at[(k + 1) % 3] && at[k] != at[(k + 2) % 3]).unwrap();
                let (a, b, c) = (&corners[k], &corners[(k + 1) % 3], &corners[(k + 2) % 3]);
                let (own, other) = (at[k], at[(k + 1) % 3]);
                let (m, n) = (change(cells, a, b, own, other), change(cells, a, c, own, other));
                add([a, &m, &n], own);
                add([&m, b, c], other);
                add([&m, c, &n], other);
                cut(&m, &n, own, other, [NONE; 2]);
                cut(&n, &m, other, own, [NONE; 2]);
            }
        }
    }
    out
}
