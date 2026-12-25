//! Render-ready corners for a solid. Corners at one point share a normal when
//! the surface runs smoothly between them. The result follows how hard-surface
//! game models are shaded: large flat faces stay flat and the bevels between
//! them carry the whole gradient. Drawing and export both use this.
//!
//! The usual recipe weights face normals by area and corner angle (Thürmer and
//! Wüthrich 1998 for the angle). Here the surface kinds say more than areas do:
//! a flat face that touches a bevel is tangent to it, so its own normal is the
//! exact one, however small the face is.
use crate::kernel::solid::{Solid, SurfaceKind};
use glam::DVec3;
use round::{Field, across, beside, blends, folds, square};
use std::collections::BTreeMap;

mod round;
#[cfg(test)]
mod tests;

/// A bevel joins its neighbour smoothly up to this angle between facets. One
/// segment over a right angle needs 45 degrees and over a wedge about 60.
const BEVEL: f64 = 1.09; // 62.5 degrees
/// Facets of one curved surface that meet more sharply than this are corners.
const FOLD: f64 = 1.40; // 80 degrees
/// A facet that leans further than this from a shared normal does not share it.
const APART: f64 = 1.2; // 69 degrees
/// Nor does a facet of a bevel at a right angle or more to the shared normal of
/// its own bevel. Light would reach it from behind.
const BEHIND: f64 = std::f64::consts::FRAC_PI_2;
/// Free forms are smooth unless they turn a real corner. At a lower angle the
/// facets of a rough rock shade as short hard cracks.
const CORNER: f64 = 0.96; // 55 degrees
const NONE: u32 = u32::MAX;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shaded {
    pub positions: Vec<DVec3>,
    /// Unit length.
    pub normals: Vec<DVec3>,
    /// The solid surface each vertex belongs to. No vertex spans two.
    pub surface: Vec<u32>,
    /// The solid point each vertex came from.
    pub point: Vec<u32>,
    /// One for each triangle of the solid, in the same order.
    pub triangles: Vec<[u32; 3]>,
}

