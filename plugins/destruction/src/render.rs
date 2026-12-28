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
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::mem::size_of;
use std::num::NonZeroU64;
use std::sync::{Arc, Weak};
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
    pub const SHAPES: &str = world::wgsl!("../shaders/shapes.wgsl");
    pub const FRAGMENT_POSE: &str = world::wgsl!("../shaders/fragmentPose.wgsl");
    pub const FRAGMENT_SHADE: &str = world::wgsl!("../shaders/fragmentShade.wgsl");
    pub const FRAGMENT_DRAW: &str = world::wgsl!("../shaders/fragmentDraw.wgsl");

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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct ProgramKey {
    device: u64,
    frame_bgl: u64,
    hdr_format: wgpu::TextureFormat,
    depth_format: wgpu::TextureFormat,
}

impl ProgramKey {
    fn from_gpu(gpu: &GpuCtx<'_>) -> Self {
        Self {
            device: handle_key(gpu.device),
            frame_bgl: handle_key(gpu.frame_bind_group_layout),
            hdr_format: gpu.hdr_format,
            depth_format: gpu.depth_format,
        }
    }
}

fn handle_key<T: Hash>(handle: &T) -> u64 {
    let mut h = DefaultHasher::new();
    handle.hash(&mut h);
    h.finish()
}

#[cfg(test)]
fn debris_compile_counts(
    f: impl FnOnce(&mut std::collections::HashMap<ProgramKey, usize>) -> usize,
) -> usize {
    static COUNTS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<ProgramKey, usize>>,
    > = std::sync::OnceLock::new();
    let mut map = COUNTS.get_or_init(Default::default).lock().unwrap();
    f(&mut map)
}

/// Number of cold `DebrisPrograms` compilations performed for `gpu`'s device/layout key (test hook).
#[cfg(test)]
pub fn debris_program_compile_count_for(gpu: &GpuCtx<'_>) -> usize {
    let key = ProgramKey::from_gpu(gpu);
    debris_compile_counts(|map| map.get(&key).copied().unwrap_or(0))
}

/// Compiled GPU pipelines and bind group layouts for the 3 cosmetic debris passes
/// (`fragmentPose`, `fragmentShade`, `fragmentDraw`).
///
/// Independent of packet storage capacity, render target extent, or active depth
/// attachment, so programs can be precompiled once at scene open and shared across
/// level transitions and relocations without retaining GPU handles past drop.
pub struct DebrisPrograms {
    pose_pipe: wgpu::ComputePipeline,
    pose_bgl: wgpu::BindGroupLayout,
    shade_pipe: wgpu::RenderPipeline,
    shade_bgl: wgpu::BindGroupLayout,
    draw_pipe: wgpu::RenderPipeline,
    draw_bgl: wgpu::BindGroupLayout,
}

impl DebrisPrograms {
    /// Precompile or reuse live destruction debris pipelines for `gpu` without
    /// allocating any packet storage buffers.
    pub fn precompile(gpu: &GpuCtx<'_>) -> Arc<Self> {
        let key = ProgramKey::from_gpu(gpu);
        if let Some(cached) = Self::lookup_cached(key) {
            return cached;
        }
        let built = Arc::new(Self::compile_uncached(
            key,
            gpu.device,
            gpu.frame_bind_group_layout,
            gpu.hdr_format,
            gpu.depth_format,
        ));
        Self::store_cached(key, &built);
        built
    }

    fn with_cache<R>(f: impl FnOnce(&mut Vec<(ProgramKey, Weak<DebrisPrograms>)>) -> R) -> R {
        #[cfg(not(target_arch = "wasm32"))]
        {
            static CACHE: std::sync::OnceLock<
                std::sync::Mutex<Vec<(ProgramKey, Weak<DebrisPrograms>)>>,
            > = std::sync::OnceLock::new();
            let mut cache = CACHE.get_or_init(Default::default).lock().unwrap();
            f(&mut cache)
        }
        #[cfg(target_arch = "wasm32")]
        {
            thread_local! {
                static CACHE: std::cell::RefCell<Vec<(ProgramKey, Weak<DebrisPrograms>)>> =
                    const { std::cell::RefCell::new(Vec::new()) };
            }
            CACHE.with(|cell| f(&mut cell.borrow_mut()))
        }
    }

