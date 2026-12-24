//! How far two solids reach into each other. Faces that only touch do not
//! count, and neither do the flat facets of a pin inside a round hole.
use super::{
    body::Body,
    tri::{self, Tri},
};
use glam::{DAffine3, DVec3};
use std::collections::{BinaryHeap, HashSet};

/// Point tests spent on one body before the deepest found is good enough.
const PROBES: usize = 600;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Depth {
    /// How far the deepest point of either surface lies inside the other.
    pub depth: f64,
    /// That point, in the first body's space.
    pub at: DVec3,
}

pub struct Ask<'a> {
    /// Reach that still counts as touching.
    pub slack: f64,
    /// Return as soon as something is deeper than this.
    pub enough: f64,
    /// Also sample faces, which finds parts whose sides are all flush.
    pub thorough: bool,
    /// Ignore points, given in the first body's space.
    pub skip: Option<&'a dyn Fn(DVec3) -> bool>,
}

/// Where a face of the other body cuts an edge.
#[derive(Clone, Copy)]
struct Cut {
    ends: [u32; 2],
    /// Fraction of the way along.
    at: f64,
    chord: f64,
}

/// The deepest overlap over `ask.slack`. `place` takes `b` into `a`'s space.
pub fn depth(a: &Body, b: &Body, place: &DAffine3, ask: &Ask) -> Option<Depth> {
    let (mut on_a, mut on_b): (Vec<Cut>, Vec<Cut>) = (vec![], vec![]);
    a.pairs(b, place, 0., |_, _| true, |s, t| {
        let (p, q) = (a.corners(s), b.corners(t).map(|p| place.transform_point3(p)));
        let (m, n) = (a.normals[s as usize], place.matrix3 * b.normals[t as usize]);
        // Both must straddle the other's plane, or they cannot cross.
        if straddles(p, q[0], n, ask.slack) {
            cut(a, s, p, q, n, ask.slack, &mut on_a);
        }
        if straddles(q, p[0], m, ask.slack) {
            cut(b, t, q, p, m, ask.slack, &mut on_b);
        }
        true
    });
    let back = place.inverse();
    let quiet = on_a.is_empty() && on_b.is_empty();
    let first = Search { body: a, other: b, into: back, out: DAffine3::IDENTITY, ask, quiet }.run(on_a);
    if first.is_some_and(|d| d.depth > ask.enough) {
        return first;
    }
    let second = Search { body: b, other: a, into: *place, out: *place, ask, quiet }.run(on_b);
    [first, second].into_iter().flatten().max_by(|a, b| a.depth.total_cmp(&b.depth))
}

fn straddles(tri: Tri, from: DVec3, n: DVec3, slack: f64) -> bool {
    let d = tri.map(|x| (x - from).dot(n));
    d.iter().any(|&x| x > slack) && d.iter().any(|&x| x < -slack)
}
/// A closed mesh holds each edge once in each direction, so the rising one is
/// enough.
fn cut(body: &Body, triangle: u32, corners: Tri, target: Tri, normal: DVec3, slack: f64, out: &mut Vec<Cut>) {
    let ids = body.triangles[triangle as usize];
    for k in 0..3 {
        let l = (k + 1) % 3;
        if ids[k] < ids[l]
            && let Some(at) = tri::pierce(corners[k], corners[l], target, normal, slack)
        {
            out.push(Cut { ends: [ids[k], ids[l]], at, chord: body.chord(triangle, k) });
        }
    }
}

