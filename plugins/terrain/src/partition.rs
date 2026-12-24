//! Watertight spatial mesh partition builder with border-locked adaptive QEM
//! simplification, vertex cache/fetch optimization, `VIZ3` visual model output,
//! and static `Shape::Mesh` collision generation.
//!
//! Neighboring partitions sample the exact same global `(wx, wz)` border
//! coordinates and global [`TerrainField`] heights/normals, and lock every
//! perimeter vertex during `meshopt` simplification so partition seams never
//! crack or shade discontinuously.

use crate::cache::{PartitionCoord, PartitionGrid};
use crate::field::TerrainField;
use crate::schema::{TerrainMaterial, TerrainModifier, TerrainSpec};
use anyhow::{Result, ensure};
use art::visual::{Imported, Model, ModelVertex, Piece, Stream, tangent};
use glam::{Vec2, Vec3};
use meshopt::{SimplifyOptions, VertexDataAdapter};
use std::collections::BTreeMap;

/// Minimum and maximum per-axis grid cell counts for a single spatial partition.
const MIN_PARTITION_CELLS: usize = 8;
pub const MAX_PARTITION_CELLS: usize = 256;

/// Target triangle ceiling for each partition's static `Shape::Mesh` collider.
pub const MAX_COLLISION_TRIANGLES_PER_PARTITION: usize = 65_536;

/// Cooked visual (`VIZ3`) and collision (`Shape::Mesh`) payload for one spatial partition.
#[derive(Debug)]
pub struct CookedPartition {
    pub coord: PartitionCoord,
    /// World position of this chunk's local origin; all visual and collision
    /// vertex positions are stored relative to `anchor`.
    pub anchor: [f32; 3],
    /// Local-space minimum corner relative to `anchor`.
    pub min: [f32; 3],
    /// Local-space maximum corner relative to `anchor`.
    pub max: [f32; 3],
    /// Indices into `spec.materials` for the 4 splat weight channels packed into
    /// `ModelVertex.color`.
    pub slot_indices: [usize; 4],
    /// Validated `VIZ3`-ready visual model and vertex/index stream.
    pub imported: Imported,
    /// Local-space collision vertices relative to `anchor`.
    pub collision_vertices: Vec<[f32; 3]>,
    /// Outward-wound `u16` collision triangles.
    pub collision_triangles: Vec<[u16; 3]>,
    /// Surface identifier palette indexed by `collision_triangle_surfaces`.
    pub collision_surfaces: Vec<String>,
    /// Per-triangle index into `collision_surfaces`.
    pub collision_triangle_surfaces: Vec<u16>,
    /// Final visual vertex count after simplification and vertex-fetch compaction.
    pub vertex_count: usize,
    /// Final visual triangle count after border-locked adaptive simplification.
    pub triangle_count: usize,
    /// Pre-simplification uniform grid triangle count.
    pub raw_triangle_count: usize,
}

