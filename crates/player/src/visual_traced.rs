//! Model parts that join the traced scene. A part qualifies when its entity
//! has no controller, so its placement is fixed for the level, its model has
//! no rig, and the piece neither deforms nor blends. Its box proxies stay in
//! the occluder tree for lamp visibility and for draws without the trace,
//! marked so that traced probe rays skip them. See traced.rs.
use super::*;
use crate::traced::Library;
use art::trace::Triangle;
use std::collections::BTreeMap;

/// Whether this piece of a part can be replaced by its triangles. The
/// planner marks the piece's box proxies by the same answer.
fn traceable(part: &Part, piece: &Piece) -> bool {
    if piece.skin.is_some() || piece.morph.is_some() || piece.node.is_some() || piece.tress.is_some() {
        return false;
    }
    let mut response = if part.imported { piece.material } else { part.finish };
    if part.override_layer.is_some() {
        response.cutoff = part.finish.cutoff;
    }
    let shading = part.finish.shading.or(response.shading).unwrap_or_default();
    !response.blend
        && response.cutoff <= 0.
        && shading.transmission() <= 0.
        && (!part.imported || response.color[3] >= 1.)
}

fn rgb(c: [u8; 4]) -> Vec3 {
    let v = Vec3::new(c[0] as f32, c[1] as f32, c[2] as f32) / 255.;
    v * v
}

impl Planner {
    /// Build the model trees of every qualifying part within `budget` rows
    /// and record which of its pieces were traced.
    pub(super) fn trace(&mut self, catalog: &Catalog, stream: &Stream, budget: usize) -> Library {
        let mut library = Library::new(budget);
        // One tree per model and set of traced pieces. A shape's colour is
        // the part's, so shapes of one kind share a tree.
        let mut trees: BTreeMap<(usize, bool, Vec<bool>), Option<usize>> = BTreeMap::new();
        for root in &mut self.roots {
            let fixed = root.controller.is_none() && root.visible;
            for part in &mut root.parts {
                let model = &catalog.models[part.slot];
                part.traced = vec![false; model.pieces.len()];
                if budget == 0 || !fixed || !part.gi || !model.rig.is_empty() || part.deformation.is_some() || part.finish.color[3] < 1. {
                    continue;
                }
                let pieces: Vec<bool> = model.pieces.iter().map(|p| traceable(part, p)).collect();
                if !pieces.contains(&true) {
                    continue;
                }
                let key = (part.slot, part.imported, pieces.clone());
                let tree = *trees.entry(key).or_insert_with(|| {
                    let mut triangles = vec![];
                    for (piece, _) in model.pieces.iter().zip(&pieces).filter(|(_, on)| **on) {
                        let Some(indices) = stream.indices.get(piece.first as usize..(piece.first + piece.count) as usize) else {
                            continue;
                        };
                        let points: Vec<[Vec3; 3]> = indices
                            .chunks_exact(3)
                            .map(|t| [t[0], t[1], t[2]].map(|i| Vec3::from_array(stream.vertices[i as usize].pos)))
                            .collect();
                        let open = !art::trace::closed(&points);
                        // An imported piece carries its own material. A
                        // shape takes the part's colour from the instance.
                        let m = &piece.material;
                        let (material, glow) = if part.imported {
                            let base = Vec3::from_slice(&m.color[..3]) * Vec3::from_array(m.average) * (1. - m.metallic * 0.25);
                            let emitted = Vec3::from_array(m.glow) * Vec3::from_array(m.emissive_average.unwrap_or([1.; 3]));
                            (base, emitted)
                        } else {
                            (Vec3::ONE, Vec3::ZERO)
                        };
                        for (t, p) in indices.chunks_exact(3).zip(points) {
                            let v = [t[0], t[1], t[2]].map(|i| &stream.vertices[i as usize]);
                            let normal: Vec3 = v.iter().map(|v| Vec3::new(v.normal[0] as f32, v.normal[1] as f32, v.normal[2] as f32)).sum();
                            let albedo = v.iter().map(|v| rgb(v.color)).sum::<Vec3>() / 3. * material;
                            // Emission is stored as a multiple of the albedo.
                            let emission = if glow.max_element() > 0. { glow.max_element() / albedo.max_element().max(0.02) } else { 0. };
                            triangles.push(Triangle { points: p, albedo, emission, two_sided: open }.facing(normal));
                        }
                    }
                    library.model(&triangles)
                });
                let Some(tree) = tree else { continue };
                let world = root.fallback * part.local;
                let finish = &part.finish;
                let tint = if part.imported {
                    Vec3::from_slice(&finish.color[..3])
                } else {
                    Vec3::from_slice(&finish.color[..3]) * Vec3::from_array(finish.average) * (1. - finish.metallic * 0.25)
                };
                if library.place(tree, world, tint, part.emission, root.tag) {
                    part.traced = pieces;
                }
            }
        }
        library
    }
}
