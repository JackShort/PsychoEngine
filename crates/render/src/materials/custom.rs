//! Phase 1 GPU programmable custom-material runtime:
//! - Deterministic 32 KiB uniform parameter buffer (`@group(0) @binding(16)`, 2048 `vec4f`s)
//! - Zero storage buffers consumed (`vis_resolve` stays at 6/8, 7/8 with `+rays`)
//! - Slot 0 reserved for the terrain ground custom-material header
//! - Per-frame static packing for `MaterialAsset` & `MaterialInstance` with 60 Hz
//!   `State::named_material_params` interpolation, plus dynamic per-actor `MaterialOverride.params`
//! - BLAKE3 shader fingerprint for zero-recompile hot-reload when only parameter values change.

use std::collections::{BTreeMap, BTreeSet};
use wgpu as w;
use world::materials::{
    BlendMode, MAX_MATERIAL_PARAMS_VEC4, ParamLayout, ParamValue, ResolvedMaterial,
    apply_custom_materials, has_programmable_materials, layout_params, master_indices,
    pack_instance_params, resolve,
};

/// Unbound surface slot sentinel matching `world::materials::shader::UNBOUND_SURFACE_SLOT`
/// and `art::material::MAX_LAYERS`.
pub(crate) const UNBOUND_SURFACE_SLOT: u32 = 248;

/// Byte size of the GPU `OEMaterialParamTable` uniform buffer (`2048 * 16 = 32,768 B < 49,152 B`).
pub(crate) const PARAM_BUFFER_BYTES: usize = MAX_MATERIAL_PARAMS_VEC4 * 16;

const CUSTOM_SEP: &str = "\0__OE_CUSTOM_MAT_SPLIT__\0";
const CUSTOM_TEMPLATE: &str = concat!(
    "/*OE_CUSTOM_MATERIAL_DECLS*/",
    "\0__OE_CUSTOM_MAT_SPLIT__\0",
    "/*OE_CUSTOM_MATERIAL_SURFACE*/",
    "\0__OE_CUSTOM_MAT_SPLIT__\0",
    "/*OE_CUSTOM_MATERIAL_MASK*/",
    "\0__OE_CUSTOM_MAT_SPLIT__\0",
    "/*OE_CUSTOM_SHADOW_MASK*/",
);

/// Packs custom material flags into `custom_mat.z` (and `oe_mat_params.data[0].z`):
/// - bit 0 (`1`): `two_sided`
/// - bit 1 (`2`): `has_mask` (`BlendMode::Masked`)
/// - bit 2 (`4`): `unlit`
/// - bit 3 (`8`): `translucent` (`BlendMode::Translucent`)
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
    flags
}

/// Computes a deterministic BLAKE3 digest of all shader-affecting custom material
/// declarations (`project.material_functions` + programmable `project.materials`
/// WGSL bodies and parameter layouts).
///
/// Editing ONLY `MaterialInstance` values or `MaterialAsset` numeric/color defaults
/// preserves the exact same fingerprint so live hot-reload uploads uniform bytes
/// without rebuilding any GPU pipelines.
pub(crate) fn shader_fingerprint(project: &world::Project) -> [u8; 32] {
    let mut h = blake3::Hasher::new();
    let enabled = has_programmable_materials(project);
    h.update(&[u8::from(enabled)]);
    if !enabled {
        return *h.finalize().as_bytes();
    }

    let indices = master_indices(project);
    h.update(&(project.material_functions.len() as u32).to_le_bytes());
    for (name, func) in &project.material_functions {
        h.update(b"fn:");
        h.update(&(name.len() as u32).to_le_bytes());
        h.update(name.as_bytes());
        h.update(&(func.params.len() as u32).to_le_bytes());
        for p in &func.params {
            h.update(&(p.name.len() as u32).to_le_bytes());
            h.update(p.name.as_bytes());
            h.update(p.ty.wgsl().as_bytes());
            h.update(b";");
        }
        h.update(func.returns.wgsl().as_bytes());
        h.update(&(func.body.len() as u32).to_le_bytes());
        h.update(func.body.as_bytes());
    }

    h.update(&(indices.len() as u32).to_le_bytes());
    for (id, &idx) in &indices {
        let Some(mat) = project.materials.get(id) else {
            continue;
        };
        h.update(b"mat:");
        h.update(&idx.to_le_bytes());
        h.update(&(id.len() as u32).to_le_bytes());
        h.update(id.as_bytes());
        let layout = layout_params(&mat.params);
        h.update(&layout.vec4_count.to_le_bytes());
        h.update(&(layout.entries.len() as u32).to_le_bytes());
        for slot in &layout.entries {
            h.update(&(slot.name.len() as u32).to_le_bytes());
            h.update(slot.name.as_bytes());
            let kind_tag = match slot.kind {
                world::materials::ParamKind::Scalar => 1u8,
                world::materials::ParamKind::Vec2 => 2,
                world::materials::ParamKind::Vec3 => 3,
                world::materials::ParamKind::Vec4 => 4,
                world::materials::ParamKind::Color => 5,
                world::materials::ParamKind::Surface => 6,
            };
            h.update(&[kind_tag]);
            h.update(&slot.vec4_index.to_le_bytes());
            h.update(&slot.lane.to_le_bytes());
        }
        h.update(&(mat.functions.len() as u32).to_le_bytes());
        for f in &mat.functions {
            h.update(&(f.len() as u32).to_le_bytes());
            h.update(f.as_bytes());
        }
        if let Some(s) = &mat.surface {
            h.update(&[1]);
            h.update(&(s.len() as u32).to_le_bytes());
            h.update(s.as_bytes());
        } else {
            h.update(&[0]);
        }
        if let Some(m) = &mat.mask {
            h.update(&[1]);
            h.update(&(m.len() as u32).to_le_bytes());
            h.update(m.as_bytes());
        } else {
            h.update(&[0]);
        }
    }

    *h.finalize().as_bytes()
}

