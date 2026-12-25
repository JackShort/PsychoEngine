//! Native WebGPU render plugin (`AtmospherePlugin: RenderPlugin` + `AtmosphereRenderInstance`).
//!
//! Renders seeded volumetric storm cloud banks (`stormNoise`, `stormShape`, `stormLight`,
//! `stormSky`, `stormCensus`, `stormSurvey`, `stormIntegrate`, `stormResolve`),
//! depth-aware wet/snow surface coatings, lightning flash wash, and depth-tested
//! instanced precipitation/impacts/vortex tracers/lightning bolts (`stormMotion`, `stormDraw`)
//! using PsychoEngine's core `@group(0)` frame, clustered lighting, 5-cascade shadows,
//! cloud shadows, and sky dome.
//!
//! Dormant scenes (no `game.pluginConfigs["atmosphere"]` and no `atmosphere.*` components)
//! never instantiate this plugin (0 B GPU).

use crate::AtmospherePlugin;
use crate::schema::{AtmosphereConfig, CLOUD, STORM_GPU_BYTES, SURFACE, TRAVEL_GPU_BYTES};
use crate::sim::AtmosphereState;
use render::plugin::{
    FrameView, GpuCtx, RenderPassCtx, RenderPlugin, RenderPluginInstance, RenderStage,
};
use serde_json::{Value, json};
use world::Project;
use world::plugin::{PluginId, PluginState};

const NOISE_EXTENT: [u32; 2] = [512, 512];
const ATLAS_TILE_WIDTH: u32 = 512;
const ATLAS_TILE_HEIGHT: u32 = 2560; // 8 clouds * 320 px per column
const ATLAS_EXTENT: [u32; 2] = [ATLAS_TILE_WIDTH, ATLAS_TILE_HEIGHT];
const VIEW_EXTENT: [u32; 2] = [384, 216];
const DOME_EXTENT: [u32; 2] = [128, 64];

const DEFAULT_SPRITE_COUNT: u32 = 12_288 + 2_048 + 2_048 + 1_024; // 17_408
const DEFAULT_CLOUD_SLOTS: u32 = 8;
const DEFAULT_RECEIVER_SLOTS: u32 = 8;
const SPRITE_STRIDE_BYTES: u64 = 48; // 3 * vec4f
const CACHE_STRIDE_BYTES: u64 = 5 * 16; // 5 * vec4f
const RECEIVER_STRIDE_BYTES: u64 = 4 * 16; // 4 * vec4f
const STATS_BYTES: u64 = 32 * 4; // 128 B

/// Embedded native WGSL sources and linked shader builders for all 10 storm passes.
pub mod shaders {
    pub const COMMON: &str = world::wgsl!("../shaders/common.wgsl");
    pub const HASH: &str = world::wgsl!("../shaders/hash.wgsl");
    pub const NOISE3D: &str = world::wgsl!("../shaders/noise3d.wgsl");
    pub const ATLAS: &str = world::wgsl!("../shaders/atlas.wgsl");
    pub const CACHE: &str = world::wgsl!("../shaders/cache.wgsl");
    pub const FIELD: &str = world::wgsl!("../shaders/field.wgsl");
    pub const SURFACES: &str = world::wgsl!("../shaders/surfaces.wgsl");
    pub const VOLUMES: &str = world::wgsl!("../shaders/volumes.wgsl");

    pub const STORM_NOISE: &str = world::wgsl!("../shaders/stormNoise.wgsl");
    pub const STORM_SHAPE: &str = world::wgsl!("../shaders/stormShape.wgsl");
    pub const STORM_LIGHT: &str = world::wgsl!("../shaders/stormLight.wgsl");
    pub const STORM_SKY: &str = world::wgsl!("../shaders/stormSky.wgsl");
    pub const STORM_CENSUS: &str = world::wgsl!("../shaders/stormCensus.wgsl");
    pub const STORM_SURVEY: &str = world::wgsl!("../shaders/stormSurvey.wgsl");
    pub const STORM_INTEGRATE: &str = world::wgsl!("../shaders/stormIntegrate.wgsl");
    pub const STORM_MOTION: &str = world::wgsl!("../shaders/stormMotion.wgsl");
    pub const STORM_RESOLVE: &str = world::wgsl!("../shaders/stormResolve.wgsl");
    pub const STORM_DRAW: &str = world::wgsl!("../shaders/stormDraw.wgsl");

    fn concat(parts: &[&str]) -> String {
        parts.join("\n")
    }

    pub fn storm_noise() -> String {
        concat(&[HASH, STORM_NOISE])
    }

    pub fn storm_shape() -> String {
        ::render::link_shader(
            &concat(&[COMMON, HASH, ATLAS, NOISE3D, CACHE, STORM_SHAPE]),
            false,
        )
    }

    pub fn storm_light() -> String {
        ::render::link_shader(&concat(&[COMMON, ATLAS, CACHE, STORM_LIGHT]), false)
    }

    pub fn storm_sky() -> String {
        ::render::link_shader(&concat(&[COMMON, STORM_SKY]), false)
    }

    pub fn storm_census() -> String {
        ::render::link_shader(
            &concat(&[
                COMMON,
                HASH,
                ATLAS,
                VOLUMES,
                SURFACES,
                FIELD,
                CACHE,
                STORM_CENSUS,
            ]),
            false,
        )
    }

