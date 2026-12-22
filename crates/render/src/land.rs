//! The ground of a `terrain.landscape`, drawn from a quadtree.
//!
//! Every node is the same patch of 32 by 32 cells, one level coarser per ring
//! around the camera, so a view holds about as many triangles on a hill as in
//! a valley. A vertex slides onto the next coarser level before its node is
//! replaced (shaders/land.wgsl), which leaves neither cracks nor a visible
//! change. The method is CDLOD (Strugar 2010). Normals, paths and painted
//! weights come from a map with mips, so shading never follows the triangles.
use super::gpu::*;
use crate::lighting::Frame;
use art::{cover, *};
use std::ops::Range;
use wgpu::{self as w, BufferUsages as B};
use world::{Terrain, landscape::PATCH};

fn flat(p: Vec3) -> Vec2 {
    vec2(p.x, p.z)
}
const INDICES: u32 = PATCH * PATCH * 6;
/// Reach of the finest level in patch widths at a 60 degree lens. Neighbours
/// can only meet while this is above 2.83.
const REACH: f32 = 4.5;
const COMPACT_REACH: f32 = 3.4;
const CAPACITY: usize = 1024;
/// Node lists: the view, the five sun cascades and the shadow-casting lamps.
pub const VIEW: usize = 0;
pub const SUN: usize = 1;
pub const LAMPS: usize = SUN + crate::cascades::CASCADES;
const LISTS: usize = LAMPS + 1;
/// Cover tiles along each side of the ring of plants, and their width.
const RING: i32 = 7;
const TILE: f32 = 16.;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Head {
    place: [f32; 4],
    grid: [u32; 4],
    slots: [u32; 4],
    rates: [f32; 4],
    turf: [f32; 4],
    beach: [f32; 4],
    rings: [[f32; 4]; 2],
}
const RINGS_AT: u64 = std::mem::offset_of!(Head, rings) as u64;

/// One level of the quadtree, finest first: the height range of every node
/// and whether a hole opens in it.
struct Level {
    side: u32,
    nodes: Vec<Node>,
}
#[derive(Clone, Copy)]
struct Node {
    low: f32,
    high: f32,
    open: bool,
}
/// Where the levels of detail are centred.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Rings {
    center: Vec2,
    height: f32,
    reach: f32,
}
impl Rings {
    fn distance(&self, lo: Vec2, hi: Vec2) -> f32 {
        (self.center.clamp(lo, hi) - self.center).extend(self.height).length()
    }
    fn words(&self) -> [f32; 4] {
        [self.center.x, self.center.y, self.height, self.reach]
    }
}
struct Tree {
    origin: Vec2,
    spacing: f32,
    levels: Vec<Level>,
}
#[derive(Default)]
struct Picked {
    solid: Vec<[u32; 4]>,
    open: Vec<[u32; 4]>,
}
impl Tree {
    fn new(t: &Terrain) -> Self {
        let l = t.landscape.as_ref().unwrap();
        let side = l.cells / PATCH;
        let mut nodes = Vec::with_capacity((side * side) as usize);
        for j in 0..side {
            for i in 0..side {
                let mut node = Node { low: f32::INFINITY, high: f32::NEG_INFINITY, open: false };
                for z in 0..=PATCH {
                    for x in 0..=PATCH {
                        let word = l.word(t, i * PATCH + x, j * PATCH + z);
                        let y = world::landscape::unpack(word);
                        node.low = node.low.min(y);
                        node.high = node.high.max(y);
                        node.open |= x < PATCH && z < PATCH && word & world::landscape::HOLE != 0;
                    }
                }
                nodes.push(node);
            }
        }
        let mut levels = vec![Level { side, nodes }];
        while levels.last().unwrap().side > 1 {
            let last = levels.last().unwrap();
            let side = last.side / 2;
            let nodes = (0..side * side)
                .map(|k| {
                    let (i, j) = (k % side * 2, k / side * 2);
                    [(0, 0), (1, 0), (0, 1), (1, 1)]
                        .map(|(x, z)| last.nodes[((j + z) * last.side + i + x) as usize])
                        .into_iter()
                        .reduce(|a, b| Node { low: a.low.min(b.low), high: a.high.max(b.high), open: a.open || b.open })
                        .unwrap()
                })
                .collect();
            levels.push(Level { side, nodes });
        }
        Self { origin: l.origin(), spacing: l.spacing, levels }
    }
    fn bounds(&self, level: usize, i: u32, j: u32) -> (Vec3, Vec3, bool) {
        let l = &self.levels[level];
        let node = l.nodes[(j * l.side + i) as usize];
        let size = self.spacing * (PATCH << level) as f32;
        let lo = self.origin + vec2(i as f32, j as f32) * size;
        (vec3(lo.x, node.low, lo.y), vec3(lo.x + size, node.high, lo.y + size), node.open)
    }
    /// Height of a point over the ground around it. Hills pull the ground up
    /// along a slope of one half, so the value changes smoothly in flight and
    /// a summit beside the camera keeps its detail.
    fn above(&self, eye: Vec3) -> f32 {
        let level = self.levels.iter().position(|l| l.side <= 32).unwrap();
        let side = self.levels[level].side;
        let mut ground = f32::NEG_INFINITY;
        for j in 0..side {
            for i in 0..side {
                let (lo, hi, _) = self.bounds(level, i, j);
                let p = vec2(eye.x, eye.z);
                let gap = p.clamp(flat(lo), flat(hi)).distance(p);
                ground = ground.max(hi.y - gap * 0.5);
            }
        }
        (eye.y - ground).max(0.)
    }
    fn pick(&self, rings: &Rings, seen: &impl Fn(Vec3, Vec3) -> bool, out: &mut Picked) {
        out.solid.clear();
        out.open.clear();
        self.visit(self.levels.len() - 1, 0, 0, rings, seen, out);
    }
    fn visit(&self, level: usize, i: u32, j: u32, rings: &Rings, seen: &impl Fn(Vec3, Vec3) -> bool, out: &mut Picked) {
        let (lo, hi, open) = self.bounds(level, i, j);
        if !seen(lo, hi) {
            return;
        }
        // The margin covers rounding: a patch may draw finer than its ring
        // asks for, but never coarser.
        if level > 0 && rings.distance(flat(lo), flat(hi)) < rings.reach * (1u32 << (level - 1)) as f32 * 1.001 {
            for (x, z) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                self.visit(level - 1, i * 2 + x, j * 2 + z, rings, seen, out);
            }
            return;
        }
        let first = PATCH << level;
        let row = [i * first, j * first, level as u32, 0];
        if open { out.open.push(row) } else { out.solid.push(row) }
    }
    /// Whether a vertex of this list can stand between two levels, so that
    /// moving the rings would change its shape.
    fn morphs(&self, rings: &Rings, picked: &Picked) -> bool {
        let start = morph_start(self.spacing, rings.reach) * rings.reach;
        picked.solid.iter().chain(&picked.open).any(|n| {
            let size = self.spacing * (PATCH << n[2]) as f32;
            let lo = self.origin + vec2(n[0] as f32, n[1] as f32) * self.spacing;
            let far = (lo - rings.center).abs().max((lo + size - rings.center).abs());
            n[2] > 0 || far.extend(rings.height).length() > start
        })
    }
}
/// Share of a level's reach where its vertices start to slide. A coarse patch
/// beside a finer one lies up to one patch diagonal past the finer reach and
/// must still stand at its own samples there.
fn morph_start(spacing: f32, reach: f32) -> f32 {
    0.505 + std::f32::consts::SQRT_2 * PATCH as f32 * spacing / reach
}

