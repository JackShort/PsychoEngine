//! What a bevel blends, and the normals of round surfaces where a cut or a
//! corner leaves the facets a poor guide.
use super::{BEVEL, Facet, NONE, between};
use crate::kernel::solid::{Solid, SurfaceKind};
use glam::{DMat3, DVec3};
use std::collections::{BTreeMap, BTreeSet};

/// The edges between facets of one bevel, listed for the group at each end.
pub struct Fold {
    group: u32,
    edge: DVec3,
    /// Both facets were cut, so the edge may have been longer.
    short: bool,
}
pub fn folds(
    solid: &Solid,
    mates: &[u32],
    facet_of: &[u32],
    facets: &[Facet],
    groups: &[u32],
    cut: &[bool],
) -> Vec<Fold> {
    let mut touched = vec![false; facets.len()];
    cut.iter().enumerate().for_each(|(c, &cut)| touched[facet_of[c / 3] as usize] |= cut);
    let mut out = vec![];
    for (h, &m) in mates.iter().enumerate() {
        if m == NONE || (m as usize) < h {
            continue;
        }
        let (f, g) = (facet_of[h / 3] as usize, facet_of[m as usize / 3] as usize);
        let surface = facets[f].surface;
        if f != g && surface == facets[g].surface && solid.surfaces[surface as usize].kind == SurfaceKind::Bevel {
            let (c, k) = (solid.corners(h / 3), h % 3);
            let (edge, short) = (c[(k + 1) % 3] - c[k], touched[f] && touched[g]);
            out.extend([h, h - k + (k + 1) % 3].map(|c| Fold { group: groups[c], edge, short }));
        }
    }
    out.sort_by_key(|x| x.group);
    out
}
/// Where a long straight strip of a bevel runs into a corner, the small facets
/// of the corner pull the normal along the strip. The surface is straight that
/// way, so the normal must stay square to it.
pub fn square(n: DVec3, folds: &[Fold], group: u32) -> DVec3 {
    let from = folds.partition_point(|x| x.group < group);
    let all = || folds[from..].iter().take_while(|x| x.group == group);
    let here = || all().map(|x| x.edge);
    let long = here().fold(DVec3::ZERO, |m, e| if e.length_squared() > m.length_squared() { e } else { m });
    let near = |e: &DVec3| e.dot(long).abs() >= 0.9 * e.length() * long.length();
    let other = here().filter(|e| !near(e)).fold(0f64, |m, e| m.max(e.length()));
    if other == 0. || all().any(|x| x.short && !near(&x.edge)) {
        return n;
    }
    // A ring has a long edge on either side, and runs along their middle.
    let along = here().filter(near).map(|e| e * e.dot(long)).sum::<DVec3>().normalize_or_zero();
    n - along * n.dot(along) * ((long.length() / other - 1.2) / 0.8).clamp(0., 1.)
}

