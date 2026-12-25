//! Triangle hierarchies for traced indirect light and reflections.
//!
//! A level's static opaque geometry becomes a two-level bounding volume
//! hierarchy: one triangle tree per model in model space and one tree of
//! placed instances in world space. Both are stackless and depth first:
//! every node stores the row that follows its subtree, so a ray that misses
//! a node jumps there and a ray that enters it reads the next row. The rows
//! share the 48-byte layout of the box proxy hierarchy, so the player keeps
//! them in the same storage buffer after the box rows and the WebGPU
//! baseline needs no extra binding. See docs/mesh-tracing.md.
use crate::{Mat4, Vec3};
use glam::Affine3A;
use serde::{Deserialize, Serialize};

pub mod boxes;
mod cook;
pub use cook::*;

/// Three vectors of four floats, the GPU `OESceneNode`.
pub type Row = [f32; 12];
pub const ROW_BYTES: usize = 48;
/// Triangles a model tree keeps in one leaf.
pub const LEAF_TRIANGLES: usize = 4;
/// Deepest tree the builder makes. Deeper splits become leaves.
const DEPTH: u32 = 48;
const BINS: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub lo: Vec3,
    pub hi: Vec3,
}
impl Bounds {
    pub const EMPTY: Self = Self { lo: Vec3::splat(f32::INFINITY), hi: Vec3::splat(f32::NEG_INFINITY) };
    pub fn of(points: &[Vec3]) -> Self {
        points.iter().fold(Self::EMPTY, |b, &p| b.with(p))
    }
    pub fn with(self, p: Vec3) -> Self {
        Self { lo: self.lo.min(p), hi: self.hi.max(p) }
    }
    pub fn union(self, b: Self) -> Self {
        Self { lo: self.lo.min(b.lo), hi: self.hi.max(b.hi) }
    }
    pub fn valid(&self) -> bool {
        self.lo.cmple(self.hi).all()
    }
    pub fn center(&self) -> Vec3 {
        (self.lo + self.hi) * 0.5
    }
    /// Half the surface area, the SAH weight.
    pub fn area(&self) -> f32 {
        if !self.valid() {
            return 0.;
        }
        let d = self.hi - self.lo;
        d.x * d.y + d.y * d.z + d.z * d.x
    }
    /// World bounds of these model-space bounds under an affine matrix.
    pub fn transform(&self, m: Mat4) -> Self {
        let c = m.transform_point3(self.center());
        let h = (self.hi - self.lo) * 0.5;
        let r = m.x_axis.truncate().abs() * h.x + m.y_axis.truncate().abs() * h.y + m.z_axis.truncate().abs() * h.z;
        Self { lo: c - r, hi: c + r }
    }
}

/// One surface triangle. The winding of `points` faces out: the cross
/// product of the first two edges is the outward normal.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Triangle {
    pub points: [Vec3; 3],
    /// Linear diffuse reflectance, kept below one.
    pub albedo: Vec3,
    /// Emitted radiance as a multiple of the albedo.
    pub emission: f32,
    /// An open surface, such as a plane, that has no inside. A ray that
    /// meets its back has not entered a solid.
    pub two_sided: bool,
}
impl Triangle {
    pub fn bounds(&self) -> Bounds {
        Bounds::of(&self.points)
    }
    /// Turn the points so that the face agrees with a shading normal.
    pub fn facing(mut self, normal: Vec3) -> Self {
        let [a, b, c] = self.points;
        if (b - a).cross(c - a).dot(normal) < 0. {
            self.points = [a, c, b];
        }
        self
    }
    fn row(&self) -> Row {
        let [a, b, c] = self.points;
        let e1 = b - a;
        let e2 = c - a;
        let k = self.albedo.clamp(Vec3::ZERO, Vec3::splat(0.999));
        let glow = (self.emission.max(0.) * 16.).round().min(16383.);
        [
            a.x, a.y, a.z, glow + k.x,
            e1.x, e1.y, e1.z, k.y + if self.two_sided { 1. } else { 0. },
            e2.x, e2.y, e2.z, k.z,
        ]
    }
}

/// A node of a depth-first hierarchy over `items`. A leaf (`count > 0`)
/// owns `order[first..first+count]`. `escape` is the node after its subtree.
#[derive(Clone, Copy, Debug)]
pub struct Node {
    pub bounds: Bounds,
    pub first: u32,
    pub count: u32,
    pub escape: u32,
}

/// Binned surface area heuristic. Returns the nodes in depth-first order
/// and the permutation of item indices that the leaves refer to.
pub fn hierarchy(items: &[Bounds], leaf: usize) -> (Vec<Node>, Vec<u32>) {
    let leaf = leaf.max(1);
    let mut order: Vec<u32> = (0..items.len() as u32).collect();
    let centers: Vec<Vec3> = items.iter().map(Bounds::center).collect();
    let mut nodes = Vec::with_capacity(items.len().max(1) * 2);
    if !items.is_empty() {
        split(items, &centers, &mut order, 0, leaf, 0, &mut nodes);
    }
    (nodes, order)
}

#[cfg(test)]
thread_local! {
    /// Items this thread has read while building or fitting trees.
    static READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
/// The items of `order`, counted in tests.
fn read(order: &[u32]) -> std::slice::Iter<'_, u32> {
    #[cfg(test)]
    READ.set(READ.get() + order.len());
    order.iter()
}

fn split(items: &[Bounds], centers: &[Vec3], order: &mut [u32], first: u32, leaf: usize, depth: u32, nodes: &mut Vec<Node>) {
    let bounds = read(order).fold(Bounds::EMPTY, |b, &i| b.union(items[i as usize]));
    let at = nodes.len();
    nodes.push(Node { bounds, first, count: 0, escape: 0 });
    let n = order.len();
    let cut = if n <= 1 || depth >= DEPTH { None } else { partition(items, centers, order, bounds, leaf) };
    match cut {
        None => {
            nodes[at].count = n as u32;
        }
        Some(k) => {
            let (left, right) = order.split_at_mut(k);
            split(items, centers, left, first, leaf, depth + 1, nodes);
            split(items, centers, right, first + k as u32, leaf, depth + 1, nodes);
        }
    }
    nodes[at].escape = nodes.len() as u32;
}

