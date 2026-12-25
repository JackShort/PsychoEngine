//! Where the pieces of a coat grow.
use super::{Ground, Root, Shapes};
use glam::DVec3;
use rayon::prelude::*;
use std::{cmp::Ordering, collections::{BinaryHeap, HashMap}};

/// SplitMix64, by Steele, Lea and Flood (2014).
pub struct Dice(u64);
impl Dice {
    pub fn new(seed: u64) -> Self {
        let mut out = Self(seed.wrapping_mul(0xD134_2543_DE82_EF95));
        out.next();
        out
    }
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// From 0 to 1.
    pub fn share(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    pub fn between(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.share() as f32
    }
    /// Up to `by` either way.
    pub fn about(&mut self, by: f32) -> f32 {
        self.between(-by, by)
    }
}

/// Places tried for each one that is kept.
const TRIED: usize = 4;
/// Places that measure how much of the body a region holds.
const PROBES: usize = 40_000;

/// The part of the body that the coat covers.
pub struct Field<'a> {
    ground: &'a Ground<'a>,
    shapes: &'a Shapes,
    /// The area of the triangles so far.
    until: Vec<f64>,
    /// Nothing grows where the surface faces this way.
    under: Option<DVec3>,
    /// Square metres that are covered.
    pub area: f64,
}
impl<'a> Field<'a> {
    pub fn new(ground: &'a Ground<'a>, shapes: &'a Shapes, under: Option<DVec3>) -> Self {
        let mut sum = 0.;
        let until = (0..ground.solid.triangles.len()).map(|t| { sum += ground.solid.cross(t).length() / 2.; sum }).collect();
        let mut out = Self { ground, shapes, until, under, area: sum };
        if !(shapes.on.is_empty() && shapes.bare.is_empty() && under.is_none()) {
            out.area = sum * out.spots(PROBES, 0).len() as f64 / PROBES as f64;
        }
        out
    }
    /// Of the body, covered or not.
    pub fn whole(&self) -> f64 {
        self.until.last().copied().unwrap_or(0.)
    }
    pub fn holds(&self, r: &Root, p: DVec3) -> bool {
        let solid = self.ground.solid;
        self.under.is_none_or(|w| solid.normal(r.triangle as usize).dot(w) < 0.9)
            && (self.shapes.on.is_empty() || self.shapes.on.iter().any(|a| a.holds(solid, r, p))) && !self.shapes.bare.iter().any(|a| a.holds(solid, r, p))
    }
    /// One place in each of `count` pieces of equal area, without those that
    /// stay bare.
    pub fn spots(&self, count: usize, seed: u64) -> Vec<Root> {
        let whole = self.until.last().copied().unwrap_or(0.);
        if whole <= 0. {
            return vec![];
        }
        (0..count).into_par_iter().filter_map(|i| {
            let mut dice = Dice::new(seed ^ (i as u64) << 20);
            let at = (i as f64 + dice.share()) / count as f64 * whole;
            let t = self.until.partition_point(|&u| u < at).min(self.until.len() - 1);
            let (r, v) = (dice.share().sqrt(), dice.share());
            let root = Root { triangle: t as u32, weights: [1. - r, r * (1. - v), r * v] };
            self.holds(&root, self.ground.point(&root)).then_some(root)
        }).collect()
    }
    /// `count` places as evenly spread as can be.
    pub fn even(&self, count: usize, seed: u64) -> Vec<Root> {
        let whole = self.until.last().copied().unwrap_or(0.);
        let tries = (count as f64 * TRIED as f64 * whole / self.area.max(whole * 1e-4)).ceil() as usize;
        let spots = self.spots(tries.min(4_000_000), seed.wrapping_add(1));
        let points: Vec<DVec3> = spots.iter().map(|r| self.ground.point(r)).collect();
        let normals: Vec<DVec3> = spots.iter().map(|r| self.ground.solid.normal(r.triangle as usize)).collect();
        thin(&points, &normals, self.area, count).into_iter().map(|i| spots[i as usize]).collect()
    }
    /// Staggered rows across a direction, about `row` apart along the surface
    /// and `step` within each. Level planes cut them from the body. They lie
    /// further apart where the surface turns away from the direction, so more
    /// come between there.
    pub fn rows(&self, way: DVec3, row: f64, step: f64) -> Vec<Root> {
        let solid = self.ground.solid;
        let Some(b) = solid.bounds() else { return vec![] };
        let corner = |k: u32| DVec3::from_array([0, 1, 2].map(|i| if k >> i & 1 == 0 { b.min[i] } else { b.max[i] })).dot(way);
        let (low, high) = (0..8).map(corner).fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), h| (a.min(h), b.max(h)));
        let mut planes: Vec<(f64, usize, u32)> = vec![];
        for finer in 0..4u32 {
            let gap = 0.85 * row / f64::from(1 << finer);
            let count = ((high - low) / gap).ceil().min(100_000.) as usize;
            planes.extend((0..=count).filter(|k| finer == 0 || k % 2 == 1).map(|k| (high - 0.02 * row - k as f64 * gap, k, finer)));
        }
        let place = |&(at, k, finer): &(f64, usize, u32)| {
            let steep = if finer == 0 { f64::INFINITY } else { 1.4 / f64::from(1 << finer) };
            let half = if k % 2 == 0 { 0. } else { 0.5 };
            let mut out = vec![];
            for line in contour(self.ground, way, at) {
                let mut until = vec![0.];
                line.windows(2).for_each(|w| until.push(until[until.len() - 1] + w[0].1.distance(w[1].1)));
                let long = until[until.len() - 1];
                let closed = line[0].1.distance(line[line.len() - 1].1) < 1e-9;
                // Rows count from the same side of the body, or from their
                // middle, so that each lies half a piece beside the next.
                let places: Vec<f64> = if closed {
                    let count = (long / step).round().max(1.);
                    let side = way.any_orthonormal_vector();
                    let first = (0..line.len()).max_by(|&a, &b| line[a].1.dot(side).total_cmp(&line[b].1.dot(side))).map_or(0., |i| until[i]);
                    (0..count as usize).map(|i| (first + (i as f64 + half) * long / count).rem_euclid(long)).collect()
                } else {
                    let each = (long / 2. / step).ceil() as i64 + 1;
                    (-each..=each).map(|i| long / 2. + (i as f64 + half) * step).filter(|x| (0. ..=long).contains(x)).collect()
                };
                for x in places {
                    let i = until.partition_point(|&u| u <= x).clamp(1, line.len() - 1);
                    let part = until[i] - until[i - 1];
                    let p = line[i - 1].1.lerp(line[i].1, if part > 0. { (x - until[i - 1]) / part } else { 0. });
                    let root = self.ground.root(line[i - 1].0, p);
                    let n = self.ground.normal(&root);
                    if (way - n * way.dot(n)).length() < steep && self.holds(&root, p) {
                        out.push(root);
                    }
                }
            }
            out
        };
        planes.par_iter().map(place).collect::<Vec<Vec<Root>>>().into_iter().flatten().collect()
    }
}

