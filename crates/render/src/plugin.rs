//! Native compiled render plugin contracts for PsychoEngine (Tier 1 plugin crates).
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

/// Link a plugin WGSL shader source against PsychoEngine's core `@group(0)` header
/// (`global.wgsl`, plus clustered local lights, sun cascades, and proxy tracing when
/// `with_shadows` is `true`).
pub fn link_shader(wgsl: &str, with_shadows: bool) -> String {
    crate::gpu::shader_source::link(wgsl, with_shadows)
}

/// Build the core `@group(0)` [`wgpu::BindGroupLayout`] shared by native render plugins.
///
/// Covers every core frame, sky, cloud-shadow, sun-cascade, local-light-cluster,
/// light-profile, proxy-BVH, and DDGI-probe binding declared by `link_shader(..., true)`.
pub fn create_plugin_frame_bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    use wgpu::{
        BindGroupLayoutEntry, BindingType, BufferBindingType, SamplerBindingType, ShaderStages,
        TextureSampleType, TextureViewDimension,
    };
    let vfc = ShaderStages::VERTEX | ShaderStages::FRAGMENT | ShaderStages::COMPUTE;
    let fc = ShaderStages::FRAGMENT | ShaderStages::COMPUTE;
    let uniform = |binding, visibility| BindGroupLayoutEntry {
        binding,
        visibility,
        ty: BindingType::Buffer {
            ty: BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    let storage_ro = |binding, visibility| BindGroupLayoutEntry {
        binding,
        visibility,
        ty: BindingType::Buffer {
            ty: BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    let tex2d = |binding, sample_type, view_dimension| BindGroupLayoutEntry {
        binding,
        visibility: fc,
        ty: BindingType::Texture {
            sample_type,
            view_dimension,
            multisampled: false,
        },
        count: None,
    };
    let sampler = |binding, ty| BindGroupLayoutEntry {
        binding,
        visibility: fc,
        ty: BindingType::Sampler(ty),
        count: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("plugin frame group 0"),
        entries: &[
            uniform(0, vfc),
            sampler(3, SamplerBindingType::Comparison),
            storage_ro(6, fc),
            storage_ro(13, fc),
            tex2d(
                22,
                TextureSampleType::Float { filterable: true },
                TextureViewDimension::D2,
            ),
            sampler(23, SamplerBindingType::Filtering),
            storage_ro(28, fc),
            storage_ro(29, fc),
            tex2d(33, TextureSampleType::Depth, TextureViewDimension::D2Array),
            sampler(34, SamplerBindingType::Comparison),
            tex2d(37, TextureSampleType::Depth, TextureViewDimension::D2Array),
            tex2d(39, TextureSampleType::Depth, TextureViewDimension::D2Array),
            uniform(44, fc),
            tex2d(
                45,
                TextureSampleType::Float { filterable: true },
                TextureViewDimension::D2Array,
            ),
            uniform(46, fc),
            tex2d(
                47,
                TextureSampleType::Float { filterable: true },
                TextureViewDimension::D2,
            ),
        ],
    })
}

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
    pub frame_bind_group_layout: &'a wgpu::BindGroupLayout,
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
    /// The picture starts over: a camera cut, another size or anything `restart` stands for.
    /// What a plugin gathers per pixel over several frames is no longer valid.
    pub reset: bool,
    pub camera_cut: bool,
    /// The game on screen is at another moment than it would be by playing on: after a rewind, a
    /// jump of more than a second or a change of level. What a plugin moves on from tick to tick in
    /// the world, such as fire or foam, starts over. It goes on through a camera cut. Films and
    /// stills set it with `reset`.
    pub restart: bool,
    pub compact_profile: bool,
    pub offline: bool,
    /// How far the origin of a streamed world has moved since the level opened, in metres. A place
    /// that the plugin keeps from frame to frame, on the graphics card or beside it, moves by the
    /// difference to the `origin` it was made with. Several moves, a seek or a rollback can lie
    /// between two frames. A place in the opening frame, like one in the settings, is this far off.
    /// Shaders read the same from `f.origin`.
    pub origin: Vec3,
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
            restart: false,
            compact_profile: false,
            offline: false,
            origin: Vec3::ZERO,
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
    pub frame_bind_group: &'a wgpu::BindGroup,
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

    /// Optional GPU storage buffer (`array<vec4f, 256>`, 4096 B) providing bounded-water records
    /// for core GPU particle water-immersion checks.
    fn water_records_buffer(&self) -> Option<&wgpu::Buffer> {
        None
    }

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

    /// Whether this render plugin should be instantiated for `project`
    /// (default: enabled in `project.game.plugin_configs`).
    fn is_active(&self, project: &world::Project) -> bool {
        project.game.plugin_configs.contains_key(self.id())
    }

    /// Allocate pipelines and GPU resources for an active project.
    /// Never called when [`Self::is_active`] returns `false`.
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

    /// Return only the registered plugins for which [`RenderPlugin::is_active`] returns `true`.
    /// Dormant plugins are skipped so they allocate zero GPU resources.
    pub fn active_plugins<'a>(&'a self, project: &world::Project) -> Vec<&'a Arc<dyn RenderPlugin>> {
        self.iter()
            .filter(|plugin| plugin.is_active(project))
            .collect()
    }

    /// Instantiate GPU plugin instances strictly for plugins where [`RenderPlugin::is_active`] is `true`.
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

    #[test]
    fn custom_is_active_controls_activation_for_legacy_water_projects() {
        struct LegacyOceanRenderPlugin;
        impl RenderPlugin for LegacyOceanRenderPlugin {
            fn id(&self) -> PluginId {
                "ocean"
            }
            fn stages(&self) -> &'static [RenderStage] {
                &[RenderStage::PreCompute, RenderStage::Water]
            }
            fn is_active(&self, project: &world::Project) -> bool {
                project.game.plugin_configs.contains_key(self.id())
                    || project.game.terrain().water != world::Water::Dry
            }
            fn create(
                &self,
                _gpu: &GpuCtx<'_>,
                _project: &world::Project,
            ) -> Result<Box<dyn RenderPluginInstance>, String> {
                Ok(Box::new(DummyInstance {
                    id: self.id(),
                    stages: self.stages(),
                    report: Value::Null,
                }))
            }
        }

        let mut reg = RenderPluginRegistry::new();
        reg.register(LegacyOceanRenderPlugin).unwrap();

        let mut project = world::fixtures::example();
        project.game.terrain = Some(world::Terrain {
            water: world::Water::Dry,
            ..world::Terrain::default()
        });
        assert!(reg.active_plugins(&project).is_empty());

        project.game.terrain.as_mut().unwrap().water = world::Water::Sea;
        let ids: Vec<_> = reg.active_plugins(&project).into_iter().map(|p| p.id()).collect();
        assert_eq!(ids, vec!["ocean"]);
    }

    #[test]
    fn link_shader_with_core_group0_lighting_validates_and_matches_layout() {
        let sample_wgsl = r#"
@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> @builtin(position) vec4f {
    let uv = vec2f(f32((vid << 1u) & 2u), f32(vid & 2u));
    let _ray = normalize(camera_ray(uv));
    return vec4f(uv * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let uv = pos.xy / max(f.screen.xy, vec2f(1.0));
    let p = f.eye.xyz + normalize(camera_ray(uv)) * 10.0;
    let n = vec3f(0.0, 1.0, 0.0);
    let sun_vis = umbra(p, n, true, pos.xy) * cloud_shadow(p);
    var lit = sky_light(n) * 0.25 + sunlight() * sun_vis + indirect(p, n) * 0.1;
    if (f.counts.z > 0u) {
        let list = lamp_list(p);
        for (var i = 0u; i < list.count; i++) {
            let inc = local_light(lamp_at(list, i), p, n, n);
            lit += inc.radiance * inc.cosine;
        }
    }
    let trans = aerial_transmittance(f.eye.xyz, p, 10.0);
    let _clip_uv = uv_for(f.clip * vec4f(p, 1.0));
    return vec4f(lit * trans, 10.0);
}
"#;
        let linked = link_shader(sample_wgsl, true);
        let module = naga::front::wgsl::parse_str(&linked)
            .unwrap_or_else(|e| panic!("linked plugin WGSL parse error:\n{}", e.emit_to_string(&linked)));
        let mut validator = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        );
        validator
            .validate(&module)
            .unwrap_or_else(|e| panic!("linked plugin WGSL validation error:\n{}", e.emit_to_string(&linked)));

        // Also validate pipeline creation against create_plugin_frame_bind_group_layout on real wgpu when available.
        #[cfg(not(target_arch = "wasm32"))]
        {
            use std::task::{Context, Poll, Wake, Waker};
            struct NoopWake;
            impl Wake for NoopWake {
                fn wake(self: Arc<Self>) {}
            }
            fn wait<F: std::future::Future>(f: F) -> F::Output {
                let mut f = std::pin::pin!(f);
                let waker = Waker::from(Arc::new(NoopWake));
                let mut cx = Context::from_waker(&waker);
                loop {
                    if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                        return v;
                    }
                    std::thread::yield_now();
                }
            }
            let instance = wgpu::Instance::default();
            if let Ok(adapter) = wait(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
                && let Ok((device, _queue)) = wait(adapter.request_device(&wgpu::DeviceDescriptor::default()))
            {
                let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
                let group0_layout = create_plugin_frame_bind_group_layout(&device);
                let pipe_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("plugin group0 test pipeline layout"),
                    bind_group_layouts: &[Some(&group0_layout)],
                    immediate_size: 0,
                });
                let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("plugin group0 test shader"),
                    source: wgpu::ShaderSource::Wgsl(linked.into()),
                });
                let _pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("plugin group0 test pipeline"),
                    layout: Some(&pipe_layout),
                    vertex: wgpu::VertexState {
                        module: &shader,
                        entry_point: Some("vs_main"),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    primitive: Default::default(),
                    depth_stencil: None,
                    multisample: Default::default(),
                    fragment: Some(wgpu::FragmentState {
                        module: &shader,
                        entry_point: Some("fs_main"),
                        compilation_options: Default::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: wgpu::TextureFormat::Rgba16Float,
                            blend: None,
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                    }),
                    multiview_mask: None,
                    cache: None,
                });
                assert!(
                    wait(scope.pop()).is_none(),
                    "plugin pipeline with core group 0 layout failed wgpu validation"
                );
            }
        }
    }
}
