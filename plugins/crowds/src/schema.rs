//! Unified schema for `pe-crowds`: project-level configuration (`CrowdsConfig` for
//! `game.pluginConfigs["crowds"]`), group/stream/audience presets, avoidance/flow-field/LOD
//! settings, dynamic capacity budgets (eliminating the legacy 384 KiB static Wasm cap),
//! and `#[derive(PluginComponent)]` entity components (`crowds.Member`, `crowds.Obstacle`).

use pe_macros::PluginComponent;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;
use world::{Issue, Project, Result};

// Default capacities suitable for realistic scenes while allowing unconstrained native budgets
// and honoring explicit smaller budgets set in config/tests.
pub const DEFAULT_MAX_MEMBERS: usize = 4096;
pub const MAX_CONFIGURABLE_MEMBERS: usize = world::budgets::SAFE_MAX_COUNT;
pub const DEFAULT_MAX_GROUPS: usize = 256;
pub const MAX_CONFIGURABLE_GROUPS: usize = world::budgets::SAFE_MAX_COUNT;
pub const DEFAULT_MAX_POINTS: usize = 32;
pub const MAX_CONFIGURABLE_POINTS: usize = world::budgets::SAFE_MAX_COUNT;
pub const DEFAULT_MAX_FIELDS: usize = 8;
pub const MAX_CONFIGURABLE_FIELDS: usize = world::budgets::SAFE_MAX_COUNT;
pub const DEFAULT_MAX_NODES: usize = 256;
pub const MAX_CONFIGURABLE_NODES: usize = world::budgets::SAFE_MAX_COUNT;
pub const DEFAULT_MAX_EDGES: usize = 2048;
pub const MAX_CONFIGURABLE_EDGES: usize = world::budgets::SAFE_MAX_COUNT;
pub const DEFAULT_MAX_LOGICAL: usize = 65_536;
pub const MAX_CONFIGURABLE_LOGICAL: usize = world::budgets::SAFE_MAX_COUNT;
pub const DEFAULT_MAX_AMBIENT: usize = 131_072;
pub const MAX_CONFIGURABLE_AMBIENT: usize = world::budgets::SAFE_MAX_COUNT;
pub const DEFAULT_MAX_STREAMS: usize = 128;
pub const MAX_CONFIGURABLE_STREAMS: usize = world::budgets::SAFE_MAX_COUNT;
pub const DEFAULT_MAX_OBSTACLES: usize = 1024;
pub const MAX_CONFIGURABLE_OBSTACLES: usize = world::budgets::SAFE_MAX_COUNT;
pub const EVENT_RING_SIZE: usize = 1024;

// Member status codes (100% parity with Psychoscript contract).
pub const STATUS_IDLE: u32 = 0;
pub const STATUS_MOVING: u32 = 1;
pub const STATUS_ARRIVED: u32 = 2;
pub const STATUS_PLANNING: u32 = 3;
pub const STATUS_UNREACHABLE: u32 = 4;
pub const STATUS_INVALIDATED: u32 = 5;
pub const STATUS_APPROACH: u32 = 6;
pub const STATUS_PASSAGE: u32 = 7;
pub const STATUS_QUEUED: u32 = 8;
pub const STATUS_OCCUPIED: u32 = 9;
pub const STATUS_YIELDING: u32 = 10;
pub const STATUS_STUCK: u32 = 11;
pub const STATUS_REVERSAL: u32 = 12;
pub const STATUS_CLOSED: u32 = 13;
pub const STATUS_RETIRED: u32 = 14;
pub const STATUS_EXPIRED: u32 = 15;
pub const STATUS_OVERSIZE: u32 = 16;
pub const STATUS_UNAVAILABLE: u32 = 17;
pub const STATUS_REGROUP: u32 = 18;
pub const STATUS_ASSIGNED: u32 = 19;

// Controller movement flag bits (matching legacy simulation ABI 2).
pub const MOVEMENT_READY: u32 = 1;
pub const MOVEMENT_GROUNDED: u32 = 2;
pub const MOVEMENT_BLOCKED: u32 = 4;
pub const MOVEMENT_STEPPED: u32 = 8;
pub const MOVEMENT_TRUNCATED: u32 = 16;
pub const MOVEMENT_LOCKED: u32 = 32;

// Navigation flags (matching legacy simulation ABI 2).
pub const NAV_LIVE: u32 = 1;
pub const NAV_BLOCKED: u32 = 2;
pub const NAV_TERRAIN: u32 = 4;
pub const NAV_WADE: u32 = 8;
pub const NAV_DIAGONAL: u32 = 16;
pub const NAV_LINK: u32 = 32;
pub const NAV_UNAVAILABLE: u32 = 64;
pub const NAV_VOLUME: u32 = 2048;

