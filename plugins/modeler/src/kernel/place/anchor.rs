//! Resolve an anchor to a frame.
use super::{Frame, Shape, curved};
use crate::kernel::{
    doc::Anchor,
    fault::{Fault, Result, nearest},
    solid::{Bounds, Solid, SurfaceKind},
};
use glam::DVec3;
use std::collections::{BTreeMap, BTreeSet};

/// Words that always mean the bounds. A mark cannot take one of these names.
pub const SIDES: [&str; 7] = ["top", "bottom", "front", "back", "left", "right", "center"];

/// Resolve an anchor. `shape` is the anchor's own node, None for a free point.
pub fn frame(anchor: &Anchor, shape: Option<&Shape>) -> Result<Frame> {
    let point = anchor.point.map(DVec3::from_array);
    let normal = match anchor.normal.map(DVec3::from_array) {
        Some(n) if !n.is_finite() || n.length_squared() < 1e-18 => {
            return Err(Fault::new("anchor_normal", format!("The anchor's normal {:?} has no direction.", n.to_array()))
                .fix("normal: [0, 1, 0]"));
        }
        n => n,
    };
    if point.is_some_and(|p| !p.is_finite()) {
        return Err(Fault::new("anchor_point", "The anchor's point is not a finite position."));
    }
    let mut out = if anchor.at.is_empty() {
        let Some(p) = point else {
            return Err(Fault::new("anchor_missing", "An anchor needs a side, mark or surface name, or a point.")
                .fix("`\"top\"`, or `{point: [0, 1, 0]}`"));
        };
        if anchor.uv.is_some() {
            return Err(Fault::new("anchor_uv", "`uv` slides across a named side or surface, but this anchor is a point.")
                .fix("Add `at: \"top\"`, or remove `uv`."));
        }
        Frame::new(p, normal.unwrap_or(DVec3::Y))
    } else {
        let Some(shape) = shape else {
            return Err(Fault::new(
                "anchor_shape",
                format!("The anchor `{}` names a place on a shape, but no shape was given.", anchor.at),
            )
            .fix("Name the shape the anchor belongs to, or give a `point`."));
        };
        named(shape, &anchor.at, slide(anchor)?)?
    };
    if let Some(p) = point {
        out.point = p;
    }
    if let Some(n) = normal {
        out = Frame::new(out.point, n);
    }
    Ok(out)
}
fn slide(anchor: &Anchor) -> Result<Option<[f64; 2]>> {
    if let Some(uv) = anchor.uv
        && !uv.iter().all(|x| (0. ..=1.).contains(x))
    {
        return Err(Fault::new("anchor_uv", format!("`uv` {uv:?} leaves `{}`. Both numbers go from 0 to 1.", anchor.at))
            .fix("`uv: [0.5, 0.5]` is the middle. Use `offset` to go past an edge by metres."));
    }
    Ok(anchor.uv)
}

fn named(shape: &Shape, at: &str, uv: Option<[f64; 2]>) -> Result<Frame> {
    let Some(bounds) = shape.solid.bounds() else {
        return Err(Fault::new("anchor_empty", format!("The anchor `{at}` is on an empty shape."))
            .fix("Check that a cut did not remove the whole shape."));
    };
    if let Some(name) = at.strip_prefix("surface:") {
        return surface(shape, &bounds, name, uv);
    }
    if let Some(side) = side(&bounds, at, uv) {
        return Ok(side);
    }
    // `pin.0` is the pin that `pin.1` was copied from.
    let first = at.strip_suffix(".0").filter(|name| shape.marks.contains_key(&format!("{name}.1")));
    if let Some(mark) = shape.marks.get(at).or_else(|| shape.marks.get(first?)) {
        if uv.is_some() {
            return Err(Fault::new("anchor_uv", format!("`{at}` is a mark, which is a single point, so `uv` has no effect."))
                .fix("Use `offset` to move away from a mark."));
        }
        return Ok(*mark);
    }
    surface(shape, &bounds, at, uv)
}

fn side_way(side: &str) -> Option<DVec3> {
    Some(match side {
        "top" => DVec3::Y,
        "bottom" => -DVec3::Y,
        "front" => -DVec3::Z,
        "back" => DVec3::Z,
        "left" => -DVec3::X,
        "right" => DVec3::X,
        _ => return None,
    })
}
fn side(b: &Bounds, at: &str, uv: Option<[f64; 2]>) -> Option<Frame> {
    let normal = if at == "center" { DVec3::ZERO } else { side_way(at)? };
    let half = b.size() * 0.5;
    let mut f = Frame::new(b.center() + normal * half, if normal == DVec3::ZERO { DVec3::Y } else { normal });
    if let Some([u, v]) = uv {
        f.point += f.u * f.u.abs().dot(half) * (u * 2. - 1.) + f.v * f.v.abs().dot(half) * (v * 2. - 1.);
    }
    Some(f)
}

