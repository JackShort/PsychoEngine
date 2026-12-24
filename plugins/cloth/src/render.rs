//! Native WebGPU render plugin (`ClothPlugin: RenderPlugin` + `ClothRenderInstance`).
//!
//! Executes GPU wardrobe drape & indexed mesh scatter in `RenderStage::VertexDeform`
//! and renders procedural split-leaf woven panels, indexed mapped surfaces (with
//! emblems & diagnostic overlays), and cosmetic garments in `RenderStage::Opaque`
//! using PsychoEngine's core `@group(0)` frame, clustered lamps, 5-cascade shadows,
//! cloud shadows, sky dome, and Reverse-Z HDR + motion MRT targets.
//!
//! Dormant projects (no `cloth` plugin config and no cloth components) never
//! instantiate this plugin (0 B GPU allocation).

use crate::ClothPlugin;
use crate::schema::ClothConfig;
use crate::sim::ClothState;
use crate::solve::PANEL_PACKET_WORDS;
use bytemuck::{Pod, Zeroable};
use render::plugin::{
    FrameView, GpuCtx, RenderPassCtx, RenderPlugin, RenderPluginInstance, RenderStage,
};
use serde_json::{Value, json};
use std::mem::size_of;
use std::num::NonZeroU64;
use world::Project;
use world::plugin::{PluginId, PluginState};

const PANEL_VERTICES: u32 = 2 * 18 * 36 * 6; // 7,776 vertices per split-leaf panel
const INDEXED_BATCH_VERTICES: u32 = 32 * 3; // 32 faces per draw-range batch
const GARMENT_VERTICES: u32 = 6 * 6 * 6; // 216 vertices per 7x7 cosmetic garment
const DRAPE_WORDS_PER_GARMENT: usize = 100;
const GARMENT_WORDS: usize = 9;
const EMBLEM_WORDS_PER_SLOT: usize = 9; // 36 u32 = 9 vec4u
const INITIAL_SHEET_BUF_BYTES: u64 = 64 * 1024;
const INITIAL_REMAP_BUF_BYTES: u64 = 8 * 1024;
const INITIAL_CURVES_BUF_BYTES: u64 = 8 * 1024;
const INITIAL_DRAW_RANGES_BYTES: u64 = 4 * 1024;
const INITIAL_SHAPE_BUF_BYTES: u64 = 128 * 1024;

/// 80-byte plugin uniform matching `ClothUniform` across all cloth WGSL shaders.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct ClothUniform {
    /// `(time_seconds, dt, tick, alpha)`
    pub clock: [f32; 4],
    /// `(panel_count, sheet_count, garment_count, flags: bit0=reset)`
    pub ids: [u32; 4],
    /// `(scatter_slots, draw_range_count, emblem_count, curve_count)`
    pub params: [u32; 4],
    /// `(eye.x, eye.y, eye.z, 0.0)`
    pub eye: [f32; 4],
    /// `(scatter_slot_stride, 0, 0, 0)`
    pub extra: [u32; 4],
}

const _: () = assert!(size_of::<ClothUniform>() == 80);

/// Embedded native WGSL sources and linked shader builders for all 6 cloth shaders.
pub mod shaders {
    pub const LIGHTING: &str = include_str!("../shaders/lighting.wgsl");
    pub const WARDROBE: &str = include_str!("../shaders/wardrobe.wgsl");
    pub const GARMENTS: &str = include_str!("../shaders/garments.wgsl");
    pub const WOVEN: &str = include_str!("../shaders/woven.wgsl");
    pub const INDEXED: &str = include_str!("../shaders/indexed.wgsl");
    pub const SCATTER: &str = include_str!("../shaders/scatter.wgsl");

    pub fn link_draw(src: &str) -> String {
        let mut combined = String::with_capacity(LIGHTING.len() + src.len() + 2);
        combined.push_str(LIGHTING);
        combined.push('\n');
        combined.push_str(src);
        render::link_shader(&combined, true)
    }

