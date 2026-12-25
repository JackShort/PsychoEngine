//! Hollow a solid to walls of one thickness.
//!
//! Every face moves inward by the wall, and each corner goes to where its
//! moved faces meet, so flat walls stay flat and inner corners stay sharp.
//! Small faces turn inside out when the wall is thicker than they are, as on
//! a rounded edge. A convex solid is then trimmed by its moved planes. Any
//! other solid loses the wall under each triangle one block at a time.
use super::{
    clip::{Convex, Left},
    kernel::{self, Bench, Role},
    near::{self, length},
    room::room,
    slice,
};
use crate::kernel::{
    fault::{Fault, Result, nearest},
    organic::erode,
    solid::{Solid, Surface, SurfaceKind, WELD},
};
use glam::{DMat3, DVec3};
use manifold_rust::{linalg::Vec3, manifold::Manifold, types::OpType};
use std::{collections::BTreeMap, ops::ControlFlow};

/// How far a corner may lie from its moved faces, as a share of the wall,
/// before the shape is trimmed by planes instead or refused.
const UNEVEN: f64 = 0.01;
const REFUSED: f64 = 0.6;
/// The same between corners, where the facets of a curve sag toward the wall.
const SAG: f64 = 0.05;

/// With how far the wall may be off where faces could not simply move inward
/// and meet.
pub fn shell(of: &Solid, wall: f64, open: &[String]) -> Result<(Solid, Option<f64>)> {
    if !(wall.is_finite() && wall > 10. * WELD) {
        return Err(Fault::new("shell_wall", format!("A wall of {wall} m is not a thickness.")).fix("`wall: 0.003` is 3 mm"));
    }
    let bench = Bench::new(&[of], None, |_| Role::Body)?;
    let solid = bench.finish(&bench.items[0], OpType::Add);
    let opened = openings(&solid, open)?;
    if room(&solid, &opened, wall).limit <= wall {
        return Err(too_thick(&solid, wall, &opened));
    }
    // Steep neighbours of an opening, such as a round, would close it when
    // their planes move in, so the opening is raised to a short neck first.
    // Elsewhere that is only worth a try once the plain way has failed.
    let forms = [neck(&solid, wall, &opened, STEEP), Some(solid.clone()), neck(&solid, wall, &opened, LEANS)];
    let mut fault = None;
    let mut folded = false;
    for form in forms.iter().flatten() {
        // Faces that nearly meet can leave folds. A wall thicker by a hair
        // moves them apart: controlled perturbation (Halperin and Shelton 1998).
        // Large ones take seconds each time, so they get one go.
        let tries = if form.triangles.len() < MANY { 3 } else { 1 };
        for more in [1., 1.002, 1.005].into_iter().take(tries) {
            match carve(&solid, form, wall * more, open, &opened) {
                Ok(done) if whole(&solid, &done, wall) => return Ok((done, None)),
                Ok(_) => folded = true,
                Err(e) => {
                    let again = e.code == "csg_failed";
                    // The plain way explains best.
                    if fault.is_none() || more == 1. && forms[1].as_ref().is_some_and(|f| std::ptr::eq(form, f)) {
                        fault = Some(e);
                    }
                    if !again {
                        break;
                    }
                }
            }
        }
    }
    let fault = fault.unwrap_or_else(|| too_thick(&solid, wall, &opened));
    if !folded && !matches!(fault.code.as_str(), "csg_failed" | "shell_uneven" | "shell_too_detailed") {
        return Err(fault);
    }
    // Faces that cannot move inward one by one: take the inside from the
    // distance to all of them at once.
    let mut closed = false;
    let made = erode(&solid, wall, &opened, |space| match subtract(&solid, space.solid, wall, open, &opened) {
        Ok(done) if whole(&solid, &done, wall) => ControlFlow::Break(Ok((done, Some(space.off)))),
        // A coarse space may miss a narrow way out. The next one shows.
        Err(e) if e.code == "shell_opening" && closed => ControlFlow::Break(Err(e)),
        other => {
            closed = other.is_err_and(|e| e.code == "shell_opening");
            ControlFlow::Continue(())
        }
    });
    if let Some(made) = made {
        return made;
    }
    let names = kernel::surfaces(&solid);
    Err(Fault::new("shell_uneven", format!("The inside of walls of {} folds onto itself. The surfaces are {names}.", length(wall)))
        .fix("hollow the shape before adding the detail, or cut the inside out with a smaller copy"))
}
/// No folds, no cracks and no face through another. A wall that cracked leaves
/// crumbs. A space in several rooms is fine, and none of them is that small.
fn whole(solid: &Solid, done: &Solid, wall: f64) -> bool {
    let (shells, crumb) = (done.shells(), (0.2 * wall).powi(3));
    let rooms = || shells.iter().all(|s| s.iter().map(|&t| six(done.corners(t as usize))).sum::<f64>().abs() > 6. * crumb);
    super::clean::folds(done) == 0 && (shells.len() <= 2 * solid.shells().len() || rooms()) && kernel::crosses(done).is_ok_and(|c| !c)
}
fn six([a, b, c]: [DVec3; 3]) -> f64 {
    a.dot(b.cross(c))
}
const MANY: usize = 1000;
/// Blocks to take out of a solid at most, and others that each one meets.
const BLOCKS: f64 = 12_000.;
const CROWD: f64 = 80.;
/// Planes to slice off one after another, times the triangles there are.
const SLICES: usize = 2_000_000;
/// How much slower the exact way is.
const EXACT: usize = 30;
/// Crossings for each triangle.
const TANGLED: usize = 2;
/// Cosines between an opening and a neighbour. A 45 degree chamfer is not
/// steep: the wall there comes out only a little wider at the rim.
const STEEP: f64 = 0.75;
const LEANS: f64 = 0.1;

