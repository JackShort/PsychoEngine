//! Deterministic landform, semantic region, physical mask, and material weight
//! evaluator for Partitioned 3D Mesh Terrain.
//!
//! All evaluation is strictly deterministic (pure scalar / `glam` math, zero
//! `HashMap` iteration) so identical [`TerrainSpec`] recipes produce bit-identical
//! heightfields, normals, curvatures, and material splat weights across platforms.

use crate::schema::{
    BlendMode, InlineHeightmap, LandformModifier, LandformPrimitive, PaintMode, PaintModifier,
    RegionShape, SemanticRegion, TerrainBounds, TerrainModifier, TerrainSpec, WeightRule,
    WeightsModifier,
};
use anyhow::{Result, bail};
use glam::Vec3;
use std::f32::consts::{PI, TAU};

/// Hard ceiling on per-axis authoring grid samples (`8193 × 8193`, matching UE5
/// 8129+ heightmap tiles) so huge worlds automatically widen `step_x` / `step_z`
/// instead of exhausting memory.
pub const MAX_FIELD_AXIS_SAMPLES: usize = 8193;

/// Interpolated physical erosion and occlusion masks sampled at a world `(x, z)` point.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SurfaceMasks {
    pub flow: f32,
    pub wear: f32,
    pub sediment: f32,
    pub talus: f32,
    pub wetness: f32,
    pub sky_occlusion: f32,
}

/// Authoring-grid representation of a terrain's base elevation field, derivatives,
/// physical erosion/occlusion masks, and per-cell normalized material weights.
#[derive(Clone, Debug)]
pub struct TerrainField {
    pub bounds: TerrainBounds,
    pub cols: usize,
    pub rows: usize,
    pub step_x: f32,
    pub step_z: f32,
    /// Row-major elevations (`z * cols + x`) in world metres.
    pub heights: Vec<f32>,
    /// Row-major outward unit surface normals computed via central differences.
    pub normals: Vec<[f32; 3]>,
    /// Row-major surface slope in degrees (`acos(normal.y.clamp(-1, 1)).to_degrees()`).
    pub slope_deg: Vec<f32>,
    /// Row-major discrete curvature (positive = convex ridge, negative = concave gully).
    pub curvature: Vec<f32>,
    /// Accumulated water flow mask (`0..=1`, populated by Phase 2 erosion).
    pub flow: Vec<f32>,
    /// Hydraulic wear / bedrock exposure mask (`0..=1`).
    pub wear: Vec<f32>,
    /// Deposited alluvial sediment mask (`0..=1`).
    pub sediment: Vec<f32>,
    /// Thermal talus / scree accumulation mask (`0..=1`).
    pub talus: Vec<f32>,
    /// Surface wetness / shoreline / stream moisture mask (`0..=1`).
    pub wetness: Vec<f32>,
    /// Sky visibility occlusion mask (`0..=1`, `1` = occluded cave/overhang interior).
    pub sky_occlusion: Vec<f32>,
    /// Number of declared terrain materials in `spec.materials`.
    pub material_count: usize,
    /// Flat per-cell normalized material weights (`cell * material_count + mat_idx`).
    pub weights: Vec<f32>,
    /// Per-cell road corridor exclusion mask (`0..=1`, populated by `Road` constraint modifiers).
    pub road_mask: Vec<f32>,
}

/// Summary of modifier-stack evaluation (cache hits, erosion telemetry, and constraint reports).
#[derive(Clone, Debug, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EvaluateReport {
    pub cache_hit_prefix: usize,
    pub erosion_backend: String,
    pub erosion_passes: Vec<crate::erosion::ErosionStats>,
    pub constraints: crate::constraints::ConstraintReport,
}

impl TerrainField {
    /// Compute the deterministic `(cols, rows, step_x, step_z)` dimensions that
    /// [`Self::allocate`] will use for `spec`, without allocating grid buffers.
    pub fn planned_dimensions(spec: &TerrainSpec) -> Result<(usize, usize, f32, f32)> {
        spec.validate()?;
        let bounds = spec.bounds;
        let res = spec.resolution.resolve();
        let target_step = res.grid_step.max(0.125);

        let raw_cells_x = (bounds.width() / target_step).ceil().max(1.0) as usize;
        let raw_cells_z = (bounds.depth() / target_step).ceil().max(1.0) as usize;
        let cells_x = raw_cells_x.min(MAX_FIELD_AXIS_SAMPLES - 1);
        let cells_z = raw_cells_z.min(MAX_FIELD_AXIS_SAMPLES - 1);
        let cols = cells_x + 1;
        let rows = cells_z + 1;
        let step_x = bounds.width() / cells_x as f32;
        let step_z = bounds.depth() / cells_z as f32;
        Ok((cols, rows, step_x, step_z))
    }

    /// Allocate an empty, zero-initialized field sized deterministically from `spec`.
    pub fn allocate(spec: &TerrainSpec) -> Result<Self> {
        let (cols, rows, step_x, step_z) = Self::planned_dimensions(spec)?;
        let bounds = spec.bounds;
        let len = cols
            .checked_mul(rows)
            .ok_or_else(|| anyhow::anyhow!("terrain field grid size {cols}x{rows} overflows"))?;
        let material_count = spec.materials.len();
        let weight_len = len.checked_mul(material_count).ok_or_else(|| {
            anyhow::anyhow!("terrain field weight buffer {len}*{material_count} overflows")
        })?;

        Ok(Self {
            bounds,
            cols,
            rows,
            step_x,
            step_z,
            heights: vec![0.0; len],
            normals: vec![[0.0, 1.0, 0.0]; len],
            slope_deg: vec![0.0; len],
            curvature: vec![0.0; len],
            flow: vec![0.0; len],
            wear: vec![0.0; len],
            sediment: vec![0.0; len],
            talus: vec![0.0; len],
            wetness: vec![0.0; len],
            sky_occlusion: vec![0.0; len],
            material_count,
            weights: vec![0.0; weight_len],
            road_mask: vec![0.0; len],
        })
    }

    /// Evaluate the landform, erosion, gameplay constraint (`Pad`/`Road`/`River`/`Lake`),
    /// physical mask, weight, and paint stages of `spec` in exact stack order, optionally
    /// leveraging `cache` (BLAKE3 prefix reuse) and a headless GPU erosion callback.
    pub fn evaluate_stack(
        spec: &TerrainSpec,
        cache: Option<&crate::erosion::ErosionStageCache>,
        mut gpu_erode: Option<
            &mut dyn FnMut(
                &mut TerrainField,
                &crate::schema::ErosionModifier,
            ) -> Result<Option<crate::erosion::ErosionStats>>,
        >,
    ) -> Result<(Self, EvaluateReport)> {
        let digests = crate::cache::PrefixDigests::compute(spec);
        let mut report = EvaluateReport {
            cache_hit_prefix: 0,
            erosion_backend: "none".to_string(),
            erosion_passes: Vec::new(),
            constraints: crate::constraints::ConstraintReport::default(),
        };

        let (mut field, mut constraint_state) = if let Some(c) = cache
            && let Some((prefix_len, snap, saved_constraints)) =
                c.lookup_longest_prefix_with_state(&digests)
        {
            report.cache_hit_prefix = prefix_len;
            if spec.modifiers[..prefix_len]
                .iter()
                .any(|m| matches!(m, TerrainModifier::Erosion(_)))
            {
                report.erosion_backend = "cached".to_string();
            }
            let state = saved_constraints
                .unwrap_or_else(|| crate::constraints::ConstraintState::for_field(&snap));
            (snap, state)
        } else {
            let f = Self::allocate(spec)?;
            let state = crate::constraints::ConstraintState::for_field(&f);
            (f, state)
        };

        let bounds = field.bounds;
        let mut derived_masks = report.cache_hit_prefix > 0;
        let mut height_dirty = false;

        for (idx, modifier) in spec
            .modifiers
            .iter()
            .enumerate()
            .skip(report.cache_hit_prefix)
        {
            match modifier {
                TerrainModifier::Landform(lf) => {
                    field.apply_landform(spec, lf)?;
                    for h in &mut field.heights {
                        *h = h.clamp(bounds.min_y, bounds.max_y);
                    }
                    height_dirty = true;
                    derived_masks = false;
                    if let Some(c) = cache {
                        field.recompute_derivatives();
                        height_dirty = false;
                        c.insert_field_with_state(&digests.stages[idx], &field, &constraint_state);
                    }
                }
                TerrainModifier::Erosion(er) => {
                    if height_dirty {
                        field.recompute_derivatives();
                        height_dirty = false;
                    }
                    let stats = if let Some(cb) = gpu_erode.as_deref_mut()
                        && let Some(gpu_stats) = cb(&mut field, er)?
                    {
                        gpu_stats
                    } else {
                        crate::erosion::apply_erosion_cpu(&mut field, spec, er)
                    };
                    report.erosion_backend = stats.backend.to_string();
                    report.erosion_passes.push(stats);
                    derived_masks = true;
                    if let Some(c) = cache {
                        c.insert_field_with_state(&digests.stages[idx], &field, &constraint_state);
                    }
                }
                TerrainModifier::Pad(_)
                | TerrainModifier::Road(_)
                | TerrainModifier::River(_)
                | TerrainModifier::Lake(_) => {
                    if height_dirty {
                        field.recompute_derivatives();
                    }
                    // Ensure hydrological flow accumulation is populated before AutoFlow rivers.
                    if !derived_masks
                        && matches!(
                            modifier,
                            TerrainModifier::River(r)
                                if matches!(r.source, crate::schema::RiverSource::AutoFlow { .. })
                        )
                    {
                        crate::erosion::derive_physical_masks(&mut field, None);
                        derived_masks = true;
                    }
                    crate::constraints::apply_constraint_modifier(
                        &mut field,
                        spec,
                        modifier,
                        &mut constraint_state,
                    )?;
                    for h in &mut field.heights {
                        *h = h.clamp(bounds.min_y, bounds.max_y);
                    }
                    field.recompute_derivatives();
                    height_dirty = false;
                    constraint_state.ensure_mask_len(field.len());
                    field
                        .road_mask
                        .copy_from_slice(&constraint_state.road_exclusion_mask);
                    if let Some(c) = cache {
                        c.insert_field_with_state(&digests.stages[idx], &field, &constraint_state);
                    }
                }
                _ => {}
            }
        }

        for h in &mut field.heights {
            *h = h.clamp(bounds.min_y, bounds.max_y);
        }
        if height_dirty || report.cache_hit_prefix == 0 {
            field.recompute_derivatives();
        }
        if !derived_masks {
            crate::erosion::derive_physical_masks(&mut field, None);
        }
        constraint_state.ensure_mask_len(field.len());
        if field.road_mask.len() != field.len() {
            field.road_mask.resize(field.len(), 0.0);
        }
        for (dst, &src) in field
            .road_mask
            .iter_mut()
            .zip(constraint_state.road_exclusion_mask.iter())
        {
            *dst = dst.max(src);
        }
        field.evaluate_weights_with_constraints(spec, &constraint_state);
        report.constraints = constraint_state.report;
        Ok((field, report))
    }

