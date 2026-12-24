//! Self-solving agent-native gameplay constraint modifiers for Partitioned 3D
//! Mesh Terrain (`Pad`, `Road`, `River`, and `Lake`).
//!
//! All constraint solvers are strictly deterministic (zero `HashMap` iteration,
//! deterministic tie-breakers everywhere) and emit rich structured telemetry
//! (`ConstraintReport`) so AI agents and tooling can verify gameplay compliance
//! (balanced earthwork, flat pads, grade-compliant switchback roads, strictly
//! monotonic downhill rivers, and shoreline-graded lakes).

use crate::field::{TerrainField, region_signed_distance};
use crate::schema::{
    LakeModifier, PadModifier, RegionShape, RiverModifier, RiverSource, RoadModifier,
    SpatialAnchor, TerrainModifier, TerrainSpec,
};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BinaryHeap};

/// Maximum per-axis resolution for the road A* navigation grid (`<= 1024 × 1024`).
pub const MAX_ROAD_NAV_AXIS: usize = 1024;

/// Tolerance added to `road.max_grade` when determining `RoadReport::compliant`.
const ROAD_GRADE_COMPLIANCE_EPS: f32 = 0.005;

/// Minimum downhill drop per station (in metres) enforced when `river.monotonic == true`.
const RIVER_MONOTONIC_STEP_DROP: f32 = 1e-4;

/// 8 compass neighbor offsets `(dx, dz)` in deterministic order.
const NEIGHBORS_8: [(isize, isize); 8] = [
    (-1, 0),
    (1, 0),
    (0, -1),
    (0, 1),
    (-1, -1),
    (1, -1),
    (-1, 1),
    (1, 1),
];

/// Primitive directional moves for slope-aware road A*: isotropic coverage
/// across all 360° (max angular gap <= 4.5° in every octant) including 8-neighbor,
/// 16-neighbor knight moves, and shallow contour traverses down to 3.6° so steep
/// slopes at *any* compass angle admit strictly grade-compliant switchbacks.
const ROAD_NAV_DIRS: &[(i32, i32)] = &[
    // Cardinal (0°)
    (1, 0),
    (-1, 0),
    (0, 1),
    (0, -1),
    // Diagonal (45°)
    (1, 1),
    (1, -1),
    (-1, 1),
    (-1, -1),
    // Knight moves (26.6°)
    (2, 1),
    (2, -1),
    (-2, 1),
    (-2, -1),
    (1, 2),
    (1, -2),
    (-1, 2),
    (-1, -2),
    // Ring 3 (18.4°, 33.7°)
    (3, 1),
    (3, -1),
    (-3, 1),
    (-3, -1),
    (1, 3),
    (1, -3),
    (-1, 3),
    (-1, -3),
    (3, 2),
    (3, -2),
    (-3, 2),
    (-3, -2),
    (2, 3),
    (2, -3),
    (-2, 3),
    (-2, -3),
    // Ring 4 (14.0°, 36.9°)
    (4, 1),
    (4, -1),
    (-4, 1),
    (-4, -1),
    (1, 4),
    (1, -4),
    (-1, 4),
    (-1, -4),
    (4, 3),
    (4, -3),
    (-4, 3),
    (-4, -3),
    (3, 4),
    (3, -4),
    (-3, 4),
    (-3, -4),
    // Ring 5 (11.3°, 21.8°, 31.0°, 38.7°)
    (5, 1),
    (5, -1),
    (-5, 1),
    (-5, -1),
    (1, 5),
    (1, -5),
    (-1, 5),
    (-1, -5),
    (5, 2),
    (5, -2),
    (-5, 2),
    (-5, -2),
    (2, 5),
    (2, -5),
    (-2, 5),
    (-2, -5),
    (5, 3),
    (5, -3),
    (-5, 3),
    (-5, -3),
    (3, 5),
    (3, -5),
    (-3, 5),
    (-3, -5),
    (5, 4),
    (5, -4),
    (-5, 4),
    (-5, -4),
    (4, 5),
    (4, -5),
    (-4, 5),
    (-4, -5),
    // Fine diagonal near 41.2° and shallow contour traverses (8.1°, 6.3°, 4.8°, 3.6°)
    (8, 7),
    (8, -7),
    (-8, 7),
    (-8, -7),
    (7, 8),
    (7, -8),
    (-7, 8),
    (-7, -8),
    (7, 1),
    (7, -1),
    (-7, 1),
    (-7, -1),
    (1, 7),
    (1, -7),
    (-1, 7),
    (-1, -7),
    (9, 1),
    (9, -1),
    (-9, 1),
    (-9, -1),
    (1, 9),
    (1, -9),
    (-1, 9),
    (-1, -9),
    (12, 1),
    (12, -1),
    (-12, 1),
    (-12, -1),
    (1, 12),
    (1, -12),
    (-1, 12),
    (-1, -12),
    (16, 1),
    (16, -1),
    (-16, 1),
    (-16, -1),
    (1, 16),
    (1, -16),
    (-1, 16),
    (-1, -16),
];

// ---------------------------------------------------------------------------
// Telemetry Reports & Stateful Context
// ---------------------------------------------------------------------------

/// Aggregated telemetry produced by all gameplay constraint modifiers in a stack.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ConstraintReport {
    pub pads: Vec<PadReport>,
    pub roads: Vec<RoadReport>,
    pub rivers: Vec<RiverReport>,
    pub lakes: Vec<LakeReport>,
}

/// Telemetry for an applied [`PadModifier`].
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PadReport {
    pub id: String,
    pub center: [f32; 2],
    pub elevation: f32,
    pub area_m2: f32,
    pub cut_volume_m3: f32,
    pub fill_volume_m3: f32,
    pub max_interior_slope_deg: f32,
}

/// Telemetry for an applied [`RoadModifier`].
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RoadReport {
    pub id: String,
    pub from: [f32; 2],
    pub to: [f32; 2],
    pub width: f32,
    pub length_m: f32,
    pub max_grade_allowed: f32,
    pub max_grade_observed: f32,
    pub mean_grade: f32,
    pub compliant: bool,
    pub switchback_count: usize,
    pub cut_volume_m3: f32,
    pub fill_volume_m3: f32,
    /// Sampled 3D road centerline `[x, y, z]` along the carved terrain surface.
    pub centerline: Vec<[f32; 3]>,
}

/// Telemetry for an applied [`RiverModifier`].
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RiverReport {
    pub id: String,
    pub channel_count: usize,
    pub total_length_m: f32,
    pub min_bed_y: f32,
    pub max_bed_y: f32,
    pub cut_volume_m3: f32,
    pub monotonic_verified: bool,
    /// Primary channel water surface polyline `[x, y, z]` (`y = bed_y + depth * 0.65`)
    /// exported for downstream `pe-ocean` / `pe-fluids` ribbon synthesis.
    pub water_surface: Vec<[f32; 3]>,
    /// Water surface polylines for all carved channels (multi-channel `AutoFlow`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub channels: Vec<Vec<[f32; 3]>>,
}

/// Telemetry for an applied [`LakeModifier`].
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LakeReport {
    pub id: String,
    pub water_y: f32,
    pub depth: f32,
    pub area_m2: f32,
    pub center: [f32; 2],
}

/// Recorded material override stamp applied by a constraint modifier so callers
/// can optionally re-apply constraint materials after global `Weights` rules.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MaterialStamp {
    pub cell_idx: usize,
    pub material_idx: usize,
    pub alpha: f32,
}

/// Mutable state threaded across gameplay constraint modifiers during stack evaluation.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ConstraintState {
    /// Resolved pad centers `[x, z]` and flattened elevations `y`, keyed by pad `id`.
    pub pads: BTreeMap<String, ([f32; 2], f32)>,
    /// Per-cell road corridor exclusion mask (`1.0` inside roadbed, tapering across
    /// `clearance_margin`, `0.0` outside) matching `field.len()`.
    pub road_exclusion_mask: Vec<f32>,
    /// Per-cell lock marking already-flattened pad interiors so downstream roads
    /// connecting into a pad meet it flush without trenching across its flat floor.
    #[serde(default)]
    pub pad_interior: Vec<bool>,
    /// Structured reports for all applied `Pad`, `Road`, `River`, and `Lake` modifiers.
    pub report: ConstraintReport,
    /// Ordered per-cell material stamps emitted by constraint modifiers.
    pub material_stamps: Vec<MaterialStamp>,
}

impl ConstraintState {
    /// Create a fresh [`ConstraintState`] pre-sized for `cell_count` field samples.
    pub fn new(cell_count: usize) -> Self {
        Self {
            pads: BTreeMap::new(),
            road_exclusion_mask: vec![0.0; cell_count],
            pad_interior: vec![false; cell_count],
            report: ConstraintReport::default(),
            material_stamps: Vec::new(),
        }
    }

    /// Create a fresh [`ConstraintState`] pre-sized for `field`.
    pub fn for_field(field: &TerrainField) -> Self {
        Self::new(field.len())
    }

    /// Ensure per-cell masks match `cell_count`, growing or reallocating if needed.
    pub fn ensure_mask_len(&mut self, cell_count: usize) {
        if self.road_exclusion_mask.len() != cell_count {
            self.road_exclusion_mask.resize(cell_count, 0.0);
        }
        if self.pad_interior.len() != cell_count {
            self.pad_interior.resize(cell_count, false);
        }
    }

    /// Resolve a [`SpatialAnchor`] into a world `[x, z]` point, checking previously
    /// solved pads in `self.pads` first, then semantic regions in `spec`.
    pub fn resolve_anchor(&self, spec: &TerrainSpec, anchor: &SpatialAnchor) -> Result<[f32; 2]> {
        match anchor {
            SpatialAnchor::Point(p) => {
                ensure!(
                    p[0].is_finite() && p[1].is_finite(),
                    "spatial anchor point must be finite"
                );
                Ok(*p)
            }
            SpatialAnchor::Named(name) => {
                if let Some((center, _elev)) = self.pads.get(name) {
                    return Ok(*center);
                }
                if let Some(region) = spec.region(name) {
                    return Ok(region.shape.center_xz());
                }
                bail!("unknown spatial anchor {name:?}: not found in solved pads or spec regions")
            }
        }
    }

    /// Re-apply all recorded constraint material stamps onto `field.weights` (for
    /// example after running global `Weights` biome rules).
    pub fn reapply_materials(&self, field: &mut TerrainField) {
        for stamp in &self.material_stamps {
            blend_cell_material(field, stamp.cell_idx, stamp.material_idx, stamp.alpha);
        }
    }
}

// ---------------------------------------------------------------------------
// 1. Pad Modifier
// ---------------------------------------------------------------------------

/// Flatten a building/landing pad with balanced cut/fill elevation (or explicit
/// target elevation), cubic-smoothstep slope-capped retaining skirts, exact
/// earthwork volumes, and optional material stamping.
pub fn apply_pad(
    field: &mut TerrainField,
    spec: &TerrainSpec,
    pad: &PadModifier,
    state: &mut ConstraintState,
) -> Result<PadReport> {
    ensure!(
        !field.is_empty() && field.cols >= 2 && field.rows >= 2,
        "pad {:?}: terrain field is empty",
        pad.id
    );
    state.ensure_mask_len(field.len());

    let shape = resolve_shape(&pad.shape, &pad.region, spec, &format!("pad {:?}", pad.id))?;
    let mat_idx = resolve_optional_material(&pad.material, spec, &format!("pad {:?}", pad.id))?;
    let center = shape.center_xz();
    let (lo, hi) = shape.aabb_xz();

    let bounds = field.bounds;
    let step_x = field.step_x;
    let step_z = field.step_z;
    let max_step = step_x.max(step_z);
    let cell_area = step_x * step_z;

    let skirt_width = pad.skirt_width.max(0.0);
    let tan_slope = pad.skirt_slope_deg.clamp(5.0, 85.0).to_radians().tan();

    // First scan cells inside the shape AABB to compute balanced cut/fill mean
    // elevation and interior area.
    let (in_ix0, in_ix1, in_iz0, in_iz1) = aabb_to_grid_range(field, lo, hi, max_step);
    let mut interior_sum = 0.0f64;
    let mut interior_count = 0usize;
    for iz in in_iz0..=in_iz1 {
        for ix in in_ix0..=in_ix1 {
            let [wx, wz] = field.cell_world_xz(ix, iz);
            let sd = region_signed_distance(shape, wx, wz);
            if sd <= 0.0 {
                interior_sum += field.heights[field.index(ix, iz)] as f64;
                interior_count += 1;
            }
        }
    }

    let target_y = match pad.elevation {
        Some(y) => y.clamp(bounds.min_y, bounds.max_y),
        None => {
            if interior_count > 0 {
                ((interior_sum / interior_count as f64) as f32).clamp(bounds.min_y, bounds.max_y)
            } else {
                field
                    .sample_height(center[0], center[1])
                    .clamp(bounds.min_y, bounds.max_y)
            }
        }
    };

    // Estimate maximum skirt reach needed so steep retaining slopes daylight
    // smoothly without a sudden vertical step at `sd == skirt_width`.
    let nominal_pad = skirt_width + 2.0 * max_step;
    let (scan_ix0, scan_ix1, scan_iz0, scan_iz1) = aabb_to_grid_range(field, lo, hi, nominal_pad);
    let mut max_edge_dh = 0.0f32;
    for iz in scan_iz0..=scan_iz1 {
        for ix in scan_ix0..=scan_ix1 {
            let [wx, wz] = field.cell_world_xz(ix, iz);
            let sd = region_signed_distance(shape, wx, wz);
            if sd >= 0.0 && sd <= skirt_width + max_step {
                let dh = (field.heights[field.index(ix, iz)] - target_y).abs();
                if dh > max_edge_dh {
                    max_edge_dh = dh;
                }
            }
        }
    }
    let daylight_reach = if tan_slope > 1e-4 {
        (max_edge_dh / tan_slope).min(skirt_width * 3.0 + 32.0)
    } else {
        skirt_width
    };
    let outer_reach = skirt_width.max(daylight_reach);
    let (ix0, ix1, iz0, iz1) = aabb_to_grid_range(field, lo, hi, outer_reach + 2.0 * max_step);

    let mut cut_volume_m3 = 0.0f64;
    let mut fill_volume_m3 = 0.0f64;
    let mut interior_cells: Vec<(usize, usize)> = Vec::with_capacity(interior_count);

    let mat_feather = (skirt_width * 0.25).min(2.0 * max_step);

    for iz in iz0..=iz1 {
        for ix in ix0..=ix1 {
            let [wx, wz] = field.cell_world_xz(ix, iz);
            let sd = region_signed_distance(shape, wx, wz);
            if sd > outer_reach {
                continue;
            }
            let idx = field.index(ix, iz);
            let old_h = field.heights[idx];

            let new_h = if sd <= 0.0 {
                interior_cells.push((ix, iz));
                state.pad_interior[idx] = true;
                target_y
            } else {
                let max_dh = sd * tan_slope;
                let blend_h = if skirt_width > 1e-5 && sd < skirt_width {
                    let t = smoothstep(0.0, skirt_width, sd);
                    target_y + (old_h - target_y) * t
                } else {
                    old_h
                };
                let capped = blend_h.clamp(target_y - max_dh, target_y + max_dh);
                if sd <= skirt_width {
                    capped
                } else {
                    // Gently release any remaining slope cap in the outer tail if
                    // `daylight_reach` was capped.
                    let release = smoothstep(outer_reach * 0.85, outer_reach, sd);
                    capped + (old_h - capped) * release
                }
            }
            .clamp(bounds.min_y, bounds.max_y);

            field.heights[idx] = new_h;
            let delta = old_h - new_h;
            if delta > 0.0 {
                cut_volume_m3 += (delta as f64) * (cell_area as f64);
            } else if delta < 0.0 {
                fill_volume_m3 += ((-delta) as f64) * (cell_area as f64);
            }

            if let Some(m_idx) = mat_idx {
                let alpha = if sd <= 0.0 {
                    1.0
                } else if mat_feather > 1e-4 && sd < mat_feather {
                    1.0 - smoothstep(0.0, mat_feather, sd)
                } else {
                    0.0
                };
                if alpha > 1e-4 {
                    stamp_material(field, state, idx, m_idx, alpha);
                }
            }
        }
    }

    field.recompute_derivatives();

    // Measure max slope across strictly interior cells (those whose 4 cardinal
    // neighbors are also inside `sd <= 0.0`), falling back to all `sd <= 0.0`
    // cells if the pad is narrower than 3 grid cells.
    let mut strict_max_slope = 0.0f32;
    let mut strict_count = 0usize;
    let mut all_max_slope = 0.0f32;

    for &(ix, iz) in &interior_cells {
        let idx = field.index(ix, iz);
        let s = field.slope_deg[idx];
        all_max_slope = all_max_slope.max(s);
        let strictly_inside = ix > 0
            && ix + 1 < field.cols
            && iz > 0
            && iz + 1 < field.rows
            && [
                (ix - 1, iz),
                (ix + 1, iz),
                (ix, iz - 1),
                (ix, iz + 1),
            ]
            .into_iter()
            .all(|(nx, nz)| {
                let [nwx, nwz] = field.cell_world_xz(nx, nz);
                region_signed_distance(shape, nwx, nwz) <= 0.0
            });
        if strictly_inside {
            strict_max_slope = strict_max_slope.max(s);
            strict_count += 1;
        }
    }

    let max_interior_slope_deg = if strict_count > 0 {
        strict_max_slope
    } else {
        all_max_slope
    };

    let area_m2 = interior_cells.len() as f32 * cell_area;
    state.pads.insert(pad.id.clone(), (center, target_y));

    let report = PadReport {
        id: pad.id.clone(),
        center,
        elevation: target_y,
        area_m2,
        cut_volume_m3: cut_volume_m3 as f32,
        fill_volume_m3: fill_volume_m3 as f32,
        max_interior_slope_deg,
    };
    state.report.pads.push(report.clone());
    Ok(report)
}