/// The split position after reordering, or none for a leaf.
fn partition(items: &[Bounds], centers: &[Vec3], order: &mut [u32], bounds: Bounds, leaf: usize) -> Option<usize> {
    let n = order.len();
    let spread = read(order).fold(Bounds::EMPTY, |b, &i| b.with(centers[i as usize]));
    let extent = spread.hi - spread.lo;
    let mut best = (f32::INFINITY, 0usize, 0usize);
    for axis in 0..3 {
        if extent[axis] <= 1e-9 {
            continue;
        }
        let mut bins = [(Bounds::EMPTY, 0usize); BINS];
        let scale = BINS as f32 / extent[axis];
        let bin = |i: u32| (((centers[i as usize][axis] - spread.lo[axis]) * scale) as usize).min(BINS - 1);
        for &i in read(order) {
            let b = &mut bins[bin(i)];
            b.0 = b.0.union(items[i as usize]);
            b.1 += 1;
        }
        // Sweep from the right, then evaluate each plane from the left.
        let mut right = [(0f32, 0usize); BINS];
        let mut acc = (Bounds::EMPTY, 0);
        for k in (1..BINS).rev() {
            acc = (acc.0.union(bins[k].0), acc.1 + bins[k].1);
            right[k] = (acc.0.area(), acc.1);
        }
        let mut left = (Bounds::EMPTY, 0);
        for k in 1..BINS {
            left = (left.0.union(bins[k - 1].0), left.1 + bins[k - 1].1);
            if left.1 == 0 || right[k].1 == 0 {
                continue;
            }
            let cost = left.0.area() * left.1 as f32 + right[k].0 * right[k].1 as f32;
            if cost < best.0 {
                best = (cost, axis, k);
            }
        }
    }
    let parent = bounds.area().max(1e-12);
    // A node fetch costs two triangle tests. Leaves fill up to `leaf`,
    // which keeps the row count near 1.5 per triangle.
    let split_cost = 2. + best.0 / parent;
    if n <= leaf && split_cost >= n as f32 {
        return None;
    }
    if best.0.is_finite() {
        let (_, axis, k) = best;
        let scale = BINS as f32 / extent[axis];
        let mut a = 0;
        for j in 0..n {
            let c = centers[order[j] as usize][axis];
            if ((((c - spread.lo[axis]) * scale) as usize).min(BINS - 1)) < k {
                order.swap(a, j);
                a += 1;
            }
        }
        if a > 0 && a < n {
            return Some(a);
        }
    }
    // Every centre coincides. Split the list if it must be split.
    (n > leaf).then_some(n / 2)
}

/// Row index of each node and the total, where a leaf of `count` items
/// occupies `1 + count * per_item` rows.
fn rows_of(nodes: &[Node], per_item: usize) -> (Vec<u32>, u32) {
    let mut start = Vec::with_capacity(nodes.len() + 1);
    let mut at = 0u32;
    for n in nodes {
        start.push(at);
        at += 1 + n.count * per_item as u32;
    }
    start.push(at);
    (start, at)
}
fn node_row(b: &Bounds, escape: u32, kind: f32) -> Row {
    [b.lo.x, b.lo.y, b.lo.z, escape as f32, b.hi.x, b.hi.y, b.hi.z, kind, 0., 0., 0., 0.]
}

/// The triangle tree of one model, with escapes counted from its first row.
#[derive(Clone, Debug, Default)]
pub struct Model {
    pub rows: Vec<Row>,
    pub triangles: usize,
}
impl Model {
    pub fn build(triangles: &[Triangle]) -> Self {
        let items: Vec<Bounds> = triangles.iter().map(Triangle::bounds).collect();
        let (nodes, order) = hierarchy(&items, LEAF_TRIANGLES);
        Self::emit(triangles, &nodes, &order)
    }
    /// The shape `build` chooses, to ship in a package. None past
    /// `Plan::MAX_TRIANGLES` (524,288) triangles or for a leaf of more than 255.
    pub fn plan(triangles: &[Triangle]) -> Option<Plan> {
        if triangles.is_empty() || triangles.len() > Plan::MAX_TRIANGLES {
            return None;
        }
        let items: Vec<Bounds> = triangles.iter().map(Triangle::bounds).collect();
        let (nodes, order) = hierarchy(&items, LEAF_TRIANGLES);
        let shape = nodes.iter().map(|n| u8::try_from(n.count).ok()).collect::<Option<Vec<u8>>>()?;
        Some(Plan { shape, order })
    }
    /// The tree of a cooked shape over these triangles, in linear time.
    /// Bounds come from the triangles, so it equals `build`'s tree for the
    /// triangles it was cooked from and is still exact for any others.
    /// None when the plan cannot describe them.
    pub fn with_plan(triangles: &[Triangle], plan: &Plan) -> Option<Self> {
        let n = triangles.len();
        if n == 0 || plan.order.len() != n {
            return None;
        }
        let mut seen = vec![false; n];
        for &i in &plan.order {
            if std::mem::replace(seen.get_mut(i as usize)?, true) {
                return None;
            }
        }
        let items: Vec<Bounds> = triangles.iter().map(Triangle::bounds).collect();
        let mut nodes = Vec::with_capacity(plan.shape.len());
        let (mut at, mut first) = (0, 0);
        refit(&plan.shape, &plan.order, &items, &mut nodes, &mut at, &mut first, 0)?;
        (at == plan.shape.len() && first as usize == n).then(|| Self::emit(triangles, &nodes, &plan.order))
    }
    fn emit(triangles: &[Triangle], nodes: &[Node], order: &[u32]) -> Self {
        let (start, total) = rows_of(nodes, 1);
        let mut rows = Vec::with_capacity(total as usize);
        for n in nodes {
            // An interior node has kind zero. A leaf's kind is its count.
            rows.push(node_row(&n.bounds, start[n.escape as usize], n.count as f32));
            for &i in &order[n.first as usize..(n.first + n.count) as usize] {
                rows.push(triangles[i as usize].row());
            }
        }
        Self { rows, triangles: triangles.len() }
    }
    pub fn bounds(&self) -> Bounds {
        self.rows.first().map_or(Bounds::EMPTY, |r| Bounds { lo: Vec3::new(r[0], r[1], r[2]), hi: Vec3::new(r[4], r[5], r[6]) })
    }
}

