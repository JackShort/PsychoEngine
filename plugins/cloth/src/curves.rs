//! Presentation-only cubic edge-curve GPU packet builder (dynamically sized per sheet
//! and per render mesh, removing legacy fixed `CURVE_STRIDE = 130` / 512-vertex ceiling).

use crate::indexed::Sheet;
use crate::records::Data;
use crate::schema::fnv1a_32;
use world::Result;

#[derive(Clone, Debug, Default)]
pub struct CurveEntry {
    pub owner_tok: u32,
    pub topology: u32,
    pub binding: u32,
    pub amount_bits: u32,
    pub locks: Vec<[u32; 4]>,
    pub words: Vec<[u32; 4]>,
    pub vertex_count: u32,
}

#[derive(Clone, Debug, Default)]
pub struct Curves {
    pub slots: Vec<Option<CurveEntry>>,
    /// Self-describing GPU storage buffer (`curves: array<vec4u>`):
    /// - `0..slots.len()`: directory `[owner_tok, topology, binding, entry_offset]` (`0` = empty)
    /// - at `entry_offset`: `[amount_bits, lock_vec4_count, vertex_count, 0]`
    ///   followed by `lock_vec4_count` lock bitset `vec4u`s and `vertex_count.div_ceil(4)` stencil `vec4u`s.
    pub gpu_words: Vec<[u32; 4]>,
}

impl Curves {
    pub fn panel(&mut self, slot: usize, p: &Sheet, d: &Data) -> Result<()> {
        let Some(ec) = &d.edge_curves else {
            return Ok(());
        };
        let playback = &d.playback;
        let count = p.n.max(d.display);
        if ec.topology != p.topology || ec.vertices != p.rv {
            return Err("cloth EdgeCurves topology or vertex count mismatch".into());
        }
        if ec.map.len() < p.rv as usize {
            return Err("cloth EdgeCurves map shorter than render vertex count".into());
        }
        if slot >= self.slots.len() {
            self.slots.resize_with(slot + 1, || None);
        }
        let owner_tok = fnv1a_32(&p.owner);
        let use_cache = playback.enabled;
        if use_cache {
            let total_ones: u32 = playback.opened.iter().map(|w| w.count_ones()).sum();
            let extra_bits = playback
                .opened
                .iter()
                .enumerate()
                .any(|(wi, &w)| {
                    let base = wi * 32;
                    if base >= p.seams as usize {
                        w != 0
                    } else {
                        let valid = (p.seams as usize - base).min(32);
                        valid < 32 && (w >> valid) != 0
                    }
                });
            if total_ones != playback.events || extra_bits {
                return Err("cloth EdgeCurves playback stitch damage mismatch".into());
            }
        }
        let lock_vec4s = (count as usize).div_ceil(128).max(1);
        let mut locks = vec![[0u32; 4]; lock_vec4s];
        for (k, stitch) in p.weld[..p.seams as usize].iter().enumerate() {
            let closed = if use_cache {
                let w = playback.opened.get(k / 32).copied().unwrap_or(0);
                (w & (1u32 << (k % 32))) == 0
            } else {
                stitch.cause == 0
            };
            if closed {
                for i in [stitch.a as usize, stitch.b as usize] {
                    let v4 = i / 128;
                    let lane = (i / 32) % 4;
                    let bit = i % 32;
                    if v4 < locks.len() {
                        locks[v4][lane] |= 1u32 << bit;
                    }
                }
            }
        }
        let word_vec4s = (p.rv as usize).div_ceil(4);
        let mut words = vec![[0u32; 4]; word_vec4s];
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
            words[i / 4][i % 4] = word;
        }
        self.slots[slot] = Some(CurveEntry {
            owner_tok,
            topology: p.topology,
            binding: p.binding,
            amount_bits: ec.amount.to_bits(),
            locks,
            words,
            vertex_count: p.rv,
        });
        Ok(())
    }

    /// Pack the self-describing GPU directory + payload words.
    pub fn finalize(&mut self) {
        self.gpu_words.clear();
        if self.slots.is_empty() {
            return;
        }
        let dir_len = self.slots.len();
        self.gpu_words.resize(dir_len, [0u32; 4]);
        for (slot, entry_opt) in self.slots.iter().enumerate() {
            let Some(entry) = entry_opt else {
                continue;
            };
            let entry_offset = self.gpu_words.len() as u32;
            self.gpu_words[slot] = [
                entry.owner_tok,
                entry.topology,
                entry.binding,
                entry_offset,
            ];
            self.gpu_words.push([
                entry.amount_bits,
                entry.locks.len() as u32,
                entry.vertex_count,
                0,
            ]);
            self.gpu_words.extend_from_slice(&entry.locks);
            self.gpu_words.extend_from_slice(&entry.words);
        }
    }
}
