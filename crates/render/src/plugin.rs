//! Native compiled render plugin contracts for PsychoEngine (Unreal-style Tier 1 plugin crates).
//!
//! Core renderer code depends only on these traits; compiled plugin crates implement
//! [`RenderPlugin`] and [`RenderPluginInstance`] and register at target startup
//! (`pe`, `player`, `desktop`). Plugins that are not enabled in
//! `project.game.plugin_configs` stay dormant and allocate zero GPU resources.

use glam::{Mat4, Vec3, Vec4};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, OnceLock, RwLock};
use world::plugin::{PluginId, PluginState};

/// Ordered hook points inside the core [`crate::Renderer`] frame graph where native
/// render plugins may record compute or render passes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RenderStage {
    /// Pre-geometry GPU compute (spectrum synthesis, culling prep, fluid/field ticks).
    PreCompute,
    /// Vertex displacement / skinning / morph deltas written before shadow cascades.
    VertexDeform,
    /// Pre-shadow hook running right before directional and local shadow passes.
    PreShadow,
    /// Opaque geometry rendered into the HDR color, motion, and scene depth targets.
    Opaque,
    /// Custom sky dome, clouds, or atmospheric scattering after core composition.
    SkyAndAtmosphere,
    /// Water surface and underwater rendering over the composed linear HDR scene.
    Water,
    /// World-space translucent surfaces and volumetric effects over water.
    Translucent,
    /// Linear HDR post-processing prior to temporal/spatial resolve and film readback.
    PostLinear,
    /// Resolved HDR overlay rendered after TAA/bloom/exposure and before display transfer.
    Overlay,
}

impl RenderStage {
    /// Every [`RenderStage`] in canonical execution order.
    pub const ALL: [RenderStage; 9] = [
        Self::PreCompute,
        Self::VertexDeform,
        Self::PreShadow,
        Self::Opaque,
        Self::SkyAndAtmosphere,
        Self::Water,
        Self::Translucent,
        Self::PostLinear,
        Self::Overlay,
    ];

    /// Stable camelCase identifier used in FrameGraph JSON and diagnostics.
    pub const fn name(self) -> &'static str {
        match self {
            Self::PreCompute => "preCompute",
            Self::VertexDeform => "vertexDeform",
            Self::PreShadow => "preShadow",
            Self::Opaque => "opaque",
            Self::SkyAndAtmosphere => "skyAndAtmosphere",
            Self::Water => "water",
            Self::Translucent => "translucent",
            Self::PostLinear => "postLinear",
            Self::Overlay => "overlay",
        }
    }

    /// Pass kind reported in FrameGraph diagnostics (`"compute"` or `"render"`).
    pub const fn kind(self) -> &'static str {
        match self {
            Self::PreCompute | Self::VertexDeform => "compute",
            Self::PreShadow
            | Self::Opaque
            | Self::SkyAndAtmosphere
            | Self::Water
            | Self::Translucent
            | Self::PostLinear
            | Self::Overlay => "render",
        }
    }
}

impl fmt::Display for RenderStage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Device and target-format context passed during plugin creation, resize, and per-frame prepare.
#[derive(Clone, Copy)]
pub struct GpuCtx<'a> {
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
    pub hdr_format: wgpu::TextureFormat,
    pub depth_format: wgpu::TextureFormat,
    pub extent: [u32; 2],
}

/// Read-only per-frame camera, lighting, weather, and timing snapshot passed to
/// [`RenderPluginInstance::prepare`].
#[derive(Clone, Copy, Debug)]
pub struct FrameView<'a> {
    pub clip: Mat4,
    pub previous_clip: Mat4,
    pub inverse_clip: Mat4,
    pub eye: Vec3,
    pub sun_dir: Vec3,
    pub sun_strength: f32,
    pub weather: Vec4,
    pub storm: Vec4,
    pub screen: Vec4,
    pub time_seconds: f32,
    pub dt: f32,
    pub tick: u32,
    pub alpha: f32,
    pub gpu_frame: u32,
    pub reset: bool,
    pub camera_cut: bool,
    pub compact_profile: bool,
    pub offline: bool,
    /// Optional borrowed reference to the active project metadata (terrain, environment, configs).
    pub project: Option<&'a world::Project>,
}

impl Default for FrameView<'_> {
    fn default() -> Self {
        Self {
            clip: Mat4::IDENTITY,
            previous_clip: Mat4::IDENTITY,
            inverse_clip: Mat4::IDENTITY,
            eye: Vec3::ZERO,
            sun_dir: Vec3::Y,
            sun_strength: 1.0,
            weather: Vec4::ZERO,
            storm: Vec4::ZERO,
            screen: Vec4::new(1.0, 1.0, 1.0, 1.0),
            time_seconds: 0.0,
            dt: 0.0,
            tick: 0,
            alpha: 1.0,
            gpu_frame: 0,
            reset: false,
            camera_cut: false,
            compact_profile: false,
            offline: false,
            project: None,
        }
    }
}