// ---------------------------------------------------------------------------
// 2. Road Modifier (Slope-Aware Grade-Constrained A* Auto-Switchbacks)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AStarNode {
    f_bits: u32,
    g_bits: u32,
    state: usize,
}

impl Ord for AStarNode {
    fn cmp(&self, other: &Self) -> Ordering {
        // Min-heap via reverse ordering; deterministic tie-break on g_bits then state index.
        other
            .f_bits
            .cmp(&self.f_bits)
            .then_with(|| other.g_bits.cmp(&self.g_bits))
            .then_with(|| other.state.cmp(&self.state))
    }
}

impl PartialOrd for AStarNode {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Quantize a non-zero 2D step `(dx, dz)` into one of 8 compass octants (`0..8`)
/// so heading-aware A* can penalize unnecessary switchbacks and forbid zero-radius
/// knife-edge reversals that would cause parallel roadbeds to overlap.
#[inline]
fn heading_octant(dx: i32, dz: i32) -> usize {
    let angle = (dz as f32).atan2(dx as f32);
    let oct = ((angle + std::f32::consts::PI) / std::f32::consts::FRAC_PI_4 + 0.5).floor() as i32;
    (oct.rem_euclid(8)) as usize
}

/// Shortest angular difference in octant steps (`0..=4`, where `4` = 180° reversal).
#[inline]
fn octant_diff(a: usize, b: usize) -> usize {
    let d = a.abs_diff(b);
    d.min(8 - d)
}

struct NavGrid {
    bounds_min: [f32; 2],
    bounds_max: [f32; 2],
    cols: usize,
    rows: usize,
    step_x: f32,
    step_z: f32,
    heights: Vec<f32>,
}

impl NavGrid {
    fn build(field: &TerrainField, road_width: f32) -> Self {
        let bounds = field.bounds;
        let min_span = bounds.width().min(bounds.depth());
        let min_axis_step = (min_span / 28.0).max(0.5);
        // Size nav cells around `0.55 * road_width` so curved switchback turns
        // separate parallel roadbeds cleanly while keeping hairpin X-advance compact.
        let desired_step = (road_width * 0.55)
            .min(min_axis_step)
            .max(field.step_x.max(field.step_z));

        let cells_x = ((bounds.width() / desired_step).ceil() as usize)
            .clamp(2, MAX_ROAD_NAV_AXIS - 1);
        let cells_z = ((bounds.depth() / desired_step).ceil() as usize)
            .clamp(2, MAX_ROAD_NAV_AXIS - 1);
        let cols = cells_x + 1;
        let rows = cells_z + 1;
        let step_x = bounds.width() / cells_x as f32;
        let step_z = bounds.depth() / cells_z as f32;

        let mut heights = vec![0.0f32; cols * rows];
        for iz in 0..rows {
            let wz = if iz + 1 >= rows {
                bounds.max[1]
            } else {
                bounds.min[1] + iz as f32 * step_z
            };
            for ix in 0..cols {
                let wx = if ix + 1 >= cols {
                    bounds.max[0]
                } else {
                    bounds.min[0] + ix as f32 * step_x
                };
                heights[iz * cols + ix] = field.sample_height(wx, wz);
            }
        }

        Self {
            bounds_min: bounds.min,
            bounds_max: bounds.max,
            cols,
            rows,
            step_x,
            step_z,
            heights,
        }
    }

    #[inline]
    fn idx(&self, ix: usize, iz: usize) -> usize {
        iz * self.cols + ix
    }

    #[inline]
    fn world_xz(&self, ix: usize, iz: usize) -> [f32; 2] {
        let wx = if ix + 1 >= self.cols {
            self.bounds_max[0]
        } else {
            self.bounds_min[0] + ix as f32 * self.step_x
        };
        let wz = if iz + 1 >= self.rows {
            self.bounds_max[1]
        } else {
            self.bounds_min[1] + iz as f32 * self.step_z
        };
        [wx, wz]
    }

    #[inline]
    fn world_to_cell(&self, p: [f32; 2]) -> (usize, usize) {
        let fx = ((p[0] - self.bounds_min[0]) / self.step_x).round();
        let fz = ((p[1] - self.bounds_min[1]) / self.step_z).round();
        let ix = (fx as isize).clamp(0, self.cols as isize - 1) as usize;
        let iz = (fz as isize).clamp(0, self.rows as isize - 1) as usize;
        (ix, iz)
    }

    #[inline]
    fn sample_grid_height(&self, fx: f32, fz: f32) -> f32 {
        let x0 = (fx.floor() as isize).clamp(0, self.cols as isize - 1) as usize;
        let z0 = (fz.floor() as isize).clamp(0, self.rows as isize - 1) as usize;
        let x1 = (x0 + 1).min(self.cols - 1);
        let z1 = (z0 + 1).min(self.rows - 1);
        let tx = (fx - x0 as f32).clamp(0.0, 1.0);
        let tz = (fz - z0 as f32).clamp(0.0, 1.0);
        let h00 = self.heights[self.idx(x0, z0)];
        let h10 = self.heights[self.idx(x1, z0)];
        let h01 = self.heights[self.idx(x0, z1)];
        let h11 = self.heights[self.idx(x1, z1)];
        let a = h00 + (h10 - h00) * tx;
        let b = h01 + (h11 - h01) * tx;
        a + (b - a) * tz
    }

