//! The committed frame as triangles that rays can cross: which index ranges
//! the frame draws, and a bounding volume hierarchy over them. The vertex
//! work runs on the GPU in shaders/path_capture.wgsl.
use crate::refinement::{Cuts, Record};
use art::{
    Mat4, Vec3,
    refinement::Group,
    scene::{CAST, Cluster, GRASS_ONLY, INSTANCE},
};
use bytemuck::{Pod, Zeroable};
use std::collections::HashMap;

/// Words of a triangle in the shared mesh buffer. Match path_surface.wgsl.
pub const TRIANGLE_WORDS: usize = 29;
/// Words of a triangle's corners before they were posed and placed. A frame
/// has them only while a decal sticks to an actor's own space.
pub const OWN_WORDS: usize = 12;
/// Words of a placement's flat row.
pub const ROW_WORDS: usize = 20;
/// Words of a triangle that come back to the CPU.
pub const POINT_WORDS: usize = 10;
const CHUNK: u32 = 64;

/// Triangle flags. Match path_surface.wgsl.
pub const TEST: u32 = 1;
pub const SHADE: u32 = 2;
pub const GLASS: u32 = 4;
pub const SOLID: u32 = 8;
pub const FLIP: u32 = 16;
pub const LEAF: u32 = 32;
pub const SKIN: u32 = 64;
pub const MIRROR: u32 = 128;
pub const BODY: u32 = 256;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug, PartialEq)]
pub struct Chunk {
    pub first: u32,
    pub triangles: u32,
    pub placement: u32,
    pub out: u32,
    /// 0, or one more than where the triangles of a page of the hierarchy
    /// start. They take a word each, and `first` counts from there.
    pub page: u32,
}
pub const CHUNK_WORDS: usize = size_of::<Chunk>() / 4;
/// Triangles of one source of vertices, in chunks of one placement each,
/// with the flags that every triangle of a chunk shares.
#[derive(Default)]
pub struct List {
    pub chunks: Vec<Chunk>,
    pub flags: Vec<u32>,
}
impl List {
    /// Add an index range. `next` counts triangles over every list.
    pub fn add(&mut self, first: u32, count: u32, placement: u32, flags: u32, next: &mut u32) {
        self.put(first, count, 0, placement, flags, next);
    }
    pub fn put(&mut self, first: u32, count: u32, page: u32, placement: u32, flags: u32, next: &mut u32) {
        let mut done = 0;
        while done < count / 3 {
            let triangles = (count / 3 - done).min(CHUNK);
            self.chunks.push(Chunk { first: first + done * 3, triangles, placement, out: *next, page });
            self.flags.push(flags);
            *next += triangles;
            done += triangles;
        }
    }
}

/// Where a picture is taken from, for choosing detail.
#[derive(Clone, Copy)]
pub struct Eye {
    pub at: Vec3,
    /// Pixels a metre covers at a distance of one metre.
    pub px: f32,
    pub near: f32,
    /// Multiplies every error limit. Above one where the scene is too large.
    pub coarser: f32,
    /// The limit in pixels that replaces the profile's, as film asks.
    pub limit: Option<f32>,
}

/// `capture_props` reads plain indices at an absolute address for every
/// scenery page. Only paged visual geometry uses the packed triangle stream
/// addressed by `pt_model_corner`, with three indices per source word.
fn chunk_address(prototype: bool, page: u32, base: u32, first: u32) -> (u32, u32) {
    if prototype || page == 0 {
        (base + first, 0)
    } else {
        (first, base / 3 + 1)
    }
}