/// Raise every opening that has a neighbour leaning over it by half a wall.
/// The new sides belong to the neighbours, so the inside keeps its names. None
/// when there is no such opening.
fn neck(solid: &Solid, wall: f64, open: &[bool], lean: f64) -> Option<Solid> {
    let directed = solid.directed();
    let mut out = solid.clone();
    let mut any = false;
    for o in (0..open.len()).filter(|&o| open[o]) {
        let own: Vec<usize> = (0..solid.triangles.len()).filter(|&t| solid.owner[t] as usize == o).collect();
        // Straight up from a flat opening, along the normals of a round one.
        let mut up: BTreeMap<u32, DVec3> = BTreeMap::new();
        for &t in &own {
            solid.triangles[t].iter().for_each(|&i| *up.entry(i).or_default() += solid.cross(t));
        }
        up.values_mut().for_each(|n| *n = n.normalize_or_zero());
        // Border edges with the triangle on the other side.
        let mut border = vec![];
        for &t in &own {
            for k in 0..3 {
                let (a, b) = (solid.triangles[t][k], solid.triangles[t][(k + 1) % 3]);
                let &other = directed.get(&(b, a))?;
                if solid.owner[other as usize] as usize != o {
                    border.push((a, b, other as usize, solid.normal(t)));
                }
            }
        }
        let falls = |&(a, _, t, n): &(u32, u32, usize, DVec3)| {
            solid.corners(t).into_iter().all(|p| (p - solid.points[a as usize]).dot(n) <= WELD)
        };
        if !border.iter().all(falls) || !border.iter().any(|&(_, _, t, n)| solid.normal(t).dot(n) > lean) {
            continue;
        }
        any = true;
        let raised: BTreeMap<u32, u32> =
            up.into_iter().map(|(i, n)| (i, out.point(solid.points[i as usize] + n * wall * 0.5))).collect();
        for &t in &own {
            out.triangles[t] = solid.triangles[t].map(|i| raised[&i]);
        }
        for (a, b, t, _) in border {
            out.fan(&[a, b, raised[&b], raised[&a]], solid.owner[t]);
        }
    }
    any.then_some(out)
}