    /// Return all 6 native WGSL shaders in their exact compiled/linked form for `naga` validation.
    pub fn all_linked_shaders() -> [(&'static str, String); 6] {
        [
            ("lighting.wgsl", render::link_shader(LIGHTING, true)),
            ("wardrobe.wgsl", WARDROBE.to_string()),
            ("scatter.wgsl", SCATTER.to_string()),
            ("garments.wgsl", link_draw(GARMENTS)),
            ("woven.wgsl", link_draw(WOVEN)),
            ("indexed.wgsl", link_draw(INDEXED)),
        ]
    }
}

impl RenderPlugin for ClothPlugin {
    fn id(&self) -> PluginId {
        "cloth"
    }

    fn stages(&self) -> &'static [RenderStage] {
        &[RenderStage::VertexDeform, RenderStage::Opaque]
    }

    fn is_active(&self, project: &Project) -> bool {
        ClothConfig::is_project_active(project)
    }

    fn create(
        &self,
        gpu: &GpuCtx<'_>,
        project: &Project,
    ) -> Result<Box<dyn RenderPluginInstance>, String> {
        let instance = ClothRenderInstance::new(gpu, project);
        Ok(Box::new(instance))
    }
}

// ============================================================================
// Bind Group Layout & Buffer Helpers
// ============================================================================

fn bgl_uniform(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: NonZeroU64::new(size_of::<ClothUniform>() as u64),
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

fn create_storage_buffer(
    device: &wgpu::Device,
    label: &str,
    size_bytes: u64,
    rw: bool,
) -> wgpu::Buffer {
    let usage = if rw {
        wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC
    } else {
        wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST
    };
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size_bytes.max(16),
        usage,
        mapped_at_creation: false,
    })
}

fn create_compute_pipeline(
    device: &wgpu::Device,
    label: &str,
    bgl: &wgpu::BindGroupLayout,
    wgsl: &str,
) -> wgpu::ComputePipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(&format!("{label}.layout")),
        bind_group_layouts: &[Some(bgl)],
        immediate_size: 0,
    });
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(wgsl.into()),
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

fn create_opaque_cloth_pipeline(
    gpu: &GpuCtx<'_>,
    label: &str,
    pass_bgl: &wgpu::BindGroupLayout,
    linked_wgsl: &str,
) -> wgpu::RenderPipeline {
    let d = gpu.device;
    let layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(&format!("{label}.layout")),
        bind_group_layouts: &[Some(gpu.frame_bind_group_layout), Some(pass_bgl)],
        immediate_size: 0,
    });
    let module = d.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(linked_wgsl.into()),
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
            strip_index_format: None,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: None, // Cloth is double-sided.
            unclipped_depth: false,
            polygon_mode: wgpu::PolygonMode::Fill,
            conservative: false,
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
            module: &module,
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
    })
}

/// Live WebGPU render instance for `pe-cloth`.
pub struct ClothRenderInstance {
    uniform: wgpu::Buffer,
    max_binding_bytes: u64,
    max_workgroups: u32,
    // Dynamically resizable storage buffers (bounded only by hardware device limits)
    panel_buf: wgpu::Buffer,
    panel_cap: usize,
    sheet_buf: wgpu::Buffer,
    sheet_bytes: u64,
    remap_buf: wgpu::Buffer,
    remap_bytes: u64,
    prints_buf: wgpu::Buffer,
    prints_cap: usize,
    curves_buf: wgpu::Buffer,
    curves_bytes: u64,
    draw_ranges_buf: wgpu::Buffer,
    draw_ranges_bytes: u64,
    rack_buf: wgpu::Buffer,
    drape_buf: wgpu::Buffer,
    garment_cap: usize,
    shape_fallback_buf: wgpu::Buffer,
    shape_bytes: u64,

    // Layouts & pipelines
    wardrobe_bgl: wgpu::BindGroupLayout,
    wardrobe_pipe: wgpu::ComputePipeline,
    wardrobe_bg: wgpu::BindGroup,

    scatter_bgl: wgpu::BindGroupLayout,
    scatter_pipe: wgpu::ComputePipeline,
    scatter_fallback_bg: wgpu::BindGroup,

    woven_bgl: wgpu::BindGroupLayout,
    woven_pipe: wgpu::RenderPipeline,
    woven_bg: wgpu::BindGroup,

