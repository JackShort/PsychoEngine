//! Turn the library's triangles into the mesh a bevel wants. Coplanar
//! triangles of one face become a region, points that only divide a straight
//! line go, and each region is triangulated again without slivers.
//!
//! A point is kept or removed for every region that uses it at once, so the
//! result cannot have T-junctions.
use super::{
    kernel::{Pool, Raw},
    mesh::{self, Loop},
    unfold,
};
use crate::kernel::solid::{Solid, SurfaceKind, WELD};
use glam::DVec3;
use std::collections::{BTreeMap, BTreeSet};

/// How far a point may lie from the plane of its region, or from the straight
/// line that replaces it. Rounding in a chain of cuts stays far below this.
const PLANE: f64 = 2e-7;
/// The same on a line between coplanar regions, where a point may belong to a
/// finely divided curve.
const CURVE: f64 = 1e-9;
/// Largest sine between normals of one plane. A 1000-sided cylinder has 6e-3.
const SINE: f64 = 1e-3;

/// Pairs of neighbours that lie on each other, back to back. A sheet without
/// thickness is left where two faces should have cancelled.
pub fn folds(s: &Solid) -> usize {
    mesh::twins(&s.triangles).map_or(usize::MAX, |twin| unfold::folded(&s.points, &s.triangles, &twin))
}

pub fn clean(raw: &Raw, pool: &Pool) -> Solid {
    let mut raw = raw.clone();
    mesh::collapse(&raw.points, &mut raw.triangles, &mut raw.face, WELD, |_| true);
    let mut surfaces: Vec<u32> = raw.face.iter().map(|&f| pool.faces[f as usize]).collect();
    let Some(twin) = mesh::twins(&raw.triangles) else { return plain(&raw, &surfaces, pool) };
    let origin = surfaces.clone();
    join(&raw, &twin, &mut surfaces, pool);
    for (t, &s) in surfaces.iter().enumerate() {
        if pool.surfaces[s as usize].kind != SurfaceKind::Free {
            raw.face[t] = s;
        } else {
            raw.face[t] += pool.surfaces.len() as u32;
        }
    }
    let region = regions(&raw, &twin, &surfaces, &origin);
    let mut frozen = BTreeSet::new();
    // A region that will not triangulate keeps the library's own triangles.
    for _ in 0..6 {
        match rebuild(&raw, &twin, &region, &surfaces, &frozen) {
            Ok((triangles, owner)) => {
                let out = Solid { points: raw.points.clone(), triangles, owner, surfaces: pool.surfaces.clone() };
                let out = tidy(out);
                if (out.volume() - volume(&raw)).abs() <= PLANE * out.area() {
                    return out;
                }
                break;
            }
            Err(bad) => {
                let before = frozen.len();
                frozen.extend(bad);
                if frozen.len() == before {
                    break;
                }
            }
        }
    }
    plain(&raw, &surfaces, pool)
}

fn plain(raw: &Raw, surfaces: &[u32], pool: &Pool) -> Solid {
    tidy(Solid {
        points: raw.points.clone(),
        triangles: raw.triangles.clone(),
        owner: surfaces.to_vec(),
        surfaces: pool.surfaces.clone(),
    })
}
fn tidy(mut s: Solid) -> Solid {
    polish(&mut s, WELD, CURVE);
    // Tools a micrometre out of line leave steps that small. Those that are too
    // small to have a direction are closed, and nothing else moves.
    for step in [WELD * 20., WELD * 200.] {
        let before = s.closure();
        if before.degenerate == 0 || !before.is_closed() {
            break;
        }
        let mut next = s.clone();
        polish(&mut next, step, WELD);
        let after = next.closure();
        if after.is_closed() && after.degenerate < before.degenerate && (next.volume() - s.volume()).abs() <= step * s.area() {
            s = next;
        }
    }
    s.retain(|_, _| true);
    s
}
/// Remove edges without length, triangles without height and folds.
fn polish(s: &mut Solid, short: f64, height: f64) {
    let points = s.points.clone();
    let flat = |t: &[u32; 3]| {
        let [a, b, c] = t.map(|i| points[i as usize]);
        short <= WELD || (b - a).cross(c - a).length_squared() < 1e-24
    };
    mesh::collapse(&points, &mut s.triangles, &mut s.owner, short, flat);
    mesh::part(&mut s.points, &mut s.triangles, &mut s.owner, WELD);
    flatten(s, height, false);
    let left = s.closure().degenerate;
    if left > 0 {
        // Points added for the rest can cut a fold up before it cancels. One
        // fold may show for each triangle that goes, which hid it.
        let mut next = s.clone();
        flatten(&mut next, height, true);
        let now = next.closure().degenerate;
        if now < left && folds(&next) + now <= folds(s) + left {
            *s = next;
        }
    }
}
/// Remove triangles without height, then folds and what those leave.
fn flatten(s: &mut Solid, height: f64, force: bool) {
    mesh::absorb(&mut s.points, &mut s.triangles, &mut s.owner, height, force);
    if folds(s) > 0 {
        unfold::unfold(&mut s.points, &mut s.triangles, &mut s.owner, CURVE);
        mesh::absorb(&mut s.points, &mut s.triangles, &mut s.owner, height, force);
    }
}
fn volume(raw: &Raw) -> f64 {
    let o = raw.points.first().copied().unwrap_or_default();
    let six = |t: &[u32; 3]| {
        let [a, b, c] = t.map(|i| raw.points[i as usize] - o);
        a.dot(b.cross(c))
    };
    raw.triangles.iter().map(six).sum::<f64>() / 6.
}

