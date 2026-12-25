//! Cut a mesh into charts and lay each one flat.
//!
//! A chart grows from one facet by unfolding its neighbours across the edges
//! they share, so anything that can be unrolled, such as a cylinder, a cone or
//! a folded strip, keeps its exact size and closes with one seam. A facet that
//! no longer fits with bounded stretch starts another chart. Growing nearest
//! first from the side that faces the viewer leaves the seam at the back.
//! Surfaces that cannot be unrolled this way go to `bend`.
use super::{
    CREASE, Shape, SurfaceKind,
    bend::{Skin, lay, patches},
    facets::{Facet, facets, mates},
};
use glam::{DVec2, DVec3};
use rayon::prelude::*;
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BinaryHeap, HashMap},
};

const NONE: u32 = u32::MAX;
/// Neighbours in one curved surface that meet more sharply stay apart.
const FOLD: f64 = 1.40; // 80 degrees
/// A bevel stays with its neighbour up to this angle between facets.
const BEVEL: f64 = 1.09;
/// How far a triangle may be squeezed or drawn out. Materials are worked out
/// in three dimensions, so stretch costs a little sharpness and nothing else.
pub const STRETCH: f64 = 1.45;
/// Seams are least seen from here.
pub const VIEW: DVec3 = DVec3::new(0.28, 0.6, -0.75);

#[derive(Clone, Debug, Default)]
pub struct Chart {
    /// Triangles of the mesh.
    pub triangles: Vec<u32>,
    /// The corners of each triangle in metres, counter-clockwise.
    pub uv: Vec<[DVec2; 3]>,
    /// Sides that no other triangle of the chart shares.
    pub outline: Vec<[DVec2; 2]>,
}

impl Chart {
    /// Turn a chart so that its smallest box is upright, and scale it.
    pub fn settle(&mut self, weight: f64) {
        let hull = hull(self.outline.iter().map(|s| s[0]).collect());
        let mut best = (f64::INFINITY, DVec2::X);
        for k in 0..hull.len() {
            let Some(x) = (hull[(k + 1) % hull.len()] - hull[k]).try_normalize() else { continue };
            let (mut lo, mut hi) = (DVec2::INFINITY, DVec2::NEG_INFINITY);
            for &p in &hull {
                let q = DVec2::new(x.dot(p), x.perp_dot(p));
                (lo, hi) = (lo.min(q), hi.max(q));
            }
            let size = hi - lo;
            if size.x * size.y < best.0 * (1. - 1e-9) {
                best = (size.x * size.y, x);
            }
        }
        let x = best.1;
        let turn = |p: &mut DVec2| *p = DVec2::new(x.dot(*p), x.perp_dot(*p)) * weight;
        self.uv.iter_mut().flatten().for_each(turn);
        self.outline.iter_mut().flatten().for_each(turn);
        let lo = self.outline.iter().flatten().fold(DVec2::INFINITY, |m, &p| m.min(p));
        self.uv.iter_mut().flatten().chain(self.outline.iter_mut().flatten()).for_each(|p| *p -= lo);
    }
}
/// Counter-clockwise convex hull (Andrew, 1979).
fn hull(mut points: Vec<DVec2>) -> Vec<DVec2> {
    points.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    points.dedup();
    if points.len() < 3 {
        return points;
    }
    let mut out: Vec<DVec2> = vec![];
    for pass in 0..2 {
        let start = out.len();
        for k in 0..points.len() {
            let p = points[if pass == 0 { k } else { points.len() - 1 - k }];
            while out.len() >= start + 2 && (out[out.len() - 1] - out[out.len() - 2]).perp_dot(p - out[out.len() - 2]) <= 0. {
                out.pop();
            }
            out.push(p);
        }
        out.pop();
    }
    out
}