/// Take the inside of `raised` out of the solid. Both have the same surfaces.
fn carve(solid: &Solid, raised: &Solid, wall: f64, open: &[String], opened: &[bool]) -> Result<Solid> {
    let Some(cavity) = hollow(raised, wall, opened)? else { return Err(too_thick(solid, wall, opened)) };
    subtract(solid, cavity, wall, open, opened)
}
fn subtract(solid: &Solid, mut cavity: Solid, wall: f64, open: &[String], opened: &[bool]) -> Result<Solid> {
    let mut reached = vec![false; solid.surfaces.len()];
    cavity.owner.iter().for_each(|&o| reached[o as usize] = true);
    for query in open {
        let mut hits = (0..opened.len()).filter(|&s| solid.surfaces[s].answers(query)).peekable();
        if hits.peek().is_some() && !hits.any(|s| reached[s]) {
            return Err(Fault::new(
                "shell_opening",
                format!("Walls of {} meet across `{query}`, so it would stay closed.", length(wall)),
            )
            .fix("use a thinner wall, or open a larger surface"));
        }
    }
    for (s, open) in cavity.surfaces.iter_mut().zip(opened) {
        if !open {
            s.name = format!("inner.{}", s.name);
        }
    }
    let bench = Bench::new(&[solid, &cavity], None, Role::Item)?;
    let out = bench.combine(OpType::Subtract)?;
    if out.is_empty() {
        return Err(Fault::new("shell_opening", "Every surface is open, so no wall is left.").fix("leave at least one surface out of `open`"));
    }
    Ok(bench.finish_quick(&out))
}

fn openings(solid: &Solid, open: &[String]) -> Result<Vec<bool>> {
    for query in open {
        if !solid.surfaces.iter().any(|s| s.answers(query)) {
            let fault = Fault::new(
                "no_surface",
                format!("No surface is named `{query}`. This shape has {}.", kernel::surfaces(solid)),
            );
            let hint = nearest(query, solid.surfaces.iter().map(|s| s.name.as_str())).map(|n| format!("`{n}`"));
            return Err(fault.fix(hint.unwrap_or_else(|| "use a surface name from the list".into())));
        }
    }
    Ok(solid.surfaces.iter().map(|s| open.iter().any(|q| s.answers(q))).collect())
}

fn too_thick(solid: &Solid, wall: f64, open: &[bool]) -> Box<Fault> {
    let size = solid.bounds().map_or(DVec3::ZERO, |b| b.size()).min_element();
    let depth = room(solid, open, f64::INFINITY).depth;
    let fault = Fault::new(
        "shell_too_thick",
        format!(
            "Walls of {} leave no space inside. The solid ({}) is {} across at its narrowest side.",
            length(wall),
            kernel::surfaces(solid),
            length(size)
        ),
    );
    if depth > 20. * WELD {
        fault.fix(format!("`wall: {}` leaves space inside", round(depth * 0.6)))
    } else {
        fault.fix("make the solid larger, or leave it solid")
    }
}
/// Two figures are enough for a suggestion, rounded down so that it still fits.
fn round(x: f64) -> f64 {
    let step = libm::pow(10., libm::floor(libm::log10(x)) - 1.);
    let digits = (-libm::log10(step)).round().max(0.) as usize;
    format!("{:.digits$}", libm::floor(x / step + 1e-9) * step).parse().unwrap_or(x)
}

