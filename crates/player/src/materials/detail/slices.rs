//! A prepared MLV1 packet holds the color pyramid followed by the response
//! pyramid. Keep its buffer in JS. Copy only complete rows into Wasm each turn.
use super::material;
#[cfg(target_arch = "wasm32")]
use super::{Layout, Materials, w};
#[cfg(target_arch = "wasm32")]
use js_sys::Uint8Array;

const BUDGET: u32 = 2 * 1024 * 1024;
const HEADER: u32 = 16;

struct Cursor {
    edge: u32,
    side: u32,
    map: u32,
    y: u32,
    offset: u32,
    total: u32,
}

struct Rows {
    map: u32,
    side: u32,
    y: u32,
    count: u32,
    bytes: std::ops::Range<u32>,
}

impl Cursor {
    fn begin(header: &[u8], total: u32, slot: u32, edge: u32) -> Result<(Self, u32), String> {
        let (s, n, flags) = material::pyramid_header(header, total as usize)?;
        if slot != s || edge != n || edge <= 512 {
            return Err("prepared detail does not match the requested slot and edge".into());
        }
        Ok((
            Self {
                edge,
                side: edge,
                map: 0,
                y: 0,
                offset: HEADER,
                total,
            },
            flags,
        ))
    }

    fn next(&mut self, budget: u32) -> Option<Rows> {
        let count = (budget / (self.side * 4)).min(self.side - self.y);
        if count == 0 || self.map == 2 {
            return None;
        }
        let start = self.offset;
        self.offset += count * self.side * 4;
        let rows = Rows {
            map: self.map,
            side: self.side,
            y: self.y,
            count,
            bytes: start..self.offset,
        };
        self.y += count;
        if self.y == self.side {
            self.y = 0;
            if self.side == 1 {
                self.map += 1;
                self.side = self.edge;
            } else {
                self.side /= 2;
            }
        }
        Some(rows)
    }
}

#[cfg(target_arch = "wasm32")]
pub(super) struct Pending {
    pub(super) slot: u32,
    flags: u32,
    cursor: Cursor,
    packet: Uint8Array,
    scratch: Vec<u8>,
}

