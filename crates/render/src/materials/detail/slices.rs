//! A prepared packet holds the color pyramid followed by the response
//! pyramid. Keep its buffer in JS. Copy only complete rows into Wasm each turn.
use super::material::{self, block::Format};
use super::{Layout, Materials, w};
use crate::shared::{Packet as Uint8Array, same};

const BUDGET: u32 = 2 * 1024 * 1024;
const HEADER: u32 = material::PREPARED_HEADER as u32;

struct Cursor {
    edge: u32,
    side: u32,
    map: u32,
    y: u32,
    offset: u32,
    end: u32,
    total: u32,
    format: Format,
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
        let head = material::prepared_header(header, total as usize)?;
        if slot != head.slot || edge != head.edge || edge <= 512 {
            return Err("prepared detail does not match the requested slot and edge".into());
        }
        Ok((
            Self {
                edge,
                side: edge,
                map: 0,
                y: 0,
                offset: head.start as u32,
                end: head.end as u32,
                total,
                format: head.format,
            },
            head.flags,
        ))
    }

    fn next(&mut self, budget: u32) -> Option<Rows> {
        let left = self.side - self.y;
        // A block format takes whole blocks, four rows high. Only the strip
        // that ends a level may be shorter.
        let strip = self.format.bytes(self.side, 4.min(left)) as u32;
        let count = (budget / strip * 4).min(left);
        if count == 0 || self.map == 2 {
            return None;
        }
        let start = self.offset;
        self.offset += self.format.bytes(self.side, count) as u32;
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

pub(super) struct Pending {
    pub(super) slot: u32,
    /// The pair it writes to, reserved until the last row lands.
    pub(super) bank: usize,
    pub(super) pair: u16,
    pub(super) scratch: Vec<u8>,
    flags: u32,
    cursor: Cursor,
    packet: Uint8Array,
}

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
            super::super::accepts(cursor.format, self.format)?;
            if !self.check_detail(slot, edge, flags)? {
                return Ok((0, false));
            }
            let i = Layout::bank(edge)?;
            let scratch = self.detail.cancel().unwrap_or_else(|| vec![0; BUDGET as usize]);
            let Some(pair) = self.claim(device, queue, i, slot) else {
                return Ok((0, false));
            };
            self.detail.interrupted = None;
            self.detail.pending = Some(Pending {
                slot,
                bank: i,
                pair,
                flags,
                cursor,
                packet: packet.clone(),
                scratch,
            });
        }
        if offset != 0 && self.detail.interrupted == Some(slot) {
            // The pool changed size under this upload. The host asks again.
            self.detail.interrupted = None;
            return Ok((0, false));
        }
        let Some(p) = self.detail.pending.as_mut() else {
            return Err("no matching detail upload in this material set".into());
        };
        if p.slot != slot
            || p.cursor.edge != edge
            || !same(&p.packet, packet)
            || (offset != 0 && offset != p.cursor.offset)
        {
            return Err("stale or out-of-order detail upload".into());
        }
        if total != p.cursor.total {
            self.detail.cancel();
            return Err("detail buffer changed during upload".into());
        }
        let texture = &self.detail.banks[Layout::bank(edge)?]
            .as_ref()
            .unwrap()
            .texture;
        let first = 2 * u32::from(p.pair);
        let format = self.format;
        let mut budget = BUDGET;
        while let Some(rows) = p.cursor.next(budget) {
            let n = rows.bytes.end - rows.bytes.start;
            let data = &mut p.scratch[..n as usize];
            packet
                .subarray(rows.bytes.start, rows.bytes.end)
                .copy_to(data);
            super::super::write_prepared(
                queue,
                texture,
                edge.ilog2() - rows.side.ilog2(),
                rows.y,
                first + rows.map,
                rows.side,
                rows.count,
                data,
                p.cursor.format,
                format,
            );
            budget -= n;
        }
        if p.cursor.offset < p.cursor.end {
            return Ok((p.cursor.offset, false));
        }
        debug_assert_eq!(p.cursor.map, 2);
        let (flags, pair) = (p.flags, p.pair);
        self.detail.pending = None;
        Ok((0, self.publish_detail(queue, slot, edge, flags, pair)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(slot: u32, edge: u32, flags: u32) -> Vec<u8> {
        let mut data = b"MLV1".to_vec();
        // The last word is the first texel of a packet without blocks.
        for n in [slot, edge, flags, 0] {
            data.extend(n.to_le_bytes())
        }
        data
    }
    #[test]
    fn bounded_rows_cover_both_pyramids_exactly_once() {
        for (edge, format) in [(1024, Format::Rgba8), (2048, Format::Rgba8), (1024, Format::Bc7), (2048, Format::Astc4x4)] {
            let mut head = header(127, edge, 255);
            let (mut end, mut total) = (16 + material::detail::paired_bytes(edge) as u32, 0);
            if format.compressed() {
                head[..4].copy_from_slice(b"MLB1");
                head[16..].copy_from_slice(&material::tiled::format_code(format).to_le_bytes());
                end = 20 + material::detail::paired_bc7_bytes(edge) as u32;
                total = 4 * material::ALBEDO_EDGE.pow(2);
            }
            total += end;
            let (mut cursor, flags) = Cursor::begin(&head, total, 127, edge).unwrap();
            assert_eq!(flags, 255);
            let mut frames = 0;
            let mut next = head.len() as u32 - if format.compressed() { 0 } else { 4 };
            let (mut map, mut side, mut y) = (0, edge, 0);
            while cursor.offset < cursor.end {
                let mut budget = BUDGET;
                while let Some(r) = cursor.next(budget) {
                    assert_eq!((r.map, r.side, r.y), (map, side, y));
                    assert_eq!(r.bytes.start, next);
                    assert!(r.count > 0 && r.count <= side - y);
                    assert!(r.y % 4 == 0 && (r.count % 4 == 0 || r.y + r.count == side));
                    next += format.bytes(side, r.count) as u32;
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
            assert_eq!(frames, match (edge, format) { (2048, Format::Rgba8) => 22, (_, Format::Rgba8) | (2048, _) => 6, _ => 2 });
            assert_eq!(next, end);
            assert_eq!(map, 2);
            assert!(cursor.next(BUDGET).is_none());
        }
    }
    #[test]
    fn rejects_mismatched_shape_before_allocation() {
        let h = header(1, 2048, 3);
        let n = 16 + material::detail::paired_bytes(2048) as u32;
        assert!(Cursor::begin(&h[..15], n, 1, 2048).is_err());
        assert!(Cursor::begin(&h, n - 1, 1, 2048).is_err());
        assert!(Cursor::begin(&h, n + 1, 1, 2048).is_err());
        assert!(Cursor::begin(&h, n, 0, 2048).is_err());
        assert!(Cursor::begin(&h, n, 1, 1024).is_err());
        assert!(Cursor::begin(&header(1, 2048, 256), n, 1, 2048).is_err());
        assert!(
            Cursor::begin(
                &header(1, 512, 3),
                16 + material::detail::paired_bytes(512) as u32,
                1,
                512
            )
            .is_err()
        );
    }
}