fn default_true() -> bool {
    true
}
fn default_one_u32() -> u32 {
    1
}
fn default_one_f32() -> f32 {
    1.0
}
fn default_seed() -> u32 {
    73
}
fn default_limits() -> [f32; 4] {
    [1.6, 5.0, 6.0, 0.08]
}
fn default_bounds() -> [f32; 2] {
    [-9999.0, 9999.0]
}
fn default_weights() -> [f32; 4] {
    [0.38, 0.0, 0.0, 0.84]
}
fn default_radii() -> [f32; 4] {
    [0.12, 2.6, 1.05, 1.2]
}
fn default_tint() -> [f32; 3] {
    [0.18, 0.36, 0.72]
}
fn default_stream_tint() -> [f32; 3] {
    [0.48, 0.18, 0.1]
}
fn default_audience_tint() -> [f32; 3] {
    [0.39, 0.18, 0.07]
}
fn default_stream_dir() -> [f32; 3] {
    [0.0, 0.0, 1.0]
}
fn default_stream_spacing() -> [f32; 2] {
    [1.4, 1.55]
}
fn default_stream_distance() -> f32 {
    30.0
}
fn default_stream_speed() -> [f32; 2] {
    [1.2, 1.85]
}
fn default_stream_accel() -> f32 {
    2.6
}
fn default_stream_radius() -> f32 {
    0.28
}
fn default_audience_columns() -> u32 {
    100
}
fn default_audience_step() -> [f32; 3] {
    [1.0, 0.0, 1.0]
}
fn default_footprint() -> [f32; 2] {
    [0.27, 0.9]
}
fn default_pose() -> [f32; 4] {
    [0.0, 0.0, 1.0, 0.0]
}
fn default_expansions_per_tick() -> u32 {
    24
}
fn default_lod_enter() -> f32 {
    14.0
}
fn default_lod_compact_enter() -> f32 {
    10.0
}
fn default_lod_hysteresis() -> f32 {
    4.0
}
fn default_max_members() -> u32 {
    DEFAULT_MAX_MEMBERS as u32
}
fn default_max_groups() -> u32 {
    DEFAULT_MAX_GROUPS as u32
}
fn default_max_points() -> u32 {
    DEFAULT_MAX_POINTS as u32
}
fn default_max_fields() -> u32 {
    DEFAULT_MAX_FIELDS as u32
}
fn default_max_nodes() -> u32 {
    DEFAULT_MAX_NODES as u32
}
fn default_max_edges() -> u32 {
    DEFAULT_MAX_EDGES as u32
}
fn default_max_logical() -> u32 {
    DEFAULT_MAX_LOGICAL as u32
}
fn default_max_ambient() -> u32 {
    DEFAULT_MAX_AMBIENT as u32
}
fn default_max_streams() -> u32 {
    DEFAULT_MAX_STREAMS as u32
}
fn default_max_obstacles() -> u32 {
    DEFAULT_MAX_OBSTACLES as u32
}
fn default_wade_depth() -> f32 {
    0.45
}
fn default_water_current_weight() -> f32 {
    1.0
}

pub(crate) fn valid_range(v: f32, lo: f32, hi: f32) -> bool {
    v.is_finite() && (lo..=hi).contains(&v)
}

pub(crate) fn valid_vec2(v: [f32; 2], lo: f32, hi: f32) -> bool {
    v.into_iter().all(|c| valid_range(c, lo, hi))
}

pub(crate) fn valid_vec3(v: [f32; 3], lo: f32, hi: f32) -> bool {
    v.into_iter().all(|c| valid_range(c, lo, hi))
}

pub(crate) fn valid_vec4(v: [f32; 4], lo: f32, hi: f32) -> bool {
    v.into_iter().all(|c| valid_range(c, lo, hi))
}

/// Project-level configuration stored under `game.pluginConfigs["crowds"]`.
///
/// Replaces the legacy fixed 384 KiB static-memory Wasm cap with typed, dynamic
/// simulation/GPU budgets, pre-configured group/stream/audience profiles, avoidance
/// coupling, flow-field tuning, and LOD hysteresis settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct CrowdsConfig {
    /// Whether the crowds plugin starts active (`true` by default).
    #[serde(default = "default_true")]
    pub active: bool,
    /// Master deterministic seed (`0` derives from the world seed).
    #[serde(default)]
    pub seed: u32,
    /// Optional pre-configured crowd group profiles (1-based group IDs).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<GroupConfig>,
    /// Optional pre-configured logical pedestrian streams (1-based stream IDs).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub streams: Vec<StreamConfig>,
    /// Optional decorative audience bank.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audience: Option<AudienceConfig>,
    /// Predictive avoidance, `NavProvider`, `WaterField`, and terrain coupling settings.
    #[serde(default)]
    pub avoidance: AvoidanceConfig,
    /// Reverse-Dijkstra flow-field planner defaults.
    #[serde(default)]
    pub flow_field: FlowFieldDefaults,
    /// GPU presentation LOD hysteresis and figure/impostor tier budgets.
    #[serde(default)]
    pub lod: LodConfig,
    /// Dynamic capacity budgets for physical members, groups, fields, streams, and audience.
    #[serde(default)]
    pub budgets: CrowdsBudgets,
}

impl Default for CrowdsConfig {
    fn default() -> Self {
        Self {
            active: true,
            seed: 0,
            groups: Vec::new(),
            streams: Vec::new(),
            audience: None,
            avoidance: AvoidanceConfig::default(),
            flow_field: FlowFieldDefaults::default(),
            lod: LodConfig::default(),
            budgets: CrowdsBudgets::default(),
        }
    }
}

/// Declarative crowd group profile inside `CrowdsConfig::groups`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct GroupConfig {
    /// 1-based group identifier (`1..=budgets.maxGroups`).
    #[serde(default = "default_one_u32")]
    pub group: u32,
    /// Volumetric 3D group (birds/fish) when `true`, grounded XZ group when `false`.
    #[serde(default)]
    pub volume: bool,
    /// Navigation profile token (`1` default or FNV-1a profile name hash).
    #[serde(default = "default_one_u32")]
    pub profile: u32,
    /// `[speed m/s, acceleration m/s^2, turnRate rad/s, arrivalTolerance m]`.
    #[serde(default = "default_limits")]
    pub limits: [f32; 4],
    /// `[minY, maxY]` world elevation bounds for volumetric groups.
    #[serde(default = "default_bounds")]
    pub bounds: [f32; 2],
    /// `[separation, cohesion, alignment, predictiveAvoidance]`.
    #[serde(default = "default_weights")]
    pub weights: [f32; 4],
    /// `[extraClearance, neighbourRadius, horizonSec, reserved]`.
    #[serde(default = "default_radii")]
    pub radii: [f32; 4],
    /// Medium current velocity in m/s.
    #[serde(default)]
    pub current: [f32; 3],
    /// Deterministic steering seed.
    #[serde(default = "default_seed")]
    pub seed: u32,
    /// Open-space steering update stride in ticks (`1..=16`).
    #[serde(default = "default_one_u32")]
    pub stride: u32,
    /// Procedural visual style (`0` hidden, `1` uniform, `2` civilian, `3` bird, `4` fish, `7` seated).
    #[serde(default)]
    pub style: u32,
    /// Linear RGB garment/body tint.
    #[serde(default = "default_tint")]
    pub tint: [f32; 3],
    /// Uniform visual scale factor.
    #[serde(default = "default_one_f32")]
    pub scale: f32,
}

