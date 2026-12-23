//! Moves the meshes of a cloth piece with the simulation.
//!
//! Only the coarse mesh is simulated. Every vertex of the coarse and the fine
//! mesh is bound at rest to the coarse triangle closest to it. A binding keeps
//! the foot of the vertex on that triangle, the way from there to the vertex
//! and the vertex normal, both in a frame that turns with the triangle. The
//! simulation runs on at every detail level, so a change of level has nothing
//! to reset.
//!
//! Blending several coarse triangles would hide their edges. Here the normals
//! of the corners round the triangle instead (Phong tessellation). On a panel
//! bent by 90 degrees over nine quads the creases went from 9.0 to 2.8 degrees
//! and the mean error from 1.2 to 0.7 mm, for one triangle per vertex instead
//! of four.
use ::render::gpu;
use super::XpbdClothSim;
use art::visual::ModelVertex;
use art::*;
use bytemuck::{Pod, Zeroable};
use half::f16;
use std::collections::HashMap;
use std::num::NonZeroU64;
use std::sync::{Arc, OnceLock};
use wgpu::{self as w, Buffer, BufferUsages as Usage, Device, Queue};

pub const WGSL: &str = include_str!("../../shaders/cloth_wrap.wgsl");
/// How much the corner normals round a triangle, as usual for Phong tessellation.
const ROUND: f32 = 0.75;
/// Bytes that a vertex takes in one bank: an offset and a normal.
pub const BYTES: u32 = 32;
/// Where a vertex sits on its triangle. Half floats are exact enough, because
/// the same sum at rest is subtracted from the one now.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug, PartialEq)]
struct Seat {
    /// `NONE` for a vertex of another piece.
    triangle: u32,
    /// Weights of the second and third corner for the foot.
    foot: [u16; 2],
    /// From the foot to the vertex, then the normal, along the frame.
    lift_normal: [u16; 6],
}
const NONE: u32 = u32::MAX;

fn pack<const N: usize>(v: [f32; N]) -> [u16; N] {
    v.map(|v| f16::from_f32(v.clamp(-60_000., 60_000.)).to_bits())
}
fn unpack<const N: usize>(v: [u16; N]) -> [f32; N] {
    v.map(|v| f16::from_bits(v).to_f32())
}

/// The coarse mesh at one moment, in world space.
pub struct Pose {
    positions: Vec<Vec3>,
    normals: Vec<Vec3>,
}

/// How one fine mesh follows one coarse mesh.
pub struct Wrap {
    triangles: Vec<[u32; 3]>,
    nodes: usize,
    /// 1 for a node that moves, 0 for a pinned one.
    free: Vec<f32>,
    seats: Vec<Seat>,
    tables: OnceLock<Tables>,
}

fn node_normals(positions: &[Vec3], triangles: &[[u32; 3]], whole: impl Fn(usize) -> bool) -> Vec<Vec3> {
    let mut out = vec![Vec3::ZERO; positions.len()];
    for (_, t) in triangles.iter().enumerate().filter(|(i, _)| whole(*i)) {
        let [a, b, c] = t.map(|i| positions[i as usize]);
        let n = (b - a).cross(c - a);
        for &i in t {
            out[i as usize] += n;
        }
    }
    out.iter().map(|n| n.normalize_or_zero()).collect()
}

fn weights([x, y]: [f32; 2]) -> Vec3 {
    let w = vec3(1. - x - y, x, y).max(Vec3::ZERO);
    w / w.element_sum()
}
/// Directions that turn with a triangle but do not stretch with it, so that
/// thin triangles cannot magnify small movements.
fn frame([a, b, _]: [Vec3; 3], up: Vec3) -> Mat3 {
    let along = (b - a).reject_from_normalized(up).normalize_or_zero();
    Mat3::from_cols(along, up.cross(along), up)
}
fn blend([a, b, c]: [Vec3; 3], w: Vec3) -> Vec3 {
    a * w.x + b * w.y + c * w.z
}
/// How far the surface that the corner normals describe is from the flat triangle.
fn bulge(corners: [Vec3; 3], normals: [Vec3; 3], w: Vec3) -> Vec3 {
    let p = blend(corners, w);
    blend([0, 1, 2].map(|k| normals[k] * (corners[k] - p).dot(normals[k])), w)
}

