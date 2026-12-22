//! Model parts that join the traced scene. Rigid opaque parts — static
//! placements, static physics bodies, and moving rigid props/bodies — share
//! each model's resident BLAS triangle tree and update their placements via
//! fast per-frame TLAS-only refit. Skinned, morphed, deformed, wind-swaying,
//! hair-strand, and blended parts stay on box proxies. Box proxies remain in
//! the occluder tree for lamp visibility and fallback, flagged as covered
//! whenever their traced instance is active. See traced.rs.
use super::*;
use crate::traced::{Library, TriangleSurface};
use art::trace::{Cooked, Triangle, model_triangles, opaque, rigid_piece};
use std::collections::BTreeMap;

/// Whether this piece of a part can be replaced by its triangles. The
/// planner marks the piece's box proxies by the same answer.
fn traceable(part: &Part, piece: &Piece) -> bool {
    if !rigid_piece(piece) {
        return false;
    }
    let mut response = if part.imported { piece.material.clone() } else { part.finish.clone() };
    if part.override_layer.is_some() {
        response.cutoff = part.finish.cutoff;
    }
    let shading = part.finish.shading.or(response.shading).unwrap_or_default();
    opaque(&response, shading) && (!part.imported || response.color[3] >= 1.)
}

fn linear_vertex_rgb(c: [u8; 4]) -> Vec3 {
    let v = Vec3::new(c[0] as f32, c[1] as f32, c[2] as f32) / 255.;
    v * v
}

/// Extract per-triangle UV/material metadata aligned 1:1 with `model_triangles`.
/// When `override_layer` is set, updates `triangles` in place to carry the
/// override layer's fallback average/metallic so `SurfaceAlbedoCache` enriches
/// both imported models and textured primitives without double-multiplying.
fn model_surfaces(
    model: &art::visual::Model,
    stream: &Stream,
    pieces: &[bool],
    imported: bool,
    override_layer: Option<u32>,
    finish: &Finish,
    triangles: &mut [Triangle],
) -> Vec<TriangleSurface> {
    let mut surfaces = Vec::with_capacity(triangles.len());
    let mut tri_idx = 0usize;
    for (piece, _) in model.pieces.iter().zip(pieces).filter(|(_, on)| **on) {
        let Some(indices) = stream.indices.get(piece.first as usize..(piece.first + piece.count) as usize) else {
            continue;
        };
        let m = &piece.material;
        let repeat = finish.repeat * if imported { m.repeat } else { 1. };
        let (material_slot, emissive_slot, base_factor, fallback_average, base_glow, fallback_emissive) =
            if imported {
                if let Some(layer) = override_layer {
                    (
                        Some(layer),
                        m.emissive_map,
                        Vec3::from_slice(&m.color[..3]) * 0.75,
                        Vec3::from_array(finish.average),
                        Vec3::from_array(m.glow),
                        Vec3::from_array(m.emissive_average.unwrap_or([1.; 3])),
                    )
                } else {
                    (
                        m.texture,
                        m.emissive_map,
                        Vec3::from_slice(&m.color[..3]) * (1. - m.metallic * 0.25),
                        Vec3::from_array(m.average),
                        Vec3::from_array(m.glow),
                        Vec3::from_array(m.emissive_average.unwrap_or([1.; 3])),
                    )
                }
            } else if let Some(layer) = override_layer {
                (
                    Some(layer),
                    None,
                    Vec3::ONE,
                    Vec3::from_array(finish.average),
                    Vec3::ZERO,
                    Vec3::ONE,
                )
            } else {
                (None, None, Vec3::ONE, Vec3::ONE, Vec3::ZERO, Vec3::ONE)
            };
        for t in indices.chunks_exact(3) {
            let v = [t[0], t[1], t[2]].map(|i| &stream.vertices[i as usize]);
            let vcol = v.iter().map(|v| linear_vertex_rgb(v.color)).sum::<Vec3>() / 3.;
            let base_albedo = vcol * base_factor;
            let uvs = v.map(|v| [v.uv[0] * repeat, v.uv[1] * repeat]);
            let two_sided = triangles.get(tri_idx).is_some_and(|tri| tri.two_sided);
            if override_layer.is_some()
                && let Some(tri) = triangles.get_mut(tri_idx)
            {
                tri.albedo = base_albedo * fallback_average;
                let glow = base_glow * fallback_emissive;
                tri.emission = if glow.max_element() > 0. {
                    glow.max_element() / tri.albedo.max_element().max(0.02)
                } else {
                    0.
                };
            }
            surfaces.push(TriangleSurface {
                row: tri_idx,
                material_slot,
                emissive_slot,
                uvs,
                base_albedo,
                fallback_average,
                base_glow,
                fallback_emissive,
                two_sided,
            });
            tri_idx += 1;
        }
    }
    surfaces
}