impl Default for GroupConfig {
    fn default() -> Self {
        Self {
            group: 1,
            volume: false,
            profile: 1,
            limits: default_limits(),
            bounds: default_bounds(),
            weights: default_weights(),
            radii: default_radii(),
            current: [0.0; 3],
            seed: default_seed(),
            stride: 1,
            style: 0,
            tint: default_tint(),
            scale: 1.0,
        }
    }
}

impl GroupConfig {
    pub fn validate(&self, max_groups: usize, path: &str) -> Result<()> {
        if self.group == 0 || self.group as usize > max_groups {
            return Err(format!("{path}.group must be within 1..={max_groups}"));
        }
        if self.profile == 0 {
            return Err(format!("{path}.profile must be >= 1"));
        }
        if !valid_vec4(self.limits, 0.001, 300.0) {
            return Err(format!("{path}.limits values must be within [0.001, 300]"));
        }
        if !valid_vec2(self.bounds, -100_000.0, 100_000.0) || self.bounds[0] >= self.bounds[1] {
            return Err(format!(
                "{path}.bounds must be finite increasing bounds within [-100000, 100000]"
            ));
        }
        if !valid_vec4(self.weights, 0.0, 10.0) {
            return Err(format!("{path}.weights values must be within [0, 10]"));
        }
        if !valid_vec4(self.radii, 0.0, 20.0) || self.radii[1] < 0.05 {
            return Err(format!(
                "{path}.radii values must be within [0, 20] with neighbour radius >= 0.05"
            ));
        }
        if !valid_vec3(self.current, -100_000.0, 100_000.0) {
            return Err(format!("{path}.current must be within [-100000, 100000]"));
        }
        if !(1..=16).contains(&self.stride) {
            return Err(format!("{path}.stride must be within 1..=16"));
        }
        if self.style > 7 {
            return Err(format!("{path}.style must be within 0..=7"));
        }
        if !valid_vec3(self.tint, 0.0, 4.0) {
            return Err(format!("{path}.tint channels must be within [0, 4]"));
        }
        if !valid_range(self.scale, 0.02, 30.0) {
            return Err(format!("{path}.scale must be within [0.02, 30]"));
        }
        Ok(())
    }
}

/// Declarative logical pedestrian stream inside `CrowdsConfig::streams`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct StreamConfig {
    #[serde(default = "default_one_u32")]
    pub stream: u32,
    #[serde(default = "default_one_u32")]
    pub count: u32,
    #[serde(default = "default_one_u32")]
    pub columns: u32,
    #[serde(default)]
    pub origin: [f32; 3],
    #[serde(default = "default_stream_dir")]
    pub direction: [f32; 3],
    #[serde(default = "default_stream_spacing")]
    pub spacing: [f32; 2],
    #[serde(default = "default_stream_distance")]
    pub distance: f32,
    #[serde(default = "default_stream_speed")]
    pub speed: [f32; 2],
    #[serde(default = "default_stream_accel")]
    pub acceleration: f32,
    #[serde(default = "default_stream_radius")]
    pub radius: f32,
    #[serde(default = "default_one_u32")]
    pub stride: u32,
    #[serde(default = "default_seed")]
    pub seed: u32,
    #[serde(default = "default_stream_tint")]
    pub tint: [f32; 3],
    #[serde(default)]
    pub film_ids: bool,
}

impl Default for StreamConfig {
    fn default() -> Self {
        Self {
            stream: 1,
            count: 1,
            columns: 1,
            origin: [0.0; 3],
            direction: default_stream_dir(),
            spacing: default_stream_spacing(),
            distance: default_stream_distance(),
            speed: default_stream_speed(),
            acceleration: default_stream_accel(),
            radius: default_stream_radius(),
            stride: 1,
            seed: default_seed(),
            tint: default_stream_tint(),
            film_ids: false,
        }
    }
}

impl StreamConfig {
    pub fn validate(&self, max_streams: usize, max_logical: usize, path: &str) -> Result<()> {
        if self.stream == 0 || self.stream as usize > max_streams {
            return Err(format!("{path}.stream must be within 1..={max_streams}"));
        }
        if self.count == 0 || self.count as usize > max_logical {
            return Err(format!("{path}.count must be within 1..={max_logical}"));
        }
        if self.columns == 0 || self.columns > self.count {
            return Err(format!("{path}.columns must be within 1..=count"));
        }
        if !valid_vec3(self.origin, -100_000.0, 100_000.0) {
            return Err(format!("{path}.origin out of bounds"));
        }
        if !valid_vec3(self.direction, -100_000.0, 100_000.0)
            || crate::math::length(crate::math::flat(self.direction)) < 1e-4
        {
            return Err(format!("{path}.direction must have a nonzero XZ projection"));
        }
        if !valid_range(self.radius, 0.06, 2.0) {
            return Err(format!("{path}.radius must be within [0.06, 2]"));
        }
        let min_gap = 2.0 * self.radius + 0.04;
        if !valid_vec2(self.spacing, 0.1, 80.0)
            || self.spacing[0] < min_gap
            || self.spacing[1] < min_gap
        {
            return Err(format!(
                "{path}.spacing must be within [0.1, 80] and >= {min_gap}"
            ));
        }
        if !valid_range(self.distance, 1.0, 10_000.0) {
            return Err(format!("{path}.distance must be within [1, 10000]"));
        }
        if !valid_vec2(self.speed, 0.1, 12.0) || self.speed[0] > self.speed[1] {
            return Err(format!(
                "{path}.speed must be non-decreasing within [0.1, 12]"
            ));
        }
        if !valid_range(self.acceleration, 0.1, 30.0) {
            return Err(format!("{path}.acceleration must be within [0.1, 30]"));
        }
        if !(1..=16).contains(&self.stride) {
            return Err(format!("{path}.stride must be within 1..=16"));
        }
        if !valid_vec3(self.tint, 0.0, 4.0) {
            return Err(format!("{path}.tint channels must be within [0, 4]"));
        }
        Ok(())
    }
}

