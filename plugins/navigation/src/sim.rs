//! Simulation runtime for `pe-navigation`:
//! - `NavConfig` parsed from `game.pluginConfigs.navigation` (and merged with `play.navigation`)
//! - `NavPluginState` implementing `world::plugin::PluginState` with canonical little-endian
//!   binary snapshot/restore (`PENV` v1)
//! - `NavService` / `NavProvider` exposing deterministic O(1) `is_walkable(Vec3)` queries for
//!   sibling plugins (e.g. `pe-crowds`)
//! - `NavigationPlugin` implementing `world::plugin::SimPlugin` with strict zero-allocation
//!   dormancy on blank projects.

use crate::NavigationPlugin;
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::any::Any;
use std::collections::BTreeSet;
use world::navigation::walk::{Kind, Mark, Mesh, Preview};
use world::physics::{BodyKind, Shape};
use world::plugin::services::{NavProvider, static_water_field};
use world::plugin::{InitCtx, PluginId, PluginState, SimPlugin, TickCtx, shift_place};
use world::{Issue, Landform, Physics, Project, Result, Terrain};

const SNAPSHOT_MAGIC: &[u8; 4] = b"PENV";
const SNAPSHOT_VERSION: u32 = 1;

/// Default horizontal walkability bounds `[minX, minZ, maxX, maxZ]` in metres
/// matching the world ground reach (`±52 m`).
pub const DEFAULT_BOUNDS: [f32; 4] = [-52.0, -52.0, 52.0, 52.0];
/// Default walkability sampling cell spacing in metres.
pub const DEFAULT_CELL: f32 = 0.5;
/// Default agent profile queried from `play.navigation.profiles`.
pub const DEFAULT_PROFILE: &str = "walk";
/// Default maximum walkable slope angle in degrees.
pub const DEFAULT_MAX_SLOPE_DEGREES: f32 = 45.0;
/// Default vertical deviation from floor elevation accepted by `is_walkable`.
pub const DEFAULT_HEIGHT_TOLERANCE: f32 = 0.75;
/// Default agent horizontal radius in metres when no `play.navigation` profile is configured.
pub const DEFAULT_AGENT_RADIUS: f32 = 0.3;
/// Default agent standing height in metres when no `play.navigation` profile is configured.
pub const DEFAULT_AGENT_HEIGHT: f32 = 1.8;

/// The cosine of a slope limit. It is part of the state, so it must have the same bits on every
/// platform. The cosine of the standard library does not.
fn slope_cos(degrees: f32) -> f32 {
    glam::Vec2::from_angle(degrees.to_radians()).x
}

#[inline]
fn canon_f32(v: f32) -> f32 {
    if v == 0.0 { 0.0 } else { v }
}

#[inline]
fn safe_quat(rotation: [f32; 4]) -> Quat {
    let q = Quat::from_array(rotation);
    if q.length_squared() > 1.0e-12 {
        q.normalize()
    } else {
        Quat::IDENTITY
    }
}

/// Typed plugin configuration parsed from `game.pluginConfigs.navigation`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct NavConfig {
    pub enabled: bool,
    /// Optional horizontal walkability bounds `[minX, minZ, maxX, maxZ]` in metres.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bounds: Option<[f32; 4]>,
    /// Sampling cell spacing in metres (0.05..=64.0).
    pub cell: f32,
    /// Preferred profile name inside `play.navigation.profiles`.
    pub profile: String,
    /// Maximum walkable slope angle in degrees (0..=80).
    pub max_slope_degrees: f32,
    /// Optional maximum walkable water depth in metres (0..=100).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wade_depth: Option<f32>,
    /// Maximum vertical foot distance from a walkable floor span in metres (0.01..=100).
    pub height_tolerance: f32,
}

impl Default for NavConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            bounds: None,
            cell: DEFAULT_CELL,
            profile: DEFAULT_PROFILE.to_string(),
            max_slope_degrees: DEFAULT_MAX_SLOPE_DEGREES,
            wade_depth: None,
            height_tolerance: DEFAULT_HEIGHT_TOLERANCE,
        }
    }
}

impl NavConfig {
    /// Parse `NavConfig` from a `game.pluginConfigs["navigation"]` JSON entry.
    pub fn from_value(raw: &Value) -> Result<Self> {
        let cfg = match raw {
            Value::Null | Value::Bool(true) => Self::default(),
            Value::Bool(false) => Self {
                enabled: false,
                ..Self::default()
            },
            Value::Object(_) => {
                let parsed: Self = world::parse_json_value(raw)
                    .map_err(|e| format!("invalid navigation plugin config: {e}"))?;
                parsed
            }
            _ => return Err("navigation plugin config must be a boolean or object".into()),
        };
        cfg.validate()?;
        Ok(cfg)
    }

    /// Validate all numeric ranges and identifier constraints.
    pub fn validate(&self) -> Result<()> {
        if !self.cell.is_finite() || !(0.05..=64.0).contains(&self.cell) {
            return Err("navigation.cell must be finite and within 0.05..=64.0 metres".into());
        }
        if let Some([min_x, min_z, max_x, max_z]) = self.bounds {
            if ![min_x, min_z, max_x, max_z]
                .into_iter()
                .all(|v| v.is_finite() && v.abs() <= 100_000.0)
            {
                return Err(
                    "navigation.bounds must contain finite coordinates within ±100000 m".into(),
                );
            }
            if max_x - min_x < self.cell || max_z - min_z < self.cell {
                return Err(
                    "navigation.bounds width and depth must be at least navigation.cell".into(),
                );
            }
        }
        if self.profile.is_empty() || !world::valid_id(&self.profile) {
            return Err(format!("invalid navigation profile id {:?}", self.profile));
        }
        if !self.max_slope_degrees.is_finite() || !(0.0..=80.0).contains(&self.max_slope_degrees) {
            return Err("navigation.maxSlopeDegrees must be within 0..=80".into());
        }
        if let Some(wade) = self.wade_depth
            && (!wade.is_finite() || !(0.0..=100.0).contains(&wade))
        {
            return Err("navigation.wadeDepth must be finite and within 0..=100 metres".into());
        }
        if !self.height_tolerance.is_finite() || !(0.01..=100.0).contains(&self.height_tolerance) {
            return Err(
                "navigation.heightTolerance must be finite and within 0.01..=100 metres".into(),
            );
        }
        Ok(())
    }

    /// Returns `true` when the navigation plugin should be active for `project`.
    /// Blank projects without `pluginConfigs.navigation` and without `play.navigation`
    /// remain completely dormant and allocate zero runtime plugin state.
    pub fn is_project_active(project: &Project) -> bool {
        if let Some(raw) = project.game.plugin_configs.get("navigation") {
            return match raw {
                Value::Bool(false) => false,
                Value::Object(map) if map.get("enabled") == Some(&Value::Bool(false)) => false,
                _ => true,
            };
        }
        project
            .game
            .play
            .as_ref()
            .is_some_and(|play| play.navigation.is_some())
    }

    /// Collect project-level validation issues for `game.pluginConfigs.navigation`.
    pub fn validate_project_issues(project: &Project) -> Vec<Issue> {
        let mut issues = Vec::new();
        if let Some(raw) = project.game.plugin_configs.get("navigation")
            && let Err(message) = Self::from_value(raw)
        {
            issues.push(Issue {
                rule: "navigation.config".to_string(),
                path: "game.pluginConfigs.navigation".to_string(),
                message,
            });
        }
        issues
    }
}

