//! Traced geometry taken from a package, and the tree shapes the cooker
//! ships with it. The player extracts the same triangles at load and fits
//! a cooked shape to them in linear time. A package cooked without shapes,
//! or a placement whose pieces differ from the cooked set, builds its tree
//! at load as before.
use super::{Model, Plan, Triangle, solids};
use crate::scene::{Geometry, INSTANCE, MOVEMENT};
use crate::visual::{Catalog, Finish, Piece, Stream};
use crate::{Mat4, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use world::{Project, Visual, visual::placement};

#[cfg(feature = "cook")]
mod coarse;

/// Rows the standard profile may spend on legacy scenery.
pub const SCENERY_ROWS: usize = 262_144;
/// Models above this triangle count fall back to a deterministic coarse GI /
/// reflection decimation (`COARSE_FALLBACK_TRIANGLES`) rather than being dropped.
pub const MODEL_TRIANGLES: usize = Plan::MAX_TRIANGLES;
/// Target triangle count for deterministic coarse traced GI / reflection
/// fallback when a model exceeds [`MODEL_TRIANGLES`]. Fits 16-bit `Plan`
/// indices cleanly so dense buildings still cast bounce light and reflections.
pub const COARSE_FALLBACK_TRIANGLES: usize = 65_536;
/// Rows the standard profile may spend on model parts.
pub const MODEL_ROWS: usize = 1_572_864;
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
    /// Models that rays see coarser than they are drawn.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub coarse: Vec<Coarse>,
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
/// Where a model's triangles for rays lie in `Stream::traced` of the base
/// page. The cooker makes them when the models of a project do not fit
/// `MODEL_ROWS` as drawn.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Coarse {
    pub slot: u32,
    /// The simplifier's largest distance from the drawn surface, in metres
    /// of the model.
    pub error: f32,
    /// First index, number of indices and whether the drawn piece is closed.
    /// A piece without indices is traced as it is drawn.
    pub pieces: Vec<[u32; 3]>,
}
impl Coarse {
    fn piece<'a>(&self, piece: usize, stream: &'a Stream) -> Option<(&'a [u32], bool)> {
        let &[first, count, solid] = self.pieces.get(piece)?;
        let run = stream.traced.get(first as usize..(first as usize).checked_add(count as usize)?)?;
        (count > 0 && count % 3 == 0).then_some((run, solid != 0))
    }
}
/// The indices that rays see of one piece, and whether the piece is closed
/// if the cooker found out.
pub fn piece_indices<'a>(model: &crate::visual::Model, piece: usize, stream: &'a Stream, coarse: Option<&Coarse>) -> Option<(&'a [u32], Option<bool>)> {
    if let Some((run, solid)) = coarse.and_then(|c| c.piece(piece, stream)) {
        return Some((run, Some(solid)));
    }
    let p = &model.pieces[piece];
    stream.indices.get(p.first as usize..(p.first + p.count) as usize).map(|run| (run, None))
}
impl Cooked {
    pub fn is_empty(&self) -> bool {
        self.models.is_empty() && self.scenery.is_none() && self.coarse.is_empty()
    }
    pub fn coarse(&self, slot: usize) -> Option<&Coarse> {
        self.coarse.iter().find(|c| c.slot as usize == slot)
    }
    pub fn model(&self, slot: usize, imported: bool, pieces: &[bool]) -> Option<&Plan> {
        self.models.iter().find(|m| m.slot as usize == slot && m.imported == imported && m.pieces == pieces).map(|m| &m.plan)
    }
}