struct Plan<'a> {
    solid: Shape<'a>,
    mates: Vec<u32>,
    of: Vec<u32>,
    facets: Vec<Facet>,
    /// Triangles by facet.
    members: Vec<Vec<u32>>,
    /// For each bevel facet, the way across its strip: from one of the two
    /// faces it joins to the other.
    across: Vec<f64>,
}
/// A facet laid out in its chart.
struct Laid {
    /// Its corners as (point, position).
    corners: Vec<(u32, DVec2)>,
    /// For a bevel, how far it is from the face it rounds.
    off: f64,
}
impl Laid {
    fn at(&self, point: u32) -> Option<DVec2> {
        self.corners.iter().find(|c| c.0 == point).map(|c| c.1)
    }
}
struct Next {
    cost: f64,
    facet: u32,
    /// The half edge of `facet` that joins it to the chart.
    via: u32,
}
impl PartialEq for Next {
    fn eq(&self, o: &Self) -> bool {
        self.cmp(o) == Ordering::Equal
    }
}
impl Eq for Next {}
impl PartialOrd for Next {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Next {
    fn cmp(&self, o: &Self) -> Ordering {
        // The heap gives its greatest, and the nearest should come first.
        o.cost.total_cmp(&self.cost).then(o.facet.cmp(&self.facet)).then(o.via.cmp(&self.via))
    }
}

/// `take` says which surfaces get texture. No curved chart grows longer than
/// `limit` metres.
pub fn charts(solid: Shape, take: &dyn Fn(u32) -> bool, limit: f64) -> Vec<Chart> {
    let mates = mates(solid);
    let (of, facets) = facets(solid, &mates);
    let mut members = vec![vec![]; facets.len()];
    for (t, &f) in of.iter().enumerate() {
        members[f as usize].push(t as u32);
    }
    let mut plan = Plan { solid, mates, of, facets, members, across: vec![] };
    plan.across = plan.strips();
    let kind = |f: usize| solid.kinds[plan.facets[f].surface as usize];
    let mut sizes = vec![0.; solid.kinds.len()];
    for f in &plan.facets {
        sizes[f.surface as usize] += f.area;
    }
    let view = VIEW.normalize();
    // Whole surfaces from large to small. Bevels come last, because most of
    // them have joined a neighbour by then.
    let mut seeds: Vec<u32> = (0..plan.facets.len() as u32).filter(|&f| take(plan.facets[f as usize].surface)).collect();
    let rank = |f: u32| {
        let x = &plan.facets[f as usize];
        let flat = kind(f as usize) == SurfaceKind::Flat;
        let near = if flat { x.area } else { x.normal.dot(view) };
        (kind(f as usize) == SurfaceKind::Bevel, -sizes[x.surface as usize], x.surface, -near)
    };
    seeds.sort_by(|&a, &b| {
        let (a, b, i, j) = (rank(a), rank(b), a, b);
        a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)).then(a.3.total_cmp(&b.3)).then(i.cmp(&j))
    });
    let mut done: Vec<bool> = plan.facets.iter().map(|f| !take(f.surface)).collect();
    let skin = Skin { solid, mates: &plan.mates };
    let mut out = vec![];
    for seed in seeds {
        if done[seed as usize] {
            continue;
        }
        let surface = plan.facets[seed as usize].surface;
        if kind(seed as usize) == SurfaceKind::Free {
            let list = plan.island(seed, &done);
            let triangles: Vec<u32> = list.iter().flat_map(|&f| plan.members[f as usize].iter().copied()).collect();
            list.iter().for_each(|&f| done[f as usize] = true);
            let laid: Vec<Vec<Chart>> = patches(&skin, &triangles).into_par_iter().map(|p| lay(&skin, p, limit)).collect();
            out.extend(laid.into_iter().flatten());
            continue;
        }
        let whole = plan.island(seed, &done);
        let area = |list: &[u32]| list.iter().map(|&f| plan.facets[f as usize].area).sum::<f64>();
        let (chart, taken) = plan.grow(seed, &mut done, limit);
        let own: Vec<u32> = taken.iter().copied().filter(|&f| plan.facets[f as usize].surface == surface).collect();
        if area(&own) >= area(&whole) * 0.999 {
            out.push(chart);
            continue;
        }
        taken.iter().for_each(|&f| done[f as usize] = false);
        whole.iter().for_each(|&f| done[f as usize] = true);
        let triangles = whole.iter().flat_map(|&f| plan.members[f as usize].iter().copied()).collect();
        out.extend(lay(&skin, triangles, limit));
    }
    out
}