/// Compact deterministic 2.5D/3D walkability grid extracted from a baked `world::navigation::walk::Mesh`.
#[derive(Clone, Debug, PartialEq)]
pub struct WalkabilityGrid {
    pub width: u32,
    pub height: u32,
    pub bounds: [f32; 4],
    pub spacing: [f32; 2],
    /// Row-major (`row * width + col`): `0` = unwalkable/blocked/outside, `1` = clear walkable.
    pub cells: Vec<u8>,
    /// True when exact per-column floor span elevations were captured in CSR form.
    pub has_heights: bool,
    /// Length `width * height + 1` CSR offsets into `heights_mm` when `has_heights == true`.
    pub height_offsets: Vec<u32>,
    /// Sorted unique floor elevations in millimetres per column.
    pub heights_mm: Vec<i32>,
}

impl WalkabilityGrid {
    /// Extract a deterministic `WalkabilityGrid` from a baked `Mesh` using `Mesh::overlay`.
    pub fn from_mesh(
        mesh: &Mesh,
        terrain: &Terrain,
        physics: &Physics,
        profile: &str,
    ) -> Result<Self> {
        let preview = Preview {
            profile: profile.to_string(),
            actor: None,
            from: None,
            to: None,
            budget: None,
            ceiling: None,
            every_point: true,
        };
        let mut clear_points: Vec<[f32; 3]> = Vec::new();
        let report = mesh.overlay(terrain, physics, &preview, |mark, at, _| {
            if mark == Mark::Clear {
                clear_points.push(at);
            }
        })?;

        let width = report["samples"][0]
            .as_u64()
            .ok_or("navigation overlay missing samples width")? as u32;
        let height = report["samples"][1]
            .as_u64()
            .ok_or("navigation overlay missing samples height")? as u32;
        let bounds = [
            report["bounds"][0]
                .as_f64()
                .ok_or("navigation overlay missing bounds[0]")? as f32,
            report["bounds"][1]
                .as_f64()
                .ok_or("navigation overlay missing bounds[1]")? as f32,
            report["bounds"][2]
                .as_f64()
                .ok_or("navigation overlay missing bounds[2]")? as f32,
            report["bounds"][3]
                .as_f64()
                .ok_or("navigation overlay missing bounds[3]")? as f32,
        ];
        let spacing = [
            report["spacing"][0]
                .as_f64()
                .ok_or("navigation overlay missing spacing[0]")? as f32,
            report["spacing"][1]
                .as_f64()
                .ok_or("navigation overlay missing spacing[1]")? as f32,
        ];

        let count = (width as usize)
            .checked_mul(height as usize)
            .ok_or("navigation walkability grid dimensions overflow")?;
        let mut cells = vec![0u8; count];
        let rows = report["walkableRows"]
            .as_array()
            .ok_or("navigation overlay missing walkableRows")?;
        for (r, row_val) in rows.iter().enumerate().take(height as usize) {
            if let Some(s) = row_val.as_str() {
                for (c, ch) in s.bytes().enumerate().take(width as usize) {
                    if ch == b'1' {
                        cells[r * width as usize + c] = 1;
                    }
                }
            }
        }

        let walkable_count = report["walkable"].as_u64().unwrap_or(0) as usize;
        let has_heights = walkable_count == clear_points.len();
        let (height_offsets, heights_mm) = if has_heights {
            let mut per_col: Vec<Vec<i32>> = vec![Vec::new(); count];
            let [min_x, min_z, max_x, max_z] = bounds;
            for at in clear_points {
                if at[0] < min_x || at[0] > max_x || at[2] < min_z || at[2] > max_z {
                    continue;
                }
                let col = (((at[0] - min_x) / spacing[0]) as usize).min(width as usize - 1);
                let row = (((at[2] - min_z) / spacing[1]) as usize).min(height as usize - 1);
                per_col[row * width as usize + col].push((at[1] * 1000.0).round() as i32);
            }
            let mut offsets = Vec::with_capacity(count + 1);
            let mut flat = Vec::new();
            offsets.push(0u32);
            for mut spans in per_col {
                spans.sort_unstable();
                spans.dedup();
                flat.extend(spans);
                offsets.push(flat.len() as u32);
            }
            (offsets, flat)
        } else {
            (Vec::new(), Vec::new())
        };

        Ok(Self {
            width,
            height,
            bounds,
            spacing,
            cells,
            has_heights,
            height_offsets,
            heights_mm,
        })
    }

    /// Evaluate walkability at world-space foot position `point` within `height_tolerance`.
    pub fn is_walkable(&self, point: Vec3, height_tolerance: f32) -> bool {
        if !point.is_finite() || self.width == 0 || self.height == 0 {
            return false;
        }
        let [min_x, min_z, max_x, max_z] = self.bounds;
        if point.x < min_x || point.x > max_x || point.z < min_z || point.z > max_z {
            return false;
        }
        let col = (((point.x - min_x) / self.spacing[0]) as usize).min(self.width as usize - 1);
        let row = (((point.z - min_z) / self.spacing[1]) as usize).min(self.height as usize - 1);
        let idx = row * self.width as usize + col;
        if self.cells.get(idx).copied().unwrap_or(0) == 0 {
            return false;
        }
        if !self.has_heights {
            return true;
        }
        self.column(point.x, point.z)
            .any(|mm| (point.y - mm as f32 * 0.001).abs() <= height_tolerance)
    }

    /// Height of the floor at `to` for a walker who stands at `from`. Goes along the floors
    /// between the two points, so stairs lead up and a floor above or below is another place.
    /// `None` when no floor on the way is as high as the walker, who is in the air then.
    fn follow(&self, from: Vec3, to: Vec3, height_tolerance: f32) -> Option<f32> {
        if !self.has_heights || !from.is_finite() || !to.is_finite() {
            return None;
        }
        let way = to - from;
        let cell = self.spacing[0].min(self.spacing[1]).max(0.05);
        let steps = (Vec3::new(way.x, 0.0, way.z).length() / cell).ceil().clamp(1.0, 64.0) as u32;
        let mut floor = None;
        for i in 0..=steps {
            let p = from + way * (i as f32 / steps as f32);
            let y = floor.unwrap_or(from.y);
            floor = self
                .column(p.x, p.z)
                .map(|mm| mm as f32 * 0.001)
                .filter(|h| (h - y).abs() <= height_tolerance)
                .min_by(|a, b| (a - y).abs().total_cmp(&(b - y).abs()))
                .or(floor);
        }
        floor
    }

    /// Clear floor heights in the column at `x`, `z`, in millimetres.
    fn column(&self, x: f32, z: f32) -> impl Iterator<Item = i32> + '_ {
        let [min_x, min_z, max_x, max_z] = self.bounds;
        let inside = x >= min_x && x <= max_x && z >= min_z && z <= max_z && !self.cells.is_empty();
        let index = inside.then(|| {
            let col = (((x - min_x) / self.spacing[0]) as usize).min(self.width as usize - 1);
            let row = (((z - min_z) / self.spacing[1]) as usize).min(self.height as usize - 1);
            row * self.width as usize + col
        });
        index
            .and_then(|i| {
                let start = *self.height_offsets.get(i)? as usize;
                let end = *self.height_offsets.get(i + 1)? as usize;
                self.heights_mm.get(start..end)
            })
            .unwrap_or(&[])
            .iter()
            .copied()
    }

    /// Count of clear walkable columns in the grid.
    pub fn walkable_columns(&self) -> usize {
        self.cells.iter().filter(|&&c| c != 0).count()
    }
}

/// Conservative world-space solid volume used for analytical walkability checks
/// (static solids when no 3D `walk::Mesh` is baked, plus live runtime blockers).
#[derive(Clone, Debug, PartialEq)]
pub struct NavSolid {
    pub id: String,
    /// `0` = vertical cylinder / XZ disc, `1` = world AABB, `2` = sphere.
    pub kind: u8,
    pub center: [f32; 3],
    pub half_extents: [f32; 3],
    pub radius: f32,
    pub enabled: bool,
}

