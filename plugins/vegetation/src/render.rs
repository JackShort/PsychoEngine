//! Native WebGPU render plugin (`VegetationPlugin: RenderPlugin` + `VegetationRenderInstance`).
//!
//! Hooks:
//! - `RenderStage::PreCompute`: GPU indirect reset (`clear_indirect.wgsl`) + frustum/distance
//!   culling, wind sway, swept-disk trampling, core `FoliageBend` depression, and atomic
//!   instance compaction (`cull_compact.wgsl`).
//! - `RenderStage::PreShadow`: sun-aligned canopy/groundcover self-shadow depth caster
//!   (`shadow_cast.wgsl`).
//! - `RenderStage::Opaque`: instanced curved foliage rendering (`foliage_draw.wgsl`) into
//!   HDR color + motion vectors + Reverse-Z scene depth using PsychoEngine's core `@group(0)`
//!   lighting, cascades, cloud shadows, clustered lamps, sky dome, and aerial perspective.
//!
//! Dormant scenes (no `game.pluginConfigs["vegetation"]` and no `vegetation.*` components)
//! never instantiate this plugin and allocate 0 bytes of GPU memory.

use crate::VegetationPlugin;
use crate::bend::{GpuBendSource, GpuFoliageInstance};
use crate::schema::{
    DEFAULT_MAX_BEND_CONTACTS, DEFAULT_MAX_GPU_INSTANCES, MAX_GPU_INSTANCES, VegetationConfig,
};
use crate::sim::VegetationState;
use bytemuck::{Pod, Zeroable};
use render::plugin::{
    FrameView, GpuCtx, RenderPassCtx, RenderPlugin, RenderPluginInstance, RenderStage,
};
use serde_json::{Value, json};
use std::mem::size_of;
use world::Project;
use world::plugin::{PluginId, PluginState};

const BLADE_VERTICES: u32 = 18;
const SELF_SHADOW_SIZE: u32 = 256;

fn max_instance_capacity(device: &wgpu::Device) -> u32 {
    let limits = device.limits();
    let max_binding = u64::from(limits.max_storage_buffer_binding_size).min(limits.max_buffer_size);
    let stride = size_of::<GpuFoliageInstance>() as u64;
    let by_gpu = (max_binding / stride).min(u64::from(MAX_GPU_INSTANCES)) as u32;
    by_gpu.max(64)
}

fn max_bend_capacity(device: &wgpu::Device) -> u32 {
    let limits = device.limits();
    let max_binding = u64::from(limits.max_storage_buffer_binding_size).min(limits.max_buffer_size);
    let stride = size_of::<GpuBendSource>() as u64;
    let by_gpu = (max_binding / stride).min(u64::from(world::budgets::SAFE_MAX_U32)) as u32;
    by_gpu.max(16)
}

fn grow_capacity(needed: u32, max_cap: u32) -> u32 {
    needed
        .checked_next_power_of_two()
        .unwrap_or(max_cap)
        .min(max_cap)
        .max(needed.min(max_cap))
}

/// 128-byte uniform matching `VegUniform` in `shaders/common.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct VegetationUniform {
    pub wind_prev: [f32; 4],
    pub wind_curr: [f32; 4],
    pub climate: [f32; 4],
    pub tuning: [f32; 4],
    pub tip_albedo: [f32; 4],
    pub counts: [u32; 4],
    pub lag: [f32; 4],
    pub flags: [u32; 4],
}

const _: () = assert!(size_of::<VegetationUniform>() == 128);

/// Embedded native WGSL sources and linked shader builders for all 5 shaders.
pub mod shaders {
    pub const COMMON: &str = include_str!("../shaders/common.wgsl");
    pub const CLEAR_INDIRECT: &str = include_str!("../shaders/clear_indirect.wgsl");
    pub const CULL_COMPACT: &str = include_str!("../shaders/cull_compact.wgsl");
    pub const SHADOW_CAST: &str = include_str!("../shaders/shadow_cast.wgsl");
    pub const FOLIAGE_DRAW: &str = include_str!("../shaders/foliage_draw.wgsl");

    pub fn with_common(src: &str) -> String {
        let mut out = String::with_capacity(COMMON.len() + src.len() + 2);
        out.push_str(COMMON);
        out.push('\n');
        out.push_str(src);
        out
    }

    pub fn clear_indirect() -> String {
        with_common(CLEAR_INDIRECT)
    }

    pub fn cull_compact() -> String {
        ::render::plugin::link_shader(&with_common(CULL_COMPACT), false)
    }

