//! Ground, cell visuals and stand-ins of a streamed world, drawn in the
//! forward pass. Live cells use their packages at full lattice detail. Far
//! catalogue pages supply coarse ground to the horizon and a few boxes per
//! cell, nearest first within the world's budget. Every page and package is
//! optional: a missing one leaves a hole or an empty cell, never a stall,
//! and nothing here reaches the simulation.
use super::*;
use glam::{Quat, Vec3, Vec4};
use std::collections::{BTreeMap, BTreeSet};

type C3 = [i32; 3];
const SHADER: &str = include_str!("shaders/far_field.wgsl");
const SKIRT: f32 = 3.;
const TERRAIN_BYTES: u64 = 20;
const PROXY_BYTES: u64 = 24;
const INSTANCE_BYTES: u64 = 48;

#[derive(Deserialize)]
struct Page {
    page: [i32; 2],
    y: i32,
    size: u32,
    segments: i64,
    stride: i64,
    side: i64,
    origin: [i64; 2],
    heights: Vec<i16>,
    colors: Vec<u32>,
    cells: Vec<PageCell>,
}
#[derive(Deserialize)]
struct PageCell {
    cell: C3,
    #[serde(default)]
    proxies: Vec<f32>,
}
#[derive(Deserialize)]
struct Pack {
    cell: C3,
    segments: i64,
    heights: Vec<i16>,
    proxies: Vec<f32>,
    actors: Vec<String>,
    #[serde(default)]
    roots: BTreeMap<String, [f32; 7]>,
}
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Uniform {
    clip: [f32; 16],
    previous: [f32; 16],
    eye: [f32; 4],
    sun: [f32; 4],
    direct: [f32; 4],
    ambient: [f32; 4],
    aerial: [f32; 4],
    horizon: [f32; 4],
    screen: [f32; 4],
}
struct Gpu {
    near: RenderPipeline,
    horizon: RenderPipeline,
    proxy: RenderPipeline,
    proxy_horizon: RenderPipeline,
    uniform: Buffer,
    bind: [BindGroup; 2],
    terrain: Option<(Buffer, Buffer, u32)>,
    shapes: [(Buffer, Buffer, u32); 3],
    instances: Option<(Buffer, usize)>,
}
/// Streamed-world geometry owned by the renderer.
#[derive(Default)]
pub(crate) struct Field {
    gpu: Option<Gpu>,
    pages: BTreeMap<([i32; 2], i32), Page>,
    packs: BTreeMap<C3, Pack>,
    signature: u64,
    statics: Vec<[f32; 12]>,
    counts: [u32; 3],
    ranges: [(u32, u32); 3],
    stats: Value,
    /// Farthest drawn distance in metres.
    reach: f32,
}