/// The space inside, with the solid's own surface numbers. It pokes out a
/// little through the open surfaces. None when the walls fill everything.
fn hollow(solid: &Solid, wall: f64, open: &[bool]) -> Result<Option<Solid>> {
    let poke = pokes(solid, wall, open);
    let shift = |s: u32| if open[s as usize] { -poke[s as usize] } else { wall };
    let corners = Corners::new(solid);
    let (moved, miss) = corners.solve(solid, &shift);
    let mut cavity = Solid { points: moved, ..solid.clone() };
    let turned = (0..solid.triangles.len()).any(|t| {
        let (old, new) = (solid.cross(t), cavity.cross(t));
        old.dot(new) <= 1e-9 * old.length_squared()
    });
    let (worst, at) = miss.iter().fold((0., 0), |b, &m| if m.0 > b.0 { m } else { b });
    if (turned || worst > UNEVEN * wall) && convex(solid) {
        return trim(solid, &shift);
    }
    // Off by being too thick is safe. Off by being too thin is not.
    let short = corners.short(&solid.points, &cavity.points, &shift);
    if !turned && worst <= REFUSED * wall && short.iter().all(|&s| s <= UNEVEN * wall)
        && near::closer(&cavity.points, solid, wall * (1. - UNEVEN), |t| !open[solid.owner[t] as usize]).is_empty()
        && !kernel::crosses(&cavity)?
    {
        settle(&mut cavity);
        return Ok(Some(cavity));
    }
    if worst > REFUSED * wall {
        let around = solid.triangles.iter().zip(&solid.owner).filter(|(t, _)| t.contains(&at));
        let names = kernel::names(around.map(|(_, &o)| solid.surfaces[o as usize].name.as_str()));
        return Err(Fault::new(
            "shell_uneven",
            format!("More than three faces meet at {}, and walls of {} cannot all meet there. The surfaces are {names}.", near::triple(solid.points[at as usize]), length(wall)),
        )
        .fix("hollow the shape before adding the detail there, or cut the inside out with a smaller copy"));
    }
    // Every block takes room and time of its own, and meets all those within
    // two walls of it.
    let count = solid.triangles.len() as f64;
    let near = count * (4. * std::f64::consts::PI * wall * wall / solid.area()).min(1.);
    if count > BLOCKS || count * near > BLOCKS * CROWD {
        return Err(too_detailed(solid, wall));
    }
    let (outer, _) = corners.solve(solid, &|s| if open[s as usize] { -poke[s as usize] } else { -wall * 0.01 });
    let closed = |t: usize| !open[solid.owner[t] as usize];
    let blocks = under_blocks(solid, &cavity, &outer, wall, &closed);
    let folded = match &blocks {
        Ok(space) => space.as_ref().is_some_and(|s| super::clean::folds(s) > 0),
        Err(e) => e.code == "csg_failed",
    };
    if folded && let Some(done) = unfold(solid, &cavity, &outer, wall, &closed) {
        return Ok(Some(done));
    }
    blocks
}
/// Take the wall under each closed triangle out of the solid.
fn under_blocks(solid: &Solid, moved: &Solid, outer: &[DVec3], wall: f64, closed: &impl Fn(usize) -> bool) -> Result<Option<Solid>> {
    let blocks: Vec<Solid> = (0..solid.triangles.len())
        .filter(|&t| closed(t))
        .filter_map(|t| {
            let pick = |from: &[DVec3]| solid.triangles[t].map(|i| from[i as usize]);
            block(pick(outer), pick(&moved.points), solid.owner[t])
        })
        .collect();
    let Some(mut cavity) = without(solid, solid, &blocks)? else { return Ok(None) };
    // Corners that crowd together leave part of the wall outside the blocks.
    // A straight one holds all that is closer than the wall, but many of them
    // side by side leave seams, so only the faces in need get one.
    let thin = near::closer(&cavity.points, solid, wall * (1. - UNEVEN), closed);
    if !thin.is_empty() {
        let straight = |&t: &usize| {
            let (top, n) = (solid.corners(t), solid.normal(t));
            block(top.map(|p| p + n * wall * 0.01), top.map(|p| p - n * wall), solid.owner[t])
        };
        let blocks: Vec<Solid> = thin.iter().filter_map(straight).collect();
        let Some(better) = without(&cavity, solid, &blocks)? else { return Ok(None) };
        if super::clean::folds(&better) == 0 {
            cavity = better;
        }
    }
    settle(&mut cavity);
    Ok(Some(cavity))
}
/// Moved faces that ran past each other enclose pockets that are inside out.
/// Dropping those leaves the true inside, as in flat outlines (Chen and
/// McMains 2005, "Polygon Offsetting by Computing Winding Numbers"). A step
/// can still come too close to a face further off, which then gets a block.
/// None when that does not end in even walls, which happens where whole faces
/// vanish.
fn unfold(solid: &Solid, moved: &Solid, outer: &[DVec3], wall: f64, closed: &impl Fn(usize) -> bool) -> Option<Solid> {
    // Where every face runs into every other, exact arithmetic takes minutes.
    let most = TANGLED * moved.triangles.len();
    if kernel::crossings(moved, most + 1).ok()?.len() > most {
        return None;
    }
    let mut space = moved.clone();
    number(&mut space);
    let bench = Bench::new(&[&space], None, Role::Item).ok()?;
    let mut space = adopt(bench.finish_quick(&bench.items[0]), solid);
    let thin = |s: &Solid| near::closer(&samples(s, wall), solid, wall * (1. - SAG), closed);
    for _ in 0..2 {
        let faces = thin(&space);
        if faces.is_empty() {
            break;
        }
        if faces.len() > solid.triangles.len() / 4 {
            return None;
        }
        let blocks: Vec<Solid> = faces
            .into_iter()
            .flat_map(|t| {
                let pick = |from: &[DVec3]| solid.triangles[t].map(|i| from[i as usize]);
                let (top, n) = (solid.corners(t), solid.normal(t));
                let straight = block(top.map(|p| p + n * wall * 0.01), top.map(|p| p - n * wall), solid.owner[t]);
                [block(pick(outer), pick(&moved.points), solid.owner[t]), straight]
            })
            .flatten()
            .collect();
        space = without(&space, solid, &blocks).ok()??;
    }
    let good = !space.is_empty() && space.volume() > 0. && thin(&space).is_empty() && super::clean::folds(&space) == 0;
    settle(&mut space);
    good.then_some(space)
}
/// Points all over the faces, about a wall apart.
fn samples(solid: &Solid, wall: f64) -> Vec<DVec3> {
    let mut out = solid.points.clone();
    for t in 0..solid.triangles.len() {
        let [a, b, c] = solid.corners(t);
        let longest = a.distance(b).max(b.distance(c)).max(c.distance(a));
        let n = (longest / wall).ceil().clamp(2., 12.) as u32;
        for i in 0..=n {
            for j in 0..=n - i {
                let [u, v] = [i, j].map(|x| f64::from(x) / f64::from(n));
                out.push(a + (b - a) * u + (c - a) * v);
            }
        }
    }
    out
}
/// What the blocks leave of a space, or None when that is nothing.
fn without(space: &Solid, solid: &Solid, blocks: &[Solid]) -> Result<Option<Solid>> {
    let mut space = space.clone();
    number(&mut space);
    let mut all = vec![&space];
    all.extend(blocks);
    let bench = Bench::new(&all, None, Role::Item)?;
    let left = bench.combine(OpType::Subtract)?;
    if left.is_empty() || left.volume() <= super::SKIN * left.surface_area() {
        return Ok(None);
    }
    Ok(Some(adopt(bench.finish_quick(&left), solid)))
}
/// A flat face that had to bend at a crowded corner is no longer flat.
fn settle(cavity: &mut Solid) {
    let mut seed: Vec<Option<(DVec3, DVec3)>> = vec![None; cavity.surfaces.len()];
    let mut order: Vec<usize> = (0..cavity.triangles.len()).collect();
    order.sort_by(|&a, &b| cavity.cross(b).length_squared().total_cmp(&cavity.cross(a).length_squared()));
    for t in order {
        let o = cavity.owner[t] as usize;
        let (p, n) = *seed[o].get_or_insert((cavity.corners(t)[0], cavity.normal(t)));
        if cavity.surfaces[o].kind == SurfaceKind::Flat && cavity.corners(t).iter().any(|c| (*c - p).dot(n).abs() > WELD) {
            cavity.surfaces[o].kind = SurfaceKind::Free;
        }
    }
}