impl Plan<'_> {
    /// The facet's corners in its own plane, counter-clockwise.
    fn flat(&self, f: u32) -> Vec<(u32, DVec2)> {
        let facet = &self.facets[f as usize];
        let (u, v) = facet.normal.any_orthonormal_pair();
        let (u, v) = if u.cross(v).dot(facet.normal) < 0. { (v, u) } else { (u, v) };
        let mut list: Vec<u32> =
            self.members[f as usize].iter().flat_map(|&t| self.solid.triangles[t as usize]).collect();
        list.sort_unstable();
        list.dedup();
        let at = |i: u32| self.solid.points[i as usize] - facet.center;
        list.into_iter().map(|i| (i, DVec2::new(at(i).dot(u), at(i).dot(v)))).collect()
    }
    fn joins(&self, f: u32, g: u32, seed: SurfaceKind) -> bool {
        let (a, b) = (&self.facets[f as usize], &self.facets[g as usize]);
        let kind = |s: u32| self.solid.kinds[s as usize];
        let angle = libm::atan2(a.normal.cross(b.normal).length(), a.normal.dot(b.normal));
        if a.surface == b.surface {
            return match kind(a.surface) {
                SurfaceKind::Free => angle < CREASE,
                _ => angle < FOLD,
            };
        }
        // A bevel goes with the face it rounds, never on into the next one.
        kind(b.surface) == SurfaceKind::Bevel && angle < BEVEL && (seed != SurfaceKind::Free || angle < CREASE)
    }
    fn bevel(&self, f: u32) -> bool {
        self.solid.kinds[self.facets[f as usize].surface as usize] == SurfaceKind::Bevel
    }
    /// From the middle of one bevel facet, over a half edge of it, to the
    /// middle of the next. A face counts from its edge.
    fn step(&self, h: u32) -> f64 {
        let [a, b] = self.ends(h).map(|i| self.solid.points[i as usize]);
        let to = |f: u32| {
            let p = self.facets[f as usize].center;
            let t = ((p - a).dot(b - a) / a.distance_squared(b).max(1e-18)).clamp(0., 1.);
            if self.bevel(f) { p.distance(a.lerp(b, t)) } else { 0. }
        };
        to(self.of[h as usize / 3]) + to(self.of[self.mates[h as usize] as usize / 3])
    }
    fn strips(&self) -> Vec<f64> {
        // The two nearest faces of every bevel facet.
        let mut near: Vec<[(f64, u32); 2]> = vec![[(f64::INFINITY, NONE); 2]; self.facets.len()];
        let mut heap: BinaryHeap<(std::cmp::Reverse<u64>, u32, u32)> = BinaryHeap::new();
        let whole = |d: f64| std::cmp::Reverse((d * 1e9) as u64);
        for (h, &m) in self.mates.iter().enumerate() {
            let f = self.of[h / 3];
            if m != NONE && self.bevel(f) && !self.bevel(self.of[m as usize / 3]) {
                heap.push((whole(self.step(h as u32)), f, self.facets[self.of[m as usize / 3] as usize].surface));
            }
        }
        while let Some((std::cmp::Reverse(d), f, label)) = heap.pop() {
            let slot = &mut near[f as usize];
            if slot[1].1 != NONE || slot[0].1 == label {
                continue;
            }
            slot[usize::from(slot[0].1 != NONE)] = (d as f64 * 1e-9, label);
            for &t in &self.members[f as usize] {
                for h in t * 3..t * 3 + 3 {
                    let m = self.mates[h as usize];
                    if m != NONE && self.of[m as usize / 3] != f && self.bevel(self.of[m as usize / 3]) {
                        heap.push((whole(d as f64 * 1e-9 + self.step(h)), self.of[m as usize / 3], label));
                    }
                }
            }
        }
        near.into_iter().map(|[a, b]| if b.1 == NONE { f64::INFINITY } else { a.0 + b.0 }).collect()
    }
    /// Facets of one surface that hang together and still need a place.
    fn island(&self, seed: u32, done: &[bool]) -> Vec<u32> {
        let mut list = vec![seed];
        let mut seen: std::collections::HashSet<u32> = [seed].into();
        let mut i = 0;
        while i < list.len() {
            for &t in &self.members[list[i] as usize] {
                for h in t * 3..t * 3 + 3 {
                    let mate = self.mates[h as usize];
                    if mate == NONE {
                        continue;
                    }
                    let g = self.of[mate as usize / 3];
                    let same = self.facets[g as usize].surface == self.facets[seed as usize].surface;
                    if same && !done[g as usize] && seen.insert(g) {
                        list.push(g);
                    }
                }
            }
            i += 1;
        }
        list
    }
    fn grow(&self, seed: u32, done: &mut [bool], limit: f64) -> (Chart, Vec<u32>) {
        let start = self.solid.kinds[self.facets[seed as usize].surface as usize];
        let mut laid: HashMap<u32, Laid> = HashMap::new();
        let mut order = vec![];
        let mut cover = Cover::default();
        let mut heap = BinaryHeap::new();
        let (mut lo, mut hi) = (DVec2::ZERO, DVec2::ZERO);
        let first = Laid { corners: self.flat(seed), off: 0. };
        self.enter(seed, first, &mut laid, &mut order, &mut cover);
        done[seed as usize] = true;
        for &(_, p) in &laid[&seed].corners {
            (lo, hi) = (lo.min(p), hi.max(p));
        }
        self.reach(seed, DVec2::ZERO, start, done, &mut heap);
        while let Some(Next { facet, via, .. }) = heap.pop() {
            if done[facet as usize] {
                continue;
            }
            let Some(mut new) = self.unfold(facet, via, &laid, &cover) else { continue };
            if start != SurfaceKind::Bevel && self.bevel(facet) {
                // A strip belongs to the faces beside it. Without this rule a
                // chart would run on along every bevel it touches.
                let from = self.of[self.mates[via as usize] as usize / 3];
                new.off = laid[&from].off + self.step(via);
                if new.off > self.across[facet as usize] * 1.05 + 1e-9 {
                    continue;
                }
            }
            let middle = new.corners.iter().map(|c| c.1).sum::<DVec2>() / new.corners.len() as f64;
            let (a, b) = new.corners.iter().fold((lo, hi), |(a, b), c| (a.min(c.1), b.max(c.1)));
            if (b - a).max_element() > limit && (b - a).max_element() > (hi - lo).max_element() + 1e-9 {
                continue;
            }
            (lo, hi) = (a, b);
            done[facet as usize] = true;
            self.enter(facet, new, &mut laid, &mut order, &mut cover);
            self.reach(facet, middle, start, done, &mut heap);
        }
        (self.finish(&order, &laid), order)
    }
    fn enter(&self, f: u32, new: Laid, laid: &mut HashMap<u32, Laid>, order: &mut Vec<u32>, cover: &mut Cover) {
        for &t in &self.members[f as usize] {
            if let Some(c) = self.corners(t, &new) {
                cover.add(c);
            }
        }
        laid.insert(f, new);
        order.push(f);
    }
    fn corners(&self, t: u32, laid: &Laid) -> Option<[DVec2; 3]> {
        let [a, b, c] = self.solid.triangles[t as usize].map(|i| laid.at(i));
        Some([a?, b?, c?])
    }
    fn reach(&self, f: u32, middle: DVec2, start: SurfaceKind, done: &[bool], heap: &mut BinaryHeap<Next>) {
        for &t in &self.members[f as usize] {
            for h in t * 3..t * 3 + 3 {
                let mate = self.mates[h as usize];
                if mate == NONE {
                    continue;
                }
                let g = self.of[mate as usize / 3];
                if g == f || done[g as usize] || !self.joins(f, g, start) {
                    continue;
                }
                let step = self.facets[f as usize].center.distance(self.facets[g as usize].center);
                heap.push(Next { cost: middle.length() + step, facet: g, via: mate });
            }
        }
    }
    /// Place a facet beside the ones already there. When it meets the far end
    /// of its own chart, as the last strip of a tube does, only the edge it
    /// came by counts and the other side becomes the seam.
    fn unfold(&self, f: u32, via: u32, laid: &HashMap<u32, Laid>, cover: &Cover) -> Option<Laid> {
        let flat = self.flat(f);
        let mut known: Vec<(u32, DVec2)> = vec![];
        for &t in &self.members[f as usize] {
            for h in t * 3..t * 3 + 3 {
                let mate = self.mates[h as usize];
                let Some(other) = (mate != NONE).then(|| laid.get(&self.of[mate as usize / 3])).flatten() else { continue };
                for i in self.ends(h) {
                    if let Some(p) = other.at(i) {
                        known.push((i, p));
                    }
                }
            }
        }
        known.sort_by_key(|k| k.0);
        let size = self.facets[f as usize].area.sqrt();
        let torn = known.windows(2).any(|w| w[0].0 == w[1].0 && w[0].1.distance(w[1].1) > size * 0.5);
        known.dedup_by_key(|k| k.0);
        if !torn && let Some(new) = self.fit(f, &flat, &known, cover) {
            return Some(new);
        }
        let from = &laid[&self.of[self.mates[via as usize] as usize / 3]];
        let edge: Vec<_> = self.ends(via).iter().filter_map(|&i| Some((i, from.at(i)?))).collect();
        let alone = self.fit(f, &flat, &edge, cover)?;
        // A tear must be a real seam, not a crack between close neighbours.
        let gap = known.iter().filter_map(|k| Some(alone.at(k.0)?.distance(k.1))).fold(0., f64::max);
        (gap > size * 1.5).then_some(alone)
    }
    fn ends(&self, h: u32) -> [u32; 2] {
        let t = self.solid.triangles[h as usize / 3];
        [t[h as usize % 3], t[(h as usize % 3 + 1) % 3]]
    }
    /// Move the flat facet onto its known corners. None when that stretches,
    /// flips or covers something.
    fn fit(&self, f: u32, flat: &[(u32, DVec2)], known: &[(u32, DVec2)], cover: &Cover) -> Option<Laid> {
        if known.len() < 2 {
            return None;
        }
        let own = |i: u32| flat.iter().find(|c| c.0 == i).map_or(DVec2::ZERO, |c| c.1);
        let n = known.len() as f64;
        let from = known.iter().map(|k| own(k.0)).sum::<DVec2>() / n;
        let to = known.iter().map(|k| k.1).sum::<DVec2>() / n;
        let (mut dot, mut cross) = (0., 0.);
        for k in known {
            let (a, b) = (own(k.0) - from, k.1 - to);
            dot += a.dot(b);
            cross += a.perp_dot(b);
        }
        let turn = DVec2::new(dot, cross).try_normalize()?;
        let corners = flat
            .iter()
            .map(|&(i, p)| {
                let fixed = known.iter().find(|k| k.0 == i).map(|k| k.1);
                (i, fixed.unwrap_or_else(|| turn.rotate(p - from) + to))
            })
            .collect();
        let new = Laid { corners, off: 0. };
        for &t in &self.members[f as usize] {
            let placed = self.corners(t, &new)?;
            let plain = self.solid.triangles[t as usize].map(own);
            if !gentle(plain, placed) || cover.hits(placed) {
                return None;
            }
        }
        Some(new)
    }
    fn finish(&self, order: &[u32], laid: &HashMap<u32, Laid>) -> Chart {
        let mut out = Chart::default();
        for f in order {
            for &t in &self.members[*f as usize] {
                let Some(uv) = self.corners(t, &laid[f]) else { continue };
                for k in 0..3 {
                    let mate = self.mates[t as usize * 3 + k];
                    let shared = mate != NONE && {
                        let g = self.of[mate as usize / 3];
                        g == *f
                            || laid.get(&g).is_some_and(|l| {
                                let [a, b] = self.ends((t as usize * 3 + k) as u32).map(|i| l.at(i));
                                a.is_some_and(|a| a.distance(uv[k]) < 1e-9)
                                    && b.is_some_and(|b| b.distance(uv[(k + 1) % 3]) < 1e-9)
                            })
                    };
                    if !shared {
                        out.outline.push([uv[k], uv[(k + 1) % 3]]);
                    }
                }
                out.triangles.push(t);
                out.uv.push(uv);
            }
        }
        out
    }
}

