//! Faces of two parts in one plane that look the same way. The renderer cannot
//! tell which is in front, so they flicker.
use super::hidden;
use crate::kernel::check::{scene::Scene, tri};
use glam::DVec3;
use rayon::prelude::*;

/// Planes closer than this fight for the same depth.
const PLANE: f64 = 2e-4;

/// The largest shared pieces of two parts that are looked at.
const PIECES: usize = 64;
/// Directions tried from a face to see whether anything shows it.
const RAYS: usize = 32;

#[derive(Clone, Copy, Debug)]
pub struct Flush {
    pub parts: [usize; 2],
    pub area: f64,
    pub at: DVec3,
    pub normal: DVec3,
    /// Both show one plain material, so the flicker cannot be seen yet.
    pub same: bool,
}

pub fn find(scene: &Scene) -> Vec<Flush> {
    scene.close(PLANE).into_par_iter().filter_map(|[a, b]| flush(scene, a, b)).collect()
}
fn flush(scene: &Scene, a: usize, b: usize) -> Option<Flush> {
    let (p, q) = (&scene.items[a].body, &scene.items[b].body);
    let place = Scene::place(&scene.world, a, b);
    let bottom = scene.bounds?.min.y;
    // Each shared piece: area, middle, normal and whether the materials agree.
    let mut pieces: Vec<(f64, DVec3, DVec3, bool)> = vec![];
    p.pairs(q, &place, PLANE, |_, _| true, |s, t| {
        let (m, n) = (p.normals[s as usize], place.matrix3 * q.normals[t as usize]);
        if m.dot(n) < 0.9999 {
            return true;
        }
        let (x, y) = (p.corners(s), q.corners(t).map(|c| place.transform_point3(c)));
        if x.iter().any(|c| (*c - y[0]).dot(n).abs() > PLANE) {
            return true;
        }
        if let Some((piece, at)) = tri::shared(x, y, n) {
            let at = scene.world[a].transform_point3(at);
            let n = scene.world[a].matrix3 * n;
            // Nobody sees the underside of what stands on the ground.
            if n.y < -0.99 && at.y - bottom < PLANE {
                return true;
            }
            let kind = |i: usize, t: u32| {
                let part = scene.part(i);
                part.solid.surfaces[part.solid.owner[t as usize] as usize].material.or(part.material)
            };
            pieces.push((piece, at, n, kind(a, s) == kind(b, t)));
        }
        true
    });
    let least = scene.items[a].area.min(scene.items[b].area) * 5e-3;
    let sum = |pieces: &[(f64, DVec3, DVec3, bool)]| pieces.iter().map(|p| p.0).sum::<f64>();
    if sum(&pieces) <= least.max(1e-6) {
        return None;
    }
    // Buried faces cannot flicker.
    pieces.sort_by(|x, y| y.0.total_cmp(&x.0));
    pieces.truncate(PIECES);
    pieces.retain(|&(_, at, n, _)| shows(scene, a, b, at, n));
    let area = sum(&pieces);
    let &(_, at, normal, same) = pieces.first()?;
    (area > least.max(1e-6)).then_some(Flush { parts: [a, b], area, at, normal, same })
}

/// Whether anyone could see this spot on the faces of `a` and `b`. Not when it
/// lies inside another part, right behind one, or in a small sealed gap. The
/// inside of a room or a chest counts as seen.
fn shows(scene: &Scene, a: usize, b: usize, at: DVec3, normal: DVec3) -> bool {
    let fixed = |i: usize| i != a && i != b && scene.rigid(a, i) && scene.rigid(b, i);
    let out = at + normal * 1e-5;
    let inside = scene.solid().filter(|&i| i != a && i != b).any(|i| {
        let within = scene.items[i].bounds.is_some_and(|b| out.cmpge(b.min).all() && out.cmple(b.max).all());
        let body = &scene.items[i].body;
        within && body.closed && body.nearest(scene.world[i].inverse().transform_point3(out), f64::INFINITY).is_some_and(|n| n.signed < 0.)
    });
    if inside || scene.blocked(at - normal * 1e-6, normal, 2e-3, |i| i != a && i != b) {
        return false;
    }
    let reach = scene.size * 0.05;
    !(0..RAYS).all(|k| {
        let d = hidden::direction(k, RAYS);
        let d = if d.dot(normal) < 0. { -d } else { d };
        scene.blocked(out, d, reach, |i| i == a || i == b || fixed(i))
    })
}