/// Declarative decorative audience bank inside `CrowdsConfig::audience`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct AudienceConfig {
    #[serde(default)]
    pub count: u32,
    #[serde(default = "default_audience_columns")]
    pub columns: u32,
    #[serde(default)]
    pub origin: [f32; 3],
    #[serde(default = "default_audience_step")]
    pub step: [f32; 3],
    #[serde(default = "default_audience_tint")]
    pub tint: [f32; 3],
    #[serde(default = "default_true")]
    pub seated: bool,
    #[serde(default)]
    pub film_ids: bool,
}

impl Default for AudienceConfig {
    fn default() -> Self {
        Self {
            count: 0,
            columns: default_audience_columns(),
            origin: [0.0; 3],
            step: default_audience_step(),
            tint: default_audience_tint(),
            seated: true,
            film_ids: false,
        }
    }
}

impl AudienceConfig {
    pub fn validate(&self, max_ambient: usize) -> Result<()> {
        if self.count as usize > max_ambient {
            return Err(format!(
                "crowds.audience.count must be <= {max_ambient}"
            ));
        }
        if self.columns == 0 || self.columns as usize > MAX_CONFIGURABLE_AMBIENT {
            return Err(format!(
                "crowds.audience.columns must be within 1..={MAX_CONFIGURABLE_AMBIENT}"
            ));
        }
        if !valid_vec3(self.origin, -100_000.0, 100_000.0) {
            return Err("crowds.audience.origin out of bounds".into());
        }
        if !valid_vec3(self.step, -100_000.0, 100_000.0)
            || self.step[0].abs() < 0.48
            || self.step[2].abs() < 0.52
        {
            return Err(
                "crowds.audience.step must be finite with |step.x| >= 0.48 and |step.z| >= 0.52"
                    .into(),
            );
        }
        if !valid_vec3(self.tint, 0.0, 4.0) {
            return Err("crowds.audience.tint channels must be within [0, 4]".into());
        }
        Ok(())
    }
}

/// Steering avoidance & cross-domain service coupling (`NavProvider`, `WaterField`, `Terrain`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct AvoidanceConfig {
    /// Couple ground steering against an active sibling `NavProvider` (`ctx.nav()`).
    #[serde(default = "default_true")]
    pub nav_coupling: bool,
    /// Couple ground wading checks and volumetric swimming currents against `WaterField` (`ctx.water()`).
    #[serde(default = "default_true")]
    pub water_coupling: bool,
    /// Maximum water depth in metres that grounded walkers may wade through before deflecting.
    #[serde(default = "default_wade_depth")]
    pub wade_depth: f32,
    /// Multiplier applied to `WaterField::sample().velocity` for submerged volumetric groups.
    #[serde(default = "default_water_current_weight")]
    pub water_current_weight: f32,
}

impl Default for AvoidanceConfig {
    fn default() -> Self {
        Self {
            nav_coupling: true,
            water_coupling: true,
            wade_depth: default_wade_depth(),
            water_current_weight: default_water_current_weight(),
        }
    }
}

impl AvoidanceConfig {
    pub fn validate(&self) -> Result<()> {
        if !valid_range(self.wade_depth, 0.0, 100.0) {
            return Err("crowds.avoidance.wadeDepth must be within [0, 100] m".into());
        }
        if !valid_range(self.water_current_weight, 0.0, 4.0) {
            return Err("crowds.avoidance.waterCurrentWeight must be within [0, 4]".into());
        }
        Ok(())
    }
}

/// Flow-field reverse-Dijkstra planner defaults.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct FlowFieldDefaults {
    /// Global node expansions settled per tick across all pending flow fields (`>= 1`).
    #[serde(default = "default_expansions_per_tick")]
    pub expansions_per_tick: u32,
}

impl Default for FlowFieldDefaults {
    fn default() -> Self {
        Self {
            expansions_per_tick: default_expansions_per_tick(),
        }
    }
}

impl FlowFieldDefaults {
    pub fn validate(&self) -> Result<()> {
        if self.expansions_per_tick == 0 || self.expansions_per_tick > world::budgets::SAFE_MAX_U32
        {
            return Err(format!(
                "crowds.flowField.expansionsPerTick must be within 1..={}",
                world::budgets::SAFE_MAX_U32
            ));
        }
        Ok(())
    }
}

/// GPU presentation LOD hysteresis parameters.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct LodConfig {
    /// Scale-adjusted distance (m) entering medium tier on Standard profile.
    #[serde(default = "default_lod_enter")]
    pub enter_distance: f32,
    /// Scale-adjusted distance (m) entering medium tier on Compact profile.
    #[serde(default = "default_lod_compact_enter")]
    pub compact_enter_distance: f32,
    /// Hysteresis band (m) added to enter distance before leaving high tier.
    #[serde(default = "default_lod_hysteresis")]
    pub hysteresis: f32,
    /// Enable contact ground shadow pass for grounded full figures.
    #[serde(default = "default_true")]
    pub contact_shadows: bool,
}

