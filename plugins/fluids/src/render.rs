//! Native WebGPU render plugin (`FluidsPlugin: RenderPlugin` + `FluidsRenderInstance`).
//!
//! Renders both the coarse local fluid presentation (gas2d/gas3d/shallow/flip2d/flip3d
//! via 64³ voxel atlas, solar transmittance, raymarched integration, resolve, clustered
//! local-light glints, and ballistic spray droplets) AND the optional detailed 3D GPU
//! fire/smoke/water/mud solver (512-brick multigrid pressure projection, MacCormack gas
//! combustion, FLIP/PIC liquid with Bingham yield-stress mud & cohesion, smooth surface
//! skinning, brick-to-brick fire glow, sun shadow map dimming, raymarched composition,
//! and loose droplet/clod drawing).
//!
//! Zero-cost dormancy & lazy VRAM:
//! - Dormant projects (`!FluidsPlugin::is_active`) never instantiate this plugin (0 B VRAM).
//! - Coarse-only projects allocate ONLY `CoarseGpu` (~17.6 MiB) and keep `detail: None`
//!   (saving ~46.2 MiB of unused VRAM).
//! - `DetailGpu` is lazily allocated on first `create()` or `prepare()` where a region
//!   enables `detail`.

use crate::FluidsPlugin;
use crate::detail::{self, DetailPackets};
use crate::schema::{
    DEFAULT_DETAIL_BRICKS, DEFAULT_DETAIL_PARTICLES, FluidsConfig, GPU_FLOW_ROWS_PER_SLOT,
    GPU_PARCELS, GPU_SLOTS, MAX_DETAIL_SLOTS, MIN_DETAIL_BRICKS, project_uses_fluids,
};
use crate::sim::FluidsState;
use bytemuck::{Pod, Zeroable};
use render::plugin::{
    FrameView, GpuCtx, History, Kept, RenderPassCtx, RenderPlugin, RenderPluginInstance, RenderStage,
};
use serde_json::{Value, json};
use std::mem::size_of;
use std::num::NonZeroU64;
use world::Project;
use world::plugin::{PluginId, PluginState};

const UNIFORM_STRIDE: u64 = 256;
const UNIFORM_SLOTS: usize = 4;
const SLOT_DEFAULT: u32 = 0; // params = [0, 0, 0, 0] (step 0 / color 0 / skinA / draw)
const SLOT_STEP_1: u32 = 1; // params = [1, 0, 0, 0] (step 1 / color 1 / relaxTwo / skinB)
const SLOT_RELAX_THREE: u32 = 2; // params = [0, 3, 0, 0]
const SLOT_RELAX_FOUR: u32 = 3; // params = [1, 1, 0, 0]

const POOL_CELLS: u64 = 64 * 64 * 64;

fn coarse_fields_extent(slots: u32, max_dim: u32) -> [u32; 2] {
    let max_rows = (max_dim / 512).max(2);
    let rows = slots.clamp(2, max_rows);
    let cols = slots.div_ceil(rows).max(1);
    [cols * 512, rows * 512]
}

fn coarse_window_extent(slots: u32, max_dim: u32) -> [u32; 2] {
    let max_rows = (max_dim / 288).max(2);
    let rows = slots.clamp(2, max_rows);
    let cols = slots.div_ceil(rows).max(1);
    [cols * 512, rows * 288]
}

fn max_coarse_slots(device: &wgpu::Device) -> u32 {
    let lim = device.limits();
    let max_dim = lim.max_texture_dimension_2d.max(1024);
    let by_fields = (max_dim / 512).saturating_mul(max_dim / 512);
    let by_window = (max_dim / 512).saturating_mul(max_dim / 288);
    let by_buf = (lim.max_storage_buffer_binding_size as u64 / (POOL_CELLS * 4)) as u32;
    by_fields
        .min(by_window)
        .min(by_buf.max(GPU_SLOTS as u32))
        .max(GPU_SLOTS as u32)
}

fn clamp_detail_pool(device: &wgpu::Device, bricks_raw: u32, particles_raw: u32) -> (u32, u32) {
    let lim = device.limits();
    let max_buf = u64::from(lim.max_storage_buffer_binding_size);
    let max_tex = lim.max_texture_dimension_2d.max(1024);
    // Largest per-brick storage buffer is `cells`: 512 * 7 * 4 = 14,336 B per brick.
    let max_bricks_buf = (max_buf / (512 * 7 * 4)) as u32;
    let mut bricks = detail::normalize_bricks(bricks_raw.min(max_bricks_buf.max(MIN_DETAIL_BRICKS)));
    while bricks > MIN_DETAIL_BRICKS && detail::atlas_height_for_bricks(bricks) > max_tex {
        bricks = bricks.saturating_sub(64).max(MIN_DETAIL_BRICKS);
    }
    let max_particles_buf = (max_buf / 32) as u32;
    let particles = detail::normalize_particles(particles_raw.min(max_particles_buf));
    (bricks, particles)
}

fn sunmap_grid(slots: u32, max_dim: u32) -> (u32, u32) {
    let s = slots.max(GPU_SLOTS as u32);
    let max_cols = (max_dim / 256).max(2);
    let cols = s.min(max_cols).max(2);
    let rows = s.div_ceil(cols).max(1);
    (cols, rows)
}

fn max_detail_slots(device: &wgpu::Device, bricks: u32) -> u32 {
    let lim = device.limits();
    let max_dim = lim.max_texture_dimension_2d.max(1024);
    let by_coarse = max_coarse_slots(device);
    let by_sun = (max_dim / 256).saturating_mul(max_dim / 256);
    let by_atlas = (max_dim / 16).max(GPU_SLOTS as u32);
    let by_glow = (max_dim / 16).max(GPU_SLOTS as u32);
    (MAX_DETAIL_SLOTS as u32)
        .min(by_coarse)
        .min(by_sun)
        .min(bricks.max(GPU_SLOTS as u32))
        .min(by_atlas)
        .min(by_glow)
        .max(GPU_SLOTS as u32)
}

/// 64-byte plugin uniform matching `FluidsUniform` in `shaders/uniform.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct FluidsUniform {
    pub ids: [u32; 4],
    pub sun: [f32; 4],
    pub params: [u32; 4],
    pub extra: [u32; 4],
}

const _: () = assert!(size_of::<FluidsUniform>() == 64);

/// Embedded native WGSL sources and linked shader builders for all 30 shaders.
pub mod shaders {
    pub const UNIFORM: &str = include_str!("../shaders/uniform.wgsl");
    pub const LINKED: &str = include_str!("../shaders/linked.wgsl");
    pub const COMMON: &str = include_str!("../shaders/common.wgsl");
    pub const NOISE: &str = include_str!("../shaders/noise.wgsl");
    pub const ATLAS: &str = include_str!("../shaders/atlas.wgsl");
    pub const FIELD: &str = include_str!("../shaders/field.wgsl");
    pub const SURFACE: &str = include_str!("../shaders/surface.wgsl");
    pub const NORMALS: &str = include_str!("../shaders/normals.wgsl");
    pub const OPTICS: &str = include_str!("../shaders/optics.wgsl");
    pub const PREVIEW: &str = include_str!("../shaders/preview.wgsl");
    pub const LIGHTING: &str = include_str!("../shaders/lighting.wgsl");
    pub const COVERAGE: &str = include_str!("../shaders/coverage.wgsl");

    // Coarse entry points (9)
    pub const CLEAR_MASS: &str = include_str!("../shaders/clearMass.wgsl");
    pub const SPLAT: &str = include_str!("../shaders/splat.wgsl");
    pub const RECONSTRUCT: &str = include_str!("../shaders/reconstruct.wgsl");
    pub const ILLUMINATE: &str = include_str!("../shaders/illuminate.wgsl");
    pub const SURVEY: &str = include_str!("../shaders/survey.wgsl");
    pub const INTEGRATE: &str = include_str!("../shaders/integrate.wgsl");
    pub const RESOLVE: &str = include_str!("../shaders/resolve.wgsl");
    pub const GLINTS: &str = include_str!("../shaders/glints.wgsl");
    pub const SPRAY: &str = include_str!("../shaders/spray.wgsl");

    // Detail shared helpers
    pub const D_GRID: &str = include_str!("../shaders/detail/grid.wgsl");
    pub const D_COARSE: &str = include_str!("../shaders/detail/coarse.wgsl");
    pub const D_TAP: &str = include_str!("../shaders/detail/tap.wgsl");
    pub const D_SOLIDS: &str = include_str!("../shaders/detail/solids.wgsl");
    pub const D_FORCES: &str = include_str!("../shaders/detail/forces.wgsl");
    pub const D_POOL: &str = include_str!("../shaders/detail/pool.wgsl");
    pub const D_BED: &str = include_str!("../shaders/detail/bed.wgsl");
    pub const D_MASK: &str = include_str!("../shaders/detail/mask.wgsl");
    pub const D_SURFACE_TAP: &str = include_str!("../shaders/detail/surfaceTap.wgsl");
    pub const D_SUN: &str = include_str!("../shaders/detail/sun.wgsl");
    pub const D_SUN_TAP: &str = include_str!("../shaders/detail/sunTap.wgsl");
    pub const D_THICK: &str = include_str!("../shaders/detail/thick.wgsl");
    pub const D_WINDOW: &str = include_str!("../shaders/detail/window.wgsl");
    pub const D_GLOW_TAP: &str = include_str!("../shaders/detail/glowTap.wgsl");
    pub const D_FIRE: &str = include_str!("../shaders/detail/fire.wgsl");
    pub const D_SMOOTH: &str = include_str!("../shaders/detail/smooth.wgsl");
    pub const D_SMOKE: &str = include_str!("../shaders/detail/smoke.wgsl");
    pub const D_WET: &str = include_str!("../shaders/detail/wet.wgsl");
    pub const D_COMPOSE: &str = include_str!("../shaders/detail/compose.wgsl");
    pub const D_LIQUID: &str = include_str!("../shaders/detail/liquid.wgsl");

    // Detail entry points (21)
    pub const D_SETUP: &str = include_str!("../shaders/detail/setup.wgsl");
    pub const D_GAS_ADVECT: &str = include_str!("../shaders/detail/gasAdvect.wgsl");
    pub const D_GAS_FORCE: &str = include_str!("../shaders/detail/gasForce.wgsl");
    pub const D_SCATTER: &str = include_str!("../shaders/detail/scatter.wgsl");
    pub const D_PREPARE: &str = include_str!("../shaders/detail/prepare.wgsl");
    pub const D_VISCOUS: &str = include_str!("../shaders/detail/viscous.wgsl");
    pub const D_DIVERGENCE: &str = include_str!("../shaders/detail/divergence.wgsl");
    pub const D_RELAX: &str = include_str!("../shaders/detail/relax.wgsl");
    pub const D_RESTRICT: &str = include_str!("../shaders/detail/restrict.wgsl");
    pub const D_LIFT: &str = include_str!("../shaders/detail/lift.wgsl");
    pub const D_PROJECT: &str = include_str!("../shaders/detail/project.wgsl");
    pub const D_MOVE: &str = include_str!("../shaders/detail/move.wgsl");
    pub const D_SPREAD: &str = include_str!("../shaders/detail/spread.wgsl");
    pub const D_SKIN: &str = include_str!("../shaders/detail/skin.wgsl");
    pub const D_REDUCE: &str = include_str!("../shaders/detail/reduce.wgsl");
    pub const D_GLOW: &str = include_str!("../shaders/detail/glow.wgsl");
    pub const D_SHADE: &str = include_str!("../shaders/detail/shade.wgsl");
    pub const D_MARCH: &str = include_str!("../shaders/detail/march.wgsl");
    pub const D_DIM: &str = include_str!("../shaders/detail/dim.wgsl");
    pub const D_DETAIL: &str = include_str!("../shaders/detail/detail.wgsl");
    pub const D_DROPS: &str = include_str!("../shaders/detail/drops.wgsl");

    pub fn join(parts: &[&str]) -> String {
        let cap: usize = parts.iter().map(|s| s.len() + 1).sum();
        let mut out = String::with_capacity(cap);
        for part in parts {
            out.push_str(part);
            out.push('\n');
        }
        out
    }

    pub fn link(parts: &[&str]) -> String {
        render::link_shader(&join(parts), true)
    }

    // Coarse shaders (5 PreCompute + 4 Translucent)
    pub fn clear_mass() -> String {
        join(&[UNIFORM, COMMON, CLEAR_MASS])
    }
    pub fn splat() -> String {
        join(&[UNIFORM, COMMON, SPLAT])
    }
    pub fn reconstruct() -> String {
        join(&[UNIFORM, COMMON, FIELD, NOISE, RECONSTRUCT])
    }
    pub fn illuminate() -> String {
        join(&[UNIFORM, COMMON, ATLAS, ILLUMINATE])
    }
    pub fn survey() -> String {
        join(&[UNIFORM, COMMON, ATLAS, FIELD, SURVEY])
    }
    pub fn integrate() -> String {
        link(&[
            UNIFORM, LINKED, COMMON, ATLAS, NOISE, SURFACE, NORMALS, OPTICS, PREVIEW, INTEGRATE,
        ])
    }
    pub fn resolve() -> String {
        link(&[
            UNIFORM, LINKED, COMMON, ATLAS, NOISE, SURFACE, NORMALS, OPTICS, LIGHTING, COVERAGE,
            RESOLVE,
        ])
    }
    pub fn glints() -> String {
        link(&[UNIFORM, LINKED, COMMON, ATLAS, NORMALS, COVERAGE, GLINTS])
    }
    pub fn spray() -> String {
        link(&[UNIFORM, LINKED, COMMON, NOISE, SPRAY])
    }