/// Compute the instance tint multiplier matching `traced_tint` in `Planner::extract`.
pub(super) fn instance_tint(part: &Part, state_tint: Vec3) -> Vec3 {
    let finish = &part.finish;
    let base = Vec3::from_slice(&finish.color[..3]) * state_tint;
    if part.imported {
        base
    } else if part.override_layer.is_some() {
        // Textured primitive carries `finish.average` (or sampled texture albedo) in triangle rows.
        base * (1. - finish.metallic * 0.25)
    } else {
        base * Vec3::from_array(finish.average) * (1. - finish.metallic * 0.25)
    }
}

impl Planner {
    /// Build the model trees of every qualifying rigid opaque part (static,
    /// static-body, and moving rigid) within `budget` rows and record each
    /// part's traced pieces and stable TLAS slot.
    pub(super) fn trace(&mut self, catalog: &Catalog, cooked: &Cooked, stream: &Stream, budget: usize) -> Library {
        let mut library = Library::new(budget);
        // Share one resident model BLAS/triangle tree across static and dynamic
        // placements of the same model + piece mask (+ override layer/repeat when present).
        let mut trees: BTreeMap<(usize, bool, Option<u32>, u32, Vec<bool>), Option<usize>> = BTreeMap::new();
        for root in &mut self.roots {
            let direct = root.controller.as_deref() == Some(root.id.as_str());
            let reachable = root.visible || direct;
            for part in &mut root.parts {
                let model = &catalog.models[part.slot];
                part.traced = vec![false; model.pieces.len()];
                part.traced_slot = None;
                if budget == 0 || !reachable || !part.gi || !model.rig.is_empty() || part.deformation.is_some() || part.finish.color[3] < 1. {
                    continue;
                }
                let pieces: Vec<bool> = model.pieces.iter().map(|p| traceable(part, p)).collect();
                if !pieces.contains(&true) {
                    continue;
                }
                let repeat_key = if part.override_layer.is_some() || (part.imported && (part.finish.repeat - 1.).abs() > 1e-6) {
                    part.finish.repeat.to_bits()
                } else {
                    1.0f32.to_bits()
                };
                let key = (part.slot, part.imported, part.override_layer, repeat_key, pieces.clone());
                let tree = *trees.entry(key).or_insert_with(|| {
                    let mut triangles = model_triangles(model, stream, &pieces, part.imported);
                    let surfaces = model_surfaces(model, stream, &pieces, part.imported, part.override_layer, &part.finish, &mut triangles);
                    library.model_with_surfaces(&triangles, &surfaces, cooked.model(part.slot, part.imported, &pieces))
                });
                let Some(tree) = tree else { continue };
                let world = root.fallback * part.local;
                let tint = instance_tint(part, Vec3::ONE);
                let active = root.visible && (0..pieces.len().min(32)).all(|i| !pieces[i] || (part.section_mask & (1u32 << i)) != 0);
                if let Some(slot) = library.place_instance(tree, world, tint, part.emission, root.tag, root.movable, active) {
                    part.traced = pieces;
                    part.traced_slot = Some(slot);
                }
            }
        }
        library
    }
}