    pub fn storm_survey() -> String {
        ::render::link_shader(
            &concat(&[COMMON, ATLAS, VOLUMES, SURFACES, STORM_SURVEY]),
            false,
        )
    }

    pub fn storm_integrate() -> String {
        ::render::link_shader(
            &concat(&[COMMON, HASH, ATLAS, NOISE3D, STORM_INTEGRATE]),
            false,
        )
    }

    pub fn storm_motion() -> String {
        ::render::link_shader(
            &concat(&[COMMON, HASH, SURFACES, FIELD, STORM_MOTION]),
            false,
        )
    }

    pub fn storm_resolve() -> String {
        ::render::link_shader(&concat(&[COMMON, SURFACES, NOISE3D, STORM_RESOLVE]), true)
    }

    pub fn storm_draw() -> String {
        ::render::link_shader(&concat(&[COMMON, STORM_DRAW]), true)
    }

    /// Return all 10 native pass shaders in their exact compiled/linked WGSL form for static validation.
    pub fn all_linked_shaders() -> [(&'static str, String); 10] {
        [
            ("stormNoise.wgsl", storm_noise()),
            ("stormShape.wgsl", storm_shape()),
            ("stormLight.wgsl", storm_light()),
            ("stormSky.wgsl", storm_sky()),
            ("stormCensus.wgsl", storm_census()),
            ("stormSurvey.wgsl", storm_survey()),
            ("stormIntegrate.wgsl", storm_integrate()),
            ("stormMotion.wgsl", storm_motion()),
            ("stormResolve.wgsl", storm_resolve()),
            ("stormDraw.wgsl", storm_draw()),
        ]
    }
}

// ============================================================================
// WebGPU Helpers
// ============================================================================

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

fn bgl_sampler(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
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

fn create_storage_texture(
    device: &wgpu::Device,
    label: &str,
    extent: [u32; 2],
    format: wgpu::TextureFormat,
) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: extent[0],
            height: extent[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view)
}

fn create_scene_copy(
    device: &wgpu::Device,
    extent: [u32; 2],
    format: wgpu::TextureFormat,
) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("pe-atmosphere.scene_copy"),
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

fn create_compute_pipe(
    device: &wgpu::Device,
    label: &str,
    layouts: &[Option<&wgpu::BindGroupLayout>],
    wgsl: &str,
) -> wgpu::ComputePipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(wgsl.into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: layouts,
        immediate_size: 0,
    });
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(label),
        layout: Some(&layout),
        module: &module,
        entry_point: Some("cs_main"),
        compilation_options: Default::default(),
        cache: None,
    })
}

// ============================================================================
// AtmosphereRenderInstance
// ============================================================================

pub struct AtmosphereRenderInstance {
    hdr_format: wgpu::TextureFormat,
    scene_copy: wgpu::Texture,
    scene_copy_view: wgpu::TextureView,
    scene_copy_extent: [u32; 2],

    // Buffers & dynamic capacities
    storm: wgpu::Buffer,
    storm_bytes: u64,
    storm_travel: wgpu::Buffer,
    travel_bytes: u64,
    storm_cache: wgpu::Buffer,
    cache_slots: u32,
    storm_stats: wgpu::Buffer,
    storm_receivers: wgpu::Buffer,
    receiver_slots: u32,
    storm_sprites: wgpu::Buffer,
    sprite_capacity: u32,
    sprite_count: u32,
    cloud_atlas_slots: u32,

    // Textures & views
    _noise_3d: wgpu::Texture,
    noise_3d_view: wgpu::TextureView,
    _shape_3d: wgpu::Texture,
    shape_3d_view: wgpu::TextureView,
    _light_3d: wgpu::Texture,
    light_3d_view: wgpu::TextureView,
    _plan: wgpu::Texture,
    plan_view: wgpu::TextureView,
    _layers: wgpu::Texture,
    layers_view: wgpu::TextureView,
    _mask: wgpu::Texture,
    mask_view: wgpu::TextureView,
    _metrics: wgpu::Texture,
    metrics_view: wgpu::TextureView,
    _radiance: wgpu::Texture,
    radiance_view: wgpu::TextureView,
    _dome: wgpu::Texture,
    dome_view: wgpu::TextureView,

    // Samplers
    linear_clamp: wgpu::Sampler,
    tile_repeat: wgpu::Sampler,

    // Pipelines
    noise_pipe: wgpu::ComputePipeline,
    shape_pipe: wgpu::ComputePipeline,
    light_pipe: wgpu::ComputePipeline,
    sky_pipe: wgpu::ComputePipeline,
    census_pipe: wgpu::ComputePipeline,
    survey_pipe: wgpu::ComputePipeline,
    integrate_pipe: wgpu::ComputePipeline,
    motion_pipe: wgpu::ComputePipeline,
    resolve_pipe: wgpu::RenderPipeline,
    draw_pipe: wgpu::RenderPipeline,

    // Bind group layouts for rebuildable static bind groups
    shape_bgl: wgpu::BindGroupLayout,
    light_bgl: wgpu::BindGroupLayout,
    sky_bgl: wgpu::BindGroupLayout,
    census_bgl: wgpu::BindGroupLayout,
    integrate_bgl: wgpu::BindGroupLayout,
    draw_bgl: wgpu::BindGroupLayout,

