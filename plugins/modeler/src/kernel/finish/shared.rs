//! Materials that belong to the project and not to the recipe.
//!
//! The modeler paints nothing for them. The engine draws them, and the same
//! one may lie on many models. So their faces are laid flat in real size: one
//! unit of the texture coordinates is one metre, upright on a wall and along
//! the grain where a part has one. A pattern is then as large on a house as on
//! a box, and `repeat` in the material says how often it fits in a metre.
use super::form::{Form, Piece};
use crate::kernel::{
    model::{Model, Part},
    preview::material::{self, Look},
    solid::SurfaceKind,
};
use glam::{DVec2, Vec2, Vec3};
use rayon::prelude::*;
use std::collections::BTreeMap;

/// What the engine draws where the project's material leaves something open.
pub const OPEN: Look = Look { color: Vec3::ONE, metal: 0., roughness: 0.55, glow: Vec3::ZERO, opacity: 1. };

/// How pictures show a material of the project: its own colour, `"#rrggbb"`,
/// and numbers, or what the engine draws where it sets none.
pub fn look(color: Option<&str>, roughness: Option<f32>, metallic: Option<f32>, opacity: Option<f32>, emission: Option<f32>) -> Look {
    let hex = |c: &str| c.strip_prefix('#').filter(|h| h.len() == 6).and_then(|h| u32::from_str_radix(h, 16).ok()).map(material::hex);
    let unit = |x: Option<f32>, open: f32| x.unwrap_or(open).clamp(0., 1.);
    let color = color.and_then(hex).unwrap_or(OPEN.color);
    Look {
        color,
        metal: unit(metallic, OPEN.metal),
        roughness: unit(roughness, OPEN.roughness),
        glow: color * emission.unwrap_or(0.).clamp(0., 4.),
        opacity: unit(opacity, OPEN.opacity),
    }
}

/// The materials of the project that some face wears: the name in the recipe
/// and the project's ID, in order.
pub fn worn(model: &Model) -> BTreeMap<String, String> {
    let of = |p: &Part, t: usize| p.solid.surfaces[p.solid.owner[t] as usize].material.or(p.material);
    let used: std::collections::BTreeSet<u32> = model.parts.iter().flat_map(|p| (0..p.solid.triangles.len()).filter_map(move |t| of(p, t))).collect();
    used.iter().filter_map(|&m| model.materials.get(m as usize)).filter_map(|m| Some((m.name.clone(), m.shared.clone()?))).collect()
}

/// Lay every face with such a material, beside the coordinates that the rest
/// of a part has.
pub fn lay(model: &Model, uvs: &mut BTreeMap<usize, Vec<[[f32; 2]; 3]>>) {
    let shared: Vec<bool> = model.materials.iter().map(|m| m.shared.is_some()).collect();
    if !shared.contains(&true) {
        return;
    }
    let laid: Vec<(usize, Vec<Laid>)> = model.parts.par_iter().enumerate().map(|(i, p)| (i, faces(p, &shared))).collect();
    for (i, list) in laid.into_iter().filter(|(_, l)| !l.is_empty()) {
        let all = uvs.entry(i).or_default();
        all.resize(model.parts[i].solid.triangles.len(), [[0.; 2]; 3]);
        list.into_iter().for_each(|(t, uv)| all[t] = uv);
    }
}
type Laid = (usize, [[f32; 2]; 3]);

