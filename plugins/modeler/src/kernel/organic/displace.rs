//! Seeded relief on any solid: weathered rock, bark, scales, dents.
use super::{
    field::{Scratch, Source},
    grain::grain,
    noise,
    reduce::open,
    region,
    remesh::{self, Wanted},
    thin,
    web::Web,
};
use crate::kernel::{
    csg::length,
    doc::{Relief, Stretch},
    fault::{Fault, Result},
    solid::{Solid, SurfaceKind},
};
use glam::DVec3;
use rayon::prelude::*;

/// Triangles that detail may use when the recipe does not ask for any.
const EASY: f64 = 40_000.;
/// Every later step has to carry them, and a cut through more takes minutes.
const MOST: f64 = 100_000.;
/// Triangle edges across a bump, and across the low ones layered on top of it.
const FINE: [f64; 2] = [4., 3.];
/// Longer bumps along a limb would leave its bends.
const LONGEST: f64 = 12.;

#[derive(Clone, Copy, Debug)]
pub struct Rough {
    /// Greatest height and depth.
    pub by: f64,
    /// Distance between bumps.
    pub size: f64,
    pub relief: Relief,
    pub seed: u32,
    /// Layers of ever smaller bumps.
    pub detail: Option<u32>,
    pub stretch: Stretch,
}

/// Where roughness goes that is too fine to be a shape.
const FINE_BUMPS: &str = "Fine roughness belongs in the material: `material(\"body\", \"iron\", { relief: \"cast\" })`, or `sand` or `hammered`.";

pub fn displace(solid: &Solid, r: &Rough) -> Result<Solid> {
    let Rough { by, size, .. } = *r;
    if !(by > 0. && by.is_finite() && size > 0. && size.is_finite()) {
        return Err(Fault::new("displace_size", format!("`by` and `size` must be above 0, not {by} and {size}.")).fix("displace(0.01, { size: 0.1 })"));
    }
    if by > size {
        return Err(Fault::new(
            "displace_steep",
            format!("Bumps {} high and only {} apart would fold over each other.{}", length(by), length(size), if size < 0.02 { format!(" {FINE_BUMPS}") } else { String::new() }),
        )
        .fix(format!("Use `size: {}` or more, or make them lower.", length(by * 2.))));
    }
    let (stretch, along) = match r.stretch {
        Stretch::Axes(s) => (DVec3::from_array(s), 1.),
        Stretch::Along(s) => (DVec3::ONE, s),
    };
    if !(stretch.is_finite() && stretch.min_element() > 0.) {
        return Err(Fault::new("displace_stretch", "Every number in `stretch` must be above 0.").fix("stretch: [1, 4, 1]"));
    }
    if !(1. ..=LONGEST).contains(&along) {
        return Err(Fault::new("displace_stretch", format!("`stretch` along the limbs goes from 1 to {LONGEST}, not {along}.")).fix("stretch: 5"));
    }
    if r.detail.is_some_and(|d| !(1..=6).contains(&d)) {
        return Err(Fault::new("displace_detail", "`detail` is a number of layers from 1 to 6.").fix("detail: 3"));
    }
    let source = Source::new(solid);
    let thick = thin::thinnest(&thin::probes(&source));
    if by > 0.45 * thick {
        return Err(Fault::new(
            "displace_too_deep",
            format!("Relief {} deep would break through walls that are {} thick.", length(by), length(thick)),
        )
        .fix(format!("Use at most {}, or displace the thick part before joining thin ones.", length(0.4 * thick))));
    }
    let area = solid.area();
    let edge = |layers: u32| size * stretch.min_element() / f64::from(1u32 << (layers - 1)) / FINE[usize::from(layers > 1)];
    let count = |layers: u32| area / (0.43 * edge(layers) * edge(layers));
    let layers = r.detail.unwrap_or_else(|| (1..=4).rev().find(|&l| count(l) <= EASY).unwrap_or(1));
    if count(layers) > MOST {
        return Err(Fault::new(
            "displace_too_fine",
            format!("Bumps of {} over {area:.2} m² with {layers} layers need {:.0} triangles. The limit is {MOST}. {FINE_BUMPS}", length(size), count(layers)),
        )
        .fix({
            // Fewer layers keep the big bumps where they were.
            let fewer = (1..layers).rev().find(|&l| count(l) <= MOST).map_or(String::new(), |l| format!("detail: {l}, or "));
            // In metres, two digits, rounded up.
            let least = size * (count(layers) / MOST).sqrt();
            let mut scale = 1.;
            while least * scale < 10. && scale < 1e9 {
                scale *= 10.;
            }
            format!("{fewer}size: {}", (least * scale).ceil() / scale)
        }));
    }
    let mut web = open(solid, "displace")?;
    let onto = |p: DVec3, s: &mut Scratch| source.project(p, s.hint()).map_or((p, DVec3::Y), |(q, n, _)| (q, n));
    remesh::hold_corners(&mut web, &onto);
    let edge = edge(layers);
    remesh::remesh(&mut web, &Wanted { error: edge, shortest: edge, longest: edge, rounds: 2 }, &onto);
    // Surfaces are looked up where the triangles were before they moved.
    let still = web.clone();
    let ways = normals(&web);
    let runs = if along > 1. { grain(&web, &ways, size / edge) } else { vec![DVec3::ZERO; ways.len()] };
    web.points
        .par_iter_mut()
        .zip(ways.par_iter().zip(&runs))
        .for_each(|(p, (n, run))| *p += *n * (by * height(*p / (stretch * size), *run, along, r, layers)));
    let mut surfaces = solid.surfaces.clone();
    surfaces.iter_mut().for_each(|s| s.kind = SurfaceKind::Free);
    let mut out = region::solid(still, surfaces, |p, s| source.project(p, s.hint()).map_or(0, |(_, _, t)| source.surface(t)));
    out.points = web.finish().0;
    Ok(out)
}

fn height(p: DVec3, run: DVec3, along: f64, r: &Rough, layers: u32) -> f64 {
    let hills = |q, seed| if along > 1. { noise::streaks(q, run, along, seed) } else { noise::hills(q, seed) };
    let (mut sum, mut size, mut part, mut total) = (0., 1., 1., 0.);
    for k in 0..layers {
        // Each layer starts elsewhere, so they never line up.
        let q = p * size + DVec3::splat(f64::from(k) * 17.3);
        let seed = u64::from(r.seed) << 8 | u64::from(k);
        sum += part
            * match r.relief {
                Relief::Soft => hills(q, seed) * 1.4,
                Relief::Ridged => 1. - 4. * hills(q, seed).abs(),
                // Plates only once. Smaller layers roughen them.
                Relief::Plates if k == 0 => {
                    let t = (noise::plates(q, run, along, seed) * 2.5).min(1.);
                    t * t * (3. - 2. * t) * 2. - 1.
                }
                Relief::Plates => hills(q, seed) * 0.8,
            };
        total += part;
        size *= 2.;
        part *= 0.5;
    }
    (sum / total.min(1.5)).clamp(-1., 1.)
}

/// Normals weighted by the angle each face has at the point.
pub(super) fn normals(web: &Web) -> Vec<DVec3> {
    (0..web.points.len() as u32)
        .into_par_iter()
        .map(|v| {
            let turn = |h: u32| {
                let (a, b) = (web.point(web.to(h)) - web.point(v), web.point(web.to(super::web::next(h))) - web.point(v));
                web.cross(h / 3).normalize_or_zero() * libm::atan2(a.cross(b).length(), a.dot(b))
            };
            web.ring(v).into_iter().map(turn).sum::<DVec3>().normalize_or_zero()
        })
        .collect()
}
