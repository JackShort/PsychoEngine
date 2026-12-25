//! Opaque geometry for traced probe, reflection, and proxy lamp rays.
//!
//! The resident coarse geometry of a level becomes model triangle trees
//! (`art::trace`) placed by an instance tree. Both static (including
//! static-body) and moving rigid opaque model parts contribute instances
//! sharing each model's resident BLAS triangle tree, with fast per-frame
//! TLAS-only refit when moving placements update. Legacy scenery is already
//! in world space and becomes one more model. Everything else keeps its box
//! proxies. Textured models also keep per-triangle UV/material metadata so
//! coarse diffuse colour maps enrich traced triangle albedos beyond a flat
//! piece average. See docs/mesh-tracing.md.
use art::{
    scene::Geometry,
    trace::{self, Bounds, Cooked, Model, Placement, Plan, Row, Triangle, INSTANCE_ROWS},
    Mat4, Vec3,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Rows the standard profile may spend on model parts. Buffers grow
/// dynamically on demand proportional to actual scene rows rather than
/// eagerly allocating the full budget.
pub use art::trace::MODEL_ROWS as VISUAL_ROWS;
pub use art::trace::{MODEL_TRIANGLES, SCENERY_ROWS};

/// Maximum edge of CPU coarse diffuse thumbnails kept for traced triangle
/// colour sampling. 32x32 linear RGB = 12 KiB per textured slot.
const MAX_ALBEDO_EDGE: u32 = art::material::ALBEDO_EDGE;

/// Coarse linear-RGB thumbnail of one material slot's diffuse colour map,
/// sampled in repeat-wrap mode to enrich traced triangle albedos.
#[derive(Clone, Debug)]
pub struct SurfaceAlbedoMap {
    pub edge: u32,
    texels: Vec<[f32; 3]>,
}
impl SurfaceAlbedoMap {
    /// Build a coarse linear-RGB map from RGBA8 texels (`rgb(c) = (c/255)^2`,
    /// matching `main.wgsl`). Larger maps are box-averaged down to `MAX_ALBEDO_EDGE`.
    pub fn from_rgba(edge: u32, rgba: &[u8]) -> Option<Self> {
        if edge == 0 || rgba.len() < (edge as usize) * (edge as usize) * 4 {
            return None;
        }
        let n = edge as usize;
        let to_lin = |b: u8| {
            let v = b as f32 * (1. / 255.);
            v * v
        };
        if edge <= MAX_ALBEDO_EDGE {
            let mut texels = Vec::with_capacity(n * n);
            for px in rgba[..n * n * 4].chunks_exact(4) {
                texels.push([to_lin(px[0]), to_lin(px[1]), to_lin(px[2])]);
            }
            return Some(Self { edge, texels });
        }
        let out_edge = MAX_ALBEDO_EDGE as usize;
        let stride = (n / out_edge).max(1);
        let mut texels = Vec::with_capacity(out_edge * out_edge);
        let inv = 1. / (stride * stride) as f32;
        for oy in 0..out_edge {
            for ox in 0..out_edge {
                let mut sum = [0f32; 3];
                for dy in 0..stride {
                    let sy = (oy * stride + dy).min(n - 1);
                    for dx in 0..stride {
                        let sx = (ox * stride + dx).min(n - 1);
                        let i = (sy * n + sx) * 4;
                        sum[0] += to_lin(rgba[i]);
                        sum[1] += to_lin(rgba[i + 1]);
                        sum[2] += to_lin(rgba[i + 2]);
                    }
                }
                texels.push([sum[0] * inv, sum[1] * inv, sum[2] * inv]);
            }
        }
        Some(Self { edge: MAX_ALBEDO_EDGE, texels })
    }
    /// Repeating bilinear sample matching `tile_sampler`.
    pub fn sample_uv(&self, uv: [f32; 2]) -> Vec3 {
        let e = self.edge as i32;
        let ef = self.edge as f32;
        let u = uv[0].rem_euclid(1.) * ef - 0.5;
        let v = uv[1].rem_euclid(1.) * ef - 0.5;
        let x0 = u.floor() as i32;
        let y0 = v.floor() as i32;
        let fx = u - x0 as f32;
        let fy = v - y0 as f32;
        let at = |x: i32, y: i32| {
            let rx = x.rem_euclid(e) as usize;
            let ry = y.rem_euclid(e) as usize;
            Vec3::from_array(self.texels[ry * (self.edge as usize) + rx])
        };
        let a = at(x0, y0).lerp(at(x0 + 1, y0), fx);
        let b = at(x0, y0 + 1).lerp(at(x0 + 1, y0 + 1), fx);
        a.lerp(b, fy)
    }
    /// 4-tap area-weighted diffuse colour across a triangle's UV footprint
    /// (centroid + 3 centroid-to-vertex midpoints).
    pub fn sample_triangle(&self, uvs: [[f32; 2]; 3]) -> Vec3 {
        let c = [(uvs[0][0] + uvs[1][0] + uvs[2][0]) / 3., (uvs[0][1] + uvs[1][1] + uvs[2][1]) / 3.];
        let mut sum = self.sample_uv(c);
        for uv in uvs {
            sum += self.sample_uv([(c[0] + uv[0]) * 0.5, (c[1] + uv[1]) * 0.5]);
        }
        sum * 0.25
    }
}

/// CPU-side coarse diffuse/emissive colour map cache keyed by material slot.
/// Feeds per-triangle traced albedo enrichment as coarse materials arrive.
#[derive(Clone, Debug, Default)]
pub struct SurfaceAlbedoCache {
    maps: BTreeMap<u32, SurfaceAlbedoMap>,
}
impl SurfaceAlbedoCache {
    pub fn is_empty(&self) -> bool {
        self.maps.is_empty()
    }
    #[allow(dead_code)]
    pub fn len(&self) -> usize {
        self.maps.len()
    }
    #[allow(dead_code)]
    pub fn get(&self, slot: u32) -> Option<&SurfaceAlbedoMap> {
        self.maps.get(&slot)
    }
    pub fn insert_rgba(&mut self, slot: u32, edge: u32, rgba: &[u8]) -> bool {
        let Some(map) = SurfaceAlbedoMap::from_rgba(edge, rgba) else {
            return false;
        };
        self.maps.insert(slot, map);
        true
    }
    /// Decode coarse diffuse thumbnails from a `MAT1` or prepared material stream
    /// (matching `materials.rs::Materials::install`). Returns updated slot IDs.
    pub fn ingest_stream(&mut self, stream: &[u8]) -> Vec<u32> {
        let mut updated = Vec::new();
        if art::material::is_prepared(stream) {
            if let Ok(packet) = art::material::prepared(stream) {
                let (side, texels) = packet.albedo();
                if self.insert_rgba(packet.head.slot, side, texels) {
                    updated.push(packet.head.slot);
                }
            }
            return updated;
        }
        let Ok(layers) = art::material::parse(stream) else {
            return updated;
        };
        for layer in layers {
            if self.maps.contains_key(&layer.slot) && layer.edge > MAX_ALBEDO_EDGE {
                continue;
            }
            if let Ok(tile) = layer.decode()
                && self.insert_rgba(tile.slot, tile.edge, &tile.color)
            {
                updated.push(tile.slot);
            }
        }
        updated
    }
    pub fn sample_triangle(&self, slot: u32, uvs: [[f32; 2]; 3]) -> Option<Vec3> {
        self.maps.get(&slot).map(|m| m.sample_triangle(uvs))
    }
}

/// Per-triangle surface metadata kept on CPU so coarse material textures or
/// runtime surface-radiance updates can repack traced triangle rows in place
/// without rebuilding model BVH topology or hardware BLASes.
#[derive(Clone, Copy, Debug)]
pub struct TriangleSurface {
    /// Row index relative to the start of the model (in `Library`) or relative
    /// to `Mesh.model_rows` (after `assemble`).
    pub row: usize,
    pub material_slot: Option<u32>,
    pub emissive_slot: Option<u32>,
    pub uvs: [[f32; 2]; 3],
    /// Vertex colour * material colour * (1 - 0.25 * metallic), without texture average.
    pub base_albedo: Vec3,
    pub fallback_average: Vec3,
    /// Emitted radiance without emissive texture average.
    pub base_glow: Vec3,
    pub fallback_emissive: Vec3,
    pub two_sided: bool,
}
impl TriangleSurface {
    /// Evaluate linear albedo and packed emission multiplier using `cache`
    /// where a material slot is resident, else falling back to the cooked average.
    pub fn resolve(&self, cache: &SurfaceAlbedoCache) -> (Vec3, f32, bool) {
        let mut textured = false;
        let tex_color = match self.material_slot.and_then(|s| cache.sample_triangle(s, self.uvs)) {
            Some(c) => {
                textured = true;
                c
            }
            None => self.fallback_average,
        };
        let albedo = self.base_albedo * tex_color;
        let glow_tex = self
            .emissive_slot
            .and_then(|s| cache.sample_triangle(s, self.uvs))
            .unwrap_or(self.fallback_emissive);
        let glow = self.base_glow * glow_tex;
        let emission = if glow.max_element() > 0. {
            glow.max_element() / albedo.max_element().max(0.02)
        } else {
            0.
        };
        (albedo, emission, textured)
    }
}

/// Repack a triangle row's albedo, emission, and two-sided flag in place,
/// matching `art::trace::Triangle::row()` bit-for-bit.
pub fn repack_triangle_row(row: &mut Row, albedo: Vec3, emission: f32, two_sided: bool) {
    let k = albedo.clamp(Vec3::ZERO, Vec3::splat(0.999));
    let glow = (emission.max(0.) * 16.).round().min(16383.);
    row[3] = glow + k.x;
    row[7] = k.y + if two_sided { 1. } else { 0. };
    row[11] = k.z;
}

/// Geometry key matching `art::trace::Triangle::row()` positions/edges so
/// per-triangle surface metadata maps onto reordered BVH leaf rows in O(N).
fn tri_geom_key(a: Vec3, e1: Vec3, e2: Vec3) -> [u32; 9] {
    [
        a.x.to_bits(), a.y.to_bits(), a.z.to_bits(),
        e1.x.to_bits(), e1.y.to_bits(), e1.z.to_bits(),
        e2.x.to_bits(), e2.y.to_bits(), e2.z.to_bits(),
    ]
}

fn map_surfaces_to_model_rows(model: &Model, triangles: &[Triangle], surfaces: &[TriangleSurface]) -> Vec<TriangleSurface> {
    if surfaces.is_empty() || surfaces.len() != triangles.len() {
        return vec![];
    }
    let mut lookup: HashMap<[u32; 9], Vec<usize>> = HashMap::with_capacity(triangles.len());
    for (idx, t) in triangles.iter().enumerate() {
        let [a, b, c] = t.points;
        lookup.entry(tri_geom_key(a, b - a, c - a)).or_default().push(idx);
    }
    let mut out = Vec::with_capacity(surfaces.len());
    let mut j = 0usize;
    while j < model.rows.len() {
        let count = model.rows[j][7] as usize;
        for k in 1..=count {
            let row_idx = j + k;
            let r = &model.rows[row_idx];
            let key = [
                r[0].to_bits(), r[1].to_bits(), r[2].to_bits(),
                r[4].to_bits(), r[5].to_bits(), r[6].to_bits(),
                r[8].to_bits(), r[9].to_bits(), r[10].to_bits(),
            ];
            if let Some(list) = lookup.get_mut(&key)
                && let Some(src_idx) = list.pop()
            {
                let mut s = surfaces[src_idx];
                if s.material_slot.is_some() || s.emissive_slot.is_some() {
                    s.row = row_idx;
                    out.push(s);
                }
            }
        }
        j += 1 + count;
    }
    out
}

pub struct Instance {
    pub model: usize,
    pub world: Mat4,
    pub tint: Vec3,
    pub emission: f32,
    pub tag: u32,
    /// True for instances attached to a controller/body that may move, hide,
    /// or re-tint at runtime via fast TLAS-only refit.
    pub dynamic: bool,
    pub active: bool,
}
/// Per-frame update for one dynamic traced instance in `Visuals`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DynamicUpdate {
    pub slot: usize,
    pub world: Mat4,
    pub tint: Vec3,
    pub emission: f32,
    pub active: bool,
}
/// Model trees and their placements, within a row budget.
#[derive(Default)]
pub struct Library {
    pub models: Vec<Model>,
    /// Per-model triangle surface metadata (textured triangles only) indexed
    /// parallel to `models`.
    pub model_surfaces: Vec<Vec<TriangleSurface>>,
    pub instances: Vec<Instance>,
    pub rows: usize,
    pub budget: usize,
    /// Triangles that stayed with box proxies for lack of room.
    pub refused: usize,
    /// Scenery entities whose box proxies the traced rows replace.
    pub covered: BTreeSet<u32>,
    /// Time spent making trees, and how many came from cooked shapes.
    pub millis: f64,
    pub cooked: usize,
}
impl Library {
    pub fn new(budget: usize) -> Self {
        Self { budget, ..Default::default() }
    }
    /// Keep a model tree if it and one placement fit: fitted to a cooked
    /// shape when one matches, else built.
    #[allow(dead_code)]
    pub fn model(&mut self, triangles: &[Triangle], plan: Option<&Plan>) -> Option<usize> {
        self.model_with_surfaces(triangles, &[], plan)
    }
    /// Keep a model tree together with optional per-triangle UV/material
    /// surface metadata for textured albedo enrichment.
    pub fn model_with_surfaces(
        &mut self,
        triangles: &[Triangle],
        surfaces: &[TriangleSurface],
        plan: Option<&Plan>,
    ) -> Option<usize> {
        self.model_within(triangles, surfaces, MODEL_TRIANGLES, plan)
    }
    fn model_within(
        &mut self,
        triangles: &[Triangle],
        surfaces: &[TriangleSurface],
        limit: usize,
        plan: Option<&Plan>,
    ) -> Option<usize> {
        if triangles.is_empty() {
            return None;
        }
        if triangles.len() > limit
            || self.rows.saturating_add(triangles.len()).saturating_add(INSTANCE_ROWS) > self.budget
        {
            self.refused += triangles.len();
            return None;
        }
        let start = crate::timestamp();
        let fitted = plan.and_then(|p| Model::with_plan(triangles, p));
        self.cooked += fitted.is_some() as usize;
        let model = fitted.unwrap_or_else(|| Model::build(triangles));
        self.millis += crate::timestamp() - start;
        if self.rows.saturating_add(model.rows.len()).saturating_add(INSTANCE_ROWS) > self.budget {
            self.refused += triangles.len();
            return None;
        }
        let mapped = map_surfaces_to_model_rows(&model, triangles, surfaces);
        self.rows += model.rows.len();
        self.models.push(model);
        self.model_surfaces.push(mapped);
        Some(self.models.len() - 1)
    }
    pub fn place(&mut self, model: usize, world: Mat4, tint: Vec3, emission: f32, tag: u32) -> bool {
        self.place_instance(model, world, tint, emission, tag, false, true).is_some()
    }
    /// Place a static or dynamic rigid instance of `model`, returning its
    /// stable slot index inside `self.instances`.
    #[allow(clippy::too_many_arguments)]
    pub fn place_instance(
        &mut self,
        model: usize,
        world: Mat4,
        tint: Vec3,
        emission: f32,
        tag: u32,
        dynamic: bool,
        active: bool,
    ) -> Option<usize> {
        if self.rows.saturating_add(INSTANCE_ROWS) > self.budget
            || !world.is_finite()
            || world.determinant().abs() < 1e-12
        {
            self.refused += self.models[model].triangles;
            return None;
        }
        self.rows += INSTANCE_ROWS;
        let slot = self.instances.len();
        self.instances.push(Instance { model, world, tint, emission, tag, dynamic, active });
        Some(slot)
    }
}