/// Build one watertight spatial terrain partition at `coord`.
pub fn build_partition(
    spec: &TerrainSpec,
    grid: &PartitionGrid,
    field: &TerrainField,
    coord: PartitionCoord,
    material_ref: Option<String>,
    encode_color: fn([f32; 4]) -> [u8; 4],
) -> Result<CookedPartition> {
    ensure!(
        coord.x < grid.cols && coord.z < grid.rows,
        "partition coord ({}, {}) out of grid bounds ({}x{})",
        coord.x,
        coord.z,
        grid.cols,
        grid.rows
    );
    ensure!(
        !spec.materials.is_empty(),
        "terrain spec must declare at least one material"
    );

    // Compute exact canonical border coordinates so `max_x` of `(x, z)` is
    // bit-identical to `min_x` of `(x + 1, z)` and likewise along Z.
    let min_x = grid.origin[0] + coord.x as f32 * grid.partition_size;
    let min_z = grid.origin[1] + coord.z as f32 * grid.partition_size;
    let max_x = if coord.x + 1 < grid.cols {
        (grid.origin[0] + (coord.x + 1) as f32 * grid.partition_size).min(spec.bounds.max[0])
    } else {
        spec.bounds.max[0]
    };
    let max_z = if coord.z + 1 < grid.rows {
        (grid.origin[1] + (coord.z + 1) as f32 * grid.partition_size).min(spec.bounds.max[1])
    } else {
        spec.bounds.max[1]
    };

    let span_x = (max_x - min_x).max(1e-3);
    let span_z = (max_z - min_z).max(1e-3);

    let (min_edge, max_edge, curvature_weight) = resolve_partition_edges(spec, [min_x, min_z], [max_x, max_z]);

    // Grid cell counts depend only on the axis span and global `min_edge`, so
    // adjacent chunks sharing an edge always produce the exact same border vertices.
    let cells_x = axis_cells(span_x, min_edge);
    let cells_z = axis_cells(span_z, min_edge);
    let stride_x = cells_x + 1;
    let stride_z = cells_z + 1;
    let raw_vert_count = stride_x * stride_z;

    let mat_count = spec.materials.len();
    let mut world_positions = Vec::with_capacity(raw_vert_count);
    let mut normals = Vec::with_capacity(raw_vert_count);
    let mut all_weights = vec![0.0f32; raw_vert_count * mat_count];
    let mut material_totals = vec![0.0f64; mat_count];
    let mut is_border = Vec::with_capacity(raw_vert_count);

    let mut chunk_min_y = f32::INFINITY;
    let mut chunk_max_y = f32::NEG_INFINITY;

    for iz in 0..stride_z {
        let wz = axis_coord(min_z, max_z, iz, cells_z);
        let z_border = iz == 0 || iz == cells_z;
        for ix in 0..stride_x {
            let wx = axis_coord(min_x, max_x, ix, cells_x);
            let x_border = ix == 0 || ix == cells_x;

            let wy = field.sample_height(wx, wz);
            let normal = field.sample_normal(wx, wz);

            chunk_min_y = chunk_min_y.min(wy);
            chunk_max_y = chunk_max_y.max(wy);

            let v_idx = iz * stride_x + ix;
            let w_slice = &mut all_weights[v_idx * mat_count..(v_idx + 1) * mat_count];
            field.sample_weights(wx, wz, w_slice);
            for (m, &w) in w_slice.iter().enumerate() {
                material_totals[m] += f64::from(w);
            }

            world_positions.push([wx, wy, wz]);
            normals.push(normal);
            is_border.push(x_border || z_border);
        }
    }

    // Choose a deterministic anchor keeping local coordinates comfortably within
    // Shape::Mesh's ±1000 m local bound while keeping `anchor_y` constant across
    // neighboring chunks for bit-identical world Y reconstruction at seams.
    let anchor_y = if spec.bounds.min_y >= -900.0 && spec.bounds.max_y <= 900.0 {
        0.0
    } else if spec.bounds.height() <= 1900.0 {
        0.5 * (spec.bounds.min_y + spec.bounds.max_y)
    } else {
        (0.5 * (chunk_min_y + chunk_max_y)).round()
    };
    let anchor = [0.5 * (min_x + max_x), anchor_y, 0.5 * (min_z + max_z)];

    let slot_indices = select_top_four_slots(&material_totals);

    // Build raw visual vertices and attribute buffer (normal + 4 splat weights)
    // for border-locked QEM simplification.
    let mut raw_vertices = Vec::with_capacity(raw_vert_count);
    let mut raw_local_pos = Vec::with_capacity(raw_vert_count);
    let mut raw_attrs = Vec::with_capacity(raw_vert_count * 7);

    for i in 0..raw_vert_count {
        let [wx, wy, wz] = world_positions[i];
        let local = [wx - anchor[0], wy - anchor[1], wz - anchor[2]];
        let n = Vec3::from_array(normals[i]).normalize_or(Vec3::Y);

        let w4 = extract_slot_weights(
            &all_weights[i * mat_count..(i + 1) * mat_count],
            &slot_indices,
            mat_count,
        );
        let uv = Vec2::new(wx / 4.0, wz / 4.0);
        let mut vertex = ModelVertex::new(Vec3::from_array(local), n, uv);
        vertex.color = encode_color(w4);
        vertex.tangent = encode_terrain_tangent(n);

        raw_local_pos.push(local);
        raw_vertices.push(vertex);
        raw_attrs.extend_from_slice(&[n.x, n.y, n.z, w4[0], w4[1], w4[2], w4[3]]);
    }

    // Triangulate the regular grid with alternating diagonals and strictly CCW
    // upward winding (`(v1 - v0).cross(v2 - v0).y > 0`).
    let raw_triangle_count = cells_x * cells_z * 2;
    let mut raw_indices = Vec::with_capacity(raw_triangle_count * 3);
    for iz in 0..cells_z {
        for ix in 0..cells_x {
            let v00 = (iz * stride_x + ix) as u32;
            let v10 = (iz * stride_x + ix + 1) as u32;
            let v01 = ((iz + 1) * stride_x + ix) as u32;
            let v11 = ((iz + 1) * stride_x + ix + 1) as u32;
            if (ix + iz) % 2 == 0 {
                raw_indices.extend_from_slice(&[v00, v01, v10, v10, v01, v11]);
            } else {
                raw_indices.extend_from_slice(&[v00, v01, v11, v00, v11, v10]);
            }
        }
    }

    let pos_bytes = positions_to_bytes(&raw_local_pos);
    let pos_adapter = VertexDataAdapter::new(&pos_bytes, 12, 0)
        .map_err(|e| anyhow::anyhow!("meshopt position adapter failed: {e}"))?;

    // Border-locked adaptive QEM simplification for the visual mesh, followed by
    // boundary-preserving diagonal flips to eliminate any zero-XZ-area border fins.
    let mut visual_indices = simplify_visual_mesh(
        &raw_indices,
        &pos_adapter,
        &raw_attrs,
        &is_border,
        cells_x,
        cells_z,
        span_x,
        span_z,
        min_edge,
        max_edge,
        curvature_weight,
    );
    fix_collinear_xz_triangles(&raw_local_pos, &mut visual_indices);

    let mut opt_indices = meshopt::optimize_vertex_cache(&visual_indices, raw_vertices.len());
    let opt_vertices = meshopt::optimize_vertex_fetch(&mut opt_indices, &raw_vertices);

    let stream = Stream {
        packed: vec![],
        vertices: opt_vertices,
        indices: opt_indices,
        keys: Vec::new(),
        ..Default::default()
    };
    stream
        .validate()
        .map_err(|e| anyhow::anyhow!("invalid cooked terrain visual stream: {e}"))?;

    let mut piece = Piece::measure(&stream, 0)
        .map_err(|e| anyhow::anyhow!("failed to measure terrain piece: {e}"))?;
    piece.material.color = [1.0, 1.0, 1.0, 1.0];
    piece.material.roughness = 0.85;
    piece.material.metallic = 0.0;
    piece.material.material_ref = material_ref;
    piece.material_name = Some(format!("terrain_{}", spec.id));

    let min = piece.min;
    let max = piece.max;

    let model = Model {
        source: format!("terrain:{}:{}_{}", spec.id, coord.x, coord.z),
        pieces: vec![piece],
        ..Default::default()
    };
    model
        .validate(&stream)
        .map_err(|e| anyhow::anyhow!("invalid cooked terrain visual model: {e}"))?;

    let vertex_count = stream.vertices.len();
    let triangle_count = stream.indices.len() / 3;
    let imported = Imported {
        model,
        stream,
        detail: Stream::default(),
    };

    // Build border-locked static `Shape::Mesh` collision geometry.
    let (
        collision_vertices,
        collision_triangles,
        collision_surfaces,
        collision_triangle_surfaces,
    ) = if spec.collision {
        build_collision_mesh(
            spec,
            field,
            anchor,
            &raw_local_pos,
            &raw_indices,
            &pos_adapter,
            &is_border,
        )?
    } else {
        (Vec::new(), Vec::new(), Vec::new(), Vec::new())
    };

    Ok(CookedPartition {
        coord,
        anchor,
        min,
        max,
        slot_indices,
        imported,
        collision_vertices,
        collision_triangles,
        collision_surfaces,
        collision_triangle_surfaces,
        vertex_count,
        triangle_count,
        raw_triangle_count,
    })
}

