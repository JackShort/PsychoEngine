//! Which nodes a cut visits. The tables hold those of every placement, however
//! many stand out of view, and a detailed model has far more nodes than any
//! picture draws. So the passes go through blocks of nodes in two steps. The
//! CPU lists the blocks of the placements that take part, and once more those
//! of the ones that did last time, which clears what they chose. The card then
//! goes through that list. It keeps the blocks that hold a root and those with
//! a node that may have an open parent, by a box around all parents of a block.
//! What lies below a closed node costs a sixty-fourth of a test. Of a placement
//! that draws a whole level, only the blocks of the roots stay.
//!
//! All of it lies in the table of choices, behind the last node: a state for
//! each block, the list of the CPU, then the number of blocks that stay and
//! their list. Every pass that needs one of them has that table bound already,
//! and the packer has no room for another buffer in a browser.
use super::*;
use art::refinement::BLOCK;

/// Workgroups that one dimension of a dispatch may have.
const WIDE: usize = 65_535;
/// A place in the list that names no block.
const NONE: u32 = u32::MAX;
const ROW: usize = 16;

/// Bytes of the table of choices for `nodes` nodes and what lies behind them.
pub(super) fn choices(nodes: usize) -> usize {
    (taken(nodes) + 1 + nodes.max(1).div_ceil(BLOCK).div_ceil(4)) * ROW
}
/// The row with the state of a node's block, in a table of `nodes` nodes.
pub(crate) fn state(nodes: usize, node: usize) -> usize {
    nodes.max(1) + node / BLOCK
}
fn listed(nodes: usize) -> usize {
    nodes.max(1) + nodes.max(1).div_ceil(BLOCK)
}
/// The row that counts the blocks that stay. Their list follows it.
fn taken(nodes: usize) -> usize {
    listed(nodes) + nodes.max(1).div_ceil(BLOCK).div_ceil(4)
}

/// What a block of nodes hangs from, as `Block` in refinement.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub(crate) struct Block {
    /// Corner of the box around the parents, and the largest error of any. A
    /// negative one keeps the block whatever the view.
    lower: [f32; 4],
    /// The other corner, and the pixel limit. That is negative where joints move
    /// the parents, and the box of the whole placement counts.
    upper: [f32; 4],
}
/// The blocks of one copy, whose records start at `start`.
pub(super) fn blocks(records: &[Record], start: u32, skinned: bool) -> Vec<Block> {
    let block = |nodes: &[Record]| {
        let nodes = nodes.iter().filter(|n| n.mesh[2] != 0);
        let (mut lo, mut hi, mut error, mut pixels, mut stays) = (Vec3::INFINITY, Vec3::NEG_INFINITY, 0f32, f32::INFINITY, false);
        for n in nodes {
            pixels = pixels.min(n.upper[3]);
            let Some(p) = n.tree[0].checked_sub(start).and_then(|p| records.get(p as usize)) else {
                stays = true;
                continue;
            };
            lo = lo.min(Vec3::from_slice(&p.lower));
            hi = hi.max(Vec3::from_slice(&p.upper));
            (error, pixels) = (error.max(p.lower[3]), pixels.min(p.upper[3]));
        }
        match (stays, skinned) {
            (true, _) => Block { lower: [0., 0., 0., -1.], upper: [0.; 4] },
            (_, true) => Block { lower: [0., 0., 0., error], upper: [0., 0., 0., -pixels] },
            _ => Block { lower: lo.extend(error).to_array(), upper: hi.extend(pixels).to_array() },
        }
    };
    records.chunks(BLOCK).map(block).collect()
}

