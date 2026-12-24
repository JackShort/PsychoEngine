//! Deterministic CPU reference implementation of GeoGen-class Shallow-Water
//! Virtual-Pipe Hydraulic Erosion (Mei, Decaudin & Hu 2007) + Thermal/Talus
//! Erosion & Rock Crumble.
//!
//! All formulas, constants, damping factors, bedrock/strata resistance, and
//! hash-driven rock crumble mirror `shaders.wgsl` so CPU and GPU workers
//! stay tightly aligned.

use crate::erosion::masks::{derive_physical_masks, normalize_mask_percentile};
use crate::field::{TerrainField, region_mask};
use crate::schema::{ErosionModifier, TerrainSpec};

const GRAVITY: f32 = 9.81;
const PIPE_HEIGHT: f32 = 0.5;
const PIPE_DAMPING: f32 = 0.96;
const VEL_WATER_REG: f32 = 0.015;
const WATER_CAPACITY_HALF: f32 = 0.05;
const MIN_SIN_ALPHA: f32 = 0.02;
const BEDROCK_HARDNESS_MULT: f32 = 0.25;
const STRATA_FREQ: f32 = 0.45;
const EDGE_DRAIN_RATE: f32 = 0.5;
const CRUMBLE_RELIEF: f32 = 0.35;

/// 8-neighbor offsets `(dx, dz)`: 4 cardinal followed by 4 diagonal.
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

/// Summary statistics returned by hydraulic + thermal erosion passes.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ErosionStats {
    pub backend: &'static str,
    pub iterations: u32,
    pub total_eroded: f64,
    pub total_deposited: f64,
    pub total_talus_moved: f64,
    pub max_wear: f32,
    pub max_sediment: f32,
    pub max_talus: f32,
}

/// GPU-matching uniform block layout (`96` bytes, 16-byte aligned) mirroring
/// `ErosionUniforms` in `shaders.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ErosionUniforms {
    pub cols: u32,
    pub rows: u32,
    pub iteration: u32,
    pub seed: u32,
    pub step_x: f32,
    pub step_z: f32,
    pub dt: f32,
    pub gravity: f32,
    pub pipe_height: f32,
    pub min_y: f32,
    pub max_y: f32,
    pub rain_rate: f32,
    pub evaporation: f32,
    pub sediment_capacity: f32,
    pub erosion_rate: f32,
    pub deposition_rate: f32,
    pub strata_strength: f32,
    pub talus_max_slope: f32,
    pub thermal_rate: f32,
    pub thermal_crumble: f32,
    pub crumble_threshold_slope: f32,
    pub flags: u32,
    pub _pad0: u32,
    pub _pad1: u32,
}

impl ErosionUniforms {
    /// Bit flag in [`Self::flags`] indicating hydraulic erosion is enabled.
    pub const FLAG_HYDRAULIC: u32 = 1 << 0;
    /// Bit flag in [`Self::flags`] indicating thermal/talus erosion is enabled.
    pub const FLAG_THERMAL: u32 = 1 << 1;

    /// Pack uniform parameters for a given field, terrain spec, modifier, and iteration.
    pub fn from_spec(
        field: &TerrainField,
        spec: &TerrainSpec,
        modifier: &ErosionModifier,
        iteration: u32,
    ) -> Self {
        let dt = compute_stable_dt(field.step_x, field.step_z);
        let talus_max_slope = modifier.thermal.talus_angle_deg.to_radians().tan();
        let crumble_threshold_slope = (modifier.thermal.talus_angle_deg * 0.85).to_radians().tan();
        let mut flags = 0u32;
        if modifier.hydraulic.enabled {
            flags |= Self::FLAG_HYDRAULIC;
        }
        if modifier.thermal.enabled {
            flags |= Self::FLAG_THERMAL;
        }
        Self {
            cols: field.cols as u32,
            rows: field.rows as u32,
            iteration,
            seed: spec.seed,
            step_x: field.step_x.max(1e-3),
            step_z: field.step_z.max(1e-3),
            dt,
            gravity: GRAVITY,
            pipe_height: PIPE_HEIGHT,
            min_y: field.bounds.min_y,
            max_y: field.bounds.max_y,
            rain_rate: modifier.hydraulic.rain_rate,
            evaporation: modifier.hydraulic.evaporation,
            sediment_capacity: modifier.hydraulic.sediment_capacity,
            erosion_rate: modifier.hydraulic.erosion_rate,
            deposition_rate: modifier.hydraulic.deposition_rate,
            strata_strength: modifier.hydraulic.strata_strength,
            talus_max_slope,
            thermal_rate: modifier.thermal.rate,
            thermal_crumble: modifier.thermal.crumble,
            crumble_threshold_slope,
            flags,
            _pad0: 0,
            _pad1: 0,
        }
    }

