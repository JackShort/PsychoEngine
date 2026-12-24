//! Make faces that should be flush exactly flush. Turning a shape leaves its
//! numbers wrong in the last digit, so a lid turned by 30 degrees sits a
//! hair above or below its box. The library then keeps paper-thin sheets
//! between them. Coordinates that nearly agree are made equal first, in the
//! frame of the faces that touch.
use crate::kernel::solid::Solid;
use glam::{DMat3, DVec3};
use std::collections::HashMap;

/// Coordinates closer than this are meant to be equal.
const NEAR: f64 = 1e-8;

/// Solids in a common frame, and the way back.
pub struct Stage {
    /// Frame axes as rows. None is the model's own frame.
    turn: Option<DMat3>,
    pub solids: Vec<Solid>,
    /// Input points by their place in the frame, so they return unchanged.
    home: HashMap<[u64; 3], DVec3>,
}
fn bits(p: DVec3) -> [u64; 3] {
    p.to_array().map(f64::to_bits)
}

impl Stage {
    pub fn new(solids: &[&Solid]) -> Self {
        let turn = frame(solids);
        let mut out: Vec<Solid> = solids.iter().map(|&s| s.clone()).collect();
        if let Some(m) = turn {
            out.iter_mut().flat_map(|s| &mut s.points).for_each(|p| *p = m * *p);
        }
        for axis in 0..3 {
            settle(&mut out, axis);
        }
        let mut home = HashMap::new();
        if turn.is_some() {
            for (s, o) in out.iter().zip(solids) {
                for (&p, &q) in s.points.iter().zip(&o.points) {
                    home.entry(bits(p)).or_insert(q);
                }
            }
        }
        Self { turn, solids: out, home }
    }
    pub fn back(&self, points: &mut [DVec3]) {
        if let Some(m) = self.turn {
            let back = m.transpose();
            for p in points {
                *p = self.home.get(&bits(*p)).copied().unwrap_or_else(|| back * *p);
            }
        }
    }
}

/// Give near-equal values on one axis the value of the earliest solid.
fn settle(solids: &mut [Solid], axis: usize) {
    let mut all: Vec<(f64, u32, u32)> = solids
        .iter()
        .enumerate()
        .flat_map(|(s, solid)| solid.points.iter().enumerate().map(move |(i, p)| (p[axis] + 0., s as u32, i as u32)))
        .collect();
    all.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then((a.1, a.2).cmp(&(b.1, b.2))));
    let mut at = 0;
    while at < all.len() {
        let end = at + all[at..].partition_point(|x| x.0 - all[at].0 <= NEAR);
        // The first solid is the one being worked on, so its numbers win.
        let lead = all[at..end].iter().min_by_key(|x| x.1).map_or(0., |x| x.0);
        for &(_, s, i) in &all[at..end] {
            solids[s as usize].points[i as usize][axis] = lead;
        }
        at = end;
    }
}

pub struct Plane {
    pub normal: DVec3,
    pub offset: f64,
    area: f64,
    /// The first triangle found in it.
    pub triangle: usize,
}
/// The distinct planes of a solid, largest first.
pub fn planes(s: &Solid) -> Vec<Plane> {
    let mut seen: HashMap<[i64; 4], usize> = HashMap::new();
    let mut out: Vec<Plane> = vec![];
    for t in 0..s.triangles.len() {
        let cross = s.cross(t);
        let Some(normal) = cross.try_normalize() else { continue };
        let offset = normal.dot(s.corners(t)[0]);
        let key = [normal.x * 1e5, normal.y * 1e5, normal.z * 1e5, offset * 1e6].map(|x| x.round() as i64);
        let i = *seen.entry(key).or_insert_with(|| {
            out.push(Plane { normal, offset, area: 0., triangle: t });
            out.len() - 1
        });
        out[i].area += cross.length();
    }
    out.sort_by(|a, b| b.area.total_cmp(&a.area));
    out
}

fn along(n: DVec3) -> bool {
    n.abs().max_element() > 1. - 1e-14
}
/// Axes that make every pair of touching faces face along one of them, as far
/// as three axes can.
fn frame(solids: &[&Solid]) -> Option<DMat3> {
    if solids.len() < 2 {
        return None;
    }
    let all: Vec<Vec<Plane>> = solids.iter().map(|s| planes(s)).collect();
    let mut grid: HashMap<[i64; 2], Vec<(usize, usize)>> = HashMap::new();
    let cell = |n: DVec3, d: f64| [n.x * 1e4, d * 1e5].map(|x| x.round() as i64);
    let mut flush: Vec<(f64, DVec3)> = vec![];
    for (s, list) in all.iter().enumerate() {
        for p in list {
            // Faces touch back to back or lie side by side.
            for (n, d) in [(p.normal, p.offset), (-p.normal, -p.offset)] {
                let c = cell(n, d);
                for x in -1..=1 {
                    for y in -1..=1 {
                        for &(o, q) in grid.get(&[c[0] + x, c[1] + y]).into_iter().flatten() {
                            let q = &all[o][q];
                            if o != s && q.normal.distance(n) < 1e-7 && (q.offset - d).abs() < NEAR {
                                flush.push((p.area.min(q.area), q.normal));
                            }
                        }
                    }
                }
            }
        }
        for (i, p) in list.iter().enumerate() {
            grid.entry(cell(p.normal, p.offset)).or_default().push((s, i));
        }
    }
    flush.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| bits(a.1).cmp(&bits(b.1))));
    if flush.iter().all(|f| along(f.1)) {
        return None;
    }
    let first = flush[0].1;
    let others = flush.iter().map(|f| f.1).chain(all.iter().flatten().map(|p| p.normal).filter(|n| n.dot(first).abs() < 1e-7));
    let second = others.map(|n| n - first * n.dot(first)).find(|n| n.length() > 1e-3).map(DVec3::normalize);
    let second = second.unwrap_or_else(|| first.any_orthonormal_vector());
    if along(first) && along(second) {
        return None;
    }
    Some(DMat3::from_cols(first, second, first.cross(second)).transpose())
}
