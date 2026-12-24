//! The hierarchy of box proxies, which stand for models in bounced light.
//!
//! A cut is chosen by surface area over the centroids of the boxes, so dense clusters and large
//! outliers split cleanly. This only orders the boxes. None is simplified or left out.
//!
//! A level can have tens of thousands of boxes that may move. While they stay the same ones,
//! `BoxTree` only fits the rooms around those that did. Otherwise it cuts anew, looks at each box
//! twice in a node, and copies what did not change.
use crate::scene::BoxProxy;
use std::ops::Range;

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
    index: u32,
}
impl Item {
    fn new((v, index): (&BoxProxy, u32)) -> Self {
        let ([a, b, c, _], [d, e, f, _]) = (v.min, v.max);
        let mid = [(a + d) * 0.5, (b + e) * 0.5, (c + f) * 0.5];
        Self { room: Room { lo: [a, b, c], hi: [d, e, f] }, mid, bins: [0; 3], index }
    }
}
#[derive(Clone, Copy)]
struct Bin {
    room: Room,
    count: u32,
}

/// Append the depth-first, stackless tree of `boxes`. A miss jumps to the row in `min[3]`, a hit
/// goes on with the next row. A leaf stores its opacity in `max[3]`, or the number of its plane
/// row among `planes`, and its glow in `albedo[3]`. An inner row has 0 there, and -1 as its glow
/// if all of its boxes are covered: triangles replace them, and rays that hit those skip it.
pub fn flatten(out: &mut Vec<BoxProxy>, boxes: &[BoxProxy], planes: usize) {
    BoxTree::default().build(out, boxes, planes, false);
}

/// The tree of boxes that move, frame after frame.
#[derive(Default)]
pub struct BoxTree {
    /// Whether there is a last frame.
    made: bool,
    items: Vec<Item>,
    /// The boxes of the last frame, and what was in the row of each, as one number.
    boxes: Vec<BoxProxy>,
    marks: Vec<u64>,
    /// The rows of the last frame while new ones replace them, where they began, and the sum of
    /// the marks below each. Rows whose room was fitted since their cut have another number.
    last: Vec<BoxProxy>,
    first: usize,
    sums: Vec<u64>,
    new_sums: Vec<u64>,
    /// The row of each box and the row above each row. Empty until something asks.
    rows: Vec<u32>,
    above: Vec<u32>,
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

