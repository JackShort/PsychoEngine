//! Native WebGPU render plugin (`DestructionPlugin: RenderPlugin` + `DestructionRenderInstance`).
//!
//! Executes the 3-pass cosmetic debris pipeline (`fragmentPose` compute, `fragmentShade`
//! ground contact shadow decals, `fragmentDraw` opaque 3D faceted shards) against
//! PsychoEngine's core `@group(0)` frame, 5-cascade shadows, cloud shadows, sky IBL,
//! and clustered local lighting.
//!
//! Storage buffers grow dynamically with active debris packet count, bounded only by
//! WebGPU hardware limits (`device.limits().max_storage_buffer_binding_size` and
//! `max_compute_workgroups_per_dimension`).
//!
//! Dormant scenes (no `destruction` config and no `destruction.*` entity components)
//! never instantiate this plugin (0 B GPU).

use crate::schema::DestructionConfig;
use crate::sim::DestructionState;
use crate::{CHIPS_PER_PACKET, DEFAULT_DEBRIS_PACKETS, DestructionPlugin};
use bytemuck::{Pod, Zeroable};
use render::plugin::{
    FrameView, GpuCtx, RenderPassCtx, RenderPlugin, RenderPluginInstance, RenderStage,
};
use serde_json::{Value, json};
use std::mem::size_of;
use std::num::NonZeroU64;
use wgpu::util::DeviceExt;
use world::Project;
use world::plugin::{PluginId, PluginState};

const EMITTER_BYTES_PER_PACKET: u64 = 128; // 8 * vec4f
const PIECES_BYTES_PER_PACKET: u64 = (CHIPS_PER_PACKET as u64) * 80; // 32 * 5 * vec4f = 2,560 B
const LIST_BYTES_PER_PACKET: u64 = (CHIPS_PER_PACKET as u64) * 4; // 32 * u32
/// Bytes in front of the list of chips: the arguments of both draws.
const LIST_START: u64 = 64;
/// Where the arguments of the shades start.
const SHADES: u64 = 20;

/// The faces of a chip over twelve vertices. A face owns the vertex it starts
/// with, since the normal is flat and comes from there, and borrows the corners
/// it shares with others.
pub const CHIP_INDICES: [u16; 36] = [
    0, 5, 6, 1, 0, 6, 2, 4, 7, 3, 7, 4, 4, 5, 0, 5, 4, 2, 6, 5, 2, 7, 6, 2, 8, 7, 1, 9, 7, 3, 10,
    1, 3, 11, 0, 3,
];
/// What the arguments of both draws are before any chip is listed.
const NO_CHIPS: [u32; 16] = [CHIP_INDICES.len() as u32, 0, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];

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

fn hardware_max_packets(device: &wgpu::Device) -> usize {
    let limits = device.limits();
    let max_binding = limits.max_storage_buffer_binding_size as u64;
    let max_buf = limits.max_buffer_size;
    let max_bytes = max_binding.min(max_buf);
    let by_pieces = (max_bytes / PIECES_BYTES_PER_PACKET) as usize;
    let by_workgroups = limits.max_compute_workgroups_per_dimension as usize;
    by_pieces.min(by_workgroups).max(1)
}

fn bgl_uniform(
    binding: u32,
    visibility: wgpu::ShaderStages,
    min_size: u64,
) -> wgpu::BindGroupLayoutEntry {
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

fn create_packet_buffers(
    device: &wgpu::Device,
    packet_capacity: usize,
) -> (wgpu::Buffer, wgpu::Buffer, wgpu::Buffer) {
    let cap = packet_capacity.max(1) as u64;
    let emitters = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("pe-destruction.emitters"),
        size: cap * EMITTER_BYTES_PER_PACKET,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let pieces = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("pe-destruction.pieces"),
        size: cap * PIECES_BYTES_PER_PACKET,
        usage: wgpu::BufferUsages::STORAGE,
        mapped_at_creation: false,
    });
    let alive = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("pe-destruction.alive"),
        size: LIST_START + cap * LIST_BYTES_PER_PACKET,
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::INDIRECT
            | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    (emitters, pieces, alive)
}

/// Live GPU instance for `pe-destruction` cosmetic debris rendering.
pub struct DestructionRenderInstance {
    uniform: wgpu::Buffer,
    emitters: wgpu::Buffer,
    pieces: wgpu::Buffer,
    alive: wgpu::Buffer,
    nothing: wgpu::Buffer,
    indices: wgpu::Buffer,

    packet_capacity: usize,
    max_hardware_packets: usize,

    pose_pipe: wgpu::ComputePipeline,
    pose_bgl: wgpu::BindGroupLayout,
    pose_bg: wgpu::BindGroup,

    shade_pipe: wgpu::RenderPipeline,
    shade_bgl: wgpu::BindGroupLayout,

    draw_pipe: wgpu::RenderPipeline,
    draw_bgl: wgpu::BindGroupLayout,
    draw_bg: wgpu::BindGroup,