pub fn shade(solid: &Solid) -> Shaded {
    let mates = mates(solid);
    let (facet_of, facets) = facets(solid, &mates);
    let (groups, cut) = groups(solid, &mates, &facet_of, &facets);
    let corners = solid.triangles.len() * 3;
    let point = |c: u32| solid.triangles[c as usize / 3][c as usize % 3];

    // Corners in group order, and within a group in triangle order.
    let edges = folds(solid, &mates, &facet_of, &facets, &groups, &cut);
    let mut order: Vec<u32> = (0..corners as u32).collect();
    order.sort_unstable_by_key(|&c| (groups[c as usize], c));
    let mut normals = vec![DVec3::ZERO; corners];
    // Corners that a cut may have made, and the round facets they lie on. The
    // corners around them decide below.
    let mut unsure: Vec<(Vec<u32>, Vec<u32>)> = vec![];
    // Facet, position and normal of corners whose normal is certain.
    let mut known: Vec<(u32, DVec3, DVec3)> = vec![];
    let mut runs: Vec<Vec<u32>> =
        order.chunk_by(|&a, &b| groups[a as usize] == groups[b as usize]).map(<[u32]>::to_vec).collect();
    runs.reverse();
    while let Some(mut run) = runs.pop() {
        let mut around: Vec<(u32, f64)> = Vec::with_capacity(8);
        for &c in &run {
            let (f, angle) = (facet_of[c as usize / 3], corner_angle(solid, c));
            match around.iter_mut().find(|(g, _)| *g == f) {
                Some((_, sum)) => *sum += angle,
                None => around.push((f, angle)),
            }
        }
        let kind = |f: u32| solid.surfaces[facets[f as usize].surface as usize].kind;
        let top = around.iter().map(|&(f, _)| rank(kind(f))).max().unwrap_or(0);
        let mut sum = DVec3::ZERO;
        let mut winners = 0;
        for &(f, angle) in around.iter().filter(|&&(f, _)| rank(kind(f)) == top) {
            let facet = &facets[f as usize];
            winners += 1;
            sum += facet.normal
                * match kind(f) {
                    SurfaceKind::Flat | SurfaceKind::Free => facet.area * angle,
                    // Every facet samples the same smooth surface, so a cut that
                    // trims one facet must not tilt the normal.
                    SurfaceKind::Curved => 1.,
                    // A cut may leave two facets of a strip any angle.
                    SurfaceKind::Bevel => {
                        if around.len() == 2 {
                            1.
                        } else {
                            angle
                        }
                    }
                };
        }
        if top == rank(SurfaceKind::Bevel) && winners > 2 {
            sum = square(sum, &edges, groups[run[0] as usize]);
        }
        let mean = sum.normalize_or(facets[around[0].0 as usize].normal);
        // A bevel that blends into two faces can join them where it ends, though
        // they meet at a hard edge. Whatever the normal does not suit goes alone.
        // So does a steep facet of the bevel itself, as where hollows meet.
        let suits = |f: u32| {
            let off = || between(facets[f as usize].normal, mean);
            match kind(f) {
                SurfaceKind::Free => true,
                SurfaceKind::Bevel if rank(SurfaceKind::Bevel) == top => off() < BEHIND,
                _ => rank(kind(f)) == top || off() < APART,
            }
        };
        if around.iter().any(|&(f, _)| !suits(f)) {
            let lead = around.iter().map(|x| x.0).find(|&f| !suits(f)).filter(|_| !around.iter().any(|&(f, _)| suits(f)));
            let stays = |f: u32| lead.map_or_else(|| suits(f), |l| l == f);
            let (with, apart): (Vec<u32>, Vec<u32>) = run.iter().partition(|&&c| stays(facet_of[c as usize / 3]));
            runs.push(apart);
            // Without one of the facets that made it, the normal is another.
            if around.iter().any(|&(f, _)| rank(kind(f)) == top && !stays(f)) {
                runs.push(with);
                continue;
            }
            around.retain(|&(f, _)| stays(f));
            run = with;
        }
        let made = top == rank(SurfaceKind::Bevel) && run.iter().any(|&c| cut[c as usize]);
        if made || (winners == 1 && top <= rank(SurfaceKind::Curved)) {
            let round = around.iter().filter(|&&(f, _)| rank(kind(f)) == top);
            unsure.push((round.map(|x| x.0).collect(), run));
            continue;
        }
        // The tip of a cone has no single normal.
        let tip = top == rank(SurfaceKind::Curved)
            && around
                .iter()
                .any(|&(f, _)| kind(f) == SurfaceKind::Curved && facets[f as usize].normal.dot(mean) < 0.65);
        let p = solid.points[point(run[0]) as usize];
        for &c in &run {
            let f = facet_of[c as usize / 3];
            let own = kind(f) == SurfaceKind::Flat || (tip && kind(f) == SurfaceKind::Curved);
            normals[c as usize] = if own { facets[f as usize].normal } else { mean };
        }
        if !tip {
            known.extend(around.iter().filter(|&&(f, _)| kind(f) != SurfaceKind::Flat).map(|&(f, _)| (f, p, mean)));
        }
    }
    known.sort_by_key(|k| k.0);
    let field = Field { facets: &facets, known, beside: beside(solid, &mates, &facet_of, &facets) };
    let mut near: BTreeMap<u32, Vec<(DVec3, DVec3, f64)>> = BTreeMap::new();
    for (round, run) in unsure {
        let p = solid.points[point(run[0]) as usize];
        let mut sum = DVec3::ZERO;
        for &f in &round {
            sum += across(&facets[f as usize], near.entry(f).or_insert_with(|| field.around(f)), p);
        }
        let n = sum.normalize_or(facets[round[0] as usize].normal);
        for c in run {
            let own = facet_of[c as usize / 3];
            let flat = solid.surfaces[facets[own as usize].surface as usize].kind == SurfaceKind::Flat;
            let own = facets[own as usize].normal;
            normals[c as usize] = if flat || between(own, n) >= BEHIND { own } else { n };
        }
    }

    // One vertex for each group, surface and normal, in order of first use.
    let mut out = Shaded { triangles: vec![[0; 3]; solid.triangles.len()], ..Shaded::default() };
    let mut first: Vec<u32> = vec![0; corners];
    for run in order.chunk_by(|&a, &b| groups[a as usize] == groups[b as usize]) {
        for (i, &c) in run.iter().enumerate() {
            let same = |&&d: &&u32| {
                solid.owner[d as usize / 3] == solid.owner[c as usize / 3] && normals[d as usize] == normals[c as usize]
            };
            first[c as usize] = run[..i].iter().find(same).copied().unwrap_or(c);
        }
    }
    let mut number = vec![NONE; corners];
    for (c, &lead) in first.iter().enumerate() {
        let lead = lead as usize;
        if number[lead] == NONE {
            number[lead] = out.positions.len() as u32;
            let p = point(lead as u32);
            out.positions.push(solid.points[p as usize]);
            out.normals.push(normals[lead]);
            out.surface.push(solid.owner[lead / 3]);
            out.point.push(p);
        }
        out.triangles[c / 3][c % 3] = number[lead];
    }
    out
}

/// Which normal is the exact one where surfaces run into each other.
fn rank(kind: SurfaceKind) -> u8 {
    match kind {
        SurfaceKind::Bevel => 0,
        SurfaceKind::Curved => 1,
        SurfaceKind::Free => 2,
        SurfaceKind::Flat => 3,
    }
}

fn corner_angle(solid: &Solid, c: u32) -> f64 {
    let (p, k) = (solid.corners(c as usize / 3), c as usize % 3);
    let (a, b) = (p[(k + 1) % 3] - p[k], p[(k + 2) % 3] - p[k]);
    libm::atan2(a.cross(b).length(), a.dot(b))
}
fn between(a: DVec3, b: DVec3) -> f64 {
    libm::atan2(a.cross(b).length(), a.dot(b))
}