/// How far the space reaches past each open surface. A surface that ends in
/// an inner corner stays put, or the opening would eat into the wall there.
fn pokes(solid: &Solid, wall: f64, open: &[bool]) -> Vec<f64> {
    let mut out = vec![wall * 0.01; open.len()];
    for e in crate::kernel::edges::features(solid) {
        if !e.convex {
            for t in [e.left, e.right] {
                out[solid.owner[t as usize] as usize] = 0.;
            }
        }
    }
    out
}

/// The faces around every point: unit normal and surface, each plane once.
struct Corners {
    faces: Vec<Vec<(DVec3, u32)>>,
}
impl Corners {
    fn new(solid: &Solid) -> Self {
        let mut faces: Vec<Vec<(DVec3, u32)>> = vec![vec![]; solid.points.len()];
        let mut order: Vec<usize> = (0..solid.triangles.len()).collect();
        // Large triangles have the most exact normals.
        order.sort_by(|&a, &b| solid.cross(b).length_squared().total_cmp(&solid.cross(a).length_squared()).then(a.cmp(&b)));
        for t in order {
            let (n, o) = (solid.normal(t), solid.owner[t]);
            for i in solid.triangles[t] {
                let list = &mut faces[i as usize];
                if n != DVec3::ZERO && !list.iter().any(|f| f.1 == o && f.0.dot(n) > 1. - 1e-10) {
                    list.push((n, o));
                }
            }
        }
        Self { faces }
    }
    /// Move every face inward by `shift` of its surface. Returns the points
    /// and how far each lies from the worst of its moved faces. Where too many
    /// faces meet to agree, walls get thicker rather than thinner.
    fn solve(&self, solid: &Solid, shift: &impl Fn(u32) -> f64) -> (Vec<DVec3>, Vec<(f64, u32)>) {
        let mut miss = vec![];
        let points = (0..self.faces.len())
            .map(|i| {
                let list = &self.faces[i];
                let (mut m, mut b) = (DMat3::ZERO, DVec3::ZERO);
                for &(n, o) in list {
                    m += DMat3::from_cols(n * n.x, n * n.y, n * n.z);
                    b -= n * shift(o);
                }
                let mut by = least(m, b);
                let worst = |by: DVec3| list.iter().map(|&(n, o)| (n.dot(by) + shift(o)).abs()).fold(0., f64::max);
                let largest = list.iter().map(|f| shift(f.1).abs()).fold(0., f64::max);
                if worst(by) > 1e-6 * largest {
                    by = behind(list, shift).unwrap_or(by);
                }
                miss.push((worst(by), i as u32));
                solid.points[i] + by
            })
            .collect();
        (points, miss)
    }
    /// How much thinner than asked the wall is at every moved point.
    fn short(&self, from: &[DVec3], to: &[DVec3], shift: &impl Fn(u32) -> f64) -> Vec<f64> {
        let one = |i: usize| {
            let closed = self.faces[i].iter().filter(|f| shift(f.1) > 0.);
            closed.map(|&(n, o)| shift(o) + n.dot(to[i] - from[i])).fold(0., f64::max)
        };
        (0..from.len()).map(one).collect()
    }
}
/// The shortest least-squares solution of a symmetric system, by Jacobi
/// rotations. Directions no face constrains stay at zero.
fn least(mut m: DMat3, b: DVec3) -> DVec3 {
    let mut v = DMat3::IDENTITY;
    for _ in 0..12 {
        for (p, q) in [(0, 1), (0, 2), (1, 2)] {
            let off = m.col(q)[p];
            if off.abs() < 1e-18 {
                continue;
            }
            let theta = 0.5 * libm::atan2(2. * off, m.col(q)[q] - m.col(p)[p]);
            let (s, c) = (libm::sin(theta), libm::cos(theta));
            let mut r = DMat3::IDENTITY;
            r.col_mut(p)[p] = c;
            r.col_mut(q)[q] = c;
            r.col_mut(q)[p] = s;
            r.col_mut(p)[q] = -s;
            m = r.transpose() * m * r;
            v *= r;
        }
    }
    let largest = (0..3).map(|i| m.col(i)[i]).fold(0., f64::max);
    (0..3).filter(|&i| m.col(i)[i] > 1e-5 * largest).map(|i| v.col(i) * (v.col(i).dot(b) / m.col(i)[i])).sum()
}