/// The lines in which a level plane meets a body: for each step the triangle
/// that the way to the next point runs over.
pub fn contour(ground: &Ground, way: DVec3, at: f64) -> Vec<Vec<(u32, DVec3)>> {
    let solid = ground.solid;
    // For each triangle where its line comes in and goes out, by edge.
    let mut next: HashMap<(u32, u32), (u32, (u32, u32), DVec3)> = HashMap::new();
    let mut starts = vec![];
    let above = |v: u32| solid.points[v as usize].dot(way) > at;
    let cross = |a: u32, b: u32| {
        let (a, b) = (a.min(b), a.max(b));
        let (p, q) = (solid.points[a as usize], solid.points[b as usize]);
        let (x, y) = (p.dot(way) - at, q.dot(way) - at);
        ((a, b), p.lerp(q, x / (x - y)))
    };
    for (t, c) in solid.triangles.iter().enumerate() {
        let (mut from, mut to) = (None, None);
        for k in 0..3 {
            let (a, b) = (c[k], c[(k + 1) % 3]);
            match (above(a), above(b)) {
                (true, false) => from = Some(cross(a, b)),
                (false, true) => to = Some(cross(a, b)),
                _ => {}
            }
        }
        if let (Some((e, p)), Some((f, _))) = (from, to) {
            next.insert(e, (t as u32, f, p));
            starts.push(e);
        }
    }
    let mut out = vec![];
    let ends: std::collections::HashSet<(u32, u32)> = next.values().map(|n| n.1).collect();
    // Open lines first, from where nothing leads to them.
    starts.sort_by_key(|e| (ends.contains(e), *e));
    for start in starts {
        let mut line = vec![];
        let mut at = start;
        while let Some((t, to, p)) = next.remove(&at) {
            line.push((t, p));
            at = to;
        }
        if let Some(&(t, _)) = line.last() {
            let end = cross(at.0, at.1).1;
            line.push((t, end));
            out.push(line);
        }
    }
    out
}

