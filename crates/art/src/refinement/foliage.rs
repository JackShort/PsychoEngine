//! Select complete, source-authored cutout patches for a delayed detail page.
//! The first pass ranks projected layers. A separate reserve helps dense
//! single-material crowns when the original leaf opacity is available.
use crate::{
    Mesh, VERTEX_BYTES, Vec3, Vertex,
    scene::{Geometry, PARENT},
};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};

mod branches;
mod interior;
mod reuse;
pub(crate) use branches::Branches;

const SIDE: usize = 112;
const VIEWS: usize = 22;
const PIXELS: usize = SIDE * SIDE;
const WORK: usize = 24_000_000;

/// Bound CPU and scratch space as well as persistent geometry. A skipped
/// prototype still has its original coarse range.
pub(crate) struct Budget {
    bytes: usize,
    candidates: usize,
    // Rounding slack from prior first-pass allocations. None once used.
    reserve: Option<usize>,
    pending: Option<Expansion>,
    additions: Vec<(usize, Mesh)>,
    canopies: Vec<(usize, Mesh)>,
    // At most one prototype can consume the dense-opacity pass.
    shared: Option<(usize, reuse::Shared)>,
    max_vertices: usize,
    max_indices: usize,
}
impl Default for Budget {
    fn default() -> Self {
        Self::with_geometry_limits(crate::scene::MAX_VERTICES, crate::scene::MAX_INDICES)
    }
}
impl Budget {
    pub(crate) fn with_geometry_limits(max_vertices: usize, max_indices: usize) -> Self {
        Self {
            bytes: 52 * 1024,
            candidates: 6,
            reserve: Some(0),
            pending: None,
            additions: Vec::new(),
            canopies: Vec::new(),
            shared: None,
            max_vertices,
            max_indices,
        }
    }
    /// Attach support to the just-emitted parent, once per shared prototype.
    #[cfg(test)]
    pub(crate) fn protect(&mut self, base: &mut Geometry, high: &Mesh, mask: &[u8]) {
        self.protect_with(base, high, mask, |_| None);
    }
    #[cfg(test)]
    fn protect_with(
        &mut self,
        base: &mut Geometry,
        high: &Mesh,
        mask: &[u8],
        read: impl FnOnce(u8) -> Option<Vec<u8>>,
    ) {
        self.protect_near(base, high, mask, 0, read)
    }
    pub(crate) fn protect_near(
        &mut self,
        base: &mut Geometry,
        high: &Mesh,
        mask: &[u8],
        near: usize,
        read: impl FnOnce(u8) -> Option<Vec<u8>>,
    ) {
        self.protect_mixed(base, high, mask, near, |slot| {
            Some((read(slot)?, Branches::default()))
        })
    }
    pub(crate) fn protect_mixed(
        &mut self,
        base: &mut Geometry,
        high: &Mesh,
        mask: &[u8],
        near: usize,
        read: impl FnOnce(u8) -> Option<(Vec<u8>, Branches)>,
    ) {
        if mask.is_empty() || self.candidates == 0 || self.bytes < 128 {
            return;
        }
        self.candidates -= 1;
        // Fit complete islands into the remaining shared reserve now.
        // Otherwise a later request can be discarded in full at finish,
        // even when a smaller group of islands would have fit.
        let staged: usize = self.additions.iter().map(|(_, m)| cost(m)).sum();
        let available = (32usize * 1024).saturating_sub(staged);
        let occupied: usize = self.canopies.iter().map(|(_, m)| cost(m)).sum();
        let spent = extend(
            base,
            high,
            mask,
            self.bytes.min(32 * 1024),
            &mut self.reserve,
            &mut self.pending,
            near.min(available),
            &mut self.additions,
            &mut self.canopies,
            &mut self.shared,
            self.max_vertices,
            self.max_indices,
            |slot| {
                let (map, mut branches) = read(slot)?;
                branches.bytes = branches.bytes.min(branches::LIMIT.saturating_sub(occupied));
                Some((map, branches))
            },
        );
        // Account for the per-prototype allocation in 1 KiB units.
        let charged = spent.next_multiple_of(1024);
        if let Some(slack) = self.reserve.as_mut() {
            *slack = credit(*slack, spent)
        }
        self.bytes -= charged;
    }
    /// Resolve rounding slack only after all ordinary and support meshes
    /// have their original allocation. If either capacity is tight, discard
    /// the optional replacement intact.
    pub(crate) fn finish(
        self,
        base: &mut Geometry,
        groups: &mut [crate::refinement::Group],
        vertex_limit: usize,
        spare: usize,
    ) {
        let max_v = vertex_limit.min(self.max_vertices);
        let max_i = self.max_indices;
        if let Some(pending) = self.pending {
            pending.commit(base, groups, max_v, max_i);
        }
        // Append optional islands only when all previously
        // allocated streams fit. Charge the unused opaque reserve once.
        let mut remaining = spare;
        // Original card ranges always have priority. Each separate shared
        // limit is further constrained by the same unused hierarchy bytes.
        let mut shared = self.shared;
        for (items, limit, upper) in [
            (self.additions, 32 * 1024, false),
            (self.canopies, branches::LIMIT, true),
        ] {
            let mut left = remaining.min(limit);
            for (cluster, replacement) in items {
                let bytes = cost(&replacement);
                if bytes > left {
                    continue;
                }
                let c = base.clusters[cluster];
                let start = (c.coarse[0] + c.coarse[1]) as usize;
                let ids = &base.mesh.indices[start..][..c.support_indices() as usize];
                let Some(&last) = ids.iter().max() else { continue };
                // Charge exactly the original allocation. If the optional
                // denser packet cannot fit, preserve the independent packet.
                if upper
                    && shared.as_ref().is_some_and(|(i, _)| *i == cluster)
                    && let Some((_, compact)) = shared.take()
                    && compact.commit(base, groups, cluster, last as usize + 1, &replacement, max_v, max_i)
                {
                    left -= bytes;
                    remaining -= bytes;
                    continue;
                }
                let op = Expansion {
                    cluster,
                    first_vertex: last as usize + 1,
                    old_vertices: 0,
                    replacement,
                };
                if op.commit(base, groups, max_v, max_i) {
                    left -= bytes;
                    remaining -= bytes;
                }
            }
        }
    }
}

