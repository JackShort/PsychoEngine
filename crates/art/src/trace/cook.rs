//! Traced geometry taken from a package, and the tree shapes the cooker
//! ships with it. The player extracts the same triangles at load and fits
//! a cooked shape to them in linear time. A package cooked without shapes,
//! or a placement whose pieces differ from the cooked set, builds its tree
//! at load as before.
use super::{Model, Plan, Triangle, closed};
use crate::scene::{Geometry, INSTANCE, MOVEMENT};
use crate::visual::{Catalog, Finish, Piece, Stream};
use crate::Vec3;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use world::{Entity, Project, Visual};

/// Rows the standard profile may spend on legacy scenery.
pub const SCENERY_ROWS: usize = 262_144;
/// Models above this triangle count fall back to a deterministic coarse GI /
/// reflection decimation (`COARSE_FALLBACK_TRIANGLES`) rather than being dropped.
pub const MODEL_TRIANGLES: usize = Plan::MAX_TRIANGLES;
/// Target triangle count for deterministic coarse traced GI / reflection
/// fallback when a model exceeds [`MODEL_TRIANGLES`]. Fits 16-bit `Plan`
/// indices cleanly so dense buildings still cast bounce light and reflections.
pub const COARSE_FALLBACK_TRIANGLES: usize = 65_536;
/// Rows an instance adds to the instance tree: a node above it, its leaf
/// and two rows for its inverse world matrix and material.
pub const INSTANCE_ROWS: usize = 4;

/// Deterministically decimate an overly dense triangle set into a coarse
/// GI/reflection representation of at most `target` triangles, returning both
/// the decimated triangles and their 1:1 original source triangle indices.
pub fn decimate_for_trace(triangles: &[Triangle], target: usize) -> (Vec<Triangle>, Vec<usize>) {
    if triangles.is_empty() || target == 0 {
        return (vec![], vec![]);
    }
    if triangles.len() <= target {
        return (triangles.to_vec(), (0..triangles.len()).collect());
    }
    let bounds = triangles
        .iter()
        .fold(super::Bounds::EMPTY, |b, t| b.union(t.bounds()));
    let tri_area = |p: [Vec3; 3]| (p[1] - p[0]).cross(p[2] - p[0]).length() * 0.5;
    if bounds.valid() && bounds.lo.is_finite() && bounds.hi.is_finite() {
        let extent = (bounds.hi - bounds.lo).max(Vec3::splat(1e-6));
        let max_extent = extent.max_element();
        if max_extent.is_finite() && max_extent > 0. {
            for res in [128u32, 64, 32, 16, 8] {
                let cell = (max_extent / res as f32).max(1e-6);
                let inv = 1.0 / cell;
                let res_f = res as f32;
                let quant = |p: Vec3| -> [i32; 3] {
                    let q = ((p - bounds.lo) * inv)
                        .floor()
                        .clamp(Vec3::ZERO, Vec3::splat(res_f));
                    [q.x as i32, q.y as i32, q.z as i32]
                };
                let mut cells: std::collections::HashMap<[i32; 3], (Vec3, u32)> =
                    std::collections::HashMap::new();
                let mut seen: std::collections::HashMap<[[i32; 3]; 3], (usize, f32)> =
                    std::collections::HashMap::new();
                for (idx, t) in triangles.iter().enumerate() {
                    if !t.points.iter().all(|p| p.is_finite()) {
                        continue;
                    }
                    let q = t.points.map(quant);
                    for (k, p) in q.into_iter().zip(t.points) {
                        let entry = cells.entry(k).or_insert((Vec3::ZERO, 0));
                        entry.0 += p;
                        entry.1 += 1;
                    }
                    if q[0] == q[1] || q[1] == q[2] || q[2] == q[0] {
                        continue;
                    }
                    let mut key = q;
                    key.sort_unstable();
                    let area = tri_area(t.points);
                    seen.entry(key)
                        .and_modify(|cur| {
                            if area > cur.1 {
                                *cur = (idx, area);
                            }
                        })
                        .or_insert((idx, area));
                }
                if seen.is_empty() {
                    continue;
                }
                let mut kept: Vec<(usize, f32)> = seen.into_values().collect();
                if kept.len() > target && res > 8 {
                    continue;
                }
                if kept.len() > target {
                    kept.sort_unstable_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                    kept.truncate(target);
                }
                kept.sort_unstable_by_key(|&(idx, _)| idx);
                let mut out_tris = Vec::with_capacity(kept.len());
                let mut out_idx = Vec::with_capacity(kept.len());
                for (idx, _) in kept {
                    let src = &triangles[idx];
                    let q = src.points.map(quant);
                    let pts = q.map(|k| {
                        let (sum, count) = cells[&k];
                        sum / count.max(1) as f32
                    });
                    let orig_n = (src.points[1] - src.points[0]).cross(src.points[2] - src.points[0]);
                    let new_n = (pts[1] - pts[0]).cross(pts[2] - pts[0]);
                    if !new_n.is_finite() || new_n.length_squared() <= 1e-12 {
                        continue;
                    }
                    out_tris.push(
                        Triangle {
                            points: pts,
                            albedo: src.albedo,
                            emission: src.emission,
                            two_sided: src.two_sided,
                        }
                        .facing(orig_n),
                    );
                    out_idx.push(idx);
                }
                if !out_tris.is_empty() {
                    return (out_tris, out_idx);
                }
            }
        }
    }
    let mut ranked: Vec<(usize, f32)> = triangles
        .iter()
        .enumerate()
        .map(|(i, t)| (i, tri_area(t.points)))
        .collect();
    ranked.sort_unstable_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    ranked.truncate(target);
    ranked.sort_unstable_by_key(|&(i, _)| i);
    let out_idx: Vec<usize> = ranked.into_iter().map(|(i, _)| i).collect();
    let out_tris: Vec<Triangle> = out_idx.iter().map(|&i| triangles[i]).collect();
    (out_tris, out_idx)
}

