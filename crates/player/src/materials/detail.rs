//! High-resolution layers are never dimensions of the common arrays. Each
//! requested size gets an independent, lazily allocated array of map pairs.
//!
//! When the texture pool holds all of them, every material keeps its own pair
//! for good. Otherwise the arrays hold as many pairs as fit, `plan` says who
//! gets them, and a material that must make room falls back to its next lower
//! resident maps.
use super::{Materials, material, pool::Plan, w};
use material::detail::{DETAIL_EDGES, Layout, paired_bc7_bytes, paired_bytes};
use material::MAX_LAYERS;
mod slices;

pub(super) struct Detail {
    pub layout: Layout,
    pub plan: Plan,
    banks: [Option<Bank>; 2],
    /// Which material holds each pair of each bank.
    owners: [Vec<Option<u32>>; 2],
    /// Per material, the pair it draws from.
    pairs: [u8; MAX_LAYERS],
    /// Per material with detail, the state of its common 512 array.
    base: [[f32; 4]; MAX_LAYERS],
    // A bank may have been allocated by a partial or cancelled packet.
    // Bind it on the next publication, never expose partial residency.
    rebind: bool,
    pending: Option<slices::Pending>,
    /// An upload that lost its place when the pool changed size.
    interrupted: Option<u32>,
    /// Set once the pool was too small for everything. The hosts then ask
    /// what to load instead of loading each layer once.
    pub ranked: bool,
    pub evictions: u64,
}
struct Bank {
    texture: w::Texture,
    view: w::TextureView,
}

fn pair_bytes(blocks: bool) -> [usize; 2] {
    DETAIL_EDGES.map(|n| if blocks { paired_bc7_bytes(n) } else { paired_bytes(n) })
}
/// Bytes of the arrays that would hold every layer's detail.
pub(super) fn needed(layout: &Layout, blocks: bool) -> usize {
    let pair = pair_bytes(blocks);
    layout.count[0] as usize * pair[0] + layout.count[1] as usize * pair[1]
}

impl Detail {
    /// `bytes` is the part of the texture pool the arrays may take, `slices`
    /// the longest array the device allows.
    pub fn new(layers: &[material::Layer], blocks: bool, bytes: usize, slices: u32) -> Result<Self, String> {
        let layout = Layout::new(layers)?;
        let plan = Plan::new(layers, &layout, bytes, pair_bytes(blocks), slices / 2);
        Ok(Self {
            owners: plan.room.map(|n| vec![None; n as usize]),
            ranked: !plan.whole,
            layout,
            plan,
            banks: [None, None],
            pairs: [0; MAX_LAYERS],
            base: [[0.; 4]; MAX_LAYERS],
            rebind: false,
            pending: None,
            interrupted: None,
            evictions: 0,
        })
    }
    fn resident(&self, i: usize, blocks: bool) -> usize {
        if self.banks[i].is_some() { self.owners[i].len() * pair_bytes(blocks)[i] } else { 0 }
    }
    /// Bytes of the arrays that exist.
    pub fn bytes(&self, blocks: bool) -> usize {
        self.resident(0, blocks) + self.resident(1, blocks)
    }
    /// Return an unfinished upload's pair.
    fn cancel(&mut self) -> Option<Vec<u8>> {
        let p = self.pending.take()?;
        self.owners[p.bank][p.pair as usize] = None;
        Some(p.scratch)
    }
    /// The material whose pair at bank `i` can go: one the plan has moved
    /// elsewhere, the least important first.
    fn victim(&self, i: usize, held: impl Fn(usize) -> u32) -> Option<u32> {
        self.owners[i]
            .iter()
            .flatten()
            .copied()
            .filter(|&s| held(s as usize) == DETAIL_EDGES[i] && self.plan.target[s as usize] != DETAIL_EDGES[i])
            .min_by(|&a, &b| self.plan.score(a as usize).total_cmp(&self.plan.score(b as usize)))
    }
}

