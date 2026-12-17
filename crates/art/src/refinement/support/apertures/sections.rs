//! A connected curve projects to a single interval on any line. Cut each
//! triangle once per crossed plane, group segments by shared edges and rotate
//! the viewing axis in the plane. The convex hull of each component speeds
//! interval queries. It is never drawn. Only overlapping hulls may merge.
//!
//! The candidate budget pays for each triangle crossing, overlapping
//! component pair tested, projected interval and source segment tested
//! against a packed opening word.
use super::{BTreeMap, Vec2, Vec3, Votes, vec3};

const ROWS: usize = 128;
const WORDS: usize = 64;
const WIDTH: usize = WORDS * 64;
const MAX_HITS: usize = 131_072;
const MAX_CUTS: usize = 131_072;
// At 4096 samples twelve columns span three eighths of one row.
// Treat this as continuous when asking if a *nearby* pixel is inside.
// The center must hit the original geometry even for a one-column gap.
const GUARD_GAP: usize = 12;
const MAX_EDGE_PAIRS: usize = 128_000_000;

#[derive(Clone, Copy)]
struct Hit {
    bits: u64,
    word: u16,
    face: u16,
}

#[derive(Clone, Copy)]
struct Cut {
    a: Vec2,
    b: Vec2,
    face: u16,
    edge: [u32; 2],
}

pub(super) struct Surface<'a> {
    faces: &'a [[u32; 3]],
    links: Vec<[u32; 3]>,
    edge_count: usize,
}
impl<'a> Surface<'a> {
    pub(super) fn new(faces: &'a [[u32; 3]]) -> Self {
        let mut map = BTreeMap::new();
        let links = faces
            .iter()
            .map(|&[a, b, c]| {
                [(a, b), (b, c), (c, a)].map(|(i, j)| {
                    let n = map.len() as u32;
                    *map.entry((i.min(j), i.max(j))).or_insert(n)
                })
            })
            .collect();
        Self {
            faces,
            links,
            edge_count: map.len(),
        }
    }

    fn cut(&self, p: &[Vec3], stack: &mut [Row], budget: &mut usize) -> Option<()> {
        // Sort endpoints by height before interpolation. Even opposite
        // winding then gives the same cut point along a shared edge.
        let mut capacity = MAX_CUTS;
        let cut = |a: Vec3, b: Vec3, y: f32| {
            let v = a + (b - a) * ((y - a.y) / (b.y - a.y));
            Vec2::new(v.x, v.z)
        };
        for (i, &ids) in self.faces.iter().enumerate() {
            let [mut a, mut b, mut c] = ids.map(|j| p[j as usize]);
            let [mut ab, mut bc, mut ac] = self.links[i];
            if a.y > b.y {
                std::mem::swap(&mut a, &mut b);
                std::mem::swap(&mut ac, &mut bc)
            }
            if a.y > c.y {
                std::mem::swap(&mut a, &mut c);
                std::mem::swap(&mut ab, &mut bc)
            }
            if b.y > c.y {
                std::mem::swap(&mut b, &mut c);
                std::mem::swap(&mut ab, &mut ac)
            }
            let start = (a.y - 0.5).ceil() as usize;
            let stop = ((c.y - 0.5).ceil() as usize).min(ROWS);
            let count = stop.saturating_sub(start);
            *budget = budget.checked_sub(count)?;
            capacity = capacity.checked_sub(count)?;

            for (j, row) in stack.iter_mut().enumerate().take(stop).skip(start) {
                let y = j as f32 + 0.5;
                let p0 = cut(a, c, y);
                let (p1, e) = if y < b.y {
                    (cut(a, b, y), ab)
                } else {
                    (cut(b, c, y), bc)
                };
                row.cuts.push(Cut {
                    a: p0,
                    b: p1,
                    face: i as u16,
                    edge: [ac, e],
                });
            }
        }
        Some(())
    }
}

struct Contour {
    id: usize,
    start: usize,
    end: usize,
    min: usize,
    max: usize,
}

#[derive(Default)]
struct Row {
    cuts: Vec<Cut>,
    boundary: Vec<Vec2>,
    rings: Vec<Contour>,
    spans: Vec<(usize, usize)>,
    gaps: Vec<(usize, usize)>,
}

#[derive(Default)]
struct Scratch {
    parents: Vec<usize>,
    links: Vec<usize>,
    points: Vec<(usize, Vec2)>,
    boxes: Vec<(usize, Vec2, Vec2)>,
    edge_pairs: usize,
}

