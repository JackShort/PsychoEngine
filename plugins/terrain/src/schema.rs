//! Declarative, non-destructive schema for Partitioned 3D Mesh Terrain.
//!
//! Every terrain is a deterministic recipe: spatial bounds, partition sizing,
//! adaptive resolution budget, triplanar material palette, named semantic
//! regions, and an ordered non-destructive modifier stack (`Landform`,
//! `Erosion`, `Pad`, `Road`, `River`, `Lake`, `Cave`, `Arch`, `Overhang`,
//! `Boolean`, `Noise3d`, `Remesh`, `Weights`, `Paint`).

use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const MAX_MATERIALS: usize = 64;
pub const MAX_MODIFIERS: usize = 65_536;
pub const MAX_REGIONS: usize = 32_768;
pub const MAX_WORLD_SPAN: f32 = 65_536.0;
pub const MAX_VERTICAL_SPAN: f32 = 16_384.0;
pub const MIN_PARTITION_SIZE: f32 = 16.0;
pub const MAX_PARTITION_SIZE: f32 = 2048.0;
pub const MAX_HEIGHTMAP_DIM: u32 = 8193;
pub const MAX_POLY_POINTS: usize = 16_384;

/// Root specification for a Partitioned 3D Mesh Terrain asset/document.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TerrainSpec {
    pub id: String,
    #[serde(default = "default_seed")]
    pub seed: u32,
    pub bounds: TerrainBounds,
    /// Edge length in world metres of each spatial mesh partition (`16..=2048`, default `64`).
    #[serde(default = "default_partition_size")]
    pub partition_size: f32,
    /// Adaptive resolution preset or custom edge-length budget.
    #[serde(default)]
    pub resolution: ResolutionSpec,
    /// Named terrain materials (up to 64) blended via triplanar world-space mapping.
    #[serde(default = "default_materials")]
    pub materials: Vec<TerrainMaterial>,
    /// Named semantic regions referenced by modifiers and `pe-pcg` biome rules.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub regions: Vec<SemanticRegion>,
    /// Ordered non-destructive modifier stack evaluated deterministically top to bottom.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modifiers: Vec<TerrainModifier>,
    /// Optional tags applied to cooked partition entities (default `["terrain"]`).
    #[serde(default = "default_tags")]
    pub tags: Vec<String>,
    /// Whether cooked terrain partitions emit static `Shape::Mesh` colliders (default `true`).
    #[serde(default = "default_true")]
    pub collision: bool,
}

fn default_seed() -> u32 {
    1
}

fn default_partition_size() -> f32 {
    64.0
}

fn default_true() -> bool {
    true
}

fn default_tags() -> Vec<String> {
    vec!["terrain".to_string()]
}

fn default_materials() -> Vec<TerrainMaterial> {
    vec![
        TerrainMaterial {
            id: "ground".to_string(),
            surface: None,
            color: "#5d7446".to_string(),
            roughness: 0.88,
            metallic: 0.0,
            triplanar_meters: 4.0,
            height_contrast: 0.55,
            walkable: true,
        },
        TerrainMaterial {
            id: "rock".to_string(),
            surface: None,
            color: "#6b6862".to_string(),
            roughness: 0.85,
            metallic: 0.0,
            triplanar_meters: 6.0,
            height_contrast: 0.7,
            walkable: false,
        },
        TerrainMaterial {
            id: "scree".to_string(),
            surface: None,
            color: "#80796d".to_string(),
            roughness: 0.92,
            metallic: 0.0,
            triplanar_meters: 3.5,
            height_contrast: 0.6,
            walkable: true,
        },
        TerrainMaterial {
            id: "soil".to_string(),
            surface: None,
            color: "#6d5841".to_string(),
            roughness: 0.9,
            metallic: 0.0,
            triplanar_meters: 4.0,
            height_contrast: 0.5,
            walkable: true,
        },
    ]
}

/// World-metre horizontal and vertical bounds of a terrain volume.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TerrainBounds {
    /// Minimum `[x, z]` corner in metres.
    pub min: [f32; 2],
    /// Maximum `[x, z]` corner in metres.
    pub max: [f32; 2],
    /// Minimum world Y elevation in metres (default `-128`).
    #[serde(default = "default_min_y")]
    pub min_y: f32,
    /// Maximum world Y elevation in metres (default `512`).
    #[serde(default = "default_max_y")]
    pub max_y: f32,
}

fn default_min_y() -> f32 {
    -128.0
}

fn default_max_y() -> f32 {
    512.0
}

impl TerrainBounds {
    pub fn width(self) -> f32 {
        self.max[0] - self.min[0]
    }

    pub fn depth(self) -> f32 {
        self.max[1] - self.min[1]
    }

    pub fn height(self) -> f32 {
        self.max_y - self.min_y
    }

    pub fn center_xz(self) -> [f32; 2] {
        [
            0.5 * (self.min[0] + self.max[0]),
            0.5 * (self.min[1] + self.max[1]),
        ]
    }

    pub fn contains_xz(self, p: [f32; 2]) -> bool {
        p[0] >= self.min[0] && p[0] <= self.max[0] && p[1] >= self.min[1] && p[1] <= self.max[1]
    }

