//! High-resolution layers are never dimensions of the common arrays. Each
//! requested size gets an independent, lazily allocated array of map pairs.
use super::{Materials, material, w};
use material::detail::{DETAIL_EDGES, Layout, paired_bc7_bytes, paired_bytes};
mod slices;

pub(super) struct Detail {
    pub layout: Layout,
    banks: [Option<Bank>; 2],
    // A bank may have been allocated by a partial or cancelled packet.
    // Bind it on the next publication, never expose partial residency.
    rebind: bool,
    #[cfg(target_arch = "wasm32")]
    pending: Option<slices::Pending>,
}
struct Bank {
    texture: w::Texture,
    view: w::TextureView,
}

impl Detail {
    pub fn new(layers: &[material::Layer]) -> Result<Self, String> {
        Ok(Self {
            layout: Layout::new(layers)?,
            banks: [None, None],
            rebind: false,
            #[cfg(target_arch = "wasm32")]
            pending: None,
        })
    }
    fn resident(&self, i: usize, bc7: bool) -> usize {
        if self.banks[i].is_some() {
            let per_pair = if bc7 {
                paired_bc7_bytes(DETAIL_EDGES[i])
            } else {
                paired_bytes(DETAIL_EDGES[i])
            };
            self.layout.count[i] as usize * per_pair
        } else {
            0
        }
    }
    fn planned(&self, bc7: bool) -> usize {
        if bc7 {
            self.layout.count[0] as usize * paired_bc7_bytes(DETAIL_EDGES[0])
                + self.layout.count[1] as usize * paired_bc7_bytes(DETAIL_EDGES[1])
        } else {
            self.layout.bytes
        }
    }
}

impl Materials {
    pub fn detail_report(&self) -> serde_json::Value {
        let l = &self.detail.layout;
        let bc7 = self.bc7;
        let banks = [0, 1].map(|i| {
            serde_json::json!({
                "edge":DETAIL_EDGES[i],"slots":l.count[i],"allocatedBytes":self.detail.resident(i, bc7),
                "resident":self.parameters.iter().filter(|p|p[0] as u32==DETAIL_EDGES[i]).count(),
            })
        });
        serde_json::json!({
            "enabled":self.dim==512&&l.bytes>0,"format":if bc7{"bc7-rgba-unorm"}else{"rgba8-unorm"},
            "plannedBytes":if self.dim==512{self.detail.planned(bc7)}else{0},
            "allocatedBytes":self.detail.resident(0, bc7)+self.detail.resident(1, bc7),
            "limitBytes":material::detail::DETAIL_LIMIT,"banks":banks,
        })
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
            let slice = 2 * u32::from(self.detail.layout.pairs[slot as usize]) + map as u32;
            (&self.detail.banks[i].as_ref().unwrap().texture, slice)
        } else {
            (&self.textures[map], slot)
        }
    }

    /// Encode the physical pair separately from the 8 semantic flag bits.
    /// Their packed value and every legal resolution are exact as f32.
    pub(super) fn resident_params(&self, slot: u32, edge: u32, flags: u32) -> [f32; 4] {
        let pair = u32::from(self.detail.layout.pairs[slot as usize]);
        [
            edge as f32,
            0.,
            ((flags & 255) | (pair << 8)) as f32,
            edge as f32,
        ]
    }

    pub(super) fn allocate(&mut self, d: &w::Device, i: usize) -> bool {
        if self.detail.banks[i].is_some() {
            return false;
        }
        let n = DETAIL_EDGES[i];
        let count = self.detail.layout.count[i];
        let texture = d.create_texture(&w::TextureDescriptor {
            label: Some(if i == 0 {
                "1024 surface pairs"
            } else {
                "2048 surface pairs"
            }),
            size: w::Extent3d {
                width: n,
                height: n,
                depth_or_array_layers: count * 2,
            },
            mip_level_count: n.ilog2() + 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: if self.bc7 {
                w::TextureFormat::Bc7RgbaUnorm
            } else {
                w::TextureFormat::Rgba8Unorm
            },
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
        self.detail.banks[i] = Some(Bank { texture, view });
        self.bytes += self.detail.resident(i, self.bc7);
        true
    }

    fn check_detail(&self, slot: u32, edge: u32, flags: u32) -> Result<bool, String> {
        let index = slot as usize;
        if self.dim != 512
            || slot >= self.count
            || u32::from(self.detail.layout.edges[index]) != edge
            || self.parameters[index][0] <= 0.
            || (self.parameters[index][2] as u32 & 255) != flags
        {
            return Err(format!("unexpected {edge}px detail for material {slot}"));
        }
        Ok((self.parameters[index][0] as u32) < edge)
    }

    fn publish_detail(&mut self, q: &w::Queue, slot: u32, edge: u32, flags: u32) -> bool {
        self.parameters[slot as usize] = self.resident_params(slot, edge, flags);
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
            return Ok(false);
        }
        let i = Layout::bank(edge)?;
        let raw = if prepared {
            None
        } else {
            Some(material::parse(stream)?[0].decode()?)
        };
        #[cfg(target_arch = "wasm32")]
        if self.detail.pending.as_ref().is_some_and(|p| p.slot == slot) {
            // Direct playback may supersede a worker upload of this slot.
            self.detail.pending = None;
        }
        self.detail.rebind |= self.allocate(d, i);
        let tex = &self.detail.banks[i].as_ref().unwrap().texture;
        let first = u32::from(self.detail.layout.pairs[slot as usize]) * 2;
        let bc7 = self.bc7;
        let upload = |n: u32, map: u32, bytes: &[u8]| {
            super::write_mip(q, tex, edge.ilog2() - n.ilog2(), 0, first + map, n, n, bytes, bc7);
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
        Ok(self.publish_detail(q, slot, edge, flags))
    }
}