/// The closest point of a triangle, as its second and third weight, and its distance.
fn closest(p: Vec3, [a, b, c]: [Vec3; 3]) -> ([f32; 2], f32) {
    let (ab, ac) = (b - a, c - a);
    let edge = |from: Vec3, along: Vec3| ((p - from).dot(along) / along.length_squared().max(1e-20)).clamp(0., 1.);
    let n = ab.cross(ac);
    let area = n.length_squared().max(1e-30);
    let v = (p - a).cross(ac).dot(n) / area;
    let w = ab.cross(p - a).dot(n) / area;
    let at = |q: Vec2| a + ab * q.x + ac * q.y;
    let far = |q: Vec2| (q.to_array(), at(q).distance(p));
    if v >= 0. && w >= 0. && v + w <= 1. {
        return far(vec2(v, w));
    }
    let k = edge(b, c - b);
    [vec2(edge(a, ab), 0.), vec2(0., edge(a, ac)), vec2(1. - k, k)]
        .map(far)
        .into_iter()
        .min_by(|x, y| x.1.total_cmp(&y.1))
        .unwrap()
}

/// Coarse triangles by the cells of a grid that they touch. Cells share
/// buckets, which at worst adds triangles to a search.
struct Grid {
    cell: f32,
    /// Where each bucket begins in `items`. Their number is a power of two.
    starts: Vec<u32>,
    items: Vec<u32>,
    /// Too large for the grid, so every search looks at them.
    large: Vec<u32>,
}
/// Rings of cells to search before looking at every triangle.
const LAST_RING: i32 = 6;
impl Grid {
    fn key(&self, p: Vec3) -> [i32; 3] {
        (p / self.cell).floor().to_array().map(|v| v as i32)
    }
    fn bucket(&self, key: [i32; 3]) -> usize {
        let mix = key.iter().fold(0u32, |h, &v| (h ^ v as u32).wrapping_mul(0x9e37_79b1).rotate_left(13));
        mix as usize & (self.starts.len() - 2)
    }
    fn new(corners: &[[Vec3; 3]], cell: f32) -> Self {
        let mut grid = Self { cell, starts: vec![0; corners.len().next_power_of_two() * 4 + 1], items: vec![], large: vec![] };
        let mut pairs = vec![];
        for (i, t) in corners.iter().enumerate() {
            let lo = grid.key(t[0].min(t[1]).min(t[2]));
            let hi = grid.key(t[0].max(t[1]).max(t[2]));
            let count = (0..3).map(|k| (hi[k] - lo[k]) as u64 + 1).product::<u64>();
            if count > 512 {
                grid.large.push(i as u32);
                continue;
            }
            for x in lo[0]..=hi[0] {
                for y in lo[1]..=hi[1] {
                    pairs.extend((lo[2]..=hi[2]).map(|z| (grid.bucket([x, y, z]), i as u32)));
                }
            }
        }
        pairs.sort_unstable();
        for &(bucket, _) in &pairs {
            grid.starts[bucket + 1] += 1;
        }
        for i in 1..grid.starts.len() {
            grid.starts[i] += grid.starts[i - 1];
        }
        grid.items = pairs.into_iter().map(|(_, i)| i).collect();
        grid
    }
    /// Triangles in the shell of cells `ring` steps from `p`.
    fn shell(&self, p: Vec3, ring: i32, out: &mut Vec<u32>) {
        let at = self.key(p);
        for x in -ring..=ring {
            for y in -ring..=ring {
                let face = x.abs() == ring || y.abs() == ring;
                for z in (-ring..=ring).step_by(if face || ring == 0 { 1 } else { 2 * ring as usize }) {
                    let bucket = self.bucket([at[0] + x, at[1] + y, at[2] + z]);
                    out.extend(&self.items[self.starts[bucket] as usize..self.starts[bucket + 1] as usize]);
                }
            }
        }
    }
    /// How far the cells up to `ring` reach around `p` on every side.
    fn reach(&self, p: Vec3, ring: i32) -> f32 {
        let inside = p / self.cell - (p / self.cell).floor();
        (inside.min(1. - inside).min_element() + ring as f32) * self.cell
    }
}