impl Materials {
    fn held(&self, slot: usize) -> u32 {
        self.parameters[slot][0] as u32
    }
    pub fn detail_report(&self) -> serde_json::Value {
        let l = &self.detail.layout;
        let blocks = self.format.compressed();
        let banks = [0, 1].map(|i| {
            serde_json::json!({
                "edge":DETAIL_EDGES[i],"slots":self.detail.owners[i].len(),"wanted":l.count[i],"allocatedBytes":self.detail.resident(i, blocks),
                "resident":self.parameters.iter().filter(|p|p[0] as u32==DETAIL_EDGES[i]).count(),
            })
        });
        let bytes = self.detail.bytes(blocks);
        serde_json::json!({
            "enabled":self.dim==512&&l.bytes>0,"format":self.format.name(),
            "plannedBytes":if self.dim==512{needed(l, blocks)}else{0},
            "allocatedBytes":bytes,"limitBytes":self.detail_limit,"ranked":!self.detail.plan.whole,
            "evictions":self.detail.evictions,"belowWanted":self.detail_below(),"banks":banks,
        })
    }
    /// Materials on screen that draw from smaller maps than they ask for.
    pub fn detail_below(&self) -> usize {
        if self.dim == 512 { self.detail.plan.below(|s| self.held(s)) } else { 0 }
    }
    pub fn detail_views(&self) -> [&w::TextureView; 2] {
        // Unresident branches are never sampled. Alias a compatible view
        // until the first validated packet arrives for that resolution.
        [0, 1].map(|i| {
            self.detail.banks[i]
                .as_ref()
                .map_or(&self.maps[0], |b| &b.view)
        })
    }
    pub(super) fn location(&self, slot: u32, map: usize) -> (&w::Texture, u32) {
        let edge = self.parameters[slot as usize][0] as u32;
        if edge > 512 {
            let i = Layout::bank(edge).unwrap();
            let slice = 2 * u32::from(self.detail.pairs[slot as usize]) + map as u32;
            (&self.detail.banks[i].as_ref().unwrap().texture, slice)
        } else {
            (&self.textures[map], slot)
        }
    }
    /// What the common arrays hold for a slot, whichever maps it draws from.
    pub(super) fn base_state(&mut self, slot: u32) -> &mut [f32; 4] {
        let slot = slot as usize;
        if self.parameters[slot][0] > 512. { &mut self.detail.base[slot] } else { &mut self.parameters[slot] }
    }

    /// Rank the materials for this frame's sizes on screen.
    pub fn rank_detail(&mut self, demand: &[f32]) {
        if self.detail.plan.whole {
            return;
        }
        let held = self.parameters.map(|p| p[0] as u32);
        self.detail.plan.rank(demand, |s| held[s]);
    }
    pub fn detail_whole(&self) -> bool {
        self.detail.plan.whole
    }
    /// Per slot, the edge to load now. Zero when the slot holds all it may.
    /// Empty when every layer has room, so each simply loads once.
    pub fn detail_goals(&self) -> Vec<u32> {
        let d = &self.detail;
        if self.dim != 512 || !d.ranked {
            return vec![];
        }
        let open = [0, 1].map(|i| d.owners[i].iter().any(Option::is_none) || d.victim(i, |s| self.held(s)).is_some());
        (0..self.count as usize)
            .map(|s| {
                let t = d.plan.target[s];
                if t > self.held(s) && open[Layout::bank(t).unwrap()] { t } else { 0 }
            })
            .collect()
    }

    /// Encode the physical pair separately from the 8 semantic flag bits.
    /// Their packed value and every legal resolution are exact as f32.
    fn resident_params(pair: u8, edge: u32, flags: u32) -> [f32; 4] {
        [
            edge as f32,
            0.,
            ((flags & 255) | (u32::from(pair) << 8)) as f32,
            edge as f32,
        ]
    }