/// The index ranges of one clustered placement: the cut that the GPU makes
/// in refinement.wgsl, by distance alone, so parts behind the camera keep
/// the detail they would have in front of it. Gives the first index, how many
/// and `Chunk::page`.
pub fn cut(cuts: &Cuts, groups: &[Group], element: usize, matrix: Mat4, eye: Eye, mut emit: impl FnMut(u32, u32, u32)) {
    let (start, nodes) = cuts.copy(groups, element);
    let stretch = matrix.x_axis.truncate().length().max(matrix.y_axis.truncate().length()).max(matrix.z_axis.truncate().length());
    // Whether a node hands over to its children.
    let opens: Vec<bool> = nodes
        .iter()
        .map(|n| {
            let detail = n.mesh[3];
            if detail == 0 || cuts.offsets[detail as usize][1] == 0 {
                return false;
            }
            let lo = Vec3::from_slice(&n.lower[..3]);
            let hi = Vec3::from_slice(&n.upper[..3]);
            let centre = matrix.transform_point3((lo + hi) * 0.5);
            let radius = (hi - lo).length() * 0.5 * stretch;
            let away = (centre.distance(eye.at) - radius).max(eye.near);
            n.lower[3] * stretch * eye.px / away >= eye.limit.unwrap_or(n.upper[3]) * eye.coarser
        })
        .collect();
    let there = |page: u32| cuts.offsets[page as usize][1] != 0;
    let mut show = |[page, first, count]: [u32; 3]| {
        let base = cuts.offsets[page as usize][0];
        let (first, packed) = chunk_address(cuts.prototype, page, base, first);
        emit(first, count, packed);
    };
    // The roots of a large model are pages too. Until all that show are there,
    // the finest whole level stands in for the model, as in the real-time picture.
    let lacks = |(n, &open): (&Record, &bool)| n.tree[0] == u32::MAX && !open && !there(n.mesh[0]);
    if nodes.iter().zip(&opens).any(lacks) {
        if let Some(&level) = cuts.elements[element].apex.iter().find(|a| there(a[0])) {
            show(level);
        }
        return;
    }
    'nodes: for (i, n) in nodes.iter().enumerate() {
        if opens[i] {
            continue;
        }
        let mut parent = n.tree[0];
        while parent != u32::MAX {
            let k = parent - start;
            if !opens[k as usize] {
                continue 'nodes;
            }
            parent = nodes[k as usize].tree[0];
        }
        if there(n.mesh[0]) {
            show([n.mesh[0], n.mesh[1], n.mesh[2]]);
        }
    }
}

/// A placement of scenery: a matrix, its colour and its tag.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Prop {
    pub model: Mat4,
    pub info: [f32; 4],
}

/// The terrain, buildings and repeated props that the level's own geometry holds.
pub fn scenery(world: &crate::stream::Resources, eye: Eye, props: &mut Vec<Prop>, list: &mut List, next: &mut u32) {
    props.push(Prop { model: Mat4::IDENTITY, info: [1., 1., 1., 0.] });
    let shade = |on: bool| if on { SHADE } else { 0 };
    let choose = |c: &Cluster, px: f32| {
        let near = c.coarse[3] != 0 && px >= c.fine[3] as f32 * eye.coarser;
        match near {
            true if c.fine[1] > 0 => [c.fine[0], c.fine[1]],
            true => [c.coarse[0], c.fallback_indices()],
            false => [c.coarse[0], c.coarse[1]],
        }
    };
    for c in &world.ranges {
        if c.fine[2] & INSTANCE != 0 {
            continue;
        }
        let centre = Vec3::from_slice(&c.sphere[..3]);
        let r = c.sphere[3] + 0.32;
        let away = centre.distance(eye.at);
        if c.fine[2] & GRASS_ONLY != 0 && away > 82. + r {
            continue;
        }
        let px = 2. * eye.px * r / (away - r).max(0.1);
        let [first, count] = choose(c, px);
        list.add(first, count, 0, TEST | shade(c.fine[2] & CAST != 0), next);
    }
    let mut element = 0;
    for proto in &world.manifest.prototypes {
        let clustered = world.instances.cuts.as_ref().filter(|_| world.manifest.prototype_hierarchy.iter().any(|g| g.slot == proto.id));
        let cluster = world.ranges.iter().find(|c| c.coarse[2] == proto.id);
        for v in &proto.instances {
            let model = Mat4::from_cols_array(&v.matrix);
            let placement = props.len() as u32;
            let flags = TEST | shade(v.shadow);
            if let Some(cuts) = clustered {
                props.push(Prop { model, info: [v.color[0], v.color[1], v.color[2], v.tag as f32] });
                cut(cuts, &world.manifest.prototype_hierarchy, element, model, eye, |first, count, page| list.put(first, count, page, placement, flags, next));
                element += 1;
            } else if let Some(c) = cluster {
                props.push(Prop { model, info: [v.color[0], v.color[1], v.color[2], v.tag as f32] });
                let r = c.sphere[3] * model.x_axis.length().max(model.y_axis.length()).max(model.z_axis.length());
                let away = model.transform_point3(Vec3::from_slice(&c.sphere[..3])).distance(eye.at);
                let px = r * eye.px * 2. / (away - 0.32 * r).max(0.1);
                let near = px >= c.fine[3] as f32 * eye.coarser && (v.tag != 1003 || away < 22.);
                let [first, count] = match near {
                    true if c.fine[1] > 0 => [c.fine[0], c.fine[1]],
                    true => [c.coarse[0], c.fallback_indices()],
                    false => [c.coarse[0], c.coarse[1]],
                };
                list.add(first, count, placement, flags, next);
            }
        }
    }
}

