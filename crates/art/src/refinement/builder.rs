//! A forest of spatial patches per material. Simplify unions bottom up so
//! error is monotone, the original vertex attributes survive, and the edge
//! shared by independently refined siblings is identical at every cut.
use super::*;
use meshopt::{SimplifyOptions as S, VertexDataAdapter, ffi};
use std::collections::VecDeque;

pub(super) trait Vertex: Point + bytemuck::Pod + Sync {
    fn attributes(&self) -> [f32; 5];
    /// Vertex colour, 0 to 1.
    fn paint(&self) -> [f32; 3];
    fn section(&self) -> u8 {
        0
    }
    /// Texture place and skin weights agree, so the two differ in shading or
    /// paint alone: the two sides of a hard edge.
    fn creased(&self, other: &Self) -> bool;
    /// The two may differ in their texture place as well, but in nothing else.
    fn alike(&self, other: &Self) -> bool;
    /// Joints and weights of a skinned vertex. Zero weights for rigid ones.
    fn influences(&self) -> [(u16, u8); 4] {
        [(0, 0); 4]
    }
    /// The solid part that a vertex belongs to, if one joint alone carries it.
    /// Parts that touch at rest move apart, such as the pieces of a wall that
    /// breaks, so nothing holds their surfaces together.
    fn part(&self) -> u32 {
        match self.influences().map(|(j, w)| (w > 0).then_some(j)) {
            [Some(j), None, None, None] | [None, Some(j), None, None] | [None, None, Some(j), None] | [None, None, None, Some(j)] => u32::from(j) + 1,
            _ => 0,
        }
    }
}
/// World and texture area of triangles, three source indices each.
fn area<V: Vertex>(vertices: &[V], ids: impl Iterator<Item = u32>) -> [f64; 2] {
    let mut sum = [0f64; 2];
    let ids = ids.collect::<Vec<_>>();
    for t in ids.chunks_exact(3) {
        let v = [t[0], t[1], t[2]].map(|i| &vertices[i as usize]);
        let [a, b, c] = v.map(|v| v.position().as_dvec3());
        sum[0] += 0.5 * (b - a).cross(c - a).length();
        let [p, q, r] = v.map(|v| { let x = v.attributes(); glam::dvec2(x[3] as f64, x[4] as f64) });
        sum[1] += 0.5 * (q - p).perp_dot(r - p).abs();
    }
    sum
}
/// Whether a simplified cutout keeps its covered area: the surface within
/// 1.5% of its area, the texture area within 0.5%.
fn covers(before: [f64; 2], after: [f64; 2]) -> bool {
    (after[0] - before[0]).abs() <= 0.015 * before[0] && (after[1] - before[1]).abs() <= 0.005 * before[1].max(1e-12)
}
/// The joint with the largest weight, lowest joint on a tie.
fn dominant<V: Vertex>(v: &V) -> Option<u16> {
    v.influences().into_iter().filter(|i| i.1 > 0).max_by_key(|&(j, w)| (w, std::cmp::Reverse(j))).map(|i| i.0)
}
impl Vertex for crate::visual::ModelVertex {
    fn paint(&self) -> [f32; 3] {
        std::array::from_fn(|k| f32::from(self.color[k]) / 255.)
    }
    fn attributes(&self) -> [f32; 5] {
        [
            self.normal[0] as f32 / 127.,
            self.normal[1] as f32 / 127.,
            self.normal[2] as f32 / 127.,
            self.uv[0],
            self.uv[1],
        ]
    }
    fn creased(&self, other: &Self) -> bool {
        self.uv.iter().zip(other.uv).all(|(a, b)| (a - b).abs() <= 1e-3)
            && self.alike(other)
    }
    fn alike(&self, other: &Self) -> bool {
        (self.joints, self.weights) == (other.joints, other.weights)
    }
    fn influences(&self) -> [(u16, u8); 4] {
        std::array::from_fn(|k| (self.joints[k], self.weights[k]))
    }
}
impl Vertex for crate::Vertex {
    fn paint(&self) -> [f32; 3] {
        std::array::from_fn(|k| f32::from(self.color[k]) / 255.)
    }
    fn attributes(&self) -> [f32; 5] {
        [
            self.normal[0] as f32 / 127.,
            self.normal[1] as f32 / 127.,
            self.normal[2] as f32 / 127.,
            self.uv[0] as f32 / 65535.,
            self.uv[1] as f32 / 65535.,
        ]
    }
    fn section(&self) -> u8 {
        self.finish[2]
    }
    fn creased(&self, other: &Self) -> bool {
        self.uv.iter().zip(other.uv).all(|(&a, b)| a.abs_diff(b) <= 32)
            && self.alike(other)
    }
    fn alike(&self, other: &Self) -> bool {
        (self.finish, self.tag) == (other.finish, other.tag)
    }
}

#[derive(Clone, Copy)]
struct Triangle {
    v: [u32; 3],
    center: Vec3,
    ordinal: usize,
}
struct Patch {
    node: Node,
    indices: Vec<u32>,
    children: Vec<Patch>,
}
pub(super) struct Draft {
    pub group: Group,
    pub indices: Vec<Vec<u32>>,
    /// Indices into the source vertices and the error of each level of the
    /// whole group, finest first.
    pub apex: Vec<(Vec<u32>, f32)>,
    /// How many indices at the front of each are of triangles whose back never
    /// shows.
    pub closed: Vec<u32>,
}