    pub fn shadow_cast() -> String {
        ::render::plugin::link_shader(&with_common(SHADOW_CAST), false)
    }

    pub fn foliage_draw() -> String {
        ::render::plugin::link_shader(&with_common(FOLIAGE_DRAW), true)
    }

    /// Return all 5 native WGSL shaders in their exact compiled/linked form for static `naga` validation.
    pub fn all_linked_shaders() -> [(&'static str, String); 5] {
        [
            ("common.wgsl", COMMON.to_string()),
            ("clear_indirect.wgsl", clear_indirect()),
            ("cull_compact.wgsl", cull_compact()),
            ("shadow_cast.wgsl", shadow_cast()),
            ("foliage_draw.wgsl", foliage_draw()),
        ]
    }
}

// ============================================================================
// WebGPU Layout / Binding Helpers
// ============================================================================

fn bgl_uniform(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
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

fn bgl_depth_tex(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Depth,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn bgl_cmp_sampler(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
        count: None,
    }
}

fn bg_buf(binding: u32, buffer: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: buffer.as_entire_binding(),
    }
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
// VegetationRenderInstance
// ============================================================================

pub struct VegetationRenderInstance {
    extent: [u32; 2],
    capacity: u32,
    bend_capacity: u32,
    max_workgroups_x: u32,
    active: bool,
    source_count: u32,
    bend_count: u32,
    last_generation: u64,
    prev_wind: [f32; 3],
    prev_seconds: f32,
    passes_encoded: u64,

    // GPU buffers
    uniform: wgpu::Buffer,
    sources: wgpu::Buffer,
    bends: wgpu::Buffer,
    visible: wgpu::Buffer,
    indirect: wgpu::Buffer,

    // Plugin-owned self-shadow depth texture
    _self_shadow_tex: wgpu::Texture,
    self_shadow_view: wgpu::TextureView,
    self_shadow_cmp: wgpu::Sampler,

    // Pipelines, layouts & bind groups
    clear_pipe: wgpu::ComputePipeline,
    clear_bg: wgpu::BindGroup,
    cull_pipe: wgpu::ComputePipeline,
    cull_bgl: wgpu::BindGroupLayout,
    cull_bg: wgpu::BindGroup,
    shadow_pipe: wgpu::RenderPipeline,
    shadow_bgl: wgpu::BindGroupLayout,
    shadow_bg: wgpu::BindGroup,
    draw_pipe: wgpu::RenderPipeline,
    draw_bgl: wgpu::BindGroupLayout,
    draw_bg: wgpu::BindGroup,
}

impl VegetationRenderInstance {
    pub fn new(gpu: &GpuCtx<'_>, project: &Project) -> Result<Self, String> {
        let d = gpu.device;
        let g0 = gpu.frame_bind_group_layout;
        let cfg = VegetationConfig::from_project(project)
            .ok()
            .flatten()
            .unwrap_or_default();
        let gpu_max_inst = max_instance_capacity(d);
        let capacity = cfg
            .budgets
            .max_gpu_instances
            .min(DEFAULT_MAX_GPU_INSTANCES)
            .clamp(64, gpu_max_inst);
        let gpu_max_bend = max_bend_capacity(d);
        let bend_capacity = cfg
            .budgets
            .max_bend_contacts
            .min(DEFAULT_MAX_BEND_CONTACTS as u32)
            .clamp(16, gpu_max_bend);
        let max_workgroups_x = d.limits().max_compute_workgroups_per_dimension.max(1);

        let uniform = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pe-vegetation.uniform"),
            size: size_of::<VegetationUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let inst_bytes = (capacity as u64) * (size_of::<GpuFoliageInstance>() as u64);
        let sources = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pe-vegetation.sources"),
            size: inst_bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bends = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pe-vegetation.bends"),
            size: (bend_capacity as u64) * (size_of::<GpuBendSource>() as u64),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let visible = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pe-vegetation.visible"),
            size: inst_bytes,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let indirect = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pe-vegetation.indirect"),
            size: 16,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::INDIRECT,
            mapped_at_creation: false,
        });

        let self_shadow_tex = d.create_texture(&wgpu::TextureDescriptor {
            label: Some("pe-vegetation.self_shadow"),
            size: wgpu::Extent3d {
                width: SELF_SHADOW_SIZE,
                height: SELF_SHADOW_SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: gpu.depth_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let self_shadow_view = self_shadow_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let self_shadow_cmp = d.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("pe-vegetation.self_shadow.cmp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::GreaterEqual),
            ..Default::default()
        });

        let cs = wgpu::ShaderStages::COMPUTE;
        let vs = wgpu::ShaderStages::VERTEX;
        let vf = wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT;
        let fr = wgpu::ShaderStages::FRAGMENT;

        // 1. clear_indirect compute pipeline
        let clear_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-vegetation.clear.bgl"),
            entries: &[bgl_uniform(0, cs), bgl_storage(1, cs, false)],
        });
        let clear_pipe = create_compute_pipe(
            d,
            "pe-vegetation.clear_indirect",
            &[Some(&clear_bgl)],
            &shaders::clear_indirect(),
        );
        let clear_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-vegetation.clear.bg"),
            layout: &clear_bgl,
            entries: &[bg_buf(0, &uniform), bg_buf(1, &indirect)],
        });

        // 2. cull_compact compute pipeline (group 0 = core Frame, group 1 = plugin buffers)
        let cull_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-vegetation.cull.bgl"),
            entries: &[
                bgl_uniform(0, cs),
                bgl_storage(1, cs, true),
                bgl_storage(2, cs, true),
                bgl_storage(3, cs, false),
                bgl_storage(4, cs, false),
            ],
        });
        let cull_pipe = create_compute_pipe(
            d,
            "pe-vegetation.cull_compact",
            &[Some(g0), Some(&cull_bgl)],
            &shaders::cull_compact(),
        );
        let cull_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-vegetation.cull.bg"),
            layout: &cull_bgl,
            entries: &[
                bg_buf(0, &uniform),
                bg_buf(1, &sources),
                bg_buf(2, &bends),
                bg_buf(3, &visible),
                bg_buf(4, &indirect),
            ],
        });

        // 3. shadow_cast render pipeline (PreShadow depth-only)
        let shadow_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-vegetation.shadow.bgl"),
            entries: &[bgl_uniform(0, vs), bgl_storage(1, vs, true)],
        });
        let shadow_layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pe-vegetation.shadow.layout"),
            bind_group_layouts: &[Some(g0), Some(&shadow_bgl)],
            immediate_size: 0,
        });
        let shadow_mod = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pe-vegetation.shadow_cast"),
            source: wgpu::ShaderSource::Wgsl(shaders::shadow_cast().into()),
        });
        let shadow_pipe = d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("pe-vegetation.shadow_cast"),
            layout: Some(&shadow_layout),
            vertex: wgpu::VertexState {
                module: &shadow_mod,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: gpu.depth_format,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::GreaterEqual),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: None,
            multiview_mask: None,
            cache: None,
        });
        let shadow_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-vegetation.shadow.bg"),
            layout: &shadow_bgl,
            entries: &[bg_buf(0, &uniform), bg_buf(1, &visible)],
        });

        // 4. foliage_draw render pipeline (Opaque: HDR color + motion + Reverse-Z depth)
        let draw_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-vegetation.draw.bgl"),
            entries: &[
                bgl_uniform(0, vf),
                bgl_storage(1, vs, true),
                bgl_depth_tex(2, fr),
                bgl_cmp_sampler(3, fr),
            ],
        });
        let draw_layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pe-vegetation.draw.layout"),
            bind_group_layouts: &[Some(g0), Some(&draw_bgl)],
            immediate_size: 0,
        });
        let draw_mod = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pe-vegetation.foliage_draw"),
            source: wgpu::ShaderSource::Wgsl(shaders::foliage_draw().into()),
        });
        let draw_pipe = d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("pe-vegetation.foliage_draw"),
            layout: Some(&draw_layout),
            vertex: wgpu::VertexState {
                module: &draw_mod,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: gpu.depth_format,
                depth_write_enabled: Some(true),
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
        let draw_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-vegetation.draw.bg"),
            layout: &draw_bgl,
            entries: &[
                bg_buf(0, &uniform),
                bg_buf(1, &visible),
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&self_shadow_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&self_shadow_cmp),
                },
            ],
        });

        Ok(Self {
            extent: [gpu.extent[0].max(1), gpu.extent[1].max(1)],
            capacity,
            bend_capacity,
            max_workgroups_x,
            active: false,
            source_count: 0,
            bend_count: 0,
            last_generation: 0,
            prev_wind: [0.0; 3],
            prev_seconds: 0.0,
            passes_encoded: 0,
            uniform,
            sources,
            bends,
            visible,
            indirect,
            _self_shadow_tex: self_shadow_tex,
            self_shadow_view,
            self_shadow_cmp,
            clear_pipe,
            clear_bg,
            cull_pipe,
            cull_bgl,
            cull_bg,
            shadow_pipe,
            shadow_bgl,
            shadow_bg,
            draw_pipe,
            draw_bgl,
            draw_bg,
        })
    }

    fn rebuild_cull_bg(&mut self, device: &wgpu::Device) {
        self.cull_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-vegetation.cull.bg"),
            layout: &self.cull_bgl,
            entries: &[
                bg_buf(0, &self.uniform),
                bg_buf(1, &self.sources),
                bg_buf(2, &self.bends),
                bg_buf(3, &self.visible),
                bg_buf(4, &self.indirect),
            ],
        });
    }

    fn ensure_instance_capacity(&mut self, device: &wgpu::Device, needed: u32) -> bool {
        let max_cap = max_instance_capacity(device);
        let target = needed.min(max_cap);
        if target <= self.capacity {
            return false;
        }
        let new_cap = grow_capacity(target, max_cap);
        let inst_bytes = (new_cap as u64) * (size_of::<GpuFoliageInstance>() as u64);
        self.sources = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pe-vegetation.sources"),
            size: inst_bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.visible = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pe-vegetation.visible"),
            size: inst_bytes,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        self.capacity = new_cap;
        self.rebuild_cull_bg(device);
        self.shadow_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-vegetation.shadow.bg"),
            layout: &self.shadow_bgl,
            entries: &[bg_buf(0, &self.uniform), bg_buf(1, &self.visible)],
        });
        self.draw_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-vegetation.draw.bg"),
            layout: &self.draw_bgl,
            entries: &[
                bg_buf(0, &self.uniform),
                bg_buf(1, &self.visible),
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&self.self_shadow_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&self.self_shadow_cmp),
                },
            ],
        });
        true
    }

    fn ensure_bend_capacity(&mut self, device: &wgpu::Device, needed: u32) {
        let max_cap = max_bend_capacity(device);
        let target = needed.min(max_cap);
        if target <= self.bend_capacity {
            return;
        }
        let new_cap = grow_capacity(target, max_cap);
        self.bends = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pe-vegetation.bends"),
            size: (new_cap as u64) * (size_of::<GpuBendSource>() as u64),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.bend_capacity = new_cap;
        self.rebuild_cull_bg(device);
    }
}

