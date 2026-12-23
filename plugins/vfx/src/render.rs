//! Native GPU render plugin (`VfxPlugin: RenderPlugin` + `VfxRenderInstance`).
//!
//! Zero-cost dormancy via `is_active`. Hooks `RenderStage::PreCompute` (presentation
//! grid & display/publish compute passes) and `RenderStage::Translucent` (scene-copy
//! depth classify/rank/ribbon-link compute + soft sprites, flipbooks, water veils,
//! decals, ribbons, instanced meshes, and screen lights) linked against PsychoEngine's
//! core `@group(0)` (`Frame`, shadows, clustered local lights, sky, aerial fog).

use crate::VfxPlugin;
use crate::plan::{EMITTERS, SLOTS};
use crate::schema;
use crate::sim::VfxState;
use bytemuck::{Pod, Zeroable};
use render::plugin::{
    FrameView, GpuCtx, RenderPassCtx, RenderPlugin, RenderPluginInstance, RenderStage,
};
use serde_json::{Value, json};
use world::Project;
use world::plugin::{PluginId, PluginState};

pub const BIN_COUNT: usize = 64;
const COUNTER_WORDS: usize = 128; // covers stats[0..96] with headroom
const LOOKS_WORDS: usize = 200 * EMITTERS + 4 * 208;
const FIELDS_VEC4S: usize = 4 * 16 * 66;
const CONTROLS_VEC4S: usize = 17 * 16;
const SURFACES_VEC4S: usize = 9 * EMITTERS;
const DEFAULT_MESH_VERTICES: u32 = 24; // 8-triangle octahedron default

/// Embedded native WGSL shader sources and linked shader table for `naga` validation.
pub mod shaders {
    pub const COMMON: &str = include_str!("../shaders/common.wgsl");
    pub const GENERATE: &str = include_str!("../shaders/generate.wgsl");
    pub const PUBLISH: &str = include_str!("../shaders/publish.wgsl");
    pub const DISPLAY: &str = include_str!("../shaders/display.wgsl");
    pub const RESET: &str = include_str!("../shaders/reset.wgsl");
    pub const CLASSIFY: &str = include_str!("../shaders/classify.wgsl");
    pub const RANK: &str = include_str!("../shaders/rank.wgsl");
    pub const LINK: &str = include_str!("../shaders/link.wgsl");
    pub const ACCUMULATE: &str = include_str!("../shaders/accumulate.wgsl");

    pub const LIGHT: &str = include_str!("../shaders/light.wgsl");
    pub const MESH: &str = include_str!("../shaders/mesh.wgsl");
    pub const VEIL: &str = include_str!("../shaders/veil.wgsl");
    pub const SHEETS: &str = include_str!("../shaders/sheets.wgsl");
    pub const RECEIVER: &str = include_str!("../shaders/receiver.wgsl");
    pub const TRAIL: &str = include_str!("../shaders/trail.wgsl");

    pub fn compute_source(src: &str) -> String {
        format!("{COMMON}\n{src}")
    }

    pub fn draw_source(src: &str) -> String {
        ::render::link_shader(&format!("{COMMON}\n{src}"), true)
    }

    /// Returns all 14 linked runnable shaders (8 compute + 6 core-linked draw shaders)
    /// for offline `naga` parsing and validation.
    pub fn all_linked_shaders() -> Vec<(&'static str, String)> {
        vec![
            ("generate.wgsl", compute_source(GENERATE)),
            ("publish.wgsl", compute_source(PUBLISH)),
            ("display.wgsl", compute_source(DISPLAY)),
            ("reset.wgsl", compute_source(RESET)),
            ("classify.wgsl", compute_source(CLASSIFY)),
            ("rank.wgsl", compute_source(RANK)),
            ("link.wgsl", compute_source(LINK)),
            ("accumulate.wgsl", compute_source(ACCUMULATE)),
            ("light.wgsl", draw_source(LIGHT)),
            ("mesh.wgsl", draw_source(MESH)),
            ("veil.wgsl", draw_source(VEIL)),
            ("sheets.wgsl", draw_source(SHEETS)),
            ("receiver.wgsl", draw_source(RECEIVER)),
            ("trail.wgsl", draw_source(TRAIL)),
        ]
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
struct VfxUniform {
    clock: [f32; 4],
    ids: [u32; 4],
    params: [u32; 4],
    eye: [f32; 4],
    screen: [f32; 4],
    clip: [[f32; 4]; 4],
    origin: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<VfxUniform>() == 160);

fn make_storage_buf(device: &wgpu::Device, label: &str, size: u64, copy_dst: bool) -> wgpu::Buffer {
    let mut usage = wgpu::BufferUsages::STORAGE;
    if copy_dst {
        usage |= wgpu::BufferUsages::COPY_DST;
    }
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size.max(16),
        usage,
        mapped_at_creation: false,
    })
}

fn default_octahedron_geometry() -> Vec<u8> {
    // Header: geometry[0] = linear RGBA (albedo + roughness), geometry[1] = (fine, coarse, stride, 0)
    // Followed by fine triangles (24 vertices = 8 faces) and coarse triangles (24 vertices).
    let verts = [
        [0.0f32, 0.5, 0.0],
        [0.5, 0.0, 0.0],
        [0.0, 0.0, 0.5],
        [-0.5, 0.0, 0.0],
        [0.0, 0.0, -0.5],
        [0.0, -0.5, 0.0],
    ];
    let tris: [[usize; 3]; 8] = [
        [0, 2, 1],
        [0, 3, 2],
        [0, 4, 3],
        [0, 1, 4],
        [5, 1, 2],
        [5, 2, 3],
        [5, 3, 4],
        [5, 4, 1],
    ];
    let mut out = Vec::with_capacity(32 + 2 * 24 * 16);
    // material: white albedo, roughness 0.5
    for v in [1.0f32, 1.0, 1.0, 0.5] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    // layoutInfo: fine=24, coarse=24, stride=24, 0
    for v in [24.0f32, 24.0, 24.0, 0.0] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for _lod in 0..2 {
        for tri in &tris {
            for &idx in tri {
                let p = verts[idx];
                for v in [p[0], p[1], p[2], 1.0] {
                    out.extend_from_slice(&v.to_le_bytes());
                }
            }
        }
    }
    out
}

