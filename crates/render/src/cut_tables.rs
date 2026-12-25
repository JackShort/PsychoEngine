//! The cut's tables on the graphics card follow the rows that the live cells
//! hold. New rows are written a few at a time. When the room changes, new
//! buffers are made beside the old ones and filled over some frames, then take
//! their place between two frames. What the last frame chose moves along, so
//! no copy changes its detail because of it.
use super::rows::{Change, Ledger, Plan, Room};
use super::*;

/// Bytes of nodes that may be copied on the card in one frame.
const COPY: u64 = 8 << 20;
/// Moved nodes that may be written in one frame.
const WRITE: u32 = 32_768;
const NODE: u64 = size_of::<Record>() as u64;

/// The records of one copy of a group whose first lies at `start`. Places
/// without a node fill its last block.
pub(super) fn records(g: &Group, start: u32, row: u32) -> Vec<Record> {
    let mut link = vec![(u32::MAX, 0u32); g.nodes.len()];
    let mut out = Vec::with_capacity(g.places());
    for (k, n) in g.nodes.iter().enumerate() {
        let (parent, depth) = link[k];
        for j in n.child_range() {
            link[j] = (start + k as u32, depth + 1)
        }
        let page = if n.children[1] == 0 { 0 } else { g.nodes[n.children[0] as usize].geometry[0] };
        let [id, first, count] = n.geometry;
        let [extra, amount] = g.support.get(k).copied().unwrap_or_default();
        out.push(Record {
            lower: Vec3::from_array(n.min).extend(n.error).to_array(),
            upper: Vec3::from_array(n.max).extend(g.pixels).to_array(),
            mesh: [id, first, count, page],
            tree: [parent, row, extra, depth | (amount << 8)],
        });
    }
    out.resize(g.places(), Record::default());
    out
}

/// Buffers with one entry per node.
pub(super) struct NodeTables {
    pub nodes: Buffer,
    /// What each block of them hangs from.
    pub blocks: Buffer,
    pub status: Buffer,
    pub sw_queue: Buffer,
    /// Rest records and joint ranges of skinned copies.
    pub skin: Option<[Buffer; 2]>,
}
impl NodeTables {
    pub fn new(d: &Device, count: usize, skinned: bool) -> Self {
        let kept = B::STORAGE | B::COPY_DST | B::COPY_SRC;
        Self {
            nodes: empty(d, "cluster bounds, errors and links", kept, count.max(1) * NODE as usize),
            blocks: empty(d, "cluster block bounds", kept, count.max(1).div_ceil(BLOCK) * size_of::<walk::Block>()),
            status: empty(d, "cluster cut decisions", kept, walk::choices(count)),
            sw_queue: empty(d, "sw visbuffer cluster queue", B::STORAGE | B::COPY_DST, SW_QUEUE_HEADER + count.max(1) * SW_CLUSTER_BYTES),
            skin: skinned.then(|| {
                [
                    empty(d, "skinned rest cluster nodes", kept, count.max(1) * NODE as usize),
                    empty(d, "skinned cluster bone ranges", kept, count.max(1) * 8),
                ]
            }),
        }
    }
}
/// Buffers with one entry per row.
pub(super) struct RowTables {
    pub floors: Buffer,
    pub grants: Buffer,
    pub placements: Buffer,
    pub commands: Buffer,
    pub skin_meta: Option<Buffer>,
}
impl RowTables {
    pub fn new(d: &Device, count: usize, skinned: bool) -> Self {
        let kept = B::STORAGE | B::COPY_DST | B::COPY_SRC;
        let count = count.max(1);
        Self {
            floors: empty(d, "cluster floors", kept, count * size_of::<Floor>()),
            grants: empty(d, "cluster output grants", kept, count * GRANT),
            placements: empty(d, "cluster transforms", B::STORAGE | B::COPY_DST, count * size_of::<Placement>()),
            commands: draws(d, count),
            skin_meta: skinned.then(|| empty(d, "skinned cluster meta", B::STORAGE | B::COPY_DST, count * 16)),
        }
    }
}
/// Write records and their blocks, and where they are skinned also their rest
/// and joints.
fn write_nodes(q: &Queue, [nodes, blocks]: [&Buffer; 2], skin: Option<[&Buffer; 2]>, first: u32, records: &[Record], bones: Option<&[[u32; 2]]>) {
    q.write_buffer(nodes, u64::from(first) * NODE, bytemuck::cast_slice(records));
    let hung = walk::blocks(records, first, bones.is_some());
    q.write_buffer(blocks, (first as usize / BLOCK * size_of::<walk::Block>()) as u64, bytemuck::cast_slice(&hung));
    if let Some([rest, ranges]) = skin {
        q.write_buffer(rest, u64::from(first) * NODE, bytemuck::cast_slice(records));
        let bones = bones.map_or_else(|| vec![[0; 2]; records.len()], <[_]>::to_vec);
        q.write_buffer(ranges, u64::from(first) * 8, bytemuck::cast_slice(&bones));
    }
}
/// Draws of so many rows, then the late ones of their clumps.
pub(super) fn draws(d: &Device, rows: usize) -> Buffer {
    empty(d, "cluster indexed indirect", B::STORAGE | B::INDIRECT | B::COPY_SRC, 2 * rows * COMMAND)
}
pub(super) fn output(d: &Device, indices: usize) -> Buffer {
    empty(d, "selected cluster indices", B::STORAGE | B::INDEX | B::COPY_SRC | B::COPY_DST, indices * 4)
}

