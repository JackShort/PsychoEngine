//! Per-Master compiled render pipelines with BLAKE3 caching (bounded LRU),
//! minimal pass specialization, lazy runtime upgrades, parallel native
//! compilation, async wasm32 `PipelineBatch` integration, and compile-time
//! + DXIL disk-cache telemetry.

use super::{graphics, opaque};
use crate::gpu::{
    CompileRecord, ForwardFeatures, forward_surface_timed, raster_timed, viewmodel_blend_timed,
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

/// Maximum cached compiled `MasterPrograms` entries retained in the LRU so
/// undo/redo of a Master WGSL edit resolves as a 0 ms cache hit.
const LRU_CAPACITY: usize = 96;

/// Every render-environment parameter baked into `main.wgsl` and its forward
/// pipelines. Changing any field produces a distinct BLAKE3 cache key.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct PipelineEnvKey {
    pub signals: opaque::Demand,
    pub forward: ForwardFeatures,
    pub detail: bool,
    pub rtt: bool,
    pub ray_queries: bool,
    pub graph_digest: [u8; 32],
}

impl PipelineEnvKey {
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
        }
    }

    fn feed_blake3(&self, h: &mut blake3::Hasher) {
        let s = &self.signals;
        let signal_bits: u16 = u16::from(s.normals)
            | (u16::from(s.ids) << 1)
            | (u16::from(s.material_ids) << 2)
            | (u16::from(s.deformation) << 3)
            | (u16::from(s.presentation_sim) << 4)
            | (u16::from(s.fixed_products) << 5)
            | (u16::from(s.scatter) << 6)
            | (u16::from(s.feedback) << 7)
            | (u16::from(s.indirect) << 8);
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

/// Minimal set of render pipelines required by a single programmable Master.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct MasterNeed {
    pub solid: bool,
    pub deep: bool,
    pub living: bool,
    pub blend: bool,
    pub viewmodel_blend: bool,
    pub solid_coverage: bool,
    pub coverage_0: bool,
    pub coverage_1: bool,
    pub shadow_opaque: bool,
    pub shadow_cutout: bool,
    pub terrain_scenery: bool,
}

impl MasterNeed {
    pub fn is_empty(&self) -> bool {
        !(self.solid
            || self.deep
            || self.living
            || self.blend
            || self.viewmodel_blend
            || self.solid_coverage
            || self.coverage_0
            || self.coverage_1
            || self.shadow_opaque
            || self.shadow_cutout
            || self.terrain_scenery)
    }

    pub fn union_with(&mut self, other: Self) {
        self.solid |= other.solid;
        self.deep |= other.deep;
        self.living |= other.living;
        self.blend |= other.blend;
        self.viewmodel_blend |= other.viewmodel_blend;
        self.solid_coverage |= other.solid_coverage;
        self.coverage_0 |= other.coverage_0;
        self.coverage_1 |= other.coverage_1;
        self.shadow_opaque |= other.shadow_opaque;
        self.shadow_cutout |= other.shadow_cutout;
        self.terrain_scenery |= other.terrain_scenery;
    }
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
    pub compiled: CompiledMasterShader,
    pub need: MasterNeed,
}

#[derive(Clone, Debug, Default)]
pub(super) struct CustomProjectPlan {
    pub masters: Vec<MasterSpec>,
}

fn collect_viewmodel_materials(
    v: &world::Visual,
    in_viewmodel: bool,
    project: &world::Project,
    vm_masters: &mut HashSet<String>,
) {
    let vm = in_viewmodel || v.viewmodel;
    if vm {
        if let Some(id) = v.material.as_deref()
            && let Some(r) = resolve(project, id)
            && r.is_programmable()
        {
            vm_masters.insert(r.master_id.to_owned());
        }
        for id in v.materials.values() {
            if let Some(r) = resolve(project, id)
                && r.is_programmable()
            {
                vm_masters.insert(r.master_id.to_owned());
            }
        }
    }
    for child in &v.parts {
        collect_viewmodel_materials(child, vm, project, vm_masters);
    }
}

impl CustomProjectPlan {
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

        let mut vm_masters: HashSet<String> = HashSet::new();
        for entity in &project.scene.entities {
            if let Some(v) = &entity.components.visual {
                collect_viewmodel_materials(v, false, project, &mut vm_masters);
            }
        }

