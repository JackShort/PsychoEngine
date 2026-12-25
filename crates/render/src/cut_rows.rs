//! Which copy of a clustered model holds which rows of the cut's tables. A
//! row stands for one group of one copy, and its span for that copy's nodes.
//! The scene's own copies keep theirs. Copies in the live cells of a streamed
//! world borrow the others and hand them back, so the tables only need room
//! for what stands at the moment, whatever the world could place.
use super::{Jobs, Limits, Sizing};
use art::refinement::{BLOCK, Group};
use std::collections::{BTreeMap, BTreeSet};

/// Nodes that may be written in one frame of live play, 2 MiB. Copies past
/// them draw their coarsest mesh for a frame longer.
const RATION: usize = 32_768;
/// Frames over which the room must have been too large before it shrinks.
const CALM: u32 = 600;
/// The smallest room of nodes and rows.
const LEAST: [usize; 2] = [4_096, 64];

/// What the tables have room for.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Room {
    pub rows: usize,
    pub nodes: usize,
    /// Indices of the shared output.
    pub output: usize,
}

/// What some copies take together.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Load {
    pub rows: usize,
    pub nodes: usize,
    /// Indices of every largest cut, and of every floor.
    pub whole: usize,
    pub floors: usize,
}
impl Load {
    fn of(g: &Group) -> Self {
        let whole = g.capacity();
        Self { rows: 1, nodes: g.places(), whole, floors: g.floor().min(whole) }
    }
    pub fn add(self, o: Self) -> Self {
        Self { rows: self.rows + o.rows, nodes: self.nodes + o.nodes, whole: self.whole + o.whole, floors: self.floors + o.floors }
    }
    fn less(self, o: Self) -> Self {
        Self { rows: self.rows - o.rows, nodes: self.nodes - o.nodes, whole: self.whole - o.whole, floors: self.floors - o.floors }
    }
}

#[derive(Clone, Copy, Debug)]
struct Row {
    group: usize,
    /// First place and count, whole blocks. No nodes when the row stands empty.
    span: [u32; 2],
}
/// What the tables on the card must follow, in this order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Change {
    /// Nobody holds these nodes any more, nor the row.
    Clear(usize, [u32; 2]),
    Write(usize),
}
/// The next room. `packed` moves every copy to the front of it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Plan {
    pub room: Room,
    /// Per row that stays: the row, its first node now, then, and its count.
    pub packed: Option<Vec<(usize, u32, u32, u32)>>,
}

#[derive(Default)]
pub(crate) struct Ledger {
    /// The group of each model slot and piece.
    groups: BTreeMap<(usize, usize), usize>,
    loads: Vec<Load>,
    /// Groups that cells place.
    pub reserved: Vec<usize>,
    /// The largest cut of any copy.
    largest: usize,
    /// Indices the profile grants the shared output.
    budget: usize,
    /// The scene's own copies, and all that hold rows.
    shared: Load,
    held: Load,
    /// All that should hold rows.
    wanted: Load,
    pub room: Room,
    most: Room,
    /// The most again, after a try to get more that the card refused.
    limit: Room,
    rows: Vec<Row>,
    /// Rows without nodes.
    empty: BTreeSet<usize>,
    /// First and count of the nodes that nobody has.
    gaps: BTreeMap<u32, u32>,
    /// Rows handed back whose nodes are still there, for the next copy of the
    /// same group. The oldest leave first when others need the nodes.
    idle: BTreeMap<usize, Vec<usize>>,
    order: BTreeSet<(u64, usize)>,
    since: Vec<u64>,
    turn: u64,
    /// Nodes this frame may still write.
    ration: usize,
    /// The nodes are moving. Nobody gets new ones until they have.
    pub frozen: bool,
    /// A copy found no gap although there are nodes enough.
    cramped: bool,
    /// The most that was wanted since the last look, and its frames.
    peak: [usize; 2],
    calm: u32,
    pub changes: Vec<Change>,
}

/// Room for `need` with a quarter on top, in steps of a quarter of a power of
/// two.
pub(super) fn roomy(need: usize, least: usize, most: usize) -> usize {
    let n = (need + need / 4).max(least).max(4);
    let step = 1usize << (n.ilog2() - 2);
    n.next_multiple_of(step).min(most)
}