    // Detail shaders (17 PreCompute + 4 Translucent)
    pub fn d_setup() -> String {
        join(&[UNIFORM, D_GRID, D_SETUP])
    }
    pub fn d_gas_advect() -> String {
        join(&[UNIFORM, NOISE, D_GRID, D_COARSE, D_TAP, D_GAS_ADVECT])
    }
    pub fn d_gas_force() -> String {
        join(&[
            UNIFORM, NOISE, D_GRID, D_TAP, D_SOLIDS, D_FORCES, D_GAS_FORCE,
        ])
    }
    pub fn d_scatter() -> String {
        join(&[UNIFORM, D_GRID, D_POOL, D_SCATTER])
    }
    pub fn d_prepare() -> String {
        join(&[
            UNIFORM,
            D_GRID,
            D_SOLIDS,
            NOISE,
            D_FORCES,
            D_BED,
            D_SURFACE_TAP,
            D_PREPARE,
        ])
    }
    pub fn d_viscous() -> String {
        join(&[UNIFORM, D_GRID, D_SOLIDS, D_VISCOUS])
    }
    pub fn d_divergence() -> String {
        join(&[UNIFORM, D_GRID, D_MASK, D_SOLIDS, D_DIVERGENCE])
    }
    pub fn d_relax() -> String {
        join(&[UNIFORM, D_GRID, D_RELAX])
    }
    pub fn d_restrict() -> String {
        join(&[UNIFORM, D_GRID, D_RESTRICT])
    }
    pub fn d_lift() -> String {
        join(&[UNIFORM, D_GRID, D_LIFT])
    }
    pub fn d_project() -> String {
        join(&[UNIFORM, D_GRID, D_SOLIDS, D_PROJECT])
    }
    pub fn d_move() -> String {
        join(&[UNIFORM, D_GRID, D_SOLIDS, D_POOL, D_BED, D_MOVE])
    }
    pub fn d_spread() -> String {
        join(&[UNIFORM, D_GRID, D_POOL, D_SPREAD])
    }
    pub fn d_skin() -> String {
        join(&[UNIFORM, D_GRID, D_SKIN])
    }
    pub fn d_reduce() -> String {
        join(&[UNIFORM, D_GRID, D_COARSE, D_REDUCE])
    }
    pub fn d_glow() -> String {
        join(&[UNIFORM, D_GRID, D_GLOW])
    }
    pub fn d_shade() -> String {
        join(&[
            UNIFORM,
            D_GRID,
            D_TAP,
            D_SOLIDS,
            D_SUN,
            D_SURFACE_TAP,
            D_THICK,
            D_SHADE,
        ])
    }
    pub fn d_march() -> String {
        link(&[
            UNIFORM,
            LINKED,
            D_GRID,
            D_TAP,
            D_SOLIDS,
            D_SUN,
            D_SUN_TAP,
            D_WINDOW,
            D_GLOW_TAP,
            D_FIRE,
            D_SMOOTH,
            D_SMOKE,
            D_SURFACE_TAP,
            D_WET,
            D_MARCH,
        ])
    }
    pub fn d_dim() -> String {
        link(&[
            UNIFORM, LINKED, D_GRID, D_SOLIDS, D_SUN, D_SUN_TAP, D_DIM,
        ])
    }
    pub fn d_detail() -> String {
        link(&[
            UNIFORM,
            LINKED,
            NOISE,
            D_GRID,
            D_TAP,
            D_SOLIDS,
            D_WINDOW,
            D_COMPOSE,
            D_SURFACE_TAP,
            D_LIQUID,
            D_DETAIL,
        ])
    }
    pub fn d_drops() -> String {
        link(&[
            UNIFORM,
            LINKED,
            D_GRID,
            D_SOLIDS,
            D_POOL,
            D_SURFACE_TAP,
            D_DROPS,
        ])
    }

    /// Return all 30 compiled/linked native WGSL shaders for static `naga` validation.
    pub fn all_linked_shaders() -> Vec<(&'static str, String)> {
        vec![
            ("clearMass.wgsl", clear_mass()),
            ("splat.wgsl", splat()),
            ("reconstruct.wgsl", reconstruct()),
            ("illuminate.wgsl", illuminate()),
            ("survey.wgsl", survey()),
            ("integrate.wgsl", integrate()),
            ("resolve.wgsl", resolve()),
            ("glints.wgsl", glints()),
            ("spray.wgsl", spray()),
            ("detail/setup.wgsl", d_setup()),
            ("detail/gasAdvect.wgsl", d_gas_advect()),
            ("detail/gasForce.wgsl", d_gas_force()),
            ("detail/scatter.wgsl", d_scatter()),
            ("detail/prepare.wgsl", d_prepare()),
            ("detail/viscous.wgsl", d_viscous()),
            ("detail/divergence.wgsl", d_divergence()),
            ("detail/relax.wgsl", d_relax()),
            ("detail/restrict.wgsl", d_restrict()),
            ("detail/lift.wgsl", d_lift()),
            ("detail/project.wgsl", d_project()),
            ("detail/move.wgsl", d_move()),
            ("detail/spread.wgsl", d_spread()),
            ("detail/skin.wgsl", d_skin()),
            ("detail/reduce.wgsl", d_reduce()),
            ("detail/glow.wgsl", d_glow()),
            ("detail/shade.wgsl", d_shade()),
            ("detail/march.wgsl", d_march()),
            ("detail/dim.wgsl", d_dim()),
            ("detail/detail.wgsl", d_detail()),
            ("detail/drops.wgsl", d_drops()),
        ]
    }
}

#[cfg(feature = "path-tracer")]
#[path = "trace.rs"]
mod trace;

// ============================================================================
// RenderPlugin Factory
// ============================================================================

impl RenderPlugin for FluidsPlugin {
    fn id(&self) -> PluginId {
        "fluids"
    }

    fn stages(&self) -> &'static [RenderStage] {
        &[RenderStage::PreCompute, RenderStage::Translucent]
    }

    fn is_active(&self, project: &Project) -> bool {
        project_uses_fluids(project)
    }

    fn create(
        &self,
        gpu: &GpuCtx<'_>,
        project: &Project,
    ) -> Result<Box<dyn RenderPluginInstance>, String> {
        let instance = FluidsRenderInstance::new(gpu, project)?;
        Ok(Box::new(instance))
    }
}

// ============================================================================
// Bind Group Layout & Resource Creation Helpers
// ============================================================================

fn bgl_uniform_dyn(
    binding: u32,
    visibility: wgpu::ShaderStages,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: true,
            min_binding_size: NonZeroU64::new(size_of::<FluidsUniform>() as u64),
        },
        count: None,
    }
}

fn bgl_storage(
    binding: u32,
    visibility: wgpu::ShaderStages,
    read_only: bool,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn bgl_tex2d(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn bgl_storage_tex2d(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::StorageTexture {
            access: wgpu::StorageTextureAccess::WriteOnly,
            format: wgpu::TextureFormat::Rgba16Float,
            view_dimension: wgpu::TextureViewDimension::D2,
        },
        count: None,
    }
}

fn bgl_sampler(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}

fn bg_uniform_dyn(binding: u32, buffer: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
            buffer,
            offset: 0,
            size: NonZeroU64::new(size_of::<FluidsUniform>() as u64),
        }),
    }
}

fn bg_buf(binding: u32, buffer: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: buffer.as_entire_binding(),
    }
}

fn bg_tex(binding: u32, view: &wgpu::TextureView) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: wgpu::BindingResource::TextureView(view),
    }
}

fn bg_sam(binding: u32, sampler: &wgpu::Sampler) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: wgpu::BindingResource::Sampler(sampler),
    }
}

fn create_storage_buf(
    d: &wgpu::Device,
    label: &str,
    size: u64,
    extra: wgpu::BufferUsages,
) -> wgpu::Buffer {
    d.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage: wgpu::BufferUsages::STORAGE | extra,
        mapped_at_creation: false,
    })
}

fn create_rw_tex(
    d: &wgpu::Device,
    label: &str,
    width: u32,
    height: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = d.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::STORAGE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view)
}

fn create_scene_copy(
    d: &wgpu::Device,
    extent: [u32; 2],
    format: wgpu::TextureFormat,
) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = d.create_texture(&wgpu::TextureDescriptor {
        label: Some("pe-fluids.scene_copy"),
        size: wgpu::Extent3d {
            width: extent[0].max(1),
            height: extent[1].max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view)
}

fn create_compute(
    d: &wgpu::Device,
    label: &str,
    bgl: &wgpu::BindGroupLayout,
    wgsl: &str,
) -> wgpu::ComputePipeline {
    create_compute_with(d, label, bgl, wgsl, Default::default())
}

fn create_compute_with(
    d: &wgpu::Device,
    label: &str,
    bgl: &wgpu::BindGroupLayout,
    wgsl: &str,
    options: wgpu::PipelineCompilationOptions<'_>,
) -> wgpu::ComputePipeline {
    let module = d.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(wgsl.into()),
    });
    let layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &[Some(bgl)],
        immediate_size: 0,
    });
    d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(label),
        layout: Some(&layout),
        module: &module,
        entry_point: Some("cs_main"),
        compilation_options: options,
        cache: None,
    })
}

fn create_linked_compute(
    d: &wgpu::Device,
    label: &str,
    frame_bgl: &wgpu::BindGroupLayout,
    plugin_bgl: &wgpu::BindGroupLayout,
    wgsl: &str,
) -> wgpu::ComputePipeline {
    let module = d.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(wgsl.into()),
    });
    let layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &[Some(frame_bgl), Some(plugin_bgl)],
        immediate_size: 0,
    });
    d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(label),
        layout: Some(&layout),
        module: &module,
        entry_point: Some("cs_main"),
        compilation_options: Default::default(),
        cache: None,
    })
}

fn create_linked_render(
    d: &wgpu::Device,
    label: &str,
    frame_bgl: &wgpu::BindGroupLayout,
    plugin_bgl: &wgpu::BindGroupLayout,
    wgsl: &str,
    targets: &[Option<wgpu::ColorTargetState>],
    depth_format: Option<wgpu::TextureFormat>,
) -> wgpu::RenderPipeline {
    let module = d.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(wgsl.into()),
    });
    let layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &[Some(frame_bgl), Some(plugin_bgl)],
        immediate_size: 0,
    });
    let depth_stencil = depth_format.map(|format| wgpu::DepthStencilState {
        format,
        depth_write_enabled: Some(false),
        depth_compare: Some(wgpu::CompareFunction::GreaterEqual),
        stencil: wgpu::StencilState::default(),
        bias: wgpu::DepthBiasState::default(),
    });
    d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            ..Default::default()
        },
        depth_stencil,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets,
        }),
        multiview_mask: None,
        cache: None,
    })
}

// ============================================================================
// Coarse GPU Resources (~17.6 MiB)
// ============================================================================

struct CoarseGpu {
    slots: u32,
    flow_stride: u32,
    dispatch_parcels: u32,
    uniform: wgpu::Buffer,
    flow: wgpu::Buffer,
    kernels: wgpu::Buffer,
    diagnostics: wgpu::Buffer,
    _fields: wgpu::Texture,
    fields_view: wgpu::TextureView,
    _lit: wgpu::Texture,
    lit_view: wgpu::TextureView,
    _radiance: wgpu::Texture,
    radiance_view: wgpu::TextureView,
    _ranges: wgpu::Texture,
    ranges_view: wgpu::TextureView,
    _scattering: wgpu::Texture,
    scattering_view: wgpu::TextureView,
    clamp_sampler: wgpu::Sampler,

    clear_bgl: wgpu::BindGroupLayout,
    clear_mass_pipe: wgpu::ComputePipeline,
    clear_mass_bg: wgpu::BindGroup,
    splat_pipe: wgpu::ComputePipeline,
    reconstruct_bgl: wgpu::BindGroupLayout,
    reconstruct_pipe: wgpu::ComputePipeline,
    reconstruct_bg: wgpu::BindGroup,
    illuminate_bgl: wgpu::BindGroupLayout,
    illuminate_pipe: wgpu::ComputePipeline,
    illuminate_bg: wgpu::BindGroup,
    survey_bgl: wgpu::BindGroupLayout,
    survey_pipe: wgpu::ComputePipeline,
    survey_bg: wgpu::BindGroup,

    integrate_pipe: wgpu::ComputePipeline,
    integrate_bgl: wgpu::BindGroupLayout,
    integrate_bg: wgpu::BindGroup,
    resolve_pipe: wgpu::RenderPipeline,
    glints_pipe: wgpu::RenderPipeline,
    resolve_bgl: wgpu::BindGroupLayout,
    resolve_bg: wgpu::BindGroup,
    spray_bgl: wgpu::BindGroupLayout,
    spray_pipe: wgpu::RenderPipeline,
    spray_bg: wgpu::BindGroup,
}

