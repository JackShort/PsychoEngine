//! Model parts that join the traced scene. Rigid opaque parts — static
//! placements, static physics bodies, and moving rigid props/bodies — share
//! each model's resident BLAS triangle tree and update their placements via
//! fast per-frame TLAS-only refit. Skinned, morphed, deformed, wind-swaying,
//! hair-strand, and blended parts stay on box proxies. Box proxies remain in
//! the occluder tree for lamp visibility and fallback, flagged as covered
//! whenever their traced instance is active. See traced.rs.
use super::*;
use crate::traced::{Library, TriangleSurface};
use art::trace::{
    Bounds, COARSE_FALLBACK_TRIANGLES, Coarse, Cooked, MODEL_TRIANGLES, Triangle, decimate_for_trace,
    model_triangles, opaque, piece_indices, rigid_piece,
};
use std::collections::BTreeMap;

/// Whether this piece of a part can be replaced by its triangles. The
/// planner marks the piece's box proxies by the same answer.
fn traceable(part: &Part, i: usize, piece: &Piece) -> bool {
    let material = part.piece_materials.get(i).and_then(Option::as_ref);
    if !rigid_piece(piece) || material.is_some_and(|m| m.sheer() || m.opacity.is_some_and(|o| o < 1.)) {
        return false;
    }
    let mut response = if part.imported { piece.material.clone() } else { part.finish.clone() };
    if part.override_layer.is_some() {
        response.cutoff = part.finish.cutoff;
    }
    // A material says how its pieces blend, whatever the model came with.
    match material.and_then(|m| m.blend) {
        Some(world::materials::BlendMode::Opaque) => response.blend = false,
        Some(world::materials::BlendMode::Masked) => {
            response.blend = false;
            response.cutoff = response.cutoff.max(0.001);
        }
        Some(world::materials::BlendMode::Translucent) => response.blend = true,
        None => {}
    }
    let shading = part.finish.shading.or(response.shading).unwrap_or_default();
    opaque(&response, shading) && (!part.imported || response.color[3] >= 1.)
}

pub(super) fn linear_vertex_rgb(c: [u8; 4]) -> Vec3 {
    let v = Vec3::new(c[0] as f32, c[1] as f32, c[2] as f32) / 255.;
    v * v
}

