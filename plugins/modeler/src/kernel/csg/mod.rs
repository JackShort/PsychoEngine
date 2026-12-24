//! Exact combinations of closed solids. Owner: csg.
//!
//! `scan` finds solids that overlap themselves, `snap` makes nearly flush faces flush, `kernel` talks to the boolean
//! library, `clean` turns its triangles into a mesh fit for bevels, and `near`
//! explains tools that miss. `hull` and `shell` build on those.
mod clean;
mod clip;
mod hull;
mod kernel;
mod mesh;
mod near;
mod room;
mod scan;
mod shell;
mod snap;
mod unfold;
#[cfg(test)]
mod fuzz_tests;
#[cfg(test)]
mod limit_tests;
#[cfg(test)]
mod shell_tests;
#[cfg(test)]
mod tests;

use crate::kernel::{
    fault::{Fault, Result},
    solid::{Solid, Surface, SurfaceKind, basis},
};
use glam::{DAffine3, DVec3};
pub(in crate::kernel) use kernel::crossings;
pub use kernel::Read;
pub(in crate::kernel) use near::length;

use kernel::{Bench, Role};
use manifold_rust::{manifold::Manifold, types::OpType};

/// Volumes below this share of a solid's own surface times a tenth of a
/// micrometre are contact, not overlap.
const SKIN: f64 = 1e-7;

/// Surfaces keep their names, kinds and materials in every operation here.
/// Flush surfaces with the same description become one.
pub fn union(items: &[&Solid]) -> Result<Solid> {
    if items.is_empty() {
        return Err(Fault::new("empty_input", "A union needs at least one solid.").fix("pass the shapes to join"));
    }
    let bench = Bench::new(items, None, Role::Item)?;
    Ok(bench.finish(&bench.combine(OpType::Add)?, OpType::Add))
}

/// Surfaces that come from a tool gain `label.` when one is given.
pub fn cut(from: &Solid, tools: &[&Solid], label: Option<&str>) -> Result<Solid> {
    cut_again(from, tools, label, &None)
}
/// The same after [`cut_together`] gave up on this solid.
pub fn cut_again(from: &Solid, tools: &[&Solid], label: Option<&str>, read: &Option<Read>) -> Result<Solid> {
    if tools.is_empty() {
        return Err(Fault::new("empty_input", "A cut needs at least one tool.").fix("pass the shapes to remove"));
    }
    let all: Vec<&Solid> = [from].into_iter().chain(tools.iter().copied()).collect();
    let role = |i: usize| if i == 0 { Role::Body } else { Role::Tool(i - 1, tools.len()) };
    let bench = Bench::again(&all, |i| label.filter(|_| i > 0), role, read)?;
    let (body, cutters) = (&bench.items[0], &bench.items[1..]);
    let left = bench.combine(OpType::Subtract)?;
    let cuts = near::cutters(&bench, &left);
    for i in (0..tools.len()).filter(|&i| !cuts[i + 1]) {
        if shared(body, &cutters[i])? == 0. && !near::already_cut(from, tools[i], label) {
            return Err(near::missed(from, tools[i], (Role::Tool(i, tools.len()), label)));
        }
    }
    if left.is_empty() {
        let what = if tools.len() == 1 { "The tool covers" } else { "The tools cover" };
        return Err(Fault::new(
            "cut_removed_everything",
            format!("{what} the whole solid ({}), so nothing is left. {}", kernel::surfaces(from), near::sizes(from, tools)),
        )
        .fix("make the tool smaller, or swap `from` and the tool"));
    }
    Ok(bench.finish(&left, OpType::Subtract))
}

/// Whether two solids are too far apart to share a face or be made flush.
pub fn clear(a: &Solid, b: &Solid) -> bool {
    let (Some(a), Some(b)) = (a.bounds(), b.bounds()) else { return false };
    (a.min - b.max).max(b.min - a.max).max_element() > CLEAR
}
const CLEAR: f64 = 1e-5;

/// The same as cutting with one labelled tool after another, but far quicker,
/// since each cut costs time for the whole solid. The tools must be [`clear`]
/// of each other. None when anything is unusual enough that the order might
/// matter, or that a fault should say which tool it is about. `read` then has
/// what is worth keeping for [`cut_again`].
pub fn cut_together(from: &Solid, tools: &[(&Solid, Option<&str>)], read: &mut Option<Read>) -> Option<Solid> {
    let all: Vec<&Solid> = [from].into_iter().chain(tools.iter().map(|t| t.0)).collect();
    let bench = Bench::labelled(&all, |i| i.checked_sub(1).and_then(|i| tools[i].1), Role::Item).ok()?;
    let left = bench.combine(OpType::Subtract).ok()?;
    let cuts = near::cutters(&bench, &left);
    if left.is_empty() || cuts[1..].contains(&false) {
        *read = bench.first();
        return None;
    }
    let out = bench.finish_quick(&left);
    if clean::folds(&out) > 0 {
        *read = bench.first();
        return None;
    }
    Some(out)
}