impl CoarseGpu {
    fn new(gpu: &GpuCtx<'_>, scene_copy_view: &wgpu::TextureView) -> Self {
        let d = gpu.device;
        let cs = wgpu::ShaderStages::COMPUTE;
        let vf = wgpu::ShaderStages::VERTEX_FRAGMENT;
        let slots = GPU_SLOTS as u32;
        let flow_stride = GPU_FLOW_ROWS_PER_SLOT as u32;
        let max_dim = d.limits().max_texture_dimension_2d.max(1024);

        let uniform = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pe-fluids.uniform"),
            size: UNIFORM_STRIDE * UNIFORM_SLOTS as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let flow = create_storage_buf(
            d,
            "pe-fluids.flow",
            u64::from(slots) * u64::from(flow_stride) * 16,
            wgpu::BufferUsages::COPY_DST,
        );
        let kernels = create_storage_buf(
            d,
            "pe-fluids.kernels",
            u64::from(slots) * POOL_CELLS * 4,
            wgpu::BufferUsages::empty(),
        );
        let diagnostics = create_storage_buf(
            d,
            "pe-fluids.diagnostics",
            u64::from(slots) * 16 * 16,
            wgpu::BufferUsages::COPY_SRC,
        );

        let f_ext = coarse_fields_extent(slots, max_dim);
        let w_ext = coarse_window_extent(slots, max_dim);
        let (fields, fields_view) = create_rw_tex(d, "pe-fluids.fields", f_ext[0], f_ext[1]);
        let (lit, lit_view) = create_rw_tex(d, "pe-fluids.lit", f_ext[0], f_ext[1]);
        let (radiance, radiance_view) = create_rw_tex(d, "pe-fluids.radiance", w_ext[0], w_ext[1]);
        let (ranges, ranges_view) = create_rw_tex(d, "pe-fluids.ranges", w_ext[0], w_ext[1]);
        let (scattering, scattering_view) =
            create_rw_tex(d, "pe-fluids.scattering", w_ext[0], w_ext[1]);

        let clamp_sampler = d.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("pe-fluids.linearClamp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        // 1 & 2. clearMass & splat share identical layout
        let clear_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-fluids.clearMass.bgl"),
            entries: &[
                bgl_uniform_dyn(0, cs),
                bgl_storage(1, cs, true),
                bgl_storage(2, cs, false),
            ],
        });
        let clear_mass_pipe =
            create_compute(d, "pe-fluids.clearMass", &clear_bgl, &shaders::clear_mass());
        let splat_pipe = create_compute(d, "pe-fluids.splat", &clear_bgl, &shaders::splat());
        let clear_mass_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-fluids.clearMass.bg"),
            layout: &clear_bgl,
            entries: &[
                bg_uniform_dyn(0, &uniform),
                bg_buf(1, &flow),
                bg_buf(2, &kernels),
            ],
        });

        // 3. reconstruct
        let reconstruct_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-fluids.reconstruct.bgl"),
            entries: &[
                bgl_uniform_dyn(0, cs),
                bgl_storage(1, cs, true),
                bgl_storage_tex2d(2, cs),
                bgl_storage(3, cs, false),
            ],
        });
        let reconstruct_pipe = create_compute(
            d,
            "pe-fluids.reconstruct",
            &reconstruct_bgl,
            &shaders::reconstruct(),
        );
        let reconstruct_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-fluids.reconstruct.bg"),
            layout: &reconstruct_bgl,
            entries: &[
                bg_uniform_dyn(0, &uniform),
                bg_buf(1, &flow),
                bg_tex(2, &fields_view),
                bg_buf(3, &kernels),
            ],
        });

        // 4. illuminate
        let illuminate_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-fluids.illuminate.bgl"),
            entries: &[
                bgl_uniform_dyn(0, cs),
                bgl_storage(1, cs, true),
                bgl_tex2d(2, cs),
                bgl_sampler(3, cs),
                bgl_storage_tex2d(4, cs),
            ],
        });
        let illuminate_pipe = create_compute(
            d,
            "pe-fluids.illuminate",
            &illuminate_bgl,
            &shaders::illuminate(),
        );
        let illuminate_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-fluids.illuminate.bg"),
            layout: &illuminate_bgl,
            entries: &[
                bg_uniform_dyn(0, &uniform),
                bg_buf(1, &flow),
                bg_tex(2, &fields_view),
                bg_sam(3, &clamp_sampler),
                bg_tex(4, &lit_view),
            ],
        });

        // 5. survey
        let survey_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-fluids.survey.bgl"),
            entries: &[
                bgl_uniform_dyn(0, cs),
                bgl_storage(1, cs, true),
                bgl_tex2d(2, cs),
                bgl_sampler(3, cs),
                bgl_storage(4, cs, false),
            ],
        });
        let survey_pipe = create_compute(d, "pe-fluids.survey", &survey_bgl, &shaders::survey());
        let survey_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-fluids.survey.bg"),
            layout: &survey_bgl,
            entries: &[
                bg_uniform_dyn(0, &uniform),
                bg_buf(1, &flow),
                bg_tex(2, &lit_view),
                bg_sam(3, &clamp_sampler),
                bg_buf(4, &diagnostics),
            ],
        });

        // 6. integrate (linked compute)
        let integrate_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-fluids.integrate.bgl"),
            entries: &[
                bgl_uniform_dyn(0, cs),
                bgl_storage(1, cs, true),
                bgl_tex2d(2, cs),
                bgl_sampler(3, cs),
                bgl_tex2d(4, cs),
                bgl_storage_tex2d(5, cs),
                bgl_storage_tex2d(6, cs),
                bgl_storage_tex2d(7, cs),
            ],
        });
        let integrate_pipe = create_linked_compute(
            d,
            "pe-fluids.integrate",
            gpu.frame_bind_group_layout,
            &integrate_bgl,
            &shaders::integrate(),
        );
        let integrate_bg = Self::build_integrate_bg(
            d,
            &integrate_bgl,
            &uniform,
            &flow,
            &lit_view,
            &clamp_sampler,
            scene_copy_view,
            &radiance_view,
            &ranges_view,
            &scattering_view,
        );

        // 7 & 8. resolve & glints share identical @group(1) layout
        let resolve_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-fluids.resolve.bgl"),
            entries: &[
                bgl_uniform_dyn(0, vf),
                bgl_storage(1, vf, true),
                bgl_tex2d(2, wgpu::ShaderStages::FRAGMENT),
                bgl_tex2d(3, wgpu::ShaderStages::FRAGMENT),
                bgl_tex2d(4, wgpu::ShaderStages::FRAGMENT),
                bgl_sampler(5, wgpu::ShaderStages::FRAGMENT),
                bgl_tex2d(6, wgpu::ShaderStages::FRAGMENT),
                bgl_tex2d(7, wgpu::ShaderStages::FRAGMENT),
            ],
        });
        let resolve_pipe = create_linked_render(
            d,
            "pe-fluids.resolve",
            gpu.frame_bind_group_layout,
            &resolve_bgl,
            &shaders::resolve(),
            &[Some(wgpu::ColorTargetState {
                format: gpu.hdr_format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
            None,
        );
        let additive = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::OVER,
        };
        let glints_pipe = create_linked_render(
            d,
            "pe-fluids.glints",
            gpu.frame_bind_group_layout,
            &resolve_bgl,
            &shaders::glints(),
            &[
                Some(wgpu::ColorTargetState {
                    format: gpu.hdr_format,
                    blend: Some(additive),
                    write_mask: wgpu::ColorWrites::COLOR,
                }),
                Some(wgpu::ColorTargetState {
                    format: gpu.hdr_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::empty(),
                }),
            ],
            None,
        );
        let resolve_bg = Self::build_resolve_bg(
            d,
            &resolve_bgl,
            &uniform,
            &flow,
            &radiance_view,
            &ranges_view,
            &scattering_view,
            &clamp_sampler,
            scene_copy_view,
            &lit_view,
        );

        // 9. spray
        let spray_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-fluids.spray.bgl"),
            entries: &[bgl_uniform_dyn(0, vf), bgl_storage(1, vf, true)],
        });
        let spray_pipe = create_linked_render(
            d,
            "pe-fluids.spray",
            gpu.frame_bind_group_layout,
            &spray_bgl,
            &shaders::spray(),
            &[
                Some(wgpu::ColorTargetState {
                    format: gpu.hdr_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::COLOR,
                }),
                Some(wgpu::ColorTargetState {
                    format: gpu.hdr_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::empty(),
                }),
            ],
            Some(gpu.depth_format),
        );
        let spray_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-fluids.spray.bg"),
            layout: &spray_bgl,
            entries: &[bg_uniform_dyn(0, &uniform), bg_buf(1, &flow)],
        });

        Self {
            slots,
            flow_stride,
            dispatch_parcels: 96,
            uniform,
            flow,
            kernels,
            diagnostics,
            _fields: fields,
            fields_view,
            _lit: lit,
            lit_view,
            _radiance: radiance,
            radiance_view,
            _ranges: ranges,
            ranges_view,
            _scattering: scattering,
            scattering_view,
            clamp_sampler,
            clear_bgl,
            clear_mass_pipe,
            clear_mass_bg,
            splat_pipe,
            reconstruct_bgl,
            reconstruct_pipe,
            reconstruct_bg,
            illuminate_bgl,
            illuminate_pipe,
            illuminate_bg,
            survey_bgl,
            survey_pipe,
            survey_bg,
            integrate_pipe,
            integrate_bgl,
            integrate_bg,
            resolve_pipe,
            glints_pipe,
            resolve_bgl,
            resolve_bg,
            spray_bgl,
            spray_pipe,
            spray_bg,
        }
    }

    fn ensure_layout(
        &mut self,
        d: &wgpu::Device,
        scene_copy_view: &wgpu::TextureView,
        wanted_slots: u32,
        wanted_stride: u32,
    ) -> bool {
        let target_slots = wanted_slots.clamp(GPU_SLOTS as u32, max_coarse_slots(d));
        let max_stride_hw = ((u64::from(d.limits().max_storage_buffer_binding_size) / 16)
            / u64::from(target_slots.max(1))) as u32;
        let target_stride = wanted_stride
            .max(GPU_FLOW_ROWS_PER_SLOT as u32)
            .min(max_stride_hw.max(GPU_FLOW_ROWS_PER_SLOT as u32));
        let grow_slots = target_slots > self.slots;
        let grow_stride = target_stride > self.flow_stride;
        if !grow_slots && !grow_stride {
            return false;
        }
        let max_dim = d.limits().max_texture_dimension_2d.max(1024);
        self.slots = self.slots.max(target_slots);
        self.flow_stride = self.flow_stride.max(target_stride);
        self.flow = create_storage_buf(
            d,
            "pe-fluids.flow",
            u64::from(self.slots) * u64::from(self.flow_stride) * 16,
            wgpu::BufferUsages::COPY_DST,
        );
        if grow_slots {
            let target = self.slots;
            self.kernels = create_storage_buf(
                d,
                "pe-fluids.kernels",
                u64::from(target) * POOL_CELLS * 4,
                wgpu::BufferUsages::empty(),
            );
            self.diagnostics = create_storage_buf(
                d,
                "pe-fluids.diagnostics",
                u64::from(target) * 16 * 16,
                wgpu::BufferUsages::COPY_SRC,
            );
            let f_ext = coarse_fields_extent(target, max_dim);
            let w_ext = coarse_window_extent(target, max_dim);
            let (fields, fields_view) = create_rw_tex(d, "pe-fluids.fields", f_ext[0], f_ext[1]);
            let (lit, lit_view) = create_rw_tex(d, "pe-fluids.lit", f_ext[0], f_ext[1]);
            let (radiance, radiance_view) =
                create_rw_tex(d, "pe-fluids.radiance", w_ext[0], w_ext[1]);
            let (ranges, ranges_view) = create_rw_tex(d, "pe-fluids.ranges", w_ext[0], w_ext[1]);
            let (scattering, scattering_view) =
                create_rw_tex(d, "pe-fluids.scattering", w_ext[0], w_ext[1]);
            self._fields = fields;
            self.fields_view = fields_view;
            self._lit = lit;
            self.lit_view = lit_view;
            self._radiance = radiance;
            self.radiance_view = radiance_view;
            self._ranges = ranges;
            self.ranges_view = ranges_view;
            self._scattering = scattering;
            self.scattering_view = scattering_view;
        }

        self.clear_mass_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-fluids.clearMass.bg"),
            layout: &self.clear_bgl,
            entries: &[
                bg_uniform_dyn(0, &self.uniform),
                bg_buf(1, &self.flow),
                bg_buf(2, &self.kernels),
            ],
        });
        self.reconstruct_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-fluids.reconstruct.bg"),
            layout: &self.reconstruct_bgl,
            entries: &[
                bg_uniform_dyn(0, &self.uniform),
                bg_buf(1, &self.flow),
                bg_tex(2, &self.fields_view),
                bg_buf(3, &self.kernels),
            ],
        });
        self.illuminate_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-fluids.illuminate.bg"),
            layout: &self.illuminate_bgl,
            entries: &[
                bg_uniform_dyn(0, &self.uniform),
                bg_buf(1, &self.flow),
                bg_tex(2, &self.fields_view),
                bg_sam(3, &self.clamp_sampler),
                bg_tex(4, &self.lit_view),
            ],
        });
        self.survey_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-fluids.survey.bg"),
            layout: &self.survey_bgl,
            entries: &[
                bg_uniform_dyn(0, &self.uniform),
                bg_buf(1, &self.flow),
                bg_tex(2, &self.lit_view),
                bg_sam(3, &self.clamp_sampler),
                bg_buf(4, &self.diagnostics),
            ],
        });
        self.spray_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-fluids.spray.bg"),
            layout: &self.spray_bgl,
            entries: &[bg_uniform_dyn(0, &self.uniform), bg_buf(1, &self.flow)],
        });
        self.rebuild_scene_bgs(d, scene_copy_view);
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn build_integrate_bg(
        d: &wgpu::Device,
        bgl: &wgpu::BindGroupLayout,
        uniform: &wgpu::Buffer,
        flow: &wgpu::Buffer,
        lit_view: &wgpu::TextureView,
        clamp_sampler: &wgpu::Sampler,
        scene_copy_view: &wgpu::TextureView,
        radiance_view: &wgpu::TextureView,
        ranges_view: &wgpu::TextureView,
        scattering_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-fluids.integrate.bg"),
            layout: bgl,
            entries: &[
                bg_uniform_dyn(0, uniform),
                bg_buf(1, flow),
                bg_tex(2, lit_view),
                bg_sam(3, clamp_sampler),
                bg_tex(4, scene_copy_view),
                bg_tex(5, radiance_view),
                bg_tex(6, ranges_view),
                bg_tex(7, scattering_view),
            ],
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn build_resolve_bg(
        d: &wgpu::Device,
        bgl: &wgpu::BindGroupLayout,
        uniform: &wgpu::Buffer,
        flow: &wgpu::Buffer,
        radiance_view: &wgpu::TextureView,
        ranges_view: &wgpu::TextureView,
        scattering_view: &wgpu::TextureView,
        clamp_sampler: &wgpu::Sampler,
        scene_copy_view: &wgpu::TextureView,
        lit_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-fluids.resolve.bg"),
            layout: bgl,
            entries: &[
                bg_uniform_dyn(0, uniform),
                bg_buf(1, flow),
                bg_tex(2, radiance_view),
                bg_tex(3, ranges_view),
                bg_tex(4, scattering_view),
                bg_sam(5, clamp_sampler),
                bg_tex(6, scene_copy_view),
                bg_tex(7, lit_view),
            ],
        })
    }

    fn rebuild_scene_bgs(&mut self, d: &wgpu::Device, scene_copy_view: &wgpu::TextureView) {
        self.integrate_bg = Self::build_integrate_bg(
            d,
            &self.integrate_bgl,
            &self.uniform,
            &self.flow,
            &self.lit_view,
            &self.clamp_sampler,
            scene_copy_view,
            &self.radiance_view,
            &self.ranges_view,
            &self.scattering_view,
        );
        self.resolve_bg = Self::build_resolve_bg(
            d,
            &self.resolve_bgl,
            &self.uniform,
            &self.flow,
            &self.radiance_view,
            &self.ranges_view,
            &self.scattering_view,
            &self.clamp_sampler,
            scene_copy_view,
            &self.lit_view,
        );
    }
}

