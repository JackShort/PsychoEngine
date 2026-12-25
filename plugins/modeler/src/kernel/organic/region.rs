//! Names and materials on a mesh whose triangles are being replaced. Lines
//! that must survive become fixed edges, and everything within them is painted
//! alike again at the end.
use super::{field::Scratch, remesh, web::Web};
use crate::kernel::{edges::CREASE, solid::Solid};
use glam::DVec3;
use rayon::prelude::*;

const NONE: u32 = u32::MAX;

/// Cut the triangles along the line where the material changes, so paint ends
/// in a clean line and not in a saw blade.
pub fn part<T: PartialEq + Copy + Send + Sync>(web: &mut Web, paint: impl Fn(DVec3, &mut Scratch) -> T + Sync) {
    let mut of: Vec<Option<T>> = web.points.par_iter().map_init(Scratch::default, |s, &p| Some(paint(p, s))).collect();
    let cuts: Vec<(u32, u32, DVec3)> = (0..web.halves())
        .into_par_iter()
        .filter(|&h| web.from(h) < web.to(h) && of[web.from(h) as usize] != of[web.to(h) as usize])
        .map_init(Scratch::default, |s, h| {
            let (u, v) = (web.from(h), web.to(h));
            let (a, b) = (web.point(u), web.point(v));
            let (mut lo, mut hi) = (0f64, 1f64);
            for _ in 0..8 {
                let t = (lo + hi) * 0.5;
                if Some(paint(a.lerp(b, t), s)) == of[u as usize] { lo = t } else { hi = t }
            }
            // Splitting renumbers half edges, so remember them by their ends.
            (u, v, a.lerp(b, ((lo + hi) * 0.5).clamp(0.05, 0.95)))
        })
        .collect();
    for (a, b, at) in cuts {
        if let Some(h) = web.ring(a).into_iter().find(|&h| web.to(h) == b) {
            web.split(h, at);
            of.push(None);
        }
    }
    let side: Vec<Option<T>> = (0..web.triangles.len())
        .into_par_iter()
        .map_init(Scratch::default, |s, t| web.triangles[t].iter().find_map(|&v| of[v as usize]).or_else(|| Some(paint(center(web, t as u32), s))))
        .collect();
    remesh::hold(web, CREASE, |s, t| side[s as usize] != side[t as usize]);
}
pub fn center(web: &Web, t: u32) -> DVec3 {
    web.triangles[t as usize].iter().map(|&v| web.point(v)).sum::<DVec3>() / 3.
}

/// A single sharp edge on its own is noise, not a feature.
pub fn loosen(web: &mut Web) {
    let lone = |h: &u32| web.fixed[*h as usize] && web.held(web.from(*h)) == 1 && web.held(web.to(*h)) == 1;
    let lone: Vec<u32> = (0..web.halves()).filter(lone).collect();
    lone.into_iter().for_each(|h| web.fixed[h as usize] = false);
}

/// Triangles connected without crossing a fixed edge.
fn regions(web: &Web) -> (Vec<u32>, usize) {
    let mut of = vec![NONE; web.triangles.len()];
    let mut count = 0;
    for seed in 0..of.len() as u32 {
        if of[seed as usize] != NONE || !web.is_live(seed) {
            continue;
        }
        let mut stack = vec![seed];
        of[seed as usize] = count;
        while let Some(t) = stack.pop() {
            for h in t * 3..t * 3 + 3 {
                let u = web.twin(h) / 3;
                if !web.fixed[h as usize] && of[u as usize] == NONE {
                    of[u as usize] = count;
                    stack.push(u);
                }
            }
        }
        count += 1;
    }
    (of, count as usize)
}

/// Finish a mesh as a solid. `label` tells the surface at a point. Everything
/// within fixed lines gets the material that most of it has, so paint cannot
/// spill over by a triangle.
pub fn solid(web: Web, surfaces: Vec<crate::kernel::Surface>, label: impl Fn(DVec3, &mut Scratch) -> u32 + Sync) -> Solid {
    let paint = |s: u32| surfaces[s as usize].material;
    let n = web.triangles.len() as u32;
    let mut own: Vec<u32> = (0..n).into_par_iter().map_init(Scratch::default, |s, t| if web.is_live(t) { label(center(&web, t), s) } else { 0 }).collect();
    if surfaces.windows(2).any(|w| w[0].material != w[1].material) {
        let (of, count) = regions(&web);
        let mut area = vec![vec![0.; surfaces.len()]; count];
        for t in (0..n).filter(|&t| web.is_live(t)) {
            area[of[t as usize] as usize][own[t as usize] as usize] += web.cross(t).length();
        }
        let most = |x: &dyn Fn(u32) -> f64| (0..surfaces.len() as u32).fold(0, |m, s| if x(s) > x(m) { s } else { m });
        // The surface that stands for each region.
        let best: Vec<u32> = area
            .iter()
            .map(|a| {
                let total = |s: u32| (0..surfaces.len() as u32).filter(|&r| paint(r) == paint(s)).map(|r| a[r as usize]).sum();
                let lead = most(&total);
                most(&|s| if paint(s) == paint(lead) { a[s as usize] } else { -1. })
            })
            .collect();
        for t in (0..n as usize).filter(|&t| of[t] != NONE) {
            let lead = best[of[t] as usize];
            if paint(own[t]) != paint(lead) {
                own[t] = lead;
            }
        }
    }
    let owner = (0..n).filter(|&t| web.is_live(t)).map(|t| own[t as usize]).collect();
    let (points, triangles) = web.finish();
    let mut out = Solid { points, triangles, owner, surfaces };
    out.retain(|_, _| true);
    out
}