impl Default for LodConfig {
    fn default() -> Self {
        Self {
            enter_distance: default_lod_enter(),
            compact_enter_distance: default_lod_compact_enter(),
            hysteresis: default_lod_hysteresis(),
            contact_shadows: true,
        }
    }
}

impl LodConfig {
    pub fn validate(&self) -> Result<()> {
        if !valid_range(self.enter_distance, 1.0, 500.0)
            || !valid_range(self.compact_enter_distance, 1.0, 500.0)
            || !valid_range(self.hysteresis, 0.0, 100.0)
        {
            return Err(
                "crowds.lod distances must be within [1, 500] m with hysteresis in [0, 100] m"
                    .into(),
            );
        }
        Ok(())
    }
}

/// Configurable capacity budgets replacing the legacy 384 KiB static Wasm layout.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct CrowdsBudgets {
    #[serde(default = "default_max_members")]
    pub max_members: u32,
    #[serde(default = "default_max_groups")]
    pub max_groups: u32,
    #[serde(default = "default_max_points")]
    pub max_points: u32,
    #[serde(default = "default_max_fields")]
    pub max_fields: u32,
    #[serde(default = "default_max_nodes")]
    pub max_nodes: u32,
    #[serde(default = "default_max_edges")]
    pub max_edges: u32,
    #[serde(default = "default_max_logical")]
    pub max_logical: u32,
    #[serde(default = "default_max_ambient")]
    pub max_ambient: u32,
    #[serde(default = "default_max_streams")]
    pub max_streams: u32,
    #[serde(default = "default_max_obstacles")]
    pub max_obstacles: u32,
}

impl Default for CrowdsBudgets {
    fn default() -> Self {
        Self {
            max_members: default_max_members(),
            max_groups: default_max_groups(),
            max_points: default_max_points(),
            max_fields: default_max_fields(),
            max_nodes: default_max_nodes(),
            max_edges: default_max_edges(),
            max_logical: default_max_logical(),
            max_ambient: default_max_ambient(),
            max_streams: default_max_streams(),
            max_obstacles: default_max_obstacles(),
        }
    }
}

impl CrowdsBudgets {
    pub fn validate(&self) -> Result<()> {
        if !(1..=MAX_CONFIGURABLE_MEMBERS as u32).contains(&self.max_members) {
            return Err(format!(
                "crowds.budgets.maxMembers must be within 1..={MAX_CONFIGURABLE_MEMBERS}"
            ));
        }
        if !(1..=MAX_CONFIGURABLE_GROUPS as u32).contains(&self.max_groups) {
            return Err(format!(
                "crowds.budgets.maxGroups must be within 1..={MAX_CONFIGURABLE_GROUPS}"
            ));
        }
        if !(1..=MAX_CONFIGURABLE_POINTS as u32).contains(&self.max_points) {
            return Err(format!(
                "crowds.budgets.maxPoints must be within 1..={MAX_CONFIGURABLE_POINTS}"
            ));
        }
        if !(1..=MAX_CONFIGURABLE_FIELDS as u32).contains(&self.max_fields) {
            return Err(format!(
                "crowds.budgets.maxFields must be within 1..={MAX_CONFIGURABLE_FIELDS}"
            ));
        }
        if !(1..=MAX_CONFIGURABLE_NODES as u32).contains(&self.max_nodes) {
            return Err(format!(
                "crowds.budgets.maxNodes must be within 1..={MAX_CONFIGURABLE_NODES}"
            ));
        }
        if !(1..=MAX_CONFIGURABLE_EDGES as u32).contains(&self.max_edges) {
            return Err(format!(
                "crowds.budgets.maxEdges must be within 1..={MAX_CONFIGURABLE_EDGES}"
            ));
        }
        if !(1..=MAX_CONFIGURABLE_LOGICAL as u32).contains(&self.max_logical) {
            return Err(format!(
                "crowds.budgets.maxLogical must be within 1..={MAX_CONFIGURABLE_LOGICAL}"
            ));
        }
        if !(1..=MAX_CONFIGURABLE_AMBIENT as u32).contains(&self.max_ambient) {
            return Err(format!(
                "crowds.budgets.maxAmbient must be within 1..={MAX_CONFIGURABLE_AMBIENT}"
            ));
        }
        if !(1..=MAX_CONFIGURABLE_STREAMS as u32).contains(&self.max_streams) {
            return Err(format!(
                "crowds.budgets.maxStreams must be within 1..={MAX_CONFIGURABLE_STREAMS}"
            ));
        }
        if !(1..=MAX_CONFIGURABLE_OBSTACLES as u32).contains(&self.max_obstacles) {
            return Err(format!(
                "crowds.budgets.maxObstacles must be within 1..={MAX_CONFIGURABLE_OBSTACLES}"
            ));
        }
        Ok(())
    }
}

impl CrowdsConfig {
    /// Auto-grow default or smaller budgets when config explicitly declares more groups,
    /// streams, logical travellers, or audience members.
    pub fn auto_grow_budgets(&mut self) {
        if self.budgets.max_groups >= 1
            && let Some(max_g) = self.groups.iter().map(|g| g.group).max()
            && max_g <= MAX_CONFIGURABLE_GROUPS as u32
        {
            self.budgets.max_groups = self.budgets.max_groups.max(max_g);
        }
        if self.budgets.max_streams >= 1
            && let Some(max_s) = self.streams.iter().map(|s| s.stream).max()
            && max_s <= MAX_CONFIGURABLE_STREAMS as u32
        {
            self.budgets.max_streams = self.budgets.max_streams.max(max_s);
        }
        if self.budgets.max_logical >= 1 {
            let total_logical: u64 = self.streams.iter().map(|s| s.count as u64).sum();
            if total_logical <= MAX_CONFIGURABLE_LOGICAL as u64 {
                self.budgets.max_logical = self.budgets.max_logical.max(total_logical as u32);
            }
        }
        if self.budgets.max_ambient >= 1
            && let Some(aud) = &self.audience
            && aud.count <= MAX_CONFIGURABLE_AMBIENT as u32
        {
            self.budgets.max_ambient = self.budgets.max_ambient.max(aud.count);
        }
    }