fn hash(v: &impl std::hash::Hash) -> u64 {
    use std::hash::Hasher;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    v.hash(&mut h);
    h.finish()
}
fn linear(rgb: u32) -> [u8; 4] {
    [(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, 255]
}
fn normal8(n: Vec3) -> [u8; 4] {
    let n = n.normalize_or(Vec3::Y);
    [(n.x * 127.) as i8 as u8, (n.y * 127.) as i8 as u8, (n.z * 127.) as i8 as u8, 0]
}
fn vertex(out: &mut Vec<u8>, p: Vec3, c: [u8; 4], n: [u8; 4]) {
    out.extend_from_slice(bytemuck::bytes_of(&p.to_array()));
    out.extend_from_slice(&c);
    out.extend_from_slice(&n);
}
/// A height grid with skirts. `at(i,j)` gives position and colour.
fn grid(vb: &mut Vec<u8>, ib: &mut Vec<u32>, w: usize, at: &dyn Fn(usize, usize) -> (Vec3, [u8; 4]), keep: &dyn Fn(usize, usize) -> bool) {
    let base = (vb.len() / TERRAIN_BYTES as usize) as u32;
    let p = |i: usize, j: usize| at(i.min(w - 1), j.min(w - 1)).0;
    for j in 0..w {
        for i in 0..w {
            let (q, c) = at(i, j);
            let dx = p(i + 1, j) - p(i.saturating_sub(1), j);
            let dz = p(i, j + 1) - p(i, j.saturating_sub(1));
            vertex(vb, q, c, normal8(dz.cross(dx)));
        }
    }
    let id = |i: usize, j: usize| base + (j * w + i) as u32;
    for j in 0..w - 1 {
        for i in 0..w - 1 {
            if keep(i, j) {
                ib.extend([id(i, j), id(i, j + 1), id(i + 1, j + 1), id(i, j), id(i + 1, j + 1), id(i + 1, j)]);
            }
        }
    }
    // Skirts hide T-junctions against a neighbour at another detail.
    let edge = (0..w - 1).map(|k| ((k, 0), (k + 1, 0))).chain((0..w - 1).map(|k| ((w - 1, k), (w - 1, k + 1)))).chain((0..w - 1).map(|k| ((k + 1, w - 1), (k, w - 1)))).chain((0..w - 1).map(|k| ((0, k + 1), (0, k))));
    for ((ai, aj), (bi, bj)) in edge.collect::<Vec<_>>() {
        if !keep(ai.min(bi).min(w - 2), aj.min(bj).min(w - 2)) {
            continue;
        }
        let s = (vb.len() / TERRAIN_BYTES as usize) as u32;
        for (i, j) in [(ai, aj), (bi, bj)] {
            let (q, c) = at(i, j);
            vertex(vb, q, c, normal8(Vec3::Y));
            vertex(vb, q - Vec3::Y * SKIRT, c, normal8(Vec3::Y));
        }
        ib.extend([s, s + 1, s + 3, s, s + 3, s + 2]);
    }
}
/// Unit box, sphere and cylinder with normals.
fn shapes() -> [(Vec<[f32; 6]>, Vec<u32>); 3] {
    let mut boxed = (vec![], vec![]);
    for (n, u, v) in [(Vec3::X, Vec3::Y, Vec3::Z), (Vec3::NEG_X, Vec3::Z, Vec3::Y), (Vec3::Y, Vec3::Z, Vec3::X), (Vec3::NEG_Y, Vec3::X, Vec3::Z), (Vec3::Z, Vec3::X, Vec3::Y), (Vec3::NEG_Z, Vec3::Y, Vec3::X)] {
        let b = boxed.0.len() as u32;
        for (a, c) in [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)] {
            let p = n + u * a + v * c;
            boxed.0.push([p.x, p.y, p.z, n.x, n.y, n.z]);
        }
        boxed.1.extend([b, b + 1, b + 2, b, b + 2, b + 3]);
    }
    let mut ball = (vec![], vec![]);
    let (rings, segs) = (8u32, 12u32);
    for r in 0..=rings {
        let t = std::f32::consts::PI * r as f32 / rings as f32;
        for s in 0..=segs {
            let a = std::f32::consts::TAU * s as f32 / segs as f32;
            let p = Vec3::new(t.sin() * a.cos(), t.cos(), t.sin() * a.sin());
            ball.0.push([p.x, p.y, p.z, p.x, p.y, p.z]);
        }
    }
    for r in 0..rings {
        for s in 0..segs {
            let a = r * (segs + 1) + s;
            let b = a + segs + 1;
            ball.1.extend([a, b, a + 1, a + 1, b, b + 1]);
        }
    }
    let mut can = (vec![], vec![]);
    for s in 0..=segs {
        let a = std::f32::consts::TAU * s as f32 / segs as f32;
        let (x, z) = (a.cos(), a.sin());
        can.0.push([x, -1., z, x, 0., z]);
        can.0.push([x, 1., z, x, 0., z]);
    }
    for s in 0..segs {
        let a = s * 2;
        can.1.extend([a, a + 1, a + 2, a + 2, a + 1, a + 3]);
    }
    for y in [-1f32, 1.] {
        let c = can.0.len() as u32;
        can.0.push([0., y, 0., 0., y, 0.]);
        for s in 0..=segs {
            let a = std::f32::consts::TAU * s as f32 / segs as f32;
            can.0.push([a.cos(), y, a.sin(), 0., y, 0.]);
        }
        for s in 0..segs {
            can.1.extend([c, c + 1 + s, c + 2 + s]);
        }
    }
    [boxed, ball, can]
}

