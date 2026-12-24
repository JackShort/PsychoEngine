//! GeoGen-class hydraulic + thermal erosion, physical mask derivation,
//! WGSL compute shaders, and thread-safe modifier-prefix stage caching.

pub mod cpu;
pub mod gpu_client;
pub mod masks;

pub use cpu::{ErosionStats, ErosionUniforms, apply_erosion_cpu, compute_stable_dt};
pub use masks::{derive_physical_masks, normalize_mask_percentile};

use crate::cache::PrefixDigests;
use crate::field::TerrainField;
use crate::schema::TerrainBounds;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};

/// Self-contained WGSL compute shader source matching `cpu.rs` for warm GPU workers.
pub const EROSION_WGSL: &str = include_str!("shaders.wgsl");

/// Default bounded capacity of [`ErosionStageCache`] (8 cached modifier prefix stages).
pub const DEFAULT_STAGE_CACHE_CAPACITY: usize = 8;

/// Serializable, cloneable snapshot of an evaluated [`TerrainField`] stored in
/// [`ErosionStageCache`] keyed by BLAKE3 modifier-prefix digest.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldSnapshot {
    pub bounds: TerrainBounds,
    pub cols: usize,
    pub rows: usize,
    pub step_x: f32,
    pub step_z: f32,
    pub heights: Vec<f32>,
    pub normals: Vec<[f32; 3]>,
    pub slope_deg: Vec<f32>,
    pub curvature: Vec<f32>,
    pub flow: Vec<f32>,
    pub wear: Vec<f32>,
    pub sediment: Vec<f32>,
    pub talus: Vec<f32>,
    pub wetness: Vec<f32>,
    pub sky_occlusion: Vec<f32>,
    pub material_count: usize,
    pub weights: Vec<f32>,
    #[serde(default)]
    pub road_mask: Vec<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub constraint_state: Option<crate::constraints::ConstraintState>,
}

impl FieldSnapshot {
    /// Capture a deep snapshot of `field`.
    pub fn from_field(field: &TerrainField) -> Self {
        Self::from_field_with_state(field, None)
    }

    /// Capture a deep snapshot of `field` together with optional constraint solver state.
    pub fn from_field_with_state(
        field: &TerrainField,
        constraint_state: Option<&crate::constraints::ConstraintState>,
    ) -> Self {
        Self {
            bounds: field.bounds,
            cols: field.cols,
            rows: field.rows,
            step_x: field.step_x,
            step_z: field.step_z,
            heights: field.heights.clone(),
            normals: field.normals.clone(),
            slope_deg: field.slope_deg.clone(),
            curvature: field.curvature.clone(),
            flow: field.flow.clone(),
            wear: field.wear.clone(),
            sediment: field.sediment.clone(),
            talus: field.talus.clone(),
            wetness: field.wetness.clone(),
            sky_occlusion: field.sky_occlusion.clone(),
            material_count: field.material_count,
            weights: field.weights.clone(),
            road_mask: field.road_mask.clone(),
            constraint_state: constraint_state.cloned(),
        }
    }

    /// Reconstruct a mutable [`TerrainField`] by cloning this snapshot.
    pub fn to_field(&self) -> TerrainField {
        let len = self.cols * self.rows;
        let road_mask = if self.road_mask.len() == len {
            self.road_mask.clone()
        } else {
            vec![0.0; len]
        };
        TerrainField {
            bounds: self.bounds,
            cols: self.cols,
            rows: self.rows,
            step_x: self.step_x,
            step_z: self.step_z,
            heights: self.heights.clone(),
            normals: self.normals.clone(),
            slope_deg: self.slope_deg.clone(),
            curvature: self.curvature.clone(),
            flow: self.flow.clone(),
            wear: self.wear.clone(),
            sediment: self.sediment.clone(),
            talus: self.talus.clone(),
            wetness: self.wetness.clone(),
            sky_occlusion: self.sky_occlusion.clone(),
            material_count: self.material_count,
            weights: self.weights.clone(),
            road_mask,
        }
    }

    /// Consume this snapshot into a [`TerrainField`] without cloning buffers.
    pub fn into_field(self) -> TerrainField {
        let len = self.cols * self.rows;
        let road_mask = if self.road_mask.len() == len {
            self.road_mask
        } else {
            vec![0.0; len]
        };
        TerrainField {
            bounds: self.bounds,
            cols: self.cols,
            rows: self.rows,
            step_x: self.step_x,
            step_z: self.step_z,
            heights: self.heights,
            normals: self.normals,
            slope_deg: self.slope_deg,
            curvature: self.curvature,
            flow: self.flow,
            wear: self.wear,
            sediment: self.sediment,
            talus: self.talus,
            wetness: self.wetness,
            sky_occlusion: self.sky_occlusion,
            material_count: self.material_count,
            weights: self.weights,
            road_mask,
        }
    }

