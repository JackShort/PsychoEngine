//! Takes away what the cut added and nobody sees: the small triangles along a break that lie in
//! one plane, and the finest bumps of its faces.
use super::{Corner, Triangle};
use std::collections::HashMap;

/// `whole` marks the solids that were not cut. They stay as they are.
pub(super) fn out(triangles: &mut Vec<Triangle>, whole: &[Option<u32>], error: f32) {
    let mut cut: Vec<Triangle> = vec![];
    triangles.retain(|t| {
        let stays = whole[t.solid as usize].is_some();
        if !stays {
            cut.push(*t);
        }
        stays
    });
    cut.sort_by_key(|t| (t.solid, t.cell, t.piece));
    // One material at a time. Where two of them meet in one body, the edge stays as it is.
    let bodies = cut.chunk_by(|a, b| (a.solid, a.cell) == (b.solid, b.cell));
    let mut jobs: Vec<(&[Triangle], bool, Vec<Triangle>)> = bodies
        .flat_map(|body| {
            let mixed = body[0].piece != body[body.len() - 1].piece;
            body.chunk_by(|a, b| a.piece == b.piece).map(move |t| (t, mixed, vec![]))
        })
        .collect();
    world::parallel::par_for_each_mut_or_alone(&mut jobs, 2, |_, (from, mixed, to)| *to = simple(from, *mixed, error));
    for (_, _, t) in jobs {
        triangles.extend(t);
    }
}
fn simple(triangles: &[Triangle], mixed: bool, error: f32) -> Vec<Triangle> {
    let mut known: HashMap<[u32; 12], u32> = HashMap::new();
    let mut corners: Vec<Corner> = vec![];
    let ids: Vec<u32> = triangles
        .iter()
        .flat_map(|t| t.corners)
        .map(|c| {
            let key = [c.p.x, c.p.y, c.p.z, c.n.x, c.n.y, c.n.z, c.uv[0], c.uv[1], c.paint[0], c.paint[1], c.paint[2], c.paint[3]];
            *known.entry(key.map(|v| (v + 0.).to_bits())).or_insert_with(|| {
                corners.push(c);
                corners.len() as u32 - 1
            })
        })
        .collect();
    let places: Vec<[f32; 3]> = corners.iter().map(|c| c.p.to_array()).collect();
    // How many metres a change of one is worth in each.
    const WORTH: [f32; 9] = [0.03, 0.03, 0.03, 0.1, 0.1, 0.1, 0.1, 0.05, 0.05];
    let looks: Vec<f32> = corners.iter().flat_map(|c| [c.n.x, c.n.y, c.n.z, c.paint[0], c.paint[1], c.paint[2], c.paint[3], c.uv[0], c.uv[1]]).collect();
    let adapter = meshopt::VertexDataAdapter::new(bytemuck::cast_slice(&places), 12, 0).expect("three numbers to a place");
    let mut options = meshopt::SimplifyOptions::ErrorAbsolute;
    options.set(meshopt::SimplifyOptions::LockBorder, mixed);
    let left = meshopt::simplify_with_attributes_and_locks(
        &ids, &adapter, &looks, &WORTH, 36, &vec![false; corners.len()], 0, error, options, None,
    );
    let first = triangles[0];
    left.chunks_exact(3).map(|t| Triangle { corners: [t[0], t[1], t[2]].map(|i| corners[i as usize]), ..first }).collect()
}