// ============================================================================
// Lazily-Allocated Detailed 3D GPU Solver Resources (~46.2 MiB)
// ============================================================================

struct DetailGpu {
    slots: u32,
    sun_cols: u32,
    sun_rows: u32,
    atlas_h: u32,
    glow_h: u32,
    bricks: u32,
    particles: u32,
    spec: wgpu::Buffer,
    ground: wgpu::Buffer,
    ctl: wgpu::Buffer,
    tally: wgpu::Buffer,
    _cells: wgpu::Buffer,
    bodies: wgpu::Buffer,
    _fine: wgpu::Buffer,
    press: wgpu::Buffer,
    _rhs: wgpu::Buffer,
    _mask: wgpu::Buffer,
    bricks_buf: wgpu::Buffer,

    va: wgpu::Texture,
    va_view: wgpu::TextureView,
    _vb: wgpu::Texture,
    vb_view: wgpu::TextureView,
    _vc: wgpu::Texture,
    sa: wgpu::Texture,
    sa_view: wgpu::TextureView,
    _sb: wgpu::Texture,
    sb_view: wgpu::TextureView,
    _sc: wgpu::Texture,
    sheet: wgpu::Texture,
    sheet_view: wgpu::TextureView,
    _draft: wgpu::Texture,
    _glow: wgpu::Texture,
    glow_view: wgpu::TextureView,
    _sunmap: wgpu::Texture,
    sunmap_view: wgpu::TextureView,

    setup_bgl: wgpu::BindGroupLayout,
    setup_pipe: wgpu::ComputePipeline,
    setup_bg: wgpu::BindGroup,
    gas_advect_bgl: wgpu::BindGroupLayout,
    gas_advect_pipe: wgpu::ComputePipeline,
    gas_advect_bg: wgpu::BindGroup,
    gas_force_pipe: wgpu::ComputePipeline,
    gas_force_bg: wgpu::BindGroup,
    scatter_pipe: wgpu::ComputePipeline,
    scatter_bg: wgpu::BindGroup,
    prepare_pipe: wgpu::ComputePipeline,
    prepare_bg: wgpu::BindGroup,
    viscous_pipe: wgpu::ComputePipeline,
    viscous_bg: wgpu::BindGroup,
    divergence_pipe: wgpu::ComputePipeline,
    divergence_bg: wgpu::BindGroup,
    relax_pipe: wgpu::ComputePipeline,
    relax_bg: wgpu::BindGroup,
    restrict_pipe: wgpu::ComputePipeline,
    restrict_bg: wgpu::BindGroup,
    lift_pipe: wgpu::ComputePipeline,
    lift_bg: wgpu::BindGroup,
    project_pipe: wgpu::ComputePipeline,
    project_bg: wgpu::BindGroup,
    move_bgl: wgpu::BindGroupLayout,
    move_pipe: wgpu::ComputePipeline,
    move_bg: wgpu::BindGroup,
    spread_pipe: wgpu::ComputePipeline,
    spread_bg: wgpu::BindGroup,
    skin_pipe: wgpu::ComputePipeline,
    skin_a_bg: wgpu::BindGroup,
    skin_b_bg: wgpu::BindGroup,
    reduce_bgl: wgpu::BindGroupLayout,
    reduce_pipe: wgpu::ComputePipeline,
    reduce_bg: wgpu::BindGroup,
    glow_pipe: wgpu::ComputePipeline,
    glow_bg: wgpu::BindGroup,
    shade_pipe: wgpu::ComputePipeline,
    shade_bg: wgpu::BindGroup,

    march_pipe: wgpu::ComputePipeline,
    march_bgl: wgpu::BindGroupLayout,
    march_bg: wgpu::BindGroup,
    dim_pipe: wgpu::RenderPipeline,
    dim_bgl: wgpu::BindGroupLayout,
    dim_bg: wgpu::BindGroup,
    detail_pipe: wgpu::RenderPipeline,
    detail_bgl: wgpu::BindGroupLayout,
    detail_bg: wgpu::BindGroup,
    drops_pipe: wgpu::RenderPipeline,
    drops_bg: wgpu::BindGroup,
}