impl Ledger {
    /// `reserved` are the groups that cells place, `jobs` the rows of the
    /// scene itself.
    pub fn new(groups: &[Group], reserved: Vec<usize>, jobs: &Jobs) -> Self {
        let loads = groups.iter().map(Load::of).collect::<Vec<_>>();
        let mut rows = vec![];
        let mut shared = Load::default();
        for job in &jobs.rows {
            let load = loads.get(job.index).copied().unwrap_or_default();
            rows.push(Row { group: job.index, span: [shared.nodes as u32, load.nodes as u32] });
            shared = shared.add(load);
        }
        let largest = rows.iter().map(|r| r.group).chain(reserved.iter().copied()).filter_map(|g| loads.get(g)).map(|l| l.whole).max().unwrap_or(0);
        Self {
            groups: reserved.iter().map(|&i| ((groups[i].slot as usize, groups[i].piece as usize), i)).collect(),
            since: vec![0; rows.len()],
            loads,
            reserved,
            largest,
            shared,
            held: shared,
            wanted: shared,
            rows,
            ration: RATION,
            ..Default::default()
        }
    }
    /// Start with the tables as they stand. The limits are the build's, the
    /// bytes one binding holds and the profile's shared output in indices.
    /// True the first time.
    pub fn open(&mut self, room: Room, (limits, binding, budget): (Limits, u64, usize)) -> bool {
        if self.limit != Room::default() {
            return false;
        }
        let binding = usize::try_from(binding).unwrap_or(usize::MAX);
        self.most = Room {
            rows: limits.placed_groups.max(self.shared.rows),
            // A node also has 16 bytes of the software queue behind a header.
            nodes: (limits.placed_nodes.min(binding / 64 - 1) / BLOCK * BLOCK).max(self.shared.nodes),
            output: limits.cut_indices.min(binding / 4).max(room.output),
        };
        self.limit = self.most;
        self.budget = budget.min(self.most.output);
        self.spread(room);
        true
    }
    pub fn group(&self, slot: usize, piece: usize) -> Option<usize> {
        self.groups.get(&(slot, piece)).copied()
    }
    pub fn load(&self, group: usize) -> Load {
        self.loads[group]
    }
    /// The copies of the scene itself.
    pub fn shared(&self) -> Load {
        self.shared
    }
    pub fn len(&self) -> usize {
        self.rows.len()
    }
    /// Nodes in front of which every row lies.
    pub fn end(&self) -> usize {
        self.rows.iter().map(|r| (r.span[0] + r.span[1]) as usize).max().unwrap_or(0)
    }
    /// The group and nodes of a row, when it has any.
    pub fn row(&self, row: usize) -> Option<(usize, [u32; 2])> {
        self.rows.get(row).filter(|r| r.span[1] > 0).map(|r| (r.group, r.span))
    }
    fn sizing(&self, load: Load) -> Sizing {
        Sizing { whole: load.whole, floors: load.floors, largest: self.largest }
    }
    /// What the copies with rows need from the shared output.
    pub fn held(&self) -> Sizing {
        self.sizing(self.held)
    }
    fn within(&self, load: Load, room: Room) -> bool {
        load.rows <= room.rows && load.nodes <= room.nodes && self.sizing(load).output(self.budget) <= room.output
    }
    /// Whether the largest tables would hold this much.
    pub fn possible(&self, load: Load) -> bool {
        self.within(load, self.most)
    }
    /// Say what should hold rows, and start a frame. `at_once` writes all of
    /// it before the picture is drawn.
    pub fn expect(&mut self, wanted: Load, at_once: bool) {
        self.wanted = wanted;
        self.ration = if at_once { usize::MAX } else { RATION };
    }
    /// Rows for one copy of a group. None while there is no room, and the copy
    /// then draws its coarsest mesh.
    pub fn claim(&mut self, group: usize) -> Option<usize> {
        let load = self.loads[group];
        if self.frozen || load.nodes == 0 || !self.within(self.held.add(load), self.room) {
            return None;
        }
        let row = match self.idle.get_mut(&group).and_then(Vec::pop) {
            Some(row) => {
                self.order.remove(&(self.since[row], row));
                row
            }
            None => {
                if self.ration == 0 {
                    return None;
                }
                self.ration = self.ration.saturating_sub(load.nodes);
                let count = load.nodes as u32;
                let (row, first) = loop {
                    let row = self.empty.first().copied().or_else(|| (self.rows.len() < self.room.rows).then_some(self.rows.len()));
                    let gap = self.gaps.iter().find(|g| *g.1 >= count).map(|g| *g.0);
                    if let (Some(row), Some(first)) = (row, gap) {
                        break (row, first);
                    }
                    if !self.evict() {
                        self.cramped = true;
                        return None;
                    }
                };
                let free = self.gaps.remove(&first).unwrap_or(0);
                if free > count {
                    self.gaps.insert(first + count, free - count);
                }
                self.empty.remove(&row);
                if row == self.rows.len() {
                    self.rows.push(Row { group, span: [0; 2] });
                    self.since.push(0);
                }
                self.rows[row] = Row { group, span: [first, count] };
                self.changes.push(Change::Write(row));
                row
            }
        };
        self.held = self.held.add(load);
        Some(row)
    }
    /// Hand a row back.
    pub fn release(&mut self, row: usize) {
        let group = self.rows[row].group;
        self.held = self.held.less(self.loads[group]);
        self.turn += 1;
        self.since[row] = self.turn;
        self.order.insert((self.turn, row));
        self.idle.entry(group).or_default().push(row);
    }
    /// Take the nodes of the row that was handed back longest ago.
    fn evict(&mut self) -> bool {
        let Some((_, row)) = self.order.pop_first() else { return false };
        let Row { group, span } = self.rows[row];
        if let Some(list) = self.idle.get_mut(&group) {
            list.retain(|&r| r != row);
        }
        self.rows[row].span = [0; 2];
        self.empty.insert(row);
        self.free(span);
        self.changes.push(Change::Clear(row, span));
        true
    }
    fn free(&mut self, [mut first, mut count]: [u32; 2]) {
        if count == 0 {
            return;
        }
        if let Some((&before, &n)) = self.gaps.range(..first).next_back()
            && before + n == first
        {
            self.gaps.remove(&before);
            (first, count) = (before, count + n);
        }
        if let Some(n) = self.gaps.remove(&(first + count)) {
            count += n;
        }
        self.gaps.insert(first, count);
    }
    /// Every node that no row has is free again.
    fn spread(&mut self, room: Room) {
        self.room = room;
        let mut spans = self.rows.iter().map(|r| r.span).filter(|s| s[1] > 0).collect::<Vec<_>>();
        spans.sort_unstable();
        spans.push([room.nodes as u32, 0]);
        self.gaps.clear();
        let mut at = 0;
        for [first, count] in spans {
            if first > at {
                self.gaps.insert(at, first - at);
            }
            at = first + count;
        }
    }

