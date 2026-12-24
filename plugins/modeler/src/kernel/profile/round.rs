//! Fillets on the corners of an outline.
use super::{Detail, Region, Ring, check};
use crate::kernel::solid::WELD;
use glam::DVec2;
use std::collections::BTreeSet;

/// Rounding leaves gentler turns alone.
const LEAST: f64 = 0.0873; // 5 degrees

/// The outline between two corners, walked away from the first one.
struct Run {
    points: Vec<DVec2>,
    smooth: Vec<bool>,
    /// Distance walked to each point.
    walked: Vec<f64>,
}
impl Run {
    fn new(points: Vec<DVec2>, smooth: Vec<bool>) -> Self {
        let mut walked = vec![0.];
        for w in points.windows(2) {
            walked.push(walked[walked.len() - 1] + w[0].distance(w[1]));
        }
        Self { points, smooth, walked }
    }
    fn length(&self) -> f64 {
        self.walked[self.walked.len() - 1]
    }
    fn first(&self) -> f64 {
        self.walked[1]
    }
}

/// An arc of `radius` that touches both runs beside a corner.
#[derive(Clone, Copy)]
struct Fit {
    center: DVec2,
    before: DVec2,
    after: DVec2,
    /// How much of each run it uses up.
    used: [f64; 2],
}

/// Runs shifted sideways by the radius cross at the centre of the arc.
fn fit(back: &Run, ahead: &Run, radius: f64) -> Option<Fit> {
    let corner = ahead.points[0];
    let a = (corner - back.points[1]).normalize_or_zero();
    let b = (ahead.points[1] - corner).normalize_or_zero();
    let (cross, dot) = (a.perp_dot(b), a.dot(b));
    let side = cross.signum();
    // tan of half the turn.
    let reach = radius * cross.abs() / (1. + dot).max(1e-12);
    if reach <= back.first() * (1. + 1e-9) && reach <= ahead.first() * (1. + 1e-9)
        || back.points.len() == 2 && ahead.points.len() == 2
    {
        let before = corner - a * reach;
        return Some(Fit { center: before + a.perp() * side * radius, before, after: corner + b * reach, used: [reach; 2] });
    }
    // Along a curve the shifted segments no longer meet, so join them with
    // mitres and look for the first crossing.
    let shift = |run: &Run, side: f64| -> Vec<DVec2> {
        let n = run.points.len();
        let normal = |i: usize| (run.points[i + 1] - run.points[i]).normalize_or_zero().perp() * side;
        (0..n)
            .map(|i| {
                let (p, q) = (normal(i.max(1) - 1), normal(i.min(n - 2)));
                run.points[i] + (p + q) * radius / (1. + p.dot(q)).max(0.1)
            })
            .collect()
    };
    // The back run is walked against the outline, so its left is the other way.
    let (p, q) = (shift(back, -side), shift(ahead, side));
    let mut best: Option<Fit> = None;
    for i in 0..p.len() - 1 {
        for j in 0..q.len() - 1 {
            let (d, e, o) = (p[i + 1] - p[i], q[j + 1] - q[j], q[j] - p[i]);
            let along = |run: &Run, k: usize, d: DVec2| d.dot(run.points[k + 1] - run.points[k]) > 0.;
            let den = d.perp_dot(e);
            // A segment that turned over lies past the centre of its curve.
            if den.abs() < 1e-18 || !along(back, i, d) || !along(ahead, j, e) {
                continue;
            }
            let (s, t) = (o.perp_dot(e) / den, o.perp_dot(d) / den);
            let ok = -1e-9..=1. + 1e-9;
            if !ok.contains(&s) || !ok.contains(&t) {
                continue;
            }
            let spot = |run: &Run, k: usize, t: f64| {
                let t = t.clamp(0., 1.);
                (run.points[k].lerp(run.points[k + 1], t), run.walked[k] + t * (run.walked[k + 1] - run.walked[k]))
            };
            let ((before, u), (after, v)) = (spot(back, i, s), spot(ahead, j, t));
            let center = p[i] + d * s;
            // The arc has to turn the way the corner does.
            let turns = (before - center).perp_dot(after - center) * side > 0.;
            if turns && best.is_none_or(|b| u + v < b.used[0] + b.used[1]) {
                best = Some(Fit { center, before, after, used: [u, v] });
            }
        }
    }
    best
}

/// Round every corner of a region. An arc that would run into another part of
/// the outline, across a narrow neck or into a hole, shrinks until it clears.
pub fn region(from: &Region, radius: f64, detail: &Detail) -> Region {
    let mut most: Vec<Vec<f64>> = from.rings().map(|r| vec![radius; r.len()]).collect();
    let mut out = from.clone();
    for _ in 0..200 {
        let mut arcs = vec![];
        for ((to, ring), most) in out.rings_mut().zip(from.rings()).zip(&most) {
            let (r, arc) = arced(ring, most, detail);
            *to = r;
            arcs.push(arc);
        }
        let shrink = clashes(from, &out, &arcs);
        if shrink.is_empty() {
            return out;
        }
        for (r, c) in shrink {
            most[r][c] *= 0.75;
        }
    }
    from.clone()
}