/// The buffers of a new room. Those that keep their size stay.
struct Made {
    nodes: Option<NodeTables>,
    rows: Option<RowTables>,
    compacted: Option<Buffer>,
}
enum Work {
    /// The card can take longer than a frame to find room. None when it has none.
    #[cfg(not(target_arch = "wasm32"))]
    Busy(std::thread::JoinHandle<Option<Made>>),
    /// A browser says a few frames later whether the card had room.
    #[cfg(target_arch = "wasm32")]
    Asked(Box<Made>, std::rc::Rc<std::cell::Cell<Option<bool>>>),
    Ready(Box<Made>),
}
/// A change of room on its way.
pub(super) struct Move {
    plan: Plan,
    work: Work,
    /// Nodes that lie in the new buffers, or rows when they are packed.
    done: usize,
}

fn make(d: &Device, old: Room, plan: &Plan, skinned: bool, front: usize) -> Made {
    let new = plan.room;
    Made {
        nodes: (new.nodes != old.nodes || plan.packed.is_some()).then(|| NodeTables::new(d, new.nodes, skinned)),
        rows: (new.rows != old.rows).then(|| RowTables::new(d, new.rows, skinned)),
        compacted: (new.output != old.output).then(|| output(d, front + new.output)),
    }
}
/// The same, or nothing when the card has no room. The native device answers
/// at once.
#[cfg(not(target_arch = "wasm32"))]
fn try_make(d: &Device, old: Room, plan: &Plan, skinned: bool, front: usize) -> Option<Made> {
    let scope = d.push_error_scope(w::ErrorFilter::OutOfMemory);
    let made = make(d, old, plan, skinned, front);
    let mut answer = std::pin::pin!(scope.pop());
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    matches!(answer.as_mut().poll(&mut context), std::task::Poll::Ready(None)).then_some(made)
}

impl Element {
    pub(super) fn new(g: &Group, tag: u32, [start, count]: [u32; 2]) -> Self {
        let low = floor(g, 0);
        Self {
            slot: g.slot,
            piece: g.piece,
            tag,
            instance: None,
            style: Default::default(),
            capacity: g.capacity() as u32,
            floor: [low.range[0], low.range[1]],
            apex: g.apex.iter().take(art::refinement::MAX_APEX).map(|a| [a.page, a.first, a.count]).collect(),
            nodes: [start, count],
            skinned: !g.bones.is_empty(),
            roots: g.roots,
        }
    }
    /// How many roots it has that joints move.
    pub(super) fn posed(&self) -> u32 {
        if self.skinned { self.roots } else { 0 }
    }
    /// A row that nobody has. It draws nothing.
    fn vacant() -> Self {
        Self { slot: 0, piece: 0, tag: 0, instance: None, style: Default::default(), capacity: 0, floor: [0; 2], apex: vec![], nodes: [0; 2], skinned: false, roots: 0 }
    }
}