    fn lookup_cached(key: ProgramKey) -> Option<Arc<Self>> {
        Self::with_cache(|cache| {
            cache.retain(|(_, w)| w.strong_count() > 0);
            cache
                .iter()
                .find_map(|(k, w)| (*k == key).then(|| w.upgrade()).flatten())
        })
    }

    fn store_cached(key: ProgramKey, programs: &Arc<Self>) {
        Self::with_cache(|cache| {
            cache.retain(|(k, w)| *k != key && w.strong_count() > 0);
            cache.push((key, Arc::downgrade(programs)));
        })
    }

    fn compile_uncached(
        #[cfg_attr(not(test), allow(unused_variables))] key: ProgramKey,
        d: &wgpu::Device,
        frame_bgl: &wgpu::BindGroupLayout,
        hdr_format: wgpu::TextureFormat,
        depth_format: wgpu::TextureFormat,
    ) -> Self {
        #[cfg(test)]
        debris_compile_counts(|map| {
            let entry = map.entry(key).or_insert(0);
            *entry += 1;
            *entry
        });

        let pose_src = shaders::fragment_pose();
        let shade_src = shaders::fragment_shade();
        let draw_src = shaders::fragment_draw();
        let build = || {
            Self::build(
                d,
                frame_bgl,
                hdr_format,
                depth_format,
                &pose_src,
                &shade_src,
                &draw_src,
            )
        };
        #[cfg(not(target_arch = "wasm32"))]
        return ::render::pipeline_batch::together(d, build);
        #[cfg(target_arch = "wasm32")]
        build()
    }

    fn build(
        d: &wgpu::Device,
        frame_bgl: &wgpu::BindGroupLayout,
        hdr_format: wgpu::TextureFormat,
        depth_format: wgpu::TextureFormat,
        pose_src: &str,
        shade_src: &str,
        draw_src: &str,
    ) -> Self {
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
        let pose_layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pe-destruction.pose.layout"),
            bind_group_layouts: &[Some(frame_bgl), Some(&pose_bgl)],
            immediate_size: 0,
        });
        let pose_mod = ::render::gpu::module(d, "pe-destruction.fragmentPose", pose_src.to_owned());
        let pose_pipe = ::render::gpu::compute(
            d,
            &pose_mod,
            "pe-destruction.fragmentPose".into(),
            move |d, m| {
                d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some("pe-destruction.fragmentPose"),
                    layout: Some(&pose_layout),
                    module: m,
                    entry_point: Some("cs_main"),
                    compilation_options: Default::default(),
                    cache: None,
                })
            },
        );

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
            bind_group_layouts: &[Some(frame_bgl), Some(&shade_bgl)],
            immediate_size: 0,
        });
        let shade_mod =
            ::render::gpu::module(d, "pe-destruction.fragmentShade", shade_src.to_owned());
        let shade_pipe = ::render::gpu::render(
            d,
            &shade_mod,
            format!("pe-destruction.fragmentShade.{hdr_format:?}"),
            move |d, m| {
                d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("pe-destruction.fragmentShade"),
                    layout: Some(&shade_layout),
                    vertex: wgpu::VertexState {
                        module: m,
                        entry_point: Some("vs_main"),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    primitive: Default::default(),
                    depth_stencil: None,
                    multisample: Default::default(),
                    fragment: Some(wgpu::FragmentState {
                        module: m,
                        entry_point: Some("fs_main"),
                        compilation_options: Default::default(),
                        targets: &[
                            Some(wgpu::ColorTargetState {
                                format: hdr_format,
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
                                format: hdr_format,
                                blend: None,
                                write_mask: wgpu::ColorWrites::empty(),
                            }),
                        ],
                    }),
                    multiview_mask: None,
                    cache: None,
                })
            },
        );

        // 3. fragmentDraw opaque 3D shard pipeline (Reverse-Z depth write, HDR color + motion)
        let draw_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-destruction.draw.bgl"),
            entries: &[
                bgl_storage(0, wgpu::ShaderStages::VERTEX, true),
                bgl_storage(1, wgpu::ShaderStages::VERTEX, true),
                bgl_storage(2, wgpu::ShaderStages::VERTEX, true),
            ],
        });
        let draw_layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pe-destruction.draw.layout"),
            bind_group_layouts: &[Some(frame_bgl), Some(&draw_bgl)],
            immediate_size: 0,
        });
        let draw_mod = ::render::gpu::module(d, "pe-destruction.fragmentDraw", draw_src.to_owned());
        let draw_pipe = ::render::gpu::render(
            d,
            &draw_mod,
            format!("pe-destruction.fragmentDraw.{hdr_format:?}.{depth_format:?}"),
            move |d, m| {
                d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("pe-destruction.fragmentDraw"),
                    layout: Some(&draw_layout),
                    vertex: wgpu::VertexState {
                        module: m,
                        entry_point: Some("vs_main"),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    primitive: Default::default(),
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: depth_format,
                        depth_write_enabled: Some(true),
                        depth_compare: Some(wgpu::CompareFunction::GreaterEqual),
                        stencil: Default::default(),
                        bias: Default::default(),
                    }),
                    multisample: Default::default(),
                    fragment: Some(wgpu::FragmentState {
                        module: m,
                        entry_point: Some("fs_main"),
                        compilation_options: Default::default(),
                        targets: &[
                            Some(wgpu::ColorTargetState {
                                format: hdr_format,
                                blend: None,
                                write_mask: wgpu::ColorWrites::ALL,
                            }),
                            Some(wgpu::ColorTargetState {
                                format: hdr_format,
                                blend: None,
                                write_mask: wgpu::ColorWrites::ALL,
                            }),
                        ],
                    }),
                    multiview_mask: None,
                    cache: None,
                })
            },
        );

        Self {
            pose_pipe,
            pose_bgl,
            shade_pipe,
            shade_bgl,
            draw_pipe,
            draw_bgl,
        }
    }
}

