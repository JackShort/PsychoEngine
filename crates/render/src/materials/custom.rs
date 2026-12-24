//! Phase 2 GPU programmable custom-material runtime:
//! - Deterministic 32 KiB uniform parameter buffer (`@group(0) @binding(16)`, 2048 `vec4f`s)
//! - Zero storage buffers consumed (`vis_resolve` stays at <= 6/8, <= 7/8 with `+rays`)
//! - Slot 0 reserved for the terrain ground custom-material header
//! - Per-frame static packing for `MaterialAsset` & `MaterialInstance` with 60 Hz
//!   `State::named_material_params` interpolation, plus dynamic per-actor `MaterialOverride.params`
//! - WPO `maxDisplacementMeters` packed into `custom_mat[3]` and `has_vertex` bit 4 (`16`) in `custom_mat[2]`
//! - Fast `slot_hash(master_id, param_base)` for shadow-cache invalidation on WPO / masked parameter changes.

use std::collections::BTreeMap;
use wgpu as w;
use world::materials::{
    BlendMode, MAX_MATERIAL_PARAMS_VEC4, ParamKind, ParamLayout, ParamValue, ResolvedMaterial,
    has_programmable_materials, layout_params, master_indices, pack_instance_params, resolve,
};

/// Unbound surface slot sentinel matching `art::material::MAX_LAYERS`.
pub(crate) const UNBOUND_SURFACE_SLOT: u32 = art::material::MAX_LAYERS as u32;

/// Byte size of the GPU `OEMaterialParamTable` uniform buffer (`2048 * 16 = 32,768 B < 49,152 B`).
pub(crate) const PARAM_BUFFER_BYTES: usize = MAX_MATERIAL_PARAMS_VEC4 * 16;

/// Packs custom material flags into `custom_mat.z` (and `oe_mat_params.data[0].z`):
/// - bit 0 (`1`): `two_sided`
/// - bit 1 (`2`): `has_mask` (`BlendMode::Masked`)
/// - bit 2 (`4`): `unlit`
/// - bit 3 (`8`): `translucent` (`BlendMode::Translucent`)
/// - bit 4 (`16`): `has_vertex` (World Position Offset vertex shader hook)
/// - bits 5 and 6 (`32`, `64`): [`scene_flags`], which the caller adds
pub(crate) fn material_flags(resolved: &ResolvedMaterial<'_>) -> u32 {
    let mut flags = 0u32;
    if resolved.two_sided {
        flags |= 1;
    }
    if resolved.blend == BlendMode::Masked {
        flags |= 2;
    }
    if resolved.unlit {
        flags |= 4;
    }
    if resolved.blend == BlendMode::Translucent {
        flags |= 8;
    }
    if resolved.has_vertex() {
        flags |= 16;
    }
    flags
}

/// The surface shifts the opaque scene behind it, so its transparent pass binds a copy of the scene.
pub(crate) const BENDS_SCENE: u32 = 64;

/// What the `surface` hook of a master takes from the opaque scene behind it.
pub(crate) fn scene_flags(project: &world::Project, master: &world::materials::MaterialAsset) -> u32 {
    let mut flags = 0;
    if world::materials::surface_bends_scene(project, master) {
        flags |= BENDS_SCENE;
    }
    flags
}

/// Computes an aggregate BLAKE3 digest across all programmable Master Material
/// shader fingerprints in `project`. Editing ONLY `MaterialInstance` values or
/// `MaterialAsset` numeric/color defaults preserves the exact same fingerprint.
#[cfg(test)]
pub(crate) fn shader_fingerprint(project: &world::Project) -> [u8; 32] {
    let mut h = blake3::Hasher::new();
    let enabled = has_programmable_materials(project);
    h.update(&[u8::from(enabled)]);
    if !enabled {
        return *h.finalize().as_bytes();
    }
    let indices = master_indices(project);
    h.update(&(indices.len() as u32).to_le_bytes());
    for (id, &idx) in &indices {
        h.update(&idx.to_le_bytes());
        h.update(&(id.len() as u32).to_le_bytes());
        h.update(id.as_bytes());
        if let Some(fp) = world::materials::master_shader_fingerprint(project, id) {
            h.update(&fp);
        }
    }
    *h.finalize().as_bytes()
}

