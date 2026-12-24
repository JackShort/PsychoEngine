//! Whole pieces of models that stand behind others are not drawn.
//!
//! A frame draws the depth of the pieces that the depth of the last frame lets
//! through. It tests the others against what that gave and adds those that
//! came into sight, so no piece is missing for a frame: the picture is the one
//! that drawing every piece gives. Clustered models do the same per cluster in
//! `refinement.rs`.
use crate::gpu::{buf, cs, empty, group, tex};
use crate::visual::Draw;
use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::ops::Range;
use std::sync::{Arc, Mutex};
use wgpu::{BindGroup, Buffer, BufferUsages as B, CommandEncoder, ComputePass, ComputePipeline, Device, Queue, TextureView};

/// Hidden triangles from which a view leaves them out, and under which it goes
/// back to drawing everything. The depth has to be kept and read between two
/// passes, which cost an M3 Max as much as drawing 0.7 million triangles.
const WORTH: [u32; 2] = [800_000, 500_000];
/// A view that draws everything counts what it could leave out this often.
const LOOK_EVERY: u64 = 16;
/// Counts in a row that say it does not pay before a view stops. A camera
/// cut hides nothing for one frame, as it has no last frame to go by.
const PATIENCE: u32 = 8;
const ARGS: u64 = 20;
const LISTS: usize = 3;

/// Which of the opaque pieces in view a pass draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Share {
    /// Those that the last frame's depth lets through.
    First = 0,
    /// Those that only this frame's depth lets through.
    Late = 1,
    /// Every one that is not behind others.
    Seen = 2,
    /// Every one, straight from the lists of the planner.
    All,
}

/// What a piece can cover, the draw it is in and the first piece of that draw.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub(crate) struct Piece {
    lo: [f32; 3],
    draw: u32,
    hi: [f32; 3],
    first: u32,
}
impl Piece {
    pub fn new(lo: Vec3, hi: Vec3) -> Self {
        Self { lo: lo.to_array(), hi: hi.to_array(), ..Default::default() }
    }
}

pub(crate) struct Stages {
    first: ComputePipeline,
    late: ComputePipeline,
    scan: ComputePipeline,
    pack: ComputePipeline,
}
impl Stages {
    pub fn new(d: &Device, m: &wgpu::ShaderModule) -> Self {
        Self { first: cs(d, m, "piece_first"), late: cs(d, m, "piece_late"), scan: cs(d, m, "piece_scan"), pack: cs(d, m, "piece_pack") }
    }
}

struct Buffers {
    pieces: Buffer,
    marks: Buffer,
    draws: [Buffer; LISTS],
    rows: [Buffer; LISTS],
}
impl Buffers {
    fn new(d: &Device, pieces: usize, draws: usize) -> Self {
        Self {
            pieces: empty(d, "pieces to test", B::STORAGE | B::COPY_DST, pieces * std::mem::size_of::<Piece>()),
            marks: empty(d, "marks of pieces", B::STORAGE, pieces * 8),
            draws: std::array::from_fn(|_| empty(d, "draws of pieces in sight", B::STORAGE | B::INDIRECT | B::COPY_DST, draws * ARGS as usize)),
            rows: std::array::from_fn(|_| empty(d, "rows of pieces in sight", B::STORAGE | B::VERTEX, pieces * 4)),
        }
    }
    fn fits(&self, pieces: usize, draws: usize) -> bool {
        self.pieces.size() as usize >= pieces * std::mem::size_of::<Piece>() && self.draws[0].size() >= draws as u64 * ARGS
    }
}
struct Bindings {
    depth: TextureView,
    tests: [BindGroup; 2],
    scan: [BindGroup; LISTS],
    pack: [BindGroup; LISTS],
}

