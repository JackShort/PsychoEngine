//! Phase 3 two-module split per-Master compiled render pipelines with BLAKE3
//! caching (bounded LRU), minimal pass specialization, lazy runtime upgrades,
//! parallel native compilation, async wasm32 `PipelineBatch` integration, and
//! compile-time + DXIL disk-cache telemetry.
//!
//! Opaque and masked `Program::Plain` custom Masters that stay solid use
//! only the lean lighting-free `custom_gbuf.wgsl` module. Animated actors
//! that may fade also prepare their transparent pass. Forward-only Masters
//! (translucent, `Program::Deep`/`Living`/`Hair`, terrain, or non-deferred
//! slab/lightmap/RTT fallback) compile `ForwardMasterPrograms` from
//! `main.wgsl` only when needed.

use super::{graphics, opaque};
use crate::custom_gbuf::CUSTOM_GBUF_FORMATS;
use crate::gpu::{
    CompileRecord, ForwardFeatures, forward_surface_timed, module_timed, raster_timed,
    viewmodel_blend_timed,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{Arc, Mutex, OnceLock},
};
use wgpu::{self as w, Device, RenderPipeline};
use world::materials::{
    BlendMode, CompiledMasterShader, MasterBindingUsage, compile_master_shader, master_indices,
    resolve,
};

/// Maximum cached compiled entries retained per LRU (`gbuf_lru` and
/// `forward_lru`) so undo/redo of a Master WGSL edit resolves as a 0 ms hit.
const LRU_CAPACITY: usize = 96;

/// Maps `opaque::Demand` to the exact 7-bit index (`0..128`) matching
/// `opaque::Demand::formats()`.
pub(super) fn signals_mask(s: opaque::Demand) -> usize {
    s.normals as usize
        | ((s.ids as usize) << 1)
        | ((s.material_ids as usize) << 2)
        | ((s.feedback as usize) << 3)
        | ((s.scatter as usize) << 4)
        | ((s.glossy as usize) << 5)
        | ((s.indirect as usize) << 6)
}

/// Environment key for lean lighting-free `custom_gbuf.wgsl` modules.
/// Explicitly EXCLUDES `ForwardFeatures`, `ray_queries`, `rtt`,
/// `signals.scatter`, `signals.indirect`, and `signals.normals` (unless
/// `normals` shifts an active `R32Uint` coverage output location).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct GbufEnvKey {
    pub detail: bool,
    pub feedback: bool,
    pub ids: bool,
    pub material_ids: bool,
    pub normals_offset: bool,
    pub has_pres_sim: bool,
    pub graph_digest: [u8; 32],
}

impl GbufEnvKey {
    fn gbuf_demand(&self) -> opaque::Demand {
        opaque::Demand {
            normals: self.normals_offset,
            ids: self.ids,
            material_ids: self.material_ids,
            presentation_sim: self.has_pres_sim,
            scatter: false,
            feedback: self.feedback,
            glossy: false,
            indirect: false,
            baked: false,
        }
    }

    pub fn cache_key(&self, master_fingerprint: [u8; 32]) -> [u8; 32] {
        let mut h = blake3::Hasher::new();
        h.update(b"oe-master-gbuf-v3");
        h.update(&master_fingerprint);
        let bits: u8 = u8::from(self.detail)
            | (u8::from(self.feedback) << 1)
            | (u8::from(self.ids) << 2)
            | (u8::from(self.material_ids) << 3)
            | (u8::from(self.normals_offset) << 4)
            | (u8::from(self.has_pres_sim) << 5);
        h.update(&[bits]);
        h.update(&self.graph_digest);
        *h.finalize().as_bytes()
    }
}

/// Every render-environment parameter baked into `main.wgsl` and its forward
/// pipelines. Changing any field produces a distinct BLAKE3 cache key for
/// `ForwardMasterPrograms`, while `GbufMasterPrograms` remains invariant under
/// `ForwardFeatures`, `ray_queries`, `rtt`, `scatter`, and `indirect`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct ForwardEnvKey {
    pub signals: opaque::Demand,
    pub forward: ForwardFeatures,
    pub detail: bool,
    pub rtt: bool,
    pub ray_queries: bool,
    pub graph_digest: [u8; 32],
    /// Whether materials may draw their geometry once, with notes. See notes.rs.
    /// It decides what is compiled, and changes no program, so no key has it.
    pub notes: bool,
}

impl ForwardEnvKey {
    pub fn new(
        signals: opaque::Demand,
        forward: ForwardFeatures,
        detail: bool,
        rtt: bool,
        ray_queries: bool,
        graph_digest: [u8; 32],
    ) -> Self {
        Self {
            signals,
            forward,
            detail,
            rtt,
            ray_queries,
            graph_digest,
            notes: false,
        }
    }
    /// `served` says whether the device can. The IDs that a scene asks for come from the depth
    /// pass that draws everything, so with them nothing takes notes.
    pub fn with_notes(mut self, served: bool) -> Self {
        self.notes = served && !self.signals.ids && !self.signals.material_ids;
        self
    }

    pub fn gbuf_key(&self) -> GbufEnvKey {
        let s = &self.signals;
        GbufEnvKey {
            detail: self.detail,
            feedback: s.feedback,
            ids: s.ids,
            material_ids: s.material_ids,
            normals_offset: s.normals && (s.ids || s.material_ids || s.feedback),
            has_pres_sim: s.presentation_sim,
            graph_digest: self.graph_digest,
        }
    }

    pub fn signals_mask(&self) -> usize {
        signals_mask(self.signals)
    }

    fn feed_blake3(&self, h: &mut blake3::Hasher) {
        let s = &self.signals;
        let signal_bits: u16 = u16::from(s.normals)
            | (u16::from(s.ids) << 1)
            | (u16::from(s.material_ids) << 2)
            | (u16::from(s.presentation_sim) << 3)
            | (u16::from(s.scatter) << 4)
            | (u16::from(s.feedback) << 5)
            | (u16::from(s.indirect) << 6)
            | (u16::from(s.glossy) << 7)
            | (u16::from(s.baked) << 8);
        let env_bits: u8 = u8::from(self.detail)
            | (u8::from(self.rtt) << 1)
            | (u8::from(self.ray_queries) << 2);
        h.update(&signal_bits.to_le_bytes());
        h.update(&self.forward.raw_mask().to_le_bytes());
        h.update(&[env_bits]);
        h.update(&self.graph_digest);
    }

    pub fn cache_key(&self, master_fingerprint: [u8; 32]) -> [u8; 32] {
        let mut h = blake3::Hasher::new();
        h.update(b"oe-master-pipeline-v2");
        h.update(&master_fingerprint);
        self.feed_blake3(&mut h);
        *h.finalize().as_bytes()
    }
}

/// Pipelines compiled from the lean `custom_gbuf.wgsl` module.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct GbufNeed {
    pub gbuf_model: bool,
    /// Draws the geometry once and fills the thin G-buffer from notes: see notes.rs.
    pub noted: bool,
    /// Gathers a layer that lies on surfaces.
    pub layer: bool,
    /// Gathers soft shadows.
    pub haze: bool,
    pub solid_coverage: bool,
    pub coverage_0: bool,
    pub coverage_1: bool,
    pub shadow_opaque: bool,
    pub shadow_cutout: bool,
}

impl GbufNeed {
    pub fn is_empty(&self) -> bool {
        !(self.gbuf_model
            || self.noted
            || self.layer
            || self.haze
            || self.solid_coverage
            || self.coverage_0
            || self.coverage_1
            || self.shadow_opaque
            || self.shadow_cutout)
    }

    pub fn union_with(&mut self, other: Self) {
        self.gbuf_model |= other.gbuf_model;
        self.noted |= other.noted;
        self.layer |= other.layer;
        self.haze |= other.haze;
        self.solid_coverage |= other.solid_coverage;
        self.coverage_0 |= other.coverage_0;
        self.coverage_1 |= other.coverage_1;
        self.shadow_opaque |= other.shadow_opaque;
        self.shadow_cutout |= other.shadow_cutout;
    }
}

/// Pipelines compiled from the full `main.wgsl` forward lighting module.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct ForwardNeed {
    pub solid: bool,
    pub deep: bool,
    pub living: bool,
    pub hair: bool,
    pub blend: bool,
    /// For translucent pieces that bring their light with them.
    pub blend_unlit: bool,
    pub viewmodel_blend: bool,
    pub terrain_scenery: bool,
}

impl ForwardNeed {
    pub fn is_empty(&self) -> bool {
        !(self.solid
            || self.deep
            || self.living
            || self.hair
            || self.blend
            || self.blend_unlit
            || self.viewmodel_blend
            || self.terrain_scenery)
    }

    pub fn union_with(&mut self, other: Self) {
        self.solid |= other.solid;
        self.deep |= other.deep;
        self.living |= other.living;
        self.hair |= other.hair;
        self.blend |= other.blend;
        self.blend_unlit |= other.blend_unlit;
        self.viewmodel_blend |= other.viewmodel_blend;
        self.terrain_scenery |= other.terrain_scenery;
    }
}

/// Combined minimal set of render pipelines required by a programmable Master.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct MasterNeed {
    pub gbuf: GbufNeed,
    pub forward: ForwardNeed,
}

/// Owned, `Send + Sync` per-Master compilation specification extracted from
/// `world::Project` so background startup threads and `PreparedLevel` can
/// compile custom pipelines without cloning `world::Project`.
#[derive(Clone, Debug)]
pub(super) struct MasterSpec {
    pub id: String,
    pub master_id: u32,
    pub blend: BlendMode,
    pub max_displacement_m: f32,
    pub in_viewmodel: bool,
    pub compiled: CompiledMasterShader,
    pub need: MasterNeed,
}

#[derive(Clone, Debug, Default)]
pub(super) struct CustomProjectPlan {
    pub masters: Vec<MasterSpec>,
}

/// Passes that a visual can require even when its material is authored opaque.
/// The same master can appear via instances with different lighting modes.
#[derive(Default)]
struct VisualUses {
    held: HashSet<String>,
    shade: HashSet<String>,
    fades: HashMap<String, ForwardNeed>,
}

#[derive(Clone, Copy, Default)]
struct VisualContext {
    driven: bool,
    animated: bool,
    held: bool,
    shade: bool,
    opacity: f32,
}

