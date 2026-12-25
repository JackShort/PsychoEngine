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
use crate::visual::Fold;
use std::hash::BuildHasherDefault;
use std::sync::{Arc, Mutex};
use wgpu as w;

/// By the keys of tiles. Every picture asks for thousands of them.
type HashMap<K, V> = std::collections::HashMap<K, V, BuildHasherDefault<Fold>>;
type HashSet<K> = std::collections::HashSet<K, BuildHasherDefault<Fold>>;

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
/// Share of the cache a layer may refill to when it sharpens again, and the
/// feedback readbacks to wait first. Between the two shares nothing changes,
/// so no layer flickers between two levels.
const ROOM: f32 = 0.85;
const CALM: u32 = 60;
/// Prepared tiles held for upload at most.
const STAGED: usize = 96;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Entry {
    edge: u32,
    row: u32,
    bit: u32,
    levels: u32,
}

/// Tile key: 12-bit slot (`0..4096`), 4-bit level (`0..15`), 8-bit row (`0..255`),
/// 8-bit column (`0..255`). Supports `MAX_LAYERS = 2016` and up to 32K virtual
/// textures (`8192 / 128 = 64` tiles per axis). Feedback adds one to the slot.
pub fn key(slot: u32, level: u32, x: u32, y: u32) -> u32 {
    slot << 20 | level << 16 | y << 8 | x
}
fn unkey(k: u32) -> (u32, u32, u32, u32) {
    (k >> 20, (k >> 16) & 15, k & 255, (k >> 8) & 255)
}
fn key_slot(k: u32) -> u32 {
    k >> 20
}
fn key_level(k: u32) -> u32 {
    (k >> 16) & 15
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
    entries: Vec<Option<Entry>>,
    side: u32,
    width: u32,
    rows: u32,
    words: u32,
    resident: HashMap<u32, u32>,
    owner: Vec<u32>,
    used: Vec<u64>,
    free: Vec<u32>,
    mirror: Vec<u32>,
    dirty: Vec<bool>,
    /// Missing tiles of the latest feedback, coarse first.
    wanted: Vec<u32>,
    /// Every tile of the latest feedback with its ancestors.
    needed: HashSet<u32>,
    /// Per colour slot, its virtual relief map's slot. Feedback names only
    /// the colour map; the relief map wants the tile under it.
    companions: Vec<Option<u32>>,
    /// Per colour slot, its virtual secondary material layer slot (`layerMap`)
    /// when both layers stream virtual tiles, so the secondary layer stays
    /// resident beside the primary layer with zero extra bindings.
    second_companions: Vec<Option<u32>>,
    /// Per virtual slot, its relief height in metres, so the coverage test
    /// can also ask for the far end of the parallax shift.
    heights: Vec<f32>,
    /// Per virtual slot, whether the material is alpha-blended (`ALPHA && !CUTOUT`),
    /// which draws in the transparent pass without writing to opaque feedback.
    blended: Vec<bool>,
    /// Per colour slot, how many levels coarser than the screen asks it
    /// draws, because the cache cannot hold what every layer asks for.
    bias: Vec<u8>,
    /// Readbacks since the cache was last too small.
    calm: u32,
    /// Layers of the latest feedback that draw with a bias.
    blurred: usize,
    /// Films only: the tiles the page table may show. Everything else in the
    /// cache stays hidden, so a picture depends on its own exposure alone.
    shown: Option<HashSet<u32>>,
    frame: u64,
    stats: Stats,
}

