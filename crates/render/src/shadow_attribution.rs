//! Per-cascade sun shadow caster attribution, ranking, reconciliation, and bounds lookup.
//!
//! All per-row counts measure CPU-submitted shadow geometry (instances, draws, triangles)
//! for one sampled frame. Whole-pass `gpuMs` is cascade-level only from GPU timestamp queries
//! and never implies measured GPU time per asset or object.

use crate::cascades::{Action, CASCADES, NAMES, RefreshReason};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Maximum individual instance AABBs retained per row for 3D overlay highlighting.
pub const MAX_INSTANCE_BOUNDS: usize = 512;

/// Maximum entity IDs listed per row in reports.
pub const MAX_ROW_ENTITIES: usize = 32;

/// Explicit disclaimer separating geometry attribution from cascade GPU pass timing.
pub const METRIC_NOTE: &str = "Per-asset counts measure CPU-submitted shadow geometry (instances, draws, triangles) for the sampled frame, not per-object GPU time. Whole-pass gpuMs comes from the latest completed cascade timestamp batch.";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CasterSource {
    Visual,
    Prototype,
    StaticMesh,
}

impl CasterSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Visual => "visual",
            Self::Prototype => "prototype",
            Self::StaticMesh => "staticMesh",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CasterLod {
    Fine,
    Coarse,
    Foundation,
    /// The clusters chosen on the graphics card. The triangles given are
    /// those of the coarsest choice.
    Cut,
    Static,
}

impl CasterLod {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fine => "fine",
            Self::Coarse => "coarse",
            Self::Foundation => "foundation",
            Self::Cut => "cut",
            Self::Static => "static",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CasterBucket {
    Static,
    Dynamic,
}

impl CasterBucket {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Static => "static",
            Self::Dynamic => "dynamic",
        }
    }
}

/// Bitmask of explicit reasons explaining why a caster submission was classified
/// into its static or dynamic shadow draw bucket. Empty masks report `"unknown"`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct CasterReasons(pub u16);

impl CasterReasons {
    pub const EMPTY: Self = Self(0);
    pub const MOVED: Self = Self(1 << 0);
    pub const SKINNED: Self = Self(1 << 1);
    pub const MORPH: Self = Self(1 << 2);
    pub const WIND: Self = Self(1 << 3);
    pub const PRESENTATION_SIM: Self = Self(1 << 4);
    pub const FOLIAGE_BEND: Self = Self(1 << 5);
    pub const LOD_CHANGED: Self = Self(1 << 6);
    pub const GLOBAL_WIND_BUCKET: Self = Self(1 << 7);
    pub const STATIC_FULL_REDRAW: Self = Self(1 << 8);
    pub const CUSTOM_MATERIAL: Self = Self(1 << 9);
    pub const UNKNOWN: Self = Self(1 << 10);

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }

    pub fn labels(self) -> Vec<&'static str> {
        const TABLE: &[(CasterReasons, &str)] = &[
            (CasterReasons::MOVED, "moved"),
            (CasterReasons::SKINNED, "skinned"),
            (CasterReasons::MORPH, "morph"),
            (CasterReasons::WIND, "wind"),
            (CasterReasons::PRESENTATION_SIM, "presentationSim"),
            (CasterReasons::FOLIAGE_BEND, "foliageBend"),
            (CasterReasons::LOD_CHANGED, "lodChanged"),
            (CasterReasons::GLOBAL_WIND_BUCKET, "globalWindBucket"),
            (CasterReasons::STATIC_FULL_REDRAW, "staticFullRedraw"),
            (CasterReasons::CUSTOM_MATERIAL, "customMaterial"),
            (CasterReasons::UNKNOWN, "unknown"),
        ];
        let mut out = Vec::new();
        for &(bit, label) in TABLE {
            if self.0 & bit.0 != 0 {
                out.push(label);
            }
        }
        if out.is_empty() {
            out.push("unknown");
        }
        out
    }
}

