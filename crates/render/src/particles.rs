//! GPU particle emitter, billboard/ribbon/ember, and stateful ping-pong simulation
//! render-host contract.
//!
//! All particle shaders (`emission.wgsl`, `particles.wgsl`, `particle_lamps.wgsl`)
//! and emitter simulation logic live in the compiled `pe-vfx` plugin crate, which
//! registers its [`ParticleHost`] via [`register_particle_host`] during
//! `pe_vfx::register_render()`.
//!
//! When `pe-vfx` is omitted (e.g., `pe build --custom --no-plugins`), core `render`
//! compiles zero particle shaders and allocates zero particle storage buffers.

use crate::{rig::View, timing::Timer};
use serde_json::{Value, json};
use std::any::Any;
use std::sync::{Arc, OnceLock, RwLock};
use wgpu::{
    self as w, BindGroup, Buffer, CommandEncoder, Device, RenderPipeline, Sampler,
    TextureView,
};

/// Render-pass bind groups for drawing world-space particles into the scene or
/// into the post-temporal airborne particle overlay layer.
pub struct ParticleGroups {
    pub scene: BindGroup,
    pub layer: BindGroup,
}

/// The surfaces of the level, for particles that play a sheet.
pub struct SurfaceMaps<'a> {
    /// Colour with opacity, then normal, roughness and metal.
    pub maps: [&'a TextureView; 2],
    pub layers: &'a Buffer,
    /// The 1K and 2K maps, if the shaders in use know them.
    pub detail: Option<[&'a TextureView; 2]>,
}

/// What the emitters of a scene ask of the draw. Each needs its own shader, so that other
/// scenes neither bind its inputs nor pay for them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ParticleLook {
    /// The scene's lamps light some particles.
    pub lamps: bool,
    /// Some particles play a sheet.
    pub sheets: bool,
    /// The surfaces have 1K or 2K maps.
    pub detail: bool,
}

impl ParticleLook {
    /// What the emitters of a world will ask, before anything of it is loaded. `detail` is for
    /// programs that know the 1K and 2K maps.
    pub(crate) fn of(project: &world::Project, detail: bool) -> Self {
        let any = |f: fn(&world::particles::Config) -> bool| {
            let emitters = project.scene.entities.iter().filter_map(|e| e.components.emitter.as_ref());
            emitters.filter_map(|e| e.simulation.as_ref()).any(f)
        };
        let sheets = any(|c| c.sheet.is_some());
        Self { lamps: any(|c| c.scene_light), sheets, detail: detail && sheets }
    }
}

/// Borrowed core GPU resources needed to construct particle render bind groups.
pub struct DustBindCtx<'a> {
    pub uniform: &'a Buffer,
    pub noise: &'a TextureView,
    pub tile_sampler: &'a Sampler,
    pub sky_refl: &'a TextureView,
    pub acceleration: &'a Buffer,
    pub lights: &'a Buffer,
    pub cluster_words: &'a Buffer,
    pub local_shadow: &'a TextureView,
    pub shadow_filter: &'a Sampler,
    pub local_book: &'a Buffer,
    pub local_profiles: &'a TextureView,
    pub local_tables: &'a Buffer,
    pub depth: &'a TextureView,
    pub water: &'a TextureView,
    /// What transparent surfaces hide of each pixel, which the transparent pass writes.
    pub veil: &'a TextureView,
    pub surfaces: SurfaceMaps<'a>,
}

/// Opaque cinema lead-in snapshot of stateful GPU particles owned by `pe-vfx`.
/// Like the live particle system, its GPU buffers stay on their owning WebGPU worker.
pub trait ParticleHeldHandle: w::WasmNotSendSync + 'static {
    fn bytes(&self) -> usize;
    fn as_any(&self) -> &dyn Any;
}

/// Boxed stateful particle snapshot held across cinema film exposures.
pub struct ParticleHeld(Box<dyn ParticleHeldHandle>);