fn create_scene_copy(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    extent: [u32; 2],
) -> (wgpu::Texture, wgpu::TextureView) {
    let w = extent[0].max(1);
    let h = extent[1].max(1);
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("vfx_scene_copy"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view)
}

fn create_dummy_receiver_ids(device: &wgpu::Device) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("vfx_dummy_receiver_ids"),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R32Uint,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view)
}

fn bgl_uniform(binding: u32, vis: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: vis,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn bgl_storage(binding: u32, vis: wgpu::ShaderStages, read_only: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: vis,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn bgl_tex_f32(binding: u32, vis: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: vis,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: false },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn bgl_tex_u32(binding: u32, vis: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: vis,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Uint,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn make_compute_pipeline(
    device: &wgpu::Device,
    label: &str,
    bgl: &wgpu::BindGroupLayout,
    wgsl: &str,
) -> wgpu::ComputePipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(wgsl.into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &[Some(bgl)],
        immediate_size: 0,
    });
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(label),
        layout: Some(&layout),
        module: &module,
        entry_point: Some("cs_main"),
        compilation_options: wgpu::PipelineCompilationOptions::default(),
        cache: None,
    })
}

#[derive(Clone, Copy)]
enum BlendKind {
    Alpha,
    Add,
    Replace,
}

fn make_render_pipeline(
    device: &wgpu::Device,
    label: &str,
    gpu: &GpuCtx<'_>,
    group1: &wgpu::BindGroupLayout,
    wgsl: &str,
    blend: BlendKind,
    depth_write: bool,
    depth_compare: wgpu::CompareFunction,
) -> wgpu::RenderPipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(wgsl.into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &[Some(gpu.frame_bind_group_layout), Some(group1)],
        immediate_size: 0,
    });
    let color_blend = match blend {
        BlendKind::Alpha => Some(wgpu::BlendState::ALPHA_BLENDING),
        BlendKind::Add => Some(wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::SrcAlpha,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Zero,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
        }),
        BlendKind::Replace => None,
    };
    let motion_target = wgpu::ColorTargetState {
        format: gpu.hdr_format,
        blend: None,
        write_mask: if matches!(blend, BlendKind::Replace) {
            wgpu::ColorWrites::ALL
        } else {
            wgpu::ColorWrites::empty()
        },
    };
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[
                Some(wgpu::ColorTargetState {
                    format: gpu.hdr_format,
                    blend: color_blend,
                    write_mask: wgpu::ColorWrites::ALL,
                }),
                Some(motion_target),
            ],
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: gpu.depth_format,
            depth_write_enabled: Some(depth_write),
            depth_compare: Some(depth_compare),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

/// Buffers bound in order from binding 0.
fn buffer_group(device: &wgpu::Device, label: &str, layout: &wgpu::BindGroupLayout, buffers: &[&wgpu::Buffer]) -> wgpu::BindGroup {
    let entries: Vec<_> = (0u32..)
        .zip(buffers)
        .map(|(binding, b)| wgpu::BindGroupEntry { binding, resource: b.as_entire_binding() })
        .collect();
    device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some(label), layout, entries: &entries })
}

/// Live GPU instance for `pe-vfx` owned by `crates/render`.
pub struct VfxRenderInstance {
    extent: [u32; 2],
    hdr_format: wgpu::TextureFormat,
    uploaded_config_hash: [u8; 32],
    live_count: u32,
    veil_count: u32,
    has_presentation: bool,
    has_surfaces: bool,
    mesh_vertices: u32,
    /// Whether the uploaded mesh and flipbook come from the effect.
    own_mesh: bool,
    own_atlas: bool,

    // Uniforms (separate alpha & additive params so all draws encode in one command buffer)
    uniform_alpha: wgpu::Buffer,
    uniform_glow: wgpu::Buffer,

    // Storage buffers
    source: wgpu::Buffer,
    extra: wgpu::Buffer,
    veils: wgpu::Buffer,
    pose: wgpu::Buffer,
    particles: wgpu::Buffer,
    projected: wgpu::Buffer,
    counters: wgpu::Buffer,
    bins: wgpu::Buffer,
    bits: wgpu::Buffer,
    ordered: wgpu::Buffer,
    trails: wgpu::Buffer,
    _links: wgpu::Buffer,
    _lengths: wgpu::Buffer,
    _scratch: wgpu::Buffer,
    forms: wgpu::Buffer,
    atlas: wgpu::Buffer,
    looks: wgpu::Buffer,
    fields: wgpu::Buffer,
    controls: wgpu::Buffer,
    endpoints: wgpu::Buffer,
    surfaces: wgpu::Buffer,

    // Textures
    scene_copy: wgpu::Texture,
    scene_copy_view: wgpu::TextureView,
    _receiver_ids: wgpu::Texture,
    receiver_ids_view: wgpu::TextureView,

    // Layouts needed on resize and for a flipbook
    publish_bgl: wgpu::BindGroupLayout,
    display_bgl: wgpu::BindGroupLayout,
    classify_bgl: wgpu::BindGroupLayout,
    light_bgl: wgpu::BindGroupLayout,
    veil_bgl: wgpu::BindGroupLayout,
    sheets_bgl: wgpu::BindGroupLayout,
    receiver_bgl: wgpu::BindGroupLayout,