/// Rows ready for the occluder buffer, with the instance tree first.
#[derive(Default)]
pub struct Mesh {
    pub rows: Vec<Row>,
    /// Resident CPU copy of the model BLAS rows (from offset `tree_capacity`),
    /// retained so textured albedo cache updates can repack colour words in
    /// place without rebuilding BVH geometry.
    pub model_rows: Vec<Row>,
    /// Active rows of the instance tree, which a ray walks from `base`.
    pub tree: u32,
    /// The first of them, a tree of the placements that never change. The tree of
    /// the others follows it, so that a refit makes and uploads only that one.
    pub fixed: u32,
    /// Reserved capacity of the instance tree (`4 * placed.len() - 1` when non-empty).
    /// Model BLAS rows always begin at `base + tree_capacity`, so TLAS refits
    /// never shift model offsets.
    pub tree_capacity: u32,
    /// Index into `placed` where the last part (`Visuals`) begins, so dynamic
    /// visual slot indices address `placed[visual_offset + slot]` directly.
    pub visual_offset: usize,
    pub instances: usize,
    pub dynamic_instances: usize,
    pub models: usize,
    pub triangles: usize,
    pub textured_triangles: usize,
    pub refused: usize,
    pub millis: f64,
    pub cooked: usize,
    pub covered: BTreeSet<u32>,
    /// Each model's rows within `rows` (or `model_rows` shifted by `tree_capacity`),
    /// its model-space bounds, its absolute row range `(start, end)` in the
    /// occluder buffer, and each placement in the order of the instance tree's
    /// input: what hardware ray queries and TLAS refits use (ray_query.rs).
    pub shapes: Vec<(usize, usize)>,
    pub shape_bounds: Vec<Bounds>,
    pub shape_ranges: Vec<(u32, u32)>,
    pub placed: Vec<Placed>,
    /// Textured triangle metadata with `row` indexed into `model_rows`.
    pub surfaces: Vec<TriangleSurface>,
    /// Where each slot appears in `surfaces`.
    pub uses: SlotUses,
}
/// The surfaces that use each material slot, so that a map which arrives
/// finds its own among the hundred thousands of a large world.
#[derive(Default)]
pub struct SlotUses(BTreeMap<u32, SlotUse>);
#[derive(Default)]
struct SlotUse {
    surfaces: Vec<u32>,
    /// How many of them it colours. The others only glow by it.
    coloured: usize,
}
impl SlotUses {
    fn new(surfaces: &[TriangleSurface]) -> Self {
        let mut uses: BTreeMap<u32, SlotUse> = BTreeMap::new();
        for (i, surface) in surfaces.iter().enumerate() {
            if let Some(slot) = surface.material_slot {
                let found = uses.entry(slot).or_default();
                found.surfaces.push(i as u32);
                found.coloured += 1;
            }
            if let Some(slot) = surface.emissive_slot.filter(|_| surface.emissive_slot != surface.material_slot) {
                uses.entry(slot).or_default().surfaces.push(i as u32);
            }
        }
        Self(uses)
    }
    fn of(&self, slot: u32) -> &[u32] {
        self.0.get(&slot).map_or(&[], |found| &found.surfaces)
    }
    /// How many surfaces have the map that colours them.
    fn textured(&self, cache: &SurfaceAlbedoCache) -> usize {
        self.0.iter().filter(|(slot, _)| cache.get(**slot).is_some()).map(|(_, found)| found.coloured).sum()
    }
}
#[derive(Clone, Copy, Debug)]
pub struct Placed {
    pub shape: usize,
    pub world: Mat4,
    pub tint: Vec3,
    pub emission: f32,
    pub tag: u32,
    pub dynamic: bool,
    pub active: bool,
}