fn root(sets: &mut [usize], mut i: usize) -> usize {
    while sets[i] != i {
        let k = sets[sets[i]];
        sets[i] = k;
        i = k;
    }
    i
}

// Append one side of a convex hull, leaving out the shared end point.
fn monotone<'a>(points: impl Iterator<Item = &'a (usize, Vec2)>, out: &mut Vec<Vec2>) {
    let start = out.len();
    for &(_, p) in points {
        if out.len() > start && out.last() == Some(&p) {
            continue;
        }
        while out.len() >= start + 2 {
            let a = out[out.len() - 2];
            let b = out[out.len() - 1];
            if (b - a).perp_dot(p - a) > 0. {
                break;
            }
            out.pop();
        }
        out.push(p);
    }
    if out.len() > start + 1 {
        out.pop();
    }
}

// A support point moves along the convex boundary when its axis turns.
// Reuse the previous index and walk to the extremum in either direction.
fn extent(hull: &[Vec2], k: &mut usize, axis: Vec2) -> f32 {
    let n = hull.len();
    let mut x = axis.dot(hull[*k]);
    loop {
        let j = if *k + 1 == n { 0 } else { *k + 1 };
        let next = axis.dot(hull[j]);
        if next <= x {
            break;
        }
        x = next;
        *k = j;
    }
    loop {
        let j = if *k == 0 { n - 1 } else { *k - 1 };
        let prev = axis.dot(hull[j]);
        if prev <= x {
            break;
        }
        x = prev;
        *k = j;
    }
    x
}

fn pixel(x: f32) -> usize {
    ((x + WIDTH as f32 * 0.5 - 0.5).ceil() as usize).min(WIDTH)
}

// The intervals of two intersecting convex hulls overlap for every
// projection direction. Their union is therefore the projection of a
// single hull. Separating axes in *either* polygon disallow the merge.
// Keep uncertain contacts separate. Failure to merge only costs time.
fn intersects(a: &[Vec2], b: &[Vec2]) -> bool {
    fn separated(a: &[Vec2], b: &[Vec2]) -> bool {
        let mut p = a[a.len() - 1].as_dvec2();
        for q in a {
            let q = q.as_dvec2();
            let d = q - p;
            if b.iter().all(|r| d.perp_dot(r.as_dvec2() - p) <= 1e-8) {
                return true;
            }
            p = q;
        }
        false
    }
    a.len() >= 2 && b.len() >= 2 && !separated(a, b) && !separated(b, a)
}