/// Build every spatial partition in `grid` in deterministic row-major order.
pub fn build_all_partitions(
    spec: &TerrainSpec,
    grid: &PartitionGrid,
    field: &TerrainField,
    material_ref: Option<&str>,
    encode_color: fn([f32; 4]) -> [u8; 4],
) -> Result<Vec<CookedPartition>> {
    let coords = grid.all_coords();
    let mut partitions = Vec::with_capacity(coords.len());
    for coord in coords {
        partitions.push(build_partition(
            spec,
            grid,
            field,
            coord,
            material_ref.map(str::to_string),
            encode_color,
        )?);
    }
    Ok(partitions)
}

#[inline]
fn axis_cells(span: f32, min_edge: f32) -> usize {
    (span / min_edge.max(0.1))
        .round()
        .clamp(MIN_PARTITION_CELLS as f32, MAX_PARTITION_CELLS as f32) as usize
}

#[inline]
fn axis_coord(min: f32, max: f32, idx: usize, cells: usize) -> f32 {
    if idx == 0 {
        min
    } else if idx >= cells {
        max
    } else {
        min + (max - min) * (idx as f32 / cells as f32)
    }
}

fn resolve_partition_edges(spec: &TerrainSpec, lo: [f32; 2], hi: [f32; 2]) -> (f32, f32, f32) {
    let res = spec.resolution.resolve();
    let mut min_edge = res.min_edge;
    let mut max_edge = res.max_edge;
    let mut curvature_weight = 0.5f32;

    for m in &spec.modifiers {
        if let TerrainModifier::Remesh(rm) = m {
            match &rm.region {
                None => {
                    // Global remesh applies uniformly to all chunks so boundary grids match.
                    min_edge = rm.min_edge;
                    max_edge = rm.max_edge;
                    curvature_weight = rm.curvature_weight;
                }
                Some(region_id) => {
                    // Regional remesh tightens simplification error without altering the shared border grid.
                    if let Some(r) = spec.region(region_id) {
                        let (r_lo, r_hi) = r.shape.aabb_xz();
                        let overlaps = r_hi[0] + r.falloff >= lo[0]
                            && r_lo[0] - r.falloff <= hi[0]
                            && r_hi[1] + r.falloff >= lo[1]
                            && r_lo[1] - r.falloff <= hi[1];
                        if overlaps {
                            max_edge = max_edge.min(rm.max_edge);
                            curvature_weight = curvature_weight.max(rm.curvature_weight);
                        }
                    }
                }
            }
        }
    }
    (min_edge, max_edge.max(min_edge), curvature_weight)
}

/// Select the top-4 dominant material indices in canonical ascending order so
/// neighboring partitions with the same material palette share slot layouts.
fn select_top_four_slots(totals: &[f64]) -> [usize; 4] {
    let count = totals.len();
    if count <= 4 {
        let mut out = [0usize; 4];
        for (slot, dst) in out.iter_mut().enumerate().take(count) {
            *dst = slot;
        }
        return out;
    }

    let mut ranked: Vec<usize> = (0..count).collect();
    ranked.sort_by(|&a, &b| {
        totals[b]
            .total_cmp(&totals[a])
            .then_with(|| a.cmp(&b))
    });
    let mut top = [ranked[0], ranked[1], ranked[2], ranked[3]];
    top.sort_unstable();
    top
}

fn extract_slot_weights(
    cell_weights: &[f32],
    slot_indices: &[usize; 4],
    mat_count: usize,
) -> [f32; 4] {
    let active_slots = mat_count.min(4);
    let mut w = [0.0f32; 4];
    let mut sum = 0.0f32;
    for s in 0..active_slots {
        let m = slot_indices[s];
        let v = cell_weights.get(m).copied().unwrap_or(0.0).max(0.0);
        w[s] = v;
        sum += v;
    }
    if sum > 1e-6 {
        let inv = 1.0 / sum;
        for val in &mut w[..active_slots] {
            *val *= inv;
        }
    } else {
        w[0] = 1.0;
    }
    w
}

/// Compute a deterministic unit tangent along `+U` (`+X`) orthogonal to `normal`
/// with glTF/PsychoEngine `+1` (`127`) handedness (`cross(normal, tangent)` toward `-V` / `-Z`).
#[inline]
fn encode_terrain_tangent(normal: Vec3) -> [i8; 4] {
    let proj_x = Vec3::X - normal * normal.x;
    let t = if proj_x.length_squared() > 1e-6 {
        proj_x.normalize()
    } else {
        let proj_z = Vec3::Z - normal * normal.z;
        if proj_z.length_squared() > 1e-6 {
            proj_z.normalize()
        } else {
            Vec3::X
        }
    };
    tangent::encode(t, 1.0)
}