/// Surfaces that answer to a name. An exact match hides looser ones.
pub(in crate::kernel) fn find(solid: &Solid, name: &str) -> Vec<u32> {
    let pick = |test: &dyn Fn(&str) -> bool| -> Vec<u32> {
        (0..solid.surfaces.len()).filter(|&i| test(&solid.surfaces[i].name)).map(|i| i as u32).collect()
    };
    let exact = pick(&|n| n == name);
    if !exact.is_empty() {
        return exact;
    }
    (0..solid.surfaces.len()).filter(|&i| solid.surfaces[i].answers(name)).map(|i| i as u32).collect()
}
/// Surfaces that share one name because their shape was copied, copy by copy.
/// `bore` may stand for a wall and a floor, so each name counts by itself.
fn split(solid: &Solid, found: &[u32]) -> Vec<Vec<u32>> {
    let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
    let mut out: Vec<Vec<u32>> = vec![];
    for &s in found {
        let k = seen.entry(solid.surfaces[s as usize].name.as_str()).or_default();
        if out.len() <= *k {
            out.push(vec![]);
        }
        out[*k].push(s);
        *k += 1;
    }
    out
}
/// `bore.2` is the third of several surfaces called `bore`. A surface that is
/// really called that has been looked for before.
fn copy_of(solid: &Solid, name: &str) -> Result<Vec<u32>> {
    let Some((stem, Ok(k))) = name.rsplit_once('.').map(|(stem, k)| (stem, k.parse::<usize>())) else { return Ok(vec![]) };
    let mut copies = split(solid, &find(solid, stem));
    match copies.len() {
        0 | 1 => Ok(vec![]),
        n if k >= n => Err(Fault::new("unknown_anchor", format!("There are {n} copies of `{stem}`, from `{stem}.0` to `{stem}.{}`.", n - 1))
            .fix(format!("`{stem}.{}`", n - 1))),
        _ => Ok(copies.swap_remove(k)),
    }
}
/// Every copy of a name with the middle of its area.
fn choices(solid: &Solid, name: &str, copies: &[Vec<u32>]) -> String {
    let middle = |copy: &Vec<u32>| {
        let patch = curved::Patch::new(solid, copy);
        let total: f64 = patch.faces.iter().map(|f| f.cross.length()).sum();
        patch.faces.iter().map(|f| f.middle() * f.cross.length()).sum::<DVec3>() / total.max(1e-300)
    };
    let round = |x: f64| (x * 1e3).round() / 1e3 + 0.;
    let one = |(k, c): (usize, &Vec<u32>)| {
        let p = middle(c);
        format!("`{name}.{k}` at [{}, {}, {}]", round(p.x), round(p.y), round(p.z))
    };
    let mut out = copies.iter().enumerate().take(8).map(one).collect::<Vec<_>>().join(", ");
    if copies.len() > 8 {
        out += &format!(" and so on to `{name}.{}`", copies.len() - 1);
    }
    out
}
/// Each distinct surface name once, in order, shortened when there are many.
pub(in crate::kernel) fn names(solid: &Solid) -> String {
    let all: BTreeSet<&str> = solid.surfaces.iter().map(|s| s.name.as_str()).collect();
    listed(all)
}
/// The side of the world that all of a surface looks to, if there is one.
fn facing(solid: &Solid, name: &str) -> Option<&'static str> {
    let crosses = (0..solid.triangles.len()).filter(|&t| solid.surfaces[solid.owner[t] as usize].name == name).map(|t| {
        let [a, b, c] = solid.triangles[t].map(|i| solid.points[i as usize]);
        (b - a).cross(c - a)
    });
    let (sum, area) = crosses.fold((DVec3::ZERO, 0.), |(sum, area), c| (sum + c, area + c.length()));
    let way = sum / area.max(1e-300);
    SIDES[..6].iter().copied().find(|side| side_way(side).is_some_and(|n| way.dot(n) > 0.97))
}
/// The surface names, each with the side it looks to where the name says
/// another one: what is extruded along z has its `bottom` in front.
pub(in crate::kernel) fn names_facing(solid: &Solid) -> String {
    let all: BTreeSet<&str> = solid.surfaces.iter().map(|s| s.name.as_str()).collect();
    let more = all.len().saturating_sub(16);
    let one = |n: &str| match facing(solid, n) {
        Some(side) if !n.split('.').any(|w| w == side) => format!("`{n}` (faces {side})"),
        _ => format!("`{n}`"),
    };
    let list = all.into_iter().take(16).map(one).collect::<Vec<_>>().join(", ");
    if more > 0 { format!("{list} and {more} more") } else { list }
}
/// The one surface that looks to a side which no surface is named after.
pub(in crate::kernel) fn towards(solid: &Solid, side: &str) -> Option<String> {
    let all: BTreeSet<&str> = solid.surfaces.iter().map(|s| s.name.as_str()).collect();
    let mut found = all.into_iter().filter(|n| facing(solid, n) == Some(side));
    found.next().filter(|_| found.next().is_none()).map(str::to_owned)
}
fn listed<'a>(all: impl IntoIterator<Item = &'a str>) -> String {
    let all: Vec<&str> = all.into_iter().collect();
    let mut out = all.iter().take(16).map(|n| format!("`{n}`")).collect::<Vec<_>>().join(", ");
    if all.len() > 16 {
        out += &format!(" and {} more", all.len() - 16);
    }
    out
}
/// The nearest whole name or last segment.
pub(in crate::kernel) fn suggest(solid: &Solid, word: &str, extra: impl IntoIterator<Item = String>) -> Option<String> {
    let options: BTreeSet<String> = solid
        .surfaces
        .iter()
        .flat_map(|s| s.name.split('.').map(str::to_owned).chain([s.name.clone()]))
        .filter(|s| !s.is_empty() && !s.bytes().all(|b| b.is_ascii_digit()))
        .chain(extra)
        .collect();
    nearest(word, options.iter().map(String::as_str)).map(str::to_owned)
}