/// Rebuild the nodes of a cooked shape depth first, taking each leaf's
/// bounds from its items and each interior node's from its children.
fn refit(shape: &[u8], order: &[u32], items: &[Bounds], nodes: &mut Vec<Node>, at: &mut usize, first: &mut u32, depth: u32) -> Option<Bounds> {
    if depth > DEPTH {
        return None;
    }
    let count = *shape.get(*at)? as u32;
    *at += 1;
    let index = nodes.len();
    nodes.push(Node { bounds: Bounds::EMPTY, first: *first, count, escape: 0 });
    let bounds = if count > 0 {
        let end = *first + count;
        let b = read(order.get(*first as usize..end as usize)?).fold(Bounds::EMPTY, |b, &i| b.union(items[i as usize]));
        *first = end;
        b
    } else {
        let left = refit(shape, order, items, nodes, at, first, depth + 1)?;
        left.union(refit(shape, order, items, nodes, at, first, depth + 1)?)
    };
    nodes[index].bounds = bounds;
    nodes[index].escape = nodes.len() as u32;
    Some(bounds)
}

/// The cooked shape of a model tree without its bounds: for each node depth
/// first, zero for an interior node or the count of a leaf, and the
/// triangles in leaf order. Up to 65,536 triangles pack indices as `u16`
/// (~2.7 bytes/triangle, backwards-compatible with older manifests); larger
/// models up to `Plan::MAX_TRIANGLES` (524,288) pack `u32` indices losslessly.
/// A package carries it as base64 in its manifest.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "PlanText", into = "PlanText")]
pub struct Plan {
    pub shape: Vec<u8>,
    pub order: Vec<u32>,
}
impl Plan {
    pub const MAX_TRIANGLES: usize = 1 << 19;
}
#[derive(Serialize, Deserialize)]
struct PlanText {
    nodes: usize,
    triangles: usize,
    tree: String,
}
impl From<Plan> for PlanText {
    fn from(p: Plan) -> Self {
        let wide = p.order.len() > (1 << 16) || p.order.iter().any(|&i| i > u16::MAX as u32);
        let mut bytes = Vec::with_capacity(p.shape.len() + p.order.len() * if wide { 4 } else { 2 });
        bytes.extend_from_slice(&p.shape);
        if wide {
            bytes.extend(p.order.iter().flat_map(|i| i.to_le_bytes()));
        } else {
            bytes.extend(p.order.iter().flat_map(|&i| (i as u16).to_le_bytes()));
        }
        Self { nodes: p.shape.len(), triangles: p.order.len(), tree: base64::encode(&bytes) }
    }
}
impl TryFrom<PlanText> for Plan {
    type Error = String;
    fn try_from(t: PlanText) -> Result<Self, String> {
        // A binary tree with a triangle in every leaf has fewer than twice
        // as many nodes as triangles.
        if t.triangles == 0 || t.triangles > Self::MAX_TRIANGLES || t.nodes >= 2 * t.triangles {
            return Err("invalid traced tree size".into());
        }
        let bytes = base64::decode(&t.tree).ok_or("invalid traced tree text")?;
        if t.triangles <= (1 << 16) && bytes.len() == t.nodes + 2 * t.triangles {
            let (shape, order) = bytes.split_at(t.nodes);
            return Ok(Self {
                shape: shape.to_vec(),
                order: order.chunks_exact(2).map(|c| u32::from(u16::from_le_bytes([c[0], c[1]]))).collect(),
            });
        }
        if bytes.len() == t.nodes + 4 * t.triangles {
            let (shape, order) = bytes.split_at(t.nodes);
            return Ok(Self {
                shape: shape.to_vec(),
                order: order.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect(),
            });
        }
        Err("invalid traced tree length".into())
    }
}
mod base64 {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    pub fn encode(bytes: &[u8]) -> String {
        let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
        for chunk in bytes.chunks(3) {
            let n = chunk.iter().enumerate().fold(0u32, |n, (i, &b)| n | (b as u32) << (16 - 8 * i));
            for i in 0..4 {
                out.push(if i <= chunk.len() { ALPHABET[(n >> (18 - 6 * i)) as usize & 63] as char } else { '=' });
            }
        }
        out
    }
    pub fn decode(text: &str) -> Option<Vec<u8>> {
        let text = text.as_bytes();
        if text.len() % 4 != 0 {
            return None;
        }
        let mut out = Vec::with_capacity(text.len() / 4 * 3);
        for (k, chunk) in text.chunks(4).enumerate() {
            let pad = chunk.iter().rev().take_while(|&&c| c == b'=').count();
            if pad > 2 || (pad > 0 && k + 1 != text.len() / 4) {
                return None;
            }
            let mut n = 0u32;
            for (i, &c) in chunk[..4 - pad].iter().enumerate() {
                let v = match c {
                    b'A'..=b'Z' => c - b'A',
                    b'a'..=b'z' => c - b'a' + 26,
                    b'0'..=b'9' => c - b'0' + 52,
                    b'+' => 62,
                    b'/' => 63,
                    _ => return None,
                };
                n |= (v as u32) << (18 - 6 * i);
            }
            out.extend(n.to_be_bytes()[1..4 - pad].iter());
        }
        Some(out)
    }
}

/// Add `offset` to every escape of a model tree laid out by `Model::build`.
pub fn rebase(rows: &mut [Row], offset: u32) {
    let mut i = 0;
    while i < rows.len() {
        rows[i][3] += offset as f32;
        i += 1 + rows[i][7] as usize;
    }
}

/// One placed model. `model` is the absolute first row of its tree and
/// `end` the row after it.
#[derive(Clone, Copy, Debug)]
pub struct Placement {
    pub world: Mat4,
    pub bounds: Bounds,
    pub model: u32,
    pub end: u32,
    pub tint: Vec3,
    pub emission: f32,
    pub tag: u32,
}