/// Two flush boxes both have a `top`. Where surfaces with one description meet
/// flat and nowhere sharply they are one surface, and the seam goes.
fn join(raw: &Raw, twin: &[u32], surfaces: &mut [u32], pool: &Pool) {
    // The largest triangle of each surface stands for its plane. The sharpest
    // turn inside a round one is the turn between its own facets, so the same
    // turn between two of them is no corner.
    let count = pool.surfaces.len();
    let (mut large, mut bend) = (vec![(0f64, 0usize); count], vec![1f64; count]);
    let normal = |t: usize| raw.cross(t).normalize_or_zero();
    for t in 0..surfaces.len() {
        let size = raw.cross(t).length_squared();
        let l = &mut large[surfaces[t] as usize];
        if size > l.0 {
            *l = (size, t);
        }
    }
    let kind = |s: u32| pool.surfaces[s as usize].kind;
    for (h, &w) in twin.iter().enumerate() {
        let (t, u) = (h / 3, w as usize / 3);
        if t < u && surfaces[t] == surfaces[u] && kind(surfaces[t]) != SurfaceKind::Flat && !thin(raw, t) && !thin(raw, u) {
            let b = &mut bend[surfaces[t] as usize];
            *b = b.min(normal(t).dot(normal(u)));
        }
    }
    // Whether each pair meets flat anywhere, and whether it never meets sharply.
    let mut flat: BTreeMap<(u32, u32), (bool, bool)> = BTreeMap::new();
    for (h, &w) in twin.iter().enumerate() {
        let (mut t, mut u) = (h / 3, w as usize / 3);
        let (a, b) = (surfaces[t], surfaces[u]);
        if a >= b || pool.surfaces[a as usize] != pool.surfaces[b as usize] {
            continue;
        }
        let round = kind(a) != SurfaceKind::Flat;
        if !round {
            (t, u) = (large[a as usize].1, large[b as usize].1);
        } else if thin(raw, t) || thin(raw, u) {
            continue;
        }
        let level = level(raw, t, u);
        let smooth = level || round && normal(t).dot(normal(u)) > bend[a as usize].min(bend[b as usize]) - SINE;
        let pair = flat.entry((a, b)).or_insert((false, true));
        *pair = (pair.0 | level, pair.1 & smooth);
    }
    if flat.is_empty() {
        return;
    }
    let mut root: Vec<u32> = (0..pool.surfaces.len() as u32).collect();
    for ((a, b), (level, smooth)) in flat {
        if level && smooth {
            let (a, b) = (mesh::find(&mut root, a), mesh::find(&mut root, b));
            root[a.max(b) as usize] = a.min(b);
        }
    }
    for s in surfaces {
        *s = mesh::find(&mut root, *s);
    }
}

