//! Native WebGPU render plugin (`DestructionPlugin: RenderPlugin` + `DestructionRenderInstance`).
//!
//! Executes the 3-pass cosmetic debris pipeline (`fragmentPose` compute, `fragmentShade`
//! ground contact shadow decals, `fragmentDraw` opaque 3D faceted shards) against
//! PsychoEngine's core `@group(0)` frame, 5-cascade shadows, cloud shadows, sky IBL,
//! and clustered local lighting.
//!
//! Dormant scenes (no `destruction` config and no `destruction.*` entity components)
//! never instantiate this plugin (0 B GPU).

use crate::schema::DestructionConfig;
use crate::sim::DestructionState;
use crate::{DestructionPlugin, MAX_DEBRIS_CHIPS, MAX_DEBRIS_PACKETS};
use bytemuck::{Pod, Zeroable};
use render::plugin::{
    FrameView, GpuCtx, RenderPassCtx, RenderPlugin, RenderPluginInstance, RenderStage,
};
use serde_json::{Value, json};
use std::mem::size_of;
use std::num::NonZeroU64;
use world::Project;
use world::plugin::{PluginId, PluginState};

const EMITTERS_BYTES: u64 = (MAX_DEBRIS_PACKETS as u64) * 128; // 8,192 B (512 * vec4f)
const PIECES_BYTES: u64 = (MAX_DEBRIS_CHIPS as u64) * 80; // 163,840 B (10,240 * vec4f)
const SUMMARY_BYTES: u64 = (MAX_DEBRIS_PACKETS as u64) * 32; // 2,048 B (128 * vec4u)

/// 32-byte uniform matching `DestructionUniform` in `shaders/fragmentPose.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct DestructionUniform {
    pub ids: [u32; 4],
    pub clock: [f32; 4],
}

const _: () = assert!(size_of::<DestructionUniform>() == 32);

/// Embedded native WGSL sources and linked shader builders for all 3 destruction passes.
pub mod shaders {
    pub const SHAPES: &str = include_str!("../shaders/shapes.wgsl");
    pub const FRAGMENT_POSE: &str = include_str!("../shaders/fragmentPose.wgsl");
    pub const FRAGMENT_SHADE: &str = include_str!("../shaders/fragmentShade.wgsl");
    pub const FRAGMENT_DRAW: &str = include_str!("../shaders/fragmentDraw.wgsl");

    fn with_shapes(src: &str) -> String {
        let mut out = String::with_capacity(SHAPES.len() + src.len() + 2);
        out.push_str(SHAPES);
        out.push('\n');
        out.push_str(src);
        out
    }

    pub fn fragment_pose() -> String {
        ::render::link_shader(&with_shapes(FRAGMENT_POSE), false)
    }

    pub fn fragment_shade() -> String {
        ::render::link_shader(&with_shapes(FRAGMENT_SHADE), true)
    }

    pub fn fragment_draw() -> String {
        ::render::link_shader(&with_shapes(FRAGMENT_DRAW), true)
    }