        let mut masters = Vec::with_capacity(indices.len());
        for (id, master_id) in indices {
            let Some(mat) = project.materials.get(&id) else {
                continue;
            };
            let compiled = compile_master_shader(project, &id)?;
            let mut any_opaque = mat.blend == BlendMode::Opaque;
            let mut any_masked = mat.blend == BlendMode::Masked;
            let mut any_translucent = mat.blend == BlendMode::Translucent;
            let mut any_deep = false;
            let mut any_living = false;

            let mut note_shading = |shading: Option<world::shading::Shading>| {
                if let Some(s) = shading {
                    match crate::visual::Program::of(s.family as usize, false) {
                        crate::visual::Program::Deep => any_deep = true,
                        crate::visual::Program::Living => any_living = true,
                        crate::visual::Program::Plain => {}
                    }
                }
            };
            note_shading(mat.shading);

            for inst in project.material_instances.values() {
                if inst.parent != id {
                    continue;
                }
                match inst.blend.unwrap_or(mat.blend) {
                    BlendMode::Opaque => any_opaque = true,
                    BlendMode::Masked => any_masked = true,
                    BlendMode::Translucent => any_translucent = true,
                }
                note_shading(inst.shading.or(mat.shading));
            }

            let any_terrain = terrain_master.as_deref() == Some(id.as_str());
            let any_viewmodel_translucent = any_translucent && vm_masters.contains(&id);
            let has_vertex = compiled.has_vertex;
            let has_surface = compiled.has_surface;

            let need = MasterNeed {
                solid: any_opaque || any_masked,
                deep: any_deep && (any_opaque || any_masked),
                living: any_living && (any_opaque || any_masked),
                blend: any_translucent,
                viewmodel_blend: any_viewmodel_translucent,
                solid_coverage: has_vertex && any_opaque,
                coverage_0: any_masked,
                coverage_1: any_masked || has_vertex,
                shadow_opaque: has_vertex && any_opaque,
                shadow_cutout: any_masked || (has_vertex && any_translucent),
                terrain_scenery: any_terrain && has_surface,
            };

            masters.push(MasterSpec {
                id,
                master_id,
                blend: mat.blend,
                max_displacement_m: mat.max_displacement_m.unwrap_or(0.0).max(0.0),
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

/// Compiled shader module and minimal render pipelines for a single programmable
/// Master Material, keyed by `BLAKE3("oe-master-pipeline-v2" || fp || env)`.
pub(super) struct MasterPrograms {
    #[allow(dead_code)]
    pub master_name: String,
    pub digest: [u8; 32],
    pub has_surface: bool,
    pub has_mask: bool,
    pub has_vertex: bool,
    pub bindings: MasterBindingUsage,
    pub ray_queries: bool,
    pub module: w::ShaderModule,
    solid: OnceLock<RenderPipeline>,
    solid_coverage: OnceLock<RenderPipeline>,
    coverage: [OnceLock<RenderPipeline>; 2],
    shadow_opaque: [OnceLock<RenderPipeline>; 2],
    shadow_cutout: [OnceLock<RenderPipeline>; 2],
    blend: OnceLock<RenderPipeline>,
    viewmodel_blend: OnceLock<RenderPipeline>,
    deep: OnceLock<RenderPipeline>,
    living: OnceLock<RenderPipeline>,
    terrain_scenery: OnceLock<RenderPipeline>,
    telemetry: Mutex<MasterTelemetry>,
}

impl MasterPrograms {
    pub fn solid(&self) -> Option<&RenderPipeline> {
        self.solid.get()
    }
    pub fn solid_coverage(&self) -> Option<&RenderPipeline> {
        self.solid_coverage.get()
    }
    pub fn coverage(&self, idx: usize) -> Option<&RenderPipeline> {
        self.coverage[idx].get()
    }
    pub fn shadow_opaque(&self, level: usize) -> Option<&RenderPipeline> {
        self.shadow_opaque[level].get()
    }
    pub fn shadow_cutout(&self, level: usize) -> Option<&RenderPipeline> {
        self.shadow_cutout[level].get()
    }
    pub fn blend(&self) -> Option<&RenderPipeline> {
        self.blend.get()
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
    pub fn terrain_scenery(&self) -> Option<&RenderPipeline> {
        self.terrain_scenery.get()
    }

    pub fn pipeline_count(&self) -> usize {
        usize::from(self.solid.get().is_some())
            + usize::from(self.solid_coverage.get().is_some())
            + usize::from(self.coverage[0].get().is_some())
            + usize::from(self.coverage[1].get().is_some())
            + usize::from(self.shadow_opaque[0].get().is_some())
            + usize::from(self.shadow_opaque[1].get().is_some())
            + usize::from(self.shadow_cutout[0].get().is_some())
            + usize::from(self.shadow_cutout[1].get().is_some())
            + usize::from(self.blend.get().is_some())
            + usize::from(self.viewmodel_blend.get().is_some())
            + usize::from(self.deep.get().is_some())
            + usize::from(self.living.get().is_some())
            + usize::from(self.terrain_scenery.get().is_some())
    }

    pub fn current_need(&self) -> MasterNeed {
        MasterNeed {
            solid: self.solid.get().is_some(),
            deep: self.deep.get().is_some(),
            living: self.living.get().is_some(),
            blend: self.blend.get().is_some(),
            viewmodel_blend: self.viewmodel_blend.get().is_some(),
            solid_coverage: self.solid_coverage.get().is_some(),
            coverage_0: self.coverage[0].get().is_some(),
            coverage_1: self.coverage[1].get().is_some(),
            shadow_opaque: self.shadow_opaque[0].get().is_some(),
            shadow_cutout: self.shadow_cutout[0].get().is_some(),
            terrain_scenery: self.terrain_scenery.get().is_some(),
        }
    }

    pub fn missing(&self, need: MasterNeed) -> MasterNeed {
        MasterNeed {
            solid: need.solid && self.solid.get().is_none(),
            deep: need.deep && self.deep.get().is_none(),
            living: need.living && self.living.get().is_none(),
            blend: need.blend && self.blend.get().is_none(),
            viewmodel_blend: need.viewmodel_blend && self.viewmodel_blend.get().is_none(),
            solid_coverage: need.solid_coverage && self.solid_coverage.get().is_none(),
            coverage_0: need.coverage_0 && self.coverage[0].get().is_none(),
            coverage_1: need.coverage_1 && self.coverage[1].get().is_none(),
            shadow_opaque: need.shadow_opaque
                && (self.shadow_opaque[0].get().is_none() || self.shadow_opaque[1].get().is_none()),
            shadow_cutout: need.shadow_cutout
                && (self.shadow_cutout[0].get().is_none() || self.shadow_cutout[1].get().is_none()),
            terrain_scenery: need.terrain_scenery && self.terrain_scenery.get().is_none(),
        }
    }

    pub fn telemetry(&self) -> MasterTelemetry {
        *self.telemetry.lock().unwrap()
    }

    fn install_built(&self, built: BuiltPipelines) {
        if let Some(p) = built.solid {
            let _ = self.solid.set(p);
        }
        if let Some(p) = built.solid_coverage {
            let _ = self.solid_coverage.set(p);
        }
        if let Some(p) = built.coverage_0 {
            let _ = self.coverage[0].set(p);
        }
        if let Some(p) = built.coverage_1 {
            let _ = self.coverage[1].set(p);
        }
        if let Some([p0, p1]) = built.shadow_opaque {
            let _ = self.shadow_opaque[0].set(p0);
            let _ = self.shadow_opaque[1].set(p1);
        }
        if let Some([p0, p1]) = built.shadow_cutout {
            let _ = self.shadow_cutout[0].set(p0);
            let _ = self.shadow_cutout[1].set(p1);
        }
        if let Some(p) = built.blend {
            let _ = self.blend.set(p);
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
        if let Some(p) = built.terrain_scenery {
            let _ = self.terrain_scenery.set(p);
        }
        self.telemetry.lock().unwrap().merge(built.telemetry);
    }
}

/// Value container returned from two-pass `pipeline_batch::together_timed` /
/// `PipelineBatch` closures so Pass 1 stand-ins are never written to `OnceLock`.
struct BuiltPipelines {
    solid: Option<RenderPipeline>,
    solid_coverage: Option<RenderPipeline>,
    coverage_0: Option<RenderPipeline>,
    coverage_1: Option<RenderPipeline>,
    shadow_opaque: Option<[RenderPipeline; 2]>,
    shadow_cutout: Option<[RenderPipeline; 2]>,
    blend: Option<RenderPipeline>,
    viewmodel_blend: Option<RenderPipeline>,
    deep: Option<RenderPipeline>,
    living: Option<RenderPipeline>,
    terrain_scenery: Option<RenderPipeline>,
    telemetry: MasterTelemetry,
}

fn build_pipelines(
    d: &Device,
    module: &w::ShaderModule,
    env: &PipelineEnvKey,
    need: MasterNeed,
) -> BuiltPipelines {
    let attachments = env.signals.formats();
    let coverage_writes = env.signals.ids || env.signals.material_ids || env.signals.feedback;
    let mut telemetry = MasterTelemetry::default();

    let solid = need.solid.then(|| {
        let (p, rec) =
            forward_surface_timed(d, module, "visual", "model_surface", attachments, env.forward);
        telemetry.add_record(rec);
        p
    });
    let deep = need.deep.then(|| {
        let (p, rec) =
            forward_surface_timed(d, module, "visual", "deep_surface", attachments, env.forward);
        telemetry.add_record(rec);
        p
    });
    let living = need.living.then(|| {
        let (p, rec) =
            forward_surface_timed(d, module, "visual", "living_surface", attachments, env.forward);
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
    let blend = need.blend.then(|| {
        let (p, rec) =
            forward_surface_timed(d, module, "visual", "transparent", attachments, env.forward);
        telemetry.add_record(rec);
        p
    });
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

    BuiltPipelines {
        solid,
        solid_coverage,
        coverage_0,
        coverage_1,
        shadow_opaque,
        shadow_cutout,
        blend,
        viewmodel_blend,
        deep,
        living,
        terrain_scenery,
        telemetry,
    }
}

struct BuiltMaster {
    digest: [u8; 32],
    master_name: String,
    has_surface: bool,
    has_mask: bool,
    has_vertex: bool,
    bindings: MasterBindingUsage,
    ray_queries: bool,
    module: w::ShaderModule,
    pipelines: BuiltPipelines,
}

impl BuiltMaster {
    fn into_arc(self) -> Arc<MasterPrograms> {
        let progs = MasterPrograms {
            master_name: self.master_name,
            digest: self.digest,
            has_surface: self.has_surface,
            has_mask: self.has_mask,
            has_vertex: self.has_vertex,
            bindings: self.bindings,
            ray_queries: self.ray_queries,
            module: self.module,
            solid: OnceLock::new(),
            solid_coverage: OnceLock::new(),
            coverage: [OnceLock::new(), OnceLock::new()],
            shadow_opaque: [OnceLock::new(), OnceLock::new()],
            shadow_cutout: [OnceLock::new(), OnceLock::new()],
            blend: OnceLock::new(),
            viewmodel_blend: OnceLock::new(),
            deep: OnceLock::new(),
            living: OnceLock::new(),
            terrain_scenery: OnceLock::new(),
            telemetry: Mutex::new(MasterTelemetry::default()),
        };
        progs.install_built(self.pipelines);
        Arc::new(progs)
    }
}

struct MissTask {
    digest: [u8; 32],
    master_name: String,
    src: String,
    has_surface: bool,
    has_mask: bool,
    has_vertex: bool,
    bindings: MasterBindingUsage,
    need: MasterNeed,
}

struct UpgradeTask {
    digest: [u8; 32],
    existing: Arc<MasterPrograms>,
    missing: MasterNeed,
}

fn compile_tasks(
    d: &Device,
    env: &PipelineEnvKey,
    misses: &[MissTask],
    upgrades: &[UpgradeTask],
) -> (Vec<BuiltMaster>, Vec<([u8; 32], BuiltPipelines)>) {
    let mut built_masters = Vec::with_capacity(misses.len());
    for task in misses {
        let disable_deriv = task.has_surface || task.has_mask;
        let label = format!("custom material {}", task.master_name);
        #[cfg(not(target_arch = "wasm32"))]
        let (module, ray_queries, pipelines) = crate::ray_query::custom_module_and_build(
            d,
            &label,
            &task.src,
            env.ray_queries,
            disable_deriv,
            |module, mod_rec, rq| {
                let mut built = build_pipelines(d, module, env, task.need);
                built.telemetry.add_record(mod_rec);
                (module.clone(), rq, built)
            },
        );
        #[cfg(target_arch = "wasm32")]
        let (module, ray_queries, pipelines) = {
            let linked = crate::gpu::shader_source::link_custom(&task.src, true, disable_deriv);
            let (module, mod_rec) = crate::gpu::module_timed(d, &label, linked);
            let mut built = build_pipelines(d, &module, env, task.need);
            built.telemetry.add_record(mod_rec);
            (module, false, built)
        };
        built_masters.push(BuiltMaster {
            digest: task.digest,
            master_name: task.master_name.clone(),
            has_surface: task.has_surface,
            has_mask: task.has_mask,
            has_vertex: task.has_vertex,
            bindings: task.bindings,
            ray_queries,
            module,
            pipelines,
        });
    }

    let mut built_upgrades = Vec::with_capacity(upgrades.len());
    for up in upgrades {
        let built = build_pipelines(d, &up.existing.module, env, up.missing);
        built_upgrades.push((up.digest, built));
    }

    (built_masters, built_upgrades)
}

pub(super) struct ActiveMaster {
    pub id: String,
    pub master_id: u32,
    pub blend: BlendMode,
    pub max_displacement_m: f32,
    pub cache_hit: bool,
    pub compiled: CompiledMasterShader,
    pub programs: Arc<MasterPrograms>,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct CustomReconcileOutcome {
    pub compiled: u64,
    pub cached: u64,
    pub compile_ms: f64,
    pub active_changed: bool,
}

pub(super) struct CustomPipelineCache {
    env: PipelineEnvKey,
    lru: HashMap<[u8; 32], (Arc<MasterPrograms>, u64)>,
    use_clock: u64,
    active: BTreeMap<u32, ActiveMaster>,
    generation: u64,
    cache_hits: u64,
    cache_misses: u64,
    total_compile_ms: f64,
    last_reconcile_wall_ms: f64,
}

struct PreparedReconcile {
    env: PipelineEnvKey,
    plan: CustomProjectPlan,
    digests: Vec<[u8; 32]>,
    misses: Vec<MissTask>,
    upgrades: Vec<UpgradeTask>,
    compiled_digests: HashSet<[u8; 32]>,
}

impl CustomPipelineCache {
    pub fn new(
        d: &Device,
        graph: Option<&world::graphics::Graph>,
        env: PipelineEnvKey,
        plan: CustomProjectPlan,
    ) -> Self {
        let mut cache = Self {
            env,
            lru: HashMap::new(),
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

    fn prepare_reconcile(
        &self,
        graph: Option<&world::graphics::Graph>,
        env: PipelineEnvKey,
        plan: CustomProjectPlan,
    ) -> PreparedReconcile {
        let digests: Vec<[u8; 32]> = plan
            .masters
            .iter()
            .map(|spec| env.cache_key(spec.compiled.fingerprint))
            .collect();

        let mut miss_index: HashMap<[u8; 32], usize> = HashMap::new();
        let mut upgrade_index: HashMap<[u8; 32], usize> = HashMap::new();
        let mut misses: Vec<MissTask> = Vec::new();
        let mut upgrades: Vec<UpgradeTask> = Vec::new();
        let mut compiled_digests: HashSet<[u8; 32]> = HashSet::new();
        let mut base_main: Option<String> = None;

        for (spec, &digest) in plan.masters.iter().zip(&digests) {
            if let Some((existing, _)) = self.lru.get(&digest) {
                let missing = existing.missing(spec.need);
                if !missing.is_empty() {
                    compiled_digests.insert(digest);
                    if let Some(&idx) = upgrade_index.get(&digest) {
                        upgrades[idx].missing.union_with(missing);
                    } else {
                        upgrade_index.insert(digest, upgrades.len());
                        upgrades.push(UpgradeTask {
                            digest,
                            existing: existing.clone(),
                            missing,
                        });
                    }
                }
            } else {
                compiled_digests.insert(digest);
                if let Some(&idx) = miss_index.get(&digest) {
                    misses[idx].need.union_with(spec.need);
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
                    miss_index.insert(digest, misses.len());
                    misses.push(MissTask {
                        digest,
                        master_name: spec.id.clone(),
                        src,
                        has_surface: spec.compiled.has_surface,
                        has_mask: spec.compiled.has_mask,
                        has_vertex: spec.compiled.has_vertex,
                        bindings: spec.compiled.bindings,
                        need: spec.need,
                    });
                }
            }
        }

        PreparedReconcile {
            env,
            plan,
            digests,
            misses,
            upgrades,
            compiled_digests,
        }
    }

    fn finish_reconcile(
        &mut self,
        prep: PreparedReconcile,
        built_masters: Vec<BuiltMaster>,
        built_upgrades: Vec<([u8; 32], BuiltPipelines)>,
        wall_ms: f64,
    ) -> CustomReconcileOutcome {
        self.env = prep.env;
        let had_compile = !built_masters.is_empty() || !built_upgrades.is_empty();

        let mut max_master_ms = 0.0_f64;
        for bm in built_masters {
            let digest = bm.digest;
            let arc = bm.into_arc();
            max_master_ms = max_master_ms.max(arc.telemetry().compile_ms);
            self.use_clock = self.use_clock.saturating_add(1);
            self.lru.insert(digest, (arc, self.use_clock));
        }
        for (digest, built) in built_upgrades {
            max_master_ms = max_master_ms.max(built.telemetry.compile_ms);
            if let Some((existing, stamp)) = self.lru.get_mut(&digest) {
                existing.install_built(built);
                self.use_clock = self.use_clock.saturating_add(1);
                *stamp = self.use_clock;
            }
        }

        // Inside an outer startup `try_together`, nested `together_timed` only
        // measures Pass 2 lookup time (~0.01 ms) while worker compiles already
        // recorded exact per-master durations in `CompileRecord`.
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
        let mut active_digests: HashSet<[u8; 32]> = HashSet::new();

        for (spec, digest) in prep.plan.masters.into_iter().zip(prep.digests) {
            let Some((programs, stamp)) = self.lru.get_mut(&digest) else {
                continue;
            };
            self.use_clock = self.use_clock.saturating_add(1);
            *stamp = self.use_clock;
            let cache_hit = !prep.compiled_digests.contains(&digest);
            if cache_hit {
                cached_count += 1;
            } else {
                compiled_count += 1;
            }
            active_digests.insert(digest);
            next_active.insert(
                spec.master_id,
                ActiveMaster {
                    id: spec.id,
                    master_id: spec.master_id,
                    blend: spec.blend,
                    max_displacement_m: spec.max_displacement_m,
                    cache_hit,
                    compiled: spec.compiled,
                    programs: programs.clone(),
                },
            );
        }

        let active_changed = had_compile
            || next_active.len() != self.active.len()
            || next_active.iter().any(|(id, next)| {
                self.active.get(id).is_none_or(|prev| {
                    prev.programs.digest != next.programs.digest
                        || prev.programs.pipeline_count() != next.programs.pipeline_count()
                })
            });

        self.active = next_active;
        if active_changed {
            self.generation = self.generation.saturating_add(1);
        }
        self.evict_lru(&active_digests);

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

    fn evict_lru(&mut self, pinned: &HashSet<[u8; 32]>) {
        while self.lru.len() > LRU_CAPACITY {
            let victim = self
                .lru
                .iter()
                .filter(|(k, _)| !pinned.contains(*k))
                .min_by_key(|(_, (_, stamp))| *stamp)
                .map(|(k, _)| *k);
            let Some(key) = victim else { break };
            self.lru.remove(&key);
        }
    }

    pub fn reconcile_sync(
        &mut self,
        d: &Device,
        graph: Option<&world::graphics::Graph>,
        env: PipelineEnvKey,
        plan: CustomProjectPlan,
    ) -> CustomReconcileOutcome {
        let prep = self.prepare_reconcile(graph, env, plan);
        if prep.misses.is_empty() && prep.upgrades.is_empty() {
            return self.finish_reconcile(prep, vec![], vec![], 0.0);
        }
        #[cfg(not(target_arch = "wasm32"))]
        let ((built_masters, built_upgrades), wall_ms) = crate::pipeline_batch::together_timed(
            d,
            || compile_tasks(d, &prep.env, &prep.misses, &prep.upgrades),
        );
        #[cfg(target_arch = "wasm32")]
        let ((built_masters, built_upgrades), wall_ms) = {
            let start = crate::timestamp();
            let res = compile_tasks(d, &prep.env, &prep.misses, &prep.upgrades);
            (res, (crate::timestamp() - start).max(0.0))
        };
        self.finish_reconcile(prep, built_masters, built_upgrades, wall_ms)
    }

    #[cfg(target_arch = "wasm32")]
    pub async fn reconcile_async(
        &mut self,
        d: &Device,
        pipelines: Option<&super::PipelineBatch>,
        graph: Option<&world::graphics::Graph>,
        env: PipelineEnvKey,
        plan: CustomProjectPlan,
    ) -> CustomReconcileOutcome {
        let prep = self.prepare_reconcile(graph, env, plan);
        if prep.misses.is_empty() && prep.upgrades.is_empty() {
            return self.finish_reconcile(prep, vec![], vec![], 0.0);
        }
        let start = crate::timestamp();
        let (built_masters, built_upgrades) = if let Some(host) = pipelines {
            let batch = host.again();
            batch.collect();
            drop(compile_tasks(d, &prep.env, &prep.misses, &prep.upgrades));
            batch.compile().await;
            batch.replay();
            let res = compile_tasks(d, &prep.env, &prep.misses, &prep.upgrades);
            batch.finish();
            res
        } else {
            compile_tasks(d, &prep.env, &prep.misses, &prep.upgrades)
        };
        let wall_ms = (crate::timestamp() - start).max(0.0);
        self.finish_reconcile(prep, built_masters, built_upgrades, wall_ms)
    }

    /// Re-reconciles currently active Masters after a base render-environment
    /// change (`signals`, `detail`, `rtt`, `ray_queries`, or `graph` changed).
    pub fn reconcile_env(
        &mut self,
        d: &Device,
        graph: Option<&world::graphics::Graph>,
        next_env: PipelineEnvKey,
    ) -> bool {
        if self.env == next_env {
            return false;
        }
        self.env = next_env;
        if self.active.is_empty() {
            return false;
        }
        let plan = CustomProjectPlan {
            masters: self
                .active
                .values()
                .map(|m| MasterSpec {
                    id: m.id.clone(),
                    master_id: m.master_id,
                    blend: m.blend,
                    max_displacement_m: m.max_displacement_m,
                    compiled: m.compiled.clone(),
                    need: m.programs.current_need(),
                })
                .collect(),
        };
        self.reconcile_sync(d, graph, next_env, plan).active_changed
    }

    /// Ensures every pipeline needed by the current frame's actual draws exists
    /// (handling dynamic runtime fades of opaque custom actors into transparent,
    /// dynamic `deep`/`living`/`viewmodel_blend` upgrades, or debug ID passes).
    /// Returns `true` if any lazy pipeline was compiled and bindings must refresh.
    pub fn ensure_needs(&mut self, d: &Device, needs: &BTreeMap<u32, MasterNeed>) -> bool {
        if needs.is_empty() || self.active.is_empty() {
            return false;
        }
        let mut upgrades: Vec<UpgradeTask> = Vec::new();
        let mut upgrade_index: HashMap<[u8; 32], usize> = HashMap::new();
        for (&master_id, &need) in needs {
            let Some(active) = self.active.get(&master_id) else {
                continue;
            };
            let missing = active.programs.missing(need);
            if missing.is_empty() {
                continue;
            }
            let digest = active.programs.digest;
            if let Some(&idx) = upgrade_index.get(&digest) {
                upgrades[idx].missing.union_with(missing);
            } else {
                upgrade_index.insert(digest, upgrades.len());
                upgrades.push(UpgradeTask {
                    digest,
                    existing: active.programs.clone(),
                    missing,
                });
            }
        }
        if upgrades.is_empty() {
            return false;
        }
        let env = self.env;
        #[cfg(not(target_arch = "wasm32"))]
        let ((_, built_upgrades), wall_ms) =
            crate::pipeline_batch::together_timed(d, || compile_tasks(d, &env, &[], &upgrades));
        #[cfg(target_arch = "wasm32")]
        let ((_, built_upgrades), wall_ms) = {
            let start = crate::timestamp();
            let res = compile_tasks(d, &env, &[], &upgrades);
            (res, (crate::timestamp() - start).max(0.0))
        };
        for (digest, built) in built_upgrades {
            if let Some((existing, _)) = self.lru.get(&digest) {
                existing.install_built(built);
            }
        }
        self.generation = self.generation.saturating_add(1);
        self.total_compile_ms += wall_ms;
        true
    }

    pub fn report(&self) -> Value {
        let total_pipelines: usize = self
            .active
            .values()
            .map(|m| m.programs.pipeline_count())
            .sum();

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
                json!({
                    "id": m.id,
                    "masterId": m.master_id,
                    "digest": hex32(&m.programs.digest),
                    "blend": blend,
                    "hasSurface": m.programs.has_surface,
                    "hasMask": m.programs.has_mask,
                    "hasVertex": m.programs.has_vertex,
                    "maxDisplacementMeters": m.max_displacement_m,
                    "pipelineCount": m.programs.pipeline_count(),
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
            "cachedEntries": self.lru.len(),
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
