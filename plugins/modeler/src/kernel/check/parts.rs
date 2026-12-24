//! What can be said about one part alone: holes, volume, thin walls, slivers.
use super::{
    Finding, Level,
    body::{Body, Hit},
    scene::Scene,
    text::{self, count, length, names},
};
use crate::kernel::solid::Closure;
use glam::DVec3;
use rayon::prelude::*;

/// Rays spent looking for thin walls in one part.
const RAYS: usize = 1500;
/// A thin place narrower than this share of its part is not worth a word.
const SPECK: f64 = 5e-3;
/// A triangle narrower than this shades badly, in metres.
const NARROW: f64 = 1e-6;

#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub volume: f64,
    pub closure: Closure,
    /// Middle of an open edge, in model space.
    pub hole: Option<DVec3>,
    pub wall: Option<Wall>,
    pub slivers: usize,
}
#[derive(Clone, Copy, Debug)]
pub struct Wall {
    /// Thinnest place found, in metres.
    pub thickness: f64,
    pub at: DVec3,
    /// Share of the sampled surface that is this thin, within a factor of two.
    pub share: f64,
    /// Rough width of that place, in metres.
    pub across: f64,
}

/// A wall thinner than this is worth a word in a part of this size.
fn limit(diagonal: f64) -> f64 {
    (diagonal * 2e-3).clamp(2e-4, 1e-3)
}
/// Whether two faces that lean toward each other meet in an edge or a point, as
/// at the tip of a blade. `at` is halfway between them and `m`, `n` face out.
/// Walks the way they lean until the solid ends.
fn tapers(body: &Body, mut at: DVec3, m: DVec3, n: DVec3, thickness: f64) -> bool {
    let lean = m + n;
    let Some(way) = lean.try_normalize().filter(|_| lean.length() > 1e-4) else { return false };
    let across = (m - n).normalize_or_zero();
    // Straight faces would meet about this far on.
    let stride = thickness / lean.length() * 0.2;
    let mut last = thickness;
    for _ in 0..12 {
        at += way * stride;
        let [up, down] = [across, -across].map(|d| body.ray(at, d, 0., thickness * 2.));
        let (Some(up), Some(down)) = (up, down) else { return last < thickness * 0.5 };
        let out = |h: &Hit, d: DVec3| body.normals[h.triangle as usize].dot(d) < 0.;
        if out(&up, across) || out(&down, -across) {
            return last < thickness * 0.5;
        }
        last = up.distance + down.distance;
        if last > thickness * 1.01 {
            return false;
        }
        at += across * (up.distance - down.distance) * 0.5;
    }
    last < thickness * 0.1
}

pub fn measure(scene: &Scene) -> Vec<Stats> {
    (0..scene.items.len()).into_par_iter().map(|i| scene.kept("modeler check part", &[i], &[], || one(scene, i))).collect()
}
fn one(scene: &Scene, i: usize) -> Stats {
    let (part, body) = (scene.part(i), &scene.items[i].body);
    let mut out = Stats { volume: part.solid.volume(), ..Stats::default() };
    if !body.closed {
        out.closure = part.solid.closure();
        out.hole = body.twins.iter().enumerate().find_map(|(t, twins)| {
            let k = twins.iter().position(|&x| x == u32::MAX)?;
            let c = body.corners(t as u32);
            Some(scene.world[i].transform_point3((c[k] + c[(k + 1) % 3]) * 0.5))
        });
    }
    for t in 0..body.triangles.len() {
        let [a, b, c] = body.corners(t as u32);
        let longest = a.distance(b).max(b.distance(c)).max(c.distance(a));
        out.slivers += usize::from((b - a).cross(c - a).length() < NARROW * longest);
    }
    let mut samples: Vec<(f64, f64, DVec3)> = vec![];
    let step = body.triangles.len().div_ceil(RAYS).max(1);
    let low = limit(scene.items[i].diagonal);
    for t in (0..body.triangles.len()).step_by(step) {
        let [a, b, c] = body.corners(t as u32);
        let (from, n) = ((a + b + c) / 3., body.normals[t]);
        let area = (b - a).cross(c - a).length();
        // Only a facing wall counts. The tip of a wedge is meant to be thin.
        if let Some(hit) = body.ray(from, -n, 1e-7, f64::INFINITY)
            && body.normals[hit.triangle as usize].dot(n) < -0.9
            && !(hit.distance < low && tapers(body, from - n * hit.distance * 0.5, n, body.normals[hit.triangle as usize], hit.distance))
        {
            samples.push((hit.distance, area, from - n * hit.distance * 0.5));
        }
    }
    if let Some(&(thickness, _, at)) = samples.iter().min_by(|a, b| a.0.total_cmp(&b.0)) {
        let total: f64 = samples.iter().map(|s| s.1).sum();
        let thin: f64 = samples.iter().filter(|s| s.0 <= thickness * 2.).map(|s| s.1).sum();
        out.wall = Some(Wall { thickness, at: scene.world[i].transform_point3(at), share: thin / total.max(1e-300), across: (thin * 0.5 * step as f64).sqrt() });
    }
    out
}