    /// Encode this uniform block as little-endian WGSL std140 bytes (96 bytes)
    /// without requiring `unsafe` or `bytemuck`.
    pub fn to_bytes(&self) -> [u8; 96] {
        let words: [u32; 24] = [
            self.cols,
            self.rows,
            self.iteration,
            self.seed,
            self.step_x.to_bits(),
            self.step_z.to_bits(),
            self.dt.to_bits(),
            self.gravity.to_bits(),
            self.pipe_height.to_bits(),
            self.min_y.to_bits(),
            self.max_y.to_bits(),
            self.rain_rate.to_bits(),
            self.evaporation.to_bits(),
            self.sediment_capacity.to_bits(),
            self.erosion_rate.to_bits(),
            self.deposition_rate.to_bits(),
            self.strata_strength.to_bits(),
            self.talus_max_slope.to_bits(),
            self.thermal_rate.to_bits(),
            self.thermal_crumble.to_bits(),
            self.crumble_threshold_slope.to_bits(),
            self.flags,
            self._pad0,
            self._pad1,
        ];
        let mut out = [0u8; 96];
        for (idx, word) in words.iter().enumerate() {
            let off = idx * 4;
            out[off..off + 4].copy_from_slice(&word.to_le_bytes());
        }
        out
    }
}

/// Compute a CFL-stable shallow-water virtual-pipe timestep `dt` for grid spacing
/// `(step_x, step_z)`.
///
/// With shallow-water gravity wave speed `c = sqrt(g * pipe_height) ≈ 2.215 m/s`,
/// scaling `dt = 0.05 * min(step_x, step_z)` (clamped to `[0.01, 0.125]`) maintains
/// a CFL number `<= 0.12 << 0.5` across all supported grid resolutions (`0.125..=16 m`).
#[inline]
pub fn compute_stable_dt(step_x: f32, step_z: f32) -> f32 {
    let min_step = step_x.min(step_z).max(0.125);
    (0.05 * min_step).clamp(0.01, 0.125)
}