impl ParticleHeld {
    pub fn new<H: ParticleHeldHandle>(handle: H) -> Self {
        Self(Box::new(handle))
    }
    pub fn bytes(&self) -> usize {
        self.0.bytes()
    }
    pub fn downcast_ref<T: 'static>(&self) -> Option<&T> {
        self.0.as_any().downcast_ref::<T>()
    }
}

/// Compiled particle compute & render pipelines owned by `pe-vfx`.
pub trait ParticlePipelinesHandle: w::WasmNotSendSync {
    /// Create all that a scene of this look draws with. A game opens with those of its first
    /// scene, and a later one creates its own when it is first drawn.
    fn prepare(&self, device: &Device, look: ParticleLook);
    fn scene_pipeline(&self, device: &Device, look: ParticleLook) -> &RenderPipeline;
    fn layer_pipeline(&self, device: &Device, look: ParticleLook) -> &RenderPipeline;
    fn as_any(&self) -> &dyn Any;
}

/// Live per-level particle emitter + stateful GPU simulation subsystem owned by `pe-vfx`.
pub trait ParticleSystemHandle: w::WasmNotSendSync {
    fn buffer(&self) -> &Buffer;
    fn sprites(&self) -> u32;
    fn airborne(&self) -> bool;
    fn count(&self) -> u32;
    fn sim_count(&self) -> u32;
    fn scene_lit(&self) -> bool;
    /// Of the indirect draw that `record_order` prepares: all particles that are there, those that
    /// play a sheet from back to front and the others over them.
    fn arguments(&self) -> &Buffer;
    /// The host has selected the pipeline and set the particle bind group.
    fn draw(&self, pass: &mut w::RenderPass<'_>) {
        pass.draw_indirect(self.arguments(), 0);
    }
    fn has_sheets(&self) -> bool;
    /// Tell the sheets the material layers of their surfaces.
    fn place_sheets(&mut self, slot: &dyn Fn(&str) -> Option<u32>);
    /// The material layers that the sheets show.
    fn sheet_layers(&self) -> Vec<u32>;
    fn remembers(&self) -> bool;
    fn collides(&self) -> bool;
    fn has_stateful(&self) -> bool;
    fn bytes(&self) -> usize;
    fn report(&self, clock: Option<&Timer>) -> Value;
    /// Periodic telemetry may sample per-emitter rows, keeping counters exact.
    fn frame_report(&self, clock: Option<&Timer>) -> Value {
        self.report(clock)
    }
    /// Before the first `prepare` of a draw. `origin` is how far the origin of the world has moved
    /// since the level opened: particles that stand in the world move along with it.
    fn enter(&mut self, world: u32, fresh: bool, origin: glam::Vec3) -> bool;
    fn hold(&self, device: &Device, encoder: &mut CommandEncoder) -> ParticleHeld;
    fn resume(&mut self, world: u32, held: &ParticleHeld, encoder: &mut CommandEncoder);
    #[allow(clippy::too_many_arguments)]
    fn prepare(
        &mut self,
        queue: &dyn crate::post::Mail,
        state: &world::State,
        view: View,
        t: f32,
        alpha: f32,
        wind: f32,
        rain: f32,
        snow: f32,
        enabled: bool,
        depth_collision: bool,
    );
    fn create_simulate_bindings(
        &self,
        device: &Device,
        programs: &dyn ParticlePipelinesHandle,
        uniform: &Buffer,
        water_records: &Buffer,
    ) -> Option<BindGroup>;
    fn create_dust_groups(
        &self,
        device: &Device,
        programs: &dyn ParticlePipelinesHandle,
        ctx: &DustBindCtx<'_>,
    ) -> ParticleGroups;
    #[allow(clippy::too_many_arguments)]
    fn record_analytic(
        &self,
        device: &Device,
        encoder: &mut CommandEncoder,
        programs: &dyn ParticlePipelinesHandle,
        simulate_bg: Option<&BindGroup>,
        timer: Option<&Timer>,
        frame: u32,
        read_only: bool,
    );
    #[allow(clippy::too_many_arguments)]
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
    );
    /// Collect the particles that the draw takes, after `record_analytic` and `record_stateful`.
    fn record_order(
        &self,
        device: &Device,
        encoder: &mut CommandEncoder,
        programs: &dyn ParticlePipelinesHandle,
        uniform: &Buffer,
    );
}

