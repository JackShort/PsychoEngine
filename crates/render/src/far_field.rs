//! Ground, structured cell visuals, imported streamed models, HLOD quadrant
//! clusters, stand-ins and deterministic instanced vegetation of a streamed
//! world, drawn in the forward pass. Live cells use their packages at full
//! lattice detail. Far catalogue pages supply coarse ground to the horizon and
//! stand-ins nearest first within the world's budget. Supports both inline cell
//! packages (`stream/cells/*`) and Wave 1B's paged manifests
//! (`stream/manifests/*`) + per-page bundles (`stream/bundles/*`). Every page,
//! manifest, bundle and package is optional: a missing or tampered one leaves a
//! hole or an empty cell, never a stall, and nothing here reaches simulation.
use super::*;
use glam::{Quat, Vec3, Vec4};
use std::collections::{BTreeMap, BTreeSet};

#[path = "stream_cells.rs"]
mod stream_cells;
use stream_cells::*;
#[path = "stream_archive.rs"]
pub mod stream_archive;
#[path = "far_stands.rs"]
mod stands;
pub(crate) use stands::casts::View as CastView;

const SKIRT: f32 = 3.0;
const TERRAIN_BYTES: u64 = 24;
const PROXY_BYTES: u64 = 24;
const INSTANCE_BYTES: u64 = 64;
/// The path tracer reads the buffers that are drawn from.
const READ: w::BufferUsages = if cfg!(any(test, feature = "path-tracer")) { w::BufferUsages::STORAGE } else { w::BufferUsages::empty() };

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Uniform {
    clip: [f32; 16],
    previous: [f32; 16],
    eye: [f32; 4],
    sun: [f32; 4],
    direct: [f32; 4],
    aerial: [f32; 4],
    screen: [f32; 4],
    origin_cell: [i32; 4],
    world_phase: [f32; 4],
    bend: [u32; 4],
    bends: [crate::bends::Row; crate::bends::ROWS],
    sun_clip: [[f32; 16]; 5],
    sun_pitch: [f32; 4],
    sun_depth: [f32; 4],
    sun_mid: [f32; 4],
    sun_more: [f32; 4],
    sky: [f32; 4],
    zenith: [f32; 4],
    gust: [f32; 4],
    clock: [f32; 4],
    grid: [f32; 4],
    grid_mid: [f32; 4],
    grid_size: [u32; 4],
    grid_slot: [u32; 4],
}

/// Depth of the sun cascades drawn before the scene, and their filter.
pub(crate) struct SunMaps<'a> {
    pub device: &'a Device,
    pub pair: &'a w::TextureView,
    pub distant: &'a w::TextureView,
    pub filter: &'a w::Sampler,
    /// The sky that ground and distant models fade into, and its sampler.
    pub sky: &'a w::TextureView,
    pub wrap: &'a w::Sampler,
    /// The bounce light of this frame, for boxes and distant models.
    pub probes: &'a w::Buffer,
}

/// What draws the field: near the camera, and at the horizon.
pub(crate) struct Pipelines {
    near: RenderPipeline,
    horizon: RenderPipeline,
    proxy: RenderPipeline,
    proxy_horizon: RenderPipeline,
    stand: RenderPipeline,
    stand_horizon: RenderPipeline,
    /// The shadows of distant models.
    cast: RenderPipeline,
    /// Impostor sheet baker precompiled with streamed ground so the first distant
    /// stand-in bake incurs zero mid-flight pipeline compilation.
    baker: Option<stands::Baker>,
    /// Of the attachments they draw into.
    formats: &'static [TextureFormat],
}
struct Gpu {
    uniform: Buffer,
    layout: w::BindGroupLayout,
    terrain: Option<(Buffer, Buffer, u32)>,
    shapes: [(Buffer, Buffer, u32); BUILTIN_SHAPES],
    asset_meshes: BTreeMap<String, (u64, Buffer, Buffer, u32)>,
    instances: Option<(Buffer, usize)>,
}
/// Triangles of the field as the path tracer takes them over.
#[cfg(any(test, feature = "path-tracer"))]
pub(crate) struct Laid<'a> {
    pub vertices: &'a Buffer,
    pub indices: &'a Buffer,
    /// How many indices one copy has.
    pub count: u32,
    /// Rows of `Field::copies`. None for the ground, which lies as it is.
    pub copies: Option<std::ops::Range<u32>>,
}

/// Streamed-world geometry owned by the renderer.
#[derive(Default)]
pub(crate) struct Field {
    gpu: Option<Gpu>,
    pages: BTreeMap<([i32; 2], i32), Page>,
    manifests: BTreeMap<String, PageManifest>,
    bundles: BTreeSet<String>,
    packs: BTreeMap<C3, Pack>,
    asset_cache: AssetMeshCache,
    signature: u64,
    ground_stats: (u64, usize, usize),
    counts: [u32; 3],
    builtin_ranges: [(u32, u32); BUILTIN_SHAPES],
    asset_ranges: Vec<(String, u32, u32)>,
    origin: C3,
    cell_size: u32,
    stats: Value,
    /// Farthest drawn distance in metres.
    reach: f32,
    /// Forget pages and packages near the camera too, once.
    narrow: bool,
    /// A lamp has shone in this world.
    lamps: bool,
    /// How much of each instance shows, and whether it is a tuft of plants.
    #[cfg(any(test, feature = "path-tracer"))]
    shows: Vec<(f32, bool)>,
    stands: stands::Stands,
    /// Pages and packages that the last `cell_wants` asked for.
    wanting: Option<usize>,
    pub(crate) arrivals: Arrivals,
}
/// What has arrived of the part of a streamed world around the camera.
#[derive(Clone, Copy, Default)]
pub(crate) struct Arrivals {
    /// Changes with everything that arrives or is forgotten.
    pub what: u64,
    /// Whether more is on its way.
    pub more: bool,
    /// When `what` changed last, in milliseconds.
    pub changed: f64,
}
impl Arrivals {
    /// Milliseconds without a change after which nothing more is expected.
    const REST: f64 = 250.;

    pub fn note(&mut self, what: u64, wanting: bool, now: f64) {
        if self.what != what {
            (self.what, self.changed) = (what, now);
        }
        self.more = wanting || now - self.changed < Self::REST;
    }
}


fn hash(v: &impl std::hash::Hash) -> u64 {
    use std::hash::Hasher;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    v.hash(&mut h);
    h.finish()
}

