//! The hierarchy of box proxies, which stand for models in bounced light.
//!
//! A cut is chosen by surface area over the centroids of the boxes, so dense clusters and large
//! outliers split cleanly. This only orders the boxes. None is simplified or left out.
//!
//! A level can have tens of thousands of boxes that may move. While they stay the same ones and
//! few of them do, `BoxTree` only fits the rooms around those. Otherwise it cuts anew, looks at
//! each box twice in a node, and copies what did not change. The boxes of a model stay together:
//! it keeps a tree of its own, and only the models are cut anew. So a crowd that walks costs a
//! cut of its people, not of all their limbs.
use crate::scene::BoxProxy;
use std::{collections::HashMap, ops::Range};

const BINS: usize = 12;
/// Deeper nodes halve their boxes instead.
const DEPTH: u32 = 40;
type Point = [f32; 3];

fn least(a: f32, b: f32) -> f32 {
    if a < b { a } else { b }
}
fn most(a: f32, b: f32) -> f32 {
    if a > b { a } else { b }
}
#[derive(Clone, Copy)]
struct Room {
    lo: Point,
    hi: Point,
}
impl Room {
    const EMPTY: Self = Self { lo: [f32::MAX; 3], hi: [-f32::MAX; 3] };
    fn add(&mut self, lo: Point, hi: Point) {
        self.lo = [least(self.lo[0], lo[0]), least(self.lo[1], lo[1]), least(self.lo[2], lo[2])];
        self.hi = [most(self.hi[0], hi[0]), most(self.hi[1], hi[1]), most(self.hi[2], hi[2])];
    }
    fn size(&self) -> Point {
        [self.hi[0] - self.lo[0], self.hi[1] - self.lo[1], self.hi[2] - self.lo[2]]
    }
    fn cost(&self, count: u32) -> f32 {
        let [x, y, z] = self.size();
        (x * y + y * z + z * x) * count as f32
    }
}
/// What bounds some boxes, and what bounds their centroids.
#[derive(Clone, Copy)]
struct Around {
    boxes: Room,
    mids: Room,
}
impl Around {
    fn of(items: &[Item]) -> Self {
        let mut all = Self { boxes: Room::EMPTY, mids: Room::EMPTY };
        for v in items {
            all.boxes.add(v.room.lo, v.room.hi);
            all.mids.add(v.mid, v.mid);
        }
        all
    }
}
#[derive(Clone, Copy)]
struct Item {
    room: Room,
    /// Its centroid.
    mid: Point,
    /// Its bin on each axis in the node that was split last.
    bins: [u8; 3],
    /// The place of its box, or behind all boxes that of a model.
    index: u32,
    /// Its boxes.
    count: u32,
}
impl Item {
    fn new((v, index): (&BoxProxy, u32)) -> Self {
        let room = room(v);
        let mid = [0, 1, 2].map(|k| (room.lo[k] + room.hi[k]) * 0.5);
        Self { room, mid, bins: [0; 3], index, count: 1 }
    }
}
#[derive(Clone, Copy)]
struct Bin {
    room: Room,
    count: u32,
}

/// Append the depth-first, stackless tree of `boxes`. A miss jumps to the row in `min[3]`, a hit
/// goes on with the next row. A leaf stores its opacity in `max[3]`, or the number of its plane
/// row among `planes`, either with a half added where it is the ground, and its glow in
/// `albedo[3]`. An inner row has 0 there, and -1 as its glow if all of its boxes are covered:
/// triangles replace them, and rays that hit those skip it. Its red is 1 if one of its boxes is
/// the ground, which rays look for farther away than for the others.
pub fn flatten(out: &mut Vec<BoxProxy>, boxes: &[BoxProxy], planes: usize) {
    BoxTree::default().build(out, boxes, planes, None);
}

/// Boxes that follow each other in the list and belong to one model.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Model {
    /// The same number in every frame.
    pub key: u32,
    pub boxes: u32,
}
/// What a model keeps from frame to frame.
#[derive(Default)]
struct Own {
    key: u32,
    /// Its first box.
    start: usize,
    /// The tree of its boxes as if it stood alone, and the sum of the marks below each row.
    rows: Vec<BoxProxy>,
    sums: Vec<u64>,
    /// The row of each box, and the box of each row.
    seats: Vec<u32>,
    boxes: Vec<u32>,
    /// Its boxes are cut together with all others.
    loose: bool,
}
impl Own {
    /// Models with fewer boxes have no tree.
    const LEAST: u32 = 8;
    /// The cuts in which every model is cut anew once, since its limbs turn.
    const TURNS: usize = 32;

    fn cut(&mut self, boxes: &[BoxProxy], planes: usize, marks: &[u64]) {
        let mut items: Vec<_> = boxes.iter().zip(0..).map(Item::new).collect();
        let all = Around::of(&items);
        self.seats.clear();
        self.seats.resize(boxes.len(), BoxTree::NONE);
        self.rows.clear();
        self.sums.clear();
        // Where a ray that enters the whole meets little, its boxes are better off on their own.
        // Covered boxes stand apart from the others.
        let filled: f32 = items.iter().map(|v| v.room.cost(1)).sum();
        let covered = boxes.iter().filter(|v| v.max[3] < 0.).count();
        self.loose = filled < all.boxes.cost(1) * 0.5 || covered > 0 && covered < boxes.len();
        if self.loose {
            return;
        }
        let mut walk = Walk { out: &mut self.rows, head: 0, boxes, planes, marks, own: &[], last: &[], first: 0, old: &[], sums: &mut self.sums, seats: &mut self.seats };
        let sum = walk.sum(&items);
        walk.node(&mut items, all, None, 0, sum, None);
        self.boxes.clear();
        self.boxes.resize(self.rows.len(), BoxTree::NONE);
        self.seats.iter().zip(0..).for_each(|(&at, i)| self.boxes[at as usize] = i);
    }
    /// Put its boxes where they are now. All of them are covered, or none.
    fn fit(&mut self, boxes: &[BoxProxy], planes: usize, marks: &[u64]) {
        for at in (0..self.rows.len()).rev() {
            if self.boxes[at] != BoxTree::NONE {
                let i = self.boxes[at] as usize;
                self.rows[at] = BoxProxy { min: [boxes[i].min[0], boxes[i].min[1], boxes[i].min[2], self.rows[at].min[3]], ..leaf(&boxes[i], planes) };
                self.sums[at] = marks[i];
                continue;
            }
            let second = fit_row(&mut self.rows, at, 0).1;
            self.sums[at] = self.sums[at + 1].wrapping_add(self.sums[second]);
            let covered = self.rows[at + 1].albedo[3] < 0. && self.rows[second].albedo[3] < 0.;
            self.rows[at].albedo[3] = if covered { -1. } else { 0. };
        }
    }
}