    /// Evaluate the base landform stack, erosion (CPU), physical masks, surface
    /// derivatives, and material weights/paint.
    pub fn evaluate_base(spec: &TerrainSpec) -> Result<Self> {
        Ok(Self::evaluate_stack(spec, None, None)?.0)
    }

    /// Number of grid samples (`cols * rows`).
    #[inline]
    pub fn len(&self) -> usize {
        self.cols * self.rows
    }

    /// Returns `true` if the field contains zero samples.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.heights.is_empty()
    }

    /// Row-major sample index for `(x, z)`.
    #[inline]
    pub fn index(&self, x: usize, z: usize) -> usize {
        z * self.cols + x
    }

    /// World `[x, z]` coordinates of grid sample `(ix, iz)`.
    #[inline]
    pub fn cell_world_xz(&self, ix: usize, iz: usize) -> [f32; 2] {
        let wx = if ix + 1 >= self.cols {
            self.bounds.max[0]
        } else {
            self.bounds.min[0] + ix as f32 * self.step_x
        };
        let wz = if iz + 1 >= self.rows {
            self.bounds.max[1]
        } else {
            self.bounds.min[1] + iz as f32 * self.step_z
        };
        [wx, wz]
    }

    /// Recompute unit outward normals, slope angles in degrees, and discrete curvature
    /// from the current `heights` buffer.
    pub fn recompute_derivatives(&mut self) {
        let cols = self.cols;
        let rows = self.rows;
        let inv_step_x = 1.0 / self.step_x;
        let inv_step_z = 1.0 / self.step_z;
        let inv_two_step_x = 0.5 * inv_step_x;
        let inv_two_step_z = 0.5 * inv_step_z;

        for iz in 0..rows {
            let row_off = iz * cols;
            let z_prev = iz.saturating_sub(1);
            let z_next = (iz + 1).min(rows - 1);
            for ix in 0..cols {
                let idx = row_off + ix;
                let x_prev = ix.saturating_sub(1);
                let x_next = (ix + 1).min(cols - 1);

                let dh_dx = if ix == 0 {
                    (self.heights[row_off + x_next] - self.heights[idx]) * inv_step_x
                } else if ix + 1 == cols {
                    (self.heights[idx] - self.heights[row_off + x_prev]) * inv_step_x
                } else {
                    (self.heights[row_off + x_next] - self.heights[row_off + x_prev])
                        * inv_two_step_x
                };

                let dh_dz = if iz == 0 {
                    (self.heights[z_next * cols + ix] - self.heights[idx]) * inv_step_z
                } else if iz + 1 == rows {
                    (self.heights[idx] - self.heights[z_prev * cols + ix]) * inv_step_z
                } else {
                    (self.heights[z_next * cols + ix] - self.heights[z_prev * cols + ix])
                        * inv_two_step_z
                };

                let n = Vec3::new(-dh_dx, 1.0, -dh_dz).normalize_or(Vec3::Y);
                self.normals[idx] = n.to_array();
                self.slope_deg[idx] = n.y.clamp(-1.0, 1.0).acos().to_degrees();

                // Discrete Laplacian scaled by 1 / step, positive on convex ridges
                // and negative in concave gullies. Use interior stencil at borders
                // so linear ramps report zero curvature everywhere.
                let (hl, hcx, hr) = if ix == 0 && cols >= 3 {
                    (
                        self.heights[row_off],
                        self.heights[row_off + 1],
                        self.heights[row_off + 2],
                    )
                } else if ix + 1 == cols && cols >= 3 {
                    (
                        self.heights[row_off + cols - 3],
                        self.heights[row_off + cols - 2],
                        self.heights[row_off + cols - 1],
                    )
                } else {
                    (
                        self.heights[row_off + x_prev],
                        self.heights[idx],
                        self.heights[row_off + x_next],
                    )
                };

                let (hd, hcz, hu) = if iz == 0 && rows >= 3 {
                    (
                        self.heights[ix],
                        self.heights[cols + ix],
                        self.heights[2 * cols + ix],
                    )
                } else if iz + 1 == rows && rows >= 3 {
                    (
                        self.heights[(rows - 3) * cols + ix],
                        self.heights[(rows - 2) * cols + ix],
                        self.heights[(rows - 1) * cols + ix],
                    )
                } else {
                    (
                        self.heights[z_prev * cols + ix],
                        self.heights[idx],
                        self.heights[z_next * cols + ix],
                    )
                };

                let lap_x = (2.0 * hcx - hl - hr) * inv_two_step_x;
                let lap_z = (2.0 * hcz - hd - hu) * inv_two_step_z;
                self.curvature[idx] = 0.5 * (lap_x + lap_z);
            }
        }
    }

    /// Evaluate baseline material weights followed by all `Weights` and `Paint`
    /// modifiers in stack order, normalizing weights to sum to `1.0` per cell.
    pub fn evaluate_weights(&mut self, spec: &TerrainSpec) {
        self.evaluate_weights_with_constraints(spec, &crate::constraints::ConstraintState::default());
    }

    /// Evaluate baseline material weights, `Weights` biome rules, constraint
    /// material stamps (`Pad`/`Road`/`River`/`Lake`), and explicit `Paint` strokes,
    /// normalizing weights to sum to `1.0` per cell.
    pub fn evaluate_weights_with_constraints(
        &mut self,
        spec: &TerrainSpec,
        constraints: &crate::constraints::ConstraintState,
    ) {
        let len = self.len();
        let mat_count = self.material_count;
        if len == 0 || mat_count == 0 {
            return;
        }

        self.weights.fill(0.0);

        let has_weights_modifier = spec
            .modifiers
            .iter()
            .any(|m| matches!(m, TerrainModifier::Weights(_)));
        let auto_rock = if !has_weights_modifier {
            spec.material_index("rock").filter(|&idx| idx != 0)
        } else {
            None
        };

        for i in 0..len {
            let base = i * mat_count;
            if let Some(rock_idx) = auto_rock {
                // Smoothly blend rock in around 38 deg slopes when no Weights modifier overrides.
                let rock_w = smoothstep(34.0, 42.0, self.slope_deg[i]);
                self.weights[base] = 1.0 - rock_w;
                self.weights[base + rock_idx] = rock_w;
            } else {
                self.weights[base] = 1.0;
            }
        }

        for modifier in &spec.modifiers {
            if let TerrainModifier::Weights(w) = modifier {
                self.apply_weights(spec, w);
            }
        }

        if !constraints.material_stamps.is_empty() {
            constraints.reapply_materials(self);
        }

        for modifier in &spec.modifiers {
            if let TerrainModifier::Paint(p) = modifier {
                self.apply_paint(spec, p);
            }
        }

        self.normalize_weights();
    }

    /// Normalize every cell's material weight vector to sum to `1.0`.
    pub fn normalize_weights(&mut self) {
        let mat_count = self.material_count;
        if mat_count == 0 {
            return;
        }
        for cell in self.weights.chunks_exact_mut(mat_count) {
            let mut sum = 0.0f32;
            for w in cell.iter_mut() {
                if !w.is_finite() || *w < 0.0 {
                    *w = 0.0;
                }
                sum += *w;
            }
            if sum > 1e-6 {
                let inv = 1.0 / sum;
                for w in cell.iter_mut() {
                    *w *= inv;
                }
            } else {
                cell.fill(0.0);
                cell[0] = 1.0;
            }
        }
    }

    /// Bilinearly sample terrain elevation at world `(x, z)`.
    pub fn sample_height(&self, x: f32, z: f32) -> f32 {
        let (i00, i10, i01, i11, tx, tz) = self.bilinear_indices(x, z);
        bilerp(
            self.heights[i00],
            self.heights[i10],
            self.heights[i01],
            self.heights[i11],
            tx,
            tz,
        )
    }

    /// Bilinearly sample and re-normalize the unit outward surface normal at world `(x, z)`.
    pub fn sample_normal(&self, x: f32, z: f32) -> [f32; 3] {
        let (i00, i10, i01, i11, tx, tz) = self.bilinear_indices(x, z);
        let n00 = self.normals[i00];
        let n10 = self.normals[i10];
        let n01 = self.normals[i01];
        let n11 = self.normals[i11];
        let nx = bilerp(n00[0], n10[0], n01[0], n11[0], tx, tz);
        let ny = bilerp(n00[1], n10[1], n01[1], n11[1], tx, tz);
        let nz = bilerp(n00[2], n10[2], n01[2], n11[2], tx, tz);
        Vec3::new(nx, ny, nz).normalize_or(Vec3::Y).to_array()
    }

    /// Bilinearly sample slope angle in degrees at world `(x, z)`.
    pub fn sample_slope_deg(&self, x: f32, z: f32) -> f32 {
        let (i00, i10, i01, i11, tx, tz) = self.bilinear_indices(x, z);
        bilerp(
            self.slope_deg[i00],
            self.slope_deg[i10],
            self.slope_deg[i01],
            self.slope_deg[i11],
            tx,
            tz,
        )
    }

    /// Bilinearly sample surface curvature at world `(x, z)`.
    pub fn sample_curvature(&self, x: f32, z: f32) -> f32 {
        let (i00, i10, i01, i11, tx, tz) = self.bilinear_indices(x, z);
        bilerp(
            self.curvature[i00],
            self.curvature[i10],
            self.curvature[i01],
            self.curvature[i11],
            tx,
            tz,
        )
    }

    /// Bilinearly sample per-material weights at world `(x, z)` into `out`,
    /// normalized so the populated entries sum to `1.0`.
    pub fn sample_weights(&self, x: f32, z: f32, out: &mut [f32]) {
        out.fill(0.0);
        let count = out.len().min(self.material_count);
        if count == 0 {
            return;
        }
        let (i00, i10, i01, i11, tx, tz) = self.bilinear_indices(x, z);
        let b00 = i00 * self.material_count;
        let b10 = i10 * self.material_count;
        let b01 = i01 * self.material_count;
        let b11 = i11 * self.material_count;

        let mut sum = 0.0f32;
        for m in 0..count {
            let v = bilerp(
                self.weights[b00 + m],
                self.weights[b10 + m],
                self.weights[b01 + m],
                self.weights[b11 + m],
                tx,
                tz,
            )
            .max(0.0);
            out[m] = v;
            sum += v;
        }
        if sum > 1e-6 {
            let inv = 1.0 / sum;
            for v in &mut out[..count] {
                *v *= inv;
            }
        } else {
            out[0] = 1.0;
        }
    }

    /// Bilinearly sample all physical erosion and occlusion masks at world `(x, z)`.
    pub fn sample_masks(&self, x: f32, z: f32) -> SurfaceMasks {
        let (i00, i10, i01, i11, tx, tz) = self.bilinear_indices(x, z);
        SurfaceMasks {
            flow: bilerp(
                self.flow[i00],
                self.flow[i10],
                self.flow[i01],
                self.flow[i11],
                tx,
                tz,
            ),
            wear: bilerp(
                self.wear[i00],
                self.wear[i10],
                self.wear[i01],
                self.wear[i11],
                tx,
                tz,
            ),
            sediment: bilerp(
                self.sediment[i00],
                self.sediment[i10],
                self.sediment[i01],
                self.sediment[i11],
                tx,
                tz,
            ),
            talus: bilerp(
                self.talus[i00],
                self.talus[i10],
                self.talus[i01],
                self.talus[i11],
                tx,
                tz,
            ),
            wetness: bilerp(
                self.wetness[i00],
                self.wetness[i10],
                self.wetness[i01],
                self.wetness[i11],
                tx,
                tz,
            ),
            sky_occlusion: bilerp(
                self.sky_occlusion[i00],
                self.sky_occlusion[i10],
                self.sky_occlusion[i01],
                self.sky_occlusion[i11],
                tx,
                tz,
            ),
        }
    }

    /// Bilinearly sample the road corridor exclusion mask (`0..=1`) at world `(x, z)`.
    pub fn sample_road_mask(&self, x: f32, z: f32) -> f32 {
        if self.road_mask.len() != self.len() || self.is_empty() {
            return 0.0;
        }
        let (i00, i10, i01, i11, tx, tz) = self.bilinear_indices(x, z);
        bilerp(
            self.road_mask[i00],
            self.road_mask[i10],
            self.road_mask[i01],
            self.road_mask[i11],
            tx,
            tz,
        )
        .clamp(0.0, 1.0)
    }

    #[inline]
    fn bilinear_indices(&self, x: f32, z: f32) -> (usize, usize, usize, usize, f32, f32) {
        let max_x = (self.cols - 1) as f32;
        let max_z = (self.rows - 1) as f32;
        let fx = ((x - self.bounds.min[0]) / self.step_x).clamp(0.0, max_x);
        let fz = ((z - self.bounds.min[1]) / self.step_z).clamp(0.0, max_z);
        let x0 = (fx.floor() as usize).min(self.cols - 1);
        let z0 = (fz.floor() as usize).min(self.rows - 1);
        let x1 = (x0 + 1).min(self.cols - 1);
        let z1 = (z0 + 1).min(self.rows - 1);
        let tx = (fx - x0 as f32).clamp(0.0, 1.0);
        let tz = (fz - z0 as f32).clamp(0.0, 1.0);
        (
            z0 * self.cols + x0,
            z0 * self.cols + x1,
            z1 * self.cols + x0,
            z1 * self.cols + x1,
            tx,
            tz,
        )
    }

    fn apply_landform(&mut self, spec: &TerrainSpec, lf: &LandformModifier) -> Result<()> {
        let region = match &lf.region {
            Some(id) => Some(
                spec.region(id)
                    .ok_or_else(|| anyhow::anyhow!("unknown landform region {id:?}"))?,
            ),
            None => None,
        };
        if lf.primitive == LandformPrimitive::Heightmap && lf.heightmap.is_none() {
            bail!("heightmap landform requires an inline heightmap");
        }

        let seed = spec.seed.wrapping_add(lf.seed_offset);
        let (frame_center, frame_half) = match region {
            Some(r) => {
                let (lo, hi) = r.shape.aabb_xz();
                let cx = 0.5 * (lo[0] + hi[0]);
                let cz = 0.5 * (lo[1] + hi[1]);
                let hx = (0.5 * (hi[0] - lo[0]) + r.falloff).max(1.0);
                let hz = (0.5 * (hi[1] - lo[1]) + r.falloff).max(1.0);
                ([cx, cz], [hx, hz])
            }
            None => (
                self.bounds.center_xz(),
                [
                    (0.5 * self.bounds.width()).max(1.0),
                    (0.5 * self.bounds.depth()).max(1.0),
                ],
            ),
        };

        let cols = self.cols;
        let rows = self.rows;
        for iz in 0..rows {
            for ix in 0..cols {
                let [wx, wz] = self.cell_world_xz(ix, iz);
                let mask = match region {
                    Some(r) => region_mask(r, wx, wz),
                    None => 1.0,
                };
                if mask <= 0.0 {
                    continue;
                }
                let val = eval_landform_sample(
                    lf,
                    wx,
                    wz,
                    seed,
                    self.bounds,
                    frame_center,
                    frame_half,
                );
                let idx = iz * cols + ix;
                let cur = self.heights[idx];
                self.heights[idx] = match lf.blend {
                    BlendMode::Add => cur + val * mask,
                    BlendMode::Replace => cur + (val - cur) * mask,
                    BlendMode::Max => cur + (cur.max(val) - cur) * mask,
                    BlendMode::Min => cur + (cur.min(val) - cur) * mask,
                    BlendMode::Multiply => cur + (cur * val - cur) * mask,
                };
            }
        }
        Ok(())
    }

    fn apply_weights(&mut self, spec: &TerrainSpec, modifier: &WeightsModifier) {
        let mat_count = self.material_count;
        let elev_span = (self.bounds.height() * 0.06).clamp(1.0, 12.0);
        let cols = self.cols;
        let rows = self.rows;

        for rule in &modifier.rules {
            let Some(mat_idx) = spec.material_index(&rule.material) else {
                continue;
            };
            let region = rule.region.as_deref().and_then(|id| spec.region(id));
            let soft = (1.0 - rule.sharpness.clamp(0.0, 1.0)).max(0.02);

            for iz in 0..rows {
                for ix in 0..cols {
                    let idx = iz * cols + ix;
                    let [wx, wz] = self.cell_world_xz(ix, iz);
                    let factor = self.eval_weight_rule(rule, region, idx, wx, wz, soft, elev_span);
                    let alpha = (factor * rule.strength).clamp(0.0, 1.0);
                    if alpha <= 0.0 {
                        continue;
                    }
                    let base = idx * mat_count;
                    let keep = 1.0 - alpha;
                    for m in 0..mat_count {
                        self.weights[base + m] *= keep;
                    }
                    self.weights[base + mat_idx] += alpha;
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn eval_weight_rule(
        &self,
        rule: &WeightRule,
        region: Option<&SemanticRegion>,
        idx: usize,
        wx: f32,
        wz: f32,
        soft: f32,
        elev_span: f32,
    ) -> f32 {
        let mut factor = 1.0f32;

        if let Some(r) = region {
            factor *= region_mask(r, wx, wz);
            if factor <= 0.0 {
                return 0.0;
            }
        }

        let h = self.heights[idx];
        if let Some(min_e) = rule.min_elevation {
            let w = (elev_span * soft).max(1e-4);
            factor *= smoothstep(min_e - w, min_e + w, h);
        }
        if let Some(max_e) = rule.max_elevation {
            let w = (elev_span * soft).max(1e-4);
            factor *= 1.0 - smoothstep(max_e - w, max_e + w, h);
        }

        let slope = self.slope_deg[idx];
        if let Some(min_s) = rule.min_slope_deg {
            let w = (12.0 * soft).max(1e-3);
            factor *= smoothstep((min_s - w).max(0.0), (min_s + w).min(90.0), slope);
        }
        if let Some(max_s) = rule.max_slope_deg {
            let w = (12.0 * soft).max(1e-3);
            factor *= 1.0 - smoothstep((max_s - w).max(0.0), (max_s + w).min(90.0), slope);
        }

        let curv = self.curvature[idx];
        if let Some(min_c) = rule.min_curvature {
            let w = (0.25 * soft).max(1e-4);
            factor *= smoothstep(min_c - w, min_c + w, curv);
        }
        if let Some(max_c) = rule.max_curvature {
            let w = (0.25 * soft).max(1e-4);
            factor *= 1.0 - smoothstep(max_c - w, max_c + w, curv);
        }

        let mask_gate = |val: f32, thresh: f32| -> f32 {
            if thresh <= 0.0 {
                return 1.0;
            }
            let w = (0.2 * soft).min(thresh).max(1e-4);
            smoothstep(thresh - w, thresh + w, val)
        };

        if let Some(min_flow) = rule.min_flow {
            factor *= mask_gate(self.flow[idx], min_flow);
        }
        if let Some(min_wear) = rule.min_wear {
            factor *= mask_gate(self.wear[idx], min_wear);
        }
        if let Some(min_sed) = rule.min_sediment {
            factor *= mask_gate(self.sediment[idx], min_sed);
        }
        if let Some(min_talus) = rule.min_talus {
            factor *= mask_gate(self.talus[idx], min_talus);
        }
        if let Some(min_wet) = rule.min_wetness {
            factor *= mask_gate(self.wetness[idx], min_wet);
        }
        if rule.cave_interior {
            // `sky_occlusion` stores sky visibility (1.0 open ridge, lower in gullies/caves).
            factor *= smoothstep(0.5, 0.85, 1.0 - self.sky_occlusion[idx]);
        }
        if rule.ceiling {
            factor *= smoothstep(0.0, 0.35, -self.normals[idx][1]);
        }

        factor.clamp(0.0, 1.0)
    }

    fn apply_paint(&mut self, spec: &TerrainSpec, pt: &PaintModifier) {
        let Some(mat_idx) = spec.material_index(&pt.material) else {
            return;
        };
        if pt.points.is_empty() || pt.radius <= 0.0 || pt.weight <= 0.0 {
            return;
        }
        let mat_count = self.material_count;
        let inner = pt.radius * pt.core.clamp(0.0, 1.0);
        let cols = self.cols;
        let rows = self.rows;

        // Bound iteration tightly to the stroke AABB padded by brush radius.
        let mut lo = [f32::INFINITY; 2];
        let mut hi = [f32::NEG_INFINITY; 2];
        for p in &pt.points {
            lo[0] = lo[0].min(p[0]);
            lo[1] = lo[1].min(p[1]);
            hi[0] = hi[0].max(p[0]);
            hi[1] = hi[1].max(p[1]);
        }
        let ix0 = (((lo[0] - pt.radius - self.bounds.min[0]) / self.step_x).floor() as isize)
            .clamp(0, cols as isize - 1) as usize;
        let ix1 = (((hi[0] + pt.radius - self.bounds.min[0]) / self.step_x).ceil() as isize)
            .clamp(0, cols as isize - 1) as usize;
        let iz0 = (((lo[1] - pt.radius - self.bounds.min[1]) / self.step_z).floor() as isize)
            .clamp(0, rows as isize - 1) as usize;
        let iz1 = (((hi[1] + pt.radius - self.bounds.min[1]) / self.step_z).ceil() as isize)
            .clamp(0, rows as isize - 1) as usize;

        for iz in iz0..=iz1 {
            for ix in ix0..=ix1 {
                let [wx, wz] = self.cell_world_xz(ix, iz);
                let dist = distance_to_polyline_2d([wx, wz], &pt.points);
                if dist >= pt.radius {
                    continue;
                }
                let brush = if dist <= inner {
                    1.0
                } else {
                    1.0 - smoothstep(inner, pt.radius, dist)
                };
                let alpha = (brush * pt.weight).clamp(0.0, 1.0);
                if alpha <= 0.0 {
                    continue;
                }
                let base = (iz * cols + ix) * mat_count;
                match pt.mode {
                    PaintMode::Set => {
                        let keep = 1.0 - alpha;
                        for m in 0..mat_count {
                            self.weights[base + m] *= keep;
                        }
                        self.weights[base + mat_idx] += alpha;
                    }
                    PaintMode::Add => {
                        self.weights[base + mat_idx] += alpha;
                    }
                    PaintMode::Erase => {
                        self.weights[base + mat_idx] *= 1.0 - alpha;
                    }
                }
            }
        }
    }
}

/// Evaluate a semantic region's smooth falloff mask in `[0.0, 1.0]` at world `(x, z)`.
///
/// Returns `1.0` inside or on the boundary of the region, smoothly transitions
/// via cubic smoothstep over `region.falloff` metres outside the boundary, and
/// returns `0.0` at or beyond `region.falloff`.
pub fn region_mask(region: &SemanticRegion, x: f32, z: f32) -> f32 {
    let sd = region_signed_distance(&region.shape, x, z);
    if sd <= 0.0 {
        return 1.0;
    }
    if region.falloff <= 1e-6 || sd >= region.falloff {
        return 0.0;
    }
    let t = (sd / region.falloff).clamp(0.0, 1.0);
    1.0 - t * t * (3.0 - 2.0 * t)
}

/// Exact 2D signed distance to a [`RegionShape`] (`<= 0` inside, `> 0` outside).
pub fn region_signed_distance(shape: &RegionShape, x: f32, z: f32) -> f32 {
    match shape {
        RegionShape::Circle { center, radius } => {
            let dx = x - center[0];
            let dz = z - center[1];
            (dx * dx + dz * dz).sqrt() - *radius
        }
        RegionShape::Rect { min, max } => {
            let cx = 0.5 * (min[0] + max[0]);
            let cz = 0.5 * (min[1] + max[1]);
            let hx = 0.5 * (max[0] - min[0]);
            let hz = 0.5 * (max[1] - min[1]);
            let qx = (x - cx).abs() - hx;
            let qz = (z - cz).abs() - hz;
            let ox = qx.max(0.0);
            let oz = qz.max(0.0);
            (ox * ox + oz * oz).sqrt() + qx.max(qz).min(0.0)
        }
        RegionShape::Polygon { points } => {
            let n = points.len();
            if n < 3 {
                return f32::INFINITY;
            }
            let mut min_dist_sq = f32::INFINITY;
            let mut inside = false;
            for i in 0..n {
                let a = points[i];
                let b = points[(i + 1) % n];
                let dist_sq = point_segment_dist_sq([x, z], a, b);
                if dist_sq < min_dist_sq {
                    min_dist_sq = dist_sq;
                }
                if (a[1] > z) != (b[1] > z) {
                    let x_int = a[0] + (z - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
                    if x < x_int {
                        inside = !inside;
                    }
                }
            }
            let dist = min_dist_sq.sqrt();
            if inside { -dist } else { dist }
        }
    }
}

// ---------------------------------------------------------------------------
// Portable deterministic scalar noise primitives
// ---------------------------------------------------------------------------

#[inline]
fn mix32(mut h: u32) -> u32 {
    h ^= h >> 16;
    h = h.wrapping_mul(0x7feb_352d);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846c_a68b);
    h ^= h >> 16;
    h
}

/// Deterministic 2D integer lattice hash.
#[inline]
pub fn hash2_u32(ix: i32, iz: i32, seed: u32) -> u32 {
    let mut h = seed.wrapping_mul(0x9e37_79b9);
    h ^= (ix as u32).wrapping_mul(0x85eb_ca6b);
    h = mix32(h);
    h ^= (iz as u32).wrapping_mul(0xc2b2_ae35);
    mix32(h)
}

/// Deterministic 3D integer lattice hash.
#[inline]
pub fn hash3_u32(ix: i32, iy: i32, iz: i32, seed: u32) -> u32 {
    let mut h = seed.wrapping_mul(0x9e37_79b9);
    h ^= (ix as u32).wrapping_mul(0x85eb_ca6b);
    h = mix32(h);
    h ^= (iy as u32).wrapping_mul(0xc2b2_ae35);
    h = mix32(h);
    h ^= (iz as u32).wrapping_mul(0x27d4_eb2f);
    mix32(h)
}

#[inline]
fn u32_to_unit_f32(h: u32) -> f32 {
    (h >> 8) as f32 * (1.0 / 16_777_216.0)
}

#[inline]
fn u32_to_signed_f32(h: u32) -> f32 {
    u32_to_unit_f32(h) * 2.0 - 1.0
}

#[inline]
fn quintic(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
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
fn bilerp(v00: f32, v10: f32, v01: f32, v11: f32, tx: f32, tz: f32) -> f32 {
    let a = v00 + (v10 - v00) * tx;
    let b = v01 + (v11 - v01) * tx;
    a + (b - a) * tz
}

/// Deterministic C²-smooth 2D value noise in `[-1.0, 1.0]`.
pub fn value_noise_2d(x: f32, z: f32, seed: u32) -> f32 {
    let fx = x.floor();
    let fz = z.floor();
    let ix = fx as i32;
    let iz = fz as i32;
    let ux = quintic(x - fx);
    let uz = quintic(z - fz);

    let v00 = u32_to_signed_f32(hash2_u32(ix, iz, seed));
    let v10 = u32_to_signed_f32(hash2_u32(ix.wrapping_add(1), iz, seed));
    let v01 = u32_to_signed_f32(hash2_u32(ix, iz.wrapping_add(1), seed));
    let v11 = u32_to_signed_f32(hash2_u32(ix.wrapping_add(1), iz.wrapping_add(1), seed));
    bilerp(v00, v10, v01, v11, ux, uz)
}

/// Deterministic C²-smooth 3D value noise in `[-1.0, 1.0]`.
pub fn value_noise_3d(x: f32, y: f32, z: f32, seed: u32) -> f32 {
    let fx = x.floor();
    let fy = y.floor();
    let fz = z.floor();
    let ix = fx as i32;
    let iy = fy as i32;
    let iz = fz as i32;
    let ux = quintic(x - fx);
    let uy = quintic(y - fy);
    let uz = quintic(z - fz);

    let v000 = u32_to_signed_f32(hash3_u32(ix, iy, iz, seed));
    let v100 = u32_to_signed_f32(hash3_u32(ix.wrapping_add(1), iy, iz, seed));
    let v010 = u32_to_signed_f32(hash3_u32(ix, iy.wrapping_add(1), iz, seed));
    let v110 = u32_to_signed_f32(hash3_u32(ix.wrapping_add(1), iy.wrapping_add(1), iz, seed));
    let v001 = u32_to_signed_f32(hash3_u32(ix, iy, iz.wrapping_add(1), seed));
    let v101 = u32_to_signed_f32(hash3_u32(ix.wrapping_add(1), iy, iz.wrapping_add(1), seed));
    let v011 = u32_to_signed_f32(hash3_u32(ix, iy.wrapping_add(1), iz.wrapping_add(1), seed));
    let v111 = u32_to_signed_f32(hash3_u32(
        ix.wrapping_add(1),
        iy.wrapping_add(1),
        iz.wrapping_add(1),
        seed,
    ));

    let c0 = bilerp(v000, v100, v010, v110, ux, uy);
    let c1 = bilerp(v001, v101, v011, v111, ux, uy);
    c0 + (c1 - c0) * uz
}

/// Normalized 2D fractal Brownian motion in `[-1.0, 1.0]`.
pub fn fbm_2d(
    x: f32,
    z: f32,
    wavelength: f32,
    octaves: u8,
    lacunarity: f32,
    gain: f32,
    seed: u32,
) -> f32 {
    if octaves == 0 {
        return 0.0;
    }
    let mut freq = 1.0 / wavelength.max(1e-4);
    let mut amp = 1.0f32;
    let mut sum = 0.0f32;
    let mut norm = 0.0f32;
    for oct in 0..octaves {
        let oct_seed = seed.wrapping_add((oct as u32).wrapping_mul(1013));
        sum += amp * value_noise_2d(x * freq, z * freq, oct_seed);
        norm += amp;
        freq *= lacunarity;
        amp *= gain;
    }
    if norm > 1e-6 { sum / norm } else { 0.0 }
}

/// Normalized 3D fractal Brownian motion in `[-1.0, 1.0]`.
pub fn fbm_3d(
    x: f32,
    y: f32,
    z: f32,
    wavelength: f32,
    octaves: u8,
    lacunarity: f32,
    gain: f32,
    seed: u32,
) -> f32 {
    if octaves == 0 {
        return 0.0;
    }
    let mut freq = 1.0 / wavelength.max(1e-4);
    let mut amp = 1.0f32;
    let mut sum = 0.0f32;
    let mut norm = 0.0f32;
    for oct in 0..octaves {
        let oct_seed = seed.wrapping_add((oct as u32).wrapping_mul(1619));
        sum += amp * value_noise_3d(x * freq, y * freq, z * freq, oct_seed);
        norm += amp;
        freq *= lacunarity;
        amp *= gain;
    }
    if norm > 1e-6 { sum / norm } else { 0.0 }
}

/// Normalized 2D ridged multifractal noise in `[0.0, 1.0]`.
pub fn ridged_2d(
    x: f32,
    z: f32,
    wavelength: f32,
    octaves: u8,
    lacunarity: f32,
    gain: f32,
    seed: u32,
) -> f32 {
    if octaves == 0 {
        return 0.0;
    }
    let mut freq = 1.0 / wavelength.max(1e-4);
    let mut amp = 1.0f32;
    let mut weight = 1.0f32;
    let mut sum = 0.0f32;
    let mut norm = 0.0f32;
    for oct in 0..octaves {
        let oct_seed = seed.wrapping_add((oct as u32).wrapping_mul(2027));
        let n = 1.0 - value_noise_2d(x * freq, z * freq, oct_seed).abs();
        let signal = (n * n) * weight;
        weight = (signal * 1.6).clamp(0.15, 1.0);
        sum += signal * amp;
        norm += amp;
        freq *= lacunarity;
        amp *= gain;
    }
    if norm > 1e-6 {
        (sum / norm).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Single-octave 2D Worley/Voronoi crag profile in `[0.0, 1.0]`.
fn voronoi_cell_2d(x: f32, z: f32, seed: u32) -> f32 {
    let cx = x.floor() as i32;
    let cz = z.floor() as i32;
    let mut f1 = f32::INFINITY;
    let mut f2 = f32::INFINITY;

    for dz in -1..=1 {
        for dx in -1..=1 {
            let nx = cx.wrapping_add(dx);
            let nz = cz.wrapping_add(dz);
            let h1 = hash2_u32(nx, nz, seed);
            let h2 = hash2_u32(nx, nz, seed.wrapping_add(0x51f1_5e7d));
            let px = nx as f32 + 0.1 + 0.8 * u32_to_unit_f32(h1);
            let pz = nz as f32 + 0.1 + 0.8 * u32_to_unit_f32(h2);
            let d = ((px - x) * (px - x) + (pz - z) * (pz - z)).sqrt();
            if d < f1 {
                f2 = f1;
                f1 = d;
            } else if d < f2 {
                f2 = d;
            }
        }
    }

    let peak = (1.0 - f1.clamp(0.0, 1.0)).powf(1.4);
    let edge = (f2 - f1).clamp(0.0, 1.0);
    (0.65 * peak + 0.35 * edge).clamp(0.0, 1.0)
}

/// Multi-octave Voronoi rocky crags in `[0.0, 1.0]`.
pub fn voronoi_crags_2d(
    x: f32,
    z: f32,
    wavelength: f32,
    octaves: u8,
    lacunarity: f32,
    gain: f32,
    seed: u32,
) -> f32 {
    let octs = octaves.clamp(1, 4);
    let mut freq = 1.0 / wavelength.max(1e-4);
    let mut amp = 1.0f32;
    let mut sum = 0.0f32;
    let mut norm = 0.0f32;
    for oct in 0..octs {
        let oct_seed = seed.wrapping_add((oct as u32).wrapping_mul(3079));
        sum += amp * voronoi_cell_2d(x * freq, z * freq, oct_seed);
        norm += amp;
        freq *= lacunarity;
        amp *= gain;
    }
    if norm > 1e-6 {
        (sum / norm).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn apply_terrace(unit_val: f32, steps: u8, tread_start: f32, tread_end: f32) -> f32 {
    let s = steps as f32;
    let scaled = unit_val * s;
    let k = scaled.floor();
    let frac = scaled - k;
    (k + smoothstep(tread_start, tread_end, frac)) / s
}

fn sample_inline_heightmap(hm: &InlineHeightmap, bounds: TerrainBounds, x: f32, z: f32) -> f32 {
    let cols = hm.columns as usize;
    let rows = hm.rows as usize;
    if cols < 2 || rows < 2 || hm.values.len() < cols * rows {
        return hm.low;
    }
    let u = ((x - bounds.min[0]) / bounds.width().max(1e-6)).clamp(0.0, 1.0);
    let v = ((z - bounds.min[1]) / bounds.depth().max(1e-6)).clamp(0.0, 1.0);
    let fx = u * (cols - 1) as f32;
    let fz = v * (rows - 1) as f32;
    let x0 = (fx.floor() as usize).min(cols - 1);
    let z0 = (fz.floor() as usize).min(rows - 1);
    let x1 = (x0 + 1).min(cols - 1);
    let z1 = (z0 + 1).min(rows - 1);
    let tx = (fx - x0 as f32).clamp(0.0, 1.0);
    let tz = (fz - z0 as f32).clamp(0.0, 1.0);

    let norm_h = bilerp(
        hm.values[z0 * cols + x0],
        hm.values[z0 * cols + x1],
        hm.values[z1 * cols + x0],
        hm.values[z1 * cols + x1],
        tx,
        tz,
    );
    hm.low + norm_h * (hm.high - hm.low)
}

fn eval_landform_sample(
    lf: &LandformModifier,
    wx: f32,
    wz: f32,
    seed: u32,
    bounds: TerrainBounds,
    frame_center: [f32; 2],
    frame_half: [f32; 2],
) -> f32 {
    let octs = lf.octaves.max(1);
    match lf.primitive {
        LandformPrimitive::Flat => lf.offset_y,
        LandformPrimitive::Heightmap => {
            let base = lf
                .heightmap
                .as_ref()
                .map_or(0.0, |hm| sample_inline_heightmap(hm, bounds, wx, wz));
            base + lf.offset_y
        }
        LandformPrimitive::Fbm => {
            let mut n = fbm_2d(wx, wz, lf.wavelength, octs, lf.lacunarity, lf.gain, seed);
            if lf.terrace_steps > 0 {
                let u = apply_terrace(0.5 + 0.5 * n, lf.terrace_steps, 0.65, 0.92);
                n = u * 2.0 - 1.0;
            }
            n * lf.amplitude + lf.offset_y
        }
        LandformPrimitive::Ridged => {
            let mut n = ridged_2d(wx, wz, lf.wavelength, octs, lf.lacunarity, lf.gain, seed);
            if lf.terrace_steps > 0 {
                n = apply_terrace(n, lf.terrace_steps, 0.65, 0.92);
            }
            n * lf.amplitude + lf.offset_y
        }
        LandformPrimitive::VoronoiCrags => {
            let mut n = voronoi_crags_2d(wx, wz, lf.wavelength, octs, lf.lacunarity, lf.gain, seed);
            if lf.terrace_steps > 0 {
                n = apply_terrace(n, lf.terrace_steps, 0.65, 0.92);
            }
            n * lf.amplitude + lf.offset_y
        }
        LandformPrimitive::Mesa => {
            let base =
                0.5 + 0.5 * fbm_2d(wx, wz, lf.wavelength, octs, lf.lacunarity, lf.gain, seed);
            let steps = lf.terrace_steps.max(3);
            let plateau = apply_terrace(base, steps, 0.38, 0.62);
            let micro = 0.035
                * value_noise_2d(
                    wx / (lf.wavelength * 0.25).max(1.0),
                    wz / (lf.wavelength * 0.25).max(1.0),
                    seed.wrapping_add(409),
                );
            (plateau + micro) * lf.amplitude + lf.offset_y
        }
        LandformPrimitive::Island => {
            let nx = (wx - frame_center[0]) / frame_half[0];
            let nz = (wz - frame_center[1]) / frame_half[1];
            let r = (nx * nx + nz * nz).sqrt();
            let coast_warp = 0.14
                * fbm_2d(
                    wx,
                    wz,
                    lf.wavelength * 1.25,
                    octs.min(4),
                    lf.lacunarity,
                    lf.gain,
                    seed.wrapping_add(701),
                );
            let env = 1.0 - smoothstep(0.22, 0.96, r + coast_warp);
            let fbm = 0.5 + 0.5 * fbm_2d(wx, wz, lf.wavelength, octs, lf.lacunarity, lf.gain, seed);
            let ridge = ridged_2d(
                wx,
                wz,
                lf.wavelength * 0.75,
                octs.min(5),
                lf.lacunarity,
                lf.gain,
                seed.wrapping_add(919),
            );
            let mut relief = 0.35 + 0.45 * fbm + 0.20 * ridge;
            if lf.terrace_steps > 0 {
                relief = apply_terrace(relief, lf.terrace_steps, 0.65, 0.92);
            }
            let shaped = env * relief - (1.0 - env) * 0.12;
            shaped * lf.amplitude + lf.offset_y
        }
        LandformPrimitive::Valley => {
            let span_x = 2.0 * frame_half[0];
            let wl = lf.wavelength.max(1.0);
            let meander = ((wz - frame_center[1]) / wl * PI).sin() * 0.14 * span_x
                + 0.08
                    * span_x
                    * value_noise_2d(0.0, wz / wl, seed.wrapping_add(313));
            let dist = ((wx - (frame_center[0] + meander)).abs() / (0.85 * frame_half[0]))
                .clamp(0.0, 1.0);
            let wall = smoothstep(0.08, 0.95, dist).powf(1.35);
            let detail =
                0.5 + 0.5 * fbm_2d(wx, wz, lf.wavelength, octs, lf.lacunarity, lf.gain, seed);
            let mut shaped = wall * (0.55 + 0.45 * detail) + (1.0 - wall) * 0.08 * detail;
            if lf.terrace_steps > 0 {
                shaped = apply_terrace(shaped, lf.terrace_steps, 0.65, 0.92);
            }
            shaped * lf.amplitude + lf.offset_y
        }
        LandformPrimitive::Dune => {
            let angle = u32_to_unit_f32(mix32(seed.wrapping_add(557))) * TAU;
            let (sin_a, cos_a) = angle.sin_cos();
            let wl = lf.wavelength.max(1.0);
            let u = (wx * cos_a + wz * sin_a) / wl;
            let v = (-wx * sin_a + wz * cos_a) / (wl * 2.5);
            let warp = 0.42
                * fbm_2d(
                    wx,
                    wz,
                    wl * 2.0,
                    octs.min(4),
                    lf.lacunarity,
                    lf.gain,
                    seed.wrapping_add(617),
                );
            let phase = (u + warp).rem_euclid(1.0);
            let skew = 0.65;
            let wave = if phase < skew {
                smoothstep(0.0, skew, phase)
            } else {
                1.0 - smoothstep(skew, 1.0, phase)
            };
            let barchan =
                0.72 + 0.28 * (0.5 + 0.5 * value_noise_2d(u * 0.4, v, seed.wrapping_add(733)));
            let mut shaped = wave * barchan;
            if lf.terrace_steps > 0 {
                shaped = apply_terrace(shaped, lf.terrace_steps, 0.65, 0.92);
            }
            shaped * lf.amplitude + lf.offset_y
        }
        LandformPrimitive::Terrace => {
            let base =
                0.5 + 0.5 * fbm_2d(wx, wz, lf.wavelength, octs, lf.lacunarity, lf.gain, seed);
            let steps = lf.terrace_steps.max(5);
            let terraced = apply_terrace(base, steps, 0.70, 0.95);
            terraced * lf.amplitude + lf.offset_y
        }
    }
}

#[inline]
fn point_segment_dist_sq(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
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
    dx * dx + dz * dz
}

fn distance_to_polyline_2d(p: [f32; 2], points: &[[f32; 2]]) -> f32 {
    if points.is_empty() {
        return f32::INFINITY;
    }
    if points.len() == 1 {
        let dx = p[0] - points[0][0];
        let dz = p[1] - points[0][1];
        return (dx * dx + dz * dz).sqrt();
    }
    let mut min_sq = f32::INFINITY;
    for seg in points.windows(2) {
        let d_sq = point_segment_dist_sq(p, seg[0], seg[1]);
        if d_sq < min_sq {
            min_sq = d_sq;
        }
    }
    min_sq.sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{ResolutionPreset, ResolutionSpec};
    use serde_json::json;

    fn base_spec(modifiers: serde_json::Value) -> TerrainSpec {
        serde_json::from_value(json!({
            "id": "field_test",
            "seed": 17,
            "bounds": { "min": [-64, -64], "max": [64, 64], "minY": -32, "maxY": 160 },
            "partitionSize": 64,
            "resolution": "draft",
            "regions": [
                {
                    "id": "circle_zone",
                    "shape": { "type": "circle", "center": [0, 0], "radius": 20 },
                    "falloff": 10
                },
                {
                    "id": "rect_zone",
                    "shape": { "type": "rect", "min": [-24, -12], "max": [24, 12] },
                    "falloff": 8
                },
                {
                    "id": "poly_zone",
                    "shape": { "type": "polygon", "points": [[-20, -20], [20, -20], [0, 25]] },
                    "falloff": 6
                }
            ],
            "modifiers": modifiers
        }))
        .expect("spec parses")
    }

    #[test]
    fn all_ten_landform_primitives_evaluate_deterministically_with_valid_derivatives() {
        let primitives = [
            ("fbm", json!({ "kind": "landform", "primitive": "fbm", "amplitude": 24, "wavelength": 48 })),
            ("ridged", json!({ "kind": "landform", "primitive": "ridged", "amplitude": 32, "wavelength": 48 })),
            ("voronoiCrags", json!({ "kind": "landform", "primitive": "voronoiCrags", "amplitude": 28, "wavelength": 32 })),
            ("mesa", json!({ "kind": "landform", "primitive": "mesa", "amplitude": 36, "wavelength": 64, "terraceSteps": 4 })),
            ("island", json!({ "kind": "landform", "primitive": "island", "amplitude": 50, "wavelength": 60 })),
            ("valley", json!({ "kind": "landform", "primitive": "valley", "amplitude": 40, "wavelength": 64 })),
            ("dune", json!({ "kind": "landform", "primitive": "dune", "amplitude": 18, "wavelength": 30 })),
            ("terrace", json!({ "kind": "landform", "primitive": "terrace", "amplitude": 30, "wavelength": 64, "terraceSteps": 6 })),
            ("flat", json!({ "kind": "landform", "primitive": "flat", "offsetY": 12.5 })),
            (
                "heightmap",
                json!({
                    "kind": "landform",
                    "primitive": "heightmap",
                    "heightmap": {
                        "columns": 3,
                        "rows": 3,
                        "low": 0.0,
                        "high": 40.0,
                        "values": [
                            0.0, 0.25, 0.5,
                            0.25, 1.0, 0.5,
                            0.5, 0.5, 0.25
                        ]
                    }
                }),
            ),
        ];

        for (label, mod_json) in primitives {
            let spec = base_spec(json!([mod_json]));
            let field_a = TerrainField::evaluate_base(&spec).expect(label);
            let field_b = TerrainField::evaluate_base(&spec).expect(label);
            assert_eq!(field_a.heights, field_b.heights, "{label} not deterministic");
            assert_eq!(field_a.normals, field_b.normals, "{label} normals differ");
            assert_eq!(field_a.weights, field_b.weights, "{label} weights differ");

            let mut min_h = f32::INFINITY;
            let mut max_h = f32::NEG_INFINITY;
            for i in 0..field_a.len() {
                let h = field_a.heights[i];
                assert!(h.is_finite() && h >= spec.bounds.min_y && h <= spec.bounds.max_y, "{label} height out of bounds: {h}");
                min_h = min_h.min(h);
                max_h = max_h.max(h);
                let n = Vec3::from_array(field_a.normals[i]);
                assert!((n.length() - 1.0).abs() < 1e-4 && n.y > 0.0, "{label} bad normal {n}");
                assert!(field_a.slope_deg[i].is_finite() && (0.0..=90.0).contains(&field_a.slope_deg[i]));
                assert!(field_a.curvature[i].is_finite());
            }

            if label == "flat" {
                assert!((min_h - 12.5).abs() < 1e-5 && (max_h - 12.5).abs() < 1e-5);
                assert!(field_a.curvature.iter().all(|c| c.abs() < 1e-5));
            } else {
                assert!(max_h - min_h > 1.0, "{label} produced flat relief ({min_h}..{max_h})");
            }
        }

        // Verify Island is higher at center than at corners.
        let island = TerrainField::evaluate_base(&base_spec(json!([
            { "kind": "landform", "primitive": "island", "amplitude": 60, "wavelength": 64 }
        ])))
        .unwrap();
        assert!(
            island.sample_height(0.0, 0.0) > island.sample_height(-62.0, -62.0) + 10.0,
            "island center should rise above perimeter"
        );

        // Verify Valley is lower along centerline than on flanks.
        let valley = TerrainField::evaluate_base(&base_spec(json!([
            { "kind": "landform", "primitive": "valley", "amplitude": 50, "wavelength": 64 }
        ])))
        .unwrap();
        let center_h = valley.sample_height(0.0, 0.0);
        let flank_h = 0.5 * (valley.sample_height(-60.0, 0.0) + valley.sample_height(60.0, 0.0));
        assert!(
            flank_h > center_h + 10.0,
            "valley flanks ({flank_h}) should rise above floor ({center_h})"
        );

        // Verify Heightmap bilinear center value matches `high = 40.0`.
        let hm = TerrainField::evaluate_base(&base_spec(json!([
            {
                "kind": "landform",
                "primitive": "heightmap",
                "heightmap": {
                    "columns": 3,
                    "rows": 3,
                    "low": 0.0,
                    "high": 40.0,
                    "values": [0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0]
                }
            }
        ])))
        .unwrap();
        assert!((hm.sample_height(0.0, 0.0) - 40.0).abs() < 1e-4);
        assert!(hm.sample_curvature(0.0, 0.0) > 0.0, "peak must have positive convex curvature");
    }

    #[test]
    fn region_masks_handle_circle_rect_and_polygon_with_smooth_falloff() {
        let circle = SemanticRegion {
            id: "c".into(),
            shape: RegionShape::Circle { center: [10.0, -5.0], radius: 10.0 },
            falloff: 10.0,
            elevation_hint: None,
            tags: vec![],
        };
        assert_eq!(region_mask(&circle, 10.0, -5.0), 1.0);
        assert_eq!(region_mask(&circle, 20.0, -5.0), 1.0);
        assert!((region_mask(&circle, 25.0, -5.0) - 0.5).abs() < 1e-5);
        assert_eq!(region_mask(&circle, 30.0, -5.0), 0.0);
        assert_eq!(region_mask(&circle, 50.0, -5.0), 0.0);

        let rect = SemanticRegion {
            id: "r".into(),
            shape: RegionShape::Rect { min: [-10.0, -10.0], max: [10.0, 10.0] },
            falloff: 4.0,
            elevation_hint: None,
            tags: vec![],
        };
        assert_eq!(region_mask(&rect, 0.0, 0.0), 1.0);
        assert_eq!(region_mask(&rect, 10.0, 0.0), 1.0);
        assert!((region_mask(&rect, 12.0, 0.0) - 0.5).abs() < 1e-5);
        assert_eq!(region_mask(&rect, 14.0, 0.0), 0.0);

        let poly = SemanticRegion {
            id: "p".into(),
            shape: RegionShape::Polygon {
                points: vec![[-10.0, -10.0], [10.0, -10.0], [0.0, 10.0]],
            },
            falloff: 5.0,
            elevation_hint: None,
            tags: vec![],
        };
        assert_eq!(region_mask(&poly, 0.0, 0.0), 1.0);
        assert!((region_mask(&poly, 0.0, -12.5) - 0.5).abs() < 1e-5);
        assert_eq!(region_mask(&poly, 0.0, -16.0), 0.0);
    }

    #[test]
    fn blend_modes_region_masking_weights_and_paint_work_in_order() {
        let spec = base_spec(json!([
            { "kind": "landform", "primitive": "flat", "blend": "replace", "offsetY": 10.0 },
            { "kind": "landform", "primitive": "flat", "blend": "add", "offsetY": 20.0, "region": "circle_zone" },
            { "kind": "landform", "primitive": "flat", "blend": "max", "offsetY": 15.0, "region": "rect_zone" },
            { "kind": "landform", "primitive": "flat", "blend": "min", "offsetY": 25.0, "region": "poly_zone" },
            { "kind": "landform", "primitive": "flat", "blend": "multiply", "offsetY": 2.0, "region": "circle_zone" },
            {
                "kind": "weights",
                "rules": [
                    { "material": "rock", "minElevation": 35.0, "sharpness": 0.9 },
                    { "material": "scree", "minTalus": 0.4 }
                ]
            },
            {
                "kind": "paint",
                "material": "soil",
                "points": [[-48.0, -48.0], [-40.0, -48.0]],
                "radius": 8.0,
                "core": 0.5,
                "weight": 1.0,
                "mode": "set"
            }
        ]));

        let mut field = TerrainField::evaluate_base(&spec).unwrap();
        // Inside circle_zone & poly_zone at (0,0): 10 + 20 = 30 -> min(30,25) = 25 -> *2 = 50.
        assert!((field.sample_height(0.0, 0.0) - 50.0).abs() < 1e-3);
        // Far outside all regions at (-50, -50): untouched at 10.0.
        assert!((field.sample_height(-50.0, -50.0) - 10.0).abs() < 1e-3);

        // At (0,0) elevation is 50 > 35, so `rock` (index 1) dominates.
        let mut w = vec![0.0; spec.materials.len()];
        field.sample_weights(0.0, 0.0, &mut w);
        assert!(w[1] > 0.9, "expected rock at high elevation, got {w:?}");
        // `scree` rule requires talus >= 0.4, which is 0.0 before erosion.
        assert!(w[2] < 1e-4, "scree should be 0 when talus is 0, got {w:?}");

        // Painted stroke at (-44, -48) sets `soil` (index 3).
        field.sample_weights(-44.0, -48.0, &mut w);
        assert!(w[3] > 0.9, "expected painted soil, got {w:?}");
        assert!((w.iter().sum::<f32>() - 1.0).abs() < 1e-5);

        // Inject synthetic talus mask and re-run weights to confirm physical mask rules trigger.
        let center_idx = field.index(field.cols / 2, field.rows / 2);
        field.talus[center_idx] = 0.9;
        field.evaluate_weights(&spec);
        let masks = field.sample_masks(0.0, 0.0);
        assert!(masks.talus > 0.8);
        field.sample_weights(0.0, 0.0, &mut w);
        assert!(w[2] > 0.8, "expected scree once talus is high, got {w:?}");
    }

    #[test]
    fn huge_world_clamps_grid_samples_without_oom() {
        // 65 km x 65 km world at Final resolution clamps cleanly to 8193 x 8193 (8 m step).
        let world_65km = TerrainSpec {
            id: "giant_65km".into(),
            seed: 1,
            bounds: TerrainBounds {
                min: [-32_768.0, -32_768.0],
                max: [32_768.0, 32_768.0],
                min_y: -128.0,
                max_y: 512.0,
            },
            partition_size: 2048.0,
            resolution: ResolutionSpec::Preset(ResolutionPreset::Final),
            materials: serde_json::from_value(json!([
                { "id": "ground", "color": "#5d7446" }
            ]))
            .unwrap(),
            regions: vec![],
            modifiers: vec![],
            tags: vec!["terrain".into()],
            collision: true,
        };
        let (cols, rows, step_x, step_z) = TerrainField::planned_dimensions(&world_65km).unwrap();
        assert_eq!(cols, MAX_FIELD_AXIS_SAMPLES);
        assert_eq!(rows, MAX_FIELD_AXIS_SAMPLES);
        assert!((step_x - 8.0).abs() < 1e-5);
        assert!((step_z - 8.0).abs() < 1e-5);

        // Actually allocate a full 8193-sample X axis without OOM.
        let strip_spec = TerrainSpec {
            id: "giant_strip".into(),
            bounds: TerrainBounds {
                min: [-8192.0, -8.0],
                max: [8192.0, 8.0],
                min_y: -128.0,
                max_y: 512.0,
            },
            partition_size: 512.0,
            ..world_65km
        };
        let field = TerrainField::allocate(&strip_spec).unwrap();
        assert_eq!(field.cols, MAX_FIELD_AXIS_SAMPLES);
        assert_eq!(field.rows, 33);
        assert!((field.step_x - 2.0).abs() < 1e-5);
    }

    #[test]
    fn field_axis_above_2049_and_4096_heightmap_preserve_full_resolution() {
        // 4097-column inline heightmap with sharp 1-sample spires proves no downsampling
        // past the legacy 2049 field cap and 4096 heightmap import cap.
        let hm_cols: u32 = 4097;
        let hm_rows: u32 = 5;
        let mut values = vec![0.0f32; (hm_cols * hm_rows) as usize];
        for r in 0..hm_rows as usize {
            values[r * hm_cols as usize + 2048] = 1.0;
            values[r * hm_cols as usize + 3500] = 0.75;
            values[r * hm_cols as usize + 4096] = 0.5;
        }
        let spec = TerrainSpec {
            id: "hi_res_hm".into(),
            seed: 5,
            bounds: TerrainBounds {
                min: [0.0, 0.0],
                max: [4096.0, 4.0],
                min_y: -16.0,
                max_y: 256.0,
            },
            partition_size: 512.0,
            resolution: ResolutionSpec::Custom {
                min_edge: 1.0,
                max_edge: 8.0,
                grid_step: 1.0,
                voxel_size: 1.0,
            },
            materials: serde_json::from_value(json!([
                { "id": "ground", "color": "#5d7446" }
            ]))
            .unwrap(),
            regions: vec![],
            modifiers: vec![TerrainModifier::Landform(LandformModifier {
                id: Some("imported".into()),
                primitive: LandformPrimitive::Heightmap,
                blend: BlendMode::Replace,
                seed_offset: 0,
                amplitude: 1.0,
                wavelength: 64.0,
                octaves: 1,
                lacunarity: 2.0,
                gain: 0.5,
                offset_y: 0.0,
                terrace_steps: 0,
                region: None,
                heightmap: Some(InlineHeightmap {
                    columns: hm_cols,
                    rows: hm_rows,
                    low: 0.0,
                    high: 100.0,
                    values,
                }),
            })],
            tags: vec!["terrain".into()],
            collision: false,
        };
        let field = TerrainField::evaluate_base(&spec).expect("4097-sample heightmap evaluates");
        assert_eq!(field.cols, 4097);
        assert_eq!(field.rows, 5);
        assert!((field.step_x - 1.0).abs() < 1e-5);
        // Exact 1-sample peaks preserved with zero downsampling.
        assert!((field.sample_height(2048.0, 2.0) - 100.0).abs() < 1e-4);
        assert!((field.sample_height(2047.0, 2.0) - 0.0).abs() < 1e-4);
        assert!((field.sample_height(3500.0, 2.0) - 75.0).abs() < 1e-4);
        assert!((field.sample_height(4096.0, 2.0) - 50.0).abs() < 1e-4);

        // Also verify 8192-wide heightmap passes schema validation and evaluates 1:1.
        let hm8k_cols: u32 = 8192;
        let hm8k_rows: u32 = 2;
        let mut vals8k = vec![0.0f32; (hm8k_cols * hm8k_rows) as usize];
        vals8k[6000] = 1.0;
        vals8k[hm8k_cols as usize + 6000] = 1.0;
        let spec8k = TerrainSpec {
            id: "hm_8k".into(),
            bounds: TerrainBounds {
                min: [0.0, 0.0],
                max: [8191.0, 1.0],
                min_y: -16.0,
                max_y: 256.0,
            },
            modifiers: vec![TerrainModifier::Landform(LandformModifier {
                id: Some("imported_8k".into()),
                primitive: LandformPrimitive::Heightmap,
                blend: BlendMode::Replace,
                seed_offset: 0,
                amplitude: 1.0,
                wavelength: 64.0,
                octaves: 1,
                lacunarity: 2.0,
                gain: 0.5,
                offset_y: 0.0,
                terrace_steps: 0,
                region: None,
                heightmap: Some(InlineHeightmap {
                    columns: hm8k_cols,
                    rows: hm8k_rows,
                    low: 0.0,
                    high: 80.0,
                    values: vals8k,
                }),
            })],
            ..spec
        };
        let field8k = TerrainField::evaluate_base(&spec8k).expect("8192-wide heightmap evaluates");
        assert_eq!(field8k.cols, 8192);
        assert!((field8k.sample_height(6000.0, 0.5) - 80.0).abs() < 1e-4);
    }
}
