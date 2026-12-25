//! Give every textured triangle its own place in one square image. Owner:
//! materials.
//!
//! The crate `unwrap` cuts each solid into charts, lays them flat and fits
//! them into the square. Every chart gets the same number of texels for a
//! metre, unless its part asks for more. Equal parts share their charts, so copies
//! cost nothing and still share one mesh in the export.
#[cfg(test)]
mod tests;

pub use unwrap::Chart;
use unwrap::pack;

use crate::kernel::{
    fault::{Fault, Result},
    model::Model,
};
use glam::DVec3;
use rayon::prelude::*;
use std::collections::BTreeMap;

/// The corners of each triangle of one solid, from 0 to 1, v down.
pub type Uvs = Vec<[[f32; 2]; 3]>;

#[derive(Clone, Debug, Default)]
pub struct Layout {
    /// For each part. A part without texture has an empty list, and triangles
    /// without texture lie in the corner at zero.
    pub uvs: Vec<Uvs>,
    /// The part whose charts each part uses. Its own number when it has some.
    pub twin: Vec<usize>,
    /// The charts of each part that has its own.
    pub charts: Vec<Vec<Chart>>,
    /// Charts that have no place, because they show another image.
    pub loose: Vec<Vec<bool>>,
    /// How much of the square one metre takes, for a part of weight one.
    pub density: f64,
    /// Share of the square that charts cover.
    pub filled: f64,
    /// Square metres that charts cover, before they are fitted to the square.
    /// A part of weight two counts four times, equal parts once, and what
    /// nobody sees hardly at all.
    pub area: f64,
}

/// Charts of parts that did not change, so that an edit unfolds only what it
/// touched.
#[derive(Default)]
pub struct Kept {
    charts: BTreeMap<[u8; 32], Vec<Chart>>,
}
fn key(p: &crate::kernel::model::Part, take: &dyn Fn(Option<u32>) -> bool, limit: f64, weight: f64) -> [u8; 32] {
    let s = &p.solid;
    let mut bytes: Vec<u8> = Vec::with_capacity(s.points.len() * 24 + s.triangles.len() * 16 + 64);
    [s.points.len(), s.triangles.len()].iter().for_each(|n| bytes.extend((*n as u64).to_le_bytes()));
    s.points.iter().for_each(|p| p.to_array().iter().for_each(|x| bytes.extend(x.to_le_bytes())));
    s.triangles.iter().flatten().chain(&s.owner).for_each(|x| bytes.extend(x.to_le_bytes()));
    // Charts end where the material changes, so tell materials apart, but not
    // by their number.
    let mut seen: Vec<Option<u32>> = vec![];
    for f in &s.surfaces {
        let m = f.material.or(p.material);
        let at = seen.iter().position(|x| *x == m).unwrap_or_else(|| {
            seen.push(m);
            seen.len() - 1
        });
        bytes.extend([f.kind as u8, u8::from(take(m))]);
        bytes.extend((at as u32).to_le_bytes());
    }
    [limit, weight].iter().for_each(|x| bytes.extend(x.to_le_bytes()));
    *blake3::hash(&bytes).as_bytes()
}