/// Whether a piece can be traced at all: it does not deform and is not hair
/// or wind-swaying foliage. One on a node moves with it as a whole.
pub fn rigid_piece(piece: &Piece) -> bool {
    piece.skin.is_none()
        && piece.morph.is_none()
        && piece.tress.is_none()
        && piece.material.wind.is_none()
}
/// How the chosen pieces of a model share trees. A list with pieces of
/// several nodes is one tree with all of them where the rest pose has them.
/// Any other tree lies in the space of its node and is placed with it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shares {
    /// Every piece that shows, for as long as all nodes are at rest. A ray
    /// that crosses a house then walks one tree instead of one for each beam.
    pub whole: Option<Vec<bool>>,
    /// The pieces of all nodes that no clip moves, for while one does.
    pub still: Option<Vec<bool>>,
    /// The pieces of each other node.
    pub own: Vec<Vec<bool>>,
    /// The pieces of each node in `still`, for a game that poses one of them.
    pub spare: Vec<Vec<bool>>,
}
impl Shares {
    /// `moved` tells the nodes that clips move, `shown` the pieces that the
    /// placement shows. What it hides may be drawn by another that moves it.
    pub fn new(model: &crate::visual::Model, moved: &[bool], pieces: &[bool], shown: u32) -> Self {
        let mut groups: BTreeMap<Option<usize>, Vec<bool>> = BTreeMap::new();
        for (i, piece) in model.pieces.iter().enumerate().filter(|(i, _)| pieces[*i]) {
            groups.entry(piece.node).or_insert_with(|| vec![false; pieces.len()])[i] = true;
        }
        let shows = |group: &[bool]| group.iter().take(32).enumerate().all(|(i, on)| !on || shown & (1 << i) != 0);
        // One tree for several nodes. One alone has its own.
        let join = |groups: &[&Vec<bool>]| (groups.len() > 1).then(|| (0..pieces.len()).map(|i| groups.iter().any(|g| g[i])).collect());
        let whole = join(&groups.values().filter(|g| shows(g)).collect::<Vec<_>>());
        let (spare, own): (Vec<_>, Vec<_>) = groups.into_iter().partition(|(node, group)| node.is_none_or(|n| !moved[n]) && shows(group));
        let list = |groups: Vec<(Option<usize>, Vec<bool>)>| groups.into_iter().map(|g| g.1).collect::<Vec<_>>();
        let (spare, mut own) = (list(spare), list(own));
        let still = join(&spare.iter().collect::<Vec<_>>());
        if still.is_none() {
            own.extend(spare);
            return Self { whole, still, own, spare: vec![] };
        }
        Self { whole: whole.filter(|w| still.as_ref() != Some(w)), still, own, spare }
    }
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

fn corners(indices: &[u32], stream: &Stream) -> Vec<[Vec3; 3]> {
    indices.chunks_exact(3).map(|t| [t[0], t[1], t[2]].map(|i| Vec3::from_array(stream.vertices[i as usize].pos))).collect()
}
/// Triangles of the chosen pieces of a model from the stream that holds its
/// coarse geometry, in model space. An imported piece carries its own
/// material. A shape's albedo is its vertex colour: the placement tints it.
/// `coarse` replaces the drawn triangles of the pieces that it covers. Pieces
/// of one node stay in its space, see [`Shares`].
pub fn model_triangles(model: &crate::visual::Model, stream: &Stream, pieces: &[bool], imported: bool, coarse: Option<&Coarse>) -> Vec<Triangle> {
    let mut triangles = vec![];
    let mut nodes = model.pieces.iter().zip(pieces).filter(|(_, on)| **on).map(|(p, _)| p.node);
    let first = nodes.next();
    let rest = nodes.any(|n| Some(n) != first).then(|| model.rig.rest());
    for (k, (piece, _)) in model.pieces.iter().zip(pieces).enumerate().filter(|(_, (_, on))| **on) {
        let Some((indices, solid)) = piece_indices(model, k, stream, coarse) else {
            continue;
        };
        let mut points = corners(indices, stream);
        let m = piece.coarse_material();
        let mut normals: Vec<Vec3> = indices.chunks_exact(3).map(|t| t.iter().map(|&i| normal(stream.vertices[i as usize].normal)).sum()).collect();
        if let Some(place) = rest.as_ref().and_then(|rest| Some(rest[piece.node?])) {
            points.iter_mut().flatten().for_each(|p| *p = place.transform_point3(*p));
            let turn = place.inverse().transpose();
            normals.iter_mut().for_each(|n| *n = turn.transform_vector3(*n));
        }
        // Mesh terrain is a sheet with solid ground below it.
        let solid =
            if m.vertex_layers.is_some() || solid == Some(true) { vec![true; points.len()] } else { solids(&points, &normals) };
        let (material, glow) = if imported {
            let base = Vec3::from_slice(&m.color[..3]) * (1. - m.metallic * 0.25);
            let emitted = Vec3::from_array(m.glow) * Vec3::from_array(m.emissive_average.unwrap_or([1.; 3]));
            (base, emitted)
        } else {
            (Vec3::ONE, Vec3::ZERO)
        };
        for (((t, p), n), solid) in indices.chunks_exact(3).zip(points).zip(normals).zip(solid) {
            let v = [t[0], t[1], t[2]].map(|i| &stream.vertices[i as usize]);
            let albedo = v.iter().map(|v| if imported { m.at_vertex(v.color) } else { rgb(v.color) }).sum::<Vec3>() / 3. * material;
            // Emission is stored as a multiple of the albedo.
            let emission = if glow.max_element() > 0. { glow.max_element() / albedo.max_element().max(0.02) } else { 0. };
            triangles.push(Triangle { points: p, albedo, emission, two_sided: !solid }.facing(n));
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
        let normals: Vec<Vec3> = list.iter().map(|k| k.iter().map(|&i| normal(g.mesh.verts[i as usize].normal)).sum()).collect();
        let solid = solids(&points, &normals);
        let before = out.triangles.len();
        for (((k, p), n), solid) in list.iter().zip(&points).zip(normals).zip(solid) {
            let v = k.map(|i| &g.mesh.verts[i as usize]);
            let color = v.iter().map(|v| Vec3::new(v.color[0] as f32, v.color[1] as f32, v.color[2] as f32) / 255.).map(|c| c * c).sum::<Vec3>() / 3.;
            let glow = v[0].finish[2] == crate::GLOW;
            out.triangles.push(Triangle { points: *p, albedo: color, emission: if glow { 3.61 } else { 0. }, two_sided: !solid }.facing(n));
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

/// Shapes for every model a placement may trace and for scenery. `base` is
/// the package's base page as it will be encoded. It gains the coarser
/// triangles of large models when the drawn ones do not fit. Placements are
/// visited in the order the cooker gave them slots.
pub fn cook(project: &Project, catalog: &Catalog, base: &mut Geometry) -> Cooked {
    cook_with(project, catalog, base, &crate::work::Bare)
}
/// Like [`cook`], with coarser triangles from the shelf where it has them.
#[cfg_attr(not(feature = "cook"), allow(unused_variables))]
pub fn cook_with(project: &Project, catalog: &Catalog, base: &mut Geometry, shelf: &dyn crate::work::Shelf) -> Cooked {
    // A program that blends with what lies behind it is never traced.
    fn sheer(project: &Project, v: &Visual) -> bool {
        v.materials.is_empty()
            && v.material.as_deref().and_then(|id| world::materials::resolve(project, id)).is_some_and(|m| {
                m.is_programmable() && m.blend == world::materials::BlendMode::Translucent
            })
    }
    #[allow(clippy::too_many_arguments)]
    fn visit(project: &Project, v: &Visual, catalog: &Catalog, slots: &mut std::slice::Iter<'_, u32>, parent: Mat4, shown: bool, controlled: bool, alpha: f32, root: bool, out: &mut Uses) {
        let local = placement::local(parent, v);
        let alpha = if root || v.visible { alpha * v.opacity } else { 0. };
        let shown = shown && v.gi && !v.shadow_only && alpha >= 1.;
        if v.kind != "group" {
            let Some(&slot) = slots.next() else { return };
            if shown && !sheer(project, v) {
                let world = placement::fit(local, v.size, catalog.models.get(slot as usize).and_then(|m| m.correction.as_ref()));
                let axes = [world.x_axis, world.y_axis, world.z_axis].map(|a| a.length());
                let entry = out.entry((slot, v.kind == "model")).or_default();
                entry.placements += 1;
                *entry.masks.entry(v.section_mask).or_default() |= controlled;
                entry.scale = axes.into_iter().fold(entry.scale, f32::max);
                entry.looks.insert((v.material.as_deref().unwrap_or_default().into(), v.repeat.to_bits()));
            }
        }
        for child in &v.parts {
            visit(project, child, catalog, slots, local, shown, controlled, alpha, false, out);
        }
    }
    let mut uses = Uses::new();
    let mut slots = catalog.slots.iter();
    for e in &project.scene.entities {
        if let Some(v) = &e.components.visual {
            // A simulation may show what starts hidden, so the player traces
            // whatever has a controller of its own.
            let direct = e.components.driver.is_some() || e.components.body.is_some();
            let controlled = placement::Anchor::new(project, e).is_ok_and(|a| a.controller.is_some());
            visit(project, v, catalog, &mut slots, crate::scene::entity_matrix(project, e), v.visible || direct, controlled, 1., true, &mut uses);
        }
    }
    let mut cooked = Cooked::default();
    let (mut all, mut spares) = (vec![], vec![]);
    for (&(slot, imported), used) in &uses {
        let Some(model) = catalog.models.get(slot as usize).filter(|m| m.page.is_none()) else { continue };
        if !model.rig.skins.is_empty() {
            continue;
        }
        let pieces: Vec<bool> = model
            .pieces
            .iter()
            .map(|p| rigid_piece(p) && (!imported || (opaque(&p.material, p.material.shading.unwrap_or_default()) && p.material.color[3] >= 1.)))
            .collect();
        let moved = model.rig.moved_by_clips(base.visuals.tracks());
        // The whole and the spare trees only take what room is left.
        let mut trees: BTreeMap<Vec<bool>, bool> = BTreeMap::new();
        for (&shown, &controlled) in &used.masks {
            let shares = Shares::new(model, &moved, &pieces, shown);
            let spare = shares.spare.into_iter().filter(|_| controlled).chain(shares.whole).map(|p| (p, true));
            for (pieces, spare) in shares.still.into_iter().chain(shares.own).map(|p| (p, false)).chain(spare) {
                *trees.entry(pieces).or_insert(true) &= spare;
            }
        }
        for (pieces, spare) in trees {
            let found = Found { slot, imported, pieces, placements: used.placements, looks: used.looks.len(), scale: used.scale };
            if spare { spares.push(found) } else { all.push(found) }
        }
    }
    #[cfg(feature = "cook")]
    {
        cooked.coarse = coarse::fit(catalog, &mut base.visuals, &all, MODEL_ROWS, shelf);
    }
    all.extend(spares);
    let size = |f: &Found| catalog.models[f.slot as usize].pieces.iter().map(|p| p.count as usize).sum();
    let plans = crate::work::spread(&all, size, |f| {
        let mut triangles = model_triangles(&catalog.models[f.slot as usize], &base.visuals, &f.pieces, f.imported, cooked.coarse(f.slot as usize));
        if triangles.len() > MODEL_TRIANGLES {
            triangles = decimate_for_trace(&triangles, COARSE_FALLBACK_TRIANGLES).0;
        }
        Model::plan(&triangles)
    });
    for (Found { slot, imported, pieces, .. }, plan) in all.into_iter().zip(plans) {
        if let Some(plan) = plan {
            cooked.models.push(CookedModel { slot, imported, pieces, plan });
        }
    }
    cooked.scenery = Model::plan(&scenery(base, SCENERY_ROWS).triangles);
    cooked
}
/// The placements of a model as an import or a shape.
type Uses = BTreeMap<(u32, bool), Use>;
#[derive(Default)]
struct Use {
    placements: usize,
    /// The largest scale of a placement.
    scale: f32,
    /// Surfaces laid over it. Each may get a tree of its own.
    looks: BTreeSet<(String, u32)>,
    /// Which pieces placements show, and whether a game can pose one of them.
    masks: BTreeMap<u32, bool>,
}
#[cfg_attr(not(feature = "cook"), allow(dead_code))]
struct Found {
    slot: u32,
    imported: bool,
    pieces: Vec<bool>,
    placements: usize,
    looks: usize,
    scale: f32,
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
}