fn mat4_changed(a: Mat4, b: Mat4) -> bool {
    a.to_cols_array()
        .iter()
        .zip(b.to_cols_array().iter())
        .any(|(x, y)| (x - y).abs() > 1e-5)
}

impl Mesh {
    /// Rebuild ONLY the top-level instance tree (TLAS) when dynamic placements
    /// move, hide, show, or re-tint. Model BLAS rows are untouched and keep
    /// their exact buffer offsets, and so does the tree of the placements that
    /// never change. Returns `Some((first, rows))` when the TLAS changed: `rows`
    /// must be uploaded to the occluder buffer at `base + first`.
    pub fn refit_instances(&mut self, base: u32, updates: &[DynamicUpdate]) -> Option<(usize, Vec<Row>)> {
        if updates.is_empty() || self.placed.is_empty() {
            return None;
        }
        let (mut changed, mut freed) = (false, false);
        for u in updates {
            let Some(p) = self.placed.get_mut(self.visual_offset.saturating_add(u.slot)) else {
                continue;
            };
            let valid = u.active && u.world.is_finite() && u.world.determinant().abs() >= 1e-12;
            let same = p.active == valid
                && (!valid
                    || (!mat4_changed(p.world, u.world)
                        && (p.tint - u.tint).abs().max_element() <= 1e-4
                        && (p.emission - u.emission).abs() <= 1e-4));
            if same {
                continue;
            }
            p.active = valid;
            if valid {
                p.world = u.world;
                p.tint = u.tint;
                p.emission = u.emission;
            }
            // What changes once leaves the fixed tree for good.
            freed |= !std::mem::replace(&mut p.dynamic, true);
            changed = true;
        }
        if !changed {
            return None;
        }
        let first = if freed { 0 } else { self.fixed as usize };
        let top = self.top(base, freed);
        if !self.rows.is_empty() {
            self.rows[first..first + top.len()].copy_from_slice(&top);
        }
        Some((first, top))
    }
    /// The rows of the instance tree, from the fixed part on or, if that still
    /// stands, from the end of it.
    fn top(&mut self, base: u32, fixed: bool) -> Vec<Row> {
        let of = |dynamic: bool| -> Vec<Placement> {
            let placed = self.placed.iter().filter(|p| p.active && p.dynamic == dynamic);
            placed
                .map(|p| {
                    let (model, end) = self.shape_ranges[p.shape];
                    Placement {
                        world: p.world,
                        bounds: self.shape_bounds[p.shape].transform(p.world),
                        model,
                        end,
                        tint: p.tint,
                        emission: p.emission,
                        tag: p.tag,
                    }
                })
                .collect()
        };
        let tree = |placements: Vec<Placement>, base| if placements.is_empty() { vec![] } else { trace::instances(&placements, base) };
        let mut rows = if fixed { tree(of(false), base) } else { vec![] };
        let kept = if fixed { rows.len() as u32 } else { self.fixed };
        rows.extend(tree(of(true), base + kept));
        self.fixed = kept;
        self.tree = rows.len() as u32 + if fixed { 0 } else { kept };
        debug_assert!(self.tree <= self.tree_capacity);
        rows
    }