#[derive(Clone, Debug)]
struct StaticSlot {
    master_name: String,
    master_id: u32,
    param_base: u32,
    flags: u32,
    max_displacement_m: f32,
    has_surface: bool,
    evaluated_params: BTreeMap<String, ParamValue>,
}

/// Resident GPU runtime state for programmable custom materials.
pub(crate) struct CustomMaterials {
    pub enabled: bool,
    pub master_ids: BTreeMap<String, u32>,
    pub layouts: BTreeMap<String, ParamLayout>,
    pub buffer: w::Buffer,
    pub terrain_master_id: u32,
    #[cfg(test)]
    pub shader_fingerprint: [u8; 32],
    master_row_counts: BTreeMap<u32, u32>,
    /// Row and lane of each surface parameter of the masters that have any.
    surface_lanes: BTreeMap<u32, Vec<(u32, u32)>>,
    data: Vec<[f32; 4]>,
    cursor: u32,
    static_slots: BTreeMap<String, StaticSlot>,
    /// [`scene_flags`] of the masters that have any.
    scene_readers: BTreeMap<u32, u32>,
}

impl CustomMaterials {
    pub fn new(device: &w::Device, project: &world::Project) -> Self {
        let buffer = crate::gpu::empty(
            device,
            "custom material params",
            w::BufferUsages::UNIFORM | w::BufferUsages::COPY_DST,
            PARAM_BUFFER_BYTES,
        );
        let mut out = Self {
            enabled: false,
            master_ids: BTreeMap::new(),
            layouts: BTreeMap::new(),
            buffer,
            terrain_master_id: 0,
            #[cfg(test)]
            shader_fingerprint: [0u8; 32],
            master_row_counts: BTreeMap::new(),
            surface_lanes: BTreeMap::new(),
            data: vec![[0.0; 4]; MAX_MATERIAL_PARAMS_VEC4],
            cursor: 1,
            static_slots: BTreeMap::new(),
            scene_readers: Default::default(),
        };
        out.refresh(project);
        out
    }

    /// Refreshes master indices, parameter layouts, row counts, and terrain
    /// ground master ID from `project` while keeping the same 32 KiB GPU uniform buffer.
    pub fn refresh(&mut self, project: &world::Project) {
        self.enabled = has_programmable_materials(project);
        #[cfg(test)]
        {
            self.shader_fingerprint = shader_fingerprint(project);
        }
        self.master_ids = master_indices(project);
        self.layouts.clear();
        self.master_row_counts.clear();
        self.surface_lanes.clear();
        self.scene_readers.clear();
        for (id, &master_id) in &self.master_ids {
            if let Some(mat) = project.materials.get(id) {
                let layout = layout_params(&mat.params);
                self.master_row_counts.insert(master_id, layout.vec4_count);
                let lanes: Vec<_> = layout
                    .entries
                    .iter()
                    .filter(|e| e.kind == ParamKind::Surface)
                    .map(|e| (e.vec4_index, e.lane))
                    .collect();
                if !lanes.is_empty() {
                    self.surface_lanes.insert(master_id, lanes);
                }
                let reads = scene_flags(project, mat);
                if reads != 0 {
                    self.scene_readers.insert(master_id, reads);
                }
                self.layouts.insert(id.clone(), layout);
            }
        }
        self.terrain_master_id = 0;
        if self.enabled
            && let Some(surfaces) = &project.game.terrain().surfaces
            && let Some(resolved) = resolve(project, &surfaces.ground.material)
            && resolved.master.surface.is_some()
            && let Some(&mid) = self.master_ids.get(resolved.master_id)
        {
            self.terrain_master_id = mid;
        }
        self.static_slots.clear();
        self.cursor = 1;
    }