    /// Auto-grow budgets to accommodate all declared config entries and project entities
    /// (`crowds.Member` and `crowds.Obstacle`) up to `SAFE_MAX_COUNT`.
    pub fn auto_grow_for_project(&mut self, project: &Project) {
        self.auto_grow_budgets();
        let mut member_count = 0u64;
        let mut obstacle_count = 0u64;
        let mut max_member_ref = 0u32;
        let mut max_group = 0u32;
        for entity in &project.scene.entities {
            if let Some(raw) = read_entity_component_raw(entity, "Member") {
                member_count += 1;
                if let Ok(comp) = world::parse_json_value::<MemberComponent>(raw) {
                    max_member_ref = max_member_ref
                        .max(comp.id)
                        .max(comp.slot)
                        .max(comp.partner);
                    max_group = max_group.max(comp.group);
                }
            }
            if read_entity_component_raw(entity, "Obstacle").is_some() {
                obstacle_count += 1;
            }
        }
        if self.budgets.max_members >= 1 {
            let need = member_count.max(u64::from(max_member_ref));
            if need <= MAX_CONFIGURABLE_MEMBERS as u64 {
                self.budgets.max_members = self.budgets.max_members.max(need as u32);
            }
        }
        if self.budgets.max_groups >= 1 && max_group <= MAX_CONFIGURABLE_GROUPS as u32 {
            self.budgets.max_groups = self.budgets.max_groups.max(max_group);
        }
        if self.budgets.max_obstacles >= 1 && obstacle_count <= MAX_CONFIGURABLE_OBSTACLES as u64 {
            self.budgets.max_obstacles = self.budgets.max_obstacles.max(obstacle_count as u32);
        }
    }

    /// Parse `CrowdsConfig` from an arbitrary JSON value (`Null` -> defaults).
    pub fn from_value(value: &Value) -> Result<Self> {
        if value.is_null() {
            return Ok(Self::default());
        }
        let mut cfg: Self = world::parse_json_value(value)
            .map_err(|e| format!("invalid crowds config: {e}"))?;
        cfg.auto_grow_budgets();
        cfg.validate()?;
        Ok(cfg)
    }

    /// Read `CrowdsConfig` from `project.game.plugin_configs["crowds"]` if present.
    pub fn from_project(project: &Project) -> Result<Option<Self>> {
        let Some(raw) = project.game.plugin_configs.get("crowds") else {
            return Ok(None);
        };
        if matches!(raw, Value::Bool(false)) {
            return Ok(None);
        }
        Self::from_value(raw).map(Some)
    }

    /// Whether `pe-crowds` should be active for `project`.
    /// Dormant when absent from `pluginConfigs` and no entity carries `crowds.Member` / `crowds.Obstacle`.
    pub fn is_project_active(project: &Project) -> bool {
        if let Some(raw) = project.game.plugin_configs.get("crowds") {
            return !matches!(raw, Value::Bool(false));
        }
        project.scene.entities.iter().any(|e| {
            read_entity_component_raw(e, "Member").is_some()
                || read_entity_component_raw(e, "Obstacle").is_some()
        })
    }

    /// Validate all fields, group/stream uniqueness, and budgets.
    pub fn validate(&self) -> Result<()> {
        self.budgets.validate()?;
        self.avoidance.validate()?;
        self.flow_field.validate()?;
        self.lod.validate()?;

        let mut seen_groups = BTreeSet::new();
        for (i, g) in self.groups.iter().enumerate() {
            g.validate(
                self.budgets.max_groups as usize,
                &format!("crowds.groups[{i}]"),
            )?;
            if !seen_groups.insert(g.group) {
                return Err(format!("duplicate crowds.groups entry for group {}", g.group));
            }
        }

        let mut seen_streams = BTreeSet::new();
        let mut total_logical = 0u64;
        for (i, s) in self.streams.iter().enumerate() {
            s.validate(
                self.budgets.max_streams as usize,
                self.budgets.max_logical as usize,
                &format!("crowds.streams[{i}]"),
            )?;
            if !seen_streams.insert(s.stream) {
                return Err(format!(
                    "duplicate crowds.streams entry for stream {}",
                    s.stream
                ));
            }
            total_logical = total_logical.saturating_add(u64::from(s.count));
        }
        if total_logical > u64::from(self.budgets.max_logical) {
            return Err(format!(
                "crowds.streams total count {total_logical} exceeds budgets.maxLogical ({})",
                self.budgets.max_logical
            ));
        }

        if let Some(aud) = &self.audience {
            aud.validate(self.budgets.max_ambient as usize)?;
        }

        Ok(())
    }

