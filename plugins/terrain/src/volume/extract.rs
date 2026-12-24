//! Sharp-feature 3D Surface Nets / Dual Contouring isosurface extraction,
//! watertight partition border stitching, curvature-adaptive `meshopt`
//! simplification, and `CookedPartition` (`VIZ3` + `Shape::Mesh`) generation
//! for volumetric 3D mesh terrain partitions.
//!
//! # Watertight Seam Architecture
//!
//! Each volumetric partition samples its 3D SDF on a canonical node lattice
//! `[0..=cells_x] × [0..=cells_y] × [0..=cells_z]` covering
//! `[min_x..max_x] × [y_lo..y_hi] × [min_z..max_z]`, where:
//! - Horizontal cell counts `(cells_x, cells_z)` depend exclusively on the
//!   axis span and global `min_edge` so adjacent partitions share identical
//!   horizontal border coordinates.
//! - Vertical slices sit on a global step lattice (`k * dy`) so adjacent
//!   volumetric partitions slice shared cave mouths and overhangs at identical
//!   world elevations.
//! - Dual cells extend by one boundary-conforming layer on each of the four
//!   horizontal sides (`x = min_x`, `x = max_x`, `z = min_z`, `z = max_z`)
//!   plus the four vertical corner lines. Boundary dual vertices are solved
//!   strictly on their shared boundary plane/line (snapping bit-for-bit to
//!   `TerrainField::sample_height` on non-3D-active perimeter columns) and
//!   locked during `meshopt` simplification so partition seams stay watertight.

use crate::cache::{PartitionCoord, PartitionGrid};
use crate::field::{SurfaceMasks, TerrainField, region_mask};
use crate::partition::{CookedPartition, MAX_COLLISION_TRIANGLES_PER_PARTITION};
use crate::schema::{
    PaintMode, PaintModifier, SemanticRegion, TerrainMaterial, TerrainModifier, TerrainSpec,
    WeightRule,
};
use anyhow::{Result, bail, ensure};
use art::visual::{Imported, Model, ModelVertex, Piece, Stream, tangent};
use glam::{Vec2, Vec3};
use meshopt::{SimplifyOptions, VertexDataAdapter};
use std::collections::BTreeMap;

/// Horizontal voxel cell count budget per volumetric partition axis.
const MIN_VOL_XZ_CELLS: usize = 16;
pub const MAX_VOL_XZ_CELLS: usize = 256;

/// Vertical voxel cell count budget per volumetric partition.
const MIN_VOL_Y_CELLS: usize = 12;
pub const MAX_VOL_Y_CELLS: usize = 256;

/// Levenberg-Marquardt regularization damping (`(A^T A + λ I)(x - m) = A^T b`)
/// preserving sharp creases while staying strictly positive definite.
const QEF_LAMBDA: f64 = 0.05;

/// Symbolic perturbation threshold preventing exact-zero grid nodes on planar
/// features from flickering between negative and positive signs.
const SDF_ZERO_EPS: f32 = 1.0e-5;

/// Distance tolerance for classifying and locking partition border vertices.
const BORDER_LOCK_EPS: f32 = 1.0e-3;

/// Fractional inset keeping interior dual vertices strictly inside the
/// partition interior so only canonical boundary cells lie on seam planes.
const INTERIOR_BORDER_INSET_FRAC: f32 = 0.02;

/// Single 3D volumetric sample evaluated at a world-space point.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct IsoSample {
    /// Signed distance (`< 0` solid terrain, `> 0` open air).
    pub sdf: f32,
    /// Cave / tunnel interior mask in `[0, 1]`.
    pub cave_interior: f32,
    /// Overhang / undercut mask in `[0, 1]`.
    pub overhang_mask: f32,
    /// Optional explicit material override `(material_index, blend_strength)`.
    pub material_override: Option<(usize, f32)>,
}

/// Decoupled 3D volumetric field interface consumed by the isosurface extractor.
pub trait VolumeSampler {
    /// Evaluate signed distance and volumetric material masks at world position `p`.
    fn sample(&self, p: Vec3) -> IsoSample;
    /// Evaluate unit outward surface normal (`+∇sdf`) at world position `p`.
    fn normal(&self, p: Vec3, eps: f32) -> Vec3;
    /// Returns `true` if a 3D volumetric modifier affects `p` within `margin` metres.
    fn is_3d_active(&self, p: Vec3, margin: f32) -> bool;
}

#[derive(Clone, Copy, Debug)]
struct EdgeCrossing {
    pos: Vec3,
    normal: Vec3,
}

#[derive(Clone, Copy, Debug)]
struct ActiveCell {
    dcx: u16,
    dcy: u16,
    dcz: u16,
    count: u8,
    crossings: [u32; 12],
}

impl ActiveCell {
    #[inline]
    fn new(dcx: usize, dcy: usize, dcz: usize) -> Self {
        Self {
            dcx: dcx as u16,
            dcy: dcy as u16,
            dcz: dcz as u16,
            count: 0,
            crossings: [0; 12],
        }
    }

