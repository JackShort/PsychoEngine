//! Virtual material tiles. The cache, not the source, bounds memory.
//!
//! Each virtual layer keeps its 512 array as the resident low levels and
//! streams the finer levels as 128-texel tiles with 4-texel borders into one
//! physical cache: a two-layer array (colour, response) of fixed slots sized
//! from the profile's byte budget. A page table holds, for every tile of
//! every virtual level, the cache slot of the finest resident tile at or
//! above it, so a missing tile draws its nearest resident ancestor and a
//! layer with no tile at all draws its array.
//!
//! The coverage test writes the tile each pixel needs to an attachment. A
//! compute pass reads a rotating quarter of it into one bit per tile and the
//! bits come back through a three-deep ring of asynchronous readbacks, as the
//! clustered geometry's page requests do. The last four readbacks, one full
//! rotation, are merged before use. The renderer adds each wanted
//! tile's ancestors and the same tile of the layer's relief map, refreshes
//! residents, orders the missing coarse first and offers the pages that
//! hold them. Uploads take at most `BUDGET` bytes a
//! frame. A slot is reclaimed from the tile least recently wanted, never
//! from one the latest feedback asked for.
use art::material::{Layer, MAX_LAYERS, block::Format, tiled};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use wgpu as w;

/// Readbacks in flight.
const DEPTH: usize = 3;
/// Tile bytes uploaded per frame, the same allowance as a detail slice.
pub const BUDGET: usize = 2 * 1024 * 1024;
/// Cache slots along each side at most on a baseline 8192 WebGPU texture.
#[cfg(test)]
const MAX_SIDE: u32 = 8192 / tiled::SLOT;
/// Pages offered to the loader at once.
const OFFER: usize = 8;
/// Pixels between feedback samples along each axis.
pub const STRIDE: u32 = 2;
/// Prepared tiles held for upload at most.
const STAGED: usize = 96;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Entry {
    edge: u32,
    row: u32,
    bit: u32,
    levels: u32,
}

/// Tile key: slot, level, row, column. Feedback adds one to the slot.
pub fn key(slot: u32, level: u32, x: u32, y: u32) -> u32 {
    slot << 24 | level << 20 | y << 10 | x
}
fn unkey(k: u32) -> (u32, u32, u32, u32) {
    (k >> 24, (k >> 20) & 15, k & 1023, (k >> 10) & 1023)
}

#[derive(Default)]
struct Readback {
    busy: [bool; DEPTH],
    latest: Vec<u32>,
    frame: u64,
    samples: u64,
    skipped: u64,
    errors: u64,
}

#[derive(Default, Clone, Copy)]
struct Stats {
    uploads: u64,
    uploaded_bytes: u64,
    evictions: u64,
    misses: u64,
    requested: u32,
    missing: u32,
    full: u64,
    dropped: u64,
    pages: u64,
}

impl Entry {
    /// Page table columns: every level side by side.
    fn region(&self) -> u32 {
        let t0 = self.edge / tiled::TILE;
        2 * t0 - ((2 * t0) >> self.levels)
    }
}

/// Which tile sits in which cache slot, what the latest feedback wants and
/// the page table that follows from both. No GPU state, so tests drive it.
pub(crate) struct Residency {
    entries: [Option<Entry>; MAX_LAYERS],
    side: u32,
    width: u32,
    rows: u32,
    words: u32,
    resident: HashMap<u32, u32>,
    owner: Vec<u32>,
    used: Vec<u64>,
    free: Vec<u32>,
    mirror: Vec<u32>,
    dirty: [bool; MAX_LAYERS],
    /// Missing tiles of the latest feedback, coarse first.
    wanted: Vec<u32>,
    /// Every tile of the latest feedback with its ancestors.
    needed: HashSet<u32>,
    /// Per colour slot, its virtual relief map's slot. Feedback names only
    /// the colour map; the relief map wants the tile under it.
    companions: [Option<u32>; MAX_LAYERS],
    /// Per colour slot, its virtual secondary material layer slot (`layerMap`)
    /// when both layers stream virtual tiles, so the secondary layer stays
    /// resident beside the primary layer with zero extra bindings.
    second_companions: [Option<u32>; MAX_LAYERS],
    /// Per virtual slot, its relief height in metres, so the coverage test
    /// can also ask for the far end of the parallax shift.
    heights: [f32; MAX_LAYERS],
    frame: u64,
    stats: Stats,
}