impl Residency {
    pub fn new(layers: &[Layer], side: u32) -> Result<Self, String> {
        let mut entries = vec![None; MAX_LAYERS];
        let mut blended = vec![false; MAX_LAYERS];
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
                blended[layer.slot as usize] =
                    layer.flags & art::material::ALPHA != 0 && layer.flags & art::material::CUTOUT == 0;
            }
        }
        let mut companions = vec![None; MAX_LAYERS];
        let mut second_companions = vec![None; MAX_LAYERS];
        let mut heights = vec![0f32; MAX_LAYERS];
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
            resident: HashMap::default(),
            owner: vec![u32::MAX; (side * side) as usize],
            used: vec![0; (side * side) as usize],
            free: (0..side * side).rev().collect(),
            mirror: vec![0; (width * rows.max(1)) as usize],
            dirty: vec![false; MAX_LAYERS],
            wanted: vec![],
            needed: HashSet::default(),
            companions,
            second_companions,
            heights,
            blended,
            bias: vec![0; MAX_LAYERS],
            calm: 0,
            blurred: 0,
            shown: None,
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

    /// Convert per-layer screen-coverage scores (`0.0..=1.0`) for visible
    /// translucent/blended virtual surfaces into feedback bits so 1K..8K
    /// alpha-blended virtual layers promote beyond the 512 base fallback
    /// without writing into the opaque visibility feedback attachment.
    pub fn translucent_bits(&self, scores: &[f32], blended_only: bool) -> (Vec<u32>, bool) {
        let mut bits = vec![0u32; self.words as usize];
        let mut any = false;
        if !self.active() {
            return (bits, false);
        }
        for (slot, entry) in self.entries.iter().enumerate() {
            let Some(e) = entry else { continue };
            if blended_only && !self.blended[slot] {
                continue;
            }
            let score = scores.get(slot).copied().unwrap_or(0.0);
            if !score.is_finite() || score <= 0.0 {
                continue;
            }
            let target_edge = (score.sqrt() * 8192.0).clamp(1024.0, e.edge as f32);
            let level = ((e.edge as f32 / target_edge).log2().round().max(0.0) as u32)
                .min(e.levels.saturating_sub(1));
            let count = tiled::tiles(e.edge, level);
            let first = e.bit + tiled::level_offset(e.edge, level);
            for i in 0..count * count {
                let b = first + i;
                if let Some(word) = bits.get_mut((b >> 5) as usize) {
                    *word |= 1u32 << (b & 31);
                }
            }
            any = true;
        }
        (bits, any)
    }

    /// Feedback bits to wanted tiles, ancestors included, residents refreshed.
    pub fn consume(&mut self, bits: &[u32]) {
        let mut seen: Vec<(usize, Vec<[u32; 3]>)> = vec![];
        for (slot, e) in self.entries.iter().enumerate() {
            let Some(e) = e else { continue };
            let mut tiles = vec![];
            for level in 0..e.levels {
                let count = tiled::tiles(e.edge, level);
                let first = e.bit + tiled::level_offset(e.edge, level);
                for i in 0..count * count {
                    let b = first + i;
                    if bits.get((b >> 5) as usize).is_some_and(|w| w & (1 << (b & 31)) != 0) {
                        tiles.push([level, i % count, i / count]);
                    }
                }
            }
            if !tiles.is_empty() {
                seen.push((slot, tiles));
            }
        }
        if self.shown.is_some() {
            self.bias.fill(0);
            self.calm = 0;
        }
        let needed = self.fit(&seen);
        self.blurred = seen.iter().filter(|s| self.bias[s.0] > 0).count();
        let mut missing = vec![];
        for &k in &needed {
            match self.resident.get(&k) {
                Some(&s) => self.used[s as usize] = self.frame,
                None => missing.push(k),
            }
        }
        // Coarse first: a coarse tile also stands in for every finer one.
        missing.sort_unstable_by_key(|&k| (std::cmp::Reverse(key_level(k)), k));
        self.stats.requested = needed.len() as u32;
        self.stats.missing = missing.len() as u32;
        self.stats.misses += missing.len() as u64;
        self.wanted = missing;
        self.needed = needed;
    }

    /// The tiles one layer's feedback asks for at its bias, with those of its
    /// relief map and second layer and all their ancestors.
    fn family(&self, slot: usize, tiles: &[[u32; 3]]) -> HashSet<u32> {
        let mut out = HashSet::default();
        let Some(e) = self.entries[slot] else { return out };
        let bias = u32::from(self.bias[slot]);
        for &[level, x, y] in tiles {
            self.want(&mut out, slot as u32, level + bias, x >> bias, y >> bias);
            for companion in [self.companions[slot], self.second_companions[slot]].into_iter().flatten() {
                // Companion maps (relief and secondary layer) request the
                // tile at the same texel footprint: shifted up when coarser.
                let shift = (e.edge / self.entries[companion as usize].map_or(e.edge, |r| r.edge)).ilog2();
                let up = shift.saturating_sub(level) + bias;
                self.want(&mut out, companion, level.saturating_sub(shift) + bias, x >> up, y >> up);
            }
        }
        out
    }
    /// Every needed tile, after making as many layers coarser as it takes to
    /// fit the cache. Each layer gives up one level before any gives up two,
    /// starting with the one that covers least of the screen. Each level
    /// given up frees about three quarters of a layer's tiles.
    fn fit(&mut self, seen: &[(usize, Vec<[u32; 3]>)]) -> HashSet<u32> {
        let capacity = self.owner.len();
        let mut families: Vec<_> = seen.iter().map(|(slot, tiles)| self.family(*slot, tiles)).collect();
        // Layers can share a relief map, so count each tile's users.
        let mut users: HashMap<u32, u32> = HashMap::default();
        for k in families.iter().flatten() {
            *users.entry(*k).or_default() += 1;
        }
        let swap = |users: &mut HashMap<u32, u32>, old: &HashSet<u32>, new: &HashSet<u32>| {
            for k in new {
                *users.entry(*k).or_default() += 1;
            }
            for k in old {
                if let Some(n) = users.get_mut(k) {
                    *n -= 1;
                    if *n == 0 {
                        users.remove(k);
                    }
                }
            }
        };
        self.calm += 1;
        while users.len() > capacity {
            let next = (0..seen.len())
                .filter(|&i| u32::from(self.bias[seen[i].0]) < self.entries[seen[i].0].map_or(0, |e| e.levels))
                .min_by_key(|&i| (self.bias[seen[i].0], seen[i].1.len(), seen[i].0));
            let Some(i) = next else { break };
            self.bias[seen[i].0] += 1;
            self.calm = 0;
            let new = self.family(seen[i].0, &seen[i].1);
            swap(&mut users, &families[i], &new);
            families[i] = new;
        }
        if self.calm >= CALM && self.bias.iter().any(|b| *b > 0) {
            self.calm = 0;
            // A layer that is off screen asks for nothing now. When it
            // returns it takes its turn like the others.
            let on = seen.iter().map(|s| s.0).collect::<HashSet<_>>();
            for slot in 0..MAX_LAYERS {
                if !on.contains(&slot) {
                    self.bias[slot] = 0;
                }
            }
            // Sharpen in the opposite order, and only with room to spare.
            let next = (0..seen.len()).filter(|&i| self.bias[seen[i].0] > 0)
                .max_by_key(|&i| (self.bias[seen[i].0], seen[i].1.len(), std::cmp::Reverse(seen[i].0)));
            if let Some(i) = next {
                self.bias[seen[i].0] -= 1;
                let new = self.family(seen[i].0, &seen[i].1);
                swap(&mut users, &families[i], &new);
                if users.len() as f32 > capacity as f32 * ROOM {
                    self.bias[seen[i].0] += 1;
                    swap(&mut users, &new, &families[i]);
                }
            }
        }
        users.into_keys().collect()
    }

    /// Move to a cache of another size, keeping what the camera needs and
    /// then what it needed last. Returns each kept tile's old and new slot.
    fn resize(&mut self, side: u32) -> Vec<(u32, u32)> {
        let mut kept: Vec<(u32, u32)> = self.resident.iter().map(|(k, s)| (*k, *s)).collect();
        kept.sort_unstable_by_key(|(k, s)| (!self.needed.contains(k), std::cmp::Reverse(self.used[*s as usize]), *k));
        let count = (side * side) as usize;
        self.stats.evictions += kept.len().saturating_sub(count) as u64;
        kept.truncate(count);
        let used: Vec<u64> = kept.iter().map(|(_, s)| self.used[*s as usize]).collect();
        self.side = side;
        self.owner = vec![u32::MAX; count];
        self.used = vec![0; count];
        self.free = (kept.len() as u32..side * side).rev().collect();
        self.resident.clear();
        self.calm = 0;
        for (new, ((k, _), age)) in kept.iter().zip(used).enumerate() {
            self.owner[new] = *k;
            self.used[new] = age;
            self.resident.insert(*k, new as u32);
        }
        self.dirty = self.entries.iter().map(Option::is_some).collect();
        kept.iter().enumerate().map(|(new, (_, old))| (*old, new as u32)).collect()
    }

    /// Start an offline exposure: hide every tile and want none.
    fn open(&mut self) {
        self.shown = Some(HashSet::default());
        self.needed.clear();
        self.wanted.clear();
        self.blurred = 0;
        self.dirty = self.entries.iter().map(Option::is_some).collect();
    }
    /// Show the tiles the exposure wants, in slots that follow from the set
    /// alone, because a slot's place can round a filtered read differently.
    /// Returns the old and new slot of each tile that moved.
    fn show(&mut self) -> Vec<(u32, u32)> {
        let before = self.resident.clone();
        let mut order: Vec<u32> = self.needed.iter().filter(|k| self.resident(**k)).copied().collect();
        order.sort_unstable();
        for (to, k) in order.into_iter().enumerate() {
            let from = self.resident[&k] as usize;
            if from == to {
                continue;
            }
            self.owner.swap(from, to);
            self.used.swap(from, to);
            self.resident.insert(k, to as u32);
            match self.owner[from] {
                u32::MAX => {
                    if let Some(s) = self.free.iter_mut().find(|s| **s == to as u32) {
                        *s = from as u32;
                    }
                }
                other => {
                    self.resident.insert(other, from as u32);
                }
            }
        }
        self.shown = Some(self.needed.clone());
        self.dirty = self.entries.iter().map(Option::is_some).collect();
        let mut moves: Vec<_> = self.resident.iter().map(|(k, s)| (before[k], *s)).filter(|(a, b)| a != b).collect();
        moves.sort_unstable();
        moves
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
        self.dirty[key_slot(old) as usize] = true;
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
        self.dirty[key_slot(k) as usize] = true;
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
                    let k = key(slot, level, x, y);
                    let shown = self.shown.as_ref().is_none_or(|s| s.contains(&k));
                    let value = match self.resident.get(&k).filter(|_| shown) {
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
    /// Where a film's tiles wait while they trade slots.
    spare: Option<w::Texture>,
    empty: w::TextureView,
    /// Binding 40: the page table's width, then its rows.
    pages: w::Buffer,
    pub table: w::Buffer,
    pub sampler: w::Sampler,
    bits: w::Buffer,
    step: w::Buffer,
    ring: [w::Buffer; DEPTH],
    readback: Arc<Mutex<Readback>>,
    staged: Vec<(u32, Vec<u8>, Vec<u8>)>,
    seen: u64,
    /// The latest readbacks, one per phase of the rotating sample, so a
    /// tile seen by any pixel over the last full rotation stays wanted.
    history: std::collections::VecDeque<Vec<u32>>,
    /// CPU-computed virtual tile feedback bits for visible translucent /
    /// alpha-blended surfaces, merged with GPU readback history.
    translucent_bits: Vec<u32>,
    translucent_active: bool,
    translucent_dirty: bool,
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
fn copy_slot(e: &mut w::CommandEncoder, from: (&w::Texture, u32, u32), to: (&w::Texture, u32, u32)) {
    let place = |(texture, s, side)| w::TexelCopyTextureInfo {
        texture,
        mip_level: 0,
        origin: w::Origin3d { x: s % side * tiled::SLOT, y: s / side * tiled::SLOT, z: 0 },
        aspect: w::TextureAspect::All,
    };
    e.copy_texture_to_texture(place(from), place(to), w::Extent3d { width: tiled::SLOT, height: tiled::SLOT, depth_or_array_layers: 2 });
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

/// The pass that `Tiles::encode` records.
pub(crate) fn gather(d: &w::Device) -> w::ComputePipeline {
    let module = crate::gpu::module(d, "virtual tile feedback", world::wgsl!("../shaders/virtual_gather.wgsl").into());
    crate::gpu::cs(d, &module, "gather")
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
        let words = state.words as usize;
        Ok(Self {
            format,
            budget,
            cache: None,
            spare: None,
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
            ring: std::array::from_fn(|_| {
                crate::gpu::empty(d, "virtual request readback", w::BufferUsages::MAP_READ | w::BufferUsages::COPY_DST, if active { words * 4 } else { 4 })
            }),
            readback: Arc::default(),
            staged: vec![],
            seen: 0,
            history: Default::default(),
            translucent_bits: vec![0u32; words],
            translucent_active: false,
            translucent_dirty: false,
            state,
        })
    }
    /// The same cache without its tiles, their use or their feedback.
    pub fn afresh(&self, d: &w::Device, layers: &[Layer]) -> Result<Self, String> {
        Self::new(d, layers, self.format, self.budget)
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
    /// Layers on screen drawn coarser than they ask for.
    pub fn below(&self) -> usize {
        self.state.blurred
    }
    pub fn evictions(&self) -> u64 {
        self.state.stats.evictions
    }
    /// Give the cache another budget, keeping the tiles that still fit. True
    /// when the bindings must follow. A cache never shrinks below one slot.
    pub fn resize(&mut self, d: &w::Device, q: &w::Queue, budget: usize) -> bool {
        if !self.active() {
            return false;
        }
        let side = side_for_limit(budget, self.format, d.limits().max_texture_dimension_2d).max(1);
        self.budget = budget;
        if side == self.state.side {
            return false;
        }
        self.spare = None;
        let (old_side, old) = (self.state.side, self.cache.take());
        let moves = self.state.resize(side);
        let Some((old, _)) = old else { return false };
        self.allocate(d);
        let new = &self.cache.as_ref().unwrap().0;
        let mut e = d.create_command_encoder(&w::CommandEncoderDescriptor { label: Some("virtual tile cache resize") });
        for (from, to) in moves {
            copy_slot(&mut e, (&old, from, old_side), (new, to, side));
        }
        q.submit(Some(e.finish()));
        true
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

    /// Start a film exposure, whose pictures show the tiles it asks for and no
    /// others. Requests of earlier draws are dropped.
    pub fn open(&mut self) {
        self.state.open();
        self.seek();
    }
    /// Forget what the views before a jump of the camera asked for.
    pub fn seek(&mut self) {
        self.history.clear();
        self.translucent_bits.fill(0);
        self.translucent_active = false;
        self.translucent_dirty = false;
        self.seen = self.state.frame + 1;
    }
    /// Whether every tile that the views since `seek` asked for is here.
    pub fn found(&self) -> bool {
        !self.history.is_empty() && self.staged.is_empty() && self.requests().is_empty()
    }
    /// Show the tiles the exposure asked for, once they are all here.
    pub fn show(&mut self, d: &w::Device, q: &w::Queue) {
        let moves = self.state.show();
        if let Some((cache, _)) = self.cache.as_ref().filter(|_| !moves.is_empty()) {
            let spare = self.spare.get_or_insert_with(|| texture(d, "virtual tile moves", cache.size(), cache.format()));
            let side = self.state.side;
            let mut e = d.create_command_encoder(&w::CommandEncoderDescriptor { label: Some("virtual tile moves") });
            for &(from, to) in &moves {
                copy_slot(&mut e, (cache, from, side), (spare, to, side));
            }
            for &(_, to) in &moves {
                copy_slot(&mut e, (spare, to, side), (cache, to, side));
            }
            q.submit(Some(e.finish()));
        }
        self.write_pages(q);
    }

    /// Record the feedback gather of one view. `feedback` is the coverage
    /// attachment of the view that just drew. Every view of a frame adds
    /// its requests to the same bits: the first clears them and the last
    /// starts their readback. It reads one pixel in each `stride` by `stride`
    /// block: `STRIDE` when live, every pixel in a film.
    #[allow(clippy::too_many_arguments)]
    pub fn encode(&self, d: &w::Device, q: &w::Queue, e: &mut w::CommandEncoder, gather: &w::ComputePipeline, feedback: &w::TextureView, size: [u32; 2], stride: u32, timer: Option<w::ComputePassTimestampWrites<'_>>, first: bool, last: bool) {
        if !self.active() {
            return;
        }
        if first {
            q.write_buffer(&self.step, 0, bytemuck::cast_slice(&[self.state.frame as u32, stride, self.state.words, 0]));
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
            pass.dispatch_workgroups(size[0].div_ceil(8 * stride), size[1].div_ceil(8 * stride), 1);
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

    fn merged_bits(&self) -> Vec<u32> {
        let mut union = self.translucent_bits.clone();
        union.resize(self.state.words as usize, 0);
        for bits in &self.history {
            for (u, b) in union.iter_mut().zip(bits) {
                *u |= b;
            }
        }
        union
    }

    fn apply_translucent_demand(&mut self, scores: &[f32], blended_only: bool) {
        if !self.active() {
            return;
        }
        let (bits, any) = self.state.translucent_bits(scores, blended_only);
        if bits != self.translucent_bits || any != self.translucent_active {
            self.translucent_bits = bits;
            self.translucent_active = any;
            self.translucent_dirty = true;
        }
        // When no GPU feedback history exists (e.g., feedback off or pure
        // translucent scene), consume immediately so `requests()` stays fresh.
        if self.history.is_empty() && (self.translucent_dirty || (self.translucent_active && self.state.needed.is_empty())) {
            let union = self.merged_bits();
            self.state.consume(&union);
            self.translucent_dirty = false;
        }
    }

    /// Feed CPU screen-coverage demand from visible translucent/transparent
    /// surfaces so virtual 1K..8K alpha-blended layers stream sharp tiles.
    pub(crate) fn note_translucent_demand(&mut self, scores: &[f32]) {
        self.apply_translucent_demand(scores, false);
    }

    /// Feed all-layer demand scores, promoting only alpha-blended (`ALPHA && !CUTOUT`)
    /// virtual layers.
    pub(crate) fn note_blended_demand(&mut self, scores: &[f32]) {
        self.apply_translucent_demand(scores, true);
    }

    /// True when any visible translucent/blended virtual layer has CPU tile demand.
    pub(crate) fn has_translucent_demand(&self) -> bool {
        self.active() && self.translucent_active
    }

    /// Merge translucent CPU demand with GPU feedback and return deduplicated
    /// virtual page requests.
    pub(crate) fn requests_with_translucent(&mut self, scores: &[f32]) -> Vec<u32> {
        self.note_translucent_demand(scores);
        if self.translucent_dirty {
            let union = self.merged_bits();
            self.state.consume(&union);
            self.translucent_dirty = false;
        }
        self.requests()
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
            if self.state.shown.is_some() {
                self.history.clear();
            } else if self.history.len() == (STRIDE * STRIDE) as usize {
                self.history.pop_front();
            }
            self.history.push_back(bits);
            let union = self.merged_bits();
            self.state.consume(&union);
            self.translucent_dirty = false;
        } else if self.translucent_dirty {
            let union = self.merged_bits();
            self.state.consume(&union);
            self.translucent_dirty = false;
        }
        let rebind = !self.staged.is_empty() && self.allocate(d);
        self.upload(q);
        self.write_pages(q);
        rebind
    }
    fn write_pages(&mut self, q: &w::Queue) {
        for e in self.state.rebuild_dirty() {
            let t0 = e.edge / tiled::TILE;
            let width = self.state.width;
            let start = (e.row * width) as usize;
            // Whole rows: the slot owns them, and the columns past its
            // region stay as the mirror holds them.
            q.write_buffer(&self.pages, 4 * (1 + start as u64), bytemuck::cast_slice(&self.state.mirror[start..start + (t0 * width) as usize]));
        }
    }

    pub fn requests(&self) -> Vec<u32> {
        self.state.requests(|k| self.staged.iter().any(|t| t.0 == k))
    }

    /// Whether the next upload has room for more than the tiles that wait.
    pub fn room(&self) -> bool {
        self.staged.len() * 2 * tiled::tile_bytes(self.format) < BUDGET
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
        self.staged.sort_by_key(|t| std::cmp::Reverse(key_level(t.0)));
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
            let resident = st.resident.keys().filter(|k| key_slot(**k) as usize == slot).count();
            Some(serde_json::json!({"slot":slot,"edge":e.edge,"levels":e.levels,"tiles":tiled::total_tiles(e.edge),"bias":st.bias[slot],"resident":resident,"residentLevels":st.resident_levels(slot as u32)}))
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
            "stride":STRIDE,"layers":layers,"blurredLayers":st.blurred,
        })
    }
}

impl Residency {
    /// Which levels of `slot` hold a resident tile, finest first.
    pub fn resident_levels(&self, slot: u32) -> Vec<u32> {
        let mut levels: Vec<u32> = self.resident.keys().filter(|k| key_slot(**k) == slot).map(|k| key_level(*k)).collect();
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
        let k = key(slot, 3, 63, 47);
        assert_eq!(unkey(k), (slot, 3, 63, 47));
        assert_eq!((k + (1 << 20)) >> 20, slot + 1);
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

    /// Load what is wanted and show it, as a film does before an exposure.
    fn expose(r: &mut Residency, tiles: &[(u32, u32, u32, u32)]) -> Vec<u32> {
        r.open();
        tick(r, tiles);
        for k in r.wanted.clone() {
            r.place(k).unwrap();
        }
        r.show();
        r.rebuild_dirty();
        r.mirror.clone()
    }

    #[test]
    fn a_film_exposure_shows_its_own_tiles_whatever_the_cache_held() {
        let layers = [layer(3, 4096), layer(9, 1024)];
        let (first, second) = ([(3, 0, 10, 4), (9, 0, 6, 6)], [(3, 0, 11, 4), (3, 1, 9, 9)]);
        let alone = expose(&mut Residency::new(&layers, 4).unwrap(), &second);
        let mut r = Residency::new(&layers, 4).unwrap();
        // Tiles nobody asked for and a layer blurred by an earlier view.
        for (x, y) in [(0, 0), (1, 0), (5, 5)] {
            r.place(key(3, 1, x, y)).unwrap();
        }
        r.bias[3] = 2;
        let opening = expose(&mut r, &first);
        assert_ne!(opening, alone);
        assert!(r.resident(key(3, 1, 5, 5)));
        assert_eq!(r.lookup(3, 1, 5, 5), 0);
        assert_eq!(expose(&mut r, &second), alone);
        assert_eq!(expose(&mut r, &first), opening);
        // Tiles trade slots without losing one.
        for (k, s) in &r.resident {
            assert_eq!(r.owner[*s as usize], *k);
            assert!(!r.free.contains(s));
        }
        assert_eq!(r.resident.len() + r.free.len(), 16);
        assert!(r.show().is_empty());
    }

    #[test]
    fn a_live_view_keeps_showing_every_resident_tile() {
        let mut r = Residency::new(&[layer(3, 4096)], 4).unwrap();
        tick(&mut r, &[(3, 0, 10, 4)]);
        let s = r.place(key(3, 1, 5, 5)).unwrap();
        tick(&mut r, &[(3, 0, 10, 4)]);
        assert!(!r.needed.contains(&key(3, 1, 5, 5)));
        assert_eq!(r.lookup(3, 1, 5, 5), 1 << 31 | 1 << 16 | (s / 4) << 8 | s % 4);
        r.bias[3] = 1;
        tick(&mut r, &[(3, 0, 10, 4)]);
        assert_eq!(r.bias[3], 1);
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
        // Every slot now holds a wanted tile, and a tile nobody wants takes
        // no slot.
        tick(&mut r, &[(1, 0, 0, 0), (1, 0, 6, 6), (1, 0, 7, 7), (1, 0, 1, 1)]);
        r.needed.insert(key(1, 0, 3, 3));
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
        assert_eq!(r.needed.iter().filter(|k| key_slot(**k) == 1).count(), 2);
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

    /// Every tile of the finest level in a square of `n` tiles.
    fn square(slot: u32, n: u32) -> Vec<(u32, u32, u32, u32)> {
        (0..n * n).map(|i| (slot, 0, i % n, i / n)).collect()
    }

    #[test]
    fn a_full_cache_blurs_the_smallest_layer_first_and_stops_asking() {
        // 144 slots. With their coarser levels the layers need 115, 38 and
        // 14. One level coarser the small ones need 13 and 5.
        let mut r = Residency::new(&[layer(1, 4096), layer(2, 4096), layer(3, 4096)], 12).unwrap();
        let mut view = [square(1, 9), square(2, 5), square(3, 3)].concat();
        tick(&mut r, &view);
        assert_eq!(&r.bias[1..4], [0, 1, 1]);
        assert!(r.needed.len() <= 144 && r.blurred == 2);
        // Only what fits is ever requested.
        assert!(r.wanted.iter().all(|k| r.needed.contains(k)));
        assert!(!r.needed.contains(&key(2, 0, 0, 0)) && r.needed.contains(&key(2, 1, 0, 0)));
        assert!(r.needed.contains(&key(1, 0, 8, 8)));
        // Held steady, nothing changes, however long it lasts.
        let before = r.bias.clone();
        for _ in 0..500 {
            tick(&mut r, &view);
            assert_eq!(r.bias, before);
        }
        // The large layer leaves. The others sharpen one at a time.
        view = [square(2, 5), square(3, 3)].concat();
        tick(&mut r, &view);
        assert_eq!(&r.bias[1..4], [0, 1, 1]);
        for _ in 0..2 * CALM {
            tick(&mut r, &view);
        }
        assert_eq!(&r.bias[1..4], [0, 0, 0]);
        assert_eq!(r.blurred, 0);
    }

    #[test]
    fn a_view_at_the_edge_of_the_cache_never_flickers() {
        let mut r = Residency::new(&[layer(1, 4096), layer(2, 4096)], 12).unwrap();
        let mut changes = 0;
        let mut last = r.bias.clone();
        for k in 0..1200 {
            // The camera sways across the point where both layers just fit.
            let n = if k % 90 < 45 { 8 } else { 9 };
            tick(&mut r, &[square(1, n), square(2, 6)].concat());
            assert!(r.needed.len() <= 144);
            changes += usize::from(r.bias != last);
            last.clone_from(&r.bias);
        }
        assert!(changes <= 1, "{changes}");
    }

    #[test]
    fn a_relief_map_follows_its_colour_map_to_the_coarser_level() {
        let colour = Layer { relief: Some(1), height: Some(0.01), ..layer(0, 4096) };
        let mut r = Residency::new(&[colour, layer(1, 2048)], 8).unwrap();
        tick(&mut r, &square(0, 7));
        assert_eq!(r.bias[0], 1);
        assert!(r.needed.iter().all(|k| unkey(*k).0 != 0 || unkey(*k).1 >= 1));
        assert!(r.needed.iter().any(|k| unkey(*k).0 == 1) && r.needed.len() <= 64);
    }

    #[test]
    fn a_smaller_cache_keeps_what_the_camera_needs() {
        let mut r = Residency::new(&[layer(1, 4096)], 12).unwrap();
        tick(&mut r, &square(1, 10));
        for k in r.wanted.clone() {
            assert!(r.place(k).is_some());
        }
        tick(&mut r, &square(1, 4));
        let moves = r.resize(5);
        assert_eq!((moves.len(), r.side, r.resident.len()), (25, 5, 25));
        for k in &r.needed {
            assert!(r.resident(*k), "{:?}", unkey(*k));
        }
        r.rebuild_dirty();
        let entry = r.lookup(1, 0, 3, 3);
        let slot = (entry >> 8 & 255) * 5 + (entry & 255);
        assert_eq!(r.owner[slot as usize], key(1, 0, 3, 3));
        // A larger one keeps everything and has free slots again.
        assert_eq!(r.resize(12).len(), 25);
        assert_eq!(r.free.len(), 144 - 25);
        tick(&mut r, &square(1, 5));
        assert!(r.place(key(1, 0, 0, 4)).is_some());
    }

    #[test]
    fn profiles_without_a_budget_stream_nothing() {
        let r = Residency::new(&[layer(3, 4096)], 0).unwrap();
        assert!(!r.active());
        assert!(r.requests(|_| false).is_empty());
        assert!(Residency::new(&[layer(3, 600)], 4).is_err());
    }

    #[test]
    fn alpha_blended_4k_and_8k_virtual_layers_promote_via_cpu_demand_and_high_slots() {
        let high_slot = 500u32;
        let blended_8k = Layer {
            slot: high_slot,
            flags: art::material::ALPHA | art::material::MODEL,
            virtual_edge: Some(8192),
            ..Default::default()
        };
        let opaque_4k = Layer {
            slot: 2015,
            flags: art::material::MODEL,
            virtual_edge: Some(4096),
            ..Default::default()
        };
        // Cache of 32x32 = 1024 slots: fits 1024/2048 levels cleanly, auto-biases 8K down when needed.
        let mut r = Residency::new(&[blended_8k, opaque_4k], 32).unwrap();
        assert!(r.active());
        assert!(r.blended[high_slot as usize]);
        assert!(!r.blended[2015]);

        // Screen-coverage demand on the blended 8K layer generates coarse-first page requests.
        let mut scores = vec![0.0f32; MAX_LAYERS];
        scores[high_slot as usize] = 0.08;
        scores[2015] = 0.5;
        let (bits, any) = r.translucent_bits(&scores, true);
        assert!(any);
        r.frame += 1;
        r.consume(&bits);
        // Only the alpha-blended slot (500) was promoted by blended_only=true; opaque slot 2015 stays untouched.
        assert!(r.wanted.iter().any(|k| key_slot(*k) == high_slot));
        assert!(r.wanted.iter().all(|k| key_slot(*k) == high_slot));
        let pages = r.requests(|_| false);
        assert!(!pages.is_empty());
        assert_eq!(pages[0], high_slot);
        // Coarsest virtual level (level 3 = 1024 for an 8192 source) is requested first.
        assert_eq!(pages[1], 3);
        // Placing the coarse tile updates the page table beyond the 512 fallback.
        let first_tile = r.wanted[0];
        assert!(r.place(first_tile).is_some());
        r.rebuild_dirty();
        let (_, lvl, tx, ty) = unkey(first_tile);
        assert_ne!(r.lookup(high_slot, lvl, tx, ty), 0);

        // Merging GPU feedback for slot 2015 with CPU demand for slot 500 deduplicates and keeps both.
        let gpu_bits = feedback(&r, &[(2015, 0, 12, 7)]);
        let mut merged = bits.clone();
        for (m, g) in merged.iter_mut().zip(&gpu_bits) {
            *m |= *g;
        }
        r.frame += 1;
        r.consume(&merged);
        assert!(r.needed.contains(&first_tile));
        assert!(r.needed.contains(&key(2015, 0, 12, 7)));
        // Already-resident tile is NOT duplicated in `wanted`.
        assert!(!r.wanted.contains(&first_tile));
    }
}