fn surface(shape: &Shape, bounds: &Bounds, name: &str, uv: Option<[f64; 2]>) -> Result<Frame> {
    let solid = &shape.solid;
    let mut found = find(solid, name);
    if found.is_empty() {
        found = copy_of(solid, name)?;
    }
    if found.is_empty() {
        let own = || shape.marks.keys().map(String::as_str).filter(|m| !m.contains('#'));
        let marks = if own().next().is_none() { String::new() } else { format!(" Marks: {}.", listed(own())) };
        let extra = SIDES.map(str::to_owned).into_iter().chain(own().map(str::to_owned));
        let fault = Fault::new(
            "unknown_anchor",
            format!(
                "No side, mark or surface is called `{name}`. Sides: {}.{marks} Surfaces: {}.",
                listed(SIDES),
                names(solid)
            ),
        );
        return Err(match suggest(solid, name, extra) {
            Some(s) => fault.fix(format!("`{s}`")),
            None => fault.fix("Use a name from the list, or `{point: [x, y, z]}`."),
        });
    }
    let scale = bounds.size().max_element().max(1e-9);
    let patch = curved::Patch::new(solid, &found);
    if let Some(f) = flat(&patch, scale, uv) {
        return Ok(f);
    }
    // `bore` names the wall and the floor of a blind hole. The wall decides.
    let round: Vec<u32> =
        found.iter().copied().filter(|&s| solid.surfaces[s as usize].kind == SurfaceKind::Curved).collect();
    if !round.is_empty() {
        found = round;
    }
    let all_flat = found.iter().all(|&s| solid.surfaces[s as usize].kind == SurfaceKind::Flat);
    if found.len() > 1 && (all_flat || !curved::coaxial(solid, &found, scale)) {
        let copies = split(solid, &found);
        if copies.len() > 1 {
            return Err(Fault::new("ambiguous_anchor", format!("There are {} copies of `{name}`: {}.", copies.len(), choices(solid, name, &copies)))
                .fix(format!("`{name}.0`")));
        }
        let own: BTreeSet<&str> = found.iter().map(|&s| solid.surfaces[s as usize].name.as_str()).collect();
        let fault = Fault::new(
            "ambiguous_anchor",
            format!("`{name}` matches {} surfaces that point different ways: {}.", found.len(), listed(own.iter().copied())),
        );
        return Err(fault.fix(format!("`{}`", own.first().copied().unwrap_or_default())));
    }
    curved::anchor(solid, &curved::Patch::new(solid, &found), uv).ok_or_else(|| {
        Fault::new("anchor_flat", format!("`{name}` has no area to anchor to.")).fix("Use a side such as `top`.")
    })
}

fn flat(patch: &curved::Patch, scale: f64, uv: Option<[f64; 2]>) -> Option<Frame> {
    let normal = patch.faces.iter().map(|f| f.cross).sum::<DVec3>();
    let total: f64 = patch.faces.iter().map(|f| f.cross.length()).sum();
    if total <= 0. || normal.length() < total * (1. - 1e-9) {
        return None;
    }
    let centroid = patch.faces.iter().map(|f| f.middle() * f.cross.length()).sum::<DVec3>() / total;
    let mut out = Frame::new(centroid, normal);
    let corners = || patch.faces.iter().flat_map(|f| f.corners);
    if corners().any(|p| (p - centroid).dot(out.normal).abs() > scale * 1e-6) {
        return None;
    }
    if let Some([u, v]) = uv {
        let span = |axis: DVec3, at: f64| {
            let (lo, hi) = corners().map(|p| (p - centroid).dot(axis)).fold((f64::MAX, f64::MIN), |(lo, hi), x| (lo.min(x), hi.max(x)));
            axis * (lo + (hi - lo) * at)
        };
        out.point = centroid + span(out.u, u) + span(out.v, v);
    }
    Some(out)
}