    /// Plan a deterministic, slope-aware, heading-aware, grade-constrained
    /// polyline from `start` to `goal` using multi-ring A* that produces clean,
    /// non-self-intersecting, well-separated switchbacks on steep terrain.
    fn plan_leg(
        &self,
        start: [f32; 2],
        goal: [f32; 2],
        max_grade: f32,
        road_width: f32,
        initial_heading: Option<usize>,
        used_cells: &mut [bool],
    ) -> (Vec<[f32; 2]>, Option<usize>) {
        let (sx, sz) = self.world_to_cell(start);
        let (gx, gz) = self.world_to_cell(goal);
        let start_cell = self.idx(sx, sz);
        let goal_cell = self.idx(gx, gz);
        if start_cell == goal_cell {
            return (vec![start, goal], initial_heading);
        }

        // Heading-aware state space: 8 compass octants per cell (`0..8`) plus a
        // dedicated initial state (`start_state = cells * 8`) when no incoming
        // leg heading constrains departure.
        const HEADINGS: usize = 8;
        let cells = self.cols * self.rows;
        let start_state = match initial_heading {
            Some(oct) => start_cell * HEADINGS + (oct % HEADINGS),
            None => cells * HEADINGS,
        };
        let total_states = cells * HEADINGS + 1;

        let mut g_score = vec![f32::INFINITY; total_states];
        let mut parent = vec![u32::MAX; total_states];
        let mut closed = vec![false; total_states];
        let mut cell_near_closed = vec![false; cells];
        let mut open = BinaryHeap::new();

        // Precompute octant index for each move direction.
        let dir_octants: Vec<usize> = ROAD_NAV_DIRS
            .iter()
            .map(|&(dx, dz)| heading_octant(dx, dz))
            .collect();

        // Target a conservative grade during A* so hairpin U-turns, Chaikin
        // smoothing, and resampling retain ample length budget (~15-20% margin)
        // for curve grade flattening to satisfy `max_grade` strictly.
        let plan_grade = (max_grade * 0.68).max(0.005);
        let inv_plan_grade = 1.0 / plan_grade;
        let goal_world = self.world_xz(gx, gz);
        let goal_h = self.heights[goal_cell];

        // Reference corridor axis for a mild off-corridor preference so
        // equivalent-length switchbacks stay reasonably compact.
        let leg_dx = goal[0] - start[0];
        let leg_dz = goal[1] - start[1];
        let leg_len = (leg_dx * leg_dx + leg_dz * leg_dz).sqrt().max(1.0);
        let leg_ux = leg_dx / leg_len;
        let leg_uz = leg_dz / leg_len;
        let corridor_half = (leg_len * 0.55).max(road_width * 5.0);

        // Turn penalties encourage long steady traverses and wide, clean hairpins
        // rather than rapid overlapping zig-zags.
        let bend_45_cost = road_width * 2.5;
        let bend_90_cost = road_width * 8.0;

        // Admissible lower-bound heuristic: max of XZ Euclidean distance and
        // minimum horizontal run required to climb the remaining elevation delta.
        let heuristic = |ix: usize, iz: usize| -> f32 {
            let [wx, wz] = self.world_xz(ix, iz);
            let euclid = ((goal_world[0] - wx).powi(2) + (goal_world[1] - wz).powi(2)).sqrt();
            let dh = (goal_h - self.heights[self.idx(ix, iz)]).abs();
            euclid.max(dh * inv_plan_grade)
        };

        g_score[start_state] = 0.0;
        let h0 = heuristic(sx, sz);
        open.push(AStarNode {
            f_bits: h0.to_bits(),
            g_bits: 0.0f32.to_bits(),
            state: start_state,
        });

        let mut reached_state: Option<usize> = None;
        while let Some(node) = open.pop() {
            let u_state = node.state;
            if closed[u_state] {
                continue;
            }
            closed[u_state] = true;

            let (u_cell, prev_oct) = if u_state == cells * HEADINGS {
                (start_cell, None)
            } else {
                (u_state / HEADINGS, Some(u_state % HEADINGS))
            };
            let ux = (u_cell % self.cols) as i32;
            let uz = (u_cell / self.cols) as i32;
            for dz in -1..=1 {
                for dx in -1..=1 {
                    let nx = ux + dx;
                    let nz = uz + dz;
                    if nx >= 0
                        && nz >= 0
                        && nx < self.cols as i32
                        && nz < self.rows as i32
                    {
                        cell_near_closed[self.idx(nx as usize, nz as usize)] = true;
                    }
                }
            }

            if u_cell == goal_cell {
                reached_state = Some(u_state);
                break;
            }

            let hu = self.heights[u_cell];
            let gu = g_score[u_state];

            for (dir_i, &(dx, dz)) in ROAD_NAV_DIRS.iter().enumerate() {
                let vx = ux + dx;
                let vz = uz + dz;
                if vx < 0 || vz < 0 || vx >= self.cols as i32 || vz >= self.rows as i32 {
                    continue;
                }
                let v_cell = self.idx(vx as usize, vz as usize);
                let next_oct = dir_octants[dir_i];

                // Forbid instantaneous >= 135° knife-edge reversals (except on a
                // single-cell step right onto the goal) so switchbacks must curve
                // cleanly through intermediate headings (`N -> NE -> SE -> S`).
                let span = dx.abs().max(dz.abs());
                let turn_cost = if let Some(p_oct) = prev_oct {
                    let diff = octant_diff(p_oct, next_oct);
                    match diff {
                        0 => 0.0,
                        1 => bend_45_cost,
                        2 => bend_90_cost,
                        _ if v_cell == goal_cell && span <= 1 => bend_90_cost * 2.0,
                        _ => continue,
                    }
                } else {
                    0.0
                };

                let v_state = v_cell * HEADINGS + next_oct;
                if closed[v_state] {
                    continue;
                }

                // Prevent figure-8 self-intersections and razor-thin pinches within
                // the current leg: if `v_cell` is within 1 nav cell of an earlier
                // cell on this path's own ancestor chain, skip it.
                if v_cell != goal_cell && cell_near_closed[v_cell] {
                    let max_anc_hops = (self.cols.max(self.rows) / 2).clamp(96, 512);
                    let mut anc = u_state;
                    let mut overlaps_self = false;
                    let mut hops = 0usize;
                    while anc != start_state && hops < max_anc_hops {
                        let ac = anc / HEADINGS;
                        if hops >= 2 {
                            let ax = (ac % self.cols) as i32;
                            let az = (ac / self.cols) as i32;
                            if (ax - vx).abs() <= 1 && (az - vz).abs() <= 1 {
                                overlaps_self = true;
                                break;
                            }
                        }
                        let p = parent[anc];
                        if p == u32::MAX {
                            break;
                        }
                        anc = p as usize;
                        hops += 1;
                    }
                    if overlaps_self {
                        continue;
                    }
                }

                let wx_step = dx as f32 * self.step_x;
                let wz_step = dz as f32 * self.step_z;
                let ds = (wx_step * wx_step + wz_step * wz_step).sqrt();
                let hv = self.heights[v_cell];

                // Measure end-to-end grade AND check intermediate sub-segments on
                // multi-cell leaps so the path never shortcuts across sharp ravines
                // or steep ridges.
                let mut g = (hv - hu).abs() / ds;
                let mut crosses_used = false;
                if span >= 3 {
                    let sub_ds = ds / 3.0;
                    let fx1 = ux as f32 + dx as f32 * (1.0 / 3.0);
                    let fz1 = uz as f32 + dz as f32 * (1.0 / 3.0);
                    let fx2 = ux as f32 + dx as f32 * (2.0 / 3.0);
                    let fz2 = uz as f32 + dz as f32 * (2.0 / 3.0);
                    let h1 = self.sample_grid_height(fx1, fz1);
                    let h2 = self.sample_grid_height(fx2, fz2);
                    let g1 = (h1 - hu).abs() / sub_ds;
                    let g2 = (h2 - h1).abs() / sub_ds;
                    let g3 = (hv - h2).abs() / sub_ds;
                    g = g.max(g1).max(g2).max(g3);

                    let c1 = self.idx(
                        (fx1.round() as isize).clamp(0, self.cols as isize - 1) as usize,
                        (fz1.round() as isize).clamp(0, self.rows as isize - 1) as usize,
                    );
                    let c2 = self.idx(
                        (fx2.round() as isize).clamp(0, self.cols as isize - 1) as usize,
                        (fz2.round() as isize).clamp(0, self.rows as isize - 1) as usize,
                    );
                    if used_cells[c1] || used_cells[c2] {
                        crosses_used = true;
                    }
                }

                // Strongly discourage crossing previously planned legs (outside
                // a small halo around start/goal waypoints) so multi-waypoint roads
                // never overlap themselves at conflicting elevations.
                let near_endpoints = ((vx - sx as i32).abs() <= 1 && (vz - sz as i32).abs() <= 1)
                    || ((vx - gx as i32).abs() <= 1 && (vz - gz as i32).abs() <= 1);
                let used_penalty = if !near_endpoints && (used_cells[v_cell] || crosses_used) {
                    2500.0 * ds
                } else {
                    0.0
                };

                let ratio = g * inv_plan_grade;
                let over_penalty = if g > plan_grade {
                    let excess = (g - plan_grade) * inv_plan_grade + 1.0;
                    25.0 * excess * excess
                } else {
                    0.0
                };

                // Mild off-corridor preference (>= 1.0 so heuristic remains strictly admissible).
                let [vwx, vwz] = self.world_xz(vx as usize, vz as usize);
                let rel_x = vwx - start[0];
                let rel_z = vwz - start[1];
                let perp = (rel_x * (-leg_uz) + rel_z * leg_ux).abs();
                let corridor_excess = ((perp - corridor_half) / corridor_half).max(0.0);
                let corridor_mult = 1.0 + 0.015 * corridor_excess * corridor_excess;

                let edge_cost = ds * (1.0 + 0.5 * ratio * ratio + over_penalty) * corridor_mult
                    + turn_cost
                    + used_penalty;
                let tentative_g = gu + edge_cost;

                if tentative_g < g_score[v_state] {
                    g_score[v_state] = tentative_g;
                    parent[v_state] = u_state as u32;
                    let f = tentative_g + heuristic(vx as usize, vz as usize);
                    open.push(AStarNode {
                        f_bits: f.to_bits(),
                        g_bits: tentative_g.to_bits(),
                        state: v_state,
                    });
                }
            }
        }

        let Some(goal_state) = reached_state else {
            return (vec![start, goal], initial_heading);
        };
        let end_heading = if goal_state < cells * HEADINGS {
            Some(goal_state % HEADINGS)
        } else {
            initial_heading
        };

        let mut rev_cells = Vec::new();
        let mut cur = goal_state;
        let mut guard = 0usize;
        while cur != start_state && guard <= total_states {
            rev_cells.push(cur / HEADINGS);
            let p = parent[cur];
            if p == u32::MAX {
                break;
            }
            cur = p as usize;
            guard += 1;
        }
        rev_cells.push(start_cell);
        rev_cells.reverse();

        // Mark cells along this leg (including rasterized intermediate cells on
        // multi-cell leaps + full road-width clearance halo) as occupied for
        // subsequent legs.
        let halo = ((road_width / self.step_x.min(self.step_z)).ceil() as isize).clamp(1, 3);
        for seg in rev_cells.windows(2) {
            let x0 = (seg[0] % self.cols) as f32;
            let z0 = (seg[0] / self.cols) as f32;
            let x1 = (seg[1] % self.cols) as f32;
            let z1 = (seg[1] / self.cols) as f32;
            let steps = ((x1 - x0).abs().max((z1 - z0).abs()).ceil() as usize).max(1);
            for k in 0..=steps {
                let t = k as f32 / steps as f32;
                let cx = ((x0 + (x1 - x0) * t).round() as isize).clamp(0, self.cols as isize - 1);
                let cz = ((z0 + (z1 - z0) * t).round() as isize).clamp(0, self.rows as isize - 1);
                for dz in -halo..=halo {
                    for dx in -halo..=halo {
                        let nx = cx + dx;
                        let nz = cz + dz;
                        if nx >= 0
                            && nz >= 0
                            && nx < self.cols as isize
                            && nz < self.rows as isize
                        {
                            used_cells[self.idx(nx as usize, nz as usize)] = true;
                        }
                    }
                }
            }
        }

        // Convert to world coordinates, pinning exact start and goal endpoints
        // and removing any tiny endpoint snapping hook.
        let mut pts: Vec<[f32; 2]> = rev_cells
            .iter()
            .map(|&c| self.world_xz(c % self.cols, c / self.cols))
            .collect();
        if let Some(first) = pts.first_mut() {
            *first = start;
        }
        if let Some(last) = pts.last_mut() {
            *last = goal;
        }
        trim_endpoint_snap_hooks(&mut pts, self.step_x.max(self.step_z));
        // Eliminate any self-intersecting 2D loops (which gain zero net
        // elevation on a heightfield while causing conflicting roadbed heights).
        remove_self_intersections_2d(&mut pts);

        // Subdivide long multi-cell A* jumps before Chaikin smoothing so hairpin
        // turns are rounded cleanly without collapsing long traverses.
        let subdiv_spacing = self.step_x.max(self.step_z).max(1.0);
        (subdivide_polyline_max_step(&pts, subdiv_spacing), end_heading)
    }
}

/// Plan, smooth, grade-clamp, and carve a road onto `field`, painting optional
/// roadbed material and marking `state.road_exclusion_mask`.
pub fn apply_road(
    field: &mut TerrainField,
    spec: &TerrainSpec,
    road: &RoadModifier,
    state: &mut ConstraintState,
) -> Result<RoadReport> {
    ensure!(
        !field.is_empty() && field.cols >= 2 && field.rows >= 2,
        "road {:?}: terrain field is empty",
        road.id
    );
    state.ensure_mask_len(field.len());

    let mat_idx = resolve_optional_material(&road.material, spec, &format!("road {:?}", road.id))?;
    let from_pt = state.resolve_anchor(spec, &road.from)?;
    let to_pt = state.resolve_anchor(spec, &road.to)?;

    let mut anchors = Vec::with_capacity(road.waypoints.len() + 2);
    anchors.push(from_pt);
    for &wp in &road.waypoints {
        ensure!(
            wp[0].is_finite() && wp[1].is_finite(),
            "road {:?}: waypoint must be finite",
            road.id
        );
        anchors.push(wp);
    }
    anchors.push(to_pt);

    let step = field.step_x.min(field.step_z);
    let max_step = field.step_x.max(field.step_z);
    let sample_spacing = step.min(road.width * 0.5).max(1.0);

    // 1. Plan raw polyline leg-by-leg (A* auto-switchbacks or direct straight legs).
    let raw_poly = if road.auto_switchback {
        let nav = NavGrid::build(field, road.width);
        let mut used_cells = vec![false; nav.cols * nav.rows];
        let mut heading: Option<usize> = None;
        let mut combined: Vec<[f32; 2]> = Vec::new();
        for leg in anchors.windows(2) {
            let (leg_pts, next_heading) = nav.plan_leg(
                leg[0],
                leg[1],
                road.max_grade,
                road.width,
                heading,
                &mut used_cells,
            );
            heading = next_heading;
            append_polyline(&mut combined, &leg_pts);
        }
        combined
    } else {
        let mut combined: Vec<[f32; 2]> = Vec::new();
        for leg in anchors.windows(2) {
            let seg = subdivide_polyline_max_step(leg, sample_spacing);
            append_polyline(&mut combined, &seg);
        }
        combined
    };

    // Handle degenerate zero-length road cleanly.
    let raw_len = polyline_length_2d(&raw_poly);
    if raw_len <= 1e-4 {
        let y = field.sample_height(from_pt[0], from_pt[1]);
        let report = RoadReport {
            id: road.id.clone(),
            from: from_pt,
            to: to_pt,
            width: road.width,
            length_m: 0.0,
            max_grade_allowed: road.max_grade,
            max_grade_observed: 0.0,
            mean_grade: 0.0,
            compliant: true,
            switchback_count: 0,
            cut_volume_m3: 0.0,
            fill_volume_m3: 0.0,
            centerline: vec![[from_pt[0], y, from_pt[1]]],
        };
        state.report.roads.push(report.clone());
        return Ok(report);
    }

    // 2. Smooth with 2 passes of Chaikin smoothing (endpoints fixed) and resample evenly.
    let smoothed = chaikin_smooth_2d(&raw_poly, 2);
    let centerline_2d = resample_polyline_2d(&smoothed, sample_spacing);
    let seg_ds: Vec<f32> = centerline_2d
        .windows(2)
        .map(|w| dist_2d(w[0], w[1]))
        .collect();
    let total_length_m: f32 = seg_ds.iter().copied().sum();

    // 3. Longitudinal grade clamping along centerline stations (with gentle
    //    grade flattening around tight curves/hairpins so inside curbs never
    //    exceed `max_grade`). When either end sits inside a previously flattened
    //    pad, hold the road elevation flat across the pad interior and clamp
    //    between the pad rims so connecting roads meet pads flush without
    //    trenching across flat build sites.
    let terrain_y: Vec<f32> = centerline_2d
        .iter()
        .map(|p| field.sample_height(p[0], p[1]))
        .collect();
    let is_in_pad = |pt: [f32; 2]| -> bool {
        let ix = (((pt[0] - field.bounds.min[0]) / field.step_x).round() as isize)
            .clamp(0, field.cols as isize - 1) as usize;
        let iz = (((pt[1] - field.bounds.min[1]) / field.step_z).round() as isize)
            .clamp(0, field.rows as isize - 1) as usize;
        state.pad_interior[field.index(ix, iz)]
    };
    let n_pts = centerline_2d.len();
    let mut start_rim = 0usize;
    if is_in_pad(centerline_2d[0]) {
        while start_rim + 1 < n_pts && is_in_pad(centerline_2d[start_rim + 1]) {
            start_rim += 1;
        }
    }
    let mut end_rim = n_pts.saturating_sub(1);
    if end_rim > start_rim && is_in_pad(centerline_2d[end_rim]) {
        while end_rim > start_rim + 1 && is_in_pad(centerline_2d[end_rim - 1]) {
            end_rim -= 1;
        }
    }
    let road_y = if start_rim < end_rim && (start_rim > 0 || end_rim + 1 < n_pts) {
        let mut full = vec![0.0f32; n_pts];
        let y_start = terrain_y[0];
        let y_end = terrain_y[n_pts - 1];
        for y in full.iter_mut().take(start_rim + 1) {
            *y = y_start;
        }
        for y in full.iter_mut().skip(end_rim) {
            *y = y_end;
        }
        let sub_pts = &centerline_2d[start_rim..=end_rim];
        let mut sub_terrain = terrain_y[start_rim..=end_rim].to_vec();
        sub_terrain[0] = y_start;
        if let Some(last) = sub_terrain.last_mut() {
            *last = y_end;
        }
        let sub_ds = &seg_ds[start_rim..end_rim];
        let sub_y = clamp_longitudinal_profile(
            sub_pts,
            &sub_terrain,
            sub_ds,
            road.max_grade,
            road.width,
            field.bounds.min_y,
            field.bounds.max_y,
        );
        full[start_rim..=end_rim].copy_from_slice(&sub_y);
        full
    } else {
        clamp_longitudinal_profile(
            &centerline_2d,
            &terrain_y,
            &seg_ds,
            road.max_grade,
            road.width,
            field.bounds.min_y,
            field.bounds.max_y,
        )
    };

    // Count switchback reversals (> 100° turns across smoothed tangent chords).
    let switchback_count = count_switchbacks(&centerline_2d, (road.width * 1.5).max(6.0));

    // 4. Cross-section cut & fill carving using closest centerline projection per cell.
    let half_w = road.width * 0.5;
    let carve_half_w = half_w.max(0.55 * max_step);
    let tan_bank = road.bank_slope_deg.clamp(5.0, 85.0).to_radians().tan();
    let bank_reach = ((road.width * 1.5 + road.clearance_margin) / tan_bank.min(1.0))
        .clamp(4.0, 28.0);
    let mask_outer = half_w + road.clearance_margin.max(0.0);
    let total_reach = (carve_half_w + bank_reach).max(mask_outer);

    let len = field.len();
    let mut min_dist_sq = vec![f32::INFINITY; len];
    let mut nearest_road_y = vec![0.0f32; len];

    for i in 0..centerline_2d.len().saturating_sub(1) {
        let a = centerline_2d[i];
        let b = centerline_2d[i + 1];
        let ya = road_y[i];
        let yb = road_y[i + 1];
        let lo = [a[0].min(b[0]), a[1].min(b[1])];
        let hi = [a[0].max(b[0]), a[1].max(b[1])];
        let (ix0, ix1, iz0, iz1) = aabb_to_grid_range(field, lo, hi, total_reach + max_step);

        for iz in iz0..=iz1 {
            for ix in ix0..=ix1 {
                let [wx, wz] = field.cell_world_xz(ix, iz);
                let (d_sq, t) = point_segment_dist_sq_and_t([wx, wz], a, b);
                let idx = field.index(ix, iz);
                if d_sq < min_dist_sq[idx] {
                    min_dist_sq[idx] = d_sq;
                    nearest_road_y[idx] = ya + (yb - ya) * t;
                }
            }
        }
    }

    let cell_area = field.step_x * field.step_z;
    let bounds = field.bounds;
    let mut cut_volume_m3 = 0.0f64;
    let mut fill_volume_m3 = 0.0f64;
    let mat_feather = (road.width * 0.25).min(max_step * 1.5);

    for idx in 0..len {
        let d_sq = min_dist_sq[idx];
        if !d_sq.is_finite() {
            continue;
        }
        let dist = d_sq.sqrt();
        if dist > total_reach {
            continue;
        }

        // Update road corridor exclusion mask (union across multiple roads via max).
        if dist <= half_w {
            state.road_exclusion_mask[idx] = 1.0;
        } else if dist < mask_outer && road.clearance_margin > 1e-4 {
            let m = 1.0 - smoothstep(half_w, mask_outer, dist);
            state.road_exclusion_mask[idx] = state.road_exclusion_mask[idx].max(m);
        }

        let target_y = nearest_road_y[idx];
        let old_h = field.heights[idx];

        let new_h = if state.pad_interior[idx] {
            // Preserve already-flattened building pad interiors so connecting roads
            // never carve trenches or embankments across a pad's flat surface.
            old_h
        } else if dist <= carve_half_w {
            target_y
        } else if dist < carve_half_w + bank_reach {
            let s = dist - carve_half_w;
            let t = smoothstep(0.0, bank_reach, s);
            let raw_blend = target_y + (old_h - target_y) * t;
            let max_dh = s * tan_bank;
            let capped = raw_blend.clamp(target_y - max_dh, target_y + max_dh);
            // Smoothly release the slope cap near the outer bank boundary so
            // steep hillsides never create a vertical step at `s == bank_reach`.
            let release = smoothstep(bank_reach * 0.65, bank_reach, s);
            capped + (raw_blend - capped) * release
        } else {
            old_h
        }
        .clamp(bounds.min_y, bounds.max_y);

        field.heights[idx] = new_h;
        let delta = old_h - new_h;
        if delta > 0.0 {
            cut_volume_m3 += (delta as f64) * (cell_area as f64);
        } else if delta < 0.0 {
            fill_volume_m3 += ((-delta) as f64) * (cell_area as f64);
        }

        if let Some(m_idx) = mat_idx {
            let alpha = if dist <= half_w {
                1.0
            } else if mat_feather > 1e-4 && dist < half_w + mat_feather {
                1.0 - smoothstep(half_w, half_w + mat_feather, dist)
            } else {
                0.0
            };
            if alpha > 1e-4 {
                stamp_material(field, state, idx, m_idx, alpha);
            }
        }
    }

    field.recompute_derivatives();

    // 5. Measure actual carved road centerline elevations & observed grades.
    let centerline: Vec<[f32; 3]> = centerline_2d
        .iter()
        .map(|p| [p[0], field.sample_height(p[0], p[1]), p[1]])
        .collect();

    let mut max_grade_observed = 0.0f32;
    let mut grade_weighted_sum = 0.0f64;
    let mut grade_len_sum = 0.0f64;
    // Measure grade over spans of at least one terrain cell step so grid
    // bilinear discretization doesn't exaggerate sub-cell jitter, while still
    // measuring every short road accurately.
    let measure_span = max_step.max(sample_spacing);
    let mut i = 0usize;
    while i + 1 < centerline.len() {
        let mut j = i + 1;
        let mut acc_ds = dist_2d(
            [centerline[i][0], centerline[i][2]],
            [centerline[j][0], centerline[j][2]],
        );
        while j + 1 < centerline.len() && acc_ds < measure_span {
            acc_ds += dist_2d(
                [centerline[j][0], centerline[j][2]],
                [centerline[j + 1][0], centerline[j + 1][2]],
            );
            j += 1;
        }
        if acc_ds > 1e-4 {
            let dy = (centerline[j][1] - centerline[i][1]).abs();
            let g = dy / acc_ds;
            max_grade_observed = max_grade_observed.max(g);
            grade_weighted_sum += (g as f64) * (acc_ds as f64);
            grade_len_sum += acc_ds as f64;
        }
        i = j;
    }

    // Also include the planned profile's worst segment grade so tiny sub-steps
    // cannot hide a true violation when `auto_switchback == false`.
    for k in 0..seg_ds.len() {
        if seg_ds[k] > 1e-4 {
            let g_plan = (road_y[k + 1] - road_y[k]).abs() / seg_ds[k];
            max_grade_observed = max_grade_observed.max(g_plan);
        }
    }

    let mean_grade = if grade_len_sum > 1e-6 {
        (grade_weighted_sum / grade_len_sum) as f32
    } else {
        0.0
    };
    let compliant = max_grade_observed <= road.max_grade + ROAD_GRADE_COMPLIANCE_EPS;

    let report = RoadReport {
        id: road.id.clone(),
        from: from_pt,
        to: to_pt,
        width: road.width,
        length_m: total_length_m,
        max_grade_allowed: road.max_grade,
        max_grade_observed,
        mean_grade,
        compliant,
        switchback_count,
        cut_volume_m3: cut_volume_m3 as f32,
        fill_volume_m3: fill_volume_m3 as f32,
        centerline,
    };
    state.report.roads.push(report.clone());
    Ok(report)
}

/// Relax and clamp longitudinal station elevations `terrain_y` to obey `max_grade`
/// across segment lengths `seg_ds`, flattening grades gently around tight curves
/// so inside lanes stay grade-compliant, while preserving exact endpoints whenever
/// geometrically feasible (`|y_end - y_start| <= sum(seg_ds) * max_grade`).
fn clamp_longitudinal_profile(
    centerline_2d: &[[f32; 2]],
    terrain_y: &[f32],
    seg_ds: &[f32],
    max_grade: f32,
    road_width: f32,
    min_y: f32,
    max_y: f32,
) -> Vec<f32> {
    let n = terrain_y.len();
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        return vec![terrain_y[0].clamp(min_y, max_y)];
    }