/// Finds the triangle that moves a vertex.
struct Binder {
    triangles: Vec<[u32; 3]>,
    corners: Vec<[Vec3; 3]>,
    normals: Vec<Vec3>,
    grid: Grid,
    seen: Vec<u32>,
    stamp: u32,
    found: Vec<u32>,
}
impl Binder {
    fn new(rest: &[Vec3], triangles: Vec<[u32; 3]>) -> Option<Self> {
        let corners: Vec<[Vec3; 3]> = triangles.iter().map(|t| t.map(|i| rest[i as usize])).collect();
        let edges: f32 = corners.iter().map(|[a, b, c]| a.distance(*b) + b.distance(*c) + c.distance(*a)).sum();
        let edge = edges / (3 * corners.len()).max(1) as f32;
        if !edge.is_finite() || edge <= 0. || corners.iter().all(|t| flat(*t)) {
            return None;
        }
        let grid = Grid::new(&corners, edge);
        let normals = node_normals(rest, &triangles, |_| true);
        let seen = vec![0; triangles.len()];
        Some(Binder { triangles, corners, normals, grid, seen, stamp: 0, found: vec![] })
    }
    fn up(&self, triangle: u32, foot: [f32; 2]) -> Vec3 {
        blend(self.triangles[triangle as usize].map(|i| self.normals[i as usize]), weights(foot)).normalize_or_zero()
    }
    /// The closest triangle. One that faces the other way, on a thick or
    /// folded cloth, counts as two cells further away.
    fn choose(&mut self, p: Vec3, facing: Vec3) -> u32 {
        self.stamp += 1;
        let mut best = (f32::MAX, NONE);
        let mut found = std::mem::take(&mut self.found);
        found.extend(&self.grid.large);
        for ring in 0..=LAST_RING {
            self.grid.shell(p, ring, &mut found);
            if ring == LAST_RING {
                found.extend(0..self.triangles.len() as u32);
            }
            for i in found.drain(..) {
                let corners = self.corners[i as usize];
                if std::mem::replace(&mut self.seen[i as usize], self.stamp) == self.stamp || flat(corners) {
                    continue;
                }
                let (foot, distance) = closest(p, corners);
                if (distance, i) >= best {
                    continue;
                }
                let away = self.up(i, foot).dot(facing) < 0.;
                let distance = distance + if away { 2. * self.grid.cell } else { 0. };
                if (distance, i) < best {
                    best = (distance, i);
                }
            }
            // Every triangle closer than this has been compared.
            if self.grid.reach(p, ring) >= best.0 {
                break;
            }
        }
        self.found = found;
        best.1
    }
    fn seat(&self, triangle: u32, p: Vec3, normal: Vec3) -> Seat {
        let corners = self.corners[triangle as usize];
        let foot = pack(closest(p, corners).0);
        let up = self.up(triangle, unpack(foot));
        let back = frame(corners, up).transpose();
        let [x, y, z] = (back * (p - blend(corners, weights(unpack(foot))))).to_array();
        let [i, j, k] = (back * normal).to_array();
        Seat { triangle, foot, lift_normal: pack([x, y, z, i, j, k]) }
    }
}
fn flat([a, b, c]: [Vec3; 3]) -> bool {
    (b - a).cross(c - a).length_squared() < 1e-20
}

