//! Even triangles whose size follows the curvature. Long edges are split,
//! short ones collapsed, edges flipped until about six meet at each vertex,
//! and vertices slide along the surface to even out what is left: Botsch and
//! Kobbelt, "A Remeshing Approach to Multiresolution Modeling" (2004). The
//! length wanted at each vertex comes from the allowed distance between a flat
//! triangle and the curve, after Dunyach et al., "Adaptive Remeshing for
//! Real-Time Mesh Deformation" (2013).
//!
//! Fixed edges never flip and their vertices stay on the line they form.
use super::{
    field::Scratch,
    region,
    web::{Web, prev},
};
use crate::kernel::edges::CREASE;
use glam::DVec3;
use rayon::prelude::*;

#[derive(Clone, Copy, Debug)]
pub struct Wanted {
    /// Largest distance between a triangle and the curve it stands for.
    pub error: f64,
    pub shortest: f64,
    pub longest: f64,
    pub rounds: u32,
}
/// The surface the result must lie on: the nearest point and its normal.
/// The scratch makes the next point close by cheaper.
pub type Onto<'a> = dyn Fn(DVec3, &mut Scratch) -> (DVec3, DVec3) + Sync + 'a;

/// How fast lengths may grow with distance. Even triangles need a slow change.
const GROWTH: f64 = 0.35;
/// How far the middle of an edge may move onto the surface, as a share of the
/// edge. An arc over a right angle needs a fifth.
const ASTRAY: f64 = 0.3;
/// A face may not turn further than this in one step. Cosine.
const TURN: f64 = 0.35;
/// Work this small is not worth handing to another thread.
const GRAIN: usize = 2048;

pub fn remesh(web: &mut Web, wanted: &Wanted, onto: &Onto) {
    let mut normals = web.points.par_iter().with_min_len(64).map_init(Scratch::default, |s, &p| onto(p, s).1).collect::<Vec<_>>();
    for round in 0..wanted.rounds {
        let mut length = lengths(web, &normals, wanted);
        // Splitting first would blow up a very dense mesh for nothing.
        shorten(web, &mut length, &mut normals);
        split(web, &mut length, &mut normals, onto);
        shorten(web, &mut length, &mut normals);
        flip(web, 4);
        let times = if round + 1 == wanted.rounds { 3 } else { 1 };
        for _ in 0..times {
            relax(web, &length, &mut normals, onto);
        }
    }
    flip(web, 4);
}

/// The edge length wanted at each vertex.
pub fn lengths(web: &Web, normals: &[DVec3], wanted: &Wanted) -> Vec<f64> {
    let n = web.points.len() as u32;
    let line: Vec<bool> = (0..n).into_par_iter().with_min_len(GRAIN).map(|v| web.held(v) > 0).collect();
    let bend: Vec<f64> = (0..n)
        .into_par_iter()
        .with_min_len(GRAIN)
        .map(|v| {
            let mut most = 0f64;
            let mut sum = (0., 0.);
            for h in web.around(v) {
                let u = web.to(h);
                let along = web.point(u) - web.point(v);
                let size = along.length_squared().max(1e-300);
                if line[v as usize] || line[u as usize] {
                    continue;
                }
                let k = ((normals[u as usize] - normals[v as usize]).dot(along) / size).abs();
                most = most.max(k);
                sum = (sum.0 + k, sum.1 + 1.);
            }
            // The largest alone would follow every speck of noise.
            if sum.1 > 0. { 0.6 * most + 0.4 * sum.0 / sum.1 } else { 0. }
        })
        .collect();
    let even = average(web, &bend);
    let mut out: Vec<f64> = even.iter().map(|&k| length(k, wanted)).collect();
    for _ in 0..12 {
        let last = &out;
        let grown: Vec<f64> = (0..n)
            .into_par_iter()
            .with_min_len(GRAIN)
            .map(|v| {
                web.around(v).fold(last[v as usize], |l, h| l.min(last[web.to(h) as usize] + GROWTH * web.length(h)))
            })
            .collect();
        let same = grown == out;
        out = grown;
        if same {
            break;
        }
    }
    out
}
fn length(curvature: f64, w: &Wanted) -> f64 {
    // A chord of length l lies l^2 k / 8 off its arc, and an even triangle
    // l^2 k / 6 off its sphere.
    let square = 6. * w.error / curvature.max(1e-12) - 3. * w.error * w.error;
    square.max(0.).sqrt().clamp(w.shortest, w.longest)
}
fn average(web: &Web, x: &[f64]) -> Vec<f64> {
    (0..x.len() as u32)
        .into_par_iter()
        .with_min_len(GRAIN)
        .map(|v| {
            let (sum, n) = web.around(v).fold((0., 0.), |(s, n), h| (s + x[web.to(h) as usize], n + 1.));
            if n == 0. { 0. } else { (x[v as usize] + sum / n) * 0.5 }
        })
        .collect()
}

