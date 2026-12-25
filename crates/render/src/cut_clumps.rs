//! Levels drawn by clumps. A level is one choice for a whole placement, so at the
//! full detail of a city each house hands over tens of thousands of triangles of
//! which the eye sees a quarter: the rest is its far side, its rooms and what
//! stands behind other houses. So a level is told apart into runs of up to 128
//! triangles that move with one joint and face about the same way, each with its
//! box, and the camera draws only those in sight. The packer lays the triangles
//! out for that, see `art::refinement::outer`, and says whose backs never show.
//!
//! What was behind the depth of the last frame waits. Once the rest is drawn, it
//! is held against that depth, and what is not hidden after all is drawn as well.
//! So nothing is ever missing, whatever moved. Since the picture has two draws of
//! such a placement then, only one that notes its triangles uses this, see
//! notes.rs. All else that draws from a cut takes whole levels.
//!
//! The boxes are worked out as a page comes. They hold for as long as it stays,
//! wherever it moves. Those of levels in the foundation are there from the start.
//! See clumps.wgsl for what the card does.
use super::*;
use crate::residency::Pool;
use art::{refinement::facing, visual::ModelVertex};

/// Triangles of one clump at most.
pub(crate) const MOST: usize = 128;
/// Clumps that one workgroup looks at, and words that it keeps about them.
const GROUP: usize = 64;
const WORDS: usize = GROUP + 2;
/// Moved by no joint, and by more than one.
const RIGID: u32 = 0xffff;
const LOOSE: u32 = 0xfffe;
/// Runs of fewer triangles go together, whichever way they face. To look at one
/// costs about as much as to draw this many.
const FEW: usize = 16;
/// It has no way that it faces, or its backs show.
const ANY: u32 = 13;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub(crate) struct Clump {
    pub mid: [f32; 3],
    /// First triangle of the level, above how many follow it.
    pub run: u32,
    pub half: [f32; 3],
    /// The joint. Above that one of 26 ways that it faces, or `ANY`. In the highest
    /// byte the sine of how far any triangle turns away from that, rounded up.
    pub moves: u32,
}
impl Clump {
    pub fn joint(&self) -> u32 {
        self.moves & 0xffff
    }
    pub fn first(&self) -> usize {
        self.run as usize >> 8
    }
    pub fn count(&self) -> usize {
        (self.run & 255) as usize + 1
    }
}

/// The one joint that moves a vertex, or `LOOSE`.
fn joint(v: &ModelVertex) -> u32 {
    if v.weights[1..].iter().all(|&w| w == 0) { u32::from(v.joints[0]) } else { LOOSE }
}
/// The way that the triangles of a run face, as in `Clump::moves`. From where one
/// sees the back of all of them, nothing of a closed level is lost without them.
fn cone(faces: impl Iterator<Item = [Vec3; 3]>) -> u32 {
    let normals = faces.filter_map(|[a, b, c]| (b - a).cross(c - a).try_normalize()).collect::<Vec<_>>();
    let sum: Vec3 = normals.iter().sum();
    let ways = (0..27).filter(|&k| k != ANY).map(|k| (k, Vec3::new((k % 3) as f32 - 1., (k / 3 % 3) as f32 - 1., (k / 9) as f32 - 1.).normalize()));
    let Some((k, way)) = ways.max_by(|a, b| a.1.dot(sum).total_cmp(&b.1.dot(sum))) else { return ANY << 16 };
    let least = normals.iter().map(|n| n.dot(way)).fold(1f32, f32::min);
    // Beyond 60 degrees hardly any view is behind all of them.
    if normals.is_empty() || least < 0.5 {
        return ANY << 16;
    }
    // The last bits of a normal are noise.
    let sine = (1. - least * least).max(0.).sqrt();
    k << 16 | ((sine * 255. - 0.05).ceil().max(0.) as u32) << 24
}
/// Tell a level apart, in the order of its triangles, where the first `closed`
/// indices are of triangles whose back never shows. Nothing when it falls into so
/// many pieces that a look at each would cost more than drawing them, or into one,
/// which the look at the whole placement takes care of.
pub(crate) fn clumps(vertices: &[ModelVertex], indices: &[u32], skinned: bool, closed: u32) -> Vec<Clump> {
    let triangles = indices.len() / 3;
    let closed = closed as usize / 3;
    let corners = |t: usize| [0, 1, 2].map(|k| &vertices[indices[t * 3 + k] as usize]);
    let place = |t: usize| corners(t).map(|v| Vec3::from(v.pos));
    // Its joint, whether its back may show, and the way it faces.
    let of = |t: usize| {
        let own = if skinned { corners(t).map(joint) } else { [RIGID; 3] };
        (if own[0] == own[1] && own[0] == own[2] { own[0] } else { LOOSE }, t >= closed, facing(place(t)))
    };
    // First triangle, count and what they are.
    let mut runs: Vec<(usize, usize, (u32, bool, u32))> = vec![];
    let done = |runs: &mut Vec<(usize, usize, (u32, bool, u32))>| {
        if let [.., a, b] = &mut runs[..]
            && a.2.0 == b.2.0
            && a.1.min(b.1) < FEW
            && a.1 + b.1 <= 2 * FEW
        {
            a.1 += b.1;
            a.2.1 |= b.2.1;
            a.2.2 = u32::MAX;
            runs.pop();
        }
    };
    for t in 0..triangles {
        let own = of(t);
        if let Some(r) = runs.last_mut().filter(|r| r.2 == own && r.1 < MOST) {
            r.1 += 1;
            continue;
        }
        done(&mut runs);
        if runs.len() > triangles / 4 + 8 {
            return vec![];
        }
        runs.push((t, 1, own));
    }
    done(&mut runs);
    if runs.len() < 2 {
        return vec![];
    }
    runs.into_iter()
        .map(|(first, count, (joint, open, _))| {
            let all = first..first + count;
            let (lo, hi) = all.clone().flat_map(place).fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |b, p| (b.0.min(p), b.1.max(p)));
            let way = if open || joint == LOOSE { ANY << 16 } else { cone(all.map(place)) };
            Clump { mid: ((lo + hi) * 0.5).to_array(), run: (first << 8 | (count - 1)) as u32, half: ((hi - lo) * 0.5).to_array(), moves: joint | way }
        })
        .collect()
}

