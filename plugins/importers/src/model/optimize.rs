//! Static-mesh cooker optimizations: lossless exact-attribute vertex welding,
//! GPU vertex-cache/overdraw/fetch reordering, and adaptive spatial chunking
//! with shared chunk-ordered vertices for large conventional static models.
use super::RawPiece;
use anyhow::Result;
use art::{Mat4, Vec3, visual::ModelVertex};
use std::collections::HashMap;

/// Minimum fitted world-metre span before a merged static piece is split.
pub(super) const CHUNK_MIN_EXTENT: f32 = 32.0;
/// Minimum triangle count before a large-extent static piece is split.
pub(super) const CHUNK_MIN_TRIANGLES: usize = 4_096;
/// Target maximum world-metre span for a conventional static spatial chunk.
const CHUNK_TARGET_EXTENT: f32 = 32.0;
/// Finer spatial target for very dense chunks so one village block does not
/// dominate a single draw call.
const CHUNK_DENSE_EXTENT: f32 = 20.0;
const CHUNK_DENSE_TRIANGLES: usize = 16_384;
/// Minimum triangles required to subdivide a chunk past `CHUNK_TARGET_EXTENT`.
const CHUNK_MIN_SPLIT_TRIANGLES: usize = 1_536;
/// Sparser chunks wider than this still subdivide down to `CHUNK_WIDE_MIN_TRIANGLES`
/// so sparse outer geometry does not keep 100 m+ bounding boxes without
/// exploding shadow draw calls into tiny fragments.
const CHUNK_WIDE_EXTENT: f32 = 48.0;
const CHUNK_WIDE_MIN_TRIANGLES: usize = 1_024;
/// Hard caps on generated spatial chunks per material batch and per model.
pub(super) const MAX_CHUNKS_PER_BATCH: usize = 512;
pub(super) const MAX_MODEL_CHUNKS: usize = 4096;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct VertexKey {
    pos: [u32; 3],
    normal: [i8; 4],
    color: [u8; 4],
    joints: [u16; 4],
    uv: [u32; 2],
    weights: [u8; 4],
    tangent: [i8; 4],
}

#[inline]
fn canonical_f32(x: f32) -> f32 {
    if x == 0. { 0. } else { x }
}

#[inline]
fn canonical_vertex(mut v: ModelVertex) -> (ModelVertex, VertexKey) {
    v.pos = v.pos.map(canonical_f32);
    v.uv = v.uv.map(canonical_f32);
    let key = VertexKey {
        pos: v.pos.map(f32::to_bits),
        normal: v.normal,
        color: v.color,
        joints: v.joints,
        uv: v.uv.map(f32::to_bits),
        weights: v.weights,
        tangent: v.tangent,
    };
    (v, key)
}

/// Lossless exact-attribute vertex deduplication for morph-free pieces.
/// Merges only vertices whose full 44-byte packed `ModelVertex` (treating
/// `-0.0` and `+0.0` as equal in `pos` and `uv`) matches bit-for-bit, so hard
/// normals, UV seams, vertex colors, spare bytes, and tangents are preserved
/// exactly. Deterministic: vertex assignment follows `piece.indices` order.
/// Returns the number of eliminated vertices.
pub(super) fn weld(piece: &mut RawPiece) -> usize {
    if !piece.targets.is_empty() || piece.indices.is_empty() || piece.vertices.is_empty() {
        return 0;
    }
    let before = piece.vertices.len();
    let mut table = HashMap::<VertexKey, u32>::with_capacity(before);
    let mut remap = vec![u32::MAX; before];
    let mut compact = Vec::with_capacity(before);
    for &idx in &piece.indices {
        let old = idx as usize;
        if remap[old] != u32::MAX {
            continue;
        }
        let (v, key) = canonical_vertex(piece.vertices[old]);
        let next = *table.entry(key).or_insert_with(|| {
            let id = compact.len() as u32;
            compact.push(v);
            id
        });
        remap[old] = next;
    }
    if compact.len() == before {
        return 0;
    }
    for idx in &mut piece.indices {
        *idx = remap[*idx as usize];
    }
    piece.vertices = compact;
    before - piece.vertices.len()
}