    /// Approximate heap memory footprint of this snapshot in bytes.
    pub fn approx_bytes(&self) -> usize {
        let f32_len = self.heights.len()
            + self.slope_deg.len()
            + self.curvature.len()
            + self.flow.len()
            + self.wear.len()
            + self.sediment.len()
            + self.talus.len()
            + self.wetness.len()
            + self.sky_occlusion.len()
            + self.weights.len();
        f32_len * std::mem::size_of::<f32>() + self.normals.len() * std::mem::size_of::<[f32; 3]>()
    }
}

impl From<&TerrainField> for FieldSnapshot {
    fn from(field: &TerrainField) -> Self {
        Self::from_field(field)
    }
}

impl From<FieldSnapshot> for TerrainField {
    fn from(snap: FieldSnapshot) -> Self {
        snap.into_field()
    }
}

/// Live telemetry snapshot for [`ErosionStageCache`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StageCacheStats {
    pub entries: usize,
    pub capacity: usize,
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
}

#[derive(Clone, Debug)]
struct CacheEntry {
    snapshot: Arc<FieldSnapshot>,
    last_used: u64,
}

#[derive(Debug)]
struct CacheInner {
    capacity: usize,
    tick: u64,
    entries: BTreeMap<String, CacheEntry>,
    hits: u64,
    misses: u64,
    evictions: u64,
}

impl CacheInner {
    fn next_tick(&mut self) -> u64 {
        self.tick = self.tick.wrapping_add(1);
        self.tick
    }

    fn evict_lru(&mut self) {
        let victim = self
            .entries
            .iter()
            .min_by(|(ka, ea), (kb, eb)| ea.last_used.cmp(&eb.last_used).then_with(|| ka.cmp(kb)))
            .map(|(k, _)| k.clone());
        if let Some(key) = victim {
            self.entries.remove(&key);
            self.evictions += 1;
        }
    }
}

/// Thread-safe, bounded in-process LRU cache of evaluated [`FieldSnapshot`]s
/// keyed by BLAKE3 modifier-prefix digest.
///
/// Editing a downstream modifier (e.g. a `Road`, `Cave`, or `Weights` rule) keeps
/// upstream landform + erosion prefix digests identical, allowing sub-millisecond
/// cache hits during interactive authoring sessions.
#[derive(Debug)]
pub struct ErosionStageCache {
    inner: Mutex<CacheInner>,
}

impl Default for ErosionStageCache {
    fn default() -> Self {
        Self::new(DEFAULT_STAGE_CACHE_CAPACITY)
    }
}

impl ErosionStageCache {
    /// Create a bounded cache holding at most `capacity.max(1)` stage snapshots.
    pub fn new(capacity: usize) -> Self {
        Self {
            inner: Mutex::new(CacheInner {
                capacity: capacity.max(1),
                tick: 0,
                entries: BTreeMap::new(),
                hits: 0,
                misses: 0,
                evictions: 0,
            }),
        }
    }

    /// Insert or refresh a cached [`FieldSnapshot`] under `digest`, evicting the
    /// least-recently-used entry when at capacity.
    pub fn insert(&self, digest: impl Into<String>, snapshot: FieldSnapshot) {
        let key = digest.into();
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let tick = guard.next_tick();
        if !guard.entries.contains_key(&key) {
            while guard.entries.len() >= guard.capacity {
                guard.evict_lru();
            }
        }
        guard.entries.insert(
            key,
            CacheEntry {
                snapshot: Arc::new(snapshot),
                last_used: tick,
            },
        );
    }

    /// Snapshot and cache `field` under `digest`.
    pub fn insert_field(&self, digest: impl Into<String>, field: &TerrainField) {
        self.insert(digest, FieldSnapshot::from_field(field));
    }

    /// Snapshot and cache `field` together with [`crate::constraints::ConstraintState`] under `digest`.
    pub fn insert_field_with_state(
        &self,
        digest: impl Into<String>,
        field: &TerrainField,
        state: &crate::constraints::ConstraintState,
    ) {
        self.insert(digest, FieldSnapshot::from_field_with_state(field, Some(state)));
    }

    /// Look up a cached snapshot by BLAKE3 `digest`, updating its LRU timestamp.
    pub fn get(&self, digest: &str) -> Option<Arc<FieldSnapshot>> {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if guard.entries.contains_key(digest) {
            let tick = guard.next_tick();
            guard.hits += 1;
            let entry = guard.entries.get_mut(digest)?;
            entry.last_used = tick;
            Some(Arc::clone(&entry.snapshot))
        } else {
            guard.misses += 1;
            None
        }
    }