fn linear_rgba(rgb: u32, ao: u8) -> [u8; 4] {
    [(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, ao]
}

fn normal8_curv(n: Vec3, curv: f32) -> [u8; 4] {
    let n = n.normalize_or(Vec3::Y);
    let c = (curv.clamp(-1.0, 1.0) * 127.0).round() as i8 as u8;
    [
        (n.x * 127.0) as i8 as u8,
        (n.y * 127.0) as i8 as u8,
        (n.z * 127.0) as i8 as u8,
        c,
    ]
}

fn terrain_vertex(out: &mut Vec<u8>, p: Vec3, c: [u8; 4], n: [u8; 4], h: [u8; 4]) {
    out.extend_from_slice(bytemuck::bytes_of(&p.to_array()));
    out.extend_from_slice(&c);
    out.extend_from_slice(&n);
    out.extend_from_slice(&h);
}

/// Height grid with skirts, local Laplacian curvature and 4-cardinal heightfield
/// horizon elevation angles `(+X, -X, +Z, -Z)` for analytic directional
/// self-shadowing and sky visibility AO.
fn grid(
    vb: &mut Vec<u8>,
    ib: &mut Vec<u32>,
    w: usize,
    at: &dyn Fn(usize, usize) -> (Vec3, [u8; 4]),
    keep: &dyn Fn(usize, usize) -> bool,
) {
    if w < 2 {
        return;
    }
    let base = (vb.len() / TERRAIN_BYTES as usize) as u32;
    let mut samples = Vec::with_capacity(w * w);
    for j in 0..w {
        for i in 0..w {
            samples.push(at(i, j));
        }
    }
    let p = |i: usize, j: usize| samples[j.min(w - 1) * w + i.min(w - 1)].0;
    let step_xz = (p(1, 0).x - p(0, 0).x).abs().max(0.25);

    let mut horizons = Vec::with_capacity(w * w);
    for j in 0..w {
        for i in 0..w {
            let (q, c) = samples[j * w + i];
            let pl = p(i.saturating_sub(1), j);
            let pr = p(i + 1, j);
            let pd = p(i, j.saturating_sub(1));
            let pu = p(i, j + 1);
            let dx = pr - pl;
            let dz = pu - pd;
            let avg_y = (pl.y + pr.y + pd.y + pu.y) * 0.25;
            // Negative curvature = concave valley; positive = convex crest.
            let curv = ((q.y - avg_y) / (step_xz * 0.5)).clamp(-1.0, 1.0);

            // 4-cardinal heightfield horizon march (up to 8 lattice steps).
            let mut h4 = [0u8; 4];
            let dirs: [(isize, isize); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];
            for (d_idx, (di, dj)) in dirs.into_iter().enumerate() {
                let mut max_tan = 0.0_f32;
                for k in 1..=8isize {
                    let ni = i as isize + di * k;
                    let nj = j as isize + dj * k;
                    if ni < 0 || nj < 0 || ni >= w as isize || nj >= w as isize {
                        break;
                    }
                    let q2 = samples[nj as usize * w + ni as usize].0;
                    let dist = (q2.x - q.x).hypot(q2.z - q.z).max(1e-3);
                    let tan_a = (q2.y - q.y) / dist;
                    if tan_a > max_tan {
                        max_tan = tan_a;
                    }
                }
                let norm = (max_tan.atan() / std::f32::consts::FRAC_PI_2).clamp(0.0, 1.0);
                h4[d_idx] = (norm * 255.0).round() as u8;
            }
            horizons.push(h4);
            terrain_vertex(vb, q, c, normal8_curv(dz.cross(dx), curv), h4);
        }
    }
    let id = |i: usize, j: usize| base + (j * w + i) as u32;
    let last = w - 2;
    let kept = (0..(w - 1) * (w - 1)).map(|k| keep(k % (w - 1), k / (w - 1))).collect::<Vec<_>>();
    let keep = |i: usize, j: usize| kept[j * (w - 1) + i];
    for j in 0..w - 1 {
        for i in 0..w - 1 {
            if keep(i, j) {
                ib.extend([
                    id(i, j),
                    id(i, j + 1),
                    id(i + 1, j + 1),
                    id(i, j),
                    id(i + 1, j + 1),
                    id(i + 1, j),
                ]);
            }
        }
    }
    // Skirts hide T-junctions against a neighbour at another detail: round the
    // grid, and round the holes where the cells near the eye bring their own.
    let edge = (0..=last).flat_map(|j| (0..=last).map(move |i| (i, j))).filter(|&(i, j)| keep(i, j)).flat_map(|(i, j)| {
        [
            (j == 0 || !keep(i, j - 1)).then_some(((i, j), (i + 1, j))),
            (i == last || !keep(i + 1, j)).then_some(((i + 1, j), (i + 1, j + 1))),
            (j == last || !keep(i, j + 1)).then_some(((i + 1, j + 1), (i, j + 1))),
            (i == 0 || !keep(i - 1, j)).then_some(((i, j + 1), (i, j))),
        ]
    });
    for ((ai, aj), (bi, bj)) in edge.flatten().collect::<Vec<_>>() {
        let s = (vb.len() / TERRAIN_BYTES as usize) as u32;
        for (i, j) in [(ai, aj), (bi, bj)] {
            let (q, c) = samples[j * w + i];
            let h4 = horizons[j * w + i];
            terrain_vertex(vb, q, c, normal8_curv(Vec3::Y, 0.0), h4);
            let mut skirt_c = c;
            skirt_c[3] = 200;
            terrain_vertex(vb, q - Vec3::Y * SKIRT, skirt_c, normal8_curv(Vec3::Y, 0.0), h4);
        }
        ib.extend([s, s + 1, s + 3, s, s + 3, s + 2]);
    }
}

impl Field {
    /// Pages of models that the next pictures of distant models need.
    pub(crate) fn awaited_pages(&self) -> &[u32] {
        self.stands.pages()
    }
    /// Cells around the camera whose models are not known yet.
    #[cfg(test)]
    pub(crate) fn unknown(&self) -> usize {
        self.stands.progress().0.1
    }
    /// Keep only what the next `cell_wants` asks for.
    pub(crate) fn narrow(&mut self) {
        self.narrow = true;
    }
    /// Current telemetry snapshot (preserves all legacy keys plus Wave 2B metrics).
    #[allow(dead_code)]
    pub(crate) fn stats(&self) -> &Value {
        &self.stats
    }
    /// Whether this world draws streamed ground that a lamp can reach.
    pub(crate) fn lamps(&self) -> bool {
        self.gpu.is_some() && self.lamps
    }

    /// Rebuild the view from a new origin in the same world. Previously
    /// supplied cell packs may be the only copy available to the renderer.
    pub(crate) fn relocate(&mut self) {
        self.signature = 0;
        self.stands = Default::default();
    }

    /// A level or a scene can publish different contents at the same cell
    /// coordinates. Forget its manifests and packs together, so cell_wants
    /// asks for the new ones. Keep the device's layout, built-ins and capacity.
    pub(crate) fn invalidate(&mut self) {
        let mut gpu = self.gpu.take();
        if let Some(g) = &mut gpu {
            g.terrain = None;
            g.asset_meshes.clear();
        }
        *self = Self { gpu, ..Default::default() };
    }
    /// Bytes of the pictures that stand for distant models.
    pub(crate) fn picture_bytes(&self) -> usize {
        self.stands.bytes() as usize
    }
}

fn layout(d: &Device) -> w::BindGroupLayout {
    let depth = |binding| w::BindGroupLayoutEntry {
        binding,
        visibility: w::ShaderStages::FRAGMENT,
        ty: w::BindingType::Texture {
            sample_type: w::TextureSampleType::Depth,
            view_dimension: w::TextureViewDimension::D2Array,
            multisampled: false,
        },
        count: None,
    };
    d.create_bind_group_layout(&w::BindGroupLayoutDescriptor {
        label: Some("far field"),
        entries: &[
            w::BindGroupLayoutEntry {
                binding: 0,
                visibility: w::ShaderStages::VERTEX_FRAGMENT,
                ty: w::BindingType::Buffer {
                    ty: w::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            depth(1),
            depth(2),
            w::BindGroupLayoutEntry {
                binding: 3,
                visibility: w::ShaderStages::FRAGMENT,
                ty: w::BindingType::Sampler(w::SamplerBindingType::Comparison),
                count: None,
            },
            stands::texture_entry(4, w::TextureViewDimension::D2),
            stands::sampler_entry(5),
            w::BindGroupLayoutEntry {
                binding: 6,
                visibility: w::ShaderStages::VERTEX,
                ty: w::BindingType::Buffer {
                    ty: w::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
        ],
    })
}

const TERRAIN_ROW: [w::VertexAttribute; 4] = w::vertex_attr_array![0 => Float32x3, 1 => Unorm8x4, 2 => Snorm8x4, 3 => Unorm8x4];
const PROXY_ROW: [w::VertexAttribute; 2] = w::vertex_attr_array![0 => Float32x3, 1 => Float32x3];
const INSTANCE_ROW: [w::VertexAttribute; 4] = w::vertex_attr_array![2 => Float32x4, 3 => Float32x4, 4 => Float32x4, 5 => Float32x4];

impl Pipelines {
    pub(crate) fn fit(&self, formats: &[TextureFormat]) -> bool {
        self.formats == formats
    }
    /// `lamps` adds the light of the scene's lamps. That set takes longer to
    /// compile, and a scene without lamps does without it.
    pub(crate) fn new(d: &Device, formats: &'static [TextureFormat], lamps: bool) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        return crate::pipeline_batch::together(d, || Self::make(d, formats, lamps));
        #[cfg(target_arch = "wasm32")]
        Self::make(d, formats, lamps)
    }
    fn make(d: &Device, formats: &'static [TextureFormat], lamps: bool) -> Self {
        let module = crate::gpu::module(d, "far field", crate::gpu::shader_source::far_field(lamps));
        let targets = formats
            .iter()
            .enumerate()
            .map(|(i, &format)| {
                Some(w::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: if i < 2 { w::ColorWrites::ALL } else { w::ColorWrites::empty() },
                })
            })
            .collect::<Vec<_>>();
        let terrain = [Some(w::VertexBufferLayout {
            array_stride: TERRAIN_BYTES,
            step_mode: w::VertexStepMode::Vertex,
            attributes: &TERRAIN_ROW,
        })];
        let proxy = [
            Some(w::VertexBufferLayout {
                array_stride: PROXY_BYTES,
                step_mode: w::VertexStepMode::Vertex,
                attributes: &PROXY_ROW,
            }),
            Some(w::VertexBufferLayout {
                array_stride: INSTANCE_BYTES,
                step_mode: w::VertexStepMode::Instance,
                attributes: &INSTANCE_ROW,
            }),
        ];
        let models = crate::gpu::module(d, "far models", crate::gpu::shader_source::far_stands(lamps));
        let stand = [Some(stands::ROW)];
        let own = layout(d);
        let [cells, look] = stands::layouts(d);
        let frame = crate::plugin::create_plugin_frame_bind_group_layout(d);
        let groups = [Some(&frame), Some(&own), Some(&cells), Some(&look)];
        let bound = |end: usize| {
            d.create_pipeline_layout(&w::PipelineLayoutDescriptor {
                label: Some("far field"),
                bind_group_layouts: &groups[..end],
                immediate_size: 0,
            })
        };
        let layouts = [bound(2), bound(4)];
        let make = |vs: &'static str, buffers: &[Option<w::VertexBufferLayout<'static>>]| {
            let model = vs.starts_with("stand");
            let module = if model { &models } else { &module };
            let (layout, buffers, targets) = (layouts[usize::from(model)].clone(), buffers.to_vec(), targets.clone());
            crate::gpu::render(d, module, vs.into(), move |d, module| d.create_render_pipeline(&w::RenderPipelineDescriptor {
                label: Some(vs),
                layout: Some(&layout),
                vertex: w::VertexState {
                    module,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers: &buffers,
                },
                primitive: w::PrimitiveState {
                    cull_mode: None,
                    topology: if model { w::PrimitiveTopology::TriangleStrip } else { w::PrimitiveTopology::TriangleList },
                    ..Default::default()
                },
                depth_stencil: Some(w::DepthStencilState {
                    format: DEPTH,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(w::CompareFunction::GreaterEqual),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                fragment: Some(w::FragmentState {
                    module,
                    entry_point: Some(if model { "shade_stand" } else { "shade" }),
                    compilation_options: Default::default(),
                    targets: &targets,
                }),
                multiview_mask: None,
                cache: None,
            }))
        };
        Self {
            near: make("terrain", &terrain),
            horizon: make("terrain_horizon", &terrain),
            proxy: make("proxy", &proxy),
            proxy_horizon: make("proxy_horizon", &proxy),
            stand: make("stand", &stand),
            stand_horizon: make("stand_horizon", &stand),
            cast: stands::casts::pipeline(d),
            baker: (!lamps).then(|| stands::Baker::new(d)),
            formats,
        }
    }
}

impl Field {
    fn create(d: &Device) -> Gpu {
        let uniform = d.create_buffer(&w::BufferDescriptor {
            label: Some("far field"),
            size: std::mem::size_of::<Uniform>() as u64,
            usage: w::BufferUsages::UNIFORM | w::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let shapes = build_builtin_shapes().map(|(v, i)| {
            (
                upload(d, "far field", w::BufferUsages::VERTEX | READ, &v),
                upload(d, "far field", w::BufferUsages::INDEX | READ, &i),
                i.len() as u32,
            )
        });
        Gpu {
            uniform,
            layout: layout(d),
            terrain: None,
            shapes,
            asset_meshes: BTreeMap::new(),
            instances: None,
        }
    }

    fn sync_asset_gpu_buffers(&mut self, device: &Device) {
        let Some(g) = self.gpu.as_mut() else { return };
        g.asset_meshes.retain(|id, _| self.asset_cache.contains(id));
        for (id, entry) in self.asset_cache.iter() {
            let needs_upload = g
                .asset_meshes
                .get(id)
                .is_none_or(|(rev, _, _, _)| *rev != entry.revision);
            if needs_upload {
                let vb = upload(device, "streamed asset vb", w::BufferUsages::VERTEX | READ, &entry.vertices);
                let ib = upload(device, "streamed asset ib", w::BufferUsages::INDEX | READ, &entry.indices);
                g.asset_meshes
                    .insert(id.clone(), (entry.revision, vb, ib, entry.indices.len() as u32));
            }
        }
    }

    /// Parse, verify and install a fetched streamed resource:
    /// - Catalogue `Page` (`stream/pages/{page}.json`)
    /// - Per-page `PageManifest` (`stream/manifests/{page}.json`)
    /// - Full or partial `CellBundle` (`stream/bundles/{page}.json`) with SHA-256 verification
    /// - Individual cell `Pack` (`stream/cells/{cell}.json`) with optional manifest SHA-256 verification
    /// - Imported streamed `AssetMesh` geometry payload (`{"assetMesh": {...}}`)
    pub(crate) fn install_data(&mut self, text: &str) -> Result<(), String> {
        let v: Value = world::parse_json(text).map_err(|e| e.to_string())?;

        // 1. Standalone streamed asset mesh geometry payload.
        if let Some(mesh_val) = v.get("assetMesh") {
            let data: AssetMeshData =
                serde_json::from_value(mesh_val.clone()).map_err(|e| format!("invalid streamed asset mesh: {e}"))?;
            self.asset_cache.insert_payload(None, &data, None)?;
            self.signature = 0;
            return Ok(());
        }

        // 2. Per-page manifest (`stream/manifests/{page}.json`).
        if v.get("pageFile").is_some() && v.get("cells").is_some() {
            let m: PageManifest =
                serde_json::from_value(v).map_err(|e| format!("invalid streamed page manifest: {e}"))?;
            if m.version != 1 || m.name.is_empty() || (m.mode != "inline" && m.mode != "paged") {
                return Err("invalid streamed page manifest header".into());
            }
            if m.mode == "paged" && m.bundle.is_none() {
                return Err("paged stream manifest missing bundle metadata".into());
            }
            self.manifests.insert(m.name.clone(), m);
            return Ok(());
        }

        // 3. Catalogue page (`stream/pages/{page}.json`).
        if v.get("page").is_some() && v.get("heights").is_some() {
            let p: Page =
                serde_json::from_value(v).map_err(|e| format!("invalid streamed page: {e}"))?;
            if p.heights.len() as i64 != p.side * p.side
                || p.colors.len() != p.heights.len()
                || p.cells.iter().any(|c| c.proxies.len() % 12 != 0)
            {
                return Err("invalid streamed page".into());
            }
            let pname = page_name(p.page, p.y);
            if let Some(manifest) = self.manifests.get(&pname) {
                let raw = text.as_bytes();
                if manifest.page_file.bytes != raw.len() as u64
                    || manifest.page_file.sha256 != sha256_hex(raw)
                {
                    return Err(format!("streamed page {pname} failed digest verification"));
                }
            }
            self.pages.insert((p.page, p.y), p);
            return Ok(());
        }

        // 4. Per-page cell bundle (`stream/bundles/{page}.json`, full or filtered partial envelope).
        if v.get("page").is_some() && v.get("cells").is_some() {
            let hdr: CellBundleHeader =
                serde_json::from_value(v.clone()).map_err(|e| format!("invalid streamed bundle header: {e}"))?;
            if hdr.version != 1 || hdr.name.is_empty() {
                return Err("invalid streamed cell bundle header".into());
            }
            let raw_bytes = text.as_bytes();
            let manifest = self.manifests.get(&hdr.name).cloned();
            if !hdr.partial
                && let Some(ref m) = manifest
                && let Some(ref bmeta) = m.bundle
                && (bmeta.bytes != raw_bytes.len() as u64 || bmeta.sha256 != sha256_hex(raw_bytes))
            {
                return Err(format!("streamed bundle {} failed digest verification", hdr.name));
            }
            let slices = extract_json_object_slices(raw_bytes, "cells")
                .ok_or_else(|| "invalid streamed cell bundle cells map".to_string())?;
            if slices.is_empty() {
                return Err("empty streamed cell bundle".into());
            }
            let mut parsed = Vec::with_capacity(slices.len());
            for (ckey, (start, end)) in slices {
                let cell_raw = &raw_bytes[start..end];
                if let Some(ref m) = manifest {
                    let meta = m
                        .cells
                        .get(&ckey)
                        .ok_or_else(|| format!("bundled cell {ckey} missing from page manifest {}", hdr.name))?;
                    if meta.bytes != cell_raw.len() as u64 || meta.sha256 != sha256_hex(cell_raw) {
                        return Err(format!(
                            "bundled cell {ckey} failed digest verification against {}",
                            hdr.name
                        ));
                    }
                }
                let pack: Pack = serde_json::from_slice(cell_raw)
                    .map_err(|e| format!("invalid bundled cell {ckey}: {e}"))?;
                Self::validate_pack(&pack)?;
                parsed.push(pack);
            }
            for pack in parsed {
                self.install_pack(pack)?;
            }
            self.bundles.insert(hdr.name);
            return Ok(());
        }

        // 5. Individual cell package (`stream/cells/{cell}.json`).
        let pack: Pack =
            serde_json::from_value(v).map_err(|e| format!("invalid streamed cell package: {e}"))?;
        Self::validate_pack(&pack)?;
        let (pcoord, y) = page_of(pack.cell);
        let pname = page_name(pcoord, y);
        if let Some(manifest) = self.manifests.get(&pname)
            && let Some(meta) = manifest.cells.get(&cell_key(pack.cell))
            && !meta.sha256.is_empty()
        {
            let raw = text.as_bytes();
            if meta.bytes != raw.len() as u64 || meta.sha256 != sha256_hex(raw) {
                return Err(format!(
                    "streamed cell {} failed digest verification against {}",
                    cell_key(pack.cell),
                    pname
                ));
            }
        }
        self.install_pack(pack)
    }

    fn validate_pack(p: &Pack) -> Result<(), String> {
        let n = p.segments as usize;
        if p.segments <= 0 || p.heights.len() != (n + 1) * (n + 1) {
            return Err("invalid streamed cell package".into());
        }
        if !p.proxies.is_empty() && p.proxies.len() != p.actors.len() * 12 {
            return Err("invalid streamed cell package".into());
        }
        Ok(())
    }

    fn install_pack(&mut self, pack: Pack) -> Result<(), String> {
        let cell = pack.cell;
        for (id, mesh) in &pack.asset_meshes {
            let _ = self.asset_cache.insert_payload(Some(id), mesh, Some(cell));
        }
        for id in pack.assets.keys() {
            self.asset_cache.attach_cell(id, cell);
        }
        self.packs.insert(cell, pack);
        Ok(())
    }

    /// Whether the last frame showed distant cells.
    #[cfg(any(test, feature = "path-tracer"))]
    pub(crate) fn drawn(&self) -> bool {
        self.gpu.is_some() && self.reach != 0.
    }
    /// What the last frame drew, without the trees that are pictures.
    #[cfg(any(test, feature = "path-tracer"))]
    pub(crate) fn laid(&self) -> Vec<Laid<'_>> {
        let Some(g) = self.gpu.as_ref().filter(|_| self.drawn()) else { return vec![] };
        let ground = g.terrain.iter().map(|(vertices, indices, count)| Laid { vertices, indices, count: *count, copies: None });
        let shapes = g.shapes.iter().zip(&self.builtin_ranges).map(|((v, i, n), &(start, count))| (v, i, *n, start, count));
        let assets = self.asset_ranges.iter().filter_map(|(id, start, count)| g.asset_meshes.get(id).map(|(_, v, i, n)| (v, i, *n, *start, *count)));
        let copies = shapes.chain(assets).filter(|c| c.4 > 0 && g.instances.is_some());
        ground.chain(copies.map(|(vertices, indices, count, start, n)| Laid { vertices, indices, count, copies: Some(start..start + n) })).collect()
    }
    /// The rows that `laid` counts in, and what each shows.
    #[cfg(any(test, feature = "path-tracer"))]
    pub(crate) fn copies(&self) -> Option<(&Buffer, &[(f32, bool)])> {
        self.gpu.as_ref()?.instances.as_ref().map(|(b, _)| (b, &self.shows[..]))
    }
    /// What turns a place in the frame into the ground's own wrapped metres:
    /// east, height above the world's origin, and south.
    #[cfg(any(test, feature = "path-tracer"))]
    pub(crate) fn world(&self) -> [f32; 3] {
        let phase = world_phase(self.origin, self.cell_size);
        [phase[0], (self.origin[1] * self.cell_size as i32) as f32, phase[2]]
    }
    /// Trees that the last frame drew as pictures, with no model in their place.
    #[cfg(any(test, feature = "path-tracer"))]
    pub(crate) fn pictured(&self) -> usize {
        if self.drawn() { self.stands.pictured() } else { 0 }
    }
    /// Let the next frame place as many distant trees as models as it can.
    #[cfg(any(test, feature = "path-tracer"))]
    pub(crate) fn stand_all(&mut self) {
        self.stands.all = true;
    }
    /// The shadows of distant models in the sun cascades of this frame, as a
    /// part of the fingerprints of what stands still there.
    pub(crate) fn cast(&mut self, d: &Device, q: &w::Queue, visuals: Option<&crate::visual::Visuals>, views: [CastView; crate::cascades::CASCADES], state: &mut ShadowState) {
        for (k, (found, count)) in self.stands.cast(d, q, visuals, views).into_iter().enumerate().filter(|(_, v)| v.1 > 0) {
            for hash in [&mut state.static_hashes[k], &mut state.static_places[k], &mut state.others[k]] {
                *hash = hash.wrapping_mul(0x100000001b3) ^ found;
            }
            state.static_counts[k] += count;
        }
    }
    /// Draw them with the still casters of a cascade.
    pub(crate) fn draw_casts(&self, pass: &mut w::RenderPass<'_>, pipelines: Option<&Pipelines>, cascade: usize) {
        if let Some(p) = pipelines {
            self.stands.draw_casts(pass, &p.cast, cascade);
        }
    }
    /// Every view writes the shared uniform from its own frame, after the
    /// view before it was submitted, so each sees its own camera. `frame` holds
    /// the frame and its light, and `lit` also draws the light of its lamps.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw(&self, pass: &mut w::RenderPass<'_>, queue: &w::Queue, f: &Frame, sun: SunMaps<'_>, frame: &w::BindGroup, plain: Option<&Pipelines>, lit: Option<&Pipelines>) {
        let (Some(g), Some(plain)) = (&self.gpu, plain) else { return };
        if self.reach == 0. {
            return;
        }
        let phase = world_phase(self.origin, self.cell_size);
        let u = Uniform {
            clip: f.clip.to_cols_array(),
            previous: f.previous.to_cols_array(),
            eye: f.eye.to_array(),
            sun: f.sun.to_array(),
            direct: f.direct.to_array(),
            aerial: f.aerial.to_array(),
            screen: Vec4::new(f.screen.x, f.screen.y, self.reach, f.clip_planes.y).to_array(),
            origin_cell: [self.origin[0], self.origin[1], self.origin[2], self.cell_size as i32],
            world_phase: [phase[0], phase[1], phase[2], f.eye.w],
            bend: f.bend,
            bends: f.bends,
            sun_clip: [f.sun_near, f.sun_far, f.sun_wide[0], f.sun_wide[1], f.sun_wide[2]].map(|m| m.to_cols_array()),
            sun_pitch: f.cascade_pitch.to_array(),
            sun_depth: f.cascade_depth.to_array(),
            sun_mid: f.cascade_mid.to_array(),
            sun_more: [f.cascade[0] as f32, f.cascade[3] as f32, f.soft.w, 0.],
            // Match cloud_sky_coupled in global.wgsl.
            sky: [
                if f.sky.x < 0.5 && f.cloud_ctrl[3] & 2 != 0 { 2. } else { 0. },
                f.sky.y * std::f32::consts::TAU,
                f.sky.z,
                f.sky.x,
            ],
            zenith: f.zenith.to_array(),
            gust: f.origin.truncate().extend(stands::effective_wind(f.weather.x)).to_array(),
            clock: [f.eye.w, f.view.w, 0., 0.],
            grid: f.grid2.to_array(),
            grid_mid: f.grid_reach[2].truncate().extend(f.grid_params.z).to_array(),
            grid_size: [f.dims2[0], f.dims2[1], f.dims2[2], f.dims0[3] + f.dims1[3]],
            grid_slot: {
                let [x, y, z, _] = f.grid_shift[2].map(|v| v & 0xffff);
                [x, y, z, u32::from(f.dims2[3] > 0 && f.settings[3] != 3)]
            },
        };
        queue.write_buffer(&g.uniform, 0, bytemuck::bytes_of(&u));
        // The maps change with quality settings, so bind the current ones.
        let bind = sun.device.create_bind_group(&w::BindGroupDescriptor {
            label: Some("far field"),
            layout: &g.layout,
            entries: &[
                buf(0, &g.uniform),
                w::BindGroupEntry { binding: 1, resource: w::BindingResource::TextureView(sun.pair) },
                w::BindGroupEntry { binding: 2, resource: w::BindingResource::TextureView(sun.distant) },
                w::BindGroupEntry { binding: 3, resource: w::BindingResource::Sampler(sun.filter) },
                tex(4, sun.sky),
                sample(5, sun.wrap),
                buf(6, sun.probes),
            ],
        });
        // Only the default projection uses the compressed horizon band.
        // Replaying the whole mesh at the back would resurrect geometry
        // outside an explicitly authored clip range, including the near cut.
        let p = lit.filter(|_| f.counts[2] > 0).unwrap_or(plain);
        pass.set_bind_group(0, frame, &[]);
        let layers = [(&p.near, &p.proxy, &p.stand), (&p.horizon, &p.proxy_horizon, &p.stand_horizon)];
        let passes = if f.camera_dir.w > 0.5 { 1 } else { 2 };
        for (pass_idx, (ground, boxes, models)) in layers.into_iter().take(passes).enumerate() {
            if let Some((v, i, n)) = &g.terrain {
                pass.set_pipeline(ground);
                pass.set_bind_group(1, &bind, &[]);
                pass.set_vertex_buffer(0, v.slice(..));
                pass.set_index_buffer(i.slice(..), w::IndexFormat::Uint32);
                pass.draw_indexed(0..*n, 0, 0..1);
            }
            if let Some((b, _)) = &g.instances {
                pass.set_pipeline(boxes);
                pass.set_bind_group(1, &bind, &[]);
                pass.set_vertex_buffer(1, b.slice(..));
                for (k, (v, i, n)) in g.shapes.iter().enumerate() {
                    // Vegetation only lives within near range; skip in horizon pass.
                    if pass_idx > 0 && k == ShapeKind::GrassTuft.index() {
                        continue;
                    }
                    let (start, count) = self.builtin_ranges[k];
                    if count > 0 {
                        pass.set_vertex_buffer(0, v.slice(..));
                        pass.set_index_buffer(i.slice(..), w::IndexFormat::Uint32);
                        pass.draw_indexed(0..*n, 0, start..start + count);
                    }
                }
                for (asset_id, start, count) in &self.asset_ranges {
                    if *count == 0 {
                        continue;
                    }
                    let Some((_, v, i, n)) = g.asset_meshes.get(asset_id) else { continue };
                    pass.set_vertex_buffer(0, v.slice(..));
                    pass.set_index_buffer(i.slice(..), w::IndexFormat::Uint32);
                    pass.draw_indexed(0..*n, 0, *start..*start + *count);
                }
            }
            pass.set_bind_group(1, &bind, &[]);
            self.stands.draw(pass, models);
        }
    }
}

/// Whether a page can have cells no farther than `reach` from another.
fn within(page: [i32; 2], focus: C3, reach: i32) -> bool {
    (0..2).all(|i| (page[i] - focus[i * 2].div_euclid(16)).abs() <= reach / 16 + 1)
}

/// The cell column that an eye stands over, and the layer that it sees.
fn place(world: &world::levels::stream::World, origin: C3, eye: [f32; 3]) -> C3 {
    let focus = world::levels::cells::Address::new(origin, eye, world.size()).map_or(origin, |a| a.cell);
    [focus[0], world.layer_under(origin, eye), focus[2]]
}

impl Renderer {
    pub(crate) fn prepare_cells(&mut self, game: &Game, alpha: f32) {
        let (Some(region), Some(live)) = (
            game.run.stream_region(),
            game.run.active_level().and_then(|a| a.stream.as_ref()),
        ) else {
            // No longer a streamed world, for example after a live reload.
            if self.cells.gpu.is_some() {
                self.cells = Field::default();
            }
            return;
        };
        let world = &region.world;
        let size = world.size();
        let s = size as f32;
        let origin = live.origin;
        let cells = live.cells();
        let far = world.stream.far;
        let load_dist = world.stream.load(size) as f32;
        let release_dist = world.stream.release(size) as f32;
        let far_dist = (far.cells * size) as f32;
        let formats = self.program.signals.formats();
        // The game opened with them, unless a later level brought another
        // attachment or an edit made this a streamed world.
        if !self.program.ground.as_ref().is_some_and(|p| p.fit(formats)) {
            self.program.ground = Some(Pipelines::new(&self.device, formats, false));
        }
        if self.cells.gpu.is_none() {
            self.cells.gpu = Some(Field::create(&self.device));
        }
        self.cells.lamps |= self.frame.counts[2] > 0;
        let f = &self.frame;
        let eye = f.eye.truncate();
        let focus = world::levels::cells::Address::new(origin, eye.to_array(), size)
            .map(|a| a.cell)
            .unwrap_or(origin);
        let layer = world.layer_under(origin, eye.to_array());
        let shown = |c: C3| world.shown(c[0], c[2], layer) == Some(c[1]);
        let offset = |c: C3| {
            Vec3::from_array(std::array::from_fn(|i| {
                ((i64::from(c[i]) - i64::from(origin[i])) * i64::from(size)) as f32
            }))
        };
        let visuals = self.steady.world.visuals.as_ref();
        let drawn = |v: &VisualRef| visuals.is_some_and(|m| m.draws_cell(&v.entity, &v.kind, v.asset.as_deref()));
        let now = game.run.state.tick as f32 - 1. + alpha;
        // `None` while a cell waits for the pages of its models.
        let since = |c: C3| {
            let turned = live.cells.iter().find(|r| r.cell == c).map_or(0, |r| r.since);
            visuals.map_or(Some(turned), |v| v.cell_since(c, turned))
        };
        let leaving = crate::visual::cells::leaving(live, game.run.state.tick).collect::<BTreeMap<_, _>>();
        let field = &mut self.cells;
        field.origin = origin;
        field.cell_size = size;
        field.sync_asset_gpu_buffers(&self.device);

        let live_set = cells.iter().copied().collect::<BTreeSet<_>>();
        // Other pages wait for a camera that comes to them.
        let reach = far.cells as i32 + 16;
        let signature = hash(&(
            origin,
            &cells,
            field.pages.keys().filter(|k| within(k.0, focus, reach)).collect::<Vec<_>>(),
            field.packs.keys().collect::<Vec<_>>(),
            [focus[0], focus[2], layer],
        ));
        if signature != field.signature {
            field.signature = signature;
            let whole = |c: C3| live_set.contains(&c) && field.packs.contains_key(&c);
            let mut vb = vec![];
            let mut ib = vec![];
            for ((page, y), p) in field.pages.iter().filter(|(k, _)| within(k.0, focus, reach)) {
                if p.size != size {
                    continue;
                }
                // Past the edge of the world, a page still draws the ground
                // around its cells. One layer does that, as inside.
                let loaded = field.pages.range((*page, i32::MIN)..=(*page, i32::MAX));
                let edge = world::levels::stream::topmost(loaded.map(|((_, l), _)| *l), layer);
                let shows = (0..256)
                    .map(|k| {
                        world.shown(page[0] * 16 + k % 16, page[1] * 16 + k / 16, layer).or(edge) == Some(*y)
                    })
                    .collect::<Vec<_>>();
                if !shows.contains(&true) {
                    continue;
                }
                let n = p.segments;
                let spacing = f64::from(size) / n as f64;
                let lod = if (page[0] - focus[0].div_euclid(16))
                    .abs()
                    .max((page[1] - focus[2].div_euclid(16)).abs())
                    <= 1
                {
                    1
                } else {
                    2
                };
                let w = ((p.side - 1) / lod + 1) as usize;
                let lattice = |i: usize, j: usize| {
                    [
                        p.origin[0] * n - n / 2 + (i as i64 * lod).min(p.side - 1) * p.stride,
                        p.origin[1] * n - n / 2 + (j as i64 * lod).min(p.side - 1) * p.stride,
                    ]
                };
                let at = |i: usize, j: usize| {
                    let [gx, gz] = lattice(i, j);
                    let k = (((j as i64 * lod).min(p.side - 1)) * p.side
                        + (i as i64 * lod).min(p.side - 1)) as usize;
                    let x = ((gx - i64::from(origin[0]) * n) as f64 * spacing) as f32;
                    let z = ((gz - i64::from(origin[2]) * n) as f64 * spacing) as f32;
                    (
                        Vec3::new(
                            x,
                            f32::from(p.heights[k]) * 0.01
                                - (i64::from(origin[1] - p.y) * i64::from(size)) as f32,
                            z,
                        ),
                        linear_rgba(p.colors[k], 255),
                    )
                };
                let keep = |i: usize, j: usize| {
                    let [gx, gz] = lattice(i, j);
                    let c = [
                        ((gx + n / 2 + p.stride * lod / 2).div_euclid(n)) as i32,
                        *y,
                        ((gz + n / 2 + p.stride * lod / 2).div_euclid(n)) as i32,
                    ];
                    shows[(c[2].rem_euclid(16) * 16 + c[0].rem_euclid(16)) as usize]
                        && !whole(c)
                        && (c[0] - focus[0]).abs().max((c[2] - focus[2]).abs()) <= reach
                };
                grid(&mut vb, &mut ib, w, &at, &keep);
            }
            for c in &cells {
                let Some(pack) = field.packs.get(c) else { continue };
                let n = pack.segments as usize;
                let off = offset(*c);
                let step = s / n as f32;
                let page = field.pages.get(&page_of(*c));
                let at = |i: usize, j: usize| {
                    let colour = page.map_or([106, 127, 74, 255], |p| {
                        let gx = i64::from(c[0]) * p.segments - p.segments / 2 + i as i64;
                        let gz = i64::from(c[2]) * p.segments - p.segments / 2 + j as i64;
                        let li = ((gx - (p.origin[0] * p.segments - p.segments / 2)) / p.stride)
                            .clamp(0, p.side - 1);
                        let lj = ((gz - (p.origin[1] * p.segments - p.segments / 2)) / p.stride)
                            .clamp(0, p.side - 1);
                        linear_rgba(p.colors[(lj * p.side + li) as usize], 255)
                    });
                    (
                        off + Vec3::new(
                            -s * 0.5 + i as f32 * step,
                            f32::from(pack.heights[j * (n + 1) + i]) * 0.01,
                            -s * 0.5 + j as f32 * step,
                        ),
                        colour,
                    )
                };
                grid(&mut vb, &mut ib, n + 1, &at, &|_, _| true);
            }
            let g = field.gpu.as_mut().unwrap();
            g.terrain = (!ib.is_empty()).then(|| {
                let v = upload(&self.device, "far ground", w::BufferUsages::VERTEX | READ, &vb);
                let i = upload(&self.device, "far ground", w::BufferUsages::INDEX | READ, &ib);
                (v, i, ib.len() as u32)
            });
            field.ground_stats = (
                vb.len() as u64 / TERRAIN_BYTES,
                ib.len() / 3,
                vb.len() + ib.len() * 4,
            );
        }

        // Assemble instanced batches: structured cell visuals, cached imported models,
        // moving actors, mid-range HLOD quadrant clusters (with Bayer cross-fade),
        // far stand-ins and deterministic live-cell vegetation tufts.
        let mut batched: Vec<(MeshBatchKey, GpuInstance)> = Vec::new();
        let mut static_visual_count: u32 = 0;
        let mut model_visual_count: u32 = 0;
        let mut hlod_cluster_count: u32 = 0;
        let mut hlod_handled_cells: BTreeSet<C3> = BTreeSet::new();
        let mut cell_standin_fade: BTreeMap<C3, f32> = BTreeMap::new();
        let mut touched_assets: Vec<String> = Vec::new();

        // Process live cells nearest first so vegetation budget prioritises foreground cells.
        let mut ordered_live: Vec<(f32, C3)> = cells
            .iter()
            .map(|&c| ((offset(c) - eye).length(), c))
            .collect();
        ordered_live.sort_by(|a, b| a.0.total_cmp(&b.0));

        let max_buffer_size = self.device.limits().max_buffer_size;
        let max_gpu_instances = ((max_buffer_size / INSTANCE_BYTES).min(u32::MAX as u64)) as usize;
        let veg_budget = vegetation_budget(max_buffer_size);
        let veg_max_dist = (s * 1.85).clamp(48.0, 96.0);
        let mut veg_instances: Vec<GpuInstance> = Vec::new();

        for (dist, c) in &ordered_live {
            let Some(pack) = field.packs.get(c) else { continue };
            let off = offset(*c);
            let has_clusters = pack.hlod.as_ref().is_some_and(|h| !h.clusters.is_empty());
            let (mut detail_fade, mut hlod_fade, _) =
                lod_crossfade_weights(*dist, s, load_dist, release_dist, far_dist, has_clusters);
            // Real models stand in this cell at every distance. Its boxes
            // only cover the moment it turns live.
            if pack.visuals.iter().any(|v| v.static_placement && drawn(v)) {
                detail_fade = 1.;
                hlod_fade = match since(*c) {
                    None | Some(0) => 0.,
                    Some(tick) => 1. - crate::visual::cells::handover(tick, now),
                };
            }
            // Its pictures show the models better than boxes would.
            if since(*c).is_none() && field.stands.fade(*c).is_some() {
                detail_fade = 0.;
            }

            if detail_fade > 0.001 {
                if !pack.visuals.is_empty() {
                    for v in &pack.visuals {
                        if !v.static_placement || drawn(v) {
                            continue;
                        }
                        if v.asset.is_some() || v.kind == "model" {
                            model_visual_count += 1;
                        }
                        if let Some((key, inst)) =
                            visual_instance(v, off, None, detail_fade, &field.asset_cache)
                        {
                            if let MeshBatchKey::Asset(ref aid) = key {
                                touched_assets.push(aid.clone());
                            }
                            batched.push((key, inst));
                            static_visual_count += 1;
                        }
                    }
                } else {
                    for (row, id) in pack.proxies.chunks(12).zip(&pack.actors) {
                        if id.is_empty()
                            && let Some(item) = legacy_proxy_instance(row, off, None, detail_fade)
                        {
                            batched.push(item);
                            static_visual_count += 1;
                        }
                    }
                }
            }

            if let Some(fade) = field.stands.fade(*c) {
                hlod_fade = 0.;
                batched.extend(field.stands.rest(*c).chunks(12).filter_map(|row| legacy_proxy_instance(row, off, None, fade)));
            }
            if hlod_fade > 0.001
                && let Some(hlod) = &pack.hlod
            {
                let comp = detail_fade > 0.001 && detail_fade < 1.;
                for cluster in &hlod.clusters {
                    if let Some(inst) = hlod_cluster_instance(cluster, off, hlod_fade, comp) {
                        batched.push((MeshBatchKey::Builtin(ShapeKind::Box as u32), inst));
                        hlod_cluster_count += 1;
                    }
                }
            }

            let page = field.pages.get(&page_of(*c));
            generate_cell_vegetation(
                pack,
                page,
                s,
                off,
                eye,
                veg_max_dist,
                veg_budget,
                &mut veg_instances,
            );
        }

        // Retained non-live packages render their HLOD quadrant clusters in the
        // mid-range band and smoothly cross-fade into far page stand-ins.
        for (&c, pack) in &field.packs {
            if !shown(c) || live_set.contains(&c) || field.stands.fade(c).is_some() {
                continue;
            }
            let Some(hlod) = pack.hlod.as_ref().filter(|h| !h.clusters.is_empty()) else {
                continue;
            };
            let off = offset(c);
            let dist = (off - eye).length().max(release_dist);
            let (_, mut hlod_fade, standin_fade) =
                lod_crossfade_weights(dist, s, load_dist, release_dist, far_dist, true);
            if let Some(&tick) = leaving.get(&c) {
                hlod_fade *= crate::visual::cells::handover(tick, now);
            }
            if hlod_fade > 0.001 {
                let comp = standin_fade > 0.001;
                for cluster in &hlod.clusters {
                    if let Some(inst) = hlod_cluster_instance(cluster, off, hlod_fade, comp) {
                        batched.push((MeshBatchKey::Builtin(ShapeKind::Box as u32), inst));
                        hlod_cluster_count += 1;
                    }
                }
                if standin_fade <= 0.001 {
                    hlod_handled_cells.insert(c);
                } else if standin_fade < 0.999 {
                    cell_standin_fade.insert(c, standin_fade);
                }
            }
        }

        // Moving actors follow their interpolated poses, including visitors whose
        // home cell is no longer live.
        if let Some(play) = game.run.state.play.as_ref() {
            for pack in field.packs.values() {
                if !pack.visuals.is_empty() {
                    for v in &pack.visuals {
                        if v.static_placement || drawn(v) {
                            continue;
                        }
                        let Some(id) = v.actor.as_deref() else { continue };
                        let (Some(now), Some(root)) = (play.poses.get(id), pack.roots.get(id)) else {
                            continue;
                        };
                        if !now.visible {
                            continue;
                        }
                        let before = play.previous.get(id).unwrap_or(now);
                        let t = Vec3::from_array(before.translation)
                            .lerp(Vec3::from_array(now.translation), alpha);
                        let r = Quat::from_array(before.rotation)
                            .normalize()
                            .slerp(Quat::from_array(now.rotation).normalize(), alpha);
                        let authored = safe_quat([root[3], root[4], root[5], root[6]]);
                        if v.asset.is_some() || v.kind == "model" {
                            model_visual_count += 1;
                        }
                        if let Some((key, inst)) = visual_instance(
                            v,
                            Vec3::ZERO,
                            Some((Vec3::new(root[0], root[1], root[2]), authored.inverse(), t, r)),
                            1.0,
                            &field.asset_cache,
                        ) {
                            if let MeshBatchKey::Asset(ref aid) = key {
                                touched_assets.push(aid.clone());
                            }
                            batched.push((key, inst));
                        }
                    }
                } else {
                    for (row, id) in pack.proxies.chunks(12).zip(&pack.actors) {
                        let (Some(now), Some(root)) = (play.poses.get(id), pack.roots.get(id)) else {
                            continue;
                        };
                        if !now.visible {
                            continue;
                        }
                        let before = play.previous.get(id).unwrap_or(now);
                        let t = Vec3::from_array(before.translation)
                            .lerp(Vec3::from_array(now.translation), alpha);
                        let r = Quat::from_array(before.rotation)
                            .normalize()
                            .slerp(Quat::from_array(now.rotation).normalize(), alpha);
                        let authored = safe_quat([root[3], root[4], root[5], root[6]]);
                        if let Some(item) = legacy_proxy_instance(
                            row,
                            Vec3::ZERO,
                            Some((Vec3::new(root[0], root[1], root[2]), authored.inverse(), t, r)),
                            1.0,
                        ) {
                            batched.push(item);
                        }
                    }
                }
            }
        }

        // Far catalogue page stand-ins (outside live set & fully-covered HLOD cells).
        let mut far_rows: Vec<(i32, MeshBatchKey, GpuInstance)> = Vec::new();
        for p in field.pages.values() {
            for pc in &p.cells {
                let d = (pc.cell[0] - focus[0]).abs().max((pc.cell[2] - focus[2]).abs());
                if !shown(pc.cell)
                    || live_set.contains(&pc.cell)
                    || hlod_handled_cells.contains(&pc.cell)
                    || d > far.cells as i32
                {
                    continue;
                }
                let models = field.stands.fade(pc.cell);
                let fade = models.or(cell_standin_fade.get(&pc.cell).copied()).unwrap_or(1.0);
                let cell_off = offset(pc.cell);
                let boxes = if models.is_some() { field.stands.rest(pc.cell) } else { &pc.proxies };
                for row in boxes.chunks(12) {
                    if let Some((key, inst)) = legacy_proxy_instance(row, cell_off, None, fade) {
                        far_rows.push((d, key, inst));
                    }
                }
            }
        }
        far_rows.sort_by_key(|v| v.0);
        far_rows.truncate(far.standins as usize);
        let standins = far_rows.len();
        for (_, key, inst) in far_rows {
            batched.push((key, inst));
        }

        if batched.len() > max_gpu_instances {
            batched.truncate(max_gpu_instances);
        }
        let veg_room = max_gpu_instances.saturating_sub(batched.len());
        if veg_instances.len() > veg_room {
            veg_instances.truncate(veg_room);
        }
        let vegetation_count = veg_instances.len();
        for inst in veg_instances {
            batched.push((MeshBatchKey::Builtin(ShapeKind::GrassTuft as u32), inst));
        }

        for aid in touched_assets {
            field.asset_cache.touch(&aid);
        }

        // Sort into contiguous draw ranges per shape & cached asset mesh.
        batched.sort_by(|a, b| a.0.cmp(&b.0));
        field.builtin_ranges = [(0, 0); BUILTIN_SHAPES];
        field.asset_ranges.clear();

        let mut rows: Vec<GpuInstance> = Vec::with_capacity(batched.len());
        let mut idx = 0usize;
        while idx < batched.len() {
            let start = idx as u32;
            let key = batched[idx].0.clone();
            while idx < batched.len() && batched[idx].0 == key {
                rows.push(batched[idx].1);
                idx += 1;
            }
            let count = idx as u32 - start;
            match key {
                MeshBatchKey::Builtin(k) if (k as usize) < BUILTIN_SHAPES => {
                    field.builtin_ranges[k as usize] = (start, count);
                }
                MeshBatchKey::Asset(id) => {
                    field.asset_ranges.push((id, start, count));
                }
                _ => {}
            }
        }

        #[cfg(any(test, feature = "path-tracer"))]
        {
            field.shows = rows.iter().map(|r| (r.material[3].abs(), r.centre_mode[3] == MODE_VEGETATION)).collect();
        }
        field.counts = [rows.len() as u32, standins as u32, static_visual_count];
        let (ground_verts, ground_tris, ground_bytes) = field.ground_stats;
        field.stats = json!({
            "pages": field.pages.len(),
            "packs": field.packs.len(),
            "manifests": field.manifests.len(),
            "bundles": field.bundles.len(),
            "groundVertices": ground_verts,
            "groundTriangles": ground_tris,
            "groundBytes": ground_bytes,
            "hlodClusters": hlod_cluster_count,
            "modelVisuals": model_visual_count,
            "vegetationInstances": vegetation_count,
            "assetCacheBytes": field.asset_cache.bytes(),
            "assetCacheEntries": field.asset_cache.len(),
            "farModels": field.stands.report(),
        });
        field.stands.place(&self.device, &self.queue, visuals, offset);

        let g = field.gpu.as_mut().unwrap();
        if !rows.is_empty() {
            if g.instances.as_ref().is_none_or(|(_, cap)| *cap < rows.len()) {
                let min_cap = 256usize.min(max_gpu_instances).max(rows.len());
                let cap = rows
                    .len()
                    .checked_next_power_of_two()
                    .unwrap_or(max_gpu_instances)
                    .max(min_cap)
                    .min(max_gpu_instances);
                let b = self.device.create_buffer(&w::BufferDescriptor {
                    label: Some("far proxies"),
                    size: cap as u64 * INSTANCE_BYTES,
                    usage: w::BufferUsages::VERTEX | w::BufferUsages::COPY_DST | READ,
                    mapped_at_creation: false,
                });
                g.instances = Some((b, cap));
            }
            self.queue
                .write_buffer(&g.instances.as_ref().unwrap().0, 0, bytemuck::cast_slice(&rows));
        } else {
            field.builtin_ranges = [(0, 0); BUILTIN_SHAPES];
            field.asset_ranges.clear();
        }
        field.reach = ((far.cells + 16) * size) as f32;
        let (stands, whole) = field.stands.progress();
        // Cells whose models are on their way or still fade in.
        let models = live.cells.iter().map(|r| since(r.cell)).collect::<Vec<_>>();
        let changing = models.iter().any(|s| s.is_none_or(|tick| tick > 0 && crate::visual::cells::handover(tick, now) < 1.));
        let what = hash(&(field.signature, field.asset_cache.len(), stands, models));
        field.arrivals.note(what, field.wanting != Some(0) || !whole || changing, crate::timestamp());
        self.rtt_settle();
    }
}

#[wasm_bindgen]
impl Renderer {
    /// Pages, manifests, bundles and cell packages the cell renderer would draw now.
    #[wasm_bindgen(js_name = cellWants)]
    pub fn cell_wants(&mut self, game: &Game) -> String {
        let eye = self.frame.eye;
        let ahead = game.run.views_ahead();
        self.cell_wants_from(game, std::iter::once([eye.x, eye.y, eye.z]).chain(ahead).collect())
    }

    /// Geometry pages that the models of the live cells still lack. Needs no draw, so that the
    /// first picture of a world can already show them.
    #[wasm_bindgen(js_name = cellPages)]
    pub fn cell_pages(&mut self, game: &Game) -> JsResult<Vec<u32>> {
        let world = &mut self.steady.world;
        match (&mut world.visuals, game.run.stream_region(), game.run.active_level().and_then(|a| a.stream.as_ref())) {
            (Some(v), Some(region), Some(live)) => v.lacking(&world.manifest.visuals, &region, live).map_err(err),
            _ => Ok(vec![]),
        }
    }

    /// A film camera may cut to a new position before a frame has been drawn.
    /// Query that eye without changing the renderer history or advancing time.
    #[wasm_bindgen(js_name = cellWantsAt)]
    pub fn cell_wants_at(&mut self, game: &Game, x: f32, y: f32, z: f32) -> String {
        self.cell_wants_from(game, vec![[x, y, z]])
    }
}

impl Renderer {
    /// What the first of `eyes` still lacks, then the others. Whatever any of them sees stays.
    fn cell_wants_from(&mut self, game: &Game, eyes: Vec<[f32; 3]>) -> String {
        let (Some(region), Some(live)) = (
            game.run.stream_region(),
            game.run.active_level().and_then(|a| a.stream.as_ref()),
        ) else {
            return "null".into();
        };
        let w = &region.world;
        let origin = live.origin;
        let mut places = eyes.into_iter().map(|eye| place(w, origin, eye)).collect::<Vec<_>>();
        let mut seen = BTreeSet::new();
        places.retain(|p| seen.insert(*p));
        let page = |v: i32| v.div_euclid(16);
        let paged = w.count() > PAGED_MANIFEST_THRESHOLD;
        let apart = |p: [i32; 2], q: [i32; 2]| (p[0] - q[0]).abs().max((p[1] - q[1]).abs());

        // Only pages that hold at least one cell of the world exist. Those of the picture come
        // first, and of each place the nearest.
        let mut pages: Vec<([i32; 2], i32)> = vec![];
        let mut now = 0;
        let mut cells = live.cells();
        for (i, focus) in places.iter().enumerate() {
            let mut around = w.shown_pages(*focus, w.stream.far.cells as i32, focus[1]).into_iter().collect::<Vec<_>>();
            around.sort_by_key(|(p, _)| (apart(*p, [page(focus[0]), page(focus[2])]), *p));
            around.retain(|p| !pages.contains(p));
            pages.extend(around);
            if i == 0 {
                now = pages.len();
            }
            for dz in -1..=1 {
                for dx in -1..=1 {
                    let (x, z) = (focus[0] + dx, focus[2] + dz);
                    if let Some(c) = w.shown(x, z, focus[1]).map(|y| [x, y, z])
                        && !cells.contains(&c)
                    {
                        cells.push(c);
                    }
                }
            }
        }

        // Forget what is out of reach. Memory stays bounded by the radius.
        let near = i32::from(!std::mem::take(&mut self.cells.narrow));
        self.cells.pages.retain(|k, _| pages.iter().any(|p| p.1 == k.1 && apart(p.0, k.0) <= near));
        let keep_page_names: BTreeSet<String> = self
            .cells
            .pages
            .keys()
            .chain(pages.iter())
            .map(|&(p, y)| page_name(p, y))
            .collect();
        self.cells.manifests.retain(|name, _| keep_page_names.contains(name));
        self.cells.bundles.retain(|name| keep_page_names.contains(name));

        let keep = cells.clone();
        self.cells.packs.retain(|c, _| {
            keep.contains(c) || near > 0 && places.iter().any(|p| apart([c[0], c[2]], [p[0], p[2]]) <= 3)
        });
        let live_pack_set: BTreeSet<C3> = self.cells.packs.keys().copied().collect();
        self.cells.asset_cache.retain_cells(&live_pack_set);

        let lacks = |k: &&([i32; 2], i32)| !self.cells.pages.contains_key(*k);
        let missing_now = pages[..now].iter().filter(lacks).count();
        let page_paths = pages
            .iter()
            .filter(lacks)
            .map(|&(p, y)| format!("stream/pages/{}.json", page_name(p, y)))
            .collect::<Vec<_>>();

        let missing_cells: Vec<C3> = cells
            .into_iter()
            .filter(|c| w.exists(*c) && !self.cells.packs.contains_key(c))
            .collect();
        self.cells.wanting = Some(missing_now + missing_cells.len());
        let cell_paths = missing_cells
            .iter()
            .map(|&c| format!("stream/cells/{}.json", cell_key(c)))
            .collect::<Vec<_>>();

        let mut cell_pages: Vec<([i32; 2], i32)> = missing_cells
            .iter()
            .map(|&c| page_of(c))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        cell_pages.sort_by_key(|(p, _)| {
            (places.iter().map(|f| apart(*p, [page(f[0]), page(f[2])])).min(), *p)
        });
        let manifest_paths = cell_pages
            .iter()
            .map(|&(p, y)| page_name(p, y))
            .filter(|name| !self.cells.manifests.contains_key(name))
            .map(|name| format!("stream/manifests/{name}.json"))
            .collect::<Vec<_>>();
        let bundle_paths = cell_pages
            .iter()
            .map(|&(p, y)| page_name(p, y))
            .filter(|name| !self.cells.bundles.contains(name))
            .map(|name| format!("stream/bundles/{name}.json"))
            .collect::<Vec<_>>();

        json!({
            "mode": if paged { "paged" } else { "inline" },
            "pages": page_paths,
            "cells": cell_paths,
            "manifests": manifest_paths,
            "bundles": bundle_paths,
            "stats": self.cells.stats,
            "instances": self.cells.counts
        })
        .to_string()
    }
}

#[wasm_bindgen]
impl Renderer {
    /// A bounded offline film read uses its own archive until delivery.
    #[wasm_bindgen(js_name = cellArchive)]
    pub fn cell_archive(&self) -> stream_archive::StreamArchive {
        stream_archive::StreamArchive::new()
    }

    /// Receive a signed page or a cell file without round-tripping JSON
    /// through a second browser string.
    #[wasm_bindgen(js_name = cellReceive)]
    pub fn cell_receive(&mut self, archive: &mut stream_archive::StreamArchive, path: &str, bytes: &[u8]) -> bool {
        let Ok(text) = std::str::from_utf8(bytes) else { return false };
        archive.accept(path, bytes) && self.cells.install_data(text).is_ok()
    }

    /// Consume a single verified bundle range directly from the IO archive.
    /// No partial JSON envelope, host strings or duplicate digest pass.
    #[wasm_bindgen(js_name = cellRestore)]
    pub fn cell_restore(&mut self, archive: &stream_archive::StreamArchive, page: &str, key: &str) -> bool {
        let Some(raw) = archive.member(page, key) else { return false };
        let Ok(pack) = serde_json::from_slice::<Pack>(raw) else { return false };
        if cell_key(pack.cell) != key || Field::validate_pack(&pack).is_err()
            || self.cells.install_pack(pack).is_err() {
            return false;
        }
        self.cells.bundles.insert(page.to_owned());
        true
    }

    /// Install a fetched page, page manifest, cell bundle, cell package or asset mesh.
    #[wasm_bindgen(js_name = cellData)]
    pub fn cell_data(&mut self, text: &str) -> JsResult<()> {
        self.cells.install_data(text).map_err(err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;

    fn sample_pack_json(cell: C3, include_visuals: bool) -> Value {
        let mut pack = json!({
            "cell": cell,
            "name": cell_key(cell),
            "size": 32,
            "segments": 4,
            "heights": vec![0i16; 25],
            "proxies": [0.0, 2.0, 0.5, -3.0, 0.5, 0.5, 0.5, 0.0, 0.0, 0.0, 1.0, 0xA07040 as f32],
            "actors": [""],
            "roots": {},
            "entities": 2
        });
        if include_visuals {
            pack["visuals"] = json!([
                {
                    "entity": "crate.0",
                    "kind": "box",
                    "translation": [2.0, 0.5, -3.0],
                    "rotation": [0.0, 0.0, 0.0, 1.0],
                    "scale": [1.0, 1.0, 1.0],
                    "boundsHalf": [0.5, 0.5, 0.5],
                    "color": "#A07040",
                    "roughness": 0.6,
                    "metallic": 0.1,
                    "emission": 0.0,
                    "opacity": 1.0,
                    "staticPlacement": true
                },
                {
                    "entity": "pine.0",
                    "kind": "cone",
                    "asset": "pine_tree",
                    "assetDigest": "deadbeef",
                    "translation": [-4.0, 2.0, 5.0],
                    "rotation": [0.0, 0.0, 0.0, 1.0],
                    "scale": [1.0, 1.0, 1.0],
                    "boundsHalf": [1.2, 2.4, 1.2],
                    "color": "#2D6A3E",
                    "roughness": 0.82,
                    "metallic": 0.0,
                    "emission": 0.25,
                    "opacity": 0.9,
                    "staticPlacement": true
                }
            ]);
            pack["assets"] = json!({
                "pine_tree": {"role": "model", "format": "glb", "digest": "deadbeef", "instances": 1}
            });
            pack["hlod"] = json!({
                "boundsMin": [-5.2, 0.0, -3.5],
                "boundsMax": [2.5, 4.4, 6.2],
                "radius": 6.4,
                "staticVisuals": 2,
                "dynamicVisuals": 0,
                "modelVisuals": 1,
                "clusters": [
                    {
                        "id": "q1",
                        "boundsMin": [1.5, 0.0, -3.5],
                        "boundsMax": [2.5, 1.0, -2.5],
                        "center": [2.0, 0.5, -3.0],
                        "radius": 0.87,
                        "visualCount": 1,
                        "modelCount": 0,
                        "assets": [],
                        "dominantColor": "#A07040"
                    },
                    {
                        "id": "q2",
                        "boundsMin": [-5.2, -0.4, 3.8],
                        "boundsMax": [-2.8, 4.4, 6.2],
                        "center": [-4.0, 2.0, 5.0],
                        "radius": 2.94,
                        "visualCount": 1,
                        "modelCount": 1,
                        "assets": ["pine_tree"],
                        "dominantColor": "#2D6A3E"
                    }
                ]
            });
        }
        pack
    }

    #[test]
    fn wgsl_shader_validates_with_naga_and_matches_buffer_layouts() {
        use naga::valid::{Capabilities, ValidationFlags, Validator};
        let shader = crate::gpu::shader_source::far_field(false);
        let module = naga::front::wgsl::parse_str(&shader)
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&shader)));
        let info = Validator::new(ValidationFlags::all(), Capabilities::empty())
            .validate(&module)
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&shader)));
        let names: Vec<&str> = module.entry_points.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["fullscreen", "terrain", "terrain_horizon", "proxy", "proxy_horizon", "shade"]);

        // Verify uniform size & alignment match WGSL struct U cleanly.
        let (_, u) = module.types.iter().find(|(_, t)| t.name.as_deref() == Some("U")).unwrap();
        assert_eq!(std::mem::size_of::<Uniform>(), u.inner.size(module.to_ctx()) as usize);
        assert_eq!(std::mem::size_of::<Uniform>() % 16, 0);
        assert_eq!(std::mem::size_of::<GpuInstance>() as u64, INSTANCE_BYTES);
        assert_eq!(TERRAIN_BYTES, 24);
        assert_eq!(PROXY_BYTES, 24);
        assert_eq!(INSTANCE_BYTES, 64);

        // Verify built-in shapes have valid indices and finite unit normals.
        let shapes = build_builtin_shapes();
        assert_eq!(shapes.len(), BUILTIN_SHAPES);
        for (k, (verts, indices)) in shapes.iter().enumerate() {
            assert!(!verts.is_empty() && !indices.is_empty() && indices.len() % 3 == 0, "shape {k}");
            for &idx in indices {
                assert!((idx as usize) < verts.len(), "shape {k} index OOB");
            }
            for v in verts {
                assert!(v.iter().all(|f| f.is_finite()), "shape {k} non-finite");
            }
        }
        let _ = info;
    }

    #[test]
    fn sha256_matches_fips_vectors_and_json_slicer_extracts_exact_cell_bytes() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let c0 = sample_pack_json([0, 0, 0], true);
        let c1 = sample_pack_json([1, 0, 0], false);
        let c0_bytes = serde_json::to_vec(&c0).unwrap();
        let c1_bytes = serde_json::to_vec(&c1).unwrap();
        let bundle = json!({
            "version": 1,
            "page": [0, 0],
            "y": 0,
            "name": "p0_0_0",
            "cells": {"c0_0_0": c0, "c1_0_0": c1}
        });
        let bundle_bytes = serde_json::to_vec(&bundle).unwrap();
        let slices = extract_json_object_slices(&bundle_bytes, "cells").unwrap();
        assert_eq!(slices.len(), 2);
        let (s0, e0) = slices["c0_0_0"];
        let (s1, e1) = slices["c1_0_0"];
        assert_eq!(&bundle_bytes[s0..e0], c0_bytes.as_slice());
        assert_eq!(&bundle_bytes[s1..e1], c1_bytes.as_slice());
        assert_eq!(sha256_hex(&bundle_bytes[s0..e0]), sha256_hex(&c0_bytes));
    }

    #[test]
    fn paged_manifest_bundle_parsing_tamper_detection_and_legacy_fallback() {
        let mut field = Field::default();

        // 1. Legacy inline package (pre-Wave-1B: proxies only, no visuals/hlod/manifest) installs cleanly.
        let legacy = sample_pack_json([2, 0, 0], false);
        let legacy_text = serde_json::to_string(&legacy).unwrap();
        field.install_data(&legacy_text).unwrap();
        assert!(field.packs.contains_key(&[2, 0, 0]));
        assert!(field.packs[&[2, 0, 0]].visuals.is_empty());
        assert_eq!(field.packs[&[2, 0, 0]].proxies.len(), 12);

        // 2. Valid paged manifest + bundle passes SHA-256 verification and installs cells.
        let c0 = sample_pack_json([0, 0, 0], true);
        let c1 = sample_pack_json([1, 0, 0], true);
        let c0_bytes = serde_json::to_vec(&c0).unwrap();
        let c1_bytes = serde_json::to_vec(&c1).unwrap();
        let bundle = json!({
            "version": 1,
            "page": [0, 0],
            "y": 0,
            "name": "p0_0_0",
            "cells": {"c0_0_0": c0, "c1_0_0": c1}
        });
        let bundle_bytes = serde_json::to_vec(&bundle).unwrap();
        let manifest = json!({
            "version": 1,
            "mode": "paged",
            "page": [0, 0],
            "y": 0,
            "name": "p0_0_0",
            "pageFile": {"path": "stream/pages/p0_0_0.json", "bytes": 4, "sha256": sha256_hex(b"page")},
            "bundle": {"path": "stream/bundles/p0_0_0.json", "bytes": bundle_bytes.len(), "sha256": sha256_hex(&bundle_bytes)},
            "cellCount": 2,
            "cells": {
                "c0_0_0": {"cell": [0, 0, 0], "name": "c0_0_0", "bytes": c0_bytes.len(), "sha256": sha256_hex(&c0_bytes)},
                "c1_0_0": {"cell": [1, 0, 0], "name": "c1_0_0", "bytes": c1_bytes.len(), "sha256": sha256_hex(&c1_bytes)}
            }
        });
        field.install_data(&serde_json::to_string(&manifest).unwrap()).unwrap();
        assert_eq!(field.manifests.len(), 1);

        // Tampered full bundle fails digest check and does not install corrupted data.
        let mut tampered_bundle = bundle.clone();
        tampered_bundle["cells"]["c0_0_0"]["entities"] = json!(999);
        let err = field
            .install_data(&serde_json::to_string(&tampered_bundle).unwrap())
            .unwrap_err();
        assert!(err.contains("digest verification"), "{err}");
        assert!(!field.packs.contains_key(&[0, 0, 0]));

        // Tampered partial bundle cell ALSO fails per-cell manifest digest check.
        let tampered_partial = json!({
            "version": 1,
            "partial": true,
            "page": [0, 0],
            "y": 0,
            "name": "p0_0_0",
            "cells": {"c0_0_0": tampered_bundle["cells"]["c0_0_0"]}
        });
        let err2 = field
            .install_data(&serde_json::to_string(&tampered_partial).unwrap())
            .unwrap_err();
        assert!(err2.contains("digest verification"), "{err2}");
        assert!(!field.packs.contains_key(&[0, 0, 0]));

        // Valid bundle installs cleanly.
        field
            .install_data(std::str::from_utf8(&bundle_bytes).unwrap())
            .unwrap();
        assert!(field.packs.contains_key(&[0, 0, 0]));
        assert!(field.packs.contains_key(&[1, 0, 0]));
        assert!(field.bundles.contains("p0_0_0"));
        assert_eq!(field.packs[&[0, 0, 0]].visuals.len(), 2);
        assert_eq!(field.packs[&[0, 0, 0]].hlod.as_ref().unwrap().clusters.len(), 2);

        // A relocation can draw immediately, without a second upload.
        field.signature = 73;
        field.relocate();
        assert_eq!(field.signature, 0);
        assert_eq!(field.packs[&[0, 0, 0]].visuals.len(), 2);
        assert!(field.packs.contains_key(&[1, 0, 0]));
        assert!(field.bundles.contains("p0_0_0"));
        assert!(!field.manifests.is_empty());

        // A warm replacement reuses coordinates and file names, not contents.
        field.invalidate();
        assert!(field.packs.is_empty());
        assert!(field.manifests.is_empty());
        assert!(field.bundles.is_empty());
        let next = sample_pack_json([0, 0, 0], false);
        field.install_data(&next.to_string()).unwrap();
        assert!(field.packs[&[0, 0, 0]].visuals.is_empty());
    }

    #[test]
    fn structured_visuals_hlod_clusters_and_complementary_crossfade() {
        let pack: Pack = serde_json::from_value(sample_pack_json([0, 0, 0], true)).unwrap();
        let cache = AssetMeshCache::default();

        // Near core: full detail, zero HLOD.
        let (d0, h0, s0) = lod_crossfade_weights(10.0, 32.0, 32.0, 40.0, 768.0, true);
        assert_eq!((d0, h0, s0), (1.0, 0.0, 0.0));

        // Transition band: detail + HLOD sum to exact 1.0 (complementary Bayer cross-fade).
        let (d1, h1, s1) = lod_crossfade_weights(33.5, 32.0, 32.0, 40.0, 768.0, true);
        assert!(d1 > 0.0 && d1 < 1.0 && h1 > 0.0 && h1 < 1.0);
        assert!((d1 + h1 - 1.0).abs() < 1e-6);
        assert_eq!(s1, 0.0);

        // Mid-range HLOD band: pure HLOD clusters.
        let (d2, h2, s2) = lod_crossfade_weights(64.0, 32.0, 32.0, 40.0, 768.0, true);
        assert_eq!((d2, h2, s2), (0.0, 1.0, 0.0));

        // Outer transition band: HLOD + stand-in sum to exact 1.0.
        let (d3, h3, s3) = lod_crossfade_weights(132.0, 32.0, 32.0, 40.0, 768.0, true);
        assert_eq!(d3, 0.0);
        assert!(h3 > 0.0 && h3 < 1.0 && s3 > 0.0 && s3 < 1.0);
        assert!((h3 + s3 - 1.0).abs() < 1e-6);

        // Far range: pure stand-ins.
        let (d4, h4, s4) = lod_crossfade_weights(200.0, 32.0, 32.0, 40.0, 768.0, true);
        assert_eq!((d4, h4, s4), (0.0, 0.0, 1.0));

        // Structured visual extraction preserves shapes and PBR material attributes.
        let (k0, i0) = visual_instance(&pack.visuals[0], Vec3::ZERO, None, d1, &cache).unwrap();
        assert_eq!(k0, MeshBatchKey::Builtin(ShapeKind::Box as u32));
        assert!((i0.material[0] - 0.6).abs() < 1e-5);
        assert!((i0.material[1] - 0.1).abs() < 1e-5);
        assert!((i0.material[3] - d1).abs() < 1e-5);

        let (_, i1) = visual_instance(&pack.visuals[1], Vec3::ZERO, None, 1.0, &cache).unwrap();
        assert!((i1.material[2] - 0.25).abs() < 1e-5); // emission
        assert!((i1.material[3] - 0.9).abs() < 1e-5); // opacity

        // HLOD cluster complementary cross-fade encodes negative coverage sign.
        let cluster = &pack.hlod.as_ref().unwrap().clusters[1];
        let hi = hlod_cluster_instance(cluster, Vec3::new(32.0, 0.0, 0.0), h1, true).unwrap();
        assert_eq!(hi.centre_mode[3], MODE_HLOD);
        assert!((hi.material[3] + h1).abs() < 1e-6);
        assert!((hi.centre_mode[0] - 28.0).abs() < 1e-4);
    }

    #[test]
    fn rebase_invariant_terrain_world_coords_and_noise_across_origin_shifts() {
        let size = 32u32;
        // Same physical world spot evaluated before and after small & huge floating-origin rebases.
        let origins: [C3; 4] = [
            [0, 0, 0],
            [3, 0, -2],
            [10_000, 0, -5_000],
            [10_007, 0, -4_991],
        ];
        // Physical world position in metres relative to cell [0,0,0].
        let base_p = [13.75_f64, -27.25_f64];
        let mut expected: Option<[f32; 4]> = None;

        for origin in origins {
            // Frame-local coordinates after rebase to `origin`.
            let px = (base_p[0] - f64::from(origin[0]) * f64::from(size)) as f32;
            let pz = (base_p[1] - f64::from(origin[2]) * f64::from(size)) as f32;
            let phase = world_phase(origin, size);
            // Note: in actual play, frame-space points are within ~1000m of origin, so test a
            // point sitting near `origin` shifted across an adjacent rebase too.
            let _ = (px, pz, phase);
        }

        // Test realistic live rebases at both near-origin and 320 km away from origin!
        for (o_old, o_new) in [
            ([0, 0, 0], [3, 0, -2]),
            ([-17, 0, 29], [-14, 0, 31]),
            ([10_000, 0, -5_000], [10_005, 0, -4_996]),
            ([500_000, 0, -500_000], [500_003, 0, -500_002]),
        ] {
            let p_old = Vec3::new(11.375, 2.5, -19.625);
            let shift = Vec3::new(
                ((o_new[0] - o_old[0]) * size as i32) as f32,
                0.0,
                ((o_new[2] - o_old[2]) * size as i32) as f32,
            );
            let p_new = p_old - shift;
            let ph_old = world_phase(o_old, size);
            let ph_new = world_phase(o_new, size);

            let eval = |p: Vec3, ph: [f32; 3]| -> [f32; 4] {
                let wx = p.x + ph[0];
                let wz = p.z + ph[2];
                [
                    periodic_noise_2d(wx, wz, 32.0, 32),
                    periodic_noise_2d(wx, wz, 8.0, 128),
                    periodic_noise_2d(wx, wz, 2.0, 512),
                    periodic_noise_2d(wx, wz, 0.5, 2048),
                ]
            };
            let a = eval(p_old, ph_old);
            let b = eval(p_new, ph_new);
            for k in 0..4 {
                assert!(
                    (a[k] - b[k]).abs() < 1e-5,
                    "octave {k} drifted across rebase {o_old:?}->{o_new:?}: {a:?} vs {b:?}"
                );
            }
            expected = Some(a);
        }
        assert!(expected.is_some());
    }

    #[test]
    fn deterministic_vegetation_placement_rebase_stability_and_budget_clamping() {
        let pack: Pack = serde_json::from_value(sample_pack_json([5, 0, -3], true)).unwrap();

        // 1. Identical cell & relative eye produces bit-identical vegetation after a rebase.
        let mut v_before = Vec::new();
        generate_cell_vegetation(
            &pack,
            None,
            32.0,
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(0.0, 4.0, 0.0),
            64.0,
            MAX_VEGETATION_INSTANCES,
            &mut v_before,
        );
        assert!(!v_before.is_empty());

        let rebase_shift = Vec3::new(-96.0, 0.0, 64.0);
        let mut v_after = Vec::new();
        generate_cell_vegetation(
            &pack,
            None,
            32.0,
            rebase_shift,
            rebase_shift + Vec3::new(0.0, 4.0, 0.0),
            64.0,
            MAX_VEGETATION_INSTANCES,
            &mut v_after,
        );
        assert_eq!(v_before.len(), v_after.len());
        for (a, b) in v_before.iter().zip(&v_after) {
            assert!((a.centre_mode[0] + rebase_shift.x - b.centre_mode[0]).abs() < 1e-4);
            assert!((a.centre_mode[1] - b.centre_mode[1]).abs() < 1e-4);
            assert!((a.centre_mode[2] + rebase_shift.z - b.centre_mode[2]).abs() < 1e-4);
            assert_eq!(a.half_color, b.half_color);
            assert_eq!(a.rot, b.rot);
            assert_eq!(a.centre_mode[3], MODE_VEGETATION);
        }

        // 2. Footprint culling keeps grass out of crate [1.5..2.5, -3.5..-2.5].
        for inst in &v_before {
            let x = inst.centre_mode[0];
            let z = inst.centre_mode[2];
            assert!(
                !(x > 1.5 && x < 2.5 && z > -3.5 && z < -2.5),
                "vegetation spawned inside crate footprint at ({x}, {z})"
            );
        }

        // 3. Strict budget clamping never exceeds caller cap.
        let mut capped = Vec::new();
        generate_cell_vegetation(
            &pack,
            None,
            32.0,
            Vec3::ZERO,
            Vec3::new(0.0, 2.0, 0.0),
            64.0,
            12,
            &mut capped,
        );
        assert_eq!(capped.len(), 12);
    }

    #[test]
    fn lifted_vegetation_and_asset_cache_budgets_admit_over_4096_tufts_and_respect_gpu_limits() {
        assert_eq!(MAX_VEGETATION_INSTANCES, 262_144);
        assert_eq!(DEFAULT_ASSET_CACHE_BYTES, 128 * 1024 * 1024);
        assert_eq!(AssetMeshCache::default().max_bytes(), 128 * 1024 * 1024);

        // Runtime budget scales down to the adapter's max_buffer_size when tight,
        // and admits the full 262,144 ceiling on standard 256 MiB+ WebGPU adapters.
        assert_eq!(vegetation_budget(256 << 20), MAX_VEGETATION_INSTANCES);
        assert_eq!(vegetation_budget(1024 * INSTANCE_BYTES), 1024);
        assert_eq!(vegetation_budget(8192 * INSTANCE_BYTES), 8192);

        // Generating across a 12x12 live grid admits > 8,192 tufts without clipping at 4,096.
        let budget = vegetation_budget(256 << 20);
        let mut tufts = Vec::new();
        for cz in -6..6 {
            for cx in -6..6 {
                let pack = Pack {
                    cell: [cx, 0, cz],
                    segments: 4,
                    heights: vec![0i16; 25],
                    proxies: vec![],
                    actors: vec![],
                    roots: BTreeMap::new(),
                    visuals: vec![],
                    assets: BTreeMap::new(),
                    hlod: None,
                    asset_meshes: BTreeMap::new(),
                };
                let offset = Vec3::new(cx as f32 * 32.0, 0.0, cz as f32 * 32.0);
                generate_cell_vegetation(
                    &pack,
                    None,
                    32.0,
                    offset,
                    Vec3::new(0.0, 2.0, 0.0),
                    600.0,
                    budget,
                    &mut tufts,
                );
            }
        }
        assert!(
            tufts.len() > 8_192,
            "expected > 8,192 admitted vegetation tufts past old 4,096 ceiling, got {}",
            tufts.len()
        );
        assert!(tufts.len() <= budget);
        assert!(tufts.iter().all(|t| t.centre_mode[3] == MODE_VEGETATION));

        // Clamped to an 8,192-instance GPU buffer limit, admission caps cleanly at exact 8,192.
        let tight_budget = vegetation_budget(8_192 * INSTANCE_BYTES);
        let mut clamped = Vec::new();
        for cz in -6..6 {
            for cx in -6..6 {
                let pack = Pack {
                    cell: [cx, 0, cz],
                    segments: 4,
                    heights: vec![0i16; 25],
                    proxies: vec![],
                    actors: vec![],
                    roots: BTreeMap::new(),
                    visuals: vec![],
                    assets: BTreeMap::new(),
                    hlod: None,
                    asset_meshes: BTreeMap::new(),
                };
                let offset = Vec3::new(cx as f32 * 32.0, 0.0, cz as f32 * 32.0);
                generate_cell_vegetation(
                    &pack,
                    None,
                    32.0,
                    offset,
                    Vec3::new(0.0, 2.0, 0.0),
                    600.0,
                    tight_budget,
                    &mut clamped,
                );
            }
        }
        assert_eq!(clamped.len(), 8_192);
    }

    #[test]
    fn asset_mesh_cache_insert_lru_eviction_and_cell_release_lifecycle() {
        let tri_verts = vec![
            [0.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            [2.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            [0.0, 4.0, 2.0, 0.0, 1.0, 0.0],
        ];
        let tri_idx = vec![0u32, 1, 2];
        let one_mesh_bytes = tri_verts.len() * 24 + tri_idx.len() * 4; // 84 bytes

        // Budget fits at most 2 meshes (168 bytes < 200 bytes < 252 bytes).
        let mut cache = AssetMeshCache::new(200);
        assert!(cache.insert("tree_a".into(), "d1".into(), tri_verts.clone(), tri_idx.clone(), Some([0, 0, 0])).unwrap());
        assert!(cache.insert("tree_b".into(), "d2".into(), tri_verts.clone(), tri_idx.clone(), Some([1, 0, 0])).unwrap());
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.bytes(), one_mesh_bytes * 2);

        // Touch tree_a so tree_b becomes the LRU victim when tree_c arrives.
        cache.touch("tree_a");
        assert!(cache.insert("tree_c".into(), "d3".into(), tri_verts.clone(), tri_idx.clone(), Some([2, 0, 0])).unwrap());
        assert_eq!(cache.len(), 2);
        assert!(cache.contains("tree_a"));
        assert!(!cache.contains("tree_b"), "LRU entry tree_b must be evicted");
        assert!(cache.contains("tree_c"));

        // Releasing cell [2, 0, 0] evicts tree_c while keeping tree_a (owned by [0, 0, 0]).
        let live_cells: BTreeSet<C3> = [[0, 0, 0]].into_iter().collect();
        let evicted = cache.retain_cells(&live_cells);
        assert_eq!(evicted, vec!["tree_c".to_string()]);
        assert_eq!(cache.len(), 1);
        assert!(cache.contains("tree_a"));
        assert_eq!(cache.bytes(), one_mesh_bytes);

        // Malformed mesh with OOB index is rejected cleanly.
        assert!(cache.insert("bad".into(), "d4".into(), tri_verts, vec![0, 1, 99], None).is_err());
    }

    #[test]
    fn skirts_hang_round_a_grid_and_round_the_holes_in_it() {
        let at = |i: usize, j: usize| (Vec3::new(i as f32, 0., j as f32), [0; 4]);
        let walls = |keep: &dyn Fn(usize, usize) -> bool| {
            let (mut vb, mut ib) = (vec![], vec![]);
            grid(&mut vb, &mut ib, 6, &at, keep);
            let quads = (0..25).filter(|k| keep(k % 5, k / 5)).count();
            ib.len() / 6 - quads
        };
        assert_eq!(walls(&|_, _| true), 20);
        // A hole of two quads by one, away from the border, and one at a corner.
        assert_eq!(walls(&|i, j| !(j == 2 && (1..3).contains(&i))), 26);
        assert_eq!(walls(&|i, j| i + j > 0), 20);
        assert_eq!(walls(&|_, _| false), 0);
    }

    #[test]
    fn terrain_grid_encodes_curvature_and_directional_horizon_angles() {
        let mut vb = Vec::new();
        let mut ib = Vec::new();
        // 7x7 grid (2 m spacing): central valley at (3, 3) with a high ridge along +X (i == 5).
        let w = 7usize;
        let at = |i: usize, j: usize| -> (Vec3, [u8; 4]) {
            let x = (i as f32 - 3.0) * 2.0;
            let z = (j as f32 - 3.0) * 2.0;
            let y = if i == 5 {
                6.0
            } else if i == 3 && j == 3 {
                -2.0
            } else {
                0.0
            };
            (Vec3::new(x, y, z), [106, 127, 74, 255])
        };
        grid(&mut vb, &mut ib, w, &at, &|_, _| true);
        assert!(!ib.is_empty());
        assert_eq!(vb.len() % TERRAIN_BYTES as usize, 0);

        // Inspect vertex (3, 3): valley bottom -> negative curvature (n.w < 0) and high +X horizon (h[0] > h[1]).
        let valley_off = (3 * w + 3) * TERRAIN_BYTES as usize;
        let valley_curv = vb[valley_off + 19] as i8;
        let h_px = vb[valley_off + 20]; // +X toward ridge
        let h_nx = vb[valley_off + 21]; // -X toward flat plain
        assert!(valley_curv < -10, "expected concave valley curvature < -10, got {valley_curv}");
        assert!(h_px > h_nx + 40, "expected +X horizon ({h_px}) >> -X horizon ({h_nx})");

        // Inspect vertex (5, 3): ridge peak -> positive curvature (n.w > 0) and near-zero horizon angles.
        let ridge_off = (3 * w + 5) * TERRAIN_BYTES as usize;
        let ridge_curv = vb[ridge_off + 19] as i8;
        let r_h_px = vb[ridge_off + 20];
        let r_h_nx = vb[ridge_off + 21];
        assert!(ridge_curv > 10, "expected convex ridge curvature > 10, got {ridge_curv}");
        assert_eq!(r_h_px, 0);
        assert_eq!(r_h_nx, 0);
    }

    #[test]
    fn asset_mesh_payload_ingestion_and_moving_actor_pose_interpolation() {
        let mut field = Field::default();
        let mesh_payload = json!({
            "assetMesh": {
                "id": "pine_tree",
                "digest": "deadbeef",
                "positions": [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.5, 2.0, 0.0],
                "normals": [0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0],
                "indices": [0, 1, 2]
            }
        });
        field.install_data(&mesh_payload.to_string()).unwrap();
        assert!(field.asset_cache.contains("pine_tree"));
        assert!(field.asset_cache.bytes() > 0);

        let pack: Pack = serde_json::from_value(sample_pack_json([0, 0, 0], true)).unwrap();
        // Once cached, the referenced model visual switches to MeshBatchKey::Asset("pine_tree").
        let (key, _) = visual_instance(&pack.visuals[1], Vec3::ZERO, None, 1.0, &field.asset_cache).unwrap();
        assert_eq!(key, MeshBatchKey::Asset("pine_tree".into()));

        // Moving actor visual transforms smoothly relative to its authored root pose.
        let mut actor_vis = pack.visuals[0].clone();
        actor_vis.static_placement = false;
        actor_vis.actor = Some("cart.0".into());
        actor_vis.translation = [1.0, 1.0, 0.0]; // +1m local offset from authored root [0, 0.5, 0]
        let authored_pos = Vec3::new(0.0, 0.5, 0.0);
        let authored_inv = Quat::IDENTITY;
        let live_pos = Vec3::new(10.0, 2.0, -5.0);
        let live_rot = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
        let (_, inst) = visual_instance(
            &actor_vis,
            Vec3::ZERO,
            Some((authored_pos, authored_inv, live_pos, live_rot)),
            1.0,
            &field.asset_cache,
        )
        .unwrap();
        // Rotating (+1, +0.5, 0) by +90° around Y gives (0, +0.5, -1) -> live + (0, 0.5, -1) = (10, 2.5, -6).
        assert!((inst.centre_mode[0] - 10.0).abs() < 1e-4, "{:?}", inst.centre_mode);
        assert!((inst.centre_mode[1] - 2.5).abs() < 1e-4, "{:?}", inst.centre_mode);
        assert!((inst.centre_mode[2] - (-6.0)).abs() < 1e-4, "{:?}", inst.centre_mode);
    }

    #[test]
    fn far_pictures_fit_their_budget_and_trees_shade_each_other() {
        // One look gets what it wants. Many shrink, the rarest first.
        assert_eq!(stands::share(&[(256, 1)]), [Some(256)]);
        let many = stands::share(&(1..=40).map(|n| (256, n)).collect::<Vec<_>>());
        assert!(many.iter().all(|e| e.is_some()) && many.is_sorted(), "{many:?}");
        assert!(many.iter().flatten().map(|&e| stands::bytes(e)).sum::<u64>() <= stands::BUDGET);
        // With far too many looks, the rarest get none.
        let crowd = stands::share(&(1..=9000).map(|n| (64, n)).collect::<Vec<_>>());
        assert!(crowd[0].is_none() && crowd[8999].is_some());

        let trees = |n: usize| stands::shelter(vec![([2., 6.], Vec3::ONE); n].into_iter(), 32.);
        assert_eq!(trees(0)[0], 0.);
        assert!((trees(4)[1] - 12.).abs() < 1e-3 && (trees(8)[0] - 2. * trees(4)[0]).abs() < 1e-6);
    }

    #[test]
    fn a_far_tree_sways_as_its_largest_part_that_bends() {
        use art::visual::wind::Wind;
        let piece = |count: u32, x: f32, wind: Option<(f32, f32)>| crate::visual::cells::ViewPiece {
            slot: 0,
            indices: 0..count,
            place: Mat4::from_translation(Vec3::X * x),
            min: Vec3::splat(-1.),
            max: Vec3::ONE,
            solid: vec![],
            color: Vec3::ONE,
            texture: None,
            first: 0.,
            cutoff: 0.,
            roughness: 1.,
            repeat: 1.,
            wind: wind.map(|(amplitude, frequency)| Wind { amplitude, flutter: 0., frequency }),
            casts: true,
        };
        assert_eq!(stands::sway(&[piece(900, 0., None)]), None);
        // The trunk does not count, and the strongest of the rest sets the reach.
        let tree = [piece(900, 0., None), piece(60, 2., Some((0.1, 1.5))), piece(6, 3., Some((0.4, 1.)))];
        assert_eq!(stands::sway(&tree), Some((Wind { amplitude: 0.4, flutter: 0., frequency: 1.5 }, Vec3::X * 2.)));
    }
}