    indexed_bgl: wgpu::BindGroupLayout,
    indexed_pipe: wgpu::RenderPipeline,
    indexed_bg: wgpu::BindGroup,

    garments_bgl: wgpu::BindGroupLayout,
    garments_pipe: wgpu::RenderPipeline,
    garments_bg: wgpu::BindGroup,

    // Current frame active counts
    panel_count: u32,
    sheet_count: u32,
    garment_count: u32,
    scatter_slots: u32,
    scatter_slot_stride: u32,
    scatter_total_verts: u32,
    draw_range_count: u32,
    emblem_count: u32,
    curve_count: u32,
}

impl ClothRenderInstance {
    pub fn new(gpu: &GpuCtx<'_>, _project: &Project) -> Self {
        let d = gpu.device;
        let limits = d.limits();
        let max_binding_bytes =
            (limits.max_storage_buffer_binding_size as u64).min(limits.max_buffer_size);
        let max_workgroups = limits.max_compute_workgroups_per_dimension.max(1);
        let cs = wgpu::ShaderStages::COMPUTE;
        let vf = wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT;
        let fr = wgpu::ShaderStages::FRAGMENT;
        let vr = wgpu::ShaderStages::VERTEX;

        let uniform = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pe-cloth.uniform"),
            size: size_of::<ClothUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let panel_cap = 4usize;
        let sheet_bytes = INITIAL_SHEET_BUF_BYTES.min(max_binding_bytes);
        let remap_bytes = INITIAL_REMAP_BUF_BYTES.min(max_binding_bytes);
        let prints_cap = 4usize;
        let curves_bytes = INITIAL_CURVES_BUF_BYTES.min(max_binding_bytes);
        let draw_ranges_bytes = INITIAL_DRAW_RANGES_BYTES.min(max_binding_bytes);
        let garment_cap = 16usize;
        let shape_bytes = INITIAL_SHAPE_BUF_BYTES.min(max_binding_bytes);

        let panel_buf = create_storage_buffer(
            d,
            "pe-cloth.panels",
            (panel_cap * PANEL_PACKET_WORDS * 16) as u64,
            false,
        );
        let sheet_buf = create_storage_buffer(d, "pe-cloth.sheets", sheet_bytes, false);
        let remap_buf = create_storage_buffer(d, "pe-cloth.remap", remap_bytes, false);
        let prints_buf = create_storage_buffer(
            d,
            "pe-cloth.prints",
            (prints_cap * EMBLEM_WORDS_PER_SLOT * 16) as u64,
            false,
        );
        let curves_buf = create_storage_buffer(d, "pe-cloth.curves", curves_bytes, false);
        let draw_ranges_buf =
            create_storage_buffer(d, "pe-cloth.draw_ranges", draw_ranges_bytes, false);
        let rack_buf = create_storage_buffer(
            d,
            "pe-cloth.rack",
            (garment_cap * GARMENT_WORDS * 16) as u64,
            false,
        );
        let drape_buf = create_storage_buffer(
            d,
            "pe-cloth.drape",
            (garment_cap * DRAPE_WORDS_PER_GARMENT * 16) as u64,
            true,
        );
        let shape_fallback_buf =
            create_storage_buffer(d, "pe-cloth.shape_fallback", shape_bytes, true);

        // 1. wardrobe compute
        let wardrobe_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-cloth.wardrobe.bgl"),
            entries: &[
                bgl_uniform(0, cs),
                bgl_storage(1, cs, true),
                bgl_storage(2, cs, false),
            ],
        });
        let wardrobe_pipe =
            create_compute_pipeline(d, "pe-cloth.wardrobe", &wardrobe_bgl, shaders::WARDROBE);
        let wardrobe_bg = Self::build_wardrobe_bg(d, &wardrobe_bgl, &uniform, &rack_buf, &drape_buf);

        // 2. scatter compute
        let scatter_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-cloth.scatter.bgl"),
            entries: &[
                bgl_uniform(0, cs),
                bgl_storage(1, cs, true),
                bgl_storage(2, cs, true),
                bgl_storage(3, cs, false),
                bgl_storage(4, cs, true),
            ],
        });
        let scatter_pipe =
            create_compute_pipeline(d, "pe-cloth.scatter", &scatter_bgl, shaders::SCATTER);
        let scatter_fallback_bg = Self::build_scatter_bg(
            d,
            &scatter_bgl,
            &uniform,
            &sheet_buf,
            &remap_buf,
            &shape_fallback_buf,
            &curves_buf,
        );

        // 3. woven opaque draw
        let woven_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-cloth.woven.bgl"),
            entries: &[bgl_uniform(0, vf), bgl_storage(1, vf, true)],
        });
        let woven_pipe = create_opaque_cloth_pipeline(
            gpu,
            "pe-cloth.woven",
            &woven_bgl,
            &shaders::link_draw(shaders::WOVEN),
        );
        let woven_bg = Self::build_woven_bg(d, &woven_bgl, &uniform, &panel_buf);

        // 4. indexed opaque draw
        let indexed_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-cloth.indexed.bgl"),
            entries: &[
                bgl_uniform(0, vf),
                bgl_storage(1, vf, true),
                bgl_storage(2, vr, true),
                bgl_storage(3, fr, true),
                bgl_storage(4, vr, true),
                bgl_storage(5, vr, true),
            ],
        });
        let indexed_pipe = create_opaque_cloth_pipeline(
            gpu,
            "pe-cloth.indexed",
            &indexed_bgl,
            &shaders::link_draw(shaders::INDEXED),
        );
        let indexed_bg = Self::build_indexed_bg(
            d,
            &indexed_bgl,
            &uniform,
            &sheet_buf,
            &remap_buf,
            &prints_buf,
            &curves_buf,
            &draw_ranges_buf,
        );

        // 5. garments opaque draw
        let garments_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pe-cloth.garments.bgl"),
            entries: &[
                bgl_uniform(0, vf),
                bgl_storage(1, vf, true),
                bgl_storage(2, vr, true),
            ],
        });
        let garments_pipe = create_opaque_cloth_pipeline(
            gpu,
            "pe-cloth.garments",
            &garments_bgl,
            &shaders::link_draw(shaders::GARMENTS),
        );
        let garments_bg =
            Self::build_garments_bg(d, &garments_bgl, &uniform, &rack_buf, &drape_buf);

        Self {
            uniform,
            max_binding_bytes,
            max_workgroups,
            panel_buf,
            panel_cap,
            sheet_buf,
            sheet_bytes,
            remap_buf,
            remap_bytes,
            prints_buf,
            prints_cap,
            curves_buf,
            curves_bytes,
            draw_ranges_buf,
            draw_ranges_bytes,
            rack_buf,
            drape_buf,
            garment_cap,
            shape_fallback_buf,
            shape_bytes,
            wardrobe_bgl,
            wardrobe_pipe,
            wardrobe_bg,
            scatter_bgl,
            scatter_pipe,
            scatter_fallback_bg,
            woven_bgl,
            woven_pipe,
            woven_bg,
            indexed_bgl,
            indexed_pipe,
            indexed_bg,
            garments_bgl,
            garments_pipe,
            garments_bg,
            panel_count: 0,
            sheet_count: 0,
            garment_count: 0,
            scatter_slots: 0,
            scatter_slot_stride: 0,
            scatter_total_verts: 0,
            draw_range_count: 0,
            emblem_count: 0,
            curve_count: 0,
        }
    }

    fn build_wardrobe_bg(
        d: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        uniform: &wgpu::Buffer,
        rack: &wgpu::Buffer,
        drape: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-cloth.wardrobe.bg"),
            layout,
            entries: &[bg_buf(0, uniform), bg_buf(1, rack), bg_buf(2, drape)],
        })
    }

    fn build_scatter_bg(
        d: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        uniform: &wgpu::Buffer,
        sheet: &wgpu::Buffer,
        remap: &wgpu::Buffer,
        shape: &wgpu::Buffer,
        curves: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-cloth.scatter.bg"),
            layout,
            entries: &[
                bg_buf(0, uniform),
                bg_buf(1, sheet),
                bg_buf(2, remap),
                bg_buf(3, shape),
                bg_buf(4, curves),
            ],
        })
    }

    fn build_woven_bg(
        d: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        uniform: &wgpu::Buffer,
        panel: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-cloth.woven.bg"),
            layout,
            entries: &[bg_buf(0, uniform), bg_buf(1, panel)],
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn build_indexed_bg(
        d: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        uniform: &wgpu::Buffer,
        sheet: &wgpu::Buffer,
        remap: &wgpu::Buffer,
        prints: &wgpu::Buffer,
        curves: &wgpu::Buffer,
        draw_ranges: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-cloth.indexed.bg"),
            layout,
            entries: &[
                bg_buf(0, uniform),
                bg_buf(1, sheet),
                bg_buf(2, remap),
                bg_buf(3, prints),
                bg_buf(4, curves),
                bg_buf(5, draw_ranges),
            ],
        })
    }

    fn build_garments_bg(
        d: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        uniform: &wgpu::Buffer,
        rack: &wgpu::Buffer,
        drape: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pe-cloth.garments.bg"),
            layout,
            entries: &[bg_buf(0, uniform), bg_buf(1, rack), bg_buf(2, drape)],
        })
    }

    fn grow_bytes(&self, current: u64, needed: u64) -> u64 {
        let clamped = needed.min(self.max_binding_bytes);
        if clamped <= current {
            return current;
        }
        clamped
            .next_power_of_two()
            .min(self.max_binding_bytes)
            .max(clamped)
            .next_multiple_of(16)
            .min(self.max_binding_bytes)
    }

    fn ensure_capacities(&mut self, d: &wgpu::Device, cloth: &ClothState) {
        let mut rebuild_woven = false;
        let mut rebuild_indexed = false;
        let mut rebuild_scatter = false;
        let mut rebuild_wardrobe = false;

        let max_panels_hw = (self.max_binding_bytes / (PANEL_PACKET_WORDS as u64 * 16)) as usize;
        let needed_panels = cloth.panel_packets.len().min(max_panels_hw);
        if needed_panels > self.panel_cap {
            self.panel_cap = needed_panels
                .next_power_of_two()
                .min(max_panels_hw)
                .max(needed_panels);
            self.panel_buf = create_storage_buffer(
                d,
                "pe-cloth.panels",
                (self.panel_cap * PANEL_PACKET_WORDS * 16) as u64,
                false,
            );
            rebuild_woven = true;
        }

        let needed_sheet_bytes = (cloth.indexed.gpu_words.len() as u64).saturating_mul(16);
        let next_sheet_bytes = self.grow_bytes(self.sheet_bytes, needed_sheet_bytes);
        if next_sheet_bytes > self.sheet_bytes {
            self.sheet_bytes = next_sheet_bytes;
            self.sheet_buf = create_storage_buffer(d, "pe-cloth.sheets", self.sheet_bytes, false);
            rebuild_indexed = true;
            rebuild_scatter = true;
        }

        let needed_remap_bytes =
            (cloth.indexed.scatter_gpu_words.len() as u64).saturating_mul(16);
        let next_remap_bytes = self.grow_bytes(self.remap_bytes, needed_remap_bytes);
        if next_remap_bytes > self.remap_bytes {
            self.remap_bytes = next_remap_bytes;
            self.remap_buf = create_storage_buffer(d, "pe-cloth.remap", self.remap_bytes, false);
            rebuild_indexed = true;
            rebuild_scatter = true;
        }

        let needed_shape_bytes = (cloth.indexed.scatter_total_verts as u64)
            .saturating_mul(4)
            .saturating_mul(16);
        let next_shape_bytes = self.grow_bytes(self.shape_bytes, needed_shape_bytes);
        if next_shape_bytes > self.shape_bytes {
            self.shape_bytes = next_shape_bytes;
            self.shape_fallback_buf =
                create_storage_buffer(d, "pe-cloth.shape_fallback", self.shape_bytes, true);
            rebuild_scatter = true;
        }

        let max_prints_hw = (self.max_binding_bytes / (EMBLEM_WORDS_PER_SLOT as u64 * 16)) as usize;
        let needed_prints = cloth.indexed.emblems.len().min(max_prints_hw);
        if needed_prints > self.prints_cap {
            self.prints_cap = needed_prints
                .next_power_of_two()
                .min(max_prints_hw)
                .max(needed_prints);
            self.prints_buf = create_storage_buffer(
                d,
                "pe-cloth.prints",
                (self.prints_cap * EMBLEM_WORDS_PER_SLOT * 16) as u64,
                false,
            );
            rebuild_indexed = true;
        }

        let needed_curves_bytes =
            (cloth.indexed.edge_curves.gpu_words.len() as u64).saturating_mul(16);
        let next_curves_bytes = self.grow_bytes(self.curves_bytes, needed_curves_bytes);
        if next_curves_bytes > self.curves_bytes {
            self.curves_bytes = next_curves_bytes;
            self.curves_buf =
                create_storage_buffer(d, "pe-cloth.curves", self.curves_bytes, false);
            rebuild_indexed = true;
            rebuild_scatter = true;
        }

        let needed_ranges_bytes = (cloth.indexed.draw_ranges.len() as u64).saturating_mul(8);
        let next_ranges_bytes = self.grow_bytes(self.draw_ranges_bytes, needed_ranges_bytes);
        if next_ranges_bytes > self.draw_ranges_bytes {
            self.draw_ranges_bytes = next_ranges_bytes;
            self.draw_ranges_buf =
                create_storage_buffer(d, "pe-cloth.draw_ranges", self.draw_ranges_bytes, false);
            rebuild_indexed = true;
        }

        let max_garments_hw = (self.max_binding_bytes / (DRAPE_WORDS_PER_GARMENT as u64 * 16))
            .min(self.max_workgroups as u64) as usize;
        let needed_garments = cloth.garment_packets.len().min(max_garments_hw);
        if needed_garments > self.garment_cap {
            self.garment_cap = needed_garments
                .next_power_of_two()
                .min(max_garments_hw)
                .max(needed_garments);
            self.rack_buf = create_storage_buffer(
                d,
                "pe-cloth.rack",
                (self.garment_cap * GARMENT_WORDS * 16) as u64,
                false,
            );
            self.drape_buf = create_storage_buffer(
                d,
                "pe-cloth.drape",
                (self.garment_cap * DRAPE_WORDS_PER_GARMENT * 16) as u64,
                true,
            );
            rebuild_wardrobe = true;
        }

        if rebuild_woven {
            self.woven_bg = Self::build_woven_bg(d, &self.woven_bgl, &self.uniform, &self.panel_buf);
        }
        if rebuild_indexed {
            self.indexed_bg = Self::build_indexed_bg(
                d,
                &self.indexed_bgl,
                &self.uniform,
                &self.sheet_buf,
                &self.remap_buf,
                &self.prints_buf,
                &self.curves_buf,
                &self.draw_ranges_buf,
            );
        }
        if rebuild_scatter {
            self.scatter_fallback_bg = Self::build_scatter_bg(
                d,
                &self.scatter_bgl,
                &self.uniform,
                &self.sheet_buf,
                &self.remap_buf,
                &self.shape_fallback_buf,
                &self.curves_buf,
            );
        }
        if rebuild_wardrobe {
            self.wardrobe_bg = Self::build_wardrobe_bg(
                d,
                &self.wardrobe_bgl,
                &self.uniform,
                &self.rack_buf,
                &self.drape_buf,
            );
            self.garments_bg = Self::build_garments_bg(
                d,
                &self.garments_bgl,
                &self.uniform,
                &self.rack_buf,
                &self.drape_buf,
            );
        }
    }
}

