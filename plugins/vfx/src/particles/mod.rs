//! Compiled GPU particle emitter, billboard/ribbon/spark, and stateful ping-pong
//! simulation host (`VfxParticleHost`) implementing `::render::particles`.
//!
//! Owns `emission.wgsl`, `particles.wgsl`, and `particle_lamps.wgsl`, registering
//! with core `render` via `pe_vfx::register_render()`.

pub mod effects;
pub mod emission;
pub(crate) mod gather;

use ::render::{
    gpu::{self, HDR, buf, sample, tex},
    particles::{
        DustBindCtx, ParticleGroups, ParticleHeld, ParticleHeldHandle, ParticleHost,
        ParticleLook, ParticlePipelinesHandle, ParticleSystemHandle,
    },
    rig::View,
    timing::Timer,
};
use effects::Effects;
use glam::Vec3;
use serde_json::Value;
use std::any::Any;
use std::sync::OnceLock;
use wgpu::{
    self as w, BindGroup, Buffer, CommandEncoder, ComputePipeline, Device, RenderPipeline,
    ShaderModule, TextureFormat, TextureView,
};

/// Embedded WGSL source for analytic & stateful GPU particle simulation compute passes.
pub const EMISSION_WGSL: &str = world::wgsl!("../../shaders/particle_sheet_table.wgsl", "../../shaders/emission.wgsl");
/// Embedded WGSL source of the passes that sort particles that play a sheet.
pub const PARTICLE_ORDER_WGSL: &str = world::wgsl!("../../shaders/particle_sheet_table.wgsl", "../../shaders/particle_order.wgsl");
/// Embedded WGSL source of the passes that leave out the empty places of the emitters.
pub const PARTICLE_GATHER_WGSL: &str = world::wgsl!("../../shaders/particle_sheet_table.wgsl", "../../shaders/particle_gather.wgsl");
/// Embedded WGSL snippet linked into `particles.wgsl` when an emitter has a `sheet`.
pub const PARTICLE_SHEETS_WGSL: &str = world::wgsl!("../../shaders/particle_sheet_table.wgsl", "../../shaders/particle_sheets.wgsl");
/// Embedded WGSL source for world-space particle billboards, ribbons, sparks, and ground marks.
pub const PARTICLES_WGSL: &str = world::wgsl!("../../shaders/particles.wgsl");
/// Embedded WGSL lamp-lighting snippet linked into `particles.wgsl` when `sceneLight` is used.
pub const PARTICLE_LAMPS_WGSL: &str = world::wgsl!("../../shaders/particle_lamps.wgsl");

/// `particles.wgsl` linked for what the emitters of a scene ask of the draw.
pub fn particle_shader(look: ParticleLook) -> String {
    let swap = |source: String, from: &str, to: &str| {
        assert_eq!(source.matches(from).count(), 1, "one `{from}` to replace");
        source.replace(from, to)
    };
    let mut source = PARTICLES_WGSL.to_string();
    if look.lamps {
        let none = "fn dust_lamps(p:vec3f)->vec3f{return vec3f(0.);}";
        source = swap(source, none, PARTICLE_LAMPS_WGSL);
    }
    if look.sheets {
        let card = "fn sheet_card(a:Sprite,t:vec2f,blank:Billboard)->Billboard{return blank;}\n";
        source = swap(source, card, "");
        source = swap(source, "fn sheet_color(v:Billboard)->vec4f{return vec4f(0.);}", PARTICLE_SHEETS_WGSL);
        if look.detail {
            let maps = world::wgsl!("../../shaders/particle_sheets_detail.wgsl");
            source = swap(source, "/*OE_SHEET_DETAIL*/", maps);
            source = swap(
                source,
                "/*OE_SHEET_DETAIL_PAIR*/",
                r#"if config.x>512.{
        let layer=i32(u32(config.z)>>8u)*2;
        if config.x==1024.{
            color=textureSampleLevel(surface_1024,tile,uv,layer,lod);
            if need_response{response=textureSampleLevel(surface_1024,tile,uv,layer+1,lod);}
        }else{
            color=textureSampleLevel(surface_2048,tile,uv,layer,lod);
            if need_response{response=textureSampleLevel(surface_2048,tile,uv,layer+1,lod);}
        }
    }else"#,
            );
        }
    }
    gpu::shader_source::link(&source, look.lamps)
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
    /// Variants for lamps and sheets, compiled when a scene first needs one.
    looks: [OnceLock<ParticleShaderPair>; 6],
    order: OnceLock<emission::OrderPipelines>,
    gather: gather::GatherPipelines,
}

impl VfxParticlePipelines {
    pub fn new(d: &Device) -> Self {
        let fx = gpu::shader(d, "eye and ground particles", PARTICLES_WGSL, false);
        let emission_mod = gpu::shader(d, "particle trajectories", EMISSION_WGSL, false);
        let gather_mod = gpu::shader(d, "particle gathering", PARTICLE_GATHER_WGSL, false);
        Self {
            simulate: gpu::cs(d, &emission_mod, "emit_particles"),
            simulate_stateful: emission::StatefulPipelines::new(d, &emission_mod),
            dust: ParticleShaderPair::new(d, &fx),
            looks: Default::default(),
            order: OnceLock::new(),
            gather: gather::GatherPipelines::new(d, &gather_mod),
        }
    }