/// Compiled-in GPU particle & emitter backend factory registered by `pe-vfx`.
pub trait ParticleHost: Send + Sync + 'static {
    fn create_pipelines(&self, device: &Device) -> Box<dyn ParticlePipelinesHandle>;
    fn create_system(
        &self,
        device: &Device,
        project: &world::Project,
        compact: bool,
    ) -> Box<dyn ParticleSystemHandle>;
}

fn particle_host_store() -> &'static RwLock<Option<Arc<dyn ParticleHost>>> {
    static HOST: OnceLock<RwLock<Option<Arc<dyn ParticleHost>>>> = OnceLock::new();
    HOST.get_or_init(|| RwLock::new(None))
}

/// Register the compiled `pe-vfx` particle host (idempotent).
pub fn register_particle_host<H: ParticleHost>(host: H) {
    let mut slot = particle_host_store().write().expect("particle host lock");
    *slot = Some(Arc::new(host));
}

fn particle_host() -> Option<Arc<dyn ParticleHost>> {
    particle_host_store().read().expect("particle host lock").clone()
}

/// Returns whether a compiled particle host (`pe-vfx`) is registered.
pub fn host_registered() -> bool {
    particle_host().is_some()
}

/// Compiled particle pipelines wrapper (`None` when `pe-vfx` is omitted).
pub(crate) struct ParticlePrograms {
    inner: Option<Box<dyn ParticlePipelinesHandle>>,
}

impl ParticlePrograms {
    /// The pipelines of every scene, and those for the scene that the game opens with.
    pub(crate) fn new(d: &Device, look: ParticleLook) -> Self {
        let inner = particle_host().map(|h| h.create_pipelines(d));
        if let Some(inner) = &inner {
            inner.prepare(d, look);
        }
        Self { inner }
    }
    pub(crate) fn as_handle(&self) -> Option<&dyn ParticlePipelinesHandle> {
        self.inner.as_deref()
    }
    pub(crate) fn scene_pipeline(&self, d: &Device, look: ParticleLook) -> Option<&RenderPipeline> {
        self.inner.as_deref().map(|h| h.scene_pipeline(d, look))
    }
    pub(crate) fn layer_pipeline(&self, d: &Device, look: ParticleLook) -> Option<&RenderPipeline> {
        self.inner.as_deref().map(|h| h.layer_pipeline(d, look))
    }
}

/// Per-level particle effects & simulation wrapper (`None` when `pe-vfx` is omitted).
pub(crate) struct Effects {
    inner: Option<Box<dyn ParticleSystemHandle>>,
    sheet_layers: Vec<u32>,
}