/// Evaluate an [`ErosionModifier`] deterministically on CPU, updating `field.heights`,
/// blending physical wear/sediment/talus accumulators, recomputing surface derivatives,
/// and deriving flow/wetness/sky-occlusion masks.
pub fn apply_erosion_cpu(
    field: &mut TerrainField,
    spec: &TerrainSpec,
    modifier: &ErosionModifier,
) -> ErosionStats {
    let cols = field.cols;
    let rows = field.rows;
    let len = field.len();
    if len == 0 || cols < 2 || rows < 2 {
        return ErosionStats {
            backend: "cpu",
            iterations: 0,
            total_eroded: 0.0,
            total_deposited: 0.0,
            total_talus_moved: 0.0,
            max_wear: 0.0,
            max_sediment: 0.0,
            max_talus: 0.0,
        };
    }

    let step_x = field.step_x.max(1e-3);
    let step_z = field.step_z.max(1e-3);
    let min_step = step_x.min(step_z);
    let cell_area = step_x * step_z;
    let dt = compute_stable_dt(step_x, step_z);
    let min_y = field.bounds.min_y;
    let max_y = field.bounds.max_y;

    // Evaluate optional region mask once across the authoring grid.
    let mask = evaluate_region_mask(field, spec, modifier.region.as_deref());

    let hyd = modifier.hydraulic;
    let thm = modifier.thermal;

    // Shallow-water virtual-pipe state arrays.
    let mut water = vec![0.0_f32; len];
    let mut sediment = vec![0.0_f32; len];
    let mut sediment_next = vec![0.0_f32; len];
    let mut flux_l = vec![0.0_f32; len];
    let mut flux_r = vec![0.0_f32; len];
    let mut flux_t = vec![0.0_f32; len];
    let mut flux_b = vec![0.0_f32; len];
    let mut vel_x = vec![0.0_f32; len];
    let mut vel_z = vec![0.0_f32; len];
    let mut delta_h = vec![0.0_f32; len];

    let bedrock: Vec<f32> = field
        .heights
        .iter()
        .map(|&h| h - hyd.bedrock_depth)
        .collect();

    let mut wear_acc = vec![0.0_f32; len];
    let mut sediment_acc = vec![0.0_f32; len];
    let mut talus_acc = vec![0.0_f32; len];
    let mut flux_acc = vec![0.0_f32; len];

    let pipe_x_coeff = dt * (PIPE_HEIGHT * step_z) * GRAVITY / step_x;
    let pipe_z_coeff = dt * (PIPE_HEIGHT * step_x) * GRAVITY / step_z;
    let max_vx = step_x / dt.max(1e-4);
    let max_vz = step_z / dt.max(1e-4);
    let max_step_dh = 0.5 * min_step;
    let evap_keep = (1.0 - hyd.evaporation * dt).clamp(0.0, 1.0);
    let edge_keep = (1.0 - EDGE_DRAIN_RATE * dt).clamp(0.0, 1.0);

    let talus_max_slope = thm.talus_angle_deg.to_radians().tan();
    let crumble_thresh_slope = (thm.talus_angle_deg * 0.85).to_radians().tan();
    let diag_dist = (step_x * step_x + step_z * step_z).sqrt();
    let nbr_dists: [f32; 8] = [
        step_x, step_x, step_z, step_z, diag_dist, diag_dist, diag_dist, diag_dist,
    ];

    let mut total_eroded = 0.0_f64;
    let mut total_deposited = 0.0_f64;
    let mut total_talus_moved = 0.0_f64;

    for iter in 0..modifier.iterations {
        // -------------------------------------------------------------------
        // Hydraulic pass (Mei, Decaudin & Hu 2007 virtual-pipe shallow water)
        // -------------------------------------------------------------------
        if hyd.enabled {
            let rain_dt = hyd.rain_rate * dt;

            // Step 1: Add rainfall.
            for i in 0..len {
                water[i] += rain_dt * mask[i];
            }

            // Step 2: Update 4 outflow virtual pipes and scale by K <= 1.0.
            for iz in 0..rows {
                let row_off = iz * cols;
                for ix in 0..cols {
                    let i = row_off + ix;
                    let w_self = water[i];
                    let head_self = field.heights[i] + w_self;

                    let f_l = if ix > 0 {
                        let l = i - 1;
                        let head_l = field.heights[l] + water[l];
                        (flux_l[i] * PIPE_DAMPING + pipe_x_coeff * (head_self - head_l)).max(0.0)
                    } else {
                        0.0
                    };
                    let f_r = if ix + 1 < cols {
                        let r = i + 1;
                        let head_r = field.heights[r] + water[r];
                        (flux_r[i] * PIPE_DAMPING + pipe_x_coeff * (head_self - head_r)).max(0.0)
                    } else {
                        0.0
                    };
                    let f_t = if iz > 0 {
                        let t = i - cols;
                        let head_t = field.heights[t] + water[t];
                        (flux_t[i] * PIPE_DAMPING + pipe_z_coeff * (head_self - head_t)).max(0.0)
                    } else {
                        0.0
                    };
                    let f_b = if iz + 1 < rows {
                        let b = i + cols;
                        let head_b = field.heights[b] + water[b];
                        (flux_b[i] * PIPE_DAMPING + pipe_z_coeff * (head_self - head_b)).max(0.0)
                    } else {
                        0.0
                    };

                    let sum_f = f_l + f_r + f_t + f_b;
                    let scale = if sum_f * dt > 1e-12 {
                        ((w_self * cell_area) / (sum_f * dt)).min(1.0)
                    } else {
                        1.0
                    };

                    flux_l[i] = f_l * scale;
                    flux_r[i] = f_r * scale;
                    flux_t[i] = f_t * scale;
                    flux_b[i] = f_b * scale;
                }
            }

            // Step 3: Update water depth from net inflow - outflow, compute 2D velocity,
            // and accumulate average flux.
            for iz in 0..rows {
                let row_off = iz * cols;
                for ix in 0..cols {
                    let i = row_off + ix;
                    let w_old = water[i];
                    let f_out = flux_l[i] + flux_r[i] + flux_t[i] + flux_b[i];

                    let in_l = if ix > 0 { flux_r[i - 1] } else { 0.0 };
                    let in_r = if ix + 1 < cols { flux_l[i + 1] } else { 0.0 };
                    let in_t = if iz > 0 { flux_b[i - cols] } else { 0.0 };
                    let in_b = if iz + 1 < rows { flux_t[i + cols] } else { 0.0 };
                    let f_in = in_l + in_r + in_t + in_b;

                    let w_new = (w_old + dt * (f_in - f_out) / cell_area).max(0.0);
                    water[i] = w_new;

                    let avg_w = 0.5 * (w_old + w_new);
                    let q_x = 0.5 * (in_l - flux_l[i] + flux_r[i] - in_r);
                    let q_z = 0.5 * (in_t - flux_t[i] + flux_b[i] - in_b);

                    vel_x[i] = (q_x / (step_z * (avg_w + VEL_WATER_REG))).clamp(-max_vx, max_vx);
                    vel_z[i] = (q_z / (step_x * (avg_w + VEL_WATER_REG))).clamp(-max_vz, max_vz);
                    flux_acc[i] += f_out * 0.25;
                }
            }

            // Step 4: Slope-capacity erosion & deposition (buffered into `delta_h`
            // so height gradients remain order-independent and match `shaders.wgsl`).
            delta_h.fill(0.0);
            for iz in 0..rows {
                let row_off = iz * cols;
                let z_prev = iz.saturating_sub(1);
                let z_next = (iz + 1).min(rows - 1);
                for ix in 0..cols {
                    let i = row_off + ix;
                    let m = mask[i];
                    if m <= 0.0 {
                        continue;
                    }
                    let h = field.heights[i];
                    let x_prev = ix.saturating_sub(1);
                    let x_next = (ix + 1).min(cols - 1);

                    let dh_dx = if ix == 0 {
                        (field.heights[row_off + x_next] - h) / step_x
                    } else if ix + 1 == cols {
                        (h - field.heights[row_off + x_prev]) / step_x
                    } else {
                        (field.heights[row_off + x_next] - field.heights[row_off + x_prev])
                            / (2.0 * step_x)
                    };

                    let dh_dz = if iz == 0 {
                        (field.heights[z_next * cols + ix] - h) / step_z
                    } else if iz + 1 == rows {
                        (h - field.heights[z_prev * cols + ix]) / step_z
                    } else {
                        (field.heights[z_next * cols + ix] - field.heights[z_prev * cols + ix])
                            / (2.0 * step_z)
                    };

                    let grad_sq = dh_dx * dh_dx + dh_dz * dh_dz;
                    let sin_alpha = (grad_sq / (1.0 + grad_sq)).sqrt().max(MIN_SIN_ALPHA);
                    let speed = (vel_x[i] * vel_x[i] + vel_z[i] * vel_z[i]).sqrt();
                    let water_factor = (water[i] / (water[i] + WATER_CAPACITY_HALF)).clamp(0.0, 1.0);
                    let capacity = hyd.sediment_capacity * sin_alpha * speed * water_factor;

                    let sed = sediment[i];
                    if capacity > sed {
                        let resistance = if hyd.strata_strength > 0.0 {
                            1.0 + hyd.strata_strength * (0.5 + 0.5 * (h * STRATA_FREQ).sin())
                        } else {
                            1.0
                        };
                        let hardness_mult = if h < bedrock[i] {
                            BEDROCK_HARDNESS_MULT
                        } else {
                            1.0
                        };
                        let raw_erode = (hyd.erosion_rate * hardness_mult / resistance)
                            * (capacity - sed)
                            * m
                            * dt;
                        let max_erode = (h - min_y).max(0.0).min(max_step_dh);
                        let erode = raw_erode.clamp(0.0, max_erode);

                        delta_h[i] = -erode;
                        sediment[i] = sed + erode;
                        wear_acc[i] += erode;
                        total_eroded += (erode as f64) * (cell_area as f64);
                    } else {
                        let raw_dep = hyd.deposition_rate * (sed - capacity) * m * dt;
                        let max_dep = sed.min((max_y - h).max(0.0)).min(max_step_dh);
                        let deposit = raw_dep.clamp(0.0, max_dep);

                        delta_h[i] = deposit;
                        sediment[i] = sed - deposit;
                        sediment_acc[i] += deposit;
                        total_deposited += (deposit as f64) * (cell_area as f64);
                    }
                }
            }

            // Step 5 & 6: Apply hydraulic delta_h, semi-Lagrangian bilinear sediment
            // advection, and evaporation + gentle open-edge border drain.
            for i in 0..len {
                field.heights[i] = (field.heights[i] + delta_h[i]).clamp(min_y, max_y);
            }

            let max_fx = (cols - 1) as f32;
            let max_fz = (rows - 1) as f32;
            for iz in 0..rows {
                let row_off = iz * cols;
                let is_z_border = iz == 0 || iz + 1 == rows;
                for ix in 0..cols {
                    let i = row_off + ix;
                    let sx = (ix as f32 - vel_x[i] * dt / step_x).clamp(0.0, max_fx);
                    let sz = (iz as f32 - vel_z[i] * dt / step_z).clamp(0.0, max_fz);

                    let x0 = (sx.floor() as usize).min(cols - 1);
                    let z0 = (sz.floor() as usize).min(rows - 1);
                    let x1 = (x0 + 1).min(cols - 1);
                    let z1 = (z0 + 1).min(rows - 1);
                    let tx = (sx - x0 as f32).clamp(0.0, 1.0);
                    let tz = (sz - z0 as f32).clamp(0.0, 1.0);

                    let s00 = sediment[z0 * cols + x0];
                    let s10 = sediment[z0 * cols + x1];
                    let s01 = sediment[z1 * cols + x0];
                    let s11 = sediment[z1 * cols + x1];
                    let sa = s00 + (s10 - s00) * tx;
                    let sb = s01 + (s11 - s01) * tx;
                    let mut adv = (sa + (sb - sa) * tz).max(0.0);

                    let mut w_after = water[i] * evap_keep;
                    if is_z_border || ix == 0 || ix + 1 == cols {
                        w_after *= edge_keep;
                        adv *= edge_keep;
                    }
                    water[i] = w_after;
                    sediment_next[i] = adv;
                }
            }
            std::mem::swap(&mut sediment, &mut sediment_next);
        }

        // -------------------------------------------------------------------
        // Thermal / Talus erosion & rock crumble (double-buffered, symmetric)
        // -------------------------------------------------------------------
        if thm.enabled && thm.rate > 0.0 {
            delta_h.fill(0.0);
            let cols_i = cols as isize;
            let rows_i = rows as isize;

            for iz in 0..rows {
                let iz_i = iz as isize;
                let row_off = iz * cols;
                for ix in 0..cols {
                    let i = row_off + ix;
                    let mask_i = mask[i];
                    if mask_i <= 0.0 {
                        continue;
                    }
                    let ix_i = ix as isize;
                    let h_i = field.heights[i];

                    // Deterministic micro-crumble destabilization on steep rocky faces.
                    let eff_slope = if thm.crumble > 0.0 {
                        let mut steepest = 0.0_f32;
                        for (k, &(dx, dz)) in NEIGHBORS_8.iter().enumerate() {
                            let nx = ix_i + dx;
                            let nz = iz_i + dz;
                            if nx >= 0 && nx < cols_i && nz >= 0 && nz < rows_i {
                                let n_idx = (nz as usize) * cols + (nx as usize);
                                let s = (h_i - field.heights[n_idx]) / nbr_dists[k];
                                if s > steepest {
                                    steepest = s;
                                }
                            }
                        }
                        if steepest > crumble_thresh_slope {
                            let rnd = hash_cell_iter(ix as u32, iz as u32, spec.seed, iter);
                            let destab = (thm.crumble * CRUMBLE_RELIEF * rnd).clamp(0.0, 0.5);
                            talus_max_slope * (1.0 - destab)
                        } else {
                            talus_max_slope
                        }
                    } else {
                        talus_max_slope
                    };

                    let mut excess = [0.0_f32; 8];
                    let mut nbr_idx = [0usize; 8];
                    let mut count = 0usize;
                    let mut sum_excess = 0.0_f32;
                    let mut max_excess = 0.0_f32;

                    for (k, &(dx, dz)) in NEIGHBORS_8.iter().enumerate() {
                        let nx = ix_i + dx;
                        let nz = iz_i + dz;
                        if nx >= 0 && nx < cols_i && nz >= 0 && nz < rows_i {
                            let n_idx = (nz as usize) * cols + (nx as usize);
                            let pair_mask = mask_i.min(mask[n_idx]);
                            if pair_mask > 0.0 {
                                let raw_ex = h_i - field.heights[n_idx] - eff_slope * nbr_dists[k];
                                if raw_ex > 0.0 {
                                    let ex = raw_ex * pair_mask;
                                    excess[count] = ex;
                                    nbr_idx[count] = n_idx;
                                    sum_excess += ex;
                                    if ex > max_excess {
                                        max_excess = ex;
                                    }
                                    count += 1;
                                }
                            }
                        }
                    }

                    if count > 0 && sum_excess > 1e-12 {
                        let total_out = thm.rate * 0.5 * max_excess;
                        delta_h[i] -= total_out;
                        let inv_sum = 1.0 / sum_excess;
                        for j in 0..count {
                            let transfer = total_out * (excess[j] * inv_sum);
                            let dst = nbr_idx[j];
                            delta_h[dst] += transfer;
                            talus_acc[dst] += transfer;
                        }
                        total_talus_moved += (total_out as f64) * (cell_area as f64);
                    }
                }
            }

            for i in 0..len {
                field.heights[i] = (field.heights[i] + delta_h[i]).clamp(min_y, max_y);
            }
        }
    }

    // Clamp final heights to declared vertical bounds.
    for h in &mut field.heights {
        *h = h.clamp(min_y, max_y);
    }

    // Normalize pass accumulators and screen-blend into existing field masks so
    // sequential erosion modifiers compose cleanly without saturating or erasing.
    normalize_mask_percentile(&mut wear_acc);
    normalize_mask_percentile(&mut sediment_acc);
    normalize_mask_percentile(&mut talus_acc);

    for i in 0..len {
        field.wear[i] = screen_blend(field.wear[i], wear_acc[i]);
        field.sediment[i] = screen_blend(field.sediment[i], sediment_acc[i]);
        field.talus[i] = screen_blend(field.talus[i], talus_acc[i]);
    }

    field.recompute_derivatives();
    let flux_opt = hyd.enabled.then_some(flux_acc.as_slice());
    derive_physical_masks(field, flux_opt);

    let max_wear = field.wear.iter().copied().fold(0.0_f32, f32::max);
    let max_sediment = field.sediment.iter().copied().fold(0.0_f32, f32::max);
    let max_talus = field.talus.iter().copied().fold(0.0_f32, f32::max);

    ErosionStats {
        backend: "cpu",
        iterations: modifier.iterations,
        total_eroded,
        total_deposited,
        total_talus_moved,
        max_wear,
        max_sediment,
        max_talus,
    }
}