    fn array(&self, d: &w::Device, i: usize, pairs: usize) -> Bank {
        let n = DETAIL_EDGES[i];
        let texture = d.create_texture(&w::TextureDescriptor {
            label: Some(if i == 0 {
                "1024 surface pairs"
            } else {
                "2048 surface pairs"
            }),
            size: w::Extent3d {
                width: n,
                height: n,
                depth_or_array_layers: pairs as u32 * 2,
            },
            mip_level_count: n.ilog2() + 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: super::texture_format(self.format),
            usage: w::TextureUsages::TEXTURE_BINDING
                | w::TextureUsages::COPY_DST
                | w::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&w::TextureViewDescriptor {
            dimension: Some(w::TextureViewDimension::D2Array),
            ..Default::default()
        });
        Bank { texture, view }
    }
    fn allocate(&mut self, d: &w::Device, i: usize) {
        // A material can fall from the larger maps to the smaller ones, so
        // both exist and are bound before either is ranked.
        let both = !self.detail.plan.whole;
        for k in 0..2 {
            if (k == i || both) && self.detail.banks[k].is_none() && !self.detail.owners[k].is_empty() {
                self.detail.banks[k] = Some(self.array(d, k, self.detail.owners[k].len()));
                self.detail.rebind = true;
            }
        }
        self.count_bytes();
    }
    /// Copy a complete pyramid between arrays, dropping the finest `skip`.
    fn copy_pair(&self, e: &mut w::CommandEncoder, from: (&w::Texture, u32), to: (&w::Texture, u32), edge: u32, skip: u32) {
        for map in 0..2 {
            for mip in 0..=(edge >> skip).ilog2() {
                let side = (edge >> skip) >> mip;
                let side = if self.format.compressed() { side.max(4) } else { side };
                let place = |texture, mip_level, pair| w::TexelCopyTextureInfo {
                    texture,
                    mip_level,
                    origin: w::Origin3d { x: 0, y: 0, z: 2 * pair + map },
                    aspect: w::TextureAspect::All,
                };
                e.copy_texture_to_texture(
                    place(from.0, mip + skip, from.1),
                    place(to.0, mip, to.1),
                    w::Extent3d { width: side, height: side, depth_or_array_layers: 1 },
                );
            }
        }
    }
    /// A pair for `slot` at bank `i`: a free one, or the one of the least
    /// important material the plan has moved elsewhere.
    fn claim(&mut self, d: &w::Device, q: &w::Queue, i: usize, slot: u32) -> Option<u8> {
        self.allocate(d, i);
        let free = self.detail.owners[i].iter().position(Option::is_none);
        let pair = match free {
            Some(n) => n,
            None => {
                let victim = self.detail.victim(i, |s| self.held(s))?;
                self.demote(d, q, victim);
                self.detail.owners[i].iter().position(Option::is_none)?
            }
        };
        self.detail.owners[i][pair] = Some(slot);
        Some(pair as u8)
    }
    /// Give up a material's pair. From 2048 it keeps its own lower levels at
    /// 1024 when there is room, otherwise it draws the common array again.
    fn demote(&mut self, d: &w::Device, q: &w::Queue, slot: u32) {
        let s = slot as usize;
        let edge = self.held(s);
        let i = Layout::bank(edge).unwrap();
        let old = self.detail.pairs[s];
        let flags = self.parameters[s][2] as u32;
        let lower = (i == 1 && self.detail.plan.target[s] == DETAIL_EDGES[0])
            .then(|| self.claim(d, q, 0, slot))
            .flatten();
        if let Some(pair) = lower {
            let mut e = d.create_command_encoder(&w::CommandEncoderDescriptor { label: Some("material detail step down") });
            let [small, large] = &self.detail.banks;
            let (small, large) = (small.as_ref().unwrap(), large.as_ref().unwrap());
            self.copy_pair(&mut e, (&large.texture, u32::from(old)), (&small.texture, u32::from(pair)), edge, 1);
            q.submit(Some(e.finish()));
            self.detail.pairs[s] = pair;
            self.parameters[s] = Self::resident_params(pair, DETAIL_EDGES[0], flags);
        } else {
            self.parameters[s] = self.detail.base[s];
        }
        self.detail.owners[i][old as usize] = None;
        self.detail.evictions += 1;
        self.changed = true;
        q.write_buffer(&self.settings, 0, bytemuck::cast_slice(&self.parameters));
    }
    /// Fit the arrays to another share of the pool, keeping what still has a
    /// place. True when the bindings must follow.
    pub(super) fn resize_detail(&mut self, d: &w::Device, q: &w::Queue, bytes: usize) -> bool {
        if self.dim != 512 || self.detail.layout.bytes == 0 {
            return false;
        }
        self.detail_limit = bytes;
        let pair = pair_bytes(self.format.compressed());
        let before = self.detail.plan.room;
        let layout = self.detail.layout.clone();
        let halfway = (0..MAX_LAYERS).filter(|&s| self.held(s) == 1024 && layout.edges[s] == 2048).count();
        self.detail.plan.resize(&layout, bytes, pair, d.limits().max_texture_array_layers / 2, halfway as u32);
        let room = self.detail.plan.room;
        if room == before {
            return false;
        }
        self.detail.ranked |= !self.detail.plan.whole;
        if let Some(p) = &self.detail.pending {
            self.detail.interrupted = Some(p.slot);
        }
        self.detail.cancel();
        let held = self.parameters.map(|p| p[0] as u32);
        self.detail.plan.assign(|s| held[s]);
        let old = std::mem::replace(&mut self.detail.banks, [None, None]);
        let had = old.iter().any(Option::is_some);
        let pairs = self.detail.pairs;
        self.detail.owners = room.map(|n| vec![None; n as usize]);
        if had {
            self.allocate(d, 0);
            self.allocate(d, 1);
        }
        let mut e = d.create_command_encoder(&w::CommandEncoderDescriptor { label: Some("material detail resize") });
        for s in 0..MAX_LAYERS {
            if held[s] <= 512 {
                continue;
            }
            let from = Layout::bank(held[s]).unwrap();
            let goal = self.detail.plan.target[s].min(held[s]);
            let place = (goal > 512).then(|| Layout::bank(goal).unwrap()).and_then(|i| {
                Some((i, self.detail.owners[i].iter().position(Option::is_none)?))
            });
            let Some((i, pair)) = place else {
                self.parameters[s] = self.detail.base[s];
                self.detail.evictions += 1;
                continue;
            };
            self.detail.owners[i][pair] = Some(s as u32);
            let (a, b) = (old[from].as_ref().unwrap(), self.detail.banks[i].as_ref().unwrap());
            self.copy_pair(&mut e, (&a.texture, u32::from(pairs[s])), (&b.texture, pair as u32), held[s], (from - i) as u32);
            self.detail.evictions += u64::from(from != i);
            self.detail.pairs[s] = pair as u8;
            self.parameters[s] = Self::resident_params(pair as u8, DETAIL_EDGES[i], self.parameters[s][2] as u32);
        }
        q.submit(Some(e.finish()));
        q.write_buffer(&self.settings, 0, bytemuck::cast_slice(&self.parameters));
        self.count_bytes();
        self.detail.rebind = false;
        had
    }

    /// Whether to start an upload: false when the slot already holds as much,
    /// or the plan has changed since the host asked for it.
    fn check_detail(&self, slot: u32, edge: u32, flags: u32) -> Result<bool, String> {
        let index = slot as usize;
        if self.dim != 512
            || slot >= self.count
            || u32::from(self.detail.layout.edges[index]) < edge
            || self.parameters[index][0] <= 0.
            || (self.parameters[index][2] as u32 & 255) != flags & 255
        {
            return Err(format!("unexpected {edge}px detail for material {slot}"));
        }
        Ok(self.held(index) < edge && self.detail.plan.target[index] == edge)
    }

    fn publish_detail(&mut self, q: &w::Queue, slot: u32, edge: u32, flags: u32, pair: u8) -> bool {
        let s = slot as usize;
        if self.held(s) > 512 {
            let i = Layout::bank(self.held(s)).unwrap();
            self.detail.owners[i][self.detail.pairs[s] as usize] = None;
        } else {
            self.detail.base[s] = self.parameters[s];
        }
        self.detail.pairs[s] = pair;
        self.parameters[s] = Self::resident_params(pair, edge, flags);
        q.write_buffer(&self.settings, 0, bytemuck::cast_slice(&self.parameters));
        std::mem::take(&mut self.detail.rebind)
    }

    /// Accept one optional stream packet or the regular material stack.
    /// True requests new texture bindings. Validate before allocation and
    /// publish the logical slot only after writing both complete pyramids.
    pub fn stream(&mut self, d: &w::Device, q: &w::Queue, stream: &[u8]) -> Result<bool, String> {
        let prepared = stream.starts_with(b"MLV1");
        let (slot, edge, flags) = if prepared {
            let (s, n, f, _) = material::pyramid(stream)?;
            (s, n, f)
        } else {
            let tiles = material::parse(stream)?;
            if tiles.len() != 1 {
                if tiles.iter().any(|tile| tile.edge > 512) {
                    return Err("expected an individual high resolution material".into());
                }
                self.install(q, stream)?;
                return Ok(false);
            }
            (tiles[0].slot, tiles[0].edge, tiles[0].flags)
        };
        if edge <= 512 {
            self.install(q, stream)?;
            return Ok(false);
        }
        if !self.check_detail(slot, edge, flags)? {
            // A host without a decoder hands over the whole file. Take the
            // levels there is room for.
            let target = self.detail.plan.target[slot as usize];
            if !prepared && target > self.held(slot as usize) && target < edge {
                return self.stream(d, q, &material::prepare_at(stream, target)?);
            }
            return Ok(false);
        }
        let i = Layout::bank(edge)?;
        let raw = if prepared {
            None
        } else {
            Some(material::parse(stream)?[0].decode()?)
        };
        if self.detail.pending.as_ref().is_some_and(|p| p.slot == slot) {
            // Direct playback may supersede a worker upload of this slot.
            self.detail.cancel();
        }
        let Some(pair) = self.claim(d, q, i, slot) else {
            return Ok(false);
        };
        let tex = &self.detail.banks[i].as_ref().unwrap().texture;
        let first = u32::from(pair) * 2;
        let format = self.format;
        let upload = |n: u32, map: u32, bytes: &[u8]| {
            super::write_mip(q, tex, edge.ilog2() - n.ilog2(), 0, first + map, n, n, bytes, format);
        };
        if let Some(tile) = raw {
            tile.levels(|n, a, b| {
                upload(n, 0, a);
                upload(n, 1, b);
            });
        } else {
            let (_, _, _, mut data) = material::pyramid(stream)?;
            for map in 0..2 {
                for level in 0..=edge.ilog2() {
                    let n = edge >> level;
                    let (chunk, next) = data.split_at((n * n * 4) as usize);
                    upload(n, map, chunk);
                    data = next;
                }
            }
        }
        Ok(self.publish_detail(q, slot, edge, flags, pair))
    }
    /// A free pair for detail taken over from another material set. The
    /// caller copies into it. False when this set has no room for it.
    pub(super) fn adopt(&mut self, d: &w::Device, slot: u32, edge: u32, flags: u32) -> bool {
        let i = Layout::bank(edge).unwrap();
        self.allocate(d, i);
        let Some(pair) = self.detail.owners[i].iter().position(Option::is_none) else { return false };
        self.detail.owners[i][pair] = Some(slot);
        let s = slot as usize;
        self.detail.base[s] = self.parameters[s];
        self.detail.pairs[s] = pair as u8;
        self.parameters[s] = Self::resident_params(pair as u8, edge, flags);
        true
    }
    pub(super) fn base_of(&self, slot: u32) -> [f32; 4] {
        self.detail.base[slot as usize]
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::tier::{RenderBudgets, Tier};
    use std::future::Future;

    fn block<T>(f: impl Future<Output = T>) -> T {
        let mut f = std::pin::pin!(f);
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        loop {
            if let std::task::Poll::Ready(v) = f.as_mut().poll(&mut context) {
                return v;
            }
            std::thread::yield_now();
        }
    }
    fn gpu() -> Option<(w::Device, w::Queue)> {
        let instance = w::Instance::default();
        let adapter = block(instance.request_adapter(&w::RequestAdapterOptions::default())).ok()?;
        block(adapter.request_device(&w::DeviceDescriptor::default())).ok()
    }
    /// A pyramid whose every level has its own colour.
    fn packet(slot: u32, edge: u32) -> Vec<u8> {
        let mut out = b"MLV1".to_vec();
        for i in [slot, edge, 32] {
            out.extend_from_slice(&i.to_le_bytes());
        }
        for map in 0..2u8 {
            for level in 0..=edge.ilog2() {
                let side = (edge >> level) as usize;
                let texel = [slot as u8 + 1, side.ilog2() as u8, map, 255];
                out.extend(texel.iter().copied().cycle().take(side * side * 4));
            }
        }
        out
    }
    fn texel(m: &Materials, d: &w::Device, q: &w::Queue, slot: u32, map: usize, side: u32) -> [u8; 4] {
        let (texture, layer) = m.location(slot, map);
        let edge = m.parameters[slot as usize][0] as u32;
        let buffer = d.create_buffer(&w::BufferDescriptor {
            label: None, size: 256, usage: w::BufferUsages::COPY_DST | w::BufferUsages::MAP_READ, mapped_at_creation: false,
        });
        let mut e = d.create_command_encoder(&Default::default());
        e.copy_texture_to_buffer(
            w::TexelCopyTextureInfo {
                texture, mip_level: (edge / side).ilog2(), origin: w::Origin3d { x: side - 1, y: side / 2, z: layer }, aspect: w::TextureAspect::All,
            },
            w::TexelCopyBufferInfo { buffer: &buffer, layout: w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(256), rows_per_image: None } },
            w::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        );
        q.submit(Some(e.finish()));
        buffer.slice(..).map_async(w::MapMode::Read, |r| r.unwrap());
        d.poll(w::PollType::wait_indefinitely()).unwrap();
        let bytes = buffer.slice(..).get_mapped_range().unwrap()[..4].to_vec();
        bytes.try_into().unwrap()
    }

    #[test]
    fn a_small_pool_steps_down_and_back_with_the_right_pixels() {
        let Some((d, q)) = gpu() else {
            eprintln!("no GPU, skipped");
            return;
        };
        let layers: Vec<_> = (0..3)
            .map(|slot| material::Layer { slot, flags: 32, detail_edge: Some(2048), ..Default::default() })
            .collect();
        let [one, two] = pair_bytes(false);
        let pool = |bytes| RenderBudgets { texture_pool: bytes, ..Tier::Standard.resolve(&world::fixtures::example(), 8192) };
        // One place at 2K and the rest at 1K.
        let mut m = Materials::new(&d, &layers, false, &pool(two + 4 * one)).unwrap();
        assert_eq!(m.detail.plan.room, [3, 1]);
        for slot in 0..3 {
            m.parameters[slot] = [512., 0., 32., 512.];
        }
        let settle = |m: &mut Materials, demand: &[f32]| {
            // A few seconds, so what was larger before no longer counts.
            for _ in 0..900 {
                m.rank_detail(demand);
            }
            for _ in 0..8 {
                m.rank_detail(demand);
                let goals = m.detail_goals();
                let Some(slot) = goals.iter().position(|g| *g > 0) else { return };
                let data = packet(slot as u32, goals[slot]);
                m.stream(&d, &q, &data).unwrap();
                assert!(m.detail.bytes(false) <= m.detail_limit);
            }
            panic!("never settles: {:?}", m.detail_goals());
        };
        let edges = |m: &Materials| [0, 1, 2].map(|s| m.held(s));
        let check = |m: &Materials| {
            for slot in 0..3 {
                for map in 0..2 {
                    for side in [m.held(slot), 256, 4] {
                        if m.held(slot) > 512 {
                            assert_eq!(texel(m, &d, &q, slot as u32, map, side), [slot as u8 + 1, side.ilog2() as u8, map as u8, 255]);
                        }
                    }
                }
            }
        };
        settle(&mut m, &[0.5, 0.2, 0.1]);
        assert_eq!((edges(&m), m.detail_below()), ([2048, 1024, 1024], 2));
        check(&m);
        // A close-up takes the 2K place. The loser keeps its own 1K levels.
        settle(&mut m, &[0.1, 0.1, 0.9]);
        assert_eq!(edges(&m), [1024, 1024, 2048]);
        check(&m);
        // The system takes memory: only two places at 1K are left.
        let demand = [0.1, 0.3, 0.9];
        m.rank_detail(&demand);
        assert!(m.resize_detail(&d, &q, 2 * one));
        assert_eq!(m.detail.plan.room, [2, 0]);
        assert_eq!(edges(&m), [512, 1024, 1024]);
        assert_eq!(m.detail.base[0], [512., 0., 32., 512.]);
        check(&m);
        settle(&mut m, &demand);
        // And gives it back. Nothing turns blurrier on the way.
        assert!(m.resize_detail(&d, &q, 3 * two + 2 * one));
        assert_eq!(edges(&m), [512, 1024, 1024]);
        check(&m);
        settle(&mut m, &demand);
        assert_eq!((edges(&m), m.detail_below()), ([2048; 3], 0));
        check(&m);
        assert!(m.detail.evictions > 0);
    }
}
