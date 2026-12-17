// Optional presentation geometry. No generated point enters the solver.
// The map is immutable. The stitched-node mask changes at tear boundaries.
use crate::{
    indexed::{LIVE, Sheet},
    key, psy,
    records::Data,
};

const STRIDE: usize = 130;
type Lane = [[u32; 4]; STRIDE];
static mut CHANNEL: [Lane; LIVE] = [[[0; 4]; STRIDE]; LIVE];

pub struct Curves {
    slots: &'static mut [Lane; LIVE],
    end: usize,
}
impl Curves {
    // The single threaded guest is entered once per committed tick.
    pub fn begin() -> Self {
        let slots = unsafe { &mut *(&raw mut CHANNEL) };
        for slot in slots.iter_mut() {
            slot[0] = [0; 4];
        }
        Self { slots, end: 0 }
    }

    pub fn panel(&mut self, slot: usize, p: &Sheet, d: &Data) -> Result<(), i32> {
        let playback = &d.playback;
        let record = if d.display > 0 {
            key("LowerEdgeCurves")
        } else {
            key("EdgeCurves")
        };
        let count = p.n.max(d.display);
        let mut topology = 0u32;
        if !psy::get(p.owner, record, key("topology"), &mut topology) {
            return Ok(());
        }
        let mut amount = 0f32;
        let mut vertices = 0u32;
        let mut mapping = [0u32; 512];
        if topology != p.topology
            || !psy::get(p.owner, record, key("vertices"), &mut vertices)
            || vertices != p.rv
            || !psy::get(p.owner, record, key("amount"), &mut amount)
            || !psy::get(p.owner, record, key("map"), &mut mapping)
        {
            return Err(80);
        }
        let row = &mut self.slots[slot];
        row[0] = [p.owner, p.topology, p.binding, amount.to_bits()];
        row[1] = [0; 4];
        // Cached poses can be sampled in any order, including after a tear.
        // Reject an unavailable or stale damage map instead of guessing.
        let use_cache = playback.enabled != 0;
        let opened = (playback.opened[0] as u64) | ((playback.opened[1] as u64) << 32);
        if use_cache
            && (opened.count_ones() != playback.events
                || (p.seams < 64 && (opened >> p.seams) != 0))
        {
            return Err(82);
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
        for (i, &word) in mapping[..p.rv as usize].iter().enumerate() {
            if word != 0
                && (!(1..=11).contains(&(word >> 28))
                    || (word & 127) >= count
                    || ((word >> 7) & 127) >= count
                    || ((word >> 14) & 127) >= count
                    || ((word >> 21) & 127) >= count
                    || ((word >> 7) & 127) == ((word >> 14) & 127))
            {
                return Err(81);
            }
            row[2 + i / 4][i % 4] = word;
        }
        self.end = slot + 1;
        Ok(())
    }

    pub fn publish(self) {
        psy::publish(key("edgeCurves"), &self.slots[..self.end]);
    }
}