/// The dispatches that the card writes: that through the blocks that stay, and
/// that which copies the levels.
pub(super) struct Sieve(Buffer, Buffer);
impl Sieve {
    pub const BYTES: usize = 32;
    /// `front` indices stand before the output.
    pub fn new(d: &Device, front: usize) -> Self {
        let made = |label, row: [u32; 4]| upload(d, label, B::STORAGE | B::INDIRECT | B::COPY_DST | B::COPY_SRC, &row);
        Self(made("cluster walk", [0; 4]), made("cluster level copies", [0, 0, 0, front as u32]))
    }
    /// Before the blocks are sorted out again.
    pub fn clear(&self, e: &mut w::CommandEncoder, choices: &Buffer, room: usize) {
        e.clear_buffer(&self.0, 0, None);
        e.clear_buffer(choices, (taken(room) * ROW) as u64, Some(ROW as u64));
    }
    pub fn groups(&self) -> &Buffer {
        &self.0
    }
    pub fn copies(&self) -> &Buffer {
        &self.1
    }
    /// Which bindings the first step takes.
    pub fn bind(&self, d: &Device, p: &w::ComputePipeline, uniform: &Buffer, [nodes, blocks, placements, choices, grants, floors]: [&Buffer; 6]) -> BindGroup {
        group(d, p, &[buf(0, uniform), buf(1, nodes), buf(2, placements), buf(11, floors), buf(12, grants), buf(15, blocks), buf(16, choices), buf(17, &self.0)])
    }
}

#[derive(Default)]
pub(super) struct Walk {
    /// Per row, whether what its nodes chose is still in the table.
    left: Vec<bool>,
    /// Scratch: per block, whether the list has it, and whether it holds roots
    /// that joints move.
    listed: Vec<(bool, bool)>,
    /// Those with such roots first.
    list: Vec<u32>,
    blocks: usize,
    posed: usize,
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
    /// each row, whether it takes part and how many roots it has that joints
    /// move. `room` is that of the node table.
    pub fn plan(&mut self, rows: impl Iterator<Item = ([u32; 2], bool, u32)>, room: usize) {
        self.listed.clear();
        self.listed.resize(room.max(1).div_ceil(BLOCK), (false, false));
        for (row, ([first, count], live, posed)) in rows.enumerate() {
            if self.left.len() <= row {
                self.left.push(false);
            }
            if std::mem::replace(&mut self.left[row], live) | live && count > 0 {
                let (from, to) = (first as usize / BLOCK, (first + count - 1) as usize / BLOCK);
                self.listed[from..=to].fill((true, false));
                self.listed[from..from + (posed as usize).div_ceil(BLOCK)].fill((true, true));
            }
        }
        self.list.clear();
        for turn in [true, false] {
            self.list.extend(self.listed.iter().enumerate().filter(|(_, l)| **l == (true, turn)).map(|(i, _)| i as u32));
            if turn {
                self.posed = self.list.len();
            }
        }
        self.blocks = self.list.len();
        // The last workgroup runs beyond the list.
        self.list.resize(self.blocks.next_multiple_of(BLOCK).min(self.listed.len()), NONE);
    }
    /// Hand the list to the passes of this frame.
    pub fn write(&self, q: &Queue, choices: &Buffer, room: usize) {
        if !self.list.is_empty() {
            q.write_buffer(choices, (listed(room) * ROW) as u64, bytemuck::cast_slice(&self.list));
        }
    }
    /// Workgroups that sort out the list, a block for each lane.
    pub fn groups(&self) -> (u32, u32) {
        lines(self.blocks.div_ceil(BLOCK))
    }
    /// Workgroups that go through the roots that joints move.
    pub fn posed(&self) -> (u32, u32) {
        lines(self.posed)
    }
    #[cfg(test)]
    pub fn blocks(&self) -> &[u32] {
        &self.list[..self.blocks]
    }
}
/// `n` workgroups in lines as long as they may be. The last one can be longer
/// than what is left.
fn lines(n: usize) -> (u32, u32) {
    (n.min(WIDE) as u32, n.div_ceil(WIDE) as u32)
}

#[cfg(test)]
#[path = "cut_walk_tests.rs"]
mod tests;
