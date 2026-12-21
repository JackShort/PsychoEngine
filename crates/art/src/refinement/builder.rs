//! A forest of spatial patches per material. Simplify unions bottom up so
//! error is monotone, the original vertex attributes survive, and the edge
//! shared by independently refined siblings is identical at every cut.
use super::*;
use meshopt::{SimplifyOptions as S, VertexDataAdapter};
use std::collections::VecDeque;

pub(super) trait Vertex: Point + bytemuck::Pod {
    fn attributes(&self) -> [f32; 5];
    fn section(&self) -> u8 {
        0
    }
    /// Joints and weights of a skinned vertex. Zero weights for rigid ones.
    fn influences(&self) -> [(u16, u8); 4] {
        [(0, 0); 4]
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
    fn attributes(&self) -> [f32; 5] {
        [
            self.normal[0] as f32 / 127.,
            self.normal[1] as f32 / 127.,
            self.normal[2] as f32 / 127.,
            self.uv[0],
            self.uv[1],
        ]
    }
    fn influences(&self) -> [(u16, u8); 4] {
        std::array::from_fn(|k| (self.joints[k], self.weights[k]))
    }
}
impl Vertex for crate::Vertex {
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
    /// Indices into the source vertices and accumulated error of a mesh
    /// coarser than all roots together, when one reduces them enough.
    pub apex: Vec<(Vec<u32>, f32)>,
}

struct Builder<'a, V> {
    vertices: &'a [V],
    /// Some vertex carries skin weights: lock dominant joint changes.
    skinned: bool,
    /// An alpha-tested surface: keep its covered area at every level.
    cutout: bool,
    // Scratch map remaps sparse source indices locally for each simplifier
    // invocation. Never allocate the complete asset's vertex set per patch.
    remap: Vec<u32>,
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

fn split(faces: &mut [Triangle], count: usize) -> (&mut [Triangle], &mut [Triangle]) {
    let mut low = Vec3::splat(f32::MAX);
    let mut high = -low;
    for t in &*faces {
        low = low.min(t.center);
        high = high.max(t.center)
    }
    let e = high - low;
    let axis = if e.x >= e.y && e.x >= e.z {
        0
    } else if e.y >= e.z {
        1
    } else {
        2
    };
    faces.select_nth_unstable_by(count, |a, b| {
        a.center[axis]
            .total_cmp(&b.center[axis])
            .then(a.ordinal.cmp(&b.ordinal))
    });
    faces.split_at_mut(count)
}

impl<V: Vertex> Builder<'_, V> {
    fn simplify(&mut self, indices: &[u32]) -> Option<(Vec<u32>, f32)> {
        let mut original = Vec::new();
        let mut local = Vec::with_capacity(indices.len());
        for &v in indices {
            let slot = &mut self.remap[v as usize];
            if *slot == u32::MAX {
                *slot = original.len() as u32;
                original.push(v);
            }
            local.push(*slot);
        }
        let mut attrs = Vec::with_capacity(original.len() * 5);
        let mut points = Vec::with_capacity(original.len());
        for &i in &original {
            self.remap[i as usize] = u32::MAX;
            let v = &self.vertices[i as usize];
            attrs.extend(v.attributes());
            points.push(v.position().to_array());
        }
        let mut locks = vec![false; original.len()];
        // A UV seam inside a patch is not a geometric boundary. The
        // simplifier retains separate attribute vertices on either side.
        // Lock every copy of each exposed *position* and reject the result
        // if the complete directed boundary differs after simplification.
        // Keep different materials separate even if they share positions.
        let mut positional=BTreeMap::new();
        let equivalents=points.iter().zip(&original).enumerate().map(|(i,(point,id))|{
            let key=(point.map(f32::to_bits),self.vertices[*id as usize].section());
            *positional.entry(key).or_insert(i as u32)
        }).collect::<Vec<_>>();
        let geometric=|indices:&[u32]|indices.iter().map(|&i|equivalents[i as usize]).collect::<Vec<_>>();
        let topology=geometric(&local);
        let edges = border(&topology);
        for &(a, b) in edges.keys() {
            locks[a as usize] = true;
            locks[b as usize] = true
        }
        for (i,&equiv) in equivalents.iter().enumerate(){
            locks[i]=locks[equiv as usize];
        }
        // Preserve every connected island, including closed ones that have
        // no open edges. A disconnected trim piece cannot disappear silently.
        let mut parent = (0..original.len() as u32).collect::<Vec<_>>();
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
            if !seen[k] {
                seen[k] = true;
                for &i in v {
                    locks[i as usize] = true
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
                        locks[a] = true;
                        locks[b] = true;
                    }
                }
            }
        }
        if locks.iter().all(|v| *v) {
            return None;
        }
        let adapter = VertexDataAdapter::new(bytemuck::cast_slice(&points), 12, 0).ok()?;
        let mut error = 0.;
        let mut target = (self.target * 3).min((local.len() / 6) * 3);
        let source = self.cutout.then(|| self.area(&original, &local));
        let reduced = loop {
            let reduced = meshopt::simplify_with_attributes_and_locks(
                &local,
                &adapter,
                &attrs,
                &[0.012, 0.012, 0.012, 0.037, 0.037],
                20,
                &locks,
                target,
                self.limit,
                S::LockBorder | S::Regularize | S::ErrorAbsolute,
                Some(&mut error),
            );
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
        if reduced.len() >= indices.len()
            || reduced.is_empty()
            || !error.is_finite()
            || error < 0.
            || border(&geometric(&reduced)) != edges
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

    /// Simplify the union of the roots with only the group's own border
    /// and islands locked. Borders between roots no longer bind, so this
    /// can fall well below the roots. Each pass halves the triangles and
    /// may lose at most `limit`, six times the usual step, until a third of
    /// the conventional coarse level. A pass that saves a
    /// quarter of the last kept level becomes the next level, so the error
    /// grows in steps and a far view can stop at the first that suffices.
    fn apex(&mut self, roots: &[Patch], coarse: usize) -> Vec<(Vec<u32>, f32)> {
        let all = roots.iter().flat_map(|r| r.indices.iter().copied()).collect::<Vec<_>>();
        let mut indices = all.clone();
        let inherited = roots.iter().fold(0f32, |e, r| e.max(r.node.error));
        let goal = (coarse / 3).max(4) * 3;
        let (target, limit) = (self.target, self.limit);
        self.limit = limit * 6.;
        // Each pass keeps a cutout's covered area against its input; the
        // passes together must also stay within that bound of the roots.
        let covered = self.cutout.then(|| self.covered(&all));
        let mut error = 0f32;
        let mut levels: Vec<(Vec<u32>, f32)> = vec![];
        // A pass that barely reduces would otherwise repeat for long.
        for _ in 0..12 {
            if indices.len() <= goal {
                break;
            }
            // Half the triangles each pass, so the error grows in steps.
            self.target = indices.len() / 6;
            let Some((next, lost)) = self.simplify(&indices) else { break };
            if covered.is_some_and(|before| !covers(before, self.covered(&next))) {
                break;
            }
            error += lost;
            indices = next;
            let last = levels.last().map_or(all.len(), |l| l.0.len());
            if indices.len() * 4 <= last * 3 {
                levels.push((indices.clone(), inherited + error));
            }
        }
        self.target = target;
        self.limit = limit;
        // The first levels and the coarsest one.
        if levels.len() > MAX_APEX {
            levels.drain(MAX_APEX - 1..levels.len() - 1);
        }
        levels
    }

    fn partition(&mut self, faces: &mut [Triangle], parts: usize, out: &mut Vec<Patch>) {
        if parts == 1 {
            out.push(self.node(faces));
            return;
        }
        let middle = parts / 2;
        let (left, right) = split(faces, faces.len() * middle / parts);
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
            let (indices, err) = self.simplify(&indices).unwrap_or((indices, 0.));
            node.error = inherited + err;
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
    // Keep root patches bounded, while respecting the requested startup
    // triangle budget as closely as shared boundaries permit.
    let roots = coarse
        .div_ceil(target)
        .max(count.div_ceil(target * 64))
        .min((count / (target * 3)).max(1));
    let skinned = settings.skinned;
    let cutout = settings.cutout;
    let mut builder = Builder {
        vertices,
        skinned,
        cutout,
        remap: vec![u32::MAX; vertices.len()],
        target,
        // Bound the per-step simplification error even when a patch is
        // pinned as the only available representation for many frames.
        // This is a QEM target, not a bound on screen-space coverage.
        limit:(bounds.1-bounds.0).length()*0.008,
    };
    let mut front = Vec::with_capacity(roots);
    builder.partition(&mut faces, roots, &mut front);
    let apex = builder.apex(&front, coarse);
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
