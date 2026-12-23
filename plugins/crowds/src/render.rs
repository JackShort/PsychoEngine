//! Native WebGPU render plugin (`CrowdsPlugin: RenderPlugin` + `CrowdsRenderInstance`).
//!
//! Hooks:
//! - `RenderStage::PreCompute`: presentation-only LOD hysteresis compute (`tiers.wgsl`).
//! - `RenderStage::Opaque`:
//!   1. Distant pedestrian streams & decorative audience silhouettes (`district.wgsl`)
//!   2. Grounded contact & directional shadow quads (`shadows.wgsl`, alpha-blended)
//!   3. Articulated procedural crowd figures (`figures.wgsl`, people/birds/fish)
//!
//! All shaders link cleanly against core `@group(0)` (`Frame`, cascades, cloud shadows,
//! clustered local lights, sky hemisphere, DDGI indirect, aerial perspective) via
//! `render::plugin::link_shader`. Dormant scenes allocate 0 bytes of GPU memory.

use crate::CrowdsPlugin;
use crate::schema::CrowdsConfig;
use crate::sim::CrowdsState;
use crate::transit::{DISTRICT_HEAD, DRAW_LAYERS};
use bytemuck::{Pod, Zeroable};
use render::plugin::{
    FrameView, GpuCtx, RenderPassCtx, RenderPlugin, RenderPluginInstance, RenderStage,
};
use serde_json::{Value, json};
use std::mem::size_of;
use world::Project;
use world::plugin::{PluginId, PluginState};

const FIGURE_VERTICES: u32 = 32 * 96;
const SHADOW_VERTICES: u32 = 12;
const DISTRICT_VERTICES: u32 = 6;

/// 64-byte uniform matching `CrowdUniform` in all 4 crowd WGSL shaders.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct CrowdUniform {
    /// `[time_seconds, dt, tick as f32, alpha]`.
    pub clock: [f32; 4],
    /// `[enter_distance, compact_enter_distance, hysteresis, 0.0]`.
    pub lod: [f32; 4],
    /// `[bitmask (bit0=reset, bit1=offline, bit2=compact), gpu_frame, figure_cap, draw_rows_stride]`.
    pub flags: [u32; 4],
    /// `[figure_count, logical_count, ambient_count, draw_rows_count]`.
    pub counts: [u32; 4],
}

const _: () = assert!(size_of::<CrowdUniform>() == 64);

/// Embedded native WGSL sources and linked shader builders for all 4 crowd shaders.
pub mod shaders {
    pub const TIERS: &str = include_str!("../shaders/tiers.wgsl");
    pub const DISTRICT: &str = include_str!("../shaders/district.wgsl");
    pub const SHADOWS: &str = include_str!("../shaders/shadows.wgsl");
    pub const FIGURES: &str = include_str!("../shaders/figures.wgsl");

    pub fn tiers() -> String {
        ::render::plugin::link_shader(TIERS, false)
    }

    pub fn district() -> String {
        ::render::plugin::link_shader(DISTRICT, true)
    }

    pub fn shadows() -> String {
        ::render::plugin::link_shader(SHADOWS, false)
    }

    pub fn figures() -> String {
        ::render::plugin::link_shader(FIGURES, true)
    }

    /// Return all 4 native WGSL shaders in their exact compiled/linked form for static `naga` validation.
    pub fn all_linked_shaders() -> [(&'static str, String); 4] {
        [
            ("tiers.wgsl", tiers()),
            ("district.wgsl", district()),
            ("shadows.wgsl", shadows()),
            ("figures.wgsl", figures()),
        ]
    }
}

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

fn bg_buf(binding: u32, buffer: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: buffer.as_entire_binding(),
    }
}

pub struct CrowdsRenderInstance {
    extent: [u32; 2],
    figure_cap: u32,
    district_row_cap: u32,
    draw_row_stride: u32,
    active: bool,
    contact_shadows: bool,
    figure_count: u32,
    logical_count: u32,
    ambient_count: u32,
    draw_rows_count: u32,
    last_generation: u64,
    passes_encoded: u64,

    // GPU buffers
    uniform: wgpu::Buffer,
    figures_buf: wgpu::Buffer,
    _levels_buf: wgpu::Buffer,
    district_buf: wgpu::Buffer,
    draw_rows_buf: wgpu::Buffer,

