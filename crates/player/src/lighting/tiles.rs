//! Match light_tile() in sources.wgsl. Outside the central 128 m square,
//! sampling saturates to the nearest edge tile on either side of each axis.
pub type Grid = [[u32; 8]; 256];

#[derive(Default, Clone, Copy)]
pub struct Coverage {
    pub overflow: u32,
    accepted: u64,
    rejected: u64,
}
fn edge(position: f32) -> usize {
    ((position + 64.) * 0.125).floor().clamp(0., 15.) as usize
}
impl Coverage {
    #[inline]
    pub fn insert(&mut self, cells: &mut Grid, index: usize, [x, _, z, r]: [f32; 4]) {
        let bit = 1u64 << index;
        for a in edge(x - r)..=edge(x + r) {
            for b in edge(z - r)..=edge(z + r) {
                let tile = &mut cells[a + b * 16];
                if let Some(n) = tile.iter_mut().find(|n| **n == 0) {
                    *n = index as u32 + 1;
                    self.accepted |= bit;
                } else {
                    self.rejected |= bit;
                    self.overflow += 1;
                }
            }
        }
    }
    pub fn partial(&self) -> u64 {
        self.accepted & self.rejected
    }
    pub fn omitted(&self) -> u64 {
        self.rejected & !self.accepted
    }
    pub fn indices(mask: u64) -> Vec<u32> {
        (0..64).filter(|&k| mask & (1u64 << k) != 0).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn both_end_tiles_cover_sources_beyond_the_grid() {
        for x in [2., 59., 63., 65., 72., 120., 859.] {
            for z in [3., 63., 65., 140.] {
                for (i, sx, sz) in [(0, -x, z), (1, x, -z), (2, x, z), (3, -x, -z)] {
                    let mut capture = Coverage::default();
                    let mut cells = [[0; 8]; 256];
                    capture.insert(&mut cells, i, [sx, 0., sz, 0.45]);
                    assert_eq!(cells[edge(sx) + 16 * edge(sz)][0], i as u32 + 1);
                    assert_eq!(cells.iter().filter(|tile| tile[0] > 0).count(), 1);
                    assert_eq!(capture.accepted, 1 << i);
                    assert_eq!(capture.overflow, 0);
                }
            }
        }
        let mut capture = Coverage::default();
        let mut cells = [[0; 8]; 256];
        capture.insert(&mut cells, 0, [64., 0., 64., 9.]);
        capture.insert(&mut cells, 1, [-64., 0., -64., 9.]);
        for i in 0..256 {
            assert_eq!(cells[i][0] == 1, cells[255 - i][0] == 2);
        }
    }

    #[test]
    fn first_eight_keep_priority_and_slots_distinguish_partial_omissions() {
        let mut capture = Coverage::default();
        let mut cells = [[0; 8]; 256];
        for i in 0..8 {
            capture.insert(&mut cells, i, [4., 0., 4., 1.]);
        }
        capture.insert(&mut cells, 8, [4., 0., 4., 1.]);
        capture.insert(&mut cells, 63, [7.5, 0., 4., 1.]);
        assert_eq!(cells[136], [1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(cells[137][0], 64);
        assert_eq!(capture.overflow, 2);
        assert_eq!(Coverage::indices(capture.partial()), [63]);
        assert_eq!(Coverage::indices(capture.omitted()), [8]);
    }
}