    let total_len: f32 = seg_ds.iter().copied().sum();
    let y_start = terrain_y[0].clamp(min_y, max_y);
    let y_end = terrain_y[n - 1].clamp(min_y, max_y);
    let required_dy = (y_end - y_start).abs();
    let endpoints_feasible = required_dy <= total_len * max_grade + 1e-5;

    // When endpoints have comfortable grade headroom, clamp slightly below
    // `max_grade` so bilinear heightfield discretization stays strictly compliant.
    let target_grade = if endpoints_feasible && required_dy <= total_len * (max_grade * 0.96) {
        max_grade * 0.96
    } else if endpoints_feasible && required_dy <= total_len * (max_grade * 0.985) {
        max_grade * 0.985
    } else {
        max_grade
    };

    // Compute per-segment curve-flattening factor in `[0.55, 1.0]` around tight
    // bends/hairpins so inside curbs never exceed `max_grade`.
    let mut curve_scale = vec![1.0f32; seg_ds.len()];
    if n >= 4 && endpoints_feasible {
        let mut arc = Vec::with_capacity(n);
        arc.push(0.0f32);
        for &s in seg_ds {
            arc.push(arc[arc.len() - 1] + s);
        }
        let win = (road_width * 1.2).max(4.0);
        for k in 0..seg_ds.len() {
            let s_mid = 0.5 * (arc[k] + arc[k + 1]);
            let mut b = k;
            while b > 0 && s_mid - arc[b] < win {
                b -= 1;
            }
            let mut f = k + 1;
            while f + 1 < n && arc[f] - s_mid < win {
                f += 1;
            }
            let p_mid = [
                0.5 * (centerline_2d[k][0] + centerline_2d[k + 1][0]),
                0.5 * (centerline_2d[k][1] + centerline_2d[k + 1][1]),
            ];
            let v1 = [p_mid[0] - centerline_2d[b][0], p_mid[1] - centerline_2d[b][1]];
            let v2 = [centerline_2d[f][0] - p_mid[0], centerline_2d[f][1] - p_mid[1]];
            let l1 = (v1[0] * v1[0] + v1[1] * v1[1]).sqrt();
            let l2 = (v2[0] * v2[0] + v2[1] * v2[1]).sqrt();
            if l1 > 1e-3 && l2 > 1e-3 {
                let cos_a = ((v1[0] * v2[0] + v1[1] * v2[1]) / (l1 * l2)).clamp(-1.0, 1.0);
                // cos_a = 1 (straight) -> 1.0; cos_a <= 0 (>= 90° bend) -> 0.55.
                let turn = (1.0 - cos_a).clamp(0.0, 1.0);
                curve_scale[k] = 1.0 - 0.45 * turn;
            }
        }

        // Preserve exact endpoint feasibility by scaling curve reduction back if
        // total vertical budget would drop below `required_dy`.
        let reduced_budget: f32 = seg_ds
            .iter()
            .zip(curve_scale.iter())
            .map(|(&s, &c)| s * target_grade * c)
            .sum();
        let full_budget = total_len * target_grade;
        if reduced_budget < required_dy + 1e-4 && full_budget > reduced_budget + 1e-5 {
            let alpha = ((required_dy + 1e-4 - reduced_budget) / (full_budget - reduced_budget))
                .clamp(0.0, 1.0);
            for c in &mut curve_scale {
                *c += (1.0 - *c) * alpha;
            }
        }
    }

    let d: Vec<f32> = seg_ds
        .iter()
        .zip(curve_scale.iter())
        .map(|(&s, &c)| (s * target_grade * c).max(0.0))
        .collect();

    if !endpoints_feasible {
        // Geometrically impossible to satisfy `max_grade` while connecting the
        // two endpoints: smoothly distribute the unavoidable slope across the
        // full run while gently hugging terrain undulations.
        let mut y = terrain_y.to_vec();
        let req_grade = if total_len > 1e-4 {
            (y_end - y_start).abs() / total_len
        } else {
            max_grade
        };
        let relax_d: Vec<f32> = seg_ds
            .iter()
            .map(|&s| (s * req_grade.max(max_grade)).max(0.0))
            .collect();
        for pass in 0..24 {
            let pull = if pass < 16 { 0.12 } else { 0.0 };
            if pull > 0.0 {
                for i in 1..(n - 1) {
                    y[i] += (terrain_y[i] - y[i]) * pull;
                }
            }
            y[0] = y_start;
            y[n - 1] = y_end;
            for i in 1..(n - 1) {
                y[i] = y[i].clamp(y[i - 1] - relax_d[i - 1], y[i - 1] + relax_d[i - 1]);
            }
            for i in (1..(n - 1)).rev() {
                y[i] = y[i].clamp(y[i + 1] - relax_d[i], y[i + 1] + relax_d[i]);
            }
        }
        for v in &mut y {
            *v = v.clamp(min_y, max_y);
        }
        return y;
    }

    // Feasible endpoints: compute exact feasible elevation diamond `[lo[i], hi[i]]`
    // reachable from both `y_start` and `y_end` without violating `target_grade`.
    let mut prefix = vec![0.0f32; n];
    for i in 1..n {
        prefix[i] = prefix[i - 1] + d[i - 1];
    }
    let total_d = prefix[n - 1];

    let mut y = terrain_y.to_vec();
    y[0] = y_start;
    y[n - 1] = y_end;

    // 24 forward+backward relaxation passes anchored gently toward terrain height.
    for pass in 0..24 {
        let pull = if pass < 18 { 0.15 } else { 0.0 };
        if pull > 0.0 {
            for i in 1..(n - 1) {
                y[i] += (terrain_y[i] - y[i]) * pull;
            }
        }
        for i in 1..(n - 1) {
            y[i] = y[i].clamp(y[i - 1] - d[i - 1], y[i - 1] + d[i - 1]);
        }
        for i in (1..(n - 1)).rev() {
            y[i] = y[i].clamp(y[i + 1] - d[i], y[i + 1] + d[i]);
        }
        y[0] = y_start;
        y[n - 1] = y_end;
    }

    // Clamp every station inside the exact endpoint-feasible diamond, then apply
    // balanced upper/lower Lipschitz envelope projection. Because every point is
    // inside the feasible diamond, both envelopes preserve exact endpoints AND
    // their average satisfies `|y[i] - y[i-1]| <= d[i-1]` to machine precision.
    for i in 0..n {
        let suffix = total_d - prefix[i];
        let lo = (y_start - prefix[i]).max(y_end - suffix).max(min_y);
        let hi = (y_start + prefix[i]).min(y_end + suffix).min(max_y);
        y[i] = y[i].clamp(lo.min(hi), lo.max(hi));
    }

    let mut upper = y.clone();
    for i in 1..n {
        upper[i] = upper[i].min(upper[i - 1] + d[i - 1]);
    }
    for i in (0..(n - 1)).rev() {
        upper[i] = upper[i].min(upper[i + 1] + d[i]);
    }

    let mut lower = y;
    for i in 1..n {
        lower[i] = lower[i].max(lower[i - 1] - d[i - 1]);
    }
    for i in (0..(n - 1)).rev() {
        lower[i] = lower[i].max(lower[i + 1] - d[i]);
    }

    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        out.push((0.5 * (upper[i] + lower[i])).clamp(min_y, max_y));
    }
    out
}