impl NavSolid {
    fn from_shape(
        id: String,
        shape: &Shape,
        translation: [f32; 3],
        rotation: [f32; 4],
        enabled: bool,
    ) -> Self {
        let q = safe_quat(rotation);
        let (kind, center, half_extents, radius) = match shape {
            Shape::Sphere { radius } => (2u8, translation, [*radius, *radius, *radius], *radius),
            Shape::Box { half_extents } => {
                let hx = half_extents[0];
                let hy = half_extents[1];
                let hz = half_extents[2];
                let ax = q * Vec3::X * hx;
                let ay = q * Vec3::Y * hy;
                let az = q * Vec3::Z * hz;
                let ext = [
                    ax.x.abs() + ay.x.abs() + az.x.abs(),
                    ax.y.abs() + ay.y.abs() + az.y.abs(),
                    ax.z.abs() + ay.z.abs() + az.z.abs(),
                ];
                (1u8, translation, ext, 0.0)
            }
            Shape::Capsule {
                radius,
                half_height,
            } => {
                let axis = q * Vec3::Y * *half_height;
                if axis.x.abs() + axis.z.abs() <= 1.0e-3 {
                    (
                        0u8,
                        translation,
                        [*radius, axis.y.abs() + *radius, *radius],
                        *radius,
                    )
                } else {
                    let ext = [
                        axis.x.abs() + *radius,
                        axis.y.abs() + *radius,
                        axis.z.abs() + *radius,
                    ];
                    (1u8, translation, ext, *radius)
                }
            }
            Shape::Cylinder {
                radius,
                half_height,
                center,
                axis,
            }
            | Shape::Cone {
                radius,
                half_height,
                center,
                axis,
            } => {
                let world_center = Vec3::from_array(translation) + q * Vec3::from_array(*center);
                let u = (q * Vec3::from_array(*axis)).normalize_or(Vec3::Y);
                let ex =
                    u.x.abs() * *half_height + *radius * (1.0_f32 - u.x * u.x).max(0.0).sqrt();
                let ey =
                    u.y.abs() * *half_height + *radius * (1.0_f32 - u.y * u.y).max(0.0).sqrt();
                let ez =
                    u.z.abs() * *half_height + *radius * (1.0_f32 - u.z * u.z).max(0.0).sqrt();
                (1u8, world_center.to_array(), [ex, ey, ez], *radius)
            }
            Shape::Convex { vertices, .. } | Shape::Mesh { vertices, .. } => {
                let (c, ext) = vertices_world_aabb(vertices, translation, q);
                (1u8, c, ext, 0.0)
            }
            Shape::Compound { parts } => {
                let mut lo = Vec3::splat(f32::INFINITY);
                let mut hi = Vec3::splat(f32::NEG_INFINITY);
                for part in parts {
                    let s = Self::from_shape(String::new(), part, translation, rotation, true);
                    let c = Vec3::from_array(s.center);
                    let e = Vec3::from_array(s.half_extents);
                    lo = lo.min(c - e);
                    hi = hi.max(c + e);
                }
                if lo.is_finite() && hi.is_finite() {
                    let c = (lo + hi) * 0.5;
                    let e = (hi - lo) * 0.5;
                    (1u8, c.to_array(), e.to_array(), 0.0)
                } else {
                    (1u8, translation, [0.0; 3], 0.0)
                }
            }
        };
        Self {
            id,
            kind,
            center,
            half_extents,
            radius,
            enabled,
        }
    }

    fn contains_foot(&self, point: Vec3, agent_radius: f32, agent_height: f32) -> bool {
        if !self.enabled {
            return false;
        }
        let foot_lo = point.y + 0.05;
        let foot_hi = point.y + agent_height;
        match self.kind {
            0 => {
                if self.half_extents[1] > 0.0 {
                    let y_lo = self.center[1] - self.half_extents[1];
                    let y_hi = self.center[1] + self.half_extents[1];
                    if foot_hi <= y_lo || foot_lo >= y_hi {
                        return false;
                    }
                }
                let dx = point.x - self.center[0];
                let dz = point.z - self.center[2];
                let limit = self.radius + agent_radius;
                dx * dx + dz * dz < limit * limit
            }
            2 => {
                let cy = self.center[1].clamp(foot_lo, foot_hi);
                let dx = point.x - self.center[0];
                let dy = cy - self.center[1];
                let dz = point.z - self.center[2];
                let limit = self.radius + agent_radius;
                dx * dx + dy * dy + dz * dz < limit * limit
            }
            _ => {
                let y_lo = self.center[1] - self.half_extents[1];
                let y_hi = self.center[1] + self.half_extents[1];
                if foot_hi <= y_lo || foot_lo >= y_hi {
                    return false;
                }
                (point.x - self.center[0]).abs() < self.half_extents[0] + agent_radius
                    && (point.z - self.center[2]).abs() < self.half_extents[2] + agent_radius
            }
        }
    }
}

fn vertices_world_aabb(
    vertices: &[[f32; 3]],
    translation: [f32; 3],
    q: Quat,
) -> ([f32; 3], [f32; 3]) {
    if vertices.is_empty() {
        return (translation, [0.0; 3]);
    }
    let t = Vec3::from_array(translation);
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    for &v in vertices {
        let p = t + q * Vec3::from_array(v);
        lo = lo.min(p);
        hi = hi.max(p);
    }
    let c = (lo + hi) * 0.5;
    let e = (hi - lo) * 0.5;
    (c.to_array(), e.to_array())
}

/// Deterministic runtime state for `pe-navigation`, also serving as the active
/// `world::plugin::services::NavProvider`.
#[derive(Clone, Debug, PartialEq)]
pub struct NavPluginState {
    pub tick: u32,
    pub seed: u32,
    pub config: NavConfig,
    pub bounds: [f32; 4],
    pub water_y: f32,
    pub max_slope_cos: f32,
    pub wade_depth: f32,
    pub height_tolerance: f32,
    pub agent_radius: f32,
    pub agent_height: f32,
    pub mesh_revision: Option<String>,
    pub grid: Option<WalkabilityGrid>,
    pub solids: Vec<NavSolid>,
    pub blocker_ids: Vec<String>,
    pub live_blockers: Vec<NavSolid>,
    pub terrain: Terrain,
    /// How far the origin of a streamed world has moved since the level opened. Everything
    /// but `live_blockers` stays where it was made, and queries go there.
    pub frame: [f32; 3],
}

/// Alias matching the cross-domain navigation service role (`NavProvider`).
pub type NavService = NavPluginState;

impl Default for NavPluginState {
    fn default() -> Self {
        Self {
            tick: 0,
            seed: 0,
            config: NavConfig::default(),
            bounds: DEFAULT_BOUNDS,
            water_y: -0.6,
            max_slope_cos: slope_cos(DEFAULT_MAX_SLOPE_DEGREES),
            wade_depth: 0.35,
            height_tolerance: DEFAULT_HEIGHT_TOLERANCE,
            agent_radius: DEFAULT_AGENT_RADIUS,
            agent_height: DEFAULT_AGENT_HEIGHT,
            mesh_revision: None,
            grid: None,
            solids: Vec::new(),
            blocker_ids: Vec::new(),
            live_blockers: Vec::new(),
            terrain: Terrain::default(),
            frame: [0.0; 3],
        }
    }
}