#[derive(Default)]
struct Counted {
    busy: [bool; LISTS],
    /// Hidden triangles by the last frame's depth, then hidden pieces and
    /// triangles and pieces drawn late by this frame's.
    latest: [u32; 4],
    fresh: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Mode {
    #[default]
    Off,
    /// Counts what stands behind others, and draws everything.
    Look,
    On,
}

#[derive(Default)]
pub(crate) struct Behind {
    buffers: Option<Buffers>,
    lists: Option<[Buffer; LISTS]>,
    tally: Option<(Buffer, [Buffer; LISTS])>,
    bindings: RefCell<Option<Bindings>>,
    counted: Arc<Mutex<Counted>>,
    /// Where the rows of each draw begin, in bytes.
    starts: Vec<u64>,
    pieces: Vec<Piece>,
    args: Vec<[u32; 5]>,
    mode: Mode,
    pays: Pays,
    frame: u64,
}

/// Whether leaving out hidden pieces pays, by how many triangles it spares.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Pays {
    now: bool,
    doubts: u32,
}
impl Pays {
    fn hear(&mut self, triangles: u32) {
        if triangles >= WORTH[usize::from(self.now)] {
            *self = Self { now: true, doubts: 0 };
        } else if self.now {
            self.doubts += 1;
            self.now = self.doubts < PATIENCE;
        }
    }
}