impl Row {
    // Each cut endpoint is indexed by its mesh edge. Multiple triangles
    // on the same edge can meet here even when the mesh is non-manifold.
    fn prepare(&mut self, b: &mut Scratch, budget: &mut usize) {
        self.boundary.clear();
        self.rings.clear();
        b.points.clear();
        b.parents.clear();
        b.parents.extend(0..self.cuts.len());
        for (i, t) in self.cuts.iter().enumerate() {
            for (v, p) in [(t.edge[0], t.a), (t.edge[1], t.b)] {
                let other = &mut b.links[v as usize];
                if *other == usize::MAX {
                    *other = i;
                    b.points.push((i, p));
                    continue;
                }
                let k = root(&mut b.parents, i);
                let r = root(&mut b.parents, *other);
                b.parents[k] = r;
            }
        }
        for t in &self.cuts {
            for &v in &t.edge {
                b.links[v as usize] = usize::MAX;
            }
        }
        for (j, _) in &mut b.points {
            *j = root(&mut b.parents, *j);
        }
        self.outline(b);
        if self.rings.len() < 2 {
            return;
        }
        b.boxes.clear();
        for (i, r) in self.rings.iter().enumerate() {
            let hull = &self.boundary[r.start..r.end];
            let (mut lo, mut hi) = (hull[0], hull[0]);
            for &p in &hull[1..] {
                lo = lo.min(p);
                hi = hi.max(p);
            }
            b.boxes.push((i, lo, hi));
        }
        // Sweep on the wider axis. A wall viewed side-on otherwise
        // degenerates into many spurious box candidates.
        let (mut lo, mut hi) = (Vec2::splat(f32::MAX), Vec2::splat(f32::MIN));
        for (_, a, z) in &b.boxes {
            lo = lo.min(*a);
            hi = hi.max(*z);
        }
        let span = hi - lo;
        if span.y > span.x {
            for (_, a, z) in &mut b.boxes {
                *a = Vec2::new(a.y, a.x);
                *z = Vec2::new(z.y, z.x);
            }
        }
        b.boxes
            .sort_unstable_by(|a, b| a.1.x.total_cmp(&b.1.x).then(a.0.cmp(&b.0)));
        // X sweep and bounded overlap checks keep pathological rows
        // of nearby islands from forcing a quadratic merge pass.
        let mut checks = (self.rings.len() * 12).min(*budget);
        let mut connected = false;
        'pairs: for (k, &(i, lo, hi)) in b.boxes.iter().enumerate() {
            let a = &self.rings[i];
            for &(j, u, v) in &b.boxes[k + 1..] {
                if u.x > hi.x {
                    break;
                }
                if checks == 0 {
                    break 'pairs;
                }
                checks -= 1;
                *budget -= 1;
                if v.y < lo.y || hi.y < u.y {
                    continue;
                }
                let d = &self.rings[j];
                let l = root(&mut b.parents, a.id);
                let r = root(&mut b.parents, d.id);
                let pairs = (a.end - a.start).saturating_mul(d.end - d.start);
                if l == r || pairs > 1024 || pairs > MAX_EDGE_PAIRS - b.edge_pairs {
                    continue;
                }
                b.edge_pairs += pairs;
                if intersects(
                    &self.boundary[a.start..a.end],
                    &self.boundary[d.start..d.end],
                ) {
                    b.parents[l] = r;
                    connected = true;
                }
            }
        }
        if connected {
            for (j, _) in &mut b.points {
                *j = root(&mut b.parents, *j);
            }
            self.boundary.clear();
            self.rings.clear();
            self.outline(b);
        }
    }

    fn outline(&mut self, b: &mut Scratch) {
        b.points.sort_unstable_by(|(i, p), (j, q)| {
            i.cmp(j)
                .then_with(|| p.x.total_cmp(&q.x))
                .then_with(|| p.y.total_cmp(&q.y))
        });

        for part in b.points.chunk_by(|a, b| a.0 == b.0) {
            let start = self.boundary.len();
            monotone(part.iter(), &mut self.boundary);
            monotone(part.iter().rev(), &mut self.boundary);
            self.rings.push(Contour {
                id: part[0].0,
                start,
                end: self.boundary.len(),
                min: 0,
                max: 0,
            });
        }
    }

    fn spans(&mut self, axis: Vec2, budget: &mut usize, gap: usize) -> Option<()> {
        *budget = budget.checked_sub(self.rings.len())?;
        let list = &mut self.spans;
        list.clear();
        for ring in &mut self.rings {
            let hull = &self.boundary[ring.start..ring.end];
            let lo = pixel(-extent(hull, &mut ring.min, -axis));
            let hi = pixel(extent(hull, &mut ring.max, axis));
            if lo < hi {
                list.push((lo, hi));
            }
        }
        list.sort_unstable();
        let mut k = 0;
        for i in 0..list.len() {
            let (a, b) = list[i];
            if k > 0 && a <= list[k - 1].1 {
                list[k - 1].1 = list[k - 1].1.max(b)
            } else {
                list[k] = (a, b);
                k += 1
            }
        }
        list.truncate(k);
        // Keep the exact complementary intervals for masking centers.
        self.gaps.clear();
        if gap > 0 && k > 1 {
            let mut count = 1;
            for i in 1..k {
                let prev = list[count - 1].1;
                let (a, b) = list[i];
                if a - prev <= gap {
                    self.gaps.push((prev, a));
                    list[count - 1].1 = b;
                } else {
                    list[count] = (a, b);
                    count += 1;
                }
            }
            list.truncate(count);
        }
        Some(())
    }
}

fn bits(lo: usize, hi: usize, x: usize) -> u64 {
    (u64::MAX << lo.saturating_sub(x * 64)) & (u64::MAX >> ((x + 1) * 64).saturating_sub(hi))
}

fn ranges(mut a: usize, b: usize, x: usize) -> u64 {
    a = a.max(x * 64);
    let b = b.min(x * 64 + 64);
    if a >= b { 0 } else { bits(a, b, x) }
}