    /// The room the tables should have, when it is not the one they have.
    /// Called once a frame. They grow before they are full, and shrink only
    /// after they stayed far too large for a while, so a walk along the edge
    /// of a cell changes nothing.
    pub fn plan(&mut self) -> Option<Plan> {
        let need = Load {
            rows: self.wanted.rows.min(self.most.rows),
            nodes: self.wanted.nodes.min(self.most.nodes),
            ..self.wanted
        };
        let sizing = self.sizing(need);
        // Where the floors want more than the budget, the output grows ahead of them. While a city
        // breaks to pieces they rise in every frame, and to replace it takes the card a while.
        let ceiling = if sizing.floors + sizing.largest > self.budget { self.most.output } else { self.budget };
        let output = sizing.output(self.budget).min(ceiling);
        self.peak = [self.peak[0].max(need.nodes), self.peak[1].max(output)];
        self.calm += 1;
        let short = |need: usize, now: usize, most: usize| need > now || now < most && need > now - now / 8;
        let mut room = self.room;
        if short(need.rows, room.rows, self.most.rows) {
            room.rows = roomy(need.rows, LEAST[1], self.most.rows).max(room.rows);
        }
        if short(need.nodes, room.nodes, self.most.nodes) {
            room.nodes = roomy(need.nodes, LEAST[0], self.most.nodes).max(room.nodes);
        } else if self.cramped && self.most == self.limit && room.nodes < self.most.nodes {
            room.nodes = roomy(room.nodes, LEAST[0], self.most.nodes);
        }
        if short(output, room.output, ceiling) {
            room.output = roomy(output, 0, ceiling).max(room.output);
        }
        let cramped = std::mem::take(&mut self.cramped) && self.most == self.limit;
        if room != self.room {
            return Some(Plan { room, packed: None });
        }
        if cramped {
            return Some(Plan { room, packed: Some(self.pack()) });
        }
        if self.calm < CALM {
            return None;
        }
        let [nodes, output] = std::mem::take(&mut self.peak);
        self.calm = 0;
        self.most = self.limit;
        if nodes < room.nodes / 2 {
            room.nodes = roomy(nodes, LEAST[0], self.most.nodes);
        }
        if output < room.output / 2 {
            room.output = roomy(output, 0, ceiling);
        }
        if room == self.room {
            return None;
        }
        let packed = (room.nodes < self.room.nodes).then(|| self.pack());
        Some(Plan { room, packed })
    }
    /// Where every held row goes when they all move to the front.
    fn pack(&self) -> Vec<(usize, u32, u32, u32)> {
        let idle = self.order.iter().map(|o| o.1).collect::<BTreeSet<_>>();
        let mut at = 0;
        let mut out = vec![];
        for (row, r) in self.rows.iter().enumerate().filter(|(i, r)| r.span[1] > 0 && !idle.contains(i)) {
            out.push((row, r.span[0], at, r.span[1]));
            at += r.span[1];
        }
        out
    }
    /// The tables have this room now.
    pub fn moved(&mut self, plan: &Plan) {
        if let Some(packed) = &plan.packed {
            let stay = packed.iter().map(|p| p.0).collect::<BTreeSet<_>>();
            while let Some(&(_, row)) = self.order.iter().find(|o| !stay.contains(&o.1)) {
                self.order.remove(&(self.since[row], row));
                if let Some(list) = self.idle.get_mut(&self.rows[row].group) {
                    list.retain(|&r| r != row);
                }
                self.rows[row].span = [0; 2];
                self.empty.insert(row);
            }
            for &(row, _, to, _) in packed {
                self.rows[row].span[0] = to;
            }
        }
        self.frozen = false;
        self.spread(plan.room);
    }
    /// The card has no room for larger tables. The copies make do with these
    /// for a while.
    pub fn refused(&mut self) {
        self.frozen = false;
        (self.calm, self.peak) = (0, [0; 2]);
        self.most = Room { rows: self.room.rows, nodes: self.room.nodes, output: self.room.output };
    }
}

#[cfg(test)]
#[path = "cut_rows_tests.rs"]
mod tests;