/// Too narrow for its normal to mean anything.
fn thin(raw: &Raw, t: usize) -> bool {
    let p = raw.triangles[t].map(|i| raw.points[i as usize]);
    let longest = (0..3).map(|k| p[k].distance_squared(p[(k + 1) % 3])).fold(0., f64::max).sqrt();
    raw.cross(t).length() <= PLANE * 4. * longest
}
/// Do two triangles share a plane?
fn level(raw: &Raw, t: usize, u: usize) -> bool {
    let (n, m) = (raw.cross(t), raw.cross(u));
    let (seed, other) = if n.length_squared() >= m.length_squared() { (t, u) } else { (u, t) };
    fits(raw, raw.points[raw.triangles[seed][0] as usize], raw.cross(seed).normalize_or_zero(), other)
}
fn fits(raw: &Raw, origin: DVec3, normal: DVec3, t: usize) -> bool {
    let corners = raw.triangles[t].map(|i| raw.points[i as usize]);
    if corners.iter().any(|p| (*p - origin).dot(normal).abs() > PLANE) {
        return false;
    }
    let cross = raw.cross(t);
    thin(raw, t) || (cross.dot(normal) > 0. && cross.cross(normal).length() <= SINE * cross.length())
}
impl Raw {
    pub fn cross(&self, t: usize) -> DVec3 {
        let [a, b, c] = self.triangles[t].map(|i| self.points[i as usize]);
        (b - a).cross(c - a)
    }
}

/// Connected triangles of one face in one plane, grown from the largest. A
/// repeated cut mixes pieces of two equal tools, so those may join as well.
pub fn regions(raw: &Raw, twin: &[u32], surfaces: &[u32], origin: &[u32]) -> Vec<u32> {
    let one = |t: usize, u: usize| raw.face[t] == raw.face[u] || surfaces[t] == surfaces[u] && origin[t] != origin[u];
    let size: Vec<f64> = (0..raw.triangles.len()).map(|t| raw.cross(t).length_squared()).collect();
    let mut order: Vec<u32> = (0..size.len() as u32).collect();
    order.sort_by(|&a, &b| size[b as usize].total_cmp(&size[a as usize]).then(a.cmp(&b)));
    let mut region = vec![u32::MAX; size.len()];
    let mut stack = vec![];
    for seed in order {
        if region[seed as usize] != u32::MAX {
            continue;
        }
        let origin = raw.points[raw.triangles[seed as usize][0] as usize];
        let normal = raw.cross(seed as usize).normalize_or_zero();
        region[seed as usize] = seed;
        stack.push(seed as usize);
        while let Some(t) = stack.pop() {
            for k in 0..3 {
                let u = twin[3 * t + k] as usize / 3;
                if region[u] == u32::MAX && one(t, u) && fits(raw, origin, normal, u) {
                    region[u] = seed;
                    stack.push(u);
                }
            }
        }
    }
    region
}

type Triangles = (Vec<[u32; 3]>, Vec<u32>);

fn rebuild(
    raw: &Raw, twin: &[u32], region: &[u32], surfaces: &[u32], frozen: &BTreeSet<u32>,
) -> Result<Triangles, BTreeSet<u32>> {
    let border = |h: usize| region[h / 3] != region[twin[h] as usize / 3];
    let keep = corners(raw, twin, region, frozen);
    // Every region's border as loops of kept points.
    let mut members: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for (t, &r) in region.iter().enumerate() {
        members.entry(r).or_default().push(t as u32);
    }
    let mut seen = vec![false; twin.len()];
    let (mut triangles, mut owner) = (vec![], vec![]);
    let mut bad = BTreeSet::new();
    for (&r, list) in &members {
        let surface = surfaces[r as usize];
        let mut emit = |t: [u32; 3]| {
            triangles.push(t);
            owner.push(surface);
        };
        if frozen.contains(&r) || list.len() == 1 && raw.triangles[r as usize].iter().all(|&i| keep[i as usize]) {
            list.iter().for_each(|&t| emit(raw.triangles[t as usize]));
            continue;
        }
        let mut loops: Vec<Loop> = vec![];
        for &t in list {
            for k in 0..3 {
                let start = 3 * t as usize + k;
                if seen[start] || !border(start) {
                    continue;
                }
                let (mut h, mut points) = (start, vec![]);
                loop {
                    seen[h] = true;
                    let i = mesh::start(&raw.triangles, h);
                    if keep[i as usize] {
                        points.push(i);
                    }
                    h = mesh::next(h);
                    while !border(h) {
                        h = mesh::next(twin[h] as usize);
                    }
                    if h == start {
                        break;
                    }
                }
                loops.push(points);
            }
        }
        // A strip whose two sides fell on one line closes up by itself.
        if loops.len() == 1 && loops[0].len() == 2 {
            continue;
        }
        let normal = list.iter().map(|&t| raw.cross(t as usize)).sum::<DVec3>();
        match mesh::fill(&raw.points, &loops, normal) {
            Some(list) => list.into_iter().for_each(&mut emit),
            None => {
                bad.insert(r);
            }
        }
    }
    if bad.is_empty() {
        for h in mesh::unpaired(&triangles) {
            // Freeze every region that touches the broken edge.
            let ends = [mesh::start(&triangles, h), mesh::start(&triangles, mesh::next(h))];
            for (t, corners) in raw.triangles.iter().enumerate() {
                if corners.iter().any(|c| ends.contains(c)) {
                    bad.insert(region[t]);
                }
            }
        }
    }
    if bad.is_empty() { Ok((triangles, owner)) } else { Err(bad) }
}