    /// Resets the per-frame parameter cursor to `1` (slot `0` is reserved for
    /// terrain), pre-allocates static slots for every programmable `MaterialAsset`
    /// and `MaterialInstance` (evaluated with `state.named_material_params`), and
    /// populates `data[0]` when `terrain.surfaces.ground` resolves to a programmable
    /// material.
    pub fn begin_frame(
        &mut self,
        project: &world::Project,
        state: &world::State,
        alpha: f32,
        materials: &crate::materials::Materials,
    ) {
        self.begin_frame_with(project, state, alpha, |surf_id| {
            materials.slot(surf_id).unwrap_or(UNBOUND_SURFACE_SLOT)
        });
    }

    /// Testable variant of [`begin_frame`] taking an explicit surface-slot resolver.
    pub fn begin_frame_with(
        &mut self,
        project: &world::Project,
        state: &world::State,
        alpha: f32,
        surface_slot: impl Fn(&str) -> u32,
    ) {
        self.cursor = 1;
        self.static_slots.clear();
        self.data[0] = [0.0; 4];
        self.terrain_master_id = 0;
        if !self.enabled {
            return;
        }
        // Clear working table so unused rows stay deterministic zeros.
        self.data.fill([0.0; 4]);

        let ids: Vec<&str> = project
            .materials
            .keys()
            .chain(project.material_instances.keys())
            .map(String::as_str)
            .collect();

        for id in ids {
            let Some(resolved) = resolve(project, id) else {
                continue;
            };
            if !resolved.is_programmable() {
                continue;
            }
            let Some(&master_id) = self.master_ids.get(resolved.master_id) else {
                continue;
            };
            let Some(layout) = self.layouts.get(resolved.master_id) else {
                continue;
            };
            let values = state.named_material_params(id, resolved.master, &resolved.params, alpha);
            let rows = pack_instance_params(layout, &values, &surface_slot);
            let param_base = if rows.is_empty() {
                0
            } else if (self.cursor as usize) + rows.len() <= MAX_MATERIAL_PARAMS_VEC4 {
                let base = self.cursor;
                self.data[base as usize..base as usize + rows.len()].copy_from_slice(&rows);
                self.cursor += rows.len() as u32;
                base
            } else {
                0
            };
            let flags = material_flags(&resolved) | self.scene_readers.get(&master_id).copied().unwrap_or(0);
            let max_displacement_m = resolved.max_displacement_m.unwrap_or(0.0).max(0.0);
            self.static_slots.insert(
                id.to_owned(),
                StaticSlot {
                    master_name: resolved.master_id.to_owned(),
                    master_id,
                    param_base,
                    flags,
                    max_displacement_m,
                    has_surface: resolved.master.surface.is_some(),
                    evaluated_params: values,
                },
            );
        }

        if let Some(surfaces) = &project.game.terrain().surfaces
            && let Some(slot) = self.static_slots.get(&surfaces.ground.material)
        {
            self.data[0] = [
                f32::from_bits(slot.master_id),
                f32::from_bits(slot.param_base),
                f32::from_bits(slot.flags),
                0.0,
            ];
            if slot.has_surface {
                self.terrain_master_id = slot.master_id;
            }
        }
    }