    pub fn validate(self) -> Result<()> {
        ensure!(
            self.min.iter().all(|v| v.is_finite())
                && self.max.iter().all(|v| v.is_finite())
                && self.min_y.is_finite()
                && self.max_y.is_finite(),
            "terrain bounds must be finite"
        );
        ensure!(
            self.max[0] > self.min[0] && self.max[1] > self.min[1],
            "terrain bounds max must exceed min on X and Z"
        );
        ensure!(
            self.max_y > self.min_y,
            "terrain bounds maxY must exceed minY"
        );
        ensure!(
            self.width() <= MAX_WORLD_SPAN && self.depth() <= MAX_WORLD_SPAN,
            "terrain XZ span must be at most {MAX_WORLD_SPAN} m per axis"
        );
        ensure!(
            self.height() <= MAX_VERTICAL_SPAN,
            "terrain vertical span maxY - minY must be at most {MAX_VERTICAL_SPAN} m"
        );
        Ok(())
    }
}

/// Adaptive triangle resolution and authoring simulation grid density.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", untagged)]
pub enum ResolutionSpec {
    Preset(ResolutionPreset),
    Custom {
        #[serde(rename = "minEdge")]
        min_edge: f32,
        #[serde(rename = "maxEdge")]
        max_edge: f32,
        #[serde(rename = "gridStep")]
        grid_step: f32,
        #[serde(rename = "voxelSize", default = "default_voxel_size")]
        voxel_size: f32,
    },
}

fn default_voxel_size() -> f32 {
    1.0
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ResolutionPreset {
    Draft,
    #[default]
    Author,
    Final,
}

impl Default for ResolutionSpec {
    fn default() -> Self {
        Self::Preset(ResolutionPreset::Author)
    }
}

/// Resolved concrete resolution parameters in metres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResolvedResolution {
    pub min_edge: f32,
    pub max_edge: f32,
    pub grid_step: f32,
    pub voxel_size: f32,
}

impl ResolutionSpec {
    pub fn resolve(self) -> ResolvedResolution {
        match self {
            Self::Preset(ResolutionPreset::Draft) => ResolvedResolution {
                min_edge: 1.5,
                max_edge: 12.0,
                grid_step: 2.0,
                voxel_size: 1.5,
            },
            Self::Preset(ResolutionPreset::Author) => ResolvedResolution {
                min_edge: 0.75,
                max_edge: 8.0,
                grid_step: 1.0,
                voxel_size: 0.75,
            },
            Self::Preset(ResolutionPreset::Final) => ResolvedResolution {
                min_edge: 0.35,
                max_edge: 6.0,
                grid_step: 0.5,
                voxel_size: 0.4,
            },
            Self::Custom {
                min_edge,
                max_edge,
                grid_step,
                voxel_size,
            } => ResolvedResolution {
                min_edge,
                max_edge,
                grid_step,
                voxel_size,
            },
        }
    }

    pub fn validate(self) -> Result<()> {
        let r = self.resolve();
        ensure!(
            r.min_edge.is_finite()
                && r.max_edge.is_finite()
                && r.grid_step.is_finite()
                && r.voxel_size.is_finite(),
            "terrain resolution parameters must be finite"
        );
        ensure!(
            (0.1..=128.0).contains(&r.min_edge)
                && r.max_edge >= r.min_edge
                && r.max_edge <= 512.0
                && (0.125..=128.0).contains(&r.grid_step)
                && (0.1..=64.0).contains(&r.voxel_size),
            "invalid terrain resolution: minEdge 0.1..128, maxEdge >= minEdge (<=512), gridStep 0.125..128, voxelSize 0.1..64"
        );
        Ok(())
    }
}

/// Named material entry in the terrain triplanar palette.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TerrainMaterial {
    pub id: String,
    /// Optional project surface asset ID (or material asset ID) providing PBR maps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface: Option<String>,
    /// Fallback hex albedo color when `surface` is omitted.
    #[serde(default = "default_color")]
    pub color: String,
    #[serde(default = "default_roughness")]
    pub roughness: f32,
    #[serde(default)]
    pub metallic: f32,
    /// World-space triplanar tile repeat size in metres (default `4.0`).
    #[serde(default = "default_triplanar_meters")]
    pub triplanar_meters: f32,
    /// Height-contrast sharpness for layer transitions in `[0, 1]` (default `0.5`).
    #[serde(default = "default_half")]
    pub height_contrast: f32,
    /// Whether characters/NPCs can walk on this terrain material by default.
    #[serde(default = "default_true")]
    pub walkable: bool,
}

fn default_color() -> String {
    "#7a7a74".to_string()
}

fn default_roughness() -> f32 {
    0.85
}

fn default_triplanar_meters() -> f32 {
    4.0
}

fn default_half() -> f32 {
    0.5
}

/// Named geographic region referenced by modifiers and `pe-pcg`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SemanticRegion {
    pub id: String,
    pub shape: RegionShape,
    /// Smooth border transition distance in metres (default `8.0`).
    #[serde(default = "default_falloff")]
    pub falloff: f32,
    /// Optional semantic target elevation in metres for agent intent checks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elevation_hint: Option<f32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

