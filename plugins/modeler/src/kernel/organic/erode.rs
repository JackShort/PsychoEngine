//! The space inside a solid that keeps a distance from its faces.
//!
//! A point belongs to the space when no closed face is nearer than the wall.
//! That distance is exact everywhere, so its contour is an even wall however
//! many faces meet at a corner, and it can neither fold nor crack. Contouring
//! offsets with tangent planes keeps the edges sharp, as in Zint and others,
//! "Feature-Preserving Offset Mesh Generation from Topology-Adapted Octrees"
//! (2023). Around an edge that points into the solid the wall is round.
use super::{
    contour::{Contour, Crossing, eigen},
    field::{Distance, Scratch, Value},
    grid::Grid,
    quadric, remesh,
    web::{Web, prev},
};
use crate::kernel::{
    check::{body::Body, tri},
    edges::CREASE,
    solid::{Bounds, Solid, SurfaceKind},
};
use glam::{DMat3, DVec3};
use rayon::prelude::*;
use std::{collections::BTreeSet, ops::ControlFlow};

/// How far a wall may be off, as a share of its thickness.
pub const EVEN: f64 = 0.08;
/// The share of that to aim for, since only some points are measured on the
/// way. A close look at the end decides.
const SPARE: f64 = 0.5;
/// Cells along the surface that one try may use.
const CELLS: f64 = 100_000.;
/// Cells for each wall at first. Fewer cannot follow the round about an edge.
const FINE: f64 = 1.;
/// How many points to measure on a triangle.
#[derive(Clone, Copy)]
struct Look {
    /// Along each side, at least.
    sides: f64,
    /// Across it, at least and at most.
    inside: (usize, usize),
}
const QUICK: Look = Look { sides: 3., inside: (3, 24) };
const CLOSE: Look = Look { sides: 12., inside: (12, 60) };
/// Cells along the longest side, for walls that are thick.
const LONG: f64 = 72.;

pub struct Space {
    /// With the surfaces of the solid around it. It reaches out of the solid
    /// through every open face.
    pub solid: Solid,
    /// The most that the wall is off anywhere.
    pub off: f64,
}

struct Walls<'a> {
    solid: &'a Solid,
    whole: Body,
    /// The closed faces, when some are open, and which triangles they are.
    closed: Option<(Body, Vec<u32>)>,
    wall: f64,
    poke: f64,
    /// Between the points where the wall is measured.
    step: f64,
}

/// Offer spaces to `keep`, from a coarse one to finer ones, until it breaks
/// off. None when there is no space, or none that is this even.
pub fn erode<T>(solid: &Solid, wall: f64, open: &[bool], mut keep: impl FnMut(Space) -> ControlFlow<T>) -> Option<T> {
    let bounds = solid.bounds()?;
    let least = (solid.area() / CELLS).sqrt().max(bounds.size().max_element() / 4000.);
    let mut cell = (wall / FINE).min(bounds.size().max_element() / LONG).max(least);
    let mut walls = Walls::new(solid, wall, open);
    loop {
        (walls.poke, walls.step) = ((2.5 * cell).min(0.8 * wall), 0.5 * cell);
        let reach = DVec3::splat(walls.poke);
        let around = Bounds { min: bounds.min - reach, max: bounds.max + reach };
        if let Some(ControlFlow::Break(kept)) = walls.space(around, cell).map(&mut keep) {
            return Some(kept);
        }
        if cell <= least {
            return None;
        }
        cell = (cell * 0.55).max(least);
    }
}