/// Tree shapes shipped in a package manifest.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Cooked {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<CookedModel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scenery: Option<Plan>,
}
/// The shape of one model's tree over the pieces a fixed placement traces
/// when nothing overrides the model's own materials.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CookedModel {
    pub slot: u32,
    pub imported: bool,
    pub pieces: Vec<bool>,
    pub plan: Plan,
}
impl Cooked {
    pub fn is_empty(&self) -> bool {
        self.models.is_empty() && self.scenery.is_none()
    }
    pub fn model(&self, slot: usize, imported: bool, pieces: &[bool]) -> Option<&Plan> {
        self.models.iter().find(|m| m.slot as usize == slot && m.imported == imported && m.pieces == pieces).map(|m| &m.plan)
    }
}

/// Whether a piece can be traced at all: it neither deforms nor follows a
/// joint and is not hair or wind-swaying foliage.
pub fn rigid_piece(piece: &Piece) -> bool {
    piece.skin.is_none()
        && piece.morph.is_none()
        && piece.node.is_none()
        && piece.tress.is_none()
        && piece.material.wind.is_none()
}
/// Whether a material stops light like an opaque solid.
pub fn opaque(response: &Finish, shading: world::shading::Shading) -> bool {
    !response.blend && response.cutoff <= 0. && shading.transmission() <= 0.
}

fn rgb(c: [u8; 4]) -> Vec3 {
    let v = Vec3::new(c[0] as f32, c[1] as f32, c[2] as f32) / 255.;
    v * v
}
fn normal(n: [i8; 4]) -> Vec3 {
    Vec3::new(n[0] as f32, n[1] as f32, n[2] as f32)
}