/// The corners, as (ring, point), whose arcs spoil the outline.
fn clashes(from: &Region, out: &Region, arcs: &[Vec<Option<usize>>]) -> BTreeSet<(usize, usize)> {
    let rings: Vec<&Ring> = out.rings().collect();
    let whole = |r: usize| (0..arcs[r].len()).filter_map(move |i| arcs[r][i]).map(move |c| (r, c));
    // A tiny sliver can turn over without crossing itself.
    let turned: BTreeSet<_> =
        from.rings().enumerate().filter(|(r, old)| old.area() * rings[*r].area() <= 0.).flat_map(|(r, _)| whole(r)).collect();
    if !turned.is_empty() {
        return turned;
    }
    if let Some(pair) = check::crossing(&rings) {
        let near = |(r, i): (usize, usize)| [i, (i + 1) % arcs[r].len()].into_iter().filter_map(move |i| Some((r, arcs[r][i]?)));
        return pair.into_iter().flat_map(near).collect();
    }
    // A small hole may be left outside a corner without touching its arc.
    let mut first = 0;
    let mut lost = BTreeSet::new();
    for a in &out.areas {
        if a.holes.iter().any(|h| !check::contains(&a.outer, h.points[0])) {
            lost.extend(whole(first));
        }
        first += 1 + a.holes.len();
    }
    lost
}

/// Round every corner with an arc of `radius`. Where neighbouring arcs would
/// overlap, both shrink to share the edge between them.
pub fn corners(ring: &Ring, radius: f64, detail: &Detail) -> Ring {
    arced(ring, &vec![radius; ring.len()], detail).0
}
/// `most` limits the arc at each point. Also returns the corner that each new
/// point belongs to.
fn arced(ring: &Ring, most: &[f64], detail: &Detail) -> (Ring, Vec<Option<usize>>) {
    let n = ring.len();
    let list: Vec<usize> = (0..n).filter(|&i| ring.is_corner(i, LEAST)).collect();
    let m = list.len();
    if m == 0 {
        return (ring.clone(), vec![None; n]);
    }
    let span = |k: usize| {
        let (from, to) = (list[k], list[(k + 1) % m]);
        let len = if m == 1 { n } else { (to + n - from) % n };
        (from..=from + len).map(|i| i % n).collect::<Vec<_>>()
    };
    let run = |mut index: Vec<usize>, back: bool| {
        if back {
            index.reverse();
        }
        Run::new(index.iter().map(|&i| ring.points[i]).collect(), index.iter().map(|&i| ring.smooth[i]).collect())
    };
    let ahead: Vec<Run> = (0..m).map(|k| run(span(k), false)).collect();
    let back: Vec<Run> = (0..m).map(|k| run(span((k + m - 1) % m), true)).collect();
    let mut radii: Vec<f64> = list.iter().map(|&i| most[i]).collect();
    let mut fits = vec![None; m];
    for _ in 0..200 {
        let mut scale = vec![1f64; m];
        for k in 0..m {
            fits[k] = fit(&back[k], &ahead[k], radii[k]);
            if fits[k].is_none() {
                scale[k] = 0.92;
            }
        }
        for k in 0..m {
            let next = (k + 1) % m;
            let (Some(a), Some(b)) = (&fits[k], &fits[next]) else { continue };
            let used = a.used[1] + b.used[0];
            let room = ahead[k].length();
            if used > room * (1. + 1e-9) {
                // Curved runs are not proportional, so step a little further.
                let f = room / used * if ahead[k].points.len() > 2 { 0.98 } else { 1. };
                scale[k] = scale[k].min(f);
                scale[next] = scale[next].min(f);
            }
        }
        if scale.iter().all(|&s| s == 1.) {
            break;
        }
        for (r, s) in radii.iter_mut().zip(scale) {
            *r *= s;
        }
    }
    let mut out = Ring::default();
    let mut owner = vec![];
    for k in 0..m {
        let start = if let Some(f) = fits[k].filter(|_| radii[k] > 1e-6) {
            let (p, q) = (f.before - f.center, f.after - f.center);
            let angle = libm::atan2(p.perp_dot(q), p.dot(q));
            let pieces = detail.pieces(radii[k], angle);
            for i in 0..=pieces {
                let v = match i {
                    0 => p,
                    _ if i == pieces => q,
                    _ => {
                        let a = angle * f64::from(i) / f64::from(pieces);
                        DVec2::new(libm::cos(a), libm::sin(a)).rotate(p)
                    }
                };
                out.push(f.center + v, true);
                owner.push(Some(list[k]));
            }
            // The arc is a face of its own, and the edge goes on after it.
            let at = ahead[k].walked.partition_point(|&w| w <= f.used[1] + 1e-6).max(1) - 1;
            if let Some(last) = out.names.last_mut() {
                *last = ring.names[(list[k] + at) % n].clone();
            }
            f.used[1]
        } else {
            out.push_named(ahead[k].points[0], false, ring.names[list[k]].clone());
            owner.push(None);
            0.
        };
        let next = (k + 1) % m;
        let end = ahead[k].length() - fits[next].filter(|_| radii[next] > 1e-6).map_or(0., |f| f.used[0]);
        let r = &ahead[k];
        for i in 1..r.points.len() - 1 {
            if r.walked[i] > start + 1e-6 && r.walked[i] < end - 1e-6 {
                out.push_named(r.points[i], r.smooth[i], ring.names[(list[k] + i) % n].clone());
                owner.push(None);
            }
        }
    }
    // Arcs that share an edge fully meet in one point.
    let keep: Vec<bool> = (0..out.len()).map(|i| out.at(i).distance(out.at(i + 1)) > WELD * 2.).collect();
    let mut i = 0;
    owner.retain(|_| {
        i += 1;
        keep[i - 1]
    });
    let points = out.points.iter().zip(&keep).filter(|x| *x.1).map(|x| *x.0).collect();
    let smooth = out.smooth.iter().zip(&keep).filter(|x| *x.1).map(|x| *x.0).collect();
    let names = out.names.into_iter().zip(&keep).filter(|x| *x.1).map(|x| x.0).collect();
    (Ring { points, smooth, names }, owner)
}