    /// Enrich traced triangle albedos/emissions in place from `cache` (or a
    /// surface-cache radiance update). Returns the count of textured triangles
    /// updated when `model_rows` changed.
    pub fn apply_albedo_cache(&mut self, cache: &SurfaceAlbedoCache) -> usize {
        self.repack(cache, None).0
    }
    /// The same after maps arrived for `slots` alone. Returns the shapes with
    /// a changed row, in order.
    pub fn apply_albedo_slots(&mut self, cache: &SurfaceAlbedoCache, slots: &[u32]) -> Vec<usize> {
        self.repack(cache, Some(slots)).1.into_iter().collect()
    }
    fn repack(&mut self, cache: &SurfaceAlbedoCache, slots: Option<&[u32]>) -> (usize, BTreeSet<usize>) {
        let mut shapes = BTreeSet::new();
        if self.surfaces.is_empty() || self.model_rows.is_empty() || cache.is_empty() {
            return (0, shapes);
        }
        let mut updated = 0usize;
        let mut one = |surface: &TriangleSurface| {
            let (albedo, emission, _) = surface.resolve(cache);
            let Some(row) = self.model_rows.get_mut(surface.row) else {
                return;
            };
            let before = (row[3], row[7], row[11]);
            repack_triangle_row(row, albedo, emission, surface.two_sided);
            if (row[3], row[7], row[11]) != before {
                updated += 1;
                let at = self.tree_capacity as usize + surface.row;
                if let Some(full) = self.rows.get_mut(at) {
                    *full = *row;
                }
                if slots.is_some() {
                    shapes.insert(self.shapes.partition_point(|s| s.0 <= at) - 1);
                }
            }
        };
        match slots {
            None => self.surfaces.iter().for_each(one),
            Some(slots) => slots.iter().flat_map(|slot| self.uses.of(*slot)).for_each(|i| one(&self.surfaces[*i as usize])),
        }
        self.textured_triangles = self.uses.textured(cache);
        (updated, shapes)
    }

    /// Apply a custom surface-cache radiance/albedo hook over textured
    /// triangles (e.g., runtime dynamic emissive or decal/surface-cache feedback).
    /// Returns the count of triangle rows modified.
    #[allow(dead_code)]
    pub fn update_surface_radiance(
        &mut self,
        mut hook: impl FnMut(&TriangleSurface) -> Option<(Vec3, f32)>,
    ) -> usize {
        let mut updated = 0usize;
        for surface in &self.surfaces {
            let Some((albedo, emission)) = hook(surface) else {
                continue;
            };
            let Some(row) = self.model_rows.get_mut(surface.row) else {
                continue;
            };
            let before = (row[3], row[7], row[11]);
            repack_triangle_row(row, albedo, emission, surface.two_sided);
            if (row[3], row[7], row[11]) != before {
                updated += 1;
                if let Some(full) = self.rows.get_mut(self.tree_capacity as usize + surface.row) {
                    *full = *row;
                }
            }
        }
        updated
    }