fn positions_to_bytes(positions: &[[f32; 3]]) -> Vec<u8> {
    let mut out = Vec::with_capacity(positions.len() * 12);
    for p in positions {
        out.extend_from_slice(&p[0].to_ne_bytes());
        out.extend_from_slice(&p[1].to_ne_bytes());
        out.extend_from_slice(&p[2].to_ne_bytes());
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn simplify_visual_mesh(
    raw_indices: &[u32],
    pos_adapter: &VertexDataAdapter<'_>,
    attrs: &[f32],
    locks: &[bool],
    cells_x: usize,
    cells_z: usize,
    span_x: f32,
    span_z: f32,
    min_edge: f32,
    max_edge: f32,
    curvature_weight: f32,
) -> Vec<u32> {
    if max_edge <= min_edge * 1.05 {
        return raw_indices.to_vec();
    }

    let ratio = (max_edge / min_edge).clamp(1.0, 64.0);
    let target_error = (0.04 * min_edge * ratio.sqrt()).clamp(0.015, 0.75);

    let min_border_tris = (2 * (cells_x + cells_z)).saturating_sub(2);
    let coarse_x = (span_x / max_edge).ceil().max(1.0) as usize;
    let coarse_z = (span_z / max_edge).ceil().max(1.0) as usize;
    let target_tris = min_border_tris.max(coarse_x * coarse_z * 2);
    let target_indices = (target_tris * 3).min(raw_indices.len());

    let normal_w = 0.2 + 0.35 * curvature_weight.clamp(0.0, 1.0);
    let attr_weights = [normal_w, normal_w, normal_w, 0.25, 0.25, 0.25, 0.25];

    let simplified = meshopt::simplify_with_attributes_and_locks(
        raw_indices,
        pos_adapter,
        attrs,
        &attr_weights,
        attr_weights.len() * 4,
        locks,
        target_indices,
        target_error,
        SimplifyOptions::LockBorder | SimplifyOptions::ErrorAbsolute,
        None,
    );

    if simplified.is_empty() || simplified.len() % 3 != 0 {
        raw_indices.to_vec()
    } else {
        simplified
    }
}

/// Eliminate vertical zero-XZ-area triangles created when `meshopt` collapses an
/// interior vertex adjacent to a locked straight chunk border onto another border
/// vertex. Each collinear border triangle `(u, mid, v)` shares its chord `(u, v)`
/// with a positive-area interior triangle `(u, v, opp)`; flipping `(u, v)` to
/// `(mid, opp)` produces two strictly upward-facing triangles `(u, mid, opp)` and
/// `(mid, v, opp)` while preserving every border edge and the exact triangle count.
fn fix_collinear_xz_triangles(positions: &[[f32; 3]], indices: &mut [u32]) {
    let tri_count = indices.len() / 3;
    if tri_count < 2 {
        return;
    }

    let signed_xz_area2 = |i0: u32, i1: u32, i2: u32| -> f32 {
        let a = positions[i0 as usize];
        let b = positions[i1 as usize];
        let c = positions[i2 as usize];
        (b[2] - a[2]) * (c[0] - a[0]) - (b[0] - a[0]) * (c[2] - a[2])
    };

    for _pass in 0..32 {
        let mut edge_tris: BTreeMap<(u32, u32), Vec<usize>> = BTreeMap::new();
        for t in 0..tri_count {
            let a = indices[t * 3];
            let b = indices[t * 3 + 1];
            let c = indices[t * 3 + 2];
            for (u, v) in [(a, b), (b, c), (c, a)] {
                let key = if u < v { (u, v) } else { (v, u) };
                edge_tris.entry(key).or_default().push(t);
            }
        }

        let mut changed = false;
        let mut used = vec![false; tri_count];

        for t in 0..tri_count {
            if used[t] {
                continue;
            }
            let tri = [indices[t * 3], indices[t * 3 + 1], indices[t * 3 + 2]];
            let area2 = signed_xz_area2(tri[0], tri[1], tri[2]);
            if area2 > 1e-6 {
                continue;
            }
            if area2 < -1e-6 {
                // Re-orient an inverted non-collinear triangle directly.
                indices[t * 3 + 1] = tri[2];
                indices[t * 3 + 2] = tri[1];
                used[t] = true;
                changed = true;
                continue;
            }

            // Collinear in XZ: find the longest XZ edge (the chord spanning `mid`).
            let p = tri.map(|i| positions[i as usize]);
            let edges = [
                (0usize, 1usize, 2usize, (p[1][0] - p[0][0]).hypot(p[1][2] - p[0][2])),
                (1, 2, 0, (p[2][0] - p[1][0]).hypot(p[2][2] - p[1][2])),
                (2, 0, 1, (p[0][0] - p[2][0]).hypot(p[0][2] - p[2][2])),
            ];
            let &(ea, eb, mid_k, _) = edges
                .iter()
                .max_by(|x, y| x.3.total_cmp(&y.3))
                .expect("3 edges");
            let u = tri[ea];
            let v = tri[eb];
            let mid = tri[mid_k];
            let key = if u < v { (u, v) } else { (v, u) };

            let Some(adj) = edge_tris.get(&key) else {
                continue;
            };
            let Some(&other_t) = adj.iter().find(|&&ot| ot != t && !used[ot]) else {
                continue;
            };
            let otri = [
                indices[other_t * 3],
                indices[other_t * 3 + 1],
                indices[other_t * 3 + 2],
            ];
            let Some(&opp) = otri.iter().find(|&&idx| idx != u && idx != v) else {
                continue;
            };

            // Only flip against a genuine positive-area neighbor; nested border
            // stacks unwind cleanly from the outside in over subsequent passes.
            if signed_xz_area2(u, v, opp).abs() <= 1e-6 {
                continue;
            }
            let a1 = signed_xz_area2(u, mid, opp);
            let a2 = signed_xz_area2(mid, v, opp);
            if a1.abs() <= 1e-6 || a2.abs() <= 1e-6 {
                continue;
            }

            let t1 = if a1 > 0.0 { [u, mid, opp] } else { [u, opp, mid] };
            let t2 = if a2 > 0.0 { [mid, v, opp] } else { [mid, opp, v] };
            indices[t * 3..t * 3 + 3].copy_from_slice(&t1);
            indices[other_t * 3..other_t * 3 + 3].copy_from_slice(&t2);
            used[t] = true;
            used[other_t] = true;
            changed = true;
        }

        if !changed {
            break;
        }
    }
}

fn build_collision_mesh(
    spec: &TerrainSpec,
    field: &TerrainField,
    anchor: [f32; 3],
    raw_local_pos: &[[f32; 3]],
    raw_indices: &[u32],
    pos_adapter: &VertexDataAdapter<'_>,
    locks: &[bool],
) -> Result<(Vec<[f32; 3]>, Vec<[u16; 3]>, Vec<String>, Vec<u16>)> {
    let target_indices = (MAX_COLLISION_TRIANGLES_PER_PARTITION * 3).min(raw_indices.len());
    let empty_attrs: [f32; 0] = [];
    let empty_weights: [f32; 0] = [];

    let mut col_indices = if raw_indices.len() <= target_indices {
        raw_indices.to_vec()
    } else {
        let mut best = raw_indices.to_vec();
        for err in [0.20f32, 0.50, 1.25, 3.0] {
            let candidate = meshopt::simplify_with_attributes_and_locks(
                raw_indices,
                pos_adapter,
                &empty_attrs,
                &empty_weights,
                0,
                locks,
                target_indices,
                err,
                SimplifyOptions::LockBorder | SimplifyOptions::ErrorAbsolute,
                None,
            );
            if !candidate.is_empty() && candidate.len() % 3 == 0 {
                best = candidate;
                if best.len() <= target_indices {
                    break;
                }
            }
        }
        if best.len() > target_indices {
            let candidate = meshopt::simplify_with_attributes_and_locks(
                raw_indices,
                pos_adapter,
                &empty_attrs,
                &empty_weights,
                0,
                locks,
                target_indices,
                1.0,
                SimplifyOptions::LockBorder,
                None,
            );
            if !candidate.is_empty() && candidate.len() % 3 == 0 {
                best = candidate;
            }
        }
        if best.len() > target_indices {
            let no_locks = vec![false; raw_local_pos.len()];
            let candidate = meshopt::simplify_with_attributes_and_locks(
                &best,
                pos_adapter,
                &empty_attrs,
                &empty_weights,
                0,
                &no_locks,
                target_indices,
                1.0,
                SimplifyOptions::None,
                None,
            );
            if !candidate.is_empty() && candidate.len() % 3 == 0 {
                best = candidate;
            }
        }
        best
    };

    fix_collinear_xz_triangles(raw_local_pos, &mut col_indices);

    col_indices = meshopt::optimize_vertex_cache(&col_indices, raw_local_pos.len());
    let mut compacted_pos = meshopt::optimize_vertex_fetch(&mut col_indices, raw_local_pos);
    if compacted_pos.len() > world::physics::MAX_MESH_VERTICES {
        // Fallback simplification if an extreme grid exceeded u16 vertex capacity.
        let safe_target = ((world::physics::MAX_MESH_VERTICES / 2) * 3).min(col_indices.len());
        let no_locks = vec![false; raw_local_pos.len()];
        let candidate = meshopt::simplify_with_attributes_and_locks(
            raw_indices,
            pos_adapter,
            &empty_attrs,
            &empty_weights,
            0,
            &no_locks,
            safe_target,
            1.0,
            SimplifyOptions::None,
            None,
        );
        if !candidate.is_empty() && candidate.len() % 3 == 0 {
            col_indices = meshopt::optimize_vertex_cache(&candidate, raw_local_pos.len());
            compacted_pos = meshopt::optimize_vertex_fetch(&mut col_indices, raw_local_pos);
        }
    }

    // Filter out any degenerate triangles and guarantee outward (+Y) winding.
    let mut valid_tris: Vec<[u32; 3]> = Vec::with_capacity(col_indices.len() / 3);
    for tri in col_indices.chunks_exact(3) {
        let [i0, i1, i2] = [tri[0], tri[1], tri[2]];
        if i0 == i1 || i1 == i2 || i0 == i2 {
            continue;
        }
        let a = Vec3::from_array(compacted_pos[i0 as usize]);
        let b = Vec3::from_array(compacted_pos[i1 as usize]);
        let c = Vec3::from_array(compacted_pos[i2 as usize]);
        let cross = (b - a).cross(c - a);
        if cross.length_squared() < 1.0e-12 {
            continue;
        }
        if cross.y < 0.0 {
            valid_tris.push([i0, i2, i1]);
        } else {
            valid_tris.push([i0, i1, i2]);
        }
    }

    // Re-compact after degenerate triangle pruning so every vertex is referenced.
    let mut remap = vec![u32::MAX; compacted_pos.len()];
    let mut vertices: Vec<[f32; 3]> = Vec::new();
    let mut triangles: Vec<[u16; 3]> = Vec::with_capacity(valid_tris.len());
    for tri in valid_tris {
        let mut out_tri = [0u16; 3];
        for (k, &old_idx) in tri.iter().enumerate() {
            let slot = &mut remap[old_idx as usize];
            if *slot == u32::MAX {
                let next = vertices.len();
                ensure!(
                    next < world::physics::MAX_MESH_VERTICES,
                    "collision partition vertex count exceeds u16 limit ({})",
                    world::physics::MAX_MESH_VERTICES
                );
                *slot = next as u32;
                vertices.push(compacted_pos[old_idx as usize]);
            }
            out_tri[k] = *slot as u16;
        }
        triangles.push(out_tri);
    }

    ensure!(
        vertices.len() >= 3 && !triangles.is_empty(),
        "collision partition produced empty geometry"
    );

    // Map each collision triangle's dominant material into `collision_surfaces`.
    let mut surfaces: Vec<String> = Vec::new();
    let mut triangle_surfaces: Vec<u16> = Vec::with_capacity(triangles.len());
    let mut scratch_weights = vec![0.0f32; spec.materials.len()];

    for tri in &triangles {
        let v0 = vertices[usize::from(tri[0])];
        let v1 = vertices[usize::from(tri[1])];
        let v2 = vertices[usize::from(tri[2])];
        let cx = (v0[0] + v1[0] + v2[0]) / 3.0 + anchor[0];
        let cz = (v0[2] + v1[2] + v2[2]) / 3.0 + anchor[2];

        field.sample_weights(cx, cz, &mut scratch_weights);
        let mut dom_idx = 0usize;
        let mut dom_w = -1.0f32;
        for (m, &w) in scratch_weights.iter().enumerate() {
            if w > dom_w {
                dom_w = w;
                dom_idx = m;
            }
        }
        let surface_name = material_surface_name(&spec.materials[dom_idx]);
        let palette_idx = match surfaces.iter().position(|s| s == &surface_name) {
            Some(pos) => pos as u16,
            None => {
                let pos = surfaces.len() as u16;
                surfaces.push(surface_name);
                pos
            }
        };
        triangle_surfaces.push(palette_idx);
    }

    Ok((vertices, triangles, surfaces, triangle_surfaces))
}

fn material_surface_name(mat: &TerrainMaterial) -> String {
    let candidate = mat.surface.as_deref().unwrap_or(&mat.id);
    if world::physics::valid_surface(candidate) {
        return candidate.to_string();
    }
    if world::physics::valid_surface(&mat.id) {
        return mat.id.clone();
    }
    let cleaned: String = mat
        .id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .take(64)
        .collect();
    if world::physics::valid_surface(&cleaned) {
        cleaned
    } else {
        "ground".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use world::physics::{Body, BodyKind, Shape};

    fn test_encode_color(w: [f32; 4]) -> [u8; 4] {
        w.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
    }

    fn mountain_spec() -> TerrainSpec {
        serde_json::from_value(json!({
            "id": "alpine_range",
            "seed": 42,
            "bounds": { "min": [-64, -64], "max": [64, 64], "minY": -32, "maxY": 160 },
            "partitionSize": 64,
            "resolution": "author",
            "modifiers": [
                { "kind": "landform", "primitive": "island", "amplitude": 65, "wavelength": 80 },
                { "kind": "landform", "primitive": "ridged", "blend": "add", "amplitude": 18, "wavelength": 36 },
                {
                    "kind": "weights",
                    "rules": [
                        { "material": "rock", "minSlopeDeg": 32 },
                        { "material": "soil", "maxElevation": 8 }
                    ]
                }
            ]
        }))
        .unwrap()
    }

    fn border_vertices_world(
        part: &CookedPartition,
        axis: usize,
        target_world: f32,
        sort_axis: usize,
    ) -> Vec<([f32; 3], [i8; 4], [i8; 4])> {
        let mut pts: Vec<([f32; 3], [i8; 4], [i8; 4])> = part
            .imported
            .stream
            .vertices
            .iter()
            .filter_map(|v| {
                let world = [
                    v.pos[0] + part.anchor[0],
                    v.pos[1] + part.anchor[1],
                    v.pos[2] + part.anchor[2],
                ];
                if (world[axis] - target_world).abs() < 1e-4 {
                    Some((world, v.normal, v.tangent))
                } else {
                    None
                }
            })
            .collect();
        pts.sort_by(|a, b| a.0[sort_axis].total_cmp(&b.0[sort_axis]));
        pts
    }

    #[test]
    fn neighboring_partitions_have_exact_watertight_border_positions_normals_and_tangents() {
        let spec = mountain_spec();
        let grid = PartitionGrid::from_spec(&spec);
        let field = TerrainField::evaluate_base(&spec).unwrap();

        let p00 = build_partition(
            &spec,
            &grid,
            &field,
            PartitionCoord { x: 0, z: 0 },
            Some("terrain_mat".into()),
            test_encode_color,
        )
        .unwrap();
        let p10 = build_partition(
            &spec,
            &grid,
            &field,
            PartitionCoord { x: 1, z: 0 },
            Some("terrain_mat".into()),
            test_encode_color,
        )
        .unwrap();
        let p01 = build_partition(
            &spec,
            &grid,
            &field,
            PartitionCoord { x: 0, z: 1 },
            Some("terrain_mat".into()),
            test_encode_color,
        )
        .unwrap();

        // Check (0,0) ↔ (1,0) along X = 0.0 seam.
        let seam_a = border_vertices_world(&p00, 0, 0.0, 2);
        let seam_b = border_vertices_world(&p10, 0, 0.0, 2);
        assert!(seam_a.len() >= MIN_PARTITION_CELLS + 1);
        assert_eq!(seam_a.len(), seam_b.len(), "X seam vertex counts must match");
        for (i, ((pa, na, ta), (pb, nb, tb))) in seam_a.iter().zip(seam_b.iter()).enumerate() {
            for c in 0..3 {
                assert!(
                    (pa[c] - pb[c]).abs() < 1e-5,
                    "X seam vertex {i} axis {c} mismatch: {pa:?} vs {pb:?}"
                );
            }
            assert_eq!(na, nb, "X seam vertex {i} normal mismatch");
            assert_eq!(ta, tb, "X seam vertex {i} tangent mismatch");
        }

        // Check (0,0) ↔ (0,1) along Z = 0.0 seam.
        let seam_c = border_vertices_world(&p00, 2, 0.0, 0);
        let seam_d = border_vertices_world(&p01, 2, 0.0, 0);
        assert!(seam_c.len() >= MIN_PARTITION_CELLS + 1);
        assert_eq!(seam_c.len(), seam_d.len(), "Z seam vertex counts must match");
        for (i, ((pa, na, ta), (pb, nb, tb))) in seam_c.iter().zip(seam_d.iter()).enumerate() {
            for c in 0..3 {
                assert!(
                    (pa[c] - pb[c]).abs() < 1e-5,
                    "Z seam vertex {i} axis {c} mismatch: {pa:?} vs {pb:?}"
                );
            }
            assert_eq!(na, nb, "Z seam vertex {i} normal mismatch");
            assert_eq!(ta, tb, "Z seam vertex {i} tangent mismatch");
        }

        // Verify every visual triangle on rugged mountain geometry is upward-wound.
        for part in [&p00, &p10, &p01] {
            let s = &part.imported.stream;
            for tri in s.indices.chunks_exact(3) {
                let v0 = Vec3::from_array(s.vertices[tri[0] as usize].pos);
                let v1 = Vec3::from_array(s.vertices[tri[1] as usize].pos);
                let v2 = Vec3::from_array(s.vertices[tri[2] as usize].pos);
                let cross = (v1 - v0).cross(v2 - v0);
                assert!(cross.y > 0.0, "rugged visual triangle must wind upward: {cross:?}");
            }
        }
    }

    #[test]
    fn partial_edge_partitions_and_final_resolution_collision_cap_stay_watertight() {
        let spec: TerrainSpec = serde_json::from_value(json!({
            "id": "non_multiple_final",
            "seed": 99,
            "bounds": { "min": [-50, -40], "max": [50, 60], "minY": -20, "maxY": 120 },
            "partitionSize": 64,
            "resolution": "final",
            "modifiers": [
                { "kind": "landform", "primitive": "ridged", "amplitude": 55, "wavelength": 50 }
            ]
        }))
        .unwrap();
        let grid = PartitionGrid::from_spec(&spec);
        assert_eq!((grid.cols, grid.rows), (2, 2));
        let field = TerrainField::evaluate_base(&spec).unwrap();
        let parts = build_all_partitions(&spec, &grid, &field, None, test_encode_color).unwrap();

        // Check seam between full partition (0,0) and partial edge partition (1,0) at X = 14.0.
        let seam_a = border_vertices_world(&parts[0], 0, 14.0, 2);
        let seam_b = border_vertices_world(&parts[1], 0, 14.0, 2);
        assert_eq!(seam_a.len(), seam_b.len());
        for ((pa, na, _), (pb, nb, _)) in seam_a.iter().zip(seam_b.iter()) {
            for c in 0..3 {
                assert!((pa[c] - pb[c]).abs() < 1e-5);
            }
            assert_eq!(na, nb);
        }

        // Even at Final resolution (raw 66,978 tris on full partition), collision stays <= MAX_COLLISION_TRIANGLES_PER_PARTITION.
        for part in &parts {
            assert!(part.collision_triangles.len() <= MAX_COLLISION_TRIANGLES_PER_PARTITION);
            let body = Body {
                kind: BodyKind::Static,
                shape: Shape::Mesh {
                    vertices: part.collision_vertices.clone(),
                    triangles: part.collision_triangles.clone(),
                },
                surfaces: part.collision_surfaces.clone(),
                triangle_surfaces: part.collision_triangle_surfaces.clone(),
                ..Default::default()
            };
            body.validate().expect("final-res collision body must validate");
        }
    }

    #[test]
    fn viz3_stream_roundtrip_and_determinism_are_bit_identical() {
        let spec = mountain_spec();
        let grid = PartitionGrid::from_spec(&spec);
        let field = TerrainField::evaluate_base(&spec).unwrap();

        let part_a = build_partition(
            &spec,
            &grid,
            &field,
            PartitionCoord { x: 0, z: 0 },
            Some("alpine_mat".into()),
            test_encode_color,
        )
        .unwrap();
        let part_b = build_partition(
            &spec,
            &grid,
            &field,
            PartitionCoord { x: 0, z: 0 },
            Some("alpine_mat".into()),
            test_encode_color,
        )
        .unwrap();

        let mut bytes_a = Vec::new();
        let mut bytes_b = Vec::new();
        part_a.imported.stream.write(&mut bytes_a);
        part_b.imported.stream.write(&mut bytes_b);
        assert_eq!(&bytes_a[..4], b"VIZ3");
        assert_eq!(bytes_a, bytes_b, "identical specs must produce bit-identical VIZ3 bytes");

        let decoded_stream = Stream::read(&bytes_a).expect("VIZ3 stream decodes cleanly");
        let model_json = serde_json::to_vec(&part_a.imported.model).unwrap();
        let decoded_model: Model = serde_json::from_slice(&model_json).unwrap();
        decoded_model
            .validate(&decoded_stream)
            .expect("decoded VIZ3 model validates cleanly");

        assert_eq!(
            decoded_model.pieces[0].material.material_ref.as_deref(),
            Some("alpine_mat")
        );
        assert_eq!(decoded_model.pieces[0].material.color, [1.0, 1.0, 1.0, 1.0]);
        assert!(decoded_stream.vertices.iter().all(|v| v.tangent[3] == 127));
    }

    #[test]
    fn flat_terrain_simplifies_aggressively_and_preserves_upward_winding() {
        let spec: TerrainSpec = serde_json::from_value(json!({
            "id": "flat_plain",
            "bounds": { "min": [0, 0], "max": [64, 64] },
            "partitionSize": 64,
            "resolution": "author",
            "modifiers": [
                { "kind": "landform", "primitive": "flat", "offsetY": 5.0 }
            ]
        }))
        .unwrap();
        let grid = PartitionGrid::from_spec(&spec);
        let field = TerrainField::evaluate_base(&spec).unwrap();
        let part = build_partition(
            &spec,
            &grid,
            &field,
            PartitionCoord { x: 0, z: 0 },
            None,
            test_encode_color,
        )
        .unwrap();

        assert!(
            part.triangle_count < part.raw_triangle_count / 4,
            "flat plain should simplify aggressively: {} vs raw {}",
            part.triangle_count,
            part.raw_triangle_count
        );

        // Verify CCW outward winding on every visual triangle.
        let s = &part.imported.stream;
        for tri in s.indices.chunks_exact(3) {
            let v0 = Vec3::from_array(s.vertices[tri[0] as usize].pos);
            let v1 = Vec3::from_array(s.vertices[tri[1] as usize].pos);
            let v2 = Vec3::from_array(s.vertices[tri[2] as usize].pos);
            let cross = (v1 - v0).cross(v2 - v0);
            assert!(cross.y > 0.0, "visual triangle must wind upward: {cross:?}");
        }
    }

    #[test]
    fn collision_mesh_passes_world_physics_body_validation() {
        let spec = mountain_spec();
        let grid = PartitionGrid::from_spec(&spec);
        let field = TerrainField::evaluate_base(&spec).unwrap();
        let partitions =
            build_all_partitions(&spec, &grid, &field, Some("alpine_mat"), test_encode_color)
                .unwrap();

        assert_eq!(partitions.len(), 4);
        for part in &partitions {
            assert!(part.collision_vertices.len() <= world::physics::MAX_MESH_VERTICES);
            assert!(part.collision_triangles.len() <= MAX_COLLISION_TRIANGLES_PER_PARTITION);
            assert_eq!(
                part.collision_triangle_surfaces.len(),
                part.collision_triangles.len()
            );
            assert!(!part.collision_surfaces.is_empty());

            // Verify every collision triangle is upward-wound and in-bounds.
            for tri in &part.collision_triangles {
                let a = Vec3::from_array(part.collision_vertices[usize::from(tri[0])]);
                let b = Vec3::from_array(part.collision_vertices[usize::from(tri[1])]);
                let c = Vec3::from_array(part.collision_vertices[usize::from(tri[2])]);
                let cross = (b - a).cross(c - a);
                assert!(cross.y > 0.0, "collision triangle must face upward: {cross:?}");
            }

            let body = Body {
                kind: BodyKind::Static,
                shape: Shape::Mesh {
                    vertices: part.collision_vertices.clone(),
                    triangles: part.collision_triangles.clone(),
                },
                surfaces: part.collision_surfaces.clone(),
                triangle_surfaces: part.collision_triangle_surfaces.clone(),
                ..Default::default()
            };
            body.validate()
                .expect("cooked partition collision Body must pass world::physics validation");
        }
    }

    #[test]
    fn top_four_slot_selection_handles_more_than_four_materials() {
        let spec: TerrainSpec = serde_json::from_value(json!({
            "id": "six_mats",
            "bounds": { "min": [0, 0], "max": [64, 64] },
            "partitionSize": 64,
            "resolution": "draft",
            "materials": [
                { "id": "m0", "color": "#556644" },
                { "id": "m1", "color": "#666666" },
                { "id": "m2", "color": "#777766" },
                { "id": "m3", "color": "#886644" },
                { "id": "m4", "color": "#ddddff" },
                { "id": "m5", "color": "#445533" }
            ],
            "modifiers": [
                { "kind": "landform", "primitive": "flat", "offsetY": 20.0 },
                {
                    "kind": "weights",
                    "rules": [
                        { "material": "m4", "minElevation": 10.0, "strength": 0.9 }
                    ]
                }
            ]
        }))
        .unwrap();

        let grid = PartitionGrid::from_spec(&spec);
        let field = TerrainField::evaluate_base(&spec).unwrap();
        let part = build_partition(
            &spec,
            &grid,
            &field,
            PartitionCoord { x: 0, z: 0 },
            None,
            test_encode_color,
        )
        .unwrap();

        assert!(
            part.slot_indices.contains(&4),
            "dominant material m4 must be selected into slot_indices: {:?}",
            part.slot_indices
        );
        assert!(part.slot_indices.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn partition_supports_more_than_96_cells_and_more_than_4096_collision_triangles() {
        // 128 x 128 cells (> legacy 96 cap) with rugged relief preserves > 4096 collision triangles.
        let spec_128: TerrainSpec = serde_json::from_value(json!({
            "id": "dense_128",
            "seed": 11,
            "bounds": { "min": [0, 0], "max": [128, 128], "minY": -32, "maxY": 160 },
            "partitionSize": 128,
            "resolution": { "minEdge": 1.0, "maxEdge": 1.0, "gridStep": 1.0, "voxelSize": 1.0 },
            "modifiers": [
                { "kind": "landform", "primitive": "ridged", "amplitude": 45, "wavelength": 28, "octaves": 5 }
            ]
        }))
        .unwrap();
        let grid_128 = PartitionGrid::from_spec(&spec_128);
        let field_128 = TerrainField::evaluate_base(&spec_128).unwrap();
        let part_128 = build_partition(
            &spec_128,
            &grid_128,
            &field_128,
            PartitionCoord { x: 0, z: 0 },
            None,
            test_encode_color,
        )
        .unwrap();
        assert_eq!(part_128.raw_triangle_count, 128 * 128 * 2);
        assert!(
            part_128.collision_triangles.len() > 4096,
            "expected > 4096 collision tris on 128x128 partition, got {}",
            part_128.collision_triangles.len()
        );
        assert!(part_128.collision_triangles.len() <= MAX_COLLISION_TRIANGLES_PER_PARTITION);
        Body {
            kind: BodyKind::Static,
            shape: Shape::Mesh {
                vertices: part_128.collision_vertices.clone(),
                triangles: part_128.collision_triangles.clone(),
            },
            surfaces: part_128.collision_surfaces.clone(),
            triangle_surfaces: part_128.collision_triangle_surfaces.clone(),
            ..Default::default()
        }
        .validate()
        .expect("128x128 high-density collision mesh must validate");

        // Full 256 x 256 cells (257*257 = 66,049 > u16::MAX visual vertices) uses u32 visual
        // indices cleanly while simplifying its u16 collision mesh safely under physics limits.
        let spec_256: TerrainSpec = serde_json::from_value(json!({
            "id": "dense_256",
            "seed": 13,
            "bounds": { "min": [0, 0], "max": [256, 256], "minY": -32, "maxY": 160 },
            "partitionSize": 256,
            "resolution": { "minEdge": 1.0, "maxEdge": 1.0, "gridStep": 2.0, "voxelSize": 2.0 },
            "modifiers": [
                { "kind": "landform", "primitive": "ridged", "amplitude": 50, "wavelength": 40, "octaves": 4 }
            ]
        }))
        .unwrap();
        let grid_256 = PartitionGrid::from_spec(&spec_256);
        let field_256 = TerrainField::evaluate_base(&spec_256).unwrap();
        let part_256 = build_partition(
            &spec_256,
            &grid_256,
            &field_256,
            PartitionCoord { x: 0, z: 0 },
            None,
            test_encode_color,
        )
        .unwrap();
        assert_eq!(part_256.raw_triangle_count, MAX_PARTITION_CELLS * MAX_PARTITION_CELLS * 2);
        assert_eq!(
            part_256.vertex_count,
            (MAX_PARTITION_CELLS + 1) * (MAX_PARTITION_CELLS + 1)
        );
        assert!(part_256.vertex_count > usize::from(u16::MAX));
        assert!(part_256.collision_vertices.len() <= world::physics::MAX_MESH_VERTICES);
        assert!(part_256.collision_triangles.len() <= MAX_COLLISION_TRIANGLES_PER_PARTITION);
        assert!(part_256.collision_triangles.len() > 4096);
        Body {
            kind: BodyKind::Static,
            shape: Shape::Mesh {
                vertices: part_256.collision_vertices.clone(),
                triangles: part_256.collision_triangles.clone(),
            },
            surfaces: part_256.collision_surfaces.clone(),
            triangle_surfaces: part_256.collision_triangle_surfaces.clone(),
            ..Default::default()
        }
        .validate()
        .expect("256x256 partition collision mesh must validate");
    }

    #[test]
    fn palette_with_24_materials_selects_top_four_slots_cleanly() {
        let mats: Vec<serde_json::Value> = (0..24)
            .map(|i| {
                json!({
                    "id": format!("layer_{i:02}"),
                    "color": format!("#{:02x}{:02x}{:02x}", (i * 10 + 20) % 256, (i * 7 + 50) % 256, (i * 5 + 80) % 256)
                })
            })
            .collect();
        let spec: TerrainSpec = serde_json::from_value(json!({
            "id": "rich_24_mats",
            "bounds": { "min": [0, 0], "max": [64, 64] },
            "partitionSize": 64,
            "resolution": "draft",
            "materials": mats,
            "modifiers": [
                { "kind": "landform", "primitive": "flat", "offsetY": 25.0 },
                {
                    "kind": "weights",
                    "rules": [
                        { "material": "layer_21", "minElevation": 10.0, "strength": 0.95 },
                        { "material": "layer_23", "minElevation": 20.0, "strength": 0.6 }
                    ]
                }
            ]
        }))
        .unwrap();
        spec.validate().expect("24-material palette validates");
        let grid = PartitionGrid::from_spec(&spec);
        let field = TerrainField::evaluate_base(&spec).unwrap();
        let part = build_partition(
            &spec,
            &grid,
            &field,
            PartitionCoord { x: 0, z: 0 },
            None,
            test_encode_color,
        )
        .unwrap();
        assert!(
            part.slot_indices.contains(&21) && part.slot_indices.contains(&23),
            "expected high-index dominant layers 21 and 23 in slot_indices: {:?}",
            part.slot_indices
        );
        let mut project = world::fixtures::example();
        let mat_id = crate::material::ensure_partition_material_instance(
            &mut project,
            &spec.id,
            &spec,
            part.slot_indices,
        )
        .expect("material instance for 24-material palette succeeds");
        assert!(world::valid_id(&mat_id));
    }
}