/// World-space axis-aligned bounding box.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoundsAabb {
    pub min: [f32; 3],
    pub max: [f32; 3],
}

impl Default for BoundsAabb {
    fn default() -> Self {
        Self::empty()
    }
}

impl BoundsAabb {
    pub const fn empty() -> Self {
        Self {
            min: [f32::INFINITY; 3],
            max: [f32::NEG_INFINITY; 3],
        }
    }

    pub fn from_min_max(min: [f32; 3], max: [f32; 3]) -> Self {
        Self { min, max }
    }

    pub fn from_sphere(center: [f32; 3], radius: f32) -> Self {
        let r = radius.max(0.0);
        Self {
            min: [center[0] - r, center[1] - r, center[2] - r],
            max: [center[0] + r, center[1] + r, center[2] + r],
        }
    }

    pub fn is_valid(self) -> bool {
        self.min.iter().all(|v| v.is_finite())
            && self.max.iter().all(|v| v.is_finite())
            && self.min[0] <= self.max[0]
            && self.min[1] <= self.max[1]
            && self.min[2] <= self.max[2]
    }

    pub fn union_point(&mut self, p: [f32; 3]) {
        if !p.iter().all(|v| v.is_finite()) {
            return;
        }
        for i in 0..3 {
            self.min[i] = self.min[i].min(p[i]);
            self.max[i] = self.max[i].max(p[i]);
        }
    }

    pub fn union(&mut self, other: Self) {
        if !other.is_valid() {
            return;
        }
        for i in 0..3 {
            self.min[i] = self.min[i].min(other.min[i]);
            self.max[i] = self.max[i].max(other.max[i]);
        }
    }

    pub fn to_json(self) -> Value {
        json!({ "min": self.min, "max": self.max })
    }
}

/// Filter selecting one or more shadow caster rows for 3D bounds highlighting.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct HighlightFilter {
    pub row_id: Option<String>,
    pub cascade: Option<String>,
    pub asset: Option<String>,
    pub lod: Option<String>,
    pub bucket: Option<String>,
}

impl HighlightFilter {
    pub fn is_empty(&self) -> bool {
        self.row_id.is_none()
            && self.cascade.is_none()
            && self.asset.is_none()
            && self.lod.is_none()
            && self.bucket.is_none()
    }

    pub fn matches(&self, cascade_name: &str, row: &CasterRow) -> bool {
        if let Some(id) = &self.row_id
            && row.row_id != *id
        {
            return false;
        }
        if let Some(c) = &self.cascade
            && cascade_name != c
        {
            return false;
        }
        if let Some(a) = &self.asset
            && row.asset != *a
        {
            return false;
        }
        if let Some(l) = &self.lod
            && row.lod.as_str() != l
        {
            return false;
        }
        if let Some(b) = &self.bucket
            && row.bucket.as_str() != b
        {
            return false;
        }
        true
    }
}

/// Raw per-piece or per-placement shadow submission collected during extraction/commit.
#[derive(Clone, Debug)]
pub struct RawCasterSubmission {
    pub cascade: usize,
    pub source: CasterSource,
    pub asset: String,
    pub lod: CasterLod,
    pub bucket: CasterBucket,
    /// Stable logical instance key within `(cascade, source, asset, lod, bucket)` so
    /// multi-piece visual models count as one instance with a unioned instance AABB.
    pub instance_key: u64,
    /// Draw-batch key so distinct keys count exact GPU instanced draw calls.
    pub draw_key: u64,
    pub triangles: usize,
    pub bounds: BoundsAabb,
    pub reasons: CasterReasons,
    pub entity: Option<String>,
    pub tag: Option<u32>,
}