impl NavPluginState {
    /// Construct deterministic runtime navigation state from a `Project`, parsed `NavConfig`, and seed.
    pub fn from_project(project: &Project, config: NavConfig, seed: u32) -> Result<Self> {
        Self::prepare(project, config, seed, None)
    }

    /// `baked` is the walking mesh the stage of this project already holds. A mesh of another
    /// configuration, or one that covers streamed cells, is left aside and the scene is baked again.
    fn prepare(
        project: &Project,
        config: NavConfig,
        seed: u32,
        baked: Option<&Mesh>,
    ) -> Result<Self> {
        config.validate()?;
        let terrain = project.game.terrain().clone();
        let water_y = project.game.environment.water_y;
        let walk_cfg = project
            .game
            .play
            .as_ref()
            .and_then(|play| play.navigation.as_ref());

        let mut bounds = config
            .bounds
            .or_else(|| walk_cfg.map(|c| c.bounds))
            .unwrap_or(DEFAULT_BOUNDS);
        for v in &mut bounds {
            *v = canon_f32(*v);
        }

        let mut max_slope_degrees = config.max_slope_degrees;
        let mut wade_depth = config.wade_depth.unwrap_or(terrain.wade_depth);
        let mut agent_radius = DEFAULT_AGENT_RADIUS;
        let mut agent_height = DEFAULT_AGENT_HEIGHT;
        let mut mesh_revision = None;
        let mut grid = None;
        let mut solids = Vec::new();
        let mut blocker_ids = Vec::new();
        let mut live_blockers = Vec::new();

        if let Some(cfg) = walk_cfg {
            let (profile_name, profile) = if let Some(p) = cfg.profiles.get(&config.profile) {
                (config.profile.as_str(), p)
            } else {
                let (k, v) = cfg
                    .profiles
                    .iter()
                    .next()
                    .ok_or("play.navigation requires at least one profile")?;
                (k.as_str(), v)
            };
            max_slope_degrees = profile.max_slope_degrees;
            wade_depth = config
                .wade_depth
                .or(profile.wade_depth)
                .unwrap_or(terrain.wade_depth);
            agent_radius = profile.radius;
            agent_height = profile.height;

            let mut blocker_set = BTreeSet::new();
            for id in &cfg.blockers {
                blocker_set.insert(id.clone());
            }
            for link in &cfg.links {
                if link.kind == Kind::Door
                    && let Some(body) = &link.body
                {
                    blocker_set.insert(body.clone());
                }
            }
            blocker_ids = blocker_set.into_iter().collect();

            let play = project
                .game
                .play
                .as_ref()
                .ok_or("play.navigation requires game.play")?;
            let mut physics =
                Physics::with_body_limit(play.physics.clone(), project.budgets().world.bodies)?;
            for entity in &project.scene.entities {
                let Some(body) = &entity.components.body else {
                    continue;
                };
                let mut at = project.position(entity);
                if terrain.form != Landform::Void {
                    at[1] += terrain.height(at[0], at[2]);
                }
                let q = safe_quat(entity.components.transform.rotation).to_array();
                physics.insert(&entity.id, body, at, q)?;
            }
            world::navigation::walk::register_walk_nav_host(&crate::walk::HOST);
            let ready = match baked {
                Some(mesh) if mesh.config() == cfg && play.cell_solids == Default::default() => {
                    crate::walk::unwrap_mesh(mesh)
                        .is_ok_and(|own| own.tiled.is_none())
                        .then_some(mesh)
                }
                _ => None,
            };
            let fresh = match ready {
                Some(_) => None,
                None => {
                    let water = static_water_field(project, Some(&physics));
                    Some(Mesh::bake_with_water(
                        cfg,
                        &terrain,
                        water_y,
                        &physics,
                        Some(water.as_ref()),
                    )?)
                }
            };
            let mesh = ready
                .or(fresh.as_ref())
                .ok_or("play.navigation has no walking mesh")?;
            mesh_revision = Some(mesh.revision().to_string());
            grid = Some(WalkabilityGrid::from_mesh(
                mesh,
                &terrain,
                &physics,
                profile_name,
            )?);

            for id in &blocker_ids {
                if let (Some(body), Some(pose)) = (physics.body(id), physics.pose(id)) {
                    live_blockers.push(NavSolid::from_shape(
                        id.clone(),
                        &body.shape,
                        pose.translation,
                        pose.rotation,
                        pose.enabled,
                    ));
                }
            }
        } else {
            for entity in &project.scene.entities {
                let pos = project.position(entity);
                let ground_y = if terrain.form == Landform::Void {
                    0.0
                } else {
                    terrain.height(pos[0], pos[2])
                };
                let world_pos = [pos[0], pos[1] + ground_y, pos[2]];
                if let Some(c) = &entity.components.collider
                    && !c.sensor
                {
                    solids.push(NavSolid {
                        id: format!("collider:{}", entity.id),
                        kind: 0,
                        center: world_pos,
                        half_extents: [c.radius, 0.0, c.radius],
                        radius: c.radius,
                        enabled: true,
                    });
                }
                if let Some(body) = &entity.components.body
                    && body.kind == BodyKind::Static
                    && !body.sensor
                    && body.enabled
                {
                    solids.push(NavSolid::from_shape(
                        format!("body:{}", entity.id),
                        &body.shape,
                        world_pos,
                        entity.components.transform.rotation,
                        true,
                    ));
                }
            }
            solids.sort_by(|a, b| a.id.cmp(&b.id));
        }

        let height_tolerance = canon_f32(config.height_tolerance);
        Ok(Self {
            tick: 0,
            seed,
            config,
            bounds,
            water_y: canon_f32(water_y),
            max_slope_cos: canon_f32(slope_cos(max_slope_degrees)),
            wade_depth: canon_f32(wade_depth),
            height_tolerance,
            agent_radius: canon_f32(agent_radius),
            agent_height: canon_f32(agent_height),
            mesh_revision,
            grid,
            solids,
            blocker_ids,
            live_blockers,
            terrain,
            frame: [0.0; 3],
        })
    }

    /// Synchronize live blocker poses from `physics` deterministically.
    pub fn sync_live_blockers(&mut self, physics: &Physics) {
        if self.blocker_ids.is_empty() {
            return;
        }
        self.live_blockers.clear();
        for id in &self.blocker_ids {
            if let (Some(body), Some(pose)) = (physics.body(id), physics.pose(id)) {
                self.live_blockers.push(NavSolid::from_shape(
                    id.clone(),
                    &body.shape,
                    pose.translation,
                    pose.rotation,
                    pose.enabled,
                ));
            }
        }
    }
}

impl NavProvider for NavPluginState {
    fn is_walkable(&self, point: Vec3) -> bool {
        if !self.config.enabled || !point.is_finite() {
            return false;
        }
        if self
            .live_blockers
            .iter()
            .any(|b| b.contains_foot(point, self.agent_radius, self.agent_height))
        {
            return false;
        }
        let point = point - Vec3::from_array(self.frame);
        let [min_x, min_z, max_x, max_z] = self.bounds;
        if point.x < min_x || point.x > max_x || point.z < min_z || point.z > max_z {
            return false;
        }
        if let Some(grid) = &self.grid {
            return grid.is_walkable(point, self.height_tolerance);
        }
        if self
            .solids
            .iter()
            .any(|s| s.contains_foot(point, self.agent_radius, self.agent_height))
        {
            return false;
        }
        if self.terrain.form == Landform::Void {
            return false;
        }
        if self.terrain.hole(point.x, point.z) || !self.terrain.walkable(point.x, point.z) {
            return false;
        }
        let floor_y = self.terrain.height(point.x, point.z);
        if (point.y - floor_y).abs() > self.height_tolerance {
            return false;
        }
        if self.terrain.normal(point.x, point.z).y + 1.0e-4 < self.max_slope_cos {
            return false;
        }
        if self.terrain.water_at(point.x, point.z)
            && self.water_y - floor_y > self.wade_depth + 1.0e-4
        {
            return false;
        }
        true
    }

