//! Deterministic hydrological and physical mask derivation for `TerrainField`.
//!
//! Derives:
//! - Multi-Flow-Direction (Holmgren `p = 1.2`) flow accumulation (`field.flow`)
//! - Topographic Wetness Index (`field.wetness`)
//! - Horizon-Angle Sky Occlusion (`field.sky_occlusion`)
//! - Robust 98th-percentile normalization for `wear`, `sediment`, and `talus`

use crate::field::TerrainField;

/// Holmgren multi-flow-direction slope routing exponent (`p = 1.2`).
const HOLMGREN_P: f64 = 1.2;

/// Number of cells marched along each of the 8 compass rays for horizon occlusion.
const HORIZON_MARCH_STEPS: usize = 12;

/// Minimum tangent of slope in TWI denominator (`max(tan(slope), 0.03)`).
const TWI_MIN_TAN_SLOPE: f32 = 0.03;

/// 8 compass neighbor offsets `(dx, dz)`: 4 cardinal followed by 4 diagonal.
const COMPASS_8: [(isize, isize); 8] = [
    (-1, 0),
    (1, 0),
    (0, -1),
    (0, 1),
    (-1, -1),
    (1, -1),
    (-1, 1),
    (1, 1),
];

/// Compute deterministic hydrological flow, wetness, sky-occlusion masks, and
/// robustly normalize `wear`, `sediment`, and `talus` into `[0.0, 1.0]`.
///
/// When `hydraulic_flux` is provided (matching `field.len()`), its scale-invariant
/// log-normalized magnitude is blended into both `field.flow` and `field.wetness`.
pub fn derive_physical_masks(field: &mut TerrainField, hydraulic_flux: Option<&[f32]>) {
    let len = field.len();
    if len == 0 || field.cols < 2 || field.rows < 2 {
        return;
    }

    let flux_slice = hydraulic_flux.filter(|f| f.len() == len);

    // 1. Multi-Flow-Direction (Holmgren p=1.2) upslope contributing area.
    let mfd_accum = compute_mfd_accumulation(field);

    // 2. Normalize optional hydraulic flux (scale-invariant log-compressed against p98).
    let flux_norm = flux_slice.map(normalize_flux_log);
    let has_flux = flux_norm
        .as_ref()
        .is_some_and(|v| v.iter().any(|&x| x > 1e-6));

    // 3. Log-normalize MFD flow accumulation and combine with hydraulic flux -> `field.flow`.
    let mut mfd_log = vec![0.0_f32; len];
    for i in 0..len {
        mfd_log[i] = (mfd_accum[i] as f32).max(1.0).ln();
    }
    let flow_scale = percentile_positive(&mfd_log, 0.99);
    for i in 0..len {
        let mfd_n = if flow_scale > 1e-6 {
            (mfd_log[i] / flow_scale).clamp(0.0, 1.0)
        } else {
            0.0
        };
        field.flow[i] = match (&flux_norm, has_flux) {
            (Some(fnorm), true) => (0.65 * mfd_n + 0.35 * fnorm[i]).clamp(0.0, 1.0),
            _ => mfd_n,
        };
    }

    // 4. Topographic Wetness Index: ln((1 + accum_area) / max(tan(slope), 0.03)) + flux.
    let cell_area = (field.step_x * field.step_z).max(1e-4);
    let mut twi_raw = vec![0.0_f32; len];
    for i in 0..len {
        let slope_rad = field.slope_deg[i].clamp(0.0, 89.0).to_radians();
        let tan_slope = slope_rad.tan().max(TWI_MIN_TAN_SLOPE);
        let accum_area = (mfd_accum[i] as f32).max(1.0) * cell_area;
        twi_raw[i] = ((1.0 + accum_area) / tan_slope).ln();
    }
    let (twi_lo, twi_hi) = percentile_range(&twi_raw, 0.02, 0.98);
    let twi_span = twi_hi - twi_lo;
    for i in 0..len {
        let twi_n = if twi_span > 1e-4 {
            ((twi_raw[i] - twi_lo) / twi_span).clamp(0.0, 1.0)
        } else {
            0.0
        };
        field.wetness[i] = match (&flux_norm, has_flux) {
            (Some(fnorm), true) => (0.70 * twi_n + 0.30 * fnorm[i]).clamp(0.0, 1.0),
            _ => twi_n,
        };
    }

    // 5. Horizon-angle sky occlusion: 1.0 - mean(sin(theta_k)) over 8 compass rays.
    compute_horizon_sky_occlusion(field);

    // 6. Robust 98th-percentile normalization for wear, sediment, and talus masks.
    normalize_mask_percentile(&mut field.wear);
    normalize_mask_percentile(&mut field.sediment);
    normalize_mask_percentile(&mut field.talus);
}