/// Triangles of the chosen pieces of a model from the stream that holds its
/// coarse geometry, in model space. An imported piece carries its own
/// material. A shape's albedo is its vertex colour: the placement tints it.
pub fn model_triangles(model: &crate::visual::Model, stream: &Stream, pieces: &[bool], imported: bool) -> Vec<Triangle> {
    let mut triangles = vec![];
    for (piece, _) in model.pieces.iter().zip(pieces).filter(|(_, on)| **on) {
        let Some(indices) = stream.indices.get(piece.first as usize..(piece.first + piece.count) as usize) else {
            continue;
        };
        let points: Vec<[Vec3; 3]> = indices
            .chunks_exact(3)
            .map(|t| [t[0], t[1], t[2]].map(|i| Vec3::from_array(stream.vertices[i as usize].pos)))
            .collect();
        let open = !closed(&points);
        let m = &piece.material;
        let (material, glow) = if imported {
            let base = Vec3::from_slice(&m.color[..3]) * Vec3::from_array(m.average) * (1. - m.metallic * 0.25);
            let emitted = Vec3::from_array(m.glow) * Vec3::from_array(m.emissive_average.unwrap_or([1.; 3]));
            (base, emitted)
        } else {
            (Vec3::ONE, Vec3::ZERO)
        };
        for (t, p) in indices.chunks_exact(3).zip(points) {
            let v = [t[0], t[1], t[2]].map(|i| &stream.vertices[i as usize]);
            let n: Vec3 = v.iter().map(|v| normal(v.normal)).sum();
            let albedo = v.iter().map(|v| rgb(v.color)).sum::<Vec3>() / 3. * material;
            // Emission is stored as a multiple of the albedo.
            let emission = if glow.max_element() > 0. { glow.max_element() / albedo.max_element().max(0.02) } else { 0. };
            triangles.push(Triangle { points: p, albedo, emission, two_sided: open }.facing(n));
        }
    }
    triangles
}
/// Surface classes of legacy scenery that hold still and stop light.
/// Foliage, cloth that waves, glass, team colours and decals do not.
fn solid_class(class: u8) -> bool {
    use crate::*;
    matches!(class, BASE | GROUND | ROCK | WOOD | METAL | FABRIC | BADGE | GLOW | SHINGLE | CLIFF | STANDARD | IMPORTED)
}
/// Legacy scenery that the trace can stand in for, in world space.
#[derive(Default)]
pub struct Scenery {
    pub triangles: Vec<Triangle>,
    /// Entities whose box proxies the triangles replace.
    pub tags: Vec<u32>,
    /// Triangles left to box proxies for lack of room.
    pub refused: usize,
}
/// Every entity of the resident base page whose coarse triangles are all
/// solid, while they fit in `budget` rows with one instance.
pub fn scenery(g: &Geometry, budget: usize) -> Scenery {
    let mut out = Scenery::default();
    let mut entities: std::collections::BTreeMap<u32, Option<Vec<[u32; 3]>>> = Default::default();
    for c in &g.clusters {
        let id = c.coarse[2];
        if id < 2000 || c.fine[2] & (INSTANCE | MOVEMENT) != 0 {
            continue;
        }
        let entry = entities.entry(id).or_insert_with(|| Some(vec![]));
        let Some(list) = entry else { continue };
        let range = c.coarse[0] as usize..(c.coarse[0] + c.coarse[1]) as usize;
        let Some(indices) = g.mesh.indices.get(range) else {
            *entry = None;
            continue;
        };
        for t in indices.chunks_exact(3) {
            let k = [t[0], t[1], t[2]];
            if k.iter().any(|&i| g.mesh.verts.get(i as usize).is_none_or(|v| !solid_class(v.finish[2]))) {
                *entry = None;
                break;
            }
            list.push(k);
        }
    }
    for (id, list) in entities {
        let Some(list) = list.filter(|l| !l.is_empty()) else { continue };
        let points: Vec<[Vec3; 3]> = list.iter().map(|k| k.map(|i| Vec3::from_array(g.mesh.verts[i as usize].pos))).collect();
        let open = !closed(&points);
        let before = out.triangles.len();
        for (k, p) in list.iter().zip(&points) {
            let v = k.map(|i| &g.mesh.verts[i as usize]);
            let n: Vec3 = v.iter().map(|v| normal(v.normal)).sum();
            let color = v.iter().map(|v| Vec3::new(v.color[0] as f32, v.color[1] as f32, v.color[2] as f32) / 255.).map(|c| c * c).sum::<Vec3>() / 3.;
            let glow = v[0].finish[2] == crate::GLOW;
            out.triangles.push(Triangle { points: *p, albedo: color, emission: if glow { 3.61 } else { 0. }, two_sided: open }.facing(n));
        }
        let rows = out.triangles.len();
        if rows + 2 * rows / 3 + INSTANCE_ROWS > budget {
            out.refused += rows - before;
            out.triangles.truncate(before);
            continue;
        }
        out.tags.push(id);
    }
    out
}

/// Whether a simulation may move an entity: it or an ancestor has a driver
/// or a body. The player draws such placements from their controller.
fn controlled(p: &Project, entity: &Entity) -> bool {
    let mut visited = BTreeSet::new();
    let mut current = Some(entity);
    while let Some(e) = current {
        if !visited.insert(e.id.as_str()) {
            return true;
        }
        if e.components.driver.is_some() || e.components.body.is_some() {
            return true;
        }
        current = e.parent.as_deref().and_then(|id| p.by_id(id));
    }
    false
}