/// Rows of the instance tree starting at absolute row `base`. A leaf row
/// (kind 1) is followed by the inverse world matrix and the instance.
pub fn instances(placements: &[Placement], base: u32) -> Vec<Row> {
    Instances::new(placements, base).rows
}
/// An instance tree that placements can move in without a new one.
#[derive(Default)]
pub struct Instances {
    pub rows: Vec<Row>,
    pub base: u32,
    nodes: Vec<Node>,
    /// The first row of each node.
    start: Vec<u32>,
    /// The node of each placement.
    leaf: Vec<u32>,
    /// The surface of all boxes when the tree was built.
    built: f32,
}
impl Instances {
    /// How much more surface the boxes may get before a new tree pays.
    const LOOSE: f32 = 1.3;
    pub fn new(placements: &[Placement], base: u32) -> Self {
        let items: Vec<Bounds> = placements.iter().map(|p| p.bounds).collect();
        let (nodes, order) = hierarchy(&items, 1);
        let (start, total) = rows_of(&nodes, 2);
        let mut rows = Vec::with_capacity(total as usize);
        let mut leaf = vec![0; placements.len()];
        for (i, n) in nodes.iter().enumerate() {
            let escape = base + start[n.escape as usize];
            if n.count == 0 {
                rows.push(node_row(&n.bounds, escape, 0.));
                continue;
            }
            let item = order[n.first as usize] as usize;
            leaf[item] = i as u32;
            rows.push(node_row(&n.bounds, escape, 1.));
            rows.extend(leaf_rows(&placements[item]));
        }
        let built = surface(&nodes);
        Self { rows, base, nodes, start, leaf, built }
    }
    /// Say where placement `item` is now. [`Self::fit`] has to follow.
    pub fn put(&mut self, item: usize, p: &Placement) {
        let node = self.leaf[item] as usize;
        self.nodes[node].bounds = p.bounds;
        let at = self.start[node] as usize + 1;
        self.rows[at..at + 2].copy_from_slice(&leaf_rows(p));
    }
    /// Fit all boxes to what they hold. Returns whether the tree is still
    /// good: placements that travel far leave it with large boxes.
    pub fn fit(&mut self) -> bool {
        let mut all = 0.;
        // Children come after their parent.
        for i in (0..self.nodes.len()).rev() {
            if self.nodes[i].count == 0 {
                let left = &self.nodes[i + 1];
                self.nodes[i].bounds = left.bounds.union(self.nodes[left.escape as usize].bounds);
            }
            let b = self.nodes[i].bounds;
            let row = &mut self.rows[self.start[i] as usize];
            row[..3].copy_from_slice(&b.lo.to_array());
            row[4..7].copy_from_slice(&b.hi.to_array());
            all += b.area();
        }
        all <= self.built * Self::LOOSE
    }
}
/// The surface of all boxes of a tree, by which rays meet them.
fn surface(nodes: &[Node]) -> f32 {
    nodes.iter().map(|n| n.bounds.area()).sum()
}
fn leaf_rows(p: &Placement) -> [Row; 2] {
    let inv = Mat4::from(Affine3A::from_mat4(p.world).inverse()).transpose();
    // Three rows of the inverse affine map, so local = rows · (p, 1).
    let mut m = [0.; 12];
    m[..4].copy_from_slice(&inv.x_axis.to_array());
    m[4..8].copy_from_slice(&inv.y_axis.to_array());
    m[8..].copy_from_slice(&inv.z_axis.to_array());
    [m, [p.tint.x, p.tint.y, p.tint.z, p.emission, p.model as f32, p.end as f32, 0., p.tag as f32, 0., 0., 0., 0.]]
}

/// Whether a set of triangles bounds a solid: every edge, after welding
/// points closer than a millionth of the extent, joins exactly two
/// triangles that cross it in opposite directions.
pub fn closed(triangles: &[[Vec3; 3]]) -> bool {
    use std::collections::HashMap;
    if triangles.len() < 4 {
        return false;
    }
    let b = triangles.iter().fold(Bounds::EMPTY, |b, t| b.union(Bounds::of(t)));
    let cell = ((b.hi - b.lo).max_element() * 1e-6).max(1e-9);
    let key = |p: Vec3| ((p - b.lo) / cell).round().as_ivec3().to_array();
    let mut edges: HashMap<([i32; 3], [i32; 3]), i32> = HashMap::with_capacity(triangles.len() * 3);
    for t in triangles {
        let k = t.map(key);
        if k[0] == k[1] || k[1] == k[2] || k[2] == k[0] {
            continue;
        }
        for (a, c) in [(k[0], k[1]), (k[1], k[2]), (k[2], k[0])] {
            let (lo, hi, sign) = if a < c { (a, c, 1) } else { (c, a, -1) };
            let e = edges.entry((lo, hi)).or_insert(0);
            // Count direction in the low bits and uses above them.
            *e += sign + 16;
        }
    }
    !edges.is_empty() && edges.values().all(|&v| v == 32)
}