pub fn findings(scene: &Scene, stats: &[Stats]) -> Vec<Finding> {
    let mut out = vec![];
    let mut thin: Vec<(usize, Wall)> = vec![];
    let mut slivers: Vec<(usize, usize)> = vec![];
    for (i, s) in stats.iter().enumerate() {
        let (name, body) = (scene.name(i), &scene.items[i].body);
        if body.is_empty() {
            out.push(
                Finding::new(Level::Problem, "part_empty", format!("`{name}` has no geometry."))
                    .fix("A cut may have removed all of it. Check the size and place of its tools, or drop the part.")
                    .parts([name]),
            );
            continue;
        }
        if !body.closed {
            let n = s.closure.open.max(1);
            out.push(
                Finding::new(
                    Level::Problem,
                    "part_open",
                    format!("`{name}` is not closed. It has {} without a neighbouring face.", count(n, "edge")),
                )
                .fix("Shapes and cuts always close, so look at a `mesh` with a missing or reversed face near the marked point.")
                .parts([name])
                .at(s.hole),
            );
        } else if s.volume <= 0. {
            out.push(
                Finding::new(Level::Problem, "part_inside_out", format!("The faces of `{name}` point inward."))
                    .fix("List the corners of its `mesh` faces counter-clockwise as seen from outside.")
                    .parts([name]),
            );
        }
        if let Some(w) = s.wall
            && w.thickness < limit(scene.items[i].diagonal)
            && w.share < 0.5
            // A speck on a house is nothing that anyone will see.
            && w.across > scene.items[i].diagonal * SPECK
        {
            thin.push((i, w));
        }
        if s.slivers > 8 && s.slivers * 20 > body.triangles.len() {
            slivers.push((i, s.slivers));
        }
    }
    for family in text::group(thin, |t| text::stem(scene.name(t.0))) {
        let who: Vec<&str> = family.iter().map(|t| scene.name(t.0)).collect();
        let worst = family.iter().min_by(|a, b| a.1.thickness.total_cmp(&b.1.thickness)).map(|t| t.1);
        let Some(worst) = worst else { continue };
        out.push(
            Finding::new(
                Level::Warning,
                "thin_wall",
                format!("{} narrows to {} at one place, thinner than the rest of it.", names(&who), length(worst.thickness)),
            )
            .fix("A cut or shell comes too close to the surface there. Move or shrink it so at least 1 mm stays, or let it break through.")
            .parts(who)
            .at(Some(worst.at)),
        );
    }
    if !slivers.is_empty() {
        let who: Vec<&str> = slivers.iter().map(|s| scene.name(s.0)).collect();
        let n: usize = slivers.iter().map(|s| s.1).sum();
        out.push(
            Finding::new(
                Level::Note,
                "thin_triangles",
                format!("{} in {} are too narrow to shade well.", count(n, "triangle"), names(&who)),
            )
            .fix("Avoid cuts that miss an existing edge by less than a millimetre. Line them up or move them apart.")
            .parts(who),
        );
    }
    out
}
