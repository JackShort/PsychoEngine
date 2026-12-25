//! Native WebGPU render plugin (`OceanPlugin: RenderPlugin` + `OceanRenderInstance`).
//!
//! Renders bounded hydrology (`bounded_water.wgsl` — Ocean, Lake, River, Waterfall, DryDeck,
//! and legacy `Terrain.water` fallback) and spectral JONSWAP ocean (`fft_rows`, `fft_columns`,
//! `froth`, `coast_floor/force/step/finish`, `spray_clear/flight/draw`, `surface_draw`,
//! `water_film`) using PsychoEngine's core `@group(0)` frame, clustered lighting, 5-cascade
//! shadows, cloud shadows, and sky dome.
//!
//! Dormant scenes (dry terrain and no `ocean` plugin config) never instantiate this plugin
//! (0 B GPU). Bounded-only or legacy `Terrain.water` scenes allocate only the 4 KiB
//! `hydro_records` buffer + `bounded_water` pipeline + per-view `scene_copy`, deferring
//! spectral compute resources (~7.76 MiB) until `OceanState::spectral_active` becomes `true`.

use crate::OceanPlugin;
use crate::schema::{DEFAULT_SPRAY_CAPACITY, HYDRO_GPU_BYTES, OceanConfig};
use crate::sim::{OceanState, SHORES};
use crate::waves;
use bytemuck::{Pod, Zeroable};
use render::plugin::{
    FrameView, GpuCtx, History, Kept, RenderPassCtx, RenderPlugin, RenderPluginInstance, RenderStage,
};
use serde_json::{Value, json};
use std::f32::consts::TAU;
use std::mem::size_of;
use std::num::NonZeroU64;
use world::plugin::{PluginId, PluginState};
use world::{Project, Terrain, Water};

const UNIFORM_STRIDE: u64 = 256;
const UNIFORM_SLOTS: usize = 6;
const SLOT_COAST_STEP_0: u32 = 0;
const SLOT_SPRAY_FLIGHT: u32 = 4;
const SLOT_DRAW: u32 = 5;

const COAST_N: u32 = 256;
const COAST_GRIDS: u32 = 1 + SHORES as u32;
const FFT_N: u32 = 128;
/// The coast's grid may go on by this many cells between two pictures and keep its foam.
const COAST_SCROLL: u32 = 16;
const SURFACE_SECTORS: u32 = 256;
const SURFACE_BANDS: u32 = 192;
const SURFACE_VERTICES: u32 = SURFACE_SECTORS * SURFACE_BANDS * 6;

/// 96-byte plugin uniform matching `OceanUniform` in `shaders/common.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct OceanUniform {
    pub clock: [f32; 4],
    pub ids: [u32; 4],
    pub params: [u32; 4],
    pub eye: [f32; 4],
    pub sun: [f32; 4],
    pub moved: [f32; 4],
}

const _: () = assert!(size_of::<OceanUniform>() == 96);

/// Embedded native WGSL sources and linked shader builders for all 14 shaders.
pub mod shaders {
    pub const COMMON: &str = world::wgsl!("../shaders/common.wgsl");
    /// Finds the coast's grids. For shaders that bind `sea`.
    pub const COAST_GRIDS: &str = world::wgsl!("../shaders/coast_grids.wgsl");
    pub const FFT_ROWS: &str = world::wgsl!("../shaders/fft_rows.wgsl");
    pub const FFT_COLUMNS: &str = world::wgsl!("../shaders/fft_columns.wgsl");
    pub const FROTH: &str = world::wgsl!("../shaders/froth.wgsl");
    pub const COAST_FLOOR: &str = world::wgsl!("../shaders/coast_floor.wgsl");
    pub const COAST_FORCE: &str = world::wgsl!("../shaders/coast_force.wgsl");
    pub const COAST_STEP: &str = world::wgsl!("../shaders/coast_step.wgsl");
    pub const COAST_FINISH: &str = world::wgsl!("../shaders/coast_finish.wgsl");
    pub const SPRAY_CLEAR: &str = world::wgsl!("../shaders/spray_clear.wgsl");
    pub const SPRAY_FLIGHT: &str = world::wgsl!("../shaders/spray_flight.wgsl");
    pub const SPRAY_DRAW: &str = world::wgsl!("../shaders/spray_draw.wgsl");
    pub const SURFACE_DRAW: &str = world::wgsl!("../shaders/surface_draw.wgsl");
    pub const WATER_FILM: &str = world::wgsl!("../shaders/water_film.wgsl");
    pub const BOUNDED_WATER: &str = world::wgsl!("../shaders/bounded_water.wgsl");

    pub fn with_common(src: &str) -> String {
        let mut out = String::with_capacity(COMMON.len() + src.len() + 2);
        out.push_str(COMMON);
        out.push('\n');
        out.push_str(src);
        out
    }

    pub fn with_coast(src: &str) -> String {
        with_common(&format!("{COAST_GRIDS}\n{src}"))
    }

    pub fn link_draw_with_common(src: &str) -> String {
        render::link_shader(&with_common(src), true)
    }

    pub fn link_bounded_water() -> String {
        render::link_shader(BOUNDED_WATER, true)
    }

    /// Return all 14 native shaders in their exact compiled/linked WGSL form for static validation.
    pub fn all_linked_shaders() -> [(&'static str, String); 14] {
        [
            ("common.wgsl", COMMON.to_string()),
            ("fft_rows.wgsl", FFT_ROWS.to_string()),
            ("fft_columns.wgsl", FFT_COLUMNS.to_string()),
            ("froth.wgsl", FROTH.to_string()),
            ("coast_floor.wgsl", with_coast(COAST_FLOOR)),
            ("coast_force.wgsl", with_coast(COAST_FORCE)),
            ("coast_step.wgsl", with_coast(COAST_STEP)),
            ("coast_finish.wgsl", with_common(COAST_FINISH)),
            ("spray_clear.wgsl", SPRAY_CLEAR.to_string()),
            ("spray_flight.wgsl", with_coast(SPRAY_FLIGHT)),
            ("spray_draw.wgsl", link_draw_with_common(SPRAY_DRAW)),
            ("surface_draw.wgsl", render::link_shader(&with_coast(SURFACE_DRAW), true)),
            ("water_film.wgsl", render::link_shader(&with_coast(WATER_FILM), true)),
            ("bounded_water.wgsl", link_bounded_water()),
        ]
    }
}

impl RenderPlugin for OceanPlugin {
    fn id(&self) -> PluginId {
        "ocean"
    }

    fn stages(&self) -> &'static [RenderStage] {
        &[RenderStage::PreCompute, RenderStage::Water]
    }

    fn is_active(&self, project: &Project) -> bool {
        let configured = project
            .game
            .plugin_configs
            .get("ocean")
            .is_some_and(|v| !matches!(v, Value::Bool(false)));
        configured || project.game.terrain().water != Water::Dry
    }

    fn create(
        &self,
        gpu: &GpuCtx<'_>,
        project: &Project,
    ) -> Result<Box<dyn RenderPluginInstance>, String> {
        let instance = OceanRenderInstance::new(gpu, project)?;
        Ok(Box::new(instance))
    }
}

// ============================================================================
// Bind Group Layout Helpers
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
            min_binding_size: NonZeroU64::new(size_of::<OceanUniform>() as u64),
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

fn bgl_tex2d(
    binding: u32,
    visibility: wgpu::ShaderStages,
    sample_type: wgpu::TextureSampleType,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Texture {
            sample_type,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn bgl_storage_tex2d(
    binding: u32,
    visibility: wgpu::ShaderStages,
    format: wgpu::TextureFormat,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::StorageTexture {
            access: wgpu::StorageTextureAccess::WriteOnly,
            format,
            view_dimension: wgpu::TextureViewDimension::D2,
        },
        count: None,
    }
}

fn bgl_sampler(
    binding: u32,
    visibility: wgpu::ShaderStages,
) -> wgpu::BindGroupLayoutEntry {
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
            size: NonZeroU64::new(size_of::<OceanUniform>() as u64),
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

fn create_tex2d(
    device: &wgpu::Device,
    label: &str,
    extent: [u32; 2],
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: extent[0].max(1),
            height: extent[1].max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

fn create_compute(
    device: &wgpu::Device,
    label: &str,
    layout: &wgpu::BindGroupLayout,
    wgsl: &str,
) -> wgpu::ComputePipeline {
    let pipe_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &[Some(layout)],
        immediate_size: 0,
    });
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(wgsl.into()),
    });
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(label),
        layout: Some(&pipe_layout),
        module: &module,
        entry_point: Some("cs_main"),
        compilation_options: Default::default(),
        cache: None,
    })
}

/// The ground on a grid of the coast around `middle`. A grid that went on by `by` cells keeps
/// what `bed` has of it.
fn sample_terrain_bed(bed: &mut [f32], terrain: &Terrain, middle: [f32; 2], by: Option<[i32; 2]>) {
    let n = COAST_N as i32;
    let old = bed.to_vec();
    bed.fill(-10_000.0);
    if !terrain.has_ground() {
        return;
    }
    for row in 0..n {
        let wz = middle[1] - 64.0 + row as f32 * 0.5;
        for col in 0..n {
            let kept = by.map(|by| [col + by[0], row + by[1]]);
            let kept = kept.filter(|at| at.iter().all(|i| (0..n).contains(i)));
            bed[(row * n + col) as usize] = match kept {
                Some([col, row]) => old[(row * n + col) as usize],
                None => {
                    let wx = middle[0] - 64.0 + col as f32 * 0.5;
                    terrain.ground(wx, wz).unwrap_or(-10_000.0)
                }
            };
        }
    }
}