    fn floor(&self, from: Vec3, to: Vec3) -> Option<f32> {
        let frame = Vec3::from_array(self.frame);
        let y = self
            .grid
            .as_ref()
            .and_then(|grid| grid.follow(from - frame, to - frame, self.height_tolerance))
            .map(|y| y + frame.y)
            // The caller's own height is exact, a sample of the same floor is not.
            .filter(|y| (y - to.y).abs() > self.height_tolerance)
            .unwrap_or(to.y);
        self.is_walkable(Vec3::new(to.x, y, to.z)).then_some(y)
    }
}

// ============================================================================
// Canonical Deterministic Binary Snapshot / Restore (`PENV` v1)
// ============================================================================

struct BinWriter {
    buf: Vec<u8>,
}

impl BinWriter {
    fn new() -> Self {
        Self {
            buf: Vec::with_capacity(512),
        }
    }
    fn u8(&mut self, v: u8) {
        self.buf.push(v);
    }
    fn bool(&mut self, v: bool) {
        self.u8(u8::from(v));
    }
    fn u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    fn i32(&mut self, v: i32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    fn f32(&mut self, v: f32) {
        self.buf
            .extend_from_slice(&canon_f32(v).to_bits().to_le_bytes());
    }
    fn f32s<const K: usize>(&mut self, arr: [f32; K]) {
        for x in arr {
            self.f32(x);
        }
    }
    fn bytes(&mut self, b: &[u8]) {
        self.u32(b.len() as u32);
        self.buf.extend_from_slice(b);
    }
    fn string(&mut self, s: &str) {
        self.bytes(s.as_bytes());
    }
    fn opt_string(&mut self, s: Option<&str>) {
        match s {
            Some(text) => {
                self.bool(true);
                self.string(text);
            }
            None => self.bool(false),
        }
    }
    fn solid(&mut self, s: &NavSolid) {
        self.string(&s.id);
        self.u8(s.kind);
        self.f32s(s.center);
        self.f32s(s.half_extents);
        self.f32(s.radius);
        self.bool(s.enabled);
    }
}

struct BinReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> BinReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| "PENV snapshot offset overflow".to_string())?;
        if end > self.data.len() {
            return Err("truncated PENV snapshot".into());
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn bool(&mut self) -> Result<bool> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            b => Err(format!("invalid boolean byte {b} in PENV snapshot")),
        }
    }
    fn u32(&mut self) -> Result<u32> {
        let s = self.take(4)?;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }
    fn i32(&mut self) -> Result<i32> {
        let s = self.take(4)?;
        Ok(i32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }
    fn f32(&mut self) -> Result<f32> {
        let v = f32::from_bits(self.u32()?);
        if !v.is_finite() {
            return Err("non-finite float in PENV snapshot".into());
        }
        Ok(canon_f32(v))
    }
    fn f32s<const K: usize>(&mut self) -> Result<[f32; K]> {
        let mut out = [0.0; K];
        for slot in &mut out {
            *slot = self.f32()?;
        }
        Ok(out)
    }
    fn bytes(&mut self) -> Result<&'a [u8]> {
        let len = self.u32()? as usize;
        self.take(len)
    }
    fn string(&mut self) -> Result<String> {
        let b = self.bytes()?;
        std::str::from_utf8(b)
            .map(str::to_owned)
            .map_err(|_| "invalid UTF-8 string in PENV snapshot".into())
    }
    fn opt_string(&mut self) -> Result<Option<String>> {
        if self.bool()? {
            Ok(Some(self.string()?))
        } else {
            Ok(None)
        }
    }
    fn solid(&mut self) -> Result<NavSolid> {
        Ok(NavSolid {
            id: self.string()?,
            kind: self.u8()?,
            center: self.f32s::<3>()?,
            half_extents: self.f32s::<3>()?,
            radius: self.f32()?,
            enabled: self.bool()?,
        })
    }
    fn finish(&self) -> Result<()> {
        if self.pos != self.data.len() {
            return Err(format!(
                "trailing bytes in PENV snapshot ({} unread)",
                self.data.len() - self.pos
            ));
        }
        Ok(())
    }
}

impl PluginState for NavPluginState {
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn clone_box(&self) -> Box<dyn PluginState> {
        Box::new(self.clone())
    }

    fn snapshot(&self) -> Vec<u8> {
        let mut w = BinWriter::new();
        w.buf.extend_from_slice(SNAPSHOT_MAGIC);
        w.u32(SNAPSHOT_VERSION);
        w.u32(self.tick);
        w.u32(self.seed);

        // NavConfig
        w.bool(self.config.enabled);
        match self.config.bounds {
            Some(b) => {
                w.bool(true);
                w.f32s(b);
            }
            None => w.bool(false),
        }
        w.f32(self.config.cell);
        w.string(&self.config.profile);
        w.f32(self.config.max_slope_degrees);
        match self.config.wade_depth {
            Some(d) => {
                w.bool(true);
                w.f32(d);
            }
            None => w.bool(false),
        }
        w.f32(self.config.height_tolerance);

        // Effective runtime parameters
        w.f32s(self.bounds);
        w.f32(self.water_y);
        w.f32(self.max_slope_cos);
        w.f32(self.wade_depth);
        w.f32(self.height_tolerance);
        w.f32(self.agent_radius);
        w.f32(self.agent_height);
        w.opt_string(self.mesh_revision.as_deref());

        // Optional WalkabilityGrid
        match &self.grid {
            Some(g) => {
                w.bool(true);
                w.u32(g.width);
                w.u32(g.height);
                w.f32s(g.bounds);
                w.f32s(g.spacing);
                w.bytes(&g.cells);
                w.bool(g.has_heights);
                w.u32(g.height_offsets.len() as u32);
                for &off in &g.height_offsets {
                    w.u32(off);
                }
                w.u32(g.heights_mm.len() as u32);
                for &mm in &g.heights_mm {
                    w.i32(mm);
                }
            }
            None => w.bool(false),
        }

        // Static solids
        w.u32(self.solids.len() as u32);
        for s in &self.solids {
            w.solid(s);
        }

        // Blocker IDs & live blockers
        w.u32(self.blocker_ids.len() as u32);
        for id in &self.blocker_ids {
            w.string(id);
        }
        w.u32(self.live_blockers.len() as u32);
        for b in &self.live_blockers {
            w.solid(b);
        }

        // Terrain snapshot bytes
        let terrain_bytes =
            serde_json::to_vec(&self.terrain).expect("world::Terrain serialization is infallible");
        w.bytes(&terrain_bytes);
        // Only a world whose origin has moved has these.
        if self.frame != [0.0; 3] {
            w.f32s(self.frame);
        }

        w.buf
    }