fn credit(previous: usize, spent: usize) -> usize {
    (previous + spent.next_multiple_of(1024) - spent).min(1024)
}

struct Expansion {
    cluster: usize,
    first_vertex: usize,
    old_vertices: usize,
    replacement: Mesh,
}
impl Expansion {
    fn commit(
        self,
        base: &mut Geometry,
        groups: &mut [crate::refinement::Group],
        max_v: usize,
        max_i: usize,
    ) -> bool {
        let m = &mut base.mesh;
        let c = &mut base.clusters[self.cluster];
        let end = (c.coarse[0] + c.fallback_indices()) as usize;
        // An append has an empty old range at the end of the
        // committed support. Replacements still span the whole suffix.
        let old_indices = if self.old_vertices == 0 {
            0
        } else {
            c.support_indices() as usize
        };
        let more = self.replacement;
        let dv = more.verts.len() - self.old_vertices;
        let di = more.indices.len() - old_indices;
        if m.verts.len() + dv > max_v || m.indices.len() + di > max_i {
            return false;
        }
        let start = end - old_indices;
        let first = self.first_vertex;
        let last = first + self.old_vertices;
        // Each subsequent mesh was appended with its own local vertices.
        // Keep source triangle order and relocate only the foundation ranges.
        for v in &mut m.indices[end..] {
            if *v >= last as u32 {
                *v += dv as u32
            }
        }
        m.verts.splice(first..last, more.verts);
        m.indices.splice(
            start..end,
            more.indices.into_iter().map(|v| v + first as u32),
        );
        c.fine[2] += (di as u32) << 8;
        let advance = |offset: &mut u32| {
            if *offset >= end as u32 {
                *offset += di as u32
            }
        };
        for next in &mut base.clusters[self.cluster + 1..] {
            advance(&mut next.coarse[0])
        }
        for group in groups {
            for node in &mut group.nodes {
                if node.geometry[0] == 0 {
                    advance(&mut node.geometry[1])
                }
            }
            for span in &mut group.support {
                advance(&mut span[0])
            }
        }
        true
    }
}

/// The visibility estimate may use only an unambiguous distributable
/// source pair. Omitted masks, aliases and private sources retain the
/// geometry-only pass. The normal package checks still apply.
pub(crate) fn leaf_surface<'a>(
    registry: &'a BTreeMap<String, world::Asset>,
    mesh: &world::Asset,
    slot: u8,
) -> Option<&'a world::Asset> {
    if !mesh.distribute {
        return None;
    }
    let mut sources = registry.values().filter(|asset| {
        asset.format == "surface" && asset.settings["slot"].as_u64() == Some(u64::from(slot))
    });
    let item = sources.next()?;
    (item.distribute && sources.next().is_none()).then_some(item)
}