/// Reorder triangles for post-transform vertex cache and reduced overdraw, then
/// reorder vertices in fetch order. Only operates on morph-free pieces.
pub(super) fn reorder(piece: &mut RawPiece) -> Result<()> {
    if !piece.targets.is_empty() || piece.indices.is_empty() || piece.vertices.is_empty() {
        return Ok(());
    }
    let mut indices = meshopt::optimize_vertex_cache(&piece.indices, piece.vertices.len());
    let adapter = meshopt::VertexDataAdapter::new(
        bytemuck::cast_slice(&piece.vertices),
        std::mem::size_of::<ModelVertex>(),
        0,
    )?;
    meshopt::optimize_overdraw_in_place(&mut indices, &adapter, 1.05);
    piece.vertices = meshopt::optimize_vertex_fetch(&mut indices, &piece.vertices);
    piece.indices = indices;
    Ok(())
}

/// Fitted world-metre bounding box span of a piece's referenced triangles.
pub(super) fn fitted_span(piece: &RawPiece, matrix: Mat4) -> f32 {
    if piece.indices.is_empty() {
        return 0.;
    }
    let mut lo = Vec3::splat(f32::MAX);
    let mut hi = Vec3::splat(-f32::MAX);
    let mut seen = vec![false; piece.vertices.len()];
    for &idx in &piece.indices {
        let i = idx as usize;
        if seen[i] {
            continue;
        }
        seen[i] = true;
        let p = matrix.transform_point3(Vec3::from_array(piece.vertices[i].pos));
        lo = lo.min(p);
        hi = hi.max(p);
    }
    if lo.x > hi.x {
        0.
    } else {
        (hi - lo).max_element()
    }
}

struct Tri {
    v: [u32; 3],
    lo: Vec3,
    hi: Vec3,
    center: Vec3,
    ordinal: usize,
}

struct Bucket {
    tris: Vec<usize>,
    lo: Vec3,
    hi: Vec3,
    clo: Vec3,
    chi: Vec3,
    frozen: bool,
}

impl Bucket {
    fn from_tris(all: &[Tri], tris: Vec<usize>) -> Self {
        let mut lo = Vec3::splat(f32::MAX);
        let mut hi = Vec3::splat(-f32::MAX);
        let mut clo = Vec3::splat(f32::MAX);
        let mut chi = Vec3::splat(-f32::MAX);
        for &i in &tris {
            let t = &all[i];
            lo = lo.min(t.lo);
            hi = hi.max(t.hi);
            clo = clo.min(t.center);
            chi = chi.max(t.center);
        }
        Self {
            tris,
            lo,
            hi,
            clo,
            chi,
            frozen: false,
        }
    }

    #[inline]
    fn span(&self) -> f32 {
        (self.hi - self.lo).max_element()
    }
}