pub(in crate::kernel) use unwrap::Facet;
/// See `unwrap::mates`.
pub(in crate::kernel) fn mates(solid: &Solid) -> Vec<u32> {
    unwrap::mates(solid.shape(&solid.kinds()))
}
/// See `unwrap::facets`.
pub(in crate::kernel) fn facets(solid: &Solid, mates: &[u32]) -> (Vec<u32>, Vec<Facet>) {
    unwrap::facets(solid.shape(&solid.kinds()), mates)
}

/// The smooth group of every corner, named by one of its corners, and whether
/// the corner lies on a bevel's border with something it does not blend.
fn groups(solid: &Solid, mates: &[u32], facet_of: &[u32], facets: &[Facet]) -> (Vec<u32>, Vec<bool>) {
    let kind = |f: u32| solid.surfaces[facets[f as usize].surface as usize].kind;
    let ends = |h: usize| {
        let t = solid.triangles[h / 3];
        [t[h % 3], t[(h % 3 + 1) % 3]].map(|i| solid.points[i as usize])
    };
    // Bends inside each curved surface, to recognise a tangent neighbour.
    let mut bends: Vec<(u32, DVec3, f64)> = vec![];
    for (h, &m) in mates.iter().enumerate() {
        if m == NONE {
            continue;
        }
        let (f, g) = (facet_of[h / 3], facet_of[m as usize / 3]);
        if f != g && facets[f as usize].surface == facets[g as usize].surface && kind(f) == SurfaceKind::Curved {
            let [a, b] = ends(h);
            let angle = between(facets[f as usize].normal, facets[g as usize].normal);
            bends.push((f, (b - a).normalize_or_zero(), angle));
        }
    }
    bends.sort_by_key(|b| b.0);
    let bend = |f: u32, along: DVec3| {
        let from = bends.partition_point(|b| b.0 < f);
        bends[from..]
            .iter()
            .take_while(|b| b.0 == f)
            .filter(|b| b.1.dot(along).abs() > 0.9)
            .fold(0f64, |m, b| m.max(b.2))
    };
    let blended = blends(solid, mates, facet_of, facets);
    // The sharper of two says where a hard edge begins.
    let corner = |f: u32, g: u32| {
        let of = |f: u32| solid.surfaces[facets[f as usize].surface as usize].crease.map(|c| c.to_radians() + 1e-6);
        match (of(f), of(g)) {
            (Some(a), Some(b)) => a.min(b),
            (a, b) => a.or(b).unwrap_or(CORNER),
        }
    };
    let smooth = |h: usize, m: usize| {
        let (f, g) = (facet_of[h / 3], facet_of[m / 3]);
        if f == g {
            return true;
        }
        let angle = between(facets[f as usize].normal, facets[g as usize].normal);
        let (a, b) = (kind(f), kind(g));
        if facets[f as usize].surface == facets[g as usize].surface {
            return angle
                < match a {
                    SurfaceKind::Flat => unwrap::COPLANAR * 2.,
                    SurfaceKind::Curved | SurfaceKind::Bevel => FOLD,
                    SurfaceKind::Free => corner(f, g),
                };
        }
        if a == SurfaceKind::Free && b == SurfaceKind::Free {
            return angle < corner(f, g);
        }
        if a == SurfaceKind::Bevel || b == SurfaceKind::Bevel {
            let [f, g] = [f, g].map(|f| facets[f as usize].surface);
            return angle < BEVEL && (blended.contains(&(f, g)) || blended.contains(&(g, f)));
        }
        if a == SurfaceKind::Curved || b == SurfaceKind::Curved {
            // Two tangent surfaces meet at half of each one's own step.
            let [p, q] = ends(h);
            let along = (q - p).normalize_or_zero();
            return angle < unwrap::COPLANAR || angle < (bend(f, along) + bend(g, along)) * 0.625;
        }
        false
    };
    let mut cut = vec![false; mates.len()];
    let mut root: Vec<u32> = (0..mates.len() as u32).collect();
    fn find(root: &mut [u32], mut i: u32) -> u32 {
        while root[i as usize] != i {
            root[i as usize] = root[root[i as usize] as usize];
            i = root[i as usize];
        }
        i
    }
    let next = |h: usize| h - h % 3 + (h % 3 + 1) % 3;
    for (h, &m) in mates.iter().enumerate() {
        if m == NONE || (m as usize) < h {
            continue;
        }
        if !smooth(h, m as usize) {
            for h in [h, m as usize] {
                let bevel = kind(facet_of[h / 3]) == SurfaceKind::Bevel;
                cut[h] |= bevel;
                cut[next(h)] |= bevel;
            }
            continue;
        }
        for (a, b) in [(h, next(m as usize)), (next(h), m as usize)] {
            let (a, b) = (find(&mut root, a as u32), find(&mut root, b as u32));
            root[a.max(b) as usize] = a.min(b);
        }
    }
    ((0..root.len() as u32).map(|c| find(&mut root, c)).collect(), cut)
}
