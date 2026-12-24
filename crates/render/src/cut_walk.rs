//! Which nodes a cut visits. The tables hold those of every placement, however
//! many stand out of view, so the passes that go through nodes follow a list
//! of blocks: those of placements that take part, and once more those of the
//! ones that did last time, which clears what they chose.
//!
//! The list lies in the table of choices, behind the last node. Every pass that
//! needs it has that table bound already, and the packer has no room for
//! another buffer in a browser.
use super::*;

/// Nodes of one block, the lanes of a workgroup.
const BLOCK: usize = 64;
/// Workgroups that one dimension of a dispatch may have.
const WIDE: usize = 65_535;
/// A place in the list that names no block.
const NONE: u32 = u32::MAX;

/// Bytes of the table of choices for `nodes` nodes and the list behind them.
pub(super) fn choices(nodes: usize) -> usize {
    let nodes = nodes.max(1);
    (nodes + nodes.div_ceil(BLOCK).div_ceil(4)) * 16
}

#[derive(Default)]
pub(super) struct Walk {
    /// Per row, whether what its nodes chose is still in the table.
    left: Vec<bool>,
    /// Scratch: per block, whether the list has it.
    listed: Vec<bool>,
    list: Vec<u32>,
    groups: (u32, u32),
}
impl Walk {
    /// Other nodes lie in this row now, where strangers may have left choices.
    pub fn touch(&mut self, row: usize) {
        if self.left.len() <= row {
            self.left.resize(row + 1, false);
        }
        self.left[row] = true;
    }
    /// List the blocks for this frame. `rows` has the first node and the count of
    /// each row and whether it takes part. `room` is that of the node table.
    pub fn plan(&mut self, rows: impl Iterator<Item = ([u32; 2], bool)>, room: usize) {
        self.listed.clear();
        self.listed.resize(room.max(1).div_ceil(BLOCK), false);
        for (row, ([first, count], live)) in rows.enumerate() {
            if self.left.len() <= row {
                self.left.push(false);
            }
            if std::mem::replace(&mut self.left[row], live) | live && count > 0 {
                let (from, to) = (first as usize / BLOCK, (first + count - 1) as usize / BLOCK);
                self.listed[from..=to].fill(true);
            }
        }
        self.list.clear();
        self.list.extend(self.listed.iter().enumerate().filter(|(_, l)| **l).map(|(i, _)| i as u32));
        let (x, y) = (self.list.len().min(WIDE), self.list.len().div_ceil(WIDE));
        self.groups = (x as u32, y as u32);
        // Past the limit of one dimension the last line runs beyond the list.
        self.list.resize((x * y).min(self.listed.len()), NONE);
    }
    /// Hand the list to the passes of this frame.
    pub fn write(&self, q: &Queue, choices: &Buffer, room: usize) {
        if !self.list.is_empty() {
            q.write_buffer(choices, room.max(1) as u64 * 16, bytemuck::cast_slice(&self.list));
        }
    }
    /// Workgroups that go through it.
    pub fn groups(&self) -> (u32, u32) {
        self.groups
    }
    #[cfg(test)]
    pub fn blocks(&self) -> &[u32] {
        &self.list
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_are_listed_while_a_row_takes_part_and_once_after() {
        let mut walk = Walk::default();
        // The second row starts in the last block of the first.
        let spans = [[0, 100], [100, 300], [400, 0], [400, 60]];
        let mut frame = |live: [bool; 4]| {
            walk.plan(spans.into_iter().zip(live), 640);
            walk.blocks().to_vec()
        };
        assert!(frame([false; 4]).is_empty());
        assert_eq!(frame([true, false, true, false]), [0, 1]);
        assert_eq!(frame([false, false, false, true]), [0, 1, 6, 7]);
        assert_eq!(frame([false, true, false, true]), [1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(frame([false; 4]), [1, 2, 3, 4, 5, 6, 7]);
        assert!(frame([false; 4]).is_empty());
        walk.touch(3);
        walk.plan(spans.into_iter().zip([false; 4]), 640);
        assert_eq!(walk.blocks(), [6, 7]);
    }
    #[test]
    fn a_long_list_folds_into_lines_and_ends_in_places_without_a_block() {
        let mut walk = Walk::default();
        let blocks = WIDE + 5;
        walk.plan([([0, (blocks * BLOCK) as u32], true)].into_iter(), blocks * BLOCK * 3);
        assert_eq!(walk.groups(), (WIDE as u32, 2));
        assert_eq!(walk.blocks().len(), 2 * WIDE);
        assert!(walk.blocks()[..blocks].iter().enumerate().all(|(i, &b)| b == i as u32));
        assert!(walk.blocks()[blocks..].iter().all(|&b| b == NONE));
    }
}