// Intersect the neighboring rows after shrinking each interval
// horizontally. Convert the result to coverage bits for this word.
fn inside(rows: &[Row], j: usize, x: usize, r: usize) -> u64 {
    if j < r || j + r >= ROWS {
        return 0;
    }
    let s = r * WIDTH / ROWS;
    let mut result = u64::MAX;
    for row in &rows[j - r..=j + r] {
        let mut active = 0;
        for &(a, b) in &row.spans {
            if a + s >= x * 64 + 64 {
                break;
            }
            active |= ranges(a + s, b.saturating_sub(s), x)
        }
        result &= active;
        if result == 0 {
            break;
        }
    }
    result
}

pub(super) struct Scan {
    margin: usize,
    low: Vec<Row>,
    high: Vec<Row>,
    scratch: Scratch,
    projected: Vec<Vec3>,
    hits: Vec<Hit>,
    gaps: Vec<(usize, usize, usize)>,
    // Bound work before pixel rejection as well. A pathological row can
    // overlap thousands of faces and contain many disjoint openings.
    visits: usize,
}

impl Scan {
    pub(super) fn new() -> Self {
        let rows = || std::iter::repeat_with(Row::default).take(ROWS).collect();
        Self {
            margin: 2,
            low: rows(),
            high: rows(),
            scratch: Scratch::default(),
            projected: vec![],
            hits: vec![],
            gaps: vec![],
            visits: 512_000_000,
        }
    }

    // Sweep a hemisphere of plane normals with independently varying
    // offsets. Adjacent planes become image rows. X and Z use the same
    // units so turning the viewing axis preserves distances.
    pub(super) fn slice(
        &mut self,
        points: &[Vec3],
        base: &Surface,
        detail: &Surface,
        pass: usize,
        budget: &mut usize,
    ) -> Option<()> {
        let n = pass as f64;
        let (s, c) = (n * 2.399_963_229_728_653).sin_cos();
        let (u, v) = (s as f32, c as f32);
        let h = (n * 0.414_213_562_373_095_1).fract() as f32;
        let along = (1. - h * h).sqrt();
        let normal = vec3(u * along, h, v * along);
        let x = vec3(v, 0., -u) * (WIDTH as f32 * 0.492);
        let z = normal.cross(x);
        let y = normal * (ROWS as f32 * 0.492);
        let offset = ROWS as f32 * 0.5 + (n * 0.732_050_807_568_877_2).fract() as f32 - 0.5;
        self.projected.clear();
        self.projected.extend(
            points
                .iter()
                .map(|p| vec3(p.dot(x), p.dot(y) + offset, p.dot(z))),
        );

        self.scratch
            .links
            .resize(base.edge_count.max(detail.edge_count), usize::MAX);
        for (stack, mesh) in [(&mut self.low, base), (&mut self.high, detail)] {
            // Prevent a different, very dense row in every stack from
            // retaining a full allocation in all the earlier rows.
            let trim = stack.iter().map(|r| r.cuts.capacity()).sum::<usize>() > MAX_CUTS * 2;
            for row in stack.iter_mut() {
                if trim {
                    *row = Row::default()
                } else {
                    row.cuts.clear()
                }
            }
            mesh.cut(&self.projected, stack, budget)?;
            for row in stack {
                row.prepare(&mut self.scratch, budget);
            }
        }
        Some(())
    }

    // Subtract the union of the parent intervals on this row. Each
    // remaining interval is a potential gap. Nearby rows determine which
    // rays are inside the fine silhouette by the requested margin.
    pub(super) fn project(&mut self, axis: Vec2, margin: usize, budget: &mut usize) -> Option<()> {
        self.margin = margin;
        for row in &mut self.low {
            row.spans(axis, budget, 0)?;
        }
        for row in &mut self.high {
            row.spans(axis, budget, GUARD_GAP)?;
        }
        self.gaps.clear();
        let inset = margin * WIDTH / ROWS;
        for j in 1..ROWS - 1 {
            let parent = &self.low[j].spans;
            let mut i = 0;
            for &(l, r) in &self.high[j].spans {
                let mut start = l + inset;
                let end = r.saturating_sub(inset);
                if start >= end {
                    continue;
                }
                while i < parent.len() && parent[i].1 <= start {
                    i += 1;
                }
                for &(a, b) in &parent[i..] {
                    if a >= end {
                        break;
                    }
                    if a > start {
                        self.gaps.push((j, start, a))
                    }
                    start = start.max(b);
                    if start >= end {
                        break;
                    }
                }
                if start < end {
                    self.gaps.push((j, start, end))
                }
            }
        }
        for i in 0..self.gaps.len() {
            let (j, a, b) = self.gaps[i];
            self.sample(j, a, b, axis, budget)?
        }
        Some(())
    }