/// The tree of boxes that move, frame after frame.
#[derive(Default)]
pub struct BoxTree {
    /// Whether there is a last frame.
    made: bool,
    items: Vec<Item>,
    /// The boxes of the last frame, and what was in the row of each, as one number. Those of the
    /// models follow.
    boxes: Vec<BoxProxy>,
    marks: Vec<u64>,
    models: Vec<Own>,
    /// Owner runs used to lay out the current slots.
    order: Vec<Model>,
    /// Which models get new cuts next.
    turn: usize,
    /// The rows of the last frame while new ones replace them, where they began, and the sum of
    /// the marks below each. Rows whose room was fitted since their cut have another number.
    last: Vec<BoxProxy>,
    first: usize,
    sums: Vec<u64>,
    new_sums: Vec<u64>,
    /// The row of each box, but for those in parts that were copied until something asks.
    rows: Vec<u32>,
    /// The row above each row, once something asked.
    above: Vec<u32>,
    seated: bool,
    /// The surface of all inner rows, now and when they were cut.
    surface: [f64; 2],
    /// The inner rows above boxes that moved.
    touched: Vec<u32>,
}
impl BoxTree {
    const NONE: u32 = u32::MAX;
    /// Fitted rooms may be this much larger than they were when cut.
    const TIRED: f64 = 1.1;
    /// As many rows without a change divide two ranges.
    const APART: usize = 2048;

    // Many adjacent leaves of a moving vehicle change together, often
    // without growing their parent bounds at all. A large tree can keep
    // its cuts under this load. The separate surface test still rejects
    // a poor fit and a change of coverage still forces a cut.
    fn refit_limit(count: usize) -> usize {
        if count >= 4096 { count / 2 } else { count / 4 }
    }