/// Partition a large merged static piece into spatially tight, deterministic
/// chunks measured in fitted world metres (`matrix`). Returns `None` when the
/// piece is below the extent or triangle thresholds or cannot be split cleanly.
pub(super) fn plan_chunks(
    piece: &RawPiece,
    matrix: Mat4,
    max_chunks: usize,
) -> Option<Vec<Vec<u32>>> {
    let tri_count = piece.indices.len() / 3;
    if max_chunks <= 1 || tri_count < CHUNK_MIN_TRIANGLES {
        return None;
    }
    let world_pos: Vec<Vec3> = piece
        .vertices
        .iter()
        .map(|v| matrix.transform_point3(Vec3::from_array(v.pos)))
        .collect();
    let mut tris = Vec::with_capacity(tri_count);
    for (ordinal, f) in piece.indices.chunks_exact(3).enumerate() {
        let a = world_pos[f[0] as usize];
        let b = world_pos[f[1] as usize];
        let c = world_pos[f[2] as usize];
        tris.push(Tri {
            v: [f[0], f[1], f[2]],
            lo: a.min(b).min(c),
            hi: a.max(b).max(c),
            center: (a + b + c) * (1. / 3.),
            ordinal,
        });
    }
    let root = Bucket::from_tris(&tris, (0..tri_count).collect());
    if root.span() <= CHUNK_MIN_EXTENT {
        return None;
    }
    let mut buckets = vec![root];
    while buckets.len() < max_chunks {
        let mut best: Option<(usize, f32, usize, f32)> = None;
        for (i, b) in buckets.iter().enumerate() {
            if b.frozen {
                continue;
            }
            let n = b.tris.len();
            if n < 2 {
                continue;
            }
            let bspan = b.span();
            let wants = (bspan > CHUNK_WIDE_EXTENT && n >= CHUNK_WIDE_MIN_TRIANGLES)
                || (bspan > CHUNK_TARGET_EXTENT && n >= CHUNK_MIN_SPLIT_TRIANGLES)
                || (n > CHUNK_DENSE_TRIANGLES && bspan > CHUNK_DENSE_EXTENT);
            if !wants {
                continue;
            }
            let cext = b.chi - b.clo;
            let axis = if cext.x >= cext.y && cext.x >= cext.z {
                0
            } else if cext.y >= cext.z {
                1
            } else {
                2
            };
            if cext[axis] <= 1e-4 {
                continue;
            }
            let score = bspan * (n as f32).sqrt();
            if best.is_none_or(|(_, top, _, _)| score > top) {
                let mid = 0.5 * (b.clo[axis] + b.chi[axis]);
                best = Some((i, score, axis, mid));
            }
        }
        let Some((idx, _, axis, mid)) = best else {
            break;
        };
        let parent_span = buckets[idx].span();
        let mut left = Vec::with_capacity(buckets[idx].tris.len() / 2);
        let mut right = Vec::with_capacity(buckets[idx].tris.len() / 2);
        for &t in &buckets[idx].tris {
            if tris[t].center[axis] < mid {
                left.push(t);
            } else {
                right.push(t);
            }
        }
        if left.is_empty() || right.is_empty() {
            buckets[idx].frozen = true;
            continue;
        }
        let lb = Bucket::from_tris(&tris, left);
        let rb = Bucket::from_tris(&tris, right);
        // Reject splits that peel off a tiny sliver without meaningfully
        // tightening the dominant child's bounding box.
        if lb.tris.len().min(rb.tris.len()) < 128
            && lb.span().max(rb.span()) >= 0.85 * parent_span
        {
            buckets[idx].frozen = true;
            continue;
        }
        buckets[idx] = lb;
        buckets.push(rb);
    }
    if buckets.len() <= 1 {
        return None;
    }
    // Sort chunks deterministically by quantized world-space centre.
    let sort_key = |b: &Bucket| {
        let mid = (b.lo + b.hi) * 0.5;
        let q = |x: f32| (x as f64 * 1000.0).round() as i64;
        let first = b.tris.iter().map(|&t| tris[t].ordinal).min().unwrap_or(0);
        (q(mid.x), q(mid.y), q(mid.z), first)
    };
    buckets.sort_by_key(sort_key);
    let chunks = buckets
        .into_iter()
        .map(|b| {
            let mut ids = Vec::with_capacity(b.tris.len() * 3);
            for t in b.tris {
                ids.extend_from_slice(&tris[t].v);
            }
            ids
        })
        .collect();
    Some(chunks)
}

/// A seam can have opposing faces *and* one unmatched edge. The normal
/// border classifier only sees the opposing pair. Pin every copy of the
/// endpoints of the remaining directed edges, including at paint splits.
pub(super) fn boundary_locks(vertices: &[ModelVertex], indices: &[u32]) -> Vec<bool> {
    let mut first = HashMap::with_capacity(vertices.len());
    let roots: Vec<_> = vertices.iter().enumerate().map(|(i, v)| {
        let key = v.pos.map(|x| (x + 0.).to_bits());
        *first.entry(key).or_insert(i)
    }).collect();
    let mut balance = HashMap::with_capacity(indices.len() / 2);
    for tri in indices.chunks_exact(3) {
        let [a, b, c] = [tri[0], tri[1], tri[2]].map(|i| roots[i as usize]);
        for (u, v) in [(a, b), (b, c), (c, a)] {
            if u != v {
                *balance.entry((u.min(v), u.max(v))).or_insert(0) += if u < v { 1 } else { -1 };
            }
        }
    }
    let mut locked = vec![false; vertices.len()];
    for ((a, b), count) in balance {
        if count != 0 {
            locked[a] = true;
            locked[b] = true;
        }
    }
    for (i, root) in roots.into_iter().enumerate() {
        locked[i] = locked[root];
    }
    locked
}

