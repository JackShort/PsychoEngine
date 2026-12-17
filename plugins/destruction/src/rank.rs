//! Strongest contact starts, then ongoing contacts. Higher normal impulses
//! win within each class, with lower original row index as the last tie-break.
//! Retain a min-heap of compact sortable integer keys, then replay its mask in
//! original order. We need neither allocation nor a second host traversal.
pub const KEEP: usize = 16;

pub fn strongest(rows: impl Iterator<Item = (usize, bool, f32)>) -> (u64, u32) {
    let mut keys = [0u64; KEEP];
    let mut count = 0usize;
    let mut mask = 0u64;
    for (i, begin, impulse) in rows {
        // A normal impulse is a nonnegative magnitude. Positive f32 bits
        // compare in numerical order. Canonicalize signed zero to one key.
        let magnitude = if impulse > 0. {
            impulse.to_bits() as u64
        } else {
            0
        };
        let score = ((begin as u64) << 38) | (magnitude << 6) | (63 - i as u64);
        count += 1;
        if count <= KEEP {
            let mut k = count - 1;
            while k > 0 {
                let parent = (k - 1) / 2;
                if keys[parent] <= score {
                    break;
                }
                keys[k] = keys[parent];
                k = parent;
            }
            keys[k] = score;
        } else {
            if score <= keys[0] {
                continue;
            }
            mask ^= 1u64 << (63 - (keys[0] & 63));
            let mut k = 0;
            while k < KEEP / 2 {
                let left = k * 2 + 1;
                let right = left + 1;
                let best = if right < KEEP && keys[right] < keys[left] {
                    right
                } else {
                    left
                };
                if keys[best] >= score {
                    break;
                }
                keys[k] = keys[best];
                k = best;
            }
            keys[k] = score;
        }
        mask |= 1u64 << i;
    }
    (mask, count.saturating_sub(KEEP) as u32)
}