/// Two child boxes. A count of zero marks an inner child.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug)]
pub struct Node {
    pub lo: [f32; 3],
    pub first: u32,
    pub hi: [f32; 3],
    pub count: u32,
    pub lo2: [f32; 3],
    pub first2: u32,
    pub hi2: [f32; 3],
    pub count2: u32,
}
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug)]
pub struct Triangle {
    pub a: [f32; 3],
    pub id: u32,
    pub e1: [f32; 3],
    pub flags: u32,
    pub e2: [f32; 3],
    /// How thick a pane of glass is here, in metres. Zero elsewhere.
    pub pane: f32,
}
/// The traversal in path_trace.wgsl keeps this many nodes for later.
pub const DEPTH: u32 = 48;
const LEAF_SIZE: usize = 4;
const BINS: usize = 16;

#[derive(Clone, Copy)]
struct Span {
    lo: Vec3,
    hi: Vec3,
}
impl Span {
    const NONE: Self = Self { lo: Vec3::INFINITY, hi: Vec3::NEG_INFINITY };
    /// A box that no ray meets.
    const NOWHERE: Self = Self { lo: Vec3::splat(1e30), hi: Vec3::splat(1e30) };
    fn add(&mut self, other: Self) {
        self.lo = self.lo.min(other.lo);
        self.hi = self.hi.max(other.hi);
    }
    fn half_area(&self) -> f32 {
        let d = (self.hi - self.lo).max(Vec3::ZERO);
        d.x * d.y + d.y * d.z + d.z * d.x
    }
}
/// How many triangles have a corner that is not a finite number. A shader that
/// read past its data leaves such ones, and no ray meets them.
pub fn broken(points: &[f32]) -> usize {
    points.chunks_exact(POINT_WORDS).filter(|t| !t[..9].iter().all(|x| x.is_finite())).count()
}
/// Build the hierarchy by the surface area heuristic in bins (Wald 2007).
/// `points` are POINT_WORDS words a triangle; triangles of no area or with
/// a broken corner are left out. Returns the nodes and the triangles in the
/// order the leaves name them. `panes` holds the thickness of panes of
/// glass by triangle, and may be empty.
pub fn build(points: &[f32], flags: &[u32], panes: &[f32]) -> (Vec<Node>, Vec<Triangle>) {
    let corner = |i: usize, k: usize| Vec3::from_slice(&points[i * POINT_WORDS + k * 3..]);
    let n = flags.len();
    let mut boxes = Vec::with_capacity(n);
    let mut order = Vec::with_capacity(n);
    for i in 0..n {
        let [a, b, c] = [corner(i, 0), corner(i, 1), corner(i, 2)];
        let span = Span { lo: a.min(b).min(c), hi: a.max(b).max(c) };
        boxes.push(span);
        let area = (b - a).cross(c - a).length_squared();
        if area.is_finite() && area > 0. {
            order.push(i as u32);
        }
    }
    let bound = |list: &[u32]| {
        list.iter().fold(Span::NONE, |mut s, &i| {
            s.add(boxes[i as usize]);
            s
        })
    };
    let mut nodes = vec![Node::zeroed()];
    // A range of `order`, its box, the node and side to fill, and its depth.
    let mut work = vec![];
    let total = order.len();
    let whole = bound(&order);
    let (first, second) = split(&mut order, &boxes, 0, total, whole, 0);
    work.push((first, 0usize, false, 1u32));
    work.push((second, 0, true, 1));
    while let Some((range, node, right, depth)) = work.pop() {
        let (at, end) = range;
        let count = end - at;
        let span = if count == 0 { Span::NOWHERE } else { bound(&order[at..end]) };
        let (start, size) = if count == 0 {
            (0, 1)
        } else if count <= LEAF_SIZE || depth + 1 >= DEPTH {
            (at as u32, count as u32)
        } else {
            let child = nodes.len();
            nodes.push(Node::zeroed());
            let (a, b) = split(&mut order, &boxes, at, end, span, depth);
            work.push((a, child, false, depth + 1));
            work.push((b, child, true, depth + 1));
            (child as u32, 0)
        };
        let out = &mut nodes[node];
        if right {
            (out.lo2, out.hi2, out.first2, out.count2) = (span.lo.to_array(), span.hi.to_array(), start, size);
        } else {
            (out.lo, out.hi, out.first, out.count) = (span.lo.to_array(), span.hi.to_array(), start, size);
        }
    }
    let mut triangles: Vec<_> = order
        .iter()
        .map(|&i| {
            let [a, b, c] = [0, 1, 2].map(|k| corner(i as usize, k));
            Triangle { a: a.to_array(), id: i, e1: (b - a).to_array(), flags: flags[i as usize], e2: (c - a).to_array(), pane: panes.get(i as usize).copied().unwrap_or(0.) }
        })
        .collect();
    if triangles.is_empty() {
        triangles.push(Triangle::zeroed());
    }
    (nodes, triangles)
}
type Halves = ((usize, usize), (usize, usize));
fn split(order: &mut [u32], boxes: &[Span], at: usize, end: usize, span: Span, depth: u32) -> Halves {
    let list = &mut order[at..end];
    let n = list.len();
    if n <= LEAF_SIZE {
        return ((at, end), (end, end));
    }
    let middle = |i: u32| (boxes[i as usize].lo + boxes[i as usize].hi) * 0.5;
    let mut centres = Span::NONE;
    for &i in list.iter() {
        let c = middle(i);
        centres.add(Span { lo: c, hi: c });
    }
    let size = centres.hi - centres.lo;
    let halve = |list: &mut [u32]| {
        // Triangles in one place, or a tree already deep: equal halves.
        let axis = if size.x >= size.y && size.x >= size.z { 0 } else if size.y >= size.z { 1 } else { 2 };
        list.select_nth_unstable_by(n / 2, |&a, &b| middle(a)[axis].total_cmp(&middle(b)[axis]).then(a.cmp(&b)));
        n / 2
    };
    let mut best = (f32::INFINITY, 0, 0);
    if depth < DEPTH - 24 {
        for axis in 0..3 {
            if size[axis] <= 0. {
                continue;
            }
            let mut bins = [(Span::NONE, 0usize); BINS];
            let scale = BINS as f32 / size[axis];
            for &i in list.iter() {
                let b = (((middle(i)[axis] - centres.lo[axis]) * scale) as usize).min(BINS - 1);
                bins[b].0.add(boxes[i as usize]);
                bins[b].1 += 1;
            }
            let mut right = [0f32; BINS];
            let (mut s, mut k) = (Span::NONE, 0);
            for b in (1..BINS).rev() {
                s.add(bins[b].0);
                k += bins[b].1;
                right[b] = if k == 0 { 0. } else { s.half_area() * k as f32 };
            }
            let (mut s, mut k) = (Span::NONE, 0);
            for b in 1..BINS {
                s.add(bins[b - 1].0);
                k += bins[b - 1].1;
                if k == 0 || k == n {
                    continue;
                }
                let cost = s.half_area() * k as f32 + right[b];
                if cost < best.0 {
                    best = (cost, axis, b);
                }
            }
        }
    }
    let cut = if best.0.is_finite() && best.0 < span.half_area() * n as f32 * 4. {
        let (_, axis, bin) = best;
        let scale = BINS as f32 / size[axis];
        let mut k = 0;
        for j in 0..n {
            let b = (((middle(list[j])[axis] - centres.lo[axis]) * scale) as usize).min(BINS - 1);
            if b < bin {
                list.swap(j, k);
                k += 1;
            }
        }
        k
    } else {
        halve(list)
    };
    let cut = if cut == 0 || cut == n { halve(list) } else { cut };
    ((at, at + cut), (at + cut, end))
}