impl DetailGpu {
    fn new(
        gpu: &GpuCtx<'_>,
        coarse: &CoarseGpu,
        scene_copy_view: &wgpu::TextureView,
        slots_raw: u32,
        bricks_raw: u32,
        particles_raw: u32,
    ) -> Self {
        let d = gpu.device;
        let cs = wgpu::ShaderStages::COMPUTE;
        let vf = wgpu::ShaderStages::VERTEX_FRAGMENT;
        let frag = wgpu::ShaderStages::FRAGMENT;
        let max_dim = d.limits().max_texture_dimension_2d.max(1024);

        let (brick_count, particle_count) = clamp_detail_pool(d, bricks_raw, particles_raw);
        let slots = slots_raw.clamp(GPU_SLOTS as u32, max_detail_slots(d, brick_count));
        let atlas_h = detail::atlas_height_for_bricks_and_slots(brick_count, slots).min(max_dim);
        let glow_h = detail::glow_height_for_bricks_and_slots(brick_count, slots).min(max_dim);
        let (sun_cols, sun_rows) = sunmap_grid(slots, max_dim);
        let pool_cells = u64::from(brick_count) * 512;

        let spec = create_storage_buf(
            d,
            "pe-fluids.detail.spec",
            u64::from(slots) * (detail::ROWS * 16) as u64,
            wgpu::BufferUsages::COPY_DST,
        );
        let ground = create_storage_buf(
            d,
            "pe-fluids.detail.ground",
            u64::from(slots) * (detail::GRID * detail::GRID * 4) as u64,
            wgpu::BufferUsages::COPY_DST,
        );
        let kept = wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST;
        let ctl = create_storage_buf(
            d,
            "pe-fluids.detail.ctl",
            u64::from(slots) * 96 * 16,
            kept,
        );
        let tally = create_storage_buf(
            d,
            "pe-fluids.detail.tally",
            u64::from(slots) * 32 * 4,
            kept,
        );
        let cells = create_storage_buf(
            d,
            "pe-fluids.detail.cells",
            pool_cells * 7 * 4,
            wgpu::BufferUsages::empty(),
        );
        let bodies = create_storage_buf(
            d,
            "pe-fluids.detail.bodies",
            u64::from(particle_count) * 32,
            kept,
        );
        let fine = create_storage_buf(
            d,
            "pe-fluids.detail.fine",
            pool_cells * 16,
            wgpu::BufferUsages::empty(),
        );
        let press = create_storage_buf(
            d,
            "pe-fluids.detail.press",
            pool_cells * 4,
            kept,
        );
        let rhs = create_storage_buf(
            d,
            "pe-fluids.detail.rhs",
            pool_cells * 4,
            wgpu::BufferUsages::empty(),
        );
        let mask = create_storage_buf(
            d,
            "pe-fluids.detail.mask",
            pool_cells * 4,
            wgpu::BufferUsages::empty(),
        );
        let bricks = create_storage_buf(
            d,
            "pe-fluids.detail.bricks",
            u64::from(brick_count) * 4 * 16,
            kept,
        );

        let (va, va_view) = create_rw_tex(d, "pe-fluids.detail.va", 512, atlas_h);
        let (vb, vb_view) = create_rw_tex(d, "pe-fluids.detail.vb", 512, atlas_h);
        let (vc, vc_view) = create_rw_tex(d, "pe-fluids.detail.vc", 512, atlas_h);
        let (sa, sa_view) = create_rw_tex(d, "pe-fluids.detail.sa", 512, atlas_h);
        let (sb, sb_view) = create_rw_tex(d, "pe-fluids.detail.sb", 512, atlas_h);
        let (sc, sc_view) = create_rw_tex(d, "pe-fluids.detail.sc", 512, atlas_h);
        let (sheet, sheet_view) = create_rw_tex(d, "pe-fluids.detail.sheet", 1024, atlas_h);
        let (draft, draft_view) = create_rw_tex(d, "pe-fluids.detail.draft", 1024, atlas_h);
        let (glow, glow_view) = create_rw_tex(d, "pe-fluids.detail.glow", 256, glow_h);
        let (sunmap, sunmap_view) =
            create_rw_tex(d, "pe-fluids.detail.sunmap", sun_cols * 256, sun_rows * 256);

        // 1. setup
        let setup_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-fluids.detail.setup.bgl"),
            entries: &[
                bgl_uniform_dyn(0, cs),
                bgl_storage(1, cs, true),
                bgl_storage(2, cs, true),
                bgl_storage(3, cs, false),
                bgl_storage(4, cs, false),
            ],
        });
        let setup_pipe = create_compute(d, "pe-fluids.detail.setup", &setup_bgl, &shaders::d_setup());
        let setup_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-fluids.detail.setup.bg"),
            layout: &setup_bgl,
            entries: &[
                bg_uniform_dyn(0, &coarse.uniform),
                bg_buf(1, &spec),
                bg_buf(2, &coarse.flow),
                bg_buf(3, &ctl),
                bg_buf(4, &tally),
            ],
        });

        // 2. gasAdvect
        let gas_advect_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-fluids.detail.gasAdvect.bgl"),
            entries: &[
                bgl_uniform_dyn(0, cs),
                bgl_storage(1, cs, true),
                bgl_storage(2, cs, true),
                bgl_storage(3, cs, true),
                bgl_tex2d(4, cs),
                bgl_tex2d(5, cs),
                bgl_sampler(6, cs),
                bgl_storage_tex2d(7, cs),
                bgl_storage_tex2d(8, cs),
            ],
        });
        let gas_advect_pipe = create_compute(
            d,
            "pe-fluids.detail.gasAdvect",
            &gas_advect_bgl,
            &shaders::d_gas_advect(),
        );
        let gas_advect_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-fluids.detail.gasAdvect.bg"),
            layout: &gas_advect_bgl,
            entries: &[
                bg_uniform_dyn(0, &coarse.uniform),
                bg_buf(1, &spec),
                bg_buf(2, &coarse.flow),
                bg_buf(3, &ctl),
                bg_tex(4, &va_view),
                bg_tex(5, &sa_view),
                bg_sam(6, &coarse.clamp_sampler),
                bg_tex(7, &vb_view),
                bg_tex(8, &sb_view),
            ],
        });

        // 3. gasForce
        let gas_force_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-fluids.detail.gasForce.bgl"),
            entries: &[
                bgl_uniform_dyn(0, cs),
                bgl_storage(1, cs, true),
                bgl_storage(2, cs, true),
                bgl_tex2d(3, cs),
                bgl_tex2d(4, cs),
                bgl_tex2d(5, cs),
                bgl_tex2d(6, cs),
                bgl_storage(7, cs, true),
                bgl_sampler(8, cs),
                bgl_storage_tex2d(9, cs),
                bgl_storage_tex2d(10, cs),
            ],
        });
        let gas_force_pipe = create_compute(
            d,
            "pe-fluids.detail.gasForce",
            &gas_force_bgl,
            &shaders::d_gas_force(),
        );
        let gas_force_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-fluids.detail.gasForce.bg"),
            layout: &gas_force_bgl,
            entries: &[
                bg_uniform_dyn(0, &coarse.uniform),
                bg_buf(1, &spec),
                bg_buf(2, &ctl),
                bg_tex(3, &va_view),
                bg_tex(4, &sa_view),
                bg_tex(5, &vb_view),
                bg_tex(6, &sb_view),
                bg_buf(7, &bricks),
                bg_sam(8, &coarse.clamp_sampler),
                bg_tex(9, &vc_view),
                bg_tex(10, &sc_view),
            ],
        });

        // 4. scatter
        let scatter_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-fluids.detail.scatter.bgl"),
            entries: &[
                bgl_uniform_dyn(0, cs),
                bgl_storage(1, cs, true),
                bgl_storage(2, cs, true),
                bgl_storage(3, cs, true),
                bgl_storage(4, cs, false),
            ],
        });
        let scatter_pipe =
            create_compute(d, "pe-fluids.detail.scatter", &scatter_bgl, &shaders::d_scatter());
        let scatter_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-fluids.detail.scatter.bg"),
            layout: &scatter_bgl,
            entries: &[
                bg_uniform_dyn(0, &coarse.uniform),
                bg_buf(1, &spec),
                bg_buf(2, &ctl),
                bg_buf(3, &bodies),
                bg_buf(4, &cells),
            ],
        });

        // 5. prepare
        let prepare_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-fluids.detail.prepare.bgl"),
            entries: &[
                bgl_uniform_dyn(0, cs),
                bgl_storage(1, cs, true),
                bgl_storage(2, cs, true),
                bgl_storage(3, cs, true),
                bgl_storage(4, cs, true),
                bgl_tex2d(5, cs),
                bgl_sampler(6, cs),
                bgl_storage(7, cs, false),
                bgl_storage(8, cs, false),
                bgl_storage_tex2d(9, cs),
                bgl_storage_tex2d(10, cs),
            ],
        });
        let prepare_pipe =
            create_compute(d, "pe-fluids.detail.prepare", &prepare_bgl, &shaders::d_prepare());
        let prepare_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-fluids.detail.prepare.bg"),
            layout: &prepare_bgl,
            entries: &[
                bg_uniform_dyn(0, &coarse.uniform),
                bg_buf(1, &spec),
                bg_buf(2, &ctl),
                bg_buf(3, &ground),
                bg_buf(4, &bricks),
                bg_tex(5, &sheet_view),
                bg_sam(6, &coarse.clamp_sampler),
                bg_buf(7, &mask),
                bg_buf(8, &cells),
                bg_tex(9, &vb_view),
                bg_tex(10, &sb_view),
            ],
        });

        // 6. viscous
        let viscous_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-fluids.detail.viscous.bgl"),
            entries: &[
                bgl_uniform_dyn(0, cs),
                bgl_storage(1, cs, true),
                bgl_storage(2, cs, true),
                bgl_storage(3, cs, true),
                bgl_tex2d(4, cs),
                bgl_storage(5, cs, false),
            ],
        });
        // The native library clears workgroup memory at the start of every workgroup, also in bricks
        // with nothing to do. On Metal that took 31 ms a tick here, because one variable of more than
        // 8 KB is cleared about a hundred times slower. This shader can do without: `wg_active` is
        // written before `workgroupUniformLoad`, and every slot of `U` and `N` is written before the
        // barrier that comes ahead of their first read. A browser always clears.
        let viscous_pipe = create_compute_with(
            d,
            "pe-fluids.detail.viscous",
            &viscous_bgl,
            &shaders::d_viscous(),
            wgpu::PipelineCompilationOptions {
                zero_initialize_workgroup_memory: false,
                ..Default::default()
            },
        );
        let viscous_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-fluids.detail.viscous.bg"),
            layout: &viscous_bgl,
            entries: &[
                bg_uniform_dyn(0, &coarse.uniform),
                bg_buf(1, &spec),
                bg_buf(2, &ctl),
                bg_buf(3, &mask),
                bg_tex(4, &vb_view),
                bg_buf(5, &cells),
            ],
        });

        // 7. divergence
        let divergence_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-fluids.detail.divergence.bgl"),
            entries: &[
                bgl_uniform_dyn(0, cs),
                bgl_storage(1, cs, true),
                bgl_storage(2, cs, true),
                bgl_storage(3, cs, true),
                bgl_tex2d(4, cs),
                bgl_storage(5, cs, false),
                bgl_storage(6, cs, false),
                bgl_storage(7, cs, false),
            ],
        });
        let divergence_pipe = create_compute(
            d,
            "pe-fluids.detail.divergence",
            &divergence_bgl,
            &shaders::d_divergence(),
        );
        let divergence_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-fluids.detail.divergence.bg"),
            layout: &divergence_bgl,
            entries: &[
                bg_uniform_dyn(0, &coarse.uniform),
                bg_buf(1, &spec),
                bg_buf(2, &ctl),
                bg_buf(3, &mask),
                bg_tex(4, &vc_view),
                bg_buf(5, &cells),
                bg_buf(6, &rhs),
                bg_buf(7, &press),
            ],
        });

        // 8. relax
        let relax_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-fluids.detail.relax.bgl"),
            entries: &[
                bgl_uniform_dyn(0, cs),
                bgl_storage(1, cs, true),
                bgl_storage(2, cs, true),
                bgl_storage(3, cs, true),
                bgl_storage(4, cs, true),
                bgl_storage(5, cs, true),
                bgl_storage(6, cs, false),
            ],
        });
        let relax_pipe = create_compute(d, "pe-fluids.detail.relax", &relax_bgl, &shaders::d_relax());
        let relax_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-fluids.detail.relax.bg"),
            layout: &relax_bgl,
            entries: &[
                bg_uniform_dyn(0, &coarse.uniform),
                bg_buf(1, &spec),
                bg_buf(2, &ctl),
                bg_buf(3, &mask),
                bg_buf(4, &rhs),
                bg_buf(5, &bricks),
                bg_buf(6, &press),
            ],
        });

        // 9. restrict
        let restrict_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-fluids.detail.restrict.bgl"),
            entries: &[
                bgl_uniform_dyn(0, cs),
                bgl_storage(1, cs, true),
                bgl_storage(2, cs, true),
                bgl_storage(3, cs, true),
                bgl_storage(4, cs, true),
                bgl_storage(5, cs, false),
            ],
        });
        let restrict_pipe =
            create_compute(d, "pe-fluids.detail.restrict", &restrict_bgl, &shaders::d_restrict());
        let restrict_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-fluids.detail.restrict.bg"),
            layout: &restrict_bgl,
            entries: &[
                bg_uniform_dyn(0, &coarse.uniform),
                bg_buf(1, &spec),
                bg_buf(2, &mask),
                bg_buf(3, &press),
                bg_buf(4, &rhs),
                bg_buf(5, &bricks),
            ],
        });

        // 10. lift
        let lift_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-fluids.detail.lift.bgl"),
            entries: &[
                bgl_uniform_dyn(0, cs),
                bgl_storage(1, cs, true),
                bgl_storage(2, cs, false),
            ],
        });
        let lift_pipe = create_compute(d, "pe-fluids.detail.lift", &lift_bgl, &shaders::d_lift());
        let lift_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-fluids.detail.lift.bg"),
            layout: &lift_bgl,
            entries: &[
                bg_uniform_dyn(0, &coarse.uniform),
                bg_buf(1, &spec),
                bg_buf(2, &bricks),
            ],
        });

        // 11. project
        let project_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-fluids.detail.project.bgl"),
            entries: &[
                bgl_uniform_dyn(0, cs),
                bgl_storage(1, cs, true),
                bgl_storage(2, cs, true),
                bgl_storage(3, cs, true),
                bgl_tex2d(4, cs),
                bgl_tex2d(5, cs),
                bgl_storage(6, cs, false),
                bgl_storage_tex2d(7, cs),
                bgl_storage_tex2d(8, cs),
            ],
        });
        let project_pipe =
            create_compute(d, "pe-fluids.detail.project", &project_bgl, &shaders::d_project());
        let project_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-fluids.detail.project.bg"),
            layout: &project_bgl,
            entries: &[
                bg_uniform_dyn(0, &coarse.uniform),
                bg_buf(1, &spec),
                bg_buf(2, &mask),
                bg_buf(3, &press),
                bg_tex(4, &vc_view),
                bg_tex(5, &sc_view),
                bg_buf(6, &cells),
                bg_tex(7, &va_view),
                bg_tex(8, &sa_view),
            ],
        });

        // 12. move
        let move_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-fluids.detail.move.bgl"),
            entries: &[
                bgl_uniform_dyn(0, cs),
                bgl_storage(1, cs, true),
                bgl_storage(2, cs, true),
                bgl_storage(3, cs, true),
                bgl_storage(4, cs, true),
                bgl_tex2d(5, cs),
                bgl_tex2d(6, cs),
                bgl_storage(7, cs, false),
                bgl_storage(8, cs, false),
            ],
        });
        let move_pipe = create_compute(d, "pe-fluids.detail.move", &move_bgl, &shaders::d_move());
        let move_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-fluids.detail.move.bg"),
            layout: &move_bgl,
            entries: &[
                bg_uniform_dyn(0, &coarse.uniform),
                bg_buf(1, &spec),
                bg_buf(2, &coarse.flow),
                bg_buf(3, &ctl),
                bg_buf(4, &ground),
                bg_tex(5, &va_view),
                bg_tex(6, &vb_view),
                bg_buf(7, &bodies),
                bg_buf(8, &tally),
            ],
        });

        // 13. spread
        let spread_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-fluids.detail.spread.bgl"),
            entries: &[
                bgl_uniform_dyn(0, cs),
                bgl_storage(1, cs, true),
                bgl_storage(2, cs, true),
                bgl_storage(3, cs, false),
            ],
        });
        let spread_pipe =
            create_compute(d, "pe-fluids.detail.spread", &spread_bgl, &shaders::d_spread());
        let spread_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-fluids.detail.spread.bg"),
            layout: &spread_bgl,
            entries: &[
                bg_uniform_dyn(0, &coarse.uniform),
                bg_buf(1, &spec),
                bg_buf(2, &bodies),
                bg_buf(3, &fine),
            ],
        });

        // 14. skin (skinA: sc -> draft, skinB: draft -> sheet)
        let skin_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-fluids.detail.skin.bgl"),
            entries: &[
                bgl_uniform_dyn(0, cs),
                bgl_storage(1, cs, true),
                bgl_tex2d(2, cs),
                bgl_storage(3, cs, false),
                bgl_storage_tex2d(4, cs),
            ],
        });
        // Not cleared, as with viscous: `A` is filled first, `B` is written in the columns that the
        // next step reads, and each is written before the barrier ahead of that step.
        let skin_pipe = create_compute_with(d, "pe-fluids.detail.skin", &skin_bgl, &shaders::d_skin(),
            wgpu::PipelineCompilationOptions { zero_initialize_workgroup_memory: false, ..Default::default() });
        let skin_a_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-fluids.detail.skinA.bg"),
            layout: &skin_bgl,
            entries: &[
                bg_uniform_dyn(0, &coarse.uniform),
                bg_buf(1, &spec),
                bg_tex(2, &sc_view),
                bg_buf(3, &fine),
                bg_tex(4, &draft_view),
            ],
        });
        let skin_b_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-fluids.detail.skinB.bg"),
            layout: &skin_bgl,
            entries: &[
                bg_uniform_dyn(0, &coarse.uniform),
                bg_buf(1, &spec),
                bg_tex(2, &draft_view),
                bg_buf(3, &fine),
                bg_tex(4, &sheet_view),
            ],
        });

        // 15. reduce
        let reduce_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-fluids.detail.reduce.bgl"),
            entries: &[
                bgl_uniform_dyn(0, cs),
                bgl_storage(1, cs, true),
                bgl_storage(2, cs, true),
                bgl_tex2d(3, cs),
                bgl_tex2d(4, cs),
                bgl_storage(5, cs, false),
            ],
        });
        let reduce_pipe =
            create_compute(d, "pe-fluids.detail.reduce", &reduce_bgl, &shaders::d_reduce());
        let reduce_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-fluids.detail.reduce.bg"),
            layout: &reduce_bgl,
            entries: &[
                bg_uniform_dyn(0, &coarse.uniform),
                bg_buf(1, &spec),
                bg_buf(2, &coarse.flow),
                bg_tex(3, &va_view),
                bg_tex(4, &sa_view),
                bg_buf(5, &bricks),
            ],
        });

        // 16. glow
        let glow_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-fluids.detail.glow.bgl"),
            entries: &[
                bgl_uniform_dyn(0, cs),
                bgl_storage(1, cs, true),
                bgl_storage(2, cs, true),
                bgl_storage_tex2d(3, cs),
            ],
        });
        let glow_pipe = create_compute(d, "pe-fluids.detail.glow", &glow_bgl, &shaders::d_glow());
        let glow_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-fluids.detail.glow.bg"),
            layout: &glow_bgl,
            entries: &[
                bg_uniform_dyn(0, &coarse.uniform),
                bg_buf(1, &spec),
                bg_buf(2, &bricks),
                bg_tex(3, &glow_view),
            ],
        });

        // 17. shade
        let shade_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-fluids.detail.shade.bgl"),
            entries: &[
                bgl_uniform_dyn(0, cs),
                bgl_storage(1, cs, true),
                bgl_tex2d(2, cs),
                bgl_tex2d(3, cs),
                bgl_sampler(4, cs),
                bgl_storage_tex2d(5, cs),
            ],
        });
        let shade_pipe = create_compute(d, "pe-fluids.detail.shade", &shade_bgl, &shaders::d_shade());
        let shade_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-fluids.detail.shade.bg"),
            layout: &shade_bgl,
            entries: &[
                bg_uniform_dyn(0, &coarse.uniform),
                bg_buf(1, &spec),
                bg_tex(2, &sa_view),
                bg_tex(3, &sheet_view),
                bg_sam(4, &coarse.clamp_sampler),
                bg_tex(5, &sunmap_view),
            ],
        });

        // 18. march (linked compute)
        let march_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-fluids.detail.march.bgl"),
            entries: &[
                bgl_uniform_dyn(0, cs),
                bgl_storage(1, cs, true),
                bgl_storage(2, cs, true),
                bgl_tex2d(3, cs),
                bgl_tex2d(4, cs),
                bgl_tex2d(5, cs),
                bgl_tex2d(6, cs),
                bgl_tex2d(7, cs),
                bgl_sampler(8, cs),
                bgl_tex2d(9, cs),
                bgl_storage_tex2d(10, cs),
                bgl_storage_tex2d(11, cs),
                bgl_storage_tex2d(12, cs),
            ],
        });
        let march_pipe = create_linked_compute(
            d,
            "pe-fluids.detail.march",
            gpu.frame_bind_group_layout,
            &march_bgl,
            &shaders::d_march(),
        );
        let march_bg = Self::build_march_bg(
            d,
            &march_bgl,
            &coarse.uniform,
            &spec,
            &ctl,
            &sa_view,
            &sb_view,
            &sheet_view,
            &glow_view,
            &sunmap_view,
            &coarse.clamp_sampler,
            scene_copy_view,
            &coarse.radiance_view,
            &coarse.ranges_view,
            &coarse.scattering_view,
        );

        // 19. dim (linked alpha-blend darken)
        let dim_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-fluids.detail.dim.bgl"),
            entries: &[
                bgl_uniform_dyn(0, vf),
                bgl_storage(1, vf, true),
                bgl_tex2d(2, frag),
                bgl_tex2d(3, frag),
            ],
        });
        let dim_pipe = create_linked_render(
            d,
            "pe-fluids.detail.dim",
            gpu.frame_bind_group_layout,
            &dim_bgl,
            &shaders::d_dim(),
            &[
                Some(wgpu::ColorTargetState {
                    format: gpu.hdr_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::COLOR,
                }),
                Some(wgpu::ColorTargetState {
                    format: gpu.hdr_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::empty(),
                }),
            ],
            None,
        );
        let dim_bg = Self::build_dim_bg(d, &dim_bgl, &coarse.uniform, &spec, &sunmap_view, scene_copy_view);

        // 20. detail (linked replace composite + motion)
        let detail_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-fluids.detail.detail.bgl"),
            entries: &[
                bgl_uniform_dyn(0, vf),
                bgl_storage(1, vf, true),
                bgl_tex2d(2, frag),
                bgl_tex2d(3, frag),
                bgl_tex2d(4, frag),
                bgl_tex2d(5, frag),
                bgl_tex2d(6, frag),
                bgl_sampler(7, frag),
                bgl_tex2d(8, frag),
            ],
        });
        let detail_pipe = create_linked_render(
            d,
            "pe-fluids.detail.detail",
            gpu.frame_bind_group_layout,
            &detail_bgl,
            &shaders::d_detail(),
            &[
                Some(wgpu::ColorTargetState {
                    format: gpu.hdr_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                }),
                Some(wgpu::ColorTargetState {
                    format: gpu.hdr_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                }),
            ],
            None,
        );
        let detail_bg = Self::build_detail_bg(
            d,
            &detail_bgl,
            &coarse.uniform,
            &spec,
            &coarse.radiance_view,
            &coarse.ranges_view,
            &coarse.scattering_view,
            &va_view,
            &sheet_view,
            &coarse.clamp_sampler,
            scene_copy_view,
        );

        // 21. drops (linked depth-tested alpha droplets)
        let drops_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-fluids.detail.drops.bgl"),
            entries: &[
                bgl_uniform_dyn(0, vf),
                bgl_storage(1, vf, true),
                bgl_storage(2, wgpu::ShaderStages::VERTEX, true),
                bgl_tex2d(3, wgpu::ShaderStages::VERTEX),
                bgl_sampler(4, wgpu::ShaderStages::VERTEX),
            ],
        });
        let drops_pipe = create_linked_render(
            d,
            "pe-fluids.detail.drops",
            gpu.frame_bind_group_layout,
            &drops_bgl,
            &shaders::d_drops(),
            &[
                Some(wgpu::ColorTargetState {
                    format: gpu.hdr_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::COLOR,
                }),
                Some(wgpu::ColorTargetState {
                    format: gpu.hdr_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::empty(),
                }),
            ],
            Some(gpu.depth_format),
        );
        let drops_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-fluids.detail.drops.bg"),
            layout: &drops_bgl,
            entries: &[
                bg_uniform_dyn(0, &coarse.uniform),
                bg_buf(1, &spec),
                bg_buf(2, &bodies),
                bg_tex(3, &sheet_view),
                bg_sam(4, &coarse.clamp_sampler),
            ],
        });

        Self {
            slots,
            sun_cols,
            sun_rows,
            atlas_h,
            glow_h,
            bricks: brick_count,
            particles: particle_count,
            spec,
            ground,
            ctl,
            tally,
            _cells: cells,
            bodies,
            _fine: fine,
            press,
            _rhs: rhs,
            _mask: mask,
            bricks_buf: bricks,
            va,
            va_view,
            _vb: vb,
            vb_view,
            _vc: vc,
            sa,
            sa_view,
            _sb: sb,
            sb_view,
            _sc: sc,
            sheet,
            sheet_view,
            _draft: draft,
            _glow: glow,
            glow_view,
            _sunmap: sunmap,
            sunmap_view,
            setup_bgl,
            setup_pipe,
            setup_bg,
            gas_advect_bgl,
            gas_advect_pipe,
            gas_advect_bg,
            gas_force_pipe,
            gas_force_bg,
            scatter_pipe,
            scatter_bg,
            prepare_pipe,
            prepare_bg,
            viscous_pipe,
            viscous_bg,
            divergence_pipe,
            divergence_bg,
            relax_pipe,
            relax_bg,
            restrict_pipe,
            restrict_bg,
            lift_pipe,
            lift_bg,
            project_pipe,
            project_bg,
            move_bgl,
            move_pipe,
            move_bg,
            spread_pipe,
            spread_bg,
            skin_pipe,
            skin_a_bg,
            skin_b_bg,
            reduce_bgl,
            reduce_pipe,
            reduce_bg,
            glow_pipe,
            glow_bg,
            shade_pipe,
            shade_bg,
            march_pipe,
            march_bgl,
            march_bg,
            dim_pipe,
            dim_bgl,
            dim_bg,
            detail_pipe,
            detail_bgl,
            detail_bg,
            drops_pipe,
            drops_bg,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn build_march_bg(
        d: &wgpu::Device,
        bgl: &wgpu::BindGroupLayout,
        uniform: &wgpu::Buffer,
        spec: &wgpu::Buffer,
        ctl: &wgpu::Buffer,
        sa_view: &wgpu::TextureView,
        sb_view: &wgpu::TextureView,
        sheet_view: &wgpu::TextureView,
        glow_view: &wgpu::TextureView,
        sunmap_view: &wgpu::TextureView,
        clamp_sampler: &wgpu::Sampler,
        scene_copy_view: &wgpu::TextureView,
        radiance_view: &wgpu::TextureView,
        ranges_view: &wgpu::TextureView,
        scattering_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-fluids.detail.march.bg"),
            layout: bgl,
            entries: &[
                bg_uniform_dyn(0, uniform),
                bg_buf(1, spec),
                bg_buf(2, ctl),
                bg_tex(3, sa_view),
                bg_tex(4, sb_view),
                bg_tex(5, sheet_view),
                bg_tex(6, glow_view),
                bg_tex(7, sunmap_view),
                bg_sam(8, clamp_sampler),
                bg_tex(9, scene_copy_view),
                bg_tex(10, radiance_view),
                bg_tex(11, ranges_view),
                bg_tex(12, scattering_view),
            ],
        })
    }

    fn build_dim_bg(
        d: &wgpu::Device,
        bgl: &wgpu::BindGroupLayout,
        uniform: &wgpu::Buffer,
        spec: &wgpu::Buffer,
        sunmap_view: &wgpu::TextureView,
        scene_copy_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-fluids.detail.dim.bg"),
            layout: bgl,
            entries: &[
                bg_uniform_dyn(0, uniform),
                bg_buf(1, spec),
                bg_tex(2, sunmap_view),
                bg_tex(3, scene_copy_view),
            ],
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn build_detail_bg(
        d: &wgpu::Device,
        bgl: &wgpu::BindGroupLayout,
        uniform: &wgpu::Buffer,
        spec: &wgpu::Buffer,
        radiance_view: &wgpu::TextureView,
        ranges_view: &wgpu::TextureView,
        scattering_view: &wgpu::TextureView,
        va_view: &wgpu::TextureView,
        sheet_view: &wgpu::TextureView,
        clamp_sampler: &wgpu::Sampler,
        scene_copy_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-fluids.detail.detail.bg"),
            layout: bgl,
            entries: &[
                bg_uniform_dyn(0, uniform),
                bg_buf(1, spec),
                bg_tex(2, radiance_view),
                bg_tex(3, ranges_view),
                bg_tex(4, scattering_view),
                bg_tex(5, va_view),
                bg_tex(6, sheet_view),
                bg_sam(7, clamp_sampler),
                bg_tex(8, scene_copy_view),
            ],
        })
    }

    fn rebuild_coarse_bgs(
        &mut self,
        d: &wgpu::Device,
        coarse: &CoarseGpu,
        scene_copy_view: &wgpu::TextureView,
    ) {
        self.setup_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-fluids.detail.setup.bg"),
            layout: &self.setup_bgl,
            entries: &[
                bg_uniform_dyn(0, &coarse.uniform),
                bg_buf(1, &self.spec),
                bg_buf(2, &coarse.flow),
                bg_buf(3, &self.ctl),
                bg_buf(4, &self.tally),
            ],
        });
        self.gas_advect_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-fluids.detail.gasAdvect.bg"),
            layout: &self.gas_advect_bgl,
            entries: &[
                bg_uniform_dyn(0, &coarse.uniform),
                bg_buf(1, &self.spec),
                bg_buf(2, &coarse.flow),
                bg_buf(3, &self.ctl),
                bg_tex(4, &self.va_view),
                bg_tex(5, &self.sa_view),
                bg_sam(6, &coarse.clamp_sampler),
                bg_tex(7, &self.vb_view),
                bg_tex(8, &self.sb_view),
            ],
        });
        self.move_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-fluids.detail.move.bg"),
            layout: &self.move_bgl,
            entries: &[
                bg_uniform_dyn(0, &coarse.uniform),
                bg_buf(1, &self.spec),
                bg_buf(2, &coarse.flow),
                bg_buf(3, &self.ctl),
                bg_buf(4, &self.ground),
                bg_tex(5, &self.va_view),
                bg_tex(6, &self.vb_view),
                bg_buf(7, &self.bodies),
                bg_buf(8, &self.tally),
            ],
        });
        self.reduce_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-fluids.detail.reduce.bg"),
            layout: &self.reduce_bgl,
            entries: &[
                bg_uniform_dyn(0, &coarse.uniform),
                bg_buf(1, &self.spec),
                bg_buf(2, &coarse.flow),
                bg_tex(3, &self.va_view),
                bg_tex(4, &self.sa_view),
                bg_buf(5, &self.bricks_buf),
            ],
        });
        self.rebuild_scene_bgs(d, coarse, scene_copy_view);
    }

    fn rebuild_scene_bgs(
        &mut self,
        d: &wgpu::Device,
        coarse: &CoarseGpu,
        scene_copy_view: &wgpu::TextureView,
    ) {
        self.march_bg = Self::build_march_bg(
            d,
            &self.march_bgl,
            &coarse.uniform,
            &self.spec,
            &self.ctl,
            &self.sa_view,
            &self.sb_view,
            &self.sheet_view,
            &self.glow_view,
            &self.sunmap_view,
            &coarse.clamp_sampler,
            scene_copy_view,
            &coarse.radiance_view,
            &coarse.ranges_view,
            &coarse.scattering_view,
        );
        self.dim_bg = Self::build_dim_bg(
            d,
            &self.dim_bgl,
            &coarse.uniform,
            &self.spec,
            &self.sunmap_view,
            scene_copy_view,
        );
        self.detail_bg = Self::build_detail_bg(
            d,
            &self.detail_bgl,
            &coarse.uniform,
            &self.spec,
            &coarse.radiance_view,
            &coarse.ranges_view,
            &coarse.scattering_view,
            &self.va_view,
            &self.sheet_view,
            &coarse.clamp_sampler,
            scene_copy_view,
        );
    }
}

