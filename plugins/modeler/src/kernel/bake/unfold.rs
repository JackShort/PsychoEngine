//! Texture coordinates of its own for a mesh whose maps are to be baked.
use crate::kernel::{
    fault::Result,
    mesh::{Mesh, Set, UvSet},
    unwrap::{Kept, unwrap_with},
};
use glam::{Vec2, Vec4};
use std::collections::HashMap;

/// Lay the triangles of the materials that `take` wants out in one square of
/// `size` texels, and give them tangents that fit. Returns for each vertex of
/// each piece the one that it was before. The others keep what they have.
pub fn unfold(set: &mut Set, take: &(dyn Fn(u32) -> bool + Sync), size: usize) -> Result<Vec<Vec<u32>>> {
    let (model, kept) = set.figure();
    let wanted = |m: Option<u32>| m.is_none_or(take);
    // Every part shows a place of its own, so no two share their charts.
    let layout = unwrap_with(&model, &wanted, &[], &[], &|_, _| false, &|_, _| false, Some(size as u64), &mut Kept::default())?;
    let mut old = vec![];
    for (i, piece) in set.pieces.iter_mut().enumerate() {
        let mirrored = piece.place.matrix3.determinant() < 0.;
        let mut corners = vec![None; piece.mesh.triangles.len()];
        for (uv, &t) in layout.uvs[i].iter().zip(&kept[i]) {
            let [a, b, c] = *uv;
            corners[t as usize] = Some(if mirrored { [a, c, b] } else { [a, b, c] });
        }
        for (t, c) in corners.iter_mut().enumerate() {
            if !take(piece.mesh.material(t)) {
                *c = None;
            } else {
                // Too thin to have a place.
                c.get_or_insert([[0.; 2]; 3]);
            }
        }
        old.push(split(&mut piece.mesh, &corners)?);
    }
    Ok(old)
}

/// New coordinates for some triangles. A vertex where they differ becomes
/// several.
fn split(mesh: &mut Mesh, corners: &[Option<[[f32; 2]; 3]>]) -> Result<Vec<u32>> {
    let mut known: HashMap<(u32, Option<[u32; 2]>), u32> = HashMap::new();
    let mut old = vec![];
    let mut at = vec![];
    let mut own = vec![];
    let before = mesh.uvs.first().map(|u| u.at.clone());
    let name = mesh.uvs.first().map_or_else(|| "uv".to_owned(), |u| u.name.clone());
    for (tri, new) in mesh.triangles.iter_mut().zip(corners) {
        for (k, i) in tri.iter_mut().enumerate() {
            let uv = new.map(|c| c[k]);
            *i = *known.entry((*i, uv.map(|u| u.map(f32::to_bits)))).or_insert_with(|| {
                old.push(*i);
                at.push(uv.map_or_else(|| before.as_ref().map_or(Vec2::ZERO, |b| b[*i as usize]), Vec2::from_array));
                own.push(uv.is_some());
                old.len() as u32 - 1
            });
        }
    }
    mesh.pick(&old);
    mesh.uvs = vec![UvSet { name, at }];
    let tangents = std::mem::take(&mut mesh.tangents);
    if own.contains(&true) {
        mesh.make_tangents()?;
        for (i, t) in mesh.tangents.iter_mut().enumerate().filter(|(i, _)| !own[*i]) {
            *t = tangents.get(i).copied().unwrap_or(Vec4::ZERO);
        }
    } else {
        mesh.tangents = tangents;
    }
    Ok(old)
}

/// Tangents for the triangles that `take` wants, where a mesh that keeps its
/// texture coordinates has none.
pub fn frames(set: &mut Set, take: &(dyn Fn(u32) -> bool + Sync)) -> Result<()> {
    for mesh in set.pieces.iter_mut().map(|p| &mut p.mesh) {
        let mut own = vec![false; mesh.positions.len()];
        for t in (0..mesh.triangles.len()).filter(|&t| take(mesh.material(t))) {
            mesh.triangles[t].iter().for_each(|&i| own[i as usize] = true);
        }
        let has = |i: usize| mesh.tangents.get(i).is_some_and(|t| t.w != 0.);
        if mesh.uvs.is_empty() || (0..own.len()).all(|i| !own[i] || has(i)) {
            continue;
        }
        let old = std::mem::take(&mut mesh.tangents);
        mesh.make_tangents()?;
        for i in (0..own.len()).filter(|&i| !own[i]) {
            mesh.tangents[i] = old.get(i).copied().unwrap_or(Vec4::ZERO);
        }
    }
    Ok(())
}