/// Mark which glass placements enclose a volume: every edge is met once from
/// each side. Those refract at both faces; the rest are thin panes. `glass`
/// lists the triangles of each placement.
pub fn mark_solids<'a>(points: &[f32], flags: &mut [u32], glass: impl Iterator<Item = &'a Vec<u32>>) -> usize {
    let key = |p: &[f32]| {
        let q = [0, 1, 2].map(|k| (p[k] + 0.).to_bits());
        (u64::from(q[0]) | u64::from(q[1]) << 32, q[2])
    };
    let mut solids = 0;
    for list in glass {
        let mut edges = HashMap::<_, i32>::new();
        let mut volume = 0f64;
        let mut origin = None;
        for &i in list {
            let at = i as usize * POINT_WORDS;
            let p = [0, 3, 6].map(|k| &points[at + k..at + k + 3]);
            let q = p.map(|p| Vec3::from_slice(p).as_dvec3());
            let o = *origin.get_or_insert(q[0]);
            volume += (q[0] - o).dot((q[1] - o).cross(q[2] - o));
            for (a, b) in [(0, 1), (1, 2), (2, 0)] {
                let (a, b) = (key(p[a]), key(p[b]));
                if a != b {
                    *edges.entry(if a < b { (a, b) } else { (b, a) }).or_default() += if a < b { 1 } else { -1 };
                }
            }
        }
        if !edges.is_empty() && volume != 0. && edges.values().all(|&n| n == 0) {
            solids += 1;
            for &i in list {
                flags[i as usize] |= SOLID | if volume < 0. { FLIP } else { 0 };
            }
        }
    }
    solids
}