/// Pieces of a mesh that share no position with one another, such as the
/// boards of a fence or the bricks of a heap, and parts with a joint each. A cutout keeps all of them:
/// its cards are what covers the picture.
struct Islands {
    /// Island of each source vertex the mesh uses.
    of: Vec<u32>,
    triangles: Vec<u32>,
    /// The error at which an island can go: its second largest side, or the
    /// way to the nearest larger island if that is farther. A board in front
    /// of a wall goes once its width is too small to see. A board on its own,
    /// or one of the many that make up a floor, stays.
    alone: Vec<f32>,
}
impl Islands {
    fn new<V: Vertex>(vertices: &[V], faces: &[Triangle]) -> Self {
        let mut parent = (0..vertices.len() as u32).collect::<Vec<_>>();
        let mut at = BTreeMap::new();
        for f in faces {
            for &i in &f.v {
                let v = &vertices[i as usize];
                let first = *at.entry((v.position().to_array().map(f32::to_bits), v.section(), v.part())).or_insert(i);
                let (a, b) = (component(&mut parent, first), component(&mut parent, i));
                parent[b as usize] = a;
            }
            let a = component(&mut parent, f.v[0]);
            for &k in &f.v[1..] {
                let b = component(&mut parent, k);
                parent[b as usize] = a;
            }
        }
        drop(at);
        let mut names = BTreeMap::new();
        let mut of = vec![u32::MAX; vertices.len()];
        let mut lists: Vec<Vec<u32>> = vec![];
        for (k, f) in faces.iter().enumerate() {
            let root = component(&mut parent, f.v[0]);
            let id = *names.entry(root).or_insert(lists.len() as u32);
            if id as usize == lists.len() {
                lists.push(vec![])
            }
            for &i in &f.v {
                of[i as usize] = id
            }
            lists[id as usize].push(k as u32);
        }
        let corners = |k: u32| faces[k as usize].v.map(|i| vertices[i as usize].position());
        let around = |list: &[u32]| {
            list.iter().flat_map(|&k| corners(k)).fold((Vec3::splat(f32::MAX), Vec3::splat(-f32::MAX)), |b, p| (b.0.min(p), b.1.max(p)))
        };
        let bounds = lists.iter().map(|l| around(l)).collect::<Vec<_>>();
        let size = bounds.iter().map(|(lo, hi)| {
            let mut e = (*hi - *lo).to_array();
            e.sort_by(f32::total_cmp);
            e[1]
        }).collect::<Vec<_>>();
        let mut order = (0..lists.len()).collect::<Vec<_>>();
        order.sort_by(|&a, &b| size[b].total_cmp(&size[a]).then(a.cmp(&b)));
        // Boxes around short runs of triangles, largest island first.
        let mut runs: Vec<(f32, Vec3, Vec3, &[u32])> = vec![];
        for &i in &order {
            for run in lists[i].chunks(32) {
                let (lo, hi) = around(run);
                runs.push((size[i], lo, hi, run));
            }
        }
        let mut alone = vec![f32::INFINITY; lists.len()];
        for &i in &order {
            let (lo, hi) = bounds[i];
            let center = (lo + hi) * 0.5;
            let mut near = f32::INFINITY;
            for (larger, lo, hi, run) in &runs {
                if *larger < size[i] * 1.25 || near <= size[i] {
                    break;
                }
                if center.clamp(*lo, *hi).distance_squared(center) >= near * near {
                    continue;
                }
                for &k in *run {
                    near = near.min(closest(center, corners(k)).distance(center));
                }
            }
            alone[i] = size[i].max(near);
        }
        Self { of, triangles: lists.iter().map(|l| l.len() as u32).collect(), alone }
    }
    /// The triangles left without the islands that can go at this error, and
    /// the error of the ones that went.
    fn drop(&self, indices: &[u32], limit: f32, may: impl Fn(u32) -> bool) -> (Vec<u32>, f32) {
        let mut kept = Vec::with_capacity(indices.len());
        let mut lost = 0f32;
        for t in indices.chunks_exact(3) {
            let island = self.of[t[0] as usize];
            let alone = self.alone[island as usize];
            if alone <= limit && may(island) {
                lost = lost.max(alone);
            } else {
                kept.extend_from_slice(t);
            }
        }
        (kept, lost)
    }
    /// The islands with every triangle among these, in order.
    fn whole(&self, faces: &[Triangle]) -> Vec<u32> {
        let mut ids = faces.iter().map(|f| self.of[f.v[0] as usize]).collect::<Vec<_>>();
        ids.sort_unstable();
        ids.chunk_by(|a, b| a == b).filter(|run| run.len() == self.triangles[run[0] as usize] as usize).map(|run| run[0]).collect()
    }
}

