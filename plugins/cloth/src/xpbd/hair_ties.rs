//! Ties grown hair to the guide strands that carry it.
//!
//! Only some of the strands are simulated. Every vertex of the others follows
//! the four guides nearest to it at rest. That is work for a head of 9,000
//! strands: 190,000 vertices look for their place among 40,000 pieces of
//! guides. A tree of boxes keeps all but a few dozen of those out of each
//! search. The ties are the same to the last bit as those of a search through
//! all of them.
//!
//! The work comes in parts. A game goes on while its hair is tied and draws the
//! cards until then, see [`Hair`]. All placements of a model share the result.
use super::{GuideStrandInput, HairRenderBinding, MAX_LIVE_GUIDES, MAX_PIECE_VERTEX_SPAN};
use art::visual::ModelVertex;
use art::*;
use std::sync::{Arc, OnceLock};
use wgpu::Buffer;

/// How many guides carry a vertex.
pub const GUIDES: usize = 4;
/// Vertices that look for their guides together. Those next to each other look
/// in the same places.
const GROUP: usize = 4;
/// Vertices that are put in the order of their places before they form groups.
const RUN: usize = 4096;
/// Vertices to tie per frame without a thread of their own, about 3 ms in a browser.
#[cfg(any(test, target_arch = "wasm32"))]
const TIED_PER_FRAME: usize = 1024;

/// The place on a guide that is nearest to a vertex.
#[derive(Clone, Copy)]
struct Near {
    /// Square of the distance.
    d2: f32,
    guide: u32,
    piece: u32,
    /// How far along the piece, 0 to 1.
    along: f32,
}
type Nearest = [Near; GUIDES];

/// Keep the nearest place on each of the nearest guides. Of two guides at the
/// same distance the first wins, and of two pieces of a guide too.
#[inline]
fn keep(best: &mut Nearest, new: Near) {
    let mut at = GUIDES - 1;
    if let Some(same) = best.iter().position(|b| b.guide == new.guide) {
        if (new.d2, new.piece) >= (best[same].d2, best[same].piece) {
            return;
        }
        at = same;
    } else if (new.d2, new.guide) >= (best[at].d2, best[at].guide) {
        return;
    }
    while at > 0 && (new.d2, new.guide) < (best[at - 1].d2, best[at - 1].guide) {
        best[at] = best[at - 1];
        at -= 1;
    }
    best[at] = new;
}

/// Pieces of guides in a leaf, and children of a node.
const WIDE: usize = 8;
/// One number for each of the eight.
type Lanes = [Vec4; 2];
fn lane(v: &Lanes, i: usize) -> f32 {
    v[i / 4][i % 4]
}
/// Which of the eight are `most` at the most, one bit each.
#[inline]
fn within(v: &Lanes, most: f32) -> u32 {
    let most = Vec4::splat(most);
    v[0].cmple(most).bitmask() | v[1].cmple(most).bitmask() << 4
}
/// The places of the bits that are set.
fn each(mut bits: u32) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        let i = bits.trailing_zeros();
        bits &= bits.wrapping_sub(1);
        (i < 32).then_some(i as usize)
    })
}

/// Pieces of guides: where they begin, the way to their ends and the square of
/// their lengths. Places without a piece have no number and are never near.
struct Leaf {
    from: [[Vec4; 3]; 2],
    way: [[Vec4; 3]; 2],
    length2: Lanes,
    guide: [u32; WIDE],
    piece: [u32; WIDE],
}
impl Leaf {
    /// The squares of the distances, and how far along the pieces that is. This
    /// is the sum of `Search::beside` in the same order, so it rounds the same.
    #[inline]
    fn measure(&self, p: Vec3) -> (Lanes, Lanes) {
        let [px, py, pz] = p.to_array().map(Vec4::splat);
        let (mut d2, mut along) = ([Vec4::ZERO; 2], [Vec4::ZERO; 2]);
        for i in 0..2 {
            let ([ax, ay, az], [x, y, z], length2) = (self.from[i], self.way[i], self.length2[i]);
            let t = ((px - ax) * x + (py - ay) * y + (pz - az) * z) / length2;
            let t = Vec4::select(length2.cmpgt(Vec4::splat(1e-12)), t.max(Vec4::ZERO).min(Vec4::ONE), Vec4::ZERO);
            let (x, y, z) = (px - (ax + x * t), py - (ay + y * t), pz - (az + z * t));
            d2[i] = x * x + y * y + z * z;
            along[i] = t;
        }
        (d2, along)
    }
}
struct Boxes {
    lo: [[Vec4; 3]; 2],
    hi: [[Vec4; 3]; 2],
}
impl Boxes {
    /// The squares of the distances to a box.
    #[inline]
    fn far(&self, lo: Vec3, hi: Vec3) -> Lanes {
        let (lo, hi) = (lo.to_array().map(Vec4::splat), hi.to_array().map(Vec4::splat));
        [0, 1].map(|i| {
            let [x, y, z] = [0, 1, 2].map(|k| (self.lo[i][k] - hi[k]).max(lo[k] - self.hi[i][k]).max(Vec4::ZERO));
            x * x + y * y + z * z
        })
    }
}