fn faces(part: &Part, shared: &[bool]) -> Vec<Laid> {
    let solid = &part.solid;
    let paint = |s: u32| solid.surfaces[s as usize].material.or(part.material);
    let take = |s: u32| paint(s).is_some_and(|m| shared.get(m as usize) == Some(&true));
    if !solid.owner.iter().any(|&s| take(s)) {
        return vec![];
    }
    let form = Form::new(solid, &paint);
    let mut out = vec![];
    for chart in unwrap::charts(solid.shape(&solid.kinds()), &take, f64::INFINITY) {
        // Flush boards lie in one chart, and each follows its own grain.
        let owner = |t: u32| Some(&form.pieces[form.of[t as usize] as usize]).filter(|p| p.told);
        // How far each triangle has to turn. Flat faces that were unfolded
        // around a corner may differ by a quarter, and those part ways here.
        let turn = |k: usize| {
            let t = chart.triangles[k] as usize;
            let n = solid.normal(t).as_vec3();
            turn(&chart.uv[k], &solid.corners(t).map(|p| place(owner(t as u32), p.as_vec3(), n).as_dvec2()))
        };
        let flat = |k: usize| solid.surfaces[solid.owner[chart.triangles[k] as usize] as usize].kind == SurfaceKind::Flat;
        let mut lead: BTreeMap<u32, (f64, DVec2)> = BTreeMap::new();
        let own = |t: u32| if owner(t).is_some() { form.of[t as usize] + 1 } else { 0 };
        for (k, &t) in chart.triangles.iter().enumerate().filter(|(k, _)| flat(*k)) {
            let (area, best) = (solid.cross(t as usize).length(), lead.entry(own(t)).or_insert((0., DVec2::X)));
            if area > best.0 * 1.001 {
                *best = (area, turn(k).normalize_or(DVec2::X));
            }
        }
        let mut groups: BTreeMap<(u32, u8), Vec<usize>> = BTreeMap::new();
        for (k, &t) in chart.triangles.iter().enumerate() {
            let quarter = lead.get(&own(t)).filter(|_| flat(k)).map_or(0, |l| {
                let way = turn(k);
                let [ahead, left] = [l.1.dot(way), l.1.perp_dot(way)];
                if ahead >= left.abs() { 0 } else if ahead <= -left.abs() { 2 } else if left > 0. { 1 } else { 3 }
            });
            groups.entry((own(t), quarter)).or_default().push(k);
        }
        for list in groups.into_values() {
            let piece = owner(chart.triangles[list[0]]);
            let faces = || list.iter().map(|&k| (chart.triangles[k] as usize, &chart.uv[k]));
            // The turn and shift that bring the flat chart nearest to where
            // its faces lie. A flat face fits exactly.
            let (mut spin, mut from, mut to, mut total, mut flat) = (DVec2::ZERO, DVec2::ZERO, DVec2::ZERO, 0f64, 0f64);
            for (t, uv) in faces() {
                let n = solid.normal(t).as_vec3();
                let at = solid.corners(t).map(|p| place(piece, p.as_vec3(), n).as_dvec2());
                let area = solid.cross(t).length() * 0.5;
                spin += self::turn(uv, &at);
                from += (uv[0] + uv[1] + uv[2]) / 3. * area;
                to += (at[0] + at[1] + at[2]) / 3. * area;
                total += area;
                flat += (uv[1] - uv[0]).perp_dot(uv[2] - uv[0]) * 0.5;
            }
            let (from, to) = (from / total.max(1e-30), to / total.max(1e-30));
            let spin = spin.normalize_or(DVec2::X) * (total / flat.max(1e-30)).sqrt();
            out.extend(faces().map(|(t, uv)| {
                (t, uv.map(|p| {
                    let at = spin.rotate(p - from) + to;
                    // Images count rows downwards.
                    [at.x as f32, -at.y as f32]
                }))
            }));
        }
    }
    out
}

/// The turn that brings one triangle nearest to another, times its size.
fn turn(from: &[DVec2; 3], to: &[DVec2; 3]) -> DVec2 {
    (0..3).fold(DVec2::ZERO, |sum, k| {
        let (a, b) = (from[(k + 1) % 3] - from[k], to[(k + 1) % 3] - to[k]);
        sum + DVec2::new(a.dot(b), a.perp_dot(b))
    })
}
/// Where a point lies on its face: to the right and up, in metres.
fn place(piece: Option<&Piece>, p: Vec3, n: Vec3) -> Vec2 {
    if let Some(piece) = piece {
        let (p, n) = (piece.turn * (p - piece.center), piece.turn * n);
        let along = if n.x.abs() < 0.7 { Vec3::X } else { Vec3::Y };
        let along = (along - n * along.dot(n)).normalize_or(Vec3::X);
        return Vec2::new(p.dot(along), p.dot(n.cross(along)));
    }
    let steep = (1. - n.y * n.y).max(0.).sqrt();
    if steep < 0.2 {
        return Vec2::new(p.x, if n.y > 0. { -p.z } else { p.z });
    }
    // Rows stay level, and up a slope they follow its own length.
    Vec2::new(p.dot(Vec3::Y.cross(n) / steep), p.y / steep)
}