/// Parts of the texture that the surface uses apart from one another.
///
/// Where a tile repeats, or a strip of trim serves many walls, the same place
/// of the texture lies on several surfaces. Any other place in that region
/// shows the same material, so a seam within it can go. In a layout that gives
/// each surface a place of its own, what lies between two of them is a
/// stranger's, and nothing may stretch across.
struct Regions {
    /// Region of each source vertex the mesh uses.
    of: Vec<u32>,
    /// Whether the region repeats.
    repeats: Vec<bool>,
}
impl Regions {
    fn new<V: Vertex>(vertices: &[V], faces: &[Triangle]) -> Self {
        let place = |i: u32| { let a = vertices[i as usize].attributes(); [a[3], a[4]] };
        let mut parent = (0..vertices.len() as u32).collect::<Vec<_>>();
        let mut at = BTreeMap::new();
        for f in faces {
            for &i in &f.v {
                let first = *at.entry((vertices[i as usize].position().to_array().map(f32::to_bits), place(i).map(f32::to_bits))).or_insert(i);
                let (a, b) = (component(&mut parent, first), component(&mut parent, i));
                parent[b as usize] = a;
            }
            let a = component(&mut parent, f.v[0]);
            for &k in &f.v[1..] {
                let b = component(&mut parent, k);
                parent[b as usize] = a;
            }
        }
        drop(at);
        // Per chart its box in the texture and the area of its triangles.
        let mut names = BTreeMap::new();
        let mut charts: Vec<([[f32; 2]; 2], f64)> = vec![];
        let mut chart = vec![u32::MAX; vertices.len()];
        for f in faces {
            let id = *names.entry(component(&mut parent, f.v[0])).or_insert(charts.len() as u32);
            if id as usize == charts.len() {
                charts.push(([[f32::MAX; 2], [-f32::MAX; 2]], 0.));
            }
            let c = &mut charts[id as usize];
            let [a, b, d] = f.v.map(place);
            for (&i, p) in f.v.iter().zip([a, b, d]) {
                chart[i as usize] = id;
                for k in 0..2 {
                    c.0[0][k] = c.0[0][k].min(p[k]);
                    c.0[1][k] = c.0[1][k].max(p[k]);
                }
            }
            c.1 += (f64::from(b[0] - a[0]) * f64::from(d[1] - a[1]) - f64::from(d[0] - a[0]) * f64::from(b[1] - a[1])).abs() * 0.5;
        }
        // Cut the texture straight across wherever no chart is in the way.
        let mut region = vec![0u32; charts.len()];
        let mut repeats = vec![];
        let mut work = vec![((0..charts.len() as u32).collect::<Vec<_>>(), 0usize, false)];
        while let Some((mut list, axis, whole)) = work.pop() {
            list.sort_unstable_by(|&a, &b| charts[a as usize].0[0][axis].total_cmp(&charts[b as usize].0[0][axis]).then(a.cmp(&b)));
            let mut runs: Vec<Vec<u32>> = vec![];
            let mut end = -f32::MAX;
            for i in list {
                let [lo, hi] = charts[i as usize].0;
                if runs.is_empty() || lo[axis] > end {
                    runs.push(vec![]);
                }
                runs.last_mut().unwrap().push(i);
                end = end.max(hi[axis]);
            }
            // Neither axis parts them any more.
            if runs.len() == 1 && whole {
                let list = &runs[0];
                let (mut lo, mut hi, mut area) = ([f32::MAX; 2], [-f32::MAX; 2], 0.);
                for &i in list {
                    let c = &charts[i as usize];
                    for k in 0..2 {
                        lo[k] = lo[k].min(c.0[0][k]);
                        hi[k] = hi[k].max(c.0[1][k]);
                    }
                    area += c.1;
                    region[i as usize] = repeats.len() as u32;
                }
                repeats.push(area >= 2. * f64::from(hi[0] - lo[0]) * f64::from(hi[1] - lo[1]));
                continue;
            }
            let alone = runs.len() == 1;
            work.extend(runs.into_iter().map(|run| (run, 1 - axis, alone)));
        }
        for c in &mut chart {
            if *c != u32::MAX {
                *c = region[*c as usize]
            }
        }
        Self { of: chart, repeats }
    }
}

/// Which source vertices lie on an open edge of the whole mesh.
fn rim<V: Vertex>(vertices: &[V], faces: &[Triangle]) -> Vec<bool> {
    let mut at = BTreeMap::new();
    let mut spot = vec![u32::MAX; vertices.len()];
    for i in faces.iter().flat_map(|f| f.v) {
        let v = &vertices[i as usize];
        spot[i as usize] = *at.entry((v.position().to_array().map(f32::to_bits), v.section(), v.part())).or_insert(i);
    }
    let edges = border(&faces.iter().flat_map(|f| f.v.map(|i| spot[i as usize])).collect::<Vec<_>>());
    let mut open = vec![false; vertices.len()];
    for &(a, b) in edges.keys() {
        open[a as usize] = true;
        open[b as usize] = true;
    }
    spot.iter().map(|&i| i != u32::MAX && open[i as usize]).collect()
}

/// The point of a triangle closest to `p`.
fn closest(p: Vec3, [a, b, c]: [Vec3; 3]) -> Vec3 {
    let (ab, ac, ap) = (b - a, c - a, p - a);
    let (d1, d2) = (ab.dot(ap), ac.dot(ap));
    if d1 <= 0. && d2 <= 0. {
        return a;
    }
    let bp = p - b;
    let (d3, d4) = (ab.dot(bp), ac.dot(bp));
    if d3 >= 0. && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0. && d1 >= 0. && d3 <= 0. {
        return a + ab * (d1 / (d1 - d3));
    }
    let cp = p - c;
    let (d5, d6) = (ab.dot(cp), ac.dot(cp));
    if d6 >= 0. && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0. && d2 >= 0. && d6 <= 0. {
        return a + ac * (d2 / (d2 - d6));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0. && d4 - d3 >= 0. && d5 - d6 >= 0. {
        return b + (c - b) * ((d4 - d3) / ((d4 - d3) + (d5 - d6)));
    }
    let sum = va + vb + vc;
    if sum == 0. {
        return a;
    }
    a + ab * (vb / sum) + ac * (vc / sum)
}

/// One run of the edge collapser. The binding's locks are booleans, which
/// cannot say that a seam is protected, so this calls the library directly.
#[allow(clippy::too_many_arguments)]
fn reduce(indices: &[u32], points: &VertexDataAdapter, attributes: &[f32], locks: &[u8], target: usize, limit: f32, open: bool, whole: bool, error: &mut f32) -> Vec<u32> {
    // Across a hard edge the shading of a whole face is at stake.
    // Crossing a hard edge turns the shading of what is left and spreads one
    // side's paint, so both count toward the error.
    let (shade, paint) = if open { (0.03, 0.1) } else { (0.012, 0.) };
    let weights = [shade, shade, shade, 0.037, 0.037, paint, paint, paint];
    let mut options = S::LockBorder | S::Regularize | S::ErrorAbsolute;
    if open {
        options |= S::Permissive
    }
    if whole {
        options.remove(S::LockBorder);
        // A few triangles out of a large mesh.
        if indices.len() * 4 < points.vertex_count {
            options |= S::Sparse
        }
    }
    let mut out = vec![0u32; indices.len()];
    assert!(attributes.len() == points.vertex_count * weights.len() && locks.len() == points.vertex_count);
    // SAFETY: the library writes at most `indices.len()` indices and reads
    // `vertex_count` positions, locks and attribute rows, checked above.
    let count = unsafe {
        ffi::meshopt_simplifyWithAttributes(
            out.as_mut_ptr(),
            indices.as_ptr(),
            indices.len(),
            points.pos_ptr(),
            points.vertex_count,
            points.vertex_stride,
            attributes.as_ptr(),
            weights.len() * 4,
            weights.as_ptr(),
            weights.len(),
            locks.as_ptr(),
            target,
            limit,
            options.bits(),
            error,
        )
    };
    out.truncate(count);
    out
}

/// `meshopt_SimplifyVertex_Lock` and `_Protect`, which the binding leaves out.
const LOCK: u8 = 1;
const PROTECT: u8 = 2;

/// Triangles of a whole level below which a coarser one is not worth its place.
const FEW: usize = 64;

struct Builder<'a, V> {
    vertices: &'a [V],
    /// Some vertex carries skin weights: lock dominant joint changes.
    skinned: bool,
    /// Every triangle belongs to a solid part. See `Vertex::part`.
    solid: bool,
    /// An alpha-tested surface: keep its covered area at every level.
    cutout: bool,
    // Scratch map remaps sparse source indices locally for each simplifier
    // invocation. Never allocate the complete asset's vertex set per patch.
    remap: Vec<u32>,
    /// Pieces that share no position with any other.
    islands: Islands,
    regions: Regions,
    /// Source vertices on an open edge of the whole mesh, where a neighbour
    /// may go on.
    rim: Vec<bool>,
    edges: Edges,
    target: usize,
    limit:f32,
}