#[derive(Clone, Default)]
struct List {
    solid: Range<u32>,
    open: Range<u32>,
}
impl List {
    fn triangles(&self) -> usize {
        (self.solid.len() + self.open.len()) * INDICES as usize / 3
    }
}
/// GPU data of one level's landscape. Lives with the level's scenery.
pub struct Land {
    tree: Tree,
    reach: f32,
    pub corners: w::Buffer,
    pub maps: w::TextureView,
    nodes: w::Buffer,
    indices: w::Buffer,
    lists: [List; LISTS],
    hashes: [u64; crate::cascades::CASCADES],
    picked: Picked,
    cover: Option<Cover>,
    pub bytes: usize,
}
impl Land {
    pub fn new(d: &w::Device, q: &w::Queue, p: &world::Project, compact: bool) -> Option<Self> {
        let t = p.game.terrain();
        let l = t.landscape.as_ref()?;
        l.fill(t);
        let side = l.cells + 1;
        let head = Head {
            place: [l.origin().x, l.origin().y, l.spacing, l.size().recip()],
            grid: [l.cells, side, 0, 0],
            slots: [0; 4],
            rates: std::array::from_fn(|k| l.layers.get(k).map_or(0., |v| v.meters.recip())),
            turf: linear(to_rgb(&t.turf)).extend(1.).into(),
            beach: linear(to_rgb(&t.beach)).extend(1.).into(),
            rings: [[0., 0., 0., 1.]; 2],
        };
        let mut words = Vec::with_capacity(std::mem::size_of::<Head>() / 4 + (side * side) as usize);
        words.extend_from_slice(bytemuck::cast_slice(bytemuck::bytes_of(&head)));
        for j in 0..side {
            for i in (0..side).step_by(world::landscape::TILE as usize) {
                let tile = l.tile(t, i / world::landscape::TILE, j / world::landscape::TILE);
                let row = (j % world::landscape::TILE * world::landscape::TILE) as usize;
                let n = world::landscape::TILE.min(side - i) as usize;
                words.extend_from_slice(&tile.words[row..row + n]);
            }
        }
        let corners = upload(d, "landscape heights", B::STORAGE | B::COPY_DST, &words);
        drop(words);
        let (maps, map_bytes) = maps(d, q, p, if compact { 1024 } else { 2048 });
        let nodes = empty(d, "landscape patches", B::VERTEX | B::COPY_DST, LISTS * CAPACITY * 16);
        let mut grid = Vec::with_capacity(INDICES as usize);
        for j in 0..PATCH {
            for i in 0..PATCH {
                let a = j * (PATCH + 1) + i;
                let b = a + PATCH + 1;
                // The diagonal runs towards +X and +Z, as in collision.
                grid.extend_from_slice(&[a, b + 1, a + 1, a, b, b + 1]);
            }
        }
        let indices = upload(d, "landscape patch", B::INDEX, &grid);
        let cover = Cover::new(d, p, compact);
        let bytes = [&corners, &nodes, &indices].iter().map(|b| b.size() as usize).sum::<usize>()
            + map_bytes
            + cover.as_ref().map_or(0, |c| c.bytes);
        Some(Self {
            tree: Tree::new(t),
            reach: PATCH as f32 * l.spacing * if compact { COMPACT_REACH } else { REACH },
            corners,
            maps,
            nodes,
            indices,
            lists: Default::default(),
            hashes: Default::default(),
            picked: Picked::default(),
            cover,
            bytes,
        })
    }
    /// Point the painted layers at this level's materials. `heights` is the
    /// ground of the bounce light, which keeps their mean colours at its end.
    pub fn slots(&self, q: &w::Queue, t: &Terrain, find: impl Fn(&str) -> Option<(u32, [f32; 3])>, heights: &w::Buffer) {
        let layers = &t.landscape.as_ref().unwrap().layers;
        if layers.is_empty() {
            return;
        }
        let mut slots = [0u32; 4];
        let mut mean = [Vec4::ZERO; 4];
        for (k, l) in layers.iter().enumerate() {
            if let Some((slot, rgb)) = find(&l.material) {
                slots[k] = slot + 1;
                mean[k] = Vec3::from(rgb).extend(1.);
            }
        }
        q.write_buffer(&self.corners, std::mem::offset_of!(Head, slots) as u64, bytemuck::cast_slice(&slots));
        q.write_buffer(heights, heights.size() - 64, bytemuck::cast_slice(&mean));
    }
    fn write(&mut self, q: &w::Queue, list: usize) {
        let first = (list * CAPACITY) as u32;
        let (a, b) = (self.picked.solid.len(), self.picked.open.len());
        self.picked.solid.append(&mut self.picked.open);
        if a + b > 0 {
            q.write_buffer(&self.nodes, u64::from(first) * 16, bytemuck::cast_slice(&self.picked.solid));
        }
        let middle = first + a as u32;
        self.lists[list] = List { solid: first..middle, open: middle..middle + b as u32 };
    }
    /// The rings of a view, and its patches in `picked`.
    fn aim(&mut self, f: &Frame) -> Rings {
        let eye = f.eye.truncate();
        // A long lens magnifies the distance, so its rings reach farther.
        // The internal resolution stays out of it: it changes in steps.
        let zoom = (f.lens.x / (f.screen.y * 0.5) * 0.577_35).clamp(0.72, 2.6);
        let mut rings = Rings { center: vec2(eye.x, eye.z), height: self.tree.above(eye), reach: self.reach * zoom };
        let least = PATCH as f32 * self.tree.spacing * 3.1;
        rings.reach = rings.reach.max(least);
        let camera = crate::rig::View { eye, clip: f.clip, px: f.lens.x, compact: false };
        let mut picked = std::mem::take(&mut self.picked);
        loop {
            self.tree.pick(&rings, &|lo, hi| camera.visible_box(lo, hi, 0.5), &mut picked);
            if picked.solid.len() + picked.open.len() <= CAPACITY || rings.reach <= least {
                break;
            }
            rings.reach = (rings.reach * 0.85).max(least);
        }
        picked.solid.truncate(CAPACITY);
        picked.open.truncate(CAPACITY - picked.solid.len());
        self.picked = picked;
        rings
    }
    /// Choose the patches of a view. Call before the submit that draws it.
    pub fn view(&mut self, q: &w::Queue, f: &Frame) {
        let rings = self.aim(f);
        self.write(q, VIEW);
        q.write_buffer(&self.corners, RINGS_AT, bytemuck::cast_slice(&rings.words()));
        let camera = crate::rig::View { eye: f.eye.truncate(), clip: f.clip, px: f.lens.x, compact: false };
        if let Some(c) = &mut self.cover {
            c.seen = c
                .slots
                .iter()
                .enumerate()
                .filter(|(_, s)| s.count > 0 && camera.visible_box(s.low, s.high, 1.))
                .map(|(k, _)| k)
                .collect();
        }
    }
    /// Choose the patches of the sun's and the lamps' shadow maps. The sun's
    /// hold the very surface that `f` draws: any other level of detail would
    /// rise through it and shade it.
    pub fn shadows(
        &mut self,
        q: &w::Queue,
        f: &Frame,
        frustums: &[crate::cascades::Frustum; crate::cascades::CASCADES],
        lamps: impl Iterator<Item = (Vec3, f32)>,
    ) {
        let rings = self.aim(f);
        q.write_buffer(&self.corners, RINGS_AT + 16, bytemuck::cast_slice(&rings.words()));
        for (k, frustum) in frustums.iter().enumerate().filter(|(_, f)| f.active) {
            let mut picked = std::mem::take(&mut self.picked);
            self.tree.pick(&rings, &|lo, hi| frustum.reaches_aabb(lo, hi), &mut picked);
            picked.solid.truncate(CAPACITY);
            picked.open.truncate(CAPACITY - picked.solid.len());
            let mut hash = 0xcbf2_9ce4_8422_2325u64;
            let mut stir = |v: u32| hash = (hash ^ u64::from(v)).wrapping_mul(0x0100_0000_01b3);
            picked.solid.iter().chain(&picked.open).flatten().for_each(|&v| stir(v));
            if self.tree.morphs(&rings, &picked) {
                rings.words().iter().for_each(|v| stir(v.to_bits()));
            }
            self.hashes[k] = hash;
            self.picked = picked;
            self.write(q, SUN + k);
        }
        // A lamp's cached map outlives the camera's visit, so its ground is
        // always the finest one around the lamp itself.
        let lamps = lamps.collect::<Vec<_>>();
        self.picked.solid.clear();
        self.picked.open.clear();
        if !lamps.is_empty() {
            let mut picked = std::mem::take(&mut self.picked);
            let near = |lo: Vec3, hi: Vec3| lamps.iter().any(|(p, r)| p.clamp(lo, hi).distance_squared(*p) <= r * r);
            self.tree.pick(&Rings { center: Vec2::ZERO, height: 0., reach: 1e9 }, &near, &mut picked);
            picked.solid.truncate(CAPACITY);
            picked.open.truncate(CAPACITY - picked.solid.len());
            // Their vertices stay where the finest samples are.
            picked.solid.iter_mut().chain(&mut picked.open).for_each(|n| n[3] = 1);
            self.picked = picked;
        }
        self.write(q, LAMPS);
    }
    /// Signature and patch count of a cascade's static casters.
    pub fn cascade(&self, k: usize) -> (u64, u32) {
        let l = &self.lists[SUN + k];
        (self.hashes[k], (l.solid.len() + l.open.len()) as u32)
    }
    /// Grow the plants around the camera, one tile per frame, or all of them
    /// after a cut.
    pub fn plant(&mut self, q: &w::Queue, p: &world::Project, eye: Vec3, all: bool, compact: bool) {
        if let Some(c) = &mut self.cover {
            c.follow(q, p, eye, all, compact)
        }
    }
    pub fn draw(&self, pass: &mut w::RenderPass<'_>, list: usize, solid: (&w::RenderPipeline, &w::BindGroup), open: (&w::RenderPipeline, &w::BindGroup)) {
        let l = &self.lists[list];
        for (range, (program, group)) in [(&l.solid, solid), (&l.open, open)] {
            if range.is_empty() {
                continue;
            }
            pass.set_pipeline(program);
            pass.set_bind_group(0, group, &[]);
            pass.set_vertex_buffer(0, self.nodes.slice(..));
            pass.set_index_buffer(self.indices.slice(..), w::IndexFormat::Uint32);
            pass.draw_indexed(0..INDICES, 0, range.clone());
        }
    }
    /// The plants in view. The caller sets the pipeline, its group and the
    /// instance buffer whose first row leaves positions as they are.
    pub fn draw_cover(&self, pass: &mut w::RenderPass<'_>) {
        let Some(c) = &self.cover else { return };
        if c.seen.is_empty() {
            return;
        }
        pass.set_vertex_buffer(0, c.vertices.slice(..));
        pass.set_index_buffer(c.indices.slice(..), w::IndexFormat::Uint32);
        for &k in &c.seen {
            pass.draw_indexed(0..c.slots[k].count, (k * c.capacity) as i32, 0..1);
        }
    }
    pub fn has_cover(&self) -> bool {
        self.cover.as_ref().is_some_and(|c| !c.seen.is_empty())
    }
    pub fn triangles(&self) -> usize {
        self.lists[VIEW].triangles()
            + self.cover.as_ref().map_or(0, |c| c.seen.iter().map(|&k| c.slots[k].count as usize / 3).sum())
    }
    pub fn report(&self) -> serde_json::Value {
        let plants = self.cover.as_ref().map_or(0, |c| c.seen.iter().map(|&k| c.slots[k].count as usize / 3).sum::<usize>());
        serde_json::json!({
            "patches": self.lists[VIEW].solid.len() + self.lists[VIEW].open.len(),
            "groundTriangles": self.lists[VIEW].triangles(),
            "coverTriangles": plants,
            "shadowTriangles": (0..crate::cascades::CASCADES).map(|k| self.lists[SUN + k].triangles()).collect::<Vec<_>>(),
            "levels": self.tree.levels.len(),
            "sideMetres": self.tree.spacing * (self.tree.levels[0].side * PATCH) as f32,
            "bytes": self.bytes,
        })
    }
}