#[cfg(target_arch = "wasm32")]
impl Materials {
    /// Offset zero starts a new packet. Require both the original transferred
    /// array and the exact offset thereafter. Replacing the material set
    /// (level, live models, device) drops this state along with its banks.
    pub(crate) fn material_slice(
        &mut self,
        device: &w::Device,
        queue: &w::Queue,
        slot: u32,
        edge: u32,
        packet: &Uint8Array,
        offset: u32,
    ) -> Result<(u32, bool), String> {
        let total = packet.length();
        if offset == 0 {
            if total < HEADER {
                return Err("incomplete detail header".into());
            }
            let mut header = [0; HEADER as usize];
            packet.subarray(0, HEADER).copy_to(&mut header);
            let (cursor, flags) = Cursor::begin(&header, total, slot, edge)?;
            if !self.check_detail(slot, edge, flags)? {
                return Ok((0, false));
            }
            let i = Layout::bank(edge)?;
            self.detail.rebind |= self.allocate(device, i);
            let scratch = self
                .detail
                .pending
                .take()
                .map(|p| p.scratch)
                .unwrap_or_else(|| vec![0; BUDGET as usize]);
            self.detail.pending = Some(Pending {
                slot,
                flags,
                cursor,
                packet: packet.clone(),
                scratch,
            });
        }
        let Some(p) = self.detail.pending.as_mut() else {
            return Err("no matching detail upload in this material set".into());
        };
        if p.slot != slot
            || p.cursor.edge != edge
            || !js_sys::Object::is(&p.packet, packet)
            || (offset != 0 && offset != p.cursor.offset)
        {
            return Err("stale or out-of-order detail upload".into());
        }
        if total != p.cursor.total {
            self.detail.pending = None;
            return Err("detail buffer changed during upload".into());
        }
        let texture = &self.detail.banks[Layout::bank(edge)?]
            .as_ref()
            .unwrap()
            .texture;
        let first = 2 * u32::from(self.detail.layout.pairs[slot as usize]);
        let mut budget = BUDGET;
        while let Some(rows) = p.cursor.next(budget) {
            let n = rows.bytes.end - rows.bytes.start;
            let data = &mut p.scratch[..n as usize];
            packet
                .subarray(rows.bytes.start, rows.bytes.end)
                .copy_to(data);
            queue.write_texture(
                w::TexelCopyTextureInfo {
                    texture,
                    mip_level: edge.ilog2() - rows.side.ilog2(),
                    origin: w::Origin3d {
                        x: 0,
                        y: rows.y,
                        z: first + rows.map,
                    },
                    aspect: w::TextureAspect::All,
                },
                data,
                w::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(rows.side * 4),
                    rows_per_image: Some(rows.count),
                },
                w::Extent3d {
                    width: rows.side,
                    height: rows.count,
                    depth_or_array_layers: 1,
                },
            );
            budget -= n;
        }
        if p.cursor.offset < total {
            return Ok((p.cursor.offset, false));
        }
        debug_assert_eq!(p.cursor.map, 2);
        let flags = p.flags;
        self.detail.pending = None;
        Ok((0, self.publish_detail(queue, slot, edge, flags)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(slot: u32, edge: u32, flags: u32) -> Vec<u8> {
        let mut data = b"MLV1".to_vec();
        for n in [slot, edge, flags] {
            data.extend(n.to_le_bytes())
        }
        data
    }
    #[test]
    fn bounded_rows_cover_both_pyramids_exactly_once() {
        for edge in [1024, 2048] {
            let total = HEADER + material::detail::paired_bytes(edge) as u32;
            let (mut cursor, flags) =
                Cursor::begin(&header(127, edge, 255), total, 127, edge).unwrap();
            assert_eq!(flags, 255);
            let mut frames = 0;
            let mut next = HEADER;
            let (mut map, mut side, mut y) = (0, edge, 0);
            while cursor.offset < cursor.total {
                let mut budget = BUDGET;
                while let Some(r) = cursor.next(budget) {
                    assert_eq!((r.map, r.side, r.y), (map, side, y));
                    assert_eq!(r.bytes.start, next);
                    assert!(r.count > 0 && r.count <= side - y);
                    next += side * 4 * r.count;
                    assert_eq!(r.bytes.end, next);
                    budget -= r.bytes.end - r.bytes.start;
                    y += r.count;
                    if y == side {
                        y = 0;
                        side /= 2;
                        if side == 0 {
                            side = edge;
                            map += 1
                        }
                    }
                }
                assert!(budget < BUDGET);
                frames += 1;
            }
            assert_eq!(frames, if edge == 2048 { 22 } else { 6 });
            assert_eq!(next, total);
            assert_eq!(map, 2);
            assert!(cursor.next(BUDGET).is_none());
        }
    }
    #[test]
    fn rejects_mismatched_shape_before_allocation() {
        let h = header(1, 2048, 3);
        let n = HEADER + material::detail::paired_bytes(2048) as u32;
        assert!(Cursor::begin(&h[..15], n, 1, 2048).is_err());
        assert!(Cursor::begin(&h, n - 1, 1, 2048).is_err());
        assert!(Cursor::begin(&h, n + 1, 1, 2048).is_err());
        assert!(Cursor::begin(&h, n, 0, 2048).is_err());
        assert!(Cursor::begin(&h, n, 1, 1024).is_err());
        assert!(Cursor::begin(&header(1, 2048, 256), n, 1, 2048).is_err());
        assert!(
            Cursor::begin(
                &header(1, 512, 3),
                HEADER + material::detail::paired_bytes(512) as u32,
                1,
                512
            )
            .is_err()
        );
    }
}