/// A wrap in the making. A large mesh takes too long for a single frame.
pub struct Fitting {
    binder: Binder,
    free: Vec<f32>,
    /// Position and normal, if the mesh uses the vertex.
    fine: Vec<Option<(Vec3, Vec3)>>,
    /// Vertices that a seam splits must stay together, so those at one place
    /// share a triangle. `places` has the index in `shared` per vertex.
    at: HashMap<[i64; 3], u32>,
    places: Vec<u32>,
    shared: Vec<(Vec3, u32)>,
    seats: Vec<Seat>,
}
impl Fitting {
    /// Binds the vertices that `used` marks. The others stay where they are.
    pub fn new(rest: &[Vec3], triangles: &[[u32; 3]], pinned: &dyn Fn(usize) -> bool, fine: &[ModelVertex], used: &[bool]) -> Option<Self> {
        // The first edge gives the frame its direction, so it is the longest.
        let turn = |t: &[u32; 3]| {
            let length = |k: usize| rest[t[k] as usize].distance(rest[t[(k + 1) % 3] as usize]);
            let k = (0..3).max_by(|&a, &b| length(a).total_cmp(&length(b))).unwrap();
            [t[k], t[(k + 1) % 3], t[(k + 2) % 3]]
        };
        let normal = |v: &ModelVertex| Vec3::from([0, 1, 2].map(|k| v.normal[k] as f32)).normalize_or(Vec3::Z);
        Some(Self {
            binder: Binder::new(rest, triangles.iter().map(turn).collect())?,
            free: (0..rest.len()).map(|i| if pinned(i) { 0. } else { 1. }).collect(),
            fine: fine.iter().zip(used).map(|(v, used)| used.then(|| (Vec3::from_array(v.pos), normal(v)))).collect(),
            at: HashMap::with_capacity(fine.len()),
            places: Vec::with_capacity(fine.len()),
            shared: vec![],
            seats: Vec::with_capacity(fine.len()),
        })
    }
    /// Binds about this many vertices more. True once all are bound.
    pub fn advance(&mut self, vertices: usize) -> bool {
        let from = self.places.len();
        if from < self.fine.len() {
            // Finding shared places is much quicker than finding triangles.
            for v in self.fine[from..].iter().take(vertices.saturating_mul(8)) {
                let place = v.map_or(NONE, |(p, normal)| {
                    let key = p.to_array().map(|x| (x * 1e4).round() as i64);
                    let place = *self.at.entry(key).or_insert(self.shared.len() as u32);
                    if place as usize == self.shared.len() {
                        self.shared.push((Vec3::ZERO, NONE));
                    }
                    self.shared[place as usize].0 += normal;
                    place
                });
                self.places.push(place);
            }
            if self.fine.len() > vertices {
                return false;
            }
        }
        let from = self.seats.len();
        for (v, &place) in self.fine[from..].iter().zip(&self.places[from..]).take(vertices) {
            self.seats.push(match *v {
                None => Seat { triangle: NONE, ..Seat::zeroed() },
                Some((p, normal)) => {
                    let (facing, triangle) = &mut self.shared[place as usize];
                    if *triangle == NONE {
                        *triangle = self.binder.choose(p, *facing);
                    }
                    self.binder.seat(*triangle, p, normal)
                }
            });
        }
        self.seats.len() == self.fine.len()
    }
    pub fn finish(mut self) -> Wrap {
        while !self.advance(usize::MAX) {}
        Wrap { triangles: self.binder.triangles, nodes: self.free.len(), free: self.free, seats: self.seats, tables: OnceLock::new() }
    }
}

impl Wrap {
    /// Binds a whole mesh at once.
    pub fn bind(rest: &[Vec3], triangles: &[[u32; 3]], pinned: &dyn Fn(usize) -> bool, fine: &[ModelVertex], used: &[bool]) -> Option<Self> {
        Fitting::new(rest, triangles, pinned, fine, used).map(Fitting::finish)
    }

    pub fn len(&self) -> usize {
        self.seats.len()
    }

    /// `whole` tells whether a triangle still counts for the normals.
    pub fn pose(&self, positions: Vec<Vec3>, whole: impl Fn(usize) -> bool) -> Pose {
        Pose { normals: node_normals(&positions, &self.triangles, whole), positions }
    }