/// `take` says whether a material gets texture. `weight` is each part's share
/// of sharpness, 1 for the usual.
pub fn unwrap(model: &Model, take: &(dyn Fn(Option<u32>) -> bool + Sync), weight: &[f64]) -> Result<Layout> {
    unwrap_with(model, take, weight, &[], &|_, _| false, &|_, _| true, None, &mut Kept::default())
}
/// How sharp a chart that nobody sees is, against the others.
const HIDDEN: f64 = 0.25;
/// The same, reusing charts from the last call. `buried` marks the triangles
/// of each part that nobody sees, and charts that `aside` picks get no place.
/// Equal parts share charts only if they are `alike`, that is, wear the same
/// signs. `atlas` is the size of the image in texels, when that is settled.
#[allow(clippy::too_many_arguments)]
pub fn unwrap_with(
    model: &Model,
    take: &(dyn Fn(Option<u32>) -> bool + Sync),
    weight: &[f64],
    buried: &[Vec<bool>],
    aside: &(dyn Fn(usize, &Chart) -> bool + Sync),
    alike: &(dyn Fn(usize, usize) -> bool + Sync),
    atlas: Option<u64>,
    kept: &mut Kept,
) -> Result<Layout> {
    let parts = &model.parts;
    let heavy = |i: usize| weight.get(i).copied().unwrap_or(1.);
    let paint = |i: usize| parts[i].solid.surfaces.iter().map(move |s| s.material.or(parts[i].material));
    let skinned = |i: usize| model.skeleton.as_ref().is_some_and(|s| s.weights.contains_key(&i));
    let twin: Vec<usize> = (0..parts.len())
        .map(|i| {
            let same = |j: usize| {
                (std::sync::Arc::ptr_eq(&parts[i].solid, &parts[j].solid) || same_shape(&parts[i].solid, &parts[j].solid))
                    && paint(i).eq(paint(j))
                    && heavy(i) == heavy(j)
                    && alike(i, j)
            };
            (0..i).find(|&j| !skinned(i) && !skinned(j) && same(j)).unwrap_or(i)
        })
        .collect();
    let area = area(model, take, weight, &|i| twin[i] == i);
    // Longer than this, a chart would have to be squeezed to fit the square.
    // In steps, so that a small edit elsewhere leaves a part's charts alone.
    let limit = (area * 1.3).sqrt() * 1.5;
    let limit = libm::exp2((libm::log2(limit.max(1e-9)) * 2.).round() / 2.);
    let keys: Vec<[u8; 32]> = (0..parts.len()).into_par_iter().map(|i| key(&parts[i], &take, limit, heavy(i))).collect();
    let mut charts: Vec<Vec<Chart>> = (0..parts.len())
        .into_par_iter()
        .map(|i| {
            if twin[i] != i || parts[i].solid.is_empty() {
                return vec![];
            }
            if let Some(list) = kept.charts.get(&keys[i]) {
                return list.clone();
            }
            let s = &parts[i].solid;
            let mut list = unwrap::charts(s.shape(&s.kinds()), &|o| take(s.surfaces[o as usize].material.or(parts[i].material)), limit / heavy(i));
            list.par_iter_mut().for_each(|c| c.settle(heavy(i)));
            list
        })
        .collect();
    kept.charts = (0..parts.len()).filter(|&i| twin[i] == i).map(|i| (keys[i], charts[i].clone())).collect();
    let loose: Vec<Vec<bool>> = charts.par_iter().enumerate().map(|(i, list)| list.par_iter().map(|c| aside(i, c)).collect()).collect();
    // Equal parts share their charts, so all of them must hide one.
    let hides = |i: usize, t: u32| {
        (0..parts.len()).filter(|&j| twin[j] == i).all(|j| buried.get(j).and_then(|b| b.get(t as usize)) == Some(&true))
    };
    if !buried.is_empty() {
        charts.par_iter_mut().enumerate().for_each(|(i, list)| {
            for c in list.iter_mut().filter(|c| c.triangles.iter().all(|&t| hides(i, t))) {
                c.uv.iter_mut().flatten().chain(c.outline.iter_mut().flatten()).for_each(|p| *p *= HIDDEN);
            }
        });
    }
    let owner: Vec<(usize, usize)> =
        charts.iter().enumerate().flat_map(|(i, c)| (0..c.len()).map(move |k| (i, k))).filter(|&(i, k)| !loose[i][k]).collect();
    let crowd = || {
        Fault::new("too_many_charts", format!("The surface falls into {} pieces, too many for one texture.", owner.len()))
            .fix("Use smooth shapes with fewer loose triangles, or finish({ bake: false }).")
    };
    if owner.len() > 60_000 {
        return Err(crowd());
    }
    let pieces: Vec<pack::Piece> = owner.par_iter().map(|&(i, k)| pack::Piece::of(&charts[i][k])).collect();
    let (density, places) = pack::pack(&pieces, atlas).ok_or_else(crowd)?;
    let mut uvs: Vec<Uvs> = (0..parts.len())
        .map(|i| if charts[i].is_empty() { vec![] } else { vec![[[0.; 2]; 3]; parts[i].solid.triangles.len()] })
        .collect();
    for (&(i, k), place) in owner.iter().zip(&places) {
        let chart = &charts[i][k];
        for (&t, uv) in chart.triangles.iter().zip(&chart.uv) {
            // Images count rows downwards, so turn the chart over once.
            uvs[i][t as usize] = uv.map(|p| {
                let q = place.apply(p) / pack::GRID as f64;
                [q.x as f32, (1. - q.y) as f32]
            });
        }
    }
    for i in 0..parts.len() {
        if twin[i] != i {
            uvs[i] = uvs[twin[i]].clone();
        }
    }
    let grid = pack::GRID as f64;
    let area = pieces.iter().map(|p| p.area).sum::<f64>();
    let filled = area * density * density / (grid * grid);
    Ok(Layout { uvs, twin, charts, loose, density: density / grid, filled, area })
}

/// Square metres that need a place, of the parts that `own` picks, with a
/// sharper part counting for more.
pub fn area(model: &Model, take: &(dyn Fn(Option<u32>) -> bool + Sync), weight: &[f64], own: &(dyn Fn(usize) -> bool + Sync)) -> f64 {
    let covered = |i: usize| -> f64 {
        let (part, heavy) = (&model.parts[i], weight.get(i).copied().unwrap_or(1.));
        let s = &part.solid;
        let on = |t: &usize| take(s.surfaces[s.owner[*t] as usize].material.or(part.material));
        (0..s.triangles.len()).filter(on).map(|t| s.cross(t).length() * 0.5).sum::<f64>() * heavy * heavy
    };
    (0..model.parts.len()).into_par_iter().filter(|&i| own(i)).map(covered).collect::<Vec<_>>().iter().sum()
}

/// The same solid but for rounding: a part keeps its shape wherever it is, and
/// the last digits of its points depend on that.
pub fn same_shape(a: &crate::kernel::Solid, b: &crate::kernel::Solid) -> bool {
    const NEAR: f64 = 1e-7;
    let near = |a: DVec3, b: DVec3| (a - b).abs().max_element() < NEAR;
    let surface = |(a, b): (&crate::kernel::solid::Surface, &crate::kernel::solid::Surface)| {
        a.name == b.name && a.kind == b.kind && a.material == b.material
            && match (a.grain, b.grain) {
                (Some(a), Some(b)) => near(a, b),
                (a, b) => a == b,
            }
    };
    a.points.len() == b.points.len()
        && a.surfaces.len() == b.surfaces.len()
        && a.points.iter().zip(&b.points).all(|(a, b)| near(*a, *b))
        && a.triangles == b.triangles
        && a.owner == b.owner
        && a.surfaces.iter().zip(&b.surfaces).all(surface)
}