    // Compute pipelines & bind groups
    generate_pipe: wgpu::ComputePipeline,
    generate_bg: wgpu::BindGroup,
    publish_pipe: wgpu::ComputePipeline,
    publish_bg: wgpu::BindGroup,
    display_pipe: wgpu::ComputePipeline,
    display_bg: wgpu::BindGroup,
    reset_pipe: wgpu::ComputePipeline,
    reset_bg: wgpu::BindGroup,
    classify_pipe: wgpu::ComputePipeline,
    classify_bg: wgpu::BindGroup,
    rank_pipe: wgpu::ComputePipeline,
    rank_bg: wgpu::BindGroup,
    link_pipe: wgpu::ComputePipeline,
    link_bg: wgpu::BindGroup,
    accumulate_pipe: wgpu::ComputePipeline,
    accumulate_bg_ab: wgpu::BindGroup,
    accumulate_bg_ba: wgpu::BindGroup,

    // Render pipelines & bind groups
    light_pipe: wgpu::RenderPipeline,
    light_bg: wgpu::BindGroup,
    mesh_pipe: wgpu::RenderPipeline,
    mesh_bg: wgpu::BindGroup,
    veil_pipe: wgpu::RenderPipeline,
    veil_bg: wgpu::BindGroup,
    sprite_pipe: wgpu::RenderPipeline,
    glow_pipe: wgpu::RenderPipeline,
    sheets_alpha_bg: wgpu::BindGroup,
    sheets_glow_bg: wgpu::BindGroup,
    receiver_pipe: wgpu::RenderPipeline,
    receiver_bg: wgpu::BindGroup,
    trail_pipe: wgpu::RenderPipeline,
    radiant_pipe: wgpu::RenderPipeline,
    trail_alpha_bg: wgpu::BindGroup,
    trail_glow_bg: wgpu::BindGroup,
}

impl VfxRenderInstance {
    /// Upload the mesh and the flipbook of the effect. Without them the built-in mesh and an empty sheet stay.
    fn upload_bank(&mut self, gpu: &GpuCtx<'_>, bank: &crate::cook::graphics::Bank) {
        if !bank.forms.is_empty() || self.own_mesh {
            self.own_mesh = !bank.forms.is_empty();
            let built_in = default_octahedron_geometry();
            let forms = if self.own_mesh { bank.forms.as_slice() } else { &built_in };
            gpu.queue.write_buffer(&self.forms, 0, forms);
            // The second row holds the vertices of the fine and the coarse mesh and the larger of both.
            self.mesh_vertices = f32::from_le_bytes(forms[24..28].try_into().unwrap()) as u32;
        }
        if !bank.atlas.is_empty() || self.own_atlas {
            self.own_atlas = !bank.atlas.is_empty();
            let empty = [0u8; 32];
            let atlas = if self.own_atlas { bank.atlas.as_slice() } else { &empty };
            if atlas.len() as u64 > self.atlas.size() {
                self.atlas = make_storage_buf(gpu.device, "vfx_atlas", atlas.len() as u64, true);
                self.publish_bg = buffer_group(gpu.device, "vfx_publish_bg", &self.publish_bgl, &[&self.uniform_alpha, &self.source, &self.particles, &self.atlas]);
                self.display_bg = buffer_group(gpu.device, "vfx_display_bg", &self.display_bgl, &[&self.uniform_alpha, &self.source, &self.particles, &self.atlas, &self.looks, &self.controls, &self.extra, &self.endpoints, &self.fields]);
                self.rebuild_scene_bind_groups(gpu.device);
            }
            gpu.queue.write_buffer(&self.atlas, 0, atlas);
        }
    }

    fn rebuild_scene_bind_groups(&mut self, device: &wgpu::Device) {
        self.classify_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vfx_classify_bg"),
            layout: &self.classify_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: self.uniform_alpha.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: self.particles.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: self.endpoints.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: self.pose.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 4, resource: self.projected.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 5, resource: self.counters.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 6, resource: self.bins.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 7, resource: self.bits.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 8, resource: wgpu::BindingResource::TextureView(&self.scene_copy_view) },
                wgpu::BindGroupEntry { binding: 9, resource: self.trails.as_entire_binding() },
            ],
        });
        self.light_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vfx_light_bg"),
            layout: &self.light_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: self.uniform_alpha.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: self.ordered.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: self.particles.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: self.pose.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 4, resource: self.projected.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(&self.scene_copy_view) },
            ],
        });
        self.veil_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vfx_veil_bg"),
            layout: &self.veil_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: self.uniform_alpha.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: self.veils.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&self.scene_copy_view) },
            ],
        });
        self.sheets_alpha_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vfx_sheets_alpha_bg"),
            layout: &self.sheets_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: self.uniform_alpha.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: self.ordered.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: self.particles.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: self.pose.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 4, resource: self.projected.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(&self.scene_copy_view) },
                wgpu::BindGroupEntry { binding: 6, resource: self.atlas.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 7, resource: self.veils.as_entire_binding() },
            ],
        });
        self.sheets_glow_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vfx_sheets_glow_bg"),
            layout: &self.sheets_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: self.uniform_glow.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: self.ordered.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: self.particles.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: self.pose.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 4, resource: self.projected.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(&self.scene_copy_view) },
                wgpu::BindGroupEntry { binding: 6, resource: self.atlas.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 7, resource: self.veils.as_entire_binding() },
            ],
        });
        self.receiver_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vfx_receiver_bg"),
            layout: &self.receiver_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: self.uniform_alpha.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: self.ordered.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: self.particles.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: self.pose.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 4, resource: self.projected.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(&self.scene_copy_view) },
                wgpu::BindGroupEntry { binding: 6, resource: self.atlas.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 7, resource: self.veils.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 8, resource: self.surfaces.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 9, resource: wgpu::BindingResource::TextureView(&self.receiver_ids_view) },
            ],
        });
    }
}