    /// The same offsets and normals as the shader, for films and torn cloth.
    pub fn apply(&self, now: &Pose, rest: &Pose, scale: f32, out: &mut Vec<[f32; 4]>) {
        out.clear();
        out.reserve(self.seats.len() * 2);
        for seat in &self.seats {
            if seat.triangle == NONE {
                out.extend([[0.; 4]; 2]);
                continue;
            }
            let t = self.triangles[seat.triangle as usize].map(|i| i as usize);
            let w = weights(unpack(seat.foot));
            let [x, y, z, i, j, k] = unpack(seat.lift_normal);
            // A held edge must not bend with the cloth below it.
            let loose = ROUND * t.iter().zip(w.to_array()).map(|(&i, w)| self.free[i] * w).sum::<f32>();
            // A mirrored model turns the winding and with it the normals around.
            let mirror = vec3(1., 1., scale.signum());
            let part = |pose: &Pose| {
                let corners = t.map(|i| pose.positions[i]);
                let normals = t.map(|i| pose.normals[i]);
                let frame = frame(corners, blend(normals, w).normalize_or_zero());
                (corners, frame * (vec3(x, y, z) * mirror * scale.abs()) + bulge(corners, normals, w) * loose, frame)
            };
            let (at, lift, frame) = part(now);
            let (at_rest, lift_rest, _) = part(rest);
            let offset = blend([0, 1, 2].map(|k| at[k] - at_rest[k]), w) + (lift - lift_rest);
            let normal = (frame * (vec3(i, j, k) * mirror)).normalize_or_zero();
            out.push(offset.extend(1.).to_array());
            out.push(normal.extend(if normal == Vec3::ZERO { 0. } else { 1. }).to_array());
        }
    }

    /// The fans, then the triangles.
    fn topology(&self) -> (Vec<u32>, u32) {
        let mut out = fans(self.nodes, &self.triangles);
        let first = out.len() as u32;
        out.extend(self.triangles.iter().flatten());
        (out, first)
    }
}

/// The triangles around each node as pairs of the other two nodes, behind the place where
/// each fan begins.
pub fn fans(nodes: usize, triangles: &[[u32; 3]]) -> Vec<u32> {
    let mut fans = vec![vec![]; nodes];
    for &[a, b, c] in triangles {
        fans[a as usize].extend([b, c]);
        fans[b as usize].extend([c, a]);
        fans[c as usize].extend([a, b]);
    }
    let mut out = vec![0u32; nodes + 1];
    for (i, fan) in fans.iter().enumerate() {
        out[i] = out.len() as u32;
        out.extend(fan);
    }
    out[nodes] = out.len() as u32;
    out
}

