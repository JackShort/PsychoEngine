//! Closed solids from numbers and outlines. Owner: shapes.
//!
//! Every shape is a skin over rings of points (`skin`), or a handful of flat
//! faces (`block`). Segment counts come from the size of the curve and
//! `profile::TOLERANCE` unless the recipe gives them.
mod block;
mod cross;
mod curve;
mod extrude;
mod loft;
mod mesh;
mod path;
mod revolve;
mod round;
mod skin;
mod sweep;
#[cfg(test)]
mod storm;
#[cfg(test)]
mod cross_tests;
#[cfg(test)]
mod tests;

use crate::kernel::{
    doc::{Axis, Op},
    fault::{Fault, Result},
    solid::{MAX_TRIANGLES, Solid, WELD},
};
use glam::DVec3;

/// Build a leaf operation, one with no inputs. The result is closed, outward
/// facing, welded and centred as `doc::Op` describes.
pub fn build(op: &Op) -> Result<Solid> {
    Ok(build_noted(op)?.0)
}
/// The same, with a sentence about a shape that ran into itself and was
/// joined there.
pub fn build_noted(op: &Op) -> Result<(Solid, Option<String>)> {
    let solid = match op {
        Op::Box { size, round, segments } => block::cuboid(*size, *round, *segments),
        Op::Wedge { size, lip } => block::wedge(*size, *lip),
        Op::Cylinder { radius, top, height, axis, segments } => round::cylinder(*radius, *top, *height, *axis, *segments),
        Op::Tube { radius, wall, height, axis, segments } => round::tube(*radius, *wall, *height, *axis, *segments),
        Op::Sphere { radius, segments } => round::sphere(*radius, *segments),
        Op::Capsule { radius, height, axis, segments } => round::capsule(*radius, *height, *axis, *segments),
        Op::Torus { radius, tube, axis, segments } => round::torus(*radius, *tube, *axis, *segments),
        Op::Extrude { profile, height, axis, taper, twist, segments } => {
            extrude::extrude(profile, *height, *axis, *taper, *twist, *segments)
        }
        Op::Revolve { profile, axis, angle, segments } => revolve::revolve(profile, *axis, *angle, *segments),
        Op::Sweep { profile, path, scale, twist, segments } => sweep::sweep(profile, path, scale, *twist, *segments),
        Op::Loft { sections, smooth, segments } => loft::loft(sections, *smooth, *segments),
        Op::Mesh { points, faces, names, crease } => mesh::mesh(points, faces, names, *crease),
        _ => Err(Fault::new("not_a_shape", "This operation is not built from numbers alone.")),
    }?;
    let solid = finish(solid).map_err(|(s, e)| cross::pinched(op, &s).unwrap_or(e))?;
    cross::check(op, solid)
}

/// Weld, then prove what every later step relies on. A fault comes with the
/// solid it is about.
fn finish(mut s: Solid) -> std::result::Result<Solid, (Solid, Box<Fault>)> {
    if let Err(e) = s.validate() {
        return Err((s, e));
    }
    s.weld(WELD);
    if let Err(e) = s.validate() {
        return Err((s, e));
    }
    let closure = s.closure();
    if !closure.is_closed() || s.is_empty() || s.volume() <= 0. {
        let fault = Fault::new(
            "shape_folds",
            format!(
                "The shape does not close: {} open and {} doubled edges, volume {:e} m³. Part of it folds onto itself or is thinner than a tenth of a micrometre.",
                closure.open,
                closure.shared,
                s.volume()
            ),
        )
        .fix("use sizes of at least 0.0001 and keep separate parts of an outline apart");
        return Err((s, fault));
    }
    Ok(s)
}

/// Stop before building something far too large.
fn budget(triangles: usize) -> Result<()> {
    if triangles > MAX_TRIANGLES {
        return Err(Fault::new(
            "too_many_triangles",
            format!("This shape needs about {triangles} triangles. The limit is {MAX_TRIANGLES} for one solid."),
        )
        .fix("lower `segments`, or split the shape into parts"));
    }
    Ok(())
}

/// Where an outline's two coordinates and its own axis point. For X and Y
/// these form a left-handed set, so that the outline reads as [z, y] and
/// [x, z].
fn plane(axis: Axis) -> [DVec3; 3] {
    match axis {
        Axis::X => [DVec3::Z, DVec3::Y, DVec3::X],
        Axis::Y => [DVec3::X, DVec3::Z, DVec3::Y],
        Axis::Z => [DVec3::X, DVec3::Y, DVec3::Z],
    }
}