    fn sample(
        &mut self,
        j: usize,
        start: usize,
        end: usize,
        axis: Vec2,
        budget: &mut usize,
    ) -> Option<()> {
        for x in start / 64..=(end - 1) / 64 {
            let mut open = bits(start, end, x) & inside(&self.high, j, x, self.margin);
            // Exact center mask. Guard relaxation cannot contribute
            // either a vote or a witness over empty source geometry.
            let gaps = &self.high[j].gaps;
            let first = gaps.partition_point(|&(_, b)| b <= x * 64);
            for &(a, b) in &gaps[first..] {
                if a >= x * 64 + 64 {
                    break;
                }
                open &= !ranges(a, b, x)
            }

            if open == 0 {
                continue;
            }
            self.visits = self.visits.checked_sub(self.high[j].cuts.len())?;
            for cut in &self.high[j].cuts {
                let a = axis.dot(cut.a);
                let b = axis.dot(cut.b);
                let lo = pixel(a.min(b));
                let hi = pixel(a.max(b));
                if lo >= hi || lo >= x * 64 + 64 || hi <= x * 64 {
                    continue;
                }
                *budget = budget.checked_sub(1)?;
                let covered = open & bits(lo, hi, x);
                if covered == 0 {
                    continue;
                }
                if self.hits.len() >= MAX_HITS {
                    return None;
                }
                self.hits.push(Hit {
                    word: (j * WORDS + x) as u16,
                    bits: covered,
                    face: cut.face,
                });
            }
        }
        Some(())
    }