// Directed edge cancellation. Keeping every unmatched edge is stricter than
// preserving boundary positions alone (and catches a changed triangulation).
fn border(indices: &[u32]) -> BTreeMap<(u32, u32), i32> {
    let mut edges = BTreeMap::new();
    for v in indices.chunks_exact(3) {
        for (a, b) in [(v[0], v[1]), (v[1], v[2]), (v[2], v[0])] {
            if a != b {
                *edges.entry((a.min(b), a.max(b))).or_insert(0) += if a < b { 1 } else { -1 };
            }
        }
    }
    edges.retain(|_, d| *d != 0);
    edges
}

fn component(parent: &mut [u32], mut i: u32) -> u32 {
    while parent[i as usize] != i {
        let next = parent[i as usize];
        parent[i as usize] = parent[next as usize];
        i = next;
    }
    i
}

/// Triangles that share an edge by position, for each source triangle.
struct Edges {
    first: Vec<u32>,
    other: Vec<u32>,
    /// Which half each triangle is in while a set is being split, else 0.
    side: Vec<u8>,
}
impl Edges {
    fn new<V: Vertex>(vertices: &[V], faces: &[Triangle]) -> Self {
        let mut at = BTreeMap::new();
        let mut same = vec![u32::MAX; vertices.len()];
        for &i in faces.iter().flat_map(|f| &f.v) {
            if same[i as usize] == u32::MAX {
                let v = &vertices[i as usize];
                same[i as usize] = *at.entry((v.position().to_array().map(f32::to_bits), v.part())).or_insert(i);
            }
        }
        drop(at);
        let mut edges = Vec::with_capacity(faces.len() * 3);
        for f in faces {
            let v = f.v.map(|i| same[i as usize]);
            for (a, b) in [(v[0], v[1]), (v[1], v[2]), (v[2], v[0])] {
                edges.push((a.min(b), a.max(b), f.ordinal as u32));
            }
        }
        edges.sort_unstable();
        // An edge many triangles meet at joins each to the few beside it.
        let mut pairs = vec![];
        for run in edges.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)) {
            for (k, a) in run.iter().enumerate() {
                for b in run[k + 1..].iter().take(3) {
                    if a.2 != b.2 {
                        pairs.push((a.2, b.2));
                        pairs.push((b.2, a.2));
                    }
                }
            }
        }
        pairs.sort_unstable();
        let mut first = vec![0u32; faces.len() + 1];
        for p in &pairs {
            first[p.0 as usize + 1] += 1
        }
        for k in 0..faces.len() {
            first[k + 1] += first[k]
        }
        Self { first, other: pairs.into_iter().map(|p| p.1).collect(), side: vec![0; faces.len()] }
    }
    fn around(&self, t: usize) -> &[u32] {
        &self.other[self.first[t] as usize..self.first[t + 1] as usize]
    }
    /// Neighbours in the other half less those in the same one. Moving the
    /// triangle over shortens the border by this many edges.
    fn gain(&self, t: usize) -> i32 {
        let own = self.side[t];
        self.around(t).iter().map(|&o| match self.side[o as usize] {
            0 => 0,
            s if s == own => -1,
            _ => 1,
        }).sum()
    }
    /// Halve the triangles near `count`, along the axis whose middle cuts the
    /// fewest edges, then move triangles over while that shortens the border.
    /// The points on a border cannot move in either half, so a short one
    /// leaves more to simplify. `slack` is how far the halves may drift.
    fn split<'t>(&mut self, faces: &'t mut [Triangle], count: usize, slack: usize) -> (&'t mut [Triangle], &'t mut [Triangle]) {
        let mut best: Option<(usize, usize)> = None;
        for axis in 0..3 {
            halve(faces, count, axis);
            self.mark(faces, count);
            let cut = faces[..count].iter().map(|f| self.around(f.ordinal).iter().filter(|&&o| self.side[o as usize] == 2).count()).sum();
            if best.is_none_or(|b| cut < b.0) {
                best = Some((cut, axis));
            }
        }
        halve(faces, count, best.map_or(0, |b| b.1));
        self.mark(faces, count);
        let mut low = count;
        for _ in 0..8 {
            let mut moved = false;
            for f in &*faces {
                let t = f.ordinal;
                let leaving = self.side[t] == 1;
                let next = if leaving { low - 1 } else { low + 1 };
                if next.abs_diff(count) > slack || next == 0 || next == faces.len() {
                    continue;
                }
                let gain = self.gain(t);
                if gain > 0 || gain == 0 && next.abs_diff(count) < low.abs_diff(count) {
                    self.side[t] = if leaving { 2 } else { 1 };
                    low = next;
                    moved = true;
                }
            }
            if !moved {
                break;
            }
        }
        faces.sort_unstable_by_key(|f| (self.side[f.ordinal], f.ordinal));
        for f in &*faces {
            self.side[f.ordinal] = 0
        }
        faces.split_at_mut(low)
    }
    fn mark(&mut self, faces: &[Triangle], count: usize) {
        for (k, f) in faces.iter().enumerate() {
            self.side[f.ordinal] = if k < count { 1 } else { 2 }
        }
    }
}
fn halve(faces: &mut [Triangle], count: usize, axis: usize) {
    faces.select_nth_unstable_by(count, |a, b| {
        a.center[axis]
            .total_cmp(&b.center[axis])
            .then(a.ordinal.cmp(&b.ordinal))
    });
}

