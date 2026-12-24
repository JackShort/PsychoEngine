//! Unified schema for `pe-ocean`: spectral JONSWAP ocean, bounded hydrology
//! (Ocean/Lake/River/Waterfall/DryDeck), scheduled ripples, and entity components
//! (`ocean.Hull`, `ocean.Piece`, `ocean.PieceParts`, `ocean.Rock`).
//!
//! All spatial quantities are SI metres, velocities m/s, densities kg/m³, and
//! angles radians. Horizontal coordinates use XZ and Y points up.

use glam::{Vec2, Vec3, Vec3Swizzles};
use pe_macros::PluginComponent;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;
use std::f32::consts::TAU;
use world::{Issue, Project, Result, valid_id};

pub const MAX_TILES: usize = world::budgets::SAFE_MAX_COUNT;
pub const MAX_WAVES: usize = world::budgets::SAFE_MAX_COUNT;
pub const MAX_WAVES_PER_BODY: usize = world::budgets::SAFE_MAX_COUNT;
pub const MAX_DRY: usize = world::budgets::SAFE_MAX_COUNT;
pub const MAX_WAKES: usize = world::budgets::SAFE_MAX_COUNT;
pub const MAX_HULLS: usize = world::budgets::SAFE_MAX_COUNT;
pub const MAX_PIECES: usize = world::budgets::SAFE_MAX_COUNT;
pub const MAX_COMPOUND_PARTS: usize = world::budgets::SAFE_MAX_COUNT;
pub const MAX_ROCKS: usize = world::budgets::SAFE_MAX_COUNT;
pub const MAX_IMPULSES: usize = world::budgets::SAFE_MAX_COUNT;
pub const MAX_RIPPLES_PER_PLAN: usize = world::budgets::SAFE_MAX_COUNT;
/// Minimum/initial GPU hydrology storage buffer word count (`256 × vec4f` = 4 KiB).
/// Grows dynamically whenever a scene has more patches, waves, dry decks, or wakes.
pub const HYDRO_GPU_WORDS: usize = 256;
pub const HYDRO_GPU_BYTES: u64 = (HYDRO_GPU_WORDS as u64) * 16;
pub const DEFAULT_SPRAY_CAPACITY: u32 = 12_288;
pub const MAX_SPRAY_CAPACITY: u32 = 16_777_216;

/// Bitmask for `SpectralConfig::sources` (`0..=511`).
pub mod source_bits {
    pub const WHITECAPS: u32 = 1 << 0;
    pub const SURF: u32 = 1 << 1;
    pub const HULL_WAKE: u32 = 1 << 2;
    pub const RIPPLES: u32 = 1 << 3;
    pub const CREST_SPRAY: u32 = 1 << 4;
    pub const ROCK_SPRAY: u32 = 1 << 5;
    pub const BOW_SPRAY: u32 = 1 << 6;
    pub const STERN_SPRAY: u32 = 1 << 7;
    pub const BATHYMETRY: u32 = 1 << 8;
    pub const ALL: u32 = 511;
}

/// Project-level configuration stored under `game.pluginConfigs["ocean"]`.
///
/// Unifies spectral JONSWAP ocean settings, bounded hydrology bodies, dry
/// exclusion boxes, and optional scheduled ripple events.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct OceanConfig {
    /// Optional spectral JONSWAP ocean + coastal shallow-water + spray simulation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spectral: Option<SpectralConfig>,
    /// Optional bounded hydrology bodies (Ocean, Lake, River, Waterfall).
    /// May coexist with `spectral`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub bodies: Vec<WaterBody>,
    /// Dry-volume exclusion boxes clipping both bounded bodies and spectral water.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub dry: Vec<DryDeck>,
    /// Optional scheduled ripple events (authored via `ocean.create` / `ocean.edit`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ripples: Vec<ScheduledRipple>,
}