/// Mark which bodies are closed, with their faces outward: a place that sees
/// their inside lies in them. `lists` has the triangles of each placement and
/// whether it is mirrored. A few open edges are forgiven, because imported
/// models have them. Returns how many bodies are closed.
pub fn mark_bodies<'a>(points: &[f32], flags: &mut [u32], lists: impl Iterator<Item = (&'a Vec<u32>, bool)>) -> usize {
    let mut found = 0;
    for (list, mirrored) in lists {
        let mut ids = HashMap::<[u32; 3], u32>::new();
        let mut root: Vec<u32> = vec![];
        fn top(root: &mut [u32], mut i: u32) -> u32 {
            while root[i as usize] != i {
                root[i as usize] = root[root[i as usize] as usize];
                i = root[i as usize];
            }
            i
        }
        let mut faces = vec![];
        for &i in list {
            let at = i as usize * POINT_WORDS;
            let face = [0, 3, 6].map(|k| {
                let p = &points[at + k..at + k + 3];
                *ids.entry([0, 1, 2].map(|j| (p[j] + 0.).to_bits())).or_insert_with(|| {
                    root.push(root.len() as u32);
                    root.len() as u32 - 1
                })
            });
            let a = top(&mut root, face[0]);
            for v in &face[1..] {
                let b = top(&mut root, *v);
                root[b as usize] = a;
            }
            faces.push(face);
        }
        // Edges that nothing meets from the other side, all edges, volume.
        let mut bodies = HashMap::<u32, (i32, i32, f64)>::new();
        let mut edges = HashMap::<(u32, u32), i32>::new();
        let mut origin = None;
        for (&i, face) in list.iter().zip(&faces) {
            let at = i as usize * POINT_WORDS;
            let q = [0, 3, 6].map(|k| Vec3::from_slice(&points[at + k..]).as_dvec3());
            let o = *origin.get_or_insert(q[0]);
            let body = bodies.entry(top(&mut root, face[0])).or_default();
            body.2 += (q[0] - o).dot((q[1] - o).cross(q[2] - o));
            for (a, b) in [(face[0], face[1]), (face[1], face[2]), (face[2], face[0])] {
                if a != b {
                    body.1 += 1;
                    *edges.entry((a.min(b), a.max(b))).or_default() += if a < b { 1 } else { -1 };
                }
            }
        }
        for ((a, _), n) in edges {
            bodies.get_mut(&top(&mut root, a)).unwrap().0 += n.abs();
        }
        let closed = |b: &(i32, i32, f64)| b.0 * 50 <= b.1 && (if mirrored { -b.2 } else { b.2 }) > 0.;
        found += bodies.values().filter(|b| closed(b)).count();
        for (&i, face) in list.iter().zip(&faces) {
            if closed(&bodies[&top(&mut root, face[0])]) {
                flags[i as usize] |= BODY;
            }
        }
    }
    found
}

/// The nearest triangle along a ray, and how far it is.
fn nearest(nodes: &[Node], triangles: &[Triangle], o: Vec3, d: Vec3, least: f32, most: f32) -> Option<(f32, usize)> {
    let inv = 1. / d;
    let (mut stack, mut best) = (vec![0u32], None);
    let mut range = most;
    while let Some(i) = stack.pop() {
        let n = &nodes[i as usize];
        for (lo, hi, first, count) in [(n.lo, n.hi, n.first, n.count), (n.lo2, n.hi2, n.first2, n.count2)] {
            let (a, b) = ((Vec3::from_array(lo) - o) * inv, (Vec3::from_array(hi) - o) * inv);
            if a.min(b).max_element().max(0.) > a.max(b).min_element().min(range) * 1.000_001 {
                continue;
            }
            if count == 0 {
                stack.push(first);
                continue;
            }
            for k in first as usize..(first + count) as usize {
                if let Some(t) = meet(&triangles[k], o, d).filter(|t| (least..range).contains(t)) {
                    (range, best) = (t, Some((t, k)));
                }
            }
        }
    }
    best
}
fn meet(t: &Triangle, o: Vec3, d: Vec3) -> Option<f32> {
    let [a, e1, e2] = [t.a, t.e1, t.e2].map(Vec3::from_array);
    let q = d.cross(e2);
    let inv = 1. / e1.dot(q);
    let s = o - a;
    let u = s.dot(q) * inv;
    let r = s.cross(e1);
    let v = d.dot(r) * inv;
    let hit = e2.dot(r) * inv;
    (u >= 0. && v >= 0. && u + v <= 1. && hit > 0.).then_some(hit)
}

/// A pane is glass whose far face lies this close behind its near one, as a
/// share of the size of the near face with all that hangs together with it.
const PANE: f32 = 0.25;