impl<V: Vertex> Builder<'_, V> {
    /// Reduce the triangles of one patch toward the target. `whole` marks the
    /// islands that lie in this patch entirely and `inherited` is the error
    /// its children already carry. Returns the triangles and their error.
    fn simplify(&mut self, indices: &[u32], whole: &[u32], inherited: f32) -> Option<(Vec<u32>, f32)> {
        let target = (self.target * 3).min((indices.len() / 6) * 3);
        let mut best: Option<(Vec<u32>, f32)> = None;
        // Spend the error in steps, so that a piece too small to see goes
        // before a larger one loses its shape.
        for budget in [0.0625, 0.25, 1.].map(|k| self.limit * k) {
            let dropped = inherited.max(budget);
            let (kept, lost) = self.islands.drop(indices, dropped, |island| !self.cutout && whole.binary_search(&island).is_ok());
            if kept.is_empty() {
                break;
            }
            let mut remap = std::mem::take(&mut self.remap);
            let reduced = self.collapse(&mut remap, &kept, target, budget, false);
            self.remap = remap;
            let (next, error) = reduced.unwrap_or((kept, 0.));
            // The larger of the two, not their sum: a surface seldom strays the
            // same way twice, and a sum over the levels calls for all of the
            // triangles long before they can be seen.
            let error = inherited.max(error).max(lost);
            if next.len() < best.as_ref().map_or(indices.len(), |b| b.0.len()) {
                best = Some((next, error));
            }
            if best.as_ref().is_some_and(|b| b.0.len() <= target) {
                break;
            }
        }
        best
    }

    /// Collapse edges until `target` indices or `limit` is reached.
    /// `open` allows collapses across hard edges from the start.
    ///
    /// Solid parts are done one by one. The simplifier would join them where
    /// they touch, and one that cannot get simpler must not hold up the rest.
    ///
    /// `whole` says that the triangles are all there are, so nothing has to fit
    /// to them but a neighbour at the rim, and only the error limits what goes.
    /// `remap` has a free place for every vertex and gets it back that way.
    fn collapse(&self, remap: &mut [u32], indices: &[u32], target: usize, limit: f32, whole: bool) -> Option<(Vec<u32>, f32)> {
        let whole = whole && !self.cutout;
        if !self.solid {
            return self.collapse_surface(remap, indices, if whole { 0 } else { target }, limit, whole);
        }
        let mut parts = BTreeMap::<u32, Vec<u32>>::new();
        for t in indices.chunks_exact(3) {
            parts.entry(self.vertices[t[0] as usize].part()).or_default().extend_from_slice(t);
        }
        let (mut out, mut error, mut simpler) = (Vec::with_capacity(indices.len()), 0f32, false);
        for ids in parts.into_values() {
            // As much of the target as of the triangles, but enough for a box.
            let share = (target as u64 * ids.len() as u64 / indices.len() as u64) as usize / 3 * 3;
            match self.collapse_surface(remap, &ids, if whole { 0 } else { share.max(36) }, limit, whole) {
                Some((next, off)) => {
                    out.extend(next);
                    error = error.max(off);
                    simpler = true;
                }
                None => out.extend(ids),
            }
        }
        simpler.then_some((out, error))
    }
    fn collapse_surface(&self, remap: &mut [u32], indices: &[u32], target: usize, limit: f32, whole: bool) -> Option<(Vec<u32>, f32)> {
        let mut original = Vec::new();
        let mut local = Vec::with_capacity(indices.len());
        for &v in indices {
            let slot = &mut remap[v as usize];
            if *slot == u32::MAX {
                *slot = original.len() as u32;
                original.push(v);
            }
            local.push(*slot);
        }
        let mut attrs = Vec::with_capacity(original.len() * 8);
        let mut points = Vec::with_capacity(original.len());
        for &i in &original {
            remap[i as usize] = u32::MAX;
            let v = &self.vertices[i as usize];
            attrs.extend(v.attributes());
            attrs.extend(v.paint());
            points.push(v.position().to_array());
        }
        let mut locks = vec![0u8; original.len()];
        // A UV seam inside a patch is not a geometric boundary. The
        // simplifier retains separate attribute vertices on either side.
        // Lock every copy of each exposed *position* and reject the result
        // if the complete directed boundary differs after simplification.
        // Keep different materials separate even if they share positions, and
        // solid parts that touch.
        let mut positional=BTreeMap::new();
        let equivalents=points.iter().zip(&original).enumerate().map(|(i,(point,id))|{
            let v=&self.vertices[*id as usize];
            *positional.entry((point.map(f32::to_bits),v.section(),v.part())).or_insert(i as u32)
        }).collect::<Vec<_>>();
        let geometric=|indices:&[u32]|indices.iter().map(|&i|equivalents[i as usize]).collect::<Vec<_>>();
        let topology=geometric(&local);
        let edges = border(&topology);
        for &(a, b) in edges.keys() {
            for i in [a, b] {
                if !whole || self.rim[original[i as usize] as usize] {
                    locks[i as usize] = LOCK
                }
            }
        }
        // Two sides of a hard edge may collapse together. Where the texture
        // place jumps as well, the seam holds.
        let mut creases = false;
        for (i,&equiv) in equivalents.iter().enumerate(){
            locks[i]=locks[equiv as usize]&LOCK;
            if i as u32!=equiv{
                let (a,b)=(&self.vertices[original[i] as usize],&self.vertices[original[equiv as usize] as usize]);
                let region=|i:usize|self.regions.of[original[i] as usize];
                let same=a.creased(b)||a.alike(b)&&region(i)==region(equiv as usize)&&self.regions.repeats[region(i) as usize];
                creases|=same;
                if !same{locks[i]|=PROTECT}
            }
        }
        // Preserve every connected island, including closed ones that have
        // no open edges. A disconnected trim piece cannot disappear silently.
        let mut parent = equivalents.clone();
        for v in local.chunks_exact(3) {
            let a = component(&mut parent, v[0]);
            for &k in &v[1..] {
                let b = component(&mut parent, k);
                parent[b as usize] = a;
            }
        }
        let mut seen = vec![false; original.len()];
        for v in local.chunks_exact(3) {
            let k = component(&mut parent, v[0]) as usize;
            if !seen[k] && !whole {
                seen[k] = true;
                for &i in v {
                    locks[i as usize] |= LOCK
                }
            }
        }
        // A skinned surface collapses only inside one dominant joint. Where
        // the dominant joint changes, vertices keep their weights at every
        // level, so the bend reads the same on parent and children.
        if self.skinned {
            for t in local.chunks_exact(3) {
                for k in 0..3 {
                    let (a, b) = (t[k] as usize, t[(k + 1) % 3] as usize);
                    if dominant(&self.vertices[original[a] as usize]) != dominant(&self.vertices[original[b] as usize]) {
                        locks[a] |= LOCK;
                        locks[b] |= LOCK;
                    }
                }
            }
        }
        if locks.iter().all(|v| v & LOCK != 0) {
            return None;
        }
        let adapter = VertexDataAdapter::new(bytemuck::cast_slice(&points), 12, 0).ok()?;
        let mut error = 0.;
        let mut target = target.min((local.len() / 6) * 3);
        let mut open = whole && creases;
        let source = self.cutout.then(|| self.area(&original, &local));
        let mut reduced = loop {
            let reduced = reduce(&local, &adapter, &attrs, &locks, target, limit, open, whole, &mut error);
            // Hard edges hold until nothing else is left to collapse.
            if creases && !open && source.is_none() && reduced.len() > target {
                open = true;
                continue;
            }
            // An alpha test passes on a fixed share of texture area, so a
            // cutout keeps its covered area while the surface keeps its
            // area and the texture area it spans, without folds. Back off
            // toward the input until it does, or keep the input.
            let Some(before) = source else { break reduced };
            if covers(before, self.area(&original, &reduced)) {
                break reduced;
            }
            let next = ((target + local.len()) / 6) * 3;
            if next >= local.len() || next <= target {
                return None;
            }
            target = next;
        };
        if whole {
            // Islands that could go are gone by now. One that collapsed to
            // nothing comes back with its last few triangles.
            let mut left = vec![false; original.len()];
            for &i in &reduced {
                left[component(&mut parent, i) as usize] = true;
            }
            let mut gone = BTreeMap::<u32, Vec<u32>>::new();
            for t in local.chunks_exact(3) {
                let k = component(&mut parent, t[0]);
                if !left[k as usize] {
                    gone.entry(k).or_default().extend_from_slice(t);
                }
            }
            for ids in gone.into_values() {
                let mut off = 0.;
                let few = reduce(&ids, &adapter, &attrs, &locks, ids.len().min(12), limit, open, whole, &mut off);
                error = error.max(off);
                reduced.extend(if few.is_empty() { ids } else { few });
            }
        }
        if reduced.len() >= indices.len()
            || reduced.is_empty()
            || !error.is_finite()
            || error < 0.
            || !whole && border(&geometric(&reduced)) != edges
        {
            return None;
        }
        for &i in &reduced {
            let k = component(&mut parent, i);
            seen[k as usize] = false
        }
        if seen.into_iter().any(|v| v) {
            return None;
        }
        let triangles = meshopt::optimize_vertex_cache(&reduced, original.len())
            .into_iter()
            .map(|i| original[i as usize])
            .collect::<Vec<_>>();
        if triangles.chunks_exact(3).any(|face| {
            let section = self.vertices[face[0] as usize].section();
            face[1..]
                .iter()
                .any(|&v| self.vertices[v as usize].section() != section)
        }) {
            return None;
        }
        Some((triangles, error))
    }

    /// World and texture area of triangles given in source indices.
    fn covered(&self, ids: &[u32]) -> [f64; 2] {
        area(self.vertices, ids.iter().copied())
    }
    /// World and texture area of triangles given in local indices.
    fn area(&self, original: &[u32], local: &[u32]) -> [f64; 2] {
        area(self.vertices, local.iter().map(|&i| original[i as usize]))
    }

    /// Whole levels of the group, for views where all of it may be coarse.
    /// Borders between patches do not bind here, so at the same error a
    /// level holds far fewer triangles than the patches together. Each is
    /// simplified from the source, not from the level before, so its error
    /// is its own. Each may lose half as much again as the last, from half of
    /// the source down to a few triangles, or until a tenth of its size is lost:
    /// a house of thirty pixels takes no more than what thirty pixels show, and
    /// a scene may hold thousands of them. One try
    /// does not depend on another, so several run at once where there are
    /// `threads` for them.
    fn apex(&self, source: &[u32], coarse: usize, threads: usize) -> Vec<(Vec<u32>, f32)> {
        let goal = (coarse / 3).clamp(4, FEW) * 3;
        // Past a tenth of its size nobody can tell what the model is.
        let most = self.limit * 12.;
        // A cutout's covered area is held against the source.
        let covered = self.cutout.then(|| self.covered(source));
        let mut levels: Vec<(Vec<u32>, f32)> = vec![];
        let limits = std::iter::successors(Some(self.limit * 0.0625), |l| Some(l * 1.5)).take_while(|l| *l <= most * 1.5).collect::<Vec<_>>();
        let tries = limits.chunks(threads.max(1)).flat_map(|some| {
            crate::work::spread(some, |_| 0, |&limit| {
                let (kept, lost) = self.islands.drop(source, limit, |_| !self.cutout);
                if kept.is_empty() {
                    return None;
                }
                let mut remap = vec![u32::MAX; self.vertices.len()];
                let (next, error) = self.collapse(&mut remap, &kept, goal, limit, true).unwrap_or((kept, 0.));
                Some((next, error, lost))
            })
        });
        for made in tries {
            let Some((next, error, lost)) = made else { break };
            if covered.is_some_and(|before| !covers(before, self.covered(&next))) {
                break;
            }
            let (last, floor) = levels.last().map_or((source.len(), 0.), |l| (l.0.len(), l.1));
            let done = next.len() <= goal;
            if next.len() * 4 <= last * 3 && next.len() * 2 <= source.len() {
                levels.push((next, error.max(lost).max(floor)));
            }
            if done {
                break;
            }
        }
        // Of too many, those go that serve the fewest views: with little less
        // to draw than the one before, or little more error in the one after.
        while levels.len() > MAX_APEX {
            let worth = |k: usize| {
                let error = |k: usize| f64::from(levels[k].1.min(most).max(self.limit * 1e-3)).ln();
                (levels[k - 1].0.len() as f64 / levels[k].0.len() as f64).ln() * (error(k + 1) - error(k))
            };
            let k = (1..levels.len() - 1).min_by(|&a, &b| worth(a).total_cmp(&worth(b))).unwrap();
            levels.remove(k);
        }
        levels
    }

    fn partition(&mut self, faces: &mut [Triangle], parts: usize, out: &mut Vec<Patch>) {
        if parts == 1 {
            out.push(self.node(faces));
            return;
        }
        let middle = parts / 2;
        // Leaves hold at most `target` triangles, so the halves of the last
        // splits drift only into the room their leaves have left.
        let count = faces.len() * middle / parts;
        let slack = (self.target * middle).saturating_sub(count).min((self.target * (parts - middle)).saturating_sub(faces.len() - count));
        let slack = if faces.len() > self.target * parts { count / 8 } else { slack };
        let (left, right) = self.edges.split(faces, count, slack);
        self.partition(left, middle, out);
        self.partition(right, parts - middle, out);
    }

    fn node(&mut self, faces: &mut [Triangle]) -> Patch {
        let mut low = Vec3::splat(f32::MAX);
        let mut high = -low;
        for f in &*faces {
            for j in f.v {
                let p = self.vertices[j as usize].position();
                low = low.min(p);
                high = high.max(p);
            }
        }
        let mut node = Node {
            min: low.to_array(),
            max: high.to_array(),
            ..Default::default()
        };
        let parts = faces.len().div_ceil(self.target).min(4);
        let mut children = vec![];
        if parts > 1 {
            self.partition(faces, parts, &mut children);
            let indices = children
                .iter()
                .flat_map(|child| child.indices.iter().copied())
                .collect::<Vec<_>>();
            let inherited = children.iter().fold(0f32, |e, c| e.max(c.node.error));
            let whole = self.islands.whole(faces);
            let (indices, error) = self.simplify(&indices, &whole, inherited).unwrap_or((indices, inherited));
            node.error = error;
            // With identical geometry and no descendants, keep one leaf.
            // Dropping a redundant level also reduces page dependencies.
            if children.iter().all(|c| c.children.is_empty())
                && children.iter().map(|c| c.indices.len()).sum::<usize>() == indices.len()
            {
                children.clear();
            }
            return Patch {
                node,
                indices,
                children,
            };
        }
        let indices = faces.iter().flat_map(|f| f.v).collect();
        Patch {
            node,
            indices,
            children,
        }
    }
}