fn split(web: &mut Web, length: &mut Vec<f64>, normals: &mut Vec<DVec3>, onto: &Onto) {
    for _ in 0..12 {
        let want = |h: u32| {
            let (a, b) = (web.from(h), web.to(h));
            a < b && web.length(h) > 4. / 3. * length[a as usize].min(length[b as usize])
        };
        let mut long: Vec<(u32, f64)> =
            (0..web.halves()).filter(|&h| web.is_live(h / 3) && want(h)).map(|h| (h, web.length(h))).collect();
        if long.is_empty() || web.len() > crate::kernel::solid::MAX_TRIANGLES {
            return;
        }
        // Longest first gives better shapes, and each triangle is cut once
        // before its new edges are looked at.
        long.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        let mut cut = vec![false; web.triangles.len()];
        let mut chosen = vec![];
        for (h, _) in long {
            let (t, s) = (h as usize / 3, web.twin(h) as usize / 3);
            if !cut[t] && !cut[s] {
                (cut[t], cut[s]) = (true, true);
                chosen.push(h);
            }
        }
        let made: Vec<(DVec3, DVec3)> = chosen
            .par_iter()
            .with_min_len(64)
            .map_init(Scratch::default, |s, &h| {
                let middle = (web.point(web.from(h)) + web.point(web.to(h))) * 0.5;
                let (at, n) = onto(middle, s);
                // The middle of a sharp edge is already on it. Across a groove the
                // nearest surface can be back at one end of the edge, which would
                // then never get shorter.
                let stays = web.fixed[h as usize] || at.distance(middle) > ASTRAY * web.length(h);
                (if stays { middle } else { at }, n)
            })
            .collect();
        for (h, (at, n)) in chosen.into_iter().zip(made) {
            let l = (length[web.from(h) as usize] + length[web.to(h) as usize]) * 0.5;
            web.split(h, at);
            length.push(l);
            normals.push(n);
        }
        // Cutting a needle leaves needles. Turned edges make them compact, and
        // then far fewer cuts are enough.
        flip(web, 1);
    }
}

fn shorten(web: &mut Web, length: &mut [f64], normals: &mut [DVec3]) {
    // Sliding the points afterwards puts them back on the surface.
    for _ in 0..12 {
        let mut short: Vec<(f64, u32)> = (0..web.halves())
            .into_par_iter()
            .with_min_len(GRAIN)
            .filter(|&h| web.is_live(h / 3) && web.from(h) < web.to(h))
            .filter_map(|h| {
                let l = length[web.from(h) as usize].min(length[web.to(h) as usize]);
                let have = web.length(h);
                (have < 0.8 * l).then_some((have / l, h))
            })
            .collect();
        short.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let mut touched = vec![false; web.points.len()];
        let mut count = 0;
        for (_, h) in short {
            if !web.is_live(h / 3) || [web.from(h), web.to(h)].iter().any(|&v| touched[v as usize]) {
                continue;
            }
            let ends = [web.from(h) as usize, web.to(h) as usize];
            let middle = |p: DVec3| (p, (normals[ends[0]] + normals[ends[1]]).normalize_or(normals[ends[0]]));
            if let Some((v, moved)) = collapse(web, h, length, &middle) {
                if let Some(n) = moved {
                    normals[v as usize] = n;
                }
                touched[v as usize] = true;
                for e in web.ring(v) {
                    touched[web.to(e) as usize] = true;
                }
                count += 1;
            }
        }
        // The next round looks again, so the last few can wait.
        if count * 500 <= web.len() {
            return;
        }
    }
}