    /// Iterate over all triangle rows of `shape` (index into `self.shapes`),
    /// reading from `rows` if retained or `model_rows` after upload.
    #[allow(dead_code)]
    pub fn shape_slice(&self, shape: usize) -> &[Row] {
        let (start, end) = self.shapes[shape];
        if !self.rows.is_empty() {
            &self.rows[start..end]
        } else {
            let base = self.tree_capacity as usize;
            &self.model_rows[start - base..end - base]
        }
    }
}

/// Neighbours in an ordered list of shapes, joined so that each run is one write.
pub fn runs(shapes: &[usize]) -> impl Iterator<Item = std::ops::Range<usize>> + '_ {
    shapes.chunk_by(|a, b| a + 1 == *b).map(|run| run[0]..run[run.len() - 1] + 1)
}

/// Lay out `parts` from absolute row `base`: the instance tree, then
/// every model tree with its escapes rebased.
pub fn assemble(parts: &[&Library], base: u32) -> Mesh {
    let count: usize = parts.iter().map(|p| p.instances.len()).sum();
    let tree = if count == 0 { 0 } else { 4 * count - 1 };
    let visual_offset = if parts.len() >= 2 {
        parts[..parts.len() - 1].iter().map(|p| p.instances.len()).sum()
    } else {
        0
    };
    let dynamic_instances = parts
        .iter()
        .flat_map(|p| p.instances.iter())
        .filter(|i| i.dynamic)
        .count();
    let mut mesh = Mesh {
        tree: tree as u32,
        tree_capacity: tree as u32,
        visual_offset,
        instances: count,
        dynamic_instances,
        refused: parts.iter().map(|p| p.refused).sum(),
        millis: parts.iter().map(|p| p.millis).sum(),
        cooked: parts.iter().map(|p| p.cooked).sum(),
        covered: parts.iter().flat_map(|p| p.covered.iter().copied()).collect(),
        ..Default::default()
    };
    if count == 0 {
        return mesh;
    }
    let mut at = base + tree as u32;
    let mut models = Vec::with_capacity(parts.len());
    let mut body = Vec::new();
    for part in parts {
        let mut first = Vec::with_capacity(part.models.len());
        for (mi, m) in part.models.iter().enumerate() {
            let model_offset_in_body = body.len();
            let mut rows = m.rows.clone();
            trace::rebase(&mut rows, at);
            let abs_end = at + rows.len() as u32;
            let bounds = m.bounds();
            first.push(mesh.shapes.len());
            mesh.shapes.push(((at - base) as usize, (abs_end - base) as usize));
            mesh.shape_bounds.push(bounds);
            mesh.shape_ranges.push((at, abs_end));
            if let Some(surfs) = part.model_surfaces.get(mi) {
                for s in surfs {
                    let mut shifted = *s;
                    shifted.row += model_offset_in_body;
                    mesh.surfaces.push(shifted);
                }
            }
            at = abs_end;
            body.extend(rows);
            mesh.models += 1;
            mesh.triangles += m.triangles;
        }
        models.push(first);
    }
    mesh.placed = parts
        .iter()
        .zip(&models)
        .flat_map(|(part, first)| {
            part.instances.iter().map(move |i| Placed {
                shape: first[i.model],
                world: i.world,
                tint: i.tint,
                emission: i.emission,
                tag: i.tag,
                dynamic: i.dynamic,
                active: i.active,
            })
        })
        .collect();
    mesh.rows = mesh.top(base, true);
    if mesh.rows.len() < tree {
        mesh.rows.resize(tree, [0.; 12]);
    }
    mesh.model_rows = body.clone();
    mesh.rows.extend(body);
    mesh.uses = SlotUses::new(&mesh.surfaces);
    mesh
}

/// Legacy scenery from the resident base page as one world-space model.
/// The entities it holds have their box proxies covered.
pub fn scenery(g: &Geometry, cooked: &Cooked, budget: usize) -> Library {
    let mut library = Library::new(budget);
    if budget == 0 {
        return library;
    }
    let found = trace::scenery(g, budget);
    library.refused = found.refused;
    if let Some(model) = library.model_within(&found.triangles, &[], usize::MAX, cooked.scenery.as_ref()) {
        if library.place(model, Mat4::IDENTITY, Vec3::ONE, 0., 0) {
            library.covered.extend(found.tags);
        }
    }
    library
}

/// Report of the rows written to the occluder buffer.
/// `mesh` without its rows, which went to the GPU, and how many there were.
#[allow(dead_code)]
pub fn summary(mesh: &Mesh, rows: usize, capacity: usize, compact: bool, reason: Option<&str>) -> Value {
    summary_with_refits(mesh, rows, capacity, compact, reason, 0)
}

pub fn summary_with_refits(
    mesh: &Mesh,
    rows: usize,
    capacity: usize,
    compact: bool,
    reason: Option<&str>,
    tlas_refits: u64,
) -> Value {
    let dynamic_instances = mesh.placed.iter().filter(|p| p.dynamic).count();
    let mut v = json!({
        "available": rows > 0 && mesh.tree > 0,
        "representation": "two-level triangle hierarchy with dynamic TLAS refit",
        "dynamicInstances": dynamic_instances,
        "instances": mesh.instances, "dynamicInstances": mesh.dynamic_instances,
        "models": mesh.models, "triangles": mesh.triangles,
        "texturedTriangles": mesh.textured_triangles,
        "tlasRefits": tlas_refits,
        "rows": rows, "capacityRows": capacity, "bytes": rows * trace::ROW_BYTES,
        "buildMs": (mesh.millis * 100.).round() / 100.,
        "cookedTrees": mesh.cooked,
        "coveredScenery": mesh.covered.len(), "refusedTriangles": mesh.refused,
        "rowBudget": if compact { 0 } else { VISUAL_ROWS + SCENERY_ROWS },
        "source": "resident coarse geometry of static, static-body, and rigid moving opaque model parts and scenery",
    });
    if let Some(r) = reason {
        v["unavailable"] = json!(r);
    } else if compact {
        v["unavailable"] = json!("The compact profile traces box proxies.");
    }
    v
}