struct Search<'a> {
    body: &'a Body,
    other: &'a Body,
    /// From `body`'s space to `other`'s, and to the caller's.
    into: DAffine3,
    out: DAffine3,
    ask: &'a Ask<'a>,
    /// No edge of either body crosses a face of the other.
    quiet: bool,
}
impl Search<'_> {
    /// Depth of one point of `body` inside `other`, over the slack. `chord` is
    /// zero or less, as in `Body::chord`.
    fn probe(&self, p: DVec3, chord: f64) -> Option<f64> {
        let near = self.other.nearest(self.into.transform_point3(p), f64::INFINITY)?;
        // In a bore the true surface lies behind its flat facets.
        let depth = -near.signed + self.other.sag[near.triangle as usize].min(0.) + chord;
        let skipped = || self.ask.skip.is_some_and(|skip| skip(self.out.transform_point3(p)));
        (depth > self.ask.slack && !skipped()).then_some(depth)
    }
    fn run(&self, mut cuts: Vec<Cut>) -> Option<Depth> {
        let mut best: Option<Depth> = None;
        let mut left = PROBES;
        let mut seeds: Vec<u32> = vec![];
        let mut spots: Vec<(DVec3, f64)> = vec![];
        cuts.sort_unstable_by(|x, y| x.ends.cmp(&y.ends).then(x.at.total_cmp(&y.at)));
        for group in cuts.chunk_by(|x, y| x.ends == y.ends) {
            let Cut { ends, chord, .. } = group[0];
            let [p, q] = ends.map(|i| self.body.points[i as usize]);
            let stops = || std::iter::once(0.).chain(group.iter().map(|c| c.at)).chain([1.]);
            spots.extend(
                stops().zip(stops().skip(1)).filter(|(a, b)| b - a > 1e-9).map(|(a, b)| (p + (q - p) * ((a + b) * 0.5), chord)),
            );
            seeds.extend(ends);
        }
        if self.quiet || self.ask.thorough {
            // One body may swallow the other, or their sides may be flush.
            spots.extend(self.body.cores.iter().map(|&p| (p, 0.)));
            spots.extend(self.faces(if self.ask.thorough { 400 } else { 24 }));
            seeds.extend(&self.body.heads);
        }
        seeds.sort_unstable();
        seeds.dedup();
        let mut keep = |depth: f64, p: DVec3| {
            if best.is_none_or(|b| depth > b.depth) {
                best = Some(Depth { depth, at: self.out.transform_point3(p) });
            }
            depth > self.ask.enough
        };
        // Spread the budget over a long list instead of testing only its start.
        for &(p, chord) in spots.iter().step_by(spots.len().div_ceil(PROBES).max(1)) {
            left = left.saturating_sub(1);
            if let Some(d) = self.probe(p, chord)
                && keep(d, p)
            {
                return best;
            }
        }
        // Climb from the crossing toward the deepest corner.
        let mut seen: HashSet<u32> = seeds.iter().copied().collect();
        let mut heap: BinaryHeap<(u64, std::cmp::Reverse<u32>)> = BinaryHeap::new();
        let mut next = seeds;
        left = left.max(PROBES / 4);
        loop {
            for &i in &next {
                if left == 0 {
                    return best;
                }
                left -= 1;
                let p = self.body.points[i as usize];
                if let Some(d) = self.probe(p, 0.) {
                    if keep(d, p) {
                        return best;
                    }
                    heap.push((d.to_bits(), std::cmp::Reverse(i)));
                }
            }
            let Some((_, std::cmp::Reverse(i))) = heap.pop() else { return best };
            next = self.body.neighbours(i).iter().copied().filter(|&j| seen.insert(j)).collect();
        }
    }
    /// Middles of faces and edges that lie within the other body's box.
    fn faces(&self, most: usize) -> Vec<(DVec3, f64)> {
        let Some(b) = self.other.bounds() else { return vec![] };
        let mut out = vec![];
        for t in self.body.reaching(&self.into, b) {
            let chord = (0..3).map(|k| self.body.chord(t, k)).fold(0., f64::min);
            let [p, q, r] = self.body.corners(t);
            for x in [(p + q + r) / 3., (p + q) * 0.5, (q + r) * 0.5, (r + p) * 0.5] {
                let y = self.into.transform_point3(x);
                if y.cmpgt(b.min + self.ask.slack).all() && y.cmplt(b.max - self.ask.slack).all() {
                    out.push((x, chord));
                }
            }
        }
        let step = out.len().div_ceil(most).max(1);
        out.into_iter().step_by(step).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::check::fixtures::{block, laid, pipe, rod};
    use crate::kernel::solid::Solid;

    fn measure(a: &Solid, b: &Solid) -> Option<f64> {
        let ask = Ask { slack: 1e-5, enough: f64::INFINITY, thorough: true, skip: None };
        depth(&Body::new(a), &Body::new(b), &DAffine3::IDENTITY, &ask).map(|d| d.depth)
    }
    fn near(got: Option<f64>, want: f64) {
        assert!(got.is_some_and(|d| (d - want).abs() < 1e-9), "{got:?} is not {want}");
    }
    #[test]
    fn touching_is_not_overlap() {
        let base = block([1., 1., 1.], [0.; 3]);
        assert_eq!(measure(&base, &block([1., 1., 1.], [1., 0., 0.])), None);
        assert_eq!(measure(&base, &block([0.3, 0.3, 0.3], [0.1, 0.65, 0.1])), None);
        assert_eq!(measure(&base, &block([1., 1., 1.], [3., 0., 0.])), None);
    }
    #[test]
    fn depth_is_exact_for_boxes() {
        let base = block([1., 1., 1.], [0.; 3]);
        // A foot sunk into the top.
        near(measure(&base, &block([0.2, 1., 0.2], [0., 0.98, 0.])), 0.02);
        // Crossed bars, where no corner is inside.
        near(measure(&block([4., 0.1, 0.1], [0.; 3]), &block([0.2, 0.2, 4.], [0., 0.1, 0.])), 0.05);
        // Swallowed whole.
        assert!(measure(&base, &block([0.1; 3], [0.2, 0., 0.])).unwrap() > 0.24);
        // Two lengths of one beam, flush on all four sides.
        near(measure(&block([1., 0.1, 0.1], [0.; 3]), &block([1., 0.1, 0.1], [0.98, 0., 0.])), 0.02);
        // The same part twice.
        assert!(measure(&base, &base).unwrap() > 0.3);
    }
    #[test]
    fn a_dense_curve_reports_its_full_depth() {
        let ball = laid(rod(0.5, 1., 96, [0.; 3]), DVec3::X);
        // A lying cylinder sunk 0.2 into a slab.
        let got = measure(&block([4., 1., 4.], [0., -0.8, 0.]), &ball).unwrap();
        assert!((got - 0.2).abs() < 2e-3, "{got}");
    }
    #[test]
    fn a_pin_fits_a_hole_of_its_own_size() {
        let ring = pipe(0.1, 0.02, 0.02, 24, [0.; 3]);
        assert!(ring.closure().is_closed() && ring.volume() > 0.);
        // Turned half a facet, its corners poke through the flats of the bore.
        let mut pin = rod(0.02, 0.1, 24, [0.; 3]);
        pin.transform(DAffine3::from_rotation_y(std::f64::consts::PI / 24.));
        assert_eq!(measure(&ring, &pin), None);
        let mut fat = rod(0.021, 0.1, 24, [0.; 3]);
        fat.transform(DAffine3::from_rotation_y(std::f64::consts::PI / 24.));
        near(measure(&ring, &fat).map(|d| (d * 1e4).round() / 1e4), 0.001);
    }
}