struct DebrisStorage {
    uniform: wgpu::Buffer,
    emitters: wgpu::Buffer,
    pieces: wgpu::Buffer,
    alive: wgpu::Buffer,
    nothing: wgpu::Buffer,
    indices: wgpu::Buffer,
    packet_capacity: usize,
    pose_bg: wgpu::BindGroup,
    draw_bg: wgpu::BindGroup,
}

impl DebrisStorage {
    fn new(d: &wgpu::Device, programs: &DebrisPrograms, packet_capacity: usize) -> Self {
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
        let pose_bg = DestructionRenderInstance::build_pose_bg(
            d,
            &programs.pose_bgl,
            &uniform,
            &emitters,
            &pieces,
            &alive,
        );
        let draw_bg = DestructionRenderInstance::build_draw_bg(
            d,
            &programs.draw_bgl,
            &emitters,
            &pieces,
            &alive,
        );
        Self {
            uniform,
            emitters,
            pieces,
            alive,
            nothing,
            indices,
            packet_capacity,
            pose_bg,
            draw_bg,
        }
    }

    fn ensure_capacity(
        &mut self,
        device: &wgpu::Device,
        programs: &DebrisPrograms,
        needed_packets: usize,
        max_hardware_packets: usize,
    ) {
        if needed_packets <= self.packet_capacity {
            return;
        }
        let target = needed_packets
            .next_power_of_two()
            .min(max_hardware_packets)
            .max(needed_packets.min(max_hardware_packets));
        if target <= self.packet_capacity {
            return;
        }
        let (emitters, pieces, alive) = create_packet_buffers(device, target);
        self.emitters = emitters;
        self.pieces = pieces;
        self.alive = alive;
        self.packet_capacity = target;
        self.pose_bg = DestructionRenderInstance::build_pose_bg(
            device,
            &programs.pose_bgl,
            &self.uniform,
            &self.emitters,
            &self.pieces,
            &self.alive,
        );
        self.draw_bg = DestructionRenderInstance::build_draw_bg(
            device,
            &programs.draw_bgl,
            &self.emitters,
            &self.pieces,
            &self.alive,
        );
    }
}

/// Live GPU instance for `pe-destruction` cosmetic debris rendering.
///
/// Pipelines are precompiled on open via [`DebrisPrograms::precompile`], while
/// packet storage buffers allocate only on the first active fracture packet so
/// intact scenes hold zero debris storage memory and incur zero mid-flight
/// shader compilation on first fracture.
pub struct DestructionRenderInstance {
    programs: Arc<DebrisPrograms>,
    storage: Option<DebrisStorage>,
    max_hardware_packets: usize,
    extent: [u32; 2],
    active_packets: u32,
    last_tick: u32,
    passes_encoded: u64,
}

impl DestructionRenderInstance {
    pub fn new(gpu: &GpuCtx<'_>) -> Self {
        let programs = DebrisPrograms::precompile(gpu);
        Self::from_programs(programs, gpu)
    }