/// The shortest move that puts a corner behind every closed face's wall and
/// past every open one. The answer always lies on at most three of them.
fn behind(faces: &[(DVec3, u32)], shift: &impl Fn(u32) -> f64) -> Option<DVec3> {
    // Each rule reads `n . x >= d`.
    let rules: Vec<(DVec3, f64)> =
        faces.iter().map(|&(n, o)| if shift(o) > 0. { (-n, shift(o)) } else { (n, -shift(o)) }).collect();
    let (count, slack) = (rules.len(), 1e-9 * rules.iter().map(|r| r.1).fold(0., f64::max));
    let mut best: Option<DVec3> = None;
    let mut consider = |x: DVec3| {
        if best.is_none_or(|b| x.length_squared() < b.length_squared()) && rules.iter().all(|r| r.0.dot(x) >= r.1 - slack) {
            best = Some(x);
        }
    };
    for i in 0..count {
        let (a, d) = rules[i];
        consider(a * d);
        for j in i + 1..count {
            let (b, e) = rules[j];
            let c = a.dot(b);
            let wide = 1. - c * c;
            if wide > 1e-9 {
                consider((a * (d - c * e) + b * (e - c * d)) / wide);
            }
            for &(g, f) in &rules[j + 1..] {
                let volume = a.dot(b.cross(g));
                if volume.abs() > 1e-6 {
                    consider((b.cross(g) * d + g.cross(a) * e + a.cross(b) * f) / volume);
                }
            }
        }
    }
    best
}