/// Which bevel, listed first, runs smoothly into which surface. A bevel blends
/// what it was built between. Whatever passes through it later can lean just as
/// much in places, so look at the whole border: a cut leaves notches in the
/// facets, and round things turn away further along.
pub fn blends(solid: &Solid, mates: &[u32], facet_of: &[u32], facets: &[Facet]) -> BTreeSet<(u32, u32)> {
    let kind = |f: u32| solid.surfaces[facets[f as usize].surface as usize].kind;
    let bevels = || facet_of.iter().enumerate().filter(|&(_, &f)| kind(f) == SurfaceKind::Bevel);
    let mut rim: Vec<(u32, u32)> = bevels().flat_map(|(t, &f)| solid.triangles[t].map(|p| (f, p))).collect();
    rim.sort_unstable();
    rim.dedup();
    // Whether part of a facet lies beyond one of its own edges.
    let notch = |f: u32, a: DVec3, b: DVec3| {
        let along = (b - a).normalize_or_zero();
        let out = along.cross(facets[f as usize].normal);
        let (mut over, mut within, mut low, mut high) = (0f64, 0f64, 0f64, 0f64);
        let from = rim.partition_point(|c| c.0 < f);
        for c in rim[from..].iter().take_while(|c| c.0 == f) {
            let p = solid.points[c.1 as usize] - a;
            let (x, y) = (p.dot(along), p.dot(out));
            (low, high) = (low.min(x), high.max(x));
            (over, within) = (over.max(y), within.max(-y));
        }
        // A facet may follow a gentle curve, so its side bows a little.
        over > within * 0.01 + (high - low) * 0.002
    };
    // Each side of a bevel's facets that folds: which way it runs, how long it
    // is, and whether the solid bends outward there.
    let mut sides: Vec<(u32, u32, DVec3, bool)> = vec![];
    for (t, &f) in bevels() {
        let c = solid.corners(t);
        for k in 0..3 {
            let mate = mates[t * 3 + k];
            let Some(&g) = facet_of.get(mate as usize / 3).filter(|&&g| g != f) else { continue };
            let (a, b) = (c[k], c[(k + 1) % 3]);
            let turn = facets[f as usize].normal.cross(facets[g as usize].normal);
            if turn.length() > 0.02 {
                sides.push((f, facets[g as usize].surface, b - a, turn.dot(b - a) > 0.));
            }
        }
    }
    sides.sort_by_key(|s| s.0);
    // A bevel meets both its faces the same way. Something that was sunk into
    // another shape up to its bevel meets that one the other way.
    let sunk = |f: u32, g: u32, way: DVec3, outward: bool| {
        let from = sides.partition_point(|s| s.0 < f);
        let others = sides[from..].iter().take_while(|s| s.0 == f).filter(|s| s.1 != g && s.2.dot(way).abs() > 0.8 * s.2.length() * way.length());
        let (same, other) = others.fold((0., 0.), |(same, other), s| if s.3 == outward { (same + s.2.length(), other) } else { (same, other + s.2.length()) });
        other > same
    };
    // The length of each border, of its notches, of what is too sharp, and of
    // what folds the wrong way.
    let mut borders: BTreeMap<(u32, u32), [f64; 4]> = BTreeMap::new();
    for (t, &f) in bevels() {
        let c = solid.corners(t);
        for k in 0..3 {
            let mate = mates[t * 3 + k];
            if mate == NONE {
                continue;
            }
            let g = facet_of[mate as usize / 3];
            let (own, other) = (&facets[f as usize], &facets[g as usize]);
            if own.surface == other.surface {
                continue;
            }
            let (a, b) = (c[k], c[(k + 1) % 3]);
            let sharp = kind(g) == SurfaceKind::Curved && between(own.normal, other.normal) >= BEVEL;
            let sum = borders.entry((own.surface, other.surface)).or_default();
            let outward = own.normal.cross(other.normal).dot(b - a) > 0.;
            for (sum, counts) in sum.iter_mut().zip([true, notch(f, a, b), sharp, sunk(f, other.surface, b - a, outward)]) {
                *sum += if counts { a.distance(b) } else { 0. };
            }
        }
    }
    let good = |&(_, [all, notched, sharp, sunk]): &(_, [f64; 4])| notched <= all * 0.05 && sharp <= all * 0.25 && sunk <= all * 0.5;
    borders.into_iter().filter(good).map(|(pair, _)| pair).collect()
}