/// Lock relief shared across spatial partitions. On a flat sheet a
/// straight cut can lose redundant vertices without exposing its neighbor.
/// Reuse the extraction table and leave it empty for the first chunk.
pub(super) fn shared_relief(
    vertices: &[ModelVertex],
    chunks: &[Vec<u32>],
    scratch: &mut [u32],
) -> bool {
    let mut shared = false;
    let mut varying = [false; 3];
    'scan: for (chunk, ids) in chunks.iter().enumerate() {
        for &id in ids {
            let i = id as usize;
            let owner = scratch[i];
            shared |= owner != u32::MAX && owner != chunk as u32;
            scratch[i] = chunk as u32;
            for (axis, differs) in varying.iter_mut().enumerate() {
                *differs |= vertices[i].pos[axis] != vertices[0].pos[axis];
            }
            if shared && varying == [true; 3] {
                break 'scan;
            }
        }
    }
    scratch.fill(u32::MAX);
    shared && varying == [true; 3]
}

/// Optimize each chunk's triangle order for vertex cache & overdraw, then pack
/// all chunks into one shared vertex buffer in chunk-ordered fetch layout.
/// Vertices shared across chunk boundaries are stored once (zero duplication).
pub(super) fn pack_shared_chunks(
    vertices: &[ModelVertex],
    chunks: Vec<Vec<u32>>,
) -> Result<(Vec<ModelVertex>, Vec<Vec<u32>>)> {
    let mut scratch = vec![u32::MAX; vertices.len()];
    let mut optimized = Vec::with_capacity(chunks.len());
    for ids in chunks {
        let mut local_verts = Vec::new();
        let mut global_of = Vec::new();
        let mut local_ids = Vec::with_capacity(ids.len());
        for &g in &ids {
            let slot = &mut scratch[g as usize];
            if *slot == u32::MAX {
                *slot = local_verts.len() as u32;
                local_verts.push(vertices[g as usize]);
                global_of.push(g);
            }
            local_ids.push(*slot);
        }
        for &g in &ids {
            scratch[g as usize] = u32::MAX;
        }
        let mut opt = meshopt::optimize_vertex_cache(&local_ids, local_verts.len());
        let adapter = meshopt::VertexDataAdapter::new(
            bytemuck::cast_slice(&local_verts),
            std::mem::size_of::<ModelVertex>(),
            0,
        )?;
        meshopt::optimize_overdraw_in_place(&mut opt, &adapter, 1.05);
        for v in &mut opt {
            *v = global_of[*v as usize];
        }
        optimized.push(opt);
    }
    let mut packed = Vec::with_capacity(vertices.len());
    let mut remap = vec![u32::MAX; vertices.len()];
    for ids in &mut optimized {
        for idx in ids.iter_mut() {
            let slot = &mut remap[*idx as usize];
            if *slot == u32::MAX {
                *slot = packed.len() as u32;
                packed.push(vertices[*idx as usize]);
            }
            *idx = *slot;
        }
    }
    Ok((packed, optimized))
}