/// Count distinct switchback reversals (direction turns `> 100°`) across smoothed
/// tangent chords of window length `window_m`.
fn count_switchbacks(points: &[[f32; 2]], window_m: f32) -> usize {
    let n = points.len();
    if n < 3 {
        return 0;
    }

    let mut arc = Vec::with_capacity(n);
    arc.push(0.0f32);
    for i in 1..n {
        arc.push(arc[i - 1] + dist_2d(points[i - 1], points[i]));
    }
    let total = *arc.last().unwrap_or(&0.0);
    if total < 2.0 {
        return 0;
    }

    let w = window_m.min(total * 0.25).max(1.5);
    let cos_enter = 100.0f32.to_radians().cos(); // ~ -0.1736
    let cos_exit = 50.0f32.to_radians().cos(); // ~ +0.6428

    let mut count = 0usize;
    let mut in_reversal = false;

    for i in 1..(n - 1) {
        let s = arc[i];
        if s < w * 0.5 || total - s < w * 0.5 {
            continue;
        }
        // Walk backward by `w` and forward by `w` along arc length.
        let mut back = i;
        while back > 0 && s - arc[back] < w {
            back -= 1;
        }
        let mut fwd = i;
        while fwd + 1 < n && arc[fwd] - s < w {
            fwd += 1;
        }

        let in_v = [points[i][0] - points[back][0], points[i][1] - points[back][1]];
        let out_v = [points[fwd][0] - points[i][0], points[fwd][1] - points[i][1]];
        let in_len = (in_v[0] * in_v[0] + in_v[1] * in_v[1]).sqrt();
        let out_len = (out_v[0] * out_v[0] + out_v[1] * out_v[1]).sqrt();
        if in_len <= 1e-4 || out_len <= 1e-4 {
            continue;
        }
        let cos_angle = ((in_v[0] * out_v[0] + in_v[1] * out_v[1]) / (in_len * out_len))
            .clamp(-1.0, 1.0);

        if !in_reversal && cos_angle < cos_enter {
            count += 1;
            in_reversal = true;
        } else if in_reversal && cos_angle > cos_exit {
            in_reversal = false;
        }
    }

    count
}

// ---------------------------------------------------------------------------
// 3. River Modifier (Spline & AutoFlow + Monotonic Downhill Carving)
// ---------------------------------------------------------------------------

/// Carve one or more river channels (`Spline` or `AutoFlow`), optionally
/// enforcing strictly monotonic downhill beds, painting bed/bank materials,
/// boosting flow/wetness across the channel and riparian zone, and exporting
/// 3D water surface polylines for `pe-ocean`/`pe-fluids`.
pub fn apply_river(
    field: &mut TerrainField,
    spec: &TerrainSpec,
    river: &RiverModifier,
    state: &mut ConstraintState,
) -> Result<RiverReport> {
    ensure!(
        !field.is_empty() && field.cols >= 2 && field.rows >= 2,
        "river {:?}: terrain field is empty",
        river.id
    );
    state.ensure_mask_len(field.len());

    let bed_mat = resolve_optional_material(
        &river.bed_material,
        spec,
        &format!("river {:?} bedMaterial", river.id),
    )?;
    let bank_mat = resolve_optional_material(
        &river.bank_material,
        spec,
        &format!("river {:?} bankMaterial", river.id),
    )?;

    let step = field.step_x.min(field.step_z).max(0.5);
    let max_step = field.step_x.max(field.step_z);

    // 1. Resolve raw 2D channel polylines.
    let raw_channels: Vec<Vec<[f32; 2]>> = match &river.source {
        RiverSource::Spline { points } => {
            ensure!(
                points.len() >= 2,
                "river {:?}: spline requires at least 2 points",
                river.id
            );
            vec![resample_polyline_2d(points, step)]
        }
        RiverSource::AutoFlow {
            min_accumulation,
            count,
        } => extract_autoflow_channels(field, *min_accumulation, *count as usize, river.width, step),
    };

    if raw_channels.is_empty() {
        let report = RiverReport {
            id: river.id.clone(),
            channel_count: 0,
            total_length_m: 0.0,
            min_bed_y: 0.0,
            max_bed_y: 0.0,
            cut_volume_m3: 0.0,
            monotonic_verified: true,
            water_surface: Vec::new(),
            channels: Vec::new(),
        };
        state.report.rivers.push(report.clone());
        return Ok(report);
    }

    let half_w = river.width * 0.5;
    let flat_bed = (half_w * 0.35).max(0.55 * max_step).min(half_w * 0.85);
    let tan_bank = river.bank_slope_deg.clamp(5.0, 85.0).to_radians().tan();
    let riparian_reach = (1.5 * river.width).max(half_w + max_step);
    let bounds = field.bounds;

    // 2. Orient channels downhill and compute strictly monotonic beds.
    let mut prepared_channels: Vec<(Vec<[f32; 2]>, Vec<f32>)> =
        Vec::with_capacity(raw_channels.len());
    let mut all_water_surfaces: Vec<Vec<[f32; 3]>> = Vec::with_capacity(raw_channels.len());
    let mut total_length_m = 0.0f32;
    let mut min_bed_y = f32::INFINITY;
    let mut max_bed_y = f32::NEG_INFINITY;
    let mut monotonic_verified = true;

    for mut pts in raw_channels {
        if pts.len() < 2 {
            continue;
        }
        if river.monotonic {
            let h_start = field.sample_height(pts[0][0], pts[0][1]);
            let h_end = field.sample_height(pts[pts.len() - 1][0], pts[pts.len() - 1][1]);
            if h_start < h_end {
                pts.reverse();
            }
        }

        let mut bed_y: Vec<f32> = pts
            .iter()
            .map(|p| (field.sample_height(p[0], p[1]) - river.depth).clamp(bounds.min_y, bounds.max_y))
            .collect();

        if river.monotonic {
            for i in 1..bed_y.len() {
                bed_y[i] = bed_y[i]
                    .min(bed_y[i - 1] - RIVER_MONOTONIC_STEP_DROP)
                    .clamp(bounds.min_y, bounds.max_y);
            }
        }

        let mut water_surf = Vec::with_capacity(pts.len());
        for (i, p) in pts.iter().enumerate() {
            let by = bed_y[i];
            min_bed_y = min_bed_y.min(by);
            max_bed_y = max_bed_y.max(by);
            let wy = (by + river.depth * 0.65).clamp(bounds.min_y, bounds.max_y);
            water_surf.push([p[0], wy, p[1]]);
            if i > 0 && by >= bed_y[i - 1] {
                monotonic_verified = false;
            }
        }

        total_length_m += polyline_length_2d(&pts);
        all_water_surfaces.push(water_surf);
        prepared_channels.push((pts, bed_y));
    }

    if prepared_channels.is_empty() {
        let report = RiverReport {
            id: river.id.clone(),
            channel_count: 0,
            total_length_m: 0.0,
            min_bed_y: 0.0,
            max_bed_y: 0.0,
            cut_volume_m3: 0.0,
            monotonic_verified: true,
            water_surface: Vec::new(),
            channels: Vec::new(),
        };
        state.report.rivers.push(report.clone());
        return Ok(report);
    }

    // 3. Project every nearby grid cell onto the closest river channel segment.
    let bank_reach = ((river.depth * 2.5) / tan_bank.max(0.1)).clamp(3.0, 32.0);
    let total_reach = (half_w + bank_reach).max(riparian_reach);
    let len = field.len();
    let mut min_dist_sq = vec![f32::INFINITY; len];
    let mut nearest_bed_y = vec![0.0f32; len];

    for (pts, bed_y) in &prepared_channels {
        for i in 0..pts.len().saturating_sub(1) {
            let a = pts[i];
            let b = pts[i + 1];
            let ya = bed_y[i];
            let yb = bed_y[i + 1];
            let lo = [a[0].min(b[0]), a[1].min(b[1])];
            let hi = [a[0].max(b[0]), a[1].max(b[1])];
            let (ix0, ix1, iz0, iz1) = aabb_to_grid_range(field, lo, hi, total_reach + max_step);

            for iz in iz0..=iz1 {
                for ix in ix0..=ix1 {
                    let [wx, wz] = field.cell_world_xz(ix, iz);
                    let (d_sq, t) = point_segment_dist_sq_and_t([wx, wz], a, b);
                    let idx = field.index(ix, iz);
                    if d_sq < min_dist_sq[idx] {
                        min_dist_sq[idx] = d_sq;
                        nearest_bed_y[idx] = ya + (yb - ya) * t;
                    }
                }
            }
        }
    }

    // 4. Carve parabolic U-channel + bank slopes, raise flow & wetness, paint materials.
    let cell_area = field.step_x * field.step_z;
    let mut cut_volume_m3 = 0.0f64;

    for idx in 0..len {
        let d_sq = min_dist_sq[idx];
        if !d_sq.is_finite() {
            continue;
        }
        let dist = d_sq.sqrt();
        if dist > total_reach {
            continue;
        }

        let by = nearest_bed_y[idx];
        let rim_y = by + river.depth;
        let old_h = field.heights[idx];

        let new_h = if dist <= half_w {
            let u = if dist <= flat_bed {
                0.0
            } else {
                ((dist - flat_bed) / (half_w - flat_bed).max(1e-4)).clamp(0.0, 1.0)
            };
            let channel_y = by + river.depth * (u * u);
            old_h.min(channel_y)
        } else if dist < half_w + bank_reach {
            let s = dist - half_w;
            let bank_wall = rim_y + s * tan_bank;
            let carved = old_h.min(bank_wall);
            let release = smoothstep(bank_reach * 0.75, bank_reach, s);
            carved + (old_h - carved) * release
        } else {
            old_h
        }
        .clamp(bounds.min_y, bounds.max_y);

        field.heights[idx] = new_h;
        if old_h > new_h {
            cut_volume_m3 += ((old_h - new_h) as f64) * (cell_area as f64);
        }

        // Raise physical flow and wetness across channel and riparian zone (`1.5 * width`).
        if dist <= half_w {
            let u = (dist / half_w.max(1e-4)).clamp(0.0, 1.0);
            let flow_boost = 1.0 - 0.35 * u * u;
            field.flow[idx] = field.flow[idx].max(flow_boost);
            field.wetness[idx] = 1.0;
        } else {
            if dist < river.width {
                let flow_edge = (1.0 - smoothstep(half_w, river.width, dist)) * 0.65;
                field.flow[idx] = field.flow[idx].max(flow_edge);
            }
            if dist < riparian_reach {
                let wet = 1.0 - smoothstep(half_w, riparian_reach, dist);
                field.wetness[idx] = field.wetness[idx].max(wet);
            }
        }

        // Paint bed and bank materials.
        if let Some(m_idx) = bed_mat {
            if dist <= half_w {
                let u = (dist / half_w.max(1e-4)).clamp(0.0, 1.0);
                let alpha = (1.0 - 0.35 * u * u).clamp(0.0, 1.0);
                stamp_material(field, state, idx, m_idx, alpha);
            }
        }
        if let Some(m_idx) = bank_mat {
            let bank_inner = half_w * 0.7;
            let bank_outer = (half_w * 1.6).max(half_w + max_step);
            if dist > bank_inner && dist < bank_outer {
                let rise = smoothstep(bank_inner, half_w, dist);
                let fall = 1.0 - smoothstep(half_w, bank_outer, dist);
                let alpha = (rise * fall * 0.9).clamp(0.0, 1.0);
                if alpha > 1e-3 {
                    stamp_material(field, state, idx, m_idx, alpha);
                }
            }
        }
    }

    field.recompute_derivatives();

    // Pick the longest channel as the primary `water_surface`.
    let primary_surface = all_water_surfaces
        .iter()
        .max_by(|a, b| a.len().cmp(&b.len()))
        .cloned()
        .unwrap_or_default();

    let report = RiverReport {
        id: river.id.clone(),
        channel_count: all_water_surfaces.len(),
        total_length_m,
        min_bed_y: if min_bed_y.is_finite() { min_bed_y } else { 0.0 },
        max_bed_y: if max_bed_y.is_finite() { max_bed_y } else { 0.0 },
        cut_volume_m3: cut_volume_m3 as f32,
        monotonic_verified,
        water_surface: primary_surface,
        channels: all_water_surfaces,
    };
    state.report.rivers.push(report.clone());
    Ok(report)
}

/// Extract up to `count` well-separated downhill channels from `field.flow >= min_accumulation`.
///
/// Selects upstream headwater cells of the active flow network sorted deterministically
/// so rivers trace full valley courses rather than starting at the map outlet.
fn extract_autoflow_channels(
    field: &TerrainField,
    min_accumulation: f32,
    count: usize,
    river_width: f32,
    resample_step: f32,
) -> Vec<Vec<[f32; 2]>> {
    if count == 0 || field.cols < 3 || field.rows < 3 {
        return Vec::new();
    }

    let cols = field.cols;
    let rows = field.rows;
    let len = field.len();

    // Identify interior cells meeting the flow accumulation threshold.
    let mut headwaters: Vec<usize> = Vec::new();
    let mut all_candidates: Vec<usize> = Vec::new();

    for iz in 1..(rows - 1) {
        for ix in 1..(cols - 1) {
            let idx = field.index(ix, iz);
            let flow = field.flow[idx];
            if flow < min_accumulation {
                continue;
            }
            all_candidates.push(idx);

            // A headwater of the thresholded network has no higher neighbor that
            // also meets `min_accumulation`.
            let h = field.heights[idx];
            let mut has_upstream_channel = false;
            for (dx, dz) in NEIGHBORS_8 {
                let n_idx = field.index((ix as isize + dx) as usize, (iz as isize + dz) as usize);
                if field.flow[n_idx] >= min_accumulation && field.heights[n_idx] > h {
                    has_upstream_channel = true;
                    break;
                }
            }
            if !has_upstream_channel {
                headwaters.push(idx);
            }
        }
    }

    let mut seeds = if !headwaters.is_empty() {
        headwaters
    } else {
        all_candidates
    };
    if seeds.is_empty() {
        return Vec::new();
    }

    // Deterministic sort: highest elevation first (longest downhill reach),
    // breaking ties by highest flow accumulation, then lowest cell index.
    seeds.sort_by(|&a, &b| {
        field.heights[b]
            .total_cmp(&field.heights[a])
            .then_with(|| field.flow[b].total_cmp(&field.flow[a]))
            .then_with(|| a.cmp(&b))
    });

    let min_sep = (river_width * 4.0)
        .max(field.bounds.width().min(field.bounds.depth()) * 0.15)
        .max(field.step_x.max(field.step_z) * 4.0);
    let min_sep_sq = min_sep * min_sep;

    let mut chosen_starts: Vec<[f32; 2]> = Vec::new();
    let mut existing_channel = vec![false; len];
    let mut channels: Vec<Vec<[f32; 2]>> = Vec::new();
    let max_trace_steps = (cols + rows) * 2;

    for seed_idx in seeds {
        if channels.len() >= count {
            break;
        }
        if existing_channel[seed_idx] {
            continue;
        }

        let sx = seed_idx % cols;
        let sz = seed_idx / cols;
        let start_xz = field.cell_world_xz(sx, sz);

        // Enforce spatial separation between starting headwaters.
        let too_close = chosen_starts.iter().any(|&p| {
            let dx = p[0] - start_xz[0];
            let dz = p[1] - start_xz[1];
            dx * dx + dz * dz < min_sep_sq
        });
        if too_close {
            continue;
        }

        // Trace strictly downhill along the lowest 8-neighbor until reaching
        // the grid border, a local minimum, or an already-carved channel.
        let mut trace_cells = Vec::new();
        let mut cur = seed_idx;
        trace_cells.push(cur);

        for _ in 0..max_trace_steps {
            let cx = cur % cols;
            let cz = cur / cols;
            if cx == 0 || cx + 1 >= cols || cz == 0 || cz + 1 >= rows {
                break;
            }
            let cur_h = field.heights[cur];
            let mut best_next: Option<usize> = None;
            let mut best_h = cur_h;
            let mut best_flow = f32::NEG_INFINITY;

            for (dx, dz) in NEIGHBORS_8 {
                let nx = (cx as isize + dx) as usize;
                let nz = (cz as isize + dz) as usize;
                let n_idx = field.index(nx, nz);
                let nh = field.heights[n_idx];
                if nh < cur_h {
                    let nf = field.flow[n_idx];
                    let better = match best_next {
                        None => true,
                        Some(prev) => {
                            nh < best_h
                                || (nh == best_h
                                    && (nf > best_flow || (nf == best_flow && n_idx < prev)))
                        }
                    };
                    if better {
                        best_next = Some(n_idx);
                        best_h = nh;
                        best_flow = nf;
                    }
                }
            }

            let Some(next) = best_next else {
                break;
            };
            trace_cells.push(next);
            if existing_channel[next] {
                break;
            }
            cur = next;
        }

        // Ignore tiny 1-2 cell micro-pits when longer channels are available.
        if trace_cells.len() < 3 {
            continue;
        }

        for &c in &trace_cells {
            existing_channel[c] = true;
        }
        chosen_starts.push(start_xz);

        let raw_pts: Vec<[f32; 2]> = trace_cells
            .iter()
            .map(|&c| field.cell_world_xz(c % cols, c / cols))
            .collect();
        let smoothed = chaikin_smooth_2d(&raw_pts, 1);
        channels.push(resample_polyline_2d(&smoothed, resample_step));
    }

    channels
}