/// Normals, path distance, sand and painted weights, one texel per cell or
/// per few cells, with mips.
fn maps(d: &w::Device, q: &w::Queue, p: &world::Project, limit: u32) -> (w::TextureView, usize) {
    let t = p.game.terrain();
    let l = t.landscape.as_ref().unwrap();
    let edge = l.cells.min(limit);
    let step = l.cells / edge;
    let layers = if l.layers.is_empty() { 1 } else { 2 };
    let levels = edge.ilog2() + 1;
    let texture = d.create_texture(&w::TextureDescriptor {
        label: Some("landscape maps"),
        size: w::Extent3d { width: edge, height: edge, depth_or_array_layers: layers },
        mip_level_count: levels,
        sample_count: 1,
        dimension: w::TextureDimension::D2,
        format: w::TextureFormat::Rgba8Unorm,
        usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let water = world::plugin::services::static_water_field(p, None);
    let texel = l.spacing * step as f32;
    let blocks = (0..edge.div_ceil(BLOCK).pow(2)).collect::<Vec<_>>();
    let across = edge.div_ceil(BLOCK);
    const BLOCK: u32 = 32;
    let painted = world::parallel::with_threads(world::parallel::configured_threads(), || {
        world::parallel::par_map_indexed(&blocks, 2, |_, &b| {
            let (bi, bj) = (b % across * BLOCK, b / across * BLOCK);
            let lo = l.origin() + vec2(bi as f32, bj as f32) * texel;
            let hi = lo + BLOCK as f32 * texel;
            let paint = l.brushwork(lo, hi);
            let paths = t.trails_near(lo, hi, 4.);
            let mut out = Vec::with_capacity((BLOCK * BLOCK) as usize);
            for j in bj..bj + BLOCK {
                for i in bi..bi + BLOCK {
                    let at = |x: u32, z: u32| world::landscape::unpack(l.word(t, (i + x) * step, (j + z) * step));
                    let (a, b, c, e) = (at(0, 0), at(1, 0), at(0, 1), at(1, 1));
                    let n = vec3((a + c - b - e) * 0.5, texel, (a + b - c - e) * 0.5).normalize();
                    let q = l.origin() + vec2(i as f32 + 0.5, j as f32 + 0.5) * texel;
                    let (x, z) = (q.x, q.y);
                    let noise = landscape::noise;
                    let k = noise(x * 0.085, z * 0.085) * 0.4 + noise(x * 0.31, z * 0.31) * 0.17 + noise(x * 0.035, z * 0.035) * 0.38;
                    let sand = water.sand_fraction(x, z, (a + b + c + e) * 0.25, k);
                    let road = world::terrain::road_distance(q, &paths).min(4.) * 0.25;
                    let signed = |v: f32| (v * 127. + 128.).round() as u8;
                    let unit = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
                    out.push([[signed(n.x), signed(n.z), unit(road), unit(sand)], paint.weights(q).map(unit)]);
                }
            }
            out
        })
    });
    let mut bytes = 0;
    for layer in 0..layers as usize {
        let mut image = vec![[0u8; 4]; (edge * edge) as usize];
        for (b, block) in painted.iter().enumerate() {
            let (bi, bj) = (b as u32 % across * BLOCK, b as u32 / across * BLOCK);
            for (row, texels) in block.chunks_exact(BLOCK as usize).enumerate() {
                let first = ((bj + row as u32) * edge + bi) as usize;
                for (out, v) in image[first..first + BLOCK as usize].iter_mut().zip(texels) {
                    *out = v[layer]
                }
            }
        }
        let mut size = edge;
        for level in 0..levels {
            q.write_texture(
                w::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: level,
                    origin: w::Origin3d { x: 0, y: 0, z: layer as u32 },
                    aspect: w::TextureAspect::All,
                },
                bytemuck::cast_slice(&image),
                w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(size * 4), rows_per_image: Some(size) },
                w::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
            );
            bytes += image.len() * 4;
            if size > 1 {
                let half = size / 2;
                image = (0..half * half)
                    .map(|k| {
                        let first = (k / half * 2 * size + k % half * 2) as usize;
                        let four = [first, first + 1, first + size as usize, first + size as usize + 1];
                        std::array::from_fn(|c| ((four.iter().map(|&i| u32::from(image[i][c])).sum::<u32>() + 2) / 4) as u8)
                    })
                    .collect();
                size = half;
            }
        }
    }
    let view = texture.create_view(&w::TextureViewDescriptor { dimension: Some(w::TextureViewDimension::D2Array), ..Default::default() });
    (view, bytes)
}