    /// Full project-level validation issues for `SimPlugin::validate_project` and `AuthorPlugin::validate_project`.
    pub fn validate_project_issues(project: &Project) -> Vec<Issue> {
        let mut issues = Vec::new();
        let mut cfg = match Self::from_project(project) {
            Ok(Some(c)) => c,
            Ok(None) => Self::default(),
            Err(msg) => {
                issues.push(Issue {
                    rule: "crowds.config".into(),
                    path: "game.pluginConfigs.crowds".into(),
                    message: msg,
                });
                Self::default()
            }
        };
        cfg.auto_grow_for_project(project);

        let max_members = cfg.budgets.max_members as usize;
        let max_groups = cfg.budgets.max_groups as usize;
        let max_obstacles = cfg.budgets.max_obstacles as usize;

        let mut member_ids = BTreeSet::new();
        let mut slot_claims: BTreeSet<(u32, u32)> = BTreeSet::new();
        let mut partners: Vec<(u32, u32, String)> = Vec::new();
        let mut member_count = 0usize;
        let mut obstacle_count = 0usize;

        for entity in &project.scene.entities {
            if let Some(raw) = read_entity_component_raw(entity, "Member") {
                member_count += 1;
                match world::parse_json_value::<MemberComponent>(raw) {
                    Ok(c) => {
                        if let Err(msg) = c.validate_for_budgets(max_members, max_groups) {
                            issues.push(Issue {
                                rule: "crowds.member".into(),
                                path: format!(
                                    "scene.entities.{}.components.PluginData.crowds.Member",
                                    entity.id
                                ),
                                message: msg,
                            });
                        } else {
                            if !member_ids.insert(c.id) {
                                issues.push(Issue {
                                    rule: "crowds.member.duplicate".into(),
                                    path: format!(
                                        "scene.entities.{}.components.PluginData.crowds.Member.id",
                                        entity.id
                                    ),
                                    message: format!("duplicate crowds.Member id {}", c.id),
                                });
                            }
                            if c.group != 0 && c.slot != 0 && !slot_claims.insert((c.group, c.slot))
                            {
                                issues.push(Issue {
                                    rule: "crowds.member.slot".into(),
                                    path: format!(
                                        "scene.entities.{}.components.PluginData.crowds.Member.slot",
                                        entity.id
                                    ),
                                    message: format!(
                                        "duplicate slot {} in crowd group {}",
                                        c.slot, c.group
                                    ),
                                });
                            }
                            if c.partner != 0 {
                                partners.push((c.id, c.partner, entity.id.clone()));
                            }
                            if c.owner != 2 {
                                match &entity.components.body {
                                    None => issues.push(Issue {
                                        rule: "crowds.member.body".into(),
                                        path: format!(
                                            "scene.entities.{}.components.Body",
                                            entity.id
                                        ),
                                        message: "crowds.Member with owner 0 or 1 requires a dynamic or kinematic sphere/capsule Body".into(),
                                    }),
                                    Some(body) => {
                                        if body.kind == world::BodyKind::Static {
                                            issues.push(Issue {
                                                rule: "crowds.member.body".into(),
                                                path: format!(
                                                    "scene.entities.{}.components.Body.kind",
                                                    entity.id
                                                ),
                                                message: "crowds.Member Body must be dynamic or kinematic".into(),
                                            });
                                        }
                                        if !matches!(
                                            body.shape,
                                            world::Shape::Sphere { .. }
                                                | world::Shape::Capsule { .. }
                                        ) {
                                            issues.push(Issue {
                                                rule: "crowds.member.body".into(),
                                                path: format!(
                                                    "scene.entities.{}.components.Body.shape",
                                                    entity.id
                                                ),
                                                message: "crowds.Member Body shape must be a sphere or upright capsule".into(),
                                            });
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "crowds.member".into(),
                        path: format!(
                            "scene.entities.{}.components.PluginData.crowds.Member",
                            entity.id
                        ),
                        message: format!("invalid crowds.Member: {e}"),
                    }),
                }
            }

            if let Some(raw) = read_entity_component_raw(entity, "Obstacle") {
                obstacle_count += 1;
                match world::parse_json_value::<ObstacleComponent>(raw) {
                    Ok(c) => {
                        if let Err(msg) = c.validate() {
                            issues.push(Issue {
                                rule: "crowds.obstacle".into(),
                                path: format!(
                                    "scene.entities.{}.components.PluginData.crowds.Obstacle",
                                    entity.id
                                ),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "crowds.obstacle".into(),
                        path: format!(
                            "scene.entities.{}.components.PluginData.crowds.Obstacle",
                            entity.id
                        ),
                        message: format!("invalid crowds.Obstacle: {e}"),
                    }),
                }
            }
        }

        // Verify reciprocal partner pairs.
        let partner_map: std::collections::BTreeMap<u32, u32> =
            partners.iter().map(|&(a, b, _)| (a, b)).collect();
        for (id, peer, entity_id) in partners {
            if id == peer || partner_map.get(&peer).copied() != Some(id) {
                issues.push(Issue {
                    rule: "crowds.member.partner".into(),
                    path: format!(
                        "scene.entities.{entity_id}.components.PluginData.crowds.Member.partner"
                    ),
                    message: format!(
                        "crowds.Member {id} partner {peer} must be a distinct reciprocal member"
                    ),
                });
            }
        }

        if member_count > max_members {
            issues.push(Issue {
                rule: "crowds.capacity".into(),
                path: "scene.entities".into(),
                message: format!(
                    "crowds supports at most {max_members} Member entities (found {member_count})"
                ),
            });
        }
        if obstacle_count > max_obstacles {
            issues.push(Issue {
                rule: "crowds.capacity".into(),
                path: "scene.entities".into(),
                message: format!(
                    "crowds supports at most {max_obstacles} Obstacle entities (found {obstacle_count})"
                ),
            });
        }

        issues
    }
}

/// Read a crowds component from `plugin_data["crowds.<Name>"]`.
pub fn read_entity_component_raw<'a>(
    entity: &'a world::Entity,
    short_name: &str,
) -> Option<&'a Value> {
    let key = format!("crowds.{short_name}");
    entity.components.plugin_data.get(&key)
}

// ============================================================================
// Entity Components (PluginComponent derive)
// ============================================================================

/// Physical, project-driven, or passively monitored crowd member attached to an entity.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "crowds.Member",
    summary = "Crowd actor binding with stable numeric ID, group, slot, role, tags, ownership mode, and live steering diagnostics."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct MemberComponent {
    /// Stable 1-based member identity (`1..=maxMembers`).
    #[pe(min = 1, max = 2147483647)]
    pub id: u32,
    /// Crowd group membership (`0` detached, `1..=maxGroups` active group).
    #[pe(min = 0, max = 2147483647)]
    pub group: u32,
    /// Monotonic reuse generation (`>= 1`).
    #[pe(min = 1, max = 4294967295)]
    #[serde(default = "default_one_u32")]
    pub generation: u32,
    /// Optional 1-based formation slot (`0` auto-assigns first free slot).
    #[pe(min = 0, max = 2147483647)]
    pub slot: u32,
    /// Role identifier for role-aware custom slot assignment (`0..=65535`).
    #[pe(min = 0, max = 65535)]
    pub role: u32,
    /// Compatibility bitmask for interaction points.
    #[pe(min = 0, max = 4294967295)]
    pub tags: u32,
    /// Relative yielding weight (`0.05..=20.0`). Lower priority yields more.
    #[pe(min = 0.05, max = 20.0)]
    #[serde(default = "default_one_f32")]
    pub priority: f32,
    /// Movement owner: `0` crowds plugin actuated, `1` project controller, `2` passive observer.
    #[pe(min = 0, max = 2)]
    pub owner: u32,
    /// Optional reciprocal partner member ID excluded from neighbour checks (`0` none).
    #[pe(min = 0, max = 2147483647)]
    pub partner: u32,
    /// Passive observer sampling period in ticks (`1..=16`).
    #[pe(min = 1, max = 16)]
    #[serde(default = "default_one_u32")]
    pub monitor: u32,
    /// Passive actor `[radius, verticalHalfExtent]` in metres around the entity root.
    #[pe(min = 0.01, max = 100.0)]
    #[serde(default = "default_footprint")]
    pub footprint: [f32; 2],
    /// Live mirrored velocity (`xyz`) and status (`w`).
    #[serde(default)]
    pub motion: [f32; 4],
    /// Live mirrored facing direction (`xyz`) and normalized gait phase (`w`).
    #[serde(default = "default_pose")]
    pub pose: [f32; 4],
    /// Live mirrored crowd state code (`0..=19`).
    #[serde(default)]
    pub status: u32,
    /// Live mirrored passive social diagnostics `[nearestId, count, minGapM, conflicts]`.
    #[serde(default)]
    pub social: [f32; 4],
    /// Last published sample tick.
    #[serde(default)]
    pub tick: u32,
}

impl Default for MemberComponent {
    fn default() -> Self {
        Self {
            id: 1,
            group: 0,
            generation: 1,
            slot: 0,
            role: 0,
            tags: 0,
            priority: 1.0,
            owner: 0,
            partner: 0,
            monitor: 1,
            footprint: default_footprint(),
            motion: [0.0; 4],
            pose: default_pose(),
            status: 0,
            social: [0.0; 4],
            tick: 0,
        }
    }
}

impl MemberComponent {
    pub fn validate(&self) -> Result<()> {
        self.validate_for_budgets(MAX_CONFIGURABLE_MEMBERS, MAX_CONFIGURABLE_GROUPS)
    }

    pub fn validate_for_budgets(&self, max_members: usize, max_groups: usize) -> Result<()> {
        if self.id == 0 || self.id as usize > max_members {
            return Err(format!("crowds.Member.id must be within 1..={max_members}"));
        }
        if self.group as usize > max_groups {
            return Err(format!(
                "crowds.Member.group must be within 0..={max_groups}"
            ));
        }
        if self.generation == 0 {
            return Err("crowds.Member.generation must be >= 1".into());
        }
        if self.slot as usize > max_members {
            return Err(format!(
                "crowds.Member.slot must be within 0..={max_members}"
            ));
        }
        if self.role > 65_535 {
            return Err("crowds.Member.role must be <= 65535".into());
        }
        if !valid_range(self.priority, 0.05, 20.0) {
            return Err("crowds.Member.priority must be within [0.05, 20]".into());
        }
        if self.owner > 2 {
            return Err("crowds.Member.owner must be 0, 1, or 2".into());
        }
        if self.partner as usize > max_members {
            return Err(format!(
                "crowds.Member.partner must be within 0..={max_members}"
            ));
        }
        if !(1..=16).contains(&self.monitor) {
            return Err("crowds.Member.monitor must be within 1..=16".into());
        }
        if !valid_vec2(self.footprint, 0.01, 100.0) {
            return Err("crowds.Member.footprint values must be within [0.01, 100] m".into());
        }
        Ok(())
    }
}

/// Predictive steering obstacle marker attached to a solid Box, Sphere, or Capsule Body.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "crowds.Obstacle",
    summary = "Explicit predictive crowd avoidance margin and repulsion weight on an entity Body."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct ObstacleComponent {
    /// Additional radial avoidance clearance in metres (`0..=10`).
    #[pe(min = 0.0, max = 10.0)]
    pub margin: f32,
    /// Avoidance repulsion weight (`0..=5`).
    #[pe(min = 0.0, max = 5.0)]
    #[serde(default = "default_one_f32")]
    pub weight: f32,
}

impl Default for ObstacleComponent {
    fn default() -> Self {
        Self {
            margin: 0.0,
            weight: 1.0,
        }
    }
}

impl ObstacleComponent {
    pub fn validate(&self) -> Result<()> {
        if !valid_range(self.margin, 0.0, 10.0) {
            return Err("crowds.Obstacle.margin must be within [0, 10] m".into());
        }
        if !valid_range(self.weight, 0.0, 5.0) {
            return Err("crowds.Obstacle.weight must be within [0, 5]".into());
        }
        Ok(())
    }
}