/// How much a model matrix scales, negative when it mirrors.
pub fn scale(m: Mat4) -> f32 {
    let d = m.determinant();
    d.signum() * d.abs().cbrt()
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Params {
    counts: [u32; 4],
    scale: [f32; 4],
}

/// The state that a pass reads: what this frame shows, or the frame before.
#[derive(Clone, Copy, PartialEq)]
pub enum When {
    Now,
    Before,
}

pub struct Pipelines {
    layout: w::BindGroupLayout,
    normals: w::ComputePipeline,
    vertices: w::ComputePipeline,
    align: u32,
}
/// What every placement of a mesh reads.
struct Tables {
    topology: Buffer,
    seats: Buffer,
    triangles: u32,
}

/// Buffers of one placed mesh.
pub struct Binding {
    params: Buffer,
    normals: Buffer,
    group: w::BindGroup,
    nodes: u32,
    vertices: u32,
    triangles: u32,
}
impl Binding {
    pub fn bytes(&self) -> usize {
        (self.params.size() + self.normals.size()) as usize
    }
}
impl Pipelines {
    pub fn new(d: &Device) -> Self {
        let module = d.create_shader_module(w::ShaderModuleDescriptor {
            label: Some("cloth wrap"),
            source: w::ShaderSource::Wgsl(WGSL.into()),
        });
        let entry = |binding, ty, has_dynamic_offset, size| w::BindGroupLayoutEntry {
            binding,
            visibility: w::ShaderStages::COMPUTE,
            ty: w::BindingType::Buffer { ty, has_dynamic_offset, min_binding_size: NonZeroU64::new(size) },
            count: None,
        };
        let storage = |binding, read_only| entry(binding, w::BufferBindingType::Storage { read_only }, false, 0);
        let layout = d.create_bind_group_layout(&w::BindGroupLayoutDescriptor {
            label: Some("cloth wrap"),
            entries: &[
                entry(0, w::BufferBindingType::Uniform, true, size_of::<Params>() as u64),
                storage(1, true),
                storage(2, true),
                storage(3, false),
                storage(4, true),
                storage(5, false),
            ],
        });
        let pipeline_layout = d.create_pipeline_layout(&w::PipelineLayoutDescriptor {
            label: Some("cloth wrap"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let make = |entry| {
            d.create_compute_pipeline(&w::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&pipeline_layout),
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let align = d.limits().min_uniform_buffer_offset_alignment.max(size_of::<Params>() as u32);
        Self { normals: make("wrap_normals"), vertices: make("wrap_vertices"), layout, align }
    }

    /// Also returns the bytes of the buffers that it made.
    pub fn attach(&self, d: &Device, wrap: &Wrap, nodes: w::BindingResource, deltas: &Buffer) -> (Binding, usize) {
        let mut bytes = 0;
        let tables = wrap.tables.get_or_init(|| {
            let (topology, triangles) = wrap.topology();
            let topology = gpu::upload(d, "cloth wrap topology", Usage::STORAGE, &topology);
            let seats = gpu::upload(d, "cloth wrap seats", Usage::STORAGE, &wrap.seats);
            bytes += (topology.size() + seats.size()) as usize;
            Tables { topology, seats, triangles }
        });
        let params = gpu::empty(d, "cloth wrap params", Usage::UNIFORM | Usage::COPY_DST, 2 * self.align as usize);
        let normals = gpu::empty(d, "cloth wrap normals", Usage::STORAGE, wrap.nodes * 32);
        let group = d.create_bind_group(&w::BindGroupDescriptor {
            label: Some("cloth wrap"),
            layout: &self.layout,
            entries: &[
                w::BindGroupEntry {
                    binding: 0,
                    resource: w::BindingResource::Buffer(w::BufferBinding {
                        buffer: &params,
                        offset: 0,
                        size: NonZeroU64::new(size_of::<Params>() as u64),
                    }),
                },
                w::BindGroupEntry { binding: 1, resource: nodes },
                gpu::buf(2, &tables.topology),
                gpu::buf(3, &normals),
                gpu::buf(4, &tables.seats),
                gpu::buf(5, deltas),
            ],
        });
        let binding = Binding { params, normals, group, nodes: wrap.nodes as u32, vertices: wrap.len() as u32, triangles: tables.triangles };
        bytes += binding.bytes();
        (binding, bytes)
    }

    pub fn write(&self, q: &Queue, b: &Binding, when: When, out_word: u32, scale: f32) {
        let params = Params { counts: [b.nodes, b.vertices, out_word, b.triangles], scale: [scale, 0., 0., 0.] };
        q.write_buffer(&b.params, u64::from(self.align) * when as u64, bytemuck::bytes_of(&params));
    }

    /// Returns the number of dispatches.
    pub fn encode(&self, pass: &mut w::ComputePass, b: &Binding, when: When) -> u64 {
        for (pipeline, items) in [(&self.normals, b.nodes), (&self.vertices, b.vertices)] {
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &b.group, &[self.align * when as u32]);
            pass.dispatch_workgroups(items.div_ceil(64), 1, 1);
        }
        2
    }
}

/// Delta bank of a fine mesh that arrives later. The buffer cannot grow then.
pub struct Reserved {
    pub model: usize,
    pub piece: usize,
    /// Index of the simulation that moves it.
    pub cloth: usize,
    pub vertices: u32,
    pub offset: u32,
}

/// The coarse or the fine mesh of one placed cloth piece.
pub struct Surface {
    wrap: Arc<Wrap>,
    pub base_vertex: u32,
    /// Two banks behind each other, one per parity of the frame.
    pub offset: u32,
    now: u32,
    /// The bank of the frame before, if nothing was written to it then.
    before: Option<u32>,
    submitted: bool,
    epoch: u32,
    binding: Option<Binding>,
}
impl Surface {
    pub fn new(wrap: Arc<Wrap>, base_vertex: u32, offset: u32) -> Self {
        Self { wrap, base_vertex, offset, now: 0, before: None, submitted: false, epoch: 0, binding: None }
    }
    pub fn bank(&self) -> u32 {
        self.wrap.len() as u32 * BYTES
    }
    pub fn begin_frame(&mut self) {
        self.submitted = false;
    }
    pub fn vertices(&self) -> usize {
        if self.submitted { self.wrap.seats.iter().filter(|s| s.triangle != NONE).count() } else { 0 }
    }
    pub fn now_range(&self) -> (u32, u32) {
        (self.now, self.bank())
    }
    /// Draws this mesh in the frame `epoch`. Returns the byte offsets of the
    /// current and the previous bank.
    pub fn submit(&mut self, epoch: u32, reset: bool) -> (u32, u32) {
        let [now, old] = [epoch & 1, 1 - (epoch & 1)].map(|parity| self.offset + parity * self.bank());
        let gap = self.epoch.wrapping_add(1) != epoch;
        self.now = now;
        self.before = (gap && !reset).then_some(old);
        self.submitted = true;
        self.epoch = epoch;
        (now, if reset { now } else { old })
    }

    pub fn attach(&mut self, p: &Pipelines, d: &Device, nodes: w::BindingResource, deltas: &Buffer) -> usize {
        if self.binding.is_some() {
            return 0;
        }
        let (binding, bytes) = p.attach(d, &self.wrap, nodes, deltas);
        self.binding = Some(binding);
        bytes
    }
    /// Lets go of the old delta buffer. Returns the bytes that `attach` adds again.
    pub fn detach(&mut self) -> usize {
        self.binding.take().map_or(0, |b| b.bytes())
    }
    pub fn upload(&self, p: &Pipelines, q: &Queue, root: Mat4, last_root: Mat4) {
        let Some(b) = self.binding.as_ref().filter(|_| self.submitted) else { return };
        p.write(q, b, When::Now, self.now / 4, scale(root));
        if let Some(old) = self.before {
            p.write(q, b, When::Before, old / 4, scale(last_root));
        }
    }
    /// Before the solve this fills in the previous bank, after it the current one.
    pub fn encode(&self, p: &Pipelines, pass: &mut w::ComputePass, when: When) -> u64 {
        match &self.binding {
            Some(b) if self.submitted && (when == When::Now || self.before.is_some()) => p.encode(pass, b, when),
            _ => 0,
        }
    }
    /// The same on the CPU.
    pub fn write(&self, q: &Queue, deltas: &Buffer, when: When, sim: &XpbdClothSim, root: Mat4, scratch: &mut Vec<[f32; 4]>) {
        let bank = match when {
            When::Now => Some(self.now),
            When::Before => self.before,
        };
        let Some(bank) = bank.filter(|_| self.submitted) else { return };
        let rest = self.wrap.pose(sim.rest_positions.iter().map(|p| root.transform_point3(*p)).collect(), |_| true);
        let now = self.wrap.pose(sim.positions.clone(), |i| sim.triangle_active[i]);
        self.wrap.apply(&now, &rest, scale(root), scratch);
        q.write_buffer(deltas, u64::from(bank), bytemuck::cast_slice(scratch));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_search_finds_what_comparing_every_triangle_finds() {
        // A folded sheet with triangles of very different sizes.
        let mut rest = vec![];
        for y in 0..20 {
            for x in 0..20 {
                let (u, v) = (x as f32 / 19., (y as f32 / 19.).powi(3));
                rest.push(vec3(u, v, 0.1 * (u * 25.).sin()));
            }
        }
        let quad = |i: u32| [[i, i + 1, i + 20], [i + 1, i + 21, i + 20]];
        let triangles: Vec<[u32; 3]> = (0..380).filter(|i| i % 20 != 19).flat_map(quad).collect();
        let mut binder = Binder::new(&rest, triangles.clone()).unwrap();
        let mut seed = 1u32;
        let mut random = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            seed as f32 / u32::MAX as f32
        };
        for i in 0..2000 {
            let spread = if i % 4 == 0 { 3. } else { 1. };
            let p = vec3(random(), random(), random() * 0.4 - 0.2) * spread;
            let facing = if i % 2 == 0 { Vec3::Z } else { -Vec3::Z };
            let cost = |b: &Binder, t: u32| {
                let (foot, distance) = closest(p, b.corners[t as usize]);
                distance + if b.up(t, foot).dot(facing) < 0. { 2. * b.grid.cell } else { 0. }
            };
            let least = (0..triangles.len() as u32).map(|t| cost(&binder, t)).fold(f32::MAX, f32::min);
            let found = binder.choose(p, facing);
            assert_eq!(cost(&binder, found), least, "{p}");
        }
    }
}