/// Ranked attribution row for one `(cascade, source, asset, lod, bucket)` group.
#[derive(Clone, Debug)]
pub struct CasterRow {
    pub row_id: String,
    pub cascade: &'static str,
    pub source: CasterSource,
    pub asset: String,
    pub lod: CasterLod,
    pub bucket: CasterBucket,
    pub instance_count: usize,
    pub draw_count: usize,
    pub submitted_triangles: usize,
    pub cascade_share: f64,
    pub reasons: Vec<&'static str>,
    pub entities: Vec<String>,
    pub tags: Vec<u32>,
    pub union_bounds: Option<BoundsAabb>,
    pub instance_bounds: Vec<BoundsAabb>,
    pub bounds_truncated: bool,
}

impl CasterRow {
    pub fn to_json(&self) -> Value {
        json!({
            "rowId": self.row_id,
            "cascade": self.cascade,
            "source": self.source.as_str(),
            "asset": self.asset,
            "lod": self.lod.as_str(),
            "bucket": self.bucket.as_str(),
            "instanceCount": self.instance_count,
            "drawCount": self.draw_count,
            "submittedTriangles": self.submitted_triangles,
            "cascadeShare": (self.cascade_share * 10000.0).round() / 10000.0,
            "reasons": self.reasons,
            "entities": self.entities,
            "tags": self.tags,
            "bounds": self.union_bounds.map(BoundsAabb::to_json),
            "instanceBoundsCount": self.instance_bounds.len(),
            "boundsTruncated": self.bounds_truncated,
        })
    }
}

/// Attribution summary and ranked caster rows for one sun shadow cascade.
#[derive(Clone, Debug)]
pub struct CascadeAttribution {
    pub index: usize,
    pub name: &'static str,
    pub action: &'static str,
    pub redrawn: bool,
    pub static_drawn: bool,
    pub dynamic_drawn: bool,
    pub refresh_reasons: Vec<&'static str>,
    pub gpu_ms: Option<f32>,
    pub gpu_timing_frame: Option<u32>,
    pub submitted_triangles: usize,
    pub static_triangles: usize,
    pub dynamic_triangles: usize,
    pub draw_count: usize,
    pub instance_count: usize,
    pub rows: Vec<CasterRow>,
}

impl CascadeAttribution {
    pub fn to_json(&self) -> Value {
        json!({
            "index": self.index,
            "name": self.name,
            "action": self.action,
            "redrawn": self.redrawn,
            "staticDrawn": self.static_drawn,
            "dynamicDrawn": self.dynamic_drawn,
            "refreshReasons": self.refresh_reasons,
            "gpuMs": self.gpu_ms,
            "gpuTimingFrame": self.gpu_timing_frame,
            "submittedTriangles": self.submitted_triangles,
            "staticTriangles": self.static_triangles,
            "dynamicTriangles": self.dynamic_triangles,
            "drawCount": self.draw_count,
            "instanceCount": self.instance_count,
            "rows": self.rows.iter().map(CasterRow::to_json).collect::<Vec<_>>(),
        })
    }
}

/// Renderer-side triangle totals used to reconcile attributed submissions 1:1.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RendererShadowTotals {
    pub visuals: usize,
    pub instances: usize,
    pub static_mesh: usize,
}

impl RendererShadowTotals {
    pub const fn total(self) -> usize {
        self.visuals + self.instances + self.static_mesh
    }
}

/// Explicit 1:1 reconciliation between attributed rows and renderer draw totals.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reconciliation {
    pub attributed_total_triangles: usize,
    pub renderer_total_triangles: usize,
    pub visuals_attributed_triangles: usize,
    pub visuals_renderer_triangles: usize,
    pub instances_attributed_triangles: usize,
    pub instances_renderer_triangles: usize,
    pub static_mesh_attributed_triangles: usize,
    pub static_mesh_renderer_triangles: usize,
    pub delta_triangles: i64,
    pub reconciles: bool,
}