impl Residency {
    pub fn new(layers: &[Layer], side: u32) -> Result<Self, String> {
        let mut entries = [None; MAX_LAYERS];
        let (mut rows, mut width, mut bit) = (0u32, 1u32, 0u32);
        if side > 0 {
            for layer in layers {
                let Some(edge) = layer.virtual_edge else { continue };
                tiled::check_edge(edge)?;
                if layer.slot as usize >= MAX_LAYERS {
                    return Err("virtual layer slot out of range".into());
                }
                let e = Entry { edge, row: rows, bit, levels: tiled::levels(edge) };
                rows += edge / tiled::TILE;
                width = width.max(e.region());
                bit += tiled::total_tiles(edge);
                entries[layer.slot as usize] = Some(e);
            }
        }
        let mut companions = [None; MAX_LAYERS];
        let mut second_companions = [None; MAX_LAYERS];
        let mut heights = [0f32; MAX_LAYERS];
        for layer in layers {
            if let Some(colour) = layer.virtual_edge
                && entries[layer.slot as usize].is_some()
            {
                if let Some(relief) = layer.relief
                    && let Some(e) = entries.get(relief as usize).copied().flatten()
                    && e.edge <= colour
                {
                    companions[layer.slot as usize] = Some(relief);
                }
                if let Some(second) = layer.layer
                    && let Some(e) = entries.get(second as usize).copied().flatten()
                    && e.edge <= colour
                {
                    second_companions[layer.slot as usize] = Some(second);
                }
                heights[layer.slot as usize] = layer.height.unwrap_or(0.).max(0.);
            }
        }
        Ok(Self {
            entries,
            side,
            width,
            rows,
            words: bit.div_ceil(32).max(1),
            resident: HashMap::new(),
            owner: vec![u32::MAX; (side * side) as usize],
            used: vec![0; (side * side) as usize],
            free: (0..side * side).rev().collect(),
            mirror: vec![0; (width * rows.max(1)) as usize],
            dirty: [false; MAX_LAYERS],
            wanted: vec![],
            needed: HashSet::new(),
            companions,
            second_companions,
            heights,
            frame: 0,
            stats: Stats::default(),
        })
    }
    /// The shader's `VirtualTable`: per slot its page table row, edge,
    /// first feedback bit and levels, then every slot's relief height.
    fn table(&self) -> Vec<u32> {
        let mut table = vec![0u32; MAX_LAYERS * 5];
        for (slot, e) in self.entries.iter().enumerate() {
            if let Some(e) = e {
                table[slot * 4..slot * 4 + 4].copy_from_slice(&[e.row, e.edge, e.bit, e.levels]);
            }
            table[MAX_LAYERS * 4 + slot] = self.heights[slot].to_bits();
        }
        table
    }
    pub fn active(&self) -> bool {
        self.rows > 0
    }

    /// Feedback bits to wanted tiles, ancestors included, residents refreshed.
    pub fn consume(&mut self, bits: &[u32]) {
        let mut needed = HashSet::new();
        for (slot, e) in self.entries.iter().enumerate() {
            let Some(e) = e else { continue };
            for level in 0..e.levels {
                let count = tiled::tiles(e.edge, level);
                let first = e.bit + tiled::level_offset(e.edge, level);
                for i in 0..count * count {
                    let b = first + i;
                    if bits.get((b >> 5) as usize).is_some_and(|w| w & (1 << (b & 31)) != 0) {
                        self.want(&mut needed, slot as u32, level, i % count, i / count);
                        for companion in [self.companions[slot], self.second_companions[slot]].into_iter().flatten() {
                            // Companion maps (relief and secondary layer) request the
                            // tile at the same texel footprint: shifted up when coarser.
                            let shift = (e.edge / self.entries[companion as usize].map_or(e.edge, |r| r.edge)).ilog2();
                            let up = shift.saturating_sub(level);
                            self.want(&mut needed, companion, level.saturating_sub(shift), (i % count) >> up, (i / count) >> up);
                        }
                    }
                }
            }
        }
        let mut missing = vec![];
        for &k in &needed {
            match self.resident.get(&k) {
                Some(&s) => self.used[s as usize] = self.frame,
                None => missing.push(k),
            }
        }
        // Coarse first: a coarse tile also stands in for every finer one.
        missing.sort_unstable_by_key(|&k| (std::cmp::Reverse((k >> 20) & 15), k));
        self.stats.requested = needed.len() as u32;
        self.stats.missing = missing.len() as u32;
        self.stats.misses += missing.len() as u64;
        self.wanted = missing;
        self.needed = needed;
    }

    /// Add tile (x, y) of `level` and every ancestor not already there.
    fn want(&self, needed: &mut HashSet<u32>, slot: u32, level: u32, mut x: u32, mut y: u32) {
        let Some(e) = self.entries[slot as usize] else { return };
        for l in level..e.levels {
            if !needed.insert(key(slot, l, x, y)) {
                break;
            }
            x /= 2;
            y /= 2;
        }
    }