fn compute_fft_roots() -> [[f32; 2]; 64] {
    let mut roots = [[0.0f32; 2]; 64];
    for (i, slot) in roots.iter_mut().enumerate() {
        let angle = i as f32 * TAU / FFT_N as f32;
        *slot = [libm::cosf(angle), libm::sinf(angle)];
    }
    roots
}

// ============================================================================
// Lazily-Allocated Spectral GPU Resources (~7.76 MiB)
// ============================================================================

struct SpectralGpu {
    // Buffers
    uniform: wgpu::Buffer,
    sea: wgpu::Buffer,
    sea_capacity_bytes: u64,
    modes: wgpu::Buffer,
    _fft_rows: wgpu::Buffer,
    _roots: wgpu::Buffer,
    bed: wgpu::Buffer,
    spray_drops: wgpu::Buffer,
    spray_capacity: u32,
    spray_stats: wgpu::Buffer,

    // Textures & views
    _fft_long: wgpu::Texture,
    fft_long_view: wgpu::TextureView,
    _fft_mid: wgpu::Texture,
    fft_mid_view: wgpu::TextureView,
    _fft_short: wgpu::Texture,
    fft_short_view: wgpu::TextureView,

    coast: wgpu::Texture,
    coast_view: wgpu::TextureView,
    wake: wgpu::Texture,
    wake_view: wgpu::TextureView,
    coast_base: wgpu::Texture,
    coast_base_view: wgpu::TextureView,
    coast_drive: wgpu::Texture,
    coast_drive_view: wgpu::TextureView,
    coast_pressure: wgpu::Texture,
    coast_pressure_view: wgpu::TextureView,
    coast_memory: wgpu::Texture,
    coast_memory_view: wgpu::TextureView,
    coast_wave_a: wgpu::Texture,
    coast_wave_a_view: wgpu::TextureView,
    coast_wave_b: wgpu::Texture,
    coast_wave_b_view: wgpu::TextureView,
    coast_surf_a: wgpu::Texture,
    coast_surf_a_view: wgpu::TextureView,
    coast_surf_b: wgpu::Texture,
    coast_surf_b_view: wgpu::TextureView,

    _air_cells: wgpu::Texture,
    air_cells_view: wgpu::TextureView,

    // Compute pipelines, layouts & bind groups
    fft_rows_pipe: wgpu::ComputePipeline,
    fft_rows_bg: wgpu::BindGroup,
    fft_columns_pipe: wgpu::ComputePipeline,
    fft_columns_bg: wgpu::BindGroup,
    froth_pipe: wgpu::ComputePipeline,
    froth_bg: wgpu::BindGroup,
    coast_floor_pipe: wgpu::ComputePipeline,
    coast_floor_bgl: wgpu::BindGroupLayout,
    coast_floor_bg: wgpu::BindGroup,
    coast_force_pipe: wgpu::ComputePipeline,
    coast_force_bgl: wgpu::BindGroupLayout,
    coast_force_bg: wgpu::BindGroup,
    coast_step_pipe: wgpu::ComputePipeline,
    coast_step_bgl: wgpu::BindGroupLayout,
    coast_step_bg: [wgpu::BindGroup; 2],
    coast_finish_pipe: wgpu::ComputePipeline,
    coast_finish_bgl: wgpu::BindGroupLayout,
    coast_finish_bg: wgpu::BindGroup,
    spray_clear_pipe: wgpu::ComputePipeline,
    spray_clear_bg: wgpu::BindGroup,
    spray_flight_pipe: wgpu::ComputePipeline,
    spray_flight_bgl: wgpu::BindGroupLayout,
    spray_flight_bg: wgpu::BindGroup,

    // Render pipelines, layouts & bind groups
    surface_draw_pipe: wgpu::RenderPipeline,
    surface_draw_bgl: wgpu::BindGroupLayout,
    surface_draw_bg: wgpu::BindGroup,
    water_film_pipe: wgpu::RenderPipeline,
    water_film_bgl: wgpu::BindGroupLayout,
    water_film_bg: wgpu::BindGroup,
    spray_draw_pipe: wgpu::RenderPipeline,
    spray_draw_bgl: wgpu::BindGroupLayout,
    spray_draw_bg: wgpu::BindGroup,

    // Runtime state tracking
    /// How many grids of the coast the textures and `bed` hold.
    grids: u32,
    /// What `bed` holds, the ground it is from and where its grids lie. Grids are counted in half
    /// metres from where the level opened.
    bed_cells: Vec<f32>,
    bed_digest: String,
    bed_grids: Grids,
    /// The coast's grids and the frame's origin at the last update on the card, and at the next.
    stepped: (Grids, [f32; 3]),
    next: (Grids, [f32; 3]),
    froth_ready: bool,
    history_ready: bool,
    stepped_once: bool,
}

/// Where the open grids of the coast lie. The first is always open.
type Grids = [Option<[i32; 2]>; COAST_GRIDS as usize];

/// How far a grid went on, if it is still the same one.
fn went_on(from: Option<[i32; 2]>, to: Option<[i32; 2]>) -> Option<[i32; 2]> {
    let (from, to) = (from?, to?);
    let by = [0, 1].map(|i| to[i].saturating_sub(from[i]));
    by.iter().all(|by| by.unsigned_abs() <= COAST_SCROLL).then_some(by)
}