/// Whether a triangle keeps its winding and stays within the allowed stretch.
fn gentle(from: [DVec2; 3], to: [DVec2; 3]) -> bool {
    stretch(from, to).is_none_or(|s| s < STRETCH)
}
/// How much longer or shorter the most changed line of a triangle gets, 1 for
/// none. Endless when it turns over. None for one too thin to have a shape,
/// whose neighbours decide.
pub fn stretch(from: [DVec2; 3], to: [DVec2; 3]) -> Option<f64> {
    let (a, b) = (from[1] - from[0], from[2] - from[0]);
    let (c, d) = (to[1] - to[0], to[2] - to[0]);
    let area = a.perp_dot(b);
    let longest = a.length_squared().max(b.length_squared()).max((a - b).length_squared());
    if area <= longest * 1e-7 {
        return None;
    }
    // Columns of the matrix that takes the flat triangle to the placed one.
    let x = (c * b.y - d * a.y) / area;
    let y = (d * a.x - c * b.x) / area;
    let det = x.perp_dot(y);
    let sum = x.length_squared() + y.length_squared();
    let most = ((sum + (sum * sum - 4. * det * det).max(0.).sqrt()) * 0.5).sqrt();
    Some(if det > 0. { most.max(most / det) } else { f64::INFINITY })
}