impl Cuts {
    pub(crate) fn room(&self) -> Room {
        self.room
    }
    /// Every record as the card holds it at rest, for inspection.
    pub(crate) fn records(&self, groups: &[Group]) -> Vec<Record> {
        let mut out = vec![Record::default(); self.nodes_end];
        for (row, e) in self.elements.iter().enumerate().filter(|(_, e)| e.nodes[1] > 0) {
            if let Some(g) = groups.iter().find(|g| (g.slot, g.piece) == (e.slot, e.piece)) {
                let at = e.nodes[0] as usize;
                out[at..at + e.nodes[1] as usize].copy_from_slice(&records(g, e.nodes[0], row as u32));
            }
        }
        out
    }
    /// The records of one copy, without places that have no node, and the place
    /// of the first among all.
    #[cfg(any(test, feature = "path-tracer"))]
    pub(crate) fn copy(&self, groups: &[Group], element: usize) -> (u32, Vec<Record>) {
        let e = &self.elements[element];
        let own = groups.iter().find(|g| e.nodes[1] > 0 && (g.slot, g.piece) == (e.slot, e.piece));
        let mut out = own.map_or(vec![], |g| records(g, e.nodes[0], element as u32));
        out.truncate(own.map_or(0, |g| g.nodes.len()));
        (e.nodes[0], out)
    }
    pub(super) fn weigh(&self) -> usize {
        [&self.nodes, &self.blocks, &self.placements, &self.addresses, &self.status, &self.commands, &self.compacted, &self.sw_queue, &self.feedback, &self.floors, &self.grants]
            .into_iter()
            .chain(&self.ring)
            .chain(self.again.iter().flat_map(|(indices, draws)| [indices, draws]))
            .chain(self.skinned_gpu.iter().flat_map(|s| [&s.rest_nodes, &s.bone_ranges, &s.node_bones, &s.skin_meta]))
            .map(|b| b.size() as usize)
            .sum::<usize>()
            + self.casters.as_ref().map_or(0, |c| c.bytes())
            + self.clumps.as_ref().map_or(0, |c| c.bytes())
    }
    /// One frame's step after the rows of the live cells. True when the tables
    /// were replaced, and copies that found no room may ask again. `at_once`
    /// finishes a change of room before the picture is drawn.
    pub(crate) fn follow(&mut self, d: &Device, q: &Queue, groups: &[Group], ledger: &mut Ledger, at_once: bool) -> bool {
        self.write_rows(q, groups, ledger);
        if self.moving.is_none() {
            let Some(plan) = ledger.plan() else { return false };
            ledger.frozen = plan.packed.is_some();
            self.moving = Some(self.start(d, plan, at_once));
        }
        let Some(mut m) = self.moving.take() else { return false };
        #[cfg(not(target_arch = "wasm32"))]
        if let Work::Busy(thread) = m.work {
            if !at_once && !thread.is_finished() {
                self.moving = Some(Move { work: Work::Busy(thread), ..m });
                return false;
            }
            let Ok(Some(made)) = thread.join() else {
                ledger.refused();
                return false;
            };
            m.work = Work::Ready(Box::new(made));
        }
        #[cfg(target_arch = "wasm32")]
        if let Work::Asked(made, answer) = m.work {
            match answer.get() {
                Some(true) => m.work = Work::Ready(made),
                Some(false) => {
                    ledger.refused();
                    return false;
                }
                None => {
                    self.moving = Some(Move { work: Work::Asked(made, answer), ..m });
                    return false;
                }
            }
        }
        let Work::Ready(made) = &m.work else { return false };
        if let Some(next) = &made.nodes {
            loop {
                let end = match &m.plan.packed {
                    None => self.copy_nodes(d, q, next, &mut m.done),
                    Some(packed) => self.pack_nodes(q, groups, next, packed, &mut m.done),
                };
                if end {
                    break;
                }
                if !at_once {
                    self.moving = Some(m);
                    return false;
                }
            }
        }
        self.replace(d, q, m, ledger);
        true
    }
    fn start(&self, d: &Device, plan: Plan, at_once: bool) -> Move {
        let (old, skinned, front) = (self.room, self.skinned_gpu.is_some(), self.kept.room + self.clumps.as_ref().map_or(0, |c| c.room));
        #[cfg(not(target_arch = "wasm32"))]
        let work = {
            let (d, plan) = (d.clone(), plan.clone());
            let _ = at_once;
            Work::Busy(std::thread::spawn(move || try_make(&d, old, &plan, skinned, front)))
        };
        #[cfg(target_arch = "wasm32")]
        let work = if at_once {
            // Nobody can wait for the answer here. A card without room for
            // the opening frame ends the game, as for any other buffer.
            Work::Ready(Box::new(make(d, old, &plan, skinned, front)))
        } else {
            let scope = d.push_error_scope(w::ErrorFilter::OutOfMemory);
            let made = make(d, old, &plan, skinned, front);
            let (error, answer) = (scope.pop(), std::rc::Rc::new(std::cell::Cell::new(None)));
            let told = answer.clone();
            wasm_bindgen_futures::spawn_local(async move { told.set(Some(error.await.is_none())) });
            Work::Asked(Box::new(made), answer)
        };
        Move { plan, work, done: 0 }
    }
    /// Bring the tables up to date with the rows that changed hands. While
    /// larger ones fill, they get the same.
    fn write_rows(&mut self, q: &Queue, groups: &[Group], ledger: &mut Ledger) {
        let mut done = BTreeSet::new();
        for change in std::mem::take(&mut ledger.changes) {
            let (row, first, records, bones) = match change {
                Change::Clear(row, [first, count]) => (row, first, vec![Record::default(); count as usize], None),
                Change::Write(row) => {
                    // A row that changed hands twice is written once.
                    let Some((group, [first, _])) = ledger.row(row).filter(|_| done.insert(row)) else { continue };
                    let bones = self.skinned_gpu.as_ref().and_then(|s| s.spans.get(&group)).map(Vec::as_slice);
                    (row, first, records(&groups[group], first, row as u32), bones)
                }
            };
            write_nodes(q, [&self.nodes, &self.blocks], self.skinned_gpu.as_ref().map(|s| [&s.rest_nodes, &s.bone_ranges]), first, &records, bones);
            if let Some(Move { work: Work::Ready(made), .. }) = &self.moving
                && let Some(next) = &made.nodes
            {
                write_nodes(q, [&next.nodes, &next.blocks], next.skin.as_ref().map(|s| [&s[0], &s[1]]), first, &records, bones);
            }
            while self.elements.len() <= row {
                self.elements.push(Element::vacant());
                self.floor_rows.push(Floor::default());
            }
            let held = ledger.row(row);
            self.elements[row] = held.map_or_else(Element::vacant, |(g, span)| Element::new(&groups[g], 0, span));
            self.floor_rows[row] = held.map_or_else(Floor::default, |(g, _)| floor(&groups[g], self.kept.entry(g)));
            self.walk.touch(row);
            q.write_buffer(&self.floors, (row * size_of::<Floor>()) as u64, bytemuck::bytes_of(&self.floor_rows[row]));
        }
        self.nodes_end = ledger.end();
        self.sizing = ledger.held();
        self.limit(self.limited);
    }
    /// Copy a portion of the nodes to a larger table. True once all are there.
    fn copy_nodes(&self, d: &Device, q: &Queue, next: &NodeTables, done: &mut usize) -> bool {
        let count = (self.nodes_end - (*done).min(self.nodes_end)).min((COPY / NODE) as usize);
        if count > 0 {
            let mut e = d.create_command_encoder(&Default::default());
            let mut copy = |from: &Buffer, to: &Buffer, unit: u64| e.copy_buffer_to_buffer(from, *done as u64 * unit, to, *done as u64 * unit, count as u64 * unit);
            copy(&self.nodes, &next.nodes, NODE);
            let (at, size) = ((*done / BLOCK * size_of::<walk::Block>()) as u64, (count.div_ceil(BLOCK) * size_of::<walk::Block>()) as u64);
            if let (Some(s), Some([rest, ranges])) = (&self.skinned_gpu, &next.skin) {
                copy(&s.rest_nodes, rest, NODE);
                copy(&s.bone_ranges, ranges, 8);
            }
            e.copy_buffer_to_buffer(&self.blocks, at, &next.blocks, at, size);
            q.submit([e.finish()]);
            *done += count;
        }
        *done >= self.nodes_end
    }
    /// Write a portion of the nodes to their new places.
    fn pack_nodes(&self, q: &Queue, groups: &[Group], next: &NodeTables, packed: &[(usize, u32, u32, u32)], done: &mut usize) -> bool {
        let mut written = 0;
        while let Some(&(row, _, to, count)) = packed.get(*done).filter(|_| written < WRITE) {
            let e = &self.elements[row];
            if let Some(g) = groups.iter().position(|g| (g.slot, g.piece) == (e.slot, e.piece)) {
                let bones = self.skinned_gpu.as_ref().and_then(|s| s.spans.get(&g)).map(Vec::as_slice);
                write_nodes(q, [&next.nodes, &next.blocks], next.skin.as_ref().map(|s| [&s[0], &s[1]]), to, &records(&groups[g], to, row as u32), bones);
            }
            written += count;
            *done += 1;
        }
        *done >= packed.len()
    }
    /// The new tables take the place of the old ones, with what the last frame
    /// chose. The old ones go once the frames that read them are done.
    fn replace(&mut self, d: &Device, q: &Queue, m: Move, ledger: &mut Ledger) {
        let Work::Ready(made) = m.work else { return };
        let mut e = d.create_command_encoder(&Default::default());
        if let Some(next) = &made.nodes {
            let (old, new) = (self.places(), m.plan.room.nodes);
            let mut copy = |from: u32, to: u32, count: u64| {
                if count > 0 {
                    e.copy_buffer_to_buffer(&self.status, u64::from(from) * 16, &next.status, u64::from(to) * 16, count * 16);
                    // And the states of their blocks.
                    let [from, to] = [walk::state(old, from as usize), walk::state(new, to as usize)].map(|k| k as u64 * 16);
                    e.copy_buffer_to_buffer(&self.status, from, &next.status, to, count.div_ceil(BLOCK as u64) * 16);
                }
            };
            match &m.plan.packed {
                None => copy(0, 0, self.nodes_end as u64),
                Some(packed) => packed.iter().for_each(|&(_, from, to, count)| copy(from, to, u64::from(count))),
            }
        }
        if let Some(next) = &made.rows
            && !self.elements.is_empty()
        {
            let count = self.elements.len() as u64;
            e.copy_buffer_to_buffer(&self.floors, 0, &next.floors, 0, count * size_of::<Floor>() as u64);
            e.copy_buffer_to_buffer(&self.grants, 0, &next.grants, 0, count * GRANT as u64);
        }
        q.submit([e.finish()]);
        if let Some(next) = made.nodes {
            (self.nodes, self.blocks, self.status, self.sw_queue) = (next.nodes, next.blocks, next.status, next.sw_queue);
            if let (Some(s), Some([rest, ranges])) = (&mut self.skinned_gpu, next.skin) {
                (s.rest_nodes, s.bone_ranges) = (rest, ranges);
            }
        }
        if let Some(next) = made.rows {
            (self.floors, self.grants, self.placements, self.commands) = (next.floors, next.grants, next.placements, next.commands);
            if let (Some(s), Some(meta)) = (&mut self.skinned_gpu, next.skin_meta) {
                s.skin_meta = meta;
            }
        }
        if let Some(next) = made.compacted {
            self.kept.carry(d, q, &self.compacted, &next);
            self.compacted = next;
        }
        ledger.moved(&m.plan);
        self.room = m.plan.room;
        self.output = self.room.output;
        self.limit(self.limited);
        self.moves += 1;
        for (row, e) in self.elements.iter_mut().enumerate() {
            match ledger.row(row) {
                Some((_, span)) => e.nodes = span,
                None => *e = Element::vacant(),
            }
        }
        self.nodes_end = ledger.end();
        self.bytes = self.weigh();
        self.unbind();
    }
}

#[cfg(test)]
#[path = "cut_tables_tests.rs"]
pub(super) mod tests;
#[cfg(test)]
#[path = "cut_again_tests.rs"]
mod again_tests;
#[cfg(test)]
#[path = "cut_stream_tests.rs"]
mod stream_tests;