    /// Return all 3 native pass shaders in their exact compiled/linked WGSL form for static validation.
    pub fn all_linked_shaders() -> [(&'static str, String); 3] {
        [
            ("fragmentPose.wgsl", fragment_pose()),
            ("fragmentShade.wgsl", fragment_shade()),
            ("fragmentDraw.wgsl", fragment_draw()),
        ]
    }
}

fn bgl_uniform(binding: u32, visibility: wgpu::ShaderStages, min_size: u64) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: NonZeroU64::new(min_size),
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

fn bgl_depth_2d(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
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

/// Live GPU instance for `pe-destruction` cosmetic debris rendering.
pub struct DestructionRenderInstance {
    uniform: wgpu::Buffer,
    emitters: wgpu::Buffer,
    pieces: wgpu::Buffer,
    _summary: wgpu::Buffer,

    pose_pipe: wgpu::ComputePipeline,
    pose_bg: wgpu::BindGroup,

    shade_pipe: wgpu::RenderPipeline,
    shade_bgl: wgpu::BindGroupLayout,

    draw_pipe: wgpu::RenderPipeline,
    draw_bg: wgpu::BindGroup,

    extent: [u32; 2],
    active_packets: u32,
    last_tick: u32,
    passes_encoded: u64,
}

impl DestructionRenderInstance {
    pub fn new(gpu: &GpuCtx<'_>) -> Self {
        let d = gpu.device;
        let uniform = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pe-destruction.uniform"),
            size: size_of::<DestructionUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let emitters = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pe-destruction.emitters"),
            size: EMITTERS_BYTES,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let pieces = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pe-destruction.pieces"),
            size: PIECES_BYTES,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let summary = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pe-destruction.summary"),
            size: SUMMARY_BYTES,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });

        // 1. fragmentPose compute pipeline
        let pose_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-destruction.pose.bgl"),
            entries: &[
                bgl_uniform(0, wgpu::ShaderStages::COMPUTE, size_of::<DestructionUniform>() as u64),
                bgl_storage(1, wgpu::ShaderStages::COMPUTE, true),
                bgl_storage(2, wgpu::ShaderStages::COMPUTE, false),
                bgl_storage(3, wgpu::ShaderStages::COMPUTE, false),
            ],
        });
        let pose_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-destruction.pose.bg"),
            layout: &pose_bgl,
            entries: &[
                bg_buf(0, &uniform),
                bg_buf(1, &emitters),
                bg_buf(2, &pieces),
                bg_buf(3, &summary),
            ],
        });
        let pose_layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pe-destruction.pose.layout"),
            bind_group_layouts: &[Some(gpu.frame_bind_group_layout), Some(&pose_bgl)],
            immediate_size: 0,
        });
        let pose_src = shaders::fragment_pose();
        let pose_mod = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pe-destruction.fragmentPose"),
            source: wgpu::ShaderSource::Wgsl(pose_src.into()),
        });
        let pose_pipe = d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("pe-destruction.fragmentPose"),
            layout: Some(&pose_layout),
            module: &pose_mod,
            entry_point: Some("cs_main"),
            compilation_options: Default::default(),
            cache: None,
        });

        // 2. fragmentShade contact shadow decal pipeline (alpha blend, depth none, samples sceneZ)
        let shade_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-destruction.shade.bgl"),
            entries: &[
                bgl_storage(0, wgpu::ShaderStages::VERTEX, true),
                bgl_storage(1, wgpu::ShaderStages::VERTEX, true),
                bgl_depth_2d(2, wgpu::ShaderStages::FRAGMENT),
            ],
        });
        let shade_layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pe-destruction.shade.layout"),
            bind_group_layouts: &[Some(gpu.frame_bind_group_layout), Some(&shade_bgl)],
            immediate_size: 0,
        });
        let shade_src = shaders::fragment_shade();
        let shade_mod = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pe-destruction.fragmentShade"),
            source: wgpu::ShaderSource::Wgsl(shade_src.into()),
        });
        let shade_pipe = d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("pe-destruction.fragmentShade"),
            layout: Some(&shade_layout),
            vertex: wgpu::VertexState {
                module: &shade_mod,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shade_mod,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[
                    Some(wgpu::ColorTargetState {
                        format: gpu.hdr_format,
                        blend: Some(wgpu::BlendState {
                            color: wgpu::BlendComponent {
                                src_factor: wgpu::BlendFactor::SrcAlpha,
                                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                                operation: wgpu::BlendOperation::Add,
                            },
                            alpha: wgpu::BlendComponent {
                                src_factor: wgpu::BlendFactor::Zero,
                                dst_factor: wgpu::BlendFactor::One,
                                operation: wgpu::BlendOperation::Add,
                            },
                        }),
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

        // 3. fragmentDraw opaque 3D shard pipeline (Reverse-Z depth write, HDR color + motion)
        let draw_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-destruction.draw.bgl"),
            entries: &[
                bgl_storage(0, wgpu::ShaderStages::VERTEX, true),
                bgl_storage(1, wgpu::ShaderStages::VERTEX, true),
            ],
        });
        let draw_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-destruction.draw.bg"),
            layout: &draw_bgl,
            entries: &[bg_buf(0, &emitters), bg_buf(1, &pieces)],
        });
        let draw_layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pe-destruction.draw.layout"),
            bind_group_layouts: &[Some(gpu.frame_bind_group_layout), Some(&draw_bgl)],
            immediate_size: 0,
        });
        let draw_src = shaders::fragment_draw();
        let draw_mod = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pe-destruction.fragmentDraw"),
            source: wgpu::ShaderSource::Wgsl(draw_src.into()),
        });
        let draw_pipe = d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("pe-destruction.fragmentDraw"),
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

        Self {
            uniform,
            emitters,
            pieces,
            _summary: summary,
            pose_pipe,
            pose_bg,
            shade_pipe,
            shade_bgl,
            draw_pipe,
            draw_bg,
            extent: gpu.extent,
            active_packets: 0,
            last_tick: 0,
            passes_encoded: 0,
        }
    }
}