/// Plants of `terrain.surfaces.cover` in a square of tiles that follows the
/// camera. A tile's plants depend on its place alone.
struct Cover {
    vertices: w::Buffer,
    indices: w::Buffer,
    /// Vertices each tile may use.
    capacity: usize,
    slots: Vec<Slot>,
    seen: Vec<usize>,
    /// Still water, which plants keep away from.
    water: Box<dyn world::plugin::services::WaterField>,
    bytes: usize,
}
#[derive(Clone, Default)]
struct Slot {
    tile: Option<[i32; 2]>,
    count: u32,
    low: Vec3,
    high: Vec3,
}
impl Cover {
    fn new(d: &w::Device, p: &world::Project, compact: bool) -> Option<Self> {
        let looks = p.game.terrain().surfaces.as_ref()?;
        let plants = looks.cover.iter().map(|c| cover::candidates(c, &p.game.environment, compact)).sum::<usize>();
        if plants == 0 {
            return None;
        }
        // Two crossed cards of four corners.
        let capacity = plants * 8;
        let vertices = empty(d, "ground cover", B::VERTEX | B::COPY_DST, capacity * VERTEX_BYTES * (RING * RING) as usize);
        let quads = (0..capacity as u32 / 4).flat_map(|k| [0, 1, 2, 0, 2, 3].map(|i| k * 4 + i)).collect::<Vec<_>>();
        let indices = upload(d, "ground cover cards", B::INDEX, &quads);
        let bytes = (vertices.size() + indices.size()) as usize;
        Some(Self { vertices, indices, capacity, slots: vec![Slot::default(); (RING * RING) as usize], seen: vec![], bytes, water: world::plugin::services::static_water_field(p, None) })
    }
    fn follow(&mut self, q: &w::Queue, p: &world::Project, eye: Vec3, all: bool, compact: bool) {
        let here = [(eye.x / TILE).floor() as i32, (eye.z / TILE).floor() as i32];
        let mut wanted = vec![];
        for j in -RING / 2..=RING / 2 {
            for i in -RING / 2..=RING / 2 {
                let tile = [here[0] + i, here[1] + j];
                let slot = (tile[1].rem_euclid(RING) * RING + tile[0].rem_euclid(RING)) as usize;
                if self.slots[slot].tile != Some(tile) {
                    let center = vec2(tile[0] as f32 + 0.5, tile[1] as f32 + 0.5) * TILE;
                    wanted.push((center.distance_squared(vec2(eye.x, eye.z)), slot, tile));
                }
            }
        }
        // Tiles the ring has left stop drawing at once: they had faded.
        for &(_, slot, _) in &wanted {
            self.slots[slot] = Slot::default();
        }
        wanted.sort_by(|a, b| a.0.total_cmp(&b.0));
        for &(_, slot, tile) in wanted.iter().take(if all { usize::MAX } else { 1 }) {
            let mesh = cover::patch(p, &*self.water, compact, tile);
            let n = mesh.verts.len().min(self.capacity);
            debug_assert!(mesh.indices.iter().take(6).eq(&[0u32, 1, 2, 0, 2, 3]) || n == 0);
            if n > 0 {
                q.write_buffer(&self.vertices, (slot * self.capacity * VERTEX_BYTES) as u64, bytemuck::cast_slice(&mesh.verts[..n]));
            }
            let (mut low, mut high) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
            for v in &mesh.verts[..n] {
                low = low.min(v.pos.into());
                high = high.max(v.pos.into());
            }
            self.slots[slot] = Slot { tile: Some(tile), count: (n / 4 * 6) as u32, low, high };
        }
    }
}