#[derive(Default)]
struct Patch {
    triangles: Vec<usize>,
    bytes: usize,
    cells: Vec<u32>,
}
fn root(v: &mut [usize], mut i: usize) -> usize {
    while v[i] != i {
        v[i] = v[v[i]];
        i = v[i]
    }
    i
}
type Corner = ([u32; 3], [u16; 2], u8, u8);
fn corner(m: &Mesh, i: u32) -> Corner {
    let v = &m.verts[i as usize];
    (
        v.pos.map(|x| if x == 0. { 0 } else { x.to_bits() }),
        v.uv,
        v.finish[2],
        v.finish[3],
    )
}

fn signature(mesh: &Mesh, face: &[u32]) -> [Corner; 3] {
    let mut keys = [
        corner(mesh, face[0]),
        corner(mesh, face[1]),
        corner(mesh, face[2]),
    ];
    keys.sort_unstable();
    keys
}

/// Keep the complete UV-connected island. Atlas changes or seams at a
/// coincident position split islands. Never strip one half of a leaf.
fn patches(low: &Mesh, start: usize, m: &Mesh, mask: &[u8]) -> Vec<Patch> {
    let present = low.indices[start..]
        .chunks_exact(3)
        .filter(|f| mask.contains(&low.verts[f[0] as usize].finish[2]))
        .map(|f| signature(low, f))
        .collect::<BTreeSet<_>>();
    let mut edges = BTreeMap::new();
    let mut parents = (0..m.indices.len() / 3).collect::<Vec<_>>();
    let mut source = vec![];

    for (i, face) in m.indices.chunks_exact(3).enumerate() {
        let slot = m.verts[face[0] as usize].finish[2];
        if !mask.contains(&slot)
            || face[1..]
                .iter()
                .any(|&j| m.verts[j as usize].finish[2] != slot)
        {
            continue;
        }
        source.push(i);
        let verts = signature(m, face);
        for j in 0..3 {
            let mut edge = [verts[j], verts[(j + 1) % 3]];
            edge.sort_unstable();
            if let Some(k) = edges.insert(edge, i) {
                let a = root(&mut parents, k);
                let b = root(&mut parents, i);
                if a != b {
                    parents[a.max(b)] = a.min(b)
                }
            }
        }
    }

    let mut groups = BTreeMap::<usize, Patch>::new();
    for i in source {
        let p = groups.entry(root(&mut parents, i)).or_default();
        p.triangles.push(i);
    }
    let mut out = Vec::new();
    for mut p in groups.into_values() {
        if p.triangles.len() > 64
            || p.triangles
                .iter()
                .any(|&i| present.contains(&signature(m, &m.indices[i * 3..][..3])))
        {
            continue;
        }
        let vertices = p
            .triangles
            .iter()
            .flat_map(|&i| &m.indices[i * 3..][..3])
            .collect::<BTreeSet<_>>()
            .len();
        p.bytes = p.triangles.len() * 12 + vertices * VERTEX_BYTES;
        out.push(p);
    }
    out
}
struct View {
    center: Vec3,
    right: Vec3,
    up: Vec3,
    origin: usize,
}
impl View {
    fn project(&self, v: &Vertex) -> [f32; 2] {
        let diff = Vec3::from_array(v.pos) - self.center;
        [diff.dot(self.right), diff.dot(self.up)].map(|x| x + (SIDE - 1) as f32 * 0.5)
    }
    fn draw(&self, m: &Mesh, i: usize, left: &mut usize, hits: &mut Vec<u32>) -> Option<()> {
        let f = &m.indices[i * 3..][..3];
        let v = [f[0], f[1], f[2]].map(|n| self.project(&m.verts[n as usize]));
        let extent = |k: usize| {
            let [a, b, c] = v.map(|p| p[k]);
            let bound = |x: f32| x.clamp(0., SIDE as f32) as usize;
            bound(a.min(b).min(c).ceil())..bound(a.max(b).max(c).floor() + 1.)
        };
        let xs = extent(0);
        let ys = extent(1);
        *left = left.checked_sub(xs.len() * ys.len() + 1)?;
        let [a, b, c] = v;
        let cross = |a: [f32; 2], b: [f32; 2], p: [f32; 2]| {
            (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
        };

        let area = cross(a, b, c);
        if area.abs() < 1e-8 {
            return Some(());
        }
        let sign = area.signum();
        for y in ys {
            for x in xs.clone() {
                let p = [x as f32, y as f32];
                if cross(a, b, p) * sign >= 0.
                    && cross(b, c, p) * sign >= 0.
                    && cross(c, a, p) * sign >= 0.
                {
                    hits.push((self.origin + y * SIDE + x) as u32);
                }
            }
        }
        Some(())
    }
}
fn score(
    low: &Mesh,
    start: usize,
    hi: &Mesh,
    mask: &[u8],
    patches: &mut [Patch],
) -> Option<Vec<u16>> {
    let mut budget = WORK;
    let mut records = 4_000_000usize;
    let mut demand = vec![0; PIXELS * VIEWS];
    let [x, y, z, r] = hi.bounds();
    if r < 1e-4 || !r.is_finite() {
        return None;
    }
    let mut hits = Vec::new();
    let indices = &low.indices[start..];
    for k in 0..VIEWS {
        let t = (k as f32 + 0.5) / VIEWS as f32;
        // Opposing orthographic views have identical layer counts. Use
        // a hemisphere and include both grazing and near-vertical probes.
        let t = t * t;
        let (a, b) = (k as f32 * 2.3999632).sin_cos();
        let right = Vec3::new(a, 0., b);
        let up = Vec3::new(-b * t, (1. - t * t).sqrt(), a * t);
        let mul = (SIDE as f32 - 2.) * 0.5 / r;
        let origin = k * PIXELS;
        let view = View {
            center: Vec3::new(x, y, z),
            right: right * mul,
            up: up * mul,
            origin,
        };
        let mut lo_layers = [0u8; PIXELS];
        let mut hi_layers = [0u8; PIXELS];
        for (i, f) in indices.chunks_exact(3).enumerate() {
            if !mask.contains(&low.verts[f[0] as usize].finish[2]) {
                continue;
            }
            hits.clear();
            view.draw(low, start / 3 + i, &mut budget, &mut hits)?;
            for &q in &hits {
                let i = q as usize - origin;
                lo_layers[i] = lo_layers[i].saturating_add(1)
            }
        }

        for p in patches.iter_mut() {
            hits.clear();
            for &face in &p.triangles {
                view.draw(hi, face, &mut budget, &mut hits)?;
            }
            hits.sort_unstable();
            hits.dedup();
            for &q in &hits {
                let i = q as usize - origin;
                hi_layers[i] = hi_layers[i].saturating_add(1)
            }
            records = records.checked_sub(hits.len())?;
            p.cells.extend_from_slice(&hits);
        }
        for i in 0..PIXELS {
            let a = lo_layers[i] as u16;
            let b = hi_layers[i] as u16;
            // Favor missing layers, especially in the dense crown. A
            // covered cell can still contain many transparent fragments.
            let deep = b.saturating_sub(a).min(12);
            demand[origin + i] = ((b.min(6) + deep * 3) * 256) / (3 + a);
        }
    }
    Some(demand)
}

/// Greedy coverage per byte. Previous scores are upper bounds, so defer
/// refreshing most candidates until they reach the front of the queue.
fn select(
    patches: &[Patch],
    demand: &mut [u16],
    mut bytes: usize,
    mut count: usize,
) -> Vec<usize> {
    let weight = |p: &Patch, d: &[u16]| {
        p.cells
            .iter()
            .map(|&i| u64::from(d[i as usize]))
            .sum::<u64>()
            * 128
            / (p.bytes.max(64) as u64)
    };
    let mut heap = patches
        .iter()
        .enumerate()
        .map(|(i, p)| (weight(p, demand), Reverse(i)))
        .collect::<BinaryHeap<_>>();
    let mut selected = Vec::new();
    let mut work = WORK * 2;
    while let Some((prev, Reverse(i))) = heap.pop() {
        let p = &patches[i];
        if prev == 0 || work < p.cells.len() || bytes < 3 * VERTEX_BYTES + 12 || count == 0 {
            break;
        }
        if p.bytes > bytes || p.triangles.len() > count {
            continue;
        }
        work -= p.cells.len();
        let now = weight(p, demand);
        if now < prev && heap.peek().is_some_and(|&x| x > (now, Reverse(i))) {
            heap.push((now, Reverse(i)));
            continue;
        }
        if now == 0 {
            continue;
        }
        for &q in &p.cells {
            let v = &mut demand[q as usize];
            *v = (*v / 4) * 3
        }
        bytes -= p.bytes;
        count -= p.triangles.len();
        selected.extend(p.triangles.iter().copied())
    }

    selected.sort_unstable();
    selected
}

#[cfg(test)]
fn add(base: &mut Geometry, high: &Mesh, mask: &[u8], cap: usize) -> usize {
    extend(
        base, high, mask, cap, &mut None, &mut None, 0,
        &mut Vec::new(), &mut Vec::new(), &mut None,
        crate::scene::MAX_VERTICES, crate::scene::MAX_INDICES,
        |_| None,
    )
}

#[allow(clippy::too_many_arguments)]
fn extend(
    base: &mut Geometry,
    high: &Mesh,
    mask: &[u8],
    cap: usize,
    reserve: &mut Option<usize>,
    pending: &mut Option<Expansion>,
    near: usize,
    additions: &mut Vec<(usize, Mesh)>,
    canopies: &mut Vec<(usize, Mesh)>,
    shared: &mut Option<(usize, reuse::Shared)>,
    max_vertices: usize,
    max_indices: usize,
    read: impl FnOnce(u8) -> Option<(Vec<u8>, Branches)>,
) -> usize {
    let size_before = base.clusters.len();
    let Some(cluster) = base.clusters.last_mut() else {
        return 0;
    };
    let start = cluster.coarse[0] as usize;
    let size = cluster.coarse[1] as usize;
    if size == 0
        || start % 3 != 0
        || size % 3 != 0
        || high.indices.len() % 3 != 0
        || cluster.coarse[3] == 0
        || cluster.fine[2] & PARENT == 0
        || cluster.support_indices() != 0
        || start + size != base.mesh.indices.len()
        || high.indices.len() <= size
        || high.indices.len() > 3 * 65536
        || size > 3 * 32768
        || high.verts.len() > 196608
        || mask.is_empty()
        || mask.len() > 32
        || cap < 128
    {
        return 0;
    }
    if high.indices.iter().any(|&i| i as usize >= high.verts.len())
        || base.mesh.indices[start..]
            .iter()
            .any(|&i| i as usize >= base.mesh.verts.len())
    {
        return 0;
    }
    let mut patches = patches(&base.mesh, start, high, mask);
    if patches.is_empty() {
        return 0;
    }
    let Some(mut demand) = score(&base.mesh, start, high, mask, &mut patches) else {
        return 0;
    };
    let room = (high.indices.len() - size) / 3;
    let mut selected = select(&patches, &mut demand, cap, room);
    let fits = |m: &Mesh| {
        base.mesh.verts.len() + m.verts.len() <= max_vertices
            && base.mesh.indices.len() + m.indices.len() <= max_indices
    };
    let mut extra = extract(high, &selected);
    let bytes = cost(&extra);
    if bytes == 0 || bytes > cap || !fits(&extra) {
        return 0;
    }
    let mut further = Vec::new();
    // Spend the separate reserve once, after the existing support is fixed.
    // Missing opacity and exhausted work or packet budgets leave it intact.
    if reserve.is_some()
        && mask.len() == 1
        && interior::eligible(&base.mesh, start, high, mask[0], &patches)
    {
        let slot = mask[0] - 32;
        if let Some((data, branches)) = read(slot) {
            // Recover only bytes already charged in whole KiB units. Future
            // prototypes keep their original allocation. At most 1 KiB
            // carries into the high-angle pass.
            let slack = credit(reserve.take().unwrap_or(0), bytes);
            if let Some(layer) = interior::Alpha::read(&data, slot) {
                if let Some(interior::Supplement { more, higher, close, canopy, shared: compact }) = interior::supplement(
                    &base.mesh,
                    start,
                    high,
                    mask[0],
                    &layer,
                    &mut patches,
                    &selected,
                    slack,
                    near,
                    branches,
                ) {
                    selected.extend(more);
                    selected.sort_unstable();
                    let enriched = extract(high, &selected);
                    if cost(&enriched) <= bytes + interior::RESERVE && fits(&enriched) {
                        extra = enriched;
                        further = close;
                        if !canopy.is_empty() {
                            let packet = extract(high, &canopy);
                            if cost(&packet) <= branches.bytes
                                && canopy.len() + further.len() + selected.len() + higher.len() <= room
                            {
                                canopies.push((size_before - 1, packet));
                                *shared = compact.map(|v| (size_before - 1, v));
                            }
                        }
                        if !higher.is_empty() {
                            selected.extend(higher);
                            selected.sort_unstable();
                            let replacement = extract(high, &selected);
                            if cost(&replacement) <= bytes + interior::RESERVE + slack {
                                *pending = Some(Expansion {
                                    cluster: size_before - 1,
                                    first_vertex: base.mesh.verts.len(),
                                    old_vertices: extra.verts.len(),
                                    replacement,
                                });
                            }
                        }
                    }
                }
            }
        }
    } else if near > 0 {
        // Multiple leaf materials and geometry-only cards have no
        // common opacity estimate. Continue the existing visibility
        // survey from its residuals, excluding all committed islands.
        for patch in &mut patches {
            if patch.triangles.iter().any(|id| selected.binary_search(id).is_ok()) {
                patch.cells.clear();
            }
        }
        let faces = ((size / 3 + selected.len()) / 6).min(room - selected.len());
        further = select(&patches, &mut demand, near, faces);
    }
    if !further.is_empty() {
        further.sort_unstable();
        let addition = extract(high, &further);
        if cost(&addition) <= near && further.len() + selected.len() <= room {
            additions.push((size_before - 1, addition));
        }
    }
    cluster.fine[2] |= (extra.indices.len() as u32) << 8;
    base.mesh.join(&extra);
    bytes
}
fn cost(m: &Mesh) -> usize {
    m.verts.len() * VERTEX_BYTES + m.indices.len() * 4
}
fn extract(high: &Mesh, selected: &[usize]) -> Mesh {
    let mut remap = BTreeMap::new();
    let mut extra = Mesh::default();
    for &f in selected {
        for &i in &high.indices[3 * f..][..3] {
            let j = *remap.entry(i).or_insert_with(|| {
                let j = extra.verts.len() as u32;
                extra.verts.push(high.verts[i as usize]);
                j
            });
            extra.indices.push(j)
        }
    }
    extra
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::INSTANCE;

    fn card(m: &mut Mesh, x: f32, slot: u8) {
        let first = m.verts.len() as u32;
        for (u, v) in [(0u16, 0u16), (1, 0), (1, 1), (0, 1)] {
            m.verts.push(Vertex {
                pos: [x + f32::from(u), f32::from(v), x * 0.025],
                normal: [0, 0, 127, 0],
                color: [31, 103, 79, 255],
                finish: [19, 5, slot, 2],
                uv: [u * 65535, v * 65535],
                ..Default::default()
            });
        }
        m.indices.extend([0, 1, 2, 0, 2, 3].map(|i| first + i));
    }

    fn leaves() -> (Geometry, Mesh) {
        let mut low = Mesh::default();
        card(&mut low, 0., 41);
        let mut high = low.clone();
        card(&mut high, 1., 41);
        card(&mut high, 2., 41);
        card(&mut high, 3., 39);
        let mut page = Geometry::default();
        page.add(&low, 7, 2, INSTANCE | PARENT, 125);
        (page, high)
    }

    #[test]
    fn texture_lookup_requires_one_distributable_pair() {
        let mut mesh:world::Asset=serde_json::from_str(r#"{"source":"cards","format":"prototype","digest":"","license":"test","distribute":true}"#).unwrap();
        let surface:world::Asset=serde_json::from_str(r#"{"source":"image","format":"surface","digest":"","license":"test","distribute":true,"settings":{"slot":5}}"#).unwrap();
        let mut registry = BTreeMap::from([("sheet".into(), surface.clone())]);
        assert!(leaf_surface(&registry, &mesh, 5).is_some());
        assert!(leaf_surface(&registry, &mesh, 6).is_none());
        mesh.distribute = false;
        assert!(leaf_surface(&registry, &mesh, 5).is_none());
        mesh.distribute = true;
        registry.insert("alias".into(), surface);
        assert!(leaf_surface(&registry, &mesh, 5).is_none());
        registry.remove("alias");
        registry.get_mut("sheet").unwrap().distribute = false;
        assert!(leaf_surface(&registry, &mesh, 5).is_none());
    }

    #[test]
    fn dense_fallback_is_independent_of_asset_name_and_rejects_specialized_cards() {
        let mut low = Mesh::default();
        card(&mut low, 0., 38);
        let mut high = Mesh::default();
        for i in 1..=512 {
            card(&mut high, i as f32 * 0.25, 38)
        }
        let islands = patches(&low, 0, &high, &[38]);
        assert_eq!(islands.len(), 512);
        assert!(interior::eligible(&low, 0, &high, 38, &islands));
        assert!(!interior::eligible(&low, 0, &high, 38, &islands[1..]));
        let mut root = low.clone();
        root.verts[0].normal[3] = -28;
        assert!(interior::eligible(&root, 0, &high, 38, &islands));
        root.verts[0].normal[3] = 67;
        assert!(!interior::eligible(&root, 0, &high, 38, &islands));
        for i in 1..=128 {
            card(&mut low, -(i as f32), 38)
        }
        assert!(!interior::eligible(&low, 0, &high, 38, &islands));
    }

    #[test]
    fn tiny_canopies_do_not_read_texture_data() {
        let (mut base, high) = leaves();
        let mut budget = Budget::default();
        budget.protect_with(&mut base, &high, &[41], |_| {
            panic!("unexpected source read")
        });
        assert_eq!(base.clusters[0].support_indices(), 12);
        // Two complete cards use 304 bytes. Only the unspent part
        // of their charged allocation may be reused later.
        assert_eq!(budget.reserve, Some(1024 - 304));
        let (mut second, other) = leaves();
        budget.protect(&mut second, &other, &[41]);
        assert_eq!(budget.reserve, Some(1024));
        assert_eq!(budget.bytes, 50 * 1024);
    }

    #[test]
    fn spare_pass_is_discarded_intact_on_capacity_and_relocates_only_later_base_ranges() {
        use crate::refinement::{Group, Node};
        for room in [(15, 24), (16, 23), (16, 24)] {
            let (mut base, high) = leaves();
            // Original low card, one support card and another mesh.
            assert_eq!(add(&mut base, &high, &[41], 152), 152);
            let mut other = Mesh::default();
            card(&mut other, 8., 47);
            base.add(&other, 10, 8, INSTANCE | PARENT, 200);
            let mut g = Group::default();
            g.support = vec![[6, 6], [12, 6]];
            for geometry in [[0, 6, 6], [0, 12, 6], [8, 12, 6]] {
                g.nodes.push(Node {
                    geometry,
                    ..Default::default()
                });
            }
            let old = base.encode(0, "coarse", 0).1;
            let op = Expansion {
                cluster: 0,
                first_vertex: 4,
                old_vertices: 4,
                replacement: extract(&high, &[2, 3, 4, 5]),
            };
            op.commit(&mut base, std::slice::from_mut(&mut g), room.0, room.1);
            let accepted = room == (16, 24);
            let offset = if accepted { 18 } else { 12 };
            assert_eq!(g.support, [[6, 6], [offset, 6]]);
            assert_eq!(g.nodes[0].geometry, [0, 6, 6]);
            assert_eq!(g.nodes[1].geometry, [0, offset, 6]);
            assert_eq!(g.nodes[2].geometry, [8, 12, 6]);
            assert_eq!(base.clusters[1].coarse[0], offset);
            for (i, &v) in base.mesh.indices[offset as usize..].iter().enumerate() {
                assert_eq!(
                    base.mesh.verts[v as usize].pos,
                    other.verts[other.indices[i] as usize].pos
                )
            }
            let (page, packet) = base.encode(0, "coarse", 0);
            assert_eq!(packet == old, !accepted);
            Geometry::decode(&page, &packet).unwrap();
        }
    }

    #[test]
    fn optional_cards_are_deferred_and_charged_only_to_spare_bytes() {
        let mut low = Mesh::default();
        card(&mut low, 0., 41);
        let mut high = low.clone();
        for i in 1..=21 {
            card(&mut high, i as f32, 41);
        }
        let mut control = Vec::new();
        for (request, spare, max_v, commit) in [
            (0, 4096, 512, false),
            (4096, 151, 512, false),
            (4096, 152, 32, false),
            (4096, 152, 36, true),
        ] {
            let mut page = Geometry::default();
            let mut budget = Budget { bytes: 1024, ..Budget::default() };
            page.add(&low, 7, 2, INSTANCE | PARENT, 125);
            budget.protect_near(&mut page, &high, &[41], request, |_| None);
            // Six cards fit in the regular allocation. At most one more
            // fits the one-sixth bound on total waiting triangles.
            assert_eq!(page.clusters[0].support_indices(), 36);
            assert_eq!(budget.bytes, 0);
            assert_eq!(budget.additions.len(), usize::from(request > 0));
            page.add(&low, 8, 2, INSTANCE, 0);
            let before = page.encode(0, "foundation", 0).1;
            if control.is_empty() { control = before.clone() }
            assert_eq!(before, control);
            budget.finish(&mut page, &mut [], max_v, spare);
            let (manifest, bytes) = page.encode(0, "foundation", 0);
            assert_eq!(bytes == control, !commit);
            assert_eq!(bytes.len() - control.len(), if commit { 152 } else { 0 });
            let restored = Geometry::decode(&manifest, &bytes).unwrap();
            let first = restored.clusters[0];
            assert_eq!(first.support_indices(), if commit { 42 } else { 36 });
            assert_eq!(restored.clusters[1].coarse[0], first.fallback_indices());
            let mut keys = BTreeSet::new();
            for ids in restored.mesh.indices[..first.fallback_indices() as usize].chunks_exact(3) {
                assert!(keys.insert(signature(&restored.mesh, ids)));
            }
        }
    }

    #[test]
    fn late_card_request_can_fill_only_the_remaining_shared_bytes() {
        let mut low = Mesh::default();
        card(&mut low, 0., 41);
        let mut high = low.clone();
        for i in 1..=60 {
            card(&mut high, i as f32, 41);
        }
        for (prior, expected) in [(0, 2), (214, 1), (215, 0)] {
            let mut taken = Mesh::default();
            for i in 0..prior {
                card(&mut taken, i as f32, 41);
            }
            let mut page = Geometry::default();
            let mut budget = Budget { bytes: 2048, ..Budget::default() };
            budget.additions.push((0, taken));
            page.add(&low, 7, 2, INSTANCE | PARENT, 125);
            budget.protect_near(&mut page, &high, &[41], 32768, |_| None);
            let staged: usize = budget.additions.iter().map(|(_, m)| cost(m)).sum();
            assert!(staged <= 32768);
            assert_eq!(staged, (prior + expected) * 152);
        }
    }

    #[test]
    fn rounding_recovery_cannot_spend_future_allocations() {
        let total = 52 * 1024 + interior::RESERVE;
        for prior in [0usize, 120, 32 * 1024 - 88, 32 * 1024] {
            let charged = prior.next_multiple_of(1024);
            let remaining = 52 * 1024 - charged;
            for spent in [152usize, 4096, remaining - 112, remaining] {
                let future = remaining - spent.next_multiple_of(1024);
                let recovered = credit(charged - prior, spent);
                let primary = interior::RESERVE / 152 * 152;
                let available = (interior::RESERVE - primary + recovered).min(1024);
                let bonus = available / 152 * 152;
                let committed = prior + spent + primary + bonus + future;
                assert!(committed <= total);
                if prior == 32680 && spent == 20368 {
                    assert_eq!(bonus, 304);
                    assert_eq!(total - committed, 8);
                }
            }
        }
    }

    #[test]
    fn support_copies_complete_source_islands_and_preserves_ranges() {
        let (mut base, high) = leaves();
        let mut budget = Budget::default();
        let original = base.clusters[0];
        budget.protect(&mut base, &high, &[41]);
        let c = base.clusters[0];
        assert_eq!(c.coarse, original.coarse);
        assert_eq!(c.fine[3], original.fine[3]);
        assert_eq!(c.support_indices(), 12);
        assert_eq!(c.fallback_indices(), 18);
        assert_eq!(base.mesh.indices, &high.indices[..18]);
        assert_eq!(
            bytemuck::cast_slice::<_, u8>(&base.mesh.verts),
            bytemuck::cast_slice::<_, u8>(&high.verts[..12])
        );
        let (page, bytes) = base.encode(0, "foundation", 0);
        Geometry::decode(&page, &bytes).unwrap();
        // Repeated calls cannot duplicate support or charge additional bytes.
        let left = budget.bytes;
        budget.protect(&mut base, &high, &[41]);
        assert_eq!(budget.bytes, left);
        assert_eq!(base.encode(0, "foundation", 0).1, bytes);
    }

    #[test]
    fn skip_whole_patch_when_space_is_tight_or_geometry_is_unavailable() {
        let raw = 4 * VERTEX_BYTES + 6 * 4;
        for _ in 0..2 {
            let (mut base, mut high) = leaves();
            assert_eq!(add(&mut base, &high, &[41], raw - 1), 0);
            assert_eq!(add(&mut base, &high, &[42], raw), 0);
            let mut budget = Budget {
                bytes: 0,
                candidates: 1,
                reserve: None,
                ..Budget::default()
            };
            budget.protect(&mut base, &high, &[41]);
            assert_eq!(base.clusters[0].support_indices(), 0);
            let mut broken = high.clone();
            broken.indices[0] = u32::MAX;
            assert_eq!(add(&mut base, &broken, &[41], raw), 0);
            // Separate vertex indices on the diagonal are one island.
            let vertex = high.verts[4];
            high.verts.push(vertex);
            high.indices[9] = high.verts.len() as u32 - 1;
            let islands = patches(&base.mesh, 0, &high, &[41]);
            assert_eq!(islands.len(), 2);
            assert_eq!(islands[0].triangles.len(), 2);
            assert_eq!(add(&mut base, &high, &[41], raw), raw);
            assert_eq!(base.clusters[0].support_indices(), 6);
            assert_eq!(base.mesh.verts[4].pos, high.verts[8].pos);
        }
    }
}