impl RenderPlugin for VfxPlugin {
    fn id(&self) -> PluginId {
        "vfx"
    }

    fn stages(&self) -> &'static [RenderStage] {
        &[RenderStage::PreCompute, RenderStage::Translucent]
    }

    fn is_active(&self, project: &Project) -> bool {
        schema::is_project_active(project)
    }

    fn create(
        &self,
        gpu: &GpuCtx<'_>,
        _project: &Project,
    ) -> Result<Box<dyn RenderPluginInstance>, String> {
        let device = gpu.device;
        let queue = gpu.queue;
        let cs = wgpu::ShaderStages::COMPUTE;
        let vf = wgpu::ShaderStages::VERTEX_FRAGMENT;
        let v_only = wgpu::ShaderStages::VERTEX;
        let f_only = wgpu::ShaderStages::FRAGMENT;

        let uniform_alpha = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("vfx_uniform_alpha"),
            size: std::mem::size_of::<VfxUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let uniform_glow = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("vfx_uniform_glow"),
            size: std::mem::size_of::<VfxUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let source = make_storage_buf(device, "vfx_source", (64 * SLOTS) as u64, true);
        let extra = make_storage_buf(device, "vfx_extra", (16 * SLOTS) as u64, true);
        let veils = make_storage_buf(device, "vfx_veils", (16 * EMITTERS * 96) as u64, true);
        let pose = make_storage_buf(device, "vfx_pose", (16 * SLOTS) as u64, false);
        let particles = make_storage_buf(device, "vfx_particles", (64 * SLOTS) as u64, false);
        let projected = make_storage_buf(device, "vfx_projected", (16 * SLOTS) as u64, false);
        let counters = make_storage_buf(device, "vfx_counters", (COUNTER_WORDS * 4) as u64, false);
        let bins = make_storage_buf(device, "vfx_bins", (2 * BIN_COUNT * 4) as u64, false);
        let bits = make_storage_buf(device, "vfx_bits", (2 * BIN_COUNT * BIN_COUNT * 4) as u64, false);
        let ordered = make_storage_buf(device, "vfx_ordered", (2 * SLOTS * 4) as u64, false);
        let trails = make_storage_buf(device, "vfx_trails", ((SLOTS / 32) * 16 * 4) as u64, false);
        let links = make_storage_buf(device, "vfx_links", (2 * SLOTS * 4) as u64, false);
        let lengths = make_storage_buf(device, "vfx_lengths", (2 * SLOTS * 4) as u64, false);
        let scratch = make_storage_buf(device, "vfx_scratch", (2 * SLOTS * 4) as u64, false);
        let forms = make_storage_buf(device, "vfx_forms", (32 + 32 * 768) as u64, true);
        let atlas = make_storage_buf(device, "vfx_atlas", (32 + 64) as u64, true);
        let looks = make_storage_buf(device, "vfx_looks", (LOOKS_WORDS * 4) as u64, true);
        let fields = make_storage_buf(device, "vfx_fields", (FIELDS_VEC4S * 16) as u64, false);
        let controls = make_storage_buf(device, "vfx_controls", (CONTROLS_VEC4S * 16) as u64, true);
        let endpoints = make_storage_buf(device, "vfx_endpoints", (16 * SLOTS) as u64, true);
        let surfaces = make_storage_buf(device, "vfx_surfaces", (SURFACES_VEC4S * 16) as u64, true);

        let default_mesh = default_octahedron_geometry();
        queue.write_buffer(&forms, 0, &default_mesh);

        let (scene_copy, scene_copy_view) = create_scene_copy(device, gpu.hdr_format, gpu.extent);
        let (receiver_ids, receiver_ids_view) = create_dummy_receiver_ids(device);

        // Compute BindGroupLayouts
        let generate_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("vfx_generate_bgl"),
            entries: &[
                bgl_uniform(0, cs),
                bgl_storage(1, cs, true),
                bgl_storage(2, cs, true),
                bgl_storage(3, cs, false),
            ],
        });
        let publish_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("vfx_publish_bgl"),
            entries: &[
                bgl_uniform(0, cs),
                bgl_storage(1, cs, true),
                bgl_storage(2, cs, false),
                bgl_storage(3, cs, true),
            ],
        });
        let display_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("vfx_display_bgl"),
            entries: &[
                bgl_uniform(0, cs),
                bgl_storage(1, cs, true),
                bgl_storage(2, cs, false),
                bgl_storage(3, cs, true),
                bgl_storage(4, cs, true),
                bgl_storage(5, cs, true),
                bgl_storage(6, cs, true),
                bgl_storage(7, cs, false),
                bgl_storage(8, cs, true),
            ],
        });
        let reset_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("vfx_reset_bgl"),
            entries: &[
                bgl_uniform(0, cs),
                bgl_storage(1, cs, false),
                bgl_storage(2, cs, false),
                bgl_storage(3, cs, false),
                bgl_storage(4, cs, false),
                bgl_storage(5, cs, false),
            ],
        });
        let classify_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("vfx_classify_bgl"),
            entries: &[
                bgl_uniform(0, cs),
                bgl_storage(1, cs, true),
                bgl_storage(2, cs, true),
                bgl_storage(3, cs, false),
                bgl_storage(4, cs, false),
                bgl_storage(5, cs, false),
                bgl_storage(6, cs, false),
                bgl_storage(7, cs, false),
                bgl_tex_f32(8, cs),
                bgl_storage(9, cs, false),
            ],
        });
        let rank_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("vfx_rank_bgl"),
            entries: &[
                bgl_uniform(0, cs),
                bgl_storage(1, cs, false),
                bgl_storage(2, cs, false),
                bgl_storage(3, cs, false),
                bgl_storage(4, cs, false),
            ],
        });
        let link_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("vfx_link_bgl"),
            entries: &[
                bgl_uniform(0, cs),
                bgl_storage(1, cs, true),
                bgl_storage(2, cs, true),
                bgl_storage(3, cs, false),
                bgl_storage(4, cs, false),
                bgl_storage(5, cs, false),
                bgl_storage(6, cs, false),
            ],
        });
        let accumulate_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("vfx_accumulate_bgl"),
            entries: &[
                bgl_uniform(0, cs),
                bgl_storage(1, cs, true),
                bgl_storage(2, cs, false),
            ],
        });

        // Draw @group(1) BindGroupLayouts
        let light_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("vfx_light_bgl"),
            entries: &[
                bgl_uniform(0, vf),
                bgl_storage(1, v_only, true),
                bgl_storage(2, v_only, true),
                bgl_storage(3, v_only, true),
                bgl_storage(4, v_only, true),
                bgl_tex_f32(5, f_only),
            ],
        });
        let mesh_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("vfx_mesh_bgl"),
            entries: &[
                bgl_uniform(0, vf),
                bgl_storage(1, v_only, true),
                bgl_storage(2, v_only, true),
                bgl_storage(3, v_only, true),
                bgl_storage(4, v_only, true),
                bgl_storage(5, v_only, true),
            ],
        });
        let veil_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("vfx_veil_bgl"),
            entries: &[
                bgl_uniform(0, vf),
                bgl_storage(1, v_only, true),
                bgl_tex_f32(2, f_only),
            ],
        });
        let sheets_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("vfx_sheets_bgl"),
            entries: &[
                bgl_uniform(0, vf),
                bgl_storage(1, v_only, true),
                bgl_storage(2, v_only, true),
                bgl_storage(3, v_only, true),
                bgl_storage(4, v_only, true),
                bgl_tex_f32(5, f_only),
                bgl_storage(6, f_only, true),
                bgl_storage(7, v_only, true),
            ],
        });
        let receiver_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("vfx_receiver_bgl"),
            entries: &[
                bgl_uniform(0, vf),
                bgl_storage(1, v_only, true),
                bgl_storage(2, v_only, true),
                bgl_storage(3, v_only, true),
                bgl_storage(4, v_only, true),
                bgl_tex_f32(5, f_only),
                bgl_storage(6, f_only, true),
                bgl_storage(7, v_only, true),
                bgl_storage(8, vf, true),
                bgl_tex_u32(9, f_only),
            ],
        });
        let trail_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("vfx_trail_bgl"),
            entries: &[
                bgl_uniform(0, vf),
                bgl_storage(1, v_only, true),
                bgl_storage(2, v_only, true),
                bgl_storage(3, v_only, true),
                bgl_storage(4, v_only, true),
                bgl_storage(5, v_only, true),
            ],
        });

        // Compute pipelines
        let generate_pipe = make_compute_pipeline(device, "vfx_generate", &generate_bgl, &shaders::compute_source(shaders::GENERATE));
        let publish_pipe = make_compute_pipeline(device, "vfx_publish", &publish_bgl, &shaders::compute_source(shaders::PUBLISH));
        let display_pipe = make_compute_pipeline(device, "vfx_display", &display_bgl, &shaders::compute_source(shaders::DISPLAY));
        let reset_pipe = make_compute_pipeline(device, "vfx_reset", &reset_bgl, &shaders::compute_source(shaders::RESET));
        let classify_pipe = make_compute_pipeline(device, "vfx_classify", &classify_bgl, &shaders::compute_source(shaders::CLASSIFY));
        let rank_pipe = make_compute_pipeline(device, "vfx_rank", &rank_bgl, &shaders::compute_source(shaders::RANK));
        let link_pipe = make_compute_pipeline(device, "vfx_link", &link_bgl, &shaders::compute_source(shaders::LINK));
        let accumulate_pipe = make_compute_pipeline(device, "vfx_accumulate", &accumulate_bgl, &shaders::compute_source(shaders::ACCUMULATE));

        // Render pipelines
        let light_wgsl = shaders::draw_source(shaders::LIGHT);
        let mesh_wgsl = shaders::draw_source(shaders::MESH);
        let veil_wgsl = shaders::draw_source(shaders::VEIL);
        let sheets_wgsl = shaders::draw_source(shaders::SHEETS);
        let receiver_wgsl = shaders::draw_source(shaders::RECEIVER);
        let trail_wgsl = shaders::draw_source(shaders::TRAIL);

        // Depth is reversed: nearer is greater.
        let light_pipe = make_render_pipeline(device, "vfx_light", gpu, &light_bgl, &light_wgsl, BlendKind::Add, false, wgpu::CompareFunction::Always);
        let mesh_pipe = make_render_pipeline(device, "vfx_mesh", gpu, &mesh_bgl, &mesh_wgsl, BlendKind::Replace, true, wgpu::CompareFunction::GreaterEqual);
        let veil_pipe = make_render_pipeline(device, "vfx_veil", gpu, &veil_bgl, &veil_wgsl, BlendKind::Alpha, false, wgpu::CompareFunction::GreaterEqual);
        let sprite_pipe = make_render_pipeline(device, "vfx_sprite", gpu, &sheets_bgl, &sheets_wgsl, BlendKind::Alpha, false, wgpu::CompareFunction::GreaterEqual);
        let glow_pipe = make_render_pipeline(device, "vfx_glow", gpu, &sheets_bgl, &sheets_wgsl, BlendKind::Add, false, wgpu::CompareFunction::GreaterEqual);
        let receiver_pipe = make_render_pipeline(device, "vfx_receiver", gpu, &receiver_bgl, &receiver_wgsl, BlendKind::Alpha, false, wgpu::CompareFunction::GreaterEqual);
        let trail_pipe = make_render_pipeline(device, "vfx_trail", gpu, &trail_bgl, &trail_wgsl, BlendKind::Alpha, false, wgpu::CompareFunction::GreaterEqual);
        let radiant_pipe = make_render_pipeline(device, "vfx_radiant", gpu, &trail_bgl, &trail_wgsl, BlendKind::Add, false, wgpu::CompareFunction::GreaterEqual);

        // Static bind groups
        let generate_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vfx_generate_bg"),
            layout: &generate_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniform_alpha.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: looks.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: controls.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: fields.as_entire_binding() },
            ],
        });
        let publish_bg = buffer_group(device, "vfx_publish_bg", &publish_bgl, &[&uniform_alpha, &source, &particles, &atlas]);
        let display_bg = buffer_group(device, "vfx_display_bg", &display_bgl, &[&uniform_alpha, &source, &particles, &atlas, &looks, &controls, &extra, &endpoints, &fields]);
        let reset_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vfx_reset_bg"),
            layout: &reset_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniform_alpha.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: bins.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: bits.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: counters.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 4, resource: ordered.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 5, resource: trails.as_entire_binding() },
            ],
        });
        let rank_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vfx_rank_bg"),
            layout: &rank_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniform_alpha.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: bins.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: bits.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: ordered.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 4, resource: counters.as_entire_binding() },
            ],
        });
        let link_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vfx_link_bg"),
            layout: &link_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniform_alpha.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: particles.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: pose.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: trails.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 4, resource: counters.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 5, resource: links.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 6, resource: lengths.as_entire_binding() },
            ],
        });
        let accumulate_bg_ab = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vfx_acc_ab_bg"),
            layout: &accumulate_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniform_alpha.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: lengths.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: scratch.as_entire_binding() },
            ],
        });
        let accumulate_bg_ba = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vfx_acc_ba_bg"),
            layout: &accumulate_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniform_alpha.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: scratch.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: lengths.as_entire_binding() },
            ],
        });
        let mesh_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vfx_mesh_bg"),
            layout: &mesh_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniform_alpha.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: ordered.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: particles.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: pose.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 4, resource: projected.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 5, resource: forms.as_entire_binding() },
            ],
        });
        let trail_alpha_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vfx_trail_alpha_bg"),
            layout: &trail_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniform_alpha.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: particles.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: pose.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: links.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 4, resource: lengths.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 5, resource: ordered.as_entire_binding() },
            ],
        });
        let trail_glow_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vfx_trail_glow_bg"),
            layout: &trail_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniform_glow.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: particles.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: pose.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: links.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 4, resource: lengths.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 5, resource: ordered.as_entire_binding() },
            ],
        });

        // Initial scene-copy dependent bind groups
        let classify_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vfx_classify_bg"),
            layout: &classify_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniform_alpha.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: particles.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: endpoints.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: pose.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 4, resource: projected.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 5, resource: counters.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 6, resource: bins.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 7, resource: bits.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 8, resource: wgpu::BindingResource::TextureView(&scene_copy_view) },
                wgpu::BindGroupEntry { binding: 9, resource: trails.as_entire_binding() },
            ],
        });
        let light_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vfx_light_bg"),
            layout: &light_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniform_alpha.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: ordered.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: particles.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: pose.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 4, resource: projected.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(&scene_copy_view) },
            ],
        });
        let veil_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vfx_veil_bg"),
            layout: &veil_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniform_alpha.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: veils.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&scene_copy_view) },
            ],
        });
        let sheets_alpha_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vfx_sheets_alpha_bg"),
            layout: &sheets_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniform_alpha.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: ordered.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: particles.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: pose.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 4, resource: projected.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(&scene_copy_view) },
                wgpu::BindGroupEntry { binding: 6, resource: atlas.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 7, resource: veils.as_entire_binding() },
            ],
        });
        let sheets_glow_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vfx_sheets_glow_bg"),
            layout: &sheets_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniform_glow.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: ordered.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: particles.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: pose.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 4, resource: projected.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(&scene_copy_view) },
                wgpu::BindGroupEntry { binding: 6, resource: atlas.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 7, resource: veils.as_entire_binding() },
            ],
        });
        let receiver_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vfx_receiver_bg"),
            layout: &receiver_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniform_alpha.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: ordered.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: particles.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: pose.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 4, resource: projected.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(&scene_copy_view) },
                wgpu::BindGroupEntry { binding: 6, resource: atlas.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 7, resource: veils.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 8, resource: surfaces.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 9, resource: wgpu::BindingResource::TextureView(&receiver_ids_view) },
            ],
        });

        Ok(Box::new(VfxRenderInstance {
            extent: gpu.extent,
            hdr_format: gpu.hdr_format,
            uploaded_config_hash: [0; 32],
            live_count: 0,
            veil_count: 0,
            has_presentation: false,
            has_surfaces: false,
            mesh_vertices: DEFAULT_MESH_VERTICES,
            own_mesh: false,
            own_atlas: false,
            uniform_alpha,
            uniform_glow,
            source,
            extra,
            veils,
            pose,
            particles,
            projected,
            counters,
            bins,
            bits,
            ordered,
            trails,
            _links: links,
            _lengths: lengths,
            _scratch: scratch,
            forms,
            atlas,
            looks,
            fields,
            controls,
            endpoints,
            surfaces,
            scene_copy,
            scene_copy_view,
            _receiver_ids: receiver_ids,
            receiver_ids_view,
            publish_bgl,
            display_bgl,
            classify_bgl,
            light_bgl,
            veil_bgl,
            sheets_bgl,
            receiver_bgl,
            generate_pipe,
            generate_bg,
            publish_pipe,
            publish_bg,
            display_pipe,
            display_bg,
            reset_pipe,
            reset_bg,
            classify_pipe,
            classify_bg,
            rank_pipe,
            rank_bg,
            link_pipe,
            link_bg,
            accumulate_pipe,
            accumulate_bg_ab,
            accumulate_bg_ba,
            light_pipe,
            light_bg,
            mesh_pipe,
            mesh_bg,
            veil_pipe,
            veil_bg,
            sprite_pipe,
            glow_pipe,
            sheets_alpha_bg,
            sheets_glow_bg,
            receiver_pipe,
            receiver_bg,
            trail_pipe,
            radiant_pipe,
            trail_alpha_bg,
            trail_glow_bg,
        }))
    }
}