// ---------------------------------------------------------------------------
// 4. Lake Modifier
// ---------------------------------------------------------------------------

/// Carve a lake basin floor smoothly to `water_y - depth` inside the lake shape,
/// sloping shorelines up at `shore_slope_deg` to meet surrounding terrain,
/// stamping `bed_material`, and setting `field.wetness = 1.0` inside and tapering
/// across the shoreline.
pub fn apply_lake(
    field: &mut TerrainField,
    spec: &TerrainSpec,
    lake: &LakeModifier,
    state: &mut ConstraintState,
) -> Result<LakeReport> {
    ensure!(
        !field.is_empty() && field.cols >= 2 && field.rows >= 2,
        "lake {:?}: terrain field is empty",
        lake.id
    );
    state.ensure_mask_len(field.len());

    let shape = resolve_shape(&lake.shape, &lake.region, spec, &format!("lake {:?}", lake.id))?;
    let bed_mat = resolve_optional_material(
        &lake.bed_material,
        spec,
        &format!("lake {:?} bedMaterial", lake.id),
    )?;
    let center = shape.center_xz();
    let (lo, hi) = shape.aabb_xz();

    let bounds = field.bounds;
    let max_step = field.step_x.max(field.step_z);
    let cell_area = field.step_x * field.step_z;
    let tan_shore = lake.shore_slope_deg.clamp(5.0, 85.0).to_radians().tan();
    let bed_floor_y = (lake.water_y - lake.depth).clamp(bounds.min_y, bounds.max_y);

    // Measure interior area and max inward distance so even compact deep ponds
    // reach full `water_y - depth` at their center.
    let (in_ix0, in_ix1, in_iz0, in_iz1) = aabb_to_grid_range(field, lo, hi, max_step);
    let mut interior_cells = 0usize;
    let mut max_inward = 0.0f32;
    let mut max_rim_above = 0.0f32;

    for iz in in_iz0..=in_iz1 {
        for ix in in_ix0..=in_ix1 {
            let [wx, wz] = field.cell_world_xz(ix, iz);
            let sd = region_signed_distance(shape, wx, wz);
            if sd <= 0.0 {
                interior_cells += 1;
                max_inward = max_inward.max(-sd);
            }
            let h = field.heights[field.index(ix, iz)];
            if h > lake.water_y {
                max_rim_above = max_rim_above.max(h - lake.water_y);
            }
        }
    }

    let nominal_shelf = (1.5 * lake.depth / tan_shore.max(0.05)).max(0.5);
    let shelf_width = if max_inward > 1e-3 {
        nominal_shelf.min((max_inward * 0.75).max(max_step * 0.5))
    } else {
        nominal_shelf
    };

    let wet_reach = (lake.depth / tan_shore.max(0.1)).clamp(3.0, 16.0).max(2.0 * max_step);
    let shore_reach = (max_rim_above / tan_shore.max(0.1))
        .clamp(wet_reach, 48.0);
    let outer_reach = shore_reach.max(wet_reach);

    let (ix0, ix1, iz0, iz1) = aabb_to_grid_range(field, lo, hi, outer_reach + 2.0 * max_step);
    let mat_feather = (wet_reach * 0.4).max(max_step);

    for iz in iz0..=iz1 {
        for ix in ix0..=ix1 {
            let [wx, wz] = field.cell_world_xz(ix, iz);
            let sd = region_signed_distance(shape, wx, wz);
            if sd > outer_reach {
                continue;
            }
            let idx = field.index(ix, iz);
            let old_h = field.heights[idx];

            let new_h = if sd <= 0.0 {
                let inward = -sd;
                let t = smoothstep(0.0, shelf_width, inward);
                let target_basin = (lake.water_y - lake.depth * t).max(bed_floor_y);
                old_h.min(target_basin)
            } else {
                let shore_cap = lake.water_y + sd * tan_shore;
                let carved = old_h.min(shore_cap);
                let release = smoothstep(outer_reach * 0.8, outer_reach, sd);
                carved + (old_h - carved) * release
            }
            .clamp(bounds.min_y, bounds.max_y);

            field.heights[idx] = new_h;

            if sd <= 0.0 {
                field.wetness[idx] = 1.0;
            } else if sd < wet_reach {
                let wet = 1.0 - smoothstep(0.0, wet_reach, sd);
                field.wetness[idx] = field.wetness[idx].max(wet);
            }

            if let Some(m_idx) = bed_mat {
                let alpha = if sd <= 0.0 {
                    1.0
                } else if sd < mat_feather {
                    1.0 - smoothstep(0.0, mat_feather, sd)
                } else {
                    0.0
                };
                if alpha > 1e-4 {
                    stamp_material(field, state, idx, m_idx, alpha);
                }
            }
        }
    }

    field.recompute_derivatives();

    let report = LakeReport {
        id: lake.id.clone(),
        water_y: lake.water_y,
        depth: lake.depth,
        area_m2: interior_cells as f32 * cell_area,
        center,
    };
    state.report.lakes.push(report.clone());
    Ok(report)
}

// ---------------------------------------------------------------------------
// Convenience Dispatcher
// ---------------------------------------------------------------------------

/// Dispatch `Pad`, `Road`, `River`, and `Lake` modifiers against `field`,
/// refreshing surface derivatives when modified. Returns `Ok(true)` if the
/// modifier was a gameplay constraint handled here, or `Ok(false)` otherwise.
pub fn apply_constraint_modifier(
    field: &mut TerrainField,
    spec: &TerrainSpec,
    modifier: &TerrainModifier,
    state: &mut ConstraintState,
) -> Result<bool> {
    match modifier {
        TerrainModifier::Pad(pad) => {
            apply_pad(field, spec, pad, state)?;
            Ok(true)
        }
        TerrainModifier::Road(road) => {
            apply_road(field, spec, road, state)?;
            Ok(true)
        }
        TerrainModifier::River(river) => {
            apply_river(field, spec, river, state)?;
            Ok(true)
        }
        TerrainModifier::Lake(lake) => {
            apply_lake(field, spec, lake, state)?;
            Ok(true)
        }
        _ => Ok(false),
    }
}

// ---------------------------------------------------------------------------
// Shared Geometric & Material Helpers
// ---------------------------------------------------------------------------

fn resolve_shape<'a>(
    shape: &'a Option<RegionShape>,
    region: &'a Option<String>,
    spec: &'a TerrainSpec,
    ctx: &str,
) -> Result<&'a RegionShape> {
    if let Some(s) = shape.as_ref() {
        return Ok(s);
    }
    if let Some(region_id) = region.as_deref() {
        let r = spec
            .region(region_id)
            .ok_or_else(|| anyhow::anyhow!("{ctx} references unknown region {region_id:?}"))?;
        return Ok(&r.shape);
    }
    bail!("{ctx} requires either shape or region")
}

fn resolve_optional_material(
    material: &Option<String>,
    spec: &TerrainSpec,
    ctx: &str,
) -> Result<Option<usize>> {
    match material.as_deref() {
        Some(mat_id) => {
            let idx = spec
                .material_index(mat_id)
                .ok_or_else(|| anyhow::anyhow!("{ctx} references unknown material {mat_id:?}"))?;
            Ok(Some(idx))
        }
        None => Ok(None),
    }
}

fn stamp_material(
    field: &mut TerrainField,
    state: &mut ConstraintState,
    cell_idx: usize,
    material_idx: usize,
    alpha: f32,
) {
    let a = alpha.clamp(0.0, 1.0);
    if a <= 1e-6 {
        return;
    }
    blend_cell_material(field, cell_idx, material_idx, a);
    state.material_stamps.push(MaterialStamp {
        cell_idx,
        material_idx,
        alpha: a,
    });
}

