//! Client bridge dispatching `mode: "terrain_erode"` to the session's warm
//! headless native GPU worker (`psychoengine-player --preview-worker`) using
//! raw binary `f32` files so zero large arrays cross the JSON socket.

use crate::erosion::cpu::ErosionStats;
use crate::erosion::masks::{derive_physical_masks, normalize_mask_percentile};
use crate::field::{TerrainField, region_mask};
use crate::schema::{ErosionModifier, TerrainSpec};
use anyhow::{Context, Result, ensure};
use engine::store::{Db, Session};
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_SCRATCH: AtomicU64 = AtomicU64::new(0);

struct ScratchGuard(PathBuf);

impl Drop for ScratchGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write_f32_le(path: &Path, data: &[f32]) -> Result<()> {
    let mut bytes = Vec::with_capacity(data.len() * 4);
    for &v in data {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    fs::write(path, bytes).with_context(|| format!("write {}", path.display()))
}

fn read_f32_le(path: &Path, expected_len: usize) -> Result<Vec<f32>> {
    let bytes = fs::read(path).with_context(|| format!("read {}", path.display()))?;
    ensure!(
        bytes.len() == expected_len * 4,
        "{} length mismatch: expected {} bytes, got {}",
        path.display(),
        expected_len * 4,
        bytes.len()
    );
    let mut out = Vec::with_capacity(expected_len);
    for chunk in bytes.chunks_exact(4) {
        out.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
    }
    Ok(out)
}

/// Attempt to run `modifier` on the session's warm headless native GPU worker.
///
/// Returns `Ok(None)` when CPU mode is forced via `PSYCHOENGINE_TERRAIN_CPU_EROSION=1`,
/// or when no native preview player binary is available.
pub fn try_apply_erosion_gpu(
    db: &Db,
    session: &Session,
    field: &mut TerrainField,
    spec: &TerrainSpec,
    modifier: &ErosionModifier,
) -> Result<Option<ErosionStats>> {
    if std::env::var("PSYCHOENGINE_TERRAIN_CPU_EROSION")
        .is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
    {
        return Ok(None);
    }
    let cols = field.cols;
    let rows = field.rows;
    let len = cols * rows;
    if len == 0 || cols < 2 || rows < 2 {
        return Ok(None);
    }

    let seq = NEXT_SCRATCH.fetch_add(1, Ordering::Relaxed);
    let work_dir = db
        .root
        .join(".engine")
        .join("scratch")
        .join(format!("terrain_erode_{}_{}", std::process::id(), seq));
    fs::create_dir_all(&work_dir)?;
    let _guard = ScratchGuard(work_dir.clone());

    let heights_in = work_dir.join("heights_in.bin");
    write_f32_le(&heights_in, &field.heights)?;

    let region_mask_path = if let Some(region_id) = modifier.region.as_deref() {
        let mut mask = vec![0.0f32; len];
        if let Some(region) = spec.region(region_id) {
            for iz in 0..rows {
                for ix in 0..cols {
                    let [wx, wz] = field.cell_world_xz(ix, iz);
                    mask[iz * cols + ix] = region_mask(region, wx, wz);
                }
            }
        }
        let p = work_dir.join("region_mask.bin");
        write_f32_le(&p, &mask)?;
        Some(p)
    } else {
        None
    };

    let out_dir = work_dir.join("out");
    fs::create_dir_all(&out_dir)?;

    let mut req = json!({
        "mode": "terrain_erode",
        "cols": cols as u32,
        "rows": rows as u32,
        "seed": spec.seed,
        "stepX": field.step_x,
        "stepZ": field.step_z,
        "minY": field.bounds.min_y,
        "maxY": field.bounds.max_y,
        "iterations": modifier.iterations,
        "hydraulic": {
            "enabled": modifier.hydraulic.enabled,
            "rainRate": modifier.hydraulic.rain_rate,
            "evaporation": modifier.hydraulic.evaporation,
            "sedimentCapacity": modifier.hydraulic.sediment_capacity,
            "erosionRate": modifier.hydraulic.erosion_rate,
            "depositionRate": modifier.hydraulic.deposition_rate,
            "bedrockDepth": modifier.hydraulic.bedrock_depth,
            "strataStrength": modifier.hydraulic.strata_strength,
        },
        "thermal": {
            "enabled": modifier.thermal.enabled,
            "talusAngleDeg": modifier.thermal.talus_angle_deg,
            "rate": modifier.thermal.rate,
            "crumble": modifier.thermal.crumble,
        },
        "heightsPath": heights_in.to_string_lossy(),
        "outDir": out_dir.to_string_lossy(),
    });
    if let Some(p) = &region_mask_path {
        req["regionMaskPath"] = json!(p.to_string_lossy());
    }

    let Some(reply) = engine::preview::call_native_worker(db, session, req)? else {
        return Ok(None);
    };
    ensure!(
        reply["ok"].as_bool() == Some(true),
        "native GPU terrain_erode returned error: {reply}"
    );

    let new_heights = read_f32_le(&out_dir.join("heights.bin"), len)?;
    let mut wear_raw = read_f32_le(&out_dir.join("wear.bin"), len)?;
    let mut sed_raw = read_f32_le(&out_dir.join("sediment.bin"), len)?;
    let mut talus_raw = read_f32_le(&out_dir.join("talus.bin"), len)?;
    let flux_raw = read_f32_le(&out_dir.join("flux.bin"), len)?;

    let step_x = field.step_x.max(1e-3);
    let step_z = field.step_z.max(1e-3);
    let cell_area = f64::from(step_x) * f64::from(step_z);
    let total_eroded: f64 =
        wear_raw.iter().map(|&v| f64::from(v.max(0.0))).sum::<f64>() * cell_area;
    let total_deposited: f64 =
        sed_raw.iter().map(|&v| f64::from(v.max(0.0))).sum::<f64>() * cell_area;
    let total_talus_moved: f64 =
        talus_raw.iter().map(|&v| f64::from(v.max(0.0))).sum::<f64>() * cell_area;

    for (dst, src) in field.heights.iter_mut().zip(new_heights.iter()) {
        *dst = src.clamp(field.bounds.min_y, field.bounds.max_y);
    }

    normalize_mask_percentile(&mut wear_raw);
    normalize_mask_percentile(&mut sed_raw);
    normalize_mask_percentile(&mut talus_raw);
    for i in 0..len {
        // Screen-blend so sequential erosion passes accumulate cleanly in [0, 1].
        let wa = field.wear[i].clamp(0.0, 1.0);
        let wb = wear_raw[i].clamp(0.0, 1.0);
        field.wear[i] = (wa + wb - wa * wb).clamp(0.0, 1.0);
        let sa = field.sediment[i].clamp(0.0, 1.0);
        let sb = sed_raw[i].clamp(0.0, 1.0);
        field.sediment[i] = (sa + sb - sa * sb).clamp(0.0, 1.0);
        let ta = field.talus[i].clamp(0.0, 1.0);
        let tb = talus_raw[i].clamp(0.0, 1.0);
        field.talus[i] = (ta + tb - ta * tb).clamp(0.0, 1.0);
    }

    field.recompute_derivatives();
    let flux_opt = modifier.hydraulic.enabled.then_some(flux_raw.as_slice());
    derive_physical_masks(field, flux_opt);

    let max_wear = field.wear.iter().copied().fold(0.0_f32, f32::max);
    let max_sediment = field.sediment.iter().copied().fold(0.0_f32, f32::max);
    let max_talus = field.talus.iter().copied().fold(0.0_f32, f32::max);

    Ok(Some(ErosionStats {
        backend: "gpu",
        iterations: modifier.iterations,
        total_eroded,
        total_deposited,
        total_talus_moved,
        max_wear,
        max_sediment,
        max_talus,
    }))
}