/// Extract a standalone `RawPiece` containing only the vertices referenced by
/// one chunk so coarse simplification operates strictly inside that chunk.
pub(super) fn extract_chunk_piece(
    vertices: &[ModelVertex],
    chunk_indices: &[u32],
    template: &RawPiece,
    scratch: &mut [u32],
) -> RawPiece {
    let mut local_verts = Vec::new();
    let mut local_indices = Vec::with_capacity(chunk_indices.len());
    for &g in chunk_indices {
        let slot = &mut scratch[g as usize];
        if *slot == u32::MAX {
            *slot = local_verts.len() as u32;
            local_verts.push(vertices[g as usize]);
        }
        local_indices.push(*slot);
    }
    for &g in chunk_indices {
        scratch[g as usize] = u32::MAX;
    }
    RawPiece {
        vertices: local_verts,
        targets: Vec::new(),
        indices: local_indices,
        node: template.node,
        skin: template.skin,
        material: template.material.clone(),
        material_name: template.material_name.clone(),
        tress: template.tress,
    }
}

/// Distribute a model-wide chunk cap across eligible material batches
/// proportionally to their triangle counts, respecting `per_batch_cap`.
pub(super) fn distribute_chunk_caps(
    weights: &[usize],
    total_cap: usize,
    per_batch_cap: usize,
) -> Vec<usize> {
    let k = weights.len();
    if k == 0 || per_batch_cap <= 1 || total_cap <= k {
        return vec![1; k];
    }
    if k.saturating_mul(per_batch_cap) <= total_cap {
        return vec![per_batch_cap; k];
    }
    let mut caps = vec![1usize; k];
    let mut remaining = total_cap - k;
    let mut active: Vec<usize> = (0..k).collect();
    while remaining > 0 && !active.is_empty() {
        let sum: usize = active.iter().map(|&i| weights[i].max(1)).sum();
        let mut progress = false;
        let mut remainders = Vec::with_capacity(active.len());
        let before = remaining;
        for &i in &active {
            let w = weights[i].max(1);
            let exact = before as f64 * w as f64 / sum as f64;
            let room = per_batch_cap - caps[i];
            let add = (exact.floor() as usize).min(room).min(remaining);
            caps[i] += add;
            remaining -= add;
            if add > 0 {
                progress = true;
            }
            if caps[i] < per_batch_cap {
                remainders.push((exact - add as f64, i));
            }
        }
        if remaining > 0 && !remainders.is_empty() {
            remainders.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
            for (_, i) in remainders {
                if remaining == 0 {
                    break;
                }
                if caps[i] < per_batch_cap {
                    caps[i] += 1;
                    remaining -= 1;
                    progress = true;
                }
            }
        }
        active.retain(|&i| caps[i] < per_batch_cap);
        if !progress {
            break;
        }
    }
    caps
}

/// Proportionally distribute a batch's coarse triangle budget across its
/// spatial chunks, guaranteeing at least one triangle per chunk and never
/// exceeding a chunk's fine triangle count.
pub(super) fn allocate_coarse_budgets(chunk_tris: &[usize], total_budget: usize) -> Vec<usize> {
    let k = chunk_tris.len();
    if k == 0 {
        return Vec::new();
    }
    let total_tris: usize = chunk_tris.iter().sum();
    let non_empty = chunk_tris.iter().filter(|&&t| t > 0).count();
    if total_tris == 0 || total_budget <= non_empty {
        return chunk_tris.iter().map(|&t| t.min(1)).collect();
    }
    let target = total_budget.min(total_tris);
    let mut alloc = Vec::with_capacity(k);
    let mut remainders = Vec::with_capacity(k);
    let mut used = 0usize;
    for (i, &t) in chunk_tris.iter().enumerate() {
        if t == 0 {
            alloc.push(0);
            continue;
        }
        let exact = target as f64 * t as f64 / total_tris as f64;
        let base = (exact.floor() as usize).clamp(1, t);
        alloc.push(base);
        used += base;
        remainders.push((exact - base as f64, i));
    }
    if used < target {
        remainders.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let mut left = target - used;
        for (_, i) in remainders {
            if left == 0 {
                break;
            }
            if alloc[i] < chunk_tris[i] {
                alloc[i] += 1;
                left -= 1;
            }
        }
    } else if used > target {
        // Trim excess from chunks above 1 triangle with smallest remainders.
        remainders.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| b.1.cmp(&a.1)));
        let mut extra = used - target;
        for (_, i) in remainders {
            if extra == 0 {
                break;
            }
            if alloc[i] > 1 {
                let take = extra.min(alloc[i] - 1);
                alloc[i] -= take;
                extra -= take;
            }
        }
    }
    alloc
}