impl Effects {
    pub(crate) fn new(
        d: &Device,
        p: &world::Project,
        compact: bool,
        materials: &crate::materials::Materials,
    ) -> Self {
        let mut inner = particle_host().map(|h| h.create_system(d, p, compact));
        let mut sheet_layers = Vec::new();
        if let Some(system) = &mut inner {
            system.place_sheets(&|id| materials.slot(id));
            sheet_layers = system.sheet_layers();
        }
        Self { inner, sheet_layers }
    }
    /// The material layers that particles show.
    pub(crate) fn sheet_layers(&self) -> &[u32] {
        &self.sheet_layers
    }
    /// Which shader draws the particles, for programs that know the 1K and 2K maps or not.
    pub(crate) fn look(&self, detail: bool) -> ParticleLook {
        self.inner.as_ref().map_or_else(Default::default, |s| {
            let sheets = s.has_sheets();
            ParticleLook { lamps: s.scene_lit(), sheets, detail: detail && sheets }
        })
    }
    /// Draw the airborne particles with the pipeline and inputs already set.
    pub(crate) fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        if let Some(s) = &self.inner {
            s.draw(pass);
        }
    }
    pub(crate) fn record_order(
        &self,
        d: &Device,
        e: &mut CommandEncoder,
        programs: &ParticlePrograms,
        uniform: &Buffer,
    ) {
        if let (Some(s), Some(p)) = (self.inner.as_deref(), programs.as_handle()) {
            s.record_order(d, e, p, uniform);
        }
    }
    pub(crate) fn airborne(&self) -> bool {
        self.inner.as_ref().is_some_and(|s| s.airborne())
    }
    pub(crate) fn sim_count(&self) -> u32 {
        self.inner.as_ref().map_or(0, |s| s.sim_count())
    }
    pub(crate) fn remembers(&self) -> bool {
        self.inner.as_ref().is_some_and(|s| s.remembers())
    }
    pub(crate) fn collides(&self) -> bool {
        self.inner.as_ref().is_some_and(|s| s.collides())
    }
    pub(crate) fn has_stateful(&self) -> bool {
        self.inner.as_ref().is_some_and(|s| s.has_stateful())
    }
    pub(crate) fn bytes(&self) -> usize {
        self.inner.as_ref().map_or(0, |s| s.bytes())
    }
    pub(crate) fn frame_report(&self, clock: Option<&Timer>) -> Value {
        self.inner.as_ref().map_or_else(|| self.report(clock), |s| s.frame_report(clock))
    }
    pub(crate) fn report(&self, clock: Option<&Timer>) -> Value {
        if let Some(s) = &self.inner {
            s.report(clock)
        } else {
            json!({
                "active": 0,
                "budget": 0,
                "culled": 0,
                "drops": 0,
                "sources": 0,
                "bytes": 0,
                "disabled": true,
            })
        }
    }
    pub(crate) fn enter(&mut self, world: u32, fresh: bool, origin: glam::Vec3) -> bool {
        self.inner.as_mut().is_some_and(|s| s.enter(world, fresh, origin))
    }
    pub(crate) fn hold(&self, d: &Device, e: &mut CommandEncoder) -> Option<ParticleHeld> {
        self.inner.as_ref().map(|s| s.hold(d, e))
    }
    pub(crate) fn resume(&mut self, world: u32, held: &ParticleHeld, e: &mut CommandEncoder) {
        if let Some(s) = &mut self.inner {
            s.resume(world, held, e);
        }
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prepare(
        &mut self,
        q: &dyn crate::post::Mail,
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
        if let Some(s) = &mut self.inner {
            s.prepare(q, state, view, t, alpha, wind, rain, snow, enabled, depth_collision);
        }
    }
    pub(crate) fn create_simulate_bindings(
        &self,
        d: &Device,
        programs: &ParticlePrograms,
        uniform: &Buffer,
        water_records: &Buffer,
    ) -> Option<BindGroup> {
        let (Some(s), Some(p)) = (self.inner.as_deref(), programs.as_handle()) else {
            return None;
        };
        s.create_simulate_bindings(d, p, uniform, water_records)
    }
    pub(crate) fn create_dust_groups(
        &self,
        d: &Device,
        programs: &ParticlePrograms,
        ctx: &DustBindCtx<'_>,
    ) -> Option<ParticleGroups> {
        let (Some(s), Some(p)) = (self.inner.as_deref(), programs.as_handle()) else {
            return None;
        };
        Some(s.create_dust_groups(d, p, ctx))
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record_analytic(
        &self,
        d: &Device,
        e: &mut CommandEncoder,
        programs: &ParticlePrograms,
        simulate_bg: Option<&BindGroup>,
        timer: Option<&Timer>,
        frame: u32,
        read_only: bool,
    ) {
        if let (Some(s), Some(p)) = (self.inner.as_deref(), programs.as_handle()) {
            s.record_analytic(d, e, p, simulate_bg, timer, frame, read_only);
        }
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record_stateful(
        &self,
        d: &Device,
        e: &mut CommandEncoder,
        programs: &ParticlePrograms,
        uniform: &Buffer,
        acceleration: &Buffer,
        depth_view: &TextureView,
        water_records: &Buffer,
        timer: Option<&Timer>,
        frame: u32,
        read_only: bool,
        advance: bool,
    ) {
        if let (Some(s), Some(p)) = (self.inner.as_deref(), programs.as_handle()) {
            s.record_stateful(
                d,
                e,
                p,
                uniform,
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
}