/// The box around some points, a dot in the middle if there are none.
fn around(points: impl Iterator<Item = Vec3>) -> (Vec3, Vec3) {
    let (lo, hi) = points.fold((Vec3::MAX, Vec3::MIN), |(lo, hi), p| (lo.min(p), hi.max(p)));
    if lo.x > hi.x { (Vec3::ZERO, Vec3::ZERO) } else { (lo, hi) }
}
/// Numbers for places in a box. Places with near numbers are near each other.
fn places((lo, hi): (Vec3, Vec3)) -> impl Fn(Vec3) -> u32 {
    let scale = 1023. / (hi - lo).max(Vec3::splat(1e-9));
    // Two zeros before each bit.
    let thin = |v: u32| [(16, 0x0300_00ff), (8, 0x0300_f00f), (4, 0x030c_30c3), (2, 0x0924_9249)].into_iter().fold(v, |v, (by, keep)| (v | v << by) & keep);
    move |p| {
        let [x, y, z] = ((p - lo) * scale).to_array().map(|v| thin((v as u32).min(1023)));
        x | y << 1 | z << 2
    }
}

/// Order pieces so that all that end up in one node lie close together, by one
/// cut. Each piece is its middle, its first point and its guide. None for a leaf.
fn cut(pieces: &mut [(Vec3, u32, u32)]) -> Option<usize> {
    if pieces.len() <= WIDE {
        return None;
    }
    let mut full = WIDE;
    while full * WIDE < pieces.len() {
        full *= WIDE;
    }
    // Across the longest side, between two nodes and close to the middle.
    let at = pieces.len().div_ceil(full) / 2 * full;
    let (lo, hi) = around(pieces.iter().map(|p| p.0));
    let axis = (hi - lo).max_position();
    pieces.select_nth_unstable_by(at, |a, b| a.0[axis].total_cmp(&b.0[axis]));
    Some(at)
}