impl Reconciliation {
    pub fn to_json(&self) -> Value {
        json!({
            "attributedTotalTriangles": self.attributed_total_triangles,
            "rendererTotalTriangles": self.renderer_total_triangles,
            "visualsAttributedTriangles": self.visuals_attributed_triangles,
            "visualsRendererTriangles": self.visuals_renderer_triangles,
            "instancesAttributedTriangles": self.instances_attributed_triangles,
            "instancesRendererTriangles": self.instances_renderer_triangles,
            "staticMeshAttributedTriangles": self.static_mesh_attributed_triangles,
            "staticMeshRendererTriangles": self.static_mesh_renderer_triangles,
            "deltaTriangles": self.delta_triangles,
            "reconciles": self.reconciles,
        })
    }
}

/// Complete sampled-frame sun shadow attribution snapshot across all five cascades.
#[derive(Clone, Debug)]
pub struct ShadowAttribution {
    pub frame: u32,
    pub tick: u32,
    pub wind_active: bool,
    pub cascades: Vec<CascadeAttribution>,
    pub total_submitted_triangles: usize,
    pub total_static_triangles: usize,
    pub total_dynamic_triangles: usize,
    pub reconciliation: Reconciliation,
}

struct RowAccumulator {
    triangles: usize,
    reasons: CasterReasons,
    instances: HashMap<u64, BoundsAabb>,
    instance_order: Vec<u64>,
    draws: BTreeSet<u64>,
    entities: BTreeSet<String>,
    tags: BTreeSet<u32>,
    union_bounds: BoundsAabb,
}

impl Default for RowAccumulator {
    fn default() -> Self {
        Self {
            triangles: 0,
            reasons: CasterReasons::EMPTY,
            instances: HashMap::new(),
            instance_order: Vec::new(),
            draws: BTreeSet::new(),
            entities: BTreeSet::new(),
            tags: BTreeSet::new(),
            union_bounds: BoundsAabb::empty(),
        }
    }
}