    pub fn from_programs(programs: Arc<DebrisPrograms>, gpu: &GpuCtx<'_>) -> Self {
        let max_hardware_packets = hardware_max_packets(gpu.device);
        Self {
            programs,
            storage: None,
            max_hardware_packets,
            extent: gpu.extent,
            active_packets: 0,
            last_tick: 0,
            passes_encoded: 0,
        }
    }

    /// Returns whether packet storage buffers have been allocated on the GPU.
    pub fn has_storage(&self) -> bool {
        self.storage.is_some()
    }

    #[cfg(test)]
    pub fn programs(&self) -> &Arc<DebrisPrograms> {
        &self.programs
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

    fn ensure_storage(&mut self, device: &wgpu::Device, needed_packets: usize) -> &mut DebrisStorage {
        let initial_cap = DEFAULT_DEBRIS_PACKETS
            .max(needed_packets)
            .min(self.max_hardware_packets)
            .max(1);
        let programs = &self.programs;
        let max_hw = self.max_hardware_packets;
        let storage = self
            .storage
            .get_or_insert_with(|| DebrisStorage::new(device, programs, initial_cap));
        storage.ensure_capacity(device, programs, needed_packets, max_hw);
        storage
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
            count = n as u32;
            self.last_tick = state.tick.max(frame.tick);
            if n > 0 {
                let storage = self.ensure_storage(gpu.device, n);
                gpu.queue
                    .write_buffer(&storage.emitters, 0, bytemuck::cast_slice(&packets[..n]));
            }
        } else {
            self.last_tick = frame.tick;
        }
        self.active_packets = count;
        if let Some(storage) = &self.storage {
            let u = DestructionUniform {
                ids: [self.last_tick, count, u32::from(frame.compact_profile), 0],
                clock: [frame.time_seconds, frame.dt, frame.sun_strength, frame.alpha],
            };
            gpu.queue
                .write_buffer(&storage.uniform, 0, bytemuck::bytes_of(&u));
        }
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
        let Some(storage) = &self.storage else {
            return;
        };
        match stage {
            RenderStage::PreCompute => {
                // Every view lists the chips it sees.
                encoder.copy_buffer_to_buffer(&storage.nothing, 0, &storage.alive, 0, LIST_START);
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("pe-destruction.fragmentPose"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&self.programs.pose_pipe);
                pass.set_bind_group(0, ctx.frame_bind_group, &[]);
                pass.set_bind_group(1, &storage.pose_bg, &[]);
                pass.dispatch_workgroups(self.active_packets, 1, 1);
                self.passes_encoded += 1;
            }
            RenderStage::Opaque => {
                // 1. Contact shadow decals (reads sceneZ, alpha blends into HDR color).
                let shade_bg = ctx.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("pe-destruction.shade.bg"),
                    layout: &self.programs.shade_bgl,
                    entries: &[
                        bg_buf(0, &storage.emitters),
                        bg_buf(1, &storage.pieces),
                        bg_tex(2, ctx.depth_view),
                        bg_buf(3, &storage.alive),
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
                    pass.set_pipeline(&self.programs.shade_pipe);
                    pass.set_bind_group(0, ctx.frame_bind_group, &[]);
                    pass.set_bind_group(1, &shade_bg, &[]);
                    pass.draw_indirect(&storage.alive, SHADES);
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
                    pass.set_pipeline(&self.programs.draw_pipe);
                    pass.set_bind_group(0, ctx.frame_bind_group, &[]);
                    pass.set_bind_group(1, &storage.draw_bg, &[]);
                    pass.set_index_buffer(storage.indices.slice(..), wgpu::IndexFormat::Uint16);
                    pass.draw_indexed_indirect(&storage.alive, 0);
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
        let packet_capacity = self.storage.as_ref().map_or(0, |s| s.packet_capacity);
        json!({
            "plugin": "destruction",
            "extent": self.extent,
            "activePackets": self.active_packets,
            "packetCapacity": packet_capacity,
            "maxPackets": self.max_hardware_packets,
            "maxChips": self.max_hardware_packets.saturating_mul(CHIPS_PER_PACKET),
            "lastTick": self.last_tick,
            "passesEncoded": self.passes_encoded,
            "programsPrewarmed": true,
            "storageAllocated": self.storage.is_some(),
        })
    }
}

impl DestructionPlugin {
    /// Precompile the shared destruction debris pipelines ahead of first fracture.
    pub fn precompile(gpu: &GpuCtx<'_>) -> Arc<DebrisPrograms> {
        DebrisPrograms::precompile(gpu)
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

#[cfg(all(test, not(target_arch = "wasm32")))]
mod prewarm_tests {
    use super::*;
    use crate::schema::DestructionConfig;
    use ::render::plugin::create_plugin_frame_bind_group_layout;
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

    #[test]
    fn destruction_precompiles_shared_programs_without_storage_and_reuses_on_first_fracture() {
        card_turn::take();
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let Ok(adapter) = wait(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
        else {
            return;
        };
        let Ok((device, queue)) =
            wait(::render::broken_off::request_device(&adapter, &wgpu::DeviceDescriptor::default()))
        else {
            return;
        };

        let frame_bgl = create_plugin_frame_bind_group_layout(&device);
        let gpu = GpuCtx {
            device: &device,
            queue: &queue,
            hdr_format: wgpu::TextureFormat::Rgba16Float,
            depth_format: wgpu::TextureFormat::Depth32Float,
            extent: [128, 72],
            frame_bind_group_layout: &frame_bgl,
        };

        let before = debris_program_compile_count_for(&gpu);
        let p1 = DestructionPlugin::precompile(&gpu);
        assert_eq!(
            debris_program_compile_count_for(&gpu),
            before + 1,
            "first precompile should compile all 3 debris pipelines once"
        );
        let p2 = DestructionPlugin::precompile(&gpu);
        assert!(Arc::ptr_eq(&p1, &p2), "repeat precompile must reuse cached DebrisPrograms");
        assert_eq!(debris_program_compile_count_for(&gpu), before + 1);

        // Creating an instance reuses the precompiled programs with zero packet storage while intact.
        let mut inst = DestructionRenderInstance::new(&gpu);
        assert!(Arc::ptr_eq(&p1, inst.programs()));
        assert_eq!(debris_program_compile_count_for(&gpu), before + 1);
        assert!(!inst.has_storage());
        assert_eq!(inst.report()["packetCapacity"], 0);
        assert_eq!(inst.report()["storageAllocated"], false);
        assert_eq!(inst.report()["programsPrewarmed"], true);

        // Simulating a level switch / relocation reuses the same live DebrisPrograms with 0 compiles.
        let inst2 = DestructionRenderInstance::new(&gpu);
        assert!(Arc::ptr_eq(&p1, inst2.programs()));
        assert_eq!(debris_program_compile_count_for(&gpu), before + 1);
        assert!(!inst2.has_storage());

        // Intact prepare (0 debris packets) allocates zero packet buffers and compiles zero pipelines.
        let proj = world::fixtures::example();
        let mut state = DestructionState::from_project(&proj, DestructionConfig::default()).unwrap();
        inst.prepare(&gpu, Some(&state), &FrameView::default());
        assert!(!inst.has_storage());
        assert_eq!(inst.report()["activePackets"], 0);
        assert_eq!(debris_program_compile_count_for(&gpu), before + 1);

        // First fracture packet allocates storage on demand with ZERO pipeline compilation!
        state.debris_packets.push([
            [0.0, 1.2, 0.0, 1.0],
            [0.68, 0.54, 0.39, 0.0],
            [0.0, 2.2, 0.0, 2.4],
            [0.054, 11.0, 9.81, 0.38],
            [4.6, 0.4, 3.4, 1.0],
            [0.0, 1234.0, 6.0, 6.0],
            [2.0, 0.1, -8192.0, 0.0],
            [0.81, 0.01, 0.0, 0.26],
        ]);
        state.tick = 12;
        inst.prepare(&gpu, Some(&state), &FrameView::default());
        assert!(inst.has_storage());
        assert!(Arc::ptr_eq(&p1, inst.programs()));
        assert_eq!(inst.report()["activePackets"], 1);
        assert!(inst.report()["packetCapacity"].as_u64().unwrap() >= DEFAULT_DEBRIS_PACKETS as u64);
        assert_eq!(
            debris_program_compile_count_for(&gpu),
            before + 1,
            "first fracture must never recompile debris pipelines"
        );

        // Dropping every live instance releases the Weak cache entry (never retains GPU device).
        let weak = Arc::downgrade(&p1);
        drop((p1, p2, inst, inst2));
        assert_eq!(
            weak.strong_count(),
            0,
            "Weak cache must not keep DebrisPrograms or wgpu::Device alive after drop"
        );
    }
}