/// Find the two faces of each pane of glass, and how far apart they are. A
/// pane counts what it holds back once, on the way in, so both faces must be
/// known as parts of one thing. That also holds where a frame has swallowed
/// the pane's edges and left two sheets: they become solid here. `glass`
/// lists the triangles of each placement, with whether it is mirrored.
/// Returns the thickness by triangle, and how many triangles have one.
pub fn mark_panes<'a>(points: &[f32], flags: &mut [u32], glass: impl Iterator<Item = (&'a Vec<u32>, bool)>) -> (Vec<f32>, usize) {
    let mut out = vec![];
    let mut found = 0;
    for (list, mirrored) in glass {
        let own: Vec<f32> = list.iter().flat_map(|&i| &points[i as usize * POINT_WORDS..][..POINT_WORDS]).copied().collect();
        let (nodes, triangles) = build(&own, &vec![0; list.len()], &[]);
        // The size of each piece whose triangles share corners.
        let mut piece: Vec<usize> = (0..list.len()).collect();
        fn root(piece: &mut [usize], mut i: usize) -> usize {
            while piece[i] != i {
                piece[i] = piece[piece[i]];
                i = piece[i];
            }
            i
        }
        let mut corners = HashMap::<[u32; 3], usize>::new();
        for i in 0..list.len() {
            for k in 0..3 {
                let p = [0, 1, 2].map(|c| (own[i * POINT_WORDS + k * 3 + c] + 0.).to_bits());
                let j = *corners.entry(p).or_insert(i);
                let (a, b) = (root(&mut piece, i), root(&mut piece, j));
                piece[a] = b;
            }
        }
        let mut sizes = vec![Span::NONE; list.len()];
        for t in &triangles {
            let [a, e1, e2] = [t.a, t.e1, t.e2].map(Vec3::from_array);
            let at = root(&mut piece, t.id as usize);
            for p in [a, a + e1, a + e2] {
                sizes[at].add(Span { lo: p, hi: p });
            }
        }
        for t in &triangles {
            let i = t.id as usize;
            let global = list[i] as usize;
            let known = flags[global] & (SOLID | FLIP);
            let flip = if known & SOLID != 0 { known & FLIP != 0 } else { mirrored };
            let [a, e1, e2] = [t.a, t.e1, t.e2].map(Vec3::from_array);
            let into = e1.cross(e2).normalize_or_zero() * if flip { 1. } else { -1. };
            let at = root(&mut piece, i);
            let size = (sizes[at].hi - sizes[at].lo).length();
            if into == Vec3::ZERO || size <= 0. {
                continue;
            }
            // The middle, then nearer the corners, where a frame cuts the far face away.
            let thick = [[1. / 3., 1. / 3.], [0.1, 0.1], [0.8, 0.1], [0.1, 0.8]].iter().find_map(|w| {
                let o = a + e1 * w[0] + e2 * w[1];
                let (far, k) = nearest(&nodes, &triangles, o, into, size * 1e-6, size * PANE)?;
                let out = Vec3::from_array(triangles[k].e1).cross(Vec3::from_array(triangles[k].e2)).normalize_or_zero();
                (out.dot(into) * if flip { -1. } else { 1. } > 0.5).then_some(far)
            });
            if let Some(thick) = thick {
                out.resize(flags.len(), 0.);
                out[global] = thick;
                flags[global] |= SOLID | if flip { FLIP } else { 0 };
                found += 1;
            }
        }
    }
    (out, found)
}