    fn dust_pair(&self, device: &Device, look: ParticleLook) -> &ParticleShaderPair {
        // Without a sheet, the maps of the surfaces make no difference.
        let look = ParticleLook { detail: look.detail && look.sheets, ..look };
        if look == ParticleLook::default() {
            return &self.dust;
        }
        let maps = usize::from(look.sheets) + usize::from(look.detail);
        self.looks[usize::from(look.lamps) * 3 + maps].get_or_init(|| {
            let module = device.create_shader_module(w::ShaderModuleDescriptor {
                label: Some("particles with lamps or sheets"),
                source: w::ShaderSource::Wgsl(particle_shader(look).into()),
            });
            ParticleShaderPair::new(device, &module)
        })
    }

    fn order(&self, device: &Device) -> &emission::OrderPipelines {
        self.order.get_or_init(|| {
            let module = gpu::shader(device, "particle order", PARTICLE_ORDER_WGSL, false);
            emission::OrderPipelines::new(device, &module)
        })
    }
}

impl ParticlePipelinesHandle for VfxParticlePipelines {
    fn prepare(&self, device: &Device, look: ParticleLook) {
        self.dust_pair(device, look);
        if look.sheets {
            self.order(device);
        }
    }

    fn scene_pipeline(&self, device: &Device, look: ParticleLook) -> &RenderPipeline {
        &self.dust_pair(device, look).scene
    }