/// A unit cube of the given colour for tests.
#[cfg(test)]
pub(crate) fn cube(albedo: Vec3) -> Vec<Triangle> {
    let mut out = vec![];
    for axis in 0..3 {
        for sign in [-1f32, 1.] {
            let mut n = Vec3::ZERO;
            n[axis] = sign;
            let u = Vec3::from_array(std::array::from_fn(|k| if k == (axis + 1) % 3 { 0.5 } else { 0. }));
            let v = n.cross(u);
            let c = n * 0.5;
            let q = [c - u - v, c + u - v, c + u + v, c - u + v];
            for tri in [[q[0], q[1], q[2]], [q[0], q[2], q[3]]] {
                out.push(Triangle { points: tri, albedo, emission: 0., two_sided: false }.facing(n));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use art::vec3;

    #[test]
    fn assembled_rows_trace_every_instance_at_its_offset() {
        let mut lib = Library::new(1000);
        let red = lib.model(&cube(vec3(0.8, 0.1, 0.1)), None).unwrap();
        assert!(lib.place(red, Mat4::from_translation(vec3(0., 0.5, -4.)), Vec3::ONE, 0., 2001));
        assert!(lib.place(red, Mat4::from_scale_rotation_translation(vec3(2., 1., 2.), art::Quat::from_rotation_y(0.4), vec3(6., 0.5, 0.)), vec3(0.5, 1., 1.), 2., 2002));
        let base = 8192;
        let mesh = assemble(&[&lib], base);
        assert_eq!((mesh.instances, mesh.models, mesh.triangles, mesh.tree), (2, 1, 12, 7));
        // The buffer holds box rows before these.
        let mut rows = vec![[0.; 12]; base as usize];
        rows.extend(mesh.rows.iter().copied());
        let first = base as usize;
        let end = first + mesh.tree as usize;
        let ahead = trace::trace(&rows, first, end, vec3(0., 0.5, 0.), -Vec3::Z, 1e-3, 50.).unwrap();
        assert!((ahead.t - 3.5).abs() < 1e-4 && ahead.front && ahead.tag == 2001);
        assert!((ahead.albedo - vec3(0.8, 0.1, 0.1)).abs().max_element() < 2e-3);
        let side = trace::trace(&rows, first, end, vec3(0., 0.5, 0.), Vec3::X, 1e-3, 50.).unwrap();
        assert!(side.tag == 2002 && side.emission == 2. && (side.albedo.x - 0.4).abs() < 2e-3);
        assert!(trace::trace(&rows, first, end, vec3(0., 0.5, 0.), Vec3::Y, 1e-3, 50.).is_none());
        assert_eq!(summary(&mesh, mesh.rows.len(), mesh.rows.len(), false, None)["bytes"], mesh.rows.len() * 48);
    }

    #[test]
    fn dynamic_tlas_refit_moves_hides_and_re_tints_without_rebuilding_blas() {
        let mut lib = Library::new(1000);
        let box_model = lib.model(&cube(vec3(0.8, 0.8, 0.8)), None).unwrap();
        let static_slot = lib.place_instance(box_model, Mat4::from_translation(vec3(-6., 0.5, -4.)), vec3(1., 0.2, 0.2), 0., 2001, false, true).unwrap();
        let dyn_slot = lib.place_instance(box_model, Mat4::from_translation(vec3(0., 0.5, -4.)), vec3(0.2, 0.8, 0.2), 0., 2002, true, true).unwrap();
        assert_eq!((static_slot, dyn_slot), (0, 1));
        let base = 8192u32;
        let mut mesh = assemble(&[&lib], base);
        let blas_before = mesh.model_rows.clone();
        assert_eq!(mesh.dynamic_instances, 1);

        // No-op update returns None (zero upload).
        let noop = [DynamicUpdate {
            slot: dyn_slot,
            world: Mat4::from_translation(vec3(0., 0.5, -4.)),
            tint: vec3(0.2, 0.8, 0.2),
            emission: 0.,
            active: true,
        }];
        assert!(mesh.refit_instances(base, &noop).is_none());

        // Move the dynamic cube to (0, 0.5, -10) and boost its emission.
        let moved = [DynamicUpdate {
            slot: dyn_slot,
            world: Mat4::from_translation(vec3(0., 0.5, -10.)),
            tint: vec3(0.1, 0.3, 0.9),
            emission: 3.5,
            active: true,
        }];
        let (first, top) = mesh.refit_instances(base, &moved).expect("TLAS must refit");
        assert_eq!((first, top.len()), (3, 3), "the tree of what never moves stays as it is");
        assert_eq!(mesh.model_rows, blas_before, "model BLAS rows must never be rebuilt on TLAS refit");
        let mut buf = vec![[0.; 12]; base as usize];
        buf.extend(mesh.rows.iter().copied());
        buf[base as usize + first..base as usize + first + top.len()].copy_from_slice(&top);
        let hit = trace::trace(&buf, base as usize, base as usize + mesh.tree as usize, vec3(0., 0.5, 0.), -Vec3::Z, 1e-3, 50.).unwrap();
        assert!((hit.t - 9.5).abs() < 1e-4 && hit.tag == 2002 && (hit.emission - 3.5).abs() < 1e-4);
        assert!(hit.albedo.z > hit.albedo.x);

        // Hide the dynamic instance: ray straight ahead now misses, static cube still hits.
        let hidden = [DynamicUpdate {
            slot: dyn_slot,
            world: Mat4::IDENTITY,
            tint: Vec3::ONE,
            emission: 0.,
            active: false,
        }];
        let (first, top2) = mesh.refit_instances(base, &hidden).expect("hiding must refit TLAS");
        buf[base as usize + first..base as usize + first + top2.len()].copy_from_slice(&top2);
        assert!(trace::trace(&buf, base as usize, base as usize + mesh.tree as usize, vec3(0., 0.5, 0.), -Vec3::Z, 1e-3, 50.).is_none());
        let still = trace::trace(&buf, base as usize, base as usize + mesh.tree as usize, vec3(-6., 0.5, 0.), -Vec3::Z, 1e-3, 50.).unwrap();
        assert_eq!(still.tag, 2001);

        // A placement that was not expected to change joins those that do.
        let gone = [DynamicUpdate { slot: static_slot, world: Mat4::from_translation(vec3(6., 0.5, -4.)), tint: Vec3::ONE, emission: 0., active: true }];
        let (first, top3) = mesh.refit_instances(base, &gone).expect("moving must refit TLAS");
        assert_eq!((first, mesh.fixed), (0, 0));
        buf[base as usize..base as usize + top3.len()].copy_from_slice(&top3);
        let at = |x: f32| trace::trace(&buf, base as usize, base as usize + mesh.tree as usize, vec3(x, 0.5, 0.), -Vec3::Z, 1e-3, 50.);
        assert!(at(-6.).is_none() && at(6.).is_some());
    }

    #[test]
    fn surface_albedo_cache_enriches_textured_triangles_per_uv_region() {
        // Build a two-triangle quad split into left (u in [0, 0.5]) and right (u in [0.5, 1.0]).
        let left_tri = Triangle {
            points: [vec3(-1., 0., -2.), vec3(0., 0., -2.), vec3(-1., 1., -2.)],
            albedo: vec3(0.5, 0.5, 0.5),
            emission: 0.,
            two_sided: true,
        };
        let right_tri = Triangle {
            points: [vec3(0., 0., -2.), vec3(1., 0., -2.), vec3(1., 1., -2.)],
            albedo: vec3(0.5, 0.5, 0.5),
            emission: 0.,
            two_sided: true,
        };
        let surfs = [
            TriangleSurface {
                row: 0,
                material_slot: Some(3),
                emissive_slot: None,
                uvs: [[0.05, 0.2], [0.45, 0.2], [0.05, 0.8]],
                base_albedo: Vec3::ONE,
                fallback_average: vec3(0.5, 0.5, 0.5),
                base_glow: Vec3::ZERO,
                fallback_emissive: Vec3::ONE,
                two_sided: true,
            },
            TriangleSurface {
                row: 0,
                material_slot: Some(3),
                emissive_slot: None,
                uvs: [[0.55, 0.2], [0.95, 0.2], [0.95, 0.8]],
                base_albedo: Vec3::ONE,
                fallback_average: vec3(0.5, 0.5, 0.5),
                base_glow: Vec3::ZERO,
                fallback_emissive: Vec3::ONE,
                two_sided: true,
            },
        ];
        let mut lib = Library::new(500);
        let m = lib.model_with_surfaces(&[left_tri, right_tri], &surfs, None).unwrap();
        assert!(lib.place(m, Mat4::IDENTITY, Vec3::ONE, 0., 2010));
        let mut mesh = assemble(&[&lib], 0);

        // Before texture upload both triangles trace as their flat fallback grey.
        let hit_l0 = trace::trace(&mesh.rows, 0, mesh.tree as usize, vec3(-0.7, 0.2, 0.), -Vec3::Z, 1e-3, 10.).unwrap();
        let hit_r0 = trace::trace(&mesh.rows, 0, mesh.tree as usize, vec3(0.7, 0.2, 0.), -Vec3::Z, 1e-3, 10.).unwrap();
        assert!((hit_l0.albedo - hit_r0.albedo).length() < 1e-3);

        // Populate slot 3 with a texture that is red on the left half and blue on the right half.
        let edge = 16u32;
        let mut rgba = vec![0u8; (edge * edge * 4) as usize];
        for y in 0..edge {
            for x in 0..edge {
                let i = ((y * edge + x) * 4) as usize;
                if x < edge / 2 {
                    rgba[i..i + 4].copy_from_slice(&[240, 20, 20, 255]);
                } else {
                    rgba[i..i + 4].copy_from_slice(&[20, 20, 240, 255]);
                }
            }
        }
        let mut cache = SurfaceAlbedoCache::default();
        assert!(cache.insert_rgba(3, edge, &rgba));
        let changed = mesh.apply_albedo_cache(&cache);
        assert_eq!(changed, 2);
        assert_eq!(mesh.textured_triangles, 2);

        let hit_l = trace::trace(&mesh.rows, 0, mesh.tree as usize, vec3(-0.7, 0.2, 0.), -Vec3::Z, 1e-3, 10.).unwrap();
        let hit_r = trace::trace(&mesh.rows, 0, mesh.tree as usize, vec3(0.7, 0.2, 0.), -Vec3::Z, 1e-3, 10.).unwrap();
        assert!(hit_l.albedo.x > 0.7 && hit_l.albedo.z < 0.1, "left half must bounce red: {:?}", hit_l.albedo);
        assert!(hit_r.albedo.z > 0.7 && hit_r.albedo.x < 0.1, "right half must bounce blue: {:?}", hit_r.albedo);

        // A map that arrives for one slot repacks its models alone, to the same rows.
        let other = surfs.map(|s| TriangleSurface { material_slot: Some(4), ..s });
        let mut lib = Library::new(500);
        for s in [&surfs, &other, &surfs] {
            let m = lib.model_with_surfaces(&[left_tri, right_tri], s, None).unwrap();
            assert!(lib.place(m, Mat4::IDENTITY, Vec3::ONE, 0., 2010));
        }
        let (mut part, mut whole) = (assemble(&[&lib], 0), assemble(&[&lib], 0));
        assert!(part.apply_albedo_slots(&cache, &[4]).is_empty());
        assert_eq!(part.apply_albedo_slots(&cache, &[3]), [0, 2]);
        assert_eq!(whole.apply_albedo_cache(&cache), 4);
        assert_eq!((&part.rows, &part.model_rows, part.textured_triangles), (&whole.rows, &whole.model_rows, 4));
        assert_eq!(runs(&[0, 2, 3, 4, 7]).collect::<Vec<_>>(), [0..1, 2..5, 7..8]);

        // Surface-cache radiance hook updates emission in place without rebuilding BVH.
        let hooked = mesh.update_surface_radiance(|s| (s.uvs[0][0] < 0.5).then_some((vec3(0.9, 0.4, 0.1), 4.0)));
        assert_eq!(hooked, 1);
        let hit_glow = trace::trace(&mesh.rows, 0, mesh.tree as usize, vec3(-0.7, 0.2, 0.), -Vec3::Z, 1e-3, 10.).unwrap();
        assert!((hit_glow.emission - 4.0).abs() < 1e-3);
    }

    #[test]
    fn shapes_and_placements_rebuild_the_same_scene() {
        // What ray_query.rs reads: each model's rows hold its triangles in
        // whole leaves, and each placement names its model and transform.
        let mut a = Library::new(1000);
        let red = a.model(&cube(vec3(0.8, 0.1, 0.1)), None).unwrap();
        assert!(a.place(red, Mat4::from_translation(vec3(0., 0.5, -4.)), Vec3::ONE, 0., 1));
        let mut b = Library::new(1000);
        let blue = b.model(&cube(vec3(0.1, 0.1, 0.8)), None).unwrap();
        let world = Mat4::from_scale_rotation_translation(vec3(2., 1., 2.), art::Quat::from_rotation_y(0.4), vec3(6., 0.5, 0.));
        assert!(b.place(blue, world, vec3(0.5, 1., 1.), 2., 2));
        assert!(b.place(blue, Mat4::IDENTITY, Vec3::ONE, 0., 3));
        let mesh = assemble(&[&a, &b], 8192);
        assert_eq!(mesh.shapes.len(), 2);
        let mut triangles = 0;
        for &(start, end) in &mesh.shapes {
            let mut j = start;
            while j < end {
                let count = mesh.rows[j][7] as usize;
                triangles += count;
                j += 1 + count;
            }
            assert_eq!(j, end);
        }
        assert_eq!(triangles, mesh.triangles);
        let placed: Vec<_> = mesh.placed.iter().map(|p| (p.shape, p.emission)).collect();
        assert_eq!(placed, vec![(0, 0.), (1, 2.), (1, 0.)]);
        assert_eq!(mesh.placed[1].world, world);
        assert_eq!(mesh.placed[1].tint, vec3(0.5, 1., 1.));
    }

    #[test]
    fn budgets_refuse_models_whole() {
        let mut lib = Library::new(30);
        let a = lib.model(&cube(Vec3::ONE), None).unwrap();
        assert!(lib.place(a, Mat4::IDENTITY, Vec3::ONE, 0., 1));
        assert!(lib.model(&cube(Vec3::ONE), None).is_none());
        assert_eq!(lib.refused, 12);
        assert!(lib.rows <= 30);
        assert!(assemble(&[&Library::new(0)], 8192).rows.is_empty());
    }

    #[test]
    fn scenery_replaces_only_entities_that_are_wholly_solid() {
        use art::{*, scene::{CAST, MOVEMENT}};
        let mut g = Geometry::default();
        let mut push = |id: u32, class: u8, flags: u32, at: Vec3| {
            let mut m = Mesh::default();
            m.set(Mat4::from_translation(at));
            m.cuboid(Vec3::ZERO, Vec3::ONE, mat(0xc04040, class));
            g.add(&m, id, 0, flags, 0);
        };
        push(2000, STANDARD, CAST, Vec3::ZERO);
        push(2001, LEAF, CAST, vec3(4., 0., 0.));
        push(2002, STANDARD, MOVEMENT, vec3(8., 0., 0.));
        push(12, STANDARD, CAST, vec3(12., 0., 0.));
        let lib = scenery(&g, &Cooked::default(), SCENERY_ROWS);
        assert_eq!(lib.covered.iter().copied().collect::<Vec<_>>(), vec![2000]);
        assert_eq!((lib.models.len(), lib.instances.len(), lib.cooked), (1, 1, 0));
        // A cooked shape gives the same rows.
        let cooked = Cooked { scenery: Model::plan(&trace::scenery(&g, SCENERY_ROWS).triangles), ..Default::default() };
        let fitted = scenery(&g, &cooked, SCENERY_ROWS);
        assert_eq!((fitted.cooked, &fitted.models[0].rows), (1, &lib.models[0].rows));
        let mesh = assemble(&[&lib], 0);
        let hit = trace::trace(&mesh.rows, 0, mesh.tree as usize, vec3(0., 0., 5.), -Vec3::Z, 1e-3, 50.).unwrap();
        // A cuboid is closed, so a ray from outside meets its front.
        assert!(hit.front && hit.albedo.x > hit.albedo.y);
        assert!(trace::trace(&mesh.rows, 0, mesh.tree as usize, vec3(4., 0., 5.), -Vec3::Z, 1e-3, 50.).is_none());
        assert!(scenery(&g, &cooked, 0).models.is_empty());
    }

    #[test]
    fn lifted_row_budgets_accept_models_over_65536_triangles_without_eager_allocation() {
        assert_eq!(VISUAL_ROWS, 1_572_864);
        assert_eq!(SCENERY_ROWS, 262_144);
        assert_eq!(MODEL_TRIANGLES, 524_288);

        // Compact stays 0; standard reports lifted budget; empty library allocates 0 rows.
        let empty = Library::new(VISUAL_ROWS);
        let empty_mesh = assemble(&[&empty], 8192);
        assert!(empty_mesh.rows.is_empty() && empty_mesh.model_rows.is_empty());
        assert_eq!(summary(&empty_mesh, 0, 0, true, None)["rowBudget"], 0);
        assert_eq!(summary(&empty_mesh, 0, 0, false, None)["rowBudget"], VISUAL_ROWS + SCENERY_ROWS);

        // A model with 70,000 triangles (> old 65,536 limit) is admitted, assembled, and traced.
        let count = 70_000usize;
        let mut tris = Vec::with_capacity(count);
        for idx in 0..count {
            let x = (idx % 280) as f32 * 0.5;
            let z = (idx / 280) as f32 * 0.5;
            let a = vec3(x, 0., z);
            tris.push(Triangle {
                points: [a, a + vec3(0.4, 0., 0.), a + vec3(0., 0., 0.4)],
                albedo: vec3(0.25, 0.75, 0.35),
                emission: 0.,
                two_sided: true,
            });
        }
        let mut lib = Library::new(VISUAL_ROWS);
        let model = lib.model(&tris, None).expect("70,000-triangle model must fit lifted MODEL_TRIANGLES and VISUAL_ROWS");
        assert!(lib.place(model, Mat4::IDENTITY, Vec3::ONE, 0., 4001));
        assert_eq!(lib.refused, 0);

        let base = 8192u32;
        let mesh = assemble(&[&lib], base);
        assert_eq!((mesh.models, mesh.instances, mesh.triangles), (1, 1, count));
        assert!(mesh.rows.len() < VISUAL_ROWS);
        assert!((base as usize + mesh.rows.len()) < (1 << 24));

        // Verify a triangle past index 65,536 traces cleanly through the assembled buffer.
        let mut buf = vec![[0.; 12]; base as usize];
        buf.extend(mesh.rows.iter().copied());
        let hi = 68_500usize;
        let hx = (hi % 280) as f32 * 0.5 + 0.1;
        let hz = (hi / 280) as f32 * 0.5 + 0.1;
        let hit = trace::trace(&buf, base as usize, base as usize + mesh.tree as usize, vec3(hx, 4., hz), -Vec3::Y, 1e-3, 20.)
            .expect("ray must hit triangle past old 65,536 index boundary");
        assert!((hit.t - 4.).abs() < 1e-4 && hit.tag == 4001);
    }
}