/// Direct typed borrows of core renderer GPU resources passed to
/// [`RenderPluginInstance::encode`].
///
/// All references borrow live renderer objects with zero marshalling or intermediate copies.
#[derive(Clone, Copy)]
pub struct RenderPassCtx<'a> {
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
    pub frame_uniform: &'a wgpu::Buffer,
    pub hdr_color_view: &'a wgpu::TextureView,
    pub hdr_color_texture: &'a wgpu::Texture,
    pub depth_view: &'a wgpu::TextureView,
    pub depth_texture: &'a wgpu::Texture,
    pub motion_view: &'a wgpu::TextureView,
    pub sampler_repeat: &'a wgpu::Sampler,
    pub sampler_clamp: &'a wgpu::Sampler,
    pub shadow_near_view: Option<&'a wgpu::TextureView>,
    pub shadow_far_view: Option<&'a wgpu::TextureView>,
    pub shadow_filter_sampler: Option<&'a wgpu::Sampler>,
    pub lights_buffer: Option<&'a wgpu::Buffer>,
    pub light_clusters_buffer: Option<&'a wgpu::Buffer>,
    pub box_bvh_buffer: Option<&'a wgpu::Buffer>,
    pub vertex_delta_buffer: Option<&'a wgpu::Buffer>,
    pub extent: [u32; 2],
}

/// Live per-renderer GPU instance of an active compiled render plugin.
///
/// Uses [`wgpu::WasmNotSendSync`] so instances are `Send + Sync` on all native targets
/// while remaining compatible with `wgpu`'s single-threaded WebGPU handles on `wasm32`.
pub trait RenderPluginInstance: wgpu::WasmNotSendSync {
    /// Stable plugin identifier matching the entry in `project.game.plugin_configs`.
    fn id(&self) -> PluginId;

    /// Render stages in which [`Self::encode`] should be invoked.
    fn stages(&self) -> &'static [RenderStage];

    /// Called once per frame before pass encoding to upload uniforms/buffers from typed
    /// simulation state and frame camera data.
    fn prepare(&mut self, gpu: &GpuCtx<'_>, sim: Option<&dyn PluginState>, frame: &FrameView<'_>);

    /// Record compute or render passes for `stage` into `encoder`.
    fn encode(
        &mut self,
        stage: RenderStage,
        encoder: &mut wgpu::CommandEncoder,
        ctx: &RenderPassCtx<'_>,
    );

    /// Called whenever the renderer's internal render targets are resized or recreated.
    fn resize(&mut self, _gpu: &GpuCtx<'_>, _extent: [u32; 2]) {}

    /// Optional structured diagnostics payload included in FrameGraph and renderer reports.
    fn report(&self) -> Value {
        Value::Null
    }
}

/// Compiled-in render plugin factory registered at target startup.
pub trait RenderPlugin: Send + Sync + 'static {
    /// Stable plugin identifier matching `project.game.plugin_configs` and its paired `SimPlugin`.
    fn id(&self) -> PluginId;

    /// Render stages this plugin participates in when active.
    fn stages(&self) -> &'static [RenderStage];

    /// Allocate pipelines and GPU resources for an active project.
    /// Never called when `self.id()` is absent from `project.game.plugin_configs`.
    fn create(
        &self,
        gpu: &GpuCtx<'_>,
        project: &world::Project,
    ) -> Result<Box<dyn RenderPluginInstance>, String>;
}

/// Deterministic, ordered registry of compiled-in [`RenderPlugin`] factories.
#[derive(Default, Clone)]
pub struct RenderPluginRegistry {
    plugins: BTreeMap<PluginId, Arc<dyn RenderPlugin>>,
    order: Vec<PluginId>,
}

