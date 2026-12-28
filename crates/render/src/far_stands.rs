//! Models of cells that are not live. Every distinct static tree of the world
//! gets pictures of itself from the directions above its horizon, drawn here
//! from the meshes that live cells use, so nothing is downloaded for them.
//! Where it stands follows from the catalogue. Near enough to see past the
//! texels of a picture, the planner places the model itself.
use super::*;
use crate::lamps::reach::Wall;
use crate::visual::cells::{Beyond, ViewPiece, handover, leaving};
pub(super) use art::visual::wind::effective_wind;
use art::visual::wind::Wind;
use std::collections::HashMap;
#[path = "far_casts.rs"]
pub(super) mod casts;
use world::levels::stream::far::{self, Stand};

/// Pictures along each edge of the sheet. Match far_views.wgsl.
const FRAMES: u32 = 8;
const LEVELS: u32 = 6;
/// Models drawn as pictures at once.
const MOST: usize = 1 << 20;
/// Bytes of all pictures.
pub(super) const BUDGET: u64 = 64 << 20;
/// Triangles of the models that stand past the live cells.
const TRIANGLES: usize = 1_500_000;
/// The same in a picture that is path traced, which has no other trees.
const TRACED: usize = 6_000_000;
/// Texels of a picture per pixel of the view at which the model takes over.
const HANDS_OVER: f32 = 0.5;
/// The sheet of bend weights is this much smaller than that of the colours.
const COARSER: u32 = 4;
/// Pictures that wait for the geometry of their models at the same time.
const ASKING: usize = 8;
/// Milliseconds a live frame may spend on finding out what far cells hold,
/// and when most of the view is still missing.
const DERIVE: [f64; 2] = [1., 4.];

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Row {
    at: [f32; 3],
    cell: u32,
    scale: [f32; 3],
    turn: [i16; 4],
}
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct PieceRow {
    place: [f32; 16],
    turn: [f32; 16],
    color: [f32; 4],
    map: [f32; 4],
}

/// What a cell shows from afar: its models, and boxes for the rest.
struct Known {
    stands: Vec<Stand>,
    rest: Vec<f32>,
    /// How much light its models take per metre, and how high they reach.
    shelter: [f32; 2],
    /// Around all its models, from the centre of the cell.
    reach: [Vec3; 2],
}
struct Shape {
    pieces: Vec<ViewPiece>,
    centre: Vec3,
    /// Half the width around the upright axis, and half the height.
    half: [f32; 2],
    triangles: usize,
    /// The wind that moves it, and where it counts from.
    sway: Option<(Wind, Vec3)>,
    /// Most of it casts a shadow.
    casts: bool,
    picture: Option<Picture>,
}
struct Picture {
    edge: u32,
    /// State of the material layers it was drawn with.
    maps: u64,
    bind: w::BindGroup,
}
pub(super) struct Baker {
    paint: RenderPipeline,
    halve: RenderPipeline,
    halve_weight: RenderPipeline,
    halve_color: RenderPipeline,
    look: w::BindGroupLayout,
    repeat: w::Sampler,
    smooth: w::Sampler,
}
/// A cell that shows its models from afar, and how much of them.
struct Shown {
    cell: C3,
    fade: f32,
    shelter: [f32; 2],
    /// Metres of its largest texel.
    texel: f32,
    /// Around its models from its centre, and how many they are.
    reach: [Vec3; 2],
    models: u32,
}
#[derive(Default)]
struct Drawn {
    rows: Option<Buffer>,
    /// Row of each stand of a cell.
    at: HashMap<C3, Vec<u32>>,
    /// Index into `Stands::shown` of the cell of each row.
    homes: Vec<u32>,
    ranges: Vec<(u64, u32, u32)>,
    count: usize,
    /// The `Stands::version` that the rows hold.
    version: u64,
    /// Rows whose model stands too, with their cell.
    models: BTreeSet<(u32, u32)>,
    table: Vec<[f32; 8]>,
    cells: Option<(Buffer, w::BindGroup)>,
}
#[derive(Default)]
pub(super) struct Stands {
    world: Option<Arc<world::levels::stream::World>>,
    /// Where the eye was when the cells in reach were listed.
    at: Option<[i32; 3]>,
    /// Cells in reach, nearest first, and the last ones not yet derived.
    ring: Vec<C3>,
    missing: Vec<C3>,
    /// Where the picture can stand soon, the cells there that are not yet derived, nearest last,
    /// and the looks that the others show.
    ahead: Vec<C3>,
    later: Vec<C3>,
    soon: BTreeSet<u64>,
    /// Whether any cell can hold a lamp, and where the eye was when the
    /// lamps were told which cells count.
    shines: bool,
    lit: Option<[i32; 3]>,
    /// Whether the light of those lamps still spreads outwards.
    spreads: bool,
    known: HashMap<C3, Known>,
    /// By look. `None` for one that no picture can show.
    shapes: HashMap<u64, Option<Shape>>,
    baker: Option<Baker>,
    /// What the lists below follow from.
    key: u64,
    /// Copies of each look in reach.
    copies: BTreeMap<u64, usize>,
    /// Pages of the models that the next pictures show.
    pages: Vec<u32>,
    shown: Vec<Shown>,
    index: HashMap<C3, usize>,
    /// Counts the changes of `shown` that are more than a fade.
    version: u64,
    /// `HANDS_OVER`, or less where too many models would stand.
    near: f32,
    /// Trees nearer than that, as an index into `shown` and one into its stands.
    close: Vec<(usize, usize)>,
    /// What the cells of those trees hold.
    held: HashMap<C3, Arc<world::levels::stream::Content>>,
    drawn: Drawn,
    casts: casts::Casts,
    /// Counts the pictures that were drawn.
    painted: u64,
    /// Cell at the origin of the frame, and metres of a cell.
    origin: C3,
    size: i64,
    /// The next frame is for the path tracer: models as far as they go.
    pub(super) all: bool,
}