    // Static bind groups
    noise_bg: wgpu::BindGroup,
    shape_bg: wgpu::BindGroup,
    light_bg: wgpu::BindGroup,
    sky_bg: wgpu::BindGroup,
    census_bg: wgpu::BindGroup,
    integrate_bg: wgpu::BindGroup,
    draw_bg: wgpu::BindGroup,

    // Layouts for per-encode bind groups referencing live scene_copy + depth_view
    survey_bgl: wgpu::BindGroupLayout,
    motion_bgl: wgpu::BindGroupLayout,
    resolve_bgl: wgpu::BindGroupLayout,

    // Runtime flags & diagnostics
    active: bool,
    noise_ready: bool,
    needs_reset: bool,
    last_tick: Option<u32>,
    passes_encoded: u64,
}

impl AtmosphereRenderInstance {
    fn new(gpu: &GpuCtx<'_>) -> Self {
        let d = gpu.device;
        let cs = wgpu::ShaderStages::COMPUTE;
        let fr = wgpu::ShaderStages::FRAGMENT;
        let vr = wgpu::ShaderStages::VERTEX;
        let vf = wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT;
        let f_filter = wgpu::TextureSampleType::Float { filterable: true };
        let depth_t = wgpu::TextureSampleType::Depth;
        let rgba8 = wgpu::TextureFormat::Rgba8Unorm;
        let rgba16f = wgpu::TextureFormat::Rgba16Float;

        let make_buf = |label: &str, size: u64| {
            d.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };

        let storm = make_buf("pe-atmosphere.storm", STORM_GPU_BYTES);
        let storm_travel = make_buf("pe-atmosphere.stormTravel", TRAVEL_GPU_BYTES);
        let storm_cache = make_buf(
            "pe-atmosphere.stormCache",
            (DEFAULT_CLOUD_SLOTS as u64) * CACHE_STRIDE_BYTES,
        );
        let storm_stats = make_buf("pe-atmosphere.stormStats", STATS_BYTES);
        let storm_receivers = make_buf(
            "pe-atmosphere.stormReceivers",
            (DEFAULT_RECEIVER_SLOTS as u64) * RECEIVER_STRIDE_BYTES,
        );
        let storm_sprites = make_buf(
            "pe-atmosphere.stormSprites",
            (DEFAULT_SPRITE_COUNT as u64) * SPRITE_STRIDE_BYTES,
        );

        let (_noise_3d, noise_3d_view) =
            create_storage_texture(d, "pe-atmosphere.stormNoise3D", NOISE_EXTENT, rgba8);
        let (_shape_3d, shape_3d_view) =
            create_storage_texture(d, "pe-atmosphere.stormShape3D", ATLAS_EXTENT, rgba8);
        let (_light_3d, light_3d_view) =
            create_storage_texture(d, "pe-atmosphere.stormLight3D", ATLAS_EXTENT, rgba8);
        let (_plan, plan_view) =
            create_storage_texture(d, "pe-atmosphere.stormPlan", VIEW_EXTENT, rgba16f);
        let (_layers, layers_view) =
            create_storage_texture(d, "pe-atmosphere.stormLayers", VIEW_EXTENT, rgba16f);
        let (_mask, mask_view) =
            create_storage_texture(d, "pe-atmosphere.stormMask", VIEW_EXTENT, rgba16f);
        let (_metrics, metrics_view) =
            create_storage_texture(d, "pe-atmosphere.stormMetrics", VIEW_EXTENT, rgba16f);
        let (_radiance, radiance_view) =
            create_storage_texture(d, "pe-atmosphere.stormRadiance", VIEW_EXTENT, rgba16f);
        let (_dome, dome_view) =
            create_storage_texture(d, "pe-atmosphere.stormDome", DOME_EXTENT, rgba16f);

        let extent = [gpu.extent[0].max(1), gpu.extent[1].max(1)];
        let (scene_copy, scene_copy_view) = create_scene_copy(d, extent, gpu.hdr_format);

        let linear_clamp = d.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("pe-atmosphere.linearClamp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let tile_repeat = d.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("pe-atmosphere.tile"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        let g0 = gpu.frame_bind_group_layout;

        // 1. stormNoise (standalone @group(0))
        let noise_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-atmosphere.noise.bgl"),
            entries: &[bgl_storage_tex2d(0, cs, rgba8)],
        });
        let noise_pipe = create_compute_pipe(
            d,
            "pe-atmosphere.stormNoise",
            &[Some(&noise_bgl)],
            &shaders::storm_noise(),
        );
        let noise_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-atmosphere.noise.bg"),
            layout: &noise_bgl,
            entries: &[bg_tex(0, &noise_3d_view)],
        });

        // 2. stormShape
        let shape_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-atmosphere.shape.bgl"),
            entries: &[
                bgl_storage(0, cs, true),
                bgl_storage(1, cs, true),
                bgl_tex2d(2, cs, f_filter),
                bgl_sampler(3, cs),
                bgl_storage_tex2d(4, cs, rgba8),
            ],
        });
        let shape_pipe = create_compute_pipe(
            d,
            "pe-atmosphere.stormShape",
            &[Some(g0), Some(&shape_bgl)],
            &shaders::storm_shape(),
        );
        let shape_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-atmosphere.shape.bg"),
            layout: &shape_bgl,
            entries: &[
                bg_buf(0, &storm),
                bg_buf(1, &storm_cache),
                bg_tex(2, &noise_3d_view),
                bg_sam(3, &linear_clamp),
                bg_tex(4, &shape_3d_view),
            ],
        });

        // 3. stormLight
        let light_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-atmosphere.light.bgl"),
            entries: &[
                bgl_storage(0, cs, true),
                bgl_storage(1, cs, true),
                bgl_tex2d(2, cs, f_filter),
                bgl_sampler(3, cs),
                bgl_storage_tex2d(4, cs, rgba8),
            ],
        });
        let light_pipe = create_compute_pipe(
            d,
            "pe-atmosphere.stormLight",
            &[Some(g0), Some(&light_bgl)],
            &shaders::storm_light(),
        );
        let light_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-atmosphere.light.bg"),
            layout: &light_bgl,
            entries: &[
                bg_buf(0, &storm),
                bg_buf(1, &storm_cache),
                bg_tex(2, &shape_3d_view),
                bg_sam(3, &linear_clamp),
                bg_tex(4, &light_3d_view),
            ],
        });

        // 4. stormSky
        let sky_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-atmosphere.sky.bgl"),
            entries: &[
                bgl_storage(0, cs, true),
                bgl_storage_tex2d(1, cs, rgba16f),
            ],
        });
        let sky_pipe = create_compute_pipe(
            d,
            "pe-atmosphere.stormSky",
            &[Some(g0), Some(&sky_bgl)],
            &shaders::storm_sky(),
        );
        let sky_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-atmosphere.sky.bg"),
            layout: &sky_bgl,
            entries: &[bg_buf(0, &storm), bg_tex(1, &dome_view)],
        });

        // 5. stormCensus
        let census_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-atmosphere.census.bgl"),
            entries: &[
                bgl_storage(0, cs, true),
                bgl_tex2d(1, cs, f_filter),
                bgl_sampler(2, cs),
                bgl_storage(3, cs, false),
                bgl_storage(4, cs, false),
                bgl_storage(5, cs, false),
            ],
        });
        let census_pipe = create_compute_pipe(
            d,
            "pe-atmosphere.stormCensus",
            &[Some(g0), Some(&census_bgl)],
            &shaders::storm_census(),
        );
        let census_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-atmosphere.census.bg"),
            layout: &census_bgl,
            entries: &[
                bg_buf(0, &storm),
                bg_tex(1, &light_3d_view),
                bg_sam(2, &linear_clamp),
                bg_buf(3, &storm_stats),
                bg_buf(4, &storm_receivers),
                bg_buf(5, &storm_cache),
            ],
        });

        // 6. stormSurvey
        let survey_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-atmosphere.survey.bgl"),
            entries: &[
                bgl_storage(0, cs, true),
                bgl_tex2d(1, cs, f_filter),
                bgl_sampler(2, cs),
                bgl_tex2d(3, cs, f_filter),
                bgl_tex2d(4, cs, depth_t),
                bgl_storage_tex2d(5, cs, rgba16f),
                bgl_storage_tex2d(6, cs, rgba16f),
                bgl_storage_tex2d(7, cs, rgba16f),
            ],
        });
        let survey_pipe = create_compute_pipe(
            d,
            "pe-atmosphere.stormSurvey",
            &[Some(g0), Some(&survey_bgl)],
            &shaders::storm_survey(),
        );

        // 7. stormIntegrate
        let integrate_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-atmosphere.integrate.bgl"),
            entries: &[
                bgl_storage(0, cs, true),
                bgl_tex2d(1, cs, f_filter),
                bgl_tex2d(2, cs, f_filter),
                bgl_tex2d(3, cs, f_filter),
                bgl_tex2d(4, cs, f_filter),
                bgl_sampler(5, cs),
                bgl_storage_tex2d(6, cs, rgba16f),
                bgl_storage_tex2d(7, cs, rgba16f),
            ],
        });
        let integrate_pipe = create_compute_pipe(
            d,
            "pe-atmosphere.stormIntegrate",
            &[Some(g0), Some(&integrate_bgl)],
            &shaders::storm_integrate(),
        );
        let integrate_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-atmosphere.integrate.bg"),
            layout: &integrate_bgl,
            entries: &[
                bg_buf(0, &storm),
                bg_tex(1, &plan_view),
                bg_tex(2, &layers_view),
                bg_tex(3, &noise_3d_view),
                bg_tex(4, &light_3d_view),
                bg_sam(5, &linear_clamp),
                bg_tex(6, &metrics_view),
                bg_tex(7, &radiance_view),
            ],
        });

        // 8. stormMotion
        let motion_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-atmosphere.motion.bgl"),
            entries: &[
                bgl_storage(0, cs, true),
                bgl_storage(1, cs, true),
                bgl_tex2d(2, cs, f_filter),
                bgl_tex2d(3, cs, depth_t),
                bgl_storage(4, cs, false),
                bgl_storage(5, cs, false),
            ],
        });
        let motion_pipe = create_compute_pipe(
            d,
            "pe-atmosphere.stormMotion",
            &[Some(g0), Some(&motion_bgl)],
            &shaders::storm_motion(),
        );

        // 9. stormResolve (fullscreen post over HDR color in SkyAndAtmosphere)
        let resolve_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-atmosphere.resolve.bgl"),
            entries: &[
                bgl_storage(0, fr, true),
                bgl_tex2d(1, fr, f_filter),
                bgl_tex2d(2, fr, f_filter),
                bgl_tex2d(3, fr, f_filter),
                bgl_tex2d(4, fr, depth_t),
                bgl_tex2d(5, fr, f_filter),
                bgl_tex2d(6, fr, f_filter),
                bgl_sampler(7, fr),
                bgl_tex2d(8, fr, f_filter),
                bgl_sampler(9, fr),
            ],
        });
        let resolve_layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pe-atmosphere.resolve.layout"),
            bind_group_layouts: &[Some(g0), Some(&resolve_bgl)],
            immediate_size: 0,
        });
        let resolve_mod = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pe-atmosphere.stormResolve"),
            source: wgpu::ShaderSource::Wgsl(shaders::storm_resolve().into()),
        });
        let resolve_pipe = d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("pe-atmosphere.stormResolve"),
            layout: Some(&resolve_layout),
            vertex: wgpu::VertexState {
                module: &resolve_mod,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &resolve_mod,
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

        // 10. stormDraw (depth-tested alpha-blended sprites in Translucent)
        let draw_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-atmosphere.draw.bgl"),
            entries: &[
                bgl_storage(0, vf, true),
                bgl_tex2d(1, vr, f_filter),
                bgl_tex2d(2, vr, f_filter),
                bgl_storage(3, vr, true),
                bgl_tex2d(4, fr, f_filter),
                bgl_sampler(5, fr),
            ],
        });
        let draw_layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pe-atmosphere.draw.layout"),
            bind_group_layouts: &[Some(g0), Some(&draw_bgl)],
            immediate_size: 0,
        });
        let draw_mod = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pe-atmosphere.stormDraw"),
            source: wgpu::ShaderSource::Wgsl(shaders::storm_draw().into()),
        });
        let draw_pipe = d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("pe-atmosphere.stormDraw"),
            layout: Some(&draw_layout),
            vertex: wgpu::VertexState {
                module: &draw_mod,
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
                module: &draw_mod,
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
        let draw_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-atmosphere.draw.bg"),
            layout: &draw_bgl,
            entries: &[
                bg_buf(0, &storm),
                bg_tex(1, &metrics_view),
                bg_tex(2, &layers_view),
                bg_buf(3, &storm_sprites),
                bg_tex(4, &noise_3d_view),
                bg_sam(5, &tile_repeat),
            ],
        });

        Self {
            hdr_format: gpu.hdr_format,
            scene_copy,
            scene_copy_view,
            scene_copy_extent: extent,
            storm,
            storm_bytes: STORM_GPU_BYTES,
            storm_travel,
            travel_bytes: TRAVEL_GPU_BYTES,
            storm_cache,
            cache_slots: DEFAULT_CLOUD_SLOTS,
            storm_stats,
            storm_receivers,
            receiver_slots: DEFAULT_RECEIVER_SLOTS,
            storm_sprites,
            sprite_capacity: DEFAULT_SPRITE_COUNT,
            sprite_count: DEFAULT_SPRITE_COUNT,
            cloud_atlas_slots: DEFAULT_CLOUD_SLOTS,
            _noise_3d,
            noise_3d_view,
            _shape_3d,
            shape_3d_view,
            _light_3d,
            light_3d_view,
            _plan,
            plan_view,
            _layers,
            layers_view,
            _mask,
            mask_view,
            _metrics,
            metrics_view,
            _radiance,
            radiance_view,
            _dome,
            dome_view,
            linear_clamp,
            tile_repeat,
            noise_pipe,
            shape_pipe,
            light_pipe,
            sky_pipe,
            census_pipe,
            survey_pipe,
            integrate_pipe,
            motion_pipe,
            resolve_pipe,
            draw_pipe,
            shape_bgl,
            light_bgl,
            sky_bgl,
            census_bgl,
            integrate_bgl,
            draw_bgl,
            noise_bg,
            shape_bg,
            light_bg,
            sky_bg,
            census_bg,
            integrate_bg,
            draw_bg,
            survey_bgl,
            motion_bgl,
            resolve_bgl,
            active: false,
            noise_ready: false,
            needs_reset: true,
            last_tick: None,
            passes_encoded: 0,
        }
    }

    fn rebuild_static_bind_groups(&mut self, d: &wgpu::Device) {
        self.shape_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-atmosphere.shape.bg"),
            layout: &self.shape_bgl,
            entries: &[
                bg_buf(0, &self.storm),
                bg_buf(1, &self.storm_cache),
                bg_tex(2, &self.noise_3d_view),
                bg_sam(3, &self.linear_clamp),
                bg_tex(4, &self.shape_3d_view),
            ],
        });
        self.light_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-atmosphere.light.bg"),
            layout: &self.light_bgl,
            entries: &[
                bg_buf(0, &self.storm),
                bg_buf(1, &self.storm_cache),
                bg_tex(2, &self.shape_3d_view),
                bg_sam(3, &self.linear_clamp),
                bg_tex(4, &self.light_3d_view),
            ],
        });
        self.sky_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-atmosphere.sky.bg"),
            layout: &self.sky_bgl,
            entries: &[bg_buf(0, &self.storm), bg_tex(1, &self.dome_view)],
        });
        self.census_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-atmosphere.census.bg"),
            layout: &self.census_bgl,
            entries: &[
                bg_buf(0, &self.storm),
                bg_tex(1, &self.light_3d_view),
                bg_sam(2, &self.linear_clamp),
                bg_buf(3, &self.storm_stats),
                bg_buf(4, &self.storm_receivers),
                bg_buf(5, &self.storm_cache),
            ],
        });
        self.integrate_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-atmosphere.integrate.bg"),
            layout: &self.integrate_bgl,
            entries: &[
                bg_buf(0, &self.storm),
                bg_tex(1, &self.plan_view),
                bg_tex(2, &self.layers_view),
                bg_tex(3, &self.noise_3d_view),
                bg_tex(4, &self.light_3d_view),
                bg_sam(5, &self.linear_clamp),
                bg_tex(6, &self.metrics_view),
                bg_tex(7, &self.radiance_view),
            ],
        });
        self.draw_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-atmosphere.draw.bg"),
            layout: &self.draw_bgl,
            entries: &[
                bg_buf(0, &self.storm),
                bg_tex(1, &self.metrics_view),
                bg_tex(2, &self.layers_view),
                bg_buf(3, &self.storm_sprites),
                bg_tex(4, &self.noise_3d_view),
                bg_sam(5, &self.tile_repeat),
            ],
        });
    }

    fn ensure_dynamic_resources(&mut self, device: &wgpu::Device, state: &AtmosphereState) {
        let make_buf = |label: &str, size: u64| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };

        let mut rebuilt = false;
        let mut reset_cache = false;

        let need_storm = ((state.p.len() * 16) as u64).max(STORM_GPU_BYTES);
        if need_storm > self.storm_bytes {
            let next_bytes = need_storm
                .checked_next_power_of_two()
                .unwrap_or(need_storm)
                .max(STORM_GPU_BYTES);
            self.storm = make_buf("pe-atmosphere.storm", next_bytes);
            self.storm_bytes = next_bytes;
            rebuilt = true;
        }

        let need_travel = ((state.travel.len() * 16) as u64).max(TRAVEL_GPU_BYTES);
        if need_travel > self.travel_bytes {
            let next_bytes = need_travel
                .checked_next_power_of_two()
                .unwrap_or(need_travel)
                .max(TRAVEL_GPU_BYTES);
            self.storm_travel = make_buf("pe-atmosphere.stormTravel", next_bytes);
            self.travel_bytes = next_bytes;
        }

        let max_tex_dim = device
            .limits()
            .max_texture_dimension_2d
            .max(ATLAS_TILE_WIDTH);
        let max_cols = (max_tex_dim / ATLAS_TILE_WIDTH).max(1);
        let want_cols = state.n[CLOUD].max(DEFAULT_CLOUD_SLOTS).div_ceil(8).min(max_cols);
        let want_atlas_slots = want_cols * 8;
        if want_atlas_slots > self.cloud_atlas_slots {
            let extent = [want_cols * ATLAS_TILE_WIDTH, ATLAS_TILE_HEIGHT];
            let rgba8 = wgpu::TextureFormat::Rgba8Unorm;
            let (shape_tex, shape_view) =
                create_storage_texture(device, "pe-atmosphere.stormShape3D", extent, rgba8);
            let (light_tex, light_view) =
                create_storage_texture(device, "pe-atmosphere.stormLight3D", extent, rgba8);
            self._shape_3d = shape_tex;
            self.shape_3d_view = shape_view;
            self._light_3d = light_tex;
            self.light_3d_view = light_view;
            self.cloud_atlas_slots = want_atlas_slots;
            rebuilt = true;
            reset_cache = true;
        }

        let want_cache = want_atlas_slots.max(DEFAULT_CLOUD_SLOTS);
        if want_cache > self.cache_slots {
            let next_slots = want_cache.checked_next_power_of_two().unwrap_or(want_cache);
            self.storm_cache = make_buf(
                "pe-atmosphere.stormCache",
                (next_slots as u64) * CACHE_STRIDE_BYTES,
            );
            self.cache_slots = next_slots;
            rebuilt = true;
            reset_cache = true;
        }

        let want_receivers = state.n[SURFACE].max(DEFAULT_RECEIVER_SLOTS);
        if want_receivers > self.receiver_slots {
            let next_slots = want_receivers
                .checked_next_power_of_two()
                .unwrap_or(want_receivers);
            self.storm_receivers = make_buf(
                "pe-atmosphere.stormReceivers",
                (next_slots as u64) * RECEIVER_STRIDE_BYTES,
            );
            self.receiver_slots = next_slots;
            rebuilt = true;
        }

        let want_sprites = state.sprite_partition()[3].max(DEFAULT_SPRITE_COUNT);
        self.sprite_count = want_sprites;
        if want_sprites > self.sprite_capacity {
            let next_cap = want_sprites
                .checked_next_power_of_two()
                .unwrap_or(want_sprites);
            self.storm_sprites = make_buf(
                "pe-atmosphere.stormSprites",
                (next_cap as u64) * SPRITE_STRIDE_BYTES,
            );
            self.sprite_capacity = next_cap;
            rebuilt = true;
        }

        if rebuilt {
            self.rebuild_static_bind_groups(device);
        }
        if reset_cache {
            self.needs_reset = true;
        }
    }

    fn ensure_scene_copy_size(&mut self, device: &wgpu::Device, extent: [u32; 2]) {
        let clamped = [extent[0].max(1), extent[1].max(1)];
        if self.scene_copy_extent != clamped {
            let (tex, view) = create_scene_copy(device, clamped, self.hdr_format);
            self.scene_copy = tex;
            self.scene_copy_view = view;
            self.scene_copy_extent = clamped;
        }
    }
}