impl RenderPluginRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register<P: RenderPlugin>(&mut self, plugin: P) -> Result<(), String> {
        self.register_arc(Arc::new(plugin))
    }

    pub fn register_arc(&mut self, plugin: Arc<dyn RenderPlugin>) -> Result<(), String> {
        let id = plugin.id();
        if self.plugins.contains_key(id) {
            return Err(format!("duplicate render plugin registration: {id}"));
        }
        self.plugins.insert(id, plugin);
        self.order = self.plugins.keys().copied().collect();
        Ok(())
    }

    pub fn get(&self, id: &str) -> Option<&Arc<dyn RenderPlugin>> {
        self.plugins.get(id)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Arc<dyn RenderPlugin>> {
        self.order.iter().filter_map(|id| self.plugins.get(id))
    }

    pub fn ids(&self) -> &[PluginId] {
        &self.order
    }

    pub fn len(&self) -> usize {
        self.plugins.len()
    }

    pub fn is_empty(&self) -> bool {
        self.plugins.is_empty()
    }

    /// Return only the registered plugins whose IDs are enabled in `project.game.plugin_configs`.
    /// Dormant plugins are skipped so they allocate zero GPU resources.
    pub fn active_plugins<'a>(&'a self, project: &world::Project) -> Vec<&'a Arc<dyn RenderPlugin>> {
        self.iter()
            .filter(|plugin| project.game.plugin_configs.contains_key(plugin.id()))
            .collect()
    }

    /// Instantiate GPU plugin instances strictly for active plugins in `project.game.plugin_configs`.
    pub fn instantiate_active(
        &self,
        gpu: &GpuCtx<'_>,
        project: &world::Project,
    ) -> Result<Vec<Box<dyn RenderPluginInstance>>, String> {
        let mut instances = Vec::new();
        for plugin in self.active_plugins(project) {
            instances.push(plugin.create(gpu, project)?);
        }
        Ok(instances)
    }
}

fn global_store() -> &'static RwLock<RenderPluginRegistry> {
    static GLOBAL: OnceLock<RwLock<RenderPluginRegistry>> = OnceLock::new();
    GLOBAL.get_or_init(|| RwLock::new(RenderPluginRegistry::new()))
}

/// Register a compiled-in [`RenderPlugin`] globally (idempotent for duplicate IDs during startup).
pub fn register_global_render_plugin<P: RenderPlugin>(plugin: P) {
    let mut reg = global_store().write().expect("render plugin registry lock");
    if reg.get(plugin.id()).is_none() {
        reg.register(plugin)
            .expect("valid compiled render plugin registration");
    }
}