fn blend_cell_material(field: &mut TerrainField, idx: usize, mat_idx: usize, alpha: f32) {
    let mat_count = field.material_count;
    if mat_count == 0 || mat_idx >= mat_count {
        return;
    }
    let a = alpha.clamp(0.0, 1.0);
    if a <= 1e-6 {
        return;
    }
    let base = idx * mat_count;
    if base + mat_count > field.weights.len() {
        return;
    }

    let mut sum = 0.0f32;
    for m in 0..mat_count {
        sum += field.weights[base + m].max(0.0);
    }
    if sum <= 1e-6 {
        field.weights[base] = 1.0;
    }

    let keep = 1.0 - a;
    for m in 0..mat_count {
        field.weights[base + m] = field.weights[base + m].max(0.0) * keep;
    }
    field.weights[base + mat_idx] += a;

    let mut norm = 0.0f32;
    for m in 0..mat_count {
        norm += field.weights[base + m];
    }
    if norm > 1e-6 {
        let inv = 1.0 / norm;
        for m in 0..mat_count {
            field.weights[base + m] *= inv;
        }
    } else {
        field.weights[base..base + mat_count].fill(0.0);
        field.weights[base + mat_idx] = 1.0;
    }
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if edge1 <= edge0 {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn dist_2d(a: [f32; 2], b: [f32; 2]) -> f32 {
    let dx = b[0] - a[0];
    let dz = b[1] - a[1];
    (dx * dx + dz * dz).sqrt()
}

#[inline]
fn point_segment_dist_sq_and_t(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> (f32, f32) {
    let ex = b[0] - a[0];
    let ez = b[1] - a[1];
    let wx = p[0] - a[0];
    let wz = p[1] - a[1];
    let len_sq = ex * ex + ez * ez;
    let t = if len_sq > 1e-12 {
        ((wx * ex + wz * ez) / len_sq).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let dx = wx - ex * t;
    let dz = wz - ez * t;
    (dx * dx + dz * dz, t)
}

fn aabb_to_grid_range(
    field: &TerrainField,
    lo: [f32; 2],
    hi: [f32; 2],
    pad: f32,
) -> (usize, usize, usize, usize) {
    let cols = field.cols as isize;
    let rows = field.rows as isize;
    let ix0 = (((lo[0] - pad - field.bounds.min[0]) / field.step_x).floor() as isize)
        .clamp(0, cols - 1) as usize;
    let ix1 = (((hi[0] + pad - field.bounds.min[0]) / field.step_x).ceil() as isize)
        .clamp(0, cols - 1) as usize;
    let iz0 = (((lo[1] - pad - field.bounds.min[1]) / field.step_z).floor() as isize)
        .clamp(0, rows - 1) as usize;
    let iz1 = (((hi[1] + pad - field.bounds.min[1]) / field.step_z).ceil() as isize)
        .clamp(0, rows - 1) as usize;
    (ix0, ix1, iz0, iz1)
}

fn polyline_length_2d(points: &[[f32; 2]]) -> f32 {
    points.windows(2).map(|w| dist_2d(w[0], w[1])).sum()
}

/// Return the 2D intersection point of open segments `(a, b)` and `(c, d)` if
/// they properly cross.
fn segment_intersection_2d(
    a: [f32; 2],
    b: [f32; 2],
    c: [f32; 2],
    d: [f32; 2],
) -> Option<[f32; 2]> {
    let r = [b[0] - a[0], b[1] - a[1]];
    let s = [d[0] - c[0], d[1] - c[1]];
    let denom = r[0] * s[1] - r[1] * s[0];
    if denom.abs() <= 1e-8 {
        return None;
    }
    let qp = [c[0] - a[0], c[1] - a[1]];
    let t = (qp[0] * s[1] - qp[1] * s[0]) / denom;
    let u = (qp[0] * r[1] - qp[1] * r[0]) / denom;
    if t > 1e-4 && t < 1.0 - 1e-4 && u > 1e-4 && u < 1.0 - 1e-4 {
        Some([a[0] + t * r[0], a[1] + t * r[1]])
    } else {
        None
    }
}

/// Remove self-intersecting 2D loops from a single road leg while preserving
/// exact start and end endpoints.
fn remove_self_intersections_2d(pts: &mut Vec<[f32; 2]>) {
    let mut changed = true;
    let mut guard = 0usize;
    while changed && pts.len() >= 4 && guard < 512 {
        changed = false;
        guard += 1;
        let n = pts.len();
        'outer: for i in 0..(n - 3) {
            for j in ((i + 2)..(n - 1)).rev() {
                if let Some(ip) = segment_intersection_2d(pts[i], pts[i + 1], pts[j], pts[j + 1]) {
                    let mut next = Vec::with_capacity(n - (j - i) + 1);
                    next.extend_from_slice(&pts[..=i]);
                    next.push(ip);
                    next.extend_from_slice(&pts[(j + 1)..]);
                    *pts = next;
                    changed = true;
                    break 'outer;
                }
            }
        }
    }
}

/// Remove tiny backward snapping hooks immediately adjacent to pinned start/end
/// world coordinates after mapping nav-grid endpoints to exact anchor positions.
fn trim_endpoint_snap_hooks(pts: &mut Vec<[f32; 2]>, nav_step: f32) {
    let thresh = nav_step * 1.6;
    while pts.len() >= 3 {
        let n = pts.len();
        let a = pts[n - 3];
        let b = pts[n - 2];
        let c = pts[n - 1];
        if dist_2d(b, c) <= thresh {
            let v1 = [b[0] - a[0], b[1] - a[1]];
            let v2 = [c[0] - b[0], c[1] - b[1]];
            if v1[0] * v2[0] + v1[1] * v2[1] < 0.0 {
                pts.remove(n - 2);
                continue;
            }
        }
        break;
    }
    while pts.len() >= 3 {
        let a = pts[0];
        let b = pts[1];
        let c = pts[2];
        if dist_2d(a, b) <= thresh {
            let v1 = [b[0] - a[0], b[1] - a[1]];
            let v2 = [c[0] - b[0], c[1] - b[1]];
            if v1[0] * v2[0] + v1[1] * v2[1] < 0.0 {
                pts.remove(1);
                continue;
            }
        }
        break;
    }
}

fn append_polyline(dst: &mut Vec<[f32; 2]>, leg: &[[f32; 2]]) {
    for &p in leg {
        if let Some(&last) = dst.last()
            && dist_2d(last, p) <= 1e-4
        {
            continue;
        }
        dst.push(p);
    }
}

fn subdivide_polyline_max_step(points: &[[f32; 2]], max_step: f32) -> Vec<[f32; 2]> {
    if points.len() < 2 {
        return points.to_vec();
    }
    let step = max_step.max(0.25);
    let mut out = Vec::with_capacity(points.len() * 2);
    out.push(points[0]);
    for seg in points.windows(2) {
        let len = dist_2d(seg[0], seg[1]);
        if len <= 1e-5 {
            continue;
        }
        let n = (len / step).ceil().max(1.0) as usize;
        for k in 1..=n {
            let t = k as f32 / n as f32;
            out.push([
                seg[0][0] + (seg[1][0] - seg[0][0]) * t,
                seg[0][1] + (seg[1][1] - seg[0][1]) * t,
            ]);
        }
    }
    out
}

/// Apply `passes` of open-polyline Chaikin corner-cutting while keeping exact
/// start and end endpoints fixed.
fn chaikin_smooth_2d(points: &[[f32; 2]], passes: usize) -> Vec<[f32; 2]> {
    if points.len() < 3 || passes == 0 {
        return points.to_vec();
    }
    let mut cur = points.to_vec();
    for _ in 0..passes {
        if cur.len() < 3 {
            break;
        }
        let mut next = Vec::with_capacity(cur.len() * 2);
        next.push(cur[0]);
        for seg in cur.windows(2) {
            let p0 = seg[0];
            let p1 = seg[1];
            next.push([0.75 * p0[0] + 0.25 * p1[0], 0.75 * p0[1] + 0.25 * p1[1]]);
            next.push([0.25 * p0[0] + 0.75 * p1[0], 0.25 * p0[1] + 0.75 * p1[1]]);
        }
        if let Some(&last) = cur.last() {
            next.push(last);
        }
        cur = next;
    }
    cur
}

/// Resample a 2D polyline at uniform arc-length intervals `<= spacing`, keeping
/// exact start and end endpoints.
fn resample_polyline_2d(points: &[[f32; 2]], spacing: f32) -> Vec<[f32; 2]> {
    if points.len() < 2 {
        return points.to_vec();
    }
    let total = polyline_length_2d(points);
    if total <= 1e-5 {
        return vec![points[0]];
    }
    let sp = spacing.max(0.1);
    let segments = (total / sp).ceil().max(1.0) as usize;
    let step = total / segments as f32;

    let mut out = Vec::with_capacity(segments + 1);
    out.push(points[0]);

    let mut seg_idx = 0usize;
    let mut seg_start_s = 0.0f32;
    let mut seg_len = dist_2d(points[0], points[1]);

    for k in 1..segments {
        let target_s = k as f32 * step;
        while seg_idx + 1 < points.len() - 1 && seg_start_s + seg_len < target_s {
            seg_start_s += seg_len;
            seg_idx += 1;
            seg_len = dist_2d(points[seg_idx], points[seg_idx + 1]);
        }
        let t = if seg_len > 1e-6 {
            ((target_s - seg_start_s) / seg_len).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let a = points[seg_idx];
        let b = points[seg_idx + 1];
        out.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
    }

    if let Some(&last) = points.last() {
        out.push(last);
    }
    out
}

// ---------------------------------------------------------------------------
// Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn test_spec(modifiers: serde_json::Value) -> TerrainSpec {
        serde_json::from_value(json!({
            "id": "constraints_test",
            "seed": 42,
            "bounds": { "min": [-64, -64], "max": [64, 64], "minY": -32, "maxY": 160 },
            "partitionSize": 64,
            "resolution": "draft",
            "regions": [
                {
                    "id": "pad_zone",
                    "shape": { "type": "circle", "center": [0, 0], "radius": 14 },
                    "falloff": 6
                },
                {
                    "id": "upper_ridge",
                    "shape": { "type": "circle", "center": [36, 0], "radius": 10 },
                    "falloff": 6
                },
                {
                    "id": "lake_basin",
                    "shape": { "type": "circle", "center": [0, 0], "radius": 18 },
                    "falloff": 6
                }
            ],
            "modifiers": modifiers
        }))
        .expect("test spec deserializes")
    }

    /// Fill `field` with a uniform linear ramp rising along +X at `slope_deg` degrees.
    fn fill_linear_ramp(field: &mut TerrainField, slope_deg: f32, base_y: f32) {
        let tan_s = slope_deg.to_radians().tan();
        let x0 = field.bounds.min[0];
        for iz in 0..field.rows {
            for ix in 0..field.cols {
                let [wx, _wz] = field.cell_world_xz(ix, iz);
                let idx = field.index(ix, iz);
                field.heights[idx] =
                    (base_y + (wx - x0) * tan_s).clamp(field.bounds.min_y, field.bounds.max_y);
            }
        }
        field.recompute_derivatives();
    }

    #[test]
    fn pad_balances_cut_and_fill_and_flattens_interior_below_half_degree() {
        let spec = test_spec(json!([]));
        let mut field = TerrainField::evaluate_base(&spec).unwrap();
        fill_linear_ramp(&mut field, 20.0, 10.0);

        let pad = PadModifier {
            id: "outpost_pad".to_string(),
            region: Some("pad_zone".to_string()),
            shape: None,
            elevation: None,
            skirt_width: 10.0,
            skirt_slope_deg: 35.0,
            material: Some("soil".to_string()),
        };

        let mut state = ConstraintState::for_field(&field);
        let report = apply_pad(&mut field, &spec, &pad, &mut state).unwrap();

        assert_eq!(report.id, "outpost_pad");
        assert!(report.area_m2 > 500.0, "expected substantial pad area, got {}", report.area_m2);
        assert!(
            report.cut_volume_m3 > 100.0 && report.fill_volume_m3 > 100.0,
            "expected non-trivial cut ({}) and fill ({}) volumes on tilted slope",
            report.cut_volume_m3,
            report.fill_volume_m3
        );
        let imbalance = (report.cut_volume_m3 - report.fill_volume_m3).abs()
            / (report.cut_volume_m3 + report.fill_volume_m3);
        assert!(
            imbalance < 0.05,
            "balanced pad cut ({}) and fill ({}) should closely match (imbalance {imbalance})",
            report.cut_volume_m3,
            report.fill_volume_m3
        );
        assert!(
            report.max_interior_slope_deg < 0.5,
            "interior slope must be < 0.5 deg, got {}",
            report.max_interior_slope_deg
        );

        // Verify sampled interior points sit squarely at `report.elevation` and are flat.
        for [x, z] in [[0.0, 0.0], [6.0, 4.0], [-6.0, -4.0]] {
            let h = field.sample_height(x, z);
            assert!(
                (h - report.elevation).abs() < 1e-3,
                "pad sample at ({x},{z}) height {h} != {}",
                report.elevation
            );
            assert!(
                field.sample_slope_deg(x, z) < 0.5,
                "pad sample slope at ({x},{z}) = {}",
                field.sample_slope_deg(x, z)
            );
        }

        // Verify pad anchor was recorded and material was painted strongly.
        let &(anchor_xz, anchor_y) = state.pads.get("outpost_pad").expect("pad registered");
        assert_eq!(anchor_xz, [0.0, 0.0]);
        assert!((anchor_y - report.elevation).abs() < 1e-4);

        let soil_idx = spec.material_index("soil").unwrap();
        let mut weights = vec![0.0; spec.materials.len()];
        field.sample_weights(0.0, 0.0, &mut weights);
        assert!(weights[soil_idx] > 0.95, "expected soil painted on pad, got {weights:?}");
        assert!((weights.iter().sum::<f32>() - 1.0).abs() < 1e-5);
    }

    #[test]
    fn road_auto_switchback_climbs_steep_slope_within_max_grade() {
        let spec = test_spec(json!([]));
        let mut field_a = TerrainField::evaluate_base(&spec).unwrap();
        // Steep 33-degree ramp rising 52m across 80m of horizontal run!
        fill_linear_ramp(&mut field_a, 33.0, 0.0);
        let mut field_b = field_a.clone();
        let mut field_direct = field_a.clone();

        let road = RoadModifier {
            id: "mountain_switchbacks".to_string(),
            from: SpatialAnchor::Point([-40.0, 0.0]),
            to: SpatialAnchor::Point([40.0, 0.0]),
            waypoints: Vec::new(),
            width: 4.5,
            max_grade: 0.09,
            bank_slope_deg: 35.0,
            auto_switchback: true,
            material: Some("scree".to_string()),
            clearance_margin: 1.5,
        };

        let mut state_a = ConstraintState::for_field(&field_a);
        let report_a = apply_road(&mut field_a, &spec, &road, &mut state_a).unwrap();

        assert!(
            report_a.switchback_count >= 1,
            "steep 33-deg climb with 9% max grade must generate switchbacks, got {} (len={}m)",
            report_a.switchback_count,
            report_a.length_m
        );
        assert!(
            report_a.max_grade_observed <= 0.095,
            "observed max grade {} exceeded 0.095",
            report_a.max_grade_observed
        );
        assert!(
            report_a.compliant,
            "auto-switchback road must be grade-compliant (observed {})",
            report_a.max_grade_observed
        );
        assert!(
            report_a.length_m > 450.0,
            "road climbing ~52m at <=9% must traverse >450m, got {}m",
            report_a.length_m
        );
        assert!(report_a.centerline.len() >= 100);

        // Verify bit-for-bit determinism across repeated invocations.
        let mut state_b = ConstraintState::for_field(&field_b);
        let report_b = apply_road(&mut field_b, &spec, &road, &mut state_b).unwrap();
        assert_eq!(report_a, report_b, "road report must be bit-for-bit deterministic");
        assert_eq!(field_a.heights, field_b.heights, "carved heights must be deterministic");
        assert_eq!(
            state_a.road_exclusion_mask, state_b.road_exclusion_mask,
            "road exclusion mask must be deterministic"
        );

        // Verify road exclusion mask & material painting along centerline.
        let mid = report_a.centerline[report_a.centerline.len() / 2];
        let mx = (((mid[0] - field_a.bounds.min[0]) / field_a.step_x).round() as usize)
            .min(field_a.cols - 1);
        let mz = (((mid[2] - field_a.bounds.min[1]) / field_a.step_z).round() as usize)
            .min(field_a.rows - 1);
        assert!(
            state_a.road_exclusion_mask[field_a.index(mx, mz)] > 0.9,
            "road exclusion mask should be ~1.0 along roadbed"
        );
        let scree_idx = spec.material_index("scree").unwrap();
        let mut weights = vec![0.0; spec.materials.len()];
        field_a.sample_weights(mid[0], mid[2], &mut weights);
        assert!(weights[scree_idx] > 0.7, "expected scree material on roadbed, got {weights:?}");

        // Contrast: disabling auto_switchback on the same 33-deg ramp produces a
        // straight non-compliant road with 0 switchbacks.
        let mut direct_road = road;
        direct_road.auto_switchback = false;
        let mut state_direct = ConstraintState::for_field(&field_direct);
        let report_direct =
            apply_road(&mut field_direct, &spec, &direct_road, &mut state_direct).unwrap();
        assert_eq!(report_direct.switchback_count, 0);
        assert!(
            !report_direct.compliant && report_direct.max_grade_observed > 0.5,
            "direct 33-deg ramp road should report non-compliance, got {}",
            report_direct.max_grade_observed
        );
    }

    #[test]
    fn river_spline_and_autoflow_carve_strictly_monotonic_downhill_channels_and_raise_wetness() {
        // Part A: Spline supplied in reverse (uphill) across an undulating ramp.
        let spec_spline = test_spec(json!([]));
        let mut field_spline = TerrainField::evaluate_base(&spec_spline).unwrap();
        for iz in 0..field_spline.rows {
            for ix in 0..field_spline.cols {
                let [wx, wz] = field_spline.cell_world_xz(ix, iz);
                // General slope down toward +Z with a bump in the middle that
                // monotonic carving must cut straight through.
                let base = 40.0 - (wz + 64.0) * 0.25;
                let bump = 6.0 * (-((wz * wz) / 140.0)).exp();
                let side_walls = (wx.abs() * 0.15).min(12.0);
                let idx = field_spline.index(ix, iz);
                field_spline.heights[idx] = base + bump + side_walls;
            }
        }
        field_spline.recompute_derivatives();
        let pre_center_h = field_spline.sample_height(0.0, 0.0);

        let spline_river = RiverModifier {
            id: "canyon_stream".to_string(),
            // Intentionally provided uphill (low Z=+50 -> high Z=-50).
            source: RiverSource::Spline {
                points: vec![[0.0, 50.0], [4.0, 0.0], [0.0, -50.0]],
            },
            width: 6.0,
            depth: 2.5,
            bank_slope_deg: 35.0,
            monotonic: true,
            bed_material: Some("rock".to_string()),
            bank_material: Some("soil".to_string()),
        };

        let mut state_spline = ConstraintState::for_field(&field_spline);
        let rep_spline =
            apply_river(&mut field_spline, &spec_spline, &spline_river, &mut state_spline).unwrap();

        assert_eq!(rep_spline.channel_count, 1);
        assert!(rep_spline.monotonic_verified, "spline river must be strictly monotonic downhill");
        assert!(rep_spline.cut_volume_m3 > 500.0);
        assert!(rep_spline.water_surface.len() >= 20);
        // Should have auto-oriented from high Z=-50 downstream to low Z=+50.
        assert!(
            rep_spline.water_surface.first().unwrap()[2]
                < rep_spline.water_surface.last().unwrap()[2],
            "river should orient downstream from high end to low end"
        );
        for seg in rep_spline.water_surface.windows(2) {
            assert!(
                seg[1][1] < seg[0][1],
                "water surface must drop strictly monotonically: {} -> {}",
                seg[0][1],
                seg[1][1]
            );
        }
        assert!(
            field_spline.sample_height(4.0, 0.0) < pre_center_h - 2.0,
            "channel must carve below pre-existing bump"
        );
        // Wetness and flow raised along channel & riparian zone (`1.5 * width = 9m`).
        assert!(field_spline.sample_masks(4.0, 0.0).wetness > 0.95);
        assert!(field_spline.sample_masks(4.0, 0.0).flow > 0.85);
        assert!(field_spline.sample_masks(10.0, 0.0).wetness > 0.15);

        // Part B: AutoFlow extraction on a sloped valley terrain with real MFD flow mask.
        let spec_auto = test_spec(json!([
            { "kind": "landform", "primitive": "valley", "amplitude": 36.0, "wavelength": 64.0 }
        ]));
        let mut field_auto = TerrainField::evaluate_base(&spec_auto).unwrap();
        // Tilt valley gently downhill along +Z so flow drains cleanly to the outlet.
        for iz in 0..field_auto.rows {
            for ix in 0..field_auto.cols {
                let [_wx, wz] = field_auto.cell_world_xz(ix, iz);
                let idx = field_auto.index(ix, iz);
                field_auto.heights[idx] += (64.0 - wz) * 0.18;
            }
        }
        field_auto.recompute_derivatives();
        // Refresh flow accumulation on the tilted valley.
        // Re-populate flow by elevating valley floor cells via simple upslope gradient check if needed,
        // or use the already-populated `field_auto.flow` from `evaluate_base`.
        let max_flow = field_auto.flow.iter().copied().fold(0.0f32, f32::max);
        assert!(max_flow > 0.4, "evaluate_base must populate flow mask (max={max_flow})");

        let auto_river = RiverModifier {
            id: "auto_valley_rivers".to_string(),
            source: RiverSource::AutoFlow {
                min_accumulation: 0.35,
                count: 2,
            },
            width: 5.0,
            depth: 2.0,
            bank_slope_deg: 35.0,
            monotonic: true,
            bed_material: Some("rock".to_string()),
            bank_material: None,
        };

        let mut state_auto = ConstraintState::for_field(&field_auto);
        let rep_auto =
            apply_river(&mut field_auto, &spec_auto, &auto_river, &mut state_auto).unwrap();

        assert!(
            rep_auto.channel_count >= 1,
            "AutoFlow should extract at least 1 river channel"
        );
        assert!(rep_auto.monotonic_verified, "AutoFlow channels must be strictly monotonic");
        assert!(rep_auto.total_length_m > 10.0);
        assert!(rep_auto.cut_volume_m3 > 10.0);
        for channel in &rep_auto.channels {
            assert!(channel.len() >= 3);
            for seg in channel.windows(2) {
                assert!(
                    seg[1][1] < seg[0][1],
                    "AutoFlow water surface must drop monotonically: {} -> {}",
                    seg[0][1],
                    seg[1][1]
                );
            }
            let mid = channel[channel.len() / 2];
            assert!(
                field_auto.sample_masks(mid[0], mid[2]).wetness > 0.9,
                "AutoFlow river must raise wetness along channel"
            );
        }
    }

    #[test]
    fn lake_carves_basin_below_water_y_with_wet_shoreline() {
        let spec = test_spec(json!([
            { "kind": "landform", "primitive": "flat", "offsetY": 24.0 }
        ]));
        let mut field = TerrainField::evaluate_base(&spec).unwrap();
        // Reset wetness to zero so we directly verify lake wetness contribution.
        field.wetness.fill(0.0);

        let lake = LakeModifier {
            id: "alpine_tarn".to_string(),
            region: Some("lake_basin".to_string()),
            shape: None,
            water_y: 20.0,
            depth: 5.0,
            shore_slope_deg: 30.0,
            bed_material: Some("soil".to_string()),
        };

        let mut state = ConstraintState::for_field(&field);
        let report = apply_lake(&mut field, &spec, &lake, &mut state).unwrap();

        assert_eq!(report.id, "alpine_tarn");
        assert_eq!(report.water_y, 20.0);
        assert_eq!(report.depth, 5.0);
        assert_eq!(report.center, [0.0, 0.0]);
        assert!(report.area_m2 > 800.0, "expected circular lake area, got {}", report.area_m2);

        // Center must reach `water_y - depth = 15.0`.
        let center_h = field.sample_height(0.0, 0.0);
        assert!(
            (center_h - 15.0).abs() < 0.25,
            "lake center height should be ~15.0, got {center_h}"
        );
        // Mid-basin must be strictly below `water_y`.
        assert!(field.sample_height(8.0, 0.0) < 20.0);
        // Far away remains untouched at 24.0.
        assert!((field.sample_height(56.0, 56.0) - 24.0).abs() < 1e-3);

        // Wetness: 1.0 inside basin, tapered > 0 at shoreline, 0 far away.
        assert!((field.sample_masks(0.0, 0.0).wetness - 1.0).abs() < 1e-4);
        let shore_wet = field.sample_masks(20.0, 0.0).wetness;
        assert!(
            shore_wet > 0.1 && shore_wet < 0.95,
            "expected tapered shoreline wetness at r=20, got {shore_wet}"
        );
        assert!(field.sample_masks(56.0, 56.0).wetness < 1e-4);

        // Bed material stamped strongly on lake floor.
        let soil_idx = spec.material_index("soil").unwrap();
        let mut weights = vec![0.0; spec.materials.len()];
        field.sample_weights(0.0, 0.0, &mut weights);
        assert!(weights[soil_idx] > 0.95, "expected soil on lake bed, got {weights:?}");
    }

    #[test]
    fn named_pad_anchor_resolves_for_downstream_road() {
        let spec = test_spec(json!([]));
        let mut field = TerrainField::evaluate_base(&spec).unwrap();
        fill_linear_ramp(&mut field, 12.0, 5.0);

        let lower_pad = TerrainModifier::Pad(PadModifier {
            id: "lower_camp".to_string(),
            region: None,
            shape: Some(RegionShape::Circle {
                center: [-36.0, -10.0],
                radius: 10.0,
            }),
            elevation: None,
            skirt_width: 6.0,
            skirt_slope_deg: 35.0,
            material: Some("soil".to_string()),
        });
        let upper_pad = TerrainModifier::Pad(PadModifier {
            id: "upper_tower".to_string(),
            region: Some("upper_ridge".to_string()),
            shape: None,
            elevation: None,
            skirt_width: 6.0,
            skirt_slope_deg: 35.0,
            material: Some("rock".to_string()),
        });
        let connecting_road = TerrainModifier::Road(RoadModifier {
            id: "camp_to_tower".to_string(),
            from: SpatialAnchor::Named("lower_camp".to_string()),
            to: SpatialAnchor::Named("upper_tower".to_string()),
            waypoints: Vec::new(),
            width: 4.5,
            max_grade: 0.10,
            bank_slope_deg: 35.0,
            auto_switchback: true,
            material: Some("scree".to_string()),
            clearance_margin: 1.5,
        });

        let mut state = ConstraintState::for_field(&field);
        assert!(apply_constraint_modifier(&mut field, &spec, &lower_pad, &mut state).unwrap());
        assert!(apply_constraint_modifier(&mut field, &spec, &upper_pad, &mut state).unwrap());
        assert!(
            apply_constraint_modifier(&mut field, &spec, &connecting_road, &mut state).unwrap()
        );

        // Non-constraint modifiers return Ok(false).
        let landform = TerrainModifier::Landform(crate::schema::LandformModifier {
            id: None,
            primitive: crate::schema::LandformPrimitive::Flat,
            blend: crate::schema::BlendMode::Add,
            seed_offset: 0,
            amplitude: 0.0,
            wavelength: 64.0,
            octaves: 1,
            lacunarity: 2.0,
            gain: 0.5,
            offset_y: 0.0,
            terrace_steps: 0,
            region: None,
            heightmap: None,
        });
        assert!(!apply_constraint_modifier(&mut field, &spec, &landform, &mut state).unwrap());

        assert_eq!(state.report.pads.len(), 2);
        assert_eq!(state.report.roads.len(), 1);

        let (lower_xz, lower_y) = state.pads["lower_camp"];
        let (upper_xz, upper_y) = state.pads["upper_tower"];
        let road_rep = &state.report.roads[0];
        assert_eq!(road_rep.from, lower_xz);
        assert_eq!(road_rep.to, upper_xz);
        assert!(road_rep.compliant, "connecting road should satisfy max_grade");

        let first = road_rep.centerline.first().unwrap();
        let last = road_rep.centerline.last().unwrap();
        assert!(
            (first[1] - lower_y).abs() < 0.25,
            "road start height {} should match lower_camp pad {}",
            first[1],
            lower_y
        );
        assert!(
            (last[1] - upper_y).abs() < 0.25,
            "road end height {} should match upper_tower pad {}",
            last[1],
            upper_y
        );
    }

    #[test]
    fn constraint_report_roundtrips_and_diagonal_switchbacks_stay_compliant() {
        let spec = test_spec(json!([]));
        let mut field = TerrainField::evaluate_base(&spec).unwrap();
        // Steep 35-deg ramp oriented diagonally (35 deg off X axis) to verify
        // isotropic A* directional coverage and camelCase JSON report round-trip.
        let (sa, ca) = 35.0f32.to_radians().sin_cos();
        let tan35 = 35.0f32.to_radians().tan();
        for iz in 0..field.rows {
            for ix in 0..field.cols {
                let [wx, wz] = field.cell_world_xz(ix, iz);
                let idx = field.index(ix, iz);
                field.heights[idx] = ((wx * ca + wz * sa + 64.0) * tan35)
                    .clamp(field.bounds.min_y, field.bounds.max_y);
            }
        }
        field.recompute_derivatives();

        let mut state = ConstraintState::for_field(&field);
        let road = RoadModifier {
            id: "diagonal_climb".to_string(),
            from: SpatialAnchor::Point([-28.0 * ca, -28.0 * sa]),
            to: SpatialAnchor::Point([28.0 * ca, 28.0 * sa]),
            waypoints: Vec::new(),
            width: 4.5,
            max_grade: 0.09,
            bank_slope_deg: 35.0,
            auto_switchback: true,
            material: Some("scree".to_string()),
            clearance_margin: 1.5,
        };
        let rep = apply_road(&mut field, &spec, &road, &mut state).unwrap();
        assert!(rep.switchback_count >= 1, "expected switchbacks on diagonal 35-deg ramp");
        assert!(
            rep.compliant && rep.max_grade_observed <= 0.095,
            "diagonal ramp road exceeded grade: {}",
            rep.max_grade_observed
        );

        // Verify `reapply_materials` restores constraint material after `evaluate_weights`.
        field.evaluate_weights(&spec);
        state.reapply_materials(&mut field);
        let scree_idx = spec.material_index("scree").unwrap();
        let mid = rep.centerline[rep.centerline.len() / 2];
        let mut w = vec![0.0; spec.materials.len()];
        field.sample_weights(mid[0], mid[2], &mut w);
        assert!(w[scree_idx] > 0.7, "expected scree restored after reapply_materials, got {w:?}");

        // Verify full camelCase serde JSON round-trip of ConstraintReport.
        let val = serde_json::to_value(&state.report).unwrap();
        assert!(val["roads"][0]["maxGradeObserved"].is_number());
        assert!(val["roads"][0]["switchbackCount"].is_number());
        let back: ConstraintReport = serde_json::from_value(val).unwrap();
        assert_eq!(state.report, back);
    }

    #[test]
    fn road_nav_grid_exceeds_legacy_192_axis_cap() {
        let spec: TerrainSpec = serde_json::from_value(json!({
            "id": "wide_road_nav",
            "seed": 3,
            "bounds": { "min": [-256, -256], "max": [256, 256], "minY": -32, "maxY": 160 },
            "partitionSize": 128,
            "resolution": { "minEdge": 2.0, "maxEdge": 8.0, "gridStep": 2.0, "voxelSize": 2.0 },
            "modifiers": [
                { "kind": "landform", "primitive": "flat", "offsetY": 10.0 }
            ]
        }))
        .unwrap();
        let mut field = TerrainField::evaluate_base(&spec).unwrap();
        // Gentle ramp across 512 m world with 2.0 m grid step and 4.0 m road width ->
        // NavGrid uses step = 2.2 m -> 234 x 234 cells (> legacy 192 cap).
        for iz in 0..field.rows {
            for ix in 0..field.cols {
                let [wx, _wz] = field.cell_world_xz(ix, iz);
                let idx = field.index(ix, iz);
                field.heights[idx] = 10.0 + (wx + 256.0) * 0.05;
            }
        }
        field.recompute_derivatives();

        let nav = NavGrid::build(&field, 4.0);
        assert!(
            nav.cols > 192 && nav.rows > 192,
            "expected nav grid axes > 192, got {}x{}",
            nav.cols,
            nav.rows
        );
        assert!(nav.cols <= MAX_ROAD_NAV_AXIS && nav.rows <= MAX_ROAD_NAV_AXIS);

        let mut state = ConstraintState::for_field(&field);
        let road = RoadModifier {
            id: "long_highway".to_string(),
            from: SpatialAnchor::Point([-200.0, -40.0]),
            to: SpatialAnchor::Point([200.0, 40.0]),
            waypoints: Vec::new(),
            width: 4.0,
            max_grade: 0.09,
            bank_slope_deg: 35.0,
            auto_switchback: true,
            material: Some("soil".to_string()),
            clearance_margin: 1.5,
        };
        let rep = apply_road(&mut field, &spec, &road, &mut state).unwrap();
        assert!(
            rep.compliant && rep.length_m > 380.0,
            "expected compliant long highway on >192 nav grid: {rep:?}"
        );
    }
}