impl RenderPluginInstance for VegetationRenderInstance {
    fn id(&self) -> PluginId {
        "vegetation"
    }

    fn stages(&self) -> &'static [RenderStage] {
        &[
            RenderStage::PreCompute,
            RenderStage::PreShadow,
            RenderStage::Opaque,
        ]
    }

    fn prepare(&mut self, gpu: &GpuCtx<'_>, sim: Option<&dyn PluginState>, frame: &FrameView<'_>) {
        self.extent = [gpu.extent[0].max(1), gpu.extent[1].max(1)];
        let Some(state) = sim.and_then(|s| s.as_any().downcast_ref::<VegetationState>()) else {
            self.active = false;
            self.source_count = 0;
            return;
        };

        let gpu_max_inst = max_instance_capacity(gpu.device) as usize;
        let count = state.gpu_instances.len().min(gpu_max_inst);
        self.active = state.config.active && count > 0;
        self.source_count = count as u32;
        if !self.active {
            return;
        }

        let grown = self.ensure_instance_capacity(gpu.device, self.source_count);
        if grown || state.gpu_instances_generation != self.last_generation {
            gpu.queue.write_buffer(
                &self.sources,
                0,
                bytemuck::cast_slice(&state.gpu_instances[..count]),
            );
            self.last_generation = state.gpu_instances_generation;
        }

        let gpu_max_bend = max_bend_capacity(gpu.device) as usize;
        let bend_count = state.gpu_bend_sources.len().min(gpu_max_bend);
        self.bend_count = bend_count as u32;
        if bend_count > 0 {
            self.ensure_bend_capacity(gpu.device, self.bend_count);
            gpu.queue.write_buffer(
                &self.bends,
                0,
                bytemuck::cast_slice(&state.gpu_bend_sources[..bend_count]),
            );
        }

        let curr_wind = state.resolved_wind;
        let curr_seconds = frame.time_seconds;
        let (prev_wind, prev_seconds) = if frame.reset || frame.camera_cut {
            (curr_wind, curr_seconds)
        } else {
            (self.prev_wind, self.prev_seconds)
        };

        // The phase of a place that is this far off, for waves that repeat every `turns` turns.
        let lag = |x: f64, z: f64, turns: f64| {
            let phase = f64::from(state.frame[0]) * x + f64::from(state.frame[2]) * z;
            (phase % (turns * std::f64::consts::TAU)) as f32
        };

        let u = VegetationUniform {
            wind_prev: [prev_wind[0], prev_wind[1], prev_wind[2], prev_seconds],
            wind_curr: [curr_wind[0], curr_wind[1], curr_wind[2], curr_seconds],
            climate: [
                state.resolved_wetness,
                state.resolved_snow,
                (state.day as f32) / 365.0,
                state.config.groundcover.translucency,
            ],
            tuning: [
                state.config.wind.stiffness,
                state.config.wind.flutter,
                state.config.wind.frequency,
                state.config.groundcover.max_distance_m,
            ],
            tip_albedo: [
                state.config.groundcover.tip_albedo[0],
                state.config.groundcover.tip_albedo[1],
                state.config.groundcover.tip_albedo[2],
                state.config.groundcover.wind_bend,
            ],
            counts: [self.source_count, self.bend_count, self.capacity, BLADE_VERTICES],
            lag: [lag(0.27, 0.19, 10.0), state.front, lag(2.1, 1.7, 1.0), state.day as f32],
            flags: [1, frame.tick, frame.gpu_frame, u32::from(frame.reset)],
        };
        gpu.queue
            .write_buffer(&self.uniform, 0, bytemuck::bytes_of(&u));

        self.prev_wind = curr_wind;
        self.prev_seconds = curr_seconds;
    }

    fn encode(
        &mut self,
        stage: RenderStage,
        encoder: &mut wgpu::CommandEncoder,
        ctx: &RenderPassCtx<'_>,
    ) {
        if !self.active || self.source_count == 0 {
            return;
        }
        match stage {
            RenderStage::PreCompute => {
                {
                    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                        label: Some("pe-vegetation.clear_indirect"),
                        timestamp_writes: None,
                    });
                    pass.set_pipeline(&self.clear_pipe);
                    pass.set_bind_group(0, &self.clear_bg, &[]);
                    pass.dispatch_workgroups(1, 1, 1);
                }
                {
                    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                        label: Some("pe-vegetation.cull_compact"),
                        timestamp_writes: None,
                    });
                    pass.set_pipeline(&self.cull_pipe);
                    pass.set_bind_group(0, ctx.frame_bind_group, &[]);
                    pass.set_bind_group(1, &self.cull_bg, &[]);
                    let groups = self.source_count.div_ceil(64).min(self.max_workgroups_x).max(1);
                    pass.dispatch_workgroups(groups, 1, 1);
                }
                self.passes_encoded += 2;
            }

            RenderStage::PreShadow => {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("pe-vegetation.shadow_cast"),
                    color_attachments: &[],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &self.self_shadow_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(0.0),
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    ..Default::default()
                });
                pass.set_pipeline(&self.shadow_pipe);
                pass.set_bind_group(0, ctx.frame_bind_group, &[]);
                pass.set_bind_group(1, &self.shadow_bg, &[]);
                pass.draw_indirect(&self.indirect, 0);
                self.passes_encoded += 1;
            }

            RenderStage::Opaque => {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("pe-vegetation.foliage_draw"),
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
                pass.draw_indirect(&self.indirect, 0);
                self.passes_encoded += 1;
            }

            _ => {}
        }
    }

    fn resize(&mut self, _gpu: &GpuCtx<'_>, extent: [u32; 2]) {
        self.extent = [extent[0].max(1), extent[1].max(1)];
    }

    fn report(&self) -> Value {
        json!({
            "plugin": "vegetation",
            "active": self.active,
            "extent": self.extent,
            "capacity": self.capacity,
            "bendCapacity": self.bend_capacity,
            "sourceInstances": self.source_count,
            "bendContacts": self.bend_count,
            "passesEncoded": self.passes_encoded,
            "selfShadowSize": SELF_SHADOW_SIZE,
        })
    }
}

// ============================================================================
// RenderPlugin Implementation
// ============================================================================

impl RenderPlugin for VegetationPlugin {
    fn id(&self) -> PluginId {
        "vegetation"
    }

    fn stages(&self) -> &'static [RenderStage] {
        &[
            RenderStage::PreCompute,
            RenderStage::PreShadow,
            RenderStage::Opaque,
        ]
    }

    fn is_active(&self, project: &Project) -> bool {
        VegetationConfig::is_project_active(project)
    }

    fn create(
        &self,
        gpu: &GpuCtx<'_>,
        project: &Project,
    ) -> Result<Box<dyn RenderPluginInstance>, String> {
        Ok(Box::new(VegetationRenderInstance::new(gpu, project)?))
    }
}