    /// Make `out` the rows of `head`, followed by the tree of `boxes`. From call to call it has
    /// to stay as it was left, and `head` too unless `moved`. Answers with the rows that differ
    /// from those of the last call.
    ///
    /// While the boxes are the same ones, the tree keeps its cuts. So it depends on the calls
    /// before, unless `forget` came between.
    pub fn follow(&mut self, out: &mut Vec<BoxProxy>, head: &[BoxProxy], moved: bool, boxes: &[BoxProxy], planes: usize) -> Vec<Range<usize>> {
        let known = self.made && out.len() == self.first + (2 * self.boxes.len()).saturating_sub(1);
        if known && !moved && self.first == head.len() && self.boxes.len() == boxes.len()
            && let Some(rows) = self.fit(&mut out[head.len()..], boxes, planes)
        {
            return rows;
        }
        self.last.clear();
        if known {
            self.last.extend_from_slice(&out[self.first..]);
        }
        out.clear();
        out.extend_from_slice(head);
        self.build(out, boxes, planes, true);
        (self.made, self.first) = (true, head.len());
        std::mem::swap(&mut self.sums, &mut self.new_sums);
        self.boxes.clear();
        self.boxes.extend_from_slice(boxes);
        self.rows.clear();
        std::iter::once(0..out.len()).filter(|all| !all.is_empty()).collect()
    }
    /// Let the next `follow` build everything, so that nothing before it matters.
    pub fn forget(&mut self) {
        self.made = false;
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
        if changed.len() > boxes.len() / 4 {
            return None;
        }
        if self.rows.is_empty() {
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
        self.touched.clear();
        for &i in &changed {
            let at = self.rows[i] as usize;
            let mut row = leaf(&boxes[i], planes);
            (self.boxes[i], self.marks[i], self.sums[at]) = (boxes[i], mark(&row), mark(&row));
            row.min[3] = tree[at].min[3];
            tree[at] = row;
            self.touched.push(at as u32);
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
        // The rows below a row come after it.
        self.touched[leaves..].sort_unstable_by(|a, b| b.cmp(a));
        for &at in &self.touched[leaves..] {
            let at = at as usize;
            let (a, b) = (tree[at + 1], tree[tree[at + 1].min[3] as usize - self.first]);
            let mut room = Room::EMPTY;
            let point = |v: [f32; 4]| [v[0], v[1], v[2]];
            room.add(point(a.min), point(a.max));
            room.add(point(b.min), point(b.max));
            let row = &mut tree[at];
            let old = Room { lo: point(row.min), hi: point(row.max) };
            self.surface[0] += f64::from(room.cost(1)) - f64::from(old.cost(1));
            row.min[..3].copy_from_slice(&room.lo);
            row.max[..3].copy_from_slice(&room.hi);
            // Not zero, so that the next change finds it, and not the sum of what is below, so
            // that new cuts don't copy it.
            self.sums[at] = 1;
        }
        self.touched.sort_unstable();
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
        let (mut open, mut leaves, mut surface) = (Vec::<(u32, usize)>::new(), Vec::with_capacity(self.boxes.len()), 0.);
        for (at, v) in tree.iter().enumerate() {
            while open.last().is_some_and(|o| o.1 <= at) {
                open.pop();
            }
            self.above[at] = open.last().map_or(Self::NONE, |o| o.0);
            if v.max[3] == 0. {
                open.push((at as u32, v.min[3] as usize - self.first));
                surface += f64::from(Room { lo: [v.min[0], v.min[1], v.min[2]], hi: [v.max[0], v.max[1], v.max[2]] }.cost(1));
            } else {
                leaves.push((self.sums[at], at as u32));
            }
        }
        // Parts that were copied don't say which box is in which row, but their marks do.
        let mut marks: Vec<_> = self.marks.iter().copied().zip(0u32..).collect();
        marks.sort_unstable();
        leaves.sort_unstable();
        self.rows.resize(self.boxes.len(), 0);
        for ((mark, at), (own, i)) in leaves.into_iter().zip(marks) {
            debug_assert_eq!(mark, own);
            self.rows[i as usize] = at;
        }
        self.surface = [surface; 2];
    }
    fn build(&mut self, out: &mut Vec<BoxProxy>, boxes: &[BoxProxy], planes: usize, follow: bool) {
        self.items.clear();
        self.marks.clear();
        self.new_sums.clear();
        if boxes.is_empty() {
            return;
        }
        self.items.extend(boxes.iter().zip(0..).map(Item::new));
        if follow {
            self.marks.extend(boxes.iter().map(|v| mark(&leaf(v, planes))));
        }
        // Covered boxes stand on the right of the root, so that traced rays skip them in one step.
        let mut open = 0;
        for i in 0..boxes.len() {
            if boxes[i].max[3] >= 0. {
                self.items.swap(i, open);
                open += 1;
            }
        }
        let cut = (open > 0 && open < boxes.len()).then_some(open);
        let all = Around::of(&self.items);
        out.reserve(2 * boxes.len());
        let mut walk = Walk { out, boxes, planes, marks: &self.marks, last: &self.last, first: self.first, old: &self.sums, sums: &mut self.new_sums };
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
    BoxProxy { min: [a, b, c, 0.], max: [d, e, f, solid], albedo: [red, green, blue, glow] }
}
fn mark(row: &BoxProxy) -> u64 {
    let words: [u64; 6] = bytemuck::pod_read_unaligned(bytemuck::bytes_of(row));
    words.iter().fold(0x9e37_79b9_7f4a_7c15, |k, v| {
        let k = (k ^ v).wrapping_mul(0xff51_afd7_ed55_8ccd);
        k ^ k >> 32
    })
}
struct Walk<'a> {
    out: &'a mut Vec<BoxProxy>,
    boxes: &'a [BoxProxy],
    planes: usize,
    /// Empty when no later frame asks for this tree.
    marks: &'a [u64],
    last: &'a [BoxProxy],
    first: usize,
    old: &'a [u64],
    sums: &'a mut Vec<u64>,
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
        if let [one] = items {
            let mut row = leaf(&self.boxes[one.index as usize], self.planes);
            row.min[3] = (start + 1) as f32;
            self.out.push(row);
            if !self.marks.is_empty() {
                self.sums.push(sum);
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
        let q = self.node(b, right, None, depth + 1, q, old.map(|v| v.1));
        let end = self.out.len() as f32;
        let row = &mut self.out[start];
        row.min[3] = end;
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
    let mut used = [0u32; 3];
    for v in items.iter_mut() {
        for a in 0..3 {
            // An axis without extent has all in its first bin, and so no cut.
            let k = (((v.mid[a] - mids.lo[a]) * scale[a]) as u32).min(BINS as u32 - 1);
            v.bins[a] = k as u8;
            used[a] |= 1 << k;
            let bin = &mut bins[a][k as usize];
            bin.room.add(v.room.lo, v.room.hi);
            bin.count += 1;
        }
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
            let cost = room.cost(count) + rest.cost(items.len() as u32 - count);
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
                assert_eq!(n.max[3], n.albedo[3] + 2.);
                leaves += 1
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
            open.push(after);
        }
        let mut all: Vec<_> = boxes.iter().map(|v| mark(&leaf(v, 0))).collect();
        leaves.sort_unstable();
        all.sort_unstable();
        assert!(leaves == all);
    }

    #[test]
    fn a_followed_tree_fits_what_moved_and_reports_it() {
        let mut rng = Dice::new(5);
        let mut data = cloud(&mut rng, 4000);
        data.iter_mut().step_by(4).for_each(|v| v.max[3] = -1. - v.max[3]);
        // Two boxes that are the same.
        data[7] = data[1500];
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
            let changed = tree.follow(&mut rows, &head, false, &data, 0);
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
            assert_eq!(tree.follow(&mut rows, &head, false, &[], 0).len(), r);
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
            tree.follow(&mut rows, &head, true, &data, 0);
            flatten(&mut fresh, &data, 0);
            assert!(bytemuck::cast_slice::<_, u32>(&rows) == bytemuck::cast_slice::<_, u32>(&fresh), "frame {frame}");
        }
        // What did not change is a copy: a mark in the rows of the last frame shows again.
        let mut shown = |tree: &mut BoxTree, data: &[BoxProxy]| {
            rows.iter_mut().for_each(|v| v.albedo[0] = 7.);
            tree.follow(&mut rows, &[], true, data, 0);
            rows.iter().filter(|v| v.albedo[0] == 7.).count()
        };
        data[0].min[1] -= 0.01;
        assert!((data.len()..2 * data.len() - 1).contains(&shown(&mut tree, &data)));
        tree.forget();
        assert_eq!(shown(&mut tree, &data), 0);
    }
}