impl Behind {
    /// Take the opaque pieces of this frame. `pieces` holds one entry for each
    /// instance of `draws`, in their order.
    pub fn prepare(&mut self, d: &Device, q: &Queue, draws: &[Draw], pieces: &[Piece], allowed: bool) {
        self.frame += 1;
        self.mode = Mode::Off;
        let triangles = draws.iter().map(|d| d.indices.len() as u64 / 3 * d.instances.len() as u64).sum::<u64>();
        if !allowed || triangles < u64::from(WORTH[0]) || draws.is_empty() {
            return;
        }
        {
            let mut counted = self.counted.lock().unwrap();
            if std::mem::take(&mut counted.fresh) {
                self.pays.hear(counted.latest[if self.pays.now { 2 } else { 0 }]);
            }
        }
        self.mode = match self.pays.now {
            true => Mode::On,
            false if self.frame % LOOK_EVERY == 0 => Mode::Look,
            false => return,
        };
        let row = draws[0].instances.start;
        self.pieces.clear();
        self.pieces.extend_from_slice(pieces);
        self.args.clear();
        self.starts.clear();
        for (i, draw) in draws.iter().enumerate() {
            let first = draw.instances.start - row;
            self.args.push([draw.indices.len() as u32, 0, draw.indices.start, 0, 0]);
            self.starts.push(u64::from(first) * 4);
            for piece in &mut self.pieces[first as usize..(draw.instances.end - row) as usize] {
                (piece.draw, piece.first) = (i as u32, first);
            }
        }
        if self.buffers.as_ref().is_none_or(|b| !b.fits(pieces.len(), draws.len())) {
            self.buffers = Some(Buffers::new(d, pieces.len().next_power_of_two().max(256), draws.len().next_power_of_two().max(64)));
            self.bindings.get_mut().take();
        }
        let buffers = self.buffers.as_ref().unwrap();
        q.write_buffer(&buffers.pieces, 0, bytemuck::cast_slice(&self.pieces));
        for draws in &buffers.draws {
            q.write_buffer(draws, 0, bytemuck::cast_slice(&self.args));
        }
        let lists = self.lists.get_or_insert_with(|| std::array::from_fn(|_| empty(d, "list of pieces", B::UNIFORM | B::COPY_DST, 16)));
        for (list, marks) in lists.iter().zip(1u32..) {
            q.write_buffer(list, 0, bytemuck::cast_slice(&[pieces.len() as u32, row, marks, 0]));
        }
        self.tally.get_or_insert_with(|| {
            (
                empty(d, "hidden pieces", B::STORAGE | B::COPY_DST | B::COPY_SRC, 16),
                std::array::from_fn(|_| empty(d, "hidden pieces readback", B::MAP_READ | B::COPY_DST, 16)),
            )
        });
    }
    /// Whether this frame tests its pieces at all.
    pub fn looks(&self) -> bool {
        self.mode != Mode::Off
    }
    /// Whether this frame leaves out what stands behind others.
    pub fn culls(&self) -> bool {
        self.mode == Mode::On
    }
    pub fn clear(&self, e: &mut CommandEncoder) {
        if let Some((tally, _)) = self.tally.as_ref().filter(|_| self.looks()) {
            e.clear_buffer(tally, 0, None);
        }
    }
    /// Test the pieces against the depth in `depth`: 8 and 64 pixel tiles of
    /// the last frame, or with `late` those of this one.
    pub fn encode(&self, d: &Device, pass: &mut ComputePass<'_>, stages: &Stages, uniform: &Buffer, depth: (&TextureView, &TextureView), late: bool) {
        let (Some(b), Some(lists), Some((tally, _))) = (&self.buffers, &self.lists, &self.tally) else { return };
        let mut cache = self.bindings.borrow_mut();
        if cache.as_ref().is_none_or(|c| c.depth != *depth.0) {
            let test = |stage| {
                group(d, stage, &[buf(0, uniform), tex(5, depth.0), buf(8, &b.pieces), buf(9, &b.marks), buf(10, &b.draws[0]), buf(12, &lists[0]), tex(13, depth.1), buf(14, tally)])
            };
            *cache = Some(Bindings {
                depth: depth.0.clone(),
                tests: [test(&stages.first), test(&stages.late)],
                scan: std::array::from_fn(|i| group(d, &stages.scan, &[buf(9, &b.marks), buf(12, &lists[i])])),
                pack: std::array::from_fn(|i| group(d, &stages.pack, &[buf(8, &b.pieces), buf(9, &b.marks), buf(10, &b.draws[i]), buf(11, &b.rows[i]), buf(12, &lists[i])])),
            });
        }
        let bindings = cache.as_ref().unwrap();
        let groups = (self.pieces.len() as u32).div_ceil(64);
        let mut run = |stage: &ComputePipeline, bindings: &BindGroup, groups: u32| {
            pass.set_pipeline(stage);
            pass.set_bind_group(0, bindings, &[]);
            pass.dispatch_workgroups(groups, 1, 1);
        };
        run(if late { &stages.late } else { &stages.first }, &bindings.tests[usize::from(late)], groups);
        if !self.culls() {
            return;
        }
        let lists: &[Share] = if late { &[Share::Late, Share::Seen] } else { &[Share::First] };
        for &list in lists {
            run(&stages.scan, &bindings.scan[list as usize], 1);
            run(&stages.pack, &bindings.pack[list as usize], groups);
        }
    }
    /// Read back what this frame counted. At most three reads are under way,
    /// and none of them holds up a frame.
    pub fn schedule(&self, e: &mut CommandEncoder) {
        let Some((tally, ring)) = self.tally.as_ref().filter(|_| self.looks()) else { return };
        let Some(slot) = ({
            let mut counted = self.counted.lock().unwrap();
            let slot = counted.busy.iter().position(|b| !b);
            if let Some(slot) = slot {
                counted.busy[slot] = true;
            }
            slot
        }) else {
            return;
        };
        let (reader, counted) = (ring[slot].clone(), self.counted.clone());
        e.copy_buffer_to_buffer(tally, 0, &reader, 0, 16);
        e.map_buffer_on_submit(&ring[slot], wgpu::MapMode::Read, .., move |ok| {
            let read = ok.ok().and_then(|()| {
                let values = reader.slice(..).get_mapped_range().ok().map(|v| *bytemuck::from_bytes::<[u32; 4]>(&v));
                reader.unmap();
                values
            });
            let mut counted = counted.lock().unwrap();
            counted.busy[slot] = false;
            if let Some(read) = read {
                (counted.latest, counted.fresh) = (read, true);
            }
        });
    }
    /// Draw a share of some draws of the planner. The caller has bound the
    /// index buffer.
    pub fn draw(&self, p: &mut wgpu::RenderPass<'_>, draws: Range<usize>, share: Share) {
        let Some(b) = &self.buffers else { return };
        for i in draws {
            p.set_vertex_buffer(0, b.rows[share as usize].slice(self.starts[i]..));
            p.draw_indexed_indirect(&b.draws[share as usize], i as u64 * ARGS);
        }
    }
    pub fn report(&self) -> Value {
        let [first, pieces, triangles, late] = self.counted.lock().unwrap().latest;
        json!({"active": self.culls(), "pieces": if self.culls() { pieces } else { 0 }, "triangles": if self.culls() { triangles } else { 0 },
            "late": if self.culls() { late } else { 0 }, "lastDepth": first})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_camera_cut_does_not_stop_a_view_that_culls() {
        let mut pays = Pays::default();
        pays.hear(WORTH[0] - 1);
        assert!(!pays.now);
        pays.hear(WORTH[0]);
        assert!(pays.now);
        // Less than it takes to start is still enough to go on.
        pays.hear(WORTH[1]);
        for _ in 1..PATIENCE {
            pays.hear(0);
            assert!(pays.now);
        }
        pays.hear(WORTH[1]);
        for _ in 0..PATIENCE {
            assert!(pays.now);
            pays.hear(0);
        }
        assert!(!pays.now);
    }
}
