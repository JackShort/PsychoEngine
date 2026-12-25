//! Collision shapes for the bodies of a placed model: hulls for one that
//! moves, its own surface for one that stands still.
use crate::record::{self, Record, tidy};
use anyhow::{Context, Result, ensure};
use glam::{DAffine3, DQuat, DVec3};
use crate::kernel::{
    Solid,
    doc::JointKind,
    glb,
    model::{Model, Part},
};
use serde::Deserialize;
use std::f64::consts::TAU;
use pe_pcg::geometry::{FitKind, FitSettings, Mesh};
use world::Shape;

/// A static shape may be the mesh itself while it stays small enough to keep
/// in every revision.
const EXACT: usize = 4000;
const COMPOUND: usize = 16;
/// Corners and triangles of all pieces together, also set by the engine.
const CORNERS: usize = 256;
const FACES: usize = 496;
/// Most triangles for a detailed body that stands still, made simpler.
const LIGHT: usize = 12_000;
/// Squared, twice the area. The physics engine refuses smaller triangles.
const SLIVER: f32 = 2e-16;

fn mesh(points: &[DVec3], triangles: &[[u32; 3]]) -> Mesh {
    Mesh {
        positions: points.iter().map(|p| p.as_vec3().to_array()).collect(),
        indices: triangles.iter().flatten().copied().collect(),
        normals: vec![],
        uv: vec![],
    }
}
fn block(place: &DAffine3, half: DVec3) -> Shape {
    let half = half.max(DVec3::splat(0.001));
    let at = |i: u32| {
        let sign = |bit: u32| if i & bit == 0 { -1. } else { 1. };
        place.transform_point3(half * DVec3::new(sign(1), sign(2), sign(4))).as_vec3().to_array()
    };
    Shape::Convex {
        vertices: (0..8).map(at).collect(),
        triangles: vec![
            [0, 4, 6], [0, 6, 2], [1, 3, 7], [1, 7, 5], [0, 1, 5], [0, 5, 4],
            [2, 6, 7], [2, 7, 3], [0, 2, 3], [0, 3, 1], [4, 5, 7], [4, 7, 6],
        ],
    }
}
/// The corners furthest out in directions spread evenly, so a hull of them
/// lies inside the whole and keeps its shape.
fn outer(points: &[DVec3], count: usize) -> Vec<DVec3> {
    let mut picked: Vec<DVec3> = vec![];
    for i in 0..count {
        let y = 1. - 2. * (i as f64 + 0.5) / count as f64;
        let turn = i as f64 * TAU * 0.618_033_988_749_895;
        let r = (1. - y * y).sqrt();
        let d = DVec3::new(r * turn.cos(), y, r * turn.sin());
        if let Some(p) = points.iter().copied().max_by(|a, b| a.dot(d).total_cmp(&b.dot(d)))
            && !picked.contains(&p)
        {
            picked.push(p);
        }
    }
    picked
}
/// A hull with few corners. Dense shapes keep the farthest point in each of
/// many directions, which stays inside the true hull.
fn hull(points: &[DVec3]) -> Result<Shape> {
    let fit = |points: &[DVec3]| -> std::result::Result<Shape, String> {
        let settings = FitSettings { kind: FitKind::Convex, thickness: 0.002, ..Default::default() };
        let mut fit = settings.fit(&mesh(points, &[]))?;
        let piece = fit.shapes.swap_remove(0);
        shifted(piece.shape, DVec3::from(piece.translation.map(f64::from))).ok_or_else(|| "unexpected hull".into())
    };
    if points.len() <= 64
        && let Ok(shape) = fit(points)
    {
        return Ok(shape);
    }
    let mut last = String::new();
    // Thin, almost flat shapes such as a webbed foot leave faces too narrow to
    // join. Corners on a grid of a hundredth of the size have none of those.
    let low = points.iter().copied().fold(DVec3::INFINITY, DVec3::min);
    let step = (points.iter().copied().fold(DVec3::NEG_INFINITY, DVec3::max) - low).max_element() / 100.;
    let coarse: Vec<DVec3> = points.iter().map(|&p| if step > 0. { low + ((p - low) / step).round() * step } else { p }).collect();
    for points in [points, &coarse] {
        for count in [60, 44, 30, 18] {
            match fit(&outer(points, count)) {
                Ok(shape) => return Ok(shape),
                Err(e) => last = e,
            }
        }
    }
    anyhow::bail!("no collision hull: {last}")
}
fn shifted(shape: Shape, by: DVec3) -> Option<Shape> {
    match shape {
        Shape::Convex { mut vertices, triangles } | Shape::Mesh { mut vertices, triangles } => {
            for v in &mut vertices {
                *v = (DVec3::from(v.map(f64::from)) + by).as_vec3().to_array();
            }
            Some(Shape::Convex { vertices, triangles })
        }
        _ => None,
    }
}
/// Points spread over a capsule along Y, or a ball when `half` is 0.
fn rounded(radius: f64, half: f64) -> Vec<DVec3> {
    let mut out = vec![];
    for end in [-1., 1.] {
        for (tilt, count) in [(0f64, 10), (0.6, 10), (1.1, 6)] {
            for i in 0..count {
                let turn = f64::from(i) * TAU / f64::from(count);
                out.push(DVec3::new(tilt.cos() * turn.cos() * radius, end * (half + tilt.sin() * radius), tilt.cos() * turn.sin() * radius));
            }
        }
        out.push(DVec3::Y * end * (half + radius));
    }
    out
}
/// Shapes for one part, in the frame of its body. A body made of several
/// pieces only takes hulls and cylinders, so the rest become hulls.
fn fit(row: &record::Part, part: &Part, shift: DVec3) -> Result<Vec<Shape>> {
    let again;
    let fits = match &row.fits {
        Some(fits) => fits,
        None => {
            let alone = Model { parts: vec![Part { parent: None, ..part.clone() }], ..Model::default() };
            again = Vec::<record::Fit>::deserialize(&glb::metadata(&alone)["parts"][0]["colliders"])?;
            &again
        }
    };
    fits.iter()
        .map(|f| {
            let place = DAffine3::from_rotation_translation(DQuat::from_array(f.rotation).normalize(), shift + DVec3::from(f.translation));
            let moved = |points: &[DVec3]| -> Vec<DVec3> { points.iter().map(|p| place.transform_point3(*p)).collect() };
            Ok(match serde_json::from_value(f.shape.clone())? {
                Shape::Box { half_extents } => block(&place, DVec3::from(half_extents.map(f64::from))),
                Shape::Sphere { radius } => hull(&moved(&rounded(radius.into(), 0.)))?,
                Shape::Capsule { radius, half_height } => hull(&moved(&rounded(radius.into(), half_height.into())))?,
                Shape::Cylinder { radius, half_height, .. } => Shape::Cylinder {
                    radius,
                    half_height,
                    center: place.translation.as_vec3().to_array(),
                    axis: place.transform_vector3(DVec3::Y).normalize().as_vec3().to_array(),
                },
                other => hull(&moved(&corners(&other).0))?,
            })
        })
        .collect()
}
fn corners(shape: &Shape) -> (Vec<DVec3>, DVec3) {
    let points: Vec<DVec3> = match shape {
        Shape::Convex { vertices, .. } | Shape::Mesh { vertices, .. } => vertices.iter().map(|v| DVec3::from(v.map(f64::from))).collect(),
        Shape::Cylinder { radius, half_height, center, axis } => {
            let axis = DVec3::from(axis.map(f64::from));
            let (u, v) = axis.any_orthonormal_pair();
            let (r, h, c) = (f64::from(*radius), f64::from(*half_height), DVec3::from(center.map(f64::from)));
            (0..32)
                .map(|i| {
                    let turn = f64::from(i / 2) * TAU / 16.;
                    c + axis * if i % 2 == 0 { h } else { -h } + (u * turn.cos() + v * turn.sin()) * r
                })
                .collect()
        }
        _ => vec![],
    };
    let center = points.iter().sum::<DVec3>() / points.len().max(1) as f64;
    (points, center)
}
fn apart(a: &Shape, b: &Shape) -> bool {
    Shape::Compound { parts: vec![a.clone(), b.clone()] }.compound_properties(1., [0.; 3]).is_ok()
}
/// A collider with the parts it stands for.
pub(super) struct Piece {
    shape: Shape,
    parts: Vec<usize>,
}
/// Pieces that became one hull, and the open space it fills in cubic metres.
pub(super) struct Melt {
    parts: Vec<usize>,
    filled: f64,
    /// For the limit on pieces, not because they overlap.
    many: bool,
}
pub(super) fn volume(shape: &Shape) -> f64 {
    match shape {
        Shape::Convex { vertices, triangles } => {
            let at = |i: u16| DVec3::from(vertices[usize::from(i)].map(f64::from));
            let six: f64 = triangles.iter().map(|t| t.map(at)).map(|[a, b, c]| a.dot(b.cross(c))).sum();
            six.abs() / 6.
        }
        Shape::Cylinder { radius, half_height, .. } => std::f64::consts::PI * f64::from(*radius).powi(2) * 2. * f64::from(*half_height),
        Shape::Compound { parts } => parts.iter().map(volume).sum(),
        _ => 0.,
    }
}
fn melt(a: &mut Piece, b: Piece, many: bool, melted: &mut Vec<Melt>) -> Result<()> {
    let points: Vec<DVec3> = corners(&a.shape).0.into_iter().chain(corners(&b.shape).0).collect();
    let whole = hull(&points)?;
    let filled = (volume(&whole) - volume(&a.shape) - volume(&b.shape)).max(0.);
    a.shape = whole;
    a.parts.extend(b.parts);
    a.parts.sort_unstable();
    a.parts.dedup();
    melted.push(Melt { parts: a.parts.clone(), filled, many });
    Ok(())
}
/// The colliders of one part, in the frame of its body.
pub(super) fn colliders(record: &Record, model: &Model, i: usize, shift: DVec3) -> Result<Vec<Piece>> {
    let fits = fit(&record.parts[i], &model.parts[i], shift).with_context(|| format!("collider of {}", model.parts[i].name))?;
    Ok(fits.into_iter().map(|shape| Piece { shape, parts: vec![i] }).collect())
}
/// One shape for a body that stands still: a surface, pieces or both. Pieces
/// that overlap stay as they are, side by side in one mesh, so an opening
/// between them stays open.
pub(super) fn standing(surface: Option<Shape>, mut list: Vec<Piece>) -> Result<Shape> {
    let (mut vertices, mut triangles) = (vec![], vec![]);
    match surface {
        Some(shape) if list.is_empty() => return Ok(shape),
        Some(Shape::Mesh { vertices: v, triangles: t }) => {
            vertices = v;
            triangles = t.into_iter().map(|t| t.map(u32::from)).collect();
        }
        // Nothing to touch.
        _ if list.is_empty() => return Ok(Shape::Sphere { radius: 0.01 }),
        _ if list.len() == 1 => return Ok(list.remove(0).shape),
        _ => {
            let all = Shape::Compound { parts: list.iter().map(|p| p.shape.clone()).collect() };
            if all.compound_properties(1., [0.; 3]).is_ok() {
                return Ok(all);
            }
        }
    }
    for part in &list {
        let round = if matches!(part.shape, Shape::Cylinder { .. }) { Some(hull(&corners(&part.shape).0)?) } else { None };
        if let Shape::Convex { vertices: v, triangles: t } = round.as_ref().unwrap_or(&part.shape) {
            let first = vertices.len() as u32;
            vertices.extend(v.iter().copied());
            triangles.extend(t.iter().map(|t| t.map(|i| first + u32::from(i))));
        }
    }
    ensure!(vertices.len() <= 65_535, "the colliders have {} corners and one body can hold 65,535. Give fewer parts a collider", vertices.len());
    Ok(soup(vertices, &triangles))
}
/// The surface of a still body, as it is or made simpler. None for no parts
/// and for one that stays too detailed to keep in every revision.
pub(super) fn skin(solid: &Solid) -> Option<Shape> {
    if solid.triangles.is_empty() {
        return None;
    }
    if solid.triangles.len() <= EXACT && solid.points.len() <= 65_535 {
        return Some(soup(solid.points.iter().map(|p| p.as_vec3().to_array()).collect(), &solid.triangles));
    }
    lighter(solid, close(solid))
}
/// A mesh shape without the triangles that lose their area when positions
/// are rounded.
fn soup(vertices: Vec<[f32; 3]>, triangles: &[[u32; 3]]) -> Shape {
    let flat = |t: &[u32; 3]| {
        let [a, b, c] = t.map(|i| glam::Vec3::from(vertices[i as usize]));
        (b - a).cross(c - a).length_squared() <= SLIVER
    };
    Shape::Mesh { triangles: triangles.iter().filter(|t| !flat(t)).map(|t| t.map(|i| i as u16)).collect(), vertices }
}
/// The surface of a detailed body that stands still, with fewer triangles but
/// never further off than `within`. None when it needs more than `LIGHT`.
fn lighter(solid: &Solid, within: f64) -> Option<Shape> {
    use meshopt::{SimplifyOptions as S, VertexDataAdapter};
    let points: Vec<[f32; 3]> = solid.points.iter().map(|p| p.as_vec3().to_array()).collect();
    let indices: Vec<u32> = solid.triangles.iter().flatten().copied().collect();
    let adapter = VertexDataAdapter::new(bytemuck::cast_slice(&points), 12, 0).ok()?;
    let mut kept = meshopt::simplify(&indices, &adapter, EXACT * 3, within as f32, S::ErrorAbsolute | S::Prune, None);
    if kept.is_empty() || kept.len() > LIGHT * 3 {
        return None;
    }
    let vertices = meshopt::optimize_vertex_fetch(&mut kept, &points);
    let triangles: Vec<[u32; 3]> = kept.chunks_exact(3).map(|t| [t[0], t[1], t[2]]).collect();
    (vertices.len() <= 65_535).then(|| soup(vertices, &triangles))
}
/// Fewer corners where one compound would have more than the engine takes.
/// Every piece only gets smaller, so pieces that were apart stay apart.
fn thin(list: &mut [Piece]) {
    loop {
        let size = |p: &Piece| if let Shape::Convex { vertices, triangles } = &p.shape { (vertices.len(), triangles.len()) } else { (0, 0) };
        let total = list.iter().map(size).fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
        let Some(most) = list.iter_mut().max_by_key(|p| size(p).0) else { return };
        let corners_now = size(most).0;
        if total.0 <= CORNERS && total.1 <= FACES || corners_now <= 8 {
            return;
        }
        let points = corners(&most.shape).0;
        let less = (corners_now * 3 / 4).max(8);
        let Some(shape) = (6..=less).rev().find_map(|n| hull(&outer(&points, n)).ok()) else { return };
        most.shape = shape;
    }
}
/// The corners of a convex shape on one side of a plane.
fn side(points: &[DVec3], faces: &[[usize; 3]], n: DVec3, d: f64) -> Vec<DVec3> {
    let above = |p: DVec3| p.dot(n) - d;
    let mut out: Vec<DVec3> = points.iter().copied().filter(|&p| above(p) >= 0.).collect();
    for f in faces {
        for k in 0..3 {
            let (a, b) = (points[f[k]], points[f[(k + 1) % 3]]);
            let (x, y) = (above(a), above(b));
            // Both faces of an edge visit it, once in each direction.
            if x > 0. && y < 0. {
                out.push(a.lerp(b, x / (x - y)));
            }
        }
    }
    out
}
fn faces(shape: &Shape) -> Option<(Vec<DVec3>, Vec<[usize; 3]>)> {
    let round = if matches!(shape, Shape::Cylinder { .. }) { Some(hull(&corners(shape).0).ok()?) } else { None };
    let Shape::Convex { triangles, .. } = round.as_ref().unwrap_or(shape) else { return None };
    Some((corners(round.as_ref().unwrap_or(shape)).0, triangles.iter().map(|t| t.map(usize::from)).collect()))
}
/// What of `b` lies outside `a`, as convex pieces, the largest first. None when
/// that takes too many.
fn carve(b: &Shape, a: &Shape) -> Option<Vec<Shape>> {
    // The engine calls pieces that touch overlapping when rounding says so.
    const GAP: f64 = 5e-4;
    let (points, around) = faces(a)?;
    let middle = points.iter().sum::<DVec3>() / points.len() as f64;
    let mut planes: Vec<(DVec3, f64)> = vec![];
    for t in around {
        let [x, y, z] = t.map(|i| points[i]);
        let n = (y - x).cross(z - x).normalize_or_zero();
        let n = if n.dot(x - middle) < 0. { -n } else { n };
        if n != DVec3::ZERO && planes.iter().all(|p| p.0.dot(n) < 0.9999) {
            planes.push((n, n.dot(x) + GAP));
        }
    }
    let whole = volume(b);
    let mut rest = b.clone();
    let mut out: Vec<Shape> = vec![];
    for _ in 0..8 {
        let (points, around) = faces(&rest)?;
        // Hulls cost most, so only the planes with the most in front.
        let depth = |p: &(DVec3, f64)| points.iter().map(|x| (x.dot(p.0) - p.1).max(0.)).sum::<f64>();
        let mut near: Vec<(f64, usize)> = planes.iter().enumerate().map(|(i, p)| (depth(p), i)).collect();
        near.sort_by(|a, b| b.0.total_cmp(&a.0));
        let best = near
            .into_iter()
            .take(6)
            .filter(|&(_, i)| points.iter().any(|x| x.dot(planes[i].0) - planes[i].1 > 3e-3))
            .filter_map(|(_, i)| Some((hull(&side(&points, &around, planes[i].0, planes[i].1)).ok()?, i)))
            .max_by(|a, b| volume(&a.0).total_cmp(&volume(&b.0)));
        let Some((piece, i)) = best.filter(|b| volume(&b.0) > whole * 0.03) else {
            out.sort_by(|a, b| volume(b).total_cmp(&volume(a)));
            return Some(out);
        };
        if !apart(a, &piece) {
            return None;
        }
        out.push(piece);
        let inner = side(&points, &around, -planes[i].0, -planes[i].1);
        match hull(&inner) {
            Ok(shape) if volume(&shape) > whole * 0.01 => rest = shape,
            _ => {
                out.sort_by(|a, b| volume(b).total_cmp(&volume(a)));
                return Some(out);
            }
        }
    }
    None
}
/// Two pieces that overlap, made into pieces that do not. `most` limits what
/// one of them may be cut into.
fn untangle(a: Piece, b: Piece, most: usize, melted: &mut Vec<Melt>) -> Result<Vec<Piece>> {
    let (a, b) = if volume(&a.shape) < volume(&b.shape) { (b, a) } else { (a, b) };
    let whole = hull(&corners(&a.shape).0.into_iter().chain(corners(&b.shape).0).collect::<Vec<_>>())?;
    // Together they are nearly convex, and one piece is cheaper than two.
    let seam = volume(&whole) - volume(&a.shape) - volume(&b.shape) < volume(&whole) * 0.01;
    if !seam {
        let mut ways: Vec<(bool, Vec<Shape>)> = vec![];
        for swap in [false, true] {
            let (keep, cut) = if swap { (&b, &a) } else { (&a, &b) };
            let Some(mut list) = carve(&cut.shape, &keep.shape) else { continue };
            // Leave a scrap out sooner than fill a space.
            if list.len() > most && list[most..].iter().map(volume).sum::<f64>() <= volume(&cut.shape) * 0.05 {
                list.truncate(most);
            }
            if list.len() <= most {
                ways.push((swap, list));
            }
        }
        if let Some((swap, list)) = ways.into_iter().min_by_key(|w| (w.1.len(), w.0)) {
            let (keep, cut) = if swap { (b, a) } else { (a, b) };
            let mut out: Vec<Piece> = list.into_iter().map(|shape| Piece { shape, parts: cut.parts.clone() }).collect();
            out.insert(0, keep);
            return Ok(out);
        }
    }
    let mut one = a;
    melt(&mut one, b, false, melted)?;
    Ok(vec![one])
}
/// One shape for a body that moves. The physics engine wants pieces that do
/// not overlap, and parts usually sink into each other, so what two pieces
/// share is cut from one of them. What cannot be cut, or is over the limit on
/// pieces, becomes one hull, and `melted` tells which.
pub(super) fn combine(mut list: Vec<Piece>, melted: &mut Vec<Melt>) -> Result<Shape> {
    let mut most = 4;
    loop {
        let mut i = 0;
        while i < list.len() {
            let Some(j) = (i + 1..list.len()).find(|&j| !apart(&list[i].shape, &list[j].shape)) else {
                i += 1;
                continue;
            };
            let (b, a) = (list.remove(j), list.remove(i));
            // Many small cuts would never end.
            let most = if list.len() > 4 * COMPOUND { 1 } else { most };
            let made = untangle(a, b, most, melted)?;
            list.splice(i..i, made);
        }
        if list.len() <= COMPOUND {
            break;
        }
        // Join the two pieces that fill the least space between them. Boxes
        // around them tell which pairs are worth a hull.
        most = 1;
        let boxes: Vec<(DVec3, DVec3, f64)> = list
            .iter()
            .map(|p| {
                let points = corners(&p.shape).0;
                let (lo, hi) = points.iter().fold((DVec3::INFINITY, DVec3::NEG_INFINITY), |(a, b), &x| (a.min(x), b.max(x)));
                (lo, hi, volume(&p.shape))
            })
            .collect();
        let mut pairs: Vec<(f64, usize, usize)> = vec![];
        for (i, a) in boxes.iter().enumerate() {
            for (j, b) in boxes.iter().enumerate().skip(i + 1) {
                pairs.push(((a.1.max(b.1) - a.0.min(b.0)).element_product() - a.2 - b.2, i, j));
            }
        }
        pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
        let fill = |&(_, i, j): &(f64, usize, usize)| {
            let points: Vec<DVec3> = corners(&list[i].shape).0.into_iter().chain(corners(&list[j].shape).0).collect();
            Some((volume(&hull(&points).ok()?) - boxes[i].2 - boxes[j].2, i, j))
        };
        let (_, i, j) = pairs.iter().take(12).filter_map(fill).min_by(|a, b| a.0.total_cmp(&b.0)).unwrap_or(pairs[0]);
        let gone = list.remove(j);
        melt(&mut list[i], gone, true, melted)?;
    }
    thin(&mut list);
    Ok(match list.len() {
        // Nothing to touch. The joint still needs a body.
        0 => Shape::Sphere { radius: 0.01 },
        1 => list.remove(0).shape,
        _ => {
            let all = Shape::Compound { parts: list.iter().map(|p| p.shape.clone()).collect() };
            if all.compound_properties(1., [0.; 3]).is_ok() {
                all
            } else {
                let mut one = list.remove(0);
                for other in list {
                    melt(&mut one, other, false, melted)?;
                }
                one.shape
            }
        }
    })
}
/// How far a simpler mesh may lie from the true surface, in metres.
fn close(solid: &Solid) -> f64 {
    solid.bounds().map_or(0.002, |b| (b.size().length() * 2e-3).clamp(0.002, 0.02))
}
/// What to tell about a part whose colliders fill its inside.
pub(super) fn filled(record: &Record, model: &Model, i: usize, pieces: &[Piece], body: &str) -> Option<String> {
    // A wheel rolls on its hull, spokes or not.
    if model.parts[i].joint.as_ref().is_some_and(|j| j.kind == JointKind::Spin) {
        return None;
    }
    let far = record.parts[i].fits.as_ref()?.iter().map(|f| f.error).fold(0., f64::max);
    let held: f64 = pieces.iter().filter(|p| p.parts == [i]).map(|p| volume(&p.shape)).sum();
    let ratio = held / model.parts[i].solid.volume().abs().max(1e-9);
    // Closer than this nobody notices, and simple shapes always take a little
    // more than the part. A plank door in one box takes twice its room.
    (far > 0.05 && ratio > 3.).then(|| {
        format!(
            "The colliders of `{}` in `{body}` take {ratio:.1} times the room of the part itself and stray up to {far:.2} m, so a space inside it may be filled. \
             Give it `collider: \"hulls\"`, or `collider: [...]` with plain shapes around the space.",
            model.parts[i].name
        )
    })
}
/// What to tell about pieces that melted and closed something.
pub(super) fn closed(body: &str, melted: &[Melt], whole: f64, model: &Model) -> Option<String> {
    let filled: f64 = melted.iter().map(|m| m.filled).sum();
    // Less than this is a seam between two pieces, not an opening.
    if filled <= whole * 0.03 {
        return None;
    }
    let mut parts: Vec<usize> = melted.iter().filter(|m| m.filled > 0.).flat_map(|m| m.parts.clone()).collect();
    parts.sort_unstable();
    parts.dedup();
    let mut names: Vec<String> = parts.iter().take(6).map(|&i| format!("`{}`", model.parts[i].name)).collect();
    if parts.len() > names.len() {
        names.push(format!("{} more", parts.len() - names.len()));
    }
    let many = melted.iter().filter(|m| m.many).map(|m| m.filled).sum::<f64>() > filled * 0.5;
    let why = if many { format!("are more than the {COMPOUND} pieces a moving body can have") } else { "overlap, which a moving body cannot have".into() };
    let litres = filled * 1000.;
    let size = if litres < 10. { format!("{litres:.1}") } else { format!("{litres:.0}") };
    Some(format!(
        "The colliders of {} {why}. Some became one hull in `{body}`, which fills {size} litres of open space, so an opening between them may be closed. \
         Give the part `collider: [...]` with at most {COMPOUND} plain shapes that do not overlap, or make these parts one part with `collider: \"hulls\"`. A body that never moves keeps its openings: place it with fixed: true.",
        names.join(", ")
    ))
}
pub(super) fn label(shape: &Shape) -> String {
    match shape {
        Shape::Compound { parts } => format!("{} pieces", parts.len()),
        Shape::Mesh { triangles, .. } => format!("mesh, {} triangles", triangles.len()),
        Shape::Convex { vertices, .. } if vertices.len() == 8 => "box".into(),
        Shape::Convex { vertices, .. } => format!("hull, {} corners", vertices.len()),
        Shape::Cylinder { .. } => "cylinder".into(),
        Shape::Capsule { radius, half_height } => {
            format!("capsule, {} m tall, {} m wide", tidy(2. * f64::from(radius + half_height)), tidy(2. * f64::from(*radius)))
        }
        Shape::Sphere { radius } if *radius <= 0.01 => "none".into(),
        _ => "simple".into(),
    }
}
/// A shape for a model that the scene shows larger or smaller. The physics
/// engine takes shapes in metres and does not scale them.
pub(super) fn stretch(shape: Shape, by: DVec3) -> Result<Shape> {
    if by == DVec3::ONE {
        return Ok(shape);
    }
    let even = by.max_element() - by.min_element() < 1e-6;
    let (long, wide) = (by.y as f32, by.x.max(by.z) as f32);
    let each = |v: [f32; 3]| (DVec3::from(v.map(f64::from)) * by).as_vec3().to_array();
    Ok(match shape {
        Shape::Compound { parts } => Shape::Compound { parts: parts.into_iter().map(|s| stretch(s, by)).collect::<Result<_>>()? },
        Shape::Convex { vertices, triangles } => Shape::Convex { vertices: vertices.into_iter().map(each).collect(), triangles },
        Shape::Mesh { vertices, triangles } => Shape::Mesh { vertices: vertices.into_iter().map(each).collect(), triangles },
        Shape::Box { half_extents } => Shape::Box { half_extents: each(half_extents) },
        Shape::Sphere { radius } => Shape::Sphere { radius: radius * by.max_element() as f32 },
        Shape::Capsule { radius, half_height } => Shape::Capsule { radius: radius * wide, half_height: ((half_height + radius) * long - radius * wide).max(0.) },
        Shape::Cylinder { radius, half_height, center, axis } if even => Shape::Cylinder { radius: radius * long, half_height: half_height * long, center: each(center), axis },
        // An oval one is a hull with few corners, as a body may have many.
        other => hull(&outer(&corners(&other).0.into_iter().map(|p| p * by).collect::<Vec<_>>(), 14))?,
    })
}