/// A [`Search`] in the making.
struct Planting {
    points: Vec<Vec3>,
    starts: Vec<u32>,
    pieces: Vec<(Vec3, u32, u32)>,
    /// Runs of pieces that `cut` has not seen.
    uncut: Vec<std::ops::Range<usize>>,
}
impl Planting {
    /// Every guide has two points at least.
    fn new<'a>(guides: impl Iterator<Item = &'a [Vec3]>) -> Self {
        let (mut points, mut starts) = (vec![], vec![0]);
        for guide in guides {
            points.extend_from_slice(guide);
            starts.push(points.len() as u32);
        }
        let mut pieces = Vec::with_capacity(points.len());
        for (guide, ends) in starts.windows(2).enumerate() {
            for i in ends[0]..ends[1].saturating_sub(1) {
                pieces.push(((points[i as usize] + points[i as usize + 1]) * 0.5, i, guide as u32));
            }
        }
        Self { points, starts, uncut: vec![0..pieces.len()], pieces }
    }
    /// Cut runs with about so many pieces together. True once none is left.
    fn advance(&mut self, mut pieces: usize) -> bool {
        while let Some(run) = self.uncut.pop() {
            if let Some(at) = cut(&mut self.pieces[run.clone()]) {
                self.uncut.extend([run.start + at..run.end, run.start..run.start + at]);
            }
            pieces = pieces.saturating_sub(run.len());
            if pieces == 0 {
                break;
            }
        }
        self.uncut.is_empty()
    }
    fn finish(self) -> Search {
        let Self { points, starts, pieces, .. } = self;
        let mut boxes = Vec::with_capacity(pieces.len().div_ceil(WIDE));
        let mut leaves = Vec::with_capacity(boxes.capacity());
        for some in pieces.chunks(WIDE) {
            let mut leaf = Leaf {
                from: [[Vec4::NAN; 3]; 2],
                way: [[Vec4::ZERO; 3]; 2],
                length2: [Vec4::ZERO; 2],
                guide: [0; WIDE],
                piece: [0; WIDE],
            };
            for (k, &(_, i, guide)) in some.iter().enumerate() {
                let from = points[i as usize];
                let way = points[i as usize + 1] - from;
                for axis in 0..3 {
                    leaf.from[k / 4][axis][k % 4] = from[axis];
                    leaf.way[k / 4][axis][k % 4] = way[axis];
                }
                leaf.length2[k / 4][k % 4] = way.length_squared();
                (leaf.guide[k], leaf.piece[k]) = (guide, i - starts[guide as usize]);
            }
            leaves.push(leaf);
            boxes.push(around(some.iter().flat_map(|&(_, i, _)| [points[i as usize], points[i as usize + 1]])));
        }
        let mut levels = vec![];
        while levels.is_empty() || boxes.len() > 1 {
            let node = |some: &[(Vec3, Vec3)]| {
                let mut node = Boxes { lo: [[Vec4::MAX; 3]; 2], hi: [[Vec4::MIN; 3]; 2] };
                for (k, (lo, hi)) in some.iter().enumerate() {
                    for axis in 0..3 {
                        node.lo[k / 4][axis][k % 4] = lo[axis];
                        node.hi[k / 4][axis][k % 4] = hi[axis];
                    }
                }
                node
            };
            levels.push(boxes.chunks(WIDE).map(node).collect());
            boxes = boxes.chunks(WIDE).map(|some| around(some.iter().flat_map(|b| [b.0, b.1]))).collect();
        }
        let all = around(points.iter().copied());
        Search { slack: 1e-5 * all.0.abs().max(all.1.abs()).max_element(), points, starts, leaves, levels }
    }
}