/// Snapshot of all globally registered compiled [`RenderPlugin`]s.
pub fn global_render_registry() -> RenderPluginRegistry {
    global_store()
        .read()
        .expect("render plugin registry lock")
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct DummyInstance {
        id: PluginId,
        stages: &'static [RenderStage],
        report: Value,
    }

    impl RenderPluginInstance for DummyInstance {
        fn id(&self) -> PluginId {
            self.id
        }

        fn stages(&self) -> &'static [RenderStage] {
            self.stages
        }

        fn prepare(
            &mut self,
            _gpu: &GpuCtx<'_>,
            _sim: Option<&dyn PluginState>,
            _frame: &FrameView<'_>,
        ) {
        }

        fn encode(
            &mut self,
            _stage: RenderStage,
            _encoder: &mut wgpu::CommandEncoder,
            _ctx: &RenderPassCtx<'_>,
        ) {
        }

        fn report(&self) -> Value {
            self.report.clone()
        }
    }

    struct DummyPlugin {
        id: PluginId,
        stages: &'static [RenderStage],
        create_calls: Arc<AtomicUsize>,
    }

    impl DummyPlugin {
        fn new(id: PluginId, stages: &'static [RenderStage]) -> Self {
            Self {
                id,
                stages,
                create_calls: Arc::new(AtomicUsize::new(0)),
            }
        }
    }

    impl RenderPlugin for DummyPlugin {
        fn id(&self) -> PluginId {
            self.id
        }

        fn stages(&self) -> &'static [RenderStage] {
            self.stages
        }

        fn create(
            &self,
            _gpu: &GpuCtx<'_>,
            _project: &world::Project,
        ) -> Result<Box<dyn RenderPluginInstance>, String> {
            self.create_calls.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(DummyInstance {
                id: self.id,
                stages: self.stages,
                report: json!({"ok": true}),
            }))
        }
    }

    #[test]
    fn registry_registers_and_orders_deterministically() {
        let mut reg = RenderPluginRegistry::new();
        assert!(reg.is_empty());
        assert_eq!(reg.len(), 0);

        reg.register(DummyPlugin::new(
            "pe-ocean",
            &[RenderStage::PreCompute, RenderStage::Water],
        ))
        .unwrap();
        reg.register(DummyPlugin::new(
            "pe-atmosphere",
            &[RenderStage::SkyAndAtmosphere],
        ))
        .unwrap();

        assert!(!reg.is_empty());
        assert_eq!(reg.len(), 2);
        assert_eq!(reg.ids(), &["pe-atmosphere", "pe-ocean"]);
        assert_eq!(
            reg.iter().map(|p| p.id()).collect::<Vec<_>>(),
            vec!["pe-atmosphere", "pe-ocean"]
        );
        assert_eq!(
            reg.get("pe-ocean").unwrap().stages(),
            &[RenderStage::PreCompute, RenderStage::Water]
        );
        assert!(reg.get("pe-missing").is_none());
    }

    #[test]
    fn registry_rejects_duplicate_registration() {
        let mut reg = RenderPluginRegistry::new();
        reg.register(DummyPlugin::new("pe-ocean", &[RenderStage::Water]))
            .unwrap();

        let err = reg
            .register(DummyPlugin::new("pe-ocean", &[RenderStage::PostLinear]))
            .unwrap_err();
        assert!(err.contains("duplicate"));
        assert!(err.contains("pe-ocean"));
        assert_eq!(reg.len(), 1);
        assert_eq!(reg.get("pe-ocean").unwrap().stages(), &[RenderStage::Water]);
    }

    #[test]
    fn dormant_plugins_filtered_by_project_plugin_configs() {
        let mut reg = RenderPluginRegistry::new();
        let ocean = DummyPlugin::new("pe-ocean", &[RenderStage::PreCompute, RenderStage::Water]);
        let ocean_calls = ocean.create_calls.clone();
        let atmo = DummyPlugin::new("pe-atmosphere", &[RenderStage::SkyAndAtmosphere]);
        let foliage = DummyPlugin::new("pe-foliage", &[RenderStage::VertexDeform, RenderStage::Opaque]);

        reg.register(ocean).unwrap();
        reg.register(atmo).unwrap();
        reg.register(foliage).unwrap();

        let mut project = world::fixtures::example();
        assert!(project.game.plugin_configs.is_empty());
        assert!(reg.active_plugins(&project).is_empty());

        project
            .game
            .plugin_configs
            .insert("pe-ocean".into(), json!({"seaLevel": 0.0}));
        let active_ids: Vec<_> = reg.active_plugins(&project).into_iter().map(|p| p.id()).collect();
        assert_eq!(active_ids, vec!["pe-ocean"]);

        project
            .game
            .plugin_configs
            .insert("pe-atmosphere".into(), json!({"clouds": true}));
        let active_ids: Vec<_> = reg.active_plugins(&project).into_iter().map(|p| p.id()).collect();
        assert_eq!(active_ids, vec!["pe-atmosphere", "pe-ocean"]);
        assert_eq!(ocean_calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn render_stage_ordering_is_canonical() {
        let expected = [
            RenderStage::PreCompute,
            RenderStage::VertexDeform,
            RenderStage::PreShadow,
            RenderStage::Opaque,
            RenderStage::SkyAndAtmosphere,
            RenderStage::Water,
            RenderStage::Translucent,
            RenderStage::PostLinear,
            RenderStage::Overlay,
        ];
        assert_eq!(RenderStage::ALL, expected);

        for pair in RenderStage::ALL.windows(2) {
            assert!(
                pair[0] < pair[1],
                "expected {:?} < {:?}",
                pair[0],
                pair[1]
            );
        }

        let mut shuffled = vec![
            RenderStage::Overlay,
            RenderStage::Water,
            RenderStage::PreCompute,
            RenderStage::Translucent,
            RenderStage::Opaque,
            RenderStage::PreShadow,
            RenderStage::PostLinear,
            RenderStage::VertexDeform,
            RenderStage::SkyAndAtmosphere,
        ];
        shuffled.sort();
        assert_eq!(shuffled, expected);

        let names: std::collections::BTreeSet<_> =
            RenderStage::ALL.iter().map(|s| s.name()).collect();
        assert_eq!(names.len(), RenderStage::ALL.len());
        assert_eq!(RenderStage::PreCompute.kind(), "compute");
        assert_eq!(RenderStage::VertexDeform.kind(), "compute");
        assert_eq!(RenderStage::Water.kind(), "render");
        assert_eq!(RenderStage::Overlay.kind(), "render");
    }

    #[test]
    fn global_registry_registration_is_idempotent() {
        const TEST_ID: PluginId = "__test_global_render_plugin__";
        register_global_render_plugin(DummyPlugin::new(TEST_ID, &[RenderStage::PostLinear]));
        register_global_render_plugin(DummyPlugin::new(TEST_ID, &[RenderStage::Overlay]));

        let reg = global_render_registry();
        let entry = reg.get(TEST_ID).expect("registered globally");
        // First registration wins; duplicate call is a safe no-op.
        assert_eq!(entry.stages(), &[RenderStage::PostLinear]);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn native_traits_are_send_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<Box<dyn RenderPluginInstance>>();
        assert_send_sync::<Arc<dyn RenderPlugin>>();
        assert_send_sync::<RenderPluginRegistry>();
    }
}