/// Robustly normalize a non-negative physical mask into `[0.0, 1.0]` using the
/// 98th percentile of active (above-noise) values so a single outlier cell never
/// washes out the rest of the terrain.
///
/// This operation is strictly bit-for-bit idempotent on already-normalized masks.
pub fn normalize_mask_percentile(values: &mut [f32]) {
    if values.is_empty() {
        return;
    }
    let mut max_val = 0.0_f32;
    for v in values.iter_mut() {
        if !v.is_finite() || *v <= 0.0 {
            *v = 0.0;
        } else if *v > max_val {
            max_val = *v;
        }
    }
    if max_val <= 1e-7 {
        values.fill(0.0);
        return;
    }
    let noise_floor = (max_val * 1e-5).max(1e-7);
    let mut active = Vec::new();
    for v in values.iter_mut() {
        if *v <= noise_floor {
            *v = 0.0;
        } else {
            active.push(*v);
        }
    }
    if active.is_empty() {
        values.fill(0.0);
        return;
    }
    active.sort_by(f32::total_cmp);
    let pos = (((active.len() - 1) as f64) * 0.98).floor() as usize;
    let p98 = active[pos.min(active.len() - 1)];
    if p98 <= 1e-7 {
        values.fill(0.0);
        return;
    }
    if (p98 - 1.0).abs() <= 1e-6 && max_val <= 1.0 {
        return;
    }
    let inv = 1.0 / p98;
    for v in values.iter_mut() {
        if *v > 0.0 {
            *v = (*v * inv).clamp(0.0, 1.0);
        }
    }
}

/// Deterministic Multi-Flow-Direction (Holmgren `p = 1.2`) upslope contributing
/// cell count for every sample in `field`.
fn compute_mfd_accumulation(field: &TerrainField) -> Vec<f64> {
    let cols = field.cols;
    let rows = field.rows;
    let len = cols * rows;

    // Sort all cells strictly descending by `(height, cell_index)` for a fully
    // deterministic single-pass topological watershed routing order.
    let mut order: Vec<usize> = (0..len).collect();
    order.sort_by(|&a, &b| {
        field.heights[b]
            .total_cmp(&field.heights[a])
            .then_with(|| b.cmp(&a))
    });

    let sx = field.step_x.max(1e-4) as f64;
    let sz = field.step_z.max(1e-4) as f64;
    let s_diag = (sx * sx + sz * sz).sqrt();
    let dists: [f64; 8] = [sx, sx, sz, sz, s_diag, s_diag, s_diag, s_diag];

    let mut accum = vec![1.0_f64; len];
    let cols_i = cols as isize;
    let rows_i = rows as isize;

    for idx in order {
        let ix = (idx % cols) as isize;
        let iz = (idx / cols) as isize;
        let h = field.heights[idx] as f64;

        let mut nbr_idx = [0usize; 8];
        let mut nbr_w = [0.0_f64; 8];
        let mut count = 0usize;
        let mut sum_w = 0.0_f64;

        for (k, &(dx, dz)) in COMPASS_8.iter().enumerate() {
            let nx = ix + dx;
            let nz = iz + dz;
            if nx >= 0 && nx < cols_i && nz >= 0 && nz < rows_i {
                let n_idx = (nz as usize) * cols + (nx as usize);
                let dh = h - field.heights[n_idx] as f64;
                if dh > 0.0 {
                    let slope = dh / dists[k];
                    let w = slope.powf(HOLMGREN_P);
                    if w > 0.0 {
                        nbr_idx[count] = n_idx;
                        nbr_w[count] = w;
                        sum_w += w;
                        count += 1;
                    }
                }
            }
        }

        if count > 0 && sum_w > 0.0 {
            let flow = accum[idx];
            let inv_sum = 1.0 / sum_w;
            for j in 0..count {
                accum[nbr_idx[j]] += flow * (nbr_w[j] * inv_sum);
            }
        }
    }

    accum
}