/// Finds the guides nearest to a place.
pub struct Search {
    points: Vec<Vec3>,
    /// Where each guide begins in `points`, and the end.
    starts: Vec<u32>,
    leaves: Vec<Leaf>,
    /// The boxes around the leaves, around those, and so on up to one node.
    levels: Vec<Vec<Boxes>>,
    /// Rounding moves a distance by far less than this.
    slack: f32,
}
impl Search {
    #[cfg(test)]
    pub fn new<'a>(guides: impl Iterator<Item = &'a [Vec3]>) -> Self {
        let mut planting = Planting::new(guides);
        planting.advance(usize::MAX);
        planting.finish()
    }

    fn guides(&self) -> usize {
        self.starts.len() - 1
    }

    /// The nearest place on a piece of a guide or on one of the two beside it.
    fn beside(&self, p: Vec3, guide: u32, piece: u32) -> Near {
        let points = &self.points[self.starts[guide as usize] as usize..self.starts[guide as usize + 1] as usize];
        let mut best = Near { d2: f32::MAX, guide, piece, along: 0. };
        for i in piece.saturating_sub(1)..(piece + 2).min(points.len() as u32 - 1) {
            let (a, way) = (points[i as usize], points[i as usize + 1] - points[i as usize]);
            let length2 = way.length_squared();
            let along = if length2 > 1e-12 { ((p - a).dot(way) / length2).clamp(0., 1.) } else { 0. };
            let d2 = p.distance_squared(a + way * along);
            if d2 < best.d2 {
                best = Near { d2, guide, piece: i, along };
            }
        }
        best
    }

    /// The nearest guides of each of `GROUP` vertices or fewer. `last` are those
    /// of a vertex close by, or any others.
    fn nearest(&self, group: &[Vec3], last: &Nearest) -> [Nearest; GROUP] {
        let mut found = [*last; GROUP];
        for (&p, found) in group.iter().zip(&mut found) {
            *found = last.map(|l| if l.guide < NOBODY { self.beside(p, l.guide, l.piece) } else { l });
            found.sort_unstable_by(|a, b| a.d2.total_cmp(&b.d2).then(a.guide.cmp(&b.guide)));
        }
        let (lo, hi) = around(group.iter().copied());
        let slack = self.slack + 1e-5 * lo.abs().max(hi.abs()).max_element();
        // The guides so far bound how far away nearer ones can be. With less
        // than four of them the bound has no end.
        let count = self.guides().min(GUIDES);
        let reach = |found: &[Nearest]| {
            let d2 = found.iter().fold(0f32, |most, f| most.max(f[count - 1].d2));
            (d2.sqrt() * (1. + 1e-5) + slack).powi(2)
        };
        let mut most = reach(&found[..group.len()]);
        // Level, node and how far away it is. A tree of all points that memory
        // could hold has fewer than nine levels.
        let mut open = [(0, 0, 0.); 64];
        open[0] = (self.levels.len(), 0, 0.);
        let mut waiting = 1;
        while waiting > 0 {
            waiting -= 1;
            let (level, node, far) = open[waiting];
            if far > most {
                continue;
            }
            if level > 0 {
                let far = self.levels[level - 1][node].far(lo, hi);
                let first = waiting;
                for i in each(within(&far, most)) {
                    // The nearest goes last and is looked at next.
                    let new = (level - 1, node * WIDE + i, lane(&far, i));
                    let mut at = waiting;
                    while at > first && open[at - 1].2 < new.2 {
                        open[at] = open[at - 1];
                        at -= 1;
                    }
                    open[at] = new;
                    waiting += 1;
                }
                continue;
            }
            let leaf = &self.leaves[node];
            let mut nearer = false;
            for (&p, found) in group.iter().zip(&mut found) {
                let (d2, along) = leaf.measure(p);
                for i in each(within(&d2, found[count - 1].d2)) {
                    keep(found, Near { d2: lane(&d2, i), guide: leaf.guide[i], piece: leaf.piece[i], along: lane(&along, i) });
                    nearer = true;
                }
            }
            if nearer {
                most = reach(&found[..group.len()]);
            }
        }
        found
    }

    fn tie(&self, p: Vec3, nearest: &Nearest) -> HairRenderBinding {
        let mut tie = HairRenderBinding { rest_local_offset: p, ..Default::default() };
        let mut sum = 0.;
        for (slot, n) in nearest.iter().enumerate().take(self.guides()) {
            let pieces = self.starts[n.guide as usize + 1] - self.starts[n.guide as usize] - 1;
            let weight = 1. / (n.d2.sqrt() + 1e-3);
            (tie.guides[slot], tie.t[slot], tie.weights[slot]) = (n.guide, (n.piece as f32 + n.along) / pieces as f32, weight);
            sum += weight;
        }
        for w in &mut tie.weights {
            *w /= sum;
        }
        tie
    }

    /// Tie vertices to their guides. There must be a guide.
    pub fn bind(&self, vertices: &[Vec3], out: &mut Vec<HairRenderBinding>) {
        let mut last = std::array::from_fn(|i| {
            let guide = if i < self.guides() { i as u32 } else { NOBODY + i as u32 };
            Near { d2: f32::MAX, guide, piece: 0, along: 0. }
        });
        for run in vertices.chunks(RUN) {
            let place = places(around(run.iter().copied()));
            let mut order: Vec<_> = run.iter().enumerate().map(|(i, &p)| (place(p), i)).collect();
            order.sort_unstable();
            let from = out.len();
            out.resize(from + run.len(), HairRenderBinding::default());
            for group in order.chunks(GROUP) {
                let mut at = [Vec3::ZERO; GROUP];
                group.iter().zip(&mut at).for_each(|(&(_, i), at)| *at = run[i]);
                let found = self.nearest(&at[..group.len()], &last);
                for (&(_, i), found) in group.iter().zip(&found) {
                    out[from + i] = self.tie(run[i], found);
                    last = *found;
                }
            }
        }
    }
}
/// Numbers from here on stand for guides that a head with less than four lacks.
const NOBODY: u32 = u32::MAX - GUIDES as u32;