struct Pipelines {
    line_up: w::ComputePipeline,
    cull: w::ComputePipeline,
    sum: w::ComputePipeline,
    fit: w::ComputePipeline,
    draw: w::ComputePipeline,
    copy: w::ComputePipeline,
    cull_late: w::ComputePipeline,
    sum_late: w::ComputePipeline,
    draw_late: w::ComputePipeline,
    copy_late: w::ComputePipeline,
}
/// What one view binds.
pub(super) struct Bound([BindGroup; 10]);

/// What the first run and both together may draw, in indices, and where their
/// part of the output starts.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Share {
    at: usize,
    first: usize,
    both: usize,
}

pub(super) struct Clumps {
    /// All clumps of the pages that are in, as the card has them.
    rows: Vec<Clump>,
    pool: Pool,
    /// Per level, as in `Kept`: its first clump and how many.
    spans: Vec<[u32; 2]>,
    /// Entries of pages before those of levels.
    pages: usize,
    /// By a group's first level, the workgroups that its largest one takes.
    largest: Vec<u32>,
    /// The group's first level, for each level.
    heads: Vec<u32>,
    pipelines: Pipelines,
    table: Buffer,
    told: Buffer,
    lines: Buffer,
    groups: Buffer,
    verdicts: Buffer,
    /// Stands in for the joints of a world without any.
    none: Buffer,
    /// Indices behind the output that they may fill, or 0 while nothing does.
    pub room: usize,
    share: Share,
    /// Whether every whole cut fits in there.
    whole: bool,
    /// Whether the run being encoded takes part.
    pub live: std::cell::Cell<bool>,
    /// Whether the last picture drew what is noted by clumps.
    pub habit: std::cell::Cell<bool>,
}
impl Clumps {
    /// `heads` has the first level of each level's group, `pages` the entries
    /// before those of the levels.
    pub fn new(d: &Device, pages: usize, heads: Vec<u32>) -> Self {
        let module = shader(d, "clumps of levels", concat!(include_str!("shaders/refinement.wgsl"), "\n", include_str!("shaders/clumps.wgsl")), false);
        let of = |name| cs(d, &module, name);
        let kept = B::STORAGE | B::COPY_DST | B::COPY_SRC;
        Self {
            rows: vec![],
            pool: Pool::new(0),
            spans: vec![[0; 2]; heads.len()],
            pages,
            largest: vec![0; heads.len()],
            pipelines: Pipelines {
                line_up: of("line_up"),
                cull: of("cull_clumps"),
                sum: of("sum_clumps"),
                fit: of("fit_clumps"),
                draw: of("draw_clumps"),
                copy: of("copy_clumps"),
                cull_late: of("cull_late"),
                sum_late: of("sum_late"),
                draw_late: of("draw_late"),
                copy_late: of("copy_late"),
            },
            table: empty(d, "clumps", kept, size_of::<Clump>()),
            told: empty(d, "clumps of levels", kept, (pages + heads.len()).max(1) * 8),
            lines: empty(d, "placements by clumps", kept, 4 * 16),
            groups: empty(d, "clump walk", B::STORAGE | B::INDIRECT | B::COPY_SRC, 16),
            verdicts: empty(d, "clumps in sight", kept, 2 * WORDS * 4),
            none: empty(d, "no joints", B::STORAGE, 128),
            heads,
            room: 0,
            share: Share::default(),
            whole: false,
            live: Default::default(),
            habit: Default::default(),
        }
    }
    pub fn bytes(&self) -> usize {
        [&self.table, &self.told, &self.lines, &self.groups, &self.verdicts, &self.none].map(|b| b.size() as usize).iter().sum()
    }
    /// How many there are, and those that a level has.
    pub fn held(&self) -> usize {
        self.pool.used_total() as usize
    }
    #[cfg(test)]
    pub fn of(&self, level: usize) -> &[Clump] {
        let [first, count] = self.spans[level];
        &self.rows[first as usize..][..count as usize]
    }
    fn count(&mut self, level: usize) {
        let head = self.heads[level] as usize;
        let own = self.heads[head..].iter().take_while(|h| **h as usize == head).count();
        self.largest[head] = self.spans[head..head + own].iter().map(|s| s[1].div_ceil(GROUP as u32)).max().unwrap_or(0);
    }
    /// Take the clumps of levels that stay for good, all at once.
    pub fn fill(&mut self, d: &Device, q: &Queue, levels: Vec<(usize, Vec<Clump>)>) {
        let n = levels.iter().map(|l| l.1.len()).sum::<usize>();
        if n == 0 {
            return;
        }
        // As much again for pages, at first.
        let more = (n + n.max(4096)) as u32;
        self.pool.extend(more);
        self.rows.resize(self.pool.capacity() as usize, Clump::default());
        for (level, clumps) in levels.iter().filter(|l| !l.1.is_empty()) {
            let at = self.pool.alloc(clumps.len() as u32).expect("the pool grew by all of them");
            self.rows[at as usize..][..clumps.len()].copy_from_slice(clumps);
            self.spans[*level] = [at, clumps.len() as u32];
        }
        for k in 0..self.heads.len() {
            if self.heads[k] as usize == k {
                self.count(k);
            }
        }
        self.table = upload(d, "clumps", B::STORAGE | B::COPY_DST | B::COPY_SRC, &self.rows);
        q.write_buffer(&self.told, self.pages as u64 * 8, bytemuck::cast_slice(&self.spans));
    }
    /// A page came with these. True when a buffer was replaced.
    pub fn place(&mut self, d: &Device, q: &Queue, level: usize, clumps: &[Clump]) -> bool {
        self.lose(q, level);
        let n = clumps.len() as u32;
        if n == 0 {
            return false;
        }
        let mut grown = false;
        let at = self.pool.alloc(n).unwrap_or_else(|| {
            let old = self.pool.capacity();
            let more = n.max(old / 2).max(4096);
            self.pool.extend(more);
            self.rows.resize((old + more) as usize, Clump::default());
            grown = true;
            self.pool.alloc(n).expect("the pool grew by as much")
        });
        self.rows[at as usize..][..n as usize].copy_from_slice(clumps);
        if grown {
            self.table = upload(d, "clumps", B::STORAGE | B::COPY_DST | B::COPY_SRC, &self.rows);
        } else {
            q.write_buffer(&self.table, u64::from(at) * size_of::<Clump>() as u64, bytemuck::cast_slice(clumps));
        }
        self.tell(q, level, [at, n]);
        grown
    }
    pub fn lose(&mut self, q: &Queue, level: usize) {
        let [at, n] = self.spans[level];
        if n > 0 {
            self.pool.release(at, n);
            self.tell(q, level, [0; 2]);
        }
    }
    fn tell(&mut self, q: &Queue, level: usize, span: [u32; 2]) {
        self.spans[level] = span;
        self.count(level);
        q.write_buffer(&self.told, (self.pages + level) as u64 * 8, bytemuck::cast_slice(&span));
    }
    /// Ready the tables for a frame with `rows` placements, whose groups' first
    /// entries are `drawn` for those that take part. Their part of the output
    /// starts at `front` and `output`, and is as large as they all are when `whole`.
    /// True when a buffer was replaced.
    #[allow(clippy::too_many_arguments)]
    pub fn ready(&mut self, d: &Device, q: &Queue, rows: usize, drawn: impl Iterator<Item = u32>, front: usize, output: usize, whole: bool) -> bool {
        let blocks = drawn.map(|entry| self.largest.get((entry as usize).wrapping_sub(self.pages)).copied().unwrap_or(0) as usize).sum::<usize>().clamp(1, 65_535);
        let mut fresh = false;
        let kept = B::STORAGE | B::COPY_DST | B::COPY_SRC;
        if self.verdicts.size() < ((blocks + 1) * WORDS * 4) as u64 {
            self.verdicts = empty(d, "clumps in sight", kept, ((blocks + blocks / 4).min(65_535) + 1) * WORDS * 4);
            fresh = true;
        }
        let size = (rows + 3) * 16;
        if self.lines.size() != size as u64 {
            self.lines = empty(d, "placements by clumps", kept, size);
            fresh = true;
        }
        self.whole = whole;
        let both = self.room / 3 * 3;
        let share = Share { at: front + output, first: if whole { both } else { self.room / 4 * 3 }, both };
        if fresh || share != self.share {
            self.share = share;
            q.write_buffer(&self.lines, ((rows + 2) * 16) as u64, bytemuck::cast_slice(&[share.at, output, share.first, share.both].map(|n| n as u32)));
        }
        fresh
    }
    pub fn whole(&self) -> bool {
        self.whole
    }
    /// What the first run may fill.
    pub fn first(&self) -> usize {
        self.share.first
    }
    #[allow(clippy::too_many_arguments)]
    pub fn bind(
        &self,
        d: &Device,
        uniform: &Buffer,
        [placements, pages, floors, grants, draws, feedback]: [&Buffer; 6],
        [source, out]: [&Buffer; 2],
        front: usize,
        [depth, wide]: [&w::TextureView; 2],
        [joints, skins]: [Option<&Buffer>; 2],
    ) -> Bound {
        let p = &self.pipelines;
        let sight = |p| {
            group(d, p, &[
                buf(0, uniform), buf(2, placements), tex(5, depth), tex(10, wide), buf(21, &self.lines), buf(23, &self.table), buf(24, &self.verdicts),
                buf(25, joints.unwrap_or(&self.none)), buf(26, skins.unwrap_or(&self.none)),
            ])
        };
        let draw = |p| group(d, p, &[buf(8, draws), buf(21, &self.lines), buf(24, &self.verdicts)]);
        let copy = |p| group(d, p, &[buf(6, source), behind(7, out, front * 4), buf(21, &self.lines), buf(23, &self.table), buf(24, &self.verdicts)]);
        Bound([
            group(d, &p.line_up, &[
                buf(2, placements), buf(3, pages), buf(11, floors), buf(12, grants), buf(20, &self.told), buf(21, &self.lines), buf(22, &self.groups), buf(24, &self.verdicts),
            ]),
            sight(&p.cull),
            group(d, &p.sum, &[buf(21, &self.lines), buf(24, &self.verdicts)]),
            group(d, &p.fit, &[buf(11, floors), buf(12, grants), buf(21, &self.lines), buf(24, &self.verdicts)]),
            draw(&p.draw),
            copy(&p.copy),
            sight(&p.cull_late),
            group(d, &p.sum_late, &[buf(9, feedback), buf(21, &self.lines), buf(24, &self.verdicts)]),
            draw(&p.draw_late),
            copy(&p.copy_late),
        ])
    }
    fn run(&self, pass: &mut w::ComputePass<'_>, p: &w::ComputePipeline, bound: &BindGroup, groups: Option<u32>) {
        pass.set_pipeline(p);
        pass.set_bind_group(0, bound, &[]);
        match groups {
            Some(n) => pass.dispatch_workgroups(n, 1, 1),
            None => pass.dispatch_workgroups_indirect(&self.groups, 0),
        }
    }
    /// After the placements chose their levels, before the output is shared out.
    pub fn sort_out(&self, pass: &mut w::ComputePass<'_>, b: &Bound) {
        let p = &self.pipelines;
        self.run(pass, &p.line_up, &b.0[0], Some(1));
        self.run(pass, &p.cull, &b.0[1], None);
        self.run(pass, &p.sum, &b.0[2], Some(1));
        self.run(pass, &p.fit, &b.0[3], Some(1));
    }
    /// After it was, for `rows` placements.
    pub fn copy(&self, pass: &mut w::ComputePass<'_>, b: &Bound, rows: usize) {
        let p = &self.pipelines;
        self.run(pass, &p.draw, &b.0[4], Some(rows.div_ceil(64) as u32));
        self.run(pass, &p.copy, &b.0[5], None);
    }
    /// Once the depth of the first run is there.
    pub fn catch_up(&self, pass: &mut w::ComputePass<'_>, b: &Bound, rows: usize) {
        let p = &self.pipelines;
        self.run(pass, &p.cull_late, &b.0[6], None);
        self.run(pass, &p.sum_late, &b.0[7], Some(1));
        self.run(pass, &p.draw_late, &b.0[8], Some(rows.div_ceil(64) as u32));
        self.run(pass, &p.copy_late, &b.0[9], None);
    }
}

#[cfg(test)]
#[path = "cut_clumps_tests.rs"]
mod tests;