fn convex(solid: &Solid) -> bool {
    solid.shells().len() == 1 && {
        let directed = solid.directed();
        directed.iter().all(|(&(a, b), &t)| {
            let Some(&u) = directed.get(&(b, a)) else { return false };
            let far = solid.triangles[u as usize].into_iter().find(|&i| i != a && i != b).unwrap_or(a);
            (solid.points[far as usize] - solid.points[a as usize]).dot(solid.normal(t as usize)) <= WELD
        })
    }
}
/// A convex space is what its moved planes leave of a larger block.
fn trim(solid: &Solid, shift: &impl Fn(u32) -> f64) -> Result<Option<Solid>> {
    let mut planes = super::snap::planes(solid);
    // Open planes move outward, so they are the solid's own.
    planes.retain(|p| shift(solid.owner[p.triangle]) > 0.);
    let mut space = Convex::new(solid);
    let done = planes.iter().map(|p| {
        let o = solid.owner[p.triangle];
        space.cut(p.normal * (p.offset - shift(o)), p.normal, o)
    });
    match done.into_iter().find(|&left| left != Left::Some) {
        Some(Left::Nothing) => return Ok(None),
        None => {
            if let Some(space) = space.solid(solid).filter(|s| s.closure().is_closed()) {
                return Ok(Some(space));
            }
        }
        _ => {}
    }
    // Rounding got in the way. A cut through all that is left for each plane
    // is slow and sure.
    let mut left = solid.clone();
    number(&mut left);
    if planes.len() * solid.triangles.len() > SLICES {
        let wall = planes.iter().map(|p| shift(solid.owner[p.triangle])).fold(0., f64::max);
        return Err(too_detailed(solid, wall));
    }
    let (mut work, mut crossed) = (0, false);
    for (i, p) in planes.into_iter().enumerate() {
        // Slivers can leave it running through itself by a hair. Then every
        // cut takes it apart exactly, which is far slower. A look now and then
        // is enough to notice.
        if i % 8 == 0 {
            crossed = kernel::crosses(&left)?;
        }
        work += left.triangles.len() * if crossed { EXACT } else { 1 };
        if work > SLICES {
            return Err(too_detailed(solid, shift(solid.owner[p.triangle])));
        }
        let o = solid.owner[p.triangle];
        let at = p.normal * (p.offset - shift(o));
        let ahead = |x: &DVec3| (*x - at).dot(p.normal);
        if left.points.iter().all(|x| ahead(x) > -WELD) {
            return Ok(None);
        }
        if left.points.iter().any(|x| ahead(x) > WELD) {
            left = slice(&left, at, -p.normal, Some(&o.to_string()))?;
        }
    }
    Ok(Some(adopt(left, solid)))
}

fn too_detailed(solid: &Solid, wall: f64) -> Box<Fault> {
    let count = solid.triangles.len();
    Fault::new(
        "shell_too_detailed",
        format!("Faces of this solid run into each other as they move in by {}, and its {count} triangles are too many to sort that out.", length(wall)),
    )
    .fix("use fewer `segments`, a thinner wall, or hollow the shape before adding the detail")
}

/// The wall under one triangle, reaching a little out of the solid.
fn block(outer: [DVec3; 3], inner: [DVec3; 3], owner: u32) -> Option<Solid> {
    let points: Vec<Vec3> = outer.iter().chain(&inner).map(|p| Vec3::new(p.x, p.y, p.z)).collect();
    let raw = kernel::export(&Manifold::hull(&points));
    if raw.triangles.is_empty() {
        return None;
    }
    let mut out = Solid { points: raw.points, ..Solid::default() };
    let floor = out.surface(Surface::new(owner.to_string(), SurfaceKind::Free));
    let side = out.surface(Surface::new("side", SurfaceKind::Free));
    for t in raw.triangles {
        let low = t.iter().all(|&i| inner.iter().any(|p| p.distance(out.points[i as usize]) < WELD));
        out.triangle(t, if low { floor } else { side });
    }
    Some(out)
}
/// Name surfaces by their number, so that pieces can find their way back.
fn number(solid: &mut Solid) {
    solid.surfaces.iter_mut().enumerate().for_each(|(i, s)| s.name = i.to_string());
}
/// Replace surfaces named by number with the solid's own.
fn adopt(mut cavity: Solid, solid: &Solid) -> Solid {
    let known: BTreeMap<String, u32> = (0..solid.surfaces.len() as u32).map(|i| (i.to_string(), i)).collect();
    let map: Vec<u32> = cavity.surfaces.iter().map(|s| known.get(&s.name).copied().unwrap_or(0)).collect();
    cavity.owner.iter_mut().for_each(|o| *o = map[*o as usize]);
    cavity.surfaces = solid.surfaces.clone();
    cavity
}