    fn restore(&mut self, bytes: &[u8]) -> Result<()> {
        let mut r = BinReader::new(bytes);
        if r.take(4)? != SNAPSHOT_MAGIC {
            return Err("invalid PENV snapshot magic".into());
        }
        let version = r.u32()?;
        if version != SNAPSHOT_VERSION {
            return Err(format!("unsupported PENV snapshot version {version}"));
        }
        let tick = r.u32()?;
        let seed = r.u32()?;

        let config = NavConfig {
            enabled: r.bool()?,
            bounds: if r.bool()? {
                Some(r.f32s::<4>()?)
            } else {
                None
            },
            cell: r.f32()?,
            profile: r.string()?,
            max_slope_degrees: r.f32()?,
            wade_depth: if r.bool()? { Some(r.f32()?) } else { None },
            height_tolerance: r.f32()?,
        };
        config.validate()?;

        let bounds = r.f32s::<4>()?;
        let water_y = r.f32()?;
        let max_slope_cos = r.f32()?;
        let wade_depth = r.f32()?;
        let height_tolerance = r.f32()?;
        let agent_radius = r.f32()?;
        let agent_height = r.f32()?;
        let mesh_revision = r.opt_string()?;

        let grid = if r.bool()? {
            let width = r.u32()?;
            let height = r.u32()?;
            let g_bounds = r.f32s::<4>()?;
            let spacing = r.f32s::<2>()?;
            let cells = r.bytes()?.to_vec();
            let expected = (width as usize)
                .checked_mul(height as usize)
                .ok_or("PENV grid size overflow")?;
            if cells.len() != expected {
                return Err("PENV walkability grid cell length mismatch".into());
            }
            let has_heights = r.bool()?;
            let off_len = r.u32()? as usize;
            if has_heights && off_len != expected + 1 {
                return Err("PENV height_offsets length mismatch".into());
            }
            let mut height_offsets = Vec::with_capacity(off_len);
            for _ in 0..off_len {
                height_offsets.push(r.u32()?);
            }
            let mm_len = r.u32()? as usize;
            let mut heights_mm = Vec::with_capacity(mm_len);
            for _ in 0..mm_len {
                heights_mm.push(r.i32()?);
            }
            if has_heights {
                let mut prev = 0u32;
                for &off in &height_offsets {
                    if off < prev || off as usize > heights_mm.len() {
                        return Err("PENV height_offsets out of bounds".into());
                    }
                    prev = off;
                }
            }
            Some(WalkabilityGrid {
                width,
                height,
                bounds: g_bounds,
                spacing,
                cells,
                has_heights,
                height_offsets,
                heights_mm,
            })
        } else {
            None
        };

        let solid_count = r.u32()? as usize;
        let mut solids = Vec::with_capacity(solid_count);
        for _ in 0..solid_count {
            solids.push(r.solid()?);
        }

        let blocker_id_count = r.u32()? as usize;
        let mut blocker_ids = Vec::with_capacity(blocker_id_count);
        for _ in 0..blocker_id_count {
            blocker_ids.push(r.string()?);
        }

        let live_blocker_count = r.u32()? as usize;
        let mut live_blockers = Vec::with_capacity(live_blocker_count);
        for _ in 0..live_blocker_count {
            live_blockers.push(r.solid()?);
        }

        let terrain_bytes = r.bytes()?;
        let terrain: Terrain = world::parse_json_slice(terrain_bytes)
            .map_err(|e| format!("invalid terrain in PENV snapshot: {e}"))?;
        let frame = if r.pos < bytes.len() { r.f32s()? } else { [0.0; 3] };
        r.finish()?;

        *self = Self {
            tick,
            seed,
            config,
            bounds,
            water_y,
            max_slope_cos,
            wade_depth,
            height_tolerance,
            agent_radius,
            agent_height,
            mesh_revision,
            grid,
            solids,
            blocker_ids,
            live_blockers,
            terrain,
            frame,
        };
        Ok(())
    }
}

// ============================================================================
// SimPlugin Implementation
// ============================================================================

impl SimPlugin for NavigationPlugin {
    fn id(&self) -> PluginId {
        "navigation"
    }