pub fn intersect(items: &[&Solid]) -> Result<Solid> {
    if items.is_empty() {
        return Err(Fault::new("empty_input", "An intersection needs at least one solid.").fix("pass the shapes to intersect"));
    }
    let bench = Bench::new(items, None, Role::Item)?;
    let (all, out) = (&bench.items, bench.combine(OpType::Intersect)?);
    if out.is_empty() || out.volume() <= SKIN * out.surface_area() {
        for (i, a) in all.iter().enumerate() {
            for (j, b) in all.iter().enumerate().skip(i + 1) {
                if shared(a, b)? == 0. {
                    return Err(near::apart(items[i], items[j], Role::Item(i), Role::Item(j)));
                }
            }
        }
        return Err(Fault::new("intersect_empty", "No point lies inside all of these solids, although every two of them overlap.")
            .fix("intersect them in pairs to find the one that is out of place"));
    }
    Ok(bench.finish(&out, OpType::Intersect))
}

/// The convex solid around every item. Faces that lie on an input face keep
/// its surface. The rest are `hull`, or `hull.0`, `hull.1` when there are more.
pub fn hull(items: &[&Solid]) -> Result<Solid> {
    if items.is_empty() {
        return Err(Fault::new("empty_input", "A hull needs at least one solid.").fix("pass the shapes to wrap"));
    }
    hull::hull(items)
}

/// Keep the side `normal` points to and cap it with a surface named `label`,
/// or `cut`.
pub fn slice(of: &Solid, point: DVec3, normal: DVec3, label: Option<&str>) -> Result<Solid> {
    let Some(up) = normal.try_normalize() else {
        return Err(Fault::new("slice_normal", format!("The slice normal {normal} has no direction."))
            .fix("`normal: [0, 1, 0]` keeps the top half"));
    };
    if !point.is_finite() {
        return Err(Fault::new("slice_point", format!("The slice point {point} is not finite.")).fix("`point: [0, 0, 0]`"));
    }
    of.validate()?;
    let along = |p: &DVec3| (*p - point).dot(up);
    let (low, high) = of.points.iter().map(along).fold((f64::MAX, f64::MIN), |(l, h), d| (l.min(d), h.max(d)));
    if low >= -crate::kernel::solid::WELD || high <= crate::kernel::solid::WELD {
        let (side, far) = if low >= -crate::kernel::solid::WELD { ("in front of", low.max(0.)) } else { ("behind", (-high).max(0.)) };
        let middle = point + up * ((low + high) * 0.5);
        return Err(Fault::new(
            "slice_missed",
            format!(
                "The plane does not pass through the solid ({}). All of it lies {side} the plane, {} away.",
                kernel::surfaces(of),
                near::length(far)
            ),
        )
        .fix(format!("`point: {}` cuts through the middle", near::triple(middle))));
    }
    // A block standing on the plane, wide enough to hold everything in front.
    let reach = of.points.iter().map(|p| p.distance(point)).fold(0., f64::max) * 2. + 1.;
    let mut block = Solid::default();
    let cap = block.surface(Surface::new(label.unwrap_or("cut"), SurfaceKind::Flat));
    let walls = block.surface(Surface::new("beyond", SurfaceKind::Flat));
    for y in [0., reach] {
        for (x, z) in [(-reach, -reach), (-reach, reach), (reach, reach), (reach, -reach)] {
            block.point(DVec3::new(x, y, z));
        }
    }
    block.fan(&[3, 2, 1, 0], cap);
    block.fan(&[4, 5, 6, 7], walls);
    for i in 0..4 {
        let j = (i + 1) % 4;
        block.fan(&[i, j, j + 4, i + 4], walls);
    }
    block.transform(DAffine3 { matrix3: basis(up), translation: point });
    let bench = Bench::new(&[of, &block], None, |i| if i == 0 { Role::Body } else { Role::Item(1) })?;
    Ok(bench.finish(&bench.combine(OpType::Intersect)?, OpType::Intersect))
}

/// Hollow to walls of one thickness, open where the named surfaces were. The
/// inside of `side` is named `inner.side`, and the rim keeps the open name.
pub fn shell(of: &Solid, wall: f64, open: &[String]) -> Result<Solid> {
    shell::shell(of, wall, open).map(|s| s.0)
}
/// The same, and how far the wall may be off when the inside had to follow the
/// distance to the faces instead of the moved faces.
pub fn shell_noted(of: &Solid, wall: f64, open: &[String]) -> Result<(Solid, Option<f64>)> {
    shell::shell(of, wall, open)
}

/// Resolve a solid that overlaps itself: what is inside any part of it is in.
pub fn heal(of: &Solid) -> Result<Solid> {
    union(&[of])
}

/// Shared volume of two solids in cubic metres. Zero when they only touch.
pub fn overlap(a: &Solid, b: &Solid) -> Result<f64> {
    if a.is_empty() || b.is_empty() {
        return Ok(0.);
    }
    let bench = Bench::new(&[a, b], None, Role::Item)?;
    shared(&bench.items[0], &bench.items[1])
}
fn shared(a: &Manifold, b: &Manifold) -> Result<f64> {
    let (p, q) = (a.bounding_box(), b.bounding_box());
    if !p.does_overlap_box(&q) {
        return Ok(0.);
    }
    let both = a.intersection(b);
    kernel::check(&both)?;
    let volume = both.volume();
    Ok(if volume <= SKIN * both.surface_area() { 0. } else { volume })
}