impl RenderPluginInstance for ClothRenderInstance {
    fn id(&self) -> PluginId {
        "cloth"
    }

    fn stages(&self) -> &'static [RenderStage] {
        &[RenderStage::VertexDeform, RenderStage::Opaque]
    }

    fn prepare(&mut self, gpu: &GpuCtx<'_>, sim: Option<&dyn PluginState>, frame: &FrameView<'_>) {
        let Some(cloth) = sim.and_then(|s| s.as_any().downcast_ref::<ClothState>()) else {
            self.panel_count = 0;
            self.sheet_count = 0;
            self.garment_count = 0;
            self.scatter_slots = 0;
            self.scatter_slot_stride = 0;
            self.scatter_total_verts = 0;
            self.draw_range_count = 0;
            self.emblem_count = 0;
            self.curve_count = 0;
            return;
        };

        self.ensure_capacities(gpu.device, cloth);

        let panel_n = cloth.panel_packets.len().min(self.panel_cap);
        let sheet_word_n = cloth
            .indexed
            .gpu_words
            .len()
            .min((self.sheet_bytes / 16) as usize);
        let sheet_n = cloth
            .indexed
            .sheet_bases
            .iter()
            .take_while(|&&b| (b as usize) < sheet_word_n)
            .count();
        let garment_n = cloth
            .garment_packets
            .len()
            .min(self.garment_cap)
            .min(self.max_workgroups as usize);
        let remap_word_n = cloth
            .indexed
            .scatter_gpu_words
            .len()
            .min((self.remap_bytes / 16) as usize);
        let draw_range_n = cloth
            .indexed
            .draw_ranges
            .len()
            .min((self.draw_ranges_bytes / 8) as usize);
        let emblem_n = cloth.indexed.emblems.len().min(self.prints_cap);
        let curve_word_n = cloth
            .indexed
            .edge_curves
            .gpu_words
            .len()
            .min((self.curves_bytes / 16) as usize);

        self.panel_count = panel_n as u32;
        self.sheet_count = sheet_n as u32;
        self.garment_count = garment_n as u32;
        self.scatter_slots = if remap_word_n >= cloth.indexed.scatter_gpu_words.len() {
            cloth.indexed.scatter_slots
        } else {
            0
        };
        self.scatter_slot_stride = cloth.indexed.scatter_slot_stride;
        self.scatter_total_verts = if self.scatter_slots > 0 {
            cloth.indexed.scatter_total_verts
        } else {
            0
        };
        self.draw_range_count = draw_range_n as u32;
        self.emblem_count = emblem_n as u32;
        self.curve_count = if curve_word_n >= cloth.indexed.edge_curves.gpu_words.len() {
            cloth.indexed.edge_curves.slots.len() as u32
        } else {
            0
        };

        let u = ClothUniform {
            clock: [frame.time_seconds, frame.dt, frame.tick as f32, frame.alpha],
            ids: [
                self.panel_count,
                self.sheet_count,
                self.garment_count,
                u32::from(frame.reset || frame.camera_cut),
            ],
            params: [
                self.scatter_slots,
                self.draw_range_count,
                self.emblem_count,
                self.curve_count,
            ],
            eye: [frame.eye.x, frame.eye.y, frame.eye.z, 0.0],
            extra: [self.scatter_slot_stride, 0, 0, 0],
        };
        gpu.queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&u));

        if panel_n > 0 {
            gpu.queue.write_buffer(
                &self.panel_buf,
                0,
                bytemuck::cast_slice(&cloth.panel_packets[..panel_n]),
            );
        }
        if sheet_word_n > 0 {
            gpu.queue.write_buffer(
                &self.sheet_buf,
                0,
                bytemuck::cast_slice(&cloth.indexed.gpu_words[..sheet_word_n]),
            );
        }
        if remap_word_n > 0 && self.scatter_slots > 0 {
            gpu.queue.write_buffer(
                &self.remap_buf,
                0,
                bytemuck::cast_slice(&cloth.indexed.scatter_gpu_words[..remap_word_n]),
            );
        }
        if emblem_n > 0 {
            gpu.queue.write_buffer(
                &self.prints_buf,
                0,
                bytemuck::cast_slice(&cloth.indexed.emblems[..emblem_n]),
            );
        }
        if curve_word_n > 0 && self.curve_count > 0 {
            gpu.queue.write_buffer(
                &self.curves_buf,
                0,
                bytemuck::cast_slice(&cloth.indexed.edge_curves.gpu_words[..curve_word_n]),
            );
        }
        if draw_range_n > 0 {
            gpu.queue.write_buffer(
                &self.draw_ranges_buf,
                0,
                bytemuck::cast_slice(&cloth.indexed.draw_ranges[..draw_range_n]),
            );
        }
        if garment_n > 0 {
            gpu.queue.write_buffer(
                &self.rack_buf,
                0,
                bytemuck::cast_slice(&cloth.garment_packets[..garment_n]),
            );
        }
    }

    fn encode(
        &mut self,
        stage: RenderStage,
        encoder: &mut wgpu::CommandEncoder,
        ctx: &RenderPassCtx<'_>,
    ) {
        match stage {
            RenderStage::VertexDeform => {
                if self.garment_count > 0 {
                    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                        label: Some("pe-cloth.wardrobe"),
                        timestamp_writes: None,
                    });
                    pass.set_pipeline(&self.wardrobe_pipe);
                    pass.set_bind_group(0, &self.wardrobe_bg, &[]);
                    pass.dispatch_workgroups(self.garment_count.min(self.max_workgroups), 1, 1);
                }
                if self.scatter_slots > 0 && self.sheet_count > 0 && self.scatter_total_verts > 0 {
                    let required_bytes = (self.scatter_total_verts as u64)
                        .saturating_mul(4)
                        .saturating_mul(16);
                    let custom_bg = ctx
                        .vertex_delta_buffer
                        .filter(|b| b.size() >= required_bytes)
                        .map(|delta_buf| {
                            Self::build_scatter_bg(
                                ctx.device,
                                &self.scatter_bgl,
                                &self.uniform,
                                &self.sheet_buf,
                                &self.remap_buf,
                                delta_buf,
                                &self.curves_buf,
                            )
                        });
                    if custom_bg.is_some() || self.shape_bytes >= required_bytes {
                        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                            label: Some("pe-cloth.scatter"),
                            timestamp_writes: None,
                        });
                        pass.set_pipeline(&self.scatter_pipe);
                        pass.set_bind_group(
                            0,
                            custom_bg.as_ref().unwrap_or(&self.scatter_fallback_bg),
                            &[],
                        );
                        let groups = self
                            .scatter_total_verts
                            .div_ceil(64)
                            .min(self.max_workgroups);
                        pass.dispatch_workgroups(groups, 1, 1);
                    }
                }
            }
            RenderStage::Opaque => {
                if self.panel_count == 0
                    && self.draw_range_count == 0
                    && self.garment_count == 0
                {
                    return;
                }
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("pe-cloth.opaque"),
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

                if self.panel_count > 0 {
                    pass.set_pipeline(&self.woven_pipe);
                    pass.set_bind_group(0, ctx.frame_bind_group, &[]);
                    pass.set_bind_group(1, &self.woven_bg, &[]);
                    pass.draw(0..PANEL_VERTICES, 0..self.panel_count);
                }
                if self.draw_range_count > 0 && self.sheet_count > 0 {
                    pass.set_pipeline(&self.indexed_pipe);
                    pass.set_bind_group(0, ctx.frame_bind_group, &[]);
                    pass.set_bind_group(1, &self.indexed_bg, &[]);
                    pass.draw(0..INDEXED_BATCH_VERTICES, 0..self.draw_range_count);
                }
                if self.garment_count > 0 {
                    pass.set_pipeline(&self.garments_pipe);
                    pass.set_bind_group(0, ctx.frame_bind_group, &[]);
                    pass.set_bind_group(1, &self.garments_bg, &[]);
                    pass.draw(0..GARMENT_VERTICES, 0..self.garment_count);
                }
            }
            _ => {}
        }
    }

    fn report(&self) -> Value {
        let bytes = self.uniform.size()
            + self.panel_buf.size()
            + self.sheet_buf.size()
            + self.remap_buf.size()
            + self.prints_buf.size()
            + self.curves_buf.size()
            + self.draw_ranges_buf.size()
            + self.rack_buf.size()
            + self.drape_buf.size()
            + self.shape_fallback_buf.size();
        json!({
            "panels": self.panel_count,
            "sheets": self.sheet_count,
            "garments": self.garment_count,
            "drawRanges": self.draw_range_count,
            "scatterSlots": self.scatter_slots,
            "emblems": self.emblem_count,
            "curves": self.curve_count,
            "buffersBytes": bytes,
        })
    }
}