/// Remove one end of an edge if the surface keeps its shape. Returns the
/// vertex that is left, and its new normal if it moved.
fn collapse(web: &mut Web, h: u32, length: &[f64], onto: &dyn Fn(DVec3) -> (DVec3, DVec3)) -> Option<(u32, Option<DVec3>)> {
    let g = web.twin(h);
    let line = web.fixed[h as usize];
    let held = [web.held(web.from(h)), web.held(web.to(h))];
    // The half edge whose end may go, and where its start ends up.
    let may_go = |n: usize| n == 0 || (line && n == 2);
    let (h, at, n) = match (may_go(held[0]), may_go(held[1])) {
        (true, true) if held == [0, 0] => {
            let (at, n) = onto((web.point(web.from(h)) + web.point(web.to(h))) * 0.5);
            (h, at, Some(n))
        }
        (_, true) if held[1] <= held[0] || !may_go(held[0]) => (h, web.point(web.from(h)), None),
        (true, _) => (g, web.point(web.from(g)), None),
        _ => return None,
    };
    let gone = web.to(h);
    if line {
        // The line must stay where it is, give or take a little.
        let after = web.around(gone).find(|&e| web.fixed[e as usize] && web.to(e) != web.from(h))?;
        let (p, q, r) = (web.point(gone), at, web.point(web.to(after)));
        let along = (r - q).normalize_or_zero();
        let off = (p - q).reject_from_normalized(if along == DVec3::ZERO { DVec3::Y } else { along }).length();
        // Where only the paint changes the line is not form, and evening out
        // its small zigzags makes it cleaner.
        let paint = web.cross(h / 3).normalize_or_zero().dot(web.cross(g / 3).normalize_or_zero()) > 0.9;
        if along == DVec3::ZERO || off > if paint { 0.12 } else { 0.03 } * length[gone as usize] {
            return None;
        }
    }
    if !web.may_collapse(h) {
        return None;
    }
    // No edge may become too long and no face may turn over.
    let kept = web.from(h);
    let dead = [h / 3, web.twin(h) / 3];
    for v in [kept, gone] {
        for e in web.around(v) {
            let u = web.to(e);
            let l = length[u as usize].min(length[kept as usize]);
            if u != kept && u != gone && web.point(u).distance(at) > 4. / 3. * l {
                return None;
            }
            if !dead.contains(&(e / 3)) && !turns(web, e, at) {
                return None;
            }
        }
    }
    web.collapse(h, at);
    Some((kept, n))
}
/// The face of `h` keeps its direction when the start of `h` moves.
fn turns(web: &Web, h: u32, at: DVec3) -> bool {
    let (b, c) = (web.point(web.to(h)), web.point(web.from(prev(h))));
    let (was, now) = (web.cross(h / 3), (b - at).cross(c - at));
    let longest = (b - at).length_squared().max((c - at).length_squared()).max((c - b).length_squared());
    // Reject needles as well, which have no direction, unless it was one.
    let old = web.point(web.from(h));
    let before = (b - old).length_squared().max((c - old).length_squared()).max((c - b).length_squared());
    now.length() / longest > (0.9 * was.length() / before).min(0.15) && now.normalize_or_zero().dot(was.normalize_or_zero()) > TURN
}