impl VisualUses {
    fn has_clip(v: &world::Visual) -> bool {
        v.clip.is_some() || v.parts.iter().any(Self::has_clip)
    }

    fn visit(&mut self, v: &world::Visual, mut ctx: VisualContext, project: &world::Project) {
        ctx.held |= v.viewmodel;
        ctx.shade |= v.shadow_only;
        ctx.animated |= ctx.driven && v.clip.is_some();
        ctx.opacity *= v.opacity;
        // A script can withdraw an animated actor by reducing its opacity.
        // Compile the exact same pass as ensure_drawn_custom_pipelines, in
        // parallel with the opening batch instead of at its first fade.
        let fades = !ctx.shade && (ctx.animated || ctx.opacity < 0.9999);
        if ctx.held || ctx.shade || fades {
            for id in v.material.iter().chain(v.materials.values()) {
                let Some(r) = resolve(project, id).filter(|r| r.is_programmable()) else { continue };
                if ctx.held {
                    self.held.insert(r.master_id.to_owned());
                }
                if ctx.shade {
                    self.shade.insert(r.master_id.to_owned());
                }
                if fades && !r.master.on_surface && r.blend != BlendMode::Translucent {
                    let pass = self.fades.entry(r.master_id.to_owned()).or_default();
                    if ctx.held {
                        pass.viewmodel_blend = true;
                    } else if r.unlit {
                        pass.blend_unlit = true;
                    } else {
                        pass.blend = true;
                    }
                }
            }
        }
        for child in &v.parts {
            self.visit(child, ctx, project);
        }
    }
}

impl CustomProjectPlan {
    pub fn has_deferred(&self) -> bool {
        self.masters.iter().any(|m| m.need.gbuf.gbuf_model)
    }