#[cfg(test)]
mod tests {
    use super::*;
    use art::Vec2;

    #[test]
    fn boundary_locks_balance_overlaps_and_duplicate_seam_vertices() {
        let vertices = [Vec3::ZERO, Vec3::X, Vec3::Z, Vec3::new(-0., 0., 0.), Vec3::Y]
            .map(|p| ModelVertex::new(p, Vec3::Y, Vec2::ZERO));
        // A two-sided face is balanced even with a split vertex at the origin.
        let ids = [0, 1, 2, 3, 2, 1, 3, 1, 2];
        assert_eq!(boundary_locks(&vertices, &ids[..6]), [false; 5]);
        // A third face leaves a directed rim despite each edge having a mate.
        assert_eq!(boundary_locks(&vertices, &ids), [true, true, true, true, false]);
    }

    fn grid_piece(nx: usize, nz: usize, size_x: f32, size_z: f32, unindexed: bool) -> RawPiece {
        let mut piece = RawPiece::default();
        if unindexed {
            for z in 0..nz {
                for x in 0..nx {
                    let p = |ix: usize, iz: usize| {
                        let u = ix as f32 / nx as f32;
                        let v = iz as f32 / nz as f32;
                        ModelVertex::new(
                            Vec3::new(u * size_x, 0., v * size_z),
                            Vec3::Y,
                            Vec2::new(u, v),
                        )
                    };
                    let corners = [p(x, z), p(x + 1, z), p(x, z + 1), p(x + 1, z + 1)];
                    for tri in [[0, 2, 1], [1, 2, 3]] {
                        for k in tri {
                            piece.indices.push(piece.vertices.len() as u32);
                            piece.vertices.push(corners[k]);
                        }
                    }
                }
            }
        } else {
            for z in 0..=nz {
                for x in 0..=nx {
                    let u = x as f32 / nx as f32;
                    let v = z as f32 / nz as f32;
                    piece.vertices.push(ModelVertex::new(
                        Vec3::new(u * size_x, 0., v * size_z),
                        Vec3::Y,
                        Vec2::new(u, v),
                    ));
                }
            }
            let row = (nx + 1) as u32;
            for z in 0..nz as u32 {
                for x in 0..nx as u32 {
                    let a = z * row + x;
                    piece
                        .indices
                        .extend([a, a + row, a + 1, a + 1, a + row, a + row + 1]);
                }
            }
        }
        piece
    }

    #[test]
    fn lossless_weld_merges_exact_duplicates_and_preserves_every_seam() {
        let mut soup = grid_piece(8, 8, 8., 8., true);
        assert_eq!(soup.vertices.len(), 8 * 8 * 6);
        let removed = weld(&mut soup);
        assert_eq!(soup.vertices.len(), 9 * 9);
        assert_eq!(removed, 8 * 8 * 6 - 81);
        // Hard normal seam, UV seam, colour seam, and tangent seam must never weld.
        let mut seams = RawPiece::default();
        let base = ModelVertex::new(Vec3::ZERO, Vec3::Y, Vec2::ZERO);
        let mut hard_n = base;
        hard_n.normal = [127, 0, 0, 0];
        let mut uv_seam = base;
        uv_seam.uv = [0.5, 0.];
        let mut color_seam = base;
        color_seam.color = [10, 20, 30, 255];
        let mut tangent_seam = base;
        tangent_seam.tangent = [127, 0, 0, 127];
        let mut neg_zero = base;
        neg_zero.pos = [-0.0, 0.0, -0.0];
        neg_zero.uv = [-0.0, -0.0];
        seams.vertices = vec![base, hard_n, uv_seam, color_seam, tangent_seam, neg_zero];
        seams.indices = vec![0, 1, 2, 3, 4, 5];
        let removed = weld(&mut seams);
        assert_eq!(removed, 1, "only the -0.0 duplicate of base should weld");
        assert_eq!(seams.vertices.len(), 5);
        assert_eq!(seams.indices[0], seams.indices[5]);
    }