/// Flip edges towards six neighbours each, and fewer along fixed lines.
fn flip(web: &mut Web, passes: u32) {
    let mut degree: Vec<i32> = (0..web.points.len() as u32).into_par_iter().with_min_len(GRAIN).map(|v| web.degree(v) as i32).collect();
    let mut ideal: Vec<i32> = vec![6; degree.len()];
    for v in 0..degree.len() as u32 {
        // Sharp lines split a vertex into flat fans that want fewer faces.
        if web.held(v) > 0 {
            let turn: f64 = web.around(v).map(|h| angle(web, h)).sum();
            ideal[v as usize] = ((turn / std::f64::consts::FRAC_PI_3).round() as i32).max(3);
        }
    }
    for _ in 0..passes {
        let mut count = 0;
        for h in 0..web.halves() {
            if !web.is_live(h / 3) || web.from(h) > web.to(h) || web.fixed[h as usize] {
                continue;
            }
            let g = web.twin(h);
            let [a, b, c, d] = [web.from(h), web.from(g), web.from(prev(h)), web.from(prev(g))];
            let cost = |v: u32, by: i32| {
                let x = degree[v as usize] + by - ideal[v as usize];
                x * x
            };
            let was = cost(a, 0) + cost(b, 0) + cost(c, 0) + cost(d, 0);
            let now = cost(a, -1) + cost(b, -1) + cost(c, 1) + cost(d, 1);
            if now >= was || !fits(web, [a, b, c, d]) || !web.may_flip(h) {
                continue;
            }
            web.flip(h);
            for (v, by) in [(a, -1), (b, -1), (c, 1), (d, 1)] {
                degree[v as usize] += by;
            }
            count += 1;
        }
        if count == 0 {
            return;
        }
    }
}
fn angle(web: &Web, h: u32) -> f64 {
    let p = web.point(web.from(h));
    let (a, b) = (web.point(web.to(h)) - p, web.point(web.from(prev(h))) - p);
    libm::atan2(a.cross(b).length(), a.dot(b))
}
/// Edge `ab` with `c` and `d` across it can become `cd` without denting the
/// surface or making a needle.
fn fits(web: &Web, v: [u32; 4]) -> bool {
    let [a, b, c, d] = v.map(|v| web.point(v));
    let n = |p: DVec3, q: DVec3, r: DVec3| (q - p).cross(r - p);
    let (was, now) = ([n(a, b, c), n(b, a, d)], [n(d, b, c), n(c, a, d)]);
    let least = |n: [DVec3; 2]| n[0].length().min(n[1].length());
    let bend = |n: [DVec3; 2]| n[0].normalize_or_zero().dot(n[1].normalize_or_zero());
    let up = (was[0] + was[1]).normalize_or_zero();
    now.iter().all(|m| m.dot(up) > 0.)
        && least(now) > 0.3 * least(was)
        && least(now) > 0.1 * c.distance_squared(d)
        && bend(now) > bend(was).min(0.94) - 0.02
}

/// Slide free vertices along the surface toward the middle of their faces.
/// Faces count by their area relative to the area wanted there.
fn relax(web: &mut Web, length: &[f64], normals: &mut [DVec3], onto: &Onto) {
    let mut moved: Vec<Option<(DVec3, DVec3)>> = (0..web.points.len() as u32)
        .into_par_iter()
        .with_min_len(256)
        .map_init(Scratch::default, |s, v| {
            if !web.uses(v) || web.held(v) > 0 {
                return None;
            }
            let (mut sum, mut total) = (DVec3::ZERO, 0.);
            for h in web.around(v) {
                let c = web.triangles[h as usize / 3];
                let l = c.iter().map(|&i| length[i as usize]).sum::<f64>() / 3.;
                let w = web.cross(h / 3).length() / (l * l);
                sum += c.iter().map(|&i| web.point(i)).sum::<DVec3>() * (w / 3.);
                total += w;
            }
            if total <= 0. {
                return None;
            }
            let (p, n) = (web.point(v), normals[v as usize]);
            let step = (sum / total - p).reject_from_normalized(n);
            Some(onto(p + step, s))
        })
        .collect();
    // Take back every move that turns a face over. That can upset a neighbour,
    // so look again until nothing changes.
    for _ in 0..4 {
        let place = |v: u32| moved[v as usize].map_or(web.point(v), |m| m.0);
        let bad: Vec<bool> = (0..web.triangles.len() as u32)
            .into_par_iter()
            .with_min_len(GRAIN)
            .map(|t| {
                if !web.is_live(t) {
                    return false;
                }
                let [a, b, c] = web.triangles[t as usize].map(place);
                let (was, now) = (web.cross(t), (b - a).cross(c - a));
                now.normalize_or_zero().dot(was.normalize_or_zero()) < TURN
            })
            .collect();
        let mut clean = true;
        for (t, _) in bad.iter().enumerate().filter(|(_, b)| **b) {
            for v in web.triangles[t] {
                clean &= moved[v as usize].take().is_none();
            }
        }
        if clean {
            break;
        }
    }
    for (v, m) in moved.into_iter().enumerate() {
        if let Some((p, n)) = m {
            web.points[v] = p;
            normals[v] = n;
        }
    }
}