/// Comment-aware WGSL identifier scanner matching `world::materials::shader::scan_ident_tokens`.
fn scan_ident_tokens(src: &str) -> BTreeSet<String> {
    let bytes = src.as_bytes();
    let n = bytes.len();
    let mut i = 0usize;
    let mut out = BTreeSet::new();
    let mut block_depth = 0usize;

    while i < n {
        if block_depth > 0 {
            if i + 1 < n && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                block_depth += 1;
                i += 2;
            } else if i + 1 < n && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                block_depth -= 1;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if i + 1 < n && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            i += 2;
            while i < n && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if i + 1 < n && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            block_depth = 1;
            i += 2;
            continue;
        }
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let start = i;
            i += 1;
            while i < n && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            if let Ok(tok) = std::str::from_utf8(&bytes[start..i]) {
                out.insert(tok.to_string());
            }
        } else {
            i += 1;
        }
    }
    out
}

/// Determines the exact static resource usage flags of `apply_custom_materials(project, ...)`:
/// `(any_surface, mask_uses_params, mask_uses_orm)`.
///
/// Auto-layout (`layout: None`) in wgpu only includes bindings statically referenced
/// by each entry point, so bind group builders must match these exact flags:
/// - Forward surface passes (`eval_surface_material`) read `@binding(16)` iff `any_surface`.
/// - Coverage / shadow cutout passes (`coverage_test`, `visual_cutout`) read `@binding(16)`
///   iff `mask_uses_params`, and read `materials_orm` (`@binding(11)`) iff `mask_uses_orm`.
fn analyze_binding_usage(project: &world::Project) -> (bool, bool, bool) {
    let mut any_surface = false;
    let mut mask_uses_params = false;
    let mut mask_uses_orm = false;

    for mat in project.materials.values() {
        if !mat.is_programmable() {
            continue;
        }
        if mat.surface.is_some() {
            any_surface = true;
        }
        if !mat.params.is_empty() {
            mask_uses_params = true;
        }
        if !mask_uses_orm
            && let Some(body) = mat.mask.as_deref().or(mat.surface.as_deref())
        {
            let mut visited = BTreeSet::new();
            let mut queue: Vec<String> = scan_ident_tokens(body).into_iter().collect();
            while let Some(tok) = queue.pop() {
                if tok == "oe_sample" || tok == "oe_triplanar" {
                    mask_uses_orm = true;
                    break;
                }
                if let Some(func) = project.material_functions.get(&tok)
                    && visited.insert(tok)
                {
                    queue.extend(scan_ident_tokens(&func.body));
                }
            }
        }
    }

    (any_surface, mask_uses_params, mask_uses_orm)
}

/// Owned, `Send + Sync` shader-linking snapshot for custom materials.
/// Stored on `Recipe` and `SurfacePrograms` so background compilation, ray-query
/// fallback, diagnostics, and feature admission can re-link `main.wgsl` cleanly
/// without cloning `world::Project`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CustomShaderSpec {
    pub enabled: bool,
    pub fingerprint: [u8; 32],
    pub any_surface: bool,
    pub mask_uses_params: bool,
    pub mask_uses_orm: bool,
    sections: Option<[String; 4]>,
}

impl Default for CustomShaderSpec {
    fn default() -> Self {
        let mut h = blake3::Hasher::new();
        h.update(&[0u8]);
        Self {
            enabled: false,
            fingerprint: *h.finalize().as_bytes(),
            any_surface: false,
            mask_uses_params: false,
            mask_uses_orm: false,
            sections: None,
        }
    }
}