    fn layer_pipeline(&self, device: &Device, look: ParticleLook) -> &RenderPipeline {
        &self.dust_pair(device, look).layer
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// Cinema lead-in snapshot of stateful GPU particles owned by `pe-vfx`.
pub struct VfxParticleHeld(pub(crate) emission::Held);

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

    fn arguments(&self) -> &Buffer {
        &self.effects.drawn.arguments
    }

    fn draw(&self, pass: &mut w::RenderPass<'_>) {
        pass.set_index_buffer(self.effects.drawn.quad.slice(..), w::IndexFormat::Uint16);
        pass.draw_indexed_indirect(self.arguments(), 0);
    }

    fn has_sheets(&self) -> bool {
        self.effects.simulation.has_sheets()
    }

    fn place_sheets(&mut self, slot: &dyn Fn(&str) -> Option<u32>) {
        self.effects.simulation.place_sheets(slot);
    }

    fn sheet_layers(&self) -> Vec<u32> {
        self.effects.simulation.sheet_layers()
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
    fn frame_report(&self, clock: Option<&Timer>) -> Value {
        self.effects.report_limited(clock, 32)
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
        queue: &dyn render::post::Mail,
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
        let look = ParticleLook {
            lamps: self.effects.simulation.scene_lit,
            sheets: self.effects.simulation.has_sheets(),
            detail: ctx.surfaces.detail.is_some(),
        };
        let mut list = vec![
            buf(0, ctx.uniform),
            buf(1, &self.effects.drawn.sprites),
            tex(3, ctx.noise),
            sample(4, ctx.tile_sampler),
            tex(6, ctx.veil),
            tex(22, ctx.sky_refl),
            sample(23, ctx.tile_sampler),
        ];
        if look.sheets {
            let s = &ctx.surfaces;
            list.extend([
                buf(9, self.effects.simulation.sheet_table()),
                tex(10, s.maps[0]),
                tex(11, s.maps[1]),
                buf(12, s.layers),
            ]);
            if let Some([small, large]) = s.detail {
                list.extend([tex(35, small), tex(36, large)]);
            }
        }
        if look.lamps {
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
        let scene_pipe = programs.scene_pipeline(device, look);
        let layer_pipe = programs.layer_pipeline(device, look);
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

    fn record_order(
        &self,
        device: &Device,
        encoder: &mut CommandEncoder,
        programs: &dyn ParticlePipelinesHandle,
        uniform: &Buffer,
    ) {
        let Some(programs) = programs.as_any().downcast_ref::<VfxParticlePipelines>() else { return };
        let Effects { simulation, buffer, drawn, .. } = &self.effects;
        let places = self.effects.sprites();
        if places == 0 {
            encoder.clear_buffer(&drawn.arguments, 0, None);
            return;
        }
        // One pass for all steps. A pass of its own takes the graphics card longer to begin and
        // to end than most of the steps.
        let mut pass = encoder.begin_compute_pass(&w::ComputePassDescriptor { label: Some("particle order"), timestamp_writes: None });
        let [table, ranks] = simulation.sheet_order();
        drawn.record(device, &mut pass, &programs.gather, [table, ranks, buffer], places);
        if simulation.has_sheets() {
            simulation.record_order(device, &mut pass, programs.order(device), uniform, buffer, drawn);
        }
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
mod laid_tests;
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

    /// Every shader that a scene can ask for, with a name.
    fn looks() -> Vec<(&'static str, ParticleLook)> {
        let look = |lamps, sheets, detail| ParticleLook { lamps, sheets, detail };
        vec![
            ("particles", look(false, false, false)),
            ("particles+lamps", look(true, false, false)),
            ("particles+sheets", look(false, true, false)),
            ("particles+sheets+detail", look(false, true, true)),
            ("particles+lamps+sheets", look(true, true, false)),
            ("particles+lamps+sheets+detail", look(true, true, true)),
        ]
    }

    #[test]
    fn particle_wgsl_shaders_parse_and_validate() {
        let emission = gpu::shader_source::link(EMISSION_WGSL, false);
        let order = gpu::shader_source::link(PARTICLE_ORDER_WGSL, false);
        let gather = gpu::shader_source::link(PARTICLE_GATHER_WGSL, false);
        let draws: Vec<_> = looks().into_iter().map(|(n, look)| (n, particle_shader(look))).collect();
        assert_eq!(draws[0].1, gpu::shader_source::link(PARTICLES_WGSL, false));
        let entries = ["particle", "particle_layer", "dust", "dust_layer"];
        let draws = draws.iter().map(|(name, code)| (*name, code, &entries[..]));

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
            ("particle_order.wgsl", &order, &["rank", "merge_far", "merge_near", "write_order"][..]),
            ("particle_gather.wgsl", &gather, &["tally", "place", "gather"][..]),
        ]
        .into_iter()
        .chain(draws)
        {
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
            "order",
            &gpu::shader_source::link(PARTICLE_ORDER_WGSL, false),
        ));
        all.extend(survey(
            "gather",
            &gpu::shader_source::link(PARTICLE_GATHER_WGSL, false),
        ));
        for (name, look) in looks() {
            all.extend(survey(name, &particle_shader(look)));
        }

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

        // Only a scene with a sheet binds the surfaces, and the 1K and 2K maps where it has them.
        for (name, look) in looks() {
            for ep in ["dust:Fragment", "dust_layer:Fragment"] {
                let (_, list) = &all[&format!("{name}/{ep}")];
                let has = |b: u32| list.iter().any(|(n, _)| *n == b);
                assert!([9, 10, 11, 12].iter().all(|b| has(*b) == look.sheets), "{name}: {list:?}");
                assert!([35, 36].iter().all(|b| has(*b) == look.detail), "{name}: {list:?}");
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
    fn wait<F: std::future::Future>(device: Option<&Device>, f: F) -> F::Output {
        use std::sync::Arc;
        use std::task::{Context, Poll, Wake, Waker};
        struct NoopWake;
        impl Wake for NoopWake {
            fn wake(self: Arc<Self>) {}
        }
        let mut f = std::pin::pin!(f);
        let waker = Waker::from(Arc::new(NoopWake));
        let mut cx = Context::from_waker(&waker);
        loop {
            if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                return v;
            }
            match device {
                Some(d) => drop(d.poll(w::PollType::Poll)),
                None => std::thread::yield_now(),
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn open_gpu() -> Option<(Device, w::Queue)> {
        card_turn::take();
        let instance = w::Instance::new(w::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter = match wait(None, instance.request_adapter(&w::RequestAdapterOptions::default())) {
            Ok(adapter) => adapter,
            Err(e) => {
                crate::tests::without_gpu(e);
                return None;
            }
        };
        let opened = wait(None, render::broken_off::request_device(&adapter, &w::DeviceDescriptor::default()));
        Some(opened.unwrap_or_else(|e| panic!("the graphics card did not open: {e}")))
    }

    /// Stand-ins for everything of the renderer that the particle draw reads.
    #[cfg(not(target_arch = "wasm32"))]
    struct Rig {
        uniform: Buffer,
        storage: Buffer,
        tables: Buffer,
        layers: Buffer,
        noise: TextureView,
        tile_sampler: w::Sampler,
        shadow_filter: w::Sampler,
        sky: TextureView,
        shadows: TextureView,
        profiles: TextureView,
        depth: TextureView,
        water: TextureView,
        veil: w::Texture,
        veil_view: TextureView,
        surfaces: [w::Texture; 2],
        maps: [TextureView; 2],
    }

    #[cfg(not(target_arch = "wasm32"))]
    impl Rig {
        fn new(device: &Device, queue: &w::Queue) -> Self {
            use w::BufferUsages as Usage;
            let texture = |label, format, layers, edge| {
                device.create_texture(&w::TextureDescriptor {
                    label: Some(label),
                    size: w::Extent3d { width: edge, height: edge, depth_or_array_layers: layers },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: w::TextureDimension::D2,
                    format,
                    usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::COPY_DST,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                })
            };
            let view = |t: &w::Texture| {
                let array = t.depth_or_array_layers() > 1;
                t.create_view(&w::TextureViewDescriptor {
                    dimension: Some(if array { w::TextureViewDimension::D2Array } else { w::TextureViewDimension::D2 }),
                    ..Default::default()
                })
            };
            let surfaces = ["colour", "response"].map(|n| texture(n, TextureFormat::Rgba8Unorm, 2, 8));
            let veil = texture("veil", TextureFormat::Rg16Float, 1, 64);
            let frame = std::mem::size_of::<::render::lighting::Frame>();
            Self {
                uniform: gpu::empty(device, "frame", Usage::UNIFORM | Usage::COPY_DST, frame),
                storage: gpu::empty(device, "records", Usage::STORAGE | Usage::COPY_DST, 256),
                tables: gpu::empty(device, "tables", Usage::UNIFORM | Usage::COPY_DST, 65536),
                layers: gpu::empty(device, "layers", Usage::UNIFORM | Usage::COPY_DST, 65536),
                noise: gpu::grain_map(device, queue),
                tile_sampler: device.create_sampler(&gpu::tile_sampler()),
                shadow_filter: device.create_sampler(&w::SamplerDescriptor {
                    label: Some("PCF comparison"),
                    mag_filter: w::FilterMode::Linear,
                    min_filter: w::FilterMode::Linear,
                    compare: Some(w::CompareFunction::LessEqual),
                    ..Default::default()
                }),
                sky: view(&texture("sky", HDR, 1, 4)),
                shadows: view(&texture("local shadow", gpu::DEPTH, 2, 4)),
                profiles: view(&texture("local profiles", TextureFormat::Rgba8Unorm, 2, 4)),
                depth: view(&texture("depth", gpu::DEPTH, 1, 64)),
                water: view(&texture("water", HDR, 1, 64)),
                veil_view: view(&veil),
                veil,
                maps: [view(&surfaces[0]), view(&surfaces[1])],
                surfaces,
            }
        }
        fn ctx(&self, detail: bool) -> DustBindCtx<'_> {
            DustBindCtx {
                uniform: &self.uniform,
                noise: &self.noise,
                tile_sampler: &self.tile_sampler,
                sky_refl: &self.sky,
                acceleration: &self.storage,
                lights: &self.storage,
                cluster_words: &self.storage,
                local_shadow: &self.shadows,
                shadow_filter: &self.shadow_filter,
                local_book: &self.tables,
                local_profiles: &self.profiles,
                local_tables: &self.tables,
                depth: &self.depth,
                water: &self.water,
                veil: &self.veil_view,
                surfaces: ::render::particles::SurfaceMaps {
                    maps: [&self.maps[0], &self.maps[1]],
                    layers: &self.layers,
                    detail: detail.then_some([&self.maps[0], &self.maps[1]]),
                },
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn emitters(list: &[(&str, [f32; 3], &str, &world::particles::Config)]) -> world::Project {
        use serde_json::json;
        let mut project = world::fixtures::example();
        project.game.play = Some(world::Play::default());
        project.game.terrain = Some(world::Terrain::default());
        project.kits.clear();
        project.game.requirements.clear();
        let film = json!({"source":"image","format":"surface","digest":"","license":"test"});
        project.assets.insert("film".into(), serde_json::from_value(film).unwrap());
        let mut entities = vec![json!({"id":"camera","name":"Opening","components":{
            "Transform":{"translation":[0,4,10]},"Camera":{"target":[0,1,0],"fov":50}}})];
        entities.extend(list.iter().map(|(id, at, color, config)| {
            json!({"id":id,"name":id,"components":{"Transform":{"translation":at},
                "Emitter":{"kind":"embers","rate":1.0,"color":color,"simulation":config}}})
        }));
        project.scene = serde_json::from_value(
            json!({"schema":1,"scene":project.game.scene,"entities":entities}),
        )
        .unwrap();
        project
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn vfx_particle_host_pipelines_dust_groups_and_hold_resume() {
        let Some((device, queue)) = open_gpu() else { return };
        let host = VfxParticleHost;
        let pipelines = host.create_pipelines(&device);
        let rig = Rig::new(&device, &queue);
        for (name, look) in looks() {
            pipelines.prepare(&device, look);
            let sheet = look.sheets.then(|| world::particles::Sheet {
                surface: "film".into(),
                ..Default::default()
            });
            let config = world::particles::Config {
                capacity: 16,
                lifetime: 1.5,
                gpu_sim: true,
                scene_light: look.lamps,
                sheet,
                ..Default::default()
            };
            let project = emitters(&[("emitter", [0., 1., 0.], "#ff8833", &config)]);
            let mut sys = host.create_system(&device, &project, false);
            sys.place_sheets(&|id| (id == "film").then_some(1));
            assert_eq!((sys.scene_lit(), sys.has_sheets()), (look.lamps, look.sheets), "{name}");
            assert_eq!(sys.sheet_layers(), if look.sheets { vec![1] } else { vec![] }, "{name}");
            assert!(sys.has_stateful());
            assert!(sys.bytes() > 0);
            let simulate = sys.create_simulate_bindings(&device, pipelines.as_ref(), &rig.uniform, &rig.storage);
            assert!(simulate.is_some());
            // The groups must fit the pipelines of this look, which `gpu::group` checks.
            let _groups = sys.create_dust_groups(&device, pipelines.as_ref(), &rig.ctx(look.detail));

            let mut enc = device.create_command_encoder(&Default::default());
            let held = sys.hold(&device, &mut enc);
            assert!(held.bytes() > 0);
            sys.resume(1, &held, &mut enc);
            queue.submit([enc.finish()]);
            let rep = sys.report(None);
            assert_eq!(rep["simulation"]["enabled"], serde_json::json!(true));
        }
    }

    /// A lens and a film of four flat frames, two across: red, green, blue, white.
    #[cfg(not(target_arch = "wasm32"))]
    struct Studio {
        device: Device,
        queue: w::Queue,
        pipelines: Box<dyn ParticlePipelinesHandle>,
        rig: Rig,
        frame: ::render::lighting::Frame,
    }
    #[cfg(not(target_arch = "wasm32"))]
    impl Studio {
        const EDGE: u32 = 64;
        /// A view of 90 degrees from `eye` toward the origin.
        fn new(eye: Vec3, up: Vec3) -> Option<Self> {
            use glam::{Mat4, Vec4, vec4};
            let (device, queue) = open_gpu()?;
            let rig = Rig::new(&device, &queue);
            let frames = [[255u8, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [255; 4]];
            let texels: Vec<u8> = (0..64usize).flat_map(|i| frames[i / 32 * 2 + i % 8 / 4]).collect();
            queue.write_texture(
                w::TexelCopyTextureInfo {
                    texture: &rig.surfaces[0],
                    mip_level: 0,
                    origin: w::Origin3d { x: 0, y: 0, z: 1 },
                    aspect: w::TextureAspect::All,
                },
                &texels,
                w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(32), rows_per_image: Some(8) },
                w::Extent3d { width: 8, height: 8, depth_or_array_layers: 1 },
            );
            queue.write_buffer(&rig.layers, 16, bytemuck::cast_slice(&[8f32, 0., 0., 8.]));
            let mut frame: ::render::lighting::Frame = bytemuck::Zeroable::zeroed();
            frame.clip = Mat4::perspective_infinite_reverse_rh(std::f32::consts::FRAC_PI_2, 1., 0.1)
                * Mat4::look_at_rh(eye, Vec3::ZERO, up);
            frame.eye = eye.extend(1.);
            frame.screen = Vec4::splat(Self::EDGE as f32);
            frame.lens = vec4(Self::EDGE as f32 * 0.5, 0., 0., 1.);
            frame.clip_planes = vec4(0.1, 500., 2., 1. / 500.);
            queue.write_buffer(&rig.uniform, 0, bytemuck::bytes_of(&frame));
            Some(Self { pipelines: VfxParticleHost.create_pipelines(&device), device, queue, rig, frame })
        }
        /// Another film: its colors and its response, `edge` texels wide.
        fn film(&mut self, edge: u32, maps: [&[u8]; 2]) {
            for (i, texels) in maps.into_iter().enumerate() {
                let texture = self.device.create_texture(&w::TextureDescriptor {
                    label: Some("film"),
                    size: w::Extent3d { width: edge, height: edge, depth_or_array_layers: 2 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: w::TextureDimension::D2,
                    format: TextureFormat::Rgba8Unorm,
                    usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::COPY_DST,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                });
                self.queue.write_texture(
                    w::TexelCopyTextureInfo {
                        texture: &texture,
                        mip_level: 0,
                        origin: w::Origin3d { x: 0, y: 0, z: 1 },
                        aspect: w::TextureAspect::All,
                    },
                    texels,
                    w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(edge * 4), rows_per_image: Some(edge) },
                    w::Extent3d { width: edge, height: edge, depth_or_array_layers: 1 },
                );
                self.rig.maps[i] = texture.create_view(&w::TextureViewDescriptor {
                    dimension: Some(w::TextureViewDimension::D2Array),
                    ..Default::default()
                });
                self.rig.surfaces[i] = texture;
            }
            self.queue.write_buffer(&self.rig.layers, 16, bytemuck::cast_slice(&[edge as f32, 0., 0., edge as f32]));
        }
        /// What the lens sees 0.6 seconds after the start, when at least `cards` sheet particles live.
        fn shoot(&self, list: &[(&str, [f32; 3], &str, &world::particles::Config)], cards: usize) -> Vec<f32> {
            let Self { device, queue, pipelines, rig, frame } = self;
            let pipelines = pipelines.as_ref();
            let rules = world::cook_rules("return {step(){return {}}}").unwrap();
            let mut run = world::Run::new(&emitters(list), &rules, 7, 0).unwrap();
            let mut sys = VfxParticleHost.create_system(device, &emitters(list), false);
            sys.place_sheets(&|_| Some(1));
            let simulate = sys.create_simulate_bindings(device, pipelines, &rig.uniform, &rig.storage);
            let groups = sys.create_dust_groups(device, pipelines, &rig.ctx(false));
            let image =
                gpu::Image::with_usage(device, "picture", Self::EDGE, Self::EDGE, HDR, w::TextureUsages::COPY_SRC);
            for step in 0..12 {
                run.advance(3).unwrap();
                let seconds = 0.05 * (step + 1) as f32;
                let view = View { eye: frame.eye.truncate(), clip: frame.clip, px: 1000., compact: false };
                sys.prepare(queue, &run.state, view, seconds, 1., 0., 0., 0., true, false);
                let mut enc = device.create_command_encoder(&Default::default());
                sys.record_analytic(device, &mut enc, pipelines, simulate.as_ref(), None, 1, true);
                sys.record_stateful(
                    device, &mut enc, pipelines, &rig.uniform, &rig.storage, &rig.depth, &rig.storage, None, 1,
                    true, true,
                );
                sys.record_order(device, &mut enc, pipelines, &rig.uniform);
                let look = ParticleLook { sheets: true, ..Default::default() };
                {
                    let mut pass = enc.begin_render_pass(&w::RenderPassDescriptor {
                        label: Some("cards"),
                        color_attachments: &[gpu::attach(&image.view, false)],
                        ..Default::default()
                    });
                    pass.set_pipeline(pipelines.scene_pipeline(device, look));
                    pass.set_bind_group(0, &groups.scene, &[]);
                    assert!(sys.sprites() as usize >= cards, "{} of {cards} cards", sys.sprites());
                    sys.draw(&mut pass);
                }
                queue.submit([enc.finish()]);
            }
            read_half_floats(device, queue, &image)
        }
    }

    /// Cards that hold still and do not fade, `count` of them born at the start.
    #[cfg(not(target_arch = "wasm32"))]
    fn cards(count: u32, seconds: f32) -> world::particles::Config {
        world::particles::Config {
            capacity: count,
            burst: count,
            lifetime: 8.,
            velocity: [0.; 3],
            spread: [0.; 3],
            wind: 0.,
            radius: [4., 4.],
            opacity: 1.,
            spin: 0.,
            sheet: Some(world::particles::Sheet {
                surface: "film".into(),
                columns: 2,
                rows: 2,
                seconds,
                blend: false,
                fade: [0., 0.],
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    /// Two opaque cards, one behind the other and off to the side. Whatever the order of their
    /// emitters, the near one covers the far one, and each shows the frame its age has reached.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn gpu_particles_play_a_sheet_and_cover_one_another_by_distance() {
        const EDGE: u32 = Studio::EDGE;
        let Some(studio) = Studio::new(Vec3::Z * 10., Vec3::Y) else { return };
        // At 0.6 s the near film is at its second frame of four and the far one at its first.
        let (slow, fast) = (cards(1, 4.), cards(1, 2.));
        let far = ("far", [-3., 0., -2.], "#ffffff", &slow);
        let near = ("near", [3., 0., 0.], "#ffffff", &fast);
        for gpu_sim in [false, true] {
            for order in [[far, near], [near, far]] {
                let configs = order.map(|(.., c)| world::particles::Config { gpu_sim, ..c.clone() });
                let list = [0, 1].map(|i| (order[i].0, order[i].1, order[i].2, &configs[i]));
                let picture = studio.shoot(&list, 2);
                let at = |x: u32| {
                    let i = ((EDGE / 2) * EDGE + x) as usize * 4;
                    [picture[i], picture[i + 1], picture[i + 2]]
                };
                let label = format!("gpu_sim {gpu_sim}, {} first", order[0].0);
                let close = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.02);
                // Left: the far card alone. Middle: both. Right: the near card alone.
                assert!(close(at(16), [1., 0., 0.]), "{label}: far card {:?}", at(16));
                assert!(close(at(31), [0., 1., 0.]), "{label}: overlap {:?}", at(31));
                assert!(close(at(48), [0., 1., 0.]), "{label}: near card {:?}", at(48));
                assert!(close(at(1), [0., 0., 0.]), "{label}: beside them {:?}", at(1));
            }
        }
    }

    /// Half way between two frames, a bar that moves by half of the frame shows twice and
    /// faint. With its motion it shows once, whole and half way there.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn gpu_particles_move_a_frame_on_toward_the_next() {
        const EDGE: u32 = Studio::EDGE;
        let Some(mut studio) = Studio::new(Vec3::Z * 10., Vec3::Y) else { return };
        // Two frames of 32 by 64 texels: a bar around a quarter, then around three quarters.
        const SIDE: usize = 64;
        let bar = |i: usize| {
            let (x, second) = (i % SIDE % 32, i % SIDE >= 32);
            let middle = if second { 24 } else { 8 };
            if (middle - 4..middle + 4).contains(&x) { [255u8; 4] } else { [0, 0, 0, 255] }
        };
        let colors: Vec<u8> = (0..SIDE * SIDE).flat_map(bar).collect();
        // Half of the frame to the right, as a full texel stands for half of it.
        let motion = [255u8, 128, 0, 0].repeat(SIDE * SIDE);
        studio.film(SIDE as u32, [&colors, &motion]);
        for gpu_sim in [false, true] {
            let row = |motion: f32| {
                // Two frames in 2.4 s: at 0.6 s it is half way from the first frame to the second.
                let mut config = world::particles::Config { gpu_sim, ..cards(1, 2.4) };
                let sheet = config.sheet.as_mut().unwrap();
                (sheet.rows, sheet.blend, sheet.motion) = (1, true, motion);
                let picture = studio.shoot(&[("card", [0.; 3], "#ffffff", &config)], 1);
                [0.25f32, 0.5, 0.75].map(|x| {
                    // The card is 8 m wide, 10 m away, on a picture 20 m wide there.
                    let x = ((0.5 + (x - 0.5) * 0.4) * EDGE as f32) as usize;
                    picture[(EDGE as usize / 2 * EDGE as usize + x) * 4]
                })
            };
            let close = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.05);
            let (faded, moved) = (row(0.), row(0.5));
            assert!(close(faded, [0.5, 0., 0.5]), "gpu_sim {gpu_sim}: faded {faded:?}");
            assert!(close(moved, [0., 1., 0.]), "gpu_sim {gpu_sim}: moved {moved:?}");
        }
    }

    /// Fire whose brightness lies in the surface's roughness: a quarter of it at 129.5, and none
    /// at 4, which is as much as compressed blocks may add to air. Other films do not read it.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn gpu_particles_read_how_bright_the_fire_is_where_the_film_says_it() {
        const EDGE: u32 = Studio::EDGE;
        let Some(mut studio) = Studio::new(Vec3::Z * 10., Vec3::Y) else { return };
        const SIDE: usize = 64;
        let colors = [0u8; 4].repeat(SIDE * SIDE);
        let response: Vec<u8> = (0..SIDE * SIDE).flat_map(|i| [128, 128, [4, 129, 255][i % SIDE * 3 / SIDE], 255]).collect();
        studio.film(SIDE as u32, [&colors, &response]);
        for gpu_sim in [false, true] {
            let row = |fire_map: bool| {
                let mut config = world::particles::Config { gpu_sim, ..cards(1, 2.4) };
                let sheet = config.sheet.as_mut().unwrap();
                (sheet.columns, sheet.rows, sheet.gas, sheet.fire, sheet.fire_map) = (1, 1, true, 0.4, fire_map);
                let picture = studio.shoot(&[("card", [0.; 3], "#ffffff", &config)], 1);
                [0.2f32, 0.5, 0.8].map(|x| {
                    let x = ((0.5 + (x - 0.5) * 0.4) * EDGE as f32) as usize;
                    picture[(EDGE as usize / 2 * EDGE as usize + x) * 4]
                })
            };
            let ([a, b, c], [none, quarter, all]) = (row(false), row(true));
            assert!(a > 0.2 && [b, c, all].iter().all(|x| (x - a).abs() < 0.02 * a), "gpu_sim {gpu_sim}: {a} {b} {c} {all}");
            assert!(none < 0.002 && (quarter / all - 0.25).abs() < 0.01, "gpu_sim {gpu_sim}: {none} {quarter} {all}");
            // A film whose sun stood on the other side is mirrored, unless it fits one side only.
            let turned = |one_sided: bool| {
                let mut config = world::particles::Config { gpu_sim, ..cards(1, 2.4) };
                let sheet = config.sheet.as_mut().unwrap();
                (sheet.columns, sheet.rows, sheet.gas, sheet.fire, sheet.fire_map) = (1, 1, true, 0.4, true);
                (sheet.sun_right, sheet.one_sided) = (true, one_sided);
                let picture = studio.shoot(&[("card", [0.; 3], "#ffffff", &config)], 1);
                [0.2f32, 0.8].map(|x| {
                    let x = ((0.5 + (x - 0.5) * 0.4) * EDGE as f32) as usize;
                    picture[(EDGE as usize / 2 * EDGE as usize + x) * 4]
                })
            };
            let ([left, right], [low, high]) = (turned(false), turned(true));
            assert!((left - all).abs() < 0.02 * all && right < 0.002, "gpu_sim {gpu_sim}: {left} {right}");
            assert!(low < 0.002 && (high - all).abs() < 0.02 * all, "gpu_sim {gpu_sim}: {low} {high}");
        }
    }

    /// The last of many emitters plays its film like the first, and covers all those behind it.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn gpu_particles_play_the_sheet_of_the_last_of_many_emitters() {
        const EDGE: u32 = Studio::EDGE;
        let Some(studio) = Studio::new(Vec3::Z * 10., Vec3::Y) else { return };
        let many = world::particles::Config { capacity: 32, ..cards(20, 4.) };
        let (slow, fast) = (many, cards(1, 2.));
        let names: Vec<String> = (0..300).map(|i| format!("far-{i}")).collect();
        for gpu_sim in [false, true] {
            let [slow, fast] = [&slow, &fast].map(|c| world::particles::Config { gpu_sim, ..c.clone() });
            let mut list: Vec<_> = (0..300)
                .map(|i| (names[i].as_str(), [0., 0., -2. - i as f32 * 0.01], "#ffffff", &slow))
                .collect();
            list.push(("near", [0., 0., 0.], "#ffffff", &fast));
            let picture = studio.shoot(&list, 6001);
            let i = ((EDGE / 2) * EDGE + EDGE / 2) as usize * 4;
            let seen = &picture[i..i + 3];
            assert!(seen.iter().zip([0., 1., 0.]).all(|(a, b)| (a - b).abs() < 0.02), "gpu_sim {gpu_sim}: {seen:?}");
        }
    }

    /// A white card 10 m from the eye, with glass or smoke over the whole picture. What hangs
    /// before the card hides it by its opacity, and what hangs behind it does not.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn gpu_particles_stay_behind_the_smoke_in_front_of_them() {
        const EDGE: u32 = Studio::EDGE;
        let Some(studio) = Studio::new(Vec3::Z * 10., Vec3::Y) else { return };
        let still = cards(1, 4.);
        // Metres times opacity, and opacity, as half floats.
        for (name, veil, left) in [
            ("nothing", [0u16, 0], 1.),
            ("dense, 5 m", [0x4500, 0x3c00], 0.),
            ("half, 5 m", [0x4100, 0x3800], 0.5),
            ("dense, 20 m", [0x4d00, 0x3c00], 1.),
            ("dense, 10 m", [0x4900, 0x3c00], 0.5),
        ] {
            studio.queue.write_texture(
                studio.rig.veil.as_image_copy(),
                bytemuck::cast_slice(&vec![veil; (EDGE * EDGE) as usize]),
                w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(EDGE * 4), rows_per_image: Some(EDGE) },
                w::Extent3d { width: EDGE, height: EDGE, depth_or_array_layers: 1 },
            );
            for gpu_sim in [false, true] {
                let config = world::particles::Config { gpu_sim, ..still.clone() };
                let picture = studio.shoot(&[("card", [0.; 3], "#ffffff", &config)], 1);
                let seen = picture[((EDGE / 2) * EDGE + EDGE / 2) as usize * 4];
                assert!((seen - left).abs() < 0.03, "{name}, gpu_sim {gpu_sim}: {seen}");
            }
        }
    }

    /// Seen from above, a burst with `outward` has left as a closed ring with nothing inside, at
    /// the same place in both simulations.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn gpu_particles_leave_outward_as_a_ring() {
        const EDGE: usize = Studio::EDGE as usize;
        let Some(studio) = Studio::new(Vec3::Y * 10., Vec3::NEG_Z) else { return };
        for space in [world::particles::Space::Local, world::particles::Space::World] {
            let rings = [false, true].map(|gpu_sim| {
                let config = world::particles::Config {
                    space,
                    gpu_sim,
                    capacity: 128,
                    outward: 10.,
                    volume: [0.5, 0., 0.5],
                    radius: [1., 1.],
                    ..cards(96, 0.)
                };
                studio.shoot(&[("ring", [0.; 3], "#ffffff", &config)], 96)
            });
            // Six metres out, at 3.2 pixels a metre.
            for (picture, gpu_sim) in rings.iter().zip([false, true]) {
                let lit = |r: f32, turn: usize| {
                    let (sin, cos) = (turn as f32 / 24. * std::f32::consts::TAU).sin_cos();
                    let place = |v: f32| (EDGE as f32 * 0.5 + v * r * 3.2) as usize;
                    picture[(place(sin) * EDGE + place(cos)) * 4] > 0.5
                };
                let gaps = (0..24).filter(|t| !(lit(5.5, *t) || lit(6., *t))).count();
                assert!(gaps <= 1, "{space:?}, gpu_sim {gpu_sim}: {gaps} gaps in the ring");
                for r in [0., 2., 4., 8.] {
                    let filled = (0..24).filter(|t| lit(r, *t)).count();
                    assert_eq!(filled, 0, "{space:?}, gpu_sim {gpu_sim}: {r} m out");
                }
            }
        }
    }

    /// The first three channels of an HDR image, row by row, with alpha as the fourth.
    #[cfg(not(target_arch = "wasm32"))]
    fn read_half_floats(device: &Device, queue: &w::Queue, image: &gpu::Image) -> Vec<f32> {
        let row = image.width * 8;
        assert_eq!(row % 256, 0);
        let size = (row * image.height) as usize;
        let out = gpu::empty(device, "picture", w::BufferUsages::COPY_DST | w::BufferUsages::MAP_READ, size);
        let mut enc = device.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            image.texture.as_image_copy(),
            w::TexelCopyBufferInfo {
                buffer: &out,
                layout: w::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(image.height),
                },
            },
            w::Extent3d { width: image.width, height: image.height, depth_or_array_layers: 1 },
        );
        queue.submit([enc.finish()]);
        let done = std::sync::Arc::new(std::sync::Mutex::new(None));
        let slot = done.clone();
        out.map_async(w::MapMode::Read, .., move |r| *slot.lock().unwrap() = Some(r));
        wait(
            Some(device),
            std::future::poll_fn(|_| match done.lock().unwrap().take() {
                Some(r) => std::task::Poll::Ready(r),
                None => std::task::Poll::Pending,
            }),
        )
        .unwrap();
        let bytes = out.slice(..).get_mapped_range().unwrap().to_vec();
        // Values from 0 to 2 without the sign, which is all the cards hold.
        let float = |b: &[u8]| {
            let v = u16::from_le_bytes([b[0], b[1]]);
            let (e, m) = (i32::from(v >> 10 & 31), f32::from(v & 1023) / 1024.);
            if e == 0 { m * 2f32.powi(-14) } else { (1. + m) * 2f32.powi(e - 15) }
        };
        bytes.chunks(2).map(float).collect()
    }
}