    // Pipelines & bind groups
    tiers_pipe: wgpu::ComputePipeline,
    tiers_bg: wgpu::BindGroup,
    district_pipe: wgpu::RenderPipeline,
    district_bg: wgpu::BindGroup,
    shadows_pipe: wgpu::RenderPipeline,
    shadows_bg: wgpu::BindGroup,
    figures_pipe: wgpu::RenderPipeline,
    figures_bg: wgpu::BindGroup,
}

impl CrowdsRenderInstance {
    pub fn new(gpu: &GpuCtx<'_>, project: &Project) -> Result<Self, String> {
        let d = gpu.device;
        let g0 = gpu.frame_bind_group_layout;
        let cfg = CrowdsConfig::from_project(project)
            .ok()
            .flatten()
            .unwrap_or_default();

        let figure_cap = cfg.budgets.max_members.max(64);
        let logical_cap = cfg.budgets.max_logical.max(64);
        let ambient_cap = cfg.budgets.max_ambient;
        let district_row_cap = DISTRICT_HEAD as u32 + logical_cap;
        let draw_row_stride = (logical_cap + ambient_cap).div_ceil(DRAW_LAYERS as u32).max(64);

        let uniform = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pe-crowds.uniform"),
            size: size_of::<CrowdUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let figures_buf = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pe-crowds.figures"),
            size: (1 + figure_cap as u64 * 4) * 16,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let levels_buf = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pe-crowds.levels"),
            size: (figure_cap as u64) * 16,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let district_buf = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pe-crowds.district"),
            size: (district_row_cap as u64) * 16,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let draw_rows_buf = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pe-crowds.draw_rows"),
            size: (draw_row_stride as u64) * 4,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let cs = wgpu::ShaderStages::COMPUTE;
        let vs = wgpu::ShaderStages::VERTEX;
        let vf = wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT;

        // 1. tiers compute pipeline
        let tiers_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-crowds.tiers.bgl"),
            entries: &[
                bgl_uniform(0, cs),
                bgl_storage(1, cs, true),
                bgl_storage(2, cs, false),
            ],
        });
        let tiers_layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pe-crowds.tiers.layout"),
            bind_group_layouts: &[Some(g0), Some(&tiers_bgl)],
            immediate_size: 0,
        });
        let tiers_mod = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pe-crowds.tiers"),
            source: wgpu::ShaderSource::Wgsl(shaders::tiers().into()),
        });
        let tiers_pipe = d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("pe-crowds.tiers"),
            layout: Some(&tiers_layout),
            module: &tiers_mod,
            entry_point: Some("cs_main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let tiers_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-crowds.tiers.bg"),
            layout: &tiers_bgl,
            entries: &[
                bg_buf(0, &uniform),
                bg_buf(1, &figures_buf),
                bg_buf(2, &levels_buf),
            ],
        });

        let opaque_targets = [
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
        ];

        // 2. district render pipeline (Opaque: HDR + motion + Reverse-Z depth write)
        let district_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-crowds.district.bgl"),
            entries: &[
                bgl_uniform(0, vf),
                bgl_storage(1, vs, true),
                bgl_storage(2, vs, true),
            ],
        });
        let district_layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pe-crowds.district.layout"),
            bind_group_layouts: &[Some(g0), Some(&district_bgl)],
            immediate_size: 0,
        });
        let district_mod = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pe-crowds.district"),
            source: wgpu::ShaderSource::Wgsl(shaders::district().into()),
        });
        let district_pipe = d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("pe-crowds.district"),
            layout: Some(&district_layout),
            vertex: wgpu::VertexState {
                module: &district_mod,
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
                module: &district_mod,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &opaque_targets,
            }),
            multiview_mask: None,
            cache: None,
        });
        let district_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-crowds.district.bg"),
            layout: &district_bgl,
            entries: &[
                bg_buf(0, &uniform),
                bg_buf(1, &district_buf),
                bg_buf(2, &draw_rows_buf),
            ],
        });

        // 3. shadows render pipeline (Opaque alpha-blended contact shadows, depth test only)
        let shadows_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-crowds.shadows.bgl"),
            entries: &[bgl_uniform(0, vs), bgl_storage(1, vs, true)],
        });
        let shadows_layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pe-crowds.shadows.layout"),
            bind_group_layouts: &[Some(g0), Some(&shadows_bgl)],
            immediate_size: 0,
        });
        let shadows_mod = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pe-crowds.shadows"),
            source: wgpu::ShaderSource::Wgsl(shaders::shadows().into()),
        });
        let shadows_pipe = d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("pe-crowds.shadows"),
            layout: Some(&shadows_layout),
            vertex: wgpu::VertexState {
                module: &shadows_mod,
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
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::GreaterEqual),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shadows_mod,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[
                    Some(wgpu::ColorTargetState {
                        format: gpu.hdr_format,
                        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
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
        let shadows_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-crowds.shadows.bg"),
            layout: &shadows_bgl,
            entries: &[bg_buf(0, &uniform), bg_buf(1, &figures_buf)],
        });

        // 4. figures render pipeline (Opaque: HDR + motion + Reverse-Z depth write)
        let figures_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-crowds.figures.bgl"),
            entries: &[
                bgl_uniform(0, vf),
                bgl_storage(1, vs, true),
                bgl_storage(2, vs, true),
            ],
        });
        let figures_layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pe-crowds.figures.layout"),
            bind_group_layouts: &[Some(g0), Some(&figures_bgl)],
            immediate_size: 0,
        });
        let figures_mod = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pe-crowds.figures"),
            source: wgpu::ShaderSource::Wgsl(shaders::figures().into()),
        });
        let figures_pipe = d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("pe-crowds.figures"),
            layout: Some(&figures_layout),
            vertex: wgpu::VertexState {
                module: &figures_mod,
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
                module: &figures_mod,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &opaque_targets,
            }),
            multiview_mask: None,
            cache: None,
        });
        let figures_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-crowds.figures.bg"),
            layout: &figures_bgl,
            entries: &[
                bg_buf(0, &uniform),
                bg_buf(1, &figures_buf),
                bg_buf(2, &levels_buf),
            ],
        });

        Ok(Self {
            extent: [gpu.extent[0].max(1), gpu.extent[1].max(1)],
            figure_cap,
            district_row_cap,
            draw_row_stride,
            active: false,
            contact_shadows: cfg.lod.contact_shadows,
            figure_count: 0,
            logical_count: 0,
            ambient_count: 0,
            draw_rows_count: 0,
            last_generation: 0,
            passes_encoded: 0,
            uniform,
            figures_buf,
            _levels_buf: levels_buf,
            district_buf,
            draw_rows_buf,
            tiers_pipe,
            tiers_bg,
            district_pipe,
            district_bg,
            shadows_pipe,
            shadows_bg,
            figures_pipe,
            figures_bg,
        })
    }
}

