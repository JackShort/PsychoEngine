//! Parts nobody can see. Rays leave each part in every direction. If other
//! parts that move with it stop them all, it is hidden.
use crate::kernel::check::scene::Scene;
use glam::DVec3;
use rayon::prelude::*;

const SPOTS: usize = 40;
const DIRECTIONS: usize = 48;

pub fn find(scene: &Scene) -> Vec<usize> {
    let parts: Vec<usize> = scene.solid().collect();
    parts.into_par_iter().filter(|&i| hidden(scene, i)).collect()
}
fn hidden(scene: &Scene, i: usize) -> bool {
    let (body, world) = (&scene.items[i].body, scene.world[i]);
    // Something hidden lies within the box of what hides it.
    let Some(own) = scene.items[i].bounds else { return false };
    let others: Vec<usize> = scene.solid().filter(|&o| o != i && scene.rigid(i, o)).collect();
    let around = others
        .iter()
        .filter_map(|&o| scene.items[o].bounds)
        .reduce(crate::kernel::solid::Bounds::union)
        .is_some_and(|b| own.min.cmpge(b.min - 1e-9).all() && own.max.cmple(b.max + 1e-9).all());
    if !around {
        return false;
    }
    let far = scene.size * 2.;
    let step = body.triangles.len().div_ceil(SPOTS).max(1);
    (0..body.triangles.len()).step_by(step).all(|t| {
        let [a, b, c] = body.corners(t as u32);
        let n = world.matrix3 * body.normals[t];
        let from = world.transform_point3((a + b + c) / 3.) + n * 1e-5;
        (0..DIRECTIONS).all(|k| {
            let d = direction(k, DIRECTIONS);
            let d = if d.dot(n) < 0. { -d } else { d };
            scene.blocked(from, d, far, |o| o == i || others.contains(&o))
        })
    })
}
/// Even directions from the golden angle.
pub fn direction(k: usize, of: usize) -> DVec3 {
    let y = 1. - (k as f64 + 0.5) / of as f64 * 2.;
    let r = (1. - y * y).sqrt();
    let a = k as f64 * 2.399_963_229_728_653;
    DVec3::new(libm::cos(a) * r, y, libm::sin(a) * r)
}