impl<'a> Walls<'a> {
    fn new(solid: &'a Solid, wall: f64, open: &[bool]) -> Self {
        let shut: Vec<u32> = (0..solid.triangles.len() as u32).filter(|&t| !open[solid.owner[t as usize] as usize]).collect();
        let closed = (shut.len() < solid.triangles.len()).then(|| {
            let part = Solid {
                points: solid.points.clone(),
                triangles: shut.iter().map(|&t| solid.triangles[t as usize]).collect(),
                owner: shut.iter().map(|&t| solid.owner[t as usize]).collect(),
                surfaces: solid.surfaces.clone(),
            };
            (Body::new(&part), shut)
        });
        Self { solid, whole: Body::new(solid), closed, wall, poke: 0., step: 0. }
    }
    /// Positive in the wall and outside. `hint` is a triangle of the closed
    /// faces that saves work.
    fn read(&self, p: DVec3, hint: &mut u32) -> Value {
        let (body, list) = self.closed.as_ref().map_or((&self.whole, None), |c| (&c.0, Some(&c.1)));
        let known = |t: u32| p.distance(tri::closest(p, body.corners(t)).0) * (1. + 1e-9) + 1e-12;
        let limit = if (*hint as usize) < body.triangles.len() { known(*hint) } else { f64::INFINITY };
        let near = body.nearest(p, limit);
        let mut value = Value { distance: f64::NEG_INFINITY, normal: DVec3::Y, item: 0, triangle: 0 };
        if let Some(n) = near {
            *hint = n.triangle;
            let face = body.normals[n.triangle as usize];
            let (d, own) = (n.signed.abs(), list.map_or(n.triangle, |l| l[n.triangle as usize]));
            // Without open faces the side of the solid is known already.
            let away = if list.is_none() && n.signed > 0. { p - n.point } else { n.point - p };
            let distance = if list.is_none() { self.wall + n.signed } else { self.wall - d };
            value = Value { distance, normal: if d < 1e-9 { face } else { away / d }, item: 0, triangle: own };
        }
        if list.is_some()
            && let Some(n) = self.whole.nearest(p, near.map_or(f64::INFINITY, |n| n.signed.abs() * (1. + 1e-9) + 1e-12))
            && n.signed - self.poke > value.distance
        {
            let normal = ((p - n.point) * n.signed.signum()).normalize_or(self.whole.normals[n.triangle as usize]);
            value = Value { distance: n.signed - self.poke, normal, item: 1, triangle: n.triangle };
        }
        value
    }
    /// The plane that the space has at a crossing. Off the middle of a face it
    /// is the face's own, moved.
    fn plane(&self, c: &Crossing) -> (DVec3, f64) {
        let t = c.value.triangle as usize;
        let face = self.whole.normals[t];
        if c.value.normal.dot(face) > 1. - 1e-9 {
            let by = if c.value.item == 0 { -self.wall } else { self.poke };
            return (face, face.dot(self.solid.corners(t)[0]) + by);
        }
        (c.value.normal, c.value.normal.dot(c.point) - c.value.distance)
    }
    /// Where those planes meet, or the middle of them where they do not.
    fn place(&self, ring: &[Crossing], low: DVec3, cell: f64) -> DVec3 {
        let middle = ring.iter().map(|c| c.point).sum::<DVec3>() / ring.len().max(1) as f64;
        let (mut m, mut r) = (DMat3::ZERO, DVec3::ZERO);
        for (n, d) in ring.iter().map(|c| self.plane(c)) {
            m += DMat3::from_cols(n * n.x, n * n.y, n * n.z);
            r += n * (d - n.dot(middle));
        }
        let (values, axes) = eigen(m);
        let most = values.max_element();
        let step: DVec3 = (0..3).filter(|&k| values[k] > 0.02 * most).map(|k| axes.col(k) * (axes.col(k).dot(r) / values[k])).sum();
        let best = middle + step;
        // An edge that only grazes a cell dips into the next one, and so does
        // the point.
        let (low, high) = (low - 0.5 * cell, low + 1.5 * cell);
        if best.cmpge(low).all() && best.cmple(high).all() {
            return best;
        }
        middle + inside(m + DMat3::from_diagonal(DVec3::splat(0.002 * most)), r, low - middle, high - middle)
    }