    #[inline]
    fn push_crossing(&mut self, edge_id: u32) {
        let idx = usize::from(self.count);
        if idx < self.crossings.len() {
            self.crossings[idx] = edge_id;
            self.count += 1;
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct QuadRecord {
    /// Four active-cell vertex indices ordered CCW around the outward normal.
    verts: [u32; 4],
    /// Index into `edge_crossings` for the grid edge pierced by this quad.
    edge_id: u32,
}

/// Extract a watertight, sharp-feature 3D volumetric terrain partition at `coord`
/// covering world elevations `y_range`, producing a validated `VIZ3` visual model
/// and static `Shape::Mesh` collider.
#[allow(clippy::too_many_arguments)]
pub fn extract_volumetric_partition(
    spec: &TerrainSpec,
    grid: &PartitionGrid,
    field: &TerrainField,
    coord: PartitionCoord,
    y_range: (f32, f32),
    sampler: &impl VolumeSampler,
    material_ref: Option<String>,
    encode_color: fn([f32; 4]) -> [u8; 4],
) -> Result<CookedPartition> {
    ensure!(
        coord.x < grid.cols && coord.z < grid.rows,
        "volumetric partition coord ({}, {}) out of grid bounds ({}x{})",
        coord.x,
        coord.z,
        grid.cols,
        grid.rows
    );
    ensure!(
        !spec.materials.is_empty(),
        "terrain spec must declare at least one material"
    );
    ensure!(
        y_range.0.is_finite() && y_range.1.is_finite() && y_range.1 > y_range.0,
        "invalid volumetric y_range ({}, {}): bounds must be finite with y_max > y_min",
        y_range.0,
        y_range.1
    );

    // Exact canonical horizontal partition borders matching `partition.rs` bit-for-bit.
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

    let (min_edge, max_edge, curvature_weight, voxel_size) =
        resolve_volumetric_edges(spec, [min_x, min_z], [max_x, max_z]);

    let cells_x = vol_axis_cells(span_x, min_edge);
    let cells_z = vol_axis_cells(span_z, min_edge);
    let (ys, cell_dy) = build_canonical_y_axis(y_range.0, y_range.1, voxel_size);
    let cells_y = ys.len() - 1;

    let xs: Vec<f32> = (0..=cells_x)
        .map(|i| axis_coord(min_x, max_x, i, cells_x))
        .collect();
    let zs: Vec<f32> = (0..=cells_z)
        .map(|i| axis_coord(min_z, max_z, i, cells_z))
        .collect();

    let cell_dx = span_x / cells_x as f32;
    let cell_dz = span_z / cells_z as f32;
    let eff_voxel = cell_dx.min(cell_dy).min(cell_dz);
    let normal_eps = (eff_voxel * 0.25).clamp(0.02, 0.25);
    let active_margin = cell_dx.max(cell_dy).max(cell_dz) * 1.5;

    // 1. Sample sanitized 3D SDF on the canonical (cells_x+1) × (cells_y+1) × (cells_z+1) grid.
    let nx = cells_x + 1;
    let ny = cells_y + 1;
    let nz = cells_z + 1;
    let mut sdf_grid = vec![0.0f32; nx * ny * nz];
    for iz in 0..nz {
        let wz = zs[iz];
        let z_off = iz * ny * nx;
        for iy in 0..ny {
            let wy = ys[iy];
            let yz_off = z_off + iy * nx;
            for ix in 0..nx {
                let s = sampler.sample(Vec3::new(xs[ix], wy, wz)).sdf;
                sdf_grid[yz_off + ix] = sanitize_sdf(s);
            }
        }
    }

    let sdf_at = |ix: usize, iy: usize, iz: usize| -> f32 { sdf_grid[(iz * ny + iy) * nx + ix] };

    // 2. Dual cell lattice with boundary-conforming layers on X and Z sides:
    //    dcx in 0..=(cells_x + 1), dcy in 0..cells_y, dcz in 0..=(cells_z + 1).
    let dnx = cells_x + 2;
    let dny = cells_y;
    let dnz = cells_z + 2;
    let mut cell_map = vec![u32::MAX; dnx * dny * dnz];
    let mut active_cells: Vec<ActiveCell> = Vec::new();
    let mut edge_crossings: Vec<EdgeCrossing> = Vec::new();
    let mut quad_records: Vec<QuadRecord> = Vec::new();

    let get_or_create_cell = |dcx: usize,
                              dcy: usize,
                              dcz: usize,
                              cell_map: &mut [u32],
                              active_cells: &mut Vec<ActiveCell>|
     -> u32 {
        let flat = (dcz * dny + dcy) * dnx + dcx;
        let slot = cell_map[flat];
        if slot != u32::MAX {
            slot
        } else {
            let next = active_cells.len() as u32;
            cell_map[flat] = next;
            active_cells.push(ActiveCell::new(dcx, dcy, dcz));
            next
        }
    };

    // Pass Y: vertical grid edges `(ix, iy, iz) -> (ix, iy + 1, iz)`.
    for iz in 0..nz {
        let wz = zs[iz];
        for iy in 0..cells_y {
            let y0 = ys[iy];
            let y1 = ys[iy + 1];
            for ix in 0..nx {
                let s0 = sdf_at(ix, iy, iz);
                let s1 = sdf_at(ix, iy + 1, iz);
                if (s0 < 0.0) == (s1 < 0.0) {
                    continue;
                }
                let wx = xs[ix];
                let pos = refine_crossing(
                    sampler,
                    Vec3::new(wx, y0, wz),
                    s0,
                    Vec3::new(wx, y1, wz),
                    s1,
                );
                let normal = sampler.normal(pos, normal_eps).normalize_or(if s0 < 0.0 {
                    Vec3::Y
                } else {
                    -Vec3::Y
                });
                let edge_id = edge_crossings.len() as u32;
                edge_crossings.push(EdgeCrossing { pos, normal });

                let a = get_or_create_cell(ix, iy, iz, &mut cell_map, &mut active_cells);
                let b = get_or_create_cell(ix + 1, iy, iz, &mut cell_map, &mut active_cells);
                let c = get_or_create_cell(ix + 1, iy, iz + 1, &mut cell_map, &mut active_cells);
                let d = get_or_create_cell(ix, iy, iz + 1, &mut cell_map, &mut active_cells);

                for idx in [a, b, c, d] {
                    active_cells[idx as usize].push_crossing(edge_id);
                }

                let verts = if s0 < 0.0 {
                    [a, d, c, b] // +Y outward
                } else {
                    [a, b, c, d] // -Y outward
                };
                quad_records.push(QuadRecord { verts, edge_id });
            }
        }
    }

    // Pass X: horizontal X edges `(ix, iy, iz) -> (ix + 1, iy, iz)`.
    for iz in 0..nz {
        let wz = zs[iz];
        for iy in 0..ny {
            let wy = ys[iy];
            for ix in 0..cells_x {
                let s0 = sdf_at(ix, iy, iz);
                let s1 = sdf_at(ix + 1, iy, iz);
                if (s0 < 0.0) == (s1 < 0.0) {
                    continue;
                }
                let pos = refine_crossing(
                    sampler,
                    Vec3::new(xs[ix], wy, wz),
                    s0,
                    Vec3::new(xs[ix + 1], wy, wz),
                    s1,
                );
                let normal = sampler.normal(pos, normal_eps).normalize_or(if s0 < 0.0 {
                    Vec3::X
                } else {
                    -Vec3::X
                });
                let edge_id = edge_crossings.len() as u32;
                edge_crossings.push(EdgeCrossing { pos, normal });

                let dcx = ix + 1;
                if iy > 0 && iy < cells_y {
                    let a = get_or_create_cell(dcx, iy - 1, iz, &mut cell_map, &mut active_cells);
                    let b = get_or_create_cell(dcx, iy, iz, &mut cell_map, &mut active_cells);
                    let c = get_or_create_cell(dcx, iy, iz + 1, &mut cell_map, &mut active_cells);
                    let d =
                        get_or_create_cell(dcx, iy - 1, iz + 1, &mut cell_map, &mut active_cells);

                    for idx in [a, b, c, d] {
                        active_cells[idx as usize].push_crossing(edge_id);
                    }

                    let verts = if s0 < 0.0 {
                        [a, b, c, d] // +X outward
                    } else {
                        [a, d, c, b] // -X outward
                    };
                    quad_records.push(QuadRecord { verts, edge_id });
                } else {
                    let dcy = if iy == 0 { 0 } else { cells_y - 1 };
                    let c0 = get_or_create_cell(dcx, dcy, iz, &mut cell_map, &mut active_cells);
                    let c1 =
                        get_or_create_cell(dcx, dcy, iz + 1, &mut cell_map, &mut active_cells);
                    active_cells[c0 as usize].push_crossing(edge_id);
                    active_cells[c1 as usize].push_crossing(edge_id);
                }
            }
        }
    }

    // Pass Z: horizontal Z edges `(ix, iy, iz) -> (ix, iy, iz + 1)`.
    for iz in 0..cells_z {
        let z0 = zs[iz];
        let z1 = zs[iz + 1];
        for iy in 0..ny {
            let wy = ys[iy];
            for ix in 0..nx {
                let s0 = sdf_at(ix, iy, iz);
                let s1 = sdf_at(ix, iy, iz + 1);
                if (s0 < 0.0) == (s1 < 0.0) {
                    continue;
                }
                let wx = xs[ix];
                let pos = refine_crossing(
                    sampler,
                    Vec3::new(wx, wy, z0),
                    s0,
                    Vec3::new(wx, wy, z1),
                    s1,
                );
                let normal = sampler.normal(pos, normal_eps).normalize_or(if s0 < 0.0 {
                    Vec3::Z
                } else {
                    -Vec3::Z
                });
                let edge_id = edge_crossings.len() as u32;
                edge_crossings.push(EdgeCrossing { pos, normal });

                let dcz = iz + 1;
                if iy > 0 && iy < cells_y {
                    let a = get_or_create_cell(ix, iy - 1, dcz, &mut cell_map, &mut active_cells);
                    let b =
                        get_or_create_cell(ix + 1, iy - 1, dcz, &mut cell_map, &mut active_cells);
                    let c = get_or_create_cell(ix + 1, iy, dcz, &mut cell_map, &mut active_cells);
                    let d = get_or_create_cell(ix, iy, dcz, &mut cell_map, &mut active_cells);

                    for idx in [a, b, c, d] {
                        active_cells[idx as usize].push_crossing(edge_id);
                    }

                    let verts = if s0 < 0.0 {
                        [a, b, c, d] // +Z outward
                    } else {
                        [a, d, c, b] // -Z outward
                    };
                    quad_records.push(QuadRecord { verts, edge_id });
                } else {
                    let dcy = if iy == 0 { 0 } else { cells_y - 1 };
                    let c0 = get_or_create_cell(ix, dcy, dcz, &mut cell_map, &mut active_cells);
                    let c1 =
                        get_or_create_cell(ix + 1, dcy, dcz, &mut cell_map, &mut active_cells);
                    active_cells[c0 as usize].push_crossing(edge_id);
                    active_cells[c1 as usize].push_crossing(edge_id);
                }
            }
        }
    }

    if active_cells.is_empty() || quad_records.is_empty() {
        bail!(
            "volumetric partition ({}, {}) produced no isosurface in y_range ({:.2}..{:.2})",
            coord.x,
            coord.z,
            y_range.0,
            y_range.1
        );
    }

    // 3. Place dual vertices via sharp-feature regularized QEF (3D interior,
    //    2D boundary plane, or 1D corner line) and evaluate 3D material weights.
    let vert_count = active_cells.len();
    let mat_count = spec.materials.len();
    let mut world_positions = Vec::with_capacity(vert_count);
    let mut vertex_normals = Vec::with_capacity(vert_count);
    let mut is_border = Vec::with_capacity(vert_count);
    let mut all_weights = vec![0.0f32; vert_count * mat_count];
    let mut material_totals = vec![0.0f64; mat_count];

    let mut chunk_min_y = f32::INFINITY;
    let mut chunk_max_y = f32::NEG_INFINITY;

    for (v_idx, cell) in active_cells.iter().enumerate() {
        let dcx = usize::from(cell.dcx);
        let dcy = usize::from(cell.dcy);
        let dcz = usize::from(cell.dcz);
        let count = usize::from(cell.count);
        let y_lo = ys[dcy];
        let y_hi = ys[dcy + 1];

        let x_lo_border = dcx == 0;
        let x_hi_border = dcx == cells_x + 1;
        let z_lo_border = dcz == 0;
        let z_hi_border = dcz == cells_z + 1;
        let on_x_plane = x_lo_border || x_hi_border;
        let on_z_plane = z_lo_border || z_hi_border;

        let mut p = if on_x_plane && on_z_plane {
            // Vertical partition corner line `(corner_x, y, corner_z)`.
            let px = if x_lo_border { min_x } else { max_x };
            let pz = if z_lo_border { min_z } else { max_z };
            let py = if count > 0 {
                edge_crossings[cell.crossings[0] as usize]
                    .pos
                    .y
                    .clamp(y_lo, y_hi)
            } else {
                0.5 * (y_lo + y_hi)
            };
            Vec3::new(px, py, pz)
        } else if on_x_plane {
            // 2D boundary face strictly on `x = min_x` or `x = max_x`.
            let px = if x_lo_border { min_x } else { max_x };
            let z_lo = zs[dcz - 1];
            let z_hi = zs[dcz];
            let (z_c_lo, z_c_hi) = inset_axis_bounds(z_lo, z_hi, dcz == 1, dcz == cells_z);
            let (py, pz) = solve_qef_2d(
                &cell.crossings[..count],
                &edge_crossings,
                1,
                2,
                [y_lo, z_c_lo],
                [y_hi, z_c_hi],
            );
            Vec3::new(px, py, pz)
        } else if on_z_plane {
            // 2D boundary face strictly on `z = min_z` or `z = max_z`.
            let pz = if z_lo_border { min_z } else { max_z };
            let x_lo = xs[dcx - 1];
            let x_hi = xs[dcx];
            let (x_c_lo, x_c_hi) = inset_axis_bounds(x_lo, x_hi, dcx == 1, dcx == cells_x);
            let (px, py) = solve_qef_2d(
                &cell.crossings[..count],
                &edge_crossings,
                0,
                1,
                [x_c_lo, y_lo],
                [x_c_hi, y_hi],
            );
            Vec3::new(px, py, pz)
        } else {
            // Interior 3D voxel cell.
            let x_lo = xs[dcx - 1];
            let x_hi = xs[dcx];
            let z_lo = zs[dcz - 1];
            let z_hi = zs[dcz];
            let (x_c_lo, x_c_hi) = inset_axis_bounds(x_lo, x_hi, dcx == 1, dcx == cells_x);
            let (z_c_lo, z_c_hi) = inset_axis_bounds(z_lo, z_hi, dcz == 1, dcz == cells_z);
            solve_qef_3d(
                &cell.crossings[..count],
                &edge_crossings,
                Vec3::new(x_c_lo, y_lo, z_c_lo),
                Vec3::new(x_c_hi, y_hi, z_c_hi),
            )
        };

        let on_boundary = on_x_plane
            || on_z_plane
            || (p.x - min_x).abs() <= BORDER_LOCK_EPS
            || (p.x - max_x).abs() <= BORDER_LOCK_EPS
            || (p.z - min_z).abs() <= BORDER_LOCK_EPS
            || (p.z - max_z).abs() <= BORDER_LOCK_EPS;

        let active_3d = sampler.is_3d_active(p, active_margin);

        // On non-3D-active perimeter columns, snap height bit-for-bit to
        // `field.sample_height(wx, wz)` for seamless joins with adjacent 2.5D partitions.
        let mut snapped_to_heightfield = false;
        if on_boundary && !active_3d {
            let hf_y = field.sample_height(p.x, p.z);
            if (hf_y - p.y).abs() <= cell_dy * 1.5 {
                p.y = hf_y;
                snapped_to_heightfield = true;
            }
        }

        let fallback_n = average_crossing_normal(&cell.crossings[..count], &edge_crossings);
        let normal = if snapped_to_heightfield {
            Vec3::from_array(field.sample_normal(p.x, p.z)).normalize_or(fallback_n)
        } else {
            sampler.normal(p, normal_eps).normalize_or(fallback_n)
        };

        let iso = sampler.sample(p);
        let w_slice = &mut all_weights[v_idx * mat_count..(v_idx + 1) * mat_count];
        evaluate_vertex_weights_3d(spec, field, p, normal, iso, active_3d, w_slice);
        for (m, &w) in w_slice.iter().enumerate() {
            material_totals[m] += f64::from(w);
        }

        chunk_min_y = chunk_min_y.min(p.y);
        chunk_max_y = chunk_max_y.max(p.y);
        world_positions.push(p);
        vertex_normals.push(normal);
        is_border.push(on_boundary);
    }

    // 4. Deterministic partition anchor matching `partition.rs` for seam parity,
    //    guaranteed within Shape::Mesh's ±1000 m local bound.
    let mut anchor_y = if spec.bounds.min_y >= -900.0 && spec.bounds.max_y <= 900.0 {
        0.0
    } else if spec.bounds.height() <= 1900.0 {
        0.5 * (spec.bounds.min_y + spec.bounds.max_y)
    } else {
        (0.5 * (chunk_min_y + chunk_max_y)).round()
    };
    if chunk_min_y - anchor_y < -950.0 || chunk_max_y - anchor_y > 950.0 {
        anchor_y = (0.5 * (chunk_min_y + chunk_max_y)).round();
    }
    let anchor = [0.5 * (min_x + max_x), anchor_y, 0.5 * (min_z + max_z)];
    let anchor_vec = Vec3::from_array(anchor);

    let slot_indices = select_top_four_slots(&material_totals);

    // 5. Build raw visual vertices and 7-float simplification attribute stream
    //    `[nx, ny, nz, w0, w1, w2, w3]`.
    let mut raw_vertices = Vec::with_capacity(vert_count);
    let mut raw_local_pos = Vec::with_capacity(vert_count);
    let mut raw_attrs = Vec::with_capacity(vert_count * 7);

    for i in 0..vert_count {
        let wp = world_positions[i];
        let local = (wp - anchor_vec).to_array();
        let n = vertex_normals[i];
        let w4 = extract_slot_weights(
            &all_weights[i * mat_count..(i + 1) * mat_count],
            &slot_indices,
            mat_count,
        );
        let uv = Vec2::new(wp.x / 4.0, wp.z / 4.0);
        let mut vertex = ModelVertex::new(Vec3::from_array(local), n, uv);
        vertex.color = encode_color(w4);
        vertex.tangent = encode_terrain_tangent(n);

        raw_local_pos.push(local);
        raw_vertices.push(vertex);
        raw_attrs.extend_from_slice(&[n.x, n.y, n.z, w4[0], w4[1], w4[2], w4[3]]);
    }

    // 6. Emit outward-oriented triangles for every sign-changing quad with
    //    normal-aware best-diagonal selection and degenerate filtering.
    let mut raw_indices = Vec::with_capacity(quad_records.len() * 6);
    for q in &quad_records {
        let edge_n = edge_crossings[q.edge_id as usize].normal;
        emit_quad_triangles(&raw_local_pos, q.verts, edge_n, &mut raw_indices);
    }
    let raw_triangle_count = raw_indices.len() / 3;
    ensure!(
        raw_triangle_count > 0,
        "volumetric partition ({}, {}) emitted zero non-degenerate triangles",
        coord.x,
        coord.z
    );

    let pos_bytes = positions_to_bytes(&raw_local_pos);
    let pos_adapter = VertexDataAdapter::new(&pos_bytes, 12, 0)
        .map_err(|e| anyhow::anyhow!("meshopt position adapter failed: {e}"))?;

    let locked_border_count = is_border.iter().filter(|&&b| b).count();

    // 7. Curvature-adaptive border-locked QEM simplification + cache/fetch optimization.
    let mut visual_indices = simplify_volumetric_visual(
        &raw_indices,
        &pos_adapter,
        &raw_attrs,
        &is_border,
        locked_border_count,
        span_x,
        span_z,
        min_edge,
        max_edge,
        eff_voxel,
        curvature_weight,
    );
    fix_collinear_triangles_3d(&raw_local_pos, &mut visual_indices);
    prune_degenerate_triangles(&raw_local_pos, &mut visual_indices);
    if visual_indices.is_empty() {
        visual_indices = raw_indices.clone();
    }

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
        .map_err(|e| anyhow::anyhow!("invalid cooked volumetric visual stream: {e}"))?;

    let mut piece = Piece::measure(&stream, 0)
        .map_err(|e| anyhow::anyhow!("failed to measure volumetric terrain piece: {e}"))?;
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
        .map_err(|e| anyhow::anyhow!("invalid cooked volumetric visual model: {e}"))?;

    let vertex_count = stream.vertices.len();
    let triangle_count = stream.indices.len() / 3;
    let imported = Imported {
        model,
        stream,
        detail: Stream::default(),
    };

    // 8. Build outward-oriented static `Shape::Mesh` collider (<= MAX_COLLISION_TRIANGLES_PER_PARTITION tris, <= u16::MAX verts).
    let (
        collision_vertices,
        collision_triangles,
        collision_surfaces,
        collision_triangle_surfaces,
    ) = if spec.collision {
        build_volumetric_collision_mesh(
            spec,
            field,
            sampler,
            anchor,
            normal_eps,
            active_margin,
            &raw_local_pos,
            &vertex_normals,
            &raw_indices,
            &visual_indices,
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

// ---------------------------------------------------------------------------
// Grid Sizing & Canonical Coordinates
// ---------------------------------------------------------------------------

#[inline]
fn sanitize_sdf(s: f32) -> f32 {
    if !s.is_finite() {
        1.0
    } else if s.abs() < SDF_ZERO_EPS {
        SDF_ZERO_EPS
    } else {
        s
    }
}

#[inline]
fn vol_axis_cells(span: f32, min_edge: f32) -> usize {
    (span / min_edge.max(0.1))
        .round()
        .clamp(MIN_VOL_XZ_CELLS as f32, MAX_VOL_XZ_CELLS as f32) as usize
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

/// Build a globally aligned vertical coordinate axis covering `[y_min, y_max]`
/// with cell count clamped to `MIN_VOL_Y_CELLS..=MAX_VOL_Y_CELLS`.
///
/// Using global integer multiples `k * step` ensures adjacent volumetric
/// partitions sharing a cave mouth or arch evaluate identical Y planes even
/// when their overall elevation spans differ.
fn build_canonical_y_axis(y_min: f32, y_max: f32, voxel_size: f32) -> (Vec<f32>, f32) {
    let mut step = voxel_size.max(0.1);
    let mut k_lo = (y_min / step).floor() as i64;
    let mut k_hi = (y_max / step).ceil() as i64;
    let mut cells = (k_hi - k_lo).max(1) as usize;

    while cells < MIN_VOL_Y_CELLS && step > 0.05 {
        step *= 0.5;
        k_lo = (y_min / step).floor() as i64;
        k_hi = (y_max / step).ceil() as i64;
        cells = (k_hi - k_lo).max(1) as usize;
    }

    if cells > MAX_VOL_Y_CELLS {
        let base_step = step;
        let mut mult = ((cells as f32) / (MAX_VOL_Y_CELLS as f32 - 2.0)).ceil() as i64;
        mult = mult.max(2);
        loop {
            step = base_step * mult as f32;
            k_lo = (y_min / step).floor() as i64;
            k_hi = (y_max / step).ceil() as i64;
            cells = (k_hi - k_lo).max(1) as usize;
            if cells <= MAX_VOL_Y_CELLS {
                break;
            }
            mult += 1;
        }
    }

    if cells < MIN_VOL_Y_CELLS {
        // Only reachable when `y_max - y_min` is extremely small.
        let span = (y_max - y_min).max(1e-3);
        let dy = span / MIN_VOL_Y_CELLS as f32;
        let ys = (0..=MIN_VOL_Y_CELLS)
            .map(|i| axis_coord(y_min, y_max, i, MIN_VOL_Y_CELLS))
            .collect();
        return (ys, dy);
    }

    let ys = (0..=cells)
        .map(|i| (k_lo + i as i64) as f32 * step)
        .collect();
    (ys, step)
}

#[inline]
fn inset_axis_bounds(lo: f32, hi: f32, touch_min: bool, touch_max: bool) -> (f32, f32) {
    let inset = (hi - lo) * INTERIOR_BORDER_INSET_FRAC;
    let c_lo = if touch_min { lo + inset } else { lo };
    let c_hi = if touch_max { hi - inset } else { hi };
    if c_lo < c_hi {
        (c_lo, c_hi)
    } else {
        let mid = 0.5 * (lo + hi);
        (mid, mid)
    }
}

fn resolve_volumetric_edges(
    spec: &TerrainSpec,
    lo: [f32; 2],
    hi: [f32; 2],
) -> (f32, f32, f32, f32) {
    let res = spec.resolution.resolve();
    let mut min_edge = res.min_edge;
    let mut max_edge = res.max_edge;
    let mut curvature_weight = 0.5f32;
    let voxel_size = res.voxel_size;

    for m in &spec.modifiers {
        if let TerrainModifier::Remesh(rm) = m {
            match &rm.region {
                None => {
                    min_edge = rm.min_edge;
                    max_edge = rm.max_edge;
                    curvature_weight = rm.curvature_weight;
                }
                Some(region_id) => {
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
    (min_edge, max_edge.max(min_edge), curvature_weight, voxel_size)
}

// ---------------------------------------------------------------------------
// Zero-Crossing Refinement & Regularized Sharp-Feature QEF Solvers
// ---------------------------------------------------------------------------

/// Refine an edge zero-crossing with 3 bisection steps followed by linear
/// interpolation inside the 1/8-width bracket.
fn refine_crossing(
    sampler: &impl VolumeSampler,
    p0: Vec3,
    s0: f32,
    p1: Vec3,
    s1: f32,
) -> Vec3 {
    let mut a = p0;
    let mut sa = s0;
    let mut b = p1;
    let mut sb = s1;

    for _ in 0..3 {
        let mid = 0.5 * (a + b);
        let sm = sampler.sample(mid).sdf;
        if !sm.is_finite() {
            break;
        }
        if (sa < 0.0) == (sm < 0.0) {
            a = mid;
            sa = sm;
        } else {
            b = mid;
            sb = sm;
        }
    }

    let denom = sb - sa;
    let t = if denom.abs() > 1.0e-8 {
        (-sa / denom).clamp(0.0, 1.0)
    } else {
        0.5
    };
    a + (b - a) * t
}

/// Fractional interior cell padding preventing neighboring QEF vertices from
/// piling onto a shared interior voxel face and creating inverted fold quads.
const QEF_CELL_PADDING_FRAC: f32 = 0.08;

/// Clamp `mass + delta` along the ray from `mass` so the step stays strictly
/// inside `[safe_lo, safe_hi]` without breaking correlation across axes.
#[inline]
fn ray_clamp_3d(mass: Vec3, delta: Vec3, box_min: Vec3, box_max: Vec3) -> Vec3 {
    let span = box_max - box_min;
    let pad = span * QEF_CELL_PADDING_FRAC;
    // Never pull `mass` itself away from an exact grid-aligned flat plane.
    let safe_lo = (box_min + pad).min(mass).max(box_min);
    let safe_hi = (box_max - pad).max(mass).min(box_max);

    let mut t = 1.0f32;
    let m = mass.to_array();
    let d = delta.to_array();
    let lo = safe_lo.to_array();
    let hi = safe_hi.to_array();
    for axis in 0..3 {
        if d[axis] > 1.0e-7 {
            let max_t = ((hi[axis] - m[axis]) / d[axis]).clamp(0.0, 1.0);
            t = t.min(max_t);
        } else if d[axis] < -1.0e-7 {
            let max_t = ((lo[axis] - m[axis]) / d[axis]).clamp(0.0, 1.0);
            t = t.min(max_t);
        }
    }
    (mass + delta * t).clamp(box_min, box_max)
}

#[inline]
fn ray_clamp_2d(mass: [f32; 2], delta: [f32; 2], box_min: [f32; 2], box_max: [f32; 2]) -> (f32, f32) {
    let mut t = 1.0f32;
    for axis in 0..2 {
        let pad = (box_max[axis] - box_min[axis]) * QEF_CELL_PADDING_FRAC;
        let lo = (box_min[axis] + pad).min(mass[axis]).max(box_min[axis]);
        let hi = (box_max[axis] - pad).max(mass[axis]).min(box_max[axis]);
        if delta[axis] > 1.0e-7 {
            let max_t = ((hi - mass[axis]) / delta[axis]).clamp(0.0, 1.0);
            t = t.min(max_t);
        } else if delta[axis] < -1.0e-7 {
            let max_t = ((lo - mass[axis]) / delta[axis]).clamp(0.0, 1.0);
            t = t.min(max_t);
        }
    }
    (
        (mass[0] + delta[0] * t).clamp(box_min[0], box_max[0]),
        (mass[1] + delta[1] * t).clamp(box_min[1], box_max[1]),
    )
}

fn solve_qef_3d(
    edge_ids: &[u32],
    edge_crossings: &[EdgeCrossing],
    clamp_min: Vec3,
    clamp_max: Vec3,
) -> Vec3 {
    if edge_ids.is_empty() {
        return 0.5 * (clamp_min + clamp_max);
    }

    let inv_k = 1.0 / edge_ids.len() as f64;
    let mut mass = Vec3::ZERO;
    for &id in edge_ids {
        mass += edge_crossings[id as usize].pos;
    }
    mass /= edge_ids.len() as f32;
    let mass = mass.clamp(clamp_min, clamp_max);

    let mut ata = [[0.0f64; 3]; 3];
    let mut atb = [0.0f64; 3];
    ata[0][0] = QEF_LAMBDA;
    ata[1][1] = QEF_LAMBDA;
    ata[2][2] = QEF_LAMBDA;

    for &id in edge_ids {
        let c = edge_crossings[id as usize];
        let n = c.normal.as_dvec3();
        let rel = (c.pos - mass).as_dvec3();
        let rhs = n.dot(rel);
        let nv = [n.x, n.y, n.z];
        for r in 0..3 {
            atb[r] += nv[r] * rhs * inv_k;
            for col in 0..3 {
                ata[r][col] += nv[r] * nv[col] * inv_k;
            }
        }
    }

    if let Some([dx, dy, dz]) = solve_spd_3x3(ata, atb) {
        ray_clamp_3d(
            mass,
            Vec3::new(dx as f32, dy as f32, dz as f32),
            clamp_min,
            clamp_max,
        )
    } else {
        mass
    }
}

fn solve_qef_2d(
    edge_ids: &[u32],
    edge_crossings: &[EdgeCrossing],
    axis_u: usize,
    axis_v: usize,
    clamp_min: [f32; 2],
    clamp_max: [f32; 2],
) -> (f32, f32) {
    if edge_ids.is_empty() {
        return (
            0.5 * (clamp_min[0] + clamp_max[0]),
            0.5 * (clamp_min[1] + clamp_max[1]),
        );
    }

    let mut mu = 0.0f64;
    let mut mv = 0.0f64;
    for &id in edge_ids {
        let pos = edge_crossings[id as usize].pos.to_array();
        mu += f64::from(pos[axis_u]);
        mv += f64::from(pos[axis_v]);
    }
    let inv_k = 1.0 / edge_ids.len() as f64;
    mu *= inv_k;
    mv *= inv_k;
    let mu_f = (mu as f32).clamp(clamp_min[0], clamp_max[0]);
    let mv_f = (mv as f32).clamp(clamp_min[1], clamp_max[1]);
    mu = f64::from(mu_f);
    mv = f64::from(mv_f);

    let mut a00 = QEF_LAMBDA;
    let mut a01 = 0.0f64;
    let mut a11 = QEF_LAMBDA;
    let mut b0 = 0.0f64;
    let mut b1 = 0.0f64;

    for &id in edge_ids {
        let c = edge_crossings[id as usize];
        let pos = c.pos.to_array();
        let n = c.normal.to_array();
        let nu = f64::from(n[axis_u]);
        let nv = f64::from(n[axis_v]);
        let du = f64::from(pos[axis_u]) - mu;
        let dv = f64::from(pos[axis_v]) - mv;
        let rhs = nu * du + nv * dv;

        a00 += nu * nu * inv_k;
        a01 += nu * nv * inv_k;
        a11 += nv * nv * inv_k;
        b0 += nu * rhs * inv_k;
        b1 += nv * rhs * inv_k;
    }

    let det = a00 * a11 - a01 * a01;
    if det.is_finite() && det > 1.0e-12 {
        let inv_det = 1.0 / det;
        let du = (a11 * b0 - a01 * b1) * inv_det;
        let dv = (a00 * b1 - a01 * b0) * inv_det;
        if du.is_finite() && dv.is_finite() {
            return ray_clamp_2d([mu_f, mv_f], [du as f32, dv as f32], clamp_min, clamp_max);
        }
    }
    (mu_f, mv_f)
}

fn solve_spd_3x3(a: [[f64; 3]; 3], b: [f64; 3]) -> Option<[f64; 3]> {
    let l00 = a[0][0].sqrt();
    if !l00.is_finite() || l00 < 1.0e-12 {
        return None;
    }
    let l10 = a[1][0] / l00;
    let l20 = a[2][0] / l00;

    let d1 = a[1][1] - l10 * l10;
    if !d1.is_finite() || d1 < 1.0e-12 {
        return None;
    }
    let l11 = d1.sqrt();
    let l21 = (a[2][1] - l20 * l10) / l11;

    let d2 = a[2][2] - l20 * l20 - l21 * l21;
    if !d2.is_finite() || d2 < 1.0e-12 {
        return None;
    }
    let l22 = d2.sqrt();

    let y0 = b[0] / l00;
    let y1 = (b[1] - l10 * y0) / l11;
    let y2 = (b[2] - l20 * y0 - l21 * y1) / l22;

    let x2 = y2 / l22;
    let x1 = (y1 - l21 * x2) / l11;
    let x0 = (y0 - l10 * x1 - l20 * x2) / l00;
    if x0.is_finite() && x1.is_finite() && x2.is_finite() {
        Some([x0, x1, x2])
    } else {
        None
    }
}

fn average_crossing_normal(edge_ids: &[u32], edge_crossings: &[EdgeCrossing]) -> Vec3 {
    let mut sum = Vec3::ZERO;
    for &id in edge_ids {
        sum += edge_crossings[id as usize].normal;
    }
    sum.normalize_or(Vec3::Y)
}

// ---------------------------------------------------------------------------
// Outward Quad Emission & 3D Degenerate / Sliver Cleanup
// ---------------------------------------------------------------------------

fn emit_quad_triangles(
    positions: &[[f32; 3]],
    quad: [u32; 4],
    expected_normal: Vec3,
    out_indices: &mut Vec<u32>,
) {
    let [q0, q1, q2, q3] = quad;
    let p0 = Vec3::from_array(positions[q0 as usize]);
    let p1 = Vec3::from_array(positions[q1 as usize]);
    let p2 = Vec3::from_array(positions[q2 as usize]);
    let p3 = Vec3::from_array(positions[q3 as usize]);

    // Option A: diagonal q0 - q2 -> (q0, q1, q2) and (q0, q2, q3)
    let a1 = (p1 - p0).cross(p2 - p0);
    let a2 = (p2 - p0).cross(p3 - p0);
    // Option B: diagonal q1 - q3 -> (q0, q1, q3) and (q1, q2, q3)
    let b1 = (p1 - p0).cross(p3 - p0);
    let b2 = (p2 - p1).cross(p3 - p1);

    let score_pair = |c1: Vec3, c2: Vec3| -> (bool, f32) {
        let mut min_dot = 1.0f32;
        let mut any_valid = false;
        for c in [c1, c2] {
            let len_sq = c.length_squared();
            if len_sq >= 1.0e-12 {
                any_valid = true;
                min_dot = min_dot.min((c / len_sq.sqrt()).dot(expected_normal));
            }
        }
        (any_valid && min_dot > 0.0, min_dot)
    };

    let (ok_a, dot_a) = score_pair(a1, a2);
    let (ok_b, dot_b) = score_pair(b1, b2);

    let use_diag_a = match (ok_a, ok_b) {
        (true, false) => true,
        (false, true) => false,
        _ => {
            // If one diagonal badly bends away from the true normal, prefer the better-aligned one;
            // otherwise prefer the shorter diagonal for better triangle aspect ratio.
            if (dot_a - dot_b).abs() > 0.15 && dot_a.min(dot_b) < 0.7 {
                dot_a >= dot_b
            } else {
                (p0 - p2).length_squared() <= (p1 - p3).length_squared()
            }
        }
    };

    let tris = if use_diag_a {
        [(q0, q1, q2, a1), (q0, q2, q3, a2)]
    } else {
        [(q0, q1, q3, b1), (q1, q2, q3, b2)]
    };

    for (i0, i1, i2, cross) in tris {
        if i0 == i1 || i1 == i2 || i0 == i2 {
            continue;
        }
        if cross.length_squared() < 1.0e-12 {
            continue;
        }
        out_indices.extend_from_slice(&[i0, i1, i2]);
    }
}

/// Eliminate collinear zero-area border fins created when `meshopt` collapses an
/// interior vertex adjacent to a locked straight partition edge onto another
/// border vertex, preserving manifold watertightness across all 3D planes.
fn fix_collinear_triangles_3d(positions: &[[f32; 3]], indices: &mut [u32]) {
    let tri_count = indices.len() / 3;
    if tri_count < 2 {
        return;
    }

    for _pass in 0..16 {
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
            let p = tri.map(|i| Vec3::from_array(positions[i as usize]));
            let edges = [
                (0usize, 1usize, 2usize, (p[1] - p[0]).length()),
                (1, 2, 0, (p[2] - p[1]).length()),
                (2, 0, 1, (p[0] - p[2]).length()),
            ];
            let &(ea, eb, mid_k, max_len) = edges
                .iter()
                .max_by(|x, y| x.3.total_cmp(&y.3))
                .expect("3 edges");
            if max_len < 1.0e-6 {
                continue;
            }
            let area2 = (p[1] - p[0]).cross(p[2] - p[0]).length();
            let altitude = area2 / max_len;
            if altitude >= 1.0e-4 * max_len {
                continue;
            }

            let u = tri[ea];
            let v = tri[eb];
            let mid = tri[mid_k];
            let pu = p[ea];
            let pv = p[eb];
            let pm = p[mid_k];

            // Confirm `mid` truly lies on interior of segment `(u, v)`.
            let seg = pv - pu;
            let seg_len_sq = seg.length_squared();
            if seg_len_sq < 1.0e-12 {
                continue;
            }
            let proj = (pm - pu).dot(seg) / seg_len_sq;
            if !(0.001..=0.999).contains(&proj) {
                continue;
            }

            let key = if u < v { (u, v) } else { (v, u) };
            let Some(adj) = edge_tris.get(&key) else {
                continue;
            };
            if adj.len() != 2 {
                continue;
            }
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

            let po = Vec3::from_array(positions[opp as usize]);
            let oa = Vec3::from_array(positions[otri[0] as usize]);
            let ob = Vec3::from_array(positions[otri[1] as usize]);
            let oc = Vec3::from_array(positions[otri[2] as usize]);
            let other_cross = (ob - oa).cross(oc - oa);
            let other_len = other_cross.length();
            if other_len < 1.0e-8 {
                continue;
            }
            let ref_n = other_cross / other_len;

            let c1 = (pm - pu).cross(po - pu);
            let c2 = (pv - pm).cross(po - pm);
            let d1 = c1.dot(ref_n);
            let d2 = c2.dot(ref_n);
            if d1.abs() < 1.0e-8 || d2.abs() < 1.0e-8 {
                continue;
            }

            let t1 = if d1 > 0.0 { [u, mid, opp] } else { [u, opp, mid] };
            let t2 = if d2 > 0.0 { [mid, v, opp] } else { [mid, opp, v] };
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

fn prune_degenerate_triangles(positions: &[[f32; 3]], indices: &mut Vec<u32>) {
    let tri_count = indices.len() / 3;
    let mut write = 0usize;
    for t in 0..tri_count {
        let i0 = indices[t * 3];
        let i1 = indices[t * 3 + 1];
        let i2 = indices[t * 3 + 2];
        if i0 == i1 || i1 == i2 || i0 == i2 {
            continue;
        }
        let a = Vec3::from_array(positions[i0 as usize]);
        let b = Vec3::from_array(positions[i1 as usize]);
        let c = Vec3::from_array(positions[i2 as usize]);
        if (b - a).cross(c - a).length_squared() < 1.0e-12 {
            continue;
        }
        indices[write] = i0;
        indices[write + 1] = i1;
        indices[write + 2] = i2;
        write += 3;
    }
    indices.truncate(write);
}

// ---------------------------------------------------------------------------
// 3D Material Weight Evaluation (Caves, Ceilings, Overhangs, Elevation, Slope)
// ---------------------------------------------------------------------------

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if (edge1 - edge0).abs() < 1.0e-6 {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn spec_has_ceiling_weight_rule(spec: &TerrainSpec) -> bool {
    spec.modifiers.iter().any(|m| {
        matches!(
            m,
            TerrainModifier::Weights(wm) if wm.rules.iter().any(|r| r.ceiling)
        )
    })
}

fn evaluate_vertex_weights_3d(
    spec: &TerrainSpec,
    field: &TerrainField,
    p: Vec3,
    normal: Vec3,
    iso: IsoSample,
    is_3d_vertex: bool,
    out: &mut [f32],
) {
    let mat_count = spec.materials.len().min(out.len());
    if mat_count == 0 {
        return;
    }

    let has_volumetric_signal = is_3d_vertex
        || iso.cave_interior > 1.0e-4
        || iso.overhang_mask > 1.0e-4
        || normal.y < -0.1
        || iso.material_override.is_some();

    // On untouched exterior ground (when no `ceiling` weight rule requires true-3D
    // normal gating), match `field.sample_weights` directly for bit-identical 2.5D seams.
    if !has_volumetric_signal && !spec_has_ceiling_weight_rule(spec) {
        field.sample_weights(p.x, p.z, &mut out[..mat_count]);
        return;
    }

    let slope_deg = normal.y.clamp(-1.0, 1.0).acos().to_degrees();
    let has_weights_modifier = spec
        .modifiers
        .iter()
        .any(|m| matches!(m, TerrainModifier::Weights(_)));

    // Start from baseline weights (or `field.sample_weights` on exterior non-ceiling ground)
    // and evaluate the full `Weights` + `Paint` stack in true 3D coordinates so high-elevation
    // surface layers never bleed down into underground caves or overhangs.
    out[..mat_count].fill(0.0);
    if !has_weights_modifier {
        if let Some(rock_idx) = spec
            .material_index("rock")
            .filter(|&idx| idx != 0 && idx < mat_count)
        {
            let rock_w = smoothstep(34.0, 42.0, slope_deg);
            out[0] = 1.0 - rock_w;
            out[rock_idx] = rock_w;
        } else {
            out[0] = 1.0;
        }
    } else {
        out[0] = 1.0;
    }

    let masks = field.sample_masks(p.x, p.z);
    let curv = field.sample_curvature(p.x, p.z);
    let elev_span = (field.bounds.height() * 0.06).clamp(1.0, 12.0);

    for modifier in &spec.modifiers {
        match modifier {
            TerrainModifier::Weights(wm) => {
                for rule in &wm.rules {
                    let Some(mat_idx) = spec.material_index(&rule.material) else {
                        continue;
                    };
                    if mat_idx >= mat_count {
                        continue;
                    }
                    let region = rule.region.as_deref().and_then(|id| spec.region(id));
                    let soft = (1.0 - rule.sharpness.clamp(0.0, 1.0)).max(0.02);
                    let factor = eval_weight_rule_3d(
                        rule,
                        region,
                        p,
                        normal,
                        slope_deg,
                        iso,
                        masks,
                        curv,
                        soft,
                        elev_span,
                    );
                    let alpha = (factor * rule.strength).clamp(0.0, 1.0);
                    if alpha <= 0.0 {
                        continue;
                    }
                    let keep = 1.0 - alpha;
                    for w in &mut out[..mat_count] {
                        *w *= keep;
                    }
                    out[mat_idx] += alpha;
                }
            }
            TerrainModifier::Paint(pt) => {
                apply_paint_3d(spec, pt, p.x, p.z, &mut out[..mat_count]);
            }
            _ => {}
        }
    }

    if let Some((mat_idx, strength)) = iso.material_override {
        let alpha = strength.clamp(0.0, 1.0);
        if mat_idx < mat_count && alpha > 0.0 {
            let keep = 1.0 - alpha;
            for w in &mut out[..mat_count] {
                *w *= keep;
            }
            out[mat_idx] += alpha;
        }
    }

    // Normalize weights to sum to 1.0.
    let mut sum = 0.0f32;
    for w in &mut out[..mat_count] {
        if !w.is_finite() || *w < 0.0 {
            *w = 0.0;
        }
        sum += *w;
    }
    if sum > 1.0e-6 {
        let inv = 1.0 / sum;
        for w in &mut out[..mat_count] {
            *w *= inv;
        }
    } else {
        out[..mat_count].fill(0.0);
        out[0] = 1.0;
    }
}

fn apply_paint_3d(spec: &TerrainSpec, pt: &PaintModifier, wx: f32, wz: f32, out: &mut [f32]) {
    let Some(mat_idx) = spec.material_index(&pt.material) else {
        return;
    };
    if mat_idx >= out.len() || pt.points.is_empty() || pt.radius <= 0.0 || pt.weight <= 0.0 {
        return;
    }
    let dist = distance_to_polyline_xz([wx, wz], &pt.points);
    if dist >= pt.radius {
        return;
    }
    let inner = pt.radius * pt.core.clamp(0.0, 1.0);
    let brush = if dist <= inner {
        1.0
    } else {
        1.0 - smoothstep(inner, pt.radius, dist)
    };
    let alpha = (brush * pt.weight).clamp(0.0, 1.0);
    if alpha <= 0.0 {
        return;
    }
    match pt.mode {
        PaintMode::Set => {
            let keep = 1.0 - alpha;
            for w in out.iter_mut() {
                *w *= keep;
            }
            out[mat_idx] += alpha;
        }
        PaintMode::Add => {
            out[mat_idx] += alpha;
        }
        PaintMode::Erase => {
            out[mat_idx] *= 1.0 - alpha;
        }
    }
}

fn distance_to_polyline_xz(p: [f32; 2], points: &[[f32; 2]]) -> f32 {
    if points.is_empty() {
        return f32::INFINITY;
    }
    if points.len() == 1 {
        return (p[0] - points[0][0]).hypot(p[1] - points[0][1]);
    }
    let mut min_sq = f32::INFINITY;
    for seg in points.windows(2) {
        let a = seg[0];
        let b = seg[1];
        let ex = b[0] - a[0];
        let ez = b[1] - a[1];
        let wx = p[0] - a[0];
        let wz = p[1] - a[1];
        let len_sq = ex * ex + ez * ez;
        let t = if len_sq > 1.0e-12 {
            ((wx * ex + wz * ez) / len_sq).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let dx = wx - ex * t;
        let dz = wz - ez * t;
        min_sq = min_sq.min(dx * dx + dz * dz);
    }
    min_sq.sqrt()
}

#[allow(clippy::too_many_arguments)]
fn eval_weight_rule_3d(
    rule: &WeightRule,
    region: Option<&SemanticRegion>,
    p: Vec3,
    normal: Vec3,
    slope_deg: f32,
    iso: IsoSample,
    masks: SurfaceMasks,
    curv: f32,
    soft: f32,
    elev_span: f32,
) -> f32 {
    let mut factor = 1.0f32;

    if let Some(r) = region {
        factor *= region_mask(r, p.x, p.z);
        if factor <= 0.0 {
            return 0.0;
        }
    }

    // True 3D elevation check using vertex Y.
    if let Some(min_e) = rule.min_elevation {
        let w = (elev_span * soft).max(1.0e-4);
        factor *= smoothstep(min_e - w, min_e + w, p.y);
    }
    if let Some(max_e) = rule.max_elevation {
        let w = (elev_span * soft).max(1.0e-4);
        factor *= 1.0 - smoothstep(max_e - w, max_e + w, p.y);
    }

    // True 3D slope check: 0° = flat upward, 90° = vertical wall, 180° = inverted ceiling.
    if let Some(min_s) = rule.min_slope_deg {
        let w = (12.0 * soft).max(1.0e-3);
        factor *= smoothstep((min_s - w).max(0.0), (min_s + w).min(180.0), slope_deg);
    }
    if let Some(max_s) = rule.max_slope_deg {
        let w = (12.0 * soft).max(1.0e-3);
        factor *= 1.0 - smoothstep((max_s - w).max(0.0), (max_s + w).min(180.0), slope_deg);
    }

    if let Some(min_c) = rule.min_curvature {
        let w = (0.25 * soft).max(1.0e-4);
        factor *= smoothstep(min_c - w, min_c + w, curv);
    }
    if let Some(max_c) = rule.max_curvature {
        let w = (0.25 * soft).max(1.0e-4);
        factor *= 1.0 - smoothstep(max_c - w, max_c + w, curv);
    }

    let mask_gate = |val: f32, thresh: f32| -> f32 {
        if thresh <= 0.0 {
            return 1.0;
        }
        let w = (0.2 * soft).min(thresh).max(1.0e-4);
        smoothstep(thresh - w, thresh + w, val)
    };

    if let Some(min_flow) = rule.min_flow {
        factor *= mask_gate(masks.flow, min_flow);
    }
    if let Some(min_wear) = rule.min_wear {
        factor *= mask_gate(masks.wear, min_wear);
    }
    if let Some(min_sed) = rule.min_sediment {
        factor *= mask_gate(masks.sediment, min_sed);
    }
    if let Some(min_talus) = rule.min_talus {
        factor *= mask_gate(masks.talus, min_talus);
    }
    if let Some(min_wet) = rule.min_wetness {
        factor *= mask_gate(masks.wetness, min_wet);
    }

    if rule.cave_interior {
        let cave_val = iso.cave_interior.clamp(0.0, 1.0);
        let occ_val = smoothstep(0.5, 0.85, 1.0 - masks.sky_occlusion);
        let combined = smoothstep(0.15, 0.65, cave_val).max(occ_val);
        factor *= combined;
    }

    if rule.ceiling {
        // Trigger smoothly for inverted/overhanging surfaces (`n.y < -0.2`).
        let ceiling_w = smoothstep(-0.1, -0.35, normal.y)
            .max(iso.overhang_mask.clamp(0.0, 1.0) * smoothstep(0.0, -0.25, normal.y));
        factor *= ceiling_w;
    }

    factor.clamp(0.0, 1.0)
}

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
    ranked.sort_by(|&a, &b| totals[b].total_cmp(&totals[a]).then_with(|| a.cmp(&b)));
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
    if sum > 1.0e-6 {
        let inv = 1.0 / sum;
        for val in &mut w[..active_slots] {
            *val *= inv;
        }
    } else {
        w[0] = 1.0;
    }
    w
}

#[inline]
fn encode_terrain_tangent(normal: Vec3) -> [i8; 4] {
    let proj_x = Vec3::X - normal * normal.x;
    let t = if proj_x.length_squared() > 1.0e-6 {
        proj_x.normalize()
    } else {
        let proj_z = Vec3::Z - normal * normal.z;
        if proj_z.length_squared() > 1.0e-6 {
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

// ---------------------------------------------------------------------------
// Adaptive Visual Simplification & 3D Collision Mesh Construction
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn simplify_volumetric_visual(
    raw_indices: &[u32],
    pos_adapter: &VertexDataAdapter<'_>,
    attrs: &[f32],
    locks: &[bool],
    locked_border_count: usize,
    span_x: f32,
    span_z: f32,
    min_edge: f32,
    max_edge: f32,
    eff_voxel: f32,
    curvature_weight: f32,
) -> Vec<u32> {
    if max_edge <= min_edge * 1.05 {
        return raw_indices.to_vec();
    }

    let cw = curvature_weight.clamp(0.0, 1.0);
    let ratio = (max_edge / min_edge).clamp(1.0, 64.0);
    let error_scale = 1.25 - 0.65 * cw;
    let target_error = (0.04 * eff_voxel * ratio.sqrt() * error_scale).clamp(0.015, 0.45);

    let coarse_x = (span_x / max_edge).ceil().max(1.0) as usize;
    let coarse_z = (span_z / max_edge).ceil().max(1.0) as usize;
    let min_tris = locked_border_count.max(coarse_x * coarse_z * 2).max(16);
    let target_indices = (min_tris * 3).min(raw_indices.len());

    // Strong normal weights preserve curved arches, cave walls, and sharp edges
    // while flat ground plains and flat tunnel floors (Δn ≈ 0) collapse aggressively.
    let normal_w = 0.25 + 0.40 * cw;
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

#[allow(clippy::too_many_arguments)]
fn build_volumetric_collision_mesh(
    spec: &TerrainSpec,
    field: &TerrainField,
    sampler: &impl VolumeSampler,
    anchor: [f32; 3],
    normal_eps: f32,
    active_margin: f32,
    raw_local_pos: &[[f32; 3]],
    vertex_normals: &[Vec3],
    raw_indices: &[u32],
    visual_indices: &[u32],
    pos_adapter: &VertexDataAdapter<'_>,
    locks: &[bool],
) -> Result<(Vec<[f32; 3]>, Vec<[u16; 3]>, Vec<String>, Vec<u16>)> {
    let target_indices = (MAX_COLLISION_TRIANGLES_PER_PARTITION * 3).min(raw_indices.len());
    let empty_attrs: [f32; 0] = [];
    let empty_weights: [f32; 0] = [];

    // Start from the simplified visual mesh when it already fits under the collider
    // ceiling; otherwise run progressive border-locked QEM passes from raw geometry.
    let mut col_indices = if visual_indices.len() <= target_indices && !visual_indices.is_empty() {
        visual_indices.to_vec()
    } else if raw_indices.len() <= target_indices {
        raw_indices.to_vec()
    } else {
        let mut best = if !visual_indices.is_empty() && visual_indices.len() < raw_indices.len() {
            visual_indices.to_vec()
        } else {
            raw_indices.to_vec()
        };

        for err in [0.15f32, 0.35, 0.75, 1.5, 3.0] {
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

    fix_collinear_triangles_3d(raw_local_pos, &mut col_indices);

    col_indices = meshopt::optimize_vertex_cache(&col_indices, raw_local_pos.len());

    // Keep track of vertex normals alongside compacted positions so we can verify
    // true 3D outward winding (including inverted cave ceilings and arch undersides).
    #[derive(Clone, Copy, Default)]
    struct PosNorm {
        pos: [f32; 3],
        normal: Vec3,
    }
    let raw_pn: Vec<PosNorm> = raw_local_pos
        .iter()
        .zip(vertex_normals.iter())
        .map(|(&pos, &normal)| PosNorm { pos, normal })
        .collect();
    let mut compacted_pn = meshopt::optimize_vertex_fetch(&mut col_indices, &raw_pn);
    if compacted_pn.len() > world::physics::MAX_MESH_VERTICES {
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
            compacted_pn = meshopt::optimize_vertex_fetch(&mut col_indices, &raw_pn);
        }
    }

    let mut valid_tris: Vec<[u32; 3]> = Vec::with_capacity(col_indices.len() / 3);
    for tri in col_indices.chunks_exact(3) {
        let [i0, i1, i2] = [tri[0], tri[1], tri[2]];
        if i0 == i1 || i1 == i2 || i0 == i2 {
            continue;
        }
        let a = Vec3::from_array(compacted_pn[i0 as usize].pos);
        let b = Vec3::from_array(compacted_pn[i1 as usize].pos);
        let c = Vec3::from_array(compacted_pn[i2 as usize].pos);
        let cross = (b - a).cross(c - a);
        if cross.length_squared() < 1.0e-12 {
            continue;
        }
        let avg_n = compacted_pn[i0 as usize].normal
            + compacted_pn[i1 as usize].normal
            + compacted_pn[i2 as usize].normal;
        if avg_n.length_squared() > 1.0e-6 && cross.dot(avg_n) < 0.0 {
            valid_tris.push([i0, i2, i1]);
        } else {
            valid_tris.push([i0, i1, i2]);
        }
    }

    // Re-compact after degenerate pruning and enforce u16 vertex limit.
    let mut remap = vec![u32::MAX; compacted_pn.len()];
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
                    "volumetric collision partition vertex count exceeds u16 limit ({})",
                    world::physics::MAX_MESH_VERTICES
                );
                *slot = next as u32;
                vertices.push(compacted_pn[old_idx as usize].pos);
            }
            out_tri[k] = *slot as u16;
        }
        triangles.push(out_tri);
    }

    ensure!(
        vertices.len() >= 3 && !triangles.is_empty(),
        "volumetric collision partition produced empty geometry"
    );
    ensure!(
        triangles.len() <= MAX_COLLISION_TRIANGLES_PER_PARTITION,
        "volumetric collision partition exceeded {} triangles ({})",
        MAX_COLLISION_TRIANGLES_PER_PARTITION,
        triangles.len()
    );

    // Assign per-triangle physical surface using true 3D centroid evaluation.
    let mut surfaces: Vec<String> = Vec::new();
    let mut triangle_surfaces: Vec<u16> = Vec::with_capacity(triangles.len());
    let mut scratch_weights = vec![0.0f32; spec.materials.len()];
    let anchor_vec = Vec3::from_array(anchor);

    for tri in &triangles {
        let v0 = Vec3::from_array(vertices[usize::from(tri[0])]);
        let v1 = Vec3::from_array(vertices[usize::from(tri[1])]);
        let v2 = Vec3::from_array(vertices[usize::from(tri[2])]);
        let centroid = (v0 + v1 + v2) / 3.0 + anchor_vec;
        let face_n = (v1 - v0).cross(v2 - v0).normalize_or(Vec3::Y);
        let sample_n = sampler.normal(centroid, normal_eps).normalize_or(face_n);
        let iso = sampler.sample(centroid);
        let is_3d = sampler.is_3d_active(centroid, active_margin);

        evaluate_vertex_weights_3d(
            spec,
            field,
            centroid,
            sample_n,
            iso,
            is_3d,
            &mut scratch_weights,
        );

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

// ---------------------------------------------------------------------------
// Analytical Fixtures & Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use world::physics::{Body, BodyKind, Shape};

    fn test_encode_color(w: [f32; 4]) -> [u8; 4] {
        w.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
    }

    #[inline]
    fn smax(a: f32, b: f32, k: f32) -> f32 {
        if k <= 1.0e-6 {
            return a.max(b);
        }
        let h = (k - (a - b).abs()).max(0.0) / k;
        a.max(b) + h * h * k * 0.25
    }

    #[inline]
    fn smin(a: f32, b: f32, k: f32) -> f32 {
        -smax(-a, -b, k)
    }

    fn central_diff_normal(f: impl Fn(Vec3) -> f32, p: Vec3, eps: f32) -> Vec3 {
        let e = eps.max(1.0e-4);
        let gx = f(p + Vec3::new(e, 0.0, 0.0)) - f(p - Vec3::new(e, 0.0, 0.0));
        let gy = f(p + Vec3::new(0.0, e, 0.0)) - f(p - Vec3::new(0.0, e, 0.0));
        let gz = f(p + Vec3::new(0.0, 0.0, e)) - f(p - Vec3::new(0.0, 0.0, e));
        Vec3::new(gx, gy, gz).normalize_or(Vec3::Y)
    }

    fn decode_vertex_normal(n: [i8; 4]) -> Vec3 {
        Vec3::new(n[0] as f32 / 127.0, n[1] as f32 / 127.0, n[2] as f32 / 127.0)
            .normalize_or(Vec3::Y)
    }

    /// Analytical fixture 1: flat ground at `y = 10` with a horizontal flat-floored
    /// walkable tunnel along the X-axis centered at `(y = 5, z = 0)`, radius `3.5`,
    /// flat floor at `y = 2.5`, ceiling at `y = 8.5`.
    struct TunnelSampler {
        x_range: Option<(f32, f32)>,
        smooth_k: f32,
        wall_mat_override: Option<(usize, f32)>,
    }

    impl TunnelSampler {
        fn eval_sdf(&self, p: Vec3) -> f32 {
            let ground = p.y - 10.0;
            let dx_end = match self.x_range {
                Some((x0, x1)) => {
                    if p.x < x0 {
                        x0 - p.x
                    } else if p.x > x1 {
                        p.x - x1
                    } else {
                        0.0
                    }
                }
                None => 0.0,
            };
            let dist_to_axis = ((p.y - 5.0).powi(2) + p.z * p.z + dx_end * dx_end).sqrt();
            let tunnel = (dist_to_axis - 3.5).max(2.5 - p.y);
            smax(ground, -tunnel, self.smooth_k)
        }
    }

    impl VolumeSampler for TunnelSampler {
        fn sample(&self, p: Vec3) -> IsoSample {
            let sdf = self.eval_sdf(p);
            let radial = ((p.y - 5.0).powi(2) + p.z * p.z).sqrt();
            let in_x = self
                .x_range
                .is_none_or(|(x0, x1)| p.x >= x0 - 4.0 && p.x <= x1 + 4.0);
            let cave_interior = if in_x && p.y < 9.2 && radial < 4.5 {
                1.0
            } else {
                0.0
            };
            let material_override = if cave_interior > 0.5 && p.y > 3.2 {
                self.wall_mat_override
            } else {
                None
            };
            IsoSample {
                sdf,
                cave_interior,
                overhang_mask: if cave_interior > 0.5 && p.y > 6.5 {
                    1.0
                } else {
                    0.0
                },
                material_override,
            }
        }

        fn normal(&self, p: Vec3, eps: f32) -> Vec3 {
            central_diff_normal(|q| self.eval_sdf(q), p, eps)
        }

        fn is_3d_active(&self, p: Vec3, margin: f32) -> bool {
            let in_x = self
                .x_range
                .is_none_or(|(x0, x1)| p.x >= x0 - 4.0 - margin && p.x <= x1 + 4.0 + margin);
            in_x && p.z.abs() <= 4.5 + margin && p.y <= 10.5 + margin
        }
    }

    /// Analytical fixture 2: flat ground at `y = 0` plus a swept parabolic natural
    /// stone bridge arch spanning `x in [-14, 14]`, rising to centerline `y = 9` at
    /// `x = 0` with tube radius `2.6 m` (bridge top `y ≈ 11.6`, underside `y ≈ 6.4`).
    struct ArchSampler;

    impl ArchSampler {
        fn eval_sdf(&self, p: Vec3) -> f32 {
            let ground = p.y;
            const SEGMENTS: usize = 16;
            let curve_pt = |i: usize| -> Vec3 {
                let t = (i as f32 / SEGMENTS as f32) * 2.0 - 1.0;
                let x = t * 14.0;
                let y = 10.0 * (1.0 - t * t) - 1.0;
                Vec3::new(x, y, 0.0)
            };
            let mut min_dist = f32::INFINITY;
            for i in 0..SEGMENTS {
                let a = curve_pt(i);
                let b = curve_pt(i + 1);
                let ab = b - a;
                let t = ((p - a).dot(ab) / ab.length_squared()).clamp(0.0, 1.0);
                let q = a + ab * t;
                min_dist = min_dist.min((p - q).length());
            }
            let arch = min_dist - 2.6;
            smin(ground, arch, 1.2)
        }
    }

    impl VolumeSampler for ArchSampler {
        fn sample(&self, p: Vec3) -> IsoSample {
            let sdf = self.eval_sdf(p);
            let overhang_mask = if p.x.abs() < 14.0 && p.z.abs() < 4.0 && p.y > 2.0 && p.y < 9.0 {
                1.0
            } else {
                0.0
            };
            IsoSample {
                sdf,
                cave_interior: 0.0,
                overhang_mask,
                material_override: None,
            }
        }

        fn normal(&self, p: Vec3, eps: f32) -> Vec3 {
            central_diff_normal(|q| self.eval_sdf(q), p, eps)
        }

        fn is_3d_active(&self, p: Vec3, margin: f32) -> bool {
            p.x.abs() <= 17.5 + margin && p.z.abs() <= 4.5 + margin
        }
    }

    /// Analytical fixture 3: pure flat plane `y = height` for non-uniform reduction baseline.
    struct FlatPlaneSampler {
        height: f32,
    }

    impl VolumeSampler for FlatPlaneSampler {
        fn sample(&self, p: Vec3) -> IsoSample {
            IsoSample {
                sdf: p.y - self.height,
                ..Default::default()
            }
        }

        fn normal(&self, _p: Vec3, _eps: f32) -> Vec3 {
            Vec3::Y
        }

        fn is_3d_active(&self, _p: Vec3, _margin: f32) -> bool {
            false
        }
    }

    fn flat_terrain_spec(bounds_min: [f32; 2], bounds_max: [f32; 2], partition_size: f32, y: f32) -> TerrainSpec {
        serde_json::from_value(json!({
            "id": "vol_test",
            "seed": 11,
            "bounds": { "min": bounds_min, "max": bounds_max, "minY": -16, "maxY": 64 },
            "partitionSize": partition_size,
            "resolution": { "minEdge": 1.0, "maxEdge": 8.0, "gridStep": 1.0, "voxelSize": 0.75 },
            "modifiers": [
                { "kind": "landform", "primitive": "flat", "offsetY": y },
                {
                    "kind": "weights",
                    "rules": [
                        { "material": "rock", "minSlopeDeg": 45.0, "sharpness": 0.8 },
                        { "material": "soil", "caveInterior": true, "maxElevation": 4.0, "sharpness": 0.85 },
                        { "material": "scree", "ceiling": true, "sharpness": 0.85 }
                    ]
                }
            ]
        }))
        .expect("volumetric test spec parses")
    }

    fn verify_viz3_and_collider(part: &CookedPartition) {
        let mut bytes = Vec::new();
        part.imported.stream.write(&mut bytes);
        assert_eq!(&bytes[..4], b"VIZ3");
        let decoded_stream = Stream::read(&bytes).expect("VIZ3 stream round-trip decodes");
        let model_json = serde_json::to_vec(&part.imported.model).unwrap();
        let decoded_model: Model = serde_json::from_slice(&model_json).unwrap();
        decoded_model
            .validate(&decoded_stream)
            .expect("decoded VIZ3 model validates");
        assert!(decoded_stream.vertices.iter().all(|v| v.tangent[3] == 127));

        assert!(part.collision_triangles.len() <= MAX_COLLISION_TRIANGLES_PER_PARTITION);
        assert!(part.collision_vertices.len() <= u16::MAX as usize);
        assert_eq!(
            part.collision_triangle_surfaces.len(),
            part.collision_triangles.len()
        );
        assert!(!part.collision_surfaces.is_empty());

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
            .expect("volumetric collision Body must pass world::physics validation");
    }

    /// Find all triangle hits along a vertical line `(x, z)` returning `(hit_y, tri_normal)`.
    fn vertical_hits(part: &CookedPartition, x: f32, z: f32) -> Vec<(f32, Vec3)> {
        let anchor = Vec3::from_array(part.anchor);
        let s = &part.imported.stream;
        let mut hits = Vec::new();
        for tri in s.indices.chunks_exact(3) {
            let v0 = Vec3::from_array(s.vertices[tri[0] as usize].pos) + anchor;
            let v1 = Vec3::from_array(s.vertices[tri[1] as usize].pos) + anchor;
            let v2 = Vec3::from_array(s.vertices[tri[2] as usize].pos) + anchor;
            let cross = (v1 - v0).cross(v2 - v0);
            if cross.y.abs() < 1.0e-5 {
                continue;
            }
            // Barycentric coordinates in XZ plane.
            let denom = (v1.z - v2.z) * (v0.x - v2.x) + (v2.x - v1.x) * (v0.z - v2.z);
            if denom.abs() < 1.0e-8 {
                continue;
            }
            let w0 = ((v1.z - v2.z) * (x - v2.x) + (v2.x - v1.x) * (z - v2.z)) / denom;
            let w1 = ((v2.z - v0.z) * (x - v2.x) + (v0.x - v2.x) * (z - v2.z)) / denom;
            let w2 = 1.0 - w0 - w1;
            if w0 >= -1.0e-5 && w1 >= -1.0e-5 && w2 >= -1.0e-5 {
                let y = w0 * v0.y + w1 * v1.y + w2 * v2.y;
                hits.push((y, cross.normalize()));
            }
        }
        hits.sort_by(|a, b| a.0.total_cmp(&b.0));
        hits
    }

    #[test]
    fn ground_and_horizontal_walkable_tunnel_extracts_outward_valid_mesh() {
        let spec = flat_terrain_spec([-16.0, -16.0], [16.0, 16.0], 32.0, 10.0);
        let grid = PartitionGrid::from_spec(&spec);
        let field = TerrainField::evaluate_base(&spec).unwrap();
        let sampler = TunnelSampler {
            x_range: None,
            smooth_k: 0.35,
            wall_mat_override: Some((1, 0.9)),
        };

        let part = extract_volumetric_partition(
            &spec,
            &grid,
            &field,
            PartitionCoord { x: 0, z: 0 },
            (0.0, 13.0),
            &sampler,
            Some("tunnel_mat".into()),
            test_encode_color,
        )
        .expect("tunnel partition extracts");

        verify_viz3_and_collider(&part);

        let anchor = Vec3::from_array(part.anchor);
        let s = &part.imported.stream;

        let mut ground_verts = 0usize;
        let mut floor_verts = 0usize;
        let mut ceiling_verts = 0usize;
        let mut floor_soil_hits = 0usize;
        let mut ceiling_scree_hits = 0usize;

        for v in &s.vertices {
            let wp = Vec3::from_array(v.pos) + anchor;
            let n = decode_vertex_normal(v.normal);

            if (wp.y - 10.0).abs() < 0.3 && wp.z.abs() > 5.0 && n.y > 0.9 {
                ground_verts += 1;
            }
            if (wp.y - 2.5).abs() < 0.35 && wp.z.abs() < 2.2 && n.y > 0.85 {
                floor_verts += 1;
                // `soil` is material index 3 -> slot 3 (alpha channel).
                if v.color[3] > 140 {
                    floor_soil_hits += 1;
                }
            }
            if (wp.y - 8.5).abs() < 0.5 && wp.z.abs() < 2.2 && n.y < -0.7 {
                ceiling_verts += 1;
                // `scree` (ceiling) or `rock` (wall override) should dominate over grass (`ground`).
                if v.color[2] > 20 || v.color[1] > 140 {
                    ceiling_scree_hits += 1;
                }
            }
        }

        assert!(
            ground_verts >= 6,
            "expected ground vertices at y≈10 with normal.y > 0.9, found {ground_verts}"
        );
        assert!(
            floor_verts >= 4,
            "expected walkable tunnel floor vertices at y≈2.5 with normal.y > 0.85, found {floor_verts}"
        );
        assert!(
            ceiling_verts >= 10,
            "expected inverted tunnel ceiling vertices at y≈8.5 with normal.y < -0.7, found {ceiling_verts}"
        );
        assert!(
            floor_soil_hits > 0,
            "expected 3D cave_interior + maxElevation rule to paint tunnel floor with soil"
        );
        assert!(
            ceiling_scree_hits > 0,
            "expected 3D ceiling/override rules to shade tunnel ceiling"
        );

        // Verify a vertical column through the tunnel center `(0, 0)` pierces all
        // 3 layers cleanly: flat floor (y≈2.5, +Y), ceiling (y≈8.5, -Y), ground (y≈10, +Y).
        let center_hits = vertical_hits(&part, 0.3, 0.1);
        assert_eq!(
            center_hits.len(),
            3,
            "vertical probe through tunnel center must hit floor, ceiling, and ground: {center_hits:?}"
        );
        assert!(
            (center_hits[0].0 - 2.5).abs() < 0.2 && center_hits[0].1.y > 0.9,
            "expected flat tunnel floor at y≈2.5 (+Y), got {:?}",
            center_hits[0]
        );
        assert!(
            (center_hits[1].0 - 8.5).abs() < 0.25 && center_hits[1].1.y < -0.9,
            "expected inverted tunnel ceiling at y≈8.5 (-Y), got {:?}",
            center_hits[1]
        );
        assert!(
            (center_hits[2].0 - 10.0).abs() < 0.2 && center_hits[2].1.y > 0.9,
            "expected ground surface at y≈10.0 (+Y), got {:?}",
            center_hits[2]
        );

        // Verify EVERY visual triangle is strictly outward-oriented against sdf_grad(centroid).
        let mut min_dot = f32::INFINITY;
        for (ti, tri) in s.indices.chunks_exact(3).enumerate() {
            let v0 = Vec3::from_array(s.vertices[tri[0] as usize].pos) + anchor;
            let v1 = Vec3::from_array(s.vertices[tri[1] as usize].pos) + anchor;
            let v2 = Vec3::from_array(s.vertices[tri[2] as usize].pos) + anchor;
            let cross = (v1 - v0).cross(v2 - v0);
            let len = cross.length();
            assert!(len > 1.0e-6, "triangle {ti} is degenerate: len={len}");
            let tri_n = cross / len;
            let centroid = (v0 + v1 + v2) / 3.0;
            let grad = sampler.normal(centroid, 0.1);
            let d = tri_n.dot(grad);
            min_dot = min_dot.min(d);
            assert!(
                d > 0.5,
                "triangle {ti} at centroid {centroid:?} misaligned with sdf_grad: dot={d:.4}, tri_n={tri_n:?}, grad={grad:?}"
            );
        }
        assert!(min_dot > 0.5, "minimum outward alignment was {min_dot}");
    }

    #[test]
    fn overhead_natural_arch_extracts_solid_top_and_inverted_underside() {
        let spec = flat_terrain_spec([-20.0, -20.0], [20.0, 20.0], 40.0, 0.0);
        let grid = PartitionGrid::from_spec(&spec);
        let field = TerrainField::evaluate_base(&spec).unwrap();
        let sampler = ArchSampler;

        let part = extract_volumetric_partition(
            &spec,
            &grid,
            &field,
            PartitionCoord { x: 0, z: 0 },
            (-2.0, 15.0),
            &sampler,
            Some("arch_mat".into()),
            test_encode_color,
        )
        .expect("arch partition extracts");

        verify_viz3_and_collider(&part);

        let anchor = Vec3::from_array(part.anchor);
        let s = &part.imported.stream;

        let mut bridge_top = 0usize;
        let mut bridge_underside = 0usize;

        for v in &s.vertices {
            let wp = Vec3::from_array(v.pos) + anchor;
            let n = decode_vertex_normal(v.normal);

            if wp.x.abs() < 6.0 && wp.z.abs() < 3.0 && wp.y > 9.5 && n.y > 0.8 {
                bridge_top += 1;
            }
            if wp.x.abs() < 6.0 && wp.z.abs() < 3.0 && wp.y > 4.5 && wp.y < 8.5 && n.y < -0.7 {
                bridge_underside += 1;
            }
        }

        assert!(
            bridge_top >= 8,
            "expected solid arch bridge top with normal.y > 0.8, found {bridge_top}"
        );
        assert!(
            bridge_underside >= 8,
            "expected inverted arch underside with normal.y < -0.7, found {bridge_underside}"
        );

        // Verify a vertical column through the arch apex `(0, 0)` hits all 3 layers:
        // ground underneath (`y≈0`, +Y), arch underside (`y≈6.4`, -Y), arch top (`y≈11.6`, +Y).
        let apex_hits = vertical_hits(&part, 0.2, 0.1);
        assert_eq!(
            apex_hits.len(),
            3,
            "vertical probe through arch apex must hit ground, arch underside, and arch top: {apex_hits:?}"
        );
        assert!(
            apex_hits[0].0.abs() < 0.2 && apex_hits[0].1.y > 0.9,
            "expected walkable ground under arch at y≈0 (+Y), got {:?}",
            apex_hits[0]
        );
        assert!(
            (apex_hits[1].0 - 6.4).abs() < 0.5 && apex_hits[1].1.y < -0.7,
            "expected inverted arch underside at y≈6.4 (-Y), got {:?}",
            apex_hits[1]
        );
        assert!(
            (apex_hits[2].0 - 11.6).abs() < 0.5 && apex_hits[2].1.y > 0.8,
            "expected solid arch bridge top at y≈11.6 (+Y), got {:?}",
            apex_hits[2]
        );

        // Confirm every triangle on the arch + ground mesh is outward-oriented.
        for (ti, tri) in s.indices.chunks_exact(3).enumerate() {
            let v0 = Vec3::from_array(s.vertices[tri[0] as usize].pos) + anchor;
            let v1 = Vec3::from_array(s.vertices[tri[1] as usize].pos) + anchor;
            let v2 = Vec3::from_array(s.vertices[tri[2] as usize].pos) + anchor;
            let tri_n = (v1 - v0).cross(v2 - v0).normalize();
            let centroid = (v0 + v1 + v2) / 3.0;
            let grad = sampler.normal(centroid, 0.1);
            let d = tri_n.dot(grad);
            assert!(
                d > 0.5,
                "arch triangle {ti} at {centroid:?} bad outward alignment: dot={d:.4}"
            );
        }
    }

    #[test]
    fn adjacent_volumetric_partitions_match_boundary_seam_and_are_bit_deterministic() {
        let spec = flat_terrain_spec([-32.0, -16.0], [32.0, 16.0], 32.0, 10.0);
        let grid = PartitionGrid::from_spec(&spec);
        assert_eq!((grid.cols, grid.rows), (2, 1));
        let field = TerrainField::evaluate_base(&spec).unwrap();
        let sampler = TunnelSampler {
            x_range: Some((-18.0, 18.0)),
            smooth_k: 0.35,
            wall_mat_override: None,
        };

        let left_a = extract_volumetric_partition(
            &spec,
            &grid,
            &field,
            PartitionCoord { x: 0, z: 0 },
            (0.0, 13.0),
            &sampler,
            Some("seam_mat".into()),
            test_encode_color,
        )
        .unwrap();
        let left_b = extract_volumetric_partition(
            &spec,
            &grid,
            &field,
            PartitionCoord { x: 0, z: 0 },
            (0.0, 13.0),
            &sampler,
            Some("seam_mat".into()),
            test_encode_color,
        )
        .unwrap();
        let right = extract_volumetric_partition(
            &spec,
            &grid,
            &field,
            PartitionCoord { x: 1, z: 0 },
            (0.0, 13.0),
            &sampler,
            Some("seam_mat".into()),
            test_encode_color,
        )
        .unwrap();

        // Bit-identical determinism across repeated extractions.
        let mut bytes_a = Vec::new();
        let mut bytes_b = Vec::new();
        left_a.imported.stream.write(&mut bytes_a);
        left_b.imported.stream.write(&mut bytes_b);
        assert_eq!(bytes_a, bytes_b, "volumetric extraction must be bit-deterministic");

        let collect_seam_x0 = |part: &CookedPartition| -> Vec<([f32; 3], [i8; 4], [i8; 4])> {
            let mut pts: Vec<([f32; 3], [i8; 4], [i8; 4])> = part
                .imported
                .stream
                .vertices
                .iter()
                .filter_map(|v| {
                    let wp = [
                        v.pos[0] + part.anchor[0],
                        v.pos[1] + part.anchor[1],
                        v.pos[2] + part.anchor[2],
                    ];
                    if wp[0].abs() < 1.0e-3 {
                        Some((wp, v.normal, v.tangent))
                    } else {
                        None
                    }
                })
                .collect();
            pts.sort_by(|a, b| {
                a.0[2]
                    .total_cmp(&b.0[2])
                    .then_with(|| a.0[1].total_cmp(&b.0[1]))
            });
            pts
        };

        let seam_left = collect_seam_x0(&left_a);
        let seam_right = collect_seam_x0(&right);
        assert!(
            seam_left.len() >= 20,
            "expected dense boundary vertices along x=0 seam including cave mouth, got {}",
            seam_left.len()
        );
        assert_eq!(
            seam_left.len(),
            seam_right.len(),
            "neighboring partitions must emit identical seam vertex counts at x=0"
        );

        let mut saw_cave_floor_seam = false;
        let mut saw_cave_ceiling_seam = false;
        let mut saw_inactive_ground_seam = false;

        for (i, ((pa, na, ta), (pb, nb, tb))) in seam_left.iter().zip(seam_right.iter()).enumerate()
        {
            assert!(
                pa[0].abs() < 1.0e-5 && pb[0].abs() < 1.0e-5,
                "seam vertex {i} must snap strictly to x=0: {pa:?} vs {pb:?}"
            );
            for axis in 0..3 {
                assert!(
                    (pa[axis] - pb[axis]).abs() < 1.0e-5,
                    "seam vertex {i} axis {axis} mismatch: {pa:?} vs {pb:?}"
                );
            }
            assert_eq!(na, nb, "seam vertex {i} normal mismatch");
            assert_eq!(ta, tb, "seam vertex {i} tangent mismatch");

            if (pa[1] - 2.5).abs() < 0.35 && pa[2].abs() < 2.5 {
                saw_cave_floor_seam = true;
            }
            if (pa[1] - 8.5).abs() < 0.5 && pa[2].abs() < 2.5 {
                saw_cave_ceiling_seam = true;
            }
            if pa[2].abs() > 10.0 {
                // Non-3D-active perimeter column must snap bit-for-bit to `field.sample_height`.
                let hf_y = field.sample_height(0.0, pa[2]);
                assert!(
                    (pa[1] - hf_y).abs() < 1.0e-5,
                    "inactive perimeter vertex must snap to field.sample_height ({hf_y}), got {}",
                    pa[1]
                );
                saw_inactive_ground_seam = true;
            }
        }

        assert!(saw_cave_floor_seam, "x=0 seam must cover cave floor");
        assert!(saw_cave_ceiling_seam, "x=0 seam must cover cave ceiling");
        assert!(
            saw_inactive_ground_seam,
            "x=0 seam must snap inactive perimeter ground columns to field height"
        );

        // Also verify global Y-lattice alignment: even when the right partition has
        // a wider elevation span `(-2.0, 18.0)`, the shared `x = 0` seam remains bit-identical!
        let right_tall = extract_volumetric_partition(
            &spec,
            &grid,
            &field,
            PartitionCoord { x: 1, z: 0 },
            (-2.0, 18.0),
            &sampler,
            Some("seam_mat".into()),
            test_encode_color,
        )
        .unwrap();
        let seam_right_tall = collect_seam_x0(&right_tall);
        assert_eq!(
            seam_left.len(),
            seam_right_tall.len(),
            "global Y lattice must match seam counts across different partition y_ranges"
        );
        for ((pa, na, _), (pb, nb, _)) in seam_left.iter().zip(seam_right_tall.iter()) {
            for axis in 0..3 {
                assert!(
                    (pa[axis] - pb[axis]).abs() < 1.0e-5,
                    "different y_range seam mismatch: {pa:?} vs {pb:?}"
                );
            }
            assert_eq!(na, nb);
        }

        // Verify Z-boundary seam `(0,0) ↔ (0,1)` along `z = 0.0` as well.
        let z_spec = flat_terrain_spec([-16.0, -32.0], [16.0, 32.0], 32.0, 10.0);
        let z_grid = PartitionGrid::from_spec(&z_spec);
        let z_field = TerrainField::evaluate_base(&z_spec).unwrap();
        let p_back = extract_volumetric_partition(
            &z_spec,
            &z_grid,
            &z_field,
            PartitionCoord { x: 0, z: 0 },
            (0.0, 13.0),
            &sampler,
            None,
            test_encode_color,
        )
        .unwrap();
        let p_front = extract_volumetric_partition(
            &z_spec,
            &z_grid,
            &z_field,
            PartitionCoord { x: 0, z: 1 },
            (0.0, 13.0),
            &sampler,
            None,
            test_encode_color,
        )
        .unwrap();
        let collect_seam_z0 = |part: &CookedPartition| -> Vec<[f32; 3]> {
            let mut pts: Vec<[f32; 3]> = part
                .imported
                .stream
                .vertices
                .iter()
                .filter_map(|v| {
                    let wp = [
                        v.pos[0] + part.anchor[0],
                        v.pos[1] + part.anchor[1],
                        v.pos[2] + part.anchor[2],
                    ];
                    (wp[2].abs() < 1.0e-3).then_some(wp)
                })
                .collect();
            pts.sort_by(|a, b| a[0].total_cmp(&b[0]).then_with(|| a[1].total_cmp(&b[1])));
            pts
        };
        let z_seam_a = collect_seam_z0(&p_back);
        let z_seam_b = collect_seam_z0(&p_front);
        assert!(!z_seam_a.is_empty());
        assert_eq!(z_seam_a.len(), z_seam_b.len());
        for (pa, pb) in z_seam_a.iter().zip(z_seam_b.iter()) {
            for axis in 0..3 {
                assert!(
                    (pa[axis] - pb[axis]).abs() < 1.0e-5,
                    "Z seam mismatch: {pa:?} vs {pb:?}"
                );
            }
        }
    }

    #[test]
    fn non_uniform_adaptive_reduction_collapses_flat_plains_while_preserving_curved_features() {
        let mut flat_spec = flat_terrain_spec([-32.0, -32.0], [32.0, 32.0], 64.0, 5.0);
        flat_spec.resolution = crate::schema::ResolutionSpec::Custom {
            min_edge: 1.0,
            max_edge: 12.0,
            grid_step: 1.0,
            voxel_size: 1.0,
        };
        let grid = PartitionGrid::from_spec(&flat_spec);
        let flat_field = TerrainField::evaluate_base(&flat_spec).unwrap();
        let flat_part = extract_volumetric_partition(
            &flat_spec,
            &grid,
            &flat_field,
            PartitionCoord { x: 0, z: 0 },
            (0.0, 12.0),
            &FlatPlaneSampler { height: 5.0 },
            None,
            test_encode_color,
        )
        .unwrap();

        assert!(
            flat_part.triangle_count < flat_part.raw_triangle_count / 4,
            "flat volumetric region must collapse aggressively: {} vs raw {}",
            flat_part.triangle_count,
            flat_part.raw_triangle_count
        );
        verify_viz3_and_collider(&flat_part);

        // Now extract a high-resolution curved arch + Remesh modifier and confirm
        // curved geometry preserves detail while collision stays <= MAX_COLLISION_TRIANGLES_PER_PARTITION tris & <= u16::MAX verts.
        let arch_spec: TerrainSpec = serde_json::from_value(json!({
            "id": "adaptive_arch",
            "seed": 3,
            "bounds": { "min": [-24, -24], "max": [24, 24], "minY": -8, "maxY": 32 },
            "partitionSize": 48,
            "resolution": "final",
            "modifiers": [
                { "kind": "landform", "primitive": "flat", "offsetY": 0.0 },
                { "kind": "remesh", "minEdge": 0.75, "maxEdge": 8.0, "curvatureWeight": 0.7 }
            ]
        }))
        .unwrap();
        let arch_grid = PartitionGrid::from_spec(&arch_spec);
        let arch_field = TerrainField::evaluate_base(&arch_spec).unwrap();
        let arch_part = extract_volumetric_partition(
            &arch_spec,
            &arch_grid,
            &arch_field,
            PartitionCoord { x: 0, z: 0 },
            (-2.0, 15.0),
            &ArchSampler,
            None,
            test_encode_color,
        )
        .unwrap();

        // Overall partition simplifies the flat ground around the arch while keeping curved arch detail.
        assert!(
            arch_part.triangle_count < arch_part.raw_triangle_count,
            "arch partition should adaptively reduce surrounding flat ground: {} vs raw {}",
            arch_part.triangle_count,
            arch_part.raw_triangle_count
        );
        assert!(
            arch_part.triangle_count > flat_part.triangle_count,
            "curved arch ({}) should retain substantially more triangles than pure flat plane ({})",
            arch_part.triangle_count,
            flat_part.triangle_count
        );
        assert!(
            arch_part.collision_triangles.len() <= MAX_COLLISION_TRIANGLES_PER_PARTITION,
            "collision triangles {} must be <= {MAX_COLLISION_TRIANGLES_PER_PARTITION}",
            arch_part.collision_triangles.len()
        );
        assert!(
            arch_part.collision_vertices.len() <= u16::MAX as usize,
            "collision vertices {} must fit in u16",
            arch_part.collision_vertices.len()
        );
        verify_viz3_and_collider(&arch_part);
    }

    #[test]
    fn volumetric_3d_weights_evaluate_ceilings_slopes_elevation_and_overrides() {
        let spec: TerrainSpec = serde_json::from_value(json!({
            "id": "six_mat_cave",
            "seed": 5,
            "bounds": { "min": [-16, -16], "max": [16, 16], "minY": -8, "maxY": 32 },
            "partitionSize": 32,
            "resolution": { "minEdge": 1.0, "maxEdge": 4.0, "gridStep": 1.0, "voxelSize": 0.75 },
            "materials": [
                { "id": "grass", "surface": "grass", "color": "#4f6f3c" },
                { "id": "cliff_rock", "surface": "stone", "color": "#666666" },
                { "id": "cave_floor", "surface": "gravel", "color": "#7b6c5c" },
                { "id": "ceiling_slate", "surface": "slate", "color": "#45484f" },
                { "id": "mineral_vein", "surface": "metal", "color": "#99aacc" },
                { "id": "unused_snow", "surface": "snow", "color": "#eef4ff" }
            ],
            "modifiers": [
                { "kind": "landform", "primitive": "flat", "offsetY": 10.0 },
                {
                    "kind": "weights",
                    "rules": [
                        { "material": "cliff_rock", "minSlopeDeg": 60.0, "sharpness": 0.9 },
                        { "material": "cave_floor", "caveInterior": true, "maxElevation": 3.5, "sharpness": 0.9 },
                        { "material": "ceiling_slate", "ceiling": true, "sharpness": 0.9 }
                    ]
                }
            ]
        }))
        .unwrap();

        let grid = PartitionGrid::from_spec(&spec);
        let field = TerrainField::evaluate_base(&spec).unwrap();
        let sampler = TunnelSampler {
            x_range: None,
            smooth_k: 0.35,
            wall_mat_override: Some((4, 1.0)), // mineral_vein on cave walls above y=3.2
        };

        let part = extract_volumetric_partition(
            &spec,
            &grid,
            &field,
            PartitionCoord { x: 0, z: 0 },
            (0.0, 13.0),
            &sampler,
            None,
            test_encode_color,
        )
        .unwrap();

        verify_viz3_and_collider(&part);

        // Top-4 material selection must drop unused_snow (index 5) and keep indices sorted.
        assert!(part.slot_indices.windows(2).all(|w| w[0] < w[1]));
        assert!(
            !part.slot_indices.contains(&5),
            "unused_snow should not enter top-4 slots: {:?}",
            part.slot_indices
        );
        assert!(
            part.slot_indices.contains(&0) && part.slot_indices.contains(&4),
            "dominant surface grass (0) and wall override mineral_vein (4) must be selected: {:?}",
            part.slot_indices
        );
        // Physical collision surface palette must include both exterior grass and cave materials.
        assert!(
            part.collision_surfaces.iter().any(|s| s == "grass")
                && part.collision_surfaces.iter().any(|s| s == "metal" || s == "gravel"),
            "collision surfaces should reflect 3D cave materials: {:?}",
            part.collision_surfaces
        );
    }

    #[test]
    fn volumetric_extraction_exceeds_legacy_64_xz_and_96_y_cell_caps() {
        // Verify cell budgets exceed legacy 64 XZ and 96 Y caps up to 256.
        assert_eq!(vol_axis_cells(128.0, 1.0), 128);
        assert_eq!(vol_axis_cells(512.0, 1.0), MAX_VOL_XZ_CELLS);
        let (ys_256, _) = build_canonical_y_axis(0.0, 200.0, 1.0);
        assert_eq!(ys_256.len() - 1, 200);
        let (ys_clamped, _) = build_canonical_y_axis(0.0, 600.0, 1.0);
        assert!(ys_clamped.len() - 1 <= MAX_VOL_Y_CELLS && ys_clamped.len() - 1 > 96);

        // Extract an actual volumetric partition with 72 XZ cells (> 64) and 104 Y cells (> 96).
        let spec: TerrainSpec = serde_json::from_value(json!({
            "id": "high_res_vol_cave",
            "seed": 19,
            "bounds": { "min": [-36, -36], "max": [36, 36], "minY": -20, "maxY": 60 },
            "partitionSize": 72,
            "resolution": { "minEdge": 1.0, "maxEdge": 6.0, "gridStep": 1.0, "voxelSize": 0.25 },
            "modifiers": [
                { "kind": "landform", "primitive": "flat", "offsetY": 10.0 }
            ]
        }))
        .unwrap();
        let grid = PartitionGrid::from_spec(&spec);
        let field = TerrainField::evaluate_base(&spec).unwrap();
        let sampler = TunnelSampler {
            x_range: None,
            smooth_k: 0.35,
            wall_mat_override: None,
        };
        let (ys_check, _) = build_canonical_y_axis(-4.0, 22.0, 0.25);
        assert_eq!(ys_check.len() - 1, 104, "expected > 96 Y cells");

        let part = extract_volumetric_partition(
            &spec,
            &grid,
            &field,
            PartitionCoord { x: 0, z: 0 },
            (-4.0, 22.0),
            &sampler,
            None,
            test_encode_color,
        )
        .expect("volumetric extraction with 72x104x72 cells succeeds");
        verify_viz3_and_collider(&part);
        // 72x72 surface grid alone produces > 10,000 raw tris (above 64x64*2 = 8192).
        assert!(
            part.raw_triangle_count > 64 * 64 * 2,
            "expected raw triangles above legacy 64x64 budget, got {}",
            part.raw_triangle_count
        );
    }
}