impl CustomShaderSpec {
    pub fn from_project(project: &world::Project) -> Self {
        let enabled = has_programmable_materials(project);
        let fingerprint = shader_fingerprint(project);
        if !enabled {
            return Self {
                enabled: false,
                fingerprint,
                any_surface: false,
                mask_uses_params: false,
                mask_uses_orm: false,
                sections: None,
            };
        }
        let (any_surface, mask_uses_params, mask_uses_orm) = analyze_binding_usage(project);
        let applied = apply_custom_materials(project, CUSTOM_TEMPLATE);
        let mut parts = applied.split(CUSTOM_SEP);
        let sections = [
            parts.next().unwrap_or_default().to_owned(),
            parts.next().unwrap_or_default().to_owned(),
            parts.next().unwrap_or_default().to_owned(),
            parts.next().unwrap_or_default().to_owned(),
        ];
        Self {
            enabled: true,
            fingerprint,
            any_surface,
            mask_uses_params,
            mask_uses_orm,
            sections: Some(sections),
        }
    }

    /// Applies the precomputed custom-material WGSL injections to `main_wgsl`.
    /// Returns `main_wgsl` unchanged when `!self.enabled`.
    pub fn apply(&self, main_wgsl: String) -> String {
        let Some([decls, surface, mask, shadow_mask]) = &self.sections else {
            return main_wgsl;
        };
        main_wgsl
            .replace("/*OE_CUSTOM_MATERIAL_DECLS*/", decls)
            .replace("/*OE_CUSTOM_MATERIAL_SURFACE*/", surface)
            .replace("/*OE_CUSTOM_MATERIAL_MASK*/", mask)
            .replace("/*OE_CUSTOM_SHADOW_MASK*/", shadow_mask)
    }

    /// Whether forward surface passes (`surface`, `model_surface`, `deep_surface`,
    /// `living_surface`, `transparent`, `vis_resolve`) bind `@binding(16)`.
    pub fn surface_needs_params(&self) -> bool {
        self.enabled && self.any_surface
    }

    /// Whether coverage & shadow cutout passes (`coverage`, `id_coverage`,
    /// `visual_cutout`, diagnostic sight/wire/cost) bind `@binding(16)`.
    pub fn mask_needs_params(&self) -> bool {
        self.enabled && self.mask_uses_params
    }

    /// Whether coverage & shadow cutout passes read `materials_orm` (`@binding(11)`).
    pub fn mask_needs_orm(&self) -> bool {
        self.enabled && self.mask_uses_orm
    }
}

#[derive(Clone, Debug)]
struct StaticSlot {
    master_name: String,
    master_id: u32,
    param_base: u32,
    flags: u32,
    evaluated_params: BTreeMap<String, ParamValue>,
}

/// Resident GPU runtime state for programmable custom materials.
pub(crate) struct CustomMaterials {
    pub enabled: bool,
    pub master_ids: BTreeMap<String, u32>,
    pub layouts: BTreeMap<String, ParamLayout>,
    pub buffer: w::Buffer,
    pub shader_fingerprint: [u8; 32],
    data: Vec<[f32; 4]>,
    cursor: u32,
    static_slots: BTreeMap<String, StaticSlot>,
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
            shader_fingerprint: [0u8; 32],
            data: vec![[0.0; 4]; MAX_MATERIAL_PARAMS_VEC4],
            cursor: 1,
            static_slots: BTreeMap::new(),
        };
        out.refresh(project);
        out
    }

    /// Refreshes master indices, parameter layouts, and shader fingerprint from
    /// `project` while keeping the same 32 KiB GPU uniform buffer.
    /// Returns `true` if the shader fingerprint changed (requiring pipeline rebuild).
    pub fn refresh(&mut self, project: &world::Project) -> bool {
        let prev = self.shader_fingerprint;
        self.enabled = has_programmable_materials(project);
        self.shader_fingerprint = shader_fingerprint(project);
        self.master_ids = master_indices(project);
        self.layouts.clear();
        for (id, mat) in &project.materials {
            if mat.is_programmable() {
                self.layouts.insert(id.clone(), layout_params(&mat.params));
            }
        }
        self.static_slots.clear();
        self.cursor = 1;
        prev != self.shader_fingerprint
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
            let flags = material_flags(&resolved);
            self.static_slots.insert(
                id.to_owned(),
                StaticSlot {
                    master_name: resolved.master_id.to_owned(),
                    master_id,
                    param_base,
                    flags,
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

    /// Resolves `custom_mat = [master_id, param_base, flags, 0]` for a piece bound to
    /// `mat_id`, reusing its pre-allocated static slot unless `override_params` overrides
    /// one of its named parameters.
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
        Some([master_id, param_base, flags, 0])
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