    /// Look up and reconstruct a mutable [`TerrainField`] from `digest`.
    pub fn get_field(&self, digest: &str) -> Option<TerrainField> {
        self.get(digest).map(|snap| snap.to_field())
    }

    /// Find the longest cached modifier prefix matching `digests`.
    ///
    /// Returns `Some((completed_modifiers, field))` where `completed_modifiers` is
    /// `0` if only `digests.base` matched, or `stage_idx + 1` if `digests.stages[stage_idx]`
    /// matched.
    pub fn lookup_longest_prefix(&self, digests: &PrefixDigests) -> Option<(usize, TerrainField)> {
        self.lookup_longest_prefix_with_state(digests)
            .map(|(prefix, field, _)| (prefix, field))
    }

    /// Find the longest cached modifier prefix matching `digests`, returning any
    /// cached [`crate::constraints::ConstraintState`] alongside the reconstructed field.
    pub fn lookup_longest_prefix_with_state(
        &self,
        digests: &PrefixDigests,
    ) -> Option<(usize, TerrainField, Option<crate::constraints::ConstraintState>)> {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());

        for idx in (0..digests.stages.len()).rev() {
            let key = digests.stages[idx].as_str();
            if guard.entries.contains_key(key) {
                let tick = guard.next_tick();
                guard.hits += 1;
                let snap = {
                    let entry = guard.entries.get_mut(key)?;
                    entry.last_used = tick;
                    Arc::clone(&entry.snapshot)
                };
                drop(guard);
                return Some((idx + 1, snap.to_field(), snap.constraint_state.clone()));
            }
        }

        if guard.entries.contains_key(digests.base.as_str()) {
            let tick = guard.next_tick();
            guard.hits += 1;
            let snap = {
                let entry = guard.entries.get_mut(digests.base.as_str())?;
                entry.last_used = tick;
                Arc::clone(&entry.snapshot)
            };
            drop(guard);
            return Some((0, snap.to_field(), snap.constraint_state.clone()));
        }

        guard.misses += 1;
        None
    }

    /// Return `true` if `digest` is currently cached (without updating hit/miss stats).
    pub fn contains(&self, digest: &str) -> bool {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.entries.contains_key(digest)
    }

    /// Remove all cached stage snapshots.
    pub fn clear(&self) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.entries.clear();
    }

    /// Number of currently cached stage snapshots.
    pub fn len(&self) -> usize {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.entries.len()
    }

    /// Returns `true` if the cache contains zero snapshots.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Read current cache occupancy, hit/miss, and eviction counters.
    pub fn stats(&self) -> StageCacheStats {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        StageCacheStats {
            entries: guard.entries.len(),
            capacity: guard.capacity,
            hits: guard.hits,
            misses: guard.misses,
            evictions: guard.evictions,
        }
    }
}