    /// Make `out` the rows of `head`, followed by the tree of `boxes`. From call to call it has
    /// to stay as it was left, and `head` too unless `moved`. Answers with the rows that differ
    /// from those of the last call.
    ///
    /// While the boxes are the same ones, the tree keeps its cuts. So it depends on the calls
    /// before, unless `forget` came between. `models` names the owners of the first boxes.
    pub fn follow(&mut self, out: &mut Vec<BoxProxy>, head: &[BoxProxy], moved: bool, boxes: &[BoxProxy], planes: usize, models: &[Model]) -> Vec<Range<usize>> {
        let known = self.made && out.len() == self.first + (2 * self.boxes.len()).saturating_sub(1);
        if known && !moved && self.first == head.len() && self.boxes.len() == boxes.len()
            && let Some(rows) = self.fit(&mut out[head.len()..], boxes, planes)
        {
            self.order.clear();
            self.order.extend_from_slice(models);
            return rows;
        }
        if known && !moved && self.first == 0 && head.is_empty()
            && (self.boxes.len() != boxes.len() || self.order != models)
            && self.resize(out, boxes, planes, models)
        {
            return std::iter::once(0..out.len()).collect();
        }
        self.order.clear();
        self.order.extend_from_slice(models);
        self.last.clear();
        if known && self.first == 0 {
            // Without a static prefix the output is exactly the previous tree.
            std::mem::swap(out, &mut self.last);
        } else if known {
            self.last.extend_from_slice(&out[self.first..]);
        }
        out.clear();
        out.extend_from_slice(head);
        self.build(out, boxes, planes, Some(models));
        (self.made, self.first) = (true, head.len());
        std::mem::swap(&mut self.sums, &mut self.new_sums);
        self.boxes.clear();
        self.boxes.extend_from_slice(boxes);
        self.seated = false;
        std::iter::once(0..out.len()).filter(|all| !all.is_empty()).collect()
    }
    /// Insert or remove a few leaves in an otherwise stable tree. Matching
    /// owner runs suggests seats only. Every matched input is still compared
    /// bitwise, even when a key recurs or a run is out of order.
    fn resize(&mut self, out: &mut Vec<BoxProxy>, boxes: &[BoxProxy], planes: usize, models: &[Model]) -> bool {
        if boxes.len() < 4096 || self.boxes.len().abs_diff(boxes.len()) > 64 || models.is_empty() || self.order.is_empty() {
            return false;
        }
        if !self.seated {
            self.seat(out);
        }
        if self.surface[0] > self.surface[1] * Self::TIRED {
            return false;
        }
        // live maps each old tree row to a new box index. As we walk
        // backwards, its high bit also records which rooms need refitting.
        const CHANGED: u32 = 1 << 31;
        let mut displaced = 0;
        let words = bytemuck::cast_slice::<BoxProxy, [u32; 12]>;
        let (prev, now_words) = (words(&self.boxes), words(boxes));
        let mut live = vec![Self::NONE; out.len()];
        let mut add = vec![];
        let (mut a, mut b) = (0, 0);
        let (mut i, mut j, mut changes) = (0, 0, 0);
        while a < self.order.len() || b < models.len() {
            let before = self.order.get(a);
            let now = models.get(b);
            let old = before.filter(|m| now.is_none_or(|n| m.key <= n.key)).map_or(0, |m| m.boxes as usize);
            let new = now.filter(|n| before.is_none_or(|m| n.key <= m.key)).map_or(0, |m| m.boxes as usize);
            changes += old.abs_diff(new);
            if old == 0 && new == 0 || changes > 64 || i + old > prev.len() || j + new > now_words.len() {
                return false;
            }
            for k in 0..old.min(new) {
                let at = self.rows[i + k] as usize;
                let changed = prev[i + k].iter().zip(&now_words[j + k]).fold(0, |t, (a, b)| t | (a ^ b)) != 0;
                // leaf() copies glow into albedo.w. Read the sequential inputs
                // here instead of probing every old leaf in tree order.
                if changed && (self.boxes[i + k].max[3] < 0.) != (boxes[j + k].max[3] < 0.) {
                    return false;
                }
                if changed && (prev[i + k][..3] != now_words[j + k][..3] || prev[i + k][4..7] != now_words[j + k][4..7]) {
                    displaced += 1;
                    if displaced > Self::refit_limit(boxes.len()) {
                        return false;
                    }
                }
                live[at] = (j + k) as u32 | if changed { CHANGED } else { 0 };
            }
            for k in old..new {
                let mut at = 0;
                // Descend toward the child whose surface grows least.
                // Keep covered and open boxes on their respective sides.
                let target = room(&boxes[j + k]);
                let covered = boxes[j + k].max[3] < 0.;
                let mut depth = 0;
                let extra = |v: &BoxProxy| {
                    let mut r = room(v);
                    let was = r.cost(1);
                    r.add(target.lo, target.hi);
                    r.cost(1) - was
                };
                while out[at].max[3] == 0. {
                    let left = at + 1;
                    let right = out[left].min[3] as usize;
                    depth += 1;
                    if depth >= DEPTH {
                        return false;
                    }
                    let choose_left = if (out[left].albedo[3] < 0.) != (out[right].albedo[3] < 0.) {
                        (out[left].albedo[3] < 0.) == covered
                    } else {
                        extra(&out[left]) <= extra(&out[right])
                    };
                    at = if choose_left { left } else { right };
                }
                if (out[at].albedo[3] < 0.) != covered {
                    return false;
                }
                add.push((at, j + k));
            }
            i += old;
            j += new;
            a += usize::from(old > 0);
            b += usize::from(new > 0);
        }
        if i != self.boxes.len() || j != boxes.len() {
            return false;
        }
        // Reject piles of insertions in one place rather than growing a
        // long chain of internal rows that wastes the ray visit budget.
        add.sort_unstable();
        if add.chunk_by(|a, b| a.0 == b.0).any(|run| run.len() > 4) {
            return false;
        }
        // Backwards preorder visits both children first. NONE means the
        // entire branch went away. A single surviving child replaces its
        // parent. A clean pair keeps its exact bounds and subtree sum.
        let count = 2 * boxes.len() - 1;
        self.last.resize(count, BoxProxy::default());
        self.rows.resize(boxes.len(), Self::NONE);
        self.marks.resize(boxes.len(), 0);
        self.above.resize(count, Self::NONE);
        self.new_sums.resize(count, 1);
        let mut at = count;
        for (old, node) in out.iter().enumerate().rev() {
            if node.max[3] == 0. {
                let (left, right) = (live[old + 1], live[out[old + 1].min[3] as usize]);
                if left == Self::NONE || right == Self::NONE {
                    live[old] = if left == right { Self::NONE } else { CHANGED };
                    self.surface[0] -= room(node).cost(1) as f64;
                } else {
                    at -= 1;
                    live[old] = (left | right) & CHANGED;
                    if live[old] == 0 {
                        let jump = at + (node.min[3] as usize - old);
                        let second = at + (out[old + 1].min[3] as usize - old);
                        self.last[at] = *node;
                        self.last[at].min[3] = jump as f32;
                        self.above[at + 1] = at as u32;
                        self.above[second] = at as u32;
                        self.new_sums[at] = self.sums[old];
                    } else {
                        self.surface[0] -= room(node).cost(1) as f64;
                        self.put_parent(at);
                    }
                }
            } else {
                if live[old] != Self::NONE {
                    at -= 1;
                    let i = (live[old] & !CHANGED) as usize;
                    if live[old] & CHANGED != 0 {
                        self.put_leaf(at, i, boxes, planes);
                    } else {
                        self.last[at] = *node;
                        self.last[at].min[3] = (at + 1) as f32;
                        self.new_sums[at] = self.sums[old];
                        self.marks[i] = self.sums[old];
                        self.rows[i] = at as u32;
                    }
                }
                // New siblings were sorted by old leaf and input index.
                while add.last().is_some_and(|k| k.0 == old) {
                    let index = add.pop().unwrap().1;
                    at -= 1;
                    self.put_leaf(at, index, boxes, planes);
                    if live[old] != Self::NONE {
                        at -= 1;
                        self.put_parent(at);
                    }
                    live[old] = CHANGED;
                }
            }
        }
        debug_assert_eq!(at, 0);
        self.above[0] = Self::NONE;
        std::mem::swap(out, &mut self.last);
        std::mem::swap(&mut self.sums, &mut self.new_sums);
        self.order.clear();
        self.order.extend_from_slice(models);
        self.boxes.clear();
        self.boxes.extend_from_slice(boxes);
        true
    }
    /// Emit a new or moved leaf and keep both its row and its mark.
    fn put_leaf(&mut self, at: usize, i: usize, boxes: &[BoxProxy], planes: usize) {
        let mut row = leaf(&boxes[i], planes);
        self.new_sums[at] = mark(&row);
        self.marks[i] = self.new_sums[at];
        self.rows[i] = at as u32;
        row.min[3] = (at + 1) as f32;
        self.last[at] = row;
    }
    /// Both children are already in the new row buffer.
    fn put_parent(&mut self, at: usize) {
        let (surface, second) = fit_row(&mut self.last, at, 0);
        self.above[at + 1] = at as u32;
        self.above[second] = at as u32;
        self.surface[0] += surface as f64;
        self.last[at].min[3] = self.last[second].min[3];
        self.last[at].albedo[1..3].fill(0.);
        self.last[at].albedo[3] = if self.last[at + 1].albedo[3] < 0. && self.last[second].albedo[3] < 0. { -1. } else { 0. };
        self.last[at].max[3] = 0.;
        // A later full recut must not copy a refitted branch.
        self.new_sums[at] = 1;
    }
    /// Let the next `follow` build everything, so that nothing before it matters.
    pub fn forget(&mut self) {
        self.made = false;
        self.models.clear();
        self.turn = 0;
    }
    /// Put the boxes that changed into their rows and fit the rooms above them. `None` if it is
    /// time for new cuts.
    fn fit(&mut self, tree: &mut [BoxProxy], boxes: &[BoxProxy], planes: usize) -> Option<Vec<Range<usize>>> {
        let words = bytemuck::cast_slice::<BoxProxy, [u32; 12]>;
        let differ = |(a, b): (&[u32; 12], &[u32; 12])| a.iter().zip(b).fold(0, |k, (a, b)| k | a ^ b) != 0;
        let changed: Vec<usize> = words(boxes).iter().zip(words(&self.boxes)).enumerate().filter(|v| differ(v.1)).map(|v| v.0).collect();
        if changed.is_empty() {
            return Some(vec![]);
        }
        if changed.len() > Self::refit_limit(boxes.len()) {
            return None;
        }
        if !self.seated {
            self.seat(tree);
        }
        if self.surface[0] > self.surface[1] * Self::TIRED {
            return None;
        }
        // Covered boxes stand apart from the others.
        let covered = |v: &BoxProxy| v.albedo[3] < 0.;
        if changed.iter().any(|&i| covered(&leaf(&boxes[i], planes)) != covered(&tree[self.rows[i] as usize])) {
            return None;
        }
        // If many leaves moved their ancestors span most of the tree.
        // A reverse scan visits the children before their parents without
        // sorting thousands of scattered row indices. Return the contiguous
        // dynamic range, leaving the static prefix untouched.
        let dense = boxes.len() >= 4096 && changed.len() > boxes.len() / 8;
        self.touched.clear();
        for &i in &changed {
            let at = self.rows[i] as usize;
            let mut row = leaf(&boxes[i], planes);
            (self.boxes[i], self.marks[i], self.sums[at]) = (boxes[i], mark(&row), mark(&row));
            row.min[3] = tree[at].min[3];
            tree[at] = row;
            if dense {
                self.sums[self.above[at] as usize] = 0;
            } else {
                self.touched.push(at as u32);
            }
        }
        if dense {
            for at in (0..tree.len()).rev() {
                if self.sums[at] != 0 || tree[at].max[3] != 0. {
                    continue;
                }
                let old = f64::from(room(&tree[at]).cost(1));
                self.surface[0] += f64::from(fit_row(tree, at, self.first).0) - old;
                self.sums[at] = 1;
                if at != 0 {
                    self.sums[self.above[at] as usize] = 0;
                }
            }
            return Some(std::iter::once(self.first..self.first + tree.len()).collect());
        }
        let leaves = self.touched.len();
        for k in 0..leaves {
            let mut at = self.above[self.touched[k] as usize];
            // The sign that a row is in the list already is a number that no sum has.
            while at != Self::NONE && self.sums[at as usize] != 0 {
                self.sums[at as usize] = 0;
                self.touched.push(at);
                at = self.above[at as usize];
            }
        }
        // Use one ordering for both passes. Reverse order puts each inner
        // row after its children. Leaves already hold their new values.
        self.touched.sort_unstable();
        for &at in self.touched.iter().rev() {
            let at = at as usize;
            if tree[at].max[3] != 0. {
                continue;
            }
            let old = f64::from(room(&tree[at]).cost(1));
            self.surface[0] += f64::from(fit_row(tree, at, self.first).0) - old;
            // Not zero, so that the next change finds it, and not the sum of what is below, so
            // that new cuts don't copy it.
            self.sums[at] = 1;
        }
        let mut runs: Vec<Range<usize>> = vec![];
        for &at in &self.touched {
            let at = self.first + at as usize;
            match runs.last_mut() {
                // Writing the rows between two that changed is cheaper than another write.
                Some(run) if at < run.end + Self::APART => run.end = at + 1,
                _ => runs.push(at..at + 1),
            }
        }
        Some(runs)
    }
    /// Find the row of each box and the row above each row.
    fn seat(&mut self, tree: &[BoxProxy]) {
        self.above.clear();
        self.above.resize(tree.len(), Self::NONE);
        let mut known = vec![false; tree.len()];
        // A copied subtree doesn't name the box at each leaf. Group its boxes by
        // mark, using their vacant row slots as links. Walking backwards puts the
        // lowest input index first, even when several boxes have the same mark.
        let missing = self.rows.iter().filter(|&&at| at == Self::NONE).count();
        let mut first = HashMap::with_capacity(missing);
        for (i, row) in self.rows.iter_mut().enumerate().rev() {
            if *row == Self::NONE {
                *row = first.insert(self.marks[i], i as u32).unwrap_or(Self::NONE);
            } else {
                known[*row as usize] = true;
            }
        }
        let (mut open, mut surface) = (Vec::<(u32, usize)>::new(), 0.);
        for (at, v) in tree.iter().enumerate() {
            while open.last().is_some_and(|o| o.1 <= at) {
                open.pop();
            }
            self.above[at] = open.last().map_or(Self::NONE, |o| o.0);
            if v.max[3] == 0. {
                open.push((at as u32, v.min[3] as usize - self.first));
                surface += f64::from(room(v).cost(1));
            } else if !known[at] {
                // Rows arrive in order. Pair equal marks as sorting both lists
                // by (mark, row) and (mark, input) would, without either sort.
                let i = first.get_mut(&self.sums[at]).expect("copied leaf has an input");
                *i = std::mem::replace(&mut self.rows[*i as usize], at as u32);
            }
        }
        debug_assert!(first.values().all(|&i| i == Self::NONE));
        self.surface = [surface; 2];
        self.seated = true;
    }
    /// Fit the tree of every model that moved, or cut it if it is new, has another number of boxes
    /// or has its turn. Adds one item for each, and one for each box without such a tree.
    fn gather(&mut self, boxes: &[BoxProxy], planes: usize, models: &[Model]) {
        let mut old: HashMap<u32, Own> = self.models.drain(..).map(|v| (v.key, v)).collect();
        self.turn = (self.turn + 1) % Own::TURNS;
        // Most street props have only one box. Append consecutive boxes
        // together, stopping only where an owner's tree replaces them.
        let alone = |i: usize| Item::new((&boxes[i], i as u32));
        let (mut start, mut plain) = (0, 0);
        for model in models {
            let of = start..start + model.boxes as usize;
            if model.boxes < Own::LEAST {
                start = of.end;
                continue;
            }
            let (known, mut own) = old.remove(&model.key).filter(|v| v.seats.len() == of.len()).map_or((false, Own::default()), |v| (true, v));
            (own.key, own.start) = (model.key, start);
            let (part, marks) = (&boxes[of.clone()], &self.marks[of.clone()]);
            let covered = part.iter().filter(|v| v.max[3] < 0.).count();
            let whole = covered == 0 || covered == part.len();
            if !known || self.models.len() % Own::TURNS == self.turn || !own.loose && !whole {
                own.cut(part, planes, marks);
            } else if !own.loose && own.sums[0] != marks.iter().fold(0, |sum: u64, v| sum.wrapping_add(*v)) {
                own.fit(part, planes, marks);
            }
            if !own.loose {
                self.items.extend((plain..start).map(alone));
                self.items.push(Item { count: model.boxes, ..Item::new((&own.rows[0], (boxes.len() + self.models.len()) as u32)) });
                plain = of.end;
            }
            self.models.push(own);
            start = of.end;
        }
        self.items.extend((plain..boxes.len()).map(alone));
        self.marks.extend(self.models.iter().map(|v| v.sums.first().copied().unwrap_or(0)));
    }
    /// Without `models` nothing is kept for a next call.
    fn build(&mut self, out: &mut Vec<BoxProxy>, boxes: &[BoxProxy], planes: usize, models: Option<&[Model]>) {
        self.items.clear();
        self.marks.clear();
        self.new_sums.clear();
        self.rows.clear();
        if boxes.is_empty() {
            return;
        }
        if let Some(models) = models {
            self.marks.extend(boxes.iter().map(|v| mark(&leaf(v, planes))));
            self.rows.resize(boxes.len(), Self::NONE);
            self.gather(boxes, planes, models);
        } else {
            self.items.extend(boxes.iter().zip(0..).map(Item::new));
        }
        // Covered boxes stand on the right of the root, so that traced rays skip them in one step.
        let mut open = 0;
        for i in 0..self.items.len() {
            let at = self.items[i].index as usize;
            if boxes.get(at).map_or_else(|| self.models[at - boxes.len()].rows[0].albedo[3] >= 0., |v| v.max[3] >= 0.) {
                if i != open {
                    self.items.swap(i, open);
                }
                open += 1;
            }
        }
        let cut = (open > 0 && open < self.items.len()).then_some(open);
        let all = Around::of(&self.items);
        out.reserve(2 * boxes.len());
        let head = out.len();
        let mut walk = Walk { out, head, boxes, planes, marks: &self.marks, own: &self.models, last: &self.last, first: self.first, old: &self.sums, sums: &mut self.new_sums, seats: &mut self.rows };
        let sum = walk.sum(&self.items);
        walk.node(&mut self.items, all, cut, 0, sum, (!self.last.is_empty()).then_some(0));
    }
}
/// The row of a box, but for the row that follows it.
fn leaf(v: &BoxProxy, planes: usize) -> BoxProxy {
    let ([a, b, c, tag], [d, e, f, glow], [red, green, blue, solid]) = (v.min, v.max, v.albedo);
    let tag = -tag;
    let solid = if tag >= 2. && tag <= planes as f32 + 1. && tag.fract() == 0. {
        tag
    } else if solid < 0. {
        (-solid).clamp(1e-5, 1.)
    } else {
        1.
    };
    let ground = if v.albedo[3] == BoxProxy::GROUND { 0.5 } else { 0. };
    BoxProxy { min: [a, b, c, 0.], max: [d, e, f, solid + ground], albedo: [red, green, blue, glow] }
}
fn mark(row: &BoxProxy) -> u64 {
    let words: [u64; 6] = bytemuck::pod_read_unaligned(bytemuck::bytes_of(row));
    words.iter().fold(0x9e37_79b9_7f4a_7c15, |k, v| {
        let k = (k ^ v).wrapping_mul(0xff51_afd7_ed55_8ccd);
        k ^ k >> 32
    })
}
fn room(row: &BoxProxy) -> Room {
    let ([a, b, c, _], [d, e, f, _]) = (row.min, row.max);
    Room { lo: [a, b, c], hi: [d, e, f] }
}
/// Let an inner row bound the two below it, in a tree that starts at `first`. Answers with its
/// surface and the second of the two.
fn fit_row(tree: &mut [BoxProxy], at: usize, first: usize) -> (f32, usize) {
    let second = tree[at + 1].min[3] as usize - first;
    let (mut all, b) = (room(&tree[at + 1]), room(&tree[second]));
    all.add(b.lo, b.hi);
    tree[at].min[..3].copy_from_slice(&all.lo);
    tree[at].max[..3].copy_from_slice(&all.hi);
    tree[at].albedo[0] = ground_below(&tree[at + 1], &tree[second]);
    (all.cost(1), second)
}
/// The red of an inner row over these two.
fn ground_below(a: &BoxProxy, b: &BoxProxy) -> f32 {
    let has = |v: &BoxProxy| if v.max[3] == 0. { v.albedo[0] > 0. } else { v.max[3] > 1. && v.max[3].fract() > 0.25 };
    f32::from(has(a) || has(b))
}
struct Walk<'a> {
    out: &'a mut Vec<BoxProxy>,
    /// Where the tree starts in it.
    head: usize,
    boxes: &'a [BoxProxy],
    planes: usize,
    /// Empty when no later frame asks for this tree.
    marks: &'a [u64],
    own: &'a [Own],
    last: &'a [BoxProxy],
    first: usize,
    old: &'a [u64],
    sums: &'a mut Vec<u64>,
    /// The row of each box.
    seats: &'a mut [u32],
}
impl Walk<'_> {
    fn sum(&self, items: &[Item]) -> u64 {
        if self.marks.is_empty() {
            return 0;
        }
        items.iter().fold(0, |sum, v| sum.wrapping_add(self.marks[v.index as usize]))
    }
    /// Add the rows of `items`, whose marks add up to `sum`. Row `at` of the last frame may have
    /// had the same. Answers whether all of them are covered.
    fn node(&mut self, items: &mut [Item], around: Around, cut: Option<usize>, depth: u32, sum: u64, at: Option<usize>) -> bool {
        let start = self.out.len();
        if let [one] = items
            && let Some(own) = (one.index as usize).checked_sub(self.boxes.len())
        {
            let own = &self.own[own];
            self.out.extend(own.rows.iter().map(|v| {
                let mut v = *v;
                v.min[3] += start as f32;
                v
            }));
            self.sums.extend_from_slice(&own.sums);
            for (seat, at) in self.seats[own.start..].iter_mut().zip(&own.seats) {
                *seat = (start - self.head) as u32 + at;
            }
            return own.rows[0].albedo[3] < 0.;
        }
        if let [one] = items {
            let mut row = leaf(&self.boxes[one.index as usize], self.planes);
            row.min[3] = (start + 1) as f32;
            self.out.push(row);
            if !self.marks.is_empty() {
                self.sums.push(sum);
                self.seats[one.index as usize] = (start - self.head) as u32;
            }
            return row.albedo[3] < 0.;
        }
        let after = |at: usize| self.last[at].min[3] as usize - self.first;
        if let Some(at) = at.filter(|&at| self.old[at] == sum) {
            let by = start as f32 - (self.first + at) as f32;
            let rows = at..after(at);
            self.sums.extend_from_slice(&self.old[rows.clone()]);
            self.out.extend(self.last[rows].iter().map(|v| {
                let mut v = *v;
                v.min[3] += by;
                v
            }));
            return self.last[at].albedo[3] < 0.;
        }
        let old = at.filter(|&at| self.last[at].max[3] == 0.).map(|at| (at + 1, after(at + 1)));
        if !self.marks.is_empty() {
            self.sums.push(sum);
        }
        let Room { lo: [a, b, c], hi: [d, e, f] } = around.boxes;
        self.out.push(BoxProxy { min: [a, b, c, 0.], max: [d, e, f, 0.], albedo: [0.; 4] });
        let best = if cut.is_none() && depth < DEPTH { split(items, &around.mids) } else { None };
        let (k, left, right) = best.unwrap_or_else(|| {
            let k = cut.unwrap_or_else(|| {
                let [x, y, z] = around.boxes.size();
                let axis = if x > y && x > z { 0 } else if y > z { 1 } else { 2 };
                let k = items.len() / 2;
                items.select_nth_unstable_by(k, |a, b| a.mid[axis].total_cmp(&b.mid[axis]));
                k
            });
            (k, Around::of(&items[..k]), Around::of(&items[k..]))
        });
        let (a, b) = items.split_at_mut(k);
        // Adding up the smaller half gives both.
        let few = self.sum(if a.len() < b.len() { a } else { b });
        let many = sum.wrapping_sub(few);
        let (p, q) = if a.len() < b.len() { (few, many) } else { (many, few) };
        let p = self.node(a, left, None, depth + 1, p, old.map(|v| v.0));
        let second = self.out.len();
        let q = self.node(b, right, None, depth + 1, q, old.map(|v| v.1));
        let end = self.out.len() as f32;
        let red = ground_below(&self.out[start + 1], &self.out[second]);
        let row = &mut self.out[start];
        row.min[3] = end;
        row.albedo[0] = red;
        if p && q {
            row.albedo[3] = -1.;
        }
        p && q
    }
}
/// Sort `items` into two halves where the surface area costs least.
fn split(items: &mut [Item], mids: &Room) -> Option<(usize, Around, Around)> {
    if items.len() < 4 {
        return None;
    }
    let scale = mids.size().map(|v| if v > 1e-6 { BINS as f32 / v } else { 0. });
    let mut bins = [[Bin { room: Room::EMPTY, count: 0 }; BINS]; 3];
    // A bit per bin with boxes. Most nodes have few.
    let (mut used, mut total) = ([0u32; 3], 0);
    for v in items.iter_mut() {
        for a in 0..3 {
            // An axis without extent has all in its first bin, and so no cut.
            let k = (((v.mid[a] - mids.lo[a]) * scale[a]) as u32).min(BINS as u32 - 1);
            v.bins[a] = k as u8;
            used[a] |= 1 << k;
            let bin = &mut bins[a][k as usize];
            bin.room.add(v.room.lo, v.room.hi);
            bin.count += v.count;
        }
        total += v.count;
    }
    let (mut best, mut chosen) = (f32::INFINITY, None);
    for a in 0..3 {
        let mut after = [Room::EMPTY; BINS];
        let (mut room, mut left) = (Room::EMPTY, used[a]);
        while left != 0 {
            let k = left.ilog2() as usize;
            left ^= 1 << k;
            room.add(bins[a][k].room.lo, bins[a][k].room.hi);
            after[k] = room;
        }
        let (mut room, mut count, mut left) = (Room::EMPTY, 0, used[a]);
        while left != 0 {
            let k = left.trailing_zeros() as usize;
            left &= left - 1;
            if left == 0 {
                break;
            }
            room.add(bins[a][k].room.lo, bins[a][k].room.hi);
            count += bins[a][k].count;
            let rest = after[left.trailing_zeros() as usize];
            let cost = room.cost(count) + rest.cost(total - count);
            if cost < best {
                best = cost;
                chosen = Some((a, k as u8, room, rest));
            }
        }
    }
    let (axis, last, a, b) = chosen?;
    let mut mids = [Room::EMPTY; 2];
    let mut left = 0;
    for i in 0..items.len() {
        let v = &items[i];
        let right = v.bins[axis] > last;
        mids[usize::from(right)].add(v.mid, v.mid);
        if !right {
            items.swap(i, left);
            left += 1;
        }
    }
    Some((left, Around { boxes: a, mids: mids[0] }, Around { boxes: b, mids: mids[1] }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Dice, Vec3};

    fn cloud(rng: &mut Dice, n: usize) -> Vec<BoxProxy> {
        (0..n)
            .map(|i| {
                let c = Vec3::new(rng.f(-9., 9.), rng.f(0., 2.), rng.f(-3., 3.));
                let r = Vec3::new(rng.f(0.1, 4.), rng.f(0.04, 0.38), rng.f(0.05, 0.7));
                BoxProxy::bounds(c - r, c + r, Vec3::ONE, 0, i as f32)
            })
            .collect()
    }
    fn cut(boxes: &[BoxProxy]) -> Option<Vec<u32>> {
        let mut items: Vec<_> = boxes.iter().zip(0..).map(Item::new).collect();
        let mids = Around::of(&items).mids;
        let (k, a, b) = split(&mut items, &mids)?;
        for (half, of) in [(&items[..k], a), (&items[k..], b)] {
            let real = Around::of(half);
            assert_eq!([real.boxes.lo, real.boxes.hi, real.mids.lo, real.mids.hi], [of.boxes.lo, of.boxes.hi, of.mids.lo, of.mids.hi]);
        }
        Some(items[..k].iter().map(|v| v.index).collect())
    }
    #[test]
    fn surface_split_preserves_every_tag_and_hit_for_oblique_rays() {
        let mut rng = Dice::new(419);
        let mut data = cloud(&mut rng, 512);
        for (i, v) in data.iter_mut().enumerate() {
            v.min[3] = -((i + 2) as f32);
            if i % 3 == 0 {
                *v = v.ground();
            }
        }
        // A static prefix already occupies some rows. Escape addresses
        // and private plane tags must stay absolute after permutation.
        let mut hierarchy = vec![BoxProxy::default(); 15];
        flatten(&mut hierarchy, &data, data.len());
        assert_eq!(hierarchy.len(), 15 + 2 * data.len() - 1);
        let mut leaves = 0;
        for (i, n) in hierarchy.iter().enumerate().skip(15) {
            let end = n.min[3] as usize;
            assert!(end > i && end <= hierarchy.len());
            if n.max[3] >= 2. {
                assert_eq!(end, i + 1);
                let ground = if n.albedo[3] % 3. == 0. { 0.5 } else { 0. };
                assert_eq!(n.max[3], n.albedo[3] + 2. + ground);
                leaves += 1
            } else {
                let ground = hierarchy[i..end].iter().any(|n| n.max[3] >= 2. && n.max[3].fract() == 0.5);
                assert_eq!(n.albedo[0], f32::from(ground));
            }
        }
        assert_eq!(leaves, data.len());
        for _ in 0..256 {
            let o = Vec3::new(rng.f(-14., 14.), rng.f(-4., 5.), rng.f(-14., 14.));
            let inv = (Vec3::new(rng.f(-10., 10.), rng.f(0., 2.), rng.f(-4., 4.)) - o).recip();
            let hit = |p: &BoxProxy| {
                let a = (Vec3::from_slice(&p.min) - o) * inv;
                let b = (Vec3::from_slice(&p.max) - o) * inv;
                a.min(b).max_element().max(0.) <= a.max(b).min_element().min(1.)
            };
            let expected: Vec<_> = data.iter().filter(|n| hit(n)).map(|n| n.max[3] as usize).collect();
            let mut actual = vec![];
            let mut i = 15;
            while i < hierarchy.len() {
                let item = &hierarchy[i];
                if !hit(item) {
                    i = item.min[3] as usize;
                    continue;
                }
                if item.max[3] > 0. {
                    actual.push(item.albedo[3] as usize);
                }
                i += 1;
            }
            actual.sort_unstable();
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn keeps_a_small_edge_cluster_separate_until_the_last_four_leaves() {
        let mut boxes = [BoxProxy::bounds(Vec3::ZERO, Vec3::ONE, Vec3::ONE, 1, 0.); 4];
        boxes[1] = BoxProxy::bounds(Vec3::splat(10.), Vec3::splat(11.), Vec3::ONE, 1, 0.);
        assert_eq!(cut(&boxes).unwrap(), [0, 2, 3]);
        assert_eq!(cut(&boxes[1..]), None);
    }

    #[test]
    fn split_dense_group_without_mixing_ends() {
        let box_at = |x: f32| BoxProxy::bounds(Vec3::splat(x), Vec3::splat(x + 1.), Vec3::ONE, 1, 0.);
        let v: [_; 64] = std::array::from_fn(|i| box_at(if i % 4 == 0 { 9. } else { 1. }));
        let left = cut(&v).unwrap();
        assert!(left.len() == 48 && left.iter().all(|i| i % 4 != 0));
        assert_eq!(cut(&[box_at(9.); 16]), None);
    }

    /// Some rays give up after a number of steps, and probes leave boxes in the order of the
    /// tree, so another order is another picture.
    #[test]
    fn the_order_of_the_rows_stays() {
        let mut rng = Dice::new(7);
        let mut data = cloud(&mut rng, 700);
        for i in 0..data.len() {
            match i % 7 {
                // Some boxes stand in the same place, and some around the same point.
                0 => data[i] = data[i / 2],
                1 => (0..3).for_each(|a| (data[i].min[a], data[i].max[a]) = (data[i / 3].min[a] - 1., data[i / 3].max[a] + 1.)),
                2 | 3 => data[i].max[3] = -1. - data[i].max[3],
                4 => data[i].albedo[3] = -0.4,
                5 => data[i].min[3] = -((2 + i) as f32),
                _ => {}
            }
        }
        let mut rows = vec![BoxProxy::default(); 3];
        flatten(&mut rows, &data, 500);
        let order = rows.iter().fold(0u64, |k, v| k.rotate_left(5) ^ mark(v));
        assert_eq!((rows.len(), order), (1402, 9_590_342_207_631_276_060));
    }

    /// The rows of a tree, checked: links lead on, rooms fit exactly, and the leaves are the boxes.
    fn sound(rows: &[BoxProxy], head: usize, boxes: &[BoxProxy]) {
        let mut open = vec![rows.len()];
        let mut leaves = vec![];
        for (at, v) in rows.iter().enumerate().skip(head) {
            while open.last() == Some(&at) {
                open.pop();
            }
            let after = v.min[3] as usize;
            assert!(after > at && after <= *open.last().unwrap());
            if v.max[3] != 0. {
                assert_eq!(after, at + 1);
                leaves.push(mark(&BoxProxy { min: [v.min[0], v.min[1], v.min[2], 0.], ..*v }));
                continue;
            }
            let (a, b) = (&rows[at + 1], &rows[rows[at + 1].min[3] as usize]);
            assert!((0..3).all(|k| v.min[k] == a.min[k].min(b.min[k]) && v.max[k] == a.max[k].max(b.max[k])));
            assert_eq!(v.albedo[3] < 0., a.albedo[3] < 0. && b.albedo[3] < 0.);
            assert_eq!(v.albedo[0], f32::from(rows[at + 1..after].iter().any(|v| v.max[3] == 1.5)));
            open.push(after);
        }
        let mut all: Vec<_> = boxes.iter().map(|v| mark(&leaf(v, 0))).collect();
        leaves.sort_unstable();
        all.sort_unstable();
        assert!(leaves == all);
    }

    #[test]
    fn copied_leaves_assign_equal_marks_in_input_order_without_moving_known_rows() {
        let box_at = |x| BoxProxy::bounds(Vec3::splat(x), Vec3::splat(x + 1.), Vec3::ONE, 1, 0.);
        let boxes = [4., 2., 4., 4., 2., 4., 9.].map(box_at);
        let (mut tree, mut rows) = (BoxTree::default(), vec![]);
        tree.follow(&mut rows, &[], false, &boxes, 0, &[]);
        let mut expected = tree.rows.clone();
        for group in [&[0, 3, 5][..], &[1, 4], &[6]] {
            let mut leaves: Vec<_> = group.iter().map(|&i| tree.rows[i]).collect();
            leaves.sort_unstable();
            for (&i, row) in group.iter().zip(leaves) {
                tree.rows[i] = BoxTree::NONE;
                expected[i] = row;
            }
        }
        tree.seat(&rows);
        assert_eq!(tree.rows, expected);
    }

    #[test]
    fn a_coverage_change_during_sparse_removal_recuts_the_root() {
        let mut boxes = cloud(&mut Dice::new(49), 4120);
        let mut models: Vec<_> = (0..boxes.len()).map(|k| Model { key: k as u32, boxes: 1 }).collect();
        let (mut tree, mut nodes) = (BoxTree::default(), vec![]);
        tree.follow(&mut nodes, &[], false, &boxes, 0, &models);
        boxes.remove(1);
        models.remove(1);
        boxes[4].max[3] = -1.;
        tree.follow(&mut nodes, &[], false, &boxes, 0, &models);
        assert!(!tree.seated);
        let covered = nodes[1].min[3] as usize;
        assert_eq!(nodes[covered].albedo[3], -1.);
        assert_eq!(covered + 1, nodes.len());
        sound(&nodes, 0, &boxes);
    }

    #[test]
    fn dense_motion_refits_fixed_and_changing_counts_then_accepts_sparse_edits() {
        for prefix in [0, 5] {
            let mut rng = Dice::new(35);
            let mut boxes = cloud(&mut rng, 6_000);
            let head = vec![BoxProxy::default(); prefix];
            let mut models: Vec<_> = (0..boxes.len()).map(|key| Model { key: key as u32, boxes: 1 }).collect();
            let (mut tree, mut nodes) = (BoxTree::default(), vec![]);
            tree.follow(&mut nodes, &head, false, &boxes, 0, &models);
            let mut card = nodes.clone();
            for frame in 0..7 {
                if prefix == 0 {
                    if frame == 1 {
                        models.remove(41);
                        boxes.remove(41);
                    } else if frame == 3 {
                        models.push(Model { key: 6_000, boxes: 1 });
                        boxes.extend(cloud(&mut rng, 1));
                    }
                }
                for b in boxes.iter_mut().step_by(if frame == 6 { 200 } else { 3 }) {
                    b.min[0] += 0.015;
                    b.max[0] += 0.015;
                }
                let writes = tree.follow(&mut nodes, &head, false, &boxes, 0, &models);
                assert!(tree.seated, "a third of the scene moving together should keep the tree");
                sound(&nodes, prefix, &boxes);
                card.resize(nodes.len(), BoxProxy::default());
                for range in writes {
                    assert!(range.start >= prefix);
                    card[range.clone()].copy_from_slice(&nodes[range]);
                }
                assert!(bytemuck::cast_slice::<_, u32>(&card) == bytemuck::cast_slice::<_, u32>(&nodes));
            }
            // A coverage boundary is still a hard barrier to refitting.
            for b in boxes.iter_mut().step_by(3) {
                b.min[0] -= 0.015;
                b.max[0] -= 0.015;
            }
            boxes[0].max[3] = -1. - boxes[0].max[3];
            tree.follow(&mut nodes, &head, false, &boxes, 0, &models);
            assert!(!tree.seated);
            sound(&nodes, prefix, &boxes);
        }
    }

    #[test]
    fn a_sparse_edit_keeps_the_tree_dense_and_ready_for_the_next_refit() {
        let mut rng = Dice::new(61);
        let mut boxes = cloud(&mut rng, 4200);
        let mut models: Vec<_> = (0..boxes.len()).map(|k| Model { key: 2 * k as u32, boxes: 1 }).collect();
        for (i, b) in boxes.iter_mut().enumerate() {
            if i % 5 == 0 { b.max[3] = -1. - b.max[3]; }
            if i % 7 == 0 { *b = b.ground(); }
        }
        let (mut tree, mut nodes) = (BoxTree::default(), vec![]);
        tree.follow(&mut nodes, &[], false, &boxes, 0, &models);
        for step in 0..16 {
            let first = 8 + 17 * step;
            let removed = if step % 2 == 0 { 4 } else { 1 };
            boxes.drain(first..first + removed);
            models.drain(first..first + removed);
            for i in 0..2 {
                let k = 900 + 37 * step + i * 9;
                boxes.insert(k, boxes[k]);
                models.insert(k, Model { key: models[k].key - 1, boxes: 1 });
            }
            let writes = tree.follow(&mut nodes, &[], false, &boxes, 0, &models);
            assert_eq!(writes, [0..nodes.len()]);
            assert!(tree.seated, "a sparse edit should keep the existing seats");
            assert_eq!(nodes.len(), 2 * boxes.len() - 1);
            sound(&nodes, 0, &boxes);
            for (at, v) in nodes.iter().enumerate().filter(|(_, v)| v.max[3] == 0.) {
                assert_eq!(tree.above[at + 1], at as u32);
                assert_eq!(tree.above[nodes[at + 1].min[3] as usize], at as u32);
                assert!(v.min[3] as usize > at + 2);
            }
            for (i, row) in tree.rows.iter().enumerate() {
                assert_eq!(tree.sums[*row as usize], mark(&leaf(&boxes[i], 0)));
            }
            for b in boxes.iter_mut().skip(step).step_by(79) {
                b.min[0] -= 0.01;
            }
            tree.follow(&mut nodes, &[], false, &boxes, 0, &models);
            sound(&nodes, 0, &boxes);
        }
    }

    #[test]
    fn a_followed_tree_fits_what_moved_and_reports_it() {
        let mut rng = Dice::new(5);
        let mut data = cloud(&mut rng, 4000);
        data.iter_mut().step_by(4).for_each(|v| v.max[3] = -1. - v.max[3]);
        // Two boxes that are the same.
        data[7] = data[1500];
        // The ground, in one corner.
        data.iter_mut().filter(|v| v.min[0] < -8. && v.min[2] < -1.).for_each(|v| *v = v.ground());
        let head = vec![BoxProxy::default(); 9];
        let words = |v: &[BoxProxy]| bytemuck::cast_slice::<_, [u32; 12]>(v).to_vec();
        let (mut tree, mut rows, mut card) = (BoxTree::default(), vec![], vec![]);
        let mut anew = 0;
        for frame in 0..60 {
            match frame % 10 {
                // A few, one of them far away.
                1..=6 => data.iter_mut().skip(frame).step_by(300).for_each(|v| {
                    let by = rng.f(-0.4, 0.4) * if v.min[1] > 0.5 { 9. } else { 1. };
                    (v.min[2], v.max[2]) = (v.min[2] + by, v.max[2] + by);
                }),
                // Another colour and opacity, one more, and one that is covered now.
                7 => (data[frame].albedo[0], data[2 * frame].albedo[3]) = (0.5, -0.25),
                8 => data.extend(cloud(&mut rng, 1)),
                9 => data[frame].max[3] = -1. - data[frame].max[3],
                _ => {}
            }
            let changed = tree.follow(&mut rows, &head, false, &data, 0, &[]);
            sound(&rows, head.len(), &data);
            // Those ranges are all that the graphics card needs.
            card.resize(rows.len(), [0; 12]);
            for r in &changed {
                card[r.clone()].copy_from_slice(&words(&rows[r.clone()]));
            }
            assert!(card == words(&rows), "frame {frame}");
            assert!(frame == 0 || frame % 10 != 0 || changed.is_empty());
            anew += changed.iter().any(|r| r.start == 0) as usize;
        }
        // At the start, for one more box, for one that is covered, and when the rooms got large.
        assert!((13..30).contains(&anew), "{anew}");
        // Nothing at all is a tree too.
        for r in [1, 0] {
            assert_eq!(tree.follow(&mut rows, &head, false, &[], 0, &[]).len(), r);
        }
    }

    #[test]
    fn a_followed_tree_is_the_one_built_anew() {
        let mut rng = Dice::new(11);
        let mut data = cloud(&mut rng, 3000);
        data.iter_mut().step_by(3).for_each(|v| v.max[3] = -1. - v.max[3]);
        let (mut tree, mut rows) = (BoxTree::default(), vec![]);
        for frame in 0..12 {
            // The rows of the level before it grow and shrink. Some boxes move, come and go.
            let head = vec![BoxProxy::default(); [5, 5, 9, 2][frame % 4]];
            let mut fresh = head.clone();
            for v in data.iter_mut().skip(frame).step_by(40) {
                let by = rng.f(-0.1, 0.1);
                (v.min[0], v.max[0]) = (v.min[0] + by, v.max[0] + by);
            }
            if frame % 3 == 2 {
                data.drain(..20 * frame);
                data.extend(cloud(&mut rng, 50));
                data.swap(3, 1000);
            }
            tree.follow(&mut rows, &head, true, &data, 0, &[]);
            flatten(&mut fresh, &data, 0);
            assert!(bytemuck::cast_slice::<_, u32>(&rows) == bytemuck::cast_slice::<_, u32>(&fresh), "frame {frame}");
        }
        // What did not change is a copy: a mark in the rows of the last frame shows again.
        let mut shown = |tree: &mut BoxTree, data: &[BoxProxy]| {
            rows.iter_mut().for_each(|v| v.albedo[0] = 7.);
            tree.follow(&mut rows, &[], true, data, 0, &[]);
            rows.iter().filter(|v| v.albedo[0] == 7.).count()
        };
        data[0].min[1] -= 0.01;
        assert!((data.len()..2 * data.len() - 1).contains(&shown(&mut tree, &data)));
        tree.forget();
        assert_eq!(shown(&mut tree, &data), 0);
    }

    /// People of 70 boxes who walk through each other on a square of 60 m, `t` seconds in.
    fn crowd(people: usize, t: f32) -> Vec<BoxProxy> {
        let mut rng = Dice::new(3);
        let limbs: Vec<_> = (0..70).map(|_| [rng.f(-0.3, 0.3), rng.f(0.1, 1.8), rng.f(-0.2, 0.2), rng.f(0.03, 0.12), rng.f(0., 0.35), rng.f(0., 6.)]).collect();
        let mut out = vec![];
        for i in 0..people {
            let speed = if i % 2 == 0 { [1.4, 0.1] } else { [-1.3, 0.2] };
            let [x, z] = speed.map(|v| (rng.f(0., 60.) + v * t).rem_euclid(60.));
            let step = rng.f(0., 6.);
            out.extend(limbs.iter().map(|&[a, b, c, r, swing, from]| {
                let s = swing * (t * 6. + step + from).sin();
                let at = Vec3::new(x + a + s, b + 0.1 * s, z + c);
                BoxProxy::bounds(at - Vec3::splat(r), at + Vec3::splat(r), Vec3::ONE, 0, i as f32)
            }));
        }
        out
    }
    /// The rows that a ray reads on average, and the boxes that all of them meet.
    fn reads(rows: &[BoxProxy], rays: u32) -> (f32, u32) {
        let (mut rng, mut read, mut met) = (Dice::new(1), 0, 0);
        for _ in 0..rays {
            let o = Vec3::new(rng.f(0., 60.), rng.f(0.2, 3.), rng.f(0., 60.));
            let inv = (Vec3::new(rng.f(-1., 1.), rng.f(-0.5, 0.5), rng.f(-1., 1.)).normalize() * 30.).recip();
            let mut i = 0;
            while i < rows.len() {
                read += 1;
                let [a, b] = [&rows[i].min, &rows[i].max].map(|v| (Vec3::from_slice(v) - o) * inv);
                if a.min(b).max_element().max(0.) > a.max(b).min_element().min(1.) {
                    i = rows[i].min[3] as usize;
                    continue;
                }
                met += u32::from(rows[i].max[3] != 0.);
                i += 1;
            }
        }
        (read as f32 / rays as f32, met)
    }
    #[test]
    fn a_crowd_keeps_its_trees() {
        let (mut tree, mut rows, mut card) = (BoxTree::default(), vec![], vec![]);
        let words = |v: &[BoxProxy]| bytemuck::cast_slice::<_, [u32; 12]>(v).to_vec();
        for frame in 0..80usize {
            // In some frames hardly anybody moves.
            let still = frame % 20 == 19;
            let mut data = crowd(60, (frame - usize::from(still)) as f32 / 60.);
            // One model whose boxes are far apart follows, a tiny one, and boxes of none.
            data.extend(crowd(33, 0.).iter().step_by(70));
            data.extend(cloud(&mut Dice::new(9), 50));
            let mut models: Vec<_> = (0..60).map(|key| Model { key, boxes: 70 }).chain([Model { key: 99, boxes: 30 }, Model { key: 98, boxes: 3 }]).collect();
            // Somebody leaves, one is covered for a while, wholly or in part, and one loses a hand.
            if frame > 20 {
                data.drain(700..770);
                models.remove(10);
            }
            if (30..50).contains(&frame) {
                data[..if frame < 40 { 70 } else { 30 }].iter_mut().for_each(|v| v.max[3] = -1. - v.max[3]);
            }
            if frame > 60 {
                data.drain(80..83);
                models[1].boxes = 67;
            }
            if still {
                data[..70].iter_mut().for_each(|v| v.min[1] -= 0.01);
            }
            for r in tree.follow(&mut rows, &[], false, &data, 0, &models) {
                card.resize(rows.len(), [0; 12]);
                card[r.clone()].copy_from_slice(&words(&rows[r]));
            }
            card.truncate(rows.len());
            sound(&rows, 0, &data);
            assert!(card == words(&rows), "frame {frame}");
            let mut fresh = vec![];
            flatten(&mut fresh, &data, 0);
            let (kept, anew) = (reads(&rows, 400), reads(&fresh, 400));
            assert_eq!(kept.1, anew.1);
            assert!(kept.0 < anew.0 * 1.12, "frame {frame}: {} {}", kept.0, anew.0);
        }
        assert_eq!(tree.models.iter().filter(|v| v.loose).map(|v| v.key).collect::<Vec<_>>(), [99]);
    }
}