/// Shapes for every model a fixed placement may trace and for scenery.
/// `base` is the package's base page as it will be encoded. Placements are
/// visited in the order the cooker gave them slots.
pub fn cook(project: &Project, catalog: &Catalog, base: &Geometry) -> Cooked {
    fn visit(v: &Visual, slots: &mut std::slice::Iter<'_, u32>, fixed: bool, alpha: f32, root: bool, out: &mut BTreeSet<(u32, bool)>) {
        let alpha = if root || v.visible { alpha * v.opacity } else { 0. };
        let fixed = fixed && v.gi && alpha >= 1.;
        if v.kind != "group" {
            let Some(&slot) = slots.next() else { return };
            if fixed {
                out.insert((slot, v.kind == "model"));
            }
        }
        for child in &v.parts {
            visit(child, slots, fixed, alpha, false, out);
        }
    }
    let mut cooked = Cooked::default();
    let mut uses = BTreeSet::new();
    let mut slots = catalog.slots.iter();
    for e in &project.scene.entities {
        if let Some(v) = &e.components.visual {
            visit(v, &mut slots, v.visible && !controlled(project, e), 1., true, &mut uses);
        }
    }
    for (slot, imported) in uses {
        let Some(model) = catalog.models.get(slot as usize) else { continue };
        if !model.rig.is_empty() {
            continue;
        }
        let pieces: Vec<bool> = model
            .pieces
            .iter()
            .map(|p| rigid_piece(p) && (!imported || (opaque(&p.material, p.material.shading.unwrap_or_default()) && p.material.color[3] >= 1.)))
            .collect();
        if !pieces.contains(&true) {
            continue;
        }
        let mut triangles = model_triangles(model, &base.visuals, &pieces, imported);
        if triangles.len() > MODEL_TRIANGLES {
            triangles = decimate_for_trace(&triangles, COARSE_FALLBACK_TRIANGLES).0;
        }
        if let Some(plan) = Model::plan(&triangles) {
            cooked.models.push(CookedModel { slot, imported, pieces, plan });
        }
    }
    cooked.scenery = Model::plan(&scenery(base, SCENERY_ROWS).triangles);
    cooked
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Manifest;

    #[test]
    fn packages_cooked_before_shapes_still_read() {
        let old: Manifest = serde_json::from_value(serde_json::json!({"version":1,"pages":[],"proxies":[],"lights":[],"labels":{}})).unwrap();
        assert!(old.traced.is_empty());
        assert!(serde_json::to_value(&old).unwrap().get("traced").is_none());
        let mut new = old;
        new.traced.scenery = Model::plan(&[Triangle { points: [Vec3::ZERO, Vec3::X, Vec3::Y], albedo: Vec3::ONE, emission: 0., two_sided: true }]);
        let text = serde_json::to_string(&new).unwrap();
        let back: Manifest = serde_json::from_str(&text).unwrap();
        assert_eq!(back.traced, new.traced);
        assert!(back.traced.model(0, false, &[true]).is_none());
        assert_eq!(SCENERY_ROWS, 262_144);
        assert_eq!(MODEL_TRIANGLES, 524_288);
    }

    #[test]
    fn decimate_for_trace_preserves_dense_mesh_within_target_deterministically() {
        // Build a 100x100 subdivided plane (20,000 triangles) and decimate to <= 512.
        let mut tris = Vec::with_capacity(20_000);
        for y in 0..100 {
            for x in 0..100 {
                let p00 = Vec3::new(x as f32, 0.0, y as f32);
                let p10 = Vec3::new((x + 1) as f32, 0.0, y as f32);
                let p11 = Vec3::new((x + 1) as f32, 0.0, (y + 1) as f32);
                let p01 = Vec3::new(x as f32, 0.0, (y + 1) as f32);
                tris.push(Triangle {
                    points: [p00, p10, p11],
                    albedo: Vec3::splat(0.6),
                    emission: 0.0,
                    two_sided: true,
                });
                tris.push(Triangle {
                    points: [p00, p11, p01],
                    albedo: Vec3::splat(0.6),
                    emission: 0.0,
                    two_sided: true,
                });
            }
        }
        let (a_tris, a_idx) = decimate_for_trace(&tris, 512);
        let (b_tris, b_idx) = decimate_for_trace(&tris, 512);
        assert!(!a_tris.is_empty() && a_tris.len() <= 512);
        assert_eq!(a_tris, b_tris, "decimation must be bit-for-bit deterministic");
        assert_eq!(a_idx, b_idx);
        assert_eq!(a_tris.len(), a_idx.len());
        assert!(a_idx.windows(2).all(|w| w[0] < w[1]), "source indices must stay sorted");
        let plan = Model::plan(&a_tris).expect("decimated mesh must cook a valid BVH Plan");
        assert!(Model::with_plan(&a_tris, &plan).is_some());
    }

    #[test]
    fn controlled_walk_handles_deep_hierarchies_and_cycles_without_depth_cap() {
        let mut project = world::fixtures::example();
        project.scene.entities.clear();
        // Chain of 50 static entities (depth > 32), none with driver/body.
        for i in 0..50usize {
            project.scene.entities.push(Entity {
                id: format!("node_{i}"),
                name: format!("node_{i}"),
                parent: (i > 0).then(|| format!("node_{}", i - 1)),
                tags: vec![],
                components: Default::default(),
            });
        }
        assert!(
            !controlled(&project, &project.scene.entities[49]),
            "static hierarchy deeper than 32 levels must not be falsely treated as controlled"
        );
        // Attach a cycle and verify termination without infinite loop.
        project.scene.entities[0].parent = Some("node_49".into());
        assert!(controlled(&project, &project.scene.entities[49]));
    }
}
