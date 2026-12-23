//! Compiled GPU particle emitter, billboard/ribbon/spark, and stateful ping-pong
//! simulation host (`VfxParticleHost`) implementing `::render::particles`.
//!
//! Owns `emission.wgsl`, `particles.wgsl`, and `particle_lamps.wgsl`, registering
//! with core `render` via `pe_vfx::register_render()`.

pub mod effects;
pub mod emission;

use ::render::{
    gpu::{self, HDR, buf, sample, tex},
    particles::{
        DustBindCtx, ParticleGroups, ParticleHeld, ParticleHeldHandle, ParticleHost,
        ParticlePipelinesHandle, ParticleSystemHandle,
    },
    rig::View,
    timing::Timer,
};
use glam::Vec3;
use serde_json::Value;
use std::any::Any;
use std::sync::OnceLock;
use wgpu::{
    self as w, BindGroup, Buffer, CommandEncoder, ComputePipeline, Device, Queue, RenderPipeline,
    ShaderModule, TextureFormat, TextureView,
};

/// Embedded WGSL source for analytic & stateful GPU particle simulation compute passes.
pub const EMISSION_WGSL: &str = include_str!("../../shaders/emission.wgsl");
/// Embedded WGSL source for world-space particle billboards, ribbons, sparks, and ground marks.
pub const PARTICLES_WGSL: &str = include_str!("../../shaders/particles.wgsl");
/// Embedded WGSL lamp-lighting snippet linked into `particles.wgsl` when `sceneLight` is used.
pub const PARTICLE_LAMPS_WGSL: &str = include_str!("../../shaders/particle_lamps.wgsl");

/// `particles.wgsl` linked for a scene with an emitter lit by scene lamps.
pub fn scene_lit_particles() -> String {
    let none = "fn dust_lamps(p:vec3f)->vec3f{return vec3f(0.);}";
    assert_eq!(
        PARTICLES_WGSL.matches(none).count(),
        1,
        "one lamp function to replace"
    );
    gpu::shader_source::link(&PARTICLES_WGSL.replace(none, PARTICLE_LAMPS_WGSL), true)
}

/// Particles drawn into the scene before temporal resolve, or into a post-temporal overlay layer.
struct ParticleShaderPair {
    scene: RenderPipeline,
    layer: RenderPipeline,
}

impl ParticleShaderPair {
    fn new(d: &Device, module: &ShaderModule) -> Self {
        Self {
            scene: gpu::raster(d, module, "particle", Some("dust"), &[HDR], false),
            layer: gpu::raster(
                d,
                module,
                "particle_layer",
                Some("dust_layer"),
                &[HDR, TextureFormat::R8Unorm],
                false,
            ),
        }
    }
}

/// Compiled compute and render pipelines for GPU particle emission, stateful simulation,
/// and billboard/ribbon/spark drawing.
pub struct VfxParticlePipelines {
    pub(crate) simulate: ComputePipeline,
    pub(crate) simulate_stateful: emission::StatefulPipelines,
    dust: ParticleShaderPair,
    /// Lazily compiled scene-lit variants linked with `particle_lamps.wgsl`.
    dust_lit: OnceLock<ParticleShaderPair>,
}

impl VfxParticlePipelines {
    pub fn new(d: &Device) -> Self {
        let fx = gpu::shader(d, "eye and ground particles", PARTICLES_WGSL, false);
        let emission_mod = gpu::shader(d, "particle trajectories", EMISSION_WGSL, false);
        Self {
            simulate: gpu::cs(d, &emission_mod, "emit_particles"),
            simulate_stateful: emission::StatefulPipelines::new(d, &emission_mod),
            dust: ParticleShaderPair::new(d, &fx),
            dust_lit: OnceLock::new(),
        }
    }

    fn dust_pair(&self, device: &Device, scene_lit: bool) -> &ParticleShaderPair {
        if !scene_lit {
            return &self.dust;
        }
        self.dust_lit.get_or_init(|| {
            let module = device.create_shader_module(w::ShaderModuleDescriptor {
                label: Some("scene-lit particles"),
                source: w::ShaderSource::Wgsl(scene_lit_particles().into()),
            });
            ParticleShaderPair::new(device, &module)
        })
    }
}

