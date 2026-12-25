//! Melt closed solids into one organic surface.
use super::{
    contour::Contour,
    field::{Field, Scratch, Source},
    grid::Grid,
    region,
    remesh::{self, Wanted},
    thin::{self, Probe},
    web::Web,
};
use crate::kernel::{
    check::body::Body,
    csg::length,
    edges::CREASE,
    fault::{Fault, Result},
    solid::{Bounds, Solid, Surface, SurfaceKind},
};
use glam::DVec3;
use rayon::prelude::*;
use std::collections::HashMap;

/// Cells along the surface that an automatic size may use.
const EASY: f64 = 60_000.;
/// Cells along the surface that any size may use.
const MOST: f64 = 800_000.;
/// How far a triangle may stand off the true surface, in cells.
const ERROR: f64 = 0.06;

/// Join `items` and remove `minus`, with every seam melted over `radius`.
/// Every surface keeps its name and becomes free. `cell` is the size of the
/// finest detail kept.
pub fn blend(items: &[&Solid], minus: &[&Solid], radius: f64, cell: Option<f64>) -> Result<Solid> {
    if items.is_empty() {
        return Err(Fault::new("empty_input", "A blend needs at least one solid.").fix("pass the shapes to melt together"));
    }
    if !(radius >= 0. && radius.is_finite()) {
        return Err(Fault::new("blend_radius", format!("A blend radius must be 0 or more, not {radius}.")).fix("0.02"));
    }
    if let Some(c) = cell.filter(|c| !(*c > 0. && c.is_finite())) {
        return Err(Fault::new("blend_cell", format!("A cell must be longer than 0, not {c}.")).fix("Leave `cell` out to size it from the shapes."));
    }
    let all: Vec<&Solid> = items.iter().chain(minus).copied().collect();
    for s in &all {
        s.validate()?;
        if s.is_empty() || !s.closure().is_closed() {
            return Err(Fault::new("blend_open", "Every shape in a blend must be closed and have a volume."));
        }
    }
    let sources: Vec<Source> = all.par_iter().map(|s| Source::new(s)).collect();
    let field = Field { sources, solid: items.len(), radius };
    let probes: Vec<Vec<Probe>> = field.sources.par_iter().map(thin::probes).collect();
    let area: f64 = items.iter().map(|s| s.area()).sum();
    let bounds = items.iter().filter_map(|s| s.bounds()).reduce(Bounds::union);
    let Some(bounds) = bounds else { return Err(Fault::new("empty_input", "The shapes have no size.")) };
    let least = (area / MOST).sqrt().max(bounds.size().max_element() / 4000.);
    let size = match cell {
        Some(c) if c < least => {
            return Err(Fault::new(
                "blend_too_fine",
                format!(
                    "A cell of {} on shapes with {area:.3} m² of surface is over the limit of {MOST} cells.",
                    length(c)
                ),
            )
            .fix(format!("cell: {}, or blend fewer shapes at once", neat(least * 1.05))));
        }
        Some(c) => c,
        None => automatic(&probes, radius, area, bounds).max(least),
    };
    let grid = Grid::new(&field, bounds, size);
    let contour = Contour::new(&field, &grid);
    let (points, triangles) = contour.mesh();
    if triangles.is_empty() {
        return Err(missing(&all, &field, &probes, size, area));
    }
    let Some(web) = Web::new(points, triangles) else {
        return Err(Fault::new("blend_broken", "The blend did not close. This is a fault in the modeler, not in the recipe.")
            .fix("Change `cell` slightly."));
    };
    let out = finish(web, &all, &field, &grid);
    let made = Body::new(&out);
    let gone: Vec<Option<(f64, String)>> = probes
        .par_iter()
        .enumerate()
        .map(|(i, p)| {
            let lost = thin::lost(&field, p, &made, size);
            let worst = lost.iter().min_by(|a, b| a.thickness.total_cmp(&b.thickness))?;
            let thick = median(lost.iter().map(|p| p.thickness).collect());
            Some((thick, all[i].surfaces[all[i].owner[worst.triangle as usize] as usize].name.clone()))
        })
        .collect();
    if let Some((i, (thick, name))) = gone.iter().enumerate().filter_map(|(i, g)| Some((i, g.as_ref()?))).min_by(|a, b| a.1.0.total_cmp(&b.1.0)) {
        return Err(too_thin(name, *thick, i >= items.len(), size, area));
    }
    missed(&field, &probes, minus)?;
    Ok(out)
}

fn median(mut x: Vec<f64>) -> f64 {
    x.sort_by(f64::total_cmp);
    x.get(x.len() / 2).copied().unwrap_or(0.)
}
/// Two significant digits, rounded down.
fn neat(x: f64) -> String {
    let mut scale = 1.;
    while x * scale < 10. && scale < 1e9 {
        scale *= 10.;
    }
    format!("{}", (x * scale).floor() / scale)
}