/// Pipelines of the ground. Built with the surface shaders of a game that
/// has a landscape in any level.
pub struct Programs {
    solid: w::RenderPipeline,
    open: w::RenderPipeline,
    id: w::RenderPipeline,
    pub surface: w::RenderPipeline,
    /// Near and far sun view, each without and with holes.
    shadow: [[w::RenderPipeline; 2]; 2],
    cover: w::RenderPipeline,
}
impl Programs {
    pub fn new(d: &w::Device, m: &w::ShaderModule, formats: &[w::TextureFormat], writes: bool, forward: ForwardFeatures) -> Self {
        let scene = |fs: &str| raster(d, m, "land_scene", Some(fs), formats, true);
        Self {
            solid: scene(if writes { "land_solid" } else { "solid_depth" }),
            open: scene("land_coverage"),
            id: scene("land_id"),
            surface: forward_surface(d, m, "land_scene", "land_surface", formats, forward),
            shadow: ["land_near", "land_far"].map(|vs| [None, Some("land_cutout")].map(|fs| raster(d, m, vs, fs, &[], true))),
            cover: raster(d, m, "scenery", Some("land_cover"), formats, true),
        }
    }
}
/// Groups that read a light's own view of the ground.
pub struct Shade([w::BindGroup; 2]);
impl Shade {
    pub fn new(d: &w::Device, p: &Programs, land: &Land, u: &w::Buffer, far: usize) -> Self {
        Self(std::array::from_fn(|k| group(d, &p.shadow[far][k], &[buf(0, u), buf(54, &land.corners)])))
    }
    pub fn draw(&self, pass: &mut w::RenderPass<'_>, land: &Land, p: &Programs, far: usize, list: usize) {
        land.draw(pass, list, (&p.shadow[far][0], &self.0[0]), (&p.shadow[far][1], &self.0[1]));
    }
}
pub struct Bindings {
    solid: w::BindGroup,
    open: w::BindGroup,
    id: w::BindGroup,
    pub surface: [w::BindGroup; 2],
    pub shadow: [Shade; 2],
    cover: w::BindGroup,
}
/// What the coverage pass reads besides the ground itself.
pub struct Inputs<'a> {
    pub uniform: &'a w::Buffer,
    pub tile: &'a w::Sampler,
    /// The coverage pass writes a signal, so the solid ground has a fragment.
    pub writes: bool,
    /// Light clusters and the virtual layers' table, where tiles are asked for.
    pub feedback: Option<[&'a w::Buffer; 2]>,
}
impl Bindings {
    pub fn new(d: &w::Device, p: &Programs, land: &Land, i: &Inputs<'_>, surface: [w::BindGroup; 2], cover: impl FnOnce(&w::RenderPipeline) -> w::BindGroup) -> Self {
        let mut list = vec![buf(0, i.uniform), sample(9, i.tile), buf(54, &land.corners), tex(55, &land.maps)];
        if let Some([clusters, table]) = i.feedback {
            list.extend([buf(29, clusters), buf(42, table)]);
        }
        let bare = [buf(0, i.uniform), buf(54, &land.corners)];
        Self {
            solid: group(d, &p.solid, if i.writes { &list } else { &bare }),
            open: group(d, &p.open, &list),
            id: group(d, &p.id, &bare),
            surface,
            shadow: std::array::from_fn(|far| Shade::new(d, p, land, i.uniform, far)),
            cover: cover(&p.cover),
        }
    }
    /// Depth and signals of the ground, then of the plants on it. `instances`
    /// starts with a row that leaves positions as they are.
    pub fn draw_coverage(&self, pass: &mut w::RenderPass<'_>, land: &Land, p: &Programs, ids: bool, instances: &w::Buffer) {
        if ids {
            land.draw(pass, VIEW, (&p.id, &self.id), (&p.id, &self.id));
            return;
        }
        land.draw(pass, VIEW, (&p.solid, &self.solid), (&p.open, &self.open));
        if land.has_cover() {
            pass.set_pipeline(&p.cover);
            pass.set_bind_group(0, &self.cover, &[]);
            pass.set_vertex_buffer(1, instances.slice(..));
            land.draw_cover(pass);
        }
    }
    pub fn draw_surface(&self, pass: &mut w::RenderPass<'_>, land: &Land, p: &Programs, i: usize) {
        let one = (&p.surface, &self.surface[i]);
        land.draw(pass, VIEW, one, one);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn terrain(cells: u32) -> Terrain {
        let t: Terrain = serde_json::from_value(serde_json::json!({"form":"hills","relief":4.,"landscape":{
            "cells":cells,"spacing":1.,"bands":[{"relief":140.,"wavelength":330.,"ridges":true},{"relief":18.,"wavelength":41.}]}}))
        .unwrap();
        t.validate().unwrap();
        t
    }
    /// The vertex function of shaders/land.wgsl, in the shader's arithmetic.
    fn point(t: &Terrain, node: [u32; 4], x: u32, z: u32, rings: &Rings) -> Vec3 {
        let l = t.landscape.as_ref().unwrap();
        let corner = |x: u32, z: u32| {
            vec3(l.origin().x + x as f32 * l.spacing, world::landscape::unpack(l.word(t, x, z)), l.origin().y + z as f32 * l.spacing)
        };
        let own = (node[0] + (x << node[2]), node[1] + (z << node[2]));
        let next = (node[0] + ((x & 62) << node[2]), node[1] + ((z & 62) << node[2]));
        let a = corner(own.0, own.1);
        if own == next {
            return a;
        }
        let d = vec3(a.x - rings.center.x, a.z - rings.center.y, rings.height).length();
        let start = morph_start(l.spacing, rings.reach);
        let k = ((d / (rings.reach * (1u32 << node[2]) as f32) - start) / (0.998 - start)).clamp(0., 1.);
        a * (1. - k) + corner(next.0, next.1) * k
    }
    /// Every edge of the drawn surface has a second triangle, except at the
    /// border of the landscape. A T-joint, a gap or a step would leave one open.
    #[test]
    fn neighbouring_levels_share_every_edge() {
        let t = terrain(1024);
        let tree = Tree::new(&t);
        for (center, height, reach) in [
            (vec2(3.3, -7.9), 0., 144.),
            (vec2(-300.7, 211.1), 35., 144.),
            (vec2(511., 511.), 90., 105.),
            (vec2(77.7, 13.), 12., 230.),
        ] {
            let rings = Rings { center, height, reach };
            let mut picked = Picked::default();
            tree.pick(&rings, &|_, _| true, &mut picked);
            assert!(picked.solid.iter().map(|n| n[2]).max() > Some(1));
            let mut edges = HashMap::<([u32; 3], [u32; 3]), i32>::new();
            for &n in &picked.solid {
                let v = |x, z| point(&t, n, x, z, &rings).to_array().map(f32::to_bits);
                for z in 0..PATCH {
                    for x in 0..PATCH {
                        let q = [v(x, z), v(x + 1, z), v(x, z + 1), v(x + 1, z + 1)];
                        for tri in [[q[0], q[3], q[1]], [q[0], q[2], q[3]]] {
                            if tri[0] == tri[1] || tri[1] == tri[2] || tri[2] == tri[0] {
                                continue;
                            }
                            for k in 0..3 {
                                let (a, b) = (tri[k], tri[(k + 1) % 3]);
                                if a < b { *edges.entry((a, b)).or_default() += 1 } else { *edges.entry((b, a)).or_default() -= 1 }
                            }
                        }
                    }
                }
            }
            let border = 512f32;
            let open = edges
                .iter()
                .filter(|(_, n)| **n != 0)
                .filter(|((a, b), _)| {
                    let (a, b) = (a.map(f32::from_bits), b.map(f32::from_bits));
                    !([0, 2].iter().any(|&k| a[k].abs() == border && a[k] == b[k]))
                })
                .count();
            assert_eq!(open, 0, "{rings:?}");
        }
    }
    #[test]
    fn a_view_costs_about_the_same_everywhere() {
        let t = terrain(4096);
        let tree = Tree::new(&t);
        let count = |x: f32, z: f32, y: f32| {
            let mut out = Picked::default();
            tree.pick(&Rings { center: vec2(x, z), height: y, reach: 144. }, &|_, _| true, &mut out);
            out.solid.len()
        };
        let counts = [count(0., 0., 0.), count(-700., 420., 0.), count(1000., -900., 0.), count(330., 90., 5.)];
        let (low, high) = (counts.iter().min().unwrap(), counts.iter().max().unwrap());
        assert!(*high < 480 && *high as f32 / (*low as f32) < 1.35, "{counts:?}");
        assert!(count(0., 0., 900.) < *low, "height above the ground costs less");
    }
    /// A step of the camera moves no vertex by more than a small share of it.
    #[test]
    fn a_moving_camera_never_jumps() {
        let t = terrain(1024);
        let tree = Tree::new(&t);
        let surface = |rings: &Rings| {
            let mut picked = Picked::default();
            tree.pick(rings, &|_, _| true, &mut picked);
            // Heights of the drawn surface over a grid of points, by node.
            let mut out = HashMap::new();
            for &n in &picked.solid {
                for z in 0..PATCH {
                    for x in 0..PATCH {
                        for tri in [[(0, 0), (1, 1), (1, 0)], [(0, 0), (0, 1), (1, 1)]] {
                            let [a, b, c] = tri.map(|(i, j)| point(&t, n, x + i, z + j, rings));
                            let area = flat(b - a).perp_dot(flat(c - a));
                            if area.abs() < 1e-6 {
                                continue;
                            }
                            let lo = a.min(b).min(c);
                            let hi = a.max(b).max(c);
                            for gz in (lo.z / 7.).ceil() as i32..=(hi.z / 7.).floor() as i32 {
                                for gx in (lo.x / 7.).ceil() as i32..=(hi.x / 7.).floor() as i32 {
                                    let p = vec2(gx as f32, gz as f32) * 7.;
                                    let u = (p - flat(a)).perp_dot(flat(c - a)) / area;
                                    let v = flat(b - a).perp_dot(p - flat(a)) / area;
                                    if u >= 0. && v >= 0. && u + v <= 1. {
                                        out.insert((gx, gz), a.y + (b.y - a.y) * u + (c.y - a.y) * v);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            out
        };
        let mut last = surface(&Rings { center: vec2(-40., 11.), height: 2., reach: 144. });
        for step in 1..40 {
            let next = surface(&Rings { center: vec2(-40. + step as f32 * 0.25, 11.), height: 2., reach: 144. });
            let jump = next.iter().filter_map(|(k, y)| last.get(k).map(|o| (y - o).abs())).fold(0f32, f32::max);
            assert!(next.len() > 20000 && jump < 0.25, "step {step} moved the ground by {jump} m");
            last = next;
        }
    }
}