/// Reflectance of a GGX lobe with a white mirror colour, by the viewer's
/// cosine and by roughness, 16 steps each, and the share of it that
/// Schlick's rise to the edge carries. The energy that a single bounce
/// between facets loses is one minus the first (Turquin 2019).
pub fn lobe_table() -> Vec<[f32; 2]> {
    const N: u32 = 512;
    let mut out = Vec::with_capacity(256);
    for j in 0..16 {
        let r = j as f32 / 15.;
        let alpha = (r * r).max(0.0016);
        for i in 0..16 {
            let c = (i as f32 / 15.).max(0.01);
            let v = Vec3::new((1. - c * c).max(0.).sqrt(), 0., c);
            let lambda = |w: Vec3| 0.5 * ((1. + alpha * alpha * (w.x * w.x + w.y * w.y) / (w.z * w.z).max(1e-12)).sqrt() - 1.);
            let (mut all, mut edge) = (0f64, 0f64);
            for k in 0..N {
                let u = ((k as f32 + 0.5) / N as f32, k.reverse_bits() as f32 / 4294967296.);
                let h = visible_normal(v, alpha, u);
                let vh = v.dot(h);
                let l = 2. * vh * h - v;
                if l.z <= 0. {
                    continue;
                }
                let g = f64::from((1. + lambda(v)) / (1. + lambda(v) + lambda(l)));
                all += g;
                edge += g * f64::from((1. - vh).clamp(0., 1.).powi(5));
            }
            out.push([(all / f64::from(N)) as f32, (edge / f64::from(N)) as f32]);
        }
    }
    out
}
fn visible_normal(v: Vec3, a: f32, u: (f32, f32)) -> Vec3 {
    let s = Vec3::new(a * v.x, a * v.y, v.z).normalize();
    let q = s.x * s.x + s.y * s.y;
    let t1 = if q > 1e-20 { Vec3::new(-s.y, s.x, 0.) / q.sqrt() } else { Vec3::X };
    let t2 = s.cross(t1);
    let r = u.0.sqrt();
    let phi = std::f32::consts::TAU * u.1;
    let x = r * phi.cos();
    let b = 0.5 * (1. + s.z);
    let y = (1. - b) * (1. - x * x).max(0.).sqrt() + b * r * phi.sin();
    let m = x * t1 + y * t2 + (1. - x * x - y * y).max(0.).sqrt() * s;
    Vec3::new(a * m.x, a * m.y, m.z.max(1e-6)).normalize()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_trace_reads_prototype_detail_from_its_plain_index_range() {
        assert_eq!(chunk_address(true, 7, 557304, 12), (557316, 0));
        // The plain address can start off a packed-word boundary.
        assert_eq!(chunk_address(true, 4, 101, 9), (110, 0));
        assert_eq!(chunk_address(false, 0, 0, 12), (12, 0));
        assert_eq!(chunk_address(false, 7, 557304, 12), (12, 185769));
    }

    fn soup(n: usize) -> Vec<f32> {
        let mut x = 7u32;
        let mut random = || {
            x = x.wrapping_mul(747796405).wrapping_add(2891336453);
            ((x >> 9) ^ x) as f32 / u32::MAX as f32
        };
        (0..n)
            .flat_map(|_| {
                let c = Vec3::new(random(), random(), random()) * 40.;
                let mut row = vec![];
                for _ in 0..3 {
                    row.extend((c + Vec3::new(random(), random(), random())).to_array());
                }
                row.push(0.);
                row
            })
            .collect()
    }
    fn walk(nodes: &[Node], triangles: &[Triangle], o: Vec3, d: Vec3) -> (Option<f32>, usize) {
        let inv = 1. / d;
        let (mut stack, mut best, mut deepest) = (vec![0u32], None::<f32>, 0);
        while let Some(i) = stack.pop() {
            let n = nodes[i as usize];
            for (lo, hi, first, count) in [(n.lo, n.hi, n.first, n.count), (n.lo2, n.hi2, n.first2, n.count2)] {
                let (a, b) = ((Vec3::from_array(lo) - o) * inv, (Vec3::from_array(hi) - o) * inv);
                let (near, far) = (a.min(b).max_element().max(0.), a.max(b).min_element().min(1e6));
                if near > far * 1.0000004 {
                    continue;
                }
                if count == 0 {
                    stack.push(first);
                    deepest = deepest.max(stack.len());
                } else {
                    for t in &triangles[first as usize..(first + count) as usize] {
                        if let Some(hit) = meet(t, o, d) {
                            best = Some(best.map_or(hit, |b| b.min(hit)));
                        }
                    }
                }
            }
        }
        (best, deepest)
    }

    #[test]
    fn hierarchy_finds_what_a_full_search_finds() {
        let points = soup(3000);
        let flags = vec![SHADE; 3000];
        let (nodes, triangles) = build(&points, &flags, &[]);
        assert_eq!(triangles.len(), 3000);
        let mut hits = 0;
        for k in 0..400 {
            let t = k as f32 * 0.7;
            let o = Vec3::new(20. + 30. * t.cos(), 20. + 9. * (t * 1.7).sin(), 20. + 30. * t.sin());
            let d = (Vec3::new(20. + 9. * (t * 2.3).sin(), 20., 20. + 7. * (t * 3.1).cos()) - o).normalize();
            let truth = triangles.iter().filter_map(|t| meet(t, o, d)).reduce(f32::min);
            let (found, deepest) = walk(&nodes, &triangles, o, d);
            assert_eq!(found, truth);
            assert!(deepest < DEPTH as usize);
            hits += usize::from(truth.is_some());
        }
        assert!(hits > 50, "{hits}");
    }

    #[test]
    fn hierarchy_survives_empty_and_piled_up_scenes() {
        let (nodes, triangles) = build(&[], &[], &[]);
        assert_eq!((nodes.len(), triangles.len()), (1, 1));
        assert_eq!(walk(&nodes, &triangles, Vec3::ZERO, Vec3::new(0.6, 0.5, 0.62)).0, None);
        // Thousands of copies of one triangle cannot be told apart.
        let one = [0., 0., 0., 1., 0., 0., 0., 1., 0., 0.];
        let points: Vec<f32> = (0..5000).flat_map(|_| one).collect();
        let (nodes, triangles) = build(&points, &vec![0; 5000], &[]);
        assert_eq!(triangles.len(), 5000);
        assert!(nodes.len() < 5000);
        // Broken and flat triangles are left out.
        let mut bad = points[..30].to_vec();
        bad[3] = f32::NAN;
        assert_eq!([broken(&bad), broken(&points)], [1, 0]);
        bad[13..16].copy_from_slice(&[0., 0., 0.]);
        assert_eq!(build(&bad, &[0; 3], &[]).1.len(), 1);
    }

    #[test]
    fn glass_boxes_are_solid_and_panes_are_not() {
        let p = |i: usize| [(i & 1) as f32, (i >> 1 & 1) as f32, (i >> 2) as f32];
        let quads = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
        let mut points = vec![];
        for q in quads {
            for t in [[q[0], q[1], q[2]], [q[0], q[2], q[3]]] {
                for i in t {
                    points.extend(p(i));
                }
                points.push(0.);
            }
        }
        let mut flags = vec![GLASS; 12];
        let whole = [(0..12).collect::<Vec<u32>>()];
        assert_eq!(mark_solids(&points, &mut flags, whole.iter()), 1);
        assert!(flags.iter().all(|f| f & SOLID != 0 && f & FLIP == 0));
        // The same box inside out, then without one face.
        let mut turned = points.clone();
        for t in turned.chunks_exact_mut(POINT_WORDS) {
            for k in 0..3 {
                t.swap(k, 3 + k);
            }
        }
        let mut flags = vec![GLASS; 12];
        mark_solids(&turned, &mut flags, whole.iter());
        assert!(flags.iter().all(|f| f & FLIP != 0));
        let mut flags = vec![GLASS; 12];
        assert_eq!(mark_solids(&points, &mut flags, [(0..10).collect::<Vec<u32>>()].iter()), 0);
        assert!(flags.iter().all(|f| f & SOLID == 0));
    }

    #[test]
    fn the_two_faces_of_a_pane_find_each_other() {
        // Two sheets of 1 m, 6 mm apart, without edges, facing away from each other.
        let sheet = |z: f32, up: bool, side: f32| {
            let p = [[0., 0., z], [side, 0., z], [side, side, z], [0., side, z]];
            let order = if up { [0, 1, 2, 0, 2, 3] } else { [0, 2, 1, 0, 3, 2] };
            order.chunks(3).flat_map(|t| t.iter().flat_map(|&i| p[i]).chain([0.])).collect::<Vec<f32>>()
        };
        let marked = |sheets: &[Vec<f32>], mirrored: bool| {
            let points = sheets.concat();
            let n = points.len() / POINT_WORDS;
            let mut flags = vec![GLASS; n];
            let list: Vec<u32> = (0..n as u32).collect();
            let (thick, found) = mark_panes(&points, &mut flags, [(&list, mirrored)].into_iter());
            assert_eq!(found, flags.iter().filter(|&&f| f & SOLID != 0).count());
            (thick, flags)
        };
        let pane = [sheet(0.006, true, 1.), sheet(0., false, 1.)];
        let (thick, flags) = marked(&pane, false);
        assert!(thick.iter().all(|t| (t - 0.006).abs() < 1e-6), "{thick:?}");
        assert!(flags.iter().all(|&f| f == GLASS | SOLID));
        // The same pane in a mirrored placement, wound the other way.
        let (thick, flags) = marked(&[sheet(0.006, false, 1.), sheet(0., true, 1.)], true);
        assert!(thick.iter().all(|t| (t - 0.006).abs() < 1e-6));
        assert!(flags.iter().all(|&f| f == GLASS | SOLID | FLIP));
        // Two panes with a gap thinner than the glass: each pairs with itself.
        let double = [pane.concat(), sheet(-0.004, true, 1.), sheet(-0.012, false, 1.)];
        let (thick, _) = marked(&double, false);
        assert!(thick[..4].iter().all(|t| (t - 0.006).abs() < 1e-6) && thick[4..].iter().all(|t| (t - 0.008).abs() < 1e-6), "{thick:?}");
        // One sheet, two sheets a room apart, and two that face each other.
        for alone in [vec![sheet(0., true, 1.)], vec![sheet(0.6, true, 1.), sheet(0., false, 1.)], vec![sheet(0.006, false, 1.), sheet(0., true, 1.)]] {
            assert_eq!(marked(&alone, false).0, [0f32; 0]);
        }
    }

    #[test]
    fn lobe_table_holds_known_reflectances() {
        let t = lobe_table();
        assert_eq!(t.len(), 256);
        // A mirror loses nothing.
        assert!(t[8][0] > 0.99);
        assert!(t.iter().all(|e| e[0] > 0. && e[0] <= 1.0001 && e[1] >= 0. && e[1] <= e[0]));
        // Full roughness, straight down: 1 - ln 2 of the light stays in the
        // first bounce's lobe for the height-correlated masking and alpha 1.
        let white = t[15 * 16 + 15][0];
        assert!((white - (1. - 2f32.ln())).abs() < 0.01, "{white}");
    }
}