impl RenderPluginInstance for DestructionRenderInstance {
    fn id(&self) -> PluginId {
        "destruction"
    }

    fn stages(&self) -> &'static [RenderStage] {
        &[RenderStage::PreCompute, RenderStage::Opaque]
    }

    fn prepare(&mut self, gpu: &GpuCtx<'_>, sim: Option<&dyn PluginState>, frame: &FrameView<'_>) {
        let mut count = 0u32;
        if let Some(state) = sim.and_then(|s| s.as_any().downcast_ref::<DestructionState>()) {
            let packets = &state.debris_packets;
            let n = packets.len().min(MAX_DEBRIS_PACKETS);
            count = n as u32;
            if n > 0 {
                gpu.queue
                    .write_buffer(&self.emitters, 0, bytemuck::cast_slice(&packets[..n]));
            }
            self.last_tick = state.tick.max(frame.tick);
        } else {
            self.last_tick = frame.tick;
        }
        self.active_packets = count;
        let u = DestructionUniform {
            ids: [self.last_tick, count, u32::from(frame.compact_profile), 0],
            clock: [frame.time_seconds, frame.dt, frame.sun_strength, frame.alpha],
        };
        gpu.queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&u));
    }

    fn encode(
        &mut self,
        stage: RenderStage,
        encoder: &mut wgpu::CommandEncoder,
        ctx: &RenderPassCtx<'_>,
    ) {
        if self.active_packets == 0 {
            return;
        }
        let instances = (self.active_packets * 32).min(MAX_DEBRIS_CHIPS as u32);
        match stage {
            RenderStage::PreCompute => {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("pe-destruction.fragmentPose"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&self.pose_pipe);
                pass.set_bind_group(0, ctx.frame_bind_group, &[]);
                pass.set_bind_group(1, &self.pose_bg, &[]);
                pass.dispatch_workgroups(self.active_packets.min(MAX_DEBRIS_PACKETS as u32), 1, 1);
                self.passes_encoded += 1;
            }
            RenderStage::Opaque => {
                // 1. Contact shadow decals (reads sceneZ, alpha blends into HDR color).
                let shade_bg = ctx.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("pe-destruction.shade.bg"),
                    layout: &self.shade_bgl,
                    entries: &[
                        bg_buf(0, &self.emitters),
                        bg_buf(1, &self.pieces),
                        bg_tex(2, ctx.depth_view),
                    ],
                });
                {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("pe-destruction.fragmentShade"),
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
                    pass.set_pipeline(&self.shade_pipe);
                    pass.set_bind_group(0, ctx.frame_bind_group, &[]);
                    pass.set_bind_group(1, &shade_bg, &[]);
                    pass.draw(0..6, 0..instances);
                }

                // 2. Opaque 3D faceted debris shards (Reverse-Z depth write + HDR color + motion).
                {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("pe-destruction.fragmentDraw"),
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
                    pass.draw(0..36, 0..instances);
                }
                self.passes_encoded += 2;
            }
            _ => {}
        }
    }

    fn resize(&mut self, _gpu: &GpuCtx<'_>, extent: [u32; 2]) {
        self.extent = extent;
    }

    fn report(&self) -> Value {
        json!({
            "plugin": "destruction",
            "extent": self.extent,
            "activePackets": self.active_packets,
            "maxPackets": MAX_DEBRIS_PACKETS,
            "maxChips": MAX_DEBRIS_CHIPS,
            "lastTick": self.last_tick,
            "passesEncoded": self.passes_encoded,
        })
    }
}

impl RenderPlugin for DestructionPlugin {
    fn id(&self) -> PluginId {
        "destruction"
    }

    fn stages(&self) -> &'static [RenderStage] {
        &[RenderStage::PreCompute, RenderStage::Opaque]
    }

    fn is_active(&self, project: &Project) -> bool {
        DestructionConfig::is_project_active(project)
    }

    fn create(
        &self,
        gpu: &GpuCtx<'_>,
        _project: &Project,
    ) -> Result<Box<dyn RenderPluginInstance>, String> {
        Ok(Box::new(DestructionRenderInstance::new(gpu)))
    }
}