/// Which triangles bound a solid, so that their backs face its inside.
/// Triangles joined by edges are judged together. They bound a solid if
/// every edge, after welding points closer than a millionth of the extent,
/// joins two triangles that cross it in opposite directions. Walls often
/// have no underside, as the floor closes it. Such a mesh counts too if its
/// free edges all lie at its foot, the opening is small for its surface and
/// it is thinner than a metre on average. The rest are sheets: a canopy, a
/// basin or a house without thickness holds air. `normals` face out.
pub fn solids(triangles: &[[Vec3; 3]], normals: &[Vec3]) -> Vec<bool> {
    use std::collections::HashMap;
    const NONE: u32 = u32::MAX;
    fn root(up: &mut [u32], mut i: u32) -> u32 {
        while up[i as usize] != i {
            up[i as usize] = up[up[i as usize] as usize];
            i = up[i as usize];
        }
        i
    }
    let b = triangles.iter().fold(Bounds::EMPTY, |b, t| b.union(Bounds::of(t)));
    let cell = ((b.hi - b.lo).max_element() * 1e-6).max(1e-9);
    let key = |p: Vec3| ((p - b.lo) / cell).round().as_ivec3().to_array();
    // For each edge the triangle that crosses it either way, and whether
    // more than two or two the same way do.
    let mut edges: HashMap<([i32; 3], [i32; 3]), ([u32; 2], bool)> = HashMap::with_capacity(triangles.len() * 3 / 2);
    let mut up: Vec<u32> = (0..triangles.len() as u32).collect();
    for (i, t) in triangles.iter().enumerate() {
        let k = t.map(key);
        if k[0] == k[1] || k[1] == k[2] || k[2] == k[0] {
            continue;
        }
        for (a, c) in [(k[0], k[1]), (k[1], k[2]), (k[2], k[0])] {
            let (lo, hi, way) = if a < c { (a, c, 0) } else { (c, a, 1) };
            let e = edges.entry((lo, hi)).or_insert(([NONE; 2], false));
            let other = if e.0[0] != NONE { e.0[0] } else { e.0[1] };
            if other != NONE {
                let (p, q) = (root(&mut up, other), root(&mut up, i as u32));
                up[p.max(q) as usize] = p.min(q);
            }
            if e.0[way] == NONE {
                e.0[way] = i as u32;
            } else {
                e.1 = true;
            }
        }
    }
    #[derive(Clone, Copy)]
    struct Part {
        count: u32,
        foot: f32,
        rim: [f32; 2],
        free: bool,
        torn: bool,
        volume: f32,
        area: f32,
        vector: Vec3,
        out: f32,
    }
    let mut parts = vec![
        Part {
            count: 0,
            foot: f32::MAX,
            rim: [f32::MAX, f32::MIN],
            free: false,
            torn: false,
            volume: 0.,
            area: 0.,
            vector: Vec3::ZERO,
            out: 0.
        };
        triangles.len()
    ];
    for ((lo, hi), (ways, torn)) in &edges {
        let i = ways[0].min(ways[1]);
        let part = &mut parts[root(&mut up, i) as usize];
        part.torn |= torn;
        if ways.contains(&NONE) {
            part.free = true;
            for y in [lo[1], hi[1]] {
                let y = b.lo.y + y as f32 * cell;
                part.rim = [part.rim[0].min(y), part.rim[1].max(y)];
            }
        }
    }
    let of: Vec<usize> = (0..triangles.len() as u32).map(|i| root(&mut up, i) as usize).collect();
    for (t, &p) in triangles.iter().zip(&of) {
        parts[p].count += 1;
        parts[p].foot = parts[p].foot.min(t[0].y).min(t[1].y).min(t[2].y);
    }
    let middle = b.center();
    for ((t, n), &p) in triangles.iter().zip(normals).zip(&of) {
        let part = &mut parts[p];
        // Seen from a point of the opening, the opening adds no volume.
        let [a, b, c] = t.map(|p| p - Vec3::new(middle.x, part.foot, middle.z));
        let face = (b - a).cross(c - a) * 0.5;
        part.volume += a.dot(b.cross(c)) / 6.;
        part.area += face.length();
        part.vector += face;
        part.out += face.dot(*n).signum() * face.length();
    }
    of.iter()
        .map(|&p| {
            let p = &parts[p];
            if p.torn || p.count < 4 {
                return false;
            }
            let thick = 2. * p.volume * p.out.signum() / p.area.max(1e-12);
            !p.free || p.rim[1] - p.foot <= 1e3 * cell && p.vector.length() <= 0.25 * p.area && thick > 1e-3 && thick < 1.
        })
        .collect()
}

/// A hit found by `trace`, which mirrors `mesh_trace` in trace.wgsl.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub t: f32,
    /// World normal facing the ray.
    pub normal: Vec3,
    pub albedo: Vec3,
    pub emission: f32,
    /// The ray met the outside of a closed surface, or any open one.
    pub front: bool,
    pub tag: u32,
}