impl RenderPluginInstance for AtmosphereRenderInstance {
    fn id(&self) -> PluginId {
        "atmosphere"
    }

    fn stages(&self) -> &'static [RenderStage] {
        &[
            RenderStage::PreCompute,
            RenderStage::SkyAndAtmosphere,
            RenderStage::Translucent,
        ]
    }

    fn prepare(&mut self, gpu: &GpuCtx<'_>, sim: Option<&dyn PluginState>, frame: &FrameView<'_>) {
        let Some(state) = sim.and_then(|s| s.as_any().downcast_ref::<AtmosphereState>()) else {
            self.active = false;
            return;
        };
        self.active = state.initialized && state.active;
        if !self.active {
            return;
        }
        let rewind = self.last_tick.is_some_and(|prev| state.tick < prev);
        if frame.reset || rewind {
            self.needs_reset = true;
        }
        self.last_tick = Some(state.tick);
        self.ensure_dynamic_resources(gpu.device, state);
        gpu.queue
            .write_buffer(&self.storm, 0, bytemuck::cast_slice(&state.p));
        let atlas_header = [self.cloud_atlas_slots as f32, 0.0, 0.0, 0.0];
        gpu.queue
            .write_buffer(&self.storm, 8 * 16, bytemuck::cast_slice(&atlas_header));
        gpu.queue
            .write_buffer(&self.storm_travel, 0, bytemuck::cast_slice(&state.travel));
    }

    fn encode(
        &mut self,
        stage: RenderStage,
        encoder: &mut wgpu::CommandEncoder,
        ctx: &RenderPassCtx<'_>,
    ) {
        if !self.active {
            return;
        }
        match stage {
            RenderStage::PreCompute => {
                if self.needs_reset {
                    encoder.clear_buffer(&self.storm_cache, 0, None);
                    encoder.clear_buffer(&self.storm_stats, 0, None);
                    encoder.clear_buffer(&self.storm_receivers, 0, None);
                    encoder.clear_buffer(&self.storm_sprites, 0, None);
                    self.needs_reset = false;
                }
                if !self.noise_ready {
                    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                        label: Some("pe-atmosphere.stormNoise"),
                        timestamp_writes: None,
                    });
                    pass.set_pipeline(&self.noise_pipe);
                    pass.set_bind_group(0, &self.noise_bg, &[]);
                    pass.dispatch_workgroups(64, 64, 1);
                    self.noise_ready = true;
                    self.passes_encoded += 1;
                }
                {
                    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                        label: Some("pe-atmosphere.stormShape"),
                        timestamp_writes: None,
                    });
                    pass.set_pipeline(&self.shape_pipe);
                    pass.set_bind_group(0, ctx.frame_bind_group, &[]);
                    pass.set_bind_group(1, &self.shape_bg, &[]);
                    pass.dispatch_workgroups(64, 40, self.cloud_atlas_slots);
                }
                {
                    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                        label: Some("pe-atmosphere.stormLight"),
                        timestamp_writes: None,
                    });
                    pass.set_pipeline(&self.light_pipe);
                    pass.set_bind_group(0, ctx.frame_bind_group, &[]);
                    pass.set_bind_group(1, &self.light_bg, &[]);
                    pass.dispatch_workgroups(64, 40, self.cloud_atlas_slots);
                }
                {
                    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                        label: Some("pe-atmosphere.stormSky"),
                        timestamp_writes: None,
                    });
                    pass.set_pipeline(&self.sky_pipe);
                    pass.set_bind_group(0, ctx.frame_bind_group, &[]);
                    pass.set_bind_group(1, &self.sky_bg, &[]);
                    pass.dispatch_workgroups(16, 8, 1);
                }
                {
                    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                        label: Some("pe-atmosphere.stormCensus"),
                        timestamp_writes: None,
                    });
                    pass.set_pipeline(&self.census_pipe);
                    pass.set_bind_group(0, ctx.frame_bind_group, &[]);
                    pass.set_bind_group(1, &self.census_bg, &[]);
                    let census_groups = self.cache_slots.max(self.receiver_slots).max(32).div_ceil(32);
                    pass.dispatch_workgroups(census_groups, 1, 1);
                }
                self.passes_encoded += 4;
            }

            RenderStage::SkyAndAtmosphere => {
                self.ensure_scene_copy_size(ctx.device, ctx.extent);
                let copy_size = wgpu::Extent3d {
                    width: self.scene_copy_extent[0],
                    height: self.scene_copy_extent[1],
                    depth_or_array_layers: 1,
                };
                encoder.copy_texture_to_texture(
                    ctx.hdr_color_texture.as_image_copy(),
                    self.scene_copy.as_image_copy(),
                    copy_size,
                );
                let survey_bg = ctx.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("pe-atmosphere.survey.bg"),
                    layout: &self.survey_bgl,
                    entries: &[
                        bg_buf(0, &self.storm),
                        bg_tex(1, &self.light_3d_view),
                        bg_sam(2, &self.linear_clamp),
                        bg_tex(3, &self.scene_copy_view),
                        bg_tex(4, ctx.depth_view),
                        bg_tex(5, &self.plan_view),
                        bg_tex(6, &self.mask_view),
                        bg_tex(7, &self.layers_view),
                    ],
                });
                {
                    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                        label: Some("pe-atmosphere.stormSurvey"),
                        timestamp_writes: None,
                    });
                    pass.set_pipeline(&self.survey_pipe);
                    pass.set_bind_group(0, ctx.frame_bind_group, &[]);
                    pass.set_bind_group(1, &survey_bg, &[]);
                    pass.dispatch_workgroups(48, 27, 1);
                }
                {
                    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                        label: Some("pe-atmosphere.stormIntegrate"),
                        timestamp_writes: None,
                    });
                    pass.set_pipeline(&self.integrate_pipe);
                    pass.set_bind_group(0, ctx.frame_bind_group, &[]);
                    pass.set_bind_group(1, &self.integrate_bg, &[]);
                    pass.dispatch_workgroups(192, 216, 1);
                }
                let resolve_bg = ctx.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("pe-atmosphere.resolve.bg"),
                    layout: &self.resolve_bgl,
                    entries: &[
                        bg_buf(0, &self.storm),
                        bg_tex(1, &self.metrics_view),
                        bg_tex(2, &self.radiance_view),
                        bg_tex(3, &self.scene_copy_view),
                        bg_tex(4, ctx.depth_view),
                        bg_tex(5, &self.mask_view),
                        bg_tex(6, &self.noise_3d_view),
                        bg_sam(7, &self.linear_clamp),
                        bg_tex(8, &self.dome_view),
                        bg_sam(9, &self.tile_repeat),
                    ],
                });
                {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("pe-atmosphere.stormResolve"),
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
                    pass.set_pipeline(&self.resolve_pipe);
                    pass.set_bind_group(0, ctx.frame_bind_group, &[]);
                    pass.set_bind_group(1, &resolve_bg, &[]);
                    pass.draw(0..3, 0..1);
                }
                self.passes_encoded += 3;
            }

            RenderStage::Translucent => {
                self.ensure_scene_copy_size(ctx.device, ctx.extent);
                let copy_size = wgpu::Extent3d {
                    width: self.scene_copy_extent[0],
                    height: self.scene_copy_extent[1],
                    depth_or_array_layers: 1,
                };
                encoder.copy_texture_to_texture(
                    ctx.hdr_color_texture.as_image_copy(),
                    self.scene_copy.as_image_copy(),
                    copy_size,
                );
                let motion_bg = ctx.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("pe-atmosphere.motion.bg"),
                    layout: &self.motion_bgl,
                    entries: &[
                        bg_buf(0, &self.storm),
                        bg_buf(1, &self.storm_travel),
                        bg_tex(2, &self.scene_copy_view),
                        bg_tex(3, ctx.depth_view),
                        bg_buf(4, &self.storm_stats),
                        bg_buf(5, &self.storm_sprites),
                    ],
                });
                {
                    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                        label: Some("pe-atmosphere.stormMotion"),
                        timestamp_writes: None,
                    });
                    pass.set_pipeline(&self.motion_pipe);
                    pass.set_bind_group(0, ctx.frame_bind_group, &[]);
                    pass.set_bind_group(1, &motion_bg, &[]);
                    pass.dispatch_workgroups(self.sprite_count.div_ceil(64), 1, 1);
                }
                {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("pe-atmosphere.stormDraw"),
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
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: ctx.depth_view,
                            depth_ops: Some(wgpu::Operations {
                                load: wgpu::LoadOp::Load,
                                store: wgpu::StoreOp::Store,
                            }),
                            stencil_ops: None,
                        }),
                        ..Default::default()
                    });
                    pass.set_pipeline(&self.draw_pipe);
                    pass.set_bind_group(0, ctx.frame_bind_group, &[]);
                    pass.set_bind_group(1, &self.draw_bg, &[]);
                    pass.draw(0..6, 0..self.sprite_count);
                }
                self.passes_encoded += 2;
            }

            _ => {}
        }
    }

    fn resize(&mut self, gpu: &GpuCtx<'_>, extent: [u32; 2]) {
        self.ensure_scene_copy_size(gpu.device, extent);
    }

    fn report(&self) -> Value {
        json!({
            "plugin": "atmosphere",
            "active": self.active,
            "noiseReady": self.noise_ready,
            "extent": self.scene_copy_extent,
            "lastTick": self.last_tick,
            "passesEncoded": self.passes_encoded,
            "spriteSlots": self.sprite_count,
            "stormBufferBytes": self.storm_bytes,
            "travelBufferBytes": self.travel_bytes,
            "cloudAtlasSlots": self.cloud_atlas_slots,
        })
    }
}

// ============================================================================
// RenderPlugin Implementation
// ============================================================================

impl RenderPlugin for AtmospherePlugin {
    fn id(&self) -> PluginId {
        "atmosphere"
    }

    fn stages(&self) -> &'static [RenderStage] {
        &[
            RenderStage::PreCompute,
            RenderStage::SkyAndAtmosphere,
            RenderStage::Translucent,
        ]
    }

    fn is_active(&self, project: &Project) -> bool {
        AtmosphereConfig::is_project_active(project)
    }

    fn create(
        &self,
        gpu: &GpuCtx<'_>,
        _project: &Project,
    ) -> Result<Box<dyn RenderPluginInstance>, String> {
        Ok(Box::new(AtmosphereRenderInstance::new(gpu)))
    }
}
