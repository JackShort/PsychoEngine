//! Presentation-only cubic edge-curve GPU packet builder (dynamic slot count).

use crate::indexed::Sheet;
use crate::records::Data;
use crate::schema::fnv1a_32;
use world::Result;

pub const CURVE_STRIDE: usize = 130;
pub type CurveLane = [[u32; 4]; CURVE_STRIDE];

#[derive(Clone, Debug, Default)]
pub struct Curves {
    pub slots: Vec<CurveLane>,
}

impl Curves {
    pub fn new(capacity: usize) -> Self {
        Self {
            slots: vec![[[0; 4]; CURVE_STRIDE]; capacity],
        }
    }

    pub fn panel(&mut self, slot: usize, p: &Sheet, d: &Data) -> Result<()> {
        let Some(ec) = &d.edge_curves else {
            return Ok(());
        };
        let playback = &d.playback;
        let count = p.n.max(d.display);
        if ec.topology != p.topology || ec.vertices != p.rv {
            return Err("cloth EdgeCurves topology or vertex count mismatch".into());
        }
        if slot >= self.slots.len() {
            self.slots.resize(slot + 1, [[0; 4]; CURVE_STRIDE]);
        }
        let owner_token = fnv1a_32(&p.owner);
        let row = &mut self.slots[slot];
        row[0] = [owner_token, p.topology, p.binding, ec.amount.to_bits()];
        row[1] = [0; 4];
        let use_cache = playback.enabled;
        let opened = (playback.opened[0] as u64) | ((playback.opened[1] as u64) << 32);
        if use_cache
            && (opened.count_ones() != playback.events
                || (p.seams < 64 && (opened >> p.seams) != 0))
        {
            return Err("cloth EdgeCurves playback stitch damage mismatch".into());
        }
        for (k, stitch) in p.weld[..p.seams as usize].iter().enumerate() {
            let closed = if use_cache {
                opened & (1 << k) == 0
            } else {
                stitch.cause == 0
            };
            if closed {
                for i in [stitch.a, stitch.b] {
                    row[1][i as usize / 32] |= 1 << (i % 32);
                }
            }
        }
        for (i, &word) in ec.map[..p.rv as usize].iter().enumerate() {
            if word != 0
                && (!(1..=11).contains(&(word >> 28))
                    || (word & 127) >= count
                    || ((word >> 7) & 127) >= count
                    || ((word >> 14) & 127) >= count
                    || ((word >> 21) & 127) >= count
                    || ((word >> 7) & 127) == ((word >> 14) & 127))
            {
                return Err("cloth EdgeCurves stencil word out of range".into());
            }
            row[2 + i / 4][i % 4] = word;
        }
        Ok(())
    }
}