fn uniform_entry(binding: u32, dynamic: bool) -> w::BindGroupLayoutEntry {
    w::BindGroupLayoutEntry {
        binding,
        visibility: w::ShaderStages::VERTEX_FRAGMENT,
        ty: w::BindingType::Buffer { ty: w::BufferBindingType::Uniform, has_dynamic_offset: dynamic, min_binding_size: None },
        count: None,
    }
}
pub(super) fn texture_entry(binding: u32, view_dimension: w::TextureViewDimension) -> w::BindGroupLayoutEntry {
    w::BindGroupLayoutEntry {
        binding,
        visibility: w::ShaderStages::FRAGMENT,
        ty: w::BindingType::Texture { sample_type: w::TextureSampleType::Float { filterable: true }, view_dimension, multisampled: false },
        count: None,
    }
}
pub(super) fn sampler_entry(binding: u32) -> w::BindGroupLayoutEntry {
    w::BindGroupLayoutEntry {
        binding,
        visibility: w::ShaderStages::FRAGMENT,
        ty: w::BindingType::Sampler(w::SamplerBindingType::Filtering),
        count: None,
    }
}
/// The cells a stand belongs to, and the pictures of its look.
pub(super) fn layouts(d: &Device) -> [w::BindGroupLayout; 2] {
    let make = |entries: &[w::BindGroupLayoutEntry]| d.create_bind_group_layout(&w::BindGroupLayoutDescriptor { label: Some("far models"), entries });
    let cells = w::BindGroupLayoutEntry {
        binding: 0,
        visibility: w::ShaderStages::VERTEX,
        ty: w::BindingType::Buffer { ty: w::BufferBindingType::Storage { read_only: true }, has_dynamic_offset: false, min_binding_size: None },
        count: None,
    };
    let flat = w::TextureViewDimension::D2;
    [make(&[cells]), make(&[uniform_entry(0, false), texture_entry(1, flat), texture_entry(2, flat), sampler_entry(3), texture_entry(4, flat)])]
}
pub(super) const ROW: w::VertexBufferLayout<'static> = w::VertexBufferLayout {
    array_stride: std::mem::size_of::<Row>() as u64,
    step_mode: w::VertexStepMode::Instance,
    attributes: &w::vertex_attr_array![0 => Float32x3, 1 => Uint32, 2 => Float32x3, 3 => Snorm16x4],
};

/// Bytes of the sheets of a look with their smaller levels.
pub(super) fn bytes(edge: u32) -> u64 {
    let sheet = u64::from(edge * FRAMES).pow(2) * 4 * 4 / 3;
    sheet + sheet / 4 + u64::from(edge * FRAMES / COARSER).pow(2) * 2
}

/// The wind that moves a model, and where on it that counts from. All pieces
/// share the gust of the largest one that bends. How much stronger or weaker
/// each of them moves is in the weights of its picture.
pub(super) fn sway(pieces: &[ViewPiece]) -> Option<(Wind, Vec3)> {
    let bends = || pieces.iter().filter_map(|p| Some((p, p.wind?)));
    let (p, wind) = bends().max_by_key(|(p, _)| p.indices.len())?;
    let amplitude = bends().map(|(_, w)| w.amplitude).fold(0., f32::max);
    Some((Wind { amplitude, ..wind }, p.place.w_axis.truncate()))
}

impl Shape {
    fn new(pieces: Vec<ViewPiece>) -> Option<Self> {
        let corners = || {
            pieces.iter().flat_map(|p| {
                (0..8).map(|k| {
                    let pick = |i: usize| if k >> i & 1 == 0 { p.min[i] } else { p.max[i] };
                    p.place.transform_point3(Vec3::new(pick(0), pick(1), pick(2)))
                })
            })
        };
        let lo = corners().reduce(Vec3::min)?;
        let hi = corners().reduce(Vec3::max)?;
        let centre = (lo + hi) * 0.5;
        let wide = corners().map(|p| (p - centre).with_y(0.).length()).fold(0., f32::max);
        let half = [wide.max(1e-3), ((hi.y - lo.y) * 0.5).max(1e-3)];
        let triangles = pieces.iter().map(|p| p.indices.len() / 3).sum();
        let sway = sway(&pieces);
        let casts = pieces.iter().filter(|p| p.casts).map(|p| p.indices.len() / 3).sum::<usize>() * 2 > triangles;
        (centre.is_finite() && half.iter().all(|v| v.is_finite())).then_some(Self { pieces, centre, half, triangles, sway, casts, picture: None })
    }
    /// What its layers have loaded. `None` until all of them have something.
    fn maps(&self, materials: &crate::materials::Materials) -> Option<u64> {
        let rows = self.pieces.iter().filter_map(|p| p.texture).map(|t| materials.base(t).map(|v| v.map(f32::to_bits)));
        Some(hash(&rows.collect::<Option<Vec<_>>>()?))
    }
    /// Texels of a picture per pixel, seen from `metres` away.
    fn texels(&self, edge: u32, metres: f32, scale: f32, px: f32) -> f32 {
        edge as f32 * metres / (2. * self.half[1] * scale.max(1e-3) * px.max(1.))
    }
}

