//! Flat, declarative deterministic PCG graph over world geometry.
//! Pipeline stages (`sample` -> `filter` -> `transform` / `merge` -> `spawnPrefab`)
//! consume authored bounds, polygons, splines, terrain, water and scene space,
//! emitting deterministic placements for flat or nested Scene Graph prefabs.
use super::*;
use crate::r#gen::scatter::{
    SurfaceMaskFilter, SurfaceMaskReject, align_y_to_normal, clearance_sphere_center,
    effective_slope_deg, normalized_surface_normal, select_surface_hit_indices,
    select_surface_hits,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use world::{
    Landform, Project, Transform,
    physics::{PhysicsQuery, QueryFilter},
    terrain_surface::{self, TerrainSurfaceSample},
    valid_id,
};

pub const MAX_PCG_NODES: usize = 4096;
pub const MAX_PCG_POINTS: usize = 1_048_576;
pub const MAX_PCG_SPAWNS: usize = 262_144;

fn default_seed() -> u32 {
    42
}
fn default_attempts() -> u16 {
    8
}
fn default_true() -> bool {
    true
}
fn default_exclude_radius() -> f32 {
    2.0
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PcgPoint {
    pub slot: u32,
    pub variation: u32,
    pub transform: Transform,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(skip)]
    pub(crate) surface: Option<TerrainSurfaceSample>,
    #[serde(skip)]
    pub(crate) surface_mode: SurfaceMode,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SampleMode {
    #[default]
    Random,
    Grid,
    Terrain,
    Spline,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum PcgNode {
    Sample {
        id: String,
        #[serde(default)]
        mode: SampleMode,
        #[serde(default)]
        bounds: Option<Footprint>,
        #[serde(default)]
        regions: Vec<Region>,
        #[serde(default)]
        spline: Option<Curve>,
        #[serde(default)]
        count: Option<usize>,
        #[serde(default)]
        spacing: Option<f32>,
        #[serde(default = "default_attempts")]
        attempts: u16,
        #[serde(default = "default_true")]
        conform_terrain: bool,
        #[serde(default)]
        align_normal: bool,
        #[serde(default)]
        seed_offset: u32,
        #[serde(default)]
        tags: Vec<String>,
        #[serde(default, skip_serializing_if = "SurfaceMode::is_top")]
        surface_mode: SurfaceMode,
    },
    Filter {
        id: String,
        #[serde(default)]
        input: Option<String>,
        #[serde(default)]
        inputs: Vec<String>,
        #[serde(default)]
        max_slope_degrees: Option<f32>,
        #[serde(default)]
        min_slope_degrees: Option<f32>,
        #[serde(default)]
        height_range: Option<[f32; 2]>,
        #[serde(default)]
        max_water_depth: Option<f32>,
        #[serde(default)]
        clear_paths: bool,
        #[serde(default)]
        include_regions: Vec<Region>,
        #[serde(default)]
        exclude_regions: Vec<Region>,
        #[serde(default)]
        exclude_tags: Vec<String>,
        #[serde(default = "default_exclude_radius")]
        exclude_radius: f32,
        #[serde(default)]
        require_tags: Vec<String>,
        #[serde(default)]
        clearance: Option<f32>,
        #[serde(default)]
        filter: QueryFilter,
        #[serde(default)]
        density: Option<f32>,
        #[serde(default)]
        spacing: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        surface_mode: Option<SurfaceMode>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_flow: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_flow: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_wear: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_wear: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_sediment: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_talus: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_wetness: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_wetness: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cave_interior: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        overhang: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        terrain_material: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        terrain_region: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        avoid_roads: Option<bool>,
    },
    Transform {
        id: String,
        input: String,
        #[serde(default)]
        offset: [f32; 3],
        #[serde(default)]
        jitter_translation: [f32; 3],
        #[serde(default)]
        yaw_degrees: Option<[f32; 2]>,
        #[serde(default)]
        pitch_degrees: Option<[f32; 2]>,
        #[serde(default)]
        roll_degrees: Option<[f32; 2]>,
        #[serde(default)]
        scale: Option<[f32; 2]>,
        #[serde(default)]
        align_normal: bool,
        #[serde(default)]
        snap_terrain: bool,
        #[serde(default)]
        add_tags: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        surface_mode: Option<SurfaceMode>,
    },
    Merge {
        id: String,
        inputs: Vec<String>,
    },
    SpawnPrefab {
        id: String,
        input: String,
        prefab: String,
        #[serde(default)]
        overrides: BTreeMap<String, Value>,
        #[serde(default)]
        tags: Vec<String>,
        #[serde(default)]
        max_instances: Option<usize>,
    },
}

impl PcgNode {
    pub fn id(&self) -> &str {
        match self {
            Self::Sample { id, .. }
            | Self::Filter { id, .. }
            | Self::Transform { id, .. }
            | Self::Merge { id, .. }
            | Self::SpawnPrefab { id, .. } => id,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PcgGraph {
    #[serde(default = "default_seed")]
    pub seed: u32,
    pub nodes: Vec<PcgNode>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PcgSpawn {
    pub node_id: String,
    pub slot: u32,
    pub variation: u32,
    pub prefab: String,
    pub transform: Transform,
    pub overrides: BTreeMap<String, Value>,
    pub tags: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PcgNodeStats {
    pub input: usize,
    pub output: usize,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub rejected: BTreeMap<String, usize>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PcgResult {
    pub spawns: Vec<PcgSpawn>,
    pub stats: BTreeMap<String, PcgNodeStats>,
    pub bounds: Footprint,
    pub sink_count: usize,
}

fn node_seed(graph_seed: u32, node_id: &str, extra: u32) -> u32 {
    let hash = world::digest(node_id.as_bytes());
    let h = u32::from_str_radix(&hash[..8], 16).unwrap_or(1);
    world::mix(graph_seed ^ h ^ world::mix(extra))
}

fn bounds_of_regions(regions: &[Region]) -> Result<Footprint> {
    let mut min_x = f32::INFINITY;
    let mut min_z = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_z = f32::NEG_INFINITY;
    for r in regions {
        let poly = r.normalized()?;
        for &[x, z] in &poly.outer {
            min_x = min_x.min(x as f32);
            min_z = min_z.min(z as f32);
            max_x = max_x.max(x as f32);
            max_z = max_z.max(z as f32);
        }
    }
    if !(min_x.is_finite() && min_z.is_finite() && max_x > min_x && max_z > min_z) {
        return Err("PCG regions must enclose positive area".into());
    }
    Ok([min_x, min_z, max_x, max_z])
}

fn check_ordered_range(r: [f32; 2], lo: f32, hi: f32, label: &str) -> Result<()> {
    if !r[0].is_finite() || !r[1].is_finite() || r[0] < lo || r[1] > hi || r[0] > r[1] {
        return Err(format!("{label} must be an ordered finite range in [{lo}, {hi}]"));
    }
    Ok(())
}

fn nearest_hit_index(column: &[TerrainSurfaceSample], target_y: f32) -> Option<usize> {
    column
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| {
            (a.point[1] - target_y)
                .abs()
                .total_cmp(&(b.point[1] - target_y).abs())
        })
        .map(|(idx, _)| idx)
}

fn nearest_hit<'a>(hits: &[&'a TerrainSurfaceSample], target_y: f32) -> Option<&'a TerrainSurfaceSample> {
    hits.iter()
        .copied()
        .min_by(|a, b| {
            (a.point[1] - target_y)
                .abs()
                .total_cmp(&(b.point[1] - target_y).abs())
        })
}

impl PcgGraph {
    pub fn evaluate(
        &self,
        project: &Project,
        space: Option<&AuthoredSpace>,
    ) -> Result<PcgResult> {
        if self.nodes.is_empty() || self.nodes.len() > MAX_PCG_NODES {
            return Err(format!(
                "PCG graph requires 1–{MAX_PCG_NODES} nodes"
            ));
        }
        let terrain = project.game.terrain();
        terrain.validate()?;
        let use_mesh_terrain = terrain_surface::has_mesh_terrain(project);
        let physics = space.map(|s| &s.physics);
        let water = world::plugin::services::static_water_field(project, physics);

        let mut streams: BTreeMap<String, Vec<PcgPoint>> = BTreeMap::new();
        let mut seen = BTreeSet::new();
        let mut stats = BTreeMap::new();
        let mut spawns = Vec::new();
        let mut sink_count = 0usize;
        let mut min_x = f32::INFINITY;
        let mut min_z = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_z = f32::NEG_INFINITY;

        let mut include_bounds = |x: f32, z: f32| {
            min_x = min_x.min(x);
            min_z = min_z.min(z);
            max_x = max_x.max(x);
            max_z = max_z.max(z);
        };

        for node in &self.nodes {
            let nid = node.id();
            if !valid_id(nid) || !seen.insert(nid.to_string()) {
                return Err(format!("invalid or duplicate PCG node ID {nid}"));
            }
            match node {
                PcgNode::Sample {
                    id,
                    mode,
                    bounds,
                    regions,
                    spline,
                    count,
                    spacing,
                    attempts,
                    conform_terrain,
                    align_normal,
                    seed_offset,
                    tags,
                    surface_mode,
                } => {
                    let eff_mode = if spline.is_some() {
                        SampleMode::Spline
                    } else {
                        *mode
                    };
                    let mut pts = Vec::new();
                    let seed = node_seed(self.seed, id, *seed_offset);
                    let root_rng = RandomStream::new(RandomState {
                        seed,
                        stream: id.clone(),
                        cursor: 0,
                    })?;

                    if eff_mode == SampleMode::Spline {
                        let curve = spline
                            .as_ref()
                            .ok_or_else(|| format!("PCG sample {id}: spline mode requires a spline curve"))?;
                        let arc = curve.prepare(terrain)?;
                        let len = arc.length();
                        let n = match (*count, *spacing) {
                            (Some(n), _) => n,
                            (None, Some(sp)) if sp >= 0.05 => ((len / f64::from(sp)).floor() as usize + 1).min(MAX_PCG_POINTS),
                            _ => return Err(format!("PCG sample {id}: spline requires count or spacing >= 0.05")),
                        };
                        if !(1..=MAX_PCG_POINTS).contains(&n) {
                            return Err(format!("PCG sample {id}: count must be 1–{MAX_PCG_POINTS}"));
                        }
                        for i in 0..n {
                            let frac = if n == 1 {
                                0.5
                            } else if curve.closed {
                                i as f64 / n as f64
                            } else {
                                i as f64 / (n - 1) as f64
                            };
                            let sample = arc.at_distance(len * frac)?;
                            let mut pos = sample.position;
                            if use_mesh_terrain && *conform_terrain {
                                let column = terrain_surface::sample_column(project, pos[0], pos[2]);
                                let hits = select_surface_hits(&column, *surface_mode);
                                let Some(hit) = nearest_hit(&hits, pos[1]) else {
                                    continue;
                                };
                                pos[1] = hit.point[1];
                                let rot = if *align_normal {
                                    let normal = normalized_surface_normal(hit.normal);
                                    let up = DQuat::from_rotation_arc(DVec3::Y, normal);
                                    let base_q = glam::Quat::from_array(sample.rotation).as_dquat();
                                    (up * base_q).normalize().to_array().map(|v| canonical(v as f32))
                                } else {
                                    sample.rotation
                                };
                                include_bounds(pos[0], pos[2]);
                                pts.push(PcgPoint {
                                    slot: i as u32,
                                    variation: world::mix(seed ^ (i as u32).wrapping_mul(73856093)),
                                    transform: Transform {
                                        translation: pos,
                                        rotation: rot,
                                        scale: [1.; 3],
                                    },
                                    tags: tags.clone(),
                                    surface: Some(hit.clone()),
                                    surface_mode: *surface_mode,
                                });
                            } else {
                                if *conform_terrain && terrain.hole(pos[0], pos[2]) {
                                    continue;
                                }
                                if *conform_terrain && terrain.form != Landform::Void {
                                    pos[1] = terrain.height(pos[0], pos[2]);
                                }
                                let rot = if *align_normal && terrain.form != Landform::Void {
                                    let normal = terrain.normal(pos[0], pos[2]).as_dvec3().normalize();
                                    let up = DQuat::from_rotation_arc(DVec3::Y, normal);
                                    let base_q = glam::Quat::from_array(sample.rotation).as_dquat();
                                    (up * base_q).normalize().to_array().map(|v| canonical(v as f32))
                                } else {
                                    sample.rotation
                                };
                                include_bounds(pos[0], pos[2]);
                                pts.push(PcgPoint {
                                    slot: i as u32,
                                    variation: world::mix(seed ^ (i as u32).wrapping_mul(73856093)),
                                    transform: Transform {
                                        translation: pos,
                                        rotation: rot,
                                        scale: [1.; 3],
                                    },
                                    tags: tags.clone(),
                                    surface: None,
                                    surface_mode: *surface_mode,
                                });
                            }
                        }
                    } else {
                        let masks = regions
                            .iter()
                            .map(Region::normalized)
                            .collect::<Result<Vec<_>>>()?;
                        let rect = match bounds {
                            Some(b) => *b,
                            None if !regions.is_empty() => bounds_of_regions(regions)?,
                            None => return Err(format!("PCG sample {id}: supply bounds, regions or spline")),
                        };
                        let [x0, z0, x1, z1] = rect;
                        if !rect.iter().all(|v| v.is_finite() && v.abs() <= 2000.) || !(x0 < x1 && z0 < z1) {
                            return Err(format!("PCG sample {id}: invalid XZ bounds"));
                        }
                        include_bounds(x0, z0);
                        include_bounds(x1, z1);
                        if eff_mode == SampleMode::Grid || eff_mode == SampleMode::Terrain {
                            let step = spacing.unwrap_or_else(|| {
                                let target = count.unwrap_or(64).max(1) as f64;
                                let area = f64::from(x1 - x0) * f64::from(z1 - z0);
                                (area / target).sqrt().max(0.25) as f32
                            });
                            if !(0.1..=1024.).contains(&step) {
                                return Err(format!("PCG sample {id}: grid spacing must be 0.1–1024 m"));
                            }
                            let nx = (((x1 - x0) / step).floor() as usize + 1).min(MAX_PCG_POINTS);
                            let nz = (((z1 - z0) / step).floor() as usize + 1).min(MAX_PCG_POINTS);
                            if nx.saturating_mul(nz) > MAX_PCG_POINTS.saturating_mul(4) {
                                return Err(format!("PCG sample {id}: grid exceeds point budget"));
                            }
                            let cap = count.unwrap_or(MAX_PCG_POINTS).min(MAX_PCG_POINTS);
                            let mut slot = 0u32;
                            'grid: for iz in 0..nz {
                                let z = z0 + iz as f32 * step;
                                if z > z1 + 1e-4 { break; }
                                for ix in 0..nx {
                                    let x = x0 + ix as f32 * step;
                                    if x > x1 + 1e-4 { break; }
                                    if !masks.is_empty() && !masks.iter().any(|m| m.contains([f64::from(x), f64::from(z)])) {
                                        continue;
                                    }
                                    if use_mesh_terrain && *conform_terrain {
                                        let column = terrain_surface::sample_column(project, x, z);
                                        let hits = select_surface_hits(&column, *surface_mode);
                                        if hits.is_empty() {
                                            slot += 1;
                                            continue;
                                        }
                                        for hit in hits {
                                            let y = hit.point[1];
                                            let rot = if *align_normal {
                                                align_y_to_normal(hit.normal)
                                            } else {
                                                [0., 0., 0., 1.]
                                            };
                                            pts.push(PcgPoint {
                                                slot,
                                                variation: world::mix(seed ^ slot.wrapping_mul(73856093)),
                                                transform: Transform {
                                                    translation: [x, y, z],
                                                    rotation: rot,
                                                    scale: [1.; 3],
                                                },
                                                tags: tags.clone(),
                                                surface: Some(hit.clone()),
                                                surface_mode: *surface_mode,
                                            });
                                            slot += 1;
                                            if pts.len() >= cap { break 'grid; }
                                        }
                                    } else {
                                        if *conform_terrain && terrain.hole(x, z) {
                                            // Keep the slots of the points behind the hole.
                                            slot += 1;
                                            continue;
                                        }
                                        let y = if *conform_terrain && terrain.form != Landform::Void {
                                            terrain.height(x, z)
                                        } else {
                                            0.
                                        };
                                        let rot = if *align_normal && terrain.form != Landform::Void {
                                            let normal = terrain.normal(x, z).as_dvec3().normalize();
                                            DQuat::from_rotation_arc(DVec3::Y, normal).to_array().map(|v| canonical(v as f32))
                                        } else {
                                            [0., 0., 0., 1.]
                                        };
                                        pts.push(PcgPoint {
                                            slot,
                                            variation: world::mix(seed ^ slot.wrapping_mul(73856093)),
                                            transform: Transform { translation: [x, y, z], rotation: rot, scale: [1.; 3] },
                                            tags: tags.clone(),
                                            surface: None,
                                            surface_mode: *surface_mode,
                                        });
                                        slot += 1;
                                        if pts.len() >= cap { break 'grid; }
                                    }
                                }
                            }
                        } else {
                            // Random seeded scatter (with optional Poisson spacing & region masks)
                            let n = count.unwrap_or(32);
                            if !(1..=MAX_PCG_POINTS).contains(&n) || !(1..=256).contains(attempts) {
                                return Err(format!("PCG sample {id}: count must be 1–{MAX_PCG_POINTS} and attempts 1–256"));
                            }
                            let sp = f64::from(spacing.unwrap_or(0.));
                            if sp < 0. || sp > 1024. {
                                return Err(format!("PCG sample {id}: spacing must be 0–1024 m"));
                            }
                            if use_mesh_terrain && *conform_terrain {
                                let mut cells3: BTreeMap<(i32, i32), Vec<DVec3>> = BTreeMap::new();
                                let spacing_3d = !surface_mode.is_top();
                                for index in 0..n as u32 {
                                    let mut stream = root_rng.fork(index);
                                    let variation = stream.integer(i32::MIN, i32::MAX)? as u32;
                                    for attempt in 0..*attempts {
                                        let x = (f64::from(x0) + f64::from(x1 - x0) * stream.unit()?) as f32;
                                        let z = (f64::from(z0) + f64::from(z1 - z0) * stream.unit()?) as f32;
                                        let pt2 = DVec2::new(f64::from(x), f64::from(z));
                                        if !masks.is_empty() && !masks.iter().any(|m| m.contains(pt2.to_array())) {
                                            continue;
                                        }
                                        let column = terrain_surface::sample_column(project, x, z);
                                        let hits = select_surface_hits(&column, *surface_mode);
                                        if hits.is_empty() {
                                            continue;
                                        }
                                        let cell = (sp > 0.).then(|| {
                                            let [cx, cz] = (pt2 / sp).floor().to_array().map(|v| v as i32);
                                            (cx, cz)
                                        });
                                        let valid_hits: Vec<(&TerrainSurfaceSample, DVec3)> = hits
                                            .into_iter()
                                            .filter_map(|hit| {
                                                let pt3 = DVec3::new(f64::from(x), f64::from(hit.point[1]), f64::from(z));
                                                if let Some((cx, cz)) = cell {
                                                    let sp2 = sp * sp;
                                                    let close = (cx - 1..=cx + 1).any(|a| {
                                                        (cz - 1..=cz + 1).any(|b| {
                                                            cells3.get(&(a, b)).is_some_and(|v| {
                                                                v.iter().any(|&p| {
                                                                    if spacing_3d {
                                                                        p.distance_squared(pt3) < sp2
                                                                    } else {
                                                                        DVec2::new(p.x, p.z).distance_squared(pt2) < sp2
                                                                    }
                                                                })
                                                            })
                                                        })
                                                    });
                                                    if close {
                                                        return None;
                                                    }
                                                }
                                                Some((hit, pt3))
                                            })
                                            .collect();
                                        if valid_hits.is_empty() {
                                            continue;
                                        }
                                        let pick = ((variation as usize).wrapping_add(attempt as usize))
                                            % valid_hits.len();
                                        let (hit, pt3) = valid_hits[pick];
                                        if let Some(cell) = cell {
                                            cells3.entry(cell).or_default().push(pt3);
                                        }
                                        let rot = if *align_normal {
                                            align_y_to_normal(hit.normal)
                                        } else {
                                            [0., 0., 0., 1.]
                                        };
                                        pts.push(PcgPoint {
                                            slot: index,
                                            variation,
                                            transform: Transform {
                                                translation: [x, hit.point[1], z],
                                                rotation: rot,
                                                scale: [1.; 3],
                                            },
                                            tags: tags.clone(),
                                            surface: Some(hit.clone()),
                                            surface_mode: *surface_mode,
                                        });
                                        break;
                                    }
                                }
                            } else {
                                let mut cells: BTreeMap<(i32, i32), Vec<DVec2>> = BTreeMap::new();
                                for index in 0..n as u32 {
                                    let mut stream = root_rng.fork(index);
                                    let variation = stream.integer(i32::MIN, i32::MAX)? as u32;
                                    for _ in 0..*attempts {
                                        let x = (f64::from(x0) + f64::from(x1 - x0) * stream.unit()?) as f32;
                                        let z = (f64::from(z0) + f64::from(z1 - z0) * stream.unit()?) as f32;
                                        let pt2 = DVec2::new(f64::from(x), f64::from(z));
                                        if !masks.is_empty() && !masks.iter().any(|m| m.contains(pt2.to_array())) {
                                            continue;
                                        }
                                        if *conform_terrain && terrain.hole(x, z) {
                                            continue;
                                        }
                                        if sp > 0. {
                                            let [cx, cz] = (pt2 / sp).floor().to_array().map(|v| v as i32);
                                            let close = (cx - 1..=cx + 1).any(|a| {
                                                (cz - 1..=cz + 1).any(|b| {
                                                    cells.get(&(a, b)).is_some_and(|v| v.iter().any(|&p| p.distance_squared(pt2) < sp * sp))
                                                })
                                            });
                                            if close { continue; }
                                            cells.entry((cx, cz)).or_default().push(pt2);
                                        }
                                        let y = if *conform_terrain && terrain.form != Landform::Void {
                                            terrain.height(x, z)
                                        } else {
                                            0.
                                        };
                                        let rot = if *align_normal && terrain.form != Landform::Void {
                                            let normal = terrain.normal(x, z).as_dvec3().normalize();
                                            DQuat::from_rotation_arc(DVec3::Y, normal).to_array().map(|v| canonical(v as f32))
                                        } else {
                                            [0., 0., 0., 1.]
                                        };
                                        pts.push(PcgPoint {
                                            slot: index,
                                            variation,
                                            transform: Transform { translation: [x, y, z], rotation: rot, scale: [1.; 3] },
                                            tags: tags.clone(),
                                            surface: None,
                                            surface_mode: *surface_mode,
                                        });
                                        break;
                                    }
                                }
                            }
                        }
                    }
                    stats.insert(id.clone(), PcgNodeStats { input: 0, output: pts.len(), rejected: BTreeMap::new() });
                    streams.insert(id.clone(), pts);
                }

                PcgNode::Filter {
                    id,
                    input,
                    inputs,
                    max_slope_degrees,
                    min_slope_degrees,
                    height_range,
                    max_water_depth,
                    clear_paths,
                    include_regions,
                    exclude_regions,
                    exclude_tags,
                    exclude_radius,
                    require_tags,
                    clearance,
                    filter,
                    density,
                    spacing,
                    surface_mode,
                    min_flow,
                    max_flow,
                    min_wear,
                    max_wear,
                    min_sediment,
                    min_talus,
                    min_wetness,
                    max_wetness,
                    cave_interior,
                    overhang,
                    terrain_material,
                    terrain_region,
                    avoid_roads,
                } => {
                    let mask_filter = SurfaceMaskFilter {
                        min_flow: *min_flow,
                        max_flow: *max_flow,
                        min_wear: *min_wear,
                        max_wear: *max_wear,
                        min_sediment: *min_sediment,
                        min_talus: *min_talus,
                        min_wetness: *min_wetness,
                        max_wetness: *max_wetness,
                        cave_interior: *cave_interior,
                        overhang: *overhang,
                        terrain_material: terrain_material.as_deref(),
                        terrain_region: terrain_region.as_deref(),
                        avoid_roads: *avoid_roads,
                        clear_paths: *clear_paths,
                    };
                    mask_filter.validate()?;
                    let mut incoming = Vec::new();
                    let sources: Vec<&str> = input
                        .as_deref()
                        .into_iter()
                        .chain(inputs.iter().map(String::as_str))
                        .collect();
                    if sources.is_empty() {
                        return Err(format!("PCG filter {id}: provide input or inputs"));
                    }
                    for src in sources {
                        let list = streams
                            .get(src)
                            .ok_or_else(|| format!("PCG filter {id}: unknown input node {src}"))?;
                        incoming.extend(list.iter().cloned());
                    }
                    let in_count = incoming.len();
                    if let Some(d) = max_slope_degrees && !(0.0..=90.).contains(d) {
                        return Err(format!("PCG filter {id}: maxSlopeDegrees must be 0–90"));
                    }
                    if let Some(d) = min_slope_degrees && !(0.0..=90.).contains(d) {
                        return Err(format!("PCG filter {id}: minSlopeDegrees must be 0–90"));
                    }
                    if let Some(r) = height_range {
                        check_ordered_range(*r, -4096., 4096., "heightRange")?;
                    }
                    if let Some(w) = max_water_depth && !(0.0..=4096.).contains(w) {
                        return Err(format!("PCG filter {id}: maxWaterDepth must be 0–4096"));
                    }
                    if let Some(d) = density && !(0.0..=1.).contains(d) {
                        return Err(format!("PCG filter {id}: density must be 0–1"));
                    }
                    if let Some(r) = clearance && !(0.001..=100.).contains(r) {
                        return Err(format!("PCG filter {id}: clearance must be 0.001–100 m"));
                    }
                    if !(0.0..=512.).contains(exclude_radius) {
                        return Err(format!("PCG filter {id}: excludeRadius must be 0–512 m"));
                    }
                    let inc_masks = include_regions.iter().map(Region::normalized).collect::<Result<Vec<_>>>()?;
                    let exc_masks = exclude_regions.iter().map(Region::normalized).collect::<Result<Vec<_>>>()?;
                    let excluded_positions: Vec<[f32; 2]> = if !exclude_tags.is_empty() {
                        project
                            .scene
                            .entities
                            .iter()
                            .filter(|e| exclude_tags.iter().any(|t| e.tags.contains(t)))
                            .map(|e| {
                                let p = project.position(e);
                                [p[0], p[2]]
                            })
                            .collect()
                    } else {
                        vec![]
                    };
                    let exc_r2 = f64::from(*exclude_radius).powi(2);
                    let blockers = if clearance.is_some() {
                        Some(physics.ok_or("PCG clearance filter requires authored scene physics")?.query_index())
                    } else {
                        None
                    };
                    let seed = node_seed(self.seed, id, 0);
                    let rng = RandomStream::new(RandomState { seed, stream: id.clone(), cursor: 0 })?;
                    let sp = f64::from(spacing.unwrap_or(0.));
                    let mut cells: BTreeMap<(i32, i32), Vec<DVec2>> = BTreeMap::new();
                    let mut cells3: BTreeMap<(i32, i32), Vec<DVec3>> = BTreeMap::new();
                    let mut rejected = BTreeMap::<String, usize>::new();
                    let mut bump = |reason: &str| *rejected.entry(reason.into()).or_default() += 1;
                    let mut out = Vec::new();
                    let skip_paths = mask_filter.skips_roads();

                    for mut pt in incoming {
                        let [x, y, z] = pt.transform.translation;
                        let pt2 = DVec2::new(f64::from(x), f64::from(z));
                        if !require_tags.is_empty() && !require_tags.iter().any(|t| pt.tags.contains(t)) {
                            bump("tags");
                            continue;
                        }
                        if !inc_masks.is_empty() && !inc_masks.iter().any(|m| m.contains(pt2.to_array())) {
                            bump("includeRegion");
                            continue;
                        }
                        if exc_masks.iter().any(|m| m.contains(pt2.to_array())) {
                            bump("excludeRegion");
                            continue;
                        }
                        if !excluded_positions.is_empty()
                            && excluded_positions.iter().any(|&[ex, ez]| {
                                (f64::from(x) - f64::from(ex)).powi(2) + (f64::from(z) - f64::from(ez)).powi(2) <= exc_r2
                            })
                        {
                            bump("excludeTag");
                            continue;
                        }
                        if let Some([lo, hi]) = height_range && (y < *lo || y > *hi) {
                            bump("height");
                            continue;
                        }

                        if use_mesh_terrain {
                            let cached_valid = pt.surface.as_ref().is_some_and(|s| {
                                (s.point[0] - x).abs() <= 1e-3 && (s.point[2] - z).abs() <= 1e-3
                            });
                            let resolved: Option<TerrainSurfaceSample> =
                                if cached_valid && surface_mode.is_none() {
                                    pt.surface.clone()
                                } else {
                                    let column = terrain_surface::sample_column(project, x, z);
                                    if column.is_empty() {
                                        None
                                    } else if let Some(mode) = *surface_mode {
                                        let allowed = select_surface_hit_indices(&column, mode);
                                        if allowed.is_empty() {
                                            None
                                        } else if pt.surface.is_some() {
                                            nearest_hit_index(&column, y)
                                                .filter(|idx| allowed.contains(idx))
                                                .map(|idx| column[idx].clone())
                                        } else {
                                            let hits: Vec<&TerrainSurfaceSample> =
                                                allowed.into_iter().map(|idx| &column[idx]).collect();
                                            nearest_hit(&hits, y).cloned()
                                        }
                                    } else if pt.surface.is_some() {
                                        nearest_hit_index(&column, y).map(|idx| column[idx].clone())
                                    } else {
                                        column.into_iter().last()
                                    }
                                };
                            let Some(sample) = resolved else {
                                bump("surface");
                                continue;
                            };
                            if let Err(reason) = mask_filter.check(&sample) {
                                bump(match reason {
                                    SurfaceMaskReject::Path => "path",
                                    SurfaceMaskReject::Mask => "mask",
                                    SurfaceMaskReject::Material => "material",
                                    SurfaceMaskReject::TerrainRegion => "terrainRegion",
                                });
                                continue;
                            }
                            if let Some(limit) = max_water_depth
                                && water
                                    .rest_height(x, z)
                                    .is_some_and(|h| h - sample.point[1] > *limit)
                            {
                                bump("water");
                                continue;
                            }
                            let eff_mode = surface_mode.unwrap_or(pt.surface_mode);
                            if max_slope_degrees.is_some() || min_slope_degrees.is_some() {
                                let slope_deg = effective_slope_deg(&sample, eff_mode);
                                if max_slope_degrees.is_some_and(|max| slope_deg > max + 1e-4)
                                    || min_slope_degrees.is_some_and(|min| slope_deg + 1e-4 < min)
                                {
                                    bump("slope");
                                    continue;
                                }
                            }
                            if let (Some(r), Some(index)) = (clearance, blockers.as_ref()) {
                                let n = normalized_surface_normal(sample.normal);
                                let overlap = PhysicsQuery::Overlap {
                                    shape: world::Shape::Sphere { radius: *r },
                                    translation: clearance_sphere_center([x, y, z], n, *r),
                                    rotation: [0., 0., 0., 1.],
                                    filter: QueryFilter {
                                        limit: 1,
                                        terrain: false,
                                        ..filter.clone()
                                    },
                                };
                                if !index.query(terrain, &overlap)?.is_empty() {
                                    bump("clearance");
                                    continue;
                                }
                            }
                            if let Some(d) = density {
                                let mut s = rng.fork(pt.slot);
                                if (s.unit()? as f32) > *d {
                                    bump("density");
                                    continue;
                                }
                            }
                            if sp > 0. {
                                let pt3 = DVec3::new(f64::from(x), f64::from(y), f64::from(z));
                                let [cx, cz] = (pt2 / sp).floor().to_array().map(|v| v as i32);
                                let close = (cx - 1..=cx + 1).any(|a| {
                                    (cz - 1..=cz + 1).any(|b| {
                                        cells3
                                            .get(&(a, b))
                                            .is_some_and(|v| v.iter().any(|&p| p.distance_squared(pt3) < sp * sp))
                                    })
                                });
                                if close {
                                    bump("spacing");
                                    continue;
                                }
                                cells3.entry((cx, cz)).or_default().push(pt3);
                            }
                            pt.surface = Some(sample);
                            if let Some(mode) = *surface_mode {
                                pt.surface_mode = mode;
                            }
                            out.push(pt);
                            continue;
                        }

                        if skip_paths && terrain.road(x, z) < 1. {
                            bump("path");
                            continue;
                        }
                        if let Some(limit) = max_water_depth {
                            let ground_h = if terrain.form == Landform::Void { y } else { terrain.height(x, z) };
                            if water.rest_height(x, z).is_some_and(|h| h - ground_h > *limit) {
                                bump("water");
                                continue;
                            }
                        }
                        if max_slope_degrees.is_some() || min_slope_degrees.is_some() {
                            let normal = if terrain.form == Landform::Void {
                                DVec3::Y
                            } else {
                                terrain.normal(x, z).as_dvec3().normalize()
                            };
                            let slope_deg = normal.y.clamp(-1., 1.).acos().to_degrees() as f32;
                            if max_slope_degrees.is_some_and(|max| slope_deg > max + 1e-4)
                                || min_slope_degrees.is_some_and(|min| slope_deg + 1e-4 < min)
                            {
                                bump("slope");
                                continue;
                            }
                        }
                        if let (Some(r), Some(index)) = (clearance, blockers.as_ref()) {
                            let overlap = PhysicsQuery::Overlap {
                                shape: world::Shape::Sphere { radius: *r },
                                translation: [x, y + *r + 0.001, z],
                                rotation: [0., 0., 0., 1.],
                                filter: QueryFilter {
                                    limit: 1,
                                    terrain: false,
                                    ..filter.clone()
                                },
                            };
                            if !index.query(terrain, &overlap)?.is_empty() {
                                bump("clearance");
                                continue;
                            }
                        }
                        if let Some(d) = density {
                            let mut s = rng.fork(pt.slot);
                            if (s.unit()? as f32) > *d {
                                bump("density");
                                continue;
                            }
                        }
                        if sp > 0. {
                            let [cx, cz] = (pt2 / sp).floor().to_array().map(|v| v as i32);
                            let close = (cx - 1..=cx + 1).any(|a| {
                                (cz - 1..=cz + 1).any(|b| {
                                    cells.get(&(a, b)).is_some_and(|v| v.iter().any(|&p| p.distance_squared(pt2) < sp * sp))
                                })
                            });
                            if close {
                                bump("spacing");
                                continue;
                            }
                            cells.entry((cx, cz)).or_default().push(pt2);
                        }
                        out.push(pt);
                    }
                    stats.insert(id.clone(), PcgNodeStats { input: in_count, output: out.len(), rejected });
                    streams.insert(id.clone(), out);
                }

                PcgNode::Transform {
                    id,
                    input,
                    offset,
                    jitter_translation,
                    yaw_degrees,
                    pitch_degrees,
                    roll_degrees,
                    scale,
                    align_normal,
                    snap_terrain,
                    add_tags,
                    surface_mode,
                } => {
                    let incoming = streams
                        .get(input)
                        .ok_or_else(|| format!("PCG transform {id}: unknown input node {input}"))?
                        .clone();
                    let in_count = incoming.len();
                    if !offset.iter().chain(jitter_translation.iter()).all(|v| v.is_finite() && v.abs() <= 1024.) {
                        return Err(format!("PCG transform {id}: offset and jitter must be finite within ±1024 m"));
                    }
                    if let Some(r) = yaw_degrees { check_ordered_range(*r, -36000., 36000., "yawDegrees")?; }
                    if let Some(r) = pitch_degrees { check_ordered_range(*r, -180., 180., "pitchDegrees")?; }
                    if let Some(r) = roll_degrees { check_ordered_range(*r, -180., 180., "rollDegrees")?; }
                    if let Some(r) = scale { check_ordered_range(*r, 0.001, 200., "scale")?; }

                    let seed = node_seed(self.seed, id, 0);
                    let rng = RandomStream::new(RandomState { seed, stream: id.clone(), cursor: 0 })?;
                    let lerp = |r: [f32; 2], u: f64| f64::from(r[0]) + (f64::from(r[1]) - f64::from(r[0])) * u;
                    let mut out = Vec::with_capacity(incoming.len());
                    for mut pt in incoming {
                        let mut s = rng.fork(pt.slot);
                        let jx = if jitter_translation[0] > 0. { (s.unit()? * 2. - 1.) * f64::from(jitter_translation[0]) } else { 0. };
                        let jy = if jitter_translation[1] > 0. { (s.unit()? * 2. - 1.) * f64::from(jitter_translation[1]) } else { 0. };
                        let jz = if jitter_translation[2] > 0. { (s.unit()? * 2. - 1.) * f64::from(jitter_translation[2]) } else { 0. };
                        let x = pt.transform.translation[0] + offset[0] + jx as f32;
                        let z = pt.transform.translation[2] + offset[2] + jz as f32;

                        let mut snapped_normal: Option<DVec3> = None;
                        let y = if use_mesh_terrain && (*snap_terrain || *align_normal) {
                            let column = terrain_surface::sample_column(project, x, z);
                            let mode = surface_mode.unwrap_or(if pt.surface.is_some() {
                                SurfaceMode::All
                            } else {
                                SurfaceMode::Top
                            });
                            let hits = select_surface_hits(&column, mode);
                            let matched = nearest_hit(&hits, pt.transform.translation[1]).cloned();
                            if *snap_terrain {
                                let Some(hit) = matched else {
                                    continue;
                                };
                                snapped_normal = Some(normalized_surface_normal(hit.normal));
                                let hy = hit.point[1] + offset[1] + jy as f32;
                                pt.surface = Some(hit);
                                if let Some(m) = *surface_mode {
                                    pt.surface_mode = m;
                                }
                                hy
                            } else {
                                if let Some(hit) = matched {
                                    snapped_normal = Some(normalized_surface_normal(hit.normal));
                                    pt.surface = Some(hit);
                                }
                                pt.transform.translation[1] + offset[1] + jy as f32
                            }
                        } else {
                            if *snap_terrain && terrain.hole(x, z) {
                                continue;
                            }
                            if *snap_terrain && terrain.form != Landform::Void {
                                terrain.height(x, z) + offset[1] + jy as f32
                            } else {
                                pt.transform.translation[1] + offset[1] + jy as f32
                            }
                        };
                        pt.transform.translation = [canonical(x), canonical(y), canonical(z)];
                        include_bounds(x, z);

                        let mut q = glam::Quat::from_array(pt.transform.rotation).normalize().as_dquat();
                        if *align_normal {
                            if let Some(normal) = snapped_normal {
                                q = DQuat::from_rotation_arc(DVec3::Y, normal) * q;
                            } else if !use_mesh_terrain && terrain.form != Landform::Void {
                                let normal = terrain.normal(x, z).as_dvec3().normalize();
                                q = DQuat::from_rotation_arc(DVec3::Y, normal) * q;
                            }
                        }
                        if let Some(r) = yaw_degrees {
                            q = (q * spin(DVec3::Y, lerp(*r, s.unit()?).to_radians())).normalize();
                        }
                        if let Some(r) = pitch_degrees {
                            q = (q * spin(DVec3::X, lerp(*r, s.unit()?).to_radians())).normalize();
                        }
                        if let Some(r) = roll_degrees {
                            q = (q * spin(DVec3::Z, lerp(*r, s.unit()?).to_radians())).normalize();
                        }
                        pt.transform.rotation = q.normalize().to_array().map(|v| canonical(v as f32));
                        if let Some(r) = scale {
                            let sc = lerp(*r, s.unit()?) as f32;
                            pt.transform.scale = pt.transform.scale.map(|v| canonical(v * sc));
                        }
                        for t in add_tags {
                            if !pt.tags.contains(t) { pt.tags.push(t.clone()); }
                        }
                        out.push(pt);
                    }
                    stats.insert(id.clone(), PcgNodeStats { input: in_count, output: out.len(), rejected: BTreeMap::new() });
                    streams.insert(id.clone(), out);
                }

                PcgNode::Merge { id, inputs } => {
                    if inputs.is_empty() {
                        return Err(format!("PCG merge {id}: inputs must be nonempty"));
                    }
                    let mut out = Vec::new();
                    for src in inputs {
                        let list = streams
                            .get(src)
                            .ok_or_else(|| format!("PCG merge {id}: unknown input node {src}"))?;
                        for pt in list {
                            if out.len() >= MAX_PCG_POINTS {
                                return Err(format!("PCG merge {id}: exceeds {MAX_PCG_POINTS} points"));
                            }
                            let mut next = pt.clone();
                            next.slot = out.len() as u32;
                            out.push(next);
                        }
                    }
                    stats.insert(id.clone(), PcgNodeStats { input: out.len(), output: out.len(), rejected: BTreeMap::new() });
                    streams.insert(id.clone(), out);
                }

                PcgNode::SpawnPrefab {
                    id,
                    input,
                    prefab,
                    overrides,
                    tags,
                    max_instances,
                } => {
                    sink_count += 1;
                    let incoming = streams
                        .get(input)
                        .ok_or_else(|| format!("PCG spawnPrefab {id}: unknown input node {input}"))?;
                    if !project.scene.prefabs.contains_key(prefab) {
                        return Err(format!("PCG spawnPrefab {id}: unknown prefab {prefab}"));
                    }
                    let cap = max_instances.unwrap_or(512).min(MAX_PCG_SPAWNS);
                    let mut emitted = 0usize;
                    for pt in incoming.iter().take(cap) {
                        if spawns.len() >= MAX_PCG_SPAWNS {
                            return Err(format!("PCG graph exceeds {MAX_PCG_SPAWNS} total spawned instances"));
                        }
                        let mut merged_tags = pt.tags.clone();
                        for t in tags {
                            if !merged_tags.contains(t) { merged_tags.push(t.clone()); }
                        }
                        include_bounds(pt.transform.translation[0], pt.transform.translation[2]);
                        spawns.push(PcgSpawn {
                            node_id: id.clone(),
                            slot: pt.slot,
                            variation: pt.variation,
                            prefab: prefab.clone(),
                            transform: pt.transform.clone(),
                            overrides: overrides.clone(),
                            tags: merged_tags,
                        });
                        emitted += 1;
                    }
                    let mut rejected = BTreeMap::new();
                    if incoming.len() > emitted {
                        rejected.insert("maxInstances".into(), incoming.len() - emitted);
                    }
                    stats.insert(id.clone(), PcgNodeStats { input: incoming.len(), output: emitted, rejected });
                    streams.insert(id.clone(), vec![]);
                }
            }
        }

        if sink_count == 0 {
            return Err("PCG graph requires at least one spawnPrefab node".into());
        }
        let bounds = if min_x.is_finite() {
            [min_x, min_z, max_x.max(min_x + 0.01), max_z.max(min_z + 0.01)]
        } else {
            [0., 0., 1., 1.]
        };
        Ok(PcgResult {
            spawns,
            stats,
            bounds,
            sink_count,
        })
    }
}

#[cfg(test)]
mod mesh_terrain_pcg_tests {
    use super::*;
    use crate::r#gen::scatter::mesh_terrain_tests::mesh_project;
    use serde_json::json;

    #[test]
    fn pcg_graph_samples_and_filters_3d_caves_ceilings_masks_and_transforms() {
        let mut p = mesh_project();
        p.scene.prefabs.insert(
            "prop".into(),
            world::Components {
                visual: Some(serde_json::from_value(json!({"kind": "box"})).unwrap()),
                ..Default::default()
            },
        );

        let graph: PcgGraph = serde_json::from_value(json!({
            "seed": 101,
            "nodes": [
                {
                    "type": "sample",
                    "id": "all_layers",
                    "mode": "grid",
                    "bounds": [-8, -8, 8, 8],
                    "spacing": 4.0,
                    "surfaceMode": "all",
                    "alignNormal": true
                },
                {
                    "type": "filter",
                    "id": "cave_mushrooms",
                    "input": "all_layers",
                    "surfaceMode": "caveFloor",
                    "minWetness": 0.7,
                    "terrainMaterial": "moss",
                    "caveInterior": true
                },
                {
                    "type": "filter",
                    "id": "stalactites",
                    "input": "all_layers",
                    "surfaceMode": "ceiling",
                    "overhang": true,
                    "maxSlopeDegrees": 20.0
                },
                {
                    "type": "filter",
                    "id": "meadow_reeds",
                    "input": "all_layers",
                    "surfaceMode": "top",
                    "terrainRegion": "meadow",
                    "minFlow": 0.5,
                    "avoidRoads": true
                },
                {
                    "type": "transform",
                    "id": "jitter_cave",
                    "input": "cave_mushrooms",
                    "snapTerrain": true,
                    "alignNormal": true,
                    "yawDegrees": [0, 360]
                },
                {
                    "type": "spawnPrefab",
                    "id": "spawn_mushrooms",
                    "input": "jitter_cave",
                    "prefab": "prop",
                    "tags": ["mushroom"]
                },
                {
                    "type": "spawnPrefab",
                    "id": "spawn_stalactites",
                    "input": "stalactites",
                    "prefab": "prop",
                    "tags": ["stalactite"]
                },
                {
                    "type": "spawnPrefab",
                    "id": "spawn_reeds",
                    "input": "meadow_reeds",
                    "prefab": "prop",
                    "tags": ["reed"]
                }
            ]
        }))
        .expect("valid 3D PCG graph");

        let res = graph.evaluate(&p, None).expect("evaluate 3D PCG graph");
        // 5x5 grid * 3 vertical layers = 75 sampled points!
        assert_eq!(res.stats["all_layers"].output, 75);

        let mushrooms: Vec<_> = res.spawns.iter().filter(|s| s.node_id == "spawn_mushrooms").collect();
        let stalactites: Vec<_> = res.spawns.iter().filter(|s| s.node_id == "spawn_stalactites").collect();
        let reeds: Vec<_> = res.spawns.iter().filter(|s| s.node_id == "spawn_reeds").collect();

        assert_eq!(mushrooms.len(), 25, "all 25 grid columns have a damp moss cave floor");
        for s in &mushrooms {
            assert!((s.transform.translation[1] - 2.0).abs() < 1e-4, "Transform snapTerrain must keep cave floor y=2");
        }

        // Columns at x = -8, -4, 0, 4 pass maxSlopeDegrees=20; x = 8 (~37 deg) is rejected.
        assert_eq!(stalactites.len(), 20);
        for s in &stalactites {
            assert!((s.transform.translation[1] - 8.0).abs() < 1e-4);
            assert!(s.transform.translation[0] <= 4.0);
            let up = DQuat::from_array(s.transform.rotation.map(f64::from)) * DVec3::Y;
            assert!(up.y < -0.99, "ceiling stalactite must point downward, got {up:?}");
        }

        // Columns at x = -8, -4 (meadow) and z in {-8, -4, 4, 8} (avoiding road z=0) -> 2 * 4 = 8 reeds.
        assert_eq!(reeds.len(), 8);
        for s in &reeds {
            let [x, y, z] = s.transform.translation;
            assert!(x < 0.0 && z.abs() > 2.0 && (y - 18.0).abs() < 1e-4);
        }

        // Spline running inside the cave at y = 3.0 snaps to cave floor (y = 2.0), not top (y = 18.0).
        let spline_graph: PcgGraph = serde_json::from_value(json!({
            "seed": 7,
            "nodes": [
                {
                    "type": "sample",
                    "id": "tunnel_line",
                    "mode": "spline",
                    "spline": {"kind": "linear", "points": [[-6, 3, 0], [6, 3, 0]]},
                    "count": 5,
                    "conformTerrain": true,
                    "surfaceMode": "all"
                },
                {
                    "type": "spawnPrefab",
                    "id": "torches",
                    "input": "tunnel_line",
                    "prefab": "prop"
                }
            ]
        }))
        .unwrap();
        let spline_res = spline_graph.evaluate(&p, None).unwrap();
        assert_eq!(spline_res.spawns.len(), 5);
        for s in &spline_res.spawns {
            assert!((s.transform.translation[1] - 2.0).abs() < 1e-4);
        }

        // End-to-end geometry.scatter preview and geometry.pcg edit work on 3D mesh terrain.
        let preview = crate::inspect_at(
            std::path::Path::new("."),
            &p,
            "r1",
            "geometry.scatter",
            &json!({"items": [{
                "state": {"seed": 5, "stream": "ceil"},
                "bounds": [-8, -8, 4, 8],
                "count": 10,
                "surfaceMode": "ceiling",
                "alignNormal": true
            }]}),
        )
        .unwrap();
        assert_eq!(preview["rows"][0]["accepted"], 10);
        for pl in preview["rows"][0]["placements"].as_array().unwrap() {
            assert!((pl["transform"]["translation"][1].as_f64().unwrap() - 8.0).abs() < 1e-4);
        }

        let edit_res = crate::edit(
            &mut p,
            "geometry.pcg",
            &json!({"id": "cave_flora", "recipe": graph}),
        )
        .unwrap();
        assert_eq!(edit_res["info"]["instances"], 25 + 20 + 8);
        p.validate().expect("project validates after 3D PCG edit");
    }

    #[test]
    fn pcg_graph_lifted_node_point_spawn_and_attempt_caps_preserve_default_512() {
        let mut p = mesh_project();
        p.scene.prefabs.insert(
            "prop".into(),
            world::Components {
                visual: Some(serde_json::from_value(json!({"kind": "box"})).unwrap()),
                ..Default::default()
            },
        );
        // 68 nodes (> old 64 cap), attempts = 128 (> old 32 cap), count = 5000 (> old 4096 cap),
        // and explicit maxInstances = 1500 (> old 1024 cap), plus a second sink omitting
        // maxInstances to verify the default 512 cap stays intact.
        let mut nodes = vec![json!({
            "type": "sample",
            "id": "src",
            "mode": "random",
            "bounds": [-8, -8, 8, 8],
            "count": 5000,
            "attempts": 128,
            "conformTerrain": false
        })];
        let mut prev = "src".to_string();
        for i in 0..65 {
            let id = format!("pass_{i}");
            nodes.push(json!({
                "type": "transform",
                "id": id,
                "input": prev,
                "snapTerrain": false
            }));
            prev = format!("pass_{i}");
        }
        nodes.push(json!({
            "type": "spawnPrefab",
            "id": "explicit_large",
            "input": prev,
            "prefab": "prop",
            "maxInstances": 1500
        }));
        nodes.push(json!({
            "type": "spawnPrefab",
            "id": "default_cap",
            "input": prev,
            "prefab": "prop"
        }));
        assert!(nodes.len() > 64);
        let graph: PcgGraph = serde_json::from_value(json!({
            "seed": 11,
            "nodes": nodes
        }))
        .unwrap();
        let res = graph.evaluate(&p, None).unwrap();
        assert_eq!(res.stats["src"].output, 5000);
        assert_eq!(res.stats["explicit_large"].output, 1500);
        assert_eq!(res.stats["default_cap"].output, 512);
        assert_eq!(res.spawns.len(), 2012);
    }
}
