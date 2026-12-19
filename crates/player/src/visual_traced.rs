//! Model parts that join the traced scene. A part qualifies when its entity
//! has no controller, so its placement is fixed for the level, its model has
//! no rig, and the piece neither deforms nor blends. Its box proxies stay in
//! the occluder tree for lamp visibility and for draws without the trace,
//! marked so that traced probe rays skip them. See traced.rs.
use super::*;
use crate::traced::Library;
use art::trace::{Cooked, model_triangles, opaque, rigid_piece};
use std::collections::BTreeMap;

/// Whether this piece of a part can be replaced by its triangles. The
/// planner marks the piece's box proxies by the same answer.
fn traceable(part: &Part, piece: &Piece) -> bool {
    if !rigid_piece(piece) {
        return false;
    }
    let mut response = if part.imported { piece.material } else { part.finish };
    if part.override_layer.is_some() {
        response.cutoff = part.finish.cutoff;
    }
    let shading = part.finish.shading.or(response.shading).unwrap_or_default();
    opaque(&response, shading) && (!part.imported || response.color[3] >= 1.)
}

impl Planner {
    /// Build the model trees of every qualifying part within `budget` rows
    /// and record which of its pieces were traced.
    pub(super) fn trace(&mut self, catalog: &Catalog, cooked: &Cooked, stream: &Stream, budget: usize) -> Library {
        let mut library = Library::new(budget);
        // One tree per model and set of traced pieces. A shape's colour is
        // the part's, so shapes of one kind share a tree. The package may
        // carry the tree's shape.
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
                    let triangles = model_triangles(model, stream, &pieces, part.imported);
                    library.model(&triangles, cooked.model(part.slot, part.imported, &pieces))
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