impl Baker {
    pub(super) fn new(d: &Device) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        return crate::pipeline_batch::together(d, || Self::make(d));
        #[cfg(target_arch = "wasm32")]
        Self::make(d)
    }

    fn make(d: &Device) -> Self {
        let module = crate::gpu::module(d, "far pictures", crate::gpu::shader_source::far_bake());
        let group = |entries: &[w::BindGroupLayoutEntry]| d.create_bind_group_layout(&w::BindGroupLayoutDescriptor { label: Some("far pictures"), entries });
        let vertices = w::BindGroupLayoutEntry {
            binding: 60,
            visibility: w::ShaderStages::VERTEX,
            ty: w::BindingType::Buffer { ty: w::BufferBindingType::Storage { read_only: true }, has_dynamic_offset: false, min_binding_size: None },
            count: None,
        };
        let look = group(&[uniform_entry(0, false), uniform_entry(1, true), texture_entry(2, w::TextureViewDimension::D2Array), sampler_entry(3), vertices]);
        let finer = group(&[texture_entry(0, w::TextureViewDimension::D2)]);
        let plain = TextureFormat::Rgba8Unorm;
        let make = |vs: &'static str, fs: &'static str, group: &w::BindGroupLayout, formats: &[TextureFormat], deep: bool| {
            let layout = d.create_pipeline_layout(&w::PipelineLayoutDescriptor { label: Some(fs), bind_group_layouts: &[Some(group)], immediate_size: 0 });
            let targets = formats.iter().map(|&format| Some(w::ColorTargetState { format, blend: None, write_mask: w::ColorWrites::ALL })).collect::<Vec<_>>();
            let recipe = format!("far_bake:{vs}:{fs}:{formats:?}:{deep}");
            crate::gpu::render(d, &module, recipe, move |d, module| {
                d.create_render_pipeline(&w::RenderPipelineDescriptor {
                    label: Some(fs),
                    layout: Some(&layout),
                    vertex: w::VertexState { module, entry_point: Some(vs), compilation_options: Default::default(), buffers: &[] },
                    primitive: w::PrimitiveState { cull_mode: None, ..Default::default() },
                    depth_stencil: deep.then(|| w::DepthStencilState {
                        format: TextureFormat::Depth32Float,
                        depth_write_enabled: Some(true),
                        depth_compare: Some(w::CompareFunction::Greater),
                        stencil: Default::default(),
                        bias: Default::default(),
                    }),
                    multisample: Default::default(),
                    fragment: Some(w::FragmentState { module, entry_point: Some(fs), compilation_options: Default::default(), targets: &targets }),
                    multiview_mask: None,
                    cache: None,
                })
            })
        };
        let sampler = |mode| {
            d.create_sampler(&w::SamplerDescriptor {
                label: Some("far pictures"),
                address_mode_u: mode,
                address_mode_v: mode,
                mag_filter: w::FilterMode::Linear,
                min_filter: w::FilterMode::Linear,
                mipmap_filter: w::MipmapFilterMode::Linear,
                ..Default::default()
            })
        };
        Self {
            paint: make("model", "paint", &look, &[plain, plain, TextureFormat::Rg8Unorm], true),
            halve: make("whole", "halve", &finer, &[plain], false),
            halve_weight: make("whole", "halve", &finer, &[TextureFormat::Rg8Unorm], false),
            halve_color: make("whole", "halve_color", &finer, &[plain], false),
            look,
            repeat: sampler(w::AddressMode::Repeat),
            smooth: sampler(w::AddressMode::ClampToEdge),
        }
    }

    fn bake(&self, d: &Device, q: &w::Queue, visuals: &crate::visual::Visuals, colors: &w::TextureView, shape: &Shape, edge: u32) -> w::BindGroup {
        let sheet = |label, size: u32, levels, format, usage| {
            d.create_texture(&w::TextureDescriptor {
                label: Some(label),
                size: w::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
                mip_level_count: levels,
                sample_count: 1,
                dimension: w::TextureDimension::D2,
                format,
                usage: w::TextureUsages::RENDER_ATTACHMENT | usage,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
        };
        let size = edge * FRAMES;
        let (read, none) = (w::TextureUsages::TEXTURE_BINDING, w::TextureUsages::empty());
        let color = sheet("far colours", size, LEVELS, TextureFormat::Rgba8Unorm, read);
        // One level smaller than the colours, which hold the outline.
        let form = sheet("far shapes", size / 2, LEVELS - 1, TextureFormat::Rgba8Unorm, read);
        let full = sheet("far shapes, full size", size, 1, TextureFormat::Rgba8Unorm, read);
        // How far wind moves what shows, and the cover.
        let weight = sheet("far weights", size, COARSER.ilog2(), TextureFormat::Rg8Unorm, read);
        let depth = sheet("far depth", size, 1, TextureFormat::Depth32Float, none);
        let level = |t: &w::Texture, mip| {
            t.create_view(&w::TextureViewDescriptor { base_mip_level: mip, mip_level_count: Some(1), ..Default::default() })
        };
        let whole = |t: &w::Texture| t.create_view(&Default::default());
        let (wind, from) = shape.sway.unwrap_or((Wind { amplitude: 0., flutter: 0., frequency: 0. }, Vec3::ZERO));
        let look: [f32; 12] = [
            shape.centre.x, shape.centre.y, shape.centre.z, shape.half[0].hypot(shape.half[1]),
            shape.half[0], shape.half[1], edge as f32, wind.frequency,
            from.x, from.y, from.z, wind.amplitude,
        ];
        let look = upload(d, "far look", w::BufferUsages::UNIFORM, &look);
        const STRIDE: usize = 256;
        let mut rows = vec![0u8; STRIDE * shape.pieces.len()];
        for (row, p) in rows.chunks_mut(STRIDE).zip(&shape.pieces) {
            let mut turn = Mat4::from_mat3(glam::Mat3::from_mat4(p.place).inverse().transpose());
            turn.x_axis.w = p.wind.map_or(0., |w| w.amplitude / wind.amplitude);
            let piece = PieceRow {
                place: p.place.to_cols_array(),
                turn: turn.to_cols_array(),
                color: p.color.extend(p.roughness).to_array(),
                map: [p.texture.map_or(-1., |t| t as f32), p.first, p.cutoff, p.repeat],
            };
            row[..std::mem::size_of::<PieceRow>()].copy_from_slice(bytemuck::bytes_of(&piece));
        }
        let rows = upload(d, "far pieces", w::BufferUsages::UNIFORM, &rows);
        let bind = d.create_bind_group(&w::BindGroupDescriptor {
            label: Some("far pictures"),
            layout: &self.look,
            entries: &[
                buf(0, &look),
                w::BindGroupEntry {
                    binding: 1,
                    resource: w::BindingResource::Buffer(w::BufferBinding { buffer: &rows, offset: 0, size: w::BufferSize::new(std::mem::size_of::<PieceRow>() as u64) }),
                },
                tex(2, colors),
                sample(3, &self.repeat),
                buf(60, &visuals.vertices),
            ],
        });
        let mut e = d.create_command_encoder(&w::CommandEncoderDescriptor { label: Some("far pictures") });
        {
            let depth = whole(&depth);
            let mut pass = e.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("far pictures"),
                color_attachments: &[attach_clear(&level(&color, 0)), attach_clear(&whole(&full)), attach_clear(&level(&weight, 0))],
                depth_stencil_attachment: Some(w::RenderPassDepthStencilAttachment {
                    view: &depth,
                    depth_ops: Some(w::Operations { load: w::LoadOp::Clear(0.), store: w::StoreOp::Discard }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_pipeline(&self.paint);
            pass.set_index_buffer(visuals.indices.slice(..), w::IndexFormat::Uint32);
            for (k, p) in shape.pieces.iter().enumerate() {
                pass.set_bind_group(0, &bind, &[(k * STRIDE) as u32]);
                if let Some(indices) = visuals.indices_of(p.slot, &p.indices) {
                    pass.draw_indexed(indices, 0, 0..FRAMES * FRAMES);
                }
            }
        }
        let mut halve = |pipeline: &RenderPipeline, from: &w::TextureView, to: &w::TextureView| {
            let bind = d.create_bind_group(&w::BindGroupDescriptor { label: Some("far pictures"), layout: &pipeline.get_bind_group_layout(0), entries: &[tex(0, from)] });
            let mut pass = e.begin_render_pass(&w::RenderPassDescriptor { label: Some("far pictures, smaller"), color_attachments: &[attach_clear(to)], ..Default::default() });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.draw(0..3, 0..1);
        };
        for mip in 1..LEVELS {
            halve(&self.halve_color, &level(&color, mip - 1), &level(&color, mip));
        }
        halve(&self.halve, &whole(&full), &level(&form, 0));
        for mip in 1..LEVELS - 1 {
            halve(&self.halve, &level(&form, mip - 1), &level(&form, mip));
        }
        // Only the smallest level of the weights is kept, and nothing of them
        // for a look that stands still.
        let bends = shape.sway.is_some();
        let small = sheet("far weights, small", if bends { size / COARSER } else { 1 }, 1, TextureFormat::Rg8Unorm, read);
        if bends {
            for mip in 1..COARSER.ilog2() {
                halve(&self.halve_weight, &level(&weight, mip - 1), &level(&weight, mip));
            }
            halve(&self.halve_weight, &level(&weight, COARSER.ilog2() - 1), &whole(&small));
        }
        q.submit([e.finish()]);
        d.create_bind_group(&w::BindGroupDescriptor {
            label: Some("far look"),
            layout: &layouts(d)[1],
            entries: &[buf(0, &look), tex(1, &whole(&color)), tex(2, &whole(&form)), sample(3, &self.smooth), tex(4, &whole(&small))],
        })
    }
}
fn attach_clear(view: &w::TextureView) -> Option<w::RenderPassColorAttachment<'_>> {
    Some(w::RenderPassColorAttachment {
        view,
        depth_slice: None,
        resolve_target: None,
        ops: w::Operations { load: w::LoadOp::Clear(w::Color::TRANSPARENT), store: w::StoreOp::Store },
    })
}

/// How much sunlight the models of a cell take on each metre of its way, and
/// their height, weighted by how much each of them takes.
pub(super) fn shelter(models: impl Iterator<Item = ([f32; 2], Vec3)>, size: f32) -> [f32; 2] {
    /// Part of its outline that a model fills.
    const FILLED: f32 = 0.3;
    let (mut area, mut tall) = (0., 0.);
    for ([wide, high], scale) in models {
        let height = 2. * high * scale.y.abs();
        let one = FILLED * 2. * wide * scale.x.abs().max(scale.z.abs()) * height;
        area += one;
        tall += one * height;
    }
    let top = tall / area.max(1e-6);
    [area / (size * size * top.max(1e-3)), top]
}

/// Texels along the edge of one picture of every look, so that all of them
/// fit the budget: `(texels wanted, copies)` in, `None` for no room.
pub(super) fn share(wants: &[(u32, usize)]) -> Vec<Option<u32>> {
    let mut out = wants.iter().map(|w| Some(w.0)).collect::<Vec<_>>();
    while out.iter().flatten().map(|&e| bytes(e)).sum::<u64>() > BUDGET {
        // The largest shrinks first, and of equals the rarest.
        let k = (0..out.len()).max_by_key(|&k| (out[k], usize::MAX - wants[k].1, k)).unwrap();
        out[k] = out[k].filter(|&e| e > 32).map(|e| e / 2);
    }
    out
}

impl Stands {
    /// How much of the models of a cell to show, for one that shows them.
    pub(super) fn fade(&self, c: C3) -> Option<f32> {
        self.index.get(&c).map(|&i| self.shown[i].fade)
    }
    /// Pages of models that the next pictures need.
    pub(super) fn pages(&self) -> &[u32] {
        &self.pages
    }
    /// Boxes for what a cell holds besides its models.
    pub(super) fn rest(&self, c: C3) -> &[f32] {
        self.known.get(&c).map_or(&[], |k| &k.rest)
    }
    #[cfg(any(test, feature = "path-tracer"))]
    pub(super) fn pictured(&self) -> usize {
        self.drawn.count - self.drawn.models.len()
    }
    pub(super) fn bytes(&self) -> u64 {
        self.shapes.values().flatten().filter_map(|s| s.picture.as_ref()).map(|p| bytes(p.edge)).sum()
    }
    pub(super) fn report(&self) -> Value {
        json!({
            "models": self.drawn.count,
            "cells": self.shown.len(),
            "looks": self.shapes.values().flatten().filter(|s| s.picture.is_some()).count(),
            "pictureBytes": self.bytes(),
            "near": self.near,
            "shadows": self.casts.counts,
        })
    }

    /// Fill the instance rows for the cells shown, and mark the stands whose
    /// models the planner has placed.
    pub(super) fn place(&mut self, d: &Device, q: &w::Queue, visuals: Option<&crate::visual::Visuals>, offset: impl Fn(C3) -> Vec3) {
        let own = &mut self.drawn;
        if own.version != self.version {
            own.version = self.version;
            own.at.clear();
            own.ranges.clear();
            own.models.clear();
            let mut by_look = BTreeMap::<u64, Vec<(usize, usize)>>::new();
            for (n, shown) in self.shown.iter().enumerate() {
                let stands = &self.known[&shown.cell].stands;
                own.at.insert(shown.cell, vec![0; stands.len()]);
                for (k, s) in stands.iter().enumerate() {
                    by_look.entry(s.look).or_default().push((n, k));
                }
            }
            let mut rows = vec![];
            own.homes.clear();
            for (look, list) in by_look {
                own.ranges.push((look, rows.len() as u32, list.len() as u32));
                for (n, k) in list {
                    let c = self.shown[n].cell;
                    let s = &self.known[&c].stands[k];
                    own.at.get_mut(&c).unwrap()[k] = rows.len() as u32;
                    own.homes.push(n as u32);
                    rows.push(Row {
                        at: s.at.to_array(),
                        cell: n as u32,
                        scale: s.scale.to_array(),
                        turn: s.rotation.to_array().map(|v| (v * 32767.).round() as i16),
                    });
                }
            }
            own.count = rows.len();
            if rows.is_empty() {
                own.rows = None;
            } else {
                let bytes = std::mem::size_of_val(rows.as_slice()) as u64;
                let max_buf = d.limits().max_buffer_size;
                if let Some(buf) = &own.rows
                    && buf.size() >= bytes
                {
                    q.write_buffer(buf, 0, bytemuck::cast_slice(&rows));
                } else {
                    let cap = bytes
                        .checked_next_power_of_two()
                        .unwrap_or(bytes)
                        .min(max_buf)
                        .max(bytes);
                    let buf = empty(
                        d,
                        "far models",
                        w::BufferUsages::VERTEX | w::BufferUsages::COPY_DST,
                        cap as usize,
                    );
                    q.write_buffer(&buf, 0, bytemuck::cast_slice(&rows));
                    own.rows = Some(buf);
                }
            }
        }
        let Some(buffer) = &own.rows else { return };
        let mut models = BTreeSet::new();
        for &(n, k) in &self.close {
            let cell = self.shown[n].cell;
            if visuals.is_some_and(|v| v.stands_beyond(cell, self.known[&cell].stands[k].tree.0)) {
                models.insert((own.at[&cell][k], n as u32));
            }
        }
        for &(row, cell) in models.symmetric_difference(&own.models) {
            let word = cell | u32::from(models.contains(&(row, cell))) << 31;
            q.write_buffer(buffer, u64::from(row) * std::mem::size_of::<Row>() as u64 + 12, bytemuck::bytes_of(&word));
        }
        own.models = models;
        let row = |s: &Shown| {
            let (at, [crowd, top]) = (offset(s.cell), s.shelter);
            [at.x, at.y, at.z, s.fade, crowd, top, self.near, 0.]
        };
        let table = self.shown.iter().map(row).collect::<Vec<_>>();
        if table != own.table {
            let size = std::mem::size_of_val(table.as_slice()) as u64;
            let max_storage = u64::from(d.limits().max_storage_buffer_binding_size);
            match &own.cells {
                Some((b, _)) if b.size() >= size => q.write_buffer(b, 0, bytemuck::cast_slice(&table)),
                _ => {
                    let cap = size
                        .checked_next_power_of_two()
                        .unwrap_or(size)
                        .min(max_storage)
                        .max(size);
                    let b = empty(
                        d,
                        "far model cells",
                        w::BufferUsages::STORAGE | w::BufferUsages::COPY_DST,
                        cap as usize,
                    );
                    q.write_buffer(&b, 0, bytemuck::cast_slice(&table));
                    let bind = d.create_bind_group(&w::BindGroupDescriptor { label: Some("far model cells"), layout: &layouts(d)[0], entries: &[buf(0, &b)] });
                    own.cells = Some((b, bind));
                }
            }
            own.table = table;
        }
    }
    /// A number for what is known and drawn of the far cells, and whether that
    /// is all there is to know.
    pub(super) fn progress(&self) -> ((u64, usize), bool) {
        ((self.version, self.missing.len()), self.missing.is_empty() && !self.spreads)
    }
    /// The groups of the field are bound already.
    pub(super) fn draw(&self, pass: &mut w::RenderPass<'_>, pipeline: &RenderPipeline) {
        let (Some(rows), Some((_, cells))) = (&self.drawn.rows, &self.drawn.cells) else { return };
        pass.set_pipeline(pipeline);
        pass.set_vertex_buffer(0, rows.slice(..));
        pass.set_bind_group(2, cells, &[]);
        for (look, start, count) in &self.drawn.ranges {
            let Some(picture) = self.shapes.get(look).and_then(|s| s.as_ref()?.picture.as_ref()) else { continue };
            pass.set_bind_group(3, &picture.bind, &[]);
            pass.draw(0..4, *start..*start + *count);
        }
    }
}

/// What stops the light of a cell's lamps: its models, as the bounce light sees
/// them, and its plain shapes.
fn walls(content: &world::levels::stream::Content, stands: &[Stand], shapes: &HashMap<u64, Option<Shape>>) -> Vec<Wall> {
    let mut out = far::solids(content, |i| stands.iter().all(|s| s.tree.0 != i))
        .into_iter()
        .filter_map(|(at, turn, half)| Wall::new(Mat4::from_rotation_translation(turn, at), -half, half))
        .collect::<Vec<_>>();
    for s in stands {
        let root = Mat4::from_scale_rotation_translation(s.scale, s.rotation, s.at);
        for p in shapes[&s.look].iter().flat_map(|s| &s.pieces) {
            out.extend(p.solid.iter().filter_map(|&([lo, hi], slant)| {
                let place = root * p.place;
                Wall::new(slant.map_or(place, |s| place * s), lo, hi)
            }));
        }
    }
    out.into_iter().map(|w| w.rooted(|x, z| content.ground.height(x, z))).collect()
}

impl Renderer {
    /// Find the cells that show their models from afar, draw the pictures they
    /// need, and pick the trees that are near enough for the planner to place.
    /// `whole` leaves nothing for a later frame, as a film or still needs.
    pub(crate) fn far_models(&mut self, game: &Game, views: &[View], alpha: f32, whole: bool) -> Vec<Beyond> {
        let field = &mut self.cells;
        let (Some(region), Some(live)) = (game.run.stream_region(), game.run.active_level().and_then(|a| a.stream.as_ref())) else {
            field.stands = Default::default();
            return vec![];
        };
        let world = &region.world;
        let manifest = &self.steady.world.manifest;
        let lamps = &mut self.steady.lamps;
        let own = &mut field.stands;
        // The lamps of far cells are found together with their models.
        if !lamps.enter(world) || own.world.as_ref().is_none_or(|w| !Arc::ptr_eq(w, world)) {
            let shines = !world::levels::stream::cell_lights(world).is_empty();
            *own = stands::Stands { world: Some(world.clone()), shines, baker: own.baker.take(), ..Default::default() };
        }
        let far = world.stream.far;
        let visuals = self.steady.world.visuals.as_ref().filter(|_| far.standins > 0 && !manifest.visuals.cells.is_empty());
        if visuals.is_none() && !own.shines {
            return vec![];
        }
        let size = world.size();
        let origin = live.origin;
        (own.origin, own.size) = (origin, i64::from(size));
        let eye = views[0].eye;
        let focus = world::levels::cells::Address::new(origin, eye.to_array(), size).map(|a| a.cell).unwrap_or(origin);
        let layer = world.layer_under(origin, eye.to_array());
        let reach = far.cells as i32;
        let apart = |a: C3, b: C3| (a[0] - b[0]).abs().max((a[2] - b[2]).abs());
        let away = |c: C3| apart(c, focus);
        let at = [focus[0], layer, focus[2]];
        // A film or still doesn't get anything ready for the next shot.
        let mut ahead = vec![];
        for p in game.run.views_ahead().filter(|_| !whole).map(|eye| place(world, origin, eye)) {
            if p != at && !ahead.contains(&p) {
                ahead.push(p);
            }
        }
        let moved = own.at != Some(at);
        if moved || own.ahead != ahead {
            let ring = |[x, layer, z]: C3| {
                let columns = (z - reach..=z + reach).flat_map(|z| (x - reach..=x + reach).map(move |x| (x, z)));
                let mut ring = columns.filter_map(|(x, z)| world.shown(x, z, layer).map(|y| [x, y, z])).filter(|&c| world.exists(c)).collect::<Vec<_>>();
                ring.sort_by_key(|&c| (apart(c, [x, layer, z]), c));
                ring
            };
            if moved {
                own.at = Some(at);
                own.ring = ring(at);
            }
            own.known.retain(|&c, _| away(c) <= reach + 2 || ahead.iter().any(|&p| apart(c, p) <= reach + 2));
            own.missing = own.ring.iter().rev().filter(|c| !own.known.contains_key(*c)).copied().collect();
            let later = ahead.iter().flat_map(|&p| ring(p)).collect::<Vec<_>>();
            own.soon = later.iter().filter_map(|c| own.known.get(c)).flat_map(|k| k.stands.iter().map(|s| s.look)).collect();
            own.later = later.into_iter().rev().filter(|c| !own.known.contains_key(c)).collect();
            own.ahead = ahead;
        }
        let start = crate::timestamp();
        let limit = DERIVE[usize::from(own.missing.len() * 4 > own.ring.len())];
        while whole || crate::timestamp() - start < limit {
            let soon = own.missing.is_empty();
            let Some(c) = own.missing.pop().or_else(|| own.later.pop()) else { break };
            if own.known.contains_key(&c) {
                continue;
            }
            let mut known = Known { stands: vec![], rest: vec![], shelter: [0.; 2], reach: [Vec3::INFINITY, Vec3::NEG_INFINITY] };
            if let Ok(content) = world.glimpse(c) {
                let shaded = lamps.learn(&content);
                known.stands = visuals.map_or(vec![], |_| far::stands(world, &content));
                known.stands.retain(|s| {
                    let shape = own.shapes.entry(s.look).or_insert_with(|| {
                        visuals?.view_pieces(&game.project, manifest, &(content.clone(), s.tree)).and_then(Shape::new)
                    });
                    shape.is_some()
                });
                if !known.stands.is_empty() {
                    known.rest = far::standins_of(&content, |i| known.stands.iter().all(|s| s.tree.0 != i));
                    for s in &known.stands {
                        let shape = own.shapes[&s.look].as_ref().unwrap();
                        let (middle, radius) = (s.at + s.rotation * (shape.centre * s.scale), shape.half[0].hypot(shape.half[1]) * s.scale.abs().max_element());
                        known.reach = [known.reach[0].min(middle - radius), known.reach[1].max(middle + radius)];
                    }
                    known.shelter = shelter(known.stands.iter().map(|s| (own.shapes[&s.look].as_ref().unwrap().half, s.scale)), size as f32);
                }
                if shaded {
                    lamps.enclose(c, &walls(&content, &known.stands, &own.shapes));
                }
            }
            if soon {
                own.soon.extend(known.stands.iter().map(|s| s.look));
            }
            own.known.insert(c, known);
        }
        if own.shines {
            if own.lit != Some(at) {
                own.lit = Some(at);
                lamps.around(own.ring.iter().filter(|c| own.known.contains_key(*c)).copied(), |c| own.known.contains_key(&c));
            }
            // The ring moves in steps of a cell. Up to one cell before its end
            // the distance to the first cell that is not known moves with the eye.
            let ends = own.missing.last().map_or(reach, |&c| away(c).min(reach)) - 1;
            let own_cell = Vec3::from_array(std::array::from_fn(|i| ((focus[i] - origin[i]) * size as i32) as f32));
            let side = size as f32 * 0.5 - (eye - own_cell).with_y(0.).abs().max_element();
            let layout = self.steady.transport.layout;
            let clusters = (layout.extent() - crate::lighting::clusters::Layout::step(layout.levels - 1)) * 0.5;
            let metres = (ends as f32 * size as f32 + side).clamp(0., clusters);
            own.spreads = !lamps.reach(metres, world.stream.release(size) as f32, whole);
        }
        let Some(visuals) = visuals else { return vec![] };

        // Cells that turn live or stop being so hand over to their models.
        let now = game.run.state.tick as f32 - 1. + alpha;
        let mut fades = BTreeMap::new();
        for r in &live.cells {
            // The picture stays until all models of the cell are in.
            fades.insert(r.cell, match visuals.cell_since(r.cell, r.since) {
                None if !whole => 1.,
                None | Some(0) => 0.,
                Some(tick) => 1. - handover(tick, now),
            });
        }
        for (c, tick) in leaving(live, game.run.state.tick) {
            fades.insert(c, handover(tick, now));
        }
        let settled = |c: &C3| fades.get(c).is_some_and(|&f| f <= 0.) && live.contains(*c);
        let states = fades.keys().map(|c| (*c, settled(c))).collect::<Vec<_>>();
        let key = hash(&(at, own.missing.len(), field.pages.keys().filter(|k| within(k.0, focus, reach)).collect::<Vec<_>>(), states));
        let mut stale = own.key != key;
        let cells = |own: &Stands| {
            let ready = |c: &&C3| own.known.get(*c).is_some_and(|k| !k.stands.is_empty()) && field.pages.contains_key(&page_of(**c)) && !settled(c);
            own.ring.iter().filter(ready).copied().collect::<Vec<_>>()
        };
        if stale {
            own.key = key;
            own.copies.clear();
            for c in cells(own) {
                own.known[&c].stands.iter().for_each(|s| *own.copies.entry(s.look).or_default() += 1);
            }
        }

        // Pictures as large as their models are where the live cells end.
        let release = world.stream.release(size) as f32;
        let edge = |look: &u64| {
            let shape = own.shapes[look].as_ref().unwrap();
            let texels = 0.7 * 2. * shape.half[1] * views[0].px / release.max(1.);
            // A resolution that follows the load would draw them again and again.
            let held = shape.picture.as_ref().map(|p| p.edge).filter(|&e| !whole && texels <= e as f32 * 1.2 && texels > e as f32 * 0.4);
            held.unwrap_or((texels.ceil() as u32).next_power_of_two()).clamp(32, 256)
        };
        let edges = share(&own.copies.iter().map(|(look, &n)| (edge(look), n)).collect::<Vec<_>>());
        // What comes into view with the next shot takes the room that is left.
        let mut room = BUDGET - edges.iter().flatten().map(|&e| bytes(e)).sum::<u64>();
        let soon = own.soon.iter().filter(|look| !own.copies.contains_key(look)).map(|look| {
            let fits = std::iter::successors(Some(edge(look)), |&e| (e > 32).then_some(e / 2)).find(|&e| bytes(e) <= room);
            room -= fits.map_or(0, bytes);
            (*look, fits)
        });
        let pictures = own.copies.keys().copied().zip(edges).chain(soon).collect::<Vec<_>>();
        for (look, shape) in &mut own.shapes {
            if let Some(shape) = shape.as_mut().filter(|_| !own.copies.contains_key(look) && !own.soon.contains(look)) {
                shape.picture = None;
            }
        }
        let mut baked = false;
        own.pages.clear();
        let mut asking = 0;
        for (look, edge) in pictures {
            let shape = own.shapes.get_mut(&look).unwrap().as_mut().unwrap();
            let Some(edge) = edge else {
                stale |= shape.picture.take().is_some() && own.copies.contains_key(&look);
                continue;
            };
            let Some(maps) = shape.maps(&self.steady.materials) else { continue };
            if shape.picture.as_ref().is_some_and(|p| (p.edge, p.maps) == (edge, maps)) || baked && !whole {
                continue;
            }
            let awaited = shape.pieces.iter().filter_map(|p| visuals.awaited(&manifest.visuals, p.slot)).collect::<BTreeSet<_>>();
            if !awaited.is_empty() {
                // Few at a time, so that each finds room for all it needs.
                if asking < ASKING {
                    asking += 1;
                    own.pages.extend(shape.pieces.iter().filter_map(|p| manifest.visuals.models[p.slot].page));
                }
                continue;
            }
            baked = true;
            for p in &mut shape.pieces {
                p.first = p.texture.and_then(|t| self.steady.materials.base(t)).map_or(0., |v| v[1]);
            }
            let baker = self
                .program
                .ground
                .as_ref()
                .and_then(|g| g.baker.as_ref())
                .unwrap_or_else(|| own.baker.get_or_insert_with(|| Baker::new(&self.device)));
            let bind = baker.bake(&self.device, &self.queue, visuals, &self.steady.materials.maps[0], shape, edge);
            stale |= own.copies.contains_key(&look);
            shape.picture = Some(Picture { edge, maps, bind });
            own.painted += 1;
        }

        if stale {
            own.version += 1;
            own.shown.clear();
            let mut count = 0;
            let limits = self.device.limits();
            let row_limit = MOST.min(limits.max_buffer_size as usize / std::mem::size_of::<Row>());
            let cell_limit = (limits.max_storage_buffer_binding_size as usize / std::mem::size_of::<[f32; 8]>()).max(1);
            for cell in cells(own) {
                if own.shown.len() >= cell_limit {
                    break;
                }
                let known = &own.known[&cell];
                if known.stands.iter().all(|s| own.shapes[&s.look].as_ref().is_some_and(|s| s.picture.is_some())) {
                    count += known.stands.len();
                    if count > row_limit {
                        break;
                    }
                    let texel = |s: &far::Stand| {
                        let shape = own.shapes[&s.look].as_ref().unwrap();
                        2. * shape.half[1] * s.scale.y / shape.picture.as_ref().unwrap().edge as f32
                    };
                    let texel = known.stands.iter().map(texel).fold(0., f32::max);
                    own.shown.push(Shown { cell, fade: 1., shelter: known.shelter, texel, reach: known.reach, models: known.stands.len() as u32 });
                }
            }
            own.index = own.shown.iter().enumerate().map(|(i, s)| (s.cell, i)).collect();
        }
        for (c, &fade) in &fades {
            if let Some(&i) = own.index.get(c) {
                own.shown[i].fade = fade;
            }
        }

        // The nearest trees, until their triangles run out.
        let metres = size as f32;
        let offset = |c: C3| Vec3::from_array(std::array::from_fn(|i| ((i64::from(c[i]) - i64::from(origin[i])) * i64::from(size)) as f32));
        let mut near = vec![];
        let all = std::mem::take(&mut own.all);
        let (takes_over, most) = if all { (f32::INFINITY, TRACED) } else { (HANDS_OVER, TRIANGLES) };
        for (n, shown) in own.shown.iter().enumerate() {
            let middle = offset(shown.cell);
            let stands = &own.known[&shown.cell].stands;
            // Nothing in a cell this far is large enough to take over.
            if views.iter().all(|v| (v.eye - middle).with_y(0.).length() > shown.texel * takes_over * v.px + metres) {
                continue;
            }
            for (k, s) in stands.iter().enumerate() {
                let shape = own.shapes[&s.look].as_ref().unwrap();
                let edge = shape.picture.as_ref().unwrap().edge;
                let centre = middle + s.at + s.rotation * (shape.centre * s.scale);
                let texels = views.iter().map(|v| shape.texels(edge, v.eye.distance(centre), s.scale.y, v.px)).fold(f32::INFINITY, f32::min);
                if texels < takes_over {
                    near.push((texels, n, k, shape.triangles));
                }
            }
        }
        near.sort_by(|a, b| a.0.total_cmp(&b.0).then((a.1, a.2).cmp(&(b.1, b.2))));
        own.near = HANDS_OVER;
        let mut triangles = 0;
        if let Some(k) = near.iter().position(|n| {
            triangles += n.3;
            triangles > most
        }) {
            own.near = near[k].0;
            near.truncate(k);
        }
        own.close = near.iter().map(|n| (n.1, n.2)).collect();
        let wanted = own.close.iter().map(|&(n, _)| own.shown[n].cell).collect::<BTreeSet<_>>();
        own.held.retain(|c, _| wanted.contains(c));
        for c in wanted {
            if let std::collections::hash_map::Entry::Vacant(e) = own.held.entry(c)
                && let Ok(content) = world.glimpse(c)
            {
                e.insert(content);
            }
        }
        own.close
            .iter()
            .filter_map(|&(n, k)| {
                let c = own.shown[n].cell;
                Some((own.held.get(&c)?.clone(), own.known[&c].stands[k].tree))
            })
            .collect()
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod er238_baker_tests {
    use super::*;

    #[test]
    fn streamed_far_field_pipelines_precompile_distinct_baker_pipelines_without_duplicating_lit() {
        let Some((d, _)) = crate::test_card::device() else { return };
        static FORMATS: [TextureFormat; 2] = [HDR, HDR];
        let plain = super::Pipelines::new(&d, &FORMATS, false);
        let lit = super::Pipelines::new(&d, &FORMATS, true);

        let baker = plain
            .baker
            .as_ref()
            .expect("streamed ground Pipelines::new(..., false) must precompile far stand Baker");
        assert!(lit.baker.is_none(), "lit ground variant must not duplicate Baker pipelines");
        assert_ne!(baker.paint, baker.halve);
        assert_ne!(baker.halve, baker.halve_weight);
        assert_ne!(baker.halve, baker.halve_color);
        assert_ne!(baker.halve_weight, baker.halve_color);
    }
}