/// The next facets of the same bevel, for each facet, sorted.
pub fn beside(solid: &Solid, mates: &[u32], facet_of: &[u32], facets: &[Facet]) -> Vec<(u32, u32)> {
    let mut out: Vec<(u32, u32)> = mates
        .iter()
        .enumerate()
        .filter(|&(_, &m)| m != NONE)
        .map(|(h, &m)| (facet_of[h / 3], facet_of[m as usize / 3]))
        .filter(|&(f, g)| {
            let [s, t] = [f, g].map(|f| facets[f as usize].surface);
            f != g && s == t && solid.surfaces[s as usize].kind == SurfaceKind::Bevel
        })
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}
/// Certain normals and the facets they belong to.
pub struct Field<'a> {
    pub facets: &'a [Facet],
    /// Facet, position, normal.
    pub known: Vec<(u32, DVec3, DVec3)>,
    pub beside: Vec<(u32, u32)>,
}
impl Field<'_> {
    /// Certain normals on a facet as position, normal and weight. A cut can
    /// leave too few to tell how the normal turns, so then its neighbours count
    /// too, each further ring for less. The small facets of a corner say
    /// nothing about the long strip beside it.
    pub fn around(&self, f: u32) -> Vec<(DVec3, DVec3, f64)> {
        let mut out: Vec<(DVec3, DVec3, f64)> = vec![];
        let mut seen = BTreeSet::from([f]);
        let mut ring = vec![f];
        for depth in 0..5 {
            for &f in &ring {
                let from = self.known.partition_point(|k| k.0 < f);
                let own = self.known[from..].iter().take_while(|k| k.0 == f);
                out.extend(own.map(|k| (k.1, k.2, 0.2f64.powi(depth))));
            }
            if depth == 0 && wide(&out) {
                break;
            }
            let next = ring.iter().flat_map(|&f| {
                let from = self.beside.partition_point(|b| b.0 < f);
                self.beside[from..].iter().take_while(move |b| b.0 == f).map(|b| b.1)
            });
            let next: Vec<u32> = next.collect();
            let small = 0.3 * self.facets[f as usize].radius;
            ring = next.into_iter().filter(|&g| self.facets[g as usize].radius > small && seen.insert(g)).collect();
        }
        out.push((self.facets[f as usize].center, self.facets[f as usize].normal, 1e-7));
        out
    }
}
/// Whether points spread both ways, not only along one line.
fn wide(list: &[(DVec3, DVec3, f64)]) -> bool {
    let Some(&(a, ..)) = list.first() else { return false };
    let far = list.iter().map(|k| k.0 - a).fold(DVec3::ZERO, |m, d| if d.length() > m.length() { d } else { m });
    list.iter().any(|k| (k.0 - a).cross(far).length() > 0.01 * far.length_squared())
}

/// The normal at a point that a cut left inside or on the rim of one round
/// facet. Normals vary about linearly over it and its neighbours, so fit the
/// certain ones. The facet's own normal at its middle decides only what they
/// leave open.
pub fn across(facet: &Facet, known: &[(DVec3, DVec3, f64)], at: DVec3) -> DVec3 {
    let mean = known.iter().map(|k| k.0).sum::<DVec3>() / known.len() as f64;
    let size = known.iter().map(|k| k.0).chain([at]).fold(0f64, |m, p| m.max(p.distance(mean)));
    if size < 1e-9 {
        return facet.normal;
    }
    // Weighted least squares for n(p) = base + slope (p - mean).
    let count: f64 = known.iter().map(|k| k.2).sum();
    let samples = || known.iter().map(|&(p, n, w)| ((p - mean) / size, n, w));
    let middle = samples().map(|(p, _, w)| p * w).sum::<DVec3>() / count;
    let base = samples().map(|(_, n, w)| n * w).sum::<DVec3>() / count;
    let mut spread = DMat3::from_diagonal(DVec3::splat(1e-11));
    let mut slope = DMat3::ZERO;
    for (p, n, w) in samples() {
        let (p, n) = (p - middle, n - base);
        spread += DMat3::from_cols(p * p.x, p * p.y, p * p.z) * w;
        slope += DMat3::from_cols(n * p.x, n * p.y, n * p.z) * w;
    }
    let n = (base + slope * spread.inverse() * ((at - mean) / size - middle)).normalize_or(facet.normal);
    // A wild fit is worse than a flat facet.
    if n.dot(facet.normal) > 0.5 { n } else { facet.normal }
}