    extent: [u32; 2],
    active_packets: u32,
    last_tick: u32,
    passes_encoded: u64,
}

impl DestructionRenderInstance {
    pub fn new(gpu: &GpuCtx<'_>) -> Self {
        let d = gpu.device;
        let max_hardware_packets = hardware_max_packets(d);
        let packet_capacity = DEFAULT_DEBRIS_PACKETS.min(max_hardware_packets).max(1);

        let uniform = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pe-destruction.uniform"),
            size: size_of::<DestructionUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let (emitters, pieces, alive) = create_packet_buffers(d, packet_capacity);
        let nothing = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("pe-destruction.nothing"),
            contents: bytemuck::cast_slice(&NO_CHIPS),
            usage: wgpu::BufferUsages::COPY_SRC,
        });
        let indices = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("pe-destruction.indices"),
            contents: bytemuck::cast_slice(&CHIP_INDICES),
            usage: wgpu::BufferUsages::INDEX,
        });

        // 1. fragmentPose compute pipeline
        let pose_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-destruction.pose.bgl"),
            entries: &[
                bgl_uniform(
                    0,
                    wgpu::ShaderStages::COMPUTE,
                    size_of::<DestructionUniform>() as u64,
                ),
                bgl_storage(1, wgpu::ShaderStages::COMPUTE, true),
                bgl_storage(2, wgpu::ShaderStages::COMPUTE, false),
                bgl_storage(3, wgpu::ShaderStages::COMPUTE, false),
            ],
        });
        let pose_bg = Self::build_pose_bg(d, &pose_bgl, &uniform, &emitters, &pieces, &alive);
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
                bgl_storage(3, wgpu::ShaderStages::VERTEX, true),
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
                bgl_storage(2, wgpu::ShaderStages::VERTEX, true),
            ],
        });
        let draw_bg = Self::build_draw_bg(d, &draw_bgl, &emitters, &pieces, &alive);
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
            alive,
            nothing,
            indices,
            packet_capacity,
            max_hardware_packets,
            pose_pipe,
            pose_bgl,
            pose_bg,
            shade_pipe,
            shade_bgl,
            draw_pipe,
            draw_bgl,
            draw_bg,
            extent: gpu.extent,
            active_packets: 0,
            last_tick: 0,
            passes_encoded: 0,
        }
    }

    fn build_pose_bg(
        d: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        uniform: &wgpu::Buffer,
        emitters: &wgpu::Buffer,
        pieces: &wgpu::Buffer,
        alive: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-destruction.pose.bg"),
            layout,
            entries: &[
                bg_buf(0, uniform),
                bg_buf(1, emitters),
                bg_buf(2, pieces),
                bg_buf(3, alive),
            ],
        })
    }

    fn build_draw_bg(
        d: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        emitters: &wgpu::Buffer,
        pieces: &wgpu::Buffer,
        alive: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-destruction.draw.bg"),
            layout,
            entries: &[bg_buf(0, emitters), bg_buf(1, pieces), bg_buf(2, alive)],
        })
    }

    fn ensure_capacity(&mut self, device: &wgpu::Device, needed_packets: usize) {
        if needed_packets <= self.packet_capacity {
            return;
        }
        let target = needed_packets
            .next_power_of_two()
            .min(self.max_hardware_packets)
            .max(needed_packets.min(self.max_hardware_packets));
        if target <= self.packet_capacity {
            return;
        }
        let (emitters, pieces, alive) = create_packet_buffers(device, target);
        self.emitters = emitters;
        self.pieces = pieces;
        self.alive = alive;
        self.packet_capacity = target;
        self.pose_bg = Self::build_pose_bg(
            device,
            &self.pose_bgl,
            &self.uniform,
            &self.emitters,
            &self.pieces,
            &self.alive,
        );
        self.draw_bg = Self::build_draw_bg(device, &self.draw_bgl, &self.emitters, &self.pieces, &self.alive);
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
            let n = packets.len().min(self.max_hardware_packets);
            self.ensure_capacity(gpu.device, n);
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
        gpu.queue
            .write_buffer(&self.uniform, 0, bytemuck::bytes_of(&u));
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
        match stage {
            RenderStage::PreCompute => {
                // Every view lists the chips it sees.
                encoder.copy_buffer_to_buffer(&self.nothing, 0, &self.alive, 0, LIST_START);
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("pe-destruction.fragmentPose"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&self.pose_pipe);
                pass.set_bind_group(0, ctx.frame_bind_group, &[]);
                pass.set_bind_group(1, &self.pose_bg, &[]);
                pass.dispatch_workgroups(self.active_packets, 1, 1);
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
                        bg_buf(3, &self.alive),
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
                    pass.draw_indirect(&self.alive, SHADES);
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
                    pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint16);
                    pass.draw_indexed_indirect(&self.alive, 0);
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
            "packetCapacity": self.packet_capacity,
            "maxPackets": self.max_hardware_packets,
            "maxChips": self.max_hardware_packets.saturating_mul(CHIPS_PER_PACKET),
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