impl Field {
    fn create(d: &Device, formats: &[TextureFormat]) -> Gpu {
        let module = d.create_shader_module(w::ShaderModuleDescriptor { label: Some("far field"), source: w::ShaderSource::Wgsl(SHADER.into()) });
        let targets = formats
            .iter()
            .enumerate()
            .map(|(i, &format)| Some(w::ColorTargetState { format, blend: None, write_mask: if i < 2 { w::ColorWrites::ALL } else { w::ColorWrites::empty() } }))
            .collect::<Vec<_>>();
        let terrain = [Some(w::VertexBufferLayout { array_stride: TERRAIN_BYTES, step_mode: w::VertexStepMode::Vertex, attributes: &w::vertex_attr_array![0=>Float32x3,1=>Unorm8x4,2=>Snorm8x4] })];
        let proxy = [
            Some(w::VertexBufferLayout { array_stride: PROXY_BYTES, step_mode: w::VertexStepMode::Vertex, attributes: &w::vertex_attr_array![0=>Float32x3,1=>Float32x3] }),
            Some(w::VertexBufferLayout { array_stride: INSTANCE_BYTES, step_mode: w::VertexStepMode::Instance, attributes: &w::vertex_attr_array![2=>Float32x4,3=>Float32x4,4=>Float32x4] }),
        ];
        let layout = d.create_bind_group_layout(&w::BindGroupLayoutDescriptor {
            label: Some("far field"),
            entries: &[w::BindGroupLayoutEntry { binding: 0, visibility: w::ShaderStages::VERTEX_FRAGMENT, ty: w::BindingType::Buffer { ty: w::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }, count: None }],
        });
        let pipeline_layout = d.create_pipeline_layout(&w::PipelineLayoutDescriptor { label: Some("far field"), bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
        let make = |vs: &str, buffers: &[Option<w::VertexBufferLayout<'_>>]| {
            d.create_render_pipeline(&w::RenderPipelineDescriptor {
                label: Some(vs),
                layout: Some(&pipeline_layout),
                vertex: w::VertexState { module: &module, entry_point: Some(vs), compilation_options: Default::default(), buffers },
                primitive: w::PrimitiveState { cull_mode: None, ..Default::default() },
                depth_stencil: Some(w::DepthStencilState { format: DEPTH, depth_write_enabled: Some(true), depth_compare: Some(w::CompareFunction::GreaterEqual), stencil: Default::default(), bias: Default::default() }),
                multisample: Default::default(),
                fragment: Some(w::FragmentState { module: &module, entry_point: Some("shade"), compilation_options: Default::default(), targets: &targets }),
                multiview_mask: None,
                cache: None,
            })
        };
        let uniform = d.create_buffer(&w::BufferDescriptor { label: Some("far field"), size: std::mem::size_of::<Uniform>() as u64, usage: w::BufferUsages::UNIFORM | w::BufferUsages::COPY_DST, mapped_at_creation: false });
        let bind = d.create_bind_group(&w::BindGroupDescriptor { label: None, layout: &layout, entries: &[buf(0, &uniform)] });
        let bind2 = d.create_bind_group(&w::BindGroupDescriptor { label: None, layout: &layout, entries: &[buf(0, &uniform)] });
        let upload = |data: &[u8], usage| {
            use w::util::DeviceExt;
            d.create_buffer_init(&w::util::BufferInitDescriptor { label: Some("far field"), contents: data, usage })
        };
        let shapes = shapes().map(|(v, i)| (upload(bytemuck::cast_slice(&v), w::BufferUsages::VERTEX), upload(bytemuck::cast_slice(&i), w::BufferUsages::INDEX), i.len() as u32));
        Gpu { near: make("terrain", &terrain), horizon: make("horizon", &terrain), proxy: make("proxy", &proxy), proxy_horizon: make("proxy_horizon", &proxy), uniform, bind: [bind, bind2], terrain: None, shapes, instances: None }
    }
    /// Every view writes the shared uniform from its own frame, after the
    /// view before it was submitted, so each sees its own camera.
    pub(crate) fn draw(&self, pass: &mut w::RenderPass<'_>, queue: &w::Queue, f: &Frame) {
        let Some(g) = &self.gpu else { return };
        if self.reach == 0. {
            return;
        }
        let sky = f.zenith.truncate() * f.sky.z;
        let u = Uniform {
            clip: f.clip.to_cols_array(),
            previous: f.previous.to_cols_array(),
            eye: f.eye.to_array(),
            sun: f.sun.to_array(),
            direct: f.direct.to_array(),
            ambient: sky.extend(1.).to_array(),
            aerial: f.aerial.to_array(),
            horizon: (sky * 1.15 + f.direct.truncate() * 0.04).extend(1.).to_array(),
            screen: Vec4::new(f.screen.x, f.screen.y, self.reach, f.clip_planes.y).to_array(),
        };
        queue.write_buffer(&g.uniform, 0, bytemuck::bytes_of(&u));
        // Only the default projection uses the compressed horizon band.
        // Replaying the whole mesh at the back would resurrect geometry
        // outside an explicitly authored clip range, including the near cut.
        let layers = [(&g.near, &g.proxy), (&g.horizon, &g.proxy_horizon)];
        let passes = if f.camera_dir.w > 0.5 { 1 } else { 2 };
        for (ground, boxes) in layers.into_iter().take(passes) {
            if let Some((v, i, n)) = &g.terrain {
                pass.set_pipeline(ground);
                pass.set_bind_group(0, &g.bind[0], &[]);
                pass.set_vertex_buffer(0, v.slice(..));
                pass.set_index_buffer(i.slice(..), w::IndexFormat::Uint32);
                pass.draw_indexed(0..*n, 0, 0..1);
            }
            if let Some((b, _)) = &g.instances {
                pass.set_pipeline(boxes);
                pass.set_bind_group(0, &g.bind[1], &[]);
                pass.set_vertex_buffer(1, b.slice(..));
                for (k, (v, i, n)) in g.shapes.iter().enumerate() {
                    let (start, count) = self.ranges[k];
                    if count > 0 {
                        pass.set_vertex_buffer(0, v.slice(..));
                        pass.set_index_buffer(i.slice(..), w::IndexFormat::Uint32);
                        pass.draw_indexed(0..*n, 0, start..start + count);
                    }
                }
            }
        }
    }
}

/// One proxy row from a package or page, placed in the frame.
fn instance(row: &[f32], offset: Vec3, pose: Option<(Vec3, Quat, Vec3, Quat)>) -> [f32; 12] {
    let mut at = Vec3::new(row[1], row[2], row[3]);
    let mut q = Quat::from_xyzw(row[7], row[8], row[9], row[10]).normalize();
    if let Some((authored, inverse, live, rotation)) = pose {
        // Re-express the part relative to its root, then at the live pose.
        at = live + rotation * (inverse * (at - authored));
        q = rotation * inverse * q;
    } else {
        at += offset;
    }
    [at.x, at.y, at.z, row[0], q.x, q.y, q.z, q.w, row[4], row[5], row[6], row[11]]
}

impl Renderer {
    pub(crate) fn prepare_cells(&mut self, game: &Game, alpha: f32) {
        let (Some(region), Some(live)) = (game.run.stream_region(), game.run.active_level().and_then(|a| a.stream.as_ref())) else {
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
        if self.cells.gpu.is_none() {
            self.cells.gpu = Some(Field::create(&self.device, self.program.signals.formats()));
        }
        let f = &self.frame;
        let eye = f.eye.truncate();
        let focus = world::levels::cells::Address::new(origin, eye.to_array(), size).map(|a| a.cell).unwrap_or(origin);
        let offset = |c: C3| Vec3::from_array(std::array::from_fn(|i| ((i64::from(c[i]) - i64::from(origin[i])) * i64::from(size)) as f32));
        let field = &mut self.cells;
        let signature = hash(&(origin, &cells, field.pages.keys().collect::<Vec<_>>(), field.packs.keys().collect::<Vec<_>>(), focus));
        if signature != field.signature {
            field.signature = signature;
            let live_set = cells.iter().copied().collect::<BTreeSet<_>>();
            let near = |c: C3| live_set.contains(&c) && field.packs.contains_key(&c);
            let mut vb = vec![];
            let mut ib = vec![];
            for ((page, y), p) in &field.pages {
                if *y != origin[1] || p.size != size {
                    continue;
                }
                let n = p.segments;
                let spacing = f64::from(size) / n as f64;
                let lod = if (page[0] - focus[0].div_euclid(16)).abs().max((page[1] - focus[2].div_euclid(16)).abs()) <= 1 { 1 } else { 2 };
                let w = ((p.side - 1) / lod + 1) as usize;
                let lattice = |i: usize, j: usize| [p.origin[0] * n - n / 2 + (i as i64 * lod).min(p.side - 1) * p.stride, p.origin[1] * n - n / 2 + (j as i64 * lod).min(p.side - 1) * p.stride];
                let at = |i: usize, j: usize| {
                    let [gx, gz] = lattice(i, j);
                    let k = (((j as i64 * lod).min(p.side - 1)) * p.side + (i as i64 * lod).min(p.side - 1)) as usize;
                    let x = ((gx - i64::from(origin[0]) * n) as f64 * spacing) as f32;
                    let z = ((gz - i64::from(origin[2]) * n) as f64 * spacing) as f32;
                    (Vec3::new(x, f32::from(p.heights[k]) * 0.01 - (i64::from(origin[1] - p.y) * i64::from(size)) as f32, z), linear(p.colors[k]))
                };
                let keep = |i: usize, j: usize| {
                    let [gx, gz] = lattice(i, j);
                    let c = [((gx + n / 2 + p.stride * lod / 2).div_euclid(n)) as i32, *y, ((gz + n / 2 + p.stride * lod / 2).div_euclid(n)) as i32];
                    !near(c) && (c[0] - focus[0]).abs().max((c[2] - focus[2]).abs()) <= far.cells as i32 + 16
                };
                grid(&mut vb, &mut ib, w, &at, &keep);
            }
            let mut statics = vec![];
            for c in &cells {
                let Some(pack) = field.packs.get(c) else { continue };
                let n = pack.segments as usize;
                let off = offset(*c);
                let step = s / n as f32;
                let page = field.pages.get(&([c[0].div_euclid(16), c[2].div_euclid(16)], c[1]));
                let at = |i: usize, j: usize| {
                    let colour = page.map_or([106, 127, 74, 255], |p| {
                        let gx = i64::from(c[0]) * p.segments - p.segments / 2 + i as i64;
                        let gz = i64::from(c[2]) * p.segments - p.segments / 2 + j as i64;
                        let li = ((gx - (p.origin[0] * p.segments - p.segments / 2)) / p.stride).clamp(0, p.side - 1);
                        let lj = ((gz - (p.origin[1] * p.segments - p.segments / 2)) / p.stride).clamp(0, p.side - 1);
                        linear(p.colors[(lj * p.side + li) as usize])
                    });
                    (off + Vec3::new(-s * 0.5 + i as f32 * step, f32::from(pack.heights[j * (n + 1) + i]) * 0.01, -s * 0.5 + j as f32 * step), colour)
                };
                grid(&mut vb, &mut ib, n + 1, &at, &|_, _| true);
                for (row, id) in pack.proxies.chunks(12).zip(&pack.actors) {
                    if id.is_empty() {
                        statics.push(instance(row, off, None))
                    }
                }
            }
            field.statics = statics;
            let g = field.gpu.as_mut().unwrap();
            g.terrain = (!ib.is_empty()).then(|| {
                use w::util::DeviceExt;
                let v = self.device.create_buffer_init(&w::util::BufferInitDescriptor { label: Some("far ground"), contents: &vb, usage: w::BufferUsages::VERTEX });
                let i = self.device.create_buffer_init(&w::util::BufferInitDescriptor { label: Some("far ground"), contents: bytemuck::cast_slice(&ib), usage: w::BufferUsages::INDEX });
                (v, i, ib.len() as u32)
            });
            field.stats = json!({"pages":field.pages.len(),"packs":field.packs.len(),"groundVertices":vb.len() as u64/TERRAIN_BYTES,"groundTriangles":ib.len()/3,"groundBytes":vb.len()+ib.len()*4});
        }
        // Actors follow their interpolated poses. Far cells get stand-ins.
        let mut rows = field.statics.clone();
        if let Some(play) = game.run.state.play.as_ref() {
            // Any present actor from a known package, including visitors
            // whose home cell is no longer live.
            for pack in field.packs.values() {
                for (row, id) in pack.proxies.chunks(12).zip(&pack.actors) {
                    let (Some(now), Some(root)) = (play.poses.get(id), pack.roots.get(id)) else { continue };
                    if !now.visible {
                        continue;
                    }
                    let before = play.previous.get(id).unwrap_or(now);
                    let t = Vec3::from_array(before.translation).lerp(Vec3::from_array(now.translation), alpha);
                    let r = Quat::from_array(before.rotation).normalize().slerp(Quat::from_array(now.rotation).normalize(), alpha);
                    let authored = Quat::from_xyzw(root[3], root[4], root[5], root[6]).normalize();
                    rows.push(instance(row, Vec3::ZERO, Some((Vec3::new(root[0], root[1], root[2]), authored.inverse(), t, r))));
                }
            }
        }
        let live_set = cells.iter().copied().collect::<BTreeSet<_>>();
        let mut far_rows = vec![];
        for ((_, y), p) in &field.pages {
            if *y != origin[1] {
                continue;
            }
            for pc in &p.cells {
                let d = (pc.cell[0] - focus[0]).abs().max((pc.cell[2] - focus[2]).abs());
                if live_set.contains(&pc.cell) || d > far.cells as i32 {
                    continue;
                }
                for row in pc.proxies.chunks(12) {
                    far_rows.push((d, instance(row, offset(pc.cell), None)));
                }
            }
        }
        far_rows.sort_by_key(|v| v.0);
        far_rows.truncate(far.standins as usize);
        let standins = far_rows.len();
        rows.extend(far_rows.into_iter().map(|v| v.1));
        rows.sort_by_key(|r| r[3] as u32);
        for k in 0..3 {
            let start = rows.partition_point(|r| (r[3] as u32) < k as u32) as u32;
            let end = rows.partition_point(|r| (r[3] as u32) <= k as u32) as u32;
            field.ranges[k] = (start, end - start);
        }
        field.counts = [rows.len() as u32, standins as u32, field.statics.len() as u32];
        let g = field.gpu.as_mut().unwrap();
        if !rows.is_empty() {
            if g.instances.as_ref().is_none_or(|(_, cap)| *cap < rows.len()) {
                let cap = rows.len().next_power_of_two().max(256);
                let b = self.device.create_buffer(&w::BufferDescriptor { label: Some("far proxies"), size: cap as u64 * INSTANCE_BYTES, usage: w::BufferUsages::VERTEX | w::BufferUsages::COPY_DST, mapped_at_creation: false });
                g.instances = Some((b, cap));
            }
            self.queue.write_buffer(&g.instances.as_ref().unwrap().0, 0, bytemuck::cast_slice(&rows));
        } else {
            field.ranges = [(0, 0); 3];
        }
        field.reach = ((far.cells + 16) * size) as f32;
    }
}

#[wasm_bindgen]
impl Renderer {
    /// Pages and cell packages the cell renderer would draw now.
    #[wasm_bindgen(js_name = cellWants)]
    pub fn cell_wants(&mut self, game: &Game) -> String {
        let (Some(region), Some(live)) = (game.run.stream_region(), game.run.active_level().and_then(|a| a.stream.as_ref())) else {
            return "null".into();
        };
        let w = &region.world;
        let origin = live.origin;
        let focus = world::levels::cells::Address::new(origin, self.frame.eye.truncate().to_array(), w.size()).map(|a| a.cell).unwrap_or(origin);
        let r = w.stream.far.cells as i32;
        let page = |v: i32| v.div_euclid(16);
        // Only pages that hold at least one cell of the world exist.
        let mut pages = BTreeSet::new();
        for pz in page(focus[2] - r)..=page(focus[2] + r) {
            for px in page(focus[0] - r)..=page(focus[0] + r) {
                if (0..256).any(|k| w.exists([px * 16 + k % 16, focus[1], pz * 16 + k / 16])) {
                    pages.insert(([px, pz], focus[1]));
                }
            }
        }
        let mut cells = live.cells();
        for dz in -1..=1 {
            for dx in -1..=1 {
                let c = [focus[0] + dx, focus[1], focus[2] + dz];
                if w.exists(c) && !cells.contains(&c) {
                    cells.push(c)
                }
            }
        }
        // Forget what is out of reach. Memory stays bounded by the radius.
        let keep_pages = pages.clone();
        self.cells.pages.retain(|k, _| keep_pages.iter().any(|p| p.1 == k.1 && (p.0[0] - k.0[0]).abs() <= 1 && (p.0[1] - k.0[1]).abs() <= 1));
        let keep = cells.clone();
        self.cells.packs.retain(|c, _| keep.contains(c) || (c[0] - focus[0]).abs().max((c[2] - focus[2]).abs()) <= 3);
        let mut pages = pages.into_iter().filter(|k| !self.cells.pages.contains_key(k)).collect::<Vec<_>>();
        pages.sort_by_key(|(p, _)| ((p[0] - page(focus[0])).abs().max((p[1] - page(focus[2])).abs()), *p));
        let pages = pages.into_iter().map(|(p, y)| format!("stream/pages/p{}_{}_{}.json", p[0], y, p[1])).collect::<Vec<_>>();
        let cells = cells.into_iter().filter(|c| w.exists(*c) && !self.cells.packs.contains_key(c)).map(|c| format!("stream/cells/c{}_{}_{}.json", c[0], c[1], c[2])).collect::<Vec<_>>();
        json!({"pages":pages,"cells":cells,"stats":self.cells.stats,"instances":self.cells.counts}).to_string()
    }
    /// Install a fetched page or cell package.
    #[wasm_bindgen(js_name = cellData)]
    pub fn cell_data(&mut self, text: &str) -> JsResult<()> {
        let v: Value = world::parse_json(text).map_err(err)?;
        if v.get("page").is_some() {
            let p: Page = serde_json::from_value(v).map_err(err)?;
            if p.heights.len() as i64 != p.side * p.side || p.colors.len() != p.heights.len() || p.cells.iter().any(|c| c.proxies.len() % 12 != 0) {
                return Err(err("invalid streamed page"));
            }
            self.cells.pages.insert((p.page, p.y), p);
        } else {
            let p: Pack = serde_json::from_value(v).map_err(err)?;
            let n = p.segments as usize;
            if p.heights.len() != (n + 1) * (n + 1) || p.proxies.len() != p.actors.len() * 12 {
                return Err(err("invalid streamed cell package"));
            }
            self.cells.packs.insert(p.cell, p);
        }
        Ok(())
    }
}