impl ShadowAttribution {
    #[allow(clippy::too_many_arguments)]
    pub fn build(
        frame: u32,
        tick: u32,
        wind_active: bool,
        actions: [Action; CASCADES],
        reasons: &[Vec<RefreshReason>; CASCADES],
        timings: [Option<(u32, f32)>; CASCADES],
        submissions: Vec<RawCasterSubmission>,
        renderer_totals: RendererShadowTotals,
    ) -> Self {
        let mut grouped: [BTreeMap<(CasterSource, String, CasterLod, CasterBucket), RowAccumulator>; CASCADES] =
            std::array::from_fn(|_| BTreeMap::new());
        let mut source_totals = RendererShadowTotals::default();

        for sub in submissions {
            if sub.cascade >= CASCADES || sub.triangles == 0 {
                continue;
            }
            match sub.source {
                CasterSource::Visual => source_totals.visuals += sub.triangles,
                CasterSource::Prototype => source_totals.instances += sub.triangles,
                CasterSource::StaticMesh => source_totals.static_mesh += sub.triangles,
            }
            let key = (sub.source, sub.asset, sub.lod, sub.bucket);
            let acc = grouped[sub.cascade].entry(key).or_default();
            acc.triangles += sub.triangles;
            acc.reasons.insert(sub.reasons);
            acc.draws.insert(sub.draw_key);
            acc.union_bounds.union(sub.bounds);
            match acc.instances.get_mut(&sub.instance_key) {
                Some(existing) => existing.union(sub.bounds),
                None => {
                    acc.instances.insert(sub.instance_key, sub.bounds);
                    acc.instance_order.push(sub.instance_key);
                }
            }
            if let Some(entity) = sub.entity
                && acc.entities.len() < MAX_ROW_ENTITIES
            {
                acc.entities.insert(entity);
            }
            if let Some(tag) = sub.tag
                && tag != 0
                && acc.tags.len() < MAX_ROW_ENTITIES
            {
                acc.tags.insert(tag);
            }
        }

        let mut cascades = Vec::with_capacity(CASCADES);
        let mut total_submitted = 0usize;
        let mut total_static = 0usize;
        let mut total_dynamic = 0usize;

        for k in 0..CASCADES {
            let name = NAMES[k];
            let action = actions[k];
            let mut cascade_triangles = 0usize;
            let mut static_triangles = 0usize;
            let mut dynamic_triangles = 0usize;
            let mut cascade_instances = 0usize;
            let mut cascade_draws = 0usize;
            let mut has_static_mesh_draw = false;
            let mut rows = Vec::with_capacity(grouped[k].len());

            for ((source, asset, lod, bucket), acc) in std::mem::take(&mut grouped[k]) {
                cascade_triangles += acc.triangles;
                match bucket {
                    CasterBucket::Static => static_triangles += acc.triangles,
                    CasterBucket::Dynamic => dynamic_triangles += acc.triangles,
                }
                let instance_count = acc.instances.len();
                let draw_count = acc.draws.len().max(1);
                cascade_instances += instance_count;
                if source == CasterSource::StaticMesh {
                    has_static_mesh_draw = true;
                } else {
                    cascade_draws += draw_count;
                }
                let bounds_truncated = acc.instance_order.len() > MAX_INSTANCE_BOUNDS;
                let instance_bounds = acc
                    .instance_order
                    .into_iter()
                    .take(MAX_INSTANCE_BOUNDS)
                    .filter_map(|id| acc.instances.get(&id).copied().filter(|b| b.is_valid()))
                    .collect();
                let row_id = format!(
                    "{name}:{}:{asset}:{}:{}",
                    source.as_str(),
                    lod.as_str(),
                    bucket.as_str()
                );
                rows.push(CasterRow {
                    row_id,
                    cascade: name,
                    source,
                    asset,
                    lod,
                    bucket,
                    instance_count,
                    draw_count,
                    submitted_triangles: acc.triangles,
                    cascade_share: 0.0,
                    reasons: acc.reasons.labels(),
                    entities: acc.entities.into_iter().collect(),
                    tags: acc.tags.into_iter().collect(),
                    union_bounds: acc.union_bounds.is_valid().then_some(acc.union_bounds),
                    instance_bounds,
                    bounds_truncated,
                });
            }
            if has_static_mesh_draw {
                cascade_draws += 1;
            }
            if cascade_triangles > 0 {
                for row in &mut rows {
                    row.cascade_share = row.submitted_triangles as f64 / cascade_triangles as f64;
                }
            }
            rows.sort_by(|a, b| {
                b.submitted_triangles
                    .cmp(&a.submitted_triangles)
                    .then_with(|| b.instance_count.cmp(&a.instance_count))
                    .then_with(|| a.row_id.cmp(&b.row_id))
            });

            let mut refresh_reasons: Vec<&'static str> =
                reasons[k].iter().map(|r| r.as_str()).collect();
            if refresh_reasons.is_empty() {
                refresh_reasons.push(RefreshReason::Unknown.as_str());
            }
            let (gpu_timing_frame, gpu_ms) = match timings[k] {
                Some((f, ms)) => (Some(f), Some(ms)),
                None => (None, None),
            };
            total_submitted += cascade_triangles;
            total_static += static_triangles;
            total_dynamic += dynamic_triangles;
            cascades.push(CascadeAttribution {
                index: k,
                name,
                action: action.name(),
                redrawn: action != Action::Skip,
                static_drawn: action.draws_static(),
                dynamic_drawn: action.draws_dynamic(),
                refresh_reasons,
                gpu_ms,
                gpu_timing_frame,
                submitted_triangles: cascade_triangles,
                static_triangles,
                dynamic_triangles,
                draw_count: cascade_draws,
                instance_count: cascade_instances,
                rows,
            });
        }

        let attributed_total = source_totals.total();
        let renderer_total = renderer_totals.total();
        let reconciles = attributed_total == renderer_total
            && source_totals.visuals == renderer_totals.visuals
            && source_totals.instances == renderer_totals.instances
            && source_totals.static_mesh == renderer_totals.static_mesh;

        Self {
            frame,
            tick,
            wind_active,
            cascades,
            total_submitted_triangles: total_submitted,
            total_static_triangles: total_static,
            total_dynamic_triangles: total_dynamic,
            reconciliation: Reconciliation {
                attributed_total_triangles: attributed_total,
                renderer_total_triangles: renderer_total,
                visuals_attributed_triangles: source_totals.visuals,
                visuals_renderer_triangles: renderer_totals.visuals,
                instances_attributed_triangles: source_totals.instances,
                instances_renderer_triangles: renderer_totals.instances,
                static_mesh_attributed_triangles: source_totals.static_mesh,
                static_mesh_renderer_triangles: renderer_totals.static_mesh,
                delta_triangles: attributed_total as i64 - renderer_total as i64,
                reconciles,
            },
        }
    }