fn slab(r: &Row, o: Vec3, inv: Vec3) -> (f32, f32) {
    let a = (Vec3::new(r[0], r[1], r[2]) - o) * inv;
    let b = (Vec3::new(r[4], r[5], r[6]) - o) * inv;
    (a.min(b).max_element(), a.max(b).min_element())
}
fn inverse(d: Vec3) -> Vec3 {
    Vec3::select(d.abs().cmpgt(Vec3::splat(1e-12)), d, Vec3::splat(1e-12)).recip()
}
/// Nearest hit along `o + t d` for `t` in `(tmin, tmax)`. Rows from
/// `first` to `end` hold the instance tree. Same order of tests as WGSL.
pub fn trace(rows: &[Row], first: usize, end: usize, o: Vec3, d: Vec3, tmin: f32, tmax: f32) -> Option<Hit> {
    let inv = inverse(d);
    let mut best: Option<Hit> = None;
    let mut reach = tmax;
    let mut i = first;
    while i < end {
        let node = &rows[i];
        let (near, far) = slab(node, o, inv);
        if near > reach || far < near.max(0.) {
            i = node[3] as usize;
            continue;
        }
        if node[7] == 0. {
            i += 1;
            continue;
        }
        let m = &rows[i + 1];
        let info = &rows[i + 2];
        let r = |k: usize| Vec3::new(m[k], m[k + 1], m[k + 2]);
        let lo = Vec3::new(r(0).dot(o) + m[3], r(4).dot(o) + m[7], r(8).dot(o) + m[11]);
        let ld = Vec3::new(r(0).dot(d), r(4).dot(d), r(8).dot(d));
        let linv = inverse(ld);
        let mut j = info[4] as usize;
        let stop = info[5] as usize;
        while j < stop {
            let n = &rows[j];
            let (near, far) = slab(n, lo, linv);
            if near > reach || far < near.max(0.) {
                j = n[3] as usize;
                continue;
            }
            let count = n[7] as usize;
            for t in &rows[j + 1..j + 1 + count] {
                let v0 = Vec3::new(t[0], t[1], t[2]);
                let e1 = Vec3::new(t[4], t[5], t[6]);
                let e2 = Vec3::new(t[8], t[9], t[10]);
                let pv = ld.cross(e2);
                let det = e1.dot(pv);
                if det.abs() < 1e-14 {
                    continue;
                }
                let id = 1. / det;
                let tv = lo - v0;
                let u = tv.dot(pv) * id;
                if !(0. ..=1.).contains(&u) {
                    continue;
                }
                let qv = tv.cross(e1);
                let v = ld.dot(qv) * id;
                if v < 0. || u + v > 1. {
                    continue;
                }
                let hit = e2.dot(qv) * id;
                if hit <= tmin || hit >= reach {
                    continue;
                }
                reach = hit;
                let local = e1.cross(e2);
                let world = (r(0) * local.x + r(4) * local.y + r(8) * local.z).normalize_or_zero();
                let open = t[7] >= 1.;
                let front = det > 0. || open;
                best = Some(Hit {
                    t: hit,
                    normal: if det > 0. { world } else { -world },
                    albedo: Vec3::new(t[3].fract(), t[7].fract(), t[11]) * Vec3::new(info[0], info[1], info[2]),
                    emission: t[3].floor() / 16. + info[3],
                    front,
                    tag: info[7] as u32,
                });
            }
            j = if count == 0 { j + 1 } else { n[3] as usize };
        }
        i = node[3] as usize;
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Dice, vec3};

    fn cube(center: Vec3, half: f32, albedo: Vec3) -> Vec<Triangle> {
        let mut out = vec![];
        for axis in 0..3 {
            for sign in [-1f32, 1.] {
                let mut n = Vec3::ZERO;
                n[axis] = sign;
                let u = Vec3::from_array(std::array::from_fn(|k| if k == (axis + 1) % 3 { 1. } else { 0. }));
                let v = n.cross(u);
                let c = center + n * half;
                let q = [c - u * half - v * half, c + u * half - v * half, c + u * half + v * half, c - u * half + v * half];
                for tri in [[q[0], q[1], q[2]], [q[0], q[2], q[3]]] {
                    out.push(Triangle { points: tri, albedo, emission: 0., two_sided: false }.facing(n));
                }
            }
        }
        out
    }
    fn place(models: &[(Model, Mat4, Vec3)]) -> (Vec<Row>, usize) {
        let count = models.len();
        let tree = 1 + 2 * count + (count.saturating_sub(1)) + 2 * count;
        let mut placements = vec![];
        let mut blas = vec![];
        let mut at = tree as u32 + 64;
        for (m, world, tint) in models {
            let mut rows = m.rows.clone();
            rebase(&mut rows, at);
            placements.push(Placement { world: *world, bounds: m.bounds().transform(*world), model: at, end: at + rows.len() as u32, tint: *tint, emission: 0., tag: 7 });
            at += rows.len() as u32;
            blas.extend(rows);
        }
        let top = instances(&placements, 0);
        let mut rows = top.clone();
        rows.resize(tree + 64, [0.; 12]);
        rows.extend(blas);
        (rows, top.len())
    }

    #[test]
    fn escapes_close_every_subtree() {
        let mut d = Dice::new(9);
        let items: Vec<Bounds> = (0..500)
            .map(|_| {
                let p = vec3(d.f(-20., 20.), d.f(-3., 3.), d.f(-20., 20.));
                Bounds { lo: p, hi: p + vec3(d.f(0., 1.), d.f(0., 1.), d.f(0., 1.)) }
            })
            .collect();
        let (nodes, order) = hierarchy(&items, 4);
        let mut seen = vec![false; items.len()];
        for (i, n) in nodes.iter().enumerate() {
            assert!(n.escape as usize > i && n.escape as usize <= nodes.len());
            if n.count > 0 {
                assert!(n.count <= 4 && n.escape as usize == i + 1);
                for &k in &order[n.first as usize..(n.first + n.count) as usize] {
                    assert!(!seen[k as usize]);
                    seen[k as usize] = true;
                    let b = items[k as usize];
                    assert!(n.bounds.lo.cmple(b.lo).all() && n.bounds.hi.cmpge(b.hi).all());
                }
            }
        }
        assert!(seen.iter().all(|&s| s));
        assert_eq!(nodes[0].escape as usize, nodes.len());
    }

    #[test]
    fn traversal_matches_brute_force_for_placed_models() {
        let mut d = Dice::new(3);
        let mut soup = vec![];
        for _ in 0..400 {
            let a = vec3(d.f(-2., 2.), d.f(-2., 2.), d.f(-2., 2.));
            let tri = Triangle {
                points: [a, a + vec3(d.f(-0.6, 0.6), d.f(-0.6, 0.6), d.f(-0.6, 0.6)), a + vec3(d.f(-0.6, 0.6), d.f(-0.6, 0.6), d.f(-0.6, 0.6))],
                albedo: vec3(d.unit(), d.unit(), d.unit()),
                emission: 0.,
                two_sided: true,
            };
            soup.push(tri);
        }
        let model = Model::build(&soup);
        assert!(model.rows.len() < soup.len() * 2);
        let worlds = [Mat4::IDENTITY, Mat4::from_scale_rotation_translation(vec3(1.5, 0.5, -2.), crate::Quat::from_rotation_y(0.7), vec3(9., 1., 0.))];
        let (rows, top) = place(&[(model.clone(), worlds[0], Vec3::ONE), (model, worlds[1], vec3(0.5, 1., 1.))]);
        for _ in 0..600 {
            let o = vec3(d.f(-4., 14.), d.f(-4., 4.), d.f(-4., 4.));
            let dir = vec3(d.f(-1., 1.), d.f(-1., 1.), d.f(-1., 1.)).normalize_or(Vec3::X);
            let got = trace(&rows, 0, top, o, dir, 1e-4, 100.);
            // Brute force in world space.
            let mut want: Option<f32> = None;
            for w in worlds {
                for t in &soup {
                    let [a, b, c] = t.points.map(|p| w.transform_point3(p));
                    let (e1, e2) = (b - a, c - a);
                    let pv = dir.cross(e2);
                    let det = e1.dot(pv);
                    if det.abs() < 1e-12 {
                        continue;
                    }
                    let tv = o - a;
                    let u = tv.dot(pv) / det;
                    let qv = tv.cross(e1);
                    let v = dir.dot(qv) / det;
                    let h = e2.dot(qv) / det;
                    if u >= 0. && v >= 0. && u + v <= 1. && h > 1e-4 && h < 100. && want.is_none_or(|x| h < x) {
                        want = Some(h);
                    }
                }
            }
            match (got, want) {
                (Some(g), Some(w)) => assert!((g.t - w).abs() < 1e-3 * w.max(1.), "{} vs {}", g.t, w),
                (None, None) => {}
                other => panic!("mismatch {other:?}"),
            }
            if let Some(g) = got {
                assert!(g.normal.dot(dir) <= 1e-4, "normal must face the ray");
            }
        }
    }

    #[test]
    fn closed_surfaces_report_their_inside() {
        let red = vec3(0.8, 0.1, 0.1);
        let solid = cube(Vec3::ZERO, 1., red);
        let points: Vec<[Vec3; 3]> = solid.iter().map(|t| t.points).collect();
        assert!(closed(&points));
        assert!(!closed(&points[..10]));
        // A wall that stands on the floor has no underside, yet it is solid.
        let judge = |keep: &dyn Fn(&[Vec3; 3]) -> bool, scale: Vec3| {
            let points: Vec<_> = points.iter().map(|t| t.map(|p| p * scale)).filter(|t| keep(t)).collect();
            let normals: Vec<_> = points.iter().map(|[a, b, c]| (*b - *a).cross(*c - *a)).collect();
            solids(&points, &normals)
        };
        let standing = |t: &[Vec3; 3]| t.iter().any(|p| p.y > 0.);
        assert_eq!(judge(&|_| true, Vec3::ONE), [true; 12]);
        assert_eq!(judge(&standing, vec3(4., 2., 0.15)), [true; 10]);
        // Without a side, as a canopy and as a house without thickness it holds air.
        assert_eq!(judge(&|t| t.iter().any(|p| p.z > 0.), vec3(4., 2., 0.15)), [false; 10]);
        assert_eq!(judge(&standing, vec3(2., 0.2, 2.)), [false; 10]);
        assert_eq!(judge(&standing, vec3(3., 6., 3.)), [false; 10]);
        let (rows, top) = place(&[(Model::build(&solid), Mat4::from_translation(vec3(0., 0., -5.)), Vec3::ONE)]);
        let outside = trace(&rows, 0, top, Vec3::ZERO, -Vec3::Z, 1e-4, 50.).unwrap();
        assert!((outside.t - 4.).abs() < 1e-4 && outside.front);
        assert!((outside.normal - Vec3::Z).length() < 1e-4);
        assert!((outside.albedo - red).abs().max_element() < 2e-3);
        let inside = trace(&rows, 0, top, vec3(0., 0., -5.), -Vec3::Z, 1e-4, 50.).unwrap();
        assert!((inside.t - 1.).abs() < 1e-4 && !inside.front);
        // A mirrored placement keeps the outside outside.
        let (rows, top) = place(&[(Model::build(&solid), Mat4::from_scale(vec3(-1., 1., 1.)) * Mat4::from_translation(vec3(0., 0., -5.)), Vec3::ONE)]);
        let mirrored = trace(&rows, 0, top, Vec3::ZERO, -Vec3::Z, 1e-4, 50.).unwrap();
        assert!(mirrored.front && (mirrored.t - 4.).abs() < 1e-4);
    }

    #[test]
    fn packing_keeps_colour_emission_and_sides() {
        let t = Triangle { points: [Vec3::ZERO, Vec3::X, Vec3::Y], albedo: vec3(1., 0.25, 0.), emission: 2.5, two_sided: true };
        let r = t.row();
        assert_eq!(r[3].floor() / 16., 2.5);
        assert!((r[3].fract() - 0.999).abs() < 1e-3 && (r[7].fract() - 0.25).abs() < 1e-6 && r[7] >= 1.);
        let mut rows = Model::build(&[t, t]).rows;
        let before: Vec<f32> = rows.iter().map(|r| r[3]).collect();
        rebase(&mut rows, 100);
        assert_eq!(rows[0][3], before[0] + 100.);
    }

    #[test]
    fn building_a_large_model_reads_each_triangle_a_few_times_a_level() {
        let mut d = Dice::new(5);
        let soup: Vec<Triangle> = (0..60_000)
            .map(|_| {
                let a = vec3(d.f(-50., 50.), d.f(0., 10.), d.f(-50., 50.));
                Triangle { points: [a, a + Vec3::X * 0.3, a + Vec3::Y * 0.3], albedo: Vec3::splat(0.5), emission: 0., two_sided: false }
            })
            .collect();
        // Work is counted, not timed: a busy machine can take any time over it.
        let reads = |f: &dyn Fn() -> Model| {
            let before = READ.get();
            (f(), READ.get() - before)
        };
        let (m, built) = reads(&|| Model::build(&soup));
        eprintln!("{} rows for {} triangles, {built} reads", m.rows.len(), soup.len());
        // Scattered triangles share few leaves. Meshes pack tighter.
        assert!(m.rows.len() < 5 * soup.len() / 2);
        // Five passes a level: the bounds, the centres and three axes. An even
        // tree has log2(n) levels, and this one may be half as deep again.
        let levels = (soup.len() as f64).log2();
        assert!((built as f64) < 5. * 1.5 * levels * soup.len() as f64, "{built} reads");
        // Fitting the cooked shape reads each triangle once and gives the same rows.
        let plan = Model::plan(&soup).unwrap();
        let (fitted, fit) = reads(&|| Model::with_plan(&soup, &plan).unwrap());
        assert!(fitted.rows == m.rows);
        assert_eq!(fit, soup.len());
    }

    #[test]
    fn cooked_shapes_survive_text_and_fit_only_what_they_describe() {
        let mut d = Dice::new(11);
        let soup: Vec<Triangle> = (0..900)
            .map(|_| {
                let a = vec3(d.f(-8., 8.), d.f(0., 4.), d.f(-8., 8.));
                Triangle { points: [a, a + vec3(d.f(0., 1.), 0., 0.), a + vec3(0., d.f(0., 1.), 0.2)], albedo: Vec3::splat(0.4), emission: 0., two_sided: true }
            })
            .collect();
        let plan = Model::plan(&soup).unwrap();
        assert!(plan.shape.len() < 2 * soup.len() && plan.order.len() == soup.len());
        let text = serde_json::to_value(&plan).unwrap();
        assert_eq!(text["triangles"], 900);
        assert!(text["tree"].as_str().unwrap().len() < 4 * soup.len());
        let back: Plan = serde_json::from_value(text.clone()).unwrap();
        assert_eq!(back, plan);
        assert_eq!(Model::with_plan(&soup, &back).unwrap().rows, Model::build(&soup).rows);
        // Text that disagrees with its sizes is refused when read.
        let mut bad = text.clone();
        bad["nodes"] = (plan.shape.len() + 1).into();
        assert!(serde_json::from_value::<Plan>(bad).is_err());
        let mut bad = text;
        bad["tree"] = "not base64!".into();
        assert!(serde_json::from_value::<Plan>(bad).is_err());
        // A plan for other triangles of the same count still makes an exact
        // tree: the traversal finds what brute force finds.
        let other: Vec<Triangle> = soup.iter().map(|t| Triangle { points: t.points.map(|p| vec3(-p.z, p.y + 1., p.x)), ..*t }).collect();
        let tree = Model::with_plan(&other, &plan).unwrap();
        let (rows, top) = place(&[(tree, Mat4::IDENTITY, Vec3::ONE)]);
        let (exact, top2) = place(&[(Model::build(&other), Mat4::IDENTITY, Vec3::ONE)]);
        for _ in 0..300 {
            let o = vec3(d.f(-10., 10.), d.f(-1., 6.), d.f(-10., 10.));
            let dir = vec3(d.f(-1., 1.), d.f(-1., 1.), d.f(-1., 1.)).normalize_or(Vec3::X);
            let a = trace(&rows, 0, top, o, dir, 1e-4, 100.).map(|h| h.t);
            let b = trace(&exact, 0, top2, o, dir, 1e-4, 100.).map(|h| h.t);
            assert_eq!(a.is_some(), b.is_some());
            if let (Some(a), Some(b)) = (a, b) {
                assert!((a - b).abs() < 1e-4);
            }
        }
        // Plans that cannot describe the triangles are refused.
        assert!(Model::with_plan(&soup[..899], &plan).is_none());
        let mut twice = plan.clone();
        twice.order[1] = twice.order[0];
        assert!(Model::with_plan(&soup, &twice).is_none());
        let mut short = plan.clone();
        short.shape.pop();
        assert!(Model::with_plan(&soup, &short).is_none());
        let mut long = plan.clone();
        long.shape.push(1);
        assert!(Model::with_plan(&soup, &long).is_none());
        // Interior nodes all the way down overflow the depth, not the stack.
        let deep = Plan { shape: vec![0; 1000], order: (0..900).collect() };
        assert!(Model::with_plan(&soup, &deep).is_none());
        for bytes in [&b""[..], b"f", b"fo", b"foo", b"foob", b"fooba", b"foobar"] {
            assert_eq!(base64::decode(&base64::encode(bytes)).unwrap(), bytes);
        }
        assert_eq!(base64::encode(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64::encode(b"fo"), "Zm8=");
    }

    #[test]
    fn model_with_over_65536_triangles_builds_plans_round_trips_and_traces_cleanly() {
        assert_eq!(Plan::MAX_TRIANGLES, 1 << 19);
        let count = 70_000usize;
        // Arrange triangles on a 280 x 250 grid in XZ at y = 0 so every triangle is distinct
        // and indices past u16::MAX (65,535) occupy known world coordinates.
        let mut soup = Vec::with_capacity(count);
        for idx in 0..count {
            let x = (idx % 280) as f32 * 0.5;
            let z = (idx / 280) as f32 * 0.5;
            let a = vec3(x, 0., z);
            let albedo = if idx >= 65_536 { vec3(0.1, 0.85, 0.2) } else { vec3(0.8, 0.2, 0.1) };
            soup.push(Triangle {
                points: [a, a + vec3(0.4, 0., 0.), a + vec3(0., 0., 0.4)],
                albedo,
                emission: 0.,
                two_sided: true,
            });
        }

        let built = Model::build(&soup);
        assert_eq!(built.triangles, count);
        // Every escape index must fit strictly inside IEEE-754 f32 exact integer range (2^24).
        let mut i = 0usize;
        let mut visited_tris = 0usize;
        while i < built.rows.len() {
            let esc = built.rows[i][3] as usize;
            let leaf_count = built.rows[i][7] as usize;
            assert!(esc > i && esc <= built.rows.len() && esc < (1 << 24));
            visited_tris += leaf_count;
            i += 1 + leaf_count;
        }
        assert_eq!(i, built.rows.len());
        assert_eq!(visited_tris, count);

        // Plan must accept > 65,536 triangles without u16 truncation and survive JSON round-trip.
        let plan = Model::plan(&soup).expect("70,000-triangle model must produce a valid Plan");
        assert_eq!(plan.order.len(), count);
        assert_eq!(plan.order.iter().copied().max(), Some((count - 1) as u32));
        let encoded = serde_json::to_value(&plan).unwrap();
        let decoded: Plan = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, plan);

        let fitted = Model::with_plan(&soup, &decoded).expect("decoded wide Plan must refit cleanly");
        assert_eq!(fitted.rows, built.rows);

        // Trace both a low-index triangle (< 65,536) and a high-index triangle (>= 65,536).
        let (rows, top) = place(&[(fitted, Mat4::IDENTITY, Vec3::ONE)]);
        let low_hit = trace(&rows, 0, top, vec3(0.1, 5., 0.1), -Vec3::Y, 1e-3, 20.).unwrap();
        assert!((low_hit.t - 5.).abs() < 1e-4 && low_hit.albedo.x > 0.7);

        let hi_idx = 69_000usize;
        let hx = (hi_idx % 280) as f32 * 0.5 + 0.1;
        let hz = (hi_idx / 280) as f32 * 0.5 + 0.1;
        let hi_hit = trace(&rows, 0, top, vec3(hx, 5., hz), -Vec3::Y, 1e-3, 20.).unwrap();
        assert!((hi_hit.t - 5.).abs() < 1e-4 && hi_hit.albedo.y > 0.7 && hi_hit.albedo.x < 0.2);
    }
}