    /// Pages to fetch, as slot, level, column, row and tile mask, most
    /// urgent first. `skip` leaves out tiles already on their way.
    pub fn requests(&self, skip: impl Fn(u32) -> bool) -> Vec<u32> {
        let mut out: Vec<[u32; 5]> = vec![];
        for &k in &self.wanted {
            if skip(k) {
                continue;
            }
            let (slot, level, x, y) = unkey(k);
            let Some(e) = self.entries[slot as usize] else { continue };
            let side = tiled::side(e.edge, level);
            let (px, py) = (x / side, y / side);
            let bit = 1 << ((y % side) * side + x % side);
            match out.iter().position(|p| p[..4] == [slot, level, px, py]) {
                Some(i) => out[i][4] |= bit,
                None if out.len() < OFFER => out.push([slot, level, px, py, bit]),
                None => {}
            }
        }
        out.concat()
    }

    /// A free slot, or the least recently wanted one no current tile needs.
    fn claim(&mut self) -> Option<u32> {
        if let Some(s) = self.free.pop() {
            return Some(s);
        }
        let mut best: Option<(u64, u32)> = None;
        for (s, &k) in self.owner.iter().enumerate() {
            if k == u32::MAX || self.needed.contains(&k) {
                continue;
            }
            let age = self.used[s];
            if best.is_none_or(|b| age < b.0) {
                best = Some((age, s as u32));
            }
        }
        let (_, s) = best?;
        let old = self.owner[s as usize];
        self.resident.remove(&old);
        self.dirty[(old >> 24) as usize] = true;
        self.stats.evictions += 1;
        Some(s)
    }
    /// Find a slot for tile `k`. A tile nobody wants now takes only a free
    /// slot. None when every slot holds a wanted tile.
    pub fn place(&mut self, k: u32) -> Option<u32> {
        if !self.needed.contains(&k) && self.free.is_empty() {
            self.stats.dropped += 1;
            return None;
        }
        let Some(s) = self.claim() else {
            self.stats.full += 1;
            return None;
        };
        self.owner[s as usize] = k;
        self.used[s as usize] = self.frame;
        self.resident.insert(k, s);
        self.dirty[(k >> 24) as usize] = true;
        self.wanted.retain(|w| *w != k);
        Some(s)
    }
    pub fn resident(&self, k: u32) -> bool {
        self.resident.contains_key(&k)
    }

    /// Layers whose page table changed, with the rebuilt rows.
    fn rebuild_dirty(&mut self) -> Vec<Entry> {
        let mut out = vec![];
        for slot in 0..MAX_LAYERS {
            if !std::mem::take(&mut self.dirty[slot]) {
                continue;
            }
            let Some(e) = self.entries[slot] else { continue };
            self.rebuild(slot as u32, e);
            out.push(e);
        }
        out
    }
    fn rebuild(&mut self, slot: u32, e: Entry) {
        let t0 = e.edge / tiled::TILE;
        for level in (0..e.levels).rev() {
            let count = t0 >> level;
            let column = 2 * t0 - ((2 * t0) >> level);
            let parent = 2 * t0 - ((2 * t0) >> (level + 1));
            for y in 0..count {
                for x in 0..count {
                    let value = match self.resident.get(&key(slot, level, x, y)) {
                        Some(&s) => 1 << 31 | level << 16 | (s / self.side) << 8 | s % self.side,
                        None if level + 1 < e.levels => self.mirror[((e.row + y / 2) * self.width + parent + x / 2) as usize],
                        None => 0,
                    };
                    self.mirror[((e.row + y) * self.width + column + x) as usize] = value;
                }
            }
        }
    }
    /// The page table entry a lookup of tile (x, y) on `level` finds.
    #[cfg(test)]
    pub fn lookup(&self, slot: u32, level: u32, x: u32, y: u32) -> u32 {
        let Some(e) = self.entries[slot as usize] else { return 0 };
        let t0 = e.edge / tiled::TILE;
        self.mirror[((e.row + y) * self.width + 2 * t0 - ((2 * t0) >> level) + x) as usize]
    }
}

pub(crate) struct Tiles {
    pub state: Residency,
    pub format: Format,
    /// Bytes the profile allows the cache. Zero turns virtual layers off.
    budget: usize,
    cache: Option<(w::Texture, w::TextureView)>,
    empty: w::TextureView,
    /// Binding 40: the page table's width, then its rows.
    pages: w::Buffer,
    pub table: w::Buffer,
    pub sampler: w::Sampler,
    bits: w::Buffer,
    step: w::Buffer,
    gather: Option<w::ComputePipeline>,
    ring: [w::Buffer; DEPTH],
    readback: Arc<Mutex<Readback>>,
    staged: Vec<(u32, Vec<u8>, Vec<u8>)>,
    seen: u64,
    /// The latest readbacks, one per phase of the rotating sample, so a
    /// tile seen by any pixel over the last full rotation stays wanted.
    history: std::collections::VecDeque<Vec<u32>>,
}