fn default_falloff() -> f32 {
    8.0
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum RegionShape {
    Circle {
        center: [f32; 2],
        radius: f32,
    },
    Rect {
        min: [f32; 2],
        max: [f32; 2],
    },
    Polygon {
        points: Vec<[f32; 2]>,
    },
}

impl RegionShape {
    pub fn aabb_xz(&self) -> ([f32; 2], [f32; 2]) {
        match self {
            Self::Circle { center, radius } => (
                [center[0] - *radius, center[1] - *radius],
                [center[0] + *radius, center[1] + *radius],
            ),
            Self::Rect { min, max } => (*min, *max),
            Self::Polygon { points } => {
                let mut lo = [f32::INFINITY; 2];
                let mut hi = [f32::NEG_INFINITY; 2];
                for p in points {
                    lo[0] = lo[0].min(p[0]);
                    lo[1] = lo[1].min(p[1]);
                    hi[0] = hi[0].max(p[0]);
                    hi[1] = hi[1].max(p[1]);
                }
                (lo, hi)
            }
        }
    }

    pub fn center_xz(&self) -> [f32; 2] {
        match self {
            Self::Circle { center, .. } => *center,
            Self::Rect { min, max } => [0.5 * (min[0] + max[0]), 0.5 * (min[1] + max[1])],
            Self::Polygon { points } => {
                if points.is_empty() {
                    return [0.0; 2];
                }
                let n = points.len() as f32;
                let mut sum = [0.0f32; 2];
                for p in points {
                    sum[0] += p[0];
                    sum[1] += p[1];
                }
                [sum[0] / n, sum[1] / n]
            }
        }
    }

    pub fn validate(&self) -> Result<()> {
        match self {
            Self::Circle { center, radius } => {
                ensure!(
                    center.iter().all(|v| v.is_finite()) && radius.is_finite() && *radius > 0.0,
                    "circle region requires finite center and positive radius"
                );
            }
            Self::Rect { min, max } => {
                ensure!(
                    min.iter().all(|v| v.is_finite())
                        && max.iter().all(|v| v.is_finite())
                        && max[0] > min[0]
                        && max[1] > min[1],
                    "rect region requires finite min < max"
                );
            }
            Self::Polygon { points } => {
                ensure!(
                    points.len() >= 3 && points.len() <= MAX_POLY_POINTS,
                    "polygon region requires 3..={MAX_POLY_POINTS} points"
                );
                ensure!(
                    points.iter().all(|p| p.iter().all(|v| v.is_finite())),
                    "polygon region points must be finite"
                );
            }
        }
        Ok(())
    }
}

/// Ordered non-destructive terrain modifier.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum TerrainModifier {
    Landform(LandformModifier),
    Erosion(ErosionModifier),
    Pad(PadModifier),
    Road(RoadModifier),
    River(RiverModifier),
    Lake(LakeModifier),
    Cave(CaveModifier),
    Arch(ArchModifier),
    Overhang(OverhangModifier),
    Boolean(BooleanModifier),
    Noise3d(Noise3dModifier),
    Remesh(RemeshModifier),
    Weights(WeightsModifier),
    Paint(PaintModifier),
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum LandformPrimitive {
    #[default]
    Fbm,
    Ridged,
    VoronoiCrags,
    Mesa,
    Island,
    Valley,
    Dune,
    Terrace,
    Flat,
    Heightmap,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum BlendMode {
    #[default]
    Add,
    Replace,
    Max,
    Min,
    Multiply,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct InlineHeightmap {
    pub columns: u32,
    pub rows: u32,
    pub low: f32,
    pub high: f32,
    /// Normalized `[0, 1]` height samples in row-major order (`rows * columns`).
    pub values: Vec<f32>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct LandformModifier {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default)]
    pub primitive: LandformPrimitive,
    #[serde(default)]
    pub blend: BlendMode,
    #[serde(default)]
    pub seed_offset: u32,
    #[serde(default = "default_amplitude")]
    pub amplitude: f32,
    #[serde(default = "default_wavelength")]
    pub wavelength: f32,
    #[serde(default = "default_octaves")]
    pub octaves: u8,
    #[serde(default = "default_lacunarity")]
    pub lacunarity: f32,
    #[serde(default = "default_gain")]
    pub gain: f32,
    #[serde(default)]
    pub offset_y: f32,
    #[serde(default)]
    pub terrace_steps: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heightmap: Option<InlineHeightmap>,
}

fn default_amplitude() -> f32 {
    24.0
}

fn default_wavelength() -> f32 {
    120.0
}

fn default_octaves() -> u8 {
    5
}

fn default_lacunarity() -> f32 {
    2.0
}

fn default_gain() -> f32 {
    0.5
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ErosionModifier {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default = "default_erosion_iterations")]
    pub iterations: u32,
    #[serde(default)]
    pub hydraulic: HydraulicParams,
    #[serde(default)]
    pub thermal: ThermalParams,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
}

fn default_erosion_iterations() -> u32 {
    64
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct HydraulicParams {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_rain_rate")]
    pub rain_rate: f32,
    #[serde(default = "default_evaporation")]
    pub evaporation: f32,
    #[serde(default = "default_sediment_capacity")]
    pub sediment_capacity: f32,
    #[serde(default = "default_erosion_rate")]
    pub erosion_rate: f32,
    #[serde(default = "default_deposition_rate")]
    pub deposition_rate: f32,
    #[serde(default = "default_bedrock_depth")]
    pub bedrock_depth: f32,
    #[serde(default)]
    pub strata_strength: f32,
}

fn default_rain_rate() -> f32 {
    0.015
}
fn default_evaporation() -> f32 {
    0.02
}
fn default_sediment_capacity() -> f32 {
    1.2
}
fn default_erosion_rate() -> f32 {
    0.25
}
fn default_deposition_rate() -> f32 {
    0.25
}
fn default_bedrock_depth() -> f32 {
    8.0
}

impl Default for HydraulicParams {
    fn default() -> Self {
        Self {
            enabled: true,
            rain_rate: default_rain_rate(),
            evaporation: default_evaporation(),
            sediment_capacity: default_sediment_capacity(),
            erosion_rate: default_erosion_rate(),
            deposition_rate: default_deposition_rate(),
            bedrock_depth: default_bedrock_depth(),
            strata_strength: 0.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ThermalParams {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_talus_angle")]
    pub talus_angle_deg: f32,
    #[serde(default = "default_thermal_rate")]
    pub rate: f32,
    #[serde(default)]
    pub crumble: f32,
}

fn default_talus_angle() -> f32 {
    38.0
}
fn default_thermal_rate() -> f32 {
    0.25
}

impl Default for ThermalParams {
    fn default() -> Self {
        Self {
            enabled: true,
            talus_angle_deg: default_talus_angle(),
            rate: default_thermal_rate(),
            crumble: 0.0,
        }
    }
}

/// Anchor pointing either to a named region/pad or an explicit world `[x, z]`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum SpatialAnchor {
    Point([f32; 2]),
    Named(String),
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PadModifier {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<RegionShape>,
    /// Explicit target Y elevation in metres; omit for balanced cut/fill elevation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elevation: Option<f32>,
    #[serde(default = "default_skirt_width")]
    pub skirt_width: f32,
    #[serde(default = "default_bank_slope")]
    pub skirt_slope_deg: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<String>,
}

fn default_skirt_width() -> f32 {
    8.0
}

fn default_bank_slope() -> f32 {
    35.0
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RoadModifier {
    pub id: String,
    pub from: SpatialAnchor,
    pub to: SpatialAnchor,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waypoints: Vec<[f32; 2]>,
    #[serde(default = "default_road_width")]
    pub width: f32,
    /// Maximum allowed longitudinal road grade (rise / run, default `0.09` = 9%).
    #[serde(default = "default_max_grade")]
    pub max_grade: f32,
    #[serde(default = "default_bank_slope")]
    pub bank_slope_deg: f32,
    #[serde(default = "default_true")]
    pub auto_switchback: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<String>,
    #[serde(default = "default_clearance")]
    pub clearance_margin: f32,
}

fn default_road_width() -> f32 {
    4.5
}

fn default_max_grade() -> f32 {
    0.09
}

fn default_clearance() -> f32 {
    1.5
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "mode", rename_all = "camelCase", deny_unknown_fields)]
pub enum RiverSource {
    AutoFlow {
        #[serde(default = "default_min_accum", alias = "minAccumulation")]
        min_accumulation: f32,
        #[serde(default = "default_one")]
        count: u8,
    },
    Spline {
        points: Vec<[f32; 2]>,
    },
}

fn default_min_accum() -> f32 {
    0.35
}

fn default_one() -> u8 {
    1
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RiverModifier {
    pub id: String,
    pub source: RiverSource,
    #[serde(default = "default_river_width")]
    pub width: f32,
    #[serde(default = "default_river_depth")]
    pub depth: f32,
    #[serde(default = "default_bank_slope")]
    pub bank_slope_deg: f32,
    #[serde(default = "default_true")]
    pub monotonic: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bed_material: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bank_material: Option<String>,
}

fn default_river_width() -> f32 {
    6.0
}

fn default_river_depth() -> f32 {
    2.5
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct LakeModifier {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<RegionShape>,
    pub water_y: f32,
    #[serde(default = "default_lake_depth")]
    pub depth: f32,
    #[serde(default = "default_bank_slope")]
    pub shore_slope_deg: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bed_material: Option<String>,
}

fn default_lake_depth() -> f32 {
    4.0
}

/// 3D swept tunnel / cave carved via narrow-band SDF subtraction.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CaveModifier {
    pub id: String,
    /// 3D centerline points `[x, y, z]` in metres (at least 2).
    pub points: Vec<[f32; 3]>,
    /// Default cross-section radius in metres.
    #[serde(default = "default_cave_radius")]
    pub radius: f32,
    /// Optional per-point radii matching `points.len()`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub radii: Vec<f32>,
    /// Flatten the bottom of the tunnel (`0` = circular tube, `1` = flat walkable floor).
    #[serde(default = "default_floor_flatness")]
    pub floor_flatness: f32,
    #[serde(default = "default_rock_roughness_amp")]
    pub roughness_amplitude: f32,
    #[serde(default = "default_rock_roughness_wl")]
    pub roughness_wavelength: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wall_material: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub floor_material: Option<String>,
}

fn default_cave_radius() -> f32 {
    3.5
}
fn default_floor_flatness() -> f32 {
    0.75
}
fn default_rock_roughness_amp() -> f32 {
    0.45
}
fn default_rock_roughness_wl() -> f32 {
    4.0
}

/// Natural stone bridge / sea arch added via 3D SDF union.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ArchModifier {
    pub id: String,
    pub start: [f32; 3],
    pub end: [f32; 3],
    #[serde(default = "default_arch_rise")]
    pub rise: f32,
    #[serde(default = "default_arch_thickness")]
    pub thickness: f32,
    #[serde(default = "default_arch_width")]
    pub width: f32,
    #[serde(default = "default_rock_roughness_amp")]
    pub roughness_amplitude: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<String>,
}

fn default_arch_rise() -> f32 {
    10.0
}
fn default_arch_thickness() -> f32 {
    3.0
}
fn default_arch_width() -> f32 {
    5.0
}

/// 3D overhanging cliff ledge / sea-cliff undercut.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct OverhangModifier {
    pub id: String,
    /// Polyline along the cliff crest `[x, z]` in metres (at least 2 points).
    pub points: Vec<[f32; 2]>,
    pub base_y: f32,
    pub crest_y: f32,
    /// Horizontal undercut / overhang depth in metres.
    pub depth: f32,
    #[serde(default = "default_lip_thickness")]
    pub lip_thickness: f32,
    /// Horizontal outward facing direction `[dx, dz]` of the cliff face.
    pub direction: [f32; 2],
    #[serde(default = "default_rock_roughness_amp")]
    pub roughness_amplitude: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<String>,
}

fn default_lip_thickness() -> f32 {
    2.5
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum BooleanOp {
    Add,
    #[default]
    Subtract,
    SmoothAdd,
    SmoothSubtract,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum BooleanShape {
    #[default]
    Sphere,
    Box,
    Capsule,
    Cylinder,
    Ellipsoid,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct BooleanModifier {
    pub id: String,
    #[serde(default)]
    pub op: BooleanOp,
    #[serde(default = "default_smooth_k")]
    pub smooth_k: f32,
    #[serde(default)]
    pub shape: BooleanShape,
    pub center: [f32; 3],
    #[serde(default)]
    pub rotation_deg: [f32; 3],
    pub size: [f32; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<String>,
}

fn default_smooth_k() -> f32 {
    1.5
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Noise3dModifier {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default = "default_rock_roughness_amp")]
    pub amplitude: f32,
    #[serde(default = "default_rock_roughness_wl")]
    pub wavelength: f32,
    #[serde(default = "default_three")]
    pub octaves: u8,
    #[serde(default)]
    pub min_slope_deg: f32,
    #[serde(default)]
    pub seed_offset: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
}

fn default_three() -> u8 {
    3
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RemeshModifier {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub min_edge: f32,
    pub max_edge: f32,
    #[serde(default = "default_half")]
    pub curvature_weight: f32,
    #[serde(default = "default_true")]
    pub gameplay_boost: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct WeightsModifier {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub rules: Vec<WeightRule>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct WeightRule {
    pub material: String,
    #[serde(default = "default_one_f32")]
    pub strength: f32,
    #[serde(default = "default_half")]
    pub sharpness: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_elevation: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_elevation: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_slope_deg: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_slope_deg: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_curvature: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_curvature: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_flow: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_wear: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_sediment: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_talus: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_wetness: Option<f32>,
    #[serde(default)]
    pub cave_interior: bool,
    #[serde(default)]
    pub ceiling: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
}

fn default_one_f32() -> f32 {
    1.0
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum PaintMode {
    #[default]
    Set,
    Add,
    Erase,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PaintModifier {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub material: String,
    pub points: Vec<[f32; 2]>,
    pub radius: f32,
    #[serde(default = "default_half")]
    pub core: f32,
    #[serde(default = "default_one_f32")]
    pub weight: f32,
    #[serde(default)]
    pub mode: PaintMode,
}

impl TerrainModifier {
    pub fn is_volumetric_3d(&self) -> bool {
        matches!(
            self,
            Self::Cave(_) | Self::Arch(_) | Self::Overhang(_) | Self::Boolean(_) | Self::Noise3d(_)
        )
    }

    pub fn kind_name(&self) -> &'static str {
        match self {
            Self::Landform(_) => "landform",
            Self::Erosion(_) => "erosion",
            Self::Pad(_) => "pad",
            Self::Road(_) => "road",
            Self::River(_) => "river",
            Self::Lake(_) => "lake",
            Self::Cave(_) => "cave",
            Self::Arch(_) => "arch",
            Self::Overhang(_) => "overhang",
            Self::Boolean(_) => "boolean",
            Self::Noise3d(_) => "noise3d",
            Self::Remesh(_) => "remesh",
            Self::Weights(_) => "weights",
            Self::Paint(_) => "paint",
        }
    }
}

impl TerrainSpec {
    /// Validate the complete terrain specification with actionable error messages.
    pub fn validate(&self) -> Result<()> {
        ensure!(
            world::valid_id(&self.id),
            "invalid terrain id {:?}: use letters, digits, underscores, dots or hyphens",
            self.id
        );
        self.bounds.validate()?;
        ensure!(
            self.partition_size.is_finite()
                && (MIN_PARTITION_SIZE..=MAX_PARTITION_SIZE).contains(&self.partition_size),
            "partitionSize must be within {MIN_PARTITION_SIZE}..={MAX_PARTITION_SIZE} metres"
        );
        self.resolution.validate()?;

        ensure!(
            !self.materials.is_empty() && self.materials.len() <= MAX_MATERIALS,
            "terrain must declare 1..={MAX_MATERIALS} materials"
        );
        let mut mat_ids = BTreeSet::new();
        for m in &self.materials {
            ensure!(
                world::valid_id(&m.id),
                "invalid terrain material id {:?}",
                m.id
            );
            ensure!(
                mat_ids.insert(m.id.as_str()),
                "duplicate terrain material id {:?}",
                m.id
            );
            ensure!(
                world::valid_color(&m.color),
                "invalid hex color {:?} on terrain material {:?}",
                m.color,
                m.id
            );
            ensure!(
                (0.0..=1.0).contains(&m.roughness)
                    && (0.0..=1.0).contains(&m.metallic)
                    && (0.0..=1.0).contains(&m.height_contrast)
                    && m.triplanar_meters.is_finite()
                    && (0.1..=1000.0).contains(&m.triplanar_meters),
                "invalid shading parameters on terrain material {:?}",
                m.id
            );
        }

        ensure!(
            self.regions.len() <= MAX_REGIONS,
            "terrain may declare at most {MAX_REGIONS} semantic regions"
        );
        let mut region_ids = BTreeSet::new();
        for r in &self.regions {
            ensure!(world::valid_id(&r.id), "invalid region id {:?}", r.id);
            ensure!(
                region_ids.insert(r.id.as_str()),
                "duplicate region id {:?}",
                r.id
            );
            r.shape.validate()?;
            ensure!(
                r.falloff.is_finite() && (0.0..=4096.0).contains(&r.falloff),
                "region {:?} falloff must be within 0..=4096 m",
                r.id
            );
            if let Some(y) = r.elevation_hint {
                ensure!(y.is_finite(), "region {:?} elevationHint must be finite", r.id);
            }
        }

        ensure!(
            self.modifiers.len() <= MAX_MODIFIERS,
            "terrain may declare at most {MAX_MODIFIERS} modifiers"
        );

        let mut named_anchors: BTreeSet<&str> = region_ids.clone();
        for m in &self.modifiers {
            if let TerrainModifier::Pad(pad) = m {
                ensure!(world::valid_id(&pad.id), "invalid pad id {:?}", pad.id);
                named_anchors.insert(pad.id.as_str());
            }
        }

        let check_region = |reg: &Option<String>, ctx: &str| -> Result<()> {
            if let Some(r) = reg {
                ensure!(
                    region_ids.contains(r.as_str()),
                    "{ctx} references unknown region {r:?}"
                );
            }
            Ok(())
        };
        let check_mat = |mat: &Option<String>, ctx: &str| -> Result<()> {
            if let Some(id) = mat {
                ensure!(
                    mat_ids.contains(id.as_str()),
                    "{ctx} references unknown terrain material {id:?}"
                );
            }
            Ok(())
        };

        for (idx, modifier) in self.modifiers.iter().enumerate() {
            let ctx = format!("modifier[{idx}] ({})", modifier.kind_name());
            match modifier {
                TerrainModifier::Landform(lf) => {
                    check_region(&lf.region, &ctx)?;
                    ensure!(
                        lf.amplitude.is_finite()
                            && lf.wavelength.is_finite()
                            && lf.wavelength > 0.0
                            && lf.octaves <= 12
                            && lf.lacunarity.is_finite()
                            && (1.0..=8.0).contains(&lf.lacunarity)
                            && lf.gain.is_finite()
                            && (0.0..=1.0).contains(&lf.gain)
                            && lf.offset_y.is_finite(),
                        "{ctx} has out-of-range landform noise parameters"
                    );
                    if lf.primitive == LandformPrimitive::Heightmap {
                        let Some(hm) = &lf.heightmap else {
                            bail!("{ctx} with primitive \"heightmap\" requires a heightmap object");
                        };
                        ensure!(
                            (2..=MAX_HEIGHTMAP_DIM).contains(&hm.columns)
                                && (2..=MAX_HEIGHTMAP_DIM).contains(&hm.rows),
                            "{ctx} heightmap dimensions must be 2..={MAX_HEIGHTMAP_DIM}"
                        );
                        ensure!(
                            hm.low.is_finite() && hm.high.is_finite() && hm.high >= hm.low,
                            "{ctx} heightmap low/high must be finite with high >= low"
                        );
                        let expected_len = (hm.columns as usize)
                            .checked_mul(hm.rows as usize)
                            .ok_or_else(|| anyhow::anyhow!("{ctx} heightmap dimensions overflow"))?;
                        ensure!(
                            hm.values.len() == expected_len,
                            "{ctx} heightmap values length must equal columns * rows"
                        );
                        ensure!(
                            hm.values.iter().all(|v| v.is_finite()),
                            "{ctx} heightmap values must be finite"
                        );
                    }
                }
                TerrainModifier::Erosion(er) => {
                    check_region(&er.region, &ctx)?;
                    ensure!(
                        (1..=2048).contains(&er.iterations),
                        "{ctx} iterations must be within 1..=2048"
                    );
                    ensure!(
                        er.hydraulic.rain_rate >= 0.0
                            && er.hydraulic.evaporation >= 0.0
                            && er.hydraulic.evaporation <= 1.0
                            && er.hydraulic.sediment_capacity >= 0.0
                            && er.hydraulic.erosion_rate >= 0.0
                            && er.hydraulic.deposition_rate >= 0.0
                            && er.hydraulic.bedrock_depth >= 0.0
                            && er.hydraulic.strata_strength >= 0.0,
                        "{ctx} hydraulic parameters must be non-negative (evaporation <= 1)"
                    );
                    ensure!(
                        (5.0..=85.0).contains(&er.thermal.talus_angle_deg)
                            && (0.0..=1.0).contains(&er.thermal.rate)
                            && (0.0..=1.0).contains(&er.thermal.crumble),
                        "{ctx} thermal parameters out of range"
                    );
                }
                TerrainModifier::Pad(pad) => {
                    ensure!(world::valid_id(&pad.id), "{ctx} has invalid pad id");
                    check_region(&pad.region, &ctx)?;
                    check_mat(&pad.material, &ctx)?;
                    ensure!(
                        pad.region.is_some() || pad.shape.is_some(),
                        "{ctx} requires either region or shape"
                    );
                    if let Some(shape) = &pad.shape {
                        shape.validate()?;
                    }
                    ensure!(
                        pad.skirt_width.is_finite()
                            && pad.skirt_width >= 0.0
                            && (5.0..=85.0).contains(&pad.skirt_slope_deg),
                        "{ctx} invalid skirt parameters"
                    );
                }
                TerrainModifier::Road(road) => {
                    ensure!(world::valid_id(&road.id), "{ctx} has invalid road id");
                    check_mat(&road.material, &ctx)?;
                    for (label, anchor) in [("from", &road.from), ("to", &road.to)] {
                        match anchor {
                            SpatialAnchor::Point(p) => {
                                ensure!(p.iter().all(|v| v.is_finite()), "{ctx} {label} point not finite");
                            }
                            SpatialAnchor::Named(name) => {
                                ensure!(
                                    named_anchors.contains(name.as_str()),
                                    "{ctx} {label} references unknown region or pad {name:?}"
                                );
                            }
                        }
                    }
                    ensure!(
                        road.width.is_finite()
                            && (0.5..=256.0).contains(&road.width)
                            && road.max_grade.is_finite()
                            && (0.01..=1.0).contains(&road.max_grade)
                            && (5.0..=85.0).contains(&road.bank_slope_deg)
                            && road.clearance_margin >= 0.0,
                        "{ctx} road dimensions or grade out of range"
                    );
                }
                TerrainModifier::River(river) => {
                    ensure!(world::valid_id(&river.id), "{ctx} has invalid river id");
                    check_mat(&river.bed_material, &ctx)?;
                    check_mat(&river.bank_material, &ctx)?;
                    ensure!(
                        (0.5..=1024.0).contains(&river.width)
                            && (0.1..=256.0).contains(&river.depth)
                            && (5.0..=85.0).contains(&river.bank_slope_deg),
                        "{ctx} river dimensions out of range"
                    );
                    match &river.source {
                        RiverSource::AutoFlow {
                            min_accumulation,
                            count,
                        } => {
                            ensure!(
                                (0.0..=1.0).contains(min_accumulation) && (1..=128).contains(count),
                                "{ctx} autoFlow requires minAccumulation in 0..=1 and count 1..=128"
                            );
                        }
                        RiverSource::Spline { points } => {
                            ensure!(
                                points.len() >= 2 && points.len() <= MAX_POLY_POINTS,
                                "{ctx} river spline requires 2..={MAX_POLY_POINTS} points"
                            );
                            ensure!(
                                points.iter().all(|p| p.iter().all(|v| v.is_finite())),
                                "{ctx} river spline points must be finite"
                            );
                        }
                    }
                }
                TerrainModifier::Lake(lake) => {
                    ensure!(world::valid_id(&lake.id), "{ctx} has invalid lake id");
                    check_region(&lake.region, &ctx)?;
                    check_mat(&lake.bed_material, &ctx)?;
                    ensure!(
                        lake.region.is_some() || lake.shape.is_some(),
                        "{ctx} requires either region or shape"
                    );
                    if let Some(shape) = &lake.shape {
                        shape.validate()?;
                    }
                    ensure!(
                        lake.water_y.is_finite()
                            && lake.depth.is_finite()
                            && lake.depth > 0.0
                            && (5.0..=85.0).contains(&lake.shore_slope_deg),
                        "{ctx} lake parameters out of range"
                    );
                }
                TerrainModifier::Cave(cave) => {
                    ensure!(world::valid_id(&cave.id), "{ctx} has invalid cave id");
                    check_mat(&cave.wall_material, &ctx)?;
                    check_mat(&cave.floor_material, &ctx)?;
                    ensure!(
                        cave.points.len() >= 2 && cave.points.len() <= MAX_POLY_POINTS,
                        "{ctx} cave requires 2..={MAX_POLY_POINTS} 3D centerline points"
                    );
                    ensure!(
                        cave.points.iter().all(|p| p.iter().all(|v| v.is_finite())),
                        "{ctx} cave points must be finite"
                    );
                    ensure!(
                        cave.radius.is_finite() && (0.5..=256.0).contains(&cave.radius),
                        "{ctx} cave radius must be within 0.5..=256 m"
                    );
                    ensure!(
                        cave.radii.is_empty() || cave.radii.len() == cave.points.len(),
                        "{ctx} cave radii must be empty or match points.len()"
                    );
                    ensure!(
                        cave.radii.iter().all(|r| r.is_finite() && (0.5..=256.0).contains(r)),
                        "{ctx} cave radii entries must be within 0.5..=256 m"
                    );
                    ensure!(
                        (0.0..=1.0).contains(&cave.floor_flatness)
                            && cave.roughness_amplitude >= 0.0
                            && cave.roughness_wavelength > 0.0,
                        "{ctx} cave shape parameters out of range"
                    );
                }
                TerrainModifier::Arch(arch) => {
                    ensure!(world::valid_id(&arch.id), "{ctx} has invalid arch id");
                    check_mat(&arch.material, &ctx)?;
                    ensure!(
                        arch.start.iter().all(|v| v.is_finite())
                            && arch.end.iter().all(|v| v.is_finite())
                            && arch.rise > 0.0
                            && arch.thickness > 0.2
                            && arch.width > 0.2,
                        "{ctx} arch parameters out of range"
                    );
                }
                TerrainModifier::Overhang(ov) => {
                    ensure!(world::valid_id(&ov.id), "{ctx} has invalid overhang id");
                    check_mat(&ov.material, &ctx)?;
                    ensure!(
                        ov.points.len() >= 2 && ov.points.len() <= MAX_POLY_POINTS,
                        "{ctx} overhang requires 2..={MAX_POLY_POINTS} crest points"
                    );
                    ensure!(
                        ov.crest_y > ov.base_y
                            && ov.depth > 0.1
                            && ov.lip_thickness > 0.2
                            && (ov.direction[0] * ov.direction[0] + ov.direction[1] * ov.direction[1])
                                > 1e-6,
                        "{ctx} overhang parameters invalid"
                    );
                }
                TerrainModifier::Boolean(b) => {
                    ensure!(world::valid_id(&b.id), "{ctx} has invalid boolean id");
                    check_mat(&b.material, &ctx)?;
                    ensure!(
                        b.center.iter().all(|v| v.is_finite())
                            && b.rotation_deg.iter().all(|v| v.is_finite())
                            && b.size.iter().all(|v| v.is_finite() && *v > 0.05)
                            && b.smooth_k >= 0.0,
                        "{ctx} boolean parameters invalid"
                    );
                }
                TerrainModifier::Noise3d(n) => {
                    check_region(&n.region, &ctx)?;
                    ensure!(
                        n.amplitude.is_finite()
                            && n.wavelength > 0.0
                            && n.octaves <= 8
                            && (0.0..=90.0).contains(&n.min_slope_deg),
                        "{ctx} noise3d parameters out of range"
                    );
                }
                TerrainModifier::Remesh(rm) => {
                    check_region(&rm.region, &ctx)?;
                    ensure!(
                        (0.1..=128.0).contains(&rm.min_edge)
                            && rm.max_edge >= rm.min_edge
                            && rm.max_edge <= 512.0
                            && (0.0..=1.0).contains(&rm.curvature_weight),
                        "{ctx} remesh parameters out of range"
                    );
                }
                TerrainModifier::Weights(w) => {
                    ensure!(!w.rules.is_empty(), "{ctx} requires at least one weight rule");
                    for rule in &w.rules {
                        ensure!(
                            mat_ids.contains(rule.material.as_str()),
                            "{ctx} weight rule references unknown material {:?}",
                            rule.material
                        );
                        ensure!(
                            (0.0..=1.0).contains(&rule.strength)
                                && (0.0..=1.0).contains(&rule.sharpness),
                            "{ctx} weight rule strength/sharpness must be in 0..=1"
                        );
                        check_region(&rule.region, &ctx)?;
                    }
                }
                TerrainModifier::Paint(pt) => {
                    ensure!(
                        mat_ids.contains(pt.material.as_str()),
                        "{ctx} paint references unknown material {:?}",
                        pt.material
                    );
                    ensure!(
                        !pt.points.is_empty()
                            && pt.points.len() <= MAX_POLY_POINTS
                            && pt.points.iter().all(|p| p.iter().all(|v| v.is_finite()))
                            && pt.radius > 0.0
                            && (0.0..=1.0).contains(&pt.core)
                            && (0.0..=1.0).contains(&pt.weight),
                        "{ctx} paint stroke parameters out of range"
                    );
                }
            }
        }

        for tag in &self.tags {
            ensure!(world::valid_id(tag), "invalid terrain tag {tag:?}");
        }

        Ok(())
    }

    pub fn region(&self, id: &str) -> Option<&SemanticRegion> {
        self.regions.iter().find(|r| r.id == id)
    }

    pub fn material_index(&self, id: &str) -> Option<usize> {
        self.materials.iter().position(|m| m.id == id)
    }

    /// Returns `true` if any modifier in the stack introduces true 3D volumetric geometry.
    pub fn has_volumetric_3d(&self) -> bool {
        self.modifiers.iter().any(TerrainModifier::is_volumetric_3d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn river_source_auto_flow_accepts_camel_and_snake_case() {
        let camel: RiverSource =
            serde_json::from_str(r#"{"mode":"autoFlow","minAccumulation":0.42,"count":2}"#)
                .expect("camelCase minAccumulation must parse");
        let snake: RiverSource =
            serde_json::from_str(r#"{"mode":"autoFlow","min_accumulation":0.42,"count":2}"#)
                .expect("snake_case min_accumulation must remain supported");
        assert_eq!(camel, snake);
    }
}