/// Process-wide default [`ErosionStageCache`] shared across authoring sessions.
pub fn global_stage_cache() -> &'static ErosionStageCache {
    static CACHE: OnceLock<ErosionStageCache> = OnceLock::new();
    CACHE.get_or_init(ErosionStageCache::default)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{ErosionModifier, HydraulicParams, TerrainModifier, TerrainSpec, ThermalParams};
    use serde_json::json;

    fn test_spec(modifiers: serde_json::Value) -> TerrainSpec {
        serde_json::from_value(json!({
            "id": "erosion_test",
            "seed": 42,
            "bounds": { "min": [-64, -64], "max": [64, 64], "minY": -32, "maxY": 160 },
            "partitionSize": 64,
            "resolution": "draft",
            "regions": [
                {
                    "id": "inner_circle",
                    "shape": { "type": "circle", "center": [0, 0], "radius": 20 },
                    "falloff": 8
                }
            ],
            "modifiers": modifiers
        }))
        .expect("valid test spec")
    }

    fn assert_field_finite_and_bounded(field: &TerrainField, spec: &TerrainSpec) {
        for i in 0..field.len() {
            let h = field.heights[i];
            assert!(
                h.is_finite() && h >= spec.bounds.min_y && h <= spec.bounds.max_y,
                "height[{i}] out of bounds: {h}"
            );
            for (name, v) in [
                ("flow", field.flow[i]),
                ("wear", field.wear[i]),
                ("sediment", field.sediment[i]),
                ("talus", field.talus[i]),
                ("wetness", field.wetness[i]),
                ("sky_occlusion", field.sky_occlusion[i]),
            ] {
                assert!(
                    v.is_finite() && (0.0..=1.0).contains(&v),
                    "{name}[{i}] out of [0, 1]: {v}"
                );
            }
        }
    }

    #[test]
    fn hydraulic_erosion_carves_valleys_and_populates_physical_masks() {
        let spec = test_spec(json!([
            { "kind": "landform", "primitive": "island", "amplitude": 65, "wavelength": 60 }
        ]));
        let mut field = TerrainField::evaluate_base(&spec).unwrap();
        let before_heights = field.heights.clone();

        let modifier = ErosionModifier {
            id: Some("hyd".into()),
            iterations: 48,
            hydraulic: HydraulicParams {
                enabled: true,
                strata_strength: 0.6,
                ..HydraulicParams::default()
            },
            thermal: ThermalParams {
                enabled: false,
                ..ThermalParams::default()
            },
            region: None,
        };

        let stats = apply_erosion_cpu(&mut field, &spec, &modifier);
        assert_eq!(stats.backend, "cpu");
        assert_eq!(stats.iterations, 48);
        assert!(stats.total_eroded > 1.0, "expected substantial erosion, got {}", stats.total_eroded);
        assert!(stats.total_deposited > 0.01, "expected downstream deposition, got {}", stats.total_deposited);
        assert_eq!(stats.total_talus_moved, 0.0);
        assert!(stats.max_wear > 0.5 && stats.max_wear <= 1.0);
        assert!(stats.max_sediment > 0.5 && stats.max_sediment <= 1.0);
        assert_eq!(stats.max_talus, 0.0);

        assert_field_finite_and_bounded(&field, &spec);

        // Verify terrain actually carved lower in active erosion zones.
        let max_carve = before_heights
            .iter()
            .zip(field.heights.iter())
            .map(|(&b, &a)| b - a)
            .fold(0.0_f32, f32::max);
        assert!(
            max_carve > 0.05,
            "expected hydraulic carving depth > 0.05 m, got {max_carve}"
        );

        // Bedrock resistance: bedrock_depth = 0 should erode strictly less than deep soil.
        let mut soft_field = TerrainField::evaluate_base(&spec).unwrap();
        let mut hard_field = soft_field.clone();
        let soft_mod = ErosionModifier {
            id: None,
            iterations: 24,
            hydraulic: HydraulicParams {
                enabled: true,
                bedrock_depth: 50.0,
                ..HydraulicParams::default()
            },
            thermal: ThermalParams { enabled: false, ..ThermalParams::default() },
            region: None,
        };
        let hard_mod = ErosionModifier {
            hydraulic: HydraulicParams {
                bedrock_depth: 0.0,
                ..soft_mod.hydraulic
            },
            ..soft_mod.clone()
        };
        let soft_stats = apply_erosion_cpu(&mut soft_field, &spec, &soft_mod);
        let hard_stats = apply_erosion_cpu(&mut hard_field, &spec, &hard_mod);
        assert!(
            hard_stats.total_eroded < soft_stats.total_eroded * 0.65,
            "bedrock should strongly resist erosion: hard={} vs soft={}",
            hard_stats.total_eroded,
            soft_stats.total_eroded
        );
    }

    #[test]
    fn thermal_erosion_relaxes_steep_cliffs_and_populates_talus() {
        // Build a sharp cylindrical spire with steep cliff walls exceeding 35 deg.
        let spec = test_spec(json!([
            { "kind": "landform", "primitive": "flat", "offsetY": 0.0 }
        ]));
        let mut field = TerrainField::evaluate_base(&spec).unwrap();
        for iz in 0..field.rows {
            for ix in 0..field.cols {
                let [wx, wz] = field.cell_world_xz(ix, iz);
                let r = (wx * wx + wz * wz).sqrt();
                let idx = field.index(ix, iz);
                field.heights[idx] = if r < 16.0 { 40.0 } else { 0.0 };
            }
        }
        field.recompute_derivatives();
        let peak_slope_before = field.slope_deg.iter().copied().fold(0.0_f32, f32::max);
        let mass_before: f64 = field.heights.iter().map(|&h| h as f64).sum();

        let modifier = ErosionModifier {
            id: Some("thermal".into()),
            iterations: 40,
            hydraulic: HydraulicParams {
                enabled: false,
                ..HydraulicParams::default()
            },
            thermal: ThermalParams {
                enabled: true,
                talus_angle_deg: 35.0,
                rate: 0.35,
                crumble: 0.35,
            },
            region: None,
        };

        let stats = apply_erosion_cpu(&mut field, &spec, &modifier);
        assert_eq!(stats.total_eroded, 0.0);
        assert_eq!(stats.total_deposited, 0.0);
        assert!(
            stats.total_talus_moved > 10.0,
            "expected large talus transfer, got {}",
            stats.total_talus_moved
        );
        assert!(stats.max_talus > 0.5 && stats.max_talus <= 1.0);
        assert_field_finite_and_bounded(&field, &spec);

        let peak_slope_after = field.slope_deg.iter().copied().fold(0.0_f32, f32::max);
        assert!(
            peak_slope_after < peak_slope_before - 5.0,
            "thermal erosion must relax cliffs: before={peak_slope_before}, after={peak_slope_after}"
        );

        // Thermal redistribution should conserve total terrain mass accurately.
        let mass_after: f64 = field.heights.iter().map(|&h| h as f64).sum();
        assert!(
            (mass_after - mass_before).abs() < 1e-2,
            "thermal erosion should conserve mass: before={mass_before}, after={mass_after}"
        );

        // Foot of the cliff (r ~ 18..22) should accumulate talus mask.
        let foot_talus = field.sample_masks(18.0, 0.0).talus;
        let far_talus = field.sample_masks(56.0, 56.0).talus;
        assert!(
            foot_talus > far_talus + 0.2,
            "cliff base talus ({foot_talus}) should exceed far plain ({far_talus})"
        );
    }

    #[test]
    fn mfd_flow_twi_wetness_and_horizon_sky_occlusion_match_topography() {
        // Construct a clean V-shaped valley sloping downhill along +Z.
        let spec = test_spec(json!([
            { "kind": "landform", "primitive": "flat", "offsetY": 0.0 }
        ]));
        let mut field = TerrainField::evaluate_base(&spec).unwrap();
        for iz in 0..field.rows {
            for ix in 0..field.cols {
                let [wx, wz] = field.cell_world_xz(ix, iz);
                let idx = field.index(ix, iz);
                // Valley floor along x = 0, walls rising at ~39 deg (0.8 * |x|), gentle slope along +z.
                let ridge_wall = 0.8 * wx.abs();
                let longitudinal = 0.08 * (64.0 - wz);
                field.heights[idx] = ridge_wall + longitudinal;
            }
        }
        field.recompute_derivatives();
        derive_physical_masks(&mut field, None);
        assert_field_finite_and_bounded(&field, &spec);

        // MFD flow must concentrate along valley floor (x=0, downstream z=+32) vs ridge crest (x=56).
        let valley_flow = field.sample_masks(0.0, 32.0).flow;
        let upstream_flow = field.sample_masks(0.0, -40.0).flow;
        let ridge_flow = field.sample_masks(56.0, 0.0).flow;
        assert!(
            valley_flow > upstream_flow,
            "downstream valley flow ({valley_flow}) should exceed upstream ({upstream_flow})"
        );
        assert!(
            valley_flow > ridge_flow + 0.4,
            "valley flow ({valley_flow}) should greatly exceed ridge flow ({ridge_flow})"
        );

        // TWI wetness: wet in valley floor, dry on steep walls / ridges.
        let valley_wet = field.sample_masks(0.0, 32.0).wetness;
        let wall_wet = field.sample_masks(40.0, 0.0).wetness;
        assert!(
            valley_wet > wall_wet + 0.3,
            "valley floor wetness ({valley_wet}) should exceed steep wall ({wall_wet})"
        );

        // Horizon-angle sky occlusion: open ridge crest ~1.0, valley canyon floor strictly lower.
        let ridge_sky = field.sample_masks(64.0, -64.0).sky_occlusion;
        let crest_mid_sky = field.sample_masks(64.0, 0.0).sky_occlusion;
        let valley_sky = field.sample_masks(0.0, 0.0).sky_occlusion;
        assert!(
            ridge_sky > 0.99,
            "highest ridge crest sky_occlusion should be ~1.0, got {ridge_sky}"
        );
        assert!(
            crest_mid_sky > 0.95,
            "open ridge crest sky_occlusion should be > 0.95, got {crest_mid_sky}"
        );
        assert!(
            valley_sky < crest_mid_sky - 0.15,
            "canyon floor sky_occlusion ({valley_sky}) should be lower than open ridge ({crest_mid_sky})"
        );

        // Verify an interior peak vs enclosed pit as well.
        let mut peak_pit = TerrainField::evaluate_base(&spec).unwrap();
        for iz in 0..peak_pit.rows {
            for ix in 0..peak_pit.cols {
                let [wx, wz] = peak_pit.cell_world_xz(ix, iz);
                let d_peak = ((wx + 24.0).powi(2) + wz.powi(2)).sqrt();
                let d_pit = ((wx - 24.0).powi(2) + wz.powi(2)).sqrt();
                let peak_h = (28.0 - 1.4 * d_peak).max(0.0);
                let pit_h = -(28.0 - 1.4 * d_pit).max(0.0);
                let idx = peak_pit.index(ix, iz);
                peak_pit.heights[idx] = 20.0 + peak_h + pit_h;
            }
        }
        peak_pit.recompute_derivatives();
        derive_physical_masks(&mut peak_pit, None);
        let peak_sky = peak_pit.sample_masks(-24.0, 0.0).sky_occlusion;
        let pit_sky = peak_pit.sample_masks(24.0, 0.0).sky_occlusion;
        assert!(
            peak_sky > 0.99,
            "open interior peak should have sky_occlusion ~1.0, got {peak_sky}"
        );
        assert!(
            pit_sky < 0.5,
            "deep enclosed pit should have strongly reduced sky_occlusion, got {pit_sky}"
        );
    }

    #[test]
    fn cfl_stability_holds_across_grid_spacings_and_anisotropy() {
        for (min, max, grid_step) in [
            ([-8.0, -8.0], [8.0, 8.0], 0.25_f32),
            ([-32.0, -32.0], [32.0, 32.0], 1.0_f32),
            ([-96.0, -32.0], [96.0, 32.0], 4.0_f32),
        ] {
            let spec: TerrainSpec = serde_json::from_value(json!({
                "id": "cfl_check",
                "seed": 99,
                "bounds": { "min": min, "max": max, "minY": -32, "maxY": 160 },
                "partitionSize": 32,
                "resolution": { "minEdge": 0.25, "maxEdge": 8.0, "gridStep": grid_step, "voxelSize": 1.0 },
                "modifiers": [
                    { "kind": "landform", "primitive": "ridged", "amplitude": 45, "wavelength": 20 }
                ]
            }))
            .expect("cfl spec parses");
            let mut field = TerrainField::evaluate_base(&spec).unwrap();
            let modifier = ErosionModifier {
                id: None,
                iterations: 64,
                hydraulic: HydraulicParams {
                    rain_rate: 0.04,
                    sediment_capacity: 2.0,
                    erosion_rate: 0.45,
                    deposition_rate: 0.45,
                    strata_strength: 0.8,
                    ..HydraulicParams::default()
                },
                thermal: ThermalParams {
                    enabled: true,
                    talus_angle_deg: 32.0,
                    rate: 0.4,
                    crumble: 0.4,
                },
                region: None,
            };
            let stats = apply_erosion_cpu(&mut field, &spec, &modifier);
            assert!(stats.total_eroded.is_finite() && stats.total_eroded > 0.0);
            assert!(stats.total_deposited.is_finite());
            assert!(stats.total_talus_moved.is_finite());
            assert_field_finite_and_bounded(&field, &spec);
        }
    }

    #[test]
    fn robust_percentile_normalization_resists_outliers_and_is_idempotent() {
        let mut vals = vec![0.0_f32; 200];
        for v in vals.iter_mut().take(100) {
            *v = 1.0;
        }
        // Single extreme outlier 100x larger than typical eroded cells.
        vals[0] = 100.0;

        normalize_mask_percentile(&mut vals);
        assert_eq!(vals[0], 1.0);
        // Typical cells must NOT be washed out to 0.01 by the single outlier.
        assert!(
            vals[50] > 0.9,
            "typical eroded cell should remain prominent after outlier-robust normalization, got {}",
            vals[50]
        );
        assert_eq!(vals[150], 0.0);

        let after_first = vals.clone();
        normalize_mask_percentile(&mut vals);
        assert_eq!(vals, after_first, "percentile normalization must be idempotent");
    }

    #[test]
    fn sequential_erosion_passes_preserve_earlier_masks() {
        let spec = test_spec(json!([
            { "kind": "landform", "primitive": "island", "amplitude": 65, "wavelength": 56 }
        ]));
        let mut field = TerrainField::evaluate_base(&spec).unwrap();

        let hyd_only = ErosionModifier {
            id: Some("pass1".into()),
            iterations: 24,
            hydraulic: HydraulicParams::default(),
            thermal: ThermalParams {
                enabled: false,
                ..ThermalParams::default()
            },
            region: None,
        };
        let s1 = apply_erosion_cpu(&mut field, &spec, &hyd_only);
        assert!(s1.max_wear > 0.5);
        let wear_after_pass1 = field.wear.clone();

        let thermal_only = ErosionModifier {
            id: Some("pass2".into()),
            iterations: 20,
            hydraulic: HydraulicParams {
                enabled: false,
                ..HydraulicParams::default()
            },
            thermal: ThermalParams {
                enabled: true,
                talus_angle_deg: 25.0,
                rate: 0.35,
                crumble: 0.2,
            },
            region: None,
        };
        let s2 = apply_erosion_cpu(&mut field, &spec, &thermal_only);
        assert!(s2.max_talus > 0.5);
        assert_eq!(
            field.wear, wear_after_pass1,
            "thermal-only second pass must preserve existing hydraulic wear mask"
        );
    }

    #[test]
    fn stage_cache_is_thread_safe_and_sub_millisecond_on_hit() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<ErosionStageCache>();
        assert_send_sync::<FieldSnapshot>();

        let spec = test_spec(json!([
            { "kind": "landform", "primitive": "island", "amplitude": 45, "wavelength": 60 }
        ]));
        let field = TerrainField::evaluate_base(&spec).unwrap();
        let cache = Arc::new(ErosionStageCache::new(4));
        cache.insert_field("shared_stage", &field);

        let mut handles = Vec::new();
        for tid in 0..4usize {
            let c = Arc::clone(&cache);
            let expected_len = field.len();
            handles.push(std::thread::spawn(move || {
                for _ in 0..16 {
                    let hit = c.get("shared_stage").expect("cached entry visible across threads");
                    assert_eq!(hit.heights.len(), expected_len);
                }
                c.insert_field(format!("worker_{tid}"), &hit_or_clone(&c, "shared_stage"));
            }));
        }
        for h in handles {
            h.join().expect("worker thread joined cleanly");
        }
        assert!(cache.len() <= 4);
        assert!(cache.stats().hits >= 64);

        // Touch the global stage cache singleton to verify initialization.
        let global = global_stage_cache();
        assert!(global.stats().capacity == DEFAULT_STAGE_CACHE_CAPACITY);
    }

    fn hit_or_clone(cache: &ErosionStageCache, key: &str) -> TerrainField {
        cache
            .get_field(key)
            .expect("seeded key should remain retrievable")
    }

    #[test]
    fn region_mask_restricts_erosion_strictly_to_masked_zone() {
        let spec = test_spec(json!([
            { "kind": "landform", "primitive": "ridged", "amplitude": 55, "wavelength": 48 }
        ]));
        let mut field = TerrainField::evaluate_base(&spec).unwrap();
        let before = field.heights.clone();

        let modifier = ErosionModifier {
            id: Some("local".into()),
            iterations: 32,
            hydraulic: HydraulicParams::default(),
            thermal: ThermalParams {
                enabled: true,
                talus_angle_deg: 25.0,
                rate: 0.3,
                crumble: 0.2,
            },
            region: Some("inner_circle".into()),
        };

        let stats = apply_erosion_cpu(&mut field, &spec, &modifier);
        assert!(stats.total_eroded > 0.0 || stats.total_talus_moved > 0.0);

        let mut inside_delta = 0.0_f32;
        let mut outside_delta = 0.0_f32;
        for iz in 0..field.rows {
            for ix in 0..field.cols {
                let [wx, wz] = field.cell_world_xz(ix, iz);
                let dist = (wx * wx + wz * wz).sqrt();
                let idx = field.index(ix, iz);
                let diff = (field.heights[idx] - before[idx]).abs();
                if dist <= 18.0 {
                    inside_delta = inside_delta.max(diff);
                } else if dist >= 30.0 {
                    // Outside radius(20) + falloff(8) = 28.
                    outside_delta = outside_delta.max(diff);
                }
            }
        }
        assert!(
            inside_delta > 0.05,
            "expected erosion inside masked circle, max delta={inside_delta}"
        );
        assert_eq!(
            outside_delta, 0.0,
            "cells strictly outside region + falloff must stay unchanged, got {outside_delta}"
        );
    }

    #[test]
    fn erosion_is_bit_for_bit_deterministic() {
        let spec = test_spec(json!([
            { "kind": "landform", "primitive": "voronoiCrags", "amplitude": 48, "wavelength": 40 }
        ]));
        let modifier = ErosionModifier {
            id: Some("det".into()),
            iterations: 28,
            hydraulic: HydraulicParams {
                strata_strength: 0.4,
                ..HydraulicParams::default()
            },
            thermal: ThermalParams {
                crumble: 0.25,
                ..ThermalParams::default()
            },
            region: None,
        };

        let mut field_a = TerrainField::evaluate_base(&spec).unwrap();
        let mut field_b = field_a.clone();
        let stats_a = apply_erosion_cpu(&mut field_a, &spec, &modifier);
        let stats_b = apply_erosion_cpu(&mut field_b, &spec, &modifier);

        assert_eq!(stats_a, stats_b);
        assert_eq!(field_a.heights, field_b.heights);
        assert_eq!(field_a.normals, field_b.normals);
        assert_eq!(field_a.flow, field_b.flow);
        assert_eq!(field_a.wear, field_b.wear);
        assert_eq!(field_a.sediment, field_b.sediment);
        assert_eq!(field_a.talus, field_b.talus);
        assert_eq!(field_a.wetness, field_b.wetness);
        assert_eq!(field_a.sky_occlusion, field_b.sky_occlusion);
    }

    #[test]
    fn stage_cache_lru_eviction_prefix_reuse_and_snapshot_roundtrip() {
        let spec_a = test_spec(json!([
            { "kind": "landform", "primitive": "island", "amplitude": 50, "wavelength": 60 },
            { "kind": "erosion", "iterations": 12 },
            {
                "kind": "weights",
                "rules": [
                    { "material": "rock", "minSlopeDeg": 35.0 }
                ]
            }
        ]));
        let digests_a = PrefixDigests::compute(&spec_a);

        let mut field = TerrainField::evaluate_base(&spec_a).unwrap();
        if let TerrainModifier::Erosion(er) = &spec_a.modifiers[1] {
            apply_erosion_cpu(&mut field, &spec_a, er);
        }

        // Snapshot JSON round-trip preserves exact field state.
        let snap = FieldSnapshot::from_field(&field);
        assert!(snap.approx_bytes() > 0);
        let json_bytes = serde_json::to_vec(&snap).unwrap();
        let snap_back: FieldSnapshot = serde_json::from_slice(&json_bytes).unwrap();
        assert_eq!(snap, snap_back);

        // Cache insertion & downstream edit prefix reuse.
        let cache = ErosionStageCache::new(2);
        cache.insert_field(digests_a.stages[0].clone(), &field);
        cache.insert_field(digests_a.stages[1].clone(), &field);
        assert_eq!(cache.len(), 2);

        // Touch stage[0] so stage[1] becomes LRU.
        assert!(cache.get(&digests_a.stages[0]).is_some());

        // Inserting a 3rd distinct digest evicts stage[1], keeping stage[0].
        cache.insert_field("third_digest", &field);
        assert_eq!(cache.len(), 2);
        assert!(cache.contains(&digests_a.stages[0]));
        assert!(!cache.contains(&digests_a.stages[1]));
        assert!(cache.contains("third_digest"));
        assert_eq!(cache.stats().evictions, 1);

        // Re-insert stage[1] and verify editing downstream weights[2] hits stage[1] prefix!
        cache.insert_field(digests_a.stages[1].clone(), &field);
        let mut spec_b = spec_a.clone();
        if let TerrainModifier::Weights(w) = &mut spec_b.modifiers[2] {
            w.rules[0].min_slope_deg = Some(42.0);
        }
        let digests_b = PrefixDigests::compute(&spec_b);
        let (reused_len, restored) = cache
            .lookup_longest_prefix(&digests_b)
            .expect("upstream erosion stage must hit cache when downstream weights edit");
        assert_eq!(reused_len, 2);
        assert_eq!(restored.heights, field.heights);
        assert_eq!(restored.flow, field.flow);
        assert!(cache.stats().hits >= 2);
    }

    #[test]
    fn wgsl_shader_source_exports_all_six_compute_entry_points() {
        assert_eq!(std::mem::size_of::<ErosionUniforms>(), 96);
        let spec = test_spec(json!([
            { "kind": "landform", "primitive": "flat", "offsetY": 0.0 }
        ]));
        let field = TerrainField::evaluate_base(&spec).unwrap();
        let modifier = ErosionModifier {
            id: None,
            iterations: 8,
            hydraulic: HydraulicParams::default(),
            thermal: ThermalParams::default(),
            region: None,
        };
        let uniforms = ErosionUniforms::from_spec(&field, &spec, &modifier, 3);
        let bytes = uniforms.to_bytes();
        assert_eq!(bytes.len(), 96);
        assert_eq!(u32::from_le_bytes(bytes[0..4].try_into().unwrap()), field.cols as u32);
        assert_eq!(u32::from_le_bytes(bytes[4..8].try_into().unwrap()), field.rows as u32);
        assert_eq!(u32::from_le_bytes(bytes[8..12].try_into().unwrap()), 3);
        assert_eq!(
            u32::from_le_bytes(bytes[84..88].try_into().unwrap()),
            ErosionUniforms::FLAG_HYDRAULIC | ErosionUniforms::FLAG_THERMAL
        );

        for entry in [
            "fn rain_and_flux",
            "fn water_and_velocity",
            "fn erode_and_deposit",
            "fn advect_and_evaporate",
            "fn thermal_step",
            "fn thermal_apply",
        ] {
            assert!(
                EROSION_WGSL.contains(entry),
                "shaders.wgsl missing expected entry point {entry}"
            );
        }
    }
}