/// Fine enough for the fillets and the thinnest shape, within reason.
fn automatic(probes: &[Vec<Probe>], radius: f64, area: f64, bounds: Bounds) -> f64 {
    let mut size = bounds.size().max_element() / 40.;
    if radius > 0. {
        size = size.min(radius / 2.5);
    }
    for p in probes {
        // Six cells around half a turn keep a round limb round.
        size = size.min(thin::thinnest(p) / 4.);
    }
    size.max((area / EASY).sqrt())
}

fn too_thin(name: &str, thick: f64, tool: bool, size: f64, area: f64) -> Box<Fault> {
    let need = thick / 2.;
    let what = if tool { "The hole made by" } else { "The part made by" };
    let fault = Fault::new(
        "blend_too_thin",
        format!("{what} `{name}` is only {} thick, and cells of {} are too coarse to keep it.", length(thick), length(size)),
    );
    let finest = (area / MOST).sqrt() * 1.05;
    if need >= finest {
        fault.fix(format!("cell: {}", neat(need)))
    } else {
        fault.fix(format!("Make it at least {} thick with `cell: {}`, or add it as its own part instead.", length(finest * 2.), neat(finest)))
    }
}
/// Nothing was left at all.
fn missing(all: &[&Solid], field: &Field, probes: &[Vec<Probe>], size: f64, area: f64) -> Box<Fault> {
    if all.len() > field.solid {
        return Fault::new("blend_removed_everything", "The `minus` shapes cover everything, so nothing is left.").fix("Make them smaller.");
    }
    let (i, thick) = probes.iter().map(|p| thin::thinnest(p)).enumerate().min_by(|a, b| a.1.total_cmp(&b.1)).unwrap_or((0, 0.));
    too_thin(&all[i].surfaces[all[i].owner[0] as usize].name, thick, false, size, area)
}
/// A shape to remove that touches nothing is a mistake.
fn missed(field: &Field, probes: &[Vec<Probe>], minus: &[&Solid]) -> Result<()> {
    let solid: Vec<u32> = (0..field.solid as u32).collect();
    for (k, m) in minus.iter().enumerate() {
        let mut scratch = Scratch::default();
        let nearest = probes[field.solid + k]
            .iter()
            .map(|p| field.at(p.point, &solid, &mut scratch).distance)
            .fold(f64::INFINITY, f64::min);
        if nearest > field.radius {
            let name = m.surfaces.first().map_or("", |s| s.name.as_str());
            return Err(Fault::new(
                "blend_missed",
                format!("`minus` shape {} (`{name}`) is {} away from the solid, so it removes nothing.", k + 1, length(nearest)),
            )
            .fix("Move it into the solid, or leave it out."));
        }
    }
    Ok(())
}

/// Turn the raw contour into even triangles with names and materials.
fn finish(mut web: Web, all: &[&Solid], field: &Field, grid: &Grid) -> Solid {
    let mut surfaces: Vec<Surface> = vec![];
    let mut known: HashMap<(String, Option<u32>), u32> = HashMap::new();
    let number: Vec<Vec<u32>> = all
        .iter()
        .map(|s| {
            let one = |x: &Surface| {
                *known.entry((x.name.clone(), x.material)).or_insert_with(|| {
                    surfaces.push(Surface { kind: SurfaceKind::Free, crease: None, ..x.clone() });
                    surfaces.len() as u32 - 1
                })
            };
            s.surfaces.iter().map(one).collect()
        })
        .collect();
    let everything = field.everything();
    let read = |p: DVec3, scratch: &mut Scratch| field.at(p, grid.items(p).unwrap_or(&everything), scratch);
    let label = |p: DVec3, scratch: &mut Scratch| {
        let v = read(p, scratch);
        number[v.item as usize][field.sources[v.item as usize].surface(v.triangle) as usize]
    };
    let onto = |mut p: DVec3, scratch: &mut Scratch| {
        let mut v = read(p, scratch);
        for _ in 0..3 {
            p -= v.normal * v.distance;
            v = read(p, scratch);
            if v.distance.abs() < 1e-3 * grid.cell {
                break;
            }
        }
        (p, v.normal)
    };
    let paints: Vec<Option<u32>> = surfaces.iter().map(|s| s.material).collect();
    if paints.windows(2).any(|w| w[0] != w[1]) {
        region::part(&mut web, |p, s| paints[label(p, s) as usize]);
    } else {
        remesh::hold(&mut web, CREASE, |_, _| false);
    }
    region::loosen(&mut web);
    let cell = grid.cell;
    let wanted = Wanted { error: ERROR * cell, shortest: 0.8 * cell, longest: 6. * cell, rounds: 4 };
    remesh::remesh(&mut web, &wanted, &onto);
    region::solid(web, surfaces, label)
}