fn evaluate_region_mask(
    field: &TerrainField,
    spec: &TerrainSpec,
    region_id: Option<&str>,
) -> Vec<f32> {
    let len = field.len();
    let Some(rid) = region_id else {
        return vec![1.0_f32; len];
    };
    let Some(region) = spec.region(rid) else {
        return vec![0.0_f32; len];
    };
    let mut mask = vec![0.0_f32; len];
    for iz in 0..field.rows {
        let row_off = iz * field.cols;
        for ix in 0..field.cols {
            let [wx, wz] = field.cell_world_xz(ix, iz);
            mask[row_off + ix] = region_mask(region, wx, wz);
        }
    }
    mask
}

#[inline]
fn screen_blend(base: f32, added: f32) -> f32 {
    let a = base.clamp(0.0, 1.0);
    let b = added.clamp(0.0, 1.0);
    (a + b - a * b).clamp(0.0, 1.0)
}

#[inline]
fn mix32(mut h: u32) -> u32 {
    h ^= h >> 16;
    h = h.wrapping_mul(0x7feb_352d);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846c_a68b);
    h ^= h >> 16;
    h
}

/// Deterministic cell + iteration hash in `[0.0, 1.0)` matching `shaders.wgsl::hash_cell_iter`.
#[inline]
fn hash_cell_iter(gx: u32, gy: u32, seed: u32, iter: u32) -> f32 {
    let mut h = seed.wrapping_mul(0x9e37_79b9);
    h = mix32(h ^ gx.wrapping_mul(0x85eb_ca6b));
    h = mix32(h ^ gy.wrapping_mul(0xc2b2_ae35));
    h = mix32(h ^ iter.wrapping_mul(0x27d4_eb2f));
    (h >> 8) as f32 * (1.0 / 16_777_216.0)
}