    fn dependencies(&self) -> &'static [PluginId] {
        &[]
    }

    fn optional_dependencies(&self) -> &'static [PluginId] {
        &["ocean"]
    }

    fn is_active(&self, project: &Project) -> bool {
        NavConfig::is_project_active(project)
    }

    fn is_used(&self, project: &Project) -> bool {
        let play = project.game.play.as_ref();
        self.is_active(project) || play.is_some_and(|play| play.navigation.is_some())
    }

    fn validate_project(&self, project: &Project) -> Vec<Issue> {
        NavConfig::validate_project_issues(project)
    }

    fn init(&self, ctx: &InitCtx<'_>) -> Result<Box<dyn PluginState>> {
        let config = NavConfig::from_value(ctx.config)?;
        let state = NavPluginState::from_project(ctx.project, config, ctx.seed)?;
        Ok(Box::new(state))
    }

    fn init_on_stage(
        &self,
        ctx: &InitCtx<'_>,
        stage: &world::Stage,
    ) -> Result<Box<dyn PluginState>> {
        let config = NavConfig::from_value(ctx.config)?;
        let baked = stage.walk.as_ref().map_err(Clone::clone)?.as_deref();
        let state = NavPluginState::prepare(ctx.project, config, ctx.seed, baked)?;
        Ok(Box::new(state))
    }

    fn pre_physics(&self, state: &mut dyn PluginState, ctx: &mut TickCtx<'_>) -> Result<()> {
        let nav = state
            .as_any_mut()
            .downcast_mut::<NavPluginState>()
            .ok_or_else(|| "invalid navigation plugin state".to_string())?;
        nav.tick = ctx.tick;
        nav.sync_live_blockers(ctx.physics);
        Ok(())
    }

    fn post_physics(&self, state: &mut dyn PluginState, ctx: &mut TickCtx<'_>) -> Result<()> {
        let nav = state
            .as_any_mut()
            .downcast_mut::<NavPluginState>()
            .ok_or_else(|| "invalid navigation plugin state".to_string())?;
        nav.tick = ctx.tick;
        nav.sync_live_blockers(ctx.physics);
        Ok(())
    }

    fn shift_frame(&self, state: &mut dyn PluginState, delta: [f32; 3]) -> Result<()> {
        let nav = state
            .as_any_mut()
            .downcast_mut::<NavPluginState>()
            .ok_or_else(|| "invalid navigation plugin state".to_string())?;
        shift_place(&mut nav.frame, delta);
        for blocker in &mut nav.live_blockers {
            shift_place(&mut blocker.center, delta);
        }
        Ok(())
    }

    fn nav_provider<'a>(&self, state: &'a dyn PluginState) -> Option<&'a dyn NavProvider> {
        state
            .as_any()
            .downcast_ref::<NavPluginState>()
            .map(|s| s as &dyn NavProvider)
    }

    fn carry(
        &self,
        prev: &dyn PluginState,
        next: &mut dyn PluginState,
        carry: &world::levels::Carry,
    ) -> Result<()> {
        if !carry.extensions.contains("navigation") {
            return Ok(());
        }
        if let (Some(src), Some(dst)) = (
            prev.as_any().downcast_ref::<NavPluginState>(),
            next.as_any_mut().downcast_mut::<NavPluginState>(),
        ) {
            dst.tick = src.tick;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::BTreeMap;
    use world::navigation::walk::Config as WalkConfig;
    use world::plugin::{PluginRegistry, QueryCtx};
    use world::{
        Body, Camera, Components, ENGINE_API, Entity, Environment, Game, Play, Scene, Transform,
        Water,
    };

    fn blank_project() -> Project {
        Project {
            game: Game {
                schema: ENGINE_API,
                id: "nav_test".into(),
                name: "Nav Test".into(),
                scene: "main".into(),
                seed: 7,
                tick_limit: 600,
                rules: "rules".into(),
                environment: Environment::default(),
                gpu: None,
                budgets: None,
                play: Some(Play::default()),
                terrain: Some(Terrain {
                    form: Landform::Flat,
                    water: Water::Dry,
                    ..Default::default()
                }),
                plugin_configs: BTreeMap::new(),
                requirements: Vec::new(),
                description: String::new(),
                release: None,
                cache_seeks: None,
                retired_armies: (),
            },
            scene: Scene {
                places: Default::default(),
                schema: ENGINE_API,
                scene: "main".into(),
                entities: vec![Entity {
                    id: "camera".into(),
                    name: "Camera".into(),
                    parent: None,
                    tags: Vec::new(),
                    components: Components {
                        transform: Transform {
                            translation: [0.0, 4.0, 8.0],
                            ..Default::default()
                        },
                        camera: Some(Camera {
                            target: [0.0, 0.0, 0.0],
                            fov: 50.0,
                            grade: None,
                            optics: None,
                            near_meters: None,
                            far_meters: None,
                            viewmodel_fov: None,
                            viewmodel_near_meters: None,
                            viewmodel: None,
                        }),
                        ..Default::default()
                    },
                }],
                prefabs: BTreeMap::new(),
                prefab_trees: BTreeMap::new(),
                recipes: BTreeMap::new(),
                instances: BTreeMap::new(),
            },
            ui: Value::Null,
            routes: BTreeMap::new(),
            kits: BTreeMap::new(),
            scripts: BTreeMap::new(),
            documents: BTreeMap::new(),
            assets: BTreeMap::new(),
            material_functions: BTreeMap::new(),
            materials: BTreeMap::new(),
            material_instances: BTreeMap::new(),
        }
    }

    #[test]
    fn a_slope_limit_has_the_same_bits_on_every_platform() {
        // The standard cosine of Windows gives another last bit for these.
        for (degrees, bits) in [(36.67, 0x3f4d55ac_u32), (46.5, 0x3f303801), (51.11, 0x3f20b948)] {
            assert_eq!(super::slope_cos(degrees).to_bits(), bits, "{degrees}");
        }
    }

    #[test]
    fn dormant_on_blank_project_and_active_when_configured() {
        let mut p = blank_project();
        assert!(
            !NavigationPlugin.is_active(&p),
            "blank project without pluginConfigs.navigation or play.navigation must be dormant"
        );

        // Explicit pluginConfigs.navigation = false keeps plugin dormant even if play.navigation is set.
        p.game.play.as_mut().unwrap().navigation = Some(WalkConfig {
            bounds: [-8.0, -6.0, 8.0, 6.0],
            cell: 0.5,
            profiles: BTreeMap::from([("walk".into(), Default::default())]),
            links: Vec::new(),
            blockers: Vec::new(),
            expansions_per_tick: 768,
            avoidance: Default::default(),
            rebake_per_tick: 32,
        });
        assert!(NavigationPlugin.is_active(&p));

        p.game
            .plugin_configs
            .insert("navigation".into(), Value::Bool(false));
        assert!(!NavigationPlugin.is_active(&p));

        p.game.plugin_configs.insert("navigation".into(), json!({}));
        assert!(NavigationPlugin.is_active(&p));
    }

    #[test]
    fn sim_init_nav_provider_and_baked_wall_walkability() {
        crate::register_sim();
        let mut p = blank_project();
        p.game.play.as_mut().unwrap().navigation = Some(WalkConfig {
            bounds: [-6.0, -6.0, 6.0, 6.0],
            cell: 0.5,
            profiles: BTreeMap::from([("walk".into(), Default::default())]),
            links: Vec::new(),
            blockers: Vec::new(),
            expansions_per_tick: 768,
            avoidance: Default::default(),
            rebake_per_tick: 32,
        });
        // Add a static wall blocking x in [1.5, 2.5], z in [-2.0, 2.0].
        p.scene.entities.push(Entity {
            id: "wall".into(),
            name: "Wall".into(),
            parent: None,
            tags: Vec::new(),
            components: Components {
                transform: Transform {
                    translation: [2.0, 1.0, 0.0],
                    ..Default::default()
                },
                body: Some(Body {
                    kind: BodyKind::Static,
                    shape: Shape::Box {
                        half_extents: [0.5, 1.0, 2.0],
                    },
                    ..Default::default()
                }),
                ..Default::default()
            },
        });

        let cfg = Value::Null;
        let ctx = InitCtx {
            project: &p,
            config: &cfg,
            seed: 42,
        };
        let state = NavigationPlugin.init(&ctx).expect("init navigation state");
        let nav = NavigationPlugin
            .nav_provider(state.as_ref())
            .expect("NavProvider registered");

        assert!(nav.is_walkable(Vec3::new(0.0, 0.0, 0.0)));
        assert!(nav.is_walkable(Vec3::new(-3.0, 0.0, 2.0)));
        assert!(
            !nav.is_walkable(Vec3::new(2.0, 0.0, 0.0)),
            "static wall must block baked walkability"
        );
        assert!(
            !nav.is_walkable(Vec3::new(10.0, 0.0, 0.0)),
            "point outside configured bounds must be unwalkable"
        );
        assert!(
            !nav.is_walkable(Vec3::new(0.0, 4.0, 0.0)),
            "point far above floor span must be unwalkable"
        );
        assert!(!nav.is_walkable(Vec3::new(f32::NAN, 0.0, 0.0)));

        // Verify PluginRegistry + QueryCtx::nav() lookup end-to-end.
        let mut reg = PluginRegistry::new();
        reg.register(NavigationPlugin).unwrap();
        let mut states: BTreeMap<PluginId, Box<dyn PluginState>> = BTreeMap::new();
        states.insert("navigation", state);
        let stage = world::Stage::from_project_with_plugins(&p, std::sync::Arc::new(reg.clone()));
        let physics = Physics::new(Default::default()).unwrap();
        let poses = BTreeMap::new();
        let qctx = QueryCtx {
            tick: 1,
            seed: 42,
            stage: &stage,
            physics: &physics,
            poses: &poses,
            states: &states,
            registry: &reg,
        };
        let service = qctx.nav().expect("QueryCtx::nav() resolves NavigationPlugin");
        assert!(service.is_walkable(Vec3::new(0.0, 0.0, 0.0)));
        assert!(!service.is_walkable(Vec3::new(2.0, 0.0, 0.0)));
    }

    /// A run starts with the walking mesh its stage holds. Baking it again doubled the wait.
    #[test]
    fn a_run_reuses_the_walking_mesh_of_its_stage() {
        let scene = |water: f32, cell: f32| {
            let mut p = blank_project();
            p.game.play.as_mut().unwrap().navigation = Some(WalkConfig {
                bounds: [-8.0, -8.0, 8.0, 8.0],
                cell,
                profiles: BTreeMap::from([("walk".into(), Default::default())]),
                links: Vec::new(),
                blockers: Vec::new(),
                expansions_per_tick: 768,
                avoidance: Default::default(),
                rebake_per_tick: 32,
            });
            p.game.environment.water_y = water;
            p.scene.entities.push(Entity {
                id: "wall".into(),
                name: "wall".into(),
                parent: None,
                tags: Vec::new(),
                components: Components {
                    transform: Transform { translation: [3.0, 1.0, 0.0], ..Default::default() },
                    body: Some(Body {
                        kind: BodyKind::Static,
                        shape: Shape::Box { half_extents: [1.0, 1.0, 1.0] },
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            });
            p
        };
        world::navigation::walk::register_walk_nav_host(&crate::walk::HOST);
        let mut reg = PluginRegistry::new();
        reg.register(NavigationPlugin).unwrap();
        let reg = std::sync::Arc::new(reg);
        let stage = |p: &Project| world::Stage::from_project_with_plugins(p, reg.clone());
        let start = |p: &Project, stage: &world::Stage| {
            let ctx = InitCtx { project: p, config: &Value::Null, seed: 7 };
            let state = NavigationPlugin.init_on_stage(&ctx, stage).unwrap();
            state.as_any().downcast_ref::<NavPluginState>().unwrap().clone()
        };
        let (p, other, coarse) = (scene(-2.0, 0.5), scene(-3.0, 0.5), scene(-2.0, 1.0));
        let (own, theirs) = (stage(&p), stage(&other));
        let held = |s: &world::Stage| {
            Some(s.walk.as_ref().unwrap().as_ref().unwrap().revision().to_string())
        };
        // The same state as a run that bakes for itself.
        let alone = NavPluginState::from_project(&p, NavConfig::default(), 7).unwrap();
        assert_eq!(start(&p, &own), alone);
        // The stage's mesh is the one in use.
        assert_ne!(held(&own), held(&theirs));
        assert_eq!(start(&p, &theirs).mesh_revision, held(&theirs));
        // A mesh of another configuration is left aside.
        assert_eq!(start(&p, &stage(&coarse)), alone);
    }

    #[test]
    fn walkers_keep_to_their_own_floor_on_grids_of_any_size() {
        let block = |id: &str, at: [f32; 3], half_extents: [f32; 3]| Entity {
            id: id.into(),
            name: id.into(),
            parent: None,
            tags: Vec::new(),
            components: Components {
                transform: Transform { translation: at, ..Default::default() },
                body: Some(Body {
                    kind: BodyKind::Static,
                    shape: Shape::Box { half_extents },
                    ..Default::default()
                }),
                ..Default::default()
            },
        };
        // Below and above the 10,000 dots that a picture of the grid shows.
        for half in [8.0, 14.0] {
            let mut p = blank_project();
            p.game.play.as_mut().unwrap().navigation = Some(WalkConfig {
                bounds: [-half, -half, half, half],
                cell: 0.25,
                profiles: BTreeMap::from([("walk".into(), Default::default())]),
                links: Vec::new(),
                blockers: Vec::new(),
                expansions_per_tick: 768,
                avoidance: Default::default(),
                rebake_per_tick: 32,
            });
            // Stairs along +x up to a deck that has a wall below it.
            p.scene.entities.push(block("deck", [4.0, 2.85, 0.0], [2.0, 0.15, 3.0]));
            p.scene.entities.push(block("wall", [4.0, 1.35, 0.0], [0.15, 1.35, 3.0]));
            for i in 0..15u8 {
                let i = f32::from(i);
                let top = 0.2 * (i + 1.0);
                p.scene.entities.push(block(
                    &format!("step{i}"),
                    [-2.35 + 0.3 * i, top * 0.5, 0.0],
                    [0.15, top * 0.5, 1.5],
                ));
            }
            let cfg = Value::Null;
            let state = NavigationPlugin
                .init(&InitCtx { project: &p, config: &cfg, seed: 42 })
                .unwrap();
            let nav = NavigationPlugin.nav_provider(state.as_ref()).unwrap();
            let floor = |from: [f32; 3], x: f32| nav.floor(from.into(), Vec3::new(x, 0.0, 0.0));
            let near = |y: Option<f32>, want: f32| y.is_some_and(|y| (y - want).abs() < 0.25);

            assert!(!nav.is_walkable(Vec3::new(5.0, 1.5, 0.0)), "between two floors, {half}");
            assert!(near(floor([3.0, 3.0, 0.0], 4.0), 3.0), "over the wall, {half}");
            assert_eq!(floor([3.0, 0.0, 0.0], 4.0), None, "into the wall, {half}");
            assert_eq!(floor([5.0, 3.0, 0.0], 6.5), None, "off the deck, {half}");
            assert_eq!(floor([5.0, 0.0, 0.0], 6.5), Some(0.0), "below the deck, {half}");
            assert!(near(floor([-3.0, 0.0, 0.0], -1.5), 1.0), "up the stairs, {half}");
            assert!(near(floor([1.0, 2.4, 0.0], -0.5), 1.6), "down the stairs, {half}");
            assert_eq!(floor([-5.0, 1.5, 0.0], -4.0), Some(0.0), "in the air, {half}");
        }
    }

    #[test]
    fn snapshot_restore_roundtrip_is_bit_exact() {
        crate::register_sim();
        let mut p = blank_project();
        p.game.play.as_mut().unwrap().navigation = Some(WalkConfig {
            bounds: [-4.0, -4.0, 4.0, 4.0],
            cell: 0.5,
            profiles: BTreeMap::from([("walk".into(), Default::default())]),
            links: Vec::new(),
            blockers: Vec::new(),
            expansions_per_tick: 768,
            avoidance: Default::default(),
            rebake_per_tick: 32,
        });
        let cfg = json!({ "heightTolerance": 0.6 });
        let ctx = InitCtx {
            project: &p,
            config: &cfg,
            seed: 99,
        };
        let mut state = NavigationPlugin.init(&ctx).unwrap();
        let bytes = state.snapshot();
        assert_eq!(&bytes[..4], b"PENV");

        let mut restored = NavPluginState::default();
        restored.restore(&bytes).unwrap();
        assert_eq!(restored.snapshot(), bytes);
        assert_eq!(restored.digest(), state.digest());

        let orig = state.as_any().downcast_ref::<NavPluginState>().unwrap();
        assert_eq!(&restored, orig);
        assert!(restored.is_walkable(Vec3::new(0.0, 0.0, 0.0)));
        assert!(!restored.is_walkable(Vec3::new(8.0, 0.0, 0.0)));

        // Corrupt magic and trailing bytes must be rejected.
        let mut bad = bytes.clone();
        bad[0] = b'X';
        assert!(state.restore(&bad).is_err());

        let mut trailing = bytes;
        trailing.push(0);
        assert!(state.restore(&trailing).is_err());
    }

    #[test]
    fn terrain_only_config_respects_bounds_water_and_solids() {
        let mut p = blank_project();
        p.game.environment.water_y = 0.0;
        p.game.terrain = Some(Terrain {
            form: Landform::Flat,
            elevation: -1.0,
            water: Water::Sea,
            wade_depth: 0.3,
            ..Default::default()
        });
        let cfg = json!({ "bounds": [-10.0, -10.0, 10.0, 10.0] });
        let ctx = InitCtx {
            project: &p,
            config: &cfg,
            seed: 1,
        };
        let state = NavigationPlugin.init(&ctx).unwrap();
        let nav = NavigationPlugin.nav_provider(state.as_ref()).unwrap();
        assert!(
            !nav.is_walkable(Vec3::new(0.0, -1.0, 0.0)),
            "deep sea below wadeDepth must be unwalkable"
        );

        // Dry flat terrain with a static box obstacle.
        let mut dry = blank_project();
        dry.scene.entities.push(Entity {
            id: "pillar".into(),
            name: "Pillar".into(),
            parent: None,
            tags: Vec::new(),
            components: Components {
                transform: Transform {
                    translation: [3.0, 1.0, 0.0],
                    ..Default::default()
                },
                body: Some(Body {
                    kind: BodyKind::Static,
                    shape: Shape::Box {
                        half_extents: [0.5, 1.0, 0.5],
                    },
                    ..Default::default()
                }),
                ..Default::default()
            },
        });
        let dry_ctx = InitCtx {
            project: &dry,
            config: &cfg,
            seed: 1,
        };
        let dry_state = NavigationPlugin.init(&dry_ctx).unwrap();
        let dry_nav = NavigationPlugin.nav_provider(dry_state.as_ref()).unwrap();
        assert!(dry_nav.is_walkable(Vec3::new(0.0, 0.0, 0.0)));
        assert!(!dry_nav.is_walkable(Vec3::new(3.0, 0.0, 0.0)));
        assert!(!dry_nav.is_walkable(Vec3::new(12.0, 0.0, 0.0)));
    }
}