// ============================================================================
// FluidsRenderInstance
// ============================================================================

pub struct FluidsRenderInstance {
    hdr_format: wgpu::TextureFormat,
    extent: [u32; 2],
    scene_copy: wgpu::Texture,
    scene_copy_view: wgpu::TextureView,
    coarse: CoarseGpu,
    detail: Option<DetailGpu>,

    last_tick: Option<u32>,
    last_ground_gen: u32,
    has_coarse_visible: bool,
    has_detail_active: bool,
    should_step_sim: bool,
    compact_profile: bool,
    passes_encoded: u64,
    #[cfg(feature = "path-tracer")]
    tracing: trace::Tracing,
}

impl FluidsRenderInstance {
    pub fn new(gpu: &GpuCtx<'_>, project: &Project) -> Result<Self, String> {
        let extent = [gpu.extent[0].max(1), gpu.extent[1].max(1)];
        let (scene_copy, scene_copy_view) = create_scene_copy(gpu.device, extent, gpu.hdr_format);
        let coarse = CoarseGpu::new(gpu, &scene_copy_view);

        // Allocate DetailGpu eagerly ONLY if the authored config already enables detail;
        // otherwise keep it None until runtime script calls `detail({enabled: true})`.
        let cfg_opt = FluidsConfig::from_project(project).ok().flatten();
        let detail = cfg_opt
            .as_ref()
            .filter(|c| c.has_detail())
            .map(|c| {
                let wanted_detail_slots = c
                    .regions
                    .iter()
                    .filter(|r| r.detail.as_ref().is_some_and(|d| d.enabled))
                    .count()
                    .clamp(GPU_SLOTS, MAX_DETAIL_SLOTS) as u32;
                DetailGpu::new(
                    gpu,
                    &coarse,
                    &scene_copy_view,
                    wanted_detail_slots,
                    c.resolved_detail_bricks(),
                    c.resolved_detail_particles(),
                )
            });

        Ok(Self {
            hdr_format: gpu.hdr_format,
            extent,
            scene_copy,
            scene_copy_view,
            coarse,
            detail,
            last_tick: None,
            last_ground_gen: 0,
            has_coarse_visible: false,
            has_detail_active: false,
            should_step_sim: false,
            compact_profile: false,
            passes_encoded: 0,
            #[cfg(feature = "path-tracer")]
            tracing: Default::default(),
        })
    }

    pub fn has_detail_gpu(&self) -> bool {
        self.detail.is_some()
    }

    fn upload_uniforms(&self, queue: &wgpu::Queue, ids: [u32; 4], sun: [f32; 4], extra: [u32; 4]) {
        let slots: [[u32; 4]; UNIFORM_SLOTS] = [
            [0, 0, 0, 0],
            [1, 0, 0, 0],
            [0, 3, 0, 0],
            [1, 1, 0, 0],
        ];
        let mut staging = vec![0u8; UNIFORM_STRIDE as usize * UNIFORM_SLOTS];
        for (i, params) in slots.iter().enumerate() {
            let u = FluidsUniform {
                ids,
                sun,
                params: *params,
                extra,
            };
            let bytes = bytemuck::bytes_of(&u);
            let off = i * UNIFORM_STRIDE as usize;
            staging[off..off + bytes.len()].copy_from_slice(bytes);
        }
        queue.write_buffer(&self.coarse.uniform, 0, &staging);
    }

    fn upload_detail_packets(
        &mut self,
        queue: &wgpu::Queue,
        packets: &DetailPackets,
        order: &[usize],
        prioritized: bool,
    ) {
        let Some(det) = &self.detail else {
            return;
        };
        let slot_cap = det.slots as usize;
        let mut spec_bytes = vec![0u8; slot_cap * detail::ROWS * 16];
        let bricks_pair = [det.bricks, (det.bricks / 4).max(32)];
        let eff_share = slot_cap.max(1) as u32;
        for (dst_slot, &src_slot) in order.iter().take(slot_cap).enumerate() {
            if src_slot >= packets.spec.len() {
                continue;
            }
            let mut row_block = packets.spec[src_slot];
            if prioritized && row_block[0][1] > 0.5 {
                row_block[1][3] = eff_share as f32;
                for q in 0..2 {
                    let bricks_slot = (bricks_pair[q] / eff_share).max(1);
                    row_block[4 + q][3] = (dst_slot as u32).saturating_mul(bricks_slot) as f32;
                }
            }
            let off = dst_slot * detail::ROWS * 16;
            spec_bytes[off..off + detail::ROWS * 16]
                .copy_from_slice(bytemuck::cast_slice(&row_block));
        }
        queue.write_buffer(&det.spec, 0, &spec_bytes);

        if packets.ground_generation != self.last_ground_gen || prioritized {
            let mut ground_bytes = vec![0u8; slot_cap * detail::GRID * detail::GRID * 4];
            let g_bytes = detail::GRID * detail::GRID * 4;
            for (dst_slot, &src_slot) in order.iter().take(slot_cap).enumerate() {
                if src_slot >= packets.ground.len() {
                    continue;
                }
                let off = dst_slot * g_bytes;
                ground_bytes[off..off + g_bytes]
                    .copy_from_slice(bytemuck::cast_slice(&packets.ground[src_slot]));
            }
            queue.write_buffer(&det.ground, 0, &ground_bytes);
            self.last_ground_gen = packets.ground_generation;
        }
    }
}