impl SpectralGpu {
    fn new(
        gpu: &GpuCtx<'_>,
        repeat_sampler: &wgpu::Sampler,
        clamp_sampler: &wgpu::Sampler,
        scene_copy_view: &wgpu::TextureView,
        spray_capacity: u32,
    ) -> Self {
        let d = gpu.device;
        let q = gpu.queue;
        let cs = wgpu::ShaderStages::COMPUTE;
        let vf = wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT;
        let fr = wgpu::ShaderStages::FRAGMENT;
        let f_filter = wgpu::TextureSampleType::Float { filterable: true };
        let rgba16f = wgpu::TextureFormat::Rgba16Float;
        let rgba8 = wgpu::TextureFormat::Rgba8Unorm;
        let spray_capacity = spray_capacity.max(64);
        let sea_capacity_bytes = (waves::SEA_MIN_WORDS as u64) * 16;

        // --- Buffers ---
        let uniform = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pe-ocean.uniform"),
            size: UNIFORM_STRIDE * UNIFORM_SLOTS as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sea = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pe-ocean.sea"),
            size: sea_capacity_bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let modes = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pe-ocean.modes"),
            size: 823 * 16,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let fft_rows = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pe-ocean.fft_rows"),
            size: (3 * 128 * 129 * 16) as u64,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let roots = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pe-ocean.roots"),
            size: 64 * 8,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let roots_data = compute_fft_roots();
        q.write_buffer(&roots, 0, bytemuck::cast_slice(&roots_data));

        let bed = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pe-ocean.bed"),
            size: (COAST_N * COAST_N * 4) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let default_bed = vec![-10_000.0f32; (COAST_N * COAST_N) as usize];
        q.write_buffer(&bed, 0, bytemuck::cast_slice(&default_bed));

        let spray_drops = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pe-ocean.spray_drops"),
            size: (spray_capacity as u64) * 64,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let spray_stats = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pe-ocean.spray_stats"),
            size: 64 * 4,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // --- Textures ---
        let fft_usage =
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING;
        let coast_usage = wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::STORAGE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST;

        let (fft_long, fft_long_view) =
            create_tex2d(d, "pe-ocean.fft_long", [FFT_N, FFT_N], rgba16f, fft_usage);
        let (fft_mid, fft_mid_view) =
            create_tex2d(d, "pe-ocean.fft_mid", [FFT_N, FFT_N], rgba16f, fft_usage);
        let (fft_short, fft_short_view) =
            create_tex2d(d, "pe-ocean.fft_short", [FFT_N, FFT_N], rgba16f, fft_usage);

        let (coast, coast_view) =
            create_tex2d(d, "pe-ocean.coast", [COAST_N, COAST_N], rgba16f, coast_usage);
        let (wake, wake_view) =
            create_tex2d(d, "pe-ocean.wake", [COAST_N, COAST_N], rgba16f, coast_usage);
        let (coast_base, coast_base_view) = create_tex2d(
            d,
            "pe-ocean.coast_base",
            [COAST_N, COAST_N],
            rgba16f,
            coast_usage,
        );
        let (coast_drive, coast_drive_view) = create_tex2d(
            d,
            "pe-ocean.coast_drive",
            [COAST_N, COAST_N],
            rgba16f,
            coast_usage,
        );
        let (coast_pressure, coast_pressure_view) = create_tex2d(
            d,
            "pe-ocean.coast_pressure",
            [COAST_N, COAST_N],
            rgba16f,
            coast_usage,
        );
        let (coast_memory, coast_memory_view) = create_tex2d(
            d,
            "pe-ocean.coast_memory",
            [COAST_N, COAST_N],
            rgba16f,
            coast_usage,
        );
        let (coast_wave_a, coast_wave_a_view) = create_tex2d(
            d,
            "pe-ocean.coast_wave_a",
            [COAST_N, COAST_N],
            rgba16f,
            coast_usage,
        );
        let (coast_wave_b, coast_wave_b_view) = create_tex2d(
            d,
            "pe-ocean.coast_wave_b",
            [COAST_N, COAST_N],
            rgba16f,
            coast_usage,
        );
        let (coast_surf_a, coast_surf_a_view) = create_tex2d(
            d,
            "pe-ocean.coast_surf_a",
            [COAST_N, COAST_N],
            rgba16f,
            coast_usage,
        );
        let (coast_surf_b, coast_surf_b_view) = create_tex2d(
            d,
            "pe-ocean.coast_surf_b",
            [COAST_N, COAST_N],
            rgba16f,
            coast_usage,
        );
        let (air_cells, air_cells_view) = create_tex2d(
            d,
            "pe-ocean.air_cells",
            [COAST_N, COAST_N],
            rgba8,
            fft_usage,
        );

        // --- Compute Pipelines & Bind Groups ---
        // 1. fft_rows
        let fft_rows_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-ocean.fft_rows.bgl"),
            entries: &[
                bgl_storage(0, cs, true),
                bgl_storage(1, cs, true),
                bgl_storage(2, cs, false),
            ],
        });
        let fft_rows_pipe = create_compute(d, "pe-ocean.fft_rows", &fft_rows_bgl, shaders::FFT_ROWS);
        let fft_rows_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-ocean.fft_rows.bg"),
            layout: &fft_rows_bgl,
            entries: &[bg_buf(0, &roots), bg_buf(1, &modes), bg_buf(2, &fft_rows)],
        });

        // 2. fft_columns
        let fft_columns_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-ocean.fft_columns.bgl"),
            entries: &[
                bgl_storage(0, cs, true),
                bgl_storage(1, cs, true),
                bgl_storage_tex2d(2, cs, rgba16f),
                bgl_storage_tex2d(3, cs, rgba16f),
                bgl_storage_tex2d(4, cs, rgba16f),
            ],
        });
        let fft_columns_pipe = create_compute(
            d,
            "pe-ocean.fft_columns",
            &fft_columns_bgl,
            shaders::FFT_COLUMNS,
        );
        let fft_columns_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-ocean.fft_columns.bg"),
            layout: &fft_columns_bgl,
            entries: &[
                bg_buf(0, &roots),
                bg_buf(1, &fft_rows),
                bg_tex(2, &fft_long_view),
                bg_tex(3, &fft_mid_view),
                bg_tex(4, &fft_short_view),
            ],
        });

        // 3. froth
        let froth_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-ocean.froth.bgl"),
            entries: &[bgl_storage_tex2d(0, cs, rgba8)],
        });
        let froth_pipe = create_compute(d, "pe-ocean.froth", &froth_bgl, shaders::FROTH);
        let froth_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-ocean.froth.bg"),
            layout: &froth_bgl,
            entries: &[bg_tex(0, &air_cells_view)],
        });

        // 4. coast_floor
        let coast_floor_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-ocean.coast_floor.bgl"),
            entries: &[
                bgl_storage(0, cs, true),
                bgl_storage(1, cs, true),
                bgl_storage_tex2d(2, cs, rgba16f),
            ],
        });
        let coast_floor_pipe = create_compute(
            d,
            "pe-ocean.coast_floor",
            &coast_floor_bgl,
            &shaders::with_coast(shaders::COAST_FLOOR),
        );
        let coast_floor_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-ocean.coast_floor.bg"),
            layout: &coast_floor_bgl,
            entries: &[
                bg_buf(0, &sea),
                bg_buf(1, &bed),
                bg_tex(2, &coast_base_view),
            ],
        });

        // 5. coast_force (note: binding 8 reads coast_wave_b / headHistory from prior tick!)
        let coast_force_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-ocean.coast_force.bgl"),
            entries: &[
                bgl_uniform_dyn(0, cs),
                bgl_tex2d(1, cs, f_filter),
                bgl_tex2d(2, cs, f_filter),
                bgl_tex2d(3, cs, f_filter),
                bgl_sampler(4, cs),
                bgl_storage(5, cs, true),
                bgl_tex2d(6, cs, f_filter),
                bgl_tex2d(7, cs, f_filter),
                bgl_tex2d(8, cs, f_filter),
                bgl_tex2d(9, cs, f_filter),
                bgl_sampler(10, cs),
                bgl_storage_tex2d(11, cs, rgba16f),
                bgl_storage_tex2d(12, cs, rgba16f),
                bgl_storage_tex2d(13, cs, rgba16f),
                bgl_storage_tex2d(14, cs, rgba16f),
            ],
        });
        let coast_force_pipe = create_compute(
            d,
            "pe-ocean.coast_force",
            &coast_force_bgl,
            &shaders::with_coast(shaders::COAST_FORCE),
        );
        let coast_force_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-ocean.coast_force.bg"),
            layout: &coast_force_bgl,
            entries: &[
                bg_uniform_dyn(0, &uniform),
                bg_tex(1, &fft_long_view),
                bg_tex(2, &fft_mid_view),
                bg_tex(3, &fft_short_view),
                bg_sam(4, repeat_sampler),
                bg_buf(5, &sea),
                bg_tex(6, &coast_base_view),
                bg_tex(7, &coast_view),
                bg_tex(8, &coast_wave_b_view),
                bg_tex(9, &coast_surf_a_view),
                bg_sam(10, clamp_sampler),
                bg_tex(11, &coast_drive_view),
                bg_tex(12, &coast_pressure_view),
                bg_tex(13, &coast_memory_view),
                bg_tex(14, &coast_wave_a_view),
            ],
        });

        // 6. coast_step (2 ping-pong bind groups: [0] A->B, [1] B->A)
        let coast_step_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-ocean.coast_step.bgl"),
            entries: &[
                bgl_uniform_dyn(0, cs),
                bgl_storage(1, cs, true),
                bgl_tex2d(2, cs, f_filter),
                bgl_tex2d(3, cs, f_filter),
                bgl_tex2d(4, cs, f_filter),
                bgl_tex2d(5, cs, f_filter),
                bgl_sampler(6, cs),
                bgl_storage_tex2d(7, cs, rgba16f),
                bgl_storage_tex2d(8, cs, rgba16f),
            ],
        });
        let coast_step_pipe = create_compute(
            d,
            "pe-ocean.coast_step",
            &coast_step_bgl,
            &shaders::with_coast(shaders::COAST_STEP),
        );
        let coast_step_bg = [
            d.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("pe-ocean.coast_step.a_to_b"),
                layout: &coast_step_bgl,
                entries: &[
                    bg_uniform_dyn(0, &uniform),
                    bg_buf(1, &sea),
                    bg_tex(2, &coast_drive_view),
                    bg_tex(3, &coast_pressure_view),
                    bg_tex(4, &coast_surf_a_view),
                    bg_tex(5, &coast_wave_a_view),
                    bg_sam(6, clamp_sampler),
                    bg_tex(7, &coast_surf_b_view),
                    bg_tex(8, &coast_wave_b_view),
                ],
            }),
            d.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("pe-ocean.coast_step.b_to_a"),
                layout: &coast_step_bgl,
                entries: &[
                    bg_uniform_dyn(0, &uniform),
                    bg_buf(1, &sea),
                    bg_tex(2, &coast_drive_view),
                    bg_tex(3, &coast_pressure_view),
                    bg_tex(4, &coast_surf_b_view),
                    bg_tex(5, &coast_wave_b_view),
                    bg_sam(6, clamp_sampler),
                    bg_tex(7, &coast_surf_a_view),
                    bg_tex(8, &coast_wave_a_view),
                ],
            }),
        ];

        // 7. coast_finish
        let coast_finish_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-ocean.coast_finish.bgl"),
            entries: &[
                bgl_uniform_dyn(0, cs),
                bgl_storage(1, cs, true),
                bgl_tex2d(2, cs, f_filter),
                bgl_tex2d(3, cs, f_filter),
                bgl_tex2d(4, cs, f_filter),
                bgl_tex2d(5, cs, f_filter),
                bgl_tex2d(6, cs, f_filter),
                bgl_storage_tex2d(7, cs, rgba16f),
                bgl_storage_tex2d(8, cs, rgba16f),
                bgl_storage_tex2d(9, cs, rgba16f),
            ],
        });
        let coast_finish_pipe = create_compute(
            d,
            "pe-ocean.coast_finish",
            &coast_finish_bgl,
            &shaders::with_common(shaders::COAST_FINISH),
        );
        let coast_finish_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-ocean.coast_finish.bg"),
            layout: &coast_finish_bgl,
            entries: &[
                bg_uniform_dyn(0, &uniform),
                bg_buf(1, &sea),
                bg_tex(2, &coast_drive_view),
                bg_tex(3, &coast_pressure_view),
                bg_tex(4, &coast_memory_view),
                bg_tex(5, &coast_surf_a_view),
                bg_tex(6, &coast_wave_a_view),
                bg_tex(7, &coast_view),
                bg_tex(8, &wake_view),
                bg_tex(9, &coast_wave_b_view),
            ],
        });

        // 8. spray_clear
        let spray_clear_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-ocean.spray_clear.bgl"),
            entries: &[bgl_storage(0, cs, false)],
        });
        let spray_clear_pipe = create_compute(
            d,
            "pe-ocean.spray_clear",
            &spray_clear_bgl,
            shaders::SPRAY_CLEAR,
        );
        let spray_clear_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-ocean.spray_clear.bg"),
            layout: &spray_clear_bgl,
            entries: &[bg_buf(0, &spray_stats)],
        });

        // 9. spray_flight
        let spray_flight_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-ocean.spray_flight.bgl"),
            entries: &[
                bgl_uniform_dyn(0, cs),
                bgl_storage(1, cs, true),
                bgl_tex2d(2, cs, f_filter),
                bgl_tex2d(3, cs, f_filter),
                bgl_tex2d(4, cs, f_filter),
                bgl_sampler(5, cs),
                bgl_storage(6, cs, true),
                bgl_tex2d(7, cs, f_filter),
                bgl_tex2d(8, cs, f_filter),
                bgl_sampler(9, cs),
                bgl_storage(10, cs, false),
                bgl_storage(11, cs, false),
            ],
        });
        let spray_flight_pipe = create_compute(
            d,
            "pe-ocean.spray_flight",
            &spray_flight_bgl,
            &shaders::with_coast(shaders::SPRAY_FLIGHT),
        );
        let spray_flight_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-ocean.spray_flight.bg"),
            layout: &spray_flight_bgl,
            entries: &[
                bg_uniform_dyn(0, &uniform),
                bg_buf(1, &sea),
                bg_tex(2, &fft_long_view),
                bg_tex(3, &fft_mid_view),
                bg_tex(4, &fft_short_view),
                bg_sam(5, repeat_sampler),
                bg_buf(6, &bed),
                bg_tex(7, &coast_view),
                bg_tex(8, &wake_view),
                bg_sam(9, clamp_sampler),
                bg_buf(10, &spray_stats),
                bg_buf(11, &spray_drops),
            ],
        });

        // --- Render Pipelines (@group(0) = core frame, @group(1) = ocean pass) ---
        // 10. surface_draw
        let surface_draw_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-ocean.surface_draw.bgl"),
            entries: &[
                bgl_uniform_dyn(0, vf),
                bgl_storage(1, vf, true),
                bgl_tex2d(2, vf, f_filter),
                bgl_tex2d(3, vf, f_filter),
                bgl_tex2d(4, vf, f_filter),
                bgl_sampler(5, vf),
                bgl_tex2d(6, vf, f_filter),
                bgl_tex2d(7, vf, f_filter),
                bgl_sampler(8, vf),
                bgl_tex2d(9, fr, f_filter),
                bgl_tex2d(10, fr, f_filter),
                bgl_tex2d(11, fr, f_filter),
                bgl_tex2d(12, fr, f_filter),
                bgl_tex2d(13, vf, f_filter),
            ],
        });
        let surface_draw_layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pe-ocean.surface_draw.layout"),
            bind_group_layouts: &[Some(gpu.frame_bind_group_layout), Some(&surface_draw_bgl)],
            immediate_size: 0,
        });
        let surface_draw_src = render::link_shader(&shaders::with_coast(shaders::SURFACE_DRAW), true);
        let surface_draw_mod = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pe-ocean.surface_draw"),
            source: wgpu::ShaderSource::Wgsl(surface_draw_src.into()),
        });
        let surface_draw_pipe = d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("pe-ocean.surface_draw"),
            layout: Some(&surface_draw_layout),
            vertex: wgpu::VertexState {
                module: &surface_draw_mod,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: gpu.depth_format,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::GreaterEqual),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &surface_draw_mod,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[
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
            }),
            multiview_mask: None,
            cache: None,
        });

        // 11. water_film
        let water_film_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-ocean.water_film.bgl"),
            entries: &[
                bgl_uniform_dyn(0, fr),
                bgl_storage(1, fr, true),
                bgl_tex2d(2, fr, f_filter),
                bgl_tex2d(3, fr, f_filter),
                bgl_tex2d(4, fr, f_filter),
                bgl_sampler(5, fr),
                bgl_storage(6, fr, true),
                bgl_tex2d(7, fr, f_filter),
                bgl_tex2d(8, fr, f_filter),
                bgl_sampler(9, fr),
                bgl_tex2d(10, fr, f_filter),
                bgl_tex2d(11, fr, f_filter),
                bgl_tex2d(12, fr, f_filter),
                bgl_tex2d(13, fr, f_filter),
            ],
        });
        let water_film_layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pe-ocean.water_film.layout"),
            bind_group_layouts: &[Some(gpu.frame_bind_group_layout), Some(&water_film_bgl)],
            immediate_size: 0,
        });
        let water_film_src = render::link_shader(&shaders::with_coast(shaders::WATER_FILM), true);
        let water_film_mod = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pe-ocean.water_film"),
            source: wgpu::ShaderSource::Wgsl(water_film_src.into()),
        });
        let water_film_pipe = d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("pe-ocean.water_film"),
            layout: Some(&water_film_layout),
            vertex: wgpu::VertexState {
                module: &water_film_mod,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &water_film_mod,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: gpu.hdr_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        // 12. spray_draw
        let spray_draw_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-ocean.spray_draw.bgl"),
            entries: &[bgl_uniform_dyn(0, vf), bgl_storage(1, vf, true)],
        });
        let spray_draw_layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pe-ocean.spray_draw.layout"),
            bind_group_layouts: &[Some(gpu.frame_bind_group_layout), Some(&spray_draw_bgl)],
            immediate_size: 0,
        });
        let spray_draw_src = shaders::link_draw_with_common(shaders::SPRAY_DRAW);
        let spray_draw_mod = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pe-ocean.spray_draw"),
            source: wgpu::ShaderSource::Wgsl(spray_draw_src.into()),
        });
        let spray_draw_pipe = d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("pe-ocean.spray_draw"),
            layout: Some(&spray_draw_layout),
            vertex: wgpu::VertexState {
                module: &spray_draw_mod,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: gpu.depth_format,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::GreaterEqual),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &spray_draw_mod,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[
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
            }),
            multiview_mask: None,
            cache: None,
        });
        let spray_draw_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-ocean.spray_draw.bg"),
            layout: &spray_draw_bgl,
            entries: &[bg_uniform_dyn(0, &uniform), bg_buf(1, &spray_drops)],
        });

        let surface_draw_bg = Self::build_surface_draw_bg(
            d,
            &surface_draw_bgl,
            &uniform,
            &sea,
            &fft_long_view,
            &fft_mid_view,
            &fft_short_view,
            repeat_sampler,
            &coast_view,
            &wake_view,
            clamp_sampler,
            scene_copy_view,
            &air_cells_view,
            &coast_surf_a_view,
            &coast_wave_a_view,
            &coast_drive_view,
        );
        let water_film_bg = Self::build_water_film_bg(
            d,
            &water_film_bgl,
            &uniform,
            &sea,
            &fft_long_view,
            &fft_mid_view,
            &fft_short_view,
            repeat_sampler,
            &bed,
            &coast_view,
            &wake_view,
            clamp_sampler,
            scene_copy_view,
            &air_cells_view,
            &coast_surf_a_view,
            &coast_wave_a_view,
        );

        Self {
            uniform,
            sea,
            sea_capacity_bytes,
            modes,
            _fft_rows: fft_rows,
            _roots: roots,
            bed,
            spray_drops,
            spray_capacity,
            spray_stats,
            _fft_long: fft_long,
            fft_long_view,
            _fft_mid: fft_mid,
            fft_mid_view,
            _fft_short: fft_short,
            fft_short_view,
            coast,
            coast_view,
            wake,
            wake_view,
            coast_base,
            coast_base_view,
            coast_drive,
            coast_drive_view,
            coast_pressure,
            coast_pressure_view,
            coast_memory,
            coast_memory_view,
            coast_wave_a,
            coast_wave_a_view,
            coast_wave_b,
            coast_wave_b_view,
            coast_surf_a,
            coast_surf_a_view,
            coast_surf_b,
            coast_surf_b_view,
            _air_cells: air_cells,
            air_cells_view,
            fft_rows_pipe,
            fft_rows_bg,
            fft_columns_pipe,
            fft_columns_bg,
            froth_pipe,
            froth_bg,
            coast_floor_pipe,
            coast_floor_bgl,
            coast_floor_bg,
            coast_force_pipe,
            coast_force_bgl,
            coast_force_bg,
            coast_step_pipe,
            coast_step_bgl,
            coast_step_bg,
            coast_finish_pipe,
            coast_finish_bgl,
            coast_finish_bg,
            spray_clear_pipe,
            spray_clear_bg,
            spray_flight_pipe,
            spray_flight_bgl,
            spray_flight_bg,
            surface_draw_pipe,
            surface_draw_bgl,
            surface_draw_bg,
            water_film_pipe,
            water_film_bgl,
            water_film_bg,
            spray_draw_pipe,
            spray_draw_bgl,
            spray_draw_bg,
            bed_cells: default_bed,
            bed_digest: String::new(),
            grids: 1,
            bed_grids: Grids::default(),
            stepped: Default::default(),
            next: Default::default(),
            froth_ready: false,
            history_ready: false,
            stepped_once: false,
        }
    }

    fn ensure_sea_capacity(
        &mut self,
        device: &wgpu::Device,
        needed_bytes: u64,
        repeat_sampler: &wgpu::Sampler,
        clamp_sampler: &wgpu::Sampler,
        scene_copy_view: &wgpu::TextureView,
    ) {
        if needed_bytes <= self.sea_capacity_bytes {
            return;
        }
        let new_size = needed_bytes
            .next_power_of_two()
            .max((waves::SEA_MIN_WORDS as u64) * 16);
        self.sea = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pe-ocean.sea"),
            size: new_size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.sea_capacity_bytes = new_size;
        self.rebind_coast(device, repeat_sampler, clamp_sampler, scene_copy_view);
    }

    /// Make room for all grids of the coast. The first one keeps what it remembers.
    fn grow(
        &mut self,
        gpu: &GpuCtx<'_>,
        repeat_sampler: &wgpu::Sampler,
        clamp_sampler: &wgpu::Sampler,
        scene_copy_view: &wgpu::TextureView,
    ) {
        self.grids = COAST_GRIDS;
        let mut encoder = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("pe-ocean.grow"),
        });
        for (name, texture, view) in [
            ("pe-ocean.coast", &mut self.coast, &mut self.coast_view),
            ("pe-ocean.wake", &mut self.wake, &mut self.wake_view),
            ("pe-ocean.coast_base", &mut self.coast_base, &mut self.coast_base_view),
            ("pe-ocean.coast_drive", &mut self.coast_drive, &mut self.coast_drive_view),
            ("pe-ocean.coast_pressure", &mut self.coast_pressure, &mut self.coast_pressure_view),
            ("pe-ocean.coast_memory", &mut self.coast_memory, &mut self.coast_memory_view),
            ("pe-ocean.coast_wave_a", &mut self.coast_wave_a, &mut self.coast_wave_a_view),
            ("pe-ocean.coast_wave_b", &mut self.coast_wave_b, &mut self.coast_wave_b_view),
            ("pe-ocean.coast_surf_a", &mut self.coast_surf_a, &mut self.coast_surf_a_view),
            ("pe-ocean.coast_surf_b", &mut self.coast_surf_b, &mut self.coast_surf_b_view),
        ] {
            let extent = [COAST_N, COAST_N * COAST_GRIDS];
            let (tall, tall_view) =
                create_tex2d(gpu.device, name, extent, texture.format(), texture.usage());
            encoder.copy_texture_to_texture(
                texture.as_image_copy(),
                tall.as_image_copy(),
                texture.size(),
            );
            (*texture, *view) = (tall, tall_view);
        }
        gpu.queue.submit([encoder.finish()]);
        self.bed_cells = vec![-10_000.0; (COAST_N * COAST_N * COAST_GRIDS) as usize];
        self.bed_digest.clear();
        self.bed = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pe-ocean.bed"),
            size: self.bed_cells.len() as u64 * 4,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.rebind_coast(gpu.device, repeat_sampler, clamp_sampler, scene_copy_view);
    }

    fn rebind_coast(
        &mut self,
        device: &wgpu::Device,
        repeat_sampler: &wgpu::Sampler,
        clamp_sampler: &wgpu::Sampler,
        scene_copy_view: &wgpu::TextureView,
    ) {
        self.coast_floor_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-ocean.coast_floor.bg"),
            layout: &self.coast_floor_bgl,
            entries: &[
                bg_buf(0, &self.sea),
                bg_buf(1, &self.bed),
                bg_tex(2, &self.coast_base_view),
            ],
        });
        self.coast_force_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-ocean.coast_force.bg"),
            layout: &self.coast_force_bgl,
            entries: &[
                bg_uniform_dyn(0, &self.uniform),
                bg_tex(1, &self.fft_long_view),
                bg_tex(2, &self.fft_mid_view),
                bg_tex(3, &self.fft_short_view),
                bg_sam(4, repeat_sampler),
                bg_buf(5, &self.sea),
                bg_tex(6, &self.coast_base_view),
                bg_tex(7, &self.coast_view),
                bg_tex(8, &self.coast_wave_b_view),
                bg_tex(9, &self.coast_surf_a_view),
                bg_sam(10, clamp_sampler),
                bg_tex(11, &self.coast_drive_view),
                bg_tex(12, &self.coast_pressure_view),
                bg_tex(13, &self.coast_memory_view),
                bg_tex(14, &self.coast_wave_a_view),
            ],
        });
        self.coast_step_bg = [
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("pe-ocean.coast_step.a_to_b"),
                layout: &self.coast_step_bgl,
                entries: &[
                    bg_uniform_dyn(0, &self.uniform),
                    bg_buf(1, &self.sea),
                    bg_tex(2, &self.coast_drive_view),
                    bg_tex(3, &self.coast_pressure_view),
                    bg_tex(4, &self.coast_surf_a_view),
                    bg_tex(5, &self.coast_wave_a_view),
                    bg_sam(6, clamp_sampler),
                    bg_tex(7, &self.coast_surf_b_view),
                    bg_tex(8, &self.coast_wave_b_view),
                ],
            }),
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("pe-ocean.coast_step.b_to_a"),
                layout: &self.coast_step_bgl,
                entries: &[
                    bg_uniform_dyn(0, &self.uniform),
                    bg_buf(1, &self.sea),
                    bg_tex(2, &self.coast_drive_view),
                    bg_tex(3, &self.coast_pressure_view),
                    bg_tex(4, &self.coast_surf_b_view),
                    bg_tex(5, &self.coast_wave_b_view),
                    bg_sam(6, clamp_sampler),
                    bg_tex(7, &self.coast_surf_a_view),
                    bg_tex(8, &self.coast_wave_a_view),
                ],
            }),
        ];
        self.coast_finish_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-ocean.coast_finish.bg"),
            layout: &self.coast_finish_bgl,
            entries: &[
                bg_uniform_dyn(0, &self.uniform),
                bg_buf(1, &self.sea),
                bg_tex(2, &self.coast_drive_view),
                bg_tex(3, &self.coast_pressure_view),
                bg_tex(4, &self.coast_memory_view),
                bg_tex(5, &self.coast_surf_a_view),
                bg_tex(6, &self.coast_wave_a_view),
                bg_tex(7, &self.coast_view),
                bg_tex(8, &self.wake_view),
                bg_tex(9, &self.coast_wave_b_view),
            ],
        });
        self.spray_flight_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-ocean.spray_flight.bg"),
            layout: &self.spray_flight_bgl,
            entries: &[
                bg_uniform_dyn(0, &self.uniform),
                bg_buf(1, &self.sea),
                bg_tex(2, &self.fft_long_view),
                bg_tex(3, &self.fft_mid_view),
                bg_tex(4, &self.fft_short_view),
                bg_sam(5, repeat_sampler),
                bg_buf(6, &self.bed),
                bg_tex(7, &self.coast_view),
                bg_tex(8, &self.wake_view),
                bg_sam(9, clamp_sampler),
                bg_buf(10, &self.spray_stats),
                bg_buf(11, &self.spray_drops),
            ],
        });
        self.rebind_scene_copy(device, repeat_sampler, clamp_sampler, scene_copy_view);
    }

    fn ensure_spray_capacity(
        &mut self,
        device: &wgpu::Device,
        target_capacity: u32,
        repeat_sampler: &wgpu::Sampler,
        clamp_sampler: &wgpu::Sampler,
    ) -> bool {
        let target = target_capacity.max(64);
        if target == self.spray_capacity {
            return false;
        }
        self.spray_drops = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pe-ocean.spray_drops"),
            size: (target as u64) * 64,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.spray_capacity = target;
        self.spray_flight_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-ocean.spray_flight.bg"),
            layout: &self.spray_flight_bgl,
            entries: &[
                bg_uniform_dyn(0, &self.uniform),
                bg_buf(1, &self.sea),
                bg_tex(2, &self.fft_long_view),
                bg_tex(3, &self.fft_mid_view),
                bg_tex(4, &self.fft_short_view),
                bg_sam(5, repeat_sampler),
                bg_buf(6, &self.bed),
                bg_tex(7, &self.coast_view),
                bg_tex(8, &self.wake_view),
                bg_sam(9, clamp_sampler),
                bg_buf(10, &self.spray_stats),
                bg_buf(11, &self.spray_drops),
            ],
        });
        self.spray_draw_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-ocean.spray_draw.bg"),
            layout: &self.spray_draw_bgl,
            entries: &[
                bg_uniform_dyn(0, &self.uniform),
                bg_buf(1, &self.spray_drops),
            ],
        });
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn build_surface_draw_bg(
        d: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        uniform: &wgpu::Buffer,
        sea: &wgpu::Buffer,
        fft_long: &wgpu::TextureView,
        fft_mid: &wgpu::TextureView,
        fft_short: &wgpu::TextureView,
        repeat_sampler: &wgpu::Sampler,
        coast: &wgpu::TextureView,
        wake: &wgpu::TextureView,
        clamp_sampler: &wgpu::Sampler,
        scene_copy: &wgpu::TextureView,
        air_cells: &wgpu::TextureView,
        coast_surf_a: &wgpu::TextureView,
        coast_wave_a: &wgpu::TextureView,
        coast_drive: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-ocean.surface_draw.bg"),
            layout,
            entries: &[
                bg_uniform_dyn(0, uniform),
                bg_buf(1, sea),
                bg_tex(2, fft_long),
                bg_tex(3, fft_mid),
                bg_tex(4, fft_short),
                bg_sam(5, repeat_sampler),
                bg_tex(6, coast),
                bg_tex(7, wake),
                bg_sam(8, clamp_sampler),
                bg_tex(9, scene_copy),
                bg_tex(10, air_cells),
                bg_tex(11, coast_surf_a),
                bg_tex(12, coast_wave_a),
                bg_tex(13, coast_drive),
            ],
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn build_water_film_bg(
        d: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        uniform: &wgpu::Buffer,
        sea: &wgpu::Buffer,
        fft_long: &wgpu::TextureView,
        fft_mid: &wgpu::TextureView,
        fft_short: &wgpu::TextureView,
        repeat_sampler: &wgpu::Sampler,
        bed: &wgpu::Buffer,
        coast: &wgpu::TextureView,
        wake: &wgpu::TextureView,
        clamp_sampler: &wgpu::Sampler,
        scene_copy: &wgpu::TextureView,
        air_cells: &wgpu::TextureView,
        coast_surf_a: &wgpu::TextureView,
        coast_wave_a: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-ocean.water_film.bg"),
            layout,
            entries: &[
                bg_uniform_dyn(0, uniform),
                bg_buf(1, sea),
                bg_tex(2, fft_long),
                bg_tex(3, fft_mid),
                bg_tex(4, fft_short),
                bg_sam(5, repeat_sampler),
                bg_buf(6, bed),
                bg_tex(7, coast),
                bg_tex(8, wake),
                bg_sam(9, clamp_sampler),
                bg_tex(10, scene_copy),
                bg_tex(11, air_cells),
                bg_tex(12, coast_surf_a),
                bg_tex(13, coast_wave_a),
            ],
        })
    }

    fn rebind_scene_copy(
        &mut self,
        device: &wgpu::Device,
        repeat_sampler: &wgpu::Sampler,
        clamp_sampler: &wgpu::Sampler,
        scene_copy_view: &wgpu::TextureView,
    ) {
        self.surface_draw_bg = Self::build_surface_draw_bg(
            device,
            &self.surface_draw_bgl,
            &self.uniform,
            &self.sea,
            &self.fft_long_view,
            &self.fft_mid_view,
            &self.fft_short_view,
            repeat_sampler,
            &self.coast_view,
            &self.wake_view,
            clamp_sampler,
            scene_copy_view,
            &self.air_cells_view,
            &self.coast_surf_a_view,
            &self.coast_wave_a_view,
            &self.coast_drive_view,
        );
        self.water_film_bg = Self::build_water_film_bg(
            device,
            &self.water_film_bgl,
            &self.uniform,
            &self.sea,
            &self.fft_long_view,
            &self.fft_mid_view,
            &self.fft_short_view,
            repeat_sampler,
            &self.bed,
            &self.coast_view,
            &self.wake_view,
            clamp_sampler,
            scene_copy_view,
            &self.air_cells_view,
            &self.coast_surf_a_view,
            &self.coast_wave_a_view,
        );
    }

    /// Move what the coast remembers along with its grid `k`, which went on by `by` cells. The
    /// rows that come in keep what the edge had: the picture has faded to the open sea there.
    fn scroll_history(&self, encoder: &mut wgpu::CommandEncoder, k: u32, by: [i32; 2]) {
        let size = wgpu::Extent3d {
            width: COAST_N - by[0].unsigned_abs(),
            height: COAST_N - by[1].unsigned_abs(),
            depth_or_array_layers: 1,
        };
        let part = |texture, sign: i32| wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d {
                x: (sign * by[0]).max(0) as u32,
                y: k * COAST_N + (sign * by[1]).max(0) as u32,
                z: 0,
            },
            aspect: wgpu::TextureAspect::All,
        };
        // The next step fills this one anew.
        let spare = &self.coast_surf_b;
        for kept in [&self.coast, &self.coast_wave_b, &self.coast_surf_a] {
            encoder.copy_texture_to_texture(part(kept, 1), part(spare, -1), size);
            encoder.copy_texture_to_texture(part(spare, -1), part(kept, -1), size);
        }
    }

    fn zero_history_textures(&self, queue: &wgpu::Queue, k: u32) {
        let zero = vec![0u8; (COAST_N * COAST_N * 8) as usize];
        let layout = wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(COAST_N * 8),
            rows_per_image: Some(COAST_N),
        };
        let size = wgpu::Extent3d {
            width: COAST_N,
            height: COAST_N,
            depth_or_array_layers: 1,
        };
        for tex in [
            &self.coast,
            &self.wake,
            &self.coast_base,
            &self.coast_drive,
            &self.coast_pressure,
            &self.coast_memory,
            &self.coast_wave_a,
            &self.coast_wave_b,
            &self.coast_surf_a,
            &self.coast_surf_b,
        ] {
            let mut part = tex.as_image_copy();
            part.origin.y = k * COAST_N;
            queue.write_texture(part, &zero, layout, size);
        }
    }
}