/// A guide through the middle of one strand, which is a ribbon or a card.
fn guide(vertices: &[ModelVertex], strand: &[u32]) -> Option<GuideStrandInput> {
    let (mut v_min, mut v_max) = (f32::MAX, f32::MIN);
    for &i in strand {
        let v = vertices[i as usize].uv[1];
        v_min = v_min.min(v);
        v_max = v_max.max(v);
    }
    let use_uv = (v_max - v_min) > 1e-3;
    let mut samples: Vec<(f32, Vec3)> = strand
        .iter()
        .map(|&i| {
            let vert = &vertices[i as usize];
            let p = Vec3::from_array(vert.pos);
            let key = if use_uv { (vert.uv[1] - v_min) / (v_max - v_min) } else { -p.y };
            (key, p)
        })
        .collect();
    samples.sort_by(|a, b| a.0.total_cmp(&b.0));
    if !use_uv {
        let lo_k = samples.first().map_or(0.0, |s| s.0);
        let hi_k = samples.last().map_or(1.0, |s| s.0);
        let span = (hi_k - lo_k).max(1e-4);
        for s in &mut samples {
            s.0 = (s.0 - lo_k) / span;
        }
    }
    let segs = (strand.len() / 2).clamp(2, 64);
    let mut sums = vec![Vec3::ZERO; segs + 1];
    let mut counts = vec![0u32; segs + 1];
    for &(t, p) in &samples {
        let bin = ((t.clamp(0.0, 1.0) * segs as f32).round() as usize).min(segs);
        sums[bin] += p;
        counts[bin] += 1;
    }
    let mut pts = Vec::with_capacity(segs + 1);
    for (sum, count) in sums.into_iter().zip(counts) {
        if count > 0 {
            let p = sum / count as f32;
            if pts.last().is_none_or(|prev: &Vec3| prev.distance_squared(p) > 1e-8) {
                pts.push(p);
            }
        }
    }
    if pts.len() < 2 {
        let a = samples[0].1;
        let b = samples[samples.len() - 1].1;
        if a.distance(b) <= 1e-4 {
            return None;
        }
        pts = (0..=4).map(|k| a.lerp(b, k as f32 * 0.25)).collect();
    }
    Some(GuideStrandInput { rest_local_points: pts, stiffness: 0.16 })
}

/// Follow the parents of a vertex to the one that stands for its strand.
fn root(parent: &mut [u32], mut x: u32) -> u32 {
    while parent[x as usize] != x {
        parent[x as usize] = parent[parent[x as usize] as usize];
        x = parent[x as usize];
    }
    x
}

/// Hair that is tied to its guides. Nothing in it depends on where it is placed.
#[derive(Default)]
pub struct HairTies {
    pub guides: Vec<GuideStrandInput>,
    pub bindings: Vec<HairRenderBinding>,
    /// The vertex of each binding, counted from `base_vertex`.
    pub slots: Vec<u32>,
    pub base_vertex: u32,
    pub vertex_span: u32,
    /// How far a vertex may get from its place at rest.
    pub travel: f32,
    /// The bone with the largest share of the skin.
    pub bone: Option<usize>,
    /// The bindings on the graphics card.
    pub rows: OnceLock<Buffer>,
}

/// What is done next.
enum Step {
    /// Join the corners of triangles to strands, from this index on.
    Join(usize),
    /// List the vertices of each strand.
    Sort,
    /// Lay guides through the strands, from this one on.
    Lay(usize),
    /// Make the tree.
    Plant(Planting),
    /// Tie the vertices.
    Bind,
}

/// Ties in the making.
pub struct Tying {
    vertices: Arc<Vec<ModelVertex>>,
    /// Where the vertices of this hair begin. The indices count from there.
    first: usize,
    indices: Vec<u32>,
    base_vertex: u32,
    step: Step,
    /// Another vertex of the same strand, or the vertex itself.
    parent: Vec<u32>,
    used: Vec<bool>,
    /// The vertices of one strand after the other, and where each begins.
    strands: (Vec<u32>, Vec<u32>),
    guides: Vec<GuideStrandInput>,
    search: Option<Search>,
    slots: Vec<u32>,
    places: Vec<Vec3>,
    bone: Option<usize>,
    bindings: Vec<HairRenderBinding>,
}
impl Tying {
    /// None for a mesh that cannot be hair. Without `guides` the hair gives its own.
    pub fn new(vertices: Arc<Vec<ModelVertex>>, mut indices: Vec<u32>, guides: Option<Vec<GuideStrandInput>>) -> Option<Self> {
        let (&lo, &hi) = indices.iter().min().zip(indices.iter().max())?;
        if indices.len() < 6 || !indices.len().is_multiple_of(3) || hi as usize >= vertices.len() || hi - lo >= MAX_PIECE_VERTEX_SPAN {
            return None;
        }
        indices.iter_mut().for_each(|i| *i -= lo);
        let span = hi - lo + 1;
        Some(Self {
            vertices,
            first: lo as usize,
            indices,
            base_vertex: lo,
            step: Step::Join(0),
            parent: (0..span).collect(),
            used: vec![false; span as usize],
            strands: (vec![], vec![]),
            guides: guides.unwrap_or_default(),
            search: None,
            slots: vec![],
            places: vec![],
            bone: None,
            bindings: vec![],
        })
    }

