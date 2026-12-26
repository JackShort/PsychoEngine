//! What a placed thing looks like to a ruler: its closed shells one by one,
//! and its open sheets together.
//!
//! A shell by itself has an inside, so a depth in it is exact. Models are
//! often heaps of shells that reach into each other, where the nearest
//! surface may be one that is hidden in the next shell and says nothing.
use crate::kernel::{
    check::body::Body,
    solid::{Bounds, Solid},
};
use glam::DVec3;
use rayon::prelude::*;
use std::collections::BTreeMap;

/// Points closer than this are one, in metres. Imported models are rounded.
const WELD: f64 = 2e-5;
/// How level the rim of a missing underside is, against its width.
const LEVEL: f64 = 0.03;

pub struct Shell {
    pub body: Body,
    pub bounds: Bounds,
    pub volume: f64,
}
#[derive(Default)]
pub struct Shape {
    pub shells: Vec<Shell>,
    /// Leaves, cloth, planes and all else that encloses nothing.
    pub sheets: Body,
    pub bounds: Option<Bounds>,
    pub area: f64,
    pub triangles: usize,
}
impl Shape {
    pub fn new(solid: &Solid) -> Self {
        let mut solid = solid.clone();
        solid.weld(WELD);
        let lists = solid.shells();
        let taken: Vec<Result<Solid, Vec<u32>>> = lists.into_par_iter().map(|list| closed(&solid, &list).ok_or(list)).collect();
        let (mut whole, mut open) = (vec![], vec![]);
        for t in taken {
            match t {
                Ok(s) => whole.push(s),
                Err(list) => open.extend(list),
            }
        }
        open.sort_unstable();
        let mut shells: Vec<Shell> = cavities(whole)
            .into_par_iter()
            .filter_map(|(s, volume)| Some(Shell { bounds: s.bounds()?, body: Body::new(&s), volume }))
            .collect();
        shells.sort_by(|a, b| b.volume.total_cmp(&a.volume));
        let sheets = Body::new(&part(&solid, &open));
        Self { bounds: solid.bounds(), area: solid.area(), triangles: solid.triangles.len(), shells, sheets }
    }
    pub fn volume(&self) -> f64 {
        self.shells.iter().map(|s| s.volume).sum()
    }
    /// Whether it encloses anything at all.
    pub fn solid(&self) -> bool {
        !self.shells.is_empty()
    }
    /// How far a point lies inside, if it does.
    pub fn inside(&self, p: DVec3) -> Option<f64> {
        let held = self.shells.iter().filter(|s| p.cmpge(s.bounds.min).all() && p.cmple(s.bounds.max).all());
        held.filter_map(|s| s.body.nearest(p, f64::INFINITY).map(|n| -n.signed).filter(|d| *d > 0.)).reduce(f64::max)
    }
}

pub(super) fn part(solid: &Solid, triangles: &[u32]) -> Solid {
    let mut out = Solid::default();
    let mut new: BTreeMap<u32, u32> = BTreeMap::new();
    // A model has as many surfaces as leaves or bricks. Each shell takes only
    // its own, or memory grows with the square of their number.
    let mut own: BTreeMap<u32, u32> = BTreeMap::new();
    for &t in triangles {
        let corners = solid.triangles[t as usize].map(|i| {
            *new.entry(i).or_insert_with(|| {
                out.points.push(solid.points[i as usize]);
                out.points.len() as u32 - 1
            })
        });
        out.triangles.push(corners);
        let owner = solid.owner[t as usize];
        let s = *own.entry(owner).or_insert_with(|| out.surface(solid.surfaces[owner as usize].clone()));
        out.owner.push(s);
    }
    out
}

/// The shell as a closed solid. One that stands on the ground with nothing
/// but its underside missing gets one.
fn closed(solid: &Solid, list: &[u32]) -> Option<Solid> {
    if list.len() < 4 {
        return None;
    }
    let mut out = part(solid, list);
    let mut next: BTreeMap<u32, u32> = BTreeMap::new();
    let mut edges: BTreeMap<(u32, u32), i32> = BTreeMap::new();
    for t in &out.triangles {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            *edges.entry((a.min(b), a.max(b))).or_default() += if a < b { 1 } else { 1 << 16 };
        }
    }
    for (&(a, b), &n) in &edges {
        let (from, to) = match n {
            0x1_0001 => continue,
            // The rim runs against the triangle beside it.
            1 => (b, a),
            0x1_0000 => (a, b),
            _ => return None,
        };
        if next.insert(from, to).is_some() {
            return None;
        }
    }
    while let Some((&first, _)) = next.iter().next() {
        let mut rim = vec![first];
        let mut at = next.remove(&first)?;
        while at != first {
            rim.push(at);
            at = next.remove(&at)?;
        }
        let points: Vec<DVec3> = rim.iter().map(|&i| out.points[i as usize]).collect();
        let middle = points.iter().sum::<DVec3>() / points.len() as f64;
        let (low, high) = points.iter().fold((f64::MAX, f64::MIN), |(l, h), p| (l.min(p.y), h.max(p.y)));
        let wide = points.iter().map(|p| p.distance(middle)).fold(0., f64::max);
        let normal: DVec3 = (0..points.len()).map(|i| (points[i] - middle).cross(points[(i + 1) % points.len()] - middle)).sum();
        let floor = out.points.iter().map(|p| p.y).fold(f64::MAX, f64::min);
        if high - low > LEVEL * wide || normal.normalize_or_zero().y > -0.9 || low - floor > LEVEL * wide {
            return None;
        }
        let owner = out.owner[0];
        out.points.push(middle);
        let c = out.points.len() as u32 - 1;
        for i in 0..rim.len() {
            out.triangles.push([rim[i], rim[(i + 1) % rim.len()], c]);
            out.owner.push(owner);
        }
    }
    // Two sheets back to back enclose nothing either.
    (out.volume().abs() > 1e-6 * out.area().powf(1.5)).then_some(out)
}

/// A shell that is turned inside out is the wall of a hollow in the one
/// around it, or a model with its faces the wrong way round.
fn cavities(shells: Vec<Solid>) -> Vec<(Solid, f64)> {
    let (mut out, mut hollow) = (vec![], vec![]);
    for s in shells {
        let v = s.volume();
        if v > 0. { out.push((s, v)) } else { hollow.push((s, -v)) }
    }
    if hollow.is_empty() {
        return out;
    }
    let bodies: Vec<Body> = out.iter().map(|(s, _)| Body::new(s)).collect();
    for (mut s, v) in hollow {
        let p = s.points[0];
        let around = |i: &usize| out[*i].1 > v && bodies[*i].bounds().is_some_and(|b| p.cmpge(b.min).all() && p.cmple(b.max).all()) && bodies[*i].nearest(p, f64::INFINITY).is_some_and(|n| n.signed < 0.);
        match (0..bodies.len()).filter(around).min_by(|&a, &b| out[a].1.total_cmp(&out[b].1)) {
            Some(i) => {
                out[i].0.append(&s);
                out[i].1 -= v;
            }
            None => {
                s.turn();
                out.push((s, v));
            }
        }
    }
    out
}