// ============================================================================
// OceanRenderInstance
// ============================================================================

pub struct OceanRenderInstance {
    hdr_format: wgpu::TextureFormat,
    hydro_records: wgpu::Buffer,
    hydro_records_bytes: u64,
    repeat_sampler: wgpu::Sampler,
    clamp_sampler: wgpu::Sampler,

    scene_copy: wgpu::Texture,
    scene_copy_view: wgpu::TextureView,
    scene_copy_extent: [u32; 2],

    bounded_bgl: wgpu::BindGroupLayout,
    bounded_pipe: wgpu::RenderPipeline,

    spectral: Option<SpectralGpu>,

    // Frame execution flags
    bounded_active: bool,
    spectral_active: bool,
    legacy_water: bool,
    needs_froth: bool,
    needs_reset_history: bool,
    needs_spectral_step: bool,
    last_tick: Option<u32>,
    passes_encoded: u64,
}

impl OceanRenderInstance {
    pub fn new(gpu: &GpuCtx<'_>, project: &Project) -> Result<Self, String> {
        let d = gpu.device;
        let extent = [gpu.extent[0].max(1), gpu.extent[1].max(1)];

        let hydro_records = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pe-ocean.hydro_records"),
            size: HYDRO_GPU_BYTES,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let repeat_sampler = d.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("pe-ocean.repeat"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let clamp_sampler = d.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("pe-ocean.clamp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let (scene_copy, scene_copy_view) = create_tex2d(
            d,
            "pe-ocean.scene_copy",
            extent,
            gpu.hdr_format,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        );

        let fr = wgpu::ShaderStages::FRAGMENT;
        let bounded_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-ocean.bounded_water.bgl"),
            entries: &[
                bgl_storage(0, fr, true),
                bgl_tex2d(1, fr, wgpu::TextureSampleType::Float { filterable: true }),
                bgl_tex2d(2, fr, wgpu::TextureSampleType::Depth),
                bgl_sampler(3, fr),
            ],
        });
        let bounded_layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pe-ocean.bounded_water.layout"),
            bind_group_layouts: &[Some(gpu.frame_bind_group_layout), Some(&bounded_bgl)],
            immediate_size: 0,
        });
        let bounded_src = shaders::link_bounded_water();
        let bounded_mod = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pe-ocean.bounded_water"),
            source: wgpu::ShaderSource::Wgsl(bounded_src.into()),
        });
        let bounded_pipe = d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("pe-ocean.bounded_water"),
            layout: Some(&bounded_layout),
            vertex: wgpu::VertexState {
                module: &bounded_mod,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &bounded_mod,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: gpu.hdr_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let cfg = OceanConfig::from_project(project).ok().flatten();
        let initial_spectral = cfg.as_ref().is_some_and(|c| c.spectral.is_some());
        let initial_spray = cfg
            .as_ref()
            .and_then(|c| c.spectral.map(|s| s.spray_capacity))
            .unwrap_or(DEFAULT_SPRAY_CAPACITY);
        let spectral = if initial_spectral {
            Some(SpectralGpu::new(
                gpu,
                &repeat_sampler,
                &clamp_sampler,
                &scene_copy_view,
                initial_spray,
            ))
        } else {
            None
        };

        Ok(Self {
            hdr_format: gpu.hdr_format,
            hydro_records,
            hydro_records_bytes: HYDRO_GPU_BYTES,
            repeat_sampler,
            clamp_sampler,
            scene_copy,
            scene_copy_view,
            scene_copy_extent: extent,
            bounded_bgl,
            bounded_pipe,
            spectral,
            bounded_active: cfg.as_ref().is_some_and(|c| !c.bodies.is_empty()),
            spectral_active: initial_spectral,
            legacy_water: project.game.terrain().water != Water::Dry,
            needs_froth: initial_spectral,
            needs_reset_history: initial_spectral,
            needs_spectral_step: initial_spectral,
            last_tick: None,
            passes_encoded: 0,
        })
    }

    fn ensure_scene_copy_size(&mut self, device: &wgpu::Device, extent: [u32; 2]) {
        let target = [extent[0].max(1), extent[1].max(1)];
        if target == self.scene_copy_extent {
            return;
        }
        let (tex, view) = create_tex2d(
            device,
            "pe-ocean.scene_copy",
            target,
            self.hdr_format,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        );
        self.scene_copy = tex;
        self.scene_copy_view = view;
        self.scene_copy_extent = target;
        if let Some(sp) = &mut self.spectral {
            sp.rebind_scene_copy(
                device,
                &self.repeat_sampler,
                &self.clamp_sampler,
                &self.scene_copy_view,
            );
        }
    }

    fn upload_uniform_slots(
        queue: &wgpu::Queue,
        buffer: &wgpu::Buffer,
        frame: &FrameView<'_>,
        tick: u32,
        delta_ticks: u32,
        reset: bool,
        holes: bool,
        spray_capacity: u32,
        moved: [f32; 3],
    ) {
        let flags = (reset as u32)
            | ((frame.offline as u32) << 1)
            | ((frame.compact_profile as u32) << 2)
            | ((frame.camera_cut as u32) << 3)
            | ((holes as u32) << 4);
        let base = OceanUniform {
            clock: [
                frame.time_seconds,
                delta_ticks as f32 / world::HZ as f32,
                tick as f32 / world::HZ as f32,
                frame.alpha.clamp(0.0, 1.0),
            ],
            ids: [tick, delta_ticks, frame.gpu_frame, flags],
            params: [0; 4],
            eye: [frame.eye.x, frame.eye.y, frame.eye.z, frame.time_seconds],
            sun: [
                frame.sun_dir.x,
                frame.sun_dir.y,
                frame.sun_dir.z,
                frame.sun_strength,
            ],
            moved: [moved[0], moved[1], moved[2], 0.0],
        };
        let mut staged = [0u8; UNIFORM_STRIDE as usize * UNIFORM_SLOTS];
        let write_slot = |buf: &mut [u8], slot: usize, params: [u32; 4]| {
            let mut u = base;
            u.params = params;
            let start = slot * UNIFORM_STRIDE as usize;
            buf[start..start + size_of::<OceanUniform>()].copy_from_slice(bytemuck::bytes_of(&u));
        };
        for step in 0..4u32 {
            write_slot(&mut staged, step as usize, [step, 4, 0, 0]);
        }
        let cap = spray_capacity.max(64);
        write_slot(
            &mut staged,
            SLOT_SPRAY_FLIGHT as usize,
            [cap / 2, cap * 5 / 8, cap * 7 / 8, cap],
        );
        write_slot(
            &mut staged,
            SLOT_DRAW as usize,
            [SURFACE_SECTORS, SURFACE_BANDS, 0, 0],
        );
        queue.write_buffer(buffer, 0, &staged);
    }
}

