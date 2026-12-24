//! Content-addressed modifier-prefix caching and spatial mesh partition indexing.
//!
//! Editing a downstream modifier (for example tweaking a `Road`, `Cave`, or
//! `Weights` rule) keeps identical prefix hashes for all earlier stages so
//! upstream landforms and GPU erosion results can be reused without re-running.

use crate::schema::{RegionShape, SpatialAnchor, TerrainBounds, TerrainModifier, TerrainSpec};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Discrete 2D partition coordinate `[px, pz]` covering one spatial chunk.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PartitionCoord {
    pub x: u32,
    pub z: u32,
}

/// Partition layout computed deterministically from `TerrainSpec.bounds` & `partition_size`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PartitionGrid {
    pub origin: [f32; 2],
    pub partition_size: f32,
    pub cols: u32,
    pub rows: u32,
}

impl PartitionGrid {
    pub fn from_spec(spec: &TerrainSpec) -> Self {
        let cols = (spec.bounds.width() / spec.partition_size).ceil().max(1.0) as u32;
        let rows = (spec.bounds.depth() / spec.partition_size).ceil().max(1.0) as u32;
        Self {
            origin: spec.bounds.min,
            partition_size: spec.partition_size,
            cols,
            rows,
        }
    }

    pub fn total(&self) -> u32 {
        self.cols * self.rows
    }

    pub fn all_coords(&self) -> Vec<PartitionCoord> {
        let mut out = Vec::with_capacity(self.total() as usize);
        for z in 0..self.rows {
            for x in 0..self.cols {
                out.push(PartitionCoord { x, z });
            }
        }
        out
    }

    /// World XZ bounds `[min, max]` of partition `coord`, clamped to `world_bounds`.
    pub fn partition_bounds(
        &self,
        coord: PartitionCoord,
        world_bounds: TerrainBounds,
    ) -> ([f32; 2], [f32; 2]) {
        let min_x = self.origin[0] + coord.x as f32 * self.partition_size;
        let min_z = self.origin[1] + coord.z as f32 * self.partition_size;
        let max_x = (min_x + self.partition_size).min(world_bounds.max[0]);
        let max_z = (min_z + self.partition_size).min(world_bounds.max[1]);
        ([min_x, min_z], [max_x, max_z])
    }

    /// Return all partition coordinates overlapping the XZ AABB `[lo, hi]` padded by `margin`.
    pub fn overlapping_xz(&self, lo: [f32; 2], hi: [f32; 2], margin: f32) -> Vec<PartitionCoord> {
        let min_x = ((lo[0] - margin - self.origin[0]) / self.partition_size).floor() as i64;
        let min_z = ((lo[1] - margin - self.origin[1]) / self.partition_size).floor() as i64;
        let max_x = ((hi[0] + margin - self.origin[0]) / self.partition_size).floor() as i64;
        let max_z = ((hi[1] + margin - self.origin[1]) / self.partition_size).floor() as i64;
        let x0 = min_x.clamp(0, self.cols as i64 - 1) as u32;
        let z0 = min_z.clamp(0, self.rows as i64 - 1) as u32;
        let x1 = max_x.clamp(0, self.cols as i64 - 1) as u32;
        let z1 = max_z.clamp(0, self.rows as i64 - 1) as u32;
        if max_x < 0 || max_z < 0 || min_x >= self.cols as i64 || min_z >= self.rows as i64 {
            return vec![];
        }
        let mut out = Vec::new();
        for z in z0..=z1 {
            for x in x0..=x1 {
                out.push(PartitionCoord { x, z });
            }
        }
        out
    }
}

/// Deterministic content hashes for the base spec and each cumulative modifier prefix.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrefixDigests {
    pub base: String,
    pub stages: Vec<String>,
    pub final_digest: String,
}

impl PrefixDigests {
    pub fn compute(spec: &TerrainSpec) -> Self {
        let base_payload = serde_json::json!({
            "schema": 1,
            "id": spec.id,
            "seed": spec.seed,
            "bounds": spec.bounds,
            "partitionSize": spec.partition_size,
            "resolution": spec.resolution,
            "materials": spec.materials,
            "regions": spec.regions,
            "collision": spec.collision,
        });
        let mut running = blake3::hash(base_payload.to_string().as_bytes());
        let base = running.to_hex().to_string();

        let mut stages = Vec::with_capacity(spec.modifiers.len());
        for modifier in &spec.modifiers {
            let mut hasher = blake3::Hasher::new();
            hasher.update(running.as_bytes());
            let bytes = serde_json::to_vec(modifier).expect("TerrainModifier serialization");
            hasher.update(&(bytes.len() as u64).to_le_bytes());
            hasher.update(&bytes);
            running = hasher.finalize();
            stages.push(running.to_hex().to_string());
        }
        let final_digest = running.to_hex().to_string();
        Self {
            base,
            stages,
            final_digest,
        }
    }

