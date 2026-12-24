//! Bring a solid to a number of triangles, spending them where the surface
//! bends. The engine's importer has a simplifier too (meshopt), for levels of
//! detail. Measured on a dog, a character and a tree, that one strays about
//! half as far again at the same count, loses 1 to 16 percent of the volume,
//! and opened the surface of the tree. A model that is still being built has
//! to stay closed, so this one does.
use super::{
    field::{Scratch, Source},
    region,
    quadric, remesh,
    web::Web,
};
use crate::kernel::{
    edges::CREASE,
    fault::{Fault, Result},
    solid::{Solid, SurfaceKind},
};
use glam::DVec3;
use rayon::prelude::*;

pub const LEAST: u32 = 20;

pub fn reduce(solid: &Solid, triangles: u32) -> Result<Solid> {
    if triangles < LEAST {
        return Err(Fault::new("reduce_too_few", format!("A solid needs at least {LEAST} triangles, not {triangles}.")).fix("reduce(500)"));
    }
    if solid.triangles.len() <= triangles as usize {
        return Ok(solid.clone());
    }
    let target = triangles as usize;
    let source = Source::new(solid);
    let mut web = open(solid, "reduce")?;
    let onto = |p: DVec3, s: &mut Scratch| source.project(p, s.hint()).map_or((p, DVec3::Y), |(q, n, _)| (q, n));
    if !quadric::simplify(&mut web, target) {
        let least = web.len() as u32;
        return Err(Fault::new("reduce_too_few", format!("This shape falls apart below about {least} triangles, so it cannot have {triangles}. Its paint lines and holes need that many."))
            .fix(format!("reduce({})", (least + least / 10).next_multiple_of(10))));
    }
    // So few facets carry the form in their edges, round ones too.
    remesh::hold(&mut web, CREASE, |_, _| false);
    remesh::settle(&mut web, 3, &onto);
    fill(&mut web, solid.volume(), &onto);
    let mut surfaces = solid.surfaces.clone();
    surfaces.iter_mut().for_each(|s| s.kind = SurfaceKind::Free);
    Ok(region::solid(web, surfaces, |p, s| source.project(p, s.hint()).map_or(0, |(_, _, t)| source.surface(t))))
}

/// An editable copy with its paint lines fixed.
pub(super) fn open(solid: &Solid, verb: &str) -> Result<Web> {
    let mut clean = solid.clone();
    clean.weld(crate::kernel::solid::WELD);
    let paint = |t: u32| clean.surfaces[clean.owner[t as usize] as usize].material;
    let Some(mut web) = Web::new(clean.points.clone(), clean.triangles.clone()) else {
        return Err(Fault::new(
            "touching_edges",
            format!("Cannot {verb} this shape, because two parts of it touch along an edge or at a single point."),
        )
        .fix("Overlap those parts by a few millimetres, or move them apart."));
    };
    remesh::hold(&mut web, std::f64::consts::PI, |a, b| paint(a) != paint(b));
    Ok(web)
}

/// Flat triangles cut the corners of a curve, so a coarse limb is thinner than
/// the fine one. Push the points out until the volume is right again.
fn fill(web: &mut Web, volume: f64, onto: &remesh::Onto) {
    let middle = web.points.iter().sum::<DVec3>() / web.points.len().max(1) as f64;
    let measure = |web: &Web| {
        let one = |t: u32| {
            let [a, b, c] = web.triangles[t as usize].map(|v| web.point(v) - middle);
            a.dot(b.cross(c)) / 6.
        };
        (0..web.triangles.len() as u32).filter(|&t| web.is_live(t)).map(one).sum::<f64>()
    };
    let missing = volume - measure(web);
    // Each point moves with how far its neighbours fall below its tangent.
    let moves: Vec<DVec3> = (0..web.points.len() as u32)
        .into_par_iter()
        .with_min_len(256)
        .map_init(Scratch::default, |near, v| {
            if !web.uses(v) || web.held(v) > 0 {
                return DVec3::ZERO;
            }
            let (p, n) = (web.point(v), onto(web.point(v), near).1);
            let ring = web.ring(v);
            n * (ring.iter().map(|&h| (p - web.point(web.to(h))).dot(n)).sum::<f64>() / ring.len() as f64)
        })
        .collect();
    let before = web.points.clone();
    let shift = |web: &mut Web, by: f64| {
        for ((p, q), m) in web.points.iter_mut().zip(&before).zip(&moves) {
            *p = *q + *m * by;
        }
    };
    shift(web, 0.25);
    let gain = (measure(web) - (volume - missing)) / 0.25;
    // Half of that drop puts an even mesh in balance. Never much more.
    shift(web, if gain.abs() < 1e-300 { 0. } else { (missing / gain).clamp(0., 0.6) });
}