    pub(super) fn collect(&mut self, votes: &mut Votes) -> Option<()> {
        // Sorting by face sorts every subset of a word too.
        self.hits.sort_unstable_by_key(|hit| (hit.word, hit.face));
        let mut faces = vec![];
        for span in self.hits.chunk_by(|a, b| a.word == b.word) {
            let k = span[0].word as usize;
            let mut open = span.iter().fold(0u64, |acc, h| acc | h.bits);
            if open == 0 {
                continue;
            }
            let deep = inside(&self.high, k / WORDS, k % WORDS, self.margin + 2);
            while open != 0 {
                // All bits with exactly the same covering faces can cast
                // a single weighted vote, even across disjoint intervals.
                let one = open & open.wrapping_neg();
                let mut common = open;
                faces.clear();
                for hit in span {
                    if hit.bits & one != 0 {
                        common &= hit.bits;
                        faces.push(hit.face)
                    } else {
                        common &= !hit.bits
                    }
                }
                // A surface near the boundary can produce many more hits
                // than an isolated interior opening. Keep it secondary.
                let priority = match self.margin {
                    0 => 1,
                    1 => 4,
                    _ => 128,
                };
                let weight = priority
                    * u64::from(5 + common.count_ones() + 3 * (common & deep).count_ones());
                votes.vote(&faces, weight, self.margin as u8)?;
                open &= !common;
            }
        }

        self.hits.clear();
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_single_missing_subpixel_at_a_word_boundary_survives_both_windings() {
        for reverse in [false, true] {
            let mut points = vec![];
            let mut quad = |left: f32, right: f32| {
                let i = points.len() as u32;
                let (l, r) = (left - WIDTH as f32 * 0.5, right - WIDTH as f32 * 0.5);
                points.extend([
                    vec3(l, 31., 0.4),
                    vec3(r, 31., 0.4),
                    vec3(r, 38., 0.4),
                    vec3(l, 38., 0.4),
                ]);
                if reverse {
                    [[i + 2, i + 1, i], [i + 3, i + 2, i]]
                } else {
                    [[i, i + 1, i + 2], [i, i + 2, i + 3]]
                }
            };
            let parent = [quad(32., 127.), quad(128., 224.)].concat();
            let detail = quad(32., 224.);
            for exact in [false, true] {
                let base = Surface::new(if exact { &detail } else { &parent });
                let fine = Surface::new(&detail);
                let mut scan = Scan::new();
                let mut budget = 1000;
                for (stack, surface) in [(&mut scan.low, &base), (&mut scan.high, &fine)] {
                    scan.scratch.links.resize(surface.edge_count, usize::MAX);
                    surface.cut(&points, stack, &mut budget).unwrap();
                    for row in stack {
                        row.prepare(&mut scan.scratch, &mut budget)
                    }
                }
                scan.project(Vec2::X, 1, &mut budget).unwrap();
                assert_eq!(scan.hits.len(), if exact { 0 } else { 5 });
                for hit in &scan.hits {
                    assert_eq!(hit.word as usize % WORDS, 1);
                    assert_eq!(hit.bits, 1 << 63);
                    assert!(hit.face < 2);
                }
                let mut votes = Votes::default();
                scan.collect(&mut votes).unwrap();
                assert_eq!(votes.groups.is_empty(), exact);
            }
        }
    }

    #[test]
    fn erosion_tracks_both_neighbors_without_wrapping_rows() {
        let mut scan = Scan::new();
        let rows = &mut scan.high;
        for r in rows.iter_mut() {
            r.spans.push((0, WIDTH))
        }
        assert_eq!(inside(rows, 9, 3, 1), u64::MAX);
        rows[8].spans = vec![(0, 191), (192, WIDTH)];
        assert_eq!(inside(rows, 9, 3, 1), u64::MAX << 32);
        rows[10].spans = vec![(0, 256), (257, WIDTH)];
        assert_eq!(inside(rows, 9, 3, 1), 0);
        assert_eq!(inside(rows, 0, 0, 1), 0);
        assert_eq!(inside(rows, 1, 0, 1), u64::MAX << 32);
        assert_eq!(inside(rows, 1, WORDS - 1, 1), u64::MAX >> 32);
        assert_eq!(inside(rows, ROWS - 1, WORDS - 1, 1), 0);
        assert_eq!(inside(rows, 90, 1, 3), u64::MAX << 32);
    }

    #[test]
    fn overlapping_surfaces_share_one_exact_vote_per_ray() {
        let mut scan = Scan::new();
        for row in &mut scan.high {
            row.spans.push((0, WIDTH))
        }
        scan.margin = 1;
        let word = 8 * WORDS + 2;
        for (face, bits) in [(2, 3), (0, 1), (3, 3), (1, 1)] {
            scan.hits.push(Hit {
                bits,
                word: word as u16,
                face,
            });
        }
        let mut votes = Votes::default();
        scan.collect(&mut votes).unwrap();
        let w = 9 * 4;
        assert_eq!(votes.groups.len(), 2);
        assert_eq!(votes.groups[&vec![0, 1, 2, 3]], (w, 1));
        assert_eq!(votes.groups[&vec![2, 3]], (w, 1));
    }

    // A concave loop with a branch, a disconnected open polyline and one
    // repeated point. Compare rotating supports to projecting every segment.
    #[test]
    fn turning_the_axis_preserves_the_exact_union_of_intervals() {
        let p = [
            (-90., -25.),
            (-24., 18.),
            (-75., 22.),
            (-30., 0.),
            (-50., -20.),
            (-10., 8.),
            (30., -25.),
            (40., 0.),
            (75., 11.),
            (25., 18.),
        ]
        .map(|(x, y)| Vec2::new(x, y));
        let mut row = Row::default();
        for (face, (a, b)) in [
            (0, 1),
            (1, 2),
            (2, 3),
            (3, 4),
            (4, 0),
            (1, 5),
            (6, 7),
            (7, 8),
            (8, 9),
            (8, 8),
        ]
        .into_iter()
        .enumerate()
        {
            row.cuts.push(Cut {
                a: p[a],
                b: p[b],
                face: face as u16,
                edge: [a as u32, b as u32],
            });
        }
        let mut scratch = Scratch {
            links: vec![usize::MAX; p.len()],
            ..Default::default()
        };
        row.prepare(&mut scratch, &mut 1000);
        assert_eq!(row.rings.len(), 2);
        let mut budget = 2000;
        for n in 0..256 {
            let (s, c) = (n as f32 * 0.031).sin_cos();
            let axis = Vec2::new(c, s);
            let mut expected = [false; WIDTH];
            for t in &row.cuts {
                let a = pixel(axis.dot(t.a));
                let b = pixel(axis.dot(t.b));
                expected[a.min(b)..a.max(b)].fill(true);
            }
            row.spans(axis, &mut budget, 0).unwrap();
            let mut actual = [false; WIDTH];
            for &(a, b) in &row.spans {
                actual[a..b].fill(true)
            }
            assert!(actual == expected, "span mismatch at turn {n}");
        }
        assert_eq!(budget, 2000 - 2 * 256);
    }

    #[test]
    fn large_cross_sections_and_incomplete_views_stay_bounded() {
        let faces = vec![[0u32, 1, 2]; MAX_CUTS / ROWS + 1];
        let points = [vec3(1., -1., 0.), vec3(2., 160., 0.), vec3(3., 160., 0.)];
        let surface = Surface::new(&faces);
        let mut scan = Scan::new();
        let mut budget = 1_000_000;
        assert!(surface.cut(&points, &mut scan.low, &mut budget).is_none());
        assert_eq!(
            scan.low.iter().map(|r| r.cuts.len()).sum::<usize>(),
            MAX_CUTS
        );
        assert!(scan.hits.is_empty());
    }

    #[test]
    fn intersecting_outlines_can_share_an_interval_without_inventing_hits() {
        let p = [
            (-8., -4.),
            (-2., -4.),
            (-2., 4.),
            (-8., 4.),
            (-4., 0.),
            (3., -2.),
            (3., 2.),
            (1., 6.),
            (7., 0.),
        ]
        .map(|(x, y)| Vec2::new(x, y));
        let mk = || {
            let mut row = Row::default();
            for (i, (a, b)) in [
                (0, 1),
                (1, 2),
                (2, 3),
                (3, 0),
                (4, 5),
                (5, 6),
                (6, 4),
                (7, 8),
            ]
            .into_iter()
            .enumerate()
            {
                row.cuts.push(Cut {
                    a: p[a],
                    b: p[b],
                    face: i as u16,
                    edge: [a as u32, b as u32],
                });
            }
            row
        };
        let mut s = Scratch {
            links: vec![usize::MAX; p.len()],
            ..Default::default()
        };
        let mut split = mk();
        split.prepare(&mut s, &mut 0);
        assert_eq!(split.rings.len(), 3);
        let mut merged = mk();
        let mut budget = 10_000;
        merged.prepare(&mut s, &mut budget);
        // Only the square and triangle intersect. The separate diagonal
        // overlaps their joint bounding box, but has a separating axis.
        assert_eq!(merged.rings.len(), 2);
        assert_eq!(merged.cuts.len(), 8);
        assert!(budget < 10_000);
        for n in 0..256 {
            let (sin, cos) = (n as f32 * 0.017).sin_cos();
            let axis = Vec2::new(cos, sin);
            split.spans(axis, &mut budget, 0).unwrap();
            merged.spans(axis, &mut budget, 0).unwrap();
            assert_eq!(merged.spans, split.spans, "direction {n}");
        }
    }

    #[test]
    fn a_tiny_guard_gap_never_votes_as_covered_at_its_own_center() {
        // Horizontal rays at this row have two real spans with a gap
        // across the boundary between words 1 and 2. Its neighbors may
        // still be well inside a sampled silhouette at a coarser pitch.
        let mut scan = Scan::new();
        let j = 20;
        let mut s = Scratch {
            links: vec![usize::MAX; 4],
            ..Default::default()
        };
        let mut budget = 1024;
        for row in &mut scan.high[j - 2..=j + 2] {
            for (i, (lo, hi)) in [(0., 127.), (130., 256.)].into_iter().enumerate() {
                let point = |x: f32| Vec2::new(x - WIDTH as f32 * 0.5, 0.);
                row.cuts.push(Cut {
                    a: point(lo),
                    b: point(hi),
                    face: i as u16,
                    edge: [2 * i as u32, 2 * i as u32 + 1],
                });
            }
            row.prepare(&mut s, &mut budget);
            row.spans(Vec2::X, &mut budget, 2).unwrap();
            assert_eq!(row.spans, [(0, 127), (130, 256)]);
            assert!(row.gaps.is_empty());
            row.spans(Vec2::X, &mut budget, 3).unwrap();
            assert_eq!(row.spans, [(0, 256)]);
            assert_eq!(row.gaps, [(127, 130)]);
        }
        scan.margin = 2;
        scan.sample(j, 64, 192, Vec2::X, &mut budget).unwrap();
        assert_eq!(scan.hits.len(), 2);
        assert_eq!(scan.hits[0].bits, (1 << 63) - 1);
        assert_eq!(scan.hits[1].bits, u64::MAX << 2);
        assert_eq!(scan.hits[0].face, 0);
        assert_eq!(scan.hits[1].face, 1);
    }
}