/// Per node, each joint's box over the node's own vertices, then merged
/// upward. Children follow their parents, so a reverse pass sees every
/// child complete before its parent.
fn bones<V: Vertex>(vertices: &[V], indices: &[Vec<u32>], nodes: &[Node]) -> Vec<Vec<Bone>> {
    let mut out = indices.iter().map(|ids| {
        let mut joints = BTreeMap::<u16, (Vec3, Vec3)>::new();
        for &i in ids {
            let v = &vertices[i as usize];
            let p = v.position();
            for (joint, weight) in v.influences() {
                if weight > 0 {
                    let b = joints.entry(joint).or_insert((p, p));
                    *b = (b.0.min(p), b.1.max(p));
                }
            }
        }
        joints.into_iter().map(|(j, (lo, hi))| Bone(j, lo.to_array(), hi.to_array())).collect::<Vec<_>>()
    }).collect::<Vec<_>>();
    for n in (0..nodes.len()).rev() {
        for c in nodes[n].child_range() {
            let child = std::mem::take(&mut out[c]);
            for b in &child {
                match out[n].binary_search_by_key(&b.0, |x| x.0) {
                    Ok(k) => {
                        let a = &mut out[n][k];
                        *a = Bone(a.0, Vec3::from(a.1).min(b.1.into()).to_array(), Vec3::from(a.2).max(b.2.into()).to_array());
                    }
                    Err(k) => out[n].insert(k, *b),
                }
            }
            out[c] = child;
        }
    }
    out
}