impl RenderPluginInstance for VfxRenderInstance {
    fn id(&self) -> PluginId {
        "vfx"
    }

    fn stages(&self) -> &'static [RenderStage] {
        &[RenderStage::PreCompute, RenderStage::Translucent]
    }

    fn prepare(&mut self, gpu: &GpuCtx<'_>, sim: Option<&dyn PluginState>, frame: &FrameView<'_>) {
        let queue = gpu.queue;
        let sw = frame.screen.x.max(1.0);
        let sh = frame.screen.y.max(1.0);
        let profile_flag = if frame.compact_profile { 4u32 } else { 0u32 };

        let mut u_alpha = VfxUniform {
            clock: [frame.time_seconds, frame.dt, frame.tick as f32, frame.alpha],
            ids: [frame.tick, 0, frame.gpu_frame, profile_flag],
            params: [SLOTS as u32, EMITTERS as u32, 0, 0],
            eye: [frame.eye.x, frame.eye.y, frame.eye.z, 1.0],
            screen: [sw, sh, 1.0 / sw, 1.0 / sh],
            clip: frame.clip.to_cols_array_2d(),
            origin: frame.origin.extend(0.0).to_array(),
        };
        let mut u_glow = u_alpha;
        u_glow.params[2] = 64;

        if let Some(vfx) = sim.and_then(|s| s.as_any().downcast_ref::<VfxState>()) {
            let live = vfx.packed_rows.len().min(SLOTS);
            self.live_count = live as u32;
            self.veil_count = vfx.packed_veils.len().min(16 * EMITTERS) as u32;
            self.has_presentation = !vfx.presentation_code.is_empty();
            self.has_surfaces = !vfx.surfaces_table.is_empty();

            if live > 0 {
                queue.write_buffer(&self.source, 0, bytemuck::cast_slice(&vfx.packed_rows[..live]));
                queue.write_buffer(&self.extra, 0, bytemuck::cast_slice(&vfx.packed_extras[..live]));
                if !self.has_presentation {
                    queue.write_buffer(&self.endpoints, 0, bytemuck::cast_slice(&vfx.packed_extras[..live]));
                }
            }
            if live < SLOTS {
                // Zero-out one tail sentinel particle or full unused tail to prevent stale ghosts
                let zeros = vec![0u32; (SLOTS - live) * 16];
                queue.write_buffer(&self.source, (live * 64) as u64, bytemuck::cast_slice(&zeros));
            }
            if self.veil_count > 0 {
                queue.write_buffer(
                    &self.veils,
                    0,
                    bytemuck::cast_slice(&vfx.packed_veils[..self.veil_count as usize]),
                );
            }
            if !vfx.packed_display.is_empty() {
                queue.write_buffer(&self.controls, 0, bytemuck::cast_slice(&vfx.packed_display));
            }
            if vfx.config_hash != self.uploaded_config_hash {
                self.uploaded_config_hash = vfx.config_hash;
                self.upload_bank(gpu, &vfx.bank);
                if !vfx.presentation_code.is_empty() {
                    let max_bytes = LOOKS_WORDS * 4;
                    let len = vfx.presentation_code.len().min(max_bytes);
                    queue.write_buffer(&self.looks, 0, &vfx.presentation_code[..len]);
                }
                if !vfx.surfaces_table.is_empty() {
                    let max_bytes = SURFACES_VEC4S * 16;
                    let len = vfx.surfaces_table.len().min(max_bytes);
                    queue.write_buffer(&self.surfaces, 0, &vfx.surfaces_table[..len]);
                }
            }
            u_alpha.params[0] = SLOTS as u32;
            u_glow.params[0] = SLOTS as u32;
        } else {
            self.live_count = 0;
            self.veil_count = 0;
        }

        queue.write_buffer(&self.uniform_alpha, 0, bytemuck::bytes_of(&u_alpha));
        queue.write_buffer(&self.uniform_glow, 0, bytemuck::bytes_of(&u_glow));
    }

    fn encode(
        &mut self,
        stage: RenderStage,
        encoder: &mut wgpu::CommandEncoder,
        ctx: &RenderPassCtx<'_>,
    ) {
        let chunks = (SLOTS as u32).div_ceil(BIN_COUNT as u32);
        match stage {
            RenderStage::PreCompute => {
                if self.live_count == 0 && self.veil_count == 0 {
                    return;
                }
                let mut cpass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("vfx_precompute"),
                    timestamp_writes: None,
                });
                if self.has_presentation {
                    cpass.set_pipeline(&self.generate_pipe);
                    cpass.set_bind_group(0, &self.generate_bg, &[]);
                    cpass.dispatch_workgroups(4 * 16, 1, 1);

                    cpass.set_pipeline(&self.display_pipe);
                    cpass.set_bind_group(0, &self.display_bg, &[]);
                    cpass.dispatch_workgroups(chunks, 1, 1);
                } else {
                    cpass.set_pipeline(&self.publish_pipe);
                    cpass.set_bind_group(0, &self.publish_bg, &[]);
                    cpass.dispatch_workgroups(chunks, 1, 1);
                }
            }
            RenderStage::Translucent => {
                if self.live_count == 0 && self.veil_count == 0 {
                    return;
                }
                // Copy composed opaque HDR scene (+ radial distance in .a) for soft particles,
                // refraction, decals, and screen-space lights.
                let copy_w = self.extent[0].min(ctx.extent[0]).max(1);
                let copy_h = self.extent[1].min(ctx.extent[1]).max(1);
                encoder.copy_texture_to_texture(
                    ctx.hdr_color_texture.as_image_copy(),
                    self.scene_copy.as_image_copy(),
                    wgpu::Extent3d {
                        width: copy_w,
                        height: copy_h,
                        depth_or_array_layers: 1,
                    },
                );

                // Depth binning, light priority ranking, and ribbon topology passes
                {
                    let mut cpass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                        label: Some("vfx_classify_and_link"),
                        timestamp_writes: None,
                    });
                    cpass.set_pipeline(&self.reset_pipe);
                    cpass.set_bind_group(0, &self.reset_bg, &[]);
                    cpass.dispatch_workgroups((BIN_COUNT * 2) as u32, 1, 1);

                    cpass.set_pipeline(&self.classify_pipe);
                    cpass.set_bind_group(0, &self.classify_bg, &[]);
                    cpass.dispatch_workgroups(chunks, 1, 1);

                    cpass.set_pipeline(&self.rank_pipe);
                    cpass.set_bind_group(0, &self.rank_bg, &[]);
                    cpass.dispatch_workgroups((BIN_COUNT * 2) as u32, 1, 1);

                    cpass.set_pipeline(&self.link_pipe);
                    cpass.set_bind_group(0, &self.link_bg, &[]);
                    cpass.dispatch_workgroups(chunks, 1, 1);

                    cpass.set_pipeline(&self.accumulate_pipe);
                    for step in 0..4u32 {
                        let bg = if step % 2 == 0 {
                            &self.accumulate_bg_ab
                        } else {
                            &self.accumulate_bg_ba
                        };
                        cpass.set_bind_group(0, bg, &[]);
                        cpass.dispatch_workgroups(chunks, 1, 1);
                    }
                }

                // Translucent render pass sharing core HDR color, motion, and depth targets
                let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("vfx_translucent"),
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
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });

                let slots = self.live_count.min(SLOTS as u32);
                if slots > 0 {
                    // 1. Screen-space particle lights
                    rpass.set_pipeline(&self.light_pipe);
                    rpass.set_bind_group(0, ctx.frame_bind_group, &[]);
                    rpass.set_bind_group(1, &self.light_bg, &[]);
                    rpass.draw(0..6, 0..slots.min(16));

                    // 2. Instanced two-LOD particle geometry
                    rpass.set_pipeline(&self.mesh_pipe);
                    rpass.set_bind_group(0, ctx.frame_bind_group, &[]);
                    rpass.set_bind_group(1, &self.mesh_bg, &[]);
                    rpass.draw(0..self.mesh_vertices, 0..slots);
                }

                // 3. Analytic water veil sheets
                if self.veil_count > 0 {
                    rpass.set_pipeline(&self.veil_pipe);
                    rpass.set_bind_group(0, ctx.frame_bind_group, &[]);
                    rpass.set_bind_group(1, &self.veil_bg, &[]);
                    rpass.draw(0..(12 * 16 * 6), 0..self.veil_count);
                }

                if slots > 0 {
                    // 4. Alpha sprites, decals, and distortion (3 layers * slots)
                    if self.has_surfaces {
                        rpass.set_pipeline(&self.receiver_pipe);
                        rpass.set_bind_group(0, ctx.frame_bind_group, &[]);
                        rpass.set_bind_group(1, &self.receiver_bg, &[]);
                    } else {
                        rpass.set_pipeline(&self.sprite_pipe);
                        rpass.set_bind_group(0, ctx.frame_bind_group, &[]);
                        rpass.set_bind_group(1, &self.sheets_alpha_bg, &[]);
                    }
                    // The shader reads the layer from the instance: each layer owns SLOTS instances.
                    for layer in 0..3 {
                        let first = layer * SLOTS as u32;
                        rpass.draw(0..6, first..first + slots);
                    }

                    // 5. Additive glow sprites
                    rpass.set_pipeline(&self.glow_pipe);
                    rpass.set_bind_group(0, ctx.frame_bind_group, &[]);
                    rpass.set_bind_group(1, &self.sheets_glow_bg, &[]);
                    rpass.draw(0..6, 0..slots);

                    // 6. Alpha & additive Hermite ribbon trails
                    rpass.set_pipeline(&self.trail_pipe);
                    rpass.set_bind_group(0, ctx.frame_bind_group, &[]);
                    rpass.set_bind_group(1, &self.trail_alpha_bg, &[]);
                    rpass.draw(0..18, 0..slots);

                    rpass.set_pipeline(&self.radiant_pipe);
                    rpass.set_bind_group(0, ctx.frame_bind_group, &[]);
                    rpass.set_bind_group(1, &self.trail_glow_bg, &[]);
                    rpass.draw(0..18, 0..slots);
                }
            }
            _ => {}
        }
    }

    fn resize(&mut self, gpu: &GpuCtx<'_>, extent: [u32; 2]) {
        self.extent = [extent[0].max(1), extent[1].max(1)];
        let (tex, view) = create_scene_copy(gpu.device, self.hdr_format, self.extent);
        self.scene_copy = tex;
        self.scene_copy_view = view;
        self.rebuild_scene_bind_groups(gpu.device);
    }

    fn report(&self) -> Value {
        json!({
            "plugin": "vfx",
            "extent": self.extent,
            "liveParticles": self.live_count,
            "activeVeils": self.veil_count,
            "presentationActive": self.has_presentation,
            "surfaceFiltersActive": self.has_surfaces,
            "ownMesh": self.own_mesh,
            "ownFlipbook": self.own_atlas,
            "computePipelines": 8,
            "renderPipelines": 8,
            "slots": SLOTS,
            "emitters": EMITTERS,
        })
    }
}