impl ParticlePipelinesHandle for VfxParticlePipelines {
    fn scene_pipeline(&self, device: &Device, scene_lit: bool) -> &RenderPipeline {
        &self.dust_pair(device, scene_lit).scene
    }

    fn layer_pipeline(&self, device: &Device, scene_lit: bool) -> &RenderPipeline {
        &self.dust_pair(device, scene_lit).layer
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// Cinema lead-in snapshot of stateful GPU particles owned by `pe-vfx`.
pub struct VfxParticleHeld(pub(crate) emission::Held);

// On single-threaded `wasm32-unknown-unknown` (without atomics/threads), wgpu handles
// are single-thread-affine while `ParticleHeldHandle` requires `Send + Sync + 'static`.
// On native targets, `emission::Held` is statically verified `Send + Sync` without `unsafe`.
#[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
unsafe impl Send for VfxParticleHeld {}
#[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
unsafe impl Sync for VfxParticleHeld {}

impl ParticleHeldHandle for VfxParticleHeld {
    fn bytes(&self) -> usize {
        self.0.bytes()
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// Per-level GPU particle emitter and stateful ping-pong simulation subsystem.
pub struct VfxParticleSystem {
    effects: effects::Effects,
}

impl VfxParticleSystem {
    pub fn new(d: &Device, project: &world::Project, compact: bool) -> Self {
        Self {
            effects: effects::Effects::new(d, project, compact),
        }
    }
}

impl ParticleSystemHandle for VfxParticleSystem {
    fn buffer(&self) -> &Buffer {
        &self.effects.buffer
    }

    fn marks(&self) -> u32 {
        self.effects.marks()
    }

    fn sprites(&self) -> u32 {
        self.effects.sprites()
    }

    fn airborne(&self) -> bool {
        self.effects.airborne()
    }

    fn count(&self) -> u32 {
        self.effects.count
    }

    fn sim_count(&self) -> u32 {
        self.effects.simulation.count
    }

    fn scene_lit(&self) -> bool {
        self.effects.simulation.scene_lit
    }

    fn remembers(&self) -> bool {
        self.effects.simulation.remembers()
    }

    fn collides(&self) -> bool {
        self.effects.simulation.collides()
    }

    fn has_stateful(&self) -> bool {
        self.effects.simulation.has_stateful()
    }

    fn bytes(&self) -> usize {
        self.effects.bytes()
    }

    fn report(&self, clock: Option<&Timer>) -> Value {
        self.effects.report(clock)
    }

    fn enter(&mut self, world: u32, fresh: bool, origin: Vec3) -> bool {
        self.effects.simulation.enter(world, fresh, origin)
    }

    fn hold(&self, device: &Device, encoder: &mut CommandEncoder) -> ParticleHeld {
        ParticleHeld::new(VfxParticleHeld(
            self.effects.simulation.hold(device, encoder),
        ))
    }

    fn resume(&mut self, world: u32, held: &ParticleHeld, encoder: &mut CommandEncoder) {
        if let Some(held) = held.downcast_ref::<VfxParticleHeld>() {
            self.effects.simulation.resume(world, &held.0, encoder);
        }
    }

    fn prepare(
        &mut self,
        queue: &Queue,
        state: &world::State,
        view: View,
        t: f32,
        alpha: f32,
        wind: f32,
        rain: f32,
        snow: f32,
        enabled: bool,
        depth_collision: bool,
    ) {
        self.effects
            .prepare(queue, state, view, t, alpha, wind, rain, snow, enabled);
        let offset = self.effects.count;
        self.effects.simulation.prepare_with_depth_flag(
            queue,
            state,
            t,
            alpha,
            enabled,
            offset,
            depth_collision,
        );
    }

    fn create_simulate_bindings(
        &self,
        device: &Device,
        programs: &dyn ParticlePipelinesHandle,
        uniform: &Buffer,
        water_records: &Buffer,
    ) -> Option<BindGroup> {
        let programs = programs.as_any().downcast_ref::<VfxParticlePipelines>()?;
        Some(self.effects.simulation.bindings(
            device,
            &programs.simulate,
            uniform,
            &self.effects.buffer,
            water_records,
        ))
    }

    fn create_dust_groups(
        &self,
        device: &Device,
        programs: &dyn ParticlePipelinesHandle,
        ctx: &DustBindCtx<'_>,
    ) -> ParticleGroups {
        let scene_lit = self.effects.simulation.scene_lit;
        let mut list = vec![
            buf(0, ctx.uniform),
            buf(1, &self.effects.buffer),
            tex(3, ctx.noise),
            sample(4, ctx.tile_sampler),
            tex(22, ctx.sky_refl),
            sample(23, ctx.tile_sampler),
        ];
        if scene_lit {
            list.extend([
                buf(13, ctx.acceleration),
                buf(28, ctx.lights),
                buf(29, ctx.cluster_words),
                tex(33, ctx.local_shadow),
                sample(34, ctx.shadow_filter),
                buf(44, ctx.local_book),
                tex(45, ctx.local_profiles),
                buf(46, ctx.local_tables),
            ]);
        }
        let scene_pipe = programs.scene_pipeline(device, scene_lit);
        let layer_pipe = programs.layer_pipeline(device, scene_lit);
        let mut scene_entries = list.clone();
        scene_entries.push(tex(2, ctx.depth));
        let mut layer_entries = list;
        layer_entries.push(tex(2, ctx.depth));
        layer_entries.push(tex(5, ctx.water));
        ParticleGroups {
            scene: gpu::group(device, scene_pipe, &scene_entries),
            layer: gpu::group(device, layer_pipe, &layer_entries),
        }
    }

    fn record_analytic(
        &self,
        device: &Device,
        encoder: &mut CommandEncoder,
        programs: &dyn ParticlePipelinesHandle,
        simulate_bg: Option<&BindGroup>,
        timer: Option<&Timer>,
        frame: u32,
        read_only: bool,
    ) {
        let (Some(programs), Some(bg)) = (
            programs.as_any().downcast_ref::<VfxParticlePipelines>(),
            simulate_bg,
        ) else {
            return;
        };
        self.effects.simulation.record(
            device,
            encoder,
            &programs.simulate,
            bg,
            timer,
            frame,
            read_only,
        );
    }

    fn record_stateful(
        &self,
        device: &Device,
        encoder: &mut CommandEncoder,
        programs: &dyn ParticlePipelinesHandle,
        uniform: &Buffer,
        acceleration: &Buffer,
        depth_view: &TextureView,
        water_records: &Buffer,
        timer: Option<&Timer>,
        frame: u32,
        read_only: bool,
        advance: bool,
    ) {
        let Some(programs) = programs.as_any().downcast_ref::<VfxParticlePipelines>() else {
            return;
        };
        self.effects.simulation.record_stateful(
            device,
            encoder,
            &programs.simulate_stateful,
            uniform,
            &self.effects.buffer,
            acceleration,
            depth_view,
            water_records,
            timer,
            frame,
            read_only,
            advance,
        );
    }
}

/// Zero-sized compiled GPU particle & stateful simulation backend registered by `pe-vfx`.
#[derive(Clone, Copy, Debug, Default)]
pub struct VfxParticleHost;

impl ParticleHost for VfxParticleHost {
    fn create_pipelines(&self, device: &Device) -> Box<dyn ParticlePipelinesHandle> {
        Box::new(VfxParticlePipelines::new(device))
    }

    fn create_system(
        &self,
        device: &Device,
        project: &world::Project,
        compact: bool,
    ) -> Box<dyn ParticleSystemHandle> {
        Box::new(VfxParticleSystem::new(device, project, compact))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use naga::valid::{Capabilities, ValidationFlags, Validator};
    use std::collections::BTreeMap;

    #[derive(Default, Clone, Copy, PartialEq, Debug)]
    struct Counts {
        sampled: usize,
        samplers: usize,
        storage: usize,
        storage_textures: usize,
        uniforms: usize,
        largest_uniform: u32,
    }

    fn survey(name: &str, src: &str) -> BTreeMap<String, (Counts, Vec<(u32, String)>)> {
        let module = naga::front::wgsl::parse_str(src)
            .unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(src)));
        let info = Validator::new(ValidationFlags::all(), Capabilities::CUBE_ARRAY_TEXTURES)
            .validate(&module)
            .unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(src)));
        let mut layouter = naga::proc::Layouter::default();
        layouter.update(module.to_ctx()).unwrap();
        let mut out = BTreeMap::new();
        for (index, entry) in module.entry_points.iter().enumerate() {
            let reads = info.get_entry_point(index);
            let mut c = Counts::default();
            let mut list = vec![];
            for (h, g) in module.global_variables.iter() {
                let Some(binding) = g.binding.as_ref() else {
                    continue;
                };
                if reads[h].is_empty() {
                    continue;
                }
                let kind = match (&module.types[g.ty].inner, g.space) {
                    (
                        naga::TypeInner::Image {
                            class: naga::ImageClass::Storage { .. },
                            ..
                        },
                        _,
                    ) => {
                        c.storage_textures += 1;
                        "storage texture".to_string()
                    }
                    (
                        naga::TypeInner::Image {
                            dim,
                            arrayed,
                            class,
                            ..
                        },
                        _,
                    ) => {
                        c.sampled += 1;
                        let depth = matches!(class, naga::ImageClass::Depth { .. });
                        format!(
                            "{}{:?}{}",
                            if depth { "depth " } else { "" },
                            dim,
                            if *arrayed { " array" } else { "" }
                        )
                    }
                    (naga::TypeInner::Sampler { comparison }, _) => {
                        c.samplers += 1;
                        if *comparison {
                            "comparison sampler"
                        } else {
                            "sampler"
                        }
                        .to_string()
                    }
                    (_, naga::AddressSpace::Uniform) => {
                        c.uniforms += 1;
                        let size = layouter[g.ty].size;
                        c.largest_uniform = c.largest_uniform.max(size);
                        format!("uniform {size} B")
                    }
                    (_, naga::AddressSpace::Storage { access }) => {
                        c.storage += 1;
                        let size = layouter[g.ty].size;
                        let write = access.contains(naga::StorageAccess::STORE);
                        format!(
                            "storage{} {}",
                            if write { " read-write" } else { "" },
                            if size == 0 {
                                "runtime".into()
                            } else {
                                format!("{size} B+")
                            }
                        )
                    }
                    _ => "other".to_string(),
                };
                list.push((
                    binding.binding,
                    format!("{} {kind}", g.name.clone().unwrap_or_default()),
                ));
            }
            list.sort();
            out.insert(format!("{name}/{}:{:?}", entry.name, entry.stage), (c, list));
        }
        out
    }

    #[test]
    fn register_render_registers_particle_host() {
        crate::register_render();
        assert!(
            ::render::particles::host_registered(),
            "crate::register_render() must register VfxParticleHost"
        );
    }

    #[test]
    fn particle_wgsl_shaders_parse_and_validate() {
        let emission = gpu::shader_source::link(EMISSION_WGSL, false);
        let particles = gpu::shader_source::link(PARTICLES_WGSL, false);
        let particles_lit = scene_lit_particles();

        for (name, code, expected_entries) in [
            (
                "emission.wgsl",
                &emission,
                &[
                    "emit_particles",
                    "simulate_sub_particles",
                    "simulate_particles",
                ][..],
            ),
            (
                "particles.wgsl",
                &particles,
                &["particle", "particle_layer", "dust", "dust_layer"][..],
            ),
            (
                "particles+lamps",
                &particles_lit,
                &["particle", "particle_layer", "dust", "dust_layer"][..],
            ),
        ] {
            let module = naga::front::wgsl::parse_str(code)
                .unwrap_or_else(|e| panic!("{name}\n{}", e.emit_to_string(code)));
            Validator::new(ValidationFlags::all(), Capabilities::CUBE_ARRAY_TEXTURES)
                .validate(&module)
                .unwrap_or_else(|e| panic!("{name}\n{}\n{e:?}", e.emit_to_string(code)));
            let found: Vec<&str> = module.entry_points.iter().map(|e| e.name.as_str()).collect();
            for ep in expected_entries {
                assert!(
                    found.contains(ep),
                    "{name} missing entry point {ep}; found {found:?}"
                );
            }
        }
    }

    #[test]
    fn particle_shaders_fit_portable_binding_budgets() {
        let mut all = BTreeMap::new();
        all.extend(survey(
            "emission",
            &gpu::shader_source::link(EMISSION_WGSL, false),
        ));
        all.extend(survey(
            "particles",
            &gpu::shader_source::link(PARTICLES_WGSL, false),
        ));
        all.extend(survey("particles+lamps", &scene_lit_particles()));

        assert!(all.contains_key("emission/emit_particles:Compute"));
        assert!(all.contains_key("emission/simulate_sub_particles:Compute"));
        assert!(all.contains_key("emission/simulate_particles:Compute"));
        assert!(all.contains_key("particles/particle:Vertex"));
        assert!(all.contains_key("particles/particle_layer:Vertex"));
        assert!(all.contains_key("particles/dust:Fragment"));
        assert!(all.contains_key("particles/dust_layer:Fragment"));
        assert!(all.contains_key("particles+lamps/particle:Vertex"));
        assert!(all.contains_key("particles+lamps/particle_layer:Vertex"));
        assert!(all.contains_key("particles+lamps/dust:Fragment"));
        assert!(all.contains_key("particles+lamps/dust_layer:Fragment"));

        for (name, (c, list)) in &all {
            // Portable WebGPU per-stage limits + headroom matching crates/render/tests/binding_budget.rs
            assert!(c.sampled <= 16, "{name}: {c:?}");
            assert!(c.samplers <= 16, "{name}: {c:?}");
            assert!(c.storage <= 8, "{name}: {c:?}");
            assert!(c.storage_textures <= 4, "{name}: {c:?}");
            assert!(c.uniforms <= 12, "{name}: {c:?}");
            assert!(c.largest_uniform <= 65536, "{name}: {c:?}");
            assert!(c.largest_uniform < 65536 * 3 / 4, "{name}: {c:?}");

            // Every pass reading the lamp book binds 44, 45, and 46 together.
            let has = |b: u32| list.iter().any(|(n, _)| *n == b);
            if has(44) || has(45) || has(46) {
                assert!(has(44) && has(45) && has(46), "{name}: {list:?}");
            }
        }

        // Unlit `particles.wgsl` must bind zero lamp/BVH lighting slots.
        for ep in ["particle:Vertex", "particle_layer:Vertex", "dust:Fragment", "dust_layer:Fragment"] {
            let (_, list) = &all[&format!("particles/{ep}")];
            for lamp_slot in [13u32, 28, 29, 33, 34, 44, 45, 46] {
                assert!(
                    !list.iter().any(|(b, _)| *b == lamp_slot),
                    "unlit particles/{ep} unexpectedly binds lamp slot @{lamp_slot}: {list:?}"
                );
            }
        }

        // Scene-lit `particles+lamps` vertex shaders bind all local lamp resources.
        for ep in ["particle:Vertex", "particle_layer:Vertex"] {
            let (_, list) = &all[&format!("particles+lamps/{ep}")];
            for lamp_slot in [13u32, 28, 29, 33, 34, 44, 45, 46] {
                assert!(
                    list.iter().any(|(b, _)| *b == lamp_slot),
                    "scene-lit particles+lamps/{ep} missing lamp slot @{lamp_slot}: {list:?}"
                );
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn vfx_particle_host_pipelines_dust_groups_and_hold_resume() {
        use std::sync::Arc;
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

        let instance = w::Instance::default();
        let adapter = match wait(instance.request_adapter(&w::RequestAdapterOptions::default())) {
            Ok(adapter) => adapter,
            Err(e) => {
                crate::tests::without_gpu(e);
                return;
            }
        };
        let opened = wait(adapter.request_device(&w::DeviceDescriptor::default()));
        let (device, queue) = opened.unwrap_or_else(|e| panic!("the graphics card did not open: {e}"));

        let host = VfxParticleHost;
        let pipelines = host.create_pipelines(&device);

        // Compile both unlit and lazy scene-lit render pipelines cleanly.
        let _scene_unlit = pipelines.scene_pipeline(&device, false);
        let _layer_unlit = pipelines.layer_pipeline(&device, false);
        let _scene_lit = pipelines.scene_pipeline(&device, true);
        let _layer_lit = pipelines.layer_pipeline(&device, true);

        // Shared dummy GPU resources matching DustBindCtx slots.
        let uniform = gpu::empty(
            &device,
            "test frame uniform",
            w::BufferUsages::UNIFORM | w::BufferUsages::COPY_DST,
            std::mem::size_of::<::render::lighting::Frame>(),
        );
        let storage_buf = |label| {
            gpu::empty(
                &device,
                label,
                w::BufferUsages::STORAGE | w::BufferUsages::COPY_DST,
                256,
            )
        };
        let uniform_buf = |label| {
            gpu::empty(
                &device,
                label,
                w::BufferUsages::UNIFORM | w::BufferUsages::COPY_DST,
                65536,
            )
        };
        let water_records = storage_buf("water records");
        let acceleration = storage_buf("acceleration");
        let lights = storage_buf("lights");
        let cluster_words = storage_buf("cluster words");
        let local_book = uniform_buf("local book");
        let local_tables = uniform_buf("local tables");

        let noise = gpu::grain_map(&device, &queue);
        let tile_sampler = device.create_sampler(&gpu::tile_sampler());
        let shadow_filter = device.create_sampler(&w::SamplerDescriptor {
            label: Some("PCF comparison"),
            mag_filter: w::FilterMode::Linear,
            min_filter: w::FilterMode::Linear,
            compare: Some(w::CompareFunction::LessEqual),
            ..Default::default()
        });
        let tex_2d = |label, format, layers| {
            device
                .create_texture(&w::TextureDescriptor {
                    label: Some(label),
                    size: w::Extent3d {
                        width: 4,
                        height: 4,
                        depth_or_array_layers: layers,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: w::TextureDimension::D2,
                    format,
                    usage: w::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                })
                .create_view(&w::TextureViewDescriptor {
                    dimension: Some(if layers > 1 {
                        w::TextureViewDimension::D2Array
                    } else {
                        w::TextureViewDimension::D2
                    }),
                    ..Default::default()
                })
        };
        let sky_refl = tex_2d("sky refl", HDR, 1);
        let local_shadow = tex_2d("local shadow", gpu::DEPTH, 2);
        let local_profiles = tex_2d("local profiles", TextureFormat::Rgba8Unorm, 2);
        let depth = tex_2d("depth", gpu::DEPTH, 1);
        let water = tex_2d("water", HDR, 1);

        let ctx = DustBindCtx {
            uniform: &uniform,
            noise: &noise,
            tile_sampler: &tile_sampler,
            sky_refl: &sky_refl,
            acceleration: &acceleration,
            lights: &lights,
            cluster_words: &cluster_words,
            local_shadow: &local_shadow,
            shadow_filter: &shadow_filter,
            local_book: &local_book,
            local_profiles: &local_profiles,
            local_tables: &local_tables,
            depth: &depth,
            water: &water,
        };

        for scene_light in [false, true] {
            let mut project = world::fixtures::example();
            project.game.play = Some(world::Play::default());
            project.game.terrain = Some(world::Terrain::default());
            project.kits.clear();
            project.game.requirements.clear();
            let cfg = world::particles::Config {
                capacity: 16,
                lifetime: 1.5,
                gpu_sim: true,
                scene_light,
                ..Default::default()
            };
            project.scene = serde_json::from_value(serde_json::json!({
                "schema": 1,
                "scene": project.game.scene,
                "entities": [
                    {"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,4,10]},"Camera":{"target":[0,1,0],"fov":50}}},
                    {"id":"emitter","name":"Emitter","components":{"Transform":{"translation":[0,1,0]},
                        "Emitter":{"kind":"embers","rate":24.0,"color":"#ff8833","simulation":cfg}}}
                ]
            }))
            .unwrap();

            let mut sys = host.create_system(&device, &project, false);
            assert_eq!(sys.scene_lit(), scene_light);
            assert!(sys.has_stateful());
            assert!(sys.bytes() > 0);
            assert!(sys.create_simulate_bindings(&device, pipelines.as_ref(), &uniform, &water_records).is_some());
            let _groups = sys.create_dust_groups(&device, pipelines.as_ref(), &ctx);

            let mut enc = device.create_command_encoder(&Default::default());
            let held = sys.hold(&device, &mut enc);
            assert!(held.bytes() > 0);
            sys.resume(1, &held, &mut enc);
            queue.submit([enc.finish()]);
            let rep = sys.report(None);
            assert_eq!(rep["simulation"]["enabled"], serde_json::json!(true));
        }
    }
}