pub(super) fn build<V: Vertex>(
    vertices: &[V],
    indices: &[u32],
    coarse: usize,
    settings: Settings,
    slot: u32,
    piece: u32,
) -> Option<Draft> {
    build_on(1, vertices, indices, coarse, settings, slot, piece)
}
/// The same with `threads` at its disposal, which change nothing in the result.
pub(super) fn build_on<V: Vertex>(
    threads: usize,
    vertices: &[V],
    indices: &[u32],
    coarse: usize,
    settings: Settings,
    slot: u32,
    piece: u32,
) -> Option<Draft> {
    let count = indices.len() / 3;
    if count < settings.leaf_triangles * 2
        || indices.len() % 3 != 0
        || indices.iter().any(|&k| k as usize >= vertices.len())
    {
        return None;
    }
    let target = settings.leaf_triangles;
    // Exporters may emit a vertex per polygon corner even on a continuous
    // surface. Weld only bit-identical complete attributes, never position
    // alone. This restores adjacency without merging UV or shading seams.
    let mut shared=BTreeMap::<&[u8],u32>::new();
    let mut canonical=vec![u32::MAX;vertices.len()];
    let mut bounds=(Vec3::splat(f32::MAX),Vec3::splat(-f32::MAX));
    for &i in indices {
        let slot=&mut canonical[i as usize];
        if *slot==u32::MAX {
            *slot=*shared.entry(bytemuck::bytes_of(&vertices[i as usize])).or_insert(i);
            let point=vertices[i as usize].position();
            bounds=(bounds.0.min(point),bounds.1.max(point));
        }
    }
    drop(shared);
    let mut faces = indices
        .chunks_exact(3)
        .enumerate()
        .map(|(ordinal, p)| {
            let position = |i: usize| vertices[p[i] as usize].position();
            Triangle {
                v: [p[0], p[1], p[2]].map(|i|canonical[i as usize]),
                center: (position(0) + position(1) + position(2)) * (1. / 3.),
                ordinal,
            }
        })
        .collect::<Vec<_>>();
    drop(canonical);
    let islands = Islands::new(vertices, &faces);
    let regions = Regions::new(vertices, &faces);
    let rim = rim(vertices, &faces);
    let edges = Edges::new(vertices, &faces);
    // Keep root patches bounded, while respecting the requested startup
    // triangle budget as closely as shared boundaries permit.
    let roots = coarse
        .div_ceil(target)
        .max(count.div_ceil(target * 64))
        .min((count / (target * 3)).max(1));
    let skinned = settings.skinned;
    let cutout = settings.cutout;
    let solid = skinned && faces.iter().all(|f| {
        let [a, b, c] = f.v.map(|i| vertices[i as usize].part());
        a > 0 && a == b && b == c
    });
    let mut builder = Builder {
        vertices,
        skinned,
        solid,
        cutout,
        remap: vec![u32::MAX; vertices.len()],
        islands,
        regions,
        rim,
        edges,
        target,
        // Bound the per-step simplification error even when a patch is
        // pinned as the only available representation for many frames.
        // This is a QEM target, not a bound on screen-space coverage.
        limit:(bounds.1-bounds.0).length()*0.008,
    };
    let source = faces.iter().flat_map(|f| f.v).collect::<Vec<_>>();
    let mut front = Vec::with_capacity(roots);
    builder.partition(&mut faces, roots, &mut front);
    let mut apex = builder.apex(&source, coarse, threads);
    drop(source);
    // What bends may show anything. Parts that a joint each carries hold still.
    let hides = !cutout && (!skinned || solid);
    let closed = apex
        .iter_mut()
        .map(|(ids, error)| {
            let (out, closed) = outer::arrange(vertices, ids, *error, hides);
            *ids = out;
            closed
        })
        .collect();
    let mut q: VecDeque<_> = front.into();
    let mut group = Group {
        slot,
        piece,
        roots: roots as u32,
        pixels: settings.pixel_error,
        ..Default::default()
    };
    let mut encoded = Vec::new();
    while let Some(mut item) = q.pop_front() {
        if !item.children.is_empty() {
            let next = group.nodes.len() + 1 + q.len();
            item.node.children = [next as u32, item.children.len() as u32];
            q.extend(item.children);
        }
        item.node.geometry[2] = item.indices.len() as u32;
        encoded.push(item.indices);
        group.nodes.push(item.node);
    }
    if group.nodes.len() == roots {
        return None;
    }
    if skinned {
        group.bones = bones(vertices, &encoded, &group.nodes);
    }
    Some(Draft {
        group,
        indices: encoded,
        apex,
        closed,
    })
}