    pub fn from_project(project: &world::Project) -> Result<Self, String> {
        let indices = master_indices(project);
        if indices.is_empty() {
            return Ok(Self::default());
        }

        let terrain_master: Option<String> = project
            .game
            .terrain()
            .surfaces
            .as_ref()
            .and_then(|s| resolve(project, &s.ground.material))
            .filter(|r| r.master.surface.is_some())
            .map(|r| r.master_id.to_owned());

        let mut uses = VisualUses::default();
        for entity in &project.scene.entities {
            if let Some(v) = &entity.components.visual {
                let driven = entity.components.driver.is_some();
                let ctx = VisualContext {
                    driven,
                    animated: driven && VisualUses::has_clip(v),
                    opacity: 1.,
                    ..Default::default()
                };
                uses.visit(v, ctx, project);
            }
        }

        let mut masters = Vec::with_capacity(indices.len());
        for (id, master_id) in indices {
            let Some(mat) = project.materials.get(&id) else {
                continue;
            };
            let compiled = compile_master_shader(project, &id)?;
            let mut any_opaque = false;
            let mut any_masked = false;
            let mut any_translucent = false;
            let mut any_lit_blend = false;
            let mut any_unlit_blend = false;
            let mut any_plain_deferred = false;
            let mut any_plain_forward = false;
            let mut any_deep = false;
            let mut any_living = false;
            let mut any_hair = false;

            let mut note_variant = |blend: BlendMode, shading: Option<world::shading::Shading>, unlit: bool| {
                match blend {
                    BlendMode::Opaque => any_opaque = true,
                    BlendMode::Masked => any_masked = true,
                    BlendMode::Translucent => {
                        any_translucent = true;
                        any_unlit_blend |= unlit;
                        any_lit_blend |= !unlit;
                        return;
                    }
                }
                if let Some(s) = shading {
                    match crate::visual::Program::of(s.family as usize, false, false) {
                        crate::visual::Program::Deep => any_deep = true,
                        crate::visual::Program::Living => any_living = true,
                        crate::visual::Program::Hair => any_hair = true,
                        crate::visual::Program::Plain | crate::visual::Program::Coat => {
                            let non_deferred = crate::visual::has_non_deferred_slab(s)
                                || (s.family == world::shading::Family::Glass && s.weight > 0.0);
                            if non_deferred {
                                any_plain_forward = true;
                            } else {
                                any_plain_deferred = true;
                            }
                        }
                    }
                } else {
                    any_plain_deferred = true;
                }
            };

            note_variant(mat.blend, mat.shading, mat.unlit);
            for inst in project.material_instances.values() {
                if inst.parent != id {
                    continue;
                }
                note_variant(
                    inst.blend.unwrap_or(mat.blend),
                    inst.shading.or(mat.shading),
                    inst.unlit.unwrap_or(mat.unlit),
                );
            }

            let any_terrain = terrain_master.as_deref() == Some(id.as_str());
            let in_vm = uses.held.contains(&id);
            let fade = uses.fades.get(&id).copied().unwrap_or_default();
            let any_opaque_or_masked = any_opaque || any_masked;
            let has_vertex = compiled.has_vertex;
            let has_surface = compiled.has_surface;

            let need = MasterNeed {
                gbuf: GbufNeed {
                    gbuf_model: any_plain_deferred,
                    noted: any_plain_deferred && any_opaque,
                    layer: mat.on_surface,
                    haze: any_translucent && (has_surface || compiled.has_mask) && uses.shade.contains(&id),
                    solid_coverage: has_vertex && any_opaque,
                    coverage_0: any_masked,
                    coverage_1: any_masked || has_vertex,
                    shadow_opaque: has_vertex && any_opaque,
                    shadow_cutout: any_masked || (has_vertex && (any_translucent || !fade.is_empty())),
                },
                forward: ForwardNeed {
                    solid: any_plain_forward,
                    deep: any_deep && any_opaque_or_masked,
                    living: any_living && any_opaque_or_masked,
                    hair: any_hair && any_opaque_or_masked,
                    blend: fade.blend || (any_lit_blend && !mat.on_surface),
                    blend_unlit: fade.blend_unlit || (any_unlit_blend && !mat.on_surface),
                    viewmodel_blend: fade.viewmodel_blend || (any_translucent && in_vm),
                    terrain_scenery: any_terrain && has_surface,
                },
            };

            masters.push(MasterSpec {
                id,
                master_id,
                blend: mat.blend,
                max_displacement_m: mat.max_displacement_m.unwrap_or(0.0).max(0.0),
                in_viewmodel: in_vm,
                compiled,
                need,
            });
        }
        masters.sort_by_key(|m| m.master_id);
        Ok(Self { masters })
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct MasterTelemetry {
    pub compile_ms: f64,
    pub dxil_hits: u64,
    pub dxil_misses: u64,
    pub dxil_compile_ms: f64,
}

impl MasterTelemetry {
    fn add_record(&mut self, rec: CompileRecord) {
        self.compile_ms += rec.elapsed_ms;
        self.dxil_hits = self.dxil_hits.saturating_add(rec.dxil.hits);
        self.dxil_misses = self.dxil_misses.saturating_add(rec.dxil.misses);
        self.dxil_compile_ms += rec.dxil.compile_ms;
    }

    fn merge(&mut self, other: Self) {
        self.compile_ms += other.compile_ms;
        self.dxil_hits = self.dxil_hits.saturating_add(other.dxil_hits);
        self.dxil_misses = self.dxil_misses.saturating_add(other.dxil_misses);
        self.dxil_compile_ms += other.dxil_compile_ms;
    }
}

/// Format-specific coverage pipelines for a `GbufMasterPrograms` entry,
/// indexed by `signals_mask` (`0..128`) so `gbuf_model` and shadow pipelines
/// never recompile when `signals.scatter` / `signals.indirect` change.
struct GbufCoverageVariant {
    solid_coverage: OnceLock<RenderPipeline>,
    coverage: [OnceLock<RenderPipeline>; 2],
}

impl GbufCoverageVariant {
    fn new() -> Self {
        Self {
            solid_coverage: OnceLock::new(),
            coverage: [OnceLock::new(), OnceLock::new()],
        }
    }

    fn count(&self) -> usize {
        usize::from(self.solid_coverage.get().is_some())
            + usize::from(self.coverage[0].get().is_some())
            + usize::from(self.coverage[1].get().is_some())
    }
}

/// Lean lighting-free shader module (`custom_gbuf.wgsl`) and thin G-buffer,
/// coverage, and shadow pipelines for one Master Material, keyed by
/// `BLAKE3("oe-master-gbuf-v3" || fp || gbuf_env)`.
pub(super) struct GbufMasterPrograms {
    #[allow(dead_code)]
    pub master_name: String,
    pub digest: [u8; 32],
    pub module: w::ShaderModule,
    /// The program before it was compiled, from which `noted` makes its own.
    #[cfg(not(target_arch = "wasm32"))]
    linked: String,
    gbuf_model: OnceLock<RenderPipeline>,
    /// Or why this material cannot, and draws the ordinary way.
    #[cfg(not(target_arch = "wasm32"))]
    noted: OnceLock<Result<crate::notes::Programs, String>>,
    layer: OnceLock<RenderPipeline>,
    haze: OnceLock<RenderPipeline>,
    shadow_opaque: [OnceLock<RenderPipeline>; 2],
    shadow_cutout: [OnceLock<RenderPipeline>; 2],
    coverage_variants: Box<[OnceLock<GbufCoverageVariant>; 128]>,
    telemetry: Mutex<MasterTelemetry>,
}

impl GbufMasterPrograms {
    pub fn gbuf_model(&self) -> Option<&RenderPipeline> {
        self.gbuf_model.get()
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn noted(&self) -> Option<&crate::notes::Programs> {
        self.noted.get().and_then(|p| p.as_ref().ok())
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn not_noted(&self) -> Option<&str> {
        self.noted.get().and_then(|p| p.as_ref().err()).map(String::as_str)
    }
    fn tried_noted(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        return self.noted.get().is_some();
        #[cfg(target_arch = "wasm32")]
        true
    }
    fn noted_count(&self) -> usize {
        #[cfg(not(target_arch = "wasm32"))]
        return self.noted().map_or(0, |_| 2);
        #[cfg(target_arch = "wasm32")]
        0
    }
    pub fn layer(&self) -> Option<&RenderPipeline> {
        self.layer.get()
    }
    pub fn haze(&self) -> Option<&RenderPipeline> {
        self.haze.get()
    }
    pub fn solid_coverage(&self, mask: usize) -> Option<&RenderPipeline> {
        self.coverage_variants[mask]
            .get()
            .and_then(|v| v.solid_coverage.get())
    }
    pub fn coverage(&self, mask: usize, idx: usize) -> Option<&RenderPipeline> {
        self.coverage_variants[mask]
            .get()
            .and_then(|v| v.coverage[idx].get())
    }
    pub fn shadow_opaque(&self, level: usize) -> Option<&RenderPipeline> {
        self.shadow_opaque[level].get()
    }
    pub fn shadow_cutout(&self, level: usize) -> Option<&RenderPipeline> {
        self.shadow_cutout[level].get()
    }

    pub fn pipeline_count(&self, mask: usize) -> usize {
        usize::from(self.gbuf_model.get().is_some())
            + self.noted_count()
            + usize::from(self.layer.get().is_some())
            + usize::from(self.haze.get().is_some())
            + usize::from(self.shadow_opaque[0].get().is_some())
            + usize::from(self.shadow_opaque[1].get().is_some())
            + usize::from(self.shadow_cutout[0].get().is_some())
            + usize::from(self.shadow_cutout[1].get().is_some())
            + self.coverage_variants[mask].get().map_or(0, GbufCoverageVariant::count)
    }

    pub fn current_need(&self, mask: usize) -> GbufNeed {
        GbufNeed {
            gbuf_model: self.gbuf_model.get().is_some(),
            noted: self.noted_count() > 0,
            layer: self.layer.get().is_some(),
            haze: self.haze.get().is_some(),
            solid_coverage: self.solid_coverage(mask).is_some(),
            coverage_0: self.coverage(mask, 0).is_some(),
            coverage_1: self.coverage(mask, 1).is_some(),
            shadow_opaque: self.shadow_opaque[0].get().is_some(),
            shadow_cutout: self.shadow_cutout[0].get().is_some(),
        }
    }

    pub fn missing(&self, need: GbufNeed, mask: usize) -> GbufNeed {
        GbufNeed {
            gbuf_model: need.gbuf_model && self.gbuf_model.get().is_none(),
            noted: need.noted && !self.tried_noted(),
            layer: need.layer && self.layer.get().is_none(),
            haze: need.haze && self.haze.get().is_none(),
            solid_coverage: need.solid_coverage && self.solid_coverage(mask).is_none(),
            coverage_0: need.coverage_0 && self.coverage(mask, 0).is_none(),
            coverage_1: need.coverage_1 && self.coverage(mask, 1).is_none(),
            shadow_opaque: need.shadow_opaque
                && (self.shadow_opaque[0].get().is_none() || self.shadow_opaque[1].get().is_none()),
            shadow_cutout: need.shadow_cutout
                && (self.shadow_cutout[0].get().is_none() || self.shadow_cutout[1].get().is_none()),
        }
    }

    pub fn telemetry(&self) -> MasterTelemetry {
        *self.telemetry.lock().unwrap()
    }

    fn install_built(&self, built: BuiltGbufPipelines) {
        if let Some(p) = built.gbuf_model {
            let _ = self.gbuf_model.set(p);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(p) = built.noted {
            let _ = self.noted.set(p);
        }
        if let Some(p) = built.layer {
            let _ = self.layer.set(p);
        }
        if let Some(p) = built.haze {
            let _ = self.haze.set(p);
        }
        if built.solid_coverage.is_some() || built.coverage_0.is_some() || built.coverage_1.is_some() {
            let var = self.coverage_variants[built.signals_mask].get_or_init(GbufCoverageVariant::new);
            if let Some(p) = built.solid_coverage {
                let _ = var.solid_coverage.set(p);
            }
            if let Some(p) = built.coverage_0 {
                let _ = var.coverage[0].set(p);
            }
            if let Some(p) = built.coverage_1 {
                let _ = var.coverage[1].set(p);
            }
        }
        if let Some([p0, p1]) = built.shadow_opaque {
            let _ = self.shadow_opaque[0].set(p0);
            let _ = self.shadow_opaque[1].set(p1);
        }
        if let Some([p0, p1]) = built.shadow_cutout {
            let _ = self.shadow_cutout[0].set(p0);
            let _ = self.shadow_cutout[1].set(p1);
        }
        self.telemetry.lock().unwrap().merge(built.telemetry);
    }
}

/// Full forward lighting shader module (`main.wgsl`) and forward-only
/// pipelines for one Master Material, keyed by
/// `BLAKE3("oe-master-pipeline-v2" || fp || fwd_env)`.
pub(super) struct ForwardMasterPrograms {
    #[allow(dead_code)]
    pub master_name: String,
    pub digest: [u8; 32],
    pub ray_queries: bool,
    pub module: w::ShaderModule,
    solid: OnceLock<RenderPipeline>,
    blend: OnceLock<RenderPipeline>,
    blend_unlit: OnceLock<RenderPipeline>,
    viewmodel_blend: OnceLock<RenderPipeline>,
    deep: OnceLock<RenderPipeline>,
    living: OnceLock<RenderPipeline>,
    hair: OnceLock<RenderPipeline>,
    terrain_scenery: OnceLock<RenderPipeline>,
    telemetry: Mutex<MasterTelemetry>,
}

impl ForwardMasterPrograms {
    pub fn solid(&self) -> Option<&RenderPipeline> {
        self.solid.get()
    }
    pub fn blend(&self, unlit: bool) -> Option<&RenderPipeline> {
        if unlit { self.blend_unlit.get() } else { self.blend.get() }
    }
    pub fn viewmodel_blend(&self) -> Option<&RenderPipeline> {
        self.viewmodel_blend.get()
    }
    pub fn deep(&self) -> Option<&RenderPipeline> {
        self.deep.get()
    }
    pub fn living(&self) -> Option<&RenderPipeline> {
        self.living.get()
    }
    pub fn hair(&self) -> Option<&RenderPipeline> {
        self.hair.get()
    }
    pub fn terrain_scenery(&self) -> Option<&RenderPipeline> {
        self.terrain_scenery.get()
    }

    pub fn pipeline_count(&self) -> usize {
        usize::from(self.solid.get().is_some())
            + usize::from(self.blend.get().is_some())
            + usize::from(self.blend_unlit.get().is_some())
            + usize::from(self.viewmodel_blend.get().is_some())
            + usize::from(self.deep.get().is_some())
            + usize::from(self.living.get().is_some())
            + usize::from(self.hair.get().is_some())
            + usize::from(self.terrain_scenery.get().is_some())
    }

    pub fn current_need(&self) -> ForwardNeed {
        ForwardNeed {
            solid: self.solid.get().is_some(),
            deep: self.deep.get().is_some(),
            living: self.living.get().is_some(),
            hair: self.hair.get().is_some(),
            blend: self.blend.get().is_some(),
            blend_unlit: self.blend_unlit.get().is_some(),
            viewmodel_blend: self.viewmodel_blend.get().is_some(),
            terrain_scenery: self.terrain_scenery.get().is_some(),
        }
    }

    pub fn missing(&self, need: ForwardNeed) -> ForwardNeed {
        ForwardNeed {
            solid: need.solid && self.solid.get().is_none(),
            deep: need.deep && self.deep.get().is_none(),
            living: need.living && self.living.get().is_none(),
            hair: need.hair && self.hair.get().is_none(),
            blend: need.blend && self.blend.get().is_none(),
            blend_unlit: need.blend_unlit && self.blend_unlit.get().is_none(),
            viewmodel_blend: need.viewmodel_blend && self.viewmodel_blend.get().is_none(),
            terrain_scenery: need.terrain_scenery && self.terrain_scenery.get().is_none(),
        }
    }

    pub fn telemetry(&self) -> MasterTelemetry {
        *self.telemetry.lock().unwrap()
    }

    fn install_built(&self, built: BuiltForwardPipelines) {
        if let Some(p) = built.solid {
            let _ = self.solid.set(p);
        }
        if let Some(p) = built.blend {
            let _ = self.blend.set(p);
        }
        if let Some(p) = built.blend_unlit {
            let _ = self.blend_unlit.set(p);
        }
        if let Some(p) = built.viewmodel_blend {
            let _ = self.viewmodel_blend.set(p);
        }
        if let Some(p) = built.deep {
            let _ = self.deep.set(p);
        }
        if let Some(p) = built.living {
            let _ = self.living.set(p);
        }
        if let Some(p) = built.hair {
            let _ = self.hair.set(p);
        }
        if let Some(p) = built.terrain_scenery {
            let _ = self.terrain_scenery.set(p);
        }
        self.telemetry.lock().unwrap().merge(built.telemetry);
    }
}

/// Active view of a programmable Master Material combining its optional lean
/// G-buffer programs (`custom_gbuf.wgsl`) and optional forward programs (`main.wgsl`).
pub(super) struct MasterPrograms {
    pub has_surface: bool,
    pub has_mask: bool,
    pub has_vertex: bool,
    pub bindings: MasterBindingUsage,
    pub signals_mask: usize,
    pub gbuf: Option<Arc<GbufMasterPrograms>>,
    pub forward: Option<Arc<ForwardMasterPrograms>>,
}

impl MasterPrograms {
    pub fn gbuf_model(&self) -> Option<&RenderPipeline> {
        self.gbuf.as_deref().and_then(GbufMasterPrograms::gbuf_model)
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn noted(&self) -> Option<&crate::notes::Programs> {
        self.gbuf.as_deref().and_then(GbufMasterPrograms::noted)
    }
    /// Whether it was tried to have this material take notes, in vain.
    pub fn cannot_note(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        return self.gbuf.as_deref().is_some_and(|g| g.not_noted().is_some());
        #[cfg(target_arch = "wasm32")]
        true
    }
    pub fn layer(&self) -> Option<&RenderPipeline> {
        self.gbuf.as_deref().and_then(GbufMasterPrograms::layer)
    }
    pub fn haze(&self) -> Option<&RenderPipeline> {
        self.gbuf.as_deref().and_then(GbufMasterPrograms::haze)
    }
    pub fn solid(&self) -> Option<&RenderPipeline> {
        self.forward.as_deref().and_then(ForwardMasterPrograms::solid)
    }
    pub fn solid_coverage(&self) -> Option<&RenderPipeline> {
        self.gbuf
            .as_ref()
            .and_then(|g| g.solid_coverage(self.signals_mask))
    }
    pub fn coverage(&self, idx: usize) -> Option<&RenderPipeline> {
        self.gbuf
            .as_ref()
            .and_then(|g| g.coverage(self.signals_mask, idx))
    }
    pub fn shadow_opaque(&self, level: usize) -> Option<&RenderPipeline> {
        self.gbuf.as_ref().and_then(|g| g.shadow_opaque(level))
    }
    pub fn shadow_cutout(&self, level: usize) -> Option<&RenderPipeline> {
        self.gbuf.as_ref().and_then(|g| g.shadow_cutout(level))
    }
    /// Of what stands in front of the scene. Pieces that bring their light with them have one of their own.
    pub fn blend(&self, unlit: bool) -> Option<&RenderPipeline> {
        self.forward.as_deref().and_then(|f| f.blend(unlit))
    }
    pub fn viewmodel_blend(&self) -> Option<&RenderPipeline> {
        self.forward
            .as_deref()
            .and_then(ForwardMasterPrograms::viewmodel_blend)
    }
    pub fn deep(&self) -> Option<&RenderPipeline> {
        self.forward.as_deref().and_then(ForwardMasterPrograms::deep)
    }
    pub fn living(&self) -> Option<&RenderPipeline> {
        self.forward.as_deref().and_then(ForwardMasterPrograms::living)
    }
    pub fn hair(&self) -> Option<&RenderPipeline> {
        self.forward.as_deref().and_then(ForwardMasterPrograms::hair)
    }
    pub fn terrain_scenery(&self) -> Option<&RenderPipeline> {
        self.forward
            .as_deref()
            .and_then(ForwardMasterPrograms::terrain_scenery)
    }
    pub fn ray_queries(&self) -> bool {
        self.forward.as_ref().is_some_and(|f| f.ray_queries)
    }

    pub fn gbuf_pipeline_count(&self) -> usize {
        self.gbuf
            .as_ref()
            .map_or(0, |g| g.pipeline_count(self.signals_mask))
    }

    pub fn forward_pipeline_count(&self) -> usize {
        self.forward
            .as_deref()
            .map_or(0, ForwardMasterPrograms::pipeline_count)
    }

    pub fn pipeline_count(&self) -> usize {
        self.gbuf_pipeline_count() + self.forward_pipeline_count()
    }

    pub fn path(&self) -> &'static str {
        match (self.gbuf_pipeline_count() > 0, self.forward_pipeline_count() > 0) {
            (true, false) => "deferred",
            (false, true) => "forward",
            (true, true) => "hybrid",
            (false, false) => "none",
        }
    }

    pub fn digest(&self) -> [u8; 32] {
        match (&self.gbuf, &self.forward) {
            (Some(g), None) => g.digest,
            (None, Some(f)) => f.digest,
            (Some(g), Some(f)) => {
                let mut h = blake3::Hasher::new();
                h.update(&g.digest);
                h.update(&f.digest);
                *h.finalize().as_bytes()
            }
            (None, None) => [0u8; 32],
        }
    }

    pub fn current_need(&self) -> MasterNeed {
        MasterNeed {
            gbuf: self
                .gbuf
                .as_ref()
                .map_or_default(|g| g.current_need(self.signals_mask)),
            forward: self
                .forward
                .as_deref()
                .map_or_default(ForwardMasterPrograms::current_need),
        }
    }

    pub fn telemetry(&self) -> MasterTelemetry {
        let mut tel = MasterTelemetry::default();
        if let Some(g) = &self.gbuf {
            tel.merge(g.telemetry());
        }
        if let Some(f) = &self.forward {
            tel.merge(f.telemetry());
        }
        tel
    }
}

/// Value container returned from two-pass `pipeline_batch::together_timed` /
/// `PipelineBatch` closures so Pass 1 stand-ins are never written to `OnceLock`.
struct BuiltGbufPipelines {
    signals_mask: usize,
    gbuf_model: Option<RenderPipeline>,
    #[cfg(not(target_arch = "wasm32"))]
    noted: Option<Result<crate::notes::Programs, String>>,
    layer: Option<RenderPipeline>,
    haze: Option<RenderPipeline>,
    solid_coverage: Option<RenderPipeline>,
    coverage_0: Option<RenderPipeline>,
    coverage_1: Option<RenderPipeline>,
    shadow_opaque: Option<[RenderPipeline; 2]>,
    shadow_cutout: Option<[RenderPipeline; 2]>,
    telemetry: MasterTelemetry,
}

struct BuiltForwardPipelines {
    solid: Option<RenderPipeline>,
    blend: Option<RenderPipeline>,
    blend_unlit: Option<RenderPipeline>,
    viewmodel_blend: Option<RenderPipeline>,
    deep: Option<RenderPipeline>,
    living: Option<RenderPipeline>,
    hair: Option<RenderPipeline>,
    terrain_scenery: Option<RenderPipeline>,
    telemetry: MasterTelemetry,
}

fn build_gbuf_pipelines(
    d: &Device,
    module: &w::ShaderModule,
    #[cfg_attr(target_arch = "wasm32", allow(unused_variables))] linked: &str,
    signals: opaque::Demand,
    need: GbufNeed,
) -> BuiltGbufPipelines {
    let attachments = signals.formats();
    let coverage_writes = signals.ids || signals.material_ids || signals.feedback;
    let mut telemetry = MasterTelemetry::default();

    let gbuf_model = need.gbuf_model.then(|| {
        let (p, rec) = raster_timed(
            d,
            module,
            "visual_surface",
            Some("custom_gbuf_surface"),
            &CUSTOM_GBUF_FORMATS,
            true,
        );
        telemetry.add_record(rec);
        p
    });
    #[cfg(not(target_arch = "wasm32"))]
    let noted = need.noted.then(|| {
        crate::notes::Programs::new(d, linked, signals.feedback).map(|(programs, records)| {
            records.into_iter().for_each(|rec| telemetry.add_record(rec));
            programs
        })
    });
    let layer = need.layer.then(|| {
        let (p, rec) = raster_timed(d, module, "visual", Some("custom_layer_model"), &crate::custom_gbuf::LAYER_FORMATS, true);
        telemetry.add_record(rec);
        p
    });
    let haze = need.haze.then(|| {
        let (p, rec) = raster_timed(d, module, "visual_haze", Some("custom_haze_model"), &[crate::gpu::HDR], false);
        telemetry.add_record(rec);
        p
    });
    let solid_coverage = need.solid_coverage.then(|| {
        let (vs, fs) = if coverage_writes {
            ("visual", "solid_coverage")
        } else {
            ("visual_depth", "solid_depth")
        };
        let (p, rec) = raster_timed(d, module, vs, Some(fs), attachments, true);
        telemetry.add_record(rec);
        p
    });
    let coverage_0 = need.coverage_0.then(|| {
        let (p, rec) = raster_timed(d, module, "visual", Some("coverage"), attachments, true);
        telemetry.add_record(rec);
        p
    });
    let coverage_1 = need.coverage_1.then(|| {
        let (p, rec) = raster_timed(d, module, "visual", Some("id_coverage"), attachments, true);
        telemetry.add_record(rec);
        p
    });
    let shadow_opaque = need.shadow_opaque.then(|| {
        let (p0, r0) = raster_timed(d, module, "visual_near", None, &[], true);
        let (p1, r1) = raster_timed(d, module, "visual_far", None, &[], true);
        telemetry.add_record(r0);
        telemetry.add_record(r1);
        [p0, p1]
    });
    let shadow_cutout = need.shadow_cutout.then(|| {
        let (p0, r0) = raster_timed(d, module, "visual_near", Some("visual_cutout"), &[], true);
        let (p1, r1) = raster_timed(d, module, "visual_far", Some("visual_cutout"), &[], true);
        telemetry.add_record(r0);
        telemetry.add_record(r1);
        [p0, p1]
    });

    BuiltGbufPipelines {
        signals_mask: signals_mask(signals),
        gbuf_model,
        #[cfg(not(target_arch = "wasm32"))]
        noted,
        layer,
        haze,
        solid_coverage,
        coverage_0,
        coverage_1,
        shadow_opaque,
        shadow_cutout,
        telemetry,
    }
}

fn build_forward_pipelines(
    d: &Device,
    module: &w::ShaderModule,
    env: &ForwardEnvKey,
    need: ForwardNeed,
) -> BuiltForwardPipelines {
    let attachments = env.signals.formats();
    let mut telemetry = MasterTelemetry::default();

    let solid = need.solid.then(|| {
        let (p, rec) =
            forward_surface_timed(d, module, env.signals.lit_vertex(), "model_surface", attachments, env.forward);
        telemetry.add_record(rec);
        p
    });
    let deep = need.deep.then(|| {
        let (p, rec) =
            forward_surface_timed(d, module, env.signals.lit_vertex(), "deep_surface", attachments, env.forward);
        telemetry.add_record(rec);
        p
    });
    let living = need.living.then(|| {
        let (p, rec) =
            forward_surface_timed(d, module, env.signals.lit_vertex(), "living_surface", attachments, env.forward);
        telemetry.add_record(rec);
        p
    });
    let hair = need.hair.then(|| {
        let (p, rec) =
            forward_surface_timed(d, module, env.signals.lit_vertex(), "hair_surface", attachments, env.forward);
        telemetry.add_record(rec);
        p
    });
    let mut see_through = |features| {
        let (p, rec) =
            forward_surface_timed(d, module, "visual", "transparent", &crate::render::opaque::VEILED, features);
        telemetry.add_record(rec);
        p
    };
    let blend = need.blend.then(|| see_through(env.forward));
    let blend_unlit = need.blend_unlit.then(|| see_through(env.forward.unlit()));
    let viewmodel_blend = need.viewmodel_blend.then(|| {
        let (p, rec) = viewmodel_blend_timed(d, module, attachments, env.forward);
        telemetry.add_record(rec);
        p
    });
    let terrain_scenery = need.terrain_scenery.then(|| {
        let (p, rec) =
            forward_surface_timed(d, module, "scenery", "surface", attachments, env.forward);
        telemetry.add_record(rec);
        p
    });

    BuiltForwardPipelines {
        solid,
        blend,
        blend_unlit,
        viewmodel_blend,
        deep,
        living,
        hair,
        terrain_scenery,
        telemetry,
    }
}

struct BuiltGbufMaster {
    digest: [u8; 32],
    master_name: String,
    module: w::ShaderModule,
    #[cfg(not(target_arch = "wasm32"))]
    linked: String,
    pipelines: BuiltGbufPipelines,
}

impl BuiltGbufMaster {
    fn into_arc(self) -> Arc<GbufMasterPrograms> {
        let progs = GbufMasterPrograms {
            master_name: self.master_name,
            digest: self.digest,
            module: self.module,
            #[cfg(not(target_arch = "wasm32"))]
            linked: self.linked,
            gbuf_model: OnceLock::new(),
            #[cfg(not(target_arch = "wasm32"))]
            noted: OnceLock::new(),
            layer: OnceLock::new(),
            haze: OnceLock::new(),
            shadow_opaque: [OnceLock::new(), OnceLock::new()],
            shadow_cutout: [OnceLock::new(), OnceLock::new()],
            coverage_variants: Box::new(std::array::from_fn(|_| OnceLock::new())),
            telemetry: Mutex::new(MasterTelemetry::default()),
        };
        progs.install_built(self.pipelines);
        Arc::new(progs)
    }
}

struct BuiltForwardMaster {
    digest: [u8; 32],
    master_name: String,
    ray_queries: bool,
    module: w::ShaderModule,
    pipelines: BuiltForwardPipelines,
}

impl BuiltForwardMaster {
    fn into_arc(self) -> Arc<ForwardMasterPrograms> {
        let progs = ForwardMasterPrograms {
            master_name: self.master_name,
            digest: self.digest,
            ray_queries: self.ray_queries,
            module: self.module,
            solid: OnceLock::new(),
            blend: OnceLock::new(),
            blend_unlit: OnceLock::new(),
            viewmodel_blend: OnceLock::new(),
            deep: OnceLock::new(),
            living: OnceLock::new(),
            hair: OnceLock::new(),
            terrain_scenery: OnceLock::new(),
            telemetry: Mutex::new(MasterTelemetry::default()),
        };
        progs.install_built(self.pipelines);
        Arc::new(progs)
    }
}

struct GbufMissTask {
    digest: [u8; 32],
    master_name: String,
    src: String,
    disable_deriv: bool,
    need: GbufNeed,
}

struct GbufUpgradeTask {
    digest: [u8; 32],
    existing: Arc<GbufMasterPrograms>,
    missing: GbufNeed,
}

struct ForwardMissTask {
    digest: [u8; 32],
    master_name: String,
    src: String,
    disable_deriv: bool,
    need: ForwardNeed,
}

struct ForwardUpgradeTask {
    digest: [u8; 32],
    existing: Arc<ForwardMasterPrograms>,
    missing: ForwardNeed,
}

pub(super) struct CompileBatchOutput {
    gbuf_masters: Vec<BuiltGbufMaster>,
    gbuf_upgrades: Vec<([u8; 32], BuiltGbufPipelines)>,
    fwd_masters: Vec<BuiltForwardMaster>,
    fwd_upgrades: Vec<([u8; 32], BuiltForwardPipelines)>,
}

fn compile_tasks(
    d: &Device,
    env: &ForwardEnvKey,
    gbuf_misses: &[GbufMissTask],
    gbuf_upgrades: &[GbufUpgradeTask],
    fwd_misses: &[ForwardMissTask],
    fwd_upgrades: &[ForwardUpgradeTask],
) -> CompileBatchOutput {
    let mut gbuf_masters = Vec::with_capacity(gbuf_misses.len());
    for task in gbuf_misses {
        let label = format!("custom gbuf {}", task.master_name);
        let linked = crate::gpu::shader_source::link_custom_gbuf(&task.src, task.disable_deriv);
        let (module, mod_rec) = module_timed(d, &label, linked.clone());
        let mut pipelines = build_gbuf_pipelines(d, &module, &linked, env.signals, task.need);
        pipelines.telemetry.add_record(mod_rec);
        gbuf_masters.push(BuiltGbufMaster {
            digest: task.digest,
            master_name: task.master_name.clone(),
            module,
            #[cfg(not(target_arch = "wasm32"))]
            linked,
            pipelines,
        });
    }

    let mut gbuf_up = Vec::with_capacity(gbuf_upgrades.len());
    for up in gbuf_upgrades {
        #[cfg(not(target_arch = "wasm32"))]
        let linked = up.existing.linked.as_str();
        #[cfg(target_arch = "wasm32")]
        let linked = "";
        let built = build_gbuf_pipelines(d, &up.existing.module, linked, env.signals, up.missing);
        gbuf_up.push((up.digest, built));
    }

    let mut fwd_masters = Vec::with_capacity(fwd_misses.len());
    for task in fwd_misses {
        let label = format!("custom material {}", task.master_name);
        #[cfg(not(target_arch = "wasm32"))]
        let (module, ray_queries, pipelines) = crate::ray_query::custom_module_and_build(
            d,
            &label,
            &task.src,
            env.ray_queries,
            task.disable_deriv,
            |module, mod_rec, rq| {
                let mut built = build_forward_pipelines(d, module, env, task.need);
                built.telemetry.add_record(mod_rec);
                (module.clone(), rq, built)
            },
        );
        #[cfg(target_arch = "wasm32")]
        let (module, ray_queries, pipelines) = {
            let linked = crate::gpu::shader_source::link_custom(&task.src, true, task.disable_deriv);
            let (module, mod_rec) = module_timed(d, &label, linked);
            let mut built = build_forward_pipelines(d, &module, env, task.need);
            built.telemetry.add_record(mod_rec);
            (module, false, built)
        };
        fwd_masters.push(BuiltForwardMaster {
            digest: task.digest,
            master_name: task.master_name.clone(),
            ray_queries,
            module,
            pipelines,
        });
    }

    let mut fwd_up = Vec::with_capacity(fwd_upgrades.len());
    for up in fwd_upgrades {
        let built = build_forward_pipelines(d, &up.existing.module, env, up.missing);
        fwd_up.push((up.digest, built));
    }

    CompileBatchOutput {
        gbuf_masters,
        gbuf_upgrades: gbuf_up,
        fwd_masters,
        fwd_upgrades: fwd_up,
    }
}

pub(super) struct ActiveMaster {
    pub id: String,
    pub master_id: u32,
    pub blend: BlendMode,
    pub max_displacement_m: f32,
    pub in_viewmodel: bool,
    pub cache_hit: bool,
    pub compiled: CompiledMasterShader,
    pub programs: MasterPrograms,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct CustomReconcileOutcome {
    pub compiled: u64,
    pub cached: u64,
    pub compile_ms: f64,
    pub active_changed: bool,
}

pub(super) struct CustomPipelineCache {
    env: ForwardEnvKey,
    gbuf_lru: HashMap<[u8; 32], (Arc<GbufMasterPrograms>, u64)>,
    forward_lru: HashMap<[u8; 32], (Arc<ForwardMasterPrograms>, u64)>,
    use_clock: u64,
    active: BTreeMap<u32, ActiveMaster>,
    generation: u64,
    cache_hits: u64,
    cache_misses: u64,
    total_compile_ms: f64,
    last_reconcile_wall_ms: f64,
}

pub(super) struct PreparedReconcile {
    env: ForwardEnvKey,
    plan: CustomProjectPlan,
    gbuf_digests: Vec<Option<[u8; 32]>>,
    fwd_digests: Vec<Option<[u8; 32]>>,
    gbuf_misses: Vec<GbufMissTask>,
    gbuf_upgrades: Vec<GbufUpgradeTask>,
    fwd_misses: Vec<ForwardMissTask>,
    fwd_upgrades: Vec<ForwardUpgradeTask>,
    compiled_gbuf: HashSet<[u8; 32]>,
    compiled_fwd: HashSet<[u8; 32]>,
}

impl PreparedReconcile {
    fn has_work(&self) -> bool {
        !(self.gbuf_misses.is_empty()
            && self.gbuf_upgrades.is_empty()
            && self.fwd_misses.is_empty()
            && self.fwd_upgrades.is_empty())
    }
    pub fn compile(&self, d: &Device) -> CompileBatchOutput {
        compile_tasks(d, &self.env, &self.gbuf_misses, &self.gbuf_upgrades, &self.fwd_misses, &self.fwd_upgrades)
    }
}

impl CustomPipelineCache {
    pub fn new(
        d: &Device,
        graph: Option<&world::graphics::Graph>,
        env: ForwardEnvKey,
        plan: CustomProjectPlan,
    ) -> Self {
        let mut cache = Self {
            env,
            gbuf_lru: HashMap::new(),
            forward_lru: HashMap::new(),
            use_clock: 0,
            active: BTreeMap::new(),
            generation: 0,
            cache_hits: 0,
            cache_misses: 0,
            total_compile_ms: 0.0,
            last_reconcile_wall_ms: 0.0,
        };
        cache.reconcile_sync(d, graph, env, plan);
        cache
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn get(&self, master_id: u32) -> Option<&ActiveMaster> {
        self.active.get(&master_id)
    }

    pub fn active_iter(&self) -> impl Iterator<Item = (u32, &ActiveMaster)> {
        self.active.iter().map(|(&id, m)| (id, m))
    }

    pub fn is_empty(&self) -> bool {
        self.active.is_empty()
    }
    /// Whether materials may draw their geometry once.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn takes_notes(&self) -> bool {
        self.env.notes
    }

    pub fn deferred_opaque_masters(&self) -> usize {
        self.active
            .values()
            .filter(|m| m.programs.gbuf_model().is_some() || m.programs.current_need().gbuf.noted)
            .count()
    }

    fn prepare_reconcile(
        &self,
        graph: Option<&world::graphics::Graph>,
        env: ForwardEnvKey,
        plan: CustomProjectPlan,
    ) -> PreparedReconcile {
        let gbuf_env = env.gbuf_key();
        let mask = env.signals_mask();
        let mut plan = plan;
        for spec in &mut plan.masters {
            let need = &mut spec.need.gbuf;
            need.noted &= env.notes;
            // Pieces with holes, held viewmodels and the pictures of other cameras
            // still take the ordinary way. Anything else that does asks for it once it is drawn.
            if need.noted && !need.coverage_0 && !env.rtt && !spec.in_viewmodel {
                need.gbuf_model = false;
            }
        }

        let mut gbuf_digests = Vec::with_capacity(plan.masters.len());
        let mut fwd_digests = Vec::with_capacity(plan.masters.len());
        let mut gbuf_miss_idx: HashMap<[u8; 32], usize> = HashMap::new();
        let mut gbuf_up_idx: HashMap<[u8; 32], usize> = HashMap::new();
        let mut fwd_miss_idx: HashMap<[u8; 32], usize> = HashMap::new();
        let mut fwd_up_idx: HashMap<[u8; 32], usize> = HashMap::new();

        let mut gbuf_misses: Vec<GbufMissTask> = Vec::new();
        let mut gbuf_upgrades: Vec<GbufUpgradeTask> = Vec::new();
        let mut fwd_misses: Vec<ForwardMissTask> = Vec::new();
        let mut fwd_upgrades: Vec<ForwardUpgradeTask> = Vec::new();
        let mut compiled_gbuf: HashSet<[u8; 32]> = HashSet::new();
        let mut compiled_fwd: HashSet<[u8; 32]> = HashSet::new();

        let mut base_gbuf: Option<String> = None;
        let mut base_main: Option<String> = None;

        for spec in &plan.masters {
            let disable_deriv = spec.compiled.has_surface || spec.compiled.has_mask;

            // 1. Lean G-buffer / coverage / shadow module (`custom_gbuf.wgsl`)
            if spec.need.gbuf.is_empty() {
                gbuf_digests.push(None);
            } else {
                let gd = gbuf_env.cache_key(spec.compiled.fingerprint);
                gbuf_digests.push(Some(gd));
                if let Some((existing, _)) = self.gbuf_lru.get(&gd) {
                    let missing = existing.missing(spec.need.gbuf, mask);
                    if !missing.is_empty() {
                        compiled_gbuf.insert(gd);
                        if let Some(&idx) = gbuf_up_idx.get(&gd) {
                            gbuf_upgrades[idx].missing.union_with(missing);
                        } else {
                            gbuf_up_idx.insert(gd, gbuf_upgrades.len());
                            gbuf_upgrades.push(GbufUpgradeTask {
                                digest: gd,
                                existing: existing.clone(),
                                missing,
                            });
                        }
                    }
                } else {
                    compiled_gbuf.insert(gd);
                    if let Some(&idx) = gbuf_miss_idx.get(&gd) {
                        gbuf_misses[idx].need.union_with(spec.need.gbuf);
                    } else {
                        let host = base_gbuf.get_or_insert_with(|| {
                            gbuf_env.gbuf_demand().link(graphics::custom_gbuf(
                                graph,
                                gbuf_env.detail,
                                gbuf_env.feedback,
                            ))
                        });
                        let src = spec.compiled.apply_to_main(host);
                        gbuf_miss_idx.insert(gd, gbuf_misses.len());
                        gbuf_misses.push(GbufMissTask {
                            digest: gd,
                            master_name: spec.id.clone(),
                            src,
                            disable_deriv,
                            need: spec.need.gbuf,
                        });
                    }
                }
            }

            // 2. Full forward lighting module (`main.wgsl`) — ONLY if needed!
            if spec.need.forward.is_empty() {
                fwd_digests.push(None);
            } else {
                let fd = env.cache_key(spec.compiled.fingerprint);
                fwd_digests.push(Some(fd));
                if let Some((existing, _)) = self.forward_lru.get(&fd) {
                    let missing = existing.missing(spec.need.forward);
                    if !missing.is_empty() {
                        compiled_fwd.insert(fd);
                        if let Some(&idx) = fwd_up_idx.get(&fd) {
                            fwd_upgrades[idx].missing.union_with(missing);
                        } else {
                            fwd_up_idx.insert(fd, fwd_upgrades.len());
                            fwd_upgrades.push(ForwardUpgradeTask {
                                digest: fd,
                                existing: existing.clone(),
                                missing,
                            });
                        }
                    }
                } else {
                    compiled_fwd.insert(fd);
                    if let Some(&idx) = fwd_miss_idx.get(&fd) {
                        fwd_misses[idx].need.union_with(spec.need.forward);
                    } else {
                        let main = base_main.get_or_insert_with(|| {
                            env.signals.link(graphics::forward(
                                graph,
                                env.detail,
                                env.signals.feedback,
                                env.rtt,
                            ))
                        });
                        let src = spec.compiled.apply_to_main(main);
                        fwd_miss_idx.insert(fd, fwd_misses.len());
                        fwd_misses.push(ForwardMissTask {
                            digest: fd,
                            master_name: spec.id.clone(),
                            src,
                            disable_deriv,
                            need: spec.need.forward,
                        });
                    }
                }
            }
        }

        PreparedReconcile {
            env,
            plan,
            gbuf_digests,
            fwd_digests,
            gbuf_misses,
            gbuf_upgrades,
            fwd_misses,
            fwd_upgrades,
            compiled_gbuf,
            compiled_fwd,
        }
    }

    /// Hold compiled Masters for the next reconcile, which then finds them.
    /// Returns the longest compile time.
    pub fn keep(&mut self, out: CompileBatchOutput) -> f64 {
        let mut max_master_ms = 0.0_f64;
        for bm in out.gbuf_masters {
            let digest = bm.digest;
            let arc = bm.into_arc();
            max_master_ms = max_master_ms.max(arc.telemetry().compile_ms);
            self.use_clock = self.use_clock.saturating_add(1);
            self.gbuf_lru.insert(digest, (arc, self.use_clock));
        }
        for (digest, built) in out.gbuf_upgrades {
            max_master_ms = max_master_ms.max(built.telemetry.compile_ms);
            if let Some((existing, stamp)) = self.gbuf_lru.get_mut(&digest) {
                existing.install_built(built);
                self.use_clock = self.use_clock.saturating_add(1);
                *stamp = self.use_clock;
            }
        }
        for bm in out.fwd_masters {
            let digest = bm.digest;
            let arc = bm.into_arc();
            max_master_ms = max_master_ms.max(arc.telemetry().compile_ms);
            self.use_clock = self.use_clock.saturating_add(1);
            self.forward_lru.insert(digest, (arc, self.use_clock));
        }
        for (digest, built) in out.fwd_upgrades {
            max_master_ms = max_master_ms.max(built.telemetry.compile_ms);
            if let Some((existing, stamp)) = self.forward_lru.get_mut(&digest) {
                existing.install_built(built);
                self.use_clock = self.use_clock.saturating_add(1);
                *stamp = self.use_clock;
            }
        }
        max_master_ms
    }

    fn finish_reconcile(
        &mut self,
        prep: PreparedReconcile,
        out: CompileBatchOutput,
        wall_ms: f64,
    ) -> CustomReconcileOutcome {
        self.env = prep.env;
        let mask = prep.env.signals_mask();
        let had_compile = !(out.gbuf_masters.is_empty()
            && out.gbuf_upgrades.is_empty()
            && out.fwd_masters.is_empty()
            && out.fwd_upgrades.is_empty());

        let max_master_ms = self.keep(out);

        let effective_wall_ms = if !had_compile {
            0.0
        } else if wall_ms < 0.5 && max_master_ms > 1.0 {
            max_master_ms
        } else {
            wall_ms
        };

        let mut compiled_count = 0u64;
        let mut cached_count = 0u64;
        let mut next_active: BTreeMap<u32, ActiveMaster> = BTreeMap::new();
        let mut active_gbuf: HashSet<[u8; 32]> = HashSet::new();
        let mut active_fwd: HashSet<[u8; 32]> = HashSet::new();

        for ((spec, gd_opt), fd_opt) in prep
            .plan
            .masters
            .into_iter()
            .zip(prep.gbuf_digests)
            .zip(prep.fwd_digests)
        {
            let mut gbuf_arc = None;
            let mut did_compile = false;
            if let Some(gd) = gd_opt {
                if let Some((progs, stamp)) = self.gbuf_lru.get_mut(&gd) {
                    self.use_clock = self.use_clock.saturating_add(1);
                    *stamp = self.use_clock;
                    gbuf_arc = Some(progs.clone());
                    active_gbuf.insert(gd);
                    if prep.compiled_gbuf.contains(&gd) {
                        did_compile = true;
                    }
                }
            }
            let mut fwd_arc = None;
            if let Some(fd) = fd_opt {
                if let Some((progs, stamp)) = self.forward_lru.get_mut(&fd) {
                    self.use_clock = self.use_clock.saturating_add(1);
                    *stamp = self.use_clock;
                    fwd_arc = Some(progs.clone());
                    active_fwd.insert(fd);
                    if prep.compiled_fwd.contains(&fd) {
                        did_compile = true;
                    }
                }
            }
            let cache_hit = !did_compile;
            if cache_hit {
                cached_count += 1;
            } else {
                compiled_count += 1;
            }
            let programs = MasterPrograms {
                has_surface: spec.compiled.has_surface,
                has_mask: spec.compiled.has_mask,
                has_vertex: spec.compiled.has_vertex,
                bindings: spec.compiled.bindings,
                signals_mask: mask,
                gbuf: gbuf_arc,
                forward: fwd_arc,
            };
            next_active.insert(
                spec.master_id,
                ActiveMaster {
                    id: spec.id,
                    master_id: spec.master_id,
                    blend: spec.blend,
                    max_displacement_m: spec.max_displacement_m,
                    in_viewmodel: spec.in_viewmodel,
                    cache_hit,
                    compiled: spec.compiled,
                    programs,
                },
            );
        }

        let active_changed = had_compile
            || next_active.len() != self.active.len()
            || next_active.iter().any(|(id, next)| {
                self.active.get(id).is_none_or(|prev| {
                    prev.programs.digest() != next.programs.digest()
                        || prev.programs.signals_mask != next.programs.signals_mask
                        || prev.programs.pipeline_count() != next.programs.pipeline_count()
                })
            });

        self.active = next_active;
        if active_changed {
            self.generation = self.generation.saturating_add(1);
        }
        Self::evict_lru(&mut self.gbuf_lru, &active_gbuf);
        Self::evict_lru(&mut self.forward_lru, &active_fwd);

        self.cache_hits = self.cache_hits.saturating_add(cached_count);
        self.cache_misses = self.cache_misses.saturating_add(compiled_count);
        self.last_reconcile_wall_ms = effective_wall_ms;
        self.total_compile_ms += effective_wall_ms;

        CustomReconcileOutcome {
            compiled: compiled_count,
            cached: cached_count,
            compile_ms: effective_wall_ms,
            active_changed,
        }
    }

    fn evict_lru<T>(lru: &mut HashMap<[u8; 32], (Arc<T>, u64)>, pinned: &HashSet<[u8; 32]>) {
        while lru.len() > LRU_CAPACITY {
            let victim = lru
                .iter()
                .filter(|(k, _)| !pinned.contains(*k))
                .min_by_key(|(_, (_, stamp))| *stamp)
                .map(|(k, _)| *k);
            let Some(key) = victim else { break };
            lru.remove(&key);
        }
    }

    pub fn reconcile_sync(
        &mut self,
        d: &Device,
        graph: Option<&world::graphics::Graph>,
        env: ForwardEnvKey,
        plan: CustomProjectPlan,
    ) -> CustomReconcileOutcome {
        let prep = self.prepare_reconcile(graph, env, plan);
        if !prep.has_work() {
            return self.finish_reconcile(
                prep,
                CompileBatchOutput {
                    gbuf_masters: vec![],
                    gbuf_upgrades: vec![],
                    fwd_masters: vec![],
                    fwd_upgrades: vec![],
                },
                0.0,
            );
        }
        #[cfg(not(target_arch = "wasm32"))]
        let (out, wall_ms) = crate::pipeline_batch::together_timed(d, || {
            compile_tasks(
                d,
                &prep.env,
                &prep.gbuf_misses,
                &prep.gbuf_upgrades,
                &prep.fwd_misses,
                &prep.fwd_upgrades,
            )
        });
        #[cfg(target_arch = "wasm32")]
        let (out, wall_ms) = {
            let start = crate::timestamp();
            let res = compile_tasks(
                d,
                &prep.env,
                &prep.gbuf_misses,
                &prep.gbuf_upgrades,
                &prep.fwd_misses,
                &prep.fwd_upgrades,
            );
            (res, (crate::timestamp() - start).max(0.0))
        };
        self.finish_reconcile(prep, out, wall_ms)
    }

    #[cfg(target_arch = "wasm32")]
    pub async fn reconcile_async(
        &mut self,
        d: &Device,
        pipelines: Option<&super::PipelineBatch>,
        graph: Option<&world::graphics::Graph>,
        env: ForwardEnvKey,
        plan: CustomProjectPlan,
    ) -> CustomReconcileOutcome {
        let prep = self.prepare_reconcile(graph, env, plan);
        if !prep.has_work() {
            return self.finish_reconcile(
                prep,
                CompileBatchOutput {
                    gbuf_masters: vec![],
                    gbuf_upgrades: vec![],
                    fwd_masters: vec![],
                    fwd_upgrades: vec![],
                },
                0.0,
            );
        }
        let start = crate::timestamp();
        let out = if let Some(host) = pipelines {
            let batch = host.again();
            batch.collect();
            drop(compile_tasks(
                d,
                &prep.env,
                &prep.gbuf_misses,
                &prep.gbuf_upgrades,
                &prep.fwd_misses,
                &prep.fwd_upgrades,
            ));
            batch.compile().await;
            batch.replay();
            let res = compile_tasks(
                d,
                &prep.env,
                &prep.gbuf_misses,
                &prep.gbuf_upgrades,
                &prep.fwd_misses,
                &prep.fwd_upgrades,
            );
            batch.finish();
            res
        } else {
            compile_tasks(
                d,
                &prep.env,
                &prep.gbuf_misses,
                &prep.gbuf_upgrades,
                &prep.fwd_misses,
                &prep.fwd_upgrades,
            )
        };
        let wall_ms = (crate::timestamp() - start).max(0.0);
        self.finish_reconcile(prep, out, wall_ms)
    }

    /// Re-reconciles currently active Masters after a base render-environment
    /// change (`signals`, `forward`, `detail`, `rtt`, `ray_queries`, or `graph`).
    /// Cached deferred Masters whose `GbufEnvKey` did not change resolve as
    /// 0 ms cache hits with `compiled == 0`.
    pub fn reconcile_env(
        &mut self,
        d: &Device,
        graph: Option<&world::graphics::Graph>,
        next_env: ForwardEnvKey,
    ) -> CustomReconcileOutcome {
        if self.env == next_env {
            return CustomReconcileOutcome {
                compiled: 0,
                cached: self.active.len() as u64,
                compile_ms: 0.0,
                active_changed: false,
            };
        }
        if self.active.is_empty() {
            self.env = next_env;
            return CustomReconcileOutcome::default();
        }
        self.reconcile_sync(d, graph, next_env, self.active_plan())
    }

    fn active_plan(&self) -> CustomProjectPlan {
        CustomProjectPlan {
            masters: self
                .active
                .values()
                .map(|m| MasterSpec {
                    id: m.id.clone(),
                    master_id: m.master_id,
                    blend: m.blend,
                    max_displacement_m: m.max_displacement_m,
                    in_viewmodel: m.in_viewmodel,
                    compiled: m.compiled.clone(),
                    need: m.programs.current_need(),
                })
                .collect(),
        }
    }

    /// What `reconcile_env` would compile for `next_env`, to do ahead of it.
    pub fn ahead(&self, graph: Option<&world::graphics::Graph>, next_env: ForwardEnvKey) -> Option<PreparedReconcile> {
        Some(self.prepare_reconcile(graph, next_env, self.active_plan())).filter(PreparedReconcile::has_work)
    }

    /// Ensures every pipeline needed by the current frame's actual draws exists
    /// (handling dynamic runtime fades of deferred opaque actors into translucent,
    /// dynamic viewmodel / non-deferred slab / `deep` / `living` / `hair` upgrades, or
    /// debug ID passes). Returns `true` if any lazy pipeline was compiled or
    /// attached and bindings must refresh.
    pub fn ensure_needs(
        &mut self,
        d: &Device,
        graph: Option<&world::graphics::Graph>,
        needs: &BTreeMap<u32, MasterNeed>,
    ) -> bool {
        if needs.is_empty() || self.active.is_empty() {
            return false;
        }
        let env = self.env;
        let gbuf_env = env.gbuf_key();
        let mask = env.signals_mask();

        let mut gbuf_misses: Vec<GbufMissTask> = Vec::new();
        let mut gbuf_miss_idx: HashMap<[u8; 32], usize> = HashMap::new();
        let mut gbuf_upgrades: Vec<GbufUpgradeTask> = Vec::new();
        let mut gbuf_up_idx: HashMap<[u8; 32], usize> = HashMap::new();

        let mut fwd_misses: Vec<ForwardMissTask> = Vec::new();
        let mut fwd_miss_idx: HashMap<[u8; 32], usize> = HashMap::new();
        let mut fwd_upgrades: Vec<ForwardUpgradeTask> = Vec::new();
        let mut fwd_up_idx: HashMap<[u8; 32], usize> = HashMap::new();

        let mut attach_gbuf: Vec<(u32, [u8; 32])> = Vec::new();
        let mut attach_fwd: Vec<(u32, [u8; 32])> = Vec::new();

        let mut base_gbuf: Option<String> = None;
        let mut base_main: Option<String> = None;

        for (&master_id, &need) in needs {
            let Some(active) = self.active.get(&master_id) else {
                continue;
            };
            let disable_deriv = active.compiled.has_surface || active.compiled.has_mask;

            if !need.gbuf.is_empty() {
                let gd = gbuf_env.cache_key(active.compiled.fingerprint);
                if let Some(existing) = active
                    .programs
                    .gbuf
                    .as_ref()
                    .or_else(|| self.gbuf_lru.get(&gd).map(|(p, _)| p))
                {
                    if active.programs.gbuf.is_none() {
                        attach_gbuf.push((master_id, gd));
                    }
                    let missing = existing.missing(need.gbuf, mask);
                    if !missing.is_empty() {
                        if let Some(&idx) = gbuf_up_idx.get(&gd) {
                            gbuf_upgrades[idx].missing.union_with(missing);
                        } else {
                            gbuf_up_idx.insert(gd, gbuf_upgrades.len());
                            gbuf_upgrades.push(GbufUpgradeTask {
                                digest: gd,
                                existing: existing.clone(),
                                missing,
                            });
                        }
                    }
                } else {
                    attach_gbuf.push((master_id, gd));
                    if let Some(&idx) = gbuf_miss_idx.get(&gd) {
                        gbuf_misses[idx].need.union_with(need.gbuf);
                    } else {
                        let host = base_gbuf.get_or_insert_with(|| {
                            gbuf_env.gbuf_demand().link(graphics::custom_gbuf(
                                graph,
                                gbuf_env.detail,
                                gbuf_env.feedback,
                            ))
                        });
                        let src = active.compiled.apply_to_main(host);
                        gbuf_miss_idx.insert(gd, gbuf_misses.len());
                        gbuf_misses.push(GbufMissTask {
                            digest: gd,
                            master_name: active.id.clone(),
                            src,
                            disable_deriv,
                            need: need.gbuf,
                        });
                    }
                }
            }

            if !need.forward.is_empty() {
                let fd = env.cache_key(active.compiled.fingerprint);
                if let Some(existing) = active
                    .programs
                    .forward
                    .as_ref()
                    .or_else(|| self.forward_lru.get(&fd).map(|(p, _)| p))
                {
                    if active.programs.forward.is_none() {
                        attach_fwd.push((master_id, fd));
                    }
                    let missing = existing.missing(need.forward);
                    if !missing.is_empty() {
                        if let Some(&idx) = fwd_up_idx.get(&fd) {
                            fwd_upgrades[idx].missing.union_with(missing);
                        } else {
                            fwd_up_idx.insert(fd, fwd_upgrades.len());
                            fwd_upgrades.push(ForwardUpgradeTask {
                                digest: fd,
                                existing: existing.clone(),
                                missing,
                            });
                        }
                    }
                } else {
                    attach_fwd.push((master_id, fd));
                    if let Some(&idx) = fwd_miss_idx.get(&fd) {
                        fwd_misses[idx].need.union_with(need.forward);
                    } else {
                        let main = base_main.get_or_insert_with(|| {
                            env.signals.link(graphics::forward(
                                graph,
                                env.detail,
                                env.signals.feedback,
                                env.rtt,
                            ))
                        });
                        let src = active.compiled.apply_to_main(main);
                        fwd_miss_idx.insert(fd, fwd_misses.len());
                        fwd_misses.push(ForwardMissTask {
                            digest: fd,
                            master_name: active.id.clone(),
                            src,
                            disable_deriv,
                            need: need.forward,
                        });
                    }
                }
            }
        }

        let has_compile = !(gbuf_misses.is_empty()
            && gbuf_upgrades.is_empty()
            && fwd_misses.is_empty()
            && fwd_upgrades.is_empty());
        if !has_compile && attach_gbuf.is_empty() && attach_fwd.is_empty() {
            return false;
        }

        if has_compile {
            #[cfg(not(target_arch = "wasm32"))]
            let (out, wall_ms) = crate::pipeline_batch::together_timed(d, || {
                compile_tasks(
                    d,
                    &env,
                    &gbuf_misses,
                    &gbuf_upgrades,
                    &fwd_misses,
                    &fwd_upgrades,
                )
            });
            #[cfg(target_arch = "wasm32")]
            let (out, wall_ms) = {
                let start = crate::timestamp();
                let res = compile_tasks(
                    d,
                    &env,
                    &gbuf_misses,
                    &gbuf_upgrades,
                    &fwd_misses,
                    &fwd_upgrades,
                );
                (res, (crate::timestamp() - start).max(0.0))
            };
            for bm in out.gbuf_masters {
                let digest = bm.digest;
                self.use_clock = self.use_clock.saturating_add(1);
                self.gbuf_lru.insert(digest, (bm.into_arc(), self.use_clock));
            }
            for (digest, built) in out.gbuf_upgrades {
                if let Some((existing, stamp)) = self.gbuf_lru.get_mut(&digest) {
                    existing.install_built(built);
                    self.use_clock = self.use_clock.saturating_add(1);
                    *stamp = self.use_clock;
                }
            }
            for bm in out.fwd_masters {
                let digest = bm.digest;
                self.use_clock = self.use_clock.saturating_add(1);
                self.forward_lru.insert(digest, (bm.into_arc(), self.use_clock));
            }
            for (digest, built) in out.fwd_upgrades {
                if let Some((existing, stamp)) = self.forward_lru.get_mut(&digest) {
                    existing.install_built(built);
                    self.use_clock = self.use_clock.saturating_add(1);
                    *stamp = self.use_clock;
                }
            }
            self.total_compile_ms += wall_ms;
        }

        for (master_id, gd) in attach_gbuf {
            if let Some((progs, stamp)) = self.gbuf_lru.get_mut(&gd)
                && let Some(active) = self.active.get_mut(&master_id)
            {
                self.use_clock = self.use_clock.saturating_add(1);
                *stamp = self.use_clock;
                active.programs.gbuf = Some(progs.clone());
            }
        }
        for (master_id, fd) in attach_fwd {
            if let Some((progs, stamp)) = self.forward_lru.get_mut(&fd)
                && let Some(active) = self.active.get_mut(&master_id)
            {
                self.use_clock = self.use_clock.saturating_add(1);
                *stamp = self.use_clock;
                active.programs.forward = Some(progs.clone());
            }
        }

        self.generation = self.generation.saturating_add(1);
        true
    }

    pub fn report(&self, deferred_resolve_ready: bool) -> Value {
        let total_pipelines: usize = self
            .active
            .values()
            .map(|m| m.programs.pipeline_count())
            .sum();
        let deferred_opaque_masters = self.deferred_opaque_masters();

        #[cfg(not(target_arch = "wasm32"))]
        let dxil_cache = crate::pipeline_batch::dxil_global_stats().map(|s| {
            json!({
                "hits": s.hits,
                "misses": s.misses,
                "unsignedSkipped": s.unsigned_skipped,
                "compileMs": s.compile_ms,
                "readMs": s.read_ms,
            })
        });
        #[cfg(target_arch = "wasm32")]
        let dxil_cache: Option<Value> = None;

        let masters: Vec<Value> = self
            .active
            .values()
            .map(|m| {
                let tel = m.programs.telemetry();
                let blend = match m.blend {
                    BlendMode::Opaque => "opaque",
                    BlendMode::Masked => "masked",
                    BlendMode::Translucent => "translucent",
                };
                let gbuf_pipelines = m.programs.gbuf_pipeline_count();
                let forward_pipelines = m.programs.forward_pipeline_count();
                json!({
                    "id": m.id,
                    "masterId": m.master_id,
                    "digest": hex32(&m.programs.digest()),
                    "blend": blend,
                    "path": m.programs.path(),
                    "gbufPipelines": gbuf_pipelines,
                    "forwardPipelines": forward_pipelines,
                    "hasSurface": m.programs.has_surface,
                    "hasMask": m.programs.has_mask,
                    "hasVertex": m.programs.has_vertex,
                    "maxDisplacementMeters": m.max_displacement_m,
                    "pipelineCount": gbuf_pipelines + forward_pipelines,
                    "compileMs": tel.compile_ms,
                    "cacheHit": m.cache_hit,
                    "dxilHits": tel.dxil_hits,
                    "dxilMisses": tel.dxil_misses,
                    "dxilCompileMs": tel.dxil_compile_ms,
                })
            })
            .collect();

        json!({
            "activeMasters": self.active.len(),
            "deferredOpaqueMasters": deferred_opaque_masters,
            "deferredResolveReady": deferred_resolve_ready,
            "cachedEntries": self.gbuf_lru.len() + self.forward_lru.len(),
            "totalPipelines": total_pipelines,
            "cacheHits": self.cache_hits,
            "cacheMisses": self.cache_misses,
            "totalCompileMs": self.total_compile_ms,
            "lastReconcileWallMs": self.last_reconcile_wall_ms,
            "dxilCache": dxil_cache,
            "masters": masters,
        })
    }
}

fn hex32(bytes: &[u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

#[cfg(test)]
mod actor_fade_tests {
    use super::*;

    #[test]
    fn plan_driven_actor_fades_without_widening_static_opaque_masters() {
        let mut project = world::fixtures::example();
        project.materials.clear();
        project.material_instances.clear();
        for name in ["metal", "stone"] {
            project.materials.insert(name.into(), world::materials::MaterialAsset {
                surface: Some("return oe_surface(p);".into()),
                ..Default::default()
            });
        }
        project.material_instances.insert("glow".into(), world::materials::MaterialInstance {
            parent: "metal".into(),
            unlit: Some(true),
            ..Default::default()
        });
        let slot = |material: &str| world::Visual {
            materials: [("0".into(), material.into())].into_iter().collect(),
            ..Default::default()
        };
        let model = world::Visual {
            clip: Some("idle".into()),
            parts: vec![slot("glow")],
            ..slot("metal")
        };
        let mut actor = project.scene.entities[0].clone();
        actor.components.visual = Some(model);
        project.scene.entities = vec![actor.clone()];
        let check = |p: &world::Project| CustomProjectPlan::from_project(p).unwrap().masters;
        assert!(check(&project).iter().all(|m| m.need.forward.is_empty()));

        actor.components.driver = Some(Default::default());
        project.scene.entities[0] = actor.clone();
        actor.components.visual = Some(slot("stone"));
        project.scene.entities.push(actor);
        let plan = check(&project);
        let metal = &plan[0];
        assert_eq!(metal.id, "metal");
        assert!(metal.need.gbuf.gbuf_model && metal.need.forward.blend && metal.need.forward.blend_unlit);
        assert!(!metal.need.forward.viewmodel_blend);
        assert!(plan[1].need.forward.is_empty());
        project.scene.entities[1].components.visual.as_mut().unwrap().opacity = 0.7;
        let faded = check(&project);
        assert!(faded[1].need.forward.blend && !faded[1].need.forward.blend_unlit);
        project.scene.entities[0].components.visual.as_mut().unwrap().shadow_only = true;
        assert!(check(&project)[0].need.forward.is_empty());
    }

    #[test]
    fn child_clip_prewarms_sibling_part_fades_and_viewmodel_keeps_gbuf_model_with_notes() {
        let mut project = world::fixtures::example();
        project.materials.clear();
        project.material_instances.clear();
        for name in ["cape", "rifle"] {
            project.materials.insert(
                name.into(),
                world::materials::MaterialAsset {
                    surface: Some("return oe_surface(p);".into()),
                    ..Default::default()
                },
            );
        }
        let mut actor = project.scene.entities[0].clone();
        actor.components.driver = Some(Default::default());
        actor.components.visual = Some(world::Visual {
            material: Some("cape".into()),
            parts: vec![world::Visual {
                clip: Some("run".into()),
                ..Default::default()
            }],
            ..Default::default()
        });
        let mut held = project.scene.entities[0].clone();
        held.id = "held_rifle".into();
        held.components.driver = None;
        held.components.visual = Some(world::Visual {
            viewmodel: true,
            material: Some("rifle".into()),
            ..Default::default()
        });
        project.scene.entities = vec![actor, held];

        let plan = CustomProjectPlan::from_project(&project).unwrap();
        let cape = plan.masters.iter().find(|m| m.id == "cape").unwrap();
        assert!(
            cape.need.forward.blend,
            "parent/sibling part of a driven actor with a child clip must prewarm fade blend"
        );
        let rifle = plan.masters.iter().find(|m| m.id == "rifle").unwrap();
        assert!(rifle.in_viewmodel && rifle.need.gbuf.gbuf_model);

        // Even with notes enabled, viewmodel masters cannot use noted draws and must keep gbuf_model.
        let cache = CustomPipelineCache {
            env: ForwardEnvKey::new(
                opaque::Demand::default(),
                ForwardFeatures::default(),
                false,
                false,
                false,
                [0; 32],
            )
            .with_notes(true),
            gbuf_lru: HashMap::new(),
            forward_lru: HashMap::new(),
            use_clock: 0,
            active: BTreeMap::new(),
            generation: 0,
            cache_hits: 0,
            cache_misses: 0,
            total_compile_ms: 0.0,
            last_reconcile_wall_ms: 0.0,
        };
        let prep = cache.prepare_reconcile(None, cache.env, plan);
        let prep_cape = prep.plan.masters.iter().find(|m| m.id == "cape").unwrap();
        let prep_rifle = prep.plan.masters.iter().find(|m| m.id == "rifle").unwrap();
        assert!(!prep_cape.need.gbuf.gbuf_model && prep_cape.need.gbuf.noted);
        assert!(
            prep_rifle.need.gbuf.gbuf_model,
            "viewmodel master must retain gbuf_model when env.notes is true"
        );
    }
}