/// Which points stay: every meeting of three regions, and every point where a
/// line between two regions turns.
fn corners(raw: &Raw, twin: &[u32], region: &[u32], frozen: &BTreeSet<u32>) -> Vec<bool> {
    let border = |h: usize| region[h / 3] != region[twin[h] as usize / 3];
    // Border edges leaving each point.
    let mut degree = vec![0u32; raw.points.len()];
    let mut held = vec![false; raw.points.len()];
    for h in 0..twin.len() {
        let i = mesh::start(&raw.triangles, h) as usize;
        degree[i] += u32::from(border(h));
        held[i] |= frozen.contains(&region[h / 3]);
    }
    let mut keep: Vec<bool> = (0..degree.len()).map(|i| held[i] || degree[i] > 2).collect();
    let mut done = vec![false; twin.len()];
    // The next border edge between the same two regions.
    let follow = |mut h: usize| {
        h = mesh::next(h);
        while !border(h) {
            h = mesh::next(twin[h] as usize);
        }
        h
    };
    let walk = |first: usize, keep: &mut Vec<bool>, done: &mut Vec<bool>, closed: bool| {
        let mut chain = vec![mesh::start(&raw.triangles, first)];
        let mut h = first;
        loop {
            (done[h], done[twin[h] as usize]) = (true, true);
            let end = mesh::start(&raw.triangles, mesh::next(h));
            chain.push(end);
            if keep[end as usize] || (closed && end == chain[0]) {
                break;
            }
            h = follow(h);
        }
        let normals = [region[first / 3], region[twin[first] as usize / 3]].map(|r| raw.cross(r as usize).normalize_or_zero());
        let parallel = normals[0].cross(normals[1]).length() < SINE;
        straighten(&raw.points, &chain, if parallel { CURVE } else { PLANE }, keep);
    };
    for h in 0..twin.len() {
        if border(h) && !done[h] && keep[mesh::start(&raw.triangles, h) as usize] {
            walk(h, &mut keep, &mut done, false);
        }
    }
    // Loops that touch no corner start at their first point.
    for h in 0..twin.len() {
        if border(h) && !done[h] {
            keep[mesh::start(&raw.triangles, h) as usize] = true;
            walk(h, &mut keep, &mut done, true);
        }
    }
    keep
}

/// Ramer, Douglas and Peucker: keep the farthest point while it matters.
fn straighten(points: &[DVec3], chain: &[u32], tolerance: f64, keep: &mut [bool]) {
    let mut stack = vec![(0, chain.len() - 1)];
    while let Some((a, b)) = stack.pop() {
        if b - a < 2 {
            continue;
        }
        let (p, q) = (points[chain[a] as usize], points[chain[b] as usize]);
        let along = q - p;
        let (mut far, mut at) = (-1., a);
        for (i, &c) in chain.iter().enumerate().take(b).skip(a + 1) {
            let v = points[c as usize] - p;
            let s = if along == DVec3::ZERO { 0. } else { (v.dot(along) / along.length_squared()).clamp(0., 1.) };
            let d = (v - along * s).length();
            if d > far {
                (far, at) = (d, i);
            }
        }
        if far > tolerance {
            keep[chain[at] as usize] = true;
            stack.push((a, at));
            stack.push((at, b));
        }
    }
}