    #[test]
    fn spatial_chunking_splits_large_static_mesh_with_zero_boundary_vertex_duplication() {
        // 80 x 80 grid = 12,800 triangles across 120 m x 120 m.
        let mut piece = grid_piece(80, 80, 120., 120., true);
        weld(&mut piece);
        assert_eq!(piece.vertices.len(), 81 * 81);
        let chunks = plan_chunks(&piece, Mat4::IDENTITY, MAX_CHUNKS_PER_BATCH)
            .expect("120 m x 12,800 tri mesh must chunk");
        assert!(chunks.len() >= 8 && chunks.len() <= MAX_CHUNKS_PER_BATCH);
        // Determinism: identical call returns identical chunks.
        assert_eq!(
            chunks,
            plan_chunks(&piece, Mat4::IDENTITY, MAX_CHUNKS_PER_BATCH).unwrap()
        );
        // Every original triangle is preserved exactly once.
        let total_indices: usize = chunks.iter().map(Vec::len).sum();
        assert_eq!(total_indices, piece.indices.len());
        let (packed, shared_chunks) = pack_shared_chunks(&piece.vertices, chunks).unwrap();
        // Zero boundary vertex duplication!
        assert_eq!(packed.len(), piece.vertices.len());
        // Every chunk's AABB span is tight (<= ~32 m, well below 120 m).
        for ids in &shared_chunks {
            let mut lo = Vec3::splat(f32::MAX);
            let mut hi = Vec3::splat(-f32::MAX);
            for &i in ids {
                let p = Vec3::from_array(packed[i as usize].pos);
                lo = lo.min(p);
                hi = hi.max(p);
            }
            let span = (hi - lo).max_element();
            assert!(span <= 32.0, "chunk span {span} m exceeded target");
        }
        // Small extent or low triangle count stays unchunked.
        let small = grid_piece(80, 80, 16., 16., false);
        assert!(plan_chunks(&small, Mat4::IDENTITY, MAX_CHUNKS_PER_BATCH).is_none());
        let sparse = grid_piece(20, 20, 120., 120., false); // 800 tris < 4096
        assert!(plan_chunks(&sparse, Mat4::IDENTITY, MAX_CHUNKS_PER_BATCH).is_none());
    }

    #[test]
    fn coarse_budget_allocation_is_exact_and_nonempty() {
        let alloc = allocate_coarse_budgets(&[5000, 3000, 1500, 500], 2400);
        assert_eq!(alloc.iter().sum::<usize>(), 2400);
        assert!(alloc.iter().all(|&n| n >= 1));
        assert_eq!(alloc, [1200, 720, 360, 120]);
        let tiny = allocate_coarse_budgets(&[100, 100, 100], 2);
        assert_eq!(tiny, [1, 1, 1]);
        // Zero-triangle chunks must receive 0 without panicking on clamp(1, 0).
        assert_eq!(allocate_coarse_budgets(&[0, 1], 3), [0, 1]);
        assert_eq!(allocate_coarse_budgets(&[0, 10, 0, 10], 6), [0, 3, 0, 3]);
    }

    #[test]
    fn chunk_cap_distribution_respects_per_batch_and_total_limits() {
        assert_eq!(distribute_chunk_caps(&[100_000, 50_000, 50_000], 256, 64), [64, 64, 64]);
        let caps = distribute_chunk_caps(&[100_000, 100_000, 100_000, 10_000, 10_000, 10_000], 256, 64);
        assert_eq!(caps.iter().sum::<usize>(), 256);
        assert!(caps.iter().all(|&c| c >= 2 && c <= 64));
        assert_eq!(&caps[..3], &[64, 64, 64]);
        // Verify lifted model-wide and per-batch chunk caps distribute cleanly across large worlds.
        let wide = distribute_chunk_caps(&vec![100_000; 16], MAX_MODEL_CHUNKS, MAX_CHUNKS_PER_BATCH);
        assert_eq!(wide, vec![256; 16]);
        assert_eq!(wide.iter().sum::<usize>(), MAX_MODEL_CHUNKS);
    }
}