    /// Count how many leading modifiers are bit-identical with an earlier build's digests.
    pub fn reusable_prefix_len(&self, previous: &Self) -> usize {
        if self.base != previous.base {
            return 0;
        }
        self.stages
            .iter()
            .zip(previous.stages.iter())
            .take_while(|(a, b)| a == b)
            .count()
    }
}

/// Determine which spatial partitions a single modifier touches (for dirty-chunk updates
/// and narrow-band 3D SDF allocation).
pub fn modifier_partitions(
    spec: &TerrainSpec,
    grid: &PartitionGrid,
    modifier: &TerrainModifier,
) -> Vec<PartitionCoord> {
    let region_bounds = |name: &Option<String>| -> Option<([f32; 2], [f32; 2], f32)> {
        let r = spec.region(name.as_deref()?)?;
        let (lo, hi) = r.shape.aabb_xz();
        Some((lo, hi, r.falloff))
    };

    match modifier {
        TerrainModifier::Landform(lf) => match region_bounds(&lf.region) {
            Some((lo, hi, margin)) => grid.overlapping_xz(lo, hi, margin),
            None => grid.all_coords(),
        },
        TerrainModifier::Erosion(er) => match region_bounds(&er.region) {
            Some((lo, hi, margin)) => grid.overlapping_xz(lo, hi, margin + 8.0),
            None => grid.all_coords(),
        },
        TerrainModifier::Pad(pad) => {
            if let Some(shape) = &pad.shape {
                let (lo, hi) = shape.aabb_xz();
                grid.overlapping_xz(lo, hi, pad.skirt_width + 2.0)
            } else if let Some((lo, hi, margin)) = region_bounds(&pad.region) {
                grid.overlapping_xz(lo, hi, margin.max(pad.skirt_width) + 2.0)
            } else {
                grid.all_coords()
            }
        }
        TerrainModifier::Road(road) => {
            // Auto-switchback routes can traverse between anchors; conservatively cover
            // the bounding box of anchors + waypoints padded by margin when not global.
            let mut pts = road.waypoints.clone();
            for anchor in [&road.from, &road.to] {
                match anchor {
                    SpatialAnchor::Point(p) => pts.push(*p),
                    SpatialAnchor::Named(name) => {
                        if let Some(r) = spec.region(name) {
                            pts.push(r.shape.center_xz());
                        } else if let Some(pad_center) = find_pad_center(spec, name) {
                            pts.push(pad_center);
                        }
                    }
                }
            }
            if pts.len() < 2 {
                return grid.all_coords();
            }
            let (lo, hi) = points_aabb_2d(&pts);
            let switchback_pad = if road.auto_switchback { 64.0 } else { 0.0 };
            grid.overlapping_xz(lo, hi, road.width + road.clearance_margin + switchback_pad)
        }
        TerrainModifier::River(river) => match &river.source {
            crate::schema::RiverSource::AutoFlow { .. } => grid.all_coords(),
            crate::schema::RiverSource::Spline { points } => {
                let (lo, hi) = points_aabb_2d(points);
                grid.overlapping_xz(lo, hi, river.width + river.depth * 2.0 + 4.0)
            }
        },
        TerrainModifier::Lake(lake) => {
            if let Some(shape) = &lake.shape {
                let (lo, hi) = shape.aabb_xz();
                grid.overlapping_xz(lo, hi, lake.depth * 2.0 + 4.0)
            } else if let Some((lo, hi, margin)) = region_bounds(&lake.region) {
                grid.overlapping_xz(lo, hi, margin + lake.depth * 2.0 + 4.0)
            } else {
                grid.all_coords()
            }
        }
        TerrainModifier::Cave(cave) => {
            let max_r = cave
                .radii
                .iter()
                .copied()
                .fold(cave.radius, f32::max);
            let pts: Vec<[f32; 2]> = cave.points.iter().map(|p| [p[0], p[2]]).collect();
            let (lo, hi) = points_aabb_2d(&pts);
            grid.overlapping_xz(lo, hi, max_r + cave.roughness_amplitude + 4.0)
        }
        TerrainModifier::Arch(arch) => {
            let pts = [[arch.start[0], arch.start[2]], [arch.end[0], arch.end[2]]];
            let (lo, hi) = points_aabb_2d(&pts);
            grid.overlapping_xz(
                lo,
                hi,
                arch.width + arch.thickness + arch.roughness_amplitude + 4.0,
            )
        }
        TerrainModifier::Overhang(ov) => {
            let (lo, hi) = points_aabb_2d(&ov.points);
            grid.overlapping_xz(
                lo,
                hi,
                ov.depth + ov.lip_thickness + ov.roughness_amplitude + 4.0,
            )
        }
        TerrainModifier::Boolean(b) => {
            let reach = b.size[0].max(b.size[1]).max(b.size[2]) + b.smooth_k + 4.0;
            let c = [b.center[0], b.center[2]];
            grid.overlapping_xz(c, c, reach)
        }
        TerrainModifier::Noise3d(n) => match region_bounds(&n.region) {
            Some((lo, hi, margin)) => grid.overlapping_xz(lo, hi, margin + n.amplitude + 2.0),
            None => grid.all_coords(),
        },
        TerrainModifier::Remesh(rm) => match region_bounds(&rm.region) {
            Some((lo, hi, margin)) => grid.overlapping_xz(lo, hi, margin),
            None => grid.all_coords(),
        },
        TerrainModifier::Weights(_) => grid.all_coords(),
        TerrainModifier::Paint(pt) => {
            let (lo, hi) = points_aabb_2d(&pt.points);
            grid.overlapping_xz(lo, hi, pt.radius + 2.0)
        }
    }
}