fn default_spray_capacity() -> u32 {
    DEFAULT_SPRAY_CAPACITY
}
fn is_default_spray_capacity(v: &u32) -> bool {
    *v == DEFAULT_SPRAY_CAPACITY
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct SpectralConfig {
    pub level: f32,
    pub wind: [f32; 2],
    pub fetch: f32,
    pub current: [f32; 2],
    pub swell_a: [f32; 4],
    pub swell_b: [f32; 4],
    pub seed: u32,
    pub sources: u32,
    pub weather: f32,
    pub foam_life: f32,
    pub density: f32,
    /// GPU spray droplet pool capacity (defaults to 12,288; growable up to hardware limits).
    #[serde(default = "default_spray_capacity", skip_serializing_if = "is_default_spray_capacity")]
    pub spray_capacity: u32,
}

impl Default for SpectralConfig {
    fn default() -> Self {
        Self {
            level: 0.0,
            wind: [-10.0, 0.0],
            fetch: 90_000.0,
            current: [0.0, 0.0],
            swell_a: [-1.0, 0.2, 0.75, 38.0],
            swell_b: [-0.4, -1.0, 0.2, 16.0],
            seed: 0,
            sources: source_bits::ALL,
            weather: 0.25,
            foam_life: 1.0,
            density: 1025.0,
            spray_capacity: DEFAULT_SPRAY_CAPACITY,
        }
    }
}

impl SpectralConfig {
    pub fn validate(&self) -> Result<()> {
        if !self.level.is_finite() || !(-9000.0..=9000.0).contains(&self.level) {
            return Err("ocean.spectral.level must be within [-9000, 9000] m".into());
        }
        if !self.wind.iter().all(|v| v.is_finite() && (-50.0..=50.0).contains(v)) {
            return Err("ocean.spectral.wind components must be within [-50, 50] m/s".into());
        }
        if !self.fetch.is_finite() || !(1.0..=10_000_000.0).contains(&self.fetch) {
            return Err("ocean.spectral.fetch must be within [1, 10000000] m".into());
        }
        if !self.current.iter().all(|v| v.is_finite() && (-80.0..=80.0).contains(v)) {
            return Err("ocean.spectral.current components must be within [-80, 80] m/s".into());
        }
        for (name, sw) in [("swellA", self.swell_a), ("swellB", self.swell_b)] {
            if !sw.iter().all(|v| v.is_finite() && (-192.0..=192.0).contains(v)) {
                return Err(format!(
                    "ocean.spectral.{name} components must be finite within [-192, 192]"
                ));
            }
        }
        if self.seed > 16_777_215 {
            return Err("ocean.spectral.seed must be within [0, 16777215]".into());
        }
        if self.sources > source_bits::ALL {
            return Err("ocean.spectral.sources must be within [0, 511]".into());
        }
        if !self.weather.is_finite() || !(0.0..=1.0).contains(&self.weather) {
            return Err("ocean.spectral.weather must be within [0, 1]".into());
        }
        if !self.foam_life.is_finite() || !(0.05..=10.0).contains(&self.foam_life) {
            return Err("ocean.spectral.foamLife must be within [0.05, 10]".into());
        }
        if !self.density.is_finite() || !(1.0..=2000.0).contains(&self.density) {
            return Err("ocean.spectral.density must be within [1, 2000] kg/m^3".into());
        }
        if !(64..=MAX_SPRAY_CAPACITY).contains(&self.spray_capacity) {
            return Err(format!(
                "ocean.spectral.sprayCapacity must be within [64, {MAX_SPRAY_CAPACITY}]"
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ScheduledRipple {
    pub tick: u32,
    pub point: [f32; 2],
    pub amplitude: f32,
    pub radius: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[repr(u8)]
pub enum WaterKind {
    Ocean = 1,
    Lake = 2,
    River = 3,
    Waterfall = 4,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WaterBody {
    pub id: String,
    #[serde(default)]
    pub flow: [f32; 2],
    #[serde(default = "one")]
    pub density: f32,
    #[serde(default = "default_drag")]
    pub drag: f32,
    /// How much foam the shoreline draws where the water is shallow: 1 as
    /// usual, 0 none. Wakes and breaking crests keep theirs.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub shore_foam: f32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waves: Vec<HarmonicWave>,
    #[serde(flatten)]
    pub shape: WaterShape,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", deny_unknown_fields, rename_all = "camelCase")]
pub enum WaterShape {
    Ocean {
        #[serde(default)]
        height: Option<f32>,
    },
    Lake {
        #[serde(default)]
        height: Option<f32>,
        center: [f32; 2],
        radius: [f32; 2],
        #[serde(default)]
        yaw: f32,
    },
    River {
        points: Vec<[f32; 3]>,
        width: f32,
        #[serde(default = "one")]
        speed: f32,
    },
    Waterfall {
        edge: [[f32; 2]; 2],
        top: f32,
        bottom: f32,
        #[serde(default = "default_thickness")]
        thickness: f32,
        #[serde(default = "default_drop_speed")]
        speed: f32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct HarmonicWave {
    pub amplitude: f32,
    pub direction: [f32; 2],
    pub wavelength: f32,
    /// Deep-water phase speed is used when absent.
    #[serde(default)]
    pub speed: Option<f32>,
    #[serde(default)]
    pub phase: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct DryDeck {
    pub center: [f32; 3],
    /// Full extents. Water sheets are clipped wherever they cross the box.
    pub size: [f32; 3],
    #[serde(default)]
    pub yaw: f32,
    /// Use body-local coordinates for decks moving with a vessel.
    #[serde(default)]
    pub follow: Option<String>,
}

fn one() -> f32 {
    1.0
}
fn is_one(v: &f32) -> bool {
    *v == 1.0
}
fn default_drag() -> f32 {
    2.5
}
fn default_thickness() -> f32 {
    0.25
}
fn default_drop_speed() -> f32 {
    4.0
}
pub(crate) fn valid_xy(v: [f32; 2]) -> bool {
    v.into_iter().all(|c| c.is_finite() && c.abs() <= 100_000.0)
}
pub(crate) fn valid_altitude(v: f32) -> bool {
    v.is_finite() && v.abs() <= 100_000.0
}
fn valid_size(v: f32) -> bool {
    v.is_finite() && (0.01..=100_000.0).contains(&v)
}

impl OceanConfig {
    /// Parse `game.pluginConfigs["ocean"]`, tolerating `null`/`true` (empty config) or JSON object.
    pub fn from_value(value: &Value) -> Result<Self> {
        match value {
            Value::Null | Value::Bool(true) => Ok(Self::default()),
            Value::Bool(false) => Err("ocean plugin is explicitly disabled".into()),
            other => world::parse_json_value::<Self>(other)
                .map_err(|e| format!("invalid ocean plugin config: {e}")),
        }
    }

    pub fn from_project(project: &Project) -> Result<Option<Self>> {
        let Some(raw) = project.game.plugin_configs.get("ocean") else {
            return Ok(None);
        };
        if matches!(raw, Value::Bool(false)) {
            return Ok(None);
        }
        Self::from_value(raw).map(Some)
    }

    /// Validate full config (allows an empty `{}` spectral-ready config for script configuration).
    pub fn validate(&self) -> Result<()> {
        if let Some(spectral) = &self.spectral {
            spectral.validate()?;
        }
        if self.bodies.len() > MAX_TILES || self.dry.len() > MAX_DRY {
            return Err(format!(
                "hydrology supports at most {MAX_TILES} water bodies and {MAX_DRY} dry boxes"
            ));
        }
        if self.spectral.is_none() && self.bodies.is_empty() && !self.dry.is_empty() {
            return Err("hydrology requires at least 1 water body or spectral ocean alongside dry boxes".into());
        }
        self.validate_bodies_and_dry()?;
        self.validate_ripples()?;
        Ok(())
    }

    /// Strict validation used by `water.configure`: requires spectral config or >= 1 water body.
    pub fn validate_non_empty(&self) -> Result<()> {
        if self.spectral.is_none() && self.bodies.is_empty() {
            return Err("hydrology requires at least 1 water body or spectral ocean".into());
        }
        self.validate()
    }

    fn validate_bodies_and_dry(&self) -> Result<()> {
        let mut names = BTreeSet::new();
        let mut tiles = 0usize;
        let mut waves = 0usize;
        for b in &self.bodies {
            let id = &b.id;
            if !valid_id(id)
                || !names.insert(id.as_str())
                || !b.flow.iter().all(|v| v.is_finite() && v.abs() <= 100.0)
                || !b.density.is_finite()
                || !(0.01..=10.0).contains(&b.density)
                || !b.drag.is_finite()
                || !(0.0..=100.0).contains(&b.drag)
                || !(0.0..=1.0).contains(&b.shore_foam)
            {
                return Err(format!(
                    "water {id}: expected unique ID, flow within ±100 m/s, density 0.01–10, drag 0–100 and shoreFoam 0–1"
                ));
            }
            let valid = match &b.shape {
                WaterShape::Ocean { height } => height.is_none_or(valid_altitude),
                WaterShape::Lake {
                    height,
                    center,
                    radius,
                    yaw,
                } => {
                    height.is_none_or(valid_altitude)
                        && valid_xy(*center)
                        && radius.iter().copied().all(valid_size)
                        && yaw.is_finite()
                        && yaw.abs() <= 100.0
                }
                WaterShape::River {
                    points,
                    width,
                    speed,
                } => {
                    if points.len() < 2 || points.len() - 1 > MAX_TILES {
                        return Err(format!("water {id}: expected at least 2 river points"));
                    }
                    tiles = tiles.saturating_add(points.len() - 2);
                    valid_size(*width)
                        && speed.is_finite()
                        && speed.abs() <= 100.0
                        && points.iter().all(|p| p.iter().copied().all(valid_altitude))
                        && points.windows(2).all(|p| {
                            let d = Vec3::from(p[1]) - Vec3::from(p[0]);
                            let length = d.xz().length();
                            length >= 0.01 && d.y.abs() <= length * 4.0
                        })
                }
                WaterShape::Waterfall {
                    edge,
                    top,
                    bottom,
                    thickness,
                    speed,
                } => {
                    edge.iter().copied().all(valid_xy)
                        && (Vec2::from(edge[1]) - Vec2::from(edge[0])).length() >= 0.01
                        && valid_altitude(*top)
                        && valid_altitude(*bottom)
                        && top - bottom >= 0.01
                        && thickness.is_finite()
                        && (0.01..=10.0).contains(thickness)
                        && speed.is_finite()
                        && (0.0..=100.0).contains(speed)
                        && b.waves.is_empty()
                }
            };
            if !valid {
                return Err(format!(
                    "water {id}: invalid finite geometry or flow. Use distinct horizontal points and waterfall top above bottom"
                ));
            }
            tiles = tiles.saturating_add(1);
            waves = waves.saturating_add(b.waves.len());
            if tiles > MAX_TILES || waves > MAX_WAVES || b.waves.len() > MAX_WAVES_PER_BODY {
                return Err(format!(
                    "hydrology exceeds overflow guard (patches={tiles}, waves={waves})"
                ));
            }
            let mut steepness = 0.0f32;
            for w in &b.waves {
                if !w.amplitude.is_finite()
                    || !(0.0..=10.0).contains(&w.amplitude)
                    || !w.wavelength.is_finite()
                    || !(0.1..=10_000.0).contains(&w.wavelength)
                    || !valid_xy(w.direction)
                    || Vec2::from(w.direction).length() < 0.0001
                    || !w.speed.is_none_or(|s| s.is_finite() && s.abs() <= 100.0)
                    || !w.phase.is_finite()
                    || w.phase.abs() > 1000.0
                {
                    return Err(format!(
                        "water {id}: invalid wave amplitude, direction, wavelength, phase or speed"
                    ));
                }
                steepness += w.amplitude * TAU / w.wavelength;
            }
            if steepness > 1.0 {
                return Err(format!("water {id}: combined wave steepness exceeds one"));
            }
        }
        for (i, d) in self.dry.iter().enumerate() {
            if !d.center.iter().copied().all(valid_altitude)
                || !d.size.iter().copied().all(valid_size)
                || !d.yaw.is_finite()
                || d.yaw.abs() > 100.0
                || d.follow.as_ref().is_some_and(|k| !valid_id(k))
            {
                return Err(format!(
                    "hydrology.dry[{i}]: expected finite center, positive size, yaw and an optional body ID"
                ));
            }
        }
        Ok(())
    }

    fn validate_ripples(&self) -> Result<()> {
        if self.ripples.len() > MAX_RIPPLES_PER_PLAN {
            return Err(format!(
                "ocean.ripples supports at most {MAX_RIPPLES_PER_PLAN} scheduled ripples"
            ));
        }
        let mut prev_tick: Option<u32> = None;
        for (i, r) in self.ripples.iter().enumerate() {
            if r.tick == 0 {
                return Err(format!("ocean.ripples[{i}].tick must be >= 1"));
            }
            if prev_tick.is_some_and(|prev| r.tick < prev) {
                return Err(format!(
                    "ocean.ripples[{i}] precedes an earlier entry; sort by tick"
                ));
            }
            prev_tick = Some(r.tick);
            if !valid_xy(r.point)
                || !r.amplitude.is_finite()
                || !(-3.0..=3.0).contains(&r.amplitude)
                || !r.radius.is_finite()
                || !(0.1..=16.0).contains(&r.radius)
            {
                return Err(format!(
                    "ocean.ripples[{i}]: expected point within ±100000 m, amplitude [-3, 3], radius [0.1, 16]"
                ));
            }
        }
        Ok(())
    }

    pub fn validate_owners(&self, project: &Project) -> Result<()> {
        for d in &self.dry {
            if let Some(id) = &d.follow
                && !project
                    .by_id(id)
                    .is_some_and(|e| e.components.body.is_some())
            {
                return Err(format!("hydrology deck requires Body {id}"));
            }
        }
        Ok(())
    }

    /// Collect structured `world::Issue` items for project validation (`SimPlugin::validate_project`
    /// and `AuthorPlugin::validate_project`).
    pub fn validate_project_issues(project: &Project) -> Vec<Issue> {
        let mut issues = Vec::new();
        if let Some(raw) = project.game.plugin_configs.get("ocean") {
            match Self::from_value(raw) {
                Ok(cfg) => {
                    if let Err(msg) = cfg.validate() {
                        issues.push(Issue {
                            rule: "ocean.config".into(),
                            path: "game.pluginConfigs.ocean".into(),
                            message: msg,
                        });
                    }
                    if let Err(msg) = cfg.validate_owners(project) {
                        issues.push(Issue {
                            rule: "water.owner".into(),
                            path: "game.pluginConfigs.ocean.dry".into(),
                            message: msg,
                        });
                    }
                }
                Err(msg) => {
                    if !matches!(raw, Value::Bool(false)) {
                        issues.push(Issue {
                            rule: "ocean.config".into(),
                            path: "game.pluginConfigs.ocean".into(),
                            message: msg,
                        });
                    }
                }
            }
        }

        let mut hulls = 0usize;
        let mut pieces = 0usize;
        let mut rocks = 0usize;
        for entity in &project.scene.entities {
            let has_hull = read_entity_component_raw(entity, "Hull").is_some();
            let has_piece = read_entity_component_raw(entity, "Piece").is_some();
            let has_parts = read_entity_component_raw(entity, "PieceParts").is_some();
            let has_rock = read_entity_component_raw(entity, "Rock").is_some();

            if has_hull && has_piece {
                issues.push(Issue {
                    rule: "ocean.component_conflict".into(),
                    path: format!("scene.entities.{}.components", entity.id),
                    message: format!("entity {} cannot have both ocean.Hull and ocean.Piece", entity.id),
                });
            }
            if let Some(val) = read_entity_component_raw(entity, "Hull") {
                hulls += 1;
                match world::parse_json_value::<HullComponent>(val) {
                    Ok(c) => {
                        if let Err(msg) = c.validate() {
                            issues.push(Issue {
                                rule: "ocean.hull".into(),
                                path: format!("scene.entities.{}.components.PluginData.ocean.Hull", entity.id),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "ocean.hull".into(),
                        path: format!("scene.entities.{}.components.PluginData.ocean.Hull", entity.id),
                        message: format!("invalid ocean.Hull: {e}"),
                    }),
                }
            }
            if let Some(val) = read_entity_component_raw(entity, "Piece") {
                pieces += 1;
                match world::parse_json_value::<PieceComponent>(val) {
                    Ok(c) => {
                        if let Err(msg) = c.validate() {
                            issues.push(Issue {
                                rule: "ocean.piece".into(),
                                path: format!("scene.entities.{}.components.PluginData.ocean.Piece", entity.id),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "ocean.piece".into(),
                        path: format!("scene.entities.{}.components.PluginData.ocean.Piece", entity.id),
                        message: format!("invalid ocean.Piece: {e}"),
                    }),
                }
            }
            if has_parts {
                if let Some(val) = read_entity_component_raw(entity, "PieceParts") {
                    match world::parse_json_value::<PiecePartsComponent>(val) {
                        Ok(c) => {
                            if let Err(msg) = c.validate() {
                                issues.push(Issue {
                                    rule: "ocean.piece_parts".into(),
                                    path: format!("scene.entities.{}.components.PluginData.ocean.PieceParts", entity.id),
                                    message: msg,
                                });
                            }
                        }
                        Err(e) => issues.push(Issue {
                            rule: "ocean.piece_parts".into(),
                            path: format!("scene.entities.{}.components.PluginData.ocean.PieceParts", entity.id),
                            message: format!("invalid ocean.PieceParts: {e}"),
                        }),
                    }
                }
            }
            if has_rock {
                rocks += 1;
                if let Some(val) = read_entity_component_raw(entity, "Rock") {
                    match world::parse_json_value::<RockComponent>(val) {
                        Ok(c) => {
                            if let Err(msg) = c.validate() {
                                issues.push(Issue {
                                    rule: "ocean.rock".into(),
                                    path: format!("scene.entities.{}.components.PluginData.ocean.Rock", entity.id),
                                    message: msg,
                                });
                            }
                        }
                        Err(e) => issues.push(Issue {
                            rule: "ocean.rock".into(),
                            path: format!("scene.entities.{}.components.PluginData.ocean.Rock", entity.id),
                            message: format!("invalid ocean.Rock: {e}"),
                        }),
                    }
                }
            }
        }
        if hulls > MAX_HULLS {
            issues.push(Issue {
                rule: "ocean.capacity".into(),
                path: "scene.entities".into(),
                message: format!("ocean supports at most {MAX_HULLS} Hull entities (found {hulls})"),
            });
        }
        if pieces > MAX_PIECES {
            issues.push(Issue {
                rule: "ocean.capacity".into(),
                path: "scene.entities".into(),
                message: format!("ocean supports at most {MAX_PIECES} Piece entities (found {pieces})"),
            });
        }
        if rocks > MAX_ROCKS {
            issues.push(Issue {
                rule: "ocean.capacity".into(),
                path: "scene.entities".into(),
                message: format!("ocean supports at most {MAX_ROCKS} Rock entities (found {rocks})"),
            });
        }
        issues
    }
}

/// Read an ocean component from `plugin_data["ocean.<Name>"]`.
pub fn read_entity_component_raw<'a>(
    entity: &'a world::Entity,
    short_name: &str,
) -> Option<&'a Value> {
    let key = format!("ocean.{short_name}");
    entity.components.plugin_data.get(&key)
}

// ============================================================================
// Entity Components (PluginComponent derive + runtime diagnostics)
// ============================================================================

fn default_hull_density() -> f32 {
    1025.0
}
fn default_hull_drag() -> [f32; 3] {
    [0.13, 1.10, 1.05]
}
fn default_hull_lift() -> [f32; 2] {
    [0.18, 0.52]
}
fn default_hull_damping() -> f32 {
    0.60
}
fn default_hull_friction() -> f32 {
    0.04
}
fn default_hull_spin() -> f32 {
    0.24
}
fn default_hull_ballast() -> f32 {
    -1.0
}
fn default_hull_wake() -> f32 {
    1.0
}
fn default_hull_columns() -> [[f32; 4]; 12] {
    [[0.0; 4]; 12]
}
fn default_hull_heights() -> [f32; 12] {
    [0.0; 12]
}

/// Distributed 12-column buoyant vessel hull (up to 4 wake-emitting hulls per scene).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "ocean.Hull",
    summary = "Distributed 12-column flotation, hydrodynamic lift/drag, ballast righting, and wake emission."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct HullComponent {
    /// Rotate local -Z forward assets into the solver's +X bow frame.
    pub bow_minus_z: bool,
    /// Up to 12 local pressure columns `[x, keelY, z, areaM2]`. Zeroed leaves default tapered/convex geometry.
    #[pe(min = -1000.0, max = 1000.0)]
    pub columns: [[f32; 4]; 12],
    /// Column heights in metres (`0` uses `2 * half_height`).
    #[pe(min = 0.0, max = 1000.0)]
    pub heights: [f32; 12],
    /// Water density in kg/m³.
    #[pe(min = 1.0, max = 2000.0)]
    pub density: f32,
    /// Quadratic hydrodynamic drag coefficients `[surge, heave, sway]`.
    #[pe(min = 0.0, max = 8.0)]
    pub drag: [f32; 3],
    /// Hydrodynamic lift coefficients `[heave, sway]`.
    #[pe(min = 0.0, max = 4.0)]
    pub lift: [f32; 2],
    /// Critical heave damping fraction.
    #[pe(min = 0.0, max = 3.0)]
    pub damping: f32,
    /// Linear skin-friction rate (1/s).
    #[pe(min = 0.0, max = 8.0)]
    pub friction: f32,
    /// Angular spin damping rate (1/s).
    #[pe(min = 0.0, max = 8.0)]
    pub spin: f32,
    /// Keel ballast righting lever in metres (`-1` auto-computes `0.52 * half_height` for primitive boxes).
    #[pe(min = -1.0, max = 1000.0)]
    pub ballast: f32,
    /// Wake & spray emission multiplier (`0` mutes wake).
    #[pe(min = 0.0, max = 8.0)]
    pub wake: f32,
}

impl Default for HullComponent {
    fn default() -> Self {
        Self {
            bow_minus_z: false,
            columns: default_hull_columns(),
            heights: default_hull_heights(),
            density: default_hull_density(),
            drag: default_hull_drag(),
            lift: default_hull_lift(),
            damping: default_hull_damping(),
            friction: default_hull_friction(),
            spin: default_hull_spin(),
            ballast: default_hull_ballast(),
            wake: default_hull_wake(),
        }
    }
}

impl HullComponent {
    pub fn validate(&self) -> Result<()> {
        for (i, c) in self.columns.iter().enumerate() {
            if !c.iter().all(|v| v.is_finite() && (-1000.0..=1000.0).contains(v)) {
                return Err(format!("ocean.Hull.columns[{i}] out of [-1000, 1000]"));
            }
        }
        for (i, &h) in self.heights.iter().enumerate() {
            if !h.is_finite() || !(0.0..=1000.0).contains(&h) {
                return Err(format!("ocean.Hull.heights[{i}] out of [0, 1000]"));
            }
        }
        if !self.density.is_finite() || !(1.0..=2000.0).contains(&self.density)
            || !self.drag.iter().all(|v| v.is_finite() && (0.0..=8.0).contains(v))
            || !self.lift.iter().all(|v| v.is_finite() && (0.0..=4.0).contains(v))
            || !self.damping.is_finite() || !(0.0..=3.0).contains(&self.damping)
            || !self.friction.is_finite() || !(0.0..=8.0).contains(&self.friction)
            || !self.spin.is_finite() || !(0.0..=8.0).contains(&self.spin)
            || !self.ballast.is_finite() || !(-1.0..=1000.0).contains(&self.ballast)
            || !self.wake.is_finite() || !(0.0..=8.0).contains(&self.wake)
        {
            return Err("ocean.Hull parameter out of valid range".into());
        }
        Ok(())
    }
}

/// Live per-tick diagnostic outputs for a `Hull` entity.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HullDiagnostics {
    pub geometry: u32,
    pub capacity: f32,
    pub section_area: f32,
    pub displacement: f32,
    pub center: [f32; 3],
    pub immersion: f32,
    pub load: [f32; 12],
    pub buoyancy: [f32; 3],
    pub drag_force: [f32; 3],
    pub lift_force: [f32; 3],
    pub moment: [f32; 3],
    pub contact_frame: [[f32; 3]; 3],
}

fn default_piece_drag() -> [f32; 3] {
    [0.85, 1.02, 0.85]
}
fn default_piece_damping() -> f32 {
    0.45
}
fn default_piece_spin() -> f32 {
    0.45
}
fn default_piece_friction() -> f32 {
    0.08
}

/// Detached floating piece (up to 40 dynamic bodies; receives waves & wakes without taking a wake slot).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "ocean.Piece",
    summary = "Detached dynamic buoyant piece (exact convex/compound clipping or prepared prism)."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct PieceComponent {
    /// `0` = exact convex/compound clipping, `1` = prepared prism.
    #[pe(min = 0, max = 1)]
    pub model: u32,
    /// Prepared prism `[cx, cy, cz, volumeM3]`.
    #[pe(min = -1000.0, max = 1000000000.0)]
    pub column: [f32; 4],
    /// Prepared prism half extents `[hx, hy, hz]`.
    #[pe(min = 0.0, max = 1000.0)]
    pub half_extents: [f32; 3],
    /// Water density in kg/m³.
    #[pe(min = 1.0, max = 2000.0)]
    pub density: f32,
    /// Quadratic hydrodynamic drag coefficients `[x, y, z]`.
    #[pe(min = 0.0, max = 8.0)]
    pub drag: [f32; 3],
    /// Critical heave damping fraction.
    #[pe(min = 0.0, max = 3.0)]
    pub damping: f32,
    /// Angular spin damping rate (1/s).
    #[pe(min = 0.0, max = 8.0)]
    pub spin: f32,
    /// Linear skin-friction rate (1/s).
    #[pe(min = 0.0, max = 8.0)]
    pub friction: f32,
}

impl Default for PieceComponent {
    fn default() -> Self {
        Self {
            model: 0,
            column: [0.0; 4],
            half_extents: [0.0; 3],
            density: default_hull_density(),
            drag: default_piece_drag(),
            damping: default_piece_damping(),
            spin: default_piece_spin(),
            friction: default_piece_friction(),
        }
    }
}

impl PieceComponent {
    pub fn validate(&self) -> Result<()> {
        if self.model > 1
            || !self.column[0..3].iter().all(|v| v.is_finite() && (-1000.0..=1000.0).contains(v))
            || !self.column[3].is_finite()
            || !(0.0..=1.0e9).contains(&self.column[3])
            || !self.half_extents.iter().all(|v| v.is_finite() && (0.0..=1000.0).contains(v))
            || !self.density.is_finite() || !(1.0..=2000.0).contains(&self.density)
            || !self.drag.iter().all(|v| v.is_finite() && (0.0..=8.0).contains(v))
            || !self.damping.is_finite() || !(0.0..=3.0).contains(&self.damping)
            || !self.spin.is_finite() || !(0.0..=8.0).contains(&self.spin)
            || !self.friction.is_finite() || !(0.0..=8.0).contains(&self.friction)
        {
            return Err("ocean.Piece parameter out of valid range".into());
        }
        Ok(())
    }
}

/// Live per-tick diagnostic outputs for a `Piece` entity.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PieceDiagnostics {
    pub geometry: u32,
    pub displacement: f32,
    pub capacity: f32,
    pub section_area: f32,
    pub center: [f32; 3],
    pub buoyancy: [f32; 3],
    pub drag_force: [f32; 3],
    pub moment: [f32; 3],
}

/// Prepared buoyancy prisms for multi-part compound `ocean.Piece` bodies (`model = 1`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "ocean.PieceParts",
    summary = "Prepared buoyancy prisms for compound ocean.Piece bodies."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct PiecePartsComponent {
    #[pe(min = 0)]
    pub count: u32,
    pub orientations: Vec<[f32; 4]>,
    #[pe(min = -1000.0, max = 1000000000.0)]
    pub columns: Vec<[f32; 4]>,
    #[pe(min = 0.0, max = 1000.0)]
    pub half_extents: Vec<[f32; 3]>,
}

impl PiecePartsComponent {
    pub fn validate(&self) -> Result<()> {
        if self.count as usize > MAX_COMPOUND_PARTS
            || self.orientations.len() > MAX_COMPOUND_PARTS
            || self.columns.len() > MAX_COMPOUND_PARTS
            || self.half_extents.len() > MAX_COMPOUND_PARTS
        {
            return Err(format!(
                "ocean.PieceParts count exceeds limit {MAX_COMPOUND_PARTS}"
            ));
        }
        for (i, &q) in self.orientations.iter().enumerate() {
            let len2: f32 = q.iter().map(|v| v * v).sum();
            if !q.iter().all(|v| v.is_finite()) || (libm::sqrtf(len2) - 1.0).abs() > 0.001 {
                return Err(format!(
                    "ocean.PieceParts.orientations[{i}] must be a unit quaternion"
                ));
            }
        }
        for (i, col) in self.columns.iter().enumerate() {
            if !col[0..3]
                .iter()
                .all(|v| v.is_finite() && (-1000.0..=1000.0).contains(v))
                || !col[3].is_finite()
                || !(0.0..=1.0e9).contains(&col[3])
            {
                return Err(format!("ocean.PieceParts.columns[{i}] out of range"));
            }
        }
        for (i, ext) in self.half_extents.iter().enumerate() {
            if !ext
                .iter()
                .all(|v| v.is_finite() && (0.0..=1000.0).contains(v))
            {
                return Err(format!("ocean.PieceParts.halfExtents[{i}] out of range"));
            }
        }
        Ok(())
    }
}

/// Coastal rock cap influencing shallow-water bathymetry, shoaling, and rock-plume spray (up to 8 per scene).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "ocean.Rock",
    summary = "Parabolic rock cap for coastal bathymetry shoaling and emergent rock spray plumes."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct RockComponent {
    /// Waterline radius in metres.
    #[pe(min = 0.05, max = 32.0)]
    pub radius: f32,
    /// Height of the rock crown above entity translation Y in metres.
    #[pe(min = -100.0, max = 100.0)]
    pub top: f32,
}

impl Default for RockComponent {
    fn default() -> Self {
        Self {
            radius: 1.0,
            top: 1.0,
        }
    }
}

impl RockComponent {
    pub fn validate(&self) -> Result<()> {
        if !self.radius.is_finite() || !(0.05..=32.0).contains(&self.radius) {
            return Err("ocean.Rock.radius must be within [0.05, 32] m".into());
        }
        if !self.top.is_finite() || !(-100.0..=100.0).contains(&self.top) {
            return Err("ocean.Rock.top must be within [-100, 100] m".into());
        }
        Ok(())
    }
}