/// Triangles already placed, to keep a chart from covering itself. A plate
/// full of holes mixes triangles of very different sizes, so there is a grid
/// for every size.
#[derive(Default)]
pub struct Cover {
    list: Vec<[DVec2; 3]>,
    grids: BTreeMap<i32, Grid>,
}
/// Triangles that are at most one cell long, and more than half of one.
#[derive(Default)]
struct Grid {
    cells: HashMap<[i64; 2], Vec<u32>>,
    all: Vec<u32>,
}
/// The cells of width `2^size` that a triangle may touch.
fn span(t: [DVec2; 3], size: i32) -> [[i64; 2]; 2] {
    let cell = libm::exp2(f64::from(size));
    [t[0].min(t[1]).min(t[2]), t[0].max(t[1]).max(t[2])].map(|p| (p / cell).floor().to_array().map(|x| x as i64))
}
impl Cover {
    pub fn add(&mut self, t: [DVec2; 3]) {
        let id = self.list.len() as u32;
        self.list.push(t);
        let long = (t[0].max(t[1]).max(t[2]) - t[0].min(t[1]).min(t[2])).max_element();
        let size = libm::log2(long.max(1e-9)).ceil() as i32;
        let grid = self.grids.entry(size).or_default();
        grid.all.push(id);
        let [lo, hi] = span(t, size);
        for x in lo[0]..=hi[0] {
            for y in lo[1]..=hi[1] {
                grid.cells.entry([x, y]).or_default().push(id);
            }
        }
    }
    pub fn hits(&self, t: [DVec2; 3]) -> bool {
        self.near(t, &mut |i| overlap(t, self.list[i as usize]))
    }
    /// Whether `test` holds for any triangle that may lie close enough.
    fn near(&self, t: [DVec2; 3], test: &mut dyn FnMut(u32) -> bool) -> bool {
        self.grids.iter().any(|(&size, grid)| {
            let [lo, hi] = span(t, size);
            if (hi[0] - lo[0] + 1).saturating_mul(hi[1] - lo[1] + 1) > grid.all.len() as i64 {
                return grid.all.iter().any(|&i| test(i));
            }
            (lo[0]..=hi[0]).any(|x| (lo[1]..=hi[1]).any(|y| grid.cells.get(&[x, y]).is_some_and(|c| c.iter().any(|&i| test(i)))))
        })
    }
}
/// How deep neighbours may reach into each other for the length of a side.
/// Rounding needs no more, and this is far less than a texel.
const SLACK: f64 = 1e-6;
/// Whether two counter-clockwise triangles share more than a rim, by
/// separating axes.
fn overlap(a: [DVec2; 3], b: [DVec2; 3]) -> bool {
    let ends = |t: [DVec2; 3]| (t[0].min(t[1]).min(t[2]), t[0].max(t[1]).max(t[2]));
    let ((a0, a1), (b0, b1)) = (ends(a), ends(b));
    if a1.cmple(b0).any() || b1.cmple(a0).any() {
        return false;
    }
    let parted = |a: [DVec2; 3], b: [DVec2; 3]| {
        (0..3).any(|k| {
            let side = a[(k + 1) % 3] - a[k];
            let length = side.length();
            // The deepest corner of `b` past this side.
            let deep = b.iter().map(|&p| side.perp_dot(p - a[k])).fold(f64::NEG_INFINITY, f64::max);
            length < 1e-12 || deep <= length * (length * SLACK).max(1e-9)
        })
    };
    !parted(a, b) && !parted(b, a)
}

#[test]
fn looking_for_overlaps_asks_only_what_is_near() {
    // A plate a thousand times as wide as the strips around its holes.
    let mut cover = Cover::default();
    let tile = |x: f64, y: f64, w: f64| [DVec2::new(x, y), DVec2::new(x + w, y), DVec2::new(x, y + w)];
    cover.add(tile(-10., -10., 9.));
    for i in 0..10_000 {
        cover.add(tile(f64::from(i % 100) * 0.02, f64::from(i / 100) * 0.02, 0.01));
    }
    let mut asked = 0;
    let far = tile(0.4125, 0.6125, 0.005);
    assert!(!cover.near(far, &mut |_| { asked += 1; false }) && !cover.hits(far));
    assert!(asked < 100, "{asked} of 10001");
    assert!(cover.hits(tile(0.402, 0.602, 0.005)) && cover.hits(tile(-9., -9., 0.01)));
}