fn texture(d: &w::Device, label: &str, size: w::Extent3d, format: w::TextureFormat) -> w::Texture {
    d.create_texture(&w::TextureDescriptor {
        label: Some(label),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: w::TextureDimension::D2,
        format,
        usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::COPY_DST | w::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}
fn array_view(t: &w::Texture) -> w::TextureView {
    t.create_view(&w::TextureViewDescriptor { dimension: Some(w::TextureViewDimension::D2Array), ..Default::default() })
}

/// Cache slots along each side for a byte budget on a baseline 8192 texture.
#[cfg(test)]
pub fn side_for(budget: usize, format: Format) -> u32 {
    side_for_limit(budget, format, 8192)
}

/// Cache slots along each side for a byte budget, bounded by the active
/// device's `max_texture_dimension_2d` (e.g., 16384 on native Metal/Vulkan/DX12).
pub fn side_for_limit(budget: usize, format: Format, max_tex_2d: u32) -> u32 {
    let pair = 2 * tiled::tile_bytes(format);
    let max_side = (max_tex_2d.max(tiled::SLOT) / tiled::SLOT).max(1);
    ((budget / pair) as f64).sqrt().floor().min(max_side as f64) as u32
}

impl Tiles {
    /// `budget` is zero on profiles that keep the array path.
    pub fn new(d: &w::Device, layers: &[Layer], format: Format, budget: usize) -> Result<Self, String> {
        let side = if budget > 0 {
            side_for_limit(budget, format, d.limits().max_texture_dimension_2d)
        } else {
            0
        };
        let state = Residency::new(layers, side)?;
        let format_gpu = super::texture_format(format);
        let empty = array_view(&texture(d, "virtual tiles (none)", w::Extent3d { width: 4, height: 4, depth_or_array_layers: 2 }, format_gpu));
        let mut table = vec![0u32; 1 + (state.width * state.rows.max(1)) as usize];
        table[0] = state.width;
        let pages = crate::gpu::upload(d, "virtual page table", w::BufferUsages::STORAGE | w::BufferUsages::COPY_DST, &table);
        let usage = w::BufferUsages::STORAGE | w::BufferUsages::COPY_SRC | w::BufferUsages::COPY_DST;
        let active = state.active();
        let gather = active.then(|| {
            let module = d.create_shader_module(w::ShaderModuleDescriptor {
                label: Some("virtual tile feedback"),
                source: w::ShaderSource::Wgsl(include_str!("../shaders/virtual_gather.wgsl").into()),
            });
            crate::gpu::cs(d, &module, "gather")
        });
        let words = state.words as usize;
        Ok(Self {
            format,
            budget,
            cache: None,
            empty,
            pages,
            table: crate::gpu::upload(d, "virtual layers", w::BufferUsages::UNIFORM, &state.table()),
            sampler: d.create_sampler(&w::SamplerDescriptor {
                label: Some("virtual tiles"),
                mag_filter: w::FilterMode::Linear,
                min_filter: w::FilterMode::Linear,
                mipmap_filter: w::MipmapFilterMode::Linear,
                anisotropy_clamp: 8,
                ..Default::default()
            }),
            bits: crate::gpu::empty(d, "virtual tile requests", usage, words * 4),
            step: crate::gpu::empty(d, "virtual feedback step", w::BufferUsages::UNIFORM | w::BufferUsages::COPY_DST, 16),
            gather,
            ring: std::array::from_fn(|_| {
                crate::gpu::empty(d, "virtual request readback", w::BufferUsages::MAP_READ | w::BufferUsages::COPY_DST, if active { words * 4 } else { 4 })
            }),
            readback: Arc::default(),
            staged: vec![],
            seen: 0,
            history: Default::default(),
            state,
        })
    }
    /// Whether any layer streams tiles on this profile.
    pub fn active(&self) -> bool {
        self.state.active()
    }
    pub fn cache_bytes(&self) -> usize {
        let side = self.state.side;
        if self.cache.is_some() { (side * side) as usize * 2 * tiled::tile_bytes(self.format) } else { 0 }
    }
    /// Page table, feedback words and readbacks.
    pub fn table_bytes(&self) -> usize {
        if !self.active() {
            return 0;
        }
        (1 + self.state.width * self.state.rows) as usize * 4 + self.state.words as usize * 4 * (1 + DEPTH) + MAX_LAYERS * 20
    }
    /// The page table and the tile cache.
    pub fn views(&self) -> (&w::Buffer, &w::TextureView) {
        (&self.pages, self.cache.as_ref().map_or(&self.empty, |c| &c.1))
    }
    fn allocate(&mut self, d: &w::Device) -> bool {
        if self.cache.is_some() || self.state.side == 0 {
            return false;
        }
        let n = self.state.side * tiled::SLOT;
        let t = texture(d, "virtual tile cache", w::Extent3d { width: n, height: n, depth_or_array_layers: 2 }, super::texture_format(self.format));
        let v = array_view(&t);
        self.cache = Some((t, v));
        true
    }

    /// Record the feedback gather of one view. `feedback` is the coverage
    /// attachment of the view that just drew. Every view of a frame adds
    /// its requests to the same bits: the first clears them and the last
    /// starts their readback.
    pub fn encode(&self, d: &w::Device, q: &w::Queue, e: &mut w::CommandEncoder, feedback: &w::TextureView, size: [u32; 2], timer: Option<w::ComputePassTimestampWrites<'_>>, first: bool, last: bool) {
        let Some(gather) = &self.gather else { return };
        if first {
            q.write_buffer(&self.step, 0, bytemuck::cast_slice(&[self.state.frame as u32, STRIDE, self.state.words, 0]));
            e.clear_buffer(&self.bits, 0, None);
        }
        let group = crate::gpu::group(d, gather, &[
            crate::gpu::tex(0, feedback),
            crate::gpu::buf(1, &self.bits),
            crate::gpu::buf(2, &self.table),
            crate::gpu::buf(3, &self.step),
        ]);
        {
            let mut pass = e.begin_compute_pass(&w::ComputePassDescriptor { label: Some("virtual tile feedback"), timestamp_writes: timer });
            pass.set_pipeline(gather);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(size[0].div_ceil(8 * STRIDE), size[1].div_ceil(8 * STRIDE), 1);
        }
        if !last {
            return;
        }
        let mut s = self.readback.lock().unwrap();
        let Some(slot) = s.busy.iter().position(|b| !*b) else {
            s.skipped += 1;
            return;
        };
        s.busy[slot] = true;
        drop(s);
        let shared = self.readback.clone();
        let reader = self.ring[slot].clone();
        let frame = self.state.frame;
        e.copy_buffer_to_buffer(&self.bits, 0, &reader, 0, reader.size());
        e.map_buffer_on_submit(&self.ring[slot], w::MapMode::Read, .., move |ok| {
            let values = ok.is_ok().then(|| {
                let v = reader.slice(..).get_mapped_range().ok().map(|v| crate::refinement::words(&v));
                reader.unmap();
                v
            }).flatten();
            let mut s = shared.lock().unwrap();
            s.busy[slot] = false;
            match values {
                Some(v) => {
                    s.samples += 1;
                    if frame >= s.frame {
                        s.frame = frame;
                        s.latest = v;
                    }
                }
                None => s.errors += 1,
            }
        });
    }

    /// Once a frame: read the newest feedback, upload staged tiles and
    /// rewrite changed page tables. True when the cache was just allocated
    /// and bindings must follow.
    pub fn update(&mut self, d: &w::Device, q: &w::Queue) -> bool {
        self.state.frame += 1;
        if !self.active() {
            return false;
        }
        let latest = {
            let s = self.readback.lock().unwrap();
            (s.samples > 0 && s.frame + 1 > self.seen).then(|| (s.frame, s.latest.clone()))
        };
        if let Some((frame, bits)) = latest {
            self.seen = frame + 1;
            if self.history.len() == (STRIDE * STRIDE) as usize {
                self.history.pop_front();
            }
            self.history.push_back(bits);
            let mut union = vec![0u32; self.state.words as usize];
            for bits in &self.history {
                for (u, b) in union.iter_mut().zip(bits) {
                    *u |= b;
                }
            }
            self.state.consume(&union);
        }
        let rebind = !self.staged.is_empty() && self.allocate(d);
        self.upload(q);
        for e in self.state.rebuild_dirty() {
            let t0 = e.edge / tiled::TILE;
            let width = self.state.width;
            let start = (e.row * width) as usize;
            // Whole rows: the slot owns them, and the columns past its
            // region stay as the mirror holds them.
            q.write_buffer(&self.pages, 4 * (1 + start as u64), bytemuck::cast_slice(&self.state.mirror[start..start + (t0 * width) as usize]));
        }
        rebind
    }

    pub fn requests(&self) -> Vec<u32> {
        self.state.requests(|k| self.staged.iter().any(|t| t.0 == k))
    }

    /// Accept a prepared page for `slot`. Tiles wait for the frame's upload.
    pub fn receive(&mut self, slot: u32, packet: &[u8]) -> Result<usize, String> {
        let page = tiled::prepared(packet)?;
        let e = self.state.entries.get(slot as usize).copied().flatten().ok_or_else(|| format!("material {slot} has no virtual tiles"))?;
        if page.edge != e.edge {
            return Err(format!("virtual page edge {} does not match material {slot}", page.edge));
        }
        if page.format != self.format {
            return Err("virtual page was prepared for another texture format".into());
        }
        self.state.stats.pages += 1;
        let mut count = 0;
        for (x, y, color, response) in page.tiles() {
            let k = key(slot, page.level, x, y);
            if self.state.resident(k) || self.staged.iter().any(|t| t.0 == k) {
                continue;
            }
            if self.staged.len() >= STAGED {
                self.state.stats.dropped += 1;
                continue;
            }
            self.staged.push((k, color.to_vec(), response.to_vec()));
            count += 1;
        }
        // Coarse first, as requested.
        self.staged.sort_by_key(|t| std::cmp::Reverse((t.0 >> 20) & 15));
        Ok(count)
    }

    fn upload(&mut self, q: &w::Queue) {
        let Some((cache, _)) = &self.cache else { return };
        let cache = cache.clone();
        let per = 2 * tiled::tile_bytes(self.format);
        let row = if self.format.compressed() { tiled::SLOT / 4 * 16 } else { tiled::SLOT * 4 };
        let side = self.state.side;
        let mut spent = 0;
        let mut rest = vec![];
        for (k, color, response) in std::mem::take(&mut self.staged) {
            if spent + per > BUDGET || self.state.resident(k) {
                if !self.state.resident(k) {
                    rest.push((k, color, response));
                }
                continue;
            }
            let wanted = self.state.needed.contains(&k);
            let Some(s) = self.state.place(k) else {
                // Keep a wanted tile for the next frame. Drop the rest.
                if wanted && rest.len() < STAGED {
                    rest.push((k, color, response));
                }
                continue;
            };
            let (x, y) = (s % side, s / side);
            for (layer, data) in [color, response].iter().enumerate() {
                q.write_texture(
                    w::TexelCopyTextureInfo {
                        texture: &cache,
                        mip_level: 0,
                        origin: w::Origin3d { x: x * tiled::SLOT, y: y * tiled::SLOT, z: layer as u32 },
                        aspect: w::TextureAspect::All,
                    },
                    data,
                    w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: None },
                    w::Extent3d { width: tiled::SLOT, height: tiled::SLOT, depth_or_array_layers: 1 },
                );
            }
            self.state.stats.uploads += 1;
            self.state.stats.uploaded_bytes += per as u64;
            spent += per;
        }
        self.staged = rest;
    }

    pub fn report(&self) -> serde_json::Value {
        let s = self.readback.lock().unwrap();
        let st = &self.state;
        let layers: Vec<_> = st.entries.iter().enumerate().filter_map(|(slot, e)| {
            let e = (*e)?;
            let resident = st.resident.keys().filter(|k| (*k >> 24) as usize == slot).count();
            Some(serde_json::json!({"slot":slot,"edge":e.edge,"levels":e.levels,"tiles":tiled::total_tiles(e.edge),"resident":resident,"residentLevels":st.resident_levels(slot as u32)}))
        }).collect();
        serde_json::json!({
            "enabled":self.active(),"format":self.format.name(),"budgetBytes":self.budget,
            "cacheBytes":self.cache_bytes(),"tableBytes":self.table_bytes(),"allocated":self.cache.is_some(),
            "tile":tiled::TILE,"border":tiled::BORDER,"slots":st.side*st.side,
            "residentTiles":st.resident.len(),"requestedTiles":st.stats.requested,"missingTiles":st.stats.missing,
            "misses":st.stats.misses,"evictions":st.stats.evictions,"uploads":st.stats.uploads,
            "uploadedBytes":st.stats.uploaded_bytes,"pagesReceived":st.stats.pages,"staged":self.staged.len(),
            "dropped":st.stats.dropped,"cacheFull":st.stats.full,"uploadBudget":BUDGET,
            "feedbackFrame":s.frame,"feedbackSamples":s.samples,"feedbackSkipped":s.skipped,"feedbackErrors":s.errors,
            "stride":STRIDE,"layers":layers,
        })
    }
}

impl Residency {
    /// Which levels of `slot` hold a resident tile, finest first.
    pub fn resident_levels(&self, slot: u32) -> Vec<u32> {
        let mut levels: Vec<u32> = self.resident.keys().filter(|k| *k >> 24 == slot).map(|k| (k >> 20) & 15).collect();
        levels.sort_unstable();
        levels.dedup();
        levels
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_sizes_the_cache_and_never_exceeds_it() {
        for (format, budget) in [(Format::Bc7, 64 << 20), (Format::Rgba8, 64 << 20), (Format::Astc4x4, 16 << 20)] {
            let side = side_for(budget, format);
            assert!(side > 0);
            assert!((side * side) as usize * 2 * tiled::tile_bytes(format) <= budget);
            assert!(((side + 1) * (side + 1)) as usize * 2 * tiled::tile_bytes(format) > budget || side == MAX_SIDE);
        }
        assert_eq!(side_for(64 << 20, Format::Bc7), 42);
        assert_eq!(side_for(64 << 20, Format::Rgba8), 21);
        assert_eq!(side_for(0, Format::Bc7), 0);
        // Native 16K textures allow caches far beyond the baseline 8K 60x60 cap.
        assert_eq!(side_for_limit(512 << 20, Format::Bc7, 8192), 60);
        assert!(side_for_limit(512 << 20, Format::Bc7, 16384) > 100);
    }

    #[test]
    fn keys_round_trip() {
        let slot = MAX_LAYERS as u32 - 1;
        let k = key(slot, 2, 31, 17);
        assert_eq!(unkey(k), (slot, 2, 31, 17));
        assert_eq!((k + (1 << 24)) >> 24, slot + 1);
    }

    fn layer(slot: u32, edge: u32) -> Layer {
        Layer { slot, virtual_edge: Some(edge), ..Default::default() }
    }
    /// Feedback words with one bit per (slot, level, x, y).
    fn feedback(r: &Residency, tiles: &[(u32, u32, u32, u32)]) -> Vec<u32> {
        let mut words = vec![0u32; r.words as usize];
        for &(slot, level, x, y) in tiles {
            let e = r.entries[slot as usize].unwrap();
            let b = e.bit + tiled::level_offset(e.edge, level) + y * tiled::tiles(e.edge, level) + x;
            words[(b >> 5) as usize] |= 1 << (b & 31);
        }
        words
    }
    fn tick(r: &mut Residency, tiles: &[(u32, u32, u32, u32)]) {
        let bits = feedback(r, tiles);
        r.frame += 1;
        r.consume(&bits);
        r.rebuild_dirty();
    }

    #[test]
    #[allow(clippy::erasing_op)]
    fn feedback_wants_ancestors_coarse_first_and_offers_pages() {
        let mut r = Residency::new(&[layer(3, 4096), layer(9, 1024)], 4).unwrap();
        assert!(r.active());
        // Two neighbouring finest tiles of slot 3 share every ancestor.
        tick(&mut r, &[(3, 0, 10, 4), (3, 0, 11, 4)]);
        let levels: Vec<_> = r.wanted.iter().map(|k| unkey(*k).1).collect();
        assert_eq!(levels, [2, 1, 0, 0]);
        assert_eq!(unkey(r.wanted[0]), (3, 2, 2, 1));
        // Pages: level 2 page (0,0), level 1 page (1,0), level 0 page (2,1)
        // holding both finest tiles in one mask.
        let pages = r.requests(|_| false);
        assert_eq!(pages.chunks(5).collect::<Vec<_>>(), [
            &[3, 2, 0, 0, 1 << (1 * 4 + 2)][..],
            &[3, 1, 1, 0, 1 << (2 * 4 + 1)],
            &[3, 0, 2, 1, 1 << (0 * 4 + 2) | 1 << (0 * 4 + 3)],
        ]);
        assert!(r.requests(|k| unkey(k).1 == 2).len() == 10);
    }

    #[test]
    fn page_table_points_at_the_finest_resident_ancestor() {
        let mut r = Residency::new(&[layer(3, 4096)], 4).unwrap();
        tick(&mut r, &[(3, 0, 10, 4)]);
        // Nothing resident: every lookup falls to the array.
        assert_eq!(r.lookup(3, 0, 10, 4), 0);
        let coarse = r.place(key(3, 2, 2, 1)).unwrap();
        r.rebuild_dirty();
        let entry = r.lookup(3, 0, 10, 4);
        assert_eq!((entry >> 31, (entry >> 16) & 15, entry & 255, (entry >> 8) & 255), (1, 2, coarse % 4, coarse / 4));
        // A finer tile takes over its own footprint only.
        let fine = r.place(key(3, 0, 10, 4)).unwrap();
        r.rebuild_dirty();
        assert_eq!(r.lookup(3, 0, 10, 4) & 255 | (r.lookup(3, 0, 10, 4) >> 8 & 255) * 4, fine);
        assert_eq!((r.lookup(3, 0, 11, 4) >> 16) & 15, 2);
        assert_eq!((r.lookup(3, 1, 5, 2) >> 16) & 15, 2);
        // Tiles under another level-2 ancestor stay on the array.
        assert_eq!(r.lookup(3, 0, 0, 0), 0);
    }

    #[test]
    fn eviction_takes_the_least_recently_wanted_and_never_a_wanted_tile() {
        let mut r = Residency::new(&[layer(1, 1024)], 2).unwrap();
        // Four slots. Fill them with tiles the first view wanted.
        let first = [(1, 0, 0, 0), (1, 0, 1, 0), (1, 0, 0, 1), (1, 0, 1, 1)];
        tick(&mut r, &first);
        for &(s, l, x, y) in &first {
            assert!(r.place(key(s, l, x, y)).is_some());
        }
        // The camera moves on. Two new tiles; the cache must make room.
        tick(&mut r, &[(1, 0, 0, 0)]);
        tick(&mut r, &[(1, 0, 6, 6), (1, 0, 7, 7), (1, 0, 0, 0)]);
        assert!(r.place(key(1, 0, 6, 6)).is_some());
        assert!(r.place(key(1, 0, 7, 7)).is_some());
        assert_eq!(r.stats.evictions, 2);
        // The tile wanted every frame survived. The oldest went first, in
        // slot order among equals.
        assert!(r.resident(key(1, 0, 0, 0)) && r.resident(key(1, 0, 1, 1)));
        assert!(!r.resident(key(1, 0, 1, 0)) && !r.resident(key(1, 0, 0, 1)));
        assert_eq!(r.resident.len(), 4);
        // Every slot now holds a wanted tile: nothing more fits, and a tile
        // nobody wants takes no slot.
        tick(&mut r, &[(1, 0, 0, 0), (1, 0, 6, 6), (1, 0, 7, 7), (1, 0, 1, 1), (1, 0, 3, 3)]);
        assert!(r.place(key(1, 0, 3, 3)).is_none());
        assert_eq!(r.stats.full, 1);
        assert!(r.place(key(1, 0, 5, 1)).is_none());
        assert_eq!(r.resident.len(), 4);
        // An evicted tile's footprint falls back in the page table.
        r.rebuild_dirty();
        assert_eq!(r.lookup(1, 0, 1, 0), 0);
        assert_ne!(r.lookup(1, 0, 1, 1), 0);
    }

    #[test]
    fn a_relief_map_wants_the_tile_under_every_wanted_colour_tile() {
        let colour = |slot, edge, relief| Layer { relief: Some(relief), height: Some(0.01), ..layer(slot, edge) };
        // Same edge: the same tile, with its ancestors.
        let mut r = Residency::new(&[colour(0, 2048, 1), layer(1, 2048)], 8).unwrap();
        tick(&mut r, &[(0, 0, 3, 2)]);
        for k in [key(1, 0, 3, 2), key(1, 1, 1, 1), key(0, 0, 3, 2), key(0, 1, 1, 1)] {
            assert!(r.needed.contains(&k), "{:?}", unkey(k));
        }
        assert_eq!(r.needed.len(), 4);
        // A pending relief page is offered beside the colour page.
        let offered: Vec<_> = r.requests(|_| false).chunks(5).map(|p| p[0]).collect();
        assert!(offered.contains(&0) && offered.contains(&1));
        // The height reaches the shader's table after the layer rows.
        let table = r.table();
        assert_eq!(f32::from_bits(table[MAX_LAYERS * 4]), 0.01);
        assert_eq!(table[MAX_LAYERS * 4 + 1], 0);
        // A smaller relief map: the tile at the same texel size.
        let mut r = Residency::new(&[colour(0, 2048, 1), layer(1, 1024)], 8).unwrap();
        tick(&mut r, &[(0, 0, 3, 2), (0, 1, 6, 5)]);
        assert!(r.needed.contains(&key(1, 0, 1, 1)) && r.needed.contains(&key(1, 0, 6, 5)));
        assert_eq!(r.needed.iter().filter(|k| *k >> 24 == 1).count(), 2);
        // A relief map larger than its colour map, or none streaming, is no companion.
        let r = Residency::new(&[colour(0, 1024, 1), layer(1, 2048)], 8).unwrap();
        assert_eq!(r.companions[0], None);
        let r = Residency::new(&[colour(0, 1024, 1), Layer { slot: 1, ..Default::default() }], 8).unwrap();
        assert_eq!(r.companions[0], None);
    }

    #[test]
    fn a_virtual_secondary_layer_streams_tiles_alongside_its_primary_and_relief() {
        let primary = Layer {
            relief: Some(1),
            layer: Some(2),
            height: Some(0.015),
            ..layer(0, 4096)
        };
        let mut r = Residency::new(&[primary, layer(1, 2048), layer(2, 4096)], 16).unwrap();
        tick(&mut r, &[(0, 0, 5, 3)]);
        // Primary (4K), relief (2K shifted by 1), and secondary layer (4K) all become wanted with ancestors.
        assert!(r.needed.contains(&key(0, 0, 5, 3)));
        assert!(r.needed.contains(&key(1, 0, 2, 1)));
        assert!(r.needed.contains(&key(2, 0, 5, 3)));
        assert!(r.needed.contains(&key(2, 1, 2, 1)));
        assert!(r.needed.contains(&key(2, 2, 1, 0)));
        let offered: Vec<_> = r.requests(|_| false).chunks(5).map(|p| p[0]).collect();
        assert!(offered.contains(&0) && offered.contains(&1) && offered.contains(&2));
    }

    #[test]
    fn profiles_without_a_budget_stream_nothing() {
        let r = Residency::new(&[layer(3, 4096)], 0).unwrap();
        assert!(!r.active());
        assert!(r.requests(|_| false).is_empty());
        assert!(Residency::new(&[layer(3, 600)], 4).is_err());
    }
}