/// Extract per-triangle UV/material metadata aligned 1:1 with `model_triangles`.
/// When `override_layer` is set, updates `triangles` in place to carry the
/// override layer's fallback average/metallic so `SurfaceAlbedoCache` enriches
/// both imported models and textured primitives without double-multiplying.
#[allow(clippy::too_many_arguments)]
fn model_surfaces(
    model: &art::visual::Model,
    stream: &Stream,
    pieces: &[bool],
    imported: bool,
    override_layer: Option<u32>,
    finish: &Finish,
    coarse: Option<&Coarse>,
    triangles: &mut [Triangle],
) -> Vec<TriangleSurface> {
    let mut surfaces = Vec::with_capacity(triangles.len());
    let mut tri_idx = 0usize;
    for (k, (piece, _)) in model.pieces.iter().zip(pieces).enumerate().filter(|(_, (_, on))| **on) {
        let Some((indices, _)) = piece_indices(model, k, stream, coarse) else {
            continue;
        };
        let m = &piece.material;
        let repeat = finish.repeat * if imported { m.repeat } else { 1. };
        // The vertex colours choose between layers, whose means they carry.
        let weights = imported && override_layer.is_none() && m.vertex_layers.is_some();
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
                        if weights { Vec3::ONE } else { Vec3::from_array(m.average) },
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
            let vcol = v.iter().map(|v| if weights { m.at_vertex(v.color) } else { linear_vertex_rgb(v.color) }).sum::<Vec3>() / 3.;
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

struct TraceCandidate {
    root_idx: usize,
    part_idx: usize,
    pieces: Vec<bool>,
    repeat_key: u32,
    world: Mat4,
    score: f32,
}

impl Planner {
    /// Build the model trees of every qualifying rigid opaque part (static,
    /// static-body, and moving rigid) within `budget` rows, prioritizing larger
    /// and closer world surfaces (and emissive bounce emitters) over tiny
    /// distant clutter when approaching `VISUAL_ROWS`.
    pub(super) fn trace(&mut self, catalog: &Catalog, cooked: &Cooked, stream: &Stream, budget: usize) -> Library {
        let mut library = Library::new(budget);
        let mut candidates = Vec::new();
        for (root_idx, root) in self.roots.iter_mut().enumerate() {
            let direct = root.controller.as_deref() == Some(root.id.as_str());
            let reachable = root.visible || direct;
            for (part_idx, part) in root.parts.iter_mut().enumerate() {
                let model = &catalog.models[part.slot];
                part.traced = vec![false; model.pieces.len()];
                part.traced_slot = None;
                if budget == 0 || !reachable || !part.gi || !model.rig.is_empty() || part.finish.color[3] < 1. {
                    continue;
                }
                let pieces: Vec<bool> = model.pieces.iter().enumerate().map(|(i, p)| traceable(part, i, p)).collect();
                if !pieces.contains(&true) {
                    continue;
                }
                let repeat_key = if part.override_layer.is_some()
                    || (part.imported && (part.finish.repeat - 1.).abs() > 1e-6)
                {
                    part.finish.repeat.to_bits()
                } else {
                    1.0f32.to_bits()
                };
                let world = root.fallback * part.local;
                let mut bounds = Bounds::EMPTY;
                let mut emissive = part.emission > 0.;
                for (piece, &on) in model.pieces.iter().zip(&pieces) {
                    if on {
                        let b = Bounds {
                            lo: Vec3::from_array(piece.min),
                            hi: Vec3::from_array(piece.max),
                        }
                        .transform(world);
                        bounds = bounds.union(b);
                        if part.imported && Vec3::from_array(piece.material.glow).max_element() > 0. {
                            emissive = true;
                        }
                    }
                }
                let area = bounds.area();
                let dist = if bounds.valid() { bounds.center().length() } else { 0. };
                let mut score = if area.is_finite() && dist.is_finite() {
                    area / (1.0 + dist * 0.02)
                } else {
                    0.0
                };
                if emissive {
                    score *= 4.0;
                }
                candidates.push(TraceCandidate {
                    root_idx,
                    part_idx,
                    pieces,
                    repeat_key,
                    world,
                    score,
                });
            }
        }
        candidates.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.root_idx.cmp(&b.root_idx))
                .then_with(|| a.part_idx.cmp(&b.part_idx))
        });

        // Share one resident model BLAS/triangle tree across static and dynamic
        // placements of the same model + piece mask (+ override layer/repeat when present).
        let mut trees: BTreeMap<(usize, bool, Option<u32>, u32, Vec<bool>), Option<usize>> = BTreeMap::new();
        for cand in candidates {
            let root = &mut self.roots[cand.root_idx];
            let part = &mut root.parts[cand.part_idx];
            let model = &catalog.models[part.slot];
            let key = (part.slot, part.imported, part.override_layer, cand.repeat_key, cand.pieces.clone());
            let tree = *trees.entry(key).or_insert_with(|| {
                let less = cooked.coarse(part.slot);
                let mut triangles = model_triangles(model, stream, &cand.pieces, part.imported, less);
                let mut surfaces = model_surfaces(
                    model,
                    stream,
                    &cand.pieces,
                    part.imported,
                    part.override_layer,
                    &part.finish,
                    less,
                    &mut triangles,
                );
                if triangles.len() > MODEL_TRIANGLES {
                    let (coarse, keep) = decimate_for_trace(&triangles, COARSE_FALLBACK_TRIANGLES);
                    triangles = coarse;
                    surfaces = keep
                        .into_iter()
                        .enumerate()
                        .filter_map(|(new_row, old_idx)| {
                            let mut s = *surfaces.get(old_idx)?;
                            s.row = new_row;
                            Some(s)
                        })
                        .collect();
                }
                library.model_with_surfaces(
                    &triangles,
                    &surfaces,
                    cooked.model(part.slot, part.imported, &cand.pieces),
                )
            });
            let Some(tree) = tree else { continue };
            let tint = instance_tint(part, Vec3::ONE);
            let active = root.visible
                && (0..cand.pieces.len().min(32))
                    .all(|i| !cand.pieces[i] || (part.section_mask & (1u32 << i)) != 0);
            if let Some(slot) = library.place_instance(
                tree,
                cand.world,
                tint,
                part.emission,
                root.tag,
                root.movable,
                active,
            ) {
                part.traced = cand.pieces;
                part.traced_slot = Some(slot);
            }
        }
        library
    }
}