/// March 8 compass directions up to `HORIZON_MARCH_STEPS` cells to compute
/// `1.0 - mean(sin(theta_k))` clamped to `[0.0, 1.0]` (1.0 on open ridges/peaks,
/// lower inside gullies and canyons).
fn compute_horizon_sky_occlusion(field: &mut TerrainField) {
    let cols = field.cols;
    let rows = field.rows;
    let cols_i = cols as isize;
    let rows_i = rows as isize;
    let sx = field.step_x.max(1e-4);
    let sz = field.step_z.max(1e-4);
    let s_diag = (sx * sx + sz * sz).sqrt();
    let dir_step: [f32; 8] = [sx, sx, sz, sz, s_diag, s_diag, s_diag, s_diag];

    for iz in 0..rows {
        let iz_i = iz as isize;
        let row_off = iz * cols;
        for ix in 0..cols {
            let ix_i = ix as isize;
            let idx = row_off + ix;
            let h0 = field.heights[idx];

            let mut sum_sin = 0.0_f32;
            for (k, &(dx, dz)) in COMPASS_8.iter().enumerate() {
                let d_step = dir_step[k];
                let mut max_sin = 0.0_f32;

                for step_n in 1..=HORIZON_MARCH_STEPS {
                    let s_i = step_n as isize;
                    let nx = ix_i + dx * s_i;
                    let nz = iz_i + dz * s_i;
                    if nx < 0 || nx >= cols_i || nz < 0 || nz >= rows_i {
                        break;
                    }
                    let dh = field.heights[(nz as usize) * cols + (nx as usize)] - h0;
                    if dh > 0.0 {
                        let dist = d_step * step_n as f32;
                        let sin_theta = dh / (dh * dh + dist * dist).sqrt();
                        if sin_theta > max_sin {
                            max_sin = sin_theta;
                        }
                    }
                }
                sum_sin += max_sin;
            }

            field.sky_occlusion[idx] = (1.0 - sum_sin * 0.125).clamp(0.0, 1.0);
        }
    }
}

/// Log-compress and normalize a raw hydraulic flux buffer into `[0.0, 1.0]`
/// relative to its 98th percentile so values are scale-invariant across iteration counts.
fn normalize_flux_log(flux: &[f32]) -> Vec<f32> {
    let mut out = vec![0.0_f32; flux.len()];
    let p98 = percentile_positive(flux, 0.98);
    if p98 <= 1e-10 {
        return out;
    }
    let inv_p98 = 1.0 / p98;
    let inv_log5 = 1.0 / 5.0_f32.ln();
    for (dst, &src) in out.iter_mut().zip(flux.iter()) {
        if src.is_finite() && src > 0.0 {
            let ratio = (src * inv_p98).max(0.0);
            *dst = ((1.0 + 4.0 * ratio).ln() * inv_log5).clamp(0.0, 1.0);
        }
    }
    out
}

/// Compute the `q`-th quantile (`0.0..=1.0`) over active positive entries in `values`.
/// Ignores tiny floating-point dust below `(max_val * 1e-4).max(1e-7)`.
fn percentile_positive(values: &[f32], q: f64) -> f32 {
    let mut max_val = 0.0_f32;
    for &v in values {
        if v.is_finite() && v > max_val {
            max_val = v;
        }
    }
    if max_val <= 1e-7 {
        return 0.0;
    }
    let noise_floor = (max_val * 1e-4).max(1e-7);
    let mut active: Vec<f32> = values
        .iter()
        .copied()
        .filter(|&v| v.is_finite() && v > noise_floor)
        .collect();
    if active.is_empty() {
        return 0.0;
    }
    active.sort_by(f32::total_cmp);
    let pos = (((active.len() - 1) as f64) * q.clamp(0.0, 1.0)).floor() as usize;
    active[pos.min(active.len() - 1)]
}

/// Compute `(low_quantile, high_quantile)` over all finite entries in `values`.
fn percentile_range(values: &[f32], q_lo: f64, q_hi: f64) -> (f32, f32) {
    let mut sorted: Vec<f32> = values.iter().copied().filter(|v| v.is_finite()).collect();
    if sorted.is_empty() {
        return (0.0, 0.0);
    }
    sorted.sort_by(f32::total_cmp);
    let last = (sorted.len() - 1) as f64;
    let i_lo = (last * q_lo.clamp(0.0, 1.0)).floor() as usize;
    let i_hi = (last * q_hi.clamp(0.0, 1.0)).floor() as usize;
    (
        sorted[i_lo.min(sorted.len() - 1)],
        sorted[i_hi.min(sorted.len() - 1)],
    )
}