    /// The same for some vertices that stay with their owner.
    pub fn copy(vertices: &[ModelVertex], indices: &[u32], guides: Option<Vec<GuideStrandInput>>) -> Option<Self> {
        let (&lo, &hi) = indices.iter().min().zip(indices.iter().max())?;
        let own = vertices.get(lo as usize..=hi as usize)?.to_vec();
        let mut tying = Self::new(Arc::new(own), indices.iter().map(|i| i - lo).collect(), guides)?;
        tying.base_vertex = lo;
        Some(tying)
    }

    /// Do the next part of the work, which is worth about `vertices` ties. True
    /// once there is nothing left to do.
    pub fn advance(&mut self, vertices: usize) -> bool {
        self.step = match std::mem::replace(&mut self.step, Step::Bind) {
            Step::Join(from) => {
                let to = from.saturating_add(vertices.saturating_mul(3 * 32)).min(self.indices.len());
                for t in self.indices[from..to].chunks_exact(3) {
                    t.iter().for_each(|&i| self.used[i as usize] = true);
                    for (a, b) in [(t[0], t[1]), (t[1], t[2])] {
                        let (a, b) = (root(&mut self.parent, a), root(&mut self.parent, b));
                        self.parent[b as usize] = a;
                    }
                }
                if to < self.indices.len() { Step::Join(to) } else { Step::Sort }
            }
            Step::Sort => {
                self.sort();
                if self.guides.is_empty() { Step::Lay(0) } else { self.plant() }
            }
            Step::Lay(from) => self.lay(from, vertices / 4),
            Step::Plant(mut planting) => {
                if planting.uncut.is_empty() {
                    self.search = Some(planting.finish());
                    self.bindings.reserve_exact(self.places.len());
                    Step::Bind
                } else {
                    planting.advance(vertices.saturating_mul(64));
                    Step::Plant(planting)
                }
            }
            Step::Bind => {
                let (from, search) = (self.bindings.len(), self.search.as_ref());
                if let Some(search) = search.filter(|s| s.guides() > 0) {
                    let to = from.saturating_add(vertices).min(self.places.len());
                    search.bind(&self.places[from..to], &mut self.bindings);
                    if to < self.places.len() {
                        return false;
                    }
                }
                return true;
            }
        };
        false
    }

    fn sort(&mut self) {
        let own = &self.vertices[self.first..];
        let mut starts = vec![0u32; self.parent.len() + 1];
        let mut roots = vec![];
        let mut weights: Vec<u64> = vec![];
        for (i, _) in self.used.iter().enumerate().filter(|(_, used)| **used) {
            let root = root(&mut self.parent, i as u32);
            starts[root as usize + 1] += 1;
            roots.push(root);
            self.slots.push(i as u32);
            self.places.push(Vec3::from_array(own[i].pos));
            for (&j, &w) in own[i].joints.iter().zip(&own[i].weights).filter(|(_, w)| **w > 0) {
                if weights.len() <= j as usize {
                    weights.resize(j as usize + 1, 0);
                }
                weights[j as usize] += u64::from(w);
            }
        }
        self.bone = weights.iter().enumerate().filter(|(_, w)| **w > 0).max_by_key(|(_, w)| **w).map(|(j, _)| j);
        for i in 1..starts.len() {
            starts[i] += starts[i - 1];
        }
        let mut members = vec![0; roots.len()];
        let mut next = starts.clone();
        for (&root, &i) in roots.iter().zip(&self.slots) {
            let at = &mut next[root as usize];
            members[*at as usize] = i;
            *at += 1;
        }
        // Less than four vertices are no strand, and most vertices stand for none.
        self.strands = (members, starts.windows(2).filter(|s| s[1] - s[0] >= 4).flat_map(|s| [s[0], s[1]]).collect());
        (self.parent, self.used) = (vec![], vec![]);
    }