/// Even out a mesh without changing how many triangles it has.
pub fn settle(web: &mut Web, rounds: u32, onto: &Onto) {
    let mut normals = web.points.par_iter().with_min_len(64).map_init(Scratch::default, |s, &p| onto(p, s).1).collect::<Vec<_>>();
    for _ in 0..rounds {
        flip(web, 4);
        // Each triangle keeps the size it has, or fine places would drift
        // apart into the coarse ones around them.
        let mut size: Vec<f64> = (0..web.points.len() as u32)
            .map(|v| {
                let (sum, n) = web.around(v).fold((0., 0.), |(s, n), h| (s + web.length(h), n + 1.));
                if n == 0. { 1. } else { sum / n }
            })
            .collect();
        size = average(web, &size);
        relax(web, &size, &mut normals, onto);
    }
    flip(web, 4);
}

/// Fix every edge that bends more sharply than `angle` in radians, and every
/// edge between triangles that `apart` tells apart.
pub fn hold(web: &mut Web, angle: f64, apart: impl Fn(u32, u32) -> bool) {
    let limit = libm::cos(angle);
    let mut list = vec![];
    for h in 0..web.halves() {
        let g = web.twin(h);
        if h < g && web.is_live(h / 3) {
            let (a, b) = (web.cross(h / 3).normalize_or_zero(), web.cross(g / 3).normalize_or_zero());
            if a.dot(b) < limit || apart(h / 3, g / 3) {
                list.push(h);
            }
        }
    }
    list.into_iter().for_each(|h| web.hold(h));
}

/// Fix the edges where the surface itself has a corner. The facets of a coarse
/// round shape bend as sharply as many real corners do, and with those fixed
/// every facet bulges on its own. What tells them apart is the surface's normal,
/// which turns all at once over a corner and hardly at all over a facet's edge.
pub fn hold_corners(web: &mut Web, onto: &Onto) {
    let limit = libm::cos(CREASE);
    let list: Vec<u32> = (0..web.halves())
        .into_par_iter()
        .with_min_len(GRAIN)
        .filter(|&h| h < web.twin(h) && web.is_live(h / 3))
        .map_init(Scratch::default, |near, h| {
            let sides = [h, web.twin(h)];
            let [a, b] = sides.map(|h| web.cross(h / 3).normalize_or_zero());
            if a.dot(b) >= limit {
                return None;
            }
            let bend = libm::acos(a.dot(b).clamp(-1., 1.));
            // The tip of a cone turns all at once too, so look beside both ends.
            let jumps = |v: u32| {
                let [m, n] = sides.map(|h| onto(web.point(v).lerp(region::center(web, h / 3), 0.05), near).1);
                libm::acos(m.dot(n).clamp(-1., 1.)) > 0.5 * bend
            };
            [web.from(h), web.to(h)].into_iter().all(jumps).then_some(h)
        })
        .flatten()
        .collect();
    list.into_iter().for_each(|h| web.hold(h));
}

/// Mean over the triangles of the smallest angle, and the smallest of all, in
/// degrees. Sixty is best.
#[cfg(test)]
pub fn quality(points: &[DVec3], triangles: &[[u32; 3]]) -> (f64, f64) {
    let least = |t: &[u32; 3]| {
        let p = t.map(|i| points[i as usize]);
        (0..3).map(|k| (p[(k + 1) % 3] - p[k]).angle_between(p[(k + 2) % 3] - p[k]).to_degrees()).fold(180., f64::min)
    };
    let all: Vec<f64> = triangles.iter().map(least).collect();
    (all.iter().sum::<f64>() / all.len().max(1) as f64, all.iter().copied().fold(180., f64::min))
}