#[derive(PartialEq)]
struct Crowd(f64, u32);
impl Eq for Crowd {}
impl PartialOrd for Crowd {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Crowd {
    fn cmp(&self, o: &Self) -> Ordering {
        self.0.total_cmp(&o.0).then(o.1.cmp(&self.1))
    }
}

/// Which `keep` of many places on a surface of this area lie most evenly, in
/// their old order: the most crowded one goes first, again and again (Yuksel,
/// 2015). Places on two sides of something thin do not see each other.
pub fn thin(points: &[DVec3], normals: &[DVec3], area: f64, keep: usize) -> Vec<u32> {
    if keep >= points.len() {
        return (0..points.len() as u32).collect();
    }
    if keep == 0 {
        return vec![];
    }
    // The widest that so many could stand apart, and twice that is in sight.
    let most = (area / (2. * 3f64.sqrt() * keep as f64)).sqrt().max(1e-12);
    let sight = 2. * most;
    let cell = |p: DVec3| [p.x, p.y, p.z].map(|x| (x / sight).floor() as i64);
    let mut cells: HashMap<[i64; 3], Vec<u32>> = HashMap::new();
    for (i, &p) in points.iter().enumerate() {
        cells.entry(cell(p)).or_default().push(i as u32);
    }
    let weight = |i: usize, j: usize| {
        let d = points[i].distance(points[j]);
        if d >= sight || normals[i].dot(normals[j]) <= 0. { 0. } else {
            let x = (1. - d / sight).powi(2); x * x * x * x
        }
    };
    let near: Vec<Vec<(u32, f64)>> = (0..points.len()).into_par_iter().map(|i| {
        let c = cell(points[i]);
        let mut out = vec![];
        for x in -1..=1 {
            for y in -1..=1 {
                for z in -1..=1 {
                    for &j in cells.get(&[c[0] + x, c[1] + y, c[2] + z]).into_iter().flatten() {
                        if j as usize != i {
                            let w = weight(i, j as usize);
                            if w > 0. { out.push((j, w)); }
                        }
                    }
                }
            }
        }
        out
    }).collect();
    let mut crowd: Vec<f64> = near.iter().map(|l| l.iter().map(|n| n.1).sum()).collect();
    let mut gone = vec![false; points.len()];
    let mut heap: BinaryHeap<Crowd> = crowd.iter().zip(0..).map(|(&w, i)| Crowd(w, i)).collect();
    let mut left = points.len();
    while left > keep {
        let Some(Crowd(w, i)) = heap.pop() else { break };
        let i = i as usize;
        if gone[i] || w != crowd[i] {
            continue;
        }
        gone[i] = true;
        left -= 1;
        for &(j, w) in &near[i] {
            if !gone[j as usize] {
                crowd[j as usize] -= w;
                heap.push(Crowd(crowd[j as usize], j));
            }
        }
    }
    (0..points.len() as u32).filter(|&i| !gone[i as usize]).collect()
}