/// Geometric triangle-density statistics for a cooked cluster hierarchy,
/// characterizing when leaf clusters enter the compute visibility buffer
/// small-triangle regime (<= 4 px) and dense foliage micro-triangle regime.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct ClusterDensity {
    pub leaf_count: usize,
    pub total_leaf_triangles: usize,
    pub mean_triangle_area: f32,
    pub mean_edge_length: f32,
    /// Reference distance in metres (at focal length `px = 1080`) beyond which
    /// average leaf triangles project to <= 4 px (SW visbuffer threshold).
    pub sw_threshold_distance_m: f32,
    /// Leaf clusters with dense micro-triangle geometry (`mean_edge / diag < 0.12`
    /// or alpha-cutout foliage clusters).
    pub foliage_dense_leaves: usize,
}

#[allow(dead_code)]
impl ClusterDensity {
    pub(super) fn measure<V: Vertex>(vertices: &[V], draft: &Draft, cutout: bool) -> Self {
        let mut leaf_count = 0usize;
        let mut total_tris = 0usize;
        let mut total_area = 0f64;
        let mut total_edge = 0f64;
        let mut foliage_dense_leaves = 0usize;
        for (node, ids) in draft.group.nodes.iter().zip(&draft.indices) {
            if node.children[1] != 0 {
                continue;
            }
            let tris = ids.len() / 3;
            if tris == 0 {
                continue;
            }
            leaf_count += 1;
            total_tris += tris;
            let mut leaf_edge = 0f64;
            for face in ids.chunks_exact(3) {
                let a = vertices[face[0] as usize].position().as_dvec3();
                let b = vertices[face[1] as usize].position().as_dvec3();
                let c = vertices[face[2] as usize].position().as_dvec3();
                total_area += 0.5 * (b - a).cross(c - a).length();
                let e = ((b - a).length() + (c - b).length() + (a - c).length()) / 3.0;
                leaf_edge += e;
                total_edge += e;
            }
            let mean_leaf_edge = (leaf_edge / tris as f64) as f32;
            let diag = (Vec3::from_array(node.max) - Vec3::from_array(node.min)).length();
            if cutout || (diag > 1e-6 && mean_leaf_edge / diag < 0.12) {
                foliage_dense_leaves += 1;
            }
        }
        let mean_triangle_area = if total_tris > 0 { (total_area / total_tris as f64) as f32 } else { 0.0 };
        let mean_edge_length = if total_tris > 0 { (total_edge / total_tris as f64) as f32 } else { 0.0 };
        // Projected edge length at 1080p reference (`focal = 1080`): `edge * 1080 / dist <= 4.0`.
        let sw_threshold_distance_m = mean_edge_length * (1080.0 / 4.0);
        Self {
            leaf_count,
            total_leaf_triangles: total_tris,
            mean_triangle_area,
            mean_edge_length,
            sw_threshold_distance_m,
            foliage_dense_leaves,
        }
    }
}