fn fluids(sim: Option<&dyn PluginState>) -> Option<&FluidsState> {
    sim.and_then(|s| s.as_any().downcast_ref())
}

impl RenderPluginInstance for FluidsRenderInstance {
    fn id(&self) -> PluginId {
        "fluids"
    }

    fn stages(&self) -> &'static [RenderStage] {
        &[RenderStage::PreCompute, RenderStage::Translucent]
    }

    fn prepare(&mut self, gpu: &GpuCtx<'_>, sim: Option<&dyn PluginState>, frame: &FrameView<'_>) {
        self.compact_profile = frame.compact_profile;

        let Some(state) = fluids(sim) else {
            self.has_coarse_visible = false;
            self.has_detail_active = false;
            self.should_step_sim = false;
            return;
        };

        self.has_coarse_visible = state.has_coarse_visible;
        self.has_detail_active = state.has_detail_active;
        #[cfg(feature = "path-tracer")]
        self.tracing.show(state);

        // Grow coarse presentation slots and per-slot flow stride dynamically.
        let wanted_slots = (state.gpu_flow.len() as u32).max(GPU_SLOTS as u32);
        let wanted_stride = state.gpu_flow_stride();
        let coarse_grown = self.coarse.ensure_layout(
            gpu.device,
            &self.scene_copy_view,
            wanted_slots,
            wanted_stride,
        );

        // Lazily allocate (or resize) DetailGpu ONLY when detailed fluids become active.
        let mut detail_reallocated = false;
        if self.has_detail_active {
            let (want_bricks, want_particles) = clamp_detail_pool(
                gpu.device,
                state.detail_bricks(),
                state.detail_particles(),
            );
            let raw_detail_slots = state
                .gpu_detail
                .as_ref()
                .map_or(GPU_SLOTS, |p| p.spec.len()) as u32;
            let want_detail_slots = raw_detail_slots.clamp(
                GPU_SLOTS as u32,
                max_detail_slots(gpu.device, want_bricks),
            );
            let max_dim = gpu.device.limits().max_texture_dimension_2d.max(1024);
            let want_atlas_h =
                detail::atlas_height_for_bricks_and_slots(want_bricks, want_detail_slots)
                    .min(max_dim);
            let want_glow_h =
                detail::glow_height_for_bricks_and_slots(want_bricks, want_detail_slots)
                    .min(max_dim);
            let needs_alloc = self.detail.as_ref().is_none_or(|d| {
                d.slots != want_detail_slots
                    || d.bricks != want_bricks
                    || d.particles != want_particles
                    || d.atlas_h != want_atlas_h
                    || d.glow_h != want_glow_h
            });
            if needs_alloc {
                self.detail = Some(DetailGpu::new(
                    gpu,
                    &self.coarse,
                    &self.scene_copy_view,
                    want_detail_slots,
                    want_bricks,
                    want_particles,
                ));
                self.last_ground_gen = 0;
                detail_reallocated = true;
            } else if coarse_grown
                && let Some(det) = &mut self.detail
            {
                det.rebuild_coarse_bgs(gpu.device, &self.coarse, &self.scene_copy_view);
            }
        } else if coarse_grown
            && let Some(det) = &mut self.detail
        {
            det.rebuild_coarse_bgs(gpu.device, &self.coarse, &self.scene_copy_view);
        }

        // Camera-distance prioritization when active detailed regions exceed GPU detail slots.
        let active_detail_gpu_slots = self.detail.as_ref().map_or(0, |d| d.slots as usize);
        let raw_detail_count = state.gpu_detail.as_ref().map_or(0, |p| {
            p.region_ids.iter().filter(|&&id| id != 0).count()
        });
        let prioritized_detail =
            self.has_detail_active && active_detail_gpu_slots > 0 && raw_detail_count > active_detail_gpu_slots;
        let mut slot_order: Vec<usize> = (0..state.gpu_flow.len()).collect();
        if prioritized_detail
            && let Some(packets) = &state.gpu_detail
        {
            let eye = frame.eye;
            let mut det_indices: Vec<usize> = (0..raw_detail_count).collect();
            det_indices.sort_by(|&a, &b| {
                let ca = packets.spec[a][1];
                let cb = packets.spec[b][1];
                let da = (ca[0] - eye.x) * (ca[0] - eye.x)
                    + (ca[1] - eye.y) * (ca[1] - eye.y)
                    + (ca[2] - eye.z) * (ca[2] - eye.z);
                let db = (cb[0] - eye.x) * (cb[0] - eye.x)
                    + (cb[1] - eye.y) * (cb[1] - eye.y)
                    + (cb[2] - eye.z) * (cb[2] - eye.z);
                da.total_cmp(&db)
                    .then_with(|| packets.region_ids[a].cmp(&packets.region_ids[b]))
            });
            for (dst, &src) in det_indices.iter().enumerate() {
                slot_order[dst] = src;
            }
            // Evicted detailed regions fall back cleanly to coarse presentation.
            self.has_coarse_visible = true;
        }

        // Upload dynamic coarse flow slots whenever any visible fluid exists.
        if self.has_coarse_visible || self.has_detail_active {
            let slot_cap = self.coarse.slots as usize;
            let stride = self.coarse.flow_stride as usize;
            let slot_bytes = stride * 16;
            let mut flow_bytes = vec![0u8; slot_cap * slot_bytes];
            let mut max_parcels = 1u32;
            for (dst_idx, &src_idx) in slot_order.iter().take(slot_cap).enumerate() {
                let slot = &state.gpu_flow[src_idx];
                let copy_rows = slot.rows.len().min(stride);
                let off = dst_idx * slot_bytes;
                flow_bytes[off..off + copy_rows * 16]
                    .copy_from_slice(bytemuck::cast_slice(&slot.rows[..copy_rows]));
                // Clear detail handoff bit on deprioritized detailed regions so coarse draws them.
                if dst_idx >= active_detail_gpu_slots && copy_rows > 15 && slot.rows[15][0] > 0.5 {
                    let mut row15 = slot.rows[15];
                    row15[0] = 0.0;
                    flow_bytes[off + 15 * 16..off + 16 * 16]
                        .copy_from_slice(bytemuck::bytes_of(&row15));
                }
                if copy_rows > 3 {
                    max_parcels = max_parcels.max(slot.rows[3][3] as u32);
                }
            }
            let max_wg = gpu.device.limits().max_compute_workgroups_per_dimension.max(96);
            self.coarse.dispatch_parcels = max_parcels.clamp(1, (GPU_PARCELS as u32).min(max_wg));
            gpu.queue.write_buffer(&self.coarse.flow, 0, &flow_bytes);
        }

        if let Some(packets) = &state.gpu_detail {
            self.upload_detail_packets(gpu.queue, packets, &slot_order, prioritized_detail);
        }

        let tick = state.tick;
        let (gap, reset_flag) = match self.last_tick {
            None => (1u32, true),
            Some(prev) if frame.restart || detail_reallocated || tick < prev => (1u32, true),
            Some(prev) => (tick - prev, false),
        };
        // Advance detailed simulation once per committed tick (extra camera views on the
        // same tick keep the detailed field untouched, matching DETAIL.md).
        self.should_step_sim = self.last_tick.is_none() || gap > 0 || reset_flag;
        self.last_tick = Some(tick);
        // A cut that comes before the detail does still separates it from what came earlier.
        if frame.reset && !self.has_detail_active {
            self.last_tick = None;
        }

        let flags = u32::from(reset_flag) | if frame.compact_profile { 4u32 } else { 0u32 };
        let ids = [tick, gap.max(1), self.coarse.slots, flags];
        let sun_dir = frame.sun_dir.normalize_or_zero();
        let sun = [sun_dir.x, sun_dir.y, sun_dir.z, frame.sun_strength];
        let extra = [
            self.coarse.flow_stride,
            self.detail.as_ref().map_or(GPU_SLOTS as u32, |d| d.slots),
            self.detail.as_ref().map_or(2, |d| d.sun_cols),
            0,
        ];
        self.upload_uniforms(gpu.queue, ids, sun, extra);
    }

    fn keeps_history(&self, sim: Option<&dyn PluginState>) -> bool {
        fluids(sim).is_some_and(|s| s.has_detail_active)
    }

    fn resume(&mut self, gpu: &GpuCtx<'_>, from: Option<Kept>) {
        let has = self.history_size();
        let size = from.map(|k| k.size).filter(|s| s[0] > 0).unwrap_or(has);
        if self.detail.is_none() || size != has {
            let rest = [GPU_SLOTS as u32, DEFAULT_DETAIL_BRICKS, DEFAULT_DETAIL_PARTICLES];
            let [slots, bricks, particles] = if size[0] > 0 { size } else { rest };
            self.detail = Some(DetailGpu::new(gpu, &self.coarse, &self.scene_copy_view, slots, bricks, particles));
            self.last_ground_gen = 0;
        }
        self.last_tick = from.map(|k| k.tick);
    }

    fn history_size(&self) -> [u32; 3] {
        self.detail.as_ref().map_or([0; 3], |d| [d.slots, d.bricks, d.particles])
    }

    fn history(&self) -> Vec<History<'_>> {
        use History::{Buffer, Texture};
        // The rest is written before it is read, or left at zero by the step itself.
        self.detail.as_ref().map_or_else(Vec::new, |d| {
            vec![
                Buffer(&d.ctl),
                Buffer(&d.tally),
                Buffer(&d.bodies),
                Buffer(&d.bricks_buf),
                Buffer(&d.press),
                Texture(&d.va),
                Texture(&d.sa),
                Texture(&d.sheet),
            ]
        })
    }

    fn encode(
        &mut self,
        stage: RenderStage,
        encoder: &mut wgpu::CommandEncoder,
        ctx: &RenderPassCtx<'_>,
    ) {
        if !self.has_coarse_visible && !self.has_detail_active {
            return;
        }

        let off0 = SLOT_DEFAULT * UNIFORM_STRIDE as u32;
        let off1 = SLOT_STEP_1 * UNIFORM_STRIDE as u32;
        let off_r3 = SLOT_RELAX_THREE * UNIFORM_STRIDE as u32;
        let off_r4 = SLOT_RELAX_FOUR * UNIFORM_STRIDE as u32;

        match stage {
            RenderStage::PreCompute => {
                // 1. Coarse presentation reconstruction passes
                if self.has_coarse_visible {
                    let slots = self.coarse.slots;
                    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                        label: Some("pe-fluids.coarse.precompute"),
                        timestamp_writes: None,
                    });
                    pass.set_pipeline(&self.coarse.clear_mass_pipe);
                    pass.set_bind_group(0, &self.coarse.clear_mass_bg, &[off0]);
                    pass.dispatch_workgroups(8, 8, 16 * slots);

                    pass.set_pipeline(&self.coarse.splat_pipe);
                    pass.set_bind_group(0, &self.coarse.clear_mass_bg, &[off0]);
                    pass.dispatch_workgroups(self.coarse.dispatch_parcels.max(1), slots, 2);

                    pass.set_pipeline(&self.coarse.reconstruct_pipe);
                    pass.set_bind_group(0, &self.coarse.reconstruct_bg, &[off0]);
                    pass.dispatch_workgroups(8, 8, 16 * slots);

                    pass.set_pipeline(&self.coarse.illuminate_pipe);
                    pass.set_bind_group(0, &self.coarse.illuminate_bg, &[off0]);
                    pass.dispatch_workgroups(8, 8, 16 * slots);

                    pass.set_pipeline(&self.coarse.survey_pipe);
                    pass.set_bind_group(0, &self.coarse.survey_bg, &[off0]);
                    pass.dispatch_workgroups(slots, 1, 1);

                    self.passes_encoded += 5;
                }

                // 2. Detailed 3D GPU solver passes (only when detail is enabled and tick advanced)
                if self.has_detail_active
                    && self.should_step_sim
                    && let Some(det) = &self.detail
                {
                    let brick_rows_1 = det.bricks.div_ceil(32);
                    let brick_rows_2 = (det.bricks * 2).div_ceil(32);
                    let skin_rows = (det.bricks * 8).div_ceil(64);
                    let particle_groups = det.particles.div_ceil(256);

                    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                        label: Some("pe-fluids.detail.precompute"),
                        timestamp_writes: None,
                    });

                    pass.set_pipeline(&det.setup_pipe);
                    pass.set_bind_group(0, &det.setup_bg, &[off0]);
                    pass.dispatch_workgroups(det.slots, 1, 1);

                    pass.set_pipeline(&det.gas_advect_pipe);
                    pass.set_bind_group(0, &det.gas_advect_bg, &[off0]);
                    pass.dispatch_workgroups(32, brick_rows_2, 1);

                    pass.set_pipeline(&det.gas_force_pipe);
                    pass.set_bind_group(0, &det.gas_force_bg, &[off0]);
                    pass.dispatch_workgroups(32, brick_rows_2, 1);

                    // 2 half-step liquid/multigrid substeps (exact match to render.py)
                    for step_off in [off0, off1] {
                        pass.set_pipeline(&det.scatter_pipe);
                        pass.set_bind_group(0, &det.scatter_bg, &[off0]);
                        pass.dispatch_workgroups(particle_groups, 1, 1);

                        pass.set_pipeline(&det.prepare_pipe);
                        pass.set_bind_group(0, &det.prepare_bg, &[step_off]);
                        pass.dispatch_workgroups(32, brick_rows_2, 1);

                        // 2 turns × 2 red-black colors implicit Bingham viscosity
                        for _ in 0..2 {
                            for color_off in [off0, off1] {
                                pass.set_pipeline(&det.viscous_pipe);
                                pass.set_bind_group(0, &det.viscous_bg, &[color_off]);
                                pass.dispatch_workgroups(32, brick_rows_1, 1);
                            }
                        }

                        pass.set_pipeline(&det.divergence_pipe);
                        pass.set_bind_group(0, &det.divergence_bg, &[step_off]);
                        pass.dispatch_workgroups(32, brick_rows_2, 1);

                        // Brick-level V-cycle multigrid pressure solve
                        pass.set_pipeline(&det.relax_pipe);
                        pass.set_bind_group(0, &det.relax_bg, &[off0]);
                        pass.dispatch_workgroups(32, brick_rows_1, 1);
                        pass.set_bind_group(0, &det.relax_bg, &[off1]);
                        pass.dispatch_workgroups(32, brick_rows_1, 1);

                        pass.set_pipeline(&det.restrict_pipe);
                        pass.set_bind_group(0, &det.restrict_bg, &[off0]);
                        pass.dispatch_workgroups(32, brick_rows_1, 1);

                        pass.set_pipeline(&det.lift_pipe);
                        pass.set_bind_group(0, &det.lift_bg, &[off0]);
                        pass.dispatch_workgroups(det.slots, 1, 1);

                        pass.set_pipeline(&det.relax_pipe);
                        pass.set_bind_group(0, &det.relax_bg, &[off_r3]);
                        pass.dispatch_workgroups(32, brick_rows_1, 1);
                        pass.set_bind_group(0, &det.relax_bg, &[off_r4]);
                        pass.dispatch_workgroups(32, brick_rows_1, 1);

                        pass.set_pipeline(&det.project_pipe);
                        pass.set_bind_group(0, &det.project_bg, &[step_off]);
                        pass.dispatch_workgroups(32, brick_rows_2, 1);

                        pass.set_pipeline(&det.move_pipe);
                        pass.set_bind_group(0, &det.move_bg, &[step_off]);
                        pass.dispatch_workgroups(particle_groups, 1, 1);
                    }

                    // Surface skinning + brick reduction + fire glow + Beer sunmap
                    pass.set_pipeline(&det.spread_pipe);
                    pass.set_bind_group(0, &det.spread_bg, &[off0]);
                    pass.dispatch_workgroups(particle_groups, 1, 1);

                    pass.set_pipeline(&det.skin_pipe);
                    pass.set_bind_group(0, &det.skin_a_bg, &[off0]);
                    pass.dispatch_workgroups(64, skin_rows, 1);
                    pass.set_bind_group(0, &det.skin_b_bg, &[off1]);
                    pass.dispatch_workgroups(64, skin_rows, 1);

                    pass.set_pipeline(&det.reduce_pipe);
                    pass.set_bind_group(0, &det.reduce_bg, &[off0]);
                    pass.dispatch_workgroups(32, brick_rows_1, 1);

                    pass.set_pipeline(&det.glow_pipe);
                    pass.set_bind_group(0, &det.glow_bg, &[off0]);
                    pass.dispatch_workgroups(32, brick_rows_1, 1);

                    pass.set_pipeline(&det.shade_pipe);
                    pass.set_bind_group(0, &det.shade_bg, &[off0]);
                    pass.dispatch_workgroups(det.sun_cols * 32, det.sun_rows * 32, 1);

                    self.passes_encoded += 39;
                }
            }

            RenderStage::Translucent => {
                let copy_size = wgpu::Extent3d {
                    width: ctx.extent[0].min(self.extent[0]),
                    height: ctx.extent[1].min(self.extent[1]),
                    depth_or_array_layers: 1,
                };

                // 1. Coarse fluid translucent rendering
                if self.has_coarse_visible {
                    let slots = self.coarse.slots;
                    encoder.copy_texture_to_texture(
                        ctx.hdr_color_texture.as_image_copy(),
                        self.scene_copy.as_image_copy(),
                        copy_size,
                    );
                    {
                        let mut cpass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                            label: Some("pe-fluids.integrate"),
                            timestamp_writes: None,
                        });
                        let (gx, gy) = if self.compact_profile {
                            (128, 144)
                        } else {
                            (256, 288)
                        };
                        cpass.set_pipeline(&self.coarse.integrate_pipe);
                        cpass.set_bind_group(0, ctx.frame_bind_group, &[]);
                        cpass.set_bind_group(1, &self.coarse.integrate_bg, &[off0]);
                        cpass.dispatch_workgroups(gx, gy, slots);
                    }
                    {
                        let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("pe-fluids.resolve"),
                            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                view: ctx.hdr_color_view,
                                depth_slice: None,
                                resolve_target: None,
                                ops: wgpu::Operations {
                                    load: wgpu::LoadOp::Load,
                                    store: wgpu::StoreOp::Store,
                                },
                            })],
                            depth_stencil_attachment: None,
                            ..Default::default()
                        });
                        rpass.set_pipeline(&self.coarse.resolve_pipe);
                        rpass.set_bind_group(0, ctx.frame_bind_group, &[]);
                        rpass.set_bind_group(1, &self.coarse.resolve_bg, &[off0]);
                        rpass.draw(0..3, 0..1);
                    }
                    {
                        let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("pe-fluids.glints"),
                            color_attachments: &[
                                Some(wgpu::RenderPassColorAttachment {
                                    view: ctx.hdr_color_view,
                                    depth_slice: None,
                                    resolve_target: None,
                                    ops: wgpu::Operations {
                                        load: wgpu::LoadOp::Load,
                                        store: wgpu::StoreOp::Store,
                                    },
                                }),
                                Some(wgpu::RenderPassColorAttachment {
                                    view: ctx.motion_view,
                                    depth_slice: None,
                                    resolve_target: None,
                                    ops: wgpu::Operations {
                                        load: wgpu::LoadOp::Load,
                                        store: wgpu::StoreOp::Store,
                                    },
                                }),
                            ],
                            depth_stencil_attachment: None,
                            ..Default::default()
                        });
                        rpass.set_pipeline(&self.coarse.glints_pipe);
                        rpass.set_bind_group(0, ctx.frame_bind_group, &[]);
                        rpass.set_bind_group(1, &self.coarse.resolve_bg, &[off0]);
                        rpass.draw(0..3, 0..(2 * slots));
                    }
                    {
                        let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("pe-fluids.spray"),
                            color_attachments: &[
                                Some(wgpu::RenderPassColorAttachment {
                                    view: ctx.hdr_color_view,
                                    depth_slice: None,
                                    resolve_target: None,
                                    ops: wgpu::Operations {
                                        load: wgpu::LoadOp::Load,
                                        store: wgpu::StoreOp::Store,
                                    },
                                }),
                                Some(wgpu::RenderPassColorAttachment {
                                    view: ctx.motion_view,
                                    depth_slice: None,
                                    resolve_target: None,
                                    ops: wgpu::Operations {
                                        load: wgpu::LoadOp::Load,
                                        store: wgpu::StoreOp::Store,
                                    },
                                }),
                            ],
                            depth_stencil_attachment: Some(
                                wgpu::RenderPassDepthStencilAttachment {
                                    view: ctx.depth_view,
                                    depth_ops: Some(wgpu::Operations {
                                        load: wgpu::LoadOp::Load,
                                        store: wgpu::StoreOp::Store,
                                    }),
                                    stencil_ops: None,
                                },
                            ),
                            ..Default::default()
                        });
                        rpass.set_pipeline(&self.coarse.spray_pipe);
                        rpass.set_bind_group(0, ctx.frame_bind_group, &[]);
                        rpass.set_bind_group(1, &self.coarse.spray_bg, &[off0]);
                        rpass.draw(0..6, 0..(slots * 96 * 6));
                    }
                    self.passes_encoded += 4;
                }

                // 2. Detailed 3D fluid translucent rendering
                if self.has_detail_active
                    && let Some(det) = &self.detail
                {
                    // Snapshot scene before march + dim
                    encoder.copy_texture_to_texture(
                        ctx.hdr_color_texture.as_image_copy(),
                        self.scene_copy.as_image_copy(),
                        copy_size,
                    );
                    {
                        let mut cpass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                            label: Some("pe-fluids.detail.march"),
                            timestamp_writes: None,
                        });
                        let (gx, gy) = if self.compact_profile {
                            (40, 23)
                        } else {
                            (64, 36)
                        };
                        cpass.set_pipeline(&det.march_pipe);
                        cpass.set_bind_group(0, ctx.frame_bind_group, &[]);
                        cpass.set_bind_group(1, &det.march_bg, &[off0]);
                        cpass.dispatch_workgroups(gx, gy, det.slots);
                    }
                    // Dim scene where detailed fire/smoke/water shades direct sun
                    {
                        let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("pe-fluids.detail.dim"),
                            color_attachments: &[
                                Some(wgpu::RenderPassColorAttachment {
                                    view: ctx.hdr_color_view,
                                    depth_slice: None,
                                    resolve_target: None,
                                    ops: wgpu::Operations {
                                        load: wgpu::LoadOp::Load,
                                        store: wgpu::StoreOp::Store,
                                    },
                                }),
                                Some(wgpu::RenderPassColorAttachment {
                                    view: ctx.motion_view,
                                    depth_slice: None,
                                    resolve_target: None,
                                    ops: wgpu::Operations {
                                        load: wgpu::LoadOp::Load,
                                        store: wgpu::StoreOp::Store,
                                    },
                                }),
                            ],
                            depth_stencil_attachment: None,
                            ..Default::default()
                        });
                        rpass.set_pipeline(&det.dim_pipe);
                        rpass.set_bind_group(0, ctx.frame_bind_group, &[]);
                        rpass.set_bind_group(1, &det.dim_bg, &[off0]);
                        rpass.draw(0..3, 0..det.slots);
                    }
                    // Snapshot sun-dimmed scene before full-res detail composite
                    encoder.copy_texture_to_texture(
                        ctx.hdr_color_texture.as_image_copy(),
                        self.scene_copy.as_image_copy(),
                        copy_size,
                    );
                    {
                        let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("pe-fluids.detail.detail"),
                            color_attachments: &[
                                Some(wgpu::RenderPassColorAttachment {
                                    view: ctx.hdr_color_view,
                                    depth_slice: None,
                                    resolve_target: None,
                                    ops: wgpu::Operations {
                                        load: wgpu::LoadOp::Load,
                                        store: wgpu::StoreOp::Store,
                                    },
                                }),
                                Some(wgpu::RenderPassColorAttachment {
                                    view: ctx.motion_view,
                                    depth_slice: None,
                                    resolve_target: None,
                                    ops: wgpu::Operations {
                                        load: wgpu::LoadOp::Load,
                                        store: wgpu::StoreOp::Store,
                                    },
                                }),
                            ],
                            depth_stencil_attachment: None,
                            ..Default::default()
                        });
                        rpass.set_pipeline(&det.detail_pipe);
                        rpass.set_bind_group(0, ctx.frame_bind_group, &[]);
                        rpass.set_bind_group(1, &det.detail_bg, &[off0]);
                        rpass.draw(0..6, 0..1);
                    }
                    // Loose spray droplets / mud clods
                    {
                        let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("pe-fluids.detail.drops"),
                            color_attachments: &[
                                Some(wgpu::RenderPassColorAttachment {
                                    view: ctx.hdr_color_view,
                                    depth_slice: None,
                                    resolve_target: None,
                                    ops: wgpu::Operations {
                                        load: wgpu::LoadOp::Load,
                                        store: wgpu::StoreOp::Store,
                                    },
                                }),
                                Some(wgpu::RenderPassColorAttachment {
                                    view: ctx.motion_view,
                                    depth_slice: None,
                                    resolve_target: None,
                                    ops: wgpu::Operations {
                                        load: wgpu::LoadOp::Load,
                                        store: wgpu::StoreOp::Store,
                                    },
                                }),
                            ],
                            depth_stencil_attachment: Some(
                                wgpu::RenderPassDepthStencilAttachment {
                                    view: ctx.depth_view,
                                    depth_ops: Some(wgpu::Operations {
                                        load: wgpu::LoadOp::Load,
                                        store: wgpu::StoreOp::Store,
                                    }),
                                    stencil_ops: None,
                                },
                            ),
                            ..Default::default()
                        });
                        rpass.set_pipeline(&det.drops_pipe);
                        rpass.set_bind_group(0, ctx.frame_bind_group, &[]);
                        rpass.set_bind_group(1, &det.drops_bg, &[off0]);
                        rpass.draw(0..(6 * 65_536), 0..det.particles.div_ceil(65_536));
                    }
                    self.passes_encoded += 4;
                }
            }

            _ => {}
        }
    }

    fn resize(&mut self, gpu: &GpuCtx<'_>, extent: [u32; 2]) {
        let next = [extent[0].max(1), extent[1].max(1)];
        if next == self.extent {
            return;
        }
        self.extent = next;
        let (scene_copy, scene_copy_view) = create_scene_copy(gpu.device, next, self.hdr_format);
        self.scene_copy = scene_copy;
        self.scene_copy_view = scene_copy_view;
        self.coarse.rebuild_scene_bgs(gpu.device, &self.scene_copy_view);
        if let Some(det) = &mut self.detail {
            det.rebuild_scene_bgs(gpu.device, &self.coarse, &self.scene_copy_view);
        }
    }

    #[cfg(feature = "path-tracer")]
    fn trace(&self, gpu: &render::plugin::TraceCtx<'_>) -> Option<render::plugin::Traced> {
        trace::give(self, gpu)
    }

    fn report(&self) -> Value {
        json!({
            "coarseVisible": self.has_coarse_visible,
            "coarseSlots": self.coarse.slots,
            "coarseFlowStride": self.coarse.flow_stride,
            "detailActive": self.has_detail_active,
            "detailAllocated": self.detail.is_some(),
            "detailSlots": self.detail.as_ref().map_or(0, |d| d.slots),
            "detailBricks": self.detail.as_ref().map_or(DEFAULT_DETAIL_BRICKS, |d| d.bricks),
            "detailParticles": self.detail.as_ref().map_or(DEFAULT_DETAIL_PARTICLES, |d| d.particles),
            "passesEncoded": self.passes_encoded,
            "extent": self.extent,
        })
    }
}