/// Compute the set of spatial partitions that require narrow-band 3D SDF meshing.
pub fn volumetric_partitions(spec: &TerrainSpec, grid: &PartitionGrid) -> BTreeSet<PartitionCoord> {
    let mut set = BTreeSet::new();
    for modifier in &spec.modifiers {
        if modifier.is_volumetric_3d() {
            for coord in modifier_partitions(spec, grid, modifier) {
                set.insert(coord);
            }
        }
    }
    set
}

/// Summary plan returned by `terrain.plan` (preflight cost, prefix digests, partition classification).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerrainPlan {
    pub id: String,
    pub grid: PartitionGrid,
    pub total_partitions: u32,
    pub volumetric_partitions: usize,
    pub projected_partitions: usize,
    pub digests: PrefixDigests,
    pub reusable_prefix: usize,
    pub dirty_partitions: usize,
    pub modifier_counts: BTreeMap<String, usize>,
}

impl TerrainPlan {
    pub fn build(spec: &TerrainSpec, previous: Option<&PrefixDigests>) -> Self {
        let grid = PartitionGrid::from_spec(spec);
        let digests = PrefixDigests::compute(spec);
        let reusable_prefix = previous.map_or(0, |prev| digests.reusable_prefix_len(prev));
        let volumetric = volumetric_partitions(spec, &grid);
        let total = grid.total();

        let dirty_partitions = if previous.is_none() || digests.base != previous.unwrap().base {
            total as usize
        } else {
            let mut dirty = BTreeSet::new();
            for m in spec.modifiers.iter().skip(reusable_prefix) {
                for c in modifier_partitions(spec, &grid, m) {
                    dirty.insert(c);
                }
            }
            dirty.len()
        };

        let mut modifier_counts = BTreeMap::new();
        for m in &spec.modifiers {
            *modifier_counts
                .entry(m.kind_name().to_string())
                .or_insert(0) += 1;
        }

        Self {
            id: spec.id.clone(),
            grid,
            total_partitions: total,
            volumetric_partitions: volumetric.len(),
            projected_partitions: (total as usize).saturating_sub(volumetric.len()),
            digests,
            reusable_prefix,
            dirty_partitions,
            modifier_counts,
        }
    }
}

fn find_pad_center(spec: &TerrainSpec, id: &str) -> Option<[f32; 2]> {
    for m in &spec.modifiers {
        if let TerrainModifier::Pad(pad) = m
            && pad.id == id
        {
            if let Some(shape) = &pad.shape {
                return Some(shape.center_xz());
            }
            if let Some(r) = pad.region.as_deref().and_then(|rid| spec.region(rid)) {
                return Some(r.shape.center_xz());
            }
        }
    }
    None
}

fn points_aabb_2d(points: &[[f32; 2]]) -> ([f32; 2], [f32; 2]) {
    let mut lo = [f32::INFINITY; 2];
    let mut hi = [f32::NEG_INFINITY; 2];
    for p in points {
        lo[0] = lo[0].min(p[0]);
        lo[1] = lo[1].min(p[1]);
        hi[0] = hi[0].max(p[0]);
        hi[1] = hi[1].max(p[1]);
    }
    if !lo[0].is_finite() {
        return ([0.0; 2], [0.0; 2]);
    }
    (lo, hi)
}

#[allow(dead_code)]
fn shape_bounds_hint(shape: &RegionShape) -> ([f32; 2], [f32; 2]) {
    shape.aabb_xz()
}