    fn space(&self, bounds: Bounds, cell: f64) -> Option<Space> {
        let grid = Grid::new(self, bounds, cell);
        let (points, triangles) = Contour::new(self, &grid).mesh_by(|ring, low| self.place(ring, low, cell));
        let mut web = Web::new(points, triangles)?;
        self.mend(&mut web, QUICK);
        let most = EVEN * SPARE * self.wall;
        if web.len() == 0 || self.off(&web, QUICK) > EVEN * self.wall {
            return None;
        }
        let owner = self.owners(&web);
        remesh::hold(&mut web, CREASE, |a, b| owner[a as usize] != owner[b as usize]);
        // Fewer triangles for as long as the wall stays even. The first steps
        // are too small to need a look each. They hurt in a few places, and
        // those are mended.
        let (mut uneven, mut share) = (self.uneven(&web, most), 3.);
        while share > 1.4 {
            let mut next = web.clone();
            quadric::simplify(&mut next, (web.len() as f64 / share) as usize);
            self.mend(&mut next, QUICK);
            let now = self.uneven(&next, most);
            if now > uneven || next.len() as f64 > web.len() as f64 / 1.3 {
                share *= 0.7;
            } else {
                (web, uneven) = (next, now);
            }
        }
        let mut hints = vec![u32::MAX; web.triangles.len()];
        quadric::simplify_where(&mut web, 0, |t, corners| self.strays_to(most, corners, &mut hints[t as usize], QUICK) <= most);
        let off = self.off(&web, CLOSE);
        if off > EVEN * self.wall {
            return None;
        }
        let owner = self.owners(&web);
        let owner = (0..web.triangles.len()).filter(|&t| web.is_live(t as u32)).map(|t| owner[t]).collect();
        let (points, triangles) = web.finish();
        let mut surfaces = self.solid.surfaces.clone();
        surfaces.iter_mut().filter(|s| s.kind != SurfaceKind::Flat).for_each(|s| s.kind = SurfaceKind::Free);
        let mut out = Solid { points, triangles, owner, surfaces };
        // What is smaller than a few cells is no space, only a gap in the grid.
        let speck: Vec<u32> = out
            .shells()
            .into_iter()
            .filter(|s| {
                let six = |&t: &u32| {
                    let [a, b, c] = out.corners(t as usize).map(|p| p - bounds.min);
                    a.dot(b.cross(c))
                };
                (s.iter().map(six).sum::<f64>() / 6.).abs() < (2. * cell).powi(3)
            })
            .flatten()
            .collect();
        if !speck.is_empty() {
            let mut gone = vec![false; out.triangles.len()];
            speck.into_iter().for_each(|t| gone[t as usize] = true);
            out.retain(|t, _| !gone[t]);
        }
        (!out.is_empty()).then_some(Space { solid: out, off })
    }
    /// Divide the triangles where the wall is uneven, and put the new corners
    /// where it is not. A grid that is fine enough for the worst spot would be
    /// so everywhere. Where faces meet at a needle's point a few triangles can
    /// make ever more of them, so the best state on the way is kept.
    fn mend(&self, web: &mut Web, look_at: Look) {
        let most = EVEN * SPARE * self.wall;
        let mut best: Option<(usize, Web)> = None;
        let mut look: Vec<u32> = (0..web.triangles.len() as u32).collect();
        for _ in 0..24 {
            let one = |hint: &mut u32, &t: &u32| web.is_live(t) && self.strays_to(most, web.triangles[t as usize].map(|v| web.point(v)), hint, look_at) > most;
            let bad: Vec<bool> = look.par_iter().with_min_len(256).map_init(|| u32::MAX, one).collect();
            let bad: Vec<u32> = look.iter().zip(bad).filter(|b| b.1).map(|b| *b.0).collect();
            if bad.is_empty() {
                return;
            }
            // The first rounds move corners, and that can uncover more.
            match &best {
                Some((least, _)) if bad.len() > 2 * least + 20 => break,
                Some((least, _)) if bad.len() >= *least => {}
                _ => best = Some((bad.len(), web.clone())),
            }
            let mut next: BTreeSet<u32> = bad.iter().copied().collect();
            let corners: BTreeSet<u32> = bad.iter().flat_map(|&t| web.triangles[t as usize]).collect();
            let mut moved: BTreeSet<u32> = BTreeSet::new();
            for v in corners {
                if self.settle(web, v) > most * 0.5 {
                    moved.insert(v);
                    next.extend(web.around(v).map(|h| h / 3));
                }
            }
            let mut cut: BTreeSet<u32> = BTreeSet::new();
            for t in bad {
                // New corners wait until the old ones are where they belong.
                let waits = web.triangles[t as usize].iter().any(|v| moved.contains(v));
                if cut.contains(&t) || waits {
                    continue;
                }
                // The side that strays most crosses a ridge. A corner on the
                // ridge beside a side that is even would only fold it over.
                let ends = |h: u32| (web.point(web.from(h)), web.point(web.to(h)));
                let astray = |h: u32| self.along(ends(h).0, ends(h).1);
                let sides = [3 * t, 3 * t + 1, 3 * t + 2].map(|h| (astray(h), web.length(h), h));
                let crossing = sides.iter().any(|s| s.0 > most * 0.5);
                let by = |s: &(f64, f64, u32)| if crossing { s.0 } else { s.1 };
                let Some(&(_, _, h)) = sides.iter().max_by(|a, b| by(a).total_cmp(&by(b))) else { continue };
                let (p, q) = ends(h);
                let ridge = if crossing { self.ridge(p, q) } else { None };
                // A ridge that runs through a corner is there already. One more
                // corner in the same place would only make a flap.
                if ridge.is_some_and(|at| at.distance(p).min(at.distance(q)) < 0.02 * p.distance(q)) {
                    continue;
                }
                let ridge = ridge.filter(|&at| lies_flat(web, h, at));
                let v = web.split(h, ridge.unwrap_or((p + q) * 0.5));
                if ridge.is_none() {
                    self.settle(web, v);
                }
                let around: Vec<u32> = web.around(v).map(|h| h / 3).collect();
                cut.extend(&around);
                next.extend(around);
            }
            look = next.into_iter().collect();
        }
        if let Some((_, kept)) = best {
            *web = kept;
        }
    }
    /// The most that the wall is off on a line.
    fn along(&self, p: DVec3, q: DVec3) -> f64 {
        let mut hint = u32::MAX;
        (1..8).map(|i| self.read(p.lerp(q, i as f64 / 8.), &mut hint).distance.abs()).fold(0., f64::max)
    }
    /// Where the moved faces under both points meet, close to the middle. The
    /// nearest place on one of them would leave the ridge cut off.
    fn ridge(&self, mut p: DVec3, mut q: DVec3) -> Option<DVec3> {
        let (start, long) = ((p + q) * 0.5, p.distance(q));
        let plane = |point: DVec3| self.plane(&Crossing { point, value: self.read(point, &mut u32::MAX.clone()) });
        // One step is exact between flat faces. Round ones need a few, each
        // from closer by.
        for _ in 0..6 {
            let ((n, d), (m, e), middle) = (plane(p), plane(q), (p + q) * 0.5);
            let both = n.dot(m);
            if both > 0.98 || both < -0.99 {
                return None;
            }
            let (d, e) = (d - n.dot(middle), e - m.dot(middle));
            let at = middle + (n * (d - both * e) + m * (e - both * d)) / (1. - both * both);
            if at.distance(start) > long {
                return None;
            }
            if self.read(at, &mut u32::MAX.clone()).distance.abs() < 0.005 * self.wall {
                return Some(at);
            }
            (p, q) = (at.lerp(p, 0.3), at.lerp(q, 0.3));
        }
        None
    }
    /// Move a corner to where the wall is even, or as far as it can go without
    /// turning a face over. Tells how far off it was, or 0 if it stayed.
    fn settle(&self, web: &mut Web, v: u32) -> f64 {
        let (old, mut hint) = (web.point(v), u32::MAX);
        let was = self.read(old, &mut hint).distance.abs();
        let mut to = old;
        for _ in 0..4 {
            let value = self.read(to, &mut hint);
            to -= value.normal * value.distance;
        }
        for share in [1., 0.5, 0.25] {
            let p = old.lerp(to, share);
            if self.read(p, &mut hint).distance.abs() < was && shift(web, v, p) {
                return was;
            }
        }
        0.
    }
    /// How many triangles are off by more than `most`.
    fn uneven(&self, web: &Web, most: f64) -> usize {
        let one = |hint: &mut u32, t: u32| {
            web.is_live(t) && self.strays_to(most, web.triangles[t as usize].map(|v| web.point(v)), hint, QUICK) > most
        };
        (0..web.triangles.len() as u32).into_par_iter().with_min_len(256).map_init(|| u32::MAX, one).filter(|&b| b).count()
    }
    /// The most that the wall is off, over points on every triangle.
    fn off(&self, web: &Web, look_at: Look) -> f64 {
        let one = |hint: &mut u32, t: u32| {
            if !web.is_live(t) {
                return 0.;
            }
            self.strays(web.triangles[t as usize].map(|v| web.point(v)), hint, look_at)
        };
        (0..web.triangles.len() as u32).into_par_iter().with_min_len(256).map_init(|| u32::MAX, one).reduce(|| 0., f64::max)
    }
    /// Further outside the solid the shape of the space is of no account.
    fn within(&self, p: DVec3, off: f64) -> bool {
        off <= EVEN * SPARE * self.wall * 0.5 || self.closed.is_none() || self.whole.nearest(p, f64::INFINITY).is_some_and(|n| n.signed < 0.4 * self.poke)
    }
    /// The same over one triangle.
    fn strays(&self, corners: [DVec3; 3], hint: &mut u32, look_at: Look) -> f64 {
        self.strays_to(f64::INFINITY, corners, hint, look_at)
    }
    /// The same, but any number over `enough` will do.
    fn strays_to(&self, enough: f64, [a, b, c]: [DVec3; 3], hint: &mut u32, look_at: Look) -> f64 {
        let mut worst = 0f64;
        let mut look = |p: DVec3| {
            let value = self.read(p, hint);
            let off = value.distance.abs();
            if value.item == 0 && off > worst && self.within(p, off) {
                worst = off;
            }
            worst
        };
        // Close enough along the sides to find every bump that the grid found.
        // A bump in the middle has a corner on it, or it would be flat.
        let steps = |x: f64| (x / self.step).ceil().clamp(look_at.sides, 400.) as usize;
        for (p, q) in [(a, b), (b, c), (c, a)] {
            let n = steps(p.distance(q));
            for i in 0..n {
                let so_far = look(p.lerp(q, i as f64 / n as f64));
                if so_far > enough {
                    return so_far;
                }
            }
        }
        let n = steps(a.distance(b).max(b.distance(c)).max(c.distance(a))).clamp(look_at.inside.0, look_at.inside.1);
        for i in 1..n {
            for j in 1..n - i {
                look(a + (b - a) * (i as f64 / n as f64) + (c - a) * (j as f64 / n as f64));
            }
        }
        worst
    }
    fn owners(&self, web: &Web) -> Vec<u32> {
        let one = |hint: &mut u32, t: u32| {
            if !web.is_live(t) {
                return 0;
            }
            let middle = web.triangles[t as usize].map(|v| web.point(v)).into_iter().sum::<DVec3>() / 3.;
            self.solid.owner[self.read(middle, hint).triangle as usize]
        };
        (0..web.triangles.len() as u32).into_par_iter().with_min_len(256).map_init(|| u32::MAX, one).collect()
    }
}
/// Can this side get a corner here without turning a face over?
fn lies_flat(web: &Web, h: u32, at: DVec3) -> bool {
    [h, web.twin(h)].into_iter().all(|h| {
        let (a, b, c) = (web.point(web.from(h)), web.point(web.to(h)), web.point(web.from(prev(h))));
        let n = web.cross(h / 3);
        (at - a).cross(c - a).dot(n) > 0. && (b - at).cross(c - at).dot(n) > 0.
    })
}
/// Move a corner unless that turns one of its faces over.
fn shift(web: &mut Web, v: u32, to: DVec3) -> bool {
    let faces: Vec<(u32, DVec3)> = web.around(v).map(|h| (h / 3, web.cross(h / 3))).collect();
    let old = std::mem::replace(&mut web.points[v as usize], to);
    let turns = faces.iter().any(|&(t, n)| web.cross(t).dot(n) < 0.);
    if turns {
        web.points[v as usize] = old;
    }
    !turns
}
/// The point of a box with the least `x.m.x - 2 r.x`. Moving the best point of
/// all into the box one axis at a time would take it off the edge it lies on.
/// The best one in the box is free along some axes and at an end of the rest.
fn inside(m: DMat3, r: DVec3, low: DVec3, high: DVec3) -> DVec3 {
    let mut best = (f64::INFINITY, (low + high) * 0.5);
    for ends in 0..27 {
        let (mut a, mut b) = (m, r);
        for k in 0..3 {
            let end = match ends / 3usize.pow(k as u32) % 3 {
                0 => continue,
                1 => low[k],
                _ => high[k],
            };
            b -= a.col(k) * end;
            b[k] = end;
            *a.col_mut(k) = DVec3::ZERO;
            (0..3).for_each(|c| a.col_mut(c)[k] = 0.);
            a.col_mut(k)[k] = 1.;
        }
        let x = a.inverse() * b;
        let slack = 1e-9 * (high - low);
        if x.is_finite() && x.cmpge(low - slack).all() && x.cmple(high + slack).all() {
            let cost = x.dot(m * x) - 2. * r.dot(x);
            if cost < best.0 {
                best = (cost, x);
            }
        }
    }
    best.1.clamp(low, high)
}
impl Distance for Walls<'_> {
    fn at(&self, p: DVec3, _: &[u32], scratch: &mut Scratch) -> Value {
        self.read(p, scratch.hint())
    }
    fn relevant(&self, p: DVec3, reach: f64, items: &[(u32, u32)]) -> Option<Vec<(u32, u32)>> {
        let mut hint = items.first()?.1;
        (self.read(p, &mut hint).distance.abs() <= reach * 1.001).then(|| vec![(0, hint)])
    }
    fn everything(&self) -> Vec<u32> {
        vec![0]
    }
}