    /// Packs a fresh dynamic parameter slice for a per-actor `MaterialOverride.params`
    /// override when at least one overridden key matches `master_name`'s parameter layout.
    /// Returns `Some(param_base)` if a fresh slice was allocated, or `None` if no keys
    /// matched or the 2048-vec4 budget is full.
    pub fn alloc_override(
        &mut self,
        master_name: &str,
        base_values: &BTreeMap<String, ParamValue>,
        override_params: &BTreeMap<String, ParamValue>,
        surface_slot: impl Fn(&str) -> u32,
    ) -> Option<u32> {
        if !self.enabled || override_params.is_empty() {
            return None;
        }
        let layout = self.layouts.get(master_name)?;
        if layout.entries.is_empty() {
            return None;
        }
        let mut any_match = false;
        for slot in &layout.entries {
            if override_params.contains_key(&slot.name) {
                any_match = true;
                break;
            }
        }
        if !any_match {
            return None;
        }
        let mut merged = base_values.clone();
        for slot in &layout.entries {
            if let Some(val) = override_params.get(&slot.name) {
                merged.insert(slot.name.clone(), val.clone());
            }
        }
        let rows = pack_instance_params(layout, &merged, surface_slot);
        if (self.cursor as usize) + rows.len() > MAX_MATERIAL_PARAMS_VEC4 {
            return None;
        }
        let base = self.cursor;
        self.data[base as usize..base as usize + rows.len()].copy_from_slice(&rows);
        self.cursor += rows.len() as u32;
        Some(base)
    }

    /// Resolves `custom_mat = [master_id, param_base, flags, max_displacement_m.to_bits()]`
    /// for a piece bound to `mat_id`, reusing its pre-allocated static slot unless
    /// `override_params` overrides one of its named parameters.
    pub fn resolve_slot(
        &mut self,
        mat_id: &str,
        override_params: Option<&BTreeMap<String, ParamValue>>,
        surface_slot: impl Fn(&str) -> u32,
    ) -> Option<[u32; 4]> {
        if !self.enabled {
            return None;
        }
        let slot = self.static_slots.get(mat_id)?;
        let master_id = slot.master_id;
        let flags = slot.flags;
        let max_disp_bits = slot.max_displacement_m.to_bits();
        let mut param_base = slot.param_base;
        if let Some(ov) = override_params
            && !ov.is_empty()
        {
            let master_name = slot.master_name.clone();
            let base_values = slot.evaluated_params.clone();
            if let Some(dyn_base) =
                self.alloc_override(&master_name, &base_values, ov, surface_slot)
            {
                param_base = dyn_base;
            }
        }
        Some([master_id, param_base, flags, max_disp_bits])
    }

    /// Layers bound to the surface parameters of a resolved slot. The hooks sample them with
    /// `oe_sample`, so they are on screen wherever the piece is.
    pub fn surfaces(&self, master_id: u32, param_base: u32) -> impl Iterator<Item = u32> + '_ {
        self.surface_lanes
            .get(&master_id)
            .filter(|_| param_base != 0)
            .into_iter()
            .flatten()
            .filter_map(move |&(row, lane)| self.data.get((param_base + row) as usize).map(|r| r[lane as usize].to_bits()))
            .filter(|&slot| slot < UNBOUND_SURFACE_SLOT)
    }

    /// Deterministic hash of the packed `[f32; 4]` parameter slice for
    /// `(master_id, param_base)`. Used by shadow cache stamping so changing
    /// WPO or custom-mask parameters invalidates cached shadow tiles/cascades.
    pub fn slot_hash(&self, master_id: u32, param_base: u32) -> u64 {
        let rows = self.master_row_counts.get(&master_id).copied().unwrap_or(0) as usize;
        let base = param_base as usize;
        if rows == 0 || base == 0 || base >= self.data.len() {
            return u64::from(master_id);
        }
        let end = (base + rows).min(self.data.len());
        let mut h: u64 = 0xcbf29ce484222325 ^ u64::from(master_id);
        for row in &self.data[base..end] {
            for f in row {
                h ^= u64::from(f.to_bits());
                h = h.wrapping_mul(0x100000001b3);
            }
        }
        h
    }

    /// Uploads the staged 32 KiB uniform parameter table to the GPU when enabled.
    pub fn upload(&self, queue: &w::Queue) {
        if !self.enabled {
            return;
        }
        queue.write_buffer(&self.buffer, 0, bytemuck::cast_slice(&self.data));
    }

    #[cfg(test)]
    pub fn data(&self) -> &[[f32; 4]] {
        &self.data
    }

    #[cfg(test)]
    pub fn cursor(&self) -> u32 {
        self.cursor
    }
}