fn ocean(sim: Option<&dyn PluginState>) -> Option<&OceanState> {
    sim.and_then(|s| s.as_any().downcast_ref())
}

impl RenderPluginInstance for OceanRenderInstance {
    fn id(&self) -> PluginId {
        "ocean"
    }

    fn stages(&self) -> &'static [RenderStage] {
        &[RenderStage::PreCompute, RenderStage::Water]
    }

    fn prepare(&mut self, gpu: &GpuCtx<'_>, sim: Option<&dyn PluginState>, frame: &FrameView<'_>) {
        self.ensure_scene_copy_size(gpu.device, gpu.extent);

        if let Some(proj) = frame.project {
            self.legacy_water = proj.game.terrain().water != Water::Dry;
        }

        let ocean = ocean(sim);

        // 1. Bounded hydrology record upload (dynamically sized storage buffer).
        if let Some(o) = ocean {
            if o.compiled_hydrology.configured {
                let packed = o.compiled_hydrology.pack_gpu(
                    o.live_ground(),
                    frame.time_seconds,
                    frame.eye.to_array(),
                );
                let bytes: &[u8] = bytemuck::cast_slice(&packed);
                let needed = bytes.len() as u64;
                if needed > self.hydro_records_bytes {
                    let new_size = needed.next_power_of_two().max(HYDRO_GPU_BYTES);
                    self.hydro_records = gpu.device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("pe-ocean.hydro_records"),
                        size: new_size,
                        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    });
                    self.hydro_records_bytes = new_size;
                }
                gpu.queue.write_buffer(&self.hydro_records, 0, bytes);
                self.bounded_active = true;
            } else {
                if self.bounded_active {
                    let zero = [[0.0f32; 4]; 2];
                    gpu.queue
                        .write_buffer(&self.hydro_records, 0, bytemuck::cast_slice(&zero));
                }
                self.bounded_active = false;
            }
        } else {
            if self.bounded_active {
                let zero = [[0.0f32; 4]; 2];
                gpu.queue
                    .write_buffer(&self.hydro_records, 0, bytemuck::cast_slice(&zero));
            }
            self.bounded_active = false;
        }

        // 2. Spectral ocean preparation (lazily allocated if spectral_active).
        let spectral_active = ocean.is_some_and(|o| o.spectral_active);
        self.spectral_active = spectral_active;
        if !spectral_active {
            self.needs_froth = false;
            self.needs_reset_history = false;
            self.needs_spectral_step = false;
            // A jump that comes before the sea does still separates it from what came earlier.
            if frame.restart
                && let Some(sp) = &mut self.spectral
            {
                sp.history_ready = false;
            }
            return;
        }
        let o = ocean.unwrap();
        let target_spray = o
            .config
            .spectral
            .map_or(DEFAULT_SPRAY_CAPACITY, |s| s.spray_capacity);

        if self.spectral.is_none() {
            self.spectral = Some(SpectralGpu::new(
                gpu,
                &self.repeat_sampler,
                &self.clamp_sampler,
                &self.scene_copy_view,
                target_spray,
            ));
        }
        let sp = self.spectral.as_mut().unwrap();
        let spray_resized = sp.ensure_spray_capacity(
            gpu.device,
            target_spray,
            &self.repeat_sampler,
            &self.clamp_sampler,
        );
        sp.ensure_sea_capacity(
            gpu.device,
            (o.sea_packet.len() * 16) as u64,
            &self.repeat_sampler,
            &self.clamp_sampler,
            &self.scene_copy_view,
        );

        let tick = o.tick;
        let rewind = self.last_tick.is_some_and(|prev| tick < prev);
        // The coast's grids lie the same in the world when the origin moves.
        let [x, _, z] = o.frame;
        let shores = o.shores.iter().map(|shore| shore.as_ref().map(|shore| shore.middle));
        let middles: Vec<_> = [Some(o.coast)].into_iter().chain(shores).collect();
        let grids: Grids = std::array::from_fn(|k| {
            middles[k].map(|at| [at[0] - x, at[1] - z].map(|v| (v * 2.0) as i32))
        });
        if sp.grids < COAST_GRIDS && grids[1..].iter().any(Option::is_some) {
            sp.grow(gpu, &self.repeat_sampler, &self.clamp_sampler, &self.scene_copy_view);
        }
        let jumped = went_on(sp.stepped.0[0], grids[0]).is_none();
        // The shore, the foam and the spray go on through a camera cut.
        let reset = frame.restart || rewind || !sp.history_ready || spray_resized || jumped;
        let delta_ticks = if reset {
            1
        } else if let Some(prev) = self.last_tick {
            tick.saturating_sub(prev)
        } else {
            1
        };

        self.last_tick = Some(tick);

        let holes = o.terrain_snapshot.has_holes();
        let moved = [0, 1, 2].map(|i| o.frame[i] - sp.stepped.1[i]);
        Self::upload_uniform_slots(
            gpu.queue,
            &sp.uniform,
            frame,
            tick,
            delta_ticks,
            reset,
            holes,
            sp.spray_capacity,
            moved,
        );
        sp.next = (grids, o.frame);
        gpu.queue
            .write_buffer(&sp.sea, 0, bytemuck::cast_slice(&o.sea_packet));
        gpu.queue
            .write_buffer(&sp.modes, 0, bytemuck::cast_slice(&o.modes_packet));

        let same_ground = sp.bed_digest == o.terrain_digest;
        for k in 0..grids.len() {
            let Some(middle) = middles[k] else { continue };
            if !same_ground || sp.bed_grids[k] != grids[k] {
                let by = same_ground.then(|| went_on(sp.bed_grids[k], grids[k])).flatten();
                let from = k * (COAST_N * COAST_N) as usize;
                let cells = &mut sp.bed_cells[from..][..(COAST_N * COAST_N) as usize];
                sample_terrain_bed(cells, &o.terrain_snapshot, middle, by);
                gpu.queue
                    .write_buffer(&sp.bed, from as u64 * 4, bytemuck::cast_slice(cells));
            }
            if reset || went_on(sp.stepped.0[k], grids[k]).is_none() {
                sp.zero_history_textures(gpu.queue, k as u32);
            }
        }
        if !same_ground {
            sp.bed_digest = o.terrain_digest.clone();
        }
        sp.bed_grids = grids;

        self.needs_froth = !sp.froth_ready || reset;
        self.needs_reset_history = reset;
        self.needs_spectral_step = reset || delta_ticks > 0 || !sp.stepped_once;
    }

    fn keeps_history(&self, sim: Option<&dyn PluginState>) -> bool {
        ocean(sim).is_some_and(|o| o.spectral_active)
    }

    fn resume(&mut self, gpu: &GpuCtx<'_>, from: Option<Kept>) {
        let has = self.history_size()[0];
        let spray = [from.map_or(0, |k| k.size[0]), has, DEFAULT_SPRAY_CAPACITY].into_iter().find(|&n| n > 0).unwrap();
        let sp = self.spectral.get_or_insert_with(|| {
            SpectralGpu::new(gpu, &self.repeat_sampler, &self.clamp_sampler, &self.scene_copy_view, spray)
        });
        sp.ensure_spray_capacity(gpu.device, spray, &self.repeat_sampler, &self.clamp_sampler);
        sp.history_ready = from.is_some();
        self.last_tick = from.map(|k| k.tick);
    }

    fn history_size(&self) -> [u32; 3] {
        [self.spectral.as_ref().map_or(0, |sp| sp.spray_capacity), 0, 0]
    }

    fn history(&self) -> Vec<History<'_>> {
        use History::{Buffer, Texture};
        // Foam, wet sand, wakes, swash and spray. A step writes the rest before it reads it.
        self.spectral.as_ref().map_or_else(Vec::new, |sp| {
            vec![
                Texture(&sp.coast),
                Texture(&sp.wake),
                Texture(&sp.coast_wave_b),
                Texture(&sp.coast_surf_a),
                Buffer(&sp.spray_drops),
                Buffer(&sp.spray_stats),
            ]
        })
    }

    fn encode(
        &mut self,
        stage: RenderStage,
        encoder: &mut wgpu::CommandEncoder,
        ctx: &RenderPassCtx<'_>,
    ) {
        match stage {
            RenderStage::PreCompute => {
                if !self.spectral_active {
                    return;
                }
                let Some(sp) = &mut self.spectral else {
                    return;
                };

                if self.needs_reset_history {
                    encoder.clear_buffer(&sp.spray_drops, 0, None);
                    encoder.clear_buffer(&sp.spray_stats, 0, None);
                    sp.history_ready = true;
                    self.needs_reset_history = false;
                }

                if self.needs_froth {
                    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                        label: Some("pe-ocean.froth"),
                        timestamp_writes: None,
                    });
                    pass.set_pipeline(&sp.froth_pipe);
                    pass.set_bind_group(0, &sp.froth_bg, &[]);
                    pass.dispatch_workgroups(COAST_N / 8, COAST_N / 8, 1);
                    sp.froth_ready = true;
                    self.needs_froth = false;
                    self.passes_encoded += 1;
                }

                if self.needs_spectral_step {
                    let draw_off = SLOT_DRAW * UNIFORM_STRIDE as u32;
                    let spray_off = SLOT_SPRAY_FLIGHT * UNIFORM_STRIDE as u32;

                    for k in 0..COAST_GRIDS {
                        let [from, to] = [&sp.stepped, &sp.next].map(|at| at.0[k as usize]);
                        if let Some(by) = went_on(from, to).filter(|by| *by != [0; 2]) {
                            sp.scroll_history(encoder, k, by);
                        }
                    }
                    sp.stepped = sp.next;
                    let grids = sp.next.0.iter().rposition(Option::is_some).map_or(1, |k| k as u32 + 1);
                    let rows = COAST_N / 8 * grids;

                    // 1. FFT rows
                    {
                        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                            label: Some("pe-ocean.fft_rows"),
                            timestamp_writes: None,
                        });
                        pass.set_pipeline(&sp.fft_rows_pipe);
                        pass.set_bind_group(0, &sp.fft_rows_bg, &[]);
                        pass.dispatch_workgroups(FFT_N, 3, 1);
                    }
                    // 2. FFT columns -> fftLong, fftMid, fftShort
                    {
                        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                            label: Some("pe-ocean.fft_columns"),
                            timestamp_writes: None,
                        });
                        pass.set_pipeline(&sp.fft_columns_pipe);
                        pass.set_bind_group(0, &sp.fft_columns_bg, &[]);
                        pass.dispatch_workgroups(FFT_N, 3, 1);
                    }
                    // 3. Coast floor -> coastBase
                    {
                        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                            label: Some("pe-ocean.coast_floor"),
                            timestamp_writes: None,
                        });
                        pass.set_pipeline(&sp.coast_floor_pipe);
                        pass.set_bind_group(0, &sp.coast_floor_bg, &[]);
                        pass.dispatch_workgroups(COAST_N / 8, rows, 1);
                    }
                    // 4. Coast force -> coastDrive, coastPressure, coastMemory, coastWaveA
                    {
                        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                            label: Some("pe-ocean.coast_force"),
                            timestamp_writes: None,
                        });
                        pass.set_pipeline(&sp.coast_force_pipe);
                        pass.set_bind_group(0, &sp.coast_force_bg, &[draw_off]);
                        pass.dispatch_workgroups(COAST_N / 8, rows, 1);
                    }
                    // 5. Coast step x4 (ping-pong A->B, B->A, A->B, B->A)
                    for step in 0..4u32 {
                        let off = (SLOT_COAST_STEP_0 + step) * UNIFORM_STRIDE as u32;
                        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                            label: Some("pe-ocean.coast_step"),
                            timestamp_writes: None,
                        });
                        pass.set_pipeline(&sp.coast_step_pipe);
                        pass.set_bind_group(0, &sp.coast_step_bg[(step % 2) as usize], &[off]);
                        pass.dispatch_workgroups(COAST_N / 8, rows, 1);
                    }
                    // 6. Coast finish -> coast, wake, coastWaveB (headHistory)
                    {
                        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                            label: Some("pe-ocean.coast_finish"),
                            timestamp_writes: None,
                        });
                        pass.set_pipeline(&sp.coast_finish_pipe);
                        pass.set_bind_group(0, &sp.coast_finish_bg, &[draw_off]);
                        pass.dispatch_workgroups(COAST_N / 8, rows, 1);
                    }
                    // 7. Spray clear counters
                    {
                        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                            label: Some("pe-ocean.spray_clear"),
                            timestamp_writes: None,
                        });
                        pass.set_pipeline(&sp.spray_clear_pipe);
                        pass.set_bind_group(0, &sp.spray_clear_bg, &[]);
                        pass.dispatch_workgroups(1, 1, 1);
                    }
                    // 8. Spray flight ballistic update
                    {
                        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                            label: Some("pe-ocean.spray_flight"),
                            timestamp_writes: None,
                        });
                        pass.set_pipeline(&sp.spray_flight_pipe);
                        pass.set_bind_group(0, &sp.spray_flight_bg, &[spray_off]);
                        pass.dispatch_workgroups(sp.spray_capacity.div_ceil(64), 1, 1);
                    }

                    sp.stepped_once = true;
                    self.needs_spectral_step = false;
                    self.passes_encoded += 11;
                }
            }

            RenderStage::Water => {
                self.ensure_scene_copy_size(ctx.device, ctx.extent);

                let copy_size = wgpu::Extent3d {
                    width: self.scene_copy_extent[0],
                    height: self.scene_copy_extent[1],
                    depth_or_array_layers: 1,
                };

                // 1. Bounded hydrology / legacy Terrain.water pass
                if self.bounded_active || (self.legacy_water && !self.spectral_active) {
                    encoder.copy_texture_to_texture(
                        ctx.hdr_color_texture.as_image_copy(),
                        self.scene_copy.as_image_copy(),
                        copy_size,
                    );
                    let bounded_bg = ctx.device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("pe-ocean.bounded_water.bg"),
                        layout: &self.bounded_bgl,
                        entries: &[
                            bg_buf(0, &self.hydro_records),
                            bg_tex(1, &self.scene_copy_view),
                            bg_tex(2, ctx.depth_view),
                            bg_sam(3, &self.clamp_sampler),
                        ],
                    });
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("pe-ocean.bounded_water"),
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
                    pass.set_pipeline(&self.bounded_pipe);
                    pass.set_bind_group(0, ctx.frame_bind_group, &[]);
                    pass.set_bind_group(1, &bounded_bg, &[]);
                    pass.draw(0..3, 0..1);
                    self.passes_encoded += 1;
                }

                // 2. Spectral ocean passes: surface_draw -> water_film -> spray_draw
                if self.spectral_active {
                    let Some(sp) = &self.spectral else {
                        return;
                    };
                    let draw_off = SLOT_DRAW * UNIFORM_STRIDE as u32;

                    // Snapshot composed opaque scene before surface_draw
                    encoder.copy_texture_to_texture(
                        ctx.hdr_color_texture.as_image_copy(),
                        self.scene_copy.as_image_copy(),
                        copy_size,
                    );
                    {
                        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("pe-ocean.surface_draw"),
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
                        pass.set_pipeline(&sp.surface_draw_pipe);
                        pass.set_bind_group(0, ctx.frame_bind_group, &[]);
                        pass.set_bind_group(1, &sp.surface_draw_bg, &[draw_off]);
                        pass.draw(0..SURFACE_VERTICES, 0..1);
                    }

                    // Snapshot post-surface scene for water_film (wet sand + hull wash + underwater fog)
                    encoder.copy_texture_to_texture(
                        ctx.hdr_color_texture.as_image_copy(),
                        self.scene_copy.as_image_copy(),
                        copy_size,
                    );
                    {
                        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("pe-ocean.water_film"),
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
                        pass.set_pipeline(&sp.water_film_pipe);
                        pass.set_bind_group(0, ctx.frame_bind_group, &[]);
                        pass.set_bind_group(1, &sp.water_film_bg, &[draw_off]);
                        pass.draw(0..3, 0..1);
                    }

                    // Depth-tested alpha-blended spray droplets & mist sheets
                    {
                        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("pe-ocean.spray_draw"),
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
                        pass.set_pipeline(&sp.spray_draw_pipe);
                        pass.set_bind_group(0, ctx.frame_bind_group, &[]);
                        pass.set_bind_group(1, &sp.spray_draw_bg, &[draw_off]);
                        pass.draw(0..6, 0..sp.spray_capacity);
                    }
                    self.passes_encoded += 3;
                }
            }

            _ => {}
        }
    }

    fn resize(&mut self, gpu: &GpuCtx<'_>, extent: [u32; 2]) {
        self.ensure_scene_copy_size(gpu.device, extent);
    }

    fn water_records_buffer(&self) -> Option<&wgpu::Buffer> {
        Some(&self.hydro_records)
    }

    fn report(&self) -> Value {
        json!({
            "plugin": "ocean",
            "boundedActive": self.bounded_active,
            "spectralActive": self.spectral_active,
            "spectralAllocated": self.spectral.is_some(),
            "legacyWater": self.legacy_water,
            "hydroBufferBytes": self.hydro_records_bytes,
            "sprayCapacity": self.spectral.as_ref().map_or(DEFAULT_SPRAY_CAPACITY, |s| s.spray_capacity),
            "extent": self.scene_copy_extent,
            "lastTick": self.last_tick,
            "passesEncoded": self.passes_encoded,
        })
    }
}