    /// Lay guides through strands picked evenly from all.
    fn lay(&mut self, from: usize, count: usize) -> Step {
        let own = &self.vertices[self.first..];
        let (members, ends) = &self.strands;
        let all = ends.len() / 2;
        let to = from.saturating_add(count.max(1)).min(all);
        for (i, ends) in ends.chunks_exact(2).enumerate().take(to).skip(from) {
            let picked = self.guides.len();
            if picked < MAX_LIVE_GUIDES && (i * MAX_LIVE_GUIDES >= picked * all) {
                self.guides.extend(guide(own, &members[ends[0] as usize..ends[1] as usize]));
            }
        }
        if to < all {
            return Step::Lay(to);
        }
        if self.guides.is_empty() {
            let meta = art::visual::groom::inspect_cards(own, &self.indices, &art::visual::groom::Spec::default());
            self.guides = GuideStrandInput::from_card_metadata(&meta, 5, 0.16);
        }
        self.plant()
    }

    fn plant(&mut self) -> Step {
        self.guides.retain(|g| g.rest_local_points.len() > 1);
        Step::Plant(Planting::new(self.guides.iter().map(|g| &g.rest_local_points[..])))
    }

    /// Do all that is left. On a computer half of its processors help.
    pub fn finish(mut self) -> Option<HairTies> {
        while !matches!(self.step, Step::Bind) {
            self.advance(usize::MAX);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(search) = self.search.as_ref().filter(|s| s.guides() > 0) {
            let rest = &self.places[self.bindings.len()..];
            let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).div_ceil(2);
            // Several parts for each, since they do not take the same time.
            let parts: Vec<_> = rest.chunks(rest.len().div_ceil(8 * threads).max(RUN / 4)).collect();
            let next = std::sync::Mutex::new(parts.iter().enumerate());
            let work = || {
                let mut made = vec![];
                loop {
                    let Some((i, part)) = next.lock().expect("a list of work").next() else { break made };
                    let mut out = Vec::with_capacity(part.len());
                    search.bind(part, &mut out);
                    made.push((i, out));
                }
            };
            let mut made: Vec<_> = std::thread::scope(|scope| {
                let others: Vec<_> = (1..threads.min(parts.len())).map(|_| scope.spawn(work)).collect();
                let own = work();
                others.into_iter().flat_map(|t| t.join().unwrap_or_else(|e| std::panic::resume_unwind(e))).chain(own).collect()
            });
            made.sort_unstable_by_key(|(i, _)| *i);
            made.iter().for_each(|(_, out)| self.bindings.extend_from_slice(out));
        }
        while !self.advance(usize::MAX) {}
        self.done()
    }

    /// The result, once nothing is left to do.
    fn done(self) -> Option<HairTies> {
        if self.places.len() < 4 || self.guides.is_empty() {
            return None;
        }
        let (lo, hi) = around(self.places.iter().copied());
        Some(HairTies {
            travel: ((hi - lo).length() * 0.5 * 3.5).clamp(1.5, 16.0),
            base_vertex: self.base_vertex,
            vertex_span: self.slots.last()? + 1,
            guides: self.guides,
            bindings: self.bindings,
            slots: self.slots,
            bone: self.bone,
            rows: OnceLock::new(),
        })
    }
}

/// Hair that has arrived and is being tied, on a thread of its own where there
/// are threads, else a part per frame.
pub struct Hair {
    pub model: usize,
    pub piece: usize,
    /// Where the vertices of its page begin.
    pub detail_base: u32,
    tying: Option<Tying>,
    #[cfg(not(target_arch = "wasm32"))]
    thread: Option<std::thread::JoinHandle<Option<HairTies>>>,
}
impl Hair {
    pub fn new(model: usize, piece: usize, detail_base: u32, tying: Tying) -> Self {
        Self {
            model,
            piece,
            detail_base,
            tying: Some(tying),
            #[cfg(not(target_arch = "wasm32"))]
            thread: None,
        }
    }
    /// Go on with the work, or see how far it is. True once `finish` has nothing to wait for.
    pub fn advance(&mut self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Some(tying) = self.tying.take() {
                let work = move || tying.finish();
                // Without another thread the hair stays as it is at rest.
                self.thread = std::thread::Builder::new().name("hair".into()).spawn(work).ok();
            }
            self.thread.as_ref().is_none_or(|t| t.is_finished())
        }
        #[cfg(target_arch = "wasm32")]
        self.tying.as_mut().is_none_or(|t| t.advance(TIED_PER_FRAME))
    }
    pub fn finish(self) -> Option<HairTies> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(thread) = self.thread {
            return thread.join().unwrap_or_else(|e| std::panic::resume_unwind(e));
        }
        self.tying?.finish()
    }
}

#[cfg(test)]
#[path = "hair_ties_tests.rs"]
mod tests;