    pub fn to_json(&self, frozen: bool) -> Value {
        json!({
            "frame": self.frame,
            "tick": self.tick,
            "frozen": frozen,
            "windActive": self.wind_active,
            "metricNote": METRIC_NOTE,
            "totalSubmittedTriangles": self.total_submitted_triangles,
            "totalStaticTriangles": self.total_static_triangles,
            "totalDynamicTriangles": self.total_dynamic_triangles,
            "reconciliation": self.reconciliation.to_json(),
            "cascades": self.cascades.iter().map(CascadeAttribution::to_json).collect::<Vec<_>>(),
        })
    }

    /// World-space AABBs and buckets matching `filter` for 3D shadow caster overlay rendering.
    /// When `filter` is `None` or empty, returns bounds for all submitted rows across cascades.
    pub fn matching_bounds(
        &self,
        filter: Option<&HighlightFilter>,
    ) -> Vec<(BoundsAabb, CasterBucket)> {
        let active_filter = filter.filter(|f| !f.is_empty());
        let mut out = Vec::new();
        for cascade in &self.cascades {
            for row in &cascade.rows {
                if let Some(f) = active_filter
                    && !f.matches(cascade.name, row)
                {
                    continue;
                }
                if !row.instance_bounds.is_empty() {
                    for &b in &row.instance_bounds {
                        out.push((b, row.bucket));
                    }
                } else if let Some(u) = row.union_bounds {
                    out.push((u, row.bucket));
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sub(
        cascade: usize,
        source: CasterSource,
        asset: &str,
        lod: CasterLod,
        bucket: CasterBucket,
        instance_key: u64,
        draw_key: u64,
        triangles: usize,
        bounds: BoundsAabb,
        reasons: CasterReasons,
    ) -> RawCasterSubmission {
        RawCasterSubmission {
            cascade,
            source,
            asset: asset.to_owned(),
            lod,
            bucket,
            instance_key,
            draw_key,
            triangles,
            bounds,
            reasons,
            entity: Some(format!("e_{instance_key}")),
            tag: Some(100 + instance_key as u32),
        }
    }

    #[test]
    fn groups_ranks_deduplicates_instances_and_reconciles() {
        let b1 = BoundsAabb::from_min_max([0.0, 0.0, 0.0], [1.0, 2.0, 1.0]);
        let b2 = BoundsAabb::from_min_max([0.0, 2.0, 0.0], [1.0, 4.0, 1.0]);
        let b3 = BoundsAabb::from_min_max([5.0, 0.0, 5.0], [6.0, 3.0, 6.0]);
        let subs = vec![
            // Two pieces of the same tree instance (instance_key = 1) -> 1 instance, unioned bounds, summed tris
            sub(0, CasterSource::Visual, "oak_tree", CasterLod::Fine, CasterBucket::Static, 1, 10, 400, b1, CasterReasons::STATIC_FULL_REDRAW),
            sub(0, CasterSource::Visual, "oak_tree", CasterLod::Fine, CasterBucket::Static, 1, 20, 600, b2, CasterReasons::STATIC_FULL_REDRAW),
            // Second tree instance (instance_key = 2) sharing piece draws
            sub(0, CasterSource::Visual, "oak_tree", CasterLod::Fine, CasterBucket::Static, 2, 10, 400, b3, CasterReasons::STATIC_FULL_REDRAW),
            // Moving door in dynamic bucket with fewer triangles -> ranked second
            sub(0, CasterSource::Visual, "door", CasterLod::Coarse, CasterBucket::Dynamic, 3, 30, 120, b3, CasterReasons::MOVED),
            // Unknown reason stays explicitly "unknown"
            sub(1, CasterSource::Prototype, "pine", CasterLod::Coarse, CasterBucket::Dynamic, 4, 40, 250, b1, CasterReasons::EMPTY),
        ];

        let actions = [Action::Full, Action::ComposeOverStatic, Action::Skip, Action::Skip, Action::Skip];
        let reasons = [
            vec![RefreshReason::CameraMoved],
            vec![],
            vec![RefreshReason::CadenceHold],
            vec![RefreshReason::CadenceHold],
            vec![RefreshReason::Disabled],
        ];
        let timings = [Some((12, 0.85)), None, None, None, None];
        let totals = RendererShadowTotals { visuals: 1520, instances: 250, static_mesh: 0 };

        let attr = ShadowAttribution::build(12, 40, false, actions, &reasons, timings, subs, totals);
        assert!(attr.reconciliation.reconciles);
        assert_eq!(attr.reconciliation.delta_triangles, 0);
        assert_eq!(attr.total_submitted_triangles, 1770);
        assert_eq!(attr.total_static_triangles, 1400);
        assert_eq!(attr.total_dynamic_triangles, 370);

        let near = &attr.cascades[0];
        assert_eq!(near.rows.len(), 2);
        assert_eq!(near.rows[0].asset, "oak_tree");
        assert_eq!(near.rows[0].instance_count, 2);
        assert_eq!(near.rows[0].draw_count, 2);
        assert_eq!(near.rows[0].submitted_triangles, 1400);
        assert_eq!(near.rows[0].instance_bounds.len(), 2);
        // Instance 1 unioned b1 and b2
        assert_eq!(near.rows[0].instance_bounds[0], BoundsAabb::from_min_max([0.0, 0.0, 0.0], [1.0, 4.0, 1.0]));
        assert_eq!(near.rows[1].asset, "door");
        assert_eq!(near.rows[1].bucket, CasterBucket::Dynamic);
        assert_eq!(near.rows[1].reasons, vec!["moved"]);
        assert_eq!(near.gpu_ms, Some(0.85));

        // Empty cascade reasons and empty caster reasons stay "unknown"
        let far = &attr.cascades[1];
        assert_eq!(far.refresh_reasons, vec!["unknown"]);
        assert_eq!(far.rows[0].reasons, vec!["unknown"]);

        // Highlight filter selects exact row bounds
        let filter = HighlightFilter { row_id: Some(near.rows[1].row_id.clone()), ..Default::default() };
        let bounds = attr.matching_bounds(Some(&filter));
        assert_eq!(bounds, vec![(b3, CasterBucket::Dynamic)]);
    }

    #[test]
    fn detects_reconciliation_mismatch() {
        let b = BoundsAabb::from_min_max([0.0; 3], [1.0; 3]);
        let subs = vec![sub(0, CasterSource::Visual, "box", CasterLod::Coarse, CasterBucket::Static, 1, 1, 100, b, CasterReasons::STATIC_FULL_REDRAW)];
        let actions = [Action::Full, Action::Skip, Action::Skip, Action::Skip, Action::Skip];
        let reasons = std::array::from_fn(|_| vec![RefreshReason::ColdStart]);
        let totals = RendererShadowTotals { visuals: 105, instances: 0, static_mesh: 0 };
        let attr = ShadowAttribution::build(1, 0, false, actions, &reasons, [None; CASCADES], subs, totals);
        assert!(!attr.reconciliation.reconciles);
        assert_eq!(attr.reconciliation.delta_triangles, -5);
    }
}