impl RenderPluginInstance for CrowdsRenderInstance {
    fn id(&self) -> PluginId {
        "crowds"
    }

    fn stages(&self) -> &'static [RenderStage] {
        &[RenderStage::PreCompute, RenderStage::Opaque]
    }

    fn prepare(&mut self, gpu: &GpuCtx<'_>, sim: Option<&dyn PluginState>, frame: &FrameView<'_>) {
        self.extent = [gpu.extent[0].max(1), gpu.extent[1].max(1)];
        let Some(state) = sim.and_then(|s| s.as_any().downcast_ref::<CrowdsState>()) else {
            self.active = false;
            self.figure_count = 0;
            self.logical_count = 0;
            self.ambient_count = 0;
            self.draw_rows_count = 0;
            return;
        };

        self.contact_shadows = state.config.lod.contact_shadows;
        let fig_count = state.figure_count().min(self.figure_cap);
        let logical = state.district.n;
        let ambient = state.district.ambient;
        let draw_rows = (state.gpu_draw_rows.len() as u32).min(self.draw_row_stride);

        self.figure_count = fig_count;
        self.logical_count = logical;
        self.ambient_count = ambient;
        self.draw_rows_count = draw_rows;
        self.active = state.config.active && (fig_count > 0 || logical + ambient > 0);
        if !self.active {
            return;
        }

        if state.gpu_generation != self.last_generation {
            let max_fig_rows = (1 + fig_count as usize * 4).min(state.gpu_figures.len());
            if max_fig_rows > 0 {
                gpu.queue.write_buffer(
                    &self.figures_buf,
                    0,
                    bytemuck::cast_slice(&state.gpu_figures[..max_fig_rows]),
                );
            }
            let max_dist_rows = state
                .gpu_district
                .len()
                .min(self.district_row_cap as usize);
            if max_dist_rows > 0 {
                gpu.queue.write_buffer(
                    &self.district_buf,
                    0,
                    bytemuck::cast_slice(&state.gpu_district[..max_dist_rows]),
                );
            }
            if draw_rows > 0 {
                gpu.queue.write_buffer(
                    &self.draw_rows_buf,
                    0,
                    bytemuck::cast_slice(&state.gpu_draw_rows[..draw_rows as usize]),
                );
            }
            self.last_generation = state.gpu_generation;
        }

        let flag_bits = u32::from(frame.reset || frame.camera_cut)
            | (u32::from(frame.offline) << 1)
            | (u32::from(frame.compact_profile) << 2);
        let u = CrowdUniform {
            clock: [
                frame.time_seconds,
                frame.dt,
                frame.tick as f32,
                frame.alpha.clamp(0.0, 1.0),
            ],
            lod: [
                state.config.lod.enter_distance,
                state.config.lod.compact_enter_distance,
                state.config.lod.hysteresis,
                0.0,
            ],
            flags: [flag_bits, frame.gpu_frame, self.figure_cap, self.draw_row_stride],
            counts: [fig_count, logical, ambient, draw_rows],
        };
        gpu.queue
            .write_buffer(&self.uniform, 0, bytemuck::bytes_of(&u));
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
                if self.figure_count == 0 {
                    return;
                }
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("pe-crowds.tiers"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&self.tiers_pipe);
                pass.set_bind_group(0, ctx.frame_bind_group, &[]);
                pass.set_bind_group(1, &self.tiers_bg, &[]);
                pass.dispatch_workgroups(self.figure_count.div_ceil(64), 1, 1);
                self.passes_encoded += 1;
            }

            RenderStage::Opaque => {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("pe-crowds.opaque"),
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

                if self.draw_rows_count > 0 && (self.logical_count + self.ambient_count) > 0 {
                    pass.set_pipeline(&self.district_pipe);
                    pass.set_bind_group(0, ctx.frame_bind_group, &[]);
                    pass.set_bind_group(1, &self.district_bg, &[]);
                    let instances = self.draw_row_stride * DRAW_LAYERS as u32;
                    pass.draw(0..DISTRICT_VERTICES, 0..instances);
                    self.passes_encoded += 1;
                }

                if self.figure_count > 0 {
                    if self.contact_shadows {
                        pass.set_pipeline(&self.shadows_pipe);
                        pass.set_bind_group(0, ctx.frame_bind_group, &[]);
                        pass.set_bind_group(1, &self.shadows_bg, &[]);
                        pass.draw(0..SHADOW_VERTICES, 0..self.figure_count);
                        self.passes_encoded += 1;
                    }

                    pass.set_pipeline(&self.figures_pipe);
                    pass.set_bind_group(0, ctx.frame_bind_group, &[]);
                    pass.set_bind_group(1, &self.figures_bg, &[]);
                    pass.draw(0..FIGURE_VERTICES, 0..self.figure_count);
                    self.passes_encoded += 1;
                }
            }

            _ => {}
        }
    }

    fn resize(&mut self, _gpu: &GpuCtx<'_>, extent: [u32; 2]) {
        self.extent = [extent[0].max(1), extent[1].max(1)];
    }

    fn report(&self) -> Value {
        json!({
            "plugin": "crowds",
            "active": self.active,
            "extent": self.extent,
            "figureCapacity": self.figure_cap,
            "figures": self.figure_count,
            "logical": self.logical_count,
            "ambient": self.ambient_count,
            "drawRows": self.draw_rows_count,
            "contactShadows": self.contact_shadows,
            "passesEncoded": self.passes_encoded,
        })
    }
}

impl RenderPlugin for CrowdsPlugin {
    fn id(&self) -> PluginId {
        "crowds"
    }

    fn stages(&self) -> &'static [RenderStage] {
        &[RenderStage::PreCompute, RenderStage::Opaque]
    }

    fn is_active(&self, project: &Project) -> bool {
        CrowdsConfig::is_project_active(project)
    }

    fn create(
        &self,
        gpu: &GpuCtx<'_>,
        project: &Project,
    ) -> Result<Box<dyn RenderPluginInstance>, String> {
        Ok(Box::new(CrowdsRenderInstance::new(gpu, project)?))
    }
}
