//! Unified schema for `pe-vegetation`: project-level configuration (`VegetationConfig`),
//! species trait profiles, procedural stands, canopy patches, groundcover/grass,
//! wind & trampling response, budgets, and entity components (`vegetation.Plot`,
//! `vegetation.Stand`, `vegetation.Trampler`).
//!
//! All spatial quantities use SI metres (horizontal XZ, Y up), temperatures are in Celsius,
//! rain in mm/day, angles in degrees where suffixed with `Deg`, and fixed ticks run at 60 Hz.

use pe_macros::PluginComponent;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;
use world::{Issue, Project, Result, valid_id};

pub const DEFAULT_MAX_PLOTS: usize = 128;
pub const DEFAULT_MAX_DORMANT: usize = 128;
pub const DEFAULT_MAX_RETIRED: usize = 128;
pub const DEFAULT_MAX_SPECIES: usize = 16;
pub const DEFAULT_MAX_VISITS: usize = 12;
pub const DEFAULT_MAX_STANDS: usize = 32;
pub const DEFAULT_MAX_CANOPIES: usize = 64;
pub const DEFAULT_MAX_BEND_CONTACTS: usize = 16;
pub const DEFAULT_MAX_GPU_INSTANCES: u32 = 4_096;

pub const MAX_PLOTS: usize = world::budgets::SAFE_MAX_COUNT;
pub const MAX_DORMANT: usize = world::budgets::SAFE_MAX_COUNT;
pub const MAX_RETIRED: usize = world::budgets::SAFE_MAX_COUNT;
pub const MAX_SPECIES: usize = world::budgets::SAFE_MAX_COUNT;
pub const MAX_VISITS: usize = world::budgets::SAFE_MAX_COUNT;
pub const MAX_STANDS: usize = world::budgets::SAFE_MAX_COUNT;
pub const MAX_CANOPIES: usize = world::budgets::SAFE_MAX_COUNT;
pub const MAX_BEND_CONTACTS: usize = world::budgets::SAFE_MAX_COUNT;
pub const MAX_GPU_INSTANCES: u32 = world::budgets::SAFE_MAX_U32;

pub const GUILD_BROADLEAF: u32 = 1;
pub const GUILD_NEEDLE: u32 = 2;
pub const GUILD_MEADOW: u32 = 3;
pub const GUILD_REED: u32 = 4;

fn default_true() -> bool {
    true
}
fn default_climate_mean() -> f32 {
    12.0
}
fn default_climate_amplitude() -> f32 {
    14.0
}
fn default_climate_rain() -> f32 {
    2.5
}
fn default_climate_water_table() -> f32 {
    -8.0
}
fn default_one() -> f32 {
    1.0
}
fn default_climate_weather() -> f32 {
    0.35
}
fn default_calendar_day() -> u32 {
    145
}
fn default_calendar_interval() -> u32 {
    30
}
fn default_calendar_days() -> u32 {
    7
}
fn default_wind_baseline() -> [f32; 3] {
    [1.7, 0.0, 0.6]
}
fn default_wind_stiffness() -> f32 {
    0.65
}
fn default_wind_flutter() -> f32 {
    0.25
}
fn default_recover_ticks() -> u32 {
    36
}
fn default_max_sources() -> u32 {
    8
}
fn default_trample_strength() -> f32 {
    0.85
}
fn default_max_distance() -> f32 {
    64.0
}
fn default_blade_height() -> [f32; 2] {
    [0.18, 0.52]
}
fn default_blade_width() -> f32 {
    0.045
}
fn default_max_slope() -> f32 {
    36.0
}
fn default_shore_clearance() -> f32 {
    -0.01
}
fn default_road_clearance() -> f32 {
    0.55
}
fn default_wind_bend() -> f32 {
    0.35
}
fn default_ground_albedo() -> [f32; 3] {
    [0.24, 0.44, 0.14]
}
fn default_tip_albedo() -> [f32; 3] {
    [0.48, 0.68, 0.22]
}
fn default_translucency() -> f32 {
    0.38
}
fn default_max_plots() -> u32 {
    world::budgets::SAFE_MAX_U32
}
fn default_max_dormant() -> u32 {
    world::budgets::SAFE_MAX_U32
}
fn default_max_retired() -> u32 {
    world::budgets::SAFE_MAX_U32
}
fn default_max_gpu_instances() -> u32 {
    world::budgets::SAFE_MAX_U32
}
fn default_max_bend_contacts() -> u32 {
    world::budgets::SAFE_MAX_U32
}
fn default_max_visits() -> u32 {
    DEFAULT_MAX_VISITS as u32
}
fn default_plot_initial() -> f32 {
    0.55
}
fn default_plot_exposure() -> f32 {
    1.0
}
fn default_plot_fertility() -> f32 {
    0.82
}
fn default_canopy_radius() -> f32 {
    4.5
}
fn default_canopy_height() -> f32 {
    8.0
}
fn default_stand_biome() -> String {
    "woodland".to_string()
}
fn default_stand_bounds() -> [f32; 4] {
    [-24.0, -24.0, 24.0, 24.0]
}
fn default_stand_radius() -> f32 {
    16.0
}
fn default_trampler_radius() -> f32 {
    0.55
}
fn default_trampler_height() -> f32 {
    1.2
}
fn default_summer_color() -> [f32; 3] {
    [1.0, 1.0, 1.0]
}
fn default_fall_color() -> [f32; 3] {
    [2.75, 0.39, 0.10]
}
fn default_quarters() -> [f32; 4] {
    [0.38, 0.75, 0.94, 1.0]
}
fn default_leaf_on() -> [f32; 2] {
    [78.0, 119.0]
}
fn default_leaf_off() -> [f32; 2] {
    [253.0, 316.0]
}
fn default_mature_days() -> u32 {
    11_200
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

/// Project-level configuration stored under `game.pluginConfigs["vegetation"]`.
///
/// Unifies plot ecology climate/calendar defaults, preloaded species profiles,
/// procedural stands & canopy patches, groundcover/grass generation, wind response,
/// swept-disk trampling/bend interaction, and simulation/GPU budgets.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct VegetationConfig {
    /// Whether the vegetation plugin starts active (`true` by default).
    #[serde(default = "default_true")]
    pub active: bool,
    /// Optional master seed (`0` derives from the world seed).
    #[serde(default)]
    pub seed: u32,
    /// Climate baseline and weather coupling parameters.
    #[serde(default)]
    pub climate: ClimateConfig,
    /// Seasonal calendar cadence (day of year, tick interval, days per pulse).
    #[serde(default)]
    pub calendar: CalendarConfig,
    /// Wind sway and atmosphere wind coupling settings.
    #[serde(default)]
    pub wind: WindResponseConfig,
    /// Dynamic character/vehicle trampling and bend recovery settings.
    #[serde(default)]
    pub trampling: TramplingConfig,
    /// Procedural instanced groundcover & grass layer settings.
    #[serde(default)]
    pub groundcover: GroundcoverConfig,
    /// Authored procedural vegetation stands / groves.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stands: Vec<StandConfig>,
    /// Authored canopy clusters / shade patches.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub canopies: Vec<CanopyConfig>,
    /// Optional preloaded species trait profiles (1-based slots).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub species: Vec<SpeciesProfileConfig>,
    /// Simulation and GPU rendering budgets (unconstrained by default unless explicitly set).
    #[serde(default)]
    pub budgets: VegetationBudgets,
}

impl Default for VegetationConfig {
    fn default() -> Self {
        Self {
            active: true,
            seed: 0,
            climate: ClimateConfig::default(),
            calendar: CalendarConfig::default(),
            wind: WindResponseConfig::default(),
            trampling: TramplingConfig::default(),
            groundcover: GroundcoverConfig::default(),
            stands: Vec::new(),
            canopies: Vec::new(),
            species: Vec::new(),
            budgets: VegetationBudgets::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct ClimateConfig {
    /// Annual mean temperature in Celsius (`-60..=60`).
    #[serde(default = "default_climate_mean")]
    pub mean: f32,
    /// Seasonal half-amplitude in Celsius (`0..=50`).
    #[serde(default = "default_climate_amplitude")]
    pub amplitude: f32,
    /// Baseline rainfall in mm/day (`0..=100`).
    #[serde(default = "default_climate_rain")]
    pub rain: f32,
    /// Subsurface water table altitude in metres (`-10000..=10000`).
    #[serde(default = "default_climate_water_table")]
    pub water_table: f32,
    /// Incoming solar irradiance multiplier (`0..=2`).
    #[serde(default = "default_one")]
    pub solar: f32,
    /// Live weather coupling factor (`0..=1`).
    #[serde(default = "default_climate_weather")]
    pub weather: f32,
}

impl Default for ClimateConfig {
    fn default() -> Self {
        Self {
            mean: default_climate_mean(),
            amplitude: default_climate_amplitude(),
            rain: default_climate_rain(),
            water_table: default_climate_water_table(),
            solar: default_one(),
            weather: default_climate_weather(),
        }
    }
}

impl ClimateConfig {
    pub fn validate(&self) -> Result<()> {
        if !valid_range(self.mean, -60.0, 60.0) {
            return Err("vegetation.climate.mean must be within [-60, 60] C".into());
        }
        if !valid_range(self.amplitude, 0.0, 50.0) {
            return Err("vegetation.climate.amplitude must be within [0, 50] C".into());
        }
        if !valid_range(self.rain, 0.0, 100.0) {
            return Err("vegetation.climate.rain must be within [0, 100] mm/day".into());
        }
        if !valid_range(self.water_table, -10_000.0, 10_000.0) {
            return Err("vegetation.climate.waterTable must be within [-10000, 10000] m".into());
        }
        if !valid_range(self.solar, 0.0, 2.0) {
            return Err("vegetation.climate.solar must be within [0, 2]".into());
        }
        if !valid_range(self.weather, 0.0, 1.0) {
            return Err("vegetation.climate.weather must be within [0, 1]".into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct CalendarConfig {
    /// Initial day of year (`0..=364`).
    #[serde(default = "default_calendar_day")]
    pub day: u32,
    /// Fixed ticks between growth pulses (`1..=3600`).
    #[serde(default = "default_calendar_interval")]
    pub interval: u32,
    /// Simulated days advanced per growth pulse (`0..=7`; `0` pauses aging).
    #[serde(default = "default_calendar_days")]
    pub days: u32,
}

impl Default for CalendarConfig {
    fn default() -> Self {
        Self {
            day: default_calendar_day(),
            interval: default_calendar_interval(),
            days: default_calendar_days(),
        }
    }
}

impl CalendarConfig {
    pub fn validate(&self) -> Result<()> {
        if self.day > 364 {
            return Err("vegetation.calendar.day must be within [0, 364]".into());
        }
        if !(1..=3600).contains(&self.interval) {
            return Err("vegetation.calendar.interval must be within [1, 3600] ticks".into());
        }
        if self.days > 7 {
            return Err("vegetation.calendar.days must be within [0, 7] days".into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct WindResponseConfig {
    /// Whether wind animation and aerodynamic drying are enabled.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Project fallback wind vector in m/s when no external wind or AtmosphereField is active.
    #[serde(default = "default_wind_baseline")]
    pub baseline: [f32; 3],
    /// Stem stiffness (`0..=1`, higher resists static lean).
    #[serde(default = "default_wind_stiffness")]
    pub stiffness: f32,
    /// High-frequency leaf flutter intensity (`0..=1`).
    #[serde(default = "default_wind_flutter")]
    pub flutter: f32,
    /// Oscillation frequency multiplier (`0.25..=4.0`).
    #[serde(default = "default_one")]
    pub frequency: f32,
    /// Low-pass wind tracking ticks (`0..=3600`).
    #[serde(default)]
    pub response_ticks: u32,
    /// Blend weight `[0, 1]` toward sibling `AtmosphereField` wind when active.
    #[serde(default = "default_one")]
    pub atmosphere_coupling: f32,
}

impl Default for WindResponseConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            baseline: default_wind_baseline(),
            stiffness: default_wind_stiffness(),
            flutter: default_wind_flutter(),
            frequency: default_one(),
            response_ticks: 0,
            atmosphere_coupling: default_one(),
        }
    }
}

impl WindResponseConfig {
    pub fn validate(&self) -> Result<()> {
        if !valid_vec3(self.baseline, -256.0, 256.0) {
            return Err("vegetation.wind.baseline components must be within [-256, 256] m/s".into());
        }
        if !valid_range(self.stiffness, 0.0, 1.0) {
            return Err("vegetation.wind.stiffness must be within [0, 1]".into());
        }
        if !valid_range(self.flutter, 0.0, 1.0) {
            return Err("vegetation.wind.flutter must be within [0, 1]".into());
        }
        if !valid_range(self.frequency, 0.25, 4.0) {
            return Err("vegetation.wind.frequency must be within [0.25, 4]".into());
        }
        if self.response_ticks > 3600 {
            return Err("vegetation.wind.responseTicks must be within [0, 3600]".into());
        }
        if !valid_range(self.atmosphere_coupling, 0.0, 1.0) {
            return Err("vegetation.wind.atmosphereCoupling must be within [0, 1]".into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct TramplingConfig {
    /// Enable swept-disk foliage bending from dynamic bodies and `vegetation.Trampler` actors.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Smoothstep recovery duration in fixed 60 Hz ticks (`1..=600`).
    #[serde(default = "default_recover_ticks")]
    pub recover_ticks: u32,
    /// Maximum simultaneous swept contact sources evaluated per frame (`>= 1`).
    #[serde(default = "default_max_sources")]
    pub max_sources: u32,
    /// Multiplier applied to physics body radii when generating automatic contacts (`0.1..=4`).
    #[serde(default = "default_one")]
    pub body_radius_scale: f32,
    /// Global trampling bend intensity multiplier (`0..=1`).
    #[serde(default = "default_trample_strength")]
    pub strength: f32,
}

impl Default for TramplingConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            recover_ticks: default_recover_ticks(),
            max_sources: default_max_sources(),
            body_radius_scale: default_one(),
            strength: default_trample_strength(),
        }
    }
}

impl TramplingConfig {
    pub fn validate(&self) -> Result<()> {
        if !(1..=600).contains(&self.recover_ticks) {
            return Err("vegetation.trampling.recoverTicks must be within [1, 600]".into());
        }
        if !(1..=MAX_BEND_CONTACTS as u32).contains(&self.max_sources) {
            return Err(format!(
                "vegetation.trampling.maxSources must be within [1, {MAX_BEND_CONTACTS}]"
            ));
        }
        if !valid_range(self.body_radius_scale, 0.1, 4.0) {
            return Err("vegetation.trampling.bodyRadiusScale must be within [0.1, 4]".into());
        }
        if !valid_range(self.strength, 0.0, 1.0) {
            return Err("vegetation.trampling.strength must be within [0, 1]".into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct GroundcoverConfig {
    /// Enable GPU instanced groundcover/grass tufts.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Relative density multiplier (`0..=4`).
    #[serde(default = "default_one")]
    pub density: f32,
    /// Maximum draw/cull distance from camera in metres (`>= 2`).
    #[serde(default = "default_max_distance")]
    pub max_distance_m: f32,
    /// Blade height range `[min, max]` in metres (`0.02..=6`).
    #[serde(default = "default_blade_height")]
    pub blade_height_m: [f32; 2],
    /// Base blade width in metres (`0.005..=1`).
    #[serde(default = "default_blade_width")]
    pub blade_width_m: f32,
    /// Maximum terrain slope in degrees for placement (`0..=89`).
    #[serde(default = "default_max_slope")]
    pub max_slope_deg: f32,
    /// Minimum water-bank margin in metres (`-2..=20`; negative permits shallow shoreline reeds).
    #[serde(default = "default_shore_clearance")]
    pub shore_clearance_m: f32,
    /// Minimum clearance from terrain paths/roads in metres (`0..=32`).
    #[serde(default = "default_road_clearance")]
    pub road_clearance_m: f32,
    /// Wind bend compliance (`0..=2`).
    #[serde(default = "default_wind_bend")]
    pub wind_bend: f32,
    /// Linear base RGB albedo (`0..=2`).
    #[serde(default = "default_ground_albedo")]
    pub albedo: [f32; 3],
    /// Linear tip RGB albedo (`0..=2`).
    #[serde(default = "default_tip_albedo")]
    pub tip_albedo: [f32; 3],
    /// Backlit subsurface translucency factor (`0..=1`).
    #[serde(default = "default_translucency")]
    pub translucency: f32,
}

impl Default for GroundcoverConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            density: default_one(),
            max_distance_m: default_max_distance(),
            blade_height_m: default_blade_height(),
            blade_width_m: default_blade_width(),
            max_slope_deg: default_max_slope(),
            shore_clearance_m: default_shore_clearance(),
            road_clearance_m: default_road_clearance(),
            wind_bend: default_wind_bend(),
            albedo: default_ground_albedo(),
            tip_albedo: default_tip_albedo(),
            translucency: default_translucency(),
        }
    }
}

impl GroundcoverConfig {
    pub fn validate(&self) -> Result<()> {
        if !valid_range(self.density, 0.0, 4.0) {
            return Err("vegetation.groundcover.density must be within [0, 4]".into());
        }
        if !valid_range(self.max_distance_m, 2.0, 100_000.0) {
            return Err("vegetation.groundcover.maxDistanceM must be within [2, 100000] m".into());
        }
        if !valid_vec2(self.blade_height_m, 0.02, 6.0)
            || self.blade_height_m[0] > self.blade_height_m[1]
        {
            return Err("vegetation.groundcover.bladeHeightM must be ordered within [0.02, 6] m".into());
        }
        if !valid_range(self.blade_width_m, 0.005, 1.0) {
            return Err("vegetation.groundcover.bladeWidthM must be within [0.005, 1] m".into());
        }
        if !valid_range(self.max_slope_deg, 0.0, 89.0) {
            return Err("vegetation.groundcover.maxSlopeDeg must be within [0, 89] deg".into());
        }
        if !valid_range(self.shore_clearance_m, -2.0, 20.0) {
            return Err("vegetation.groundcover.shoreClearanceM must be within [-2, 20] m".into());
        }
        if !valid_range(self.road_clearance_m, 0.0, 32.0) {
            return Err("vegetation.groundcover.roadClearanceM must be within [0, 32] m".into());
        }
        if !valid_range(self.wind_bend, 0.0, 2.0) {
            return Err("vegetation.groundcover.windBend must be within [0, 2]".into());
        }
        if !valid_vec3(self.albedo, 0.0, 2.0) || !valid_vec3(self.tip_albedo, 0.0, 2.0) {
            return Err("vegetation.groundcover albedo/tipAlbedo must be within [0, 2]".into());
        }
        if !valid_range(self.translucency, 0.0, 1.0) {
            return Err("vegetation.groundcover.translucency must be within [0, 1]".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct StandConfig {
    pub id: String,
    #[serde(default = "default_stand_biome")]
    pub biome: String,
    /// Horizontal XZ rectangle `[x0, z0, x1, z1]` in metres.
    #[serde(default = "default_stand_bounds")]
    pub bounds: [f32; 4],
    #[serde(default)]
    pub seed: u32,
    #[serde(default = "default_one")]
    pub density: f32,
    #[serde(default = "default_canopy_height")]
    pub canopy_height_m: f32,
    #[serde(default = "default_canopy_radius")]
    pub canopy_radius_m: f32,
    #[serde(default = "default_max_slope")]
    pub max_slope_deg: f32,
    #[serde(default = "default_shore_clearance")]
    pub shore_margin_m: f32,
}

impl Default for StandConfig {
    fn default() -> Self {
        Self {
            id: "stand".to_string(),
            biome: default_stand_biome(),
            bounds: default_stand_bounds(),
            seed: 0,
            density: default_one(),
            canopy_height_m: default_canopy_height(),
            canopy_radius_m: default_canopy_radius(),
            max_slope_deg: default_max_slope(),
            shore_margin_m: default_shore_clearance(),
        }
    }
}

impl StandConfig {
    pub fn validate(&self, prefix: &str) -> Result<()> {
        if !valid_id(&self.id) {
            return Err(format!("{prefix}.id must be a valid identifier"));
        }
        if !valid_id(&self.biome) {
            return Err(format!("{prefix}.biome must be a valid identifier"));
        }
        if !self.bounds.iter().all(|v| valid_range(*v, -10_000.0, 10_000.0))
            || self.bounds[2] <= self.bounds[0]
            || self.bounds[3] <= self.bounds[1]
        {
            return Err(format!(
                "{prefix}.bounds must be increasing [x0, z0, x1, z1] within ±10000 m"
            ));
        }
        if !valid_range(self.density, 0.0, 4.0) {
            return Err(format!("{prefix}.density must be within [0, 4]"));
        }
        if !valid_range(self.canopy_height_m, 0.05, 120.0) {
            return Err(format!("{prefix}.canopyHeightM must be within [0.05, 120] m"));
        }
        if !valid_range(self.canopy_radius_m, 0.05, 30.0) {
            return Err(format!("{prefix}.canopyRadiusM must be within [0.05, 30] m"));
        }
        if !valid_range(self.max_slope_deg, 0.0, 89.0) {
            return Err(format!("{prefix}.maxSlopeDeg must be within [0, 89] deg"));
        }
        if !valid_range(self.shore_margin_m, -4.0, 40.0) {
            return Err(format!("{prefix}.shoreMarginM must be within [-4, 40] m"));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct CanopyConfig {
    pub id: String,
    #[serde(default)]
    pub center: [f32; 3],
    #[serde(default = "default_canopy_radius")]
    pub radius_m: f32,
    #[serde(default = "default_canopy_height")]
    pub height_m: f32,
    /// Guild archetype (`1` broadleaf, `2` conifer, `3` meadow, `4` reed).
    #[serde(default = "default_guild_broadleaf")]
    pub guild: u32,
    #[serde(default = "default_one")]
    pub density: f32,
    #[serde(default = "default_summer_color")]
    pub tint: [f32; 3],
}

fn default_guild_broadleaf() -> u32 {
    GUILD_BROADLEAF
}

impl Default for CanopyConfig {
    fn default() -> Self {
        Self {
            id: "canopy".to_string(),
            center: [0.0; 3],
            radius_m: default_canopy_radius(),
            height_m: default_canopy_height(),
            guild: GUILD_BROADLEAF,
            density: default_one(),
            tint: default_summer_color(),
        }
    }
}

impl CanopyConfig {
    pub fn validate(&self, prefix: &str) -> Result<()> {
        if !valid_id(&self.id) {
            return Err(format!("{prefix}.id must be a valid identifier"));
        }
        if !valid_vec3(self.center, -10_000.0, 10_000.0) {
            return Err(format!("{prefix}.center must be within ±10000 m"));
        }
        if !valid_range(self.radius_m, 0.05, 30.0) {
            return Err(format!("{prefix}.radiusM must be within [0.05, 30] m"));
        }
        if !valid_range(self.height_m, 0.02, 120.0) {
            return Err(format!("{prefix}.heightM must be within [0.02, 120] m"));
        }
        if !(1..=4).contains(&self.guild) {
            return Err(format!("{prefix}.guild must be within [1, 4]"));
        }
        if !valid_range(self.density, 0.0, 4.0) {
            return Err(format!("{prefix}.density must be within [0, 4]"));
        }
        if !valid_vec3(self.tint, 0.0, 4.0) {
            return Err(format!("{prefix}.tint must be within [0, 4]"));
        }
        Ok(())
    }
}

/// Preloaded species profile matching the `methods.species` wire contract.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct SpeciesProfileConfig {
    pub slot: u32,
    pub species: u32,
    pub guild: u32,
    #[serde(default = "default_mature_days")]
    pub mature_days: u32,
    #[serde(default = "default_canopy_height")]
    pub height_m: f32,
    #[serde(default = "default_canopy_radius")]
    pub radius_m: f32,
    #[serde(default)]
    pub winter_cover: f32,
    #[serde(default = "default_leaf_on")]
    pub leaf_on: [f32; 2],
    #[serde(default = "default_leaf_off")]
    pub leaf_off: [f32; 2],
    #[serde(default)]
    pub flower: [f32; 2],
    #[serde(default = "default_quarters")]
    pub size_at_quarters: [f32; 4],
    #[serde(default = "default_summer_color")]
    pub summer_color: [f32; 3],
    #[serde(default = "default_fall_color")]
    pub fall_color: [f32; 3],
}

impl Default for SpeciesProfileConfig {
    fn default() -> Self {
        Self {
            slot: 1,
            species: 101,
            guild: GUILD_BROADLEAF,
            mature_days: default_mature_days(),
            height_m: 18.0,
            radius_m: 9.0,
            winter_cover: 0.0,
            leaf_on: default_leaf_on(),
            leaf_off: default_leaf_off(),
            flower: [0.0, 0.0],
            size_at_quarters: default_quarters(),
            summer_color: default_summer_color(),
            fall_color: default_fall_color(),
        }
    }
}

impl SpeciesProfileConfig {
    pub fn validate(&self, prefix: &str) -> Result<()> {
        if !(1..=MAX_SPECIES as u32).contains(&self.slot) {
            return Err(format!("{prefix}.slot must be within [1, {MAX_SPECIES}]"));
        }
        if self.species < 5 {
            return Err(format!("{prefix}.species must be >= 5"));
        }
        if !(1..=4).contains(&self.guild) {
            return Err(format!("{prefix}.guild must be within [1, 4]"));
        }
        if !(1..=365_000).contains(&self.mature_days) {
            return Err(format!("{prefix}.matureDays must be within [1, 365000]"));
        }
        if !valid_range(self.height_m, 0.02, 120.0) {
            return Err(format!("{prefix}.heightM must be within [0.02, 120] m"));
        }
        if !valid_range(self.radius_m, 0.01, 30.0) {
            return Err(format!("{prefix}.radiusM must be within [0.01, 30] m"));
        }
        if !valid_range(self.winter_cover, 0.0, 1.0) {
            return Err(format!("{prefix}.winterCover must be within [0, 1]"));
        }
        if !valid_vec2(self.leaf_on, 0.0, 364.0)
            || !valid_vec2(self.leaf_off, 0.0, 364.0)
            || !valid_vec2(self.flower, 0.0, 364.0)
            || self.leaf_on[1] <= self.leaf_on[0]
            || self.leaf_off[1] <= self.leaf_off[0]
            || self.leaf_off[0] < self.leaf_on[1]
            || self.flower[1] < self.flower[0]
        {
            return Err(format!(
                "{prefix}: leafOn/leafOff ramps must be nonempty and ordered within [0, 364]"
            ));
        }
        if !self.size_at_quarters.iter().all(|v| valid_range(*v, 0.05, 1.0))
            || self.size_at_quarters.windows(2).any(|w| w[1] < w[0])
        {
            return Err(format!(
                "{prefix}.sizeAtQuarters must be 4 ascending values within [0.05, 1]"
            ));
        }
        if !valid_vec3(self.summer_color, 0.0, 4.0) || !valid_vec3(self.fall_color, 0.0, 4.0) {
            return Err(format!("{prefix}: summerColor/fallColor must be within [0, 4]"));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct VegetationBudgets {
    #[serde(default = "default_max_plots")]
    pub max_plots: u32,
    #[serde(default = "default_max_dormant")]
    pub max_dormant: u32,
    #[serde(default = "default_max_retired")]
    pub max_retired: u32,
    #[serde(default = "default_max_gpu_instances")]
    pub max_gpu_instances: u32,
    #[serde(default = "default_max_bend_contacts")]
    pub max_bend_contacts: u32,
    #[serde(default = "default_max_visits")]
    pub max_visits: u32,
}

impl Default for VegetationBudgets {
    fn default() -> Self {
        Self {
            max_plots: default_max_plots(),
            max_dormant: default_max_dormant(),
            max_retired: default_max_retired(),
            max_gpu_instances: default_max_gpu_instances(),
            max_bend_contacts: default_max_bend_contacts(),
            max_visits: default_max_visits(),
        }
    }
}

impl VegetationBudgets {
    pub fn validate(&self) -> Result<()> {
        if !(1..=MAX_PLOTS as u32).contains(&self.max_plots) {
            return Err(format!("vegetation.budgets.maxPlots must be within [1, {MAX_PLOTS}]"));
        }
        if !(1..=MAX_DORMANT as u32).contains(&self.max_dormant) {
            return Err(format!(
                "vegetation.budgets.maxDormant must be within [1, {MAX_DORMANT}]"
            ));
        }
        if !(1..=MAX_RETIRED as u32).contains(&self.max_retired) {
            return Err(format!(
                "vegetation.budgets.maxRetired must be within [1, {MAX_RETIRED}]"
            ));
        }
        if self.max_gpu_instances > MAX_GPU_INSTANCES {
            return Err(format!(
                "vegetation.budgets.maxGpuInstances must be within [0, {MAX_GPU_INSTANCES}]"
            ));
        }
        if !(1..=MAX_BEND_CONTACTS as u32).contains(&self.max_bend_contacts) {
            return Err(format!(
                "vegetation.budgets.maxBendContacts must be within [1, {MAX_BEND_CONTACTS}]"
            ));
        }
        if !(1..=MAX_VISITS as u32).contains(&self.max_visits) {
            return Err(format!(
                "vegetation.budgets.maxVisits must be within [1, {MAX_VISITS}]"
            ));
        }
        Ok(())
    }
}

impl VegetationConfig {
    /// Parse `game.pluginConfigs["vegetation"]`, tolerating `null`/`true` (defaults) or JSON object.
    pub fn from_value(value: &Value) -> Result<Self> {
        match value {
            Value::Null | Value::Bool(true) => Ok(Self::default()),
            Value::Bool(false) => Err("vegetation plugin is explicitly disabled".into()),
            other => world::parse_json_value::<Self>(other)
                .map_err(|e| format!("invalid vegetation plugin config: {e}")),
        }
    }

    pub fn from_project(project: &Project) -> Result<Option<Self>> {
        let Some(raw) = project.game.plugin_configs.get("vegetation") else {
            return Ok(None);
        };
        if matches!(raw, Value::Bool(false)) {
            return Ok(None);
        }
        Self::from_value(raw).map(Some)
    }

    /// True when the vegetation plugin is active on `project` (via `game.pluginConfigs["vegetation"]`
    /// or attached `vegetation.{Plot,Stand,Trampler}` components, unless explicitly disabled with `false`).
    pub fn is_project_active(project: &Project) -> bool {
        if let Some(raw) = project.game.plugin_configs.get("vegetation") {
            return !matches!(raw, Value::Bool(false));
        }
        project.scene.entities.iter().any(|e| {
            read_entity_component_raw(e, "Plot").is_some()
                || read_entity_component_raw(e, "Stand").is_some()
                || read_entity_component_raw(e, "Trampler").is_some()
        })
    }

    pub fn validate(&self) -> Result<()> {
        self.climate.validate()?;
        self.calendar.validate()?;
        self.wind.validate()?;
        self.trampling.validate()?;
        self.groundcover.validate()?;
        self.budgets.validate()?;

        if self.stands.len() > MAX_STANDS {
            return Err(format!("vegetation supports at most {MAX_STANDS} stands"));
        }
        let mut stand_ids = BTreeSet::new();
        for (i, s) in self.stands.iter().enumerate() {
            s.validate(&format!("vegetation.stands[{i}]"))?;
            if !stand_ids.insert(s.id.as_str()) {
                return Err(format!("duplicate vegetation stand id {:?}", s.id));
            }
        }

        if self.canopies.len() > MAX_CANOPIES {
            return Err(format!("vegetation supports at most {MAX_CANOPIES} canopies"));
        }
        let mut canopy_ids = BTreeSet::new();
        for (i, c) in self.canopies.iter().enumerate() {
            c.validate(&format!("vegetation.canopies[{i}]"))?;
            if !canopy_ids.insert(c.id.as_str()) {
                return Err(format!("duplicate vegetation canopy id {:?}", c.id));
            }
        }

        if self.species.len() > MAX_SPECIES {
            return Err(format!(
                "vegetation supports at most {MAX_SPECIES} preloaded species profiles"
            ));
        }
        let mut slots = BTreeSet::new();
        let mut species_ids = BTreeSet::new();
        for (i, sp) in self.species.iter().enumerate() {
            sp.validate(&format!("vegetation.species[{i}]"))?;
            if !slots.insert(sp.slot) {
                return Err(format!("duplicate vegetation species slot {}", sp.slot));
            }
            if !species_ids.insert(sp.species) {
                return Err(format!("duplicate vegetation species id {}", sp.species));
            }
        }
        Ok(())
    }

    /// Validate full project-level vegetation configuration, entity components, and caps.
    pub fn validate_project_issues(project: &Project) -> Vec<Issue> {
        let mut issues = Vec::new();
        let mut max_plots = MAX_PLOTS;
        let mut max_bend_contacts = MAX_BEND_CONTACTS;
        let mut stand_count = 0usize;

        if let Some(raw) = project.game.plugin_configs.get("vegetation")
            && !matches!(raw, Value::Bool(false))
        {
            match Self::from_value(raw) {
                Ok(cfg) => {
                    if let Err(msg) = cfg.validate() {
                        issues.push(Issue {
                            rule: "vegetation.config".into(),
                            path: "game.pluginConfigs.vegetation".into(),
                            message: msg,
                        });
                    }
                    max_plots = cfg.budgets.max_plots as usize;
                    max_bend_contacts = cfg.budgets.max_bend_contacts as usize;
                    stand_count += cfg.stands.len();
                }
                Err(msg) => {
                    issues.push(Issue {
                        rule: "vegetation.config".into(),
                        path: "game.pluginConfigs.vegetation".into(),
                        message: msg,
                    });
                }
            }
        }

        let mut plot_count = 0usize;
        let mut trampler_count = 0usize;
        let mut stable_ids = BTreeSet::new();

        for entity in &project.scene.entities {
            if let Some(raw) = read_entity_component_raw(entity, "Plot") {
                plot_count += 1;
                match world::parse_json_value::<PlotComponent>(raw) {
                    Ok(c) => {
                        if let Err(msg) = c.validate() {
                            issues.push(Issue {
                                rule: "vegetation.plot".into(),
                                path: format!("scene.entities.{}.Plot", entity.id),
                                message: msg,
                            });
                        }
                        if c.stable != 0 && !stable_ids.insert(c.stable) {
                            issues.push(Issue {
                                rule: "vegetation.duplicate_stable".into(),
                                path: format!("scene.entities.{}.Plot.stable", entity.id),
                                message: format!("duplicate vegetation Plot stable ID {}", c.stable),
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "vegetation.plot".into(),
                        path: format!("scene.entities.{}.Plot", entity.id),
                        message: format!("invalid vegetation.Plot: {e}"),
                    }),
                }
            }

            if let Some(raw) = read_entity_component_raw(entity, "Stand") {
                stand_count += 1;
                match world::parse_json_value::<StandComponent>(raw) {
                    Ok(c) => {
                        if let Err(msg) = c.validate() {
                            issues.push(Issue {
                                rule: "vegetation.stand".into(),
                                path: format!("scene.entities.{}.Stand", entity.id),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "vegetation.stand".into(),
                        path: format!("scene.entities.{}.Stand", entity.id),
                        message: format!("invalid vegetation.Stand: {e}"),
                    }),
                }
            }

            if let Some(raw) = read_entity_component_raw(entity, "Trampler") {
                trampler_count += 1;
                match world::parse_json_value::<TramplerComponent>(raw) {
                    Ok(c) => {
                        if let Err(msg) = c.validate() {
                            issues.push(Issue {
                                rule: "vegetation.trampler".into(),
                                path: format!("scene.entities.{}.Trampler", entity.id),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "vegetation.trampler".into(),
                        path: format!("scene.entities.{}.Trampler", entity.id),
                        message: format!("invalid vegetation.Trampler: {e}"),
                    }),
                }
            }
        }

        if plot_count > max_plots {
            issues.push(Issue {
                rule: "vegetation.capacity".into(),
                path: "scene.entities".into(),
                message: format!(
                    "vegetation supports at most {max_plots} active Plot entities (found {plot_count})"
                ),
            });
        }
        if stand_count > MAX_STANDS {
            issues.push(Issue {
                rule: "vegetation.capacity".into(),
                path: "scene.entities".into(),
                message: format!(
                    "vegetation supports at most {MAX_STANDS} Stand entries (found {stand_count})"
                ),
            });
        }
        if trampler_count > max_bend_contacts {
            issues.push(Issue {
                rule: "vegetation.capacity".into(),
                path: "scene.entities".into(),
                message: format!(
                    "vegetation supports at most {max_bend_contacts} Trampler entities (found {trampler_count})"
                ),
            });
        }

        issues
    }
}

/// Read a vegetation component from `plugin_data["vegetation.<Name>"]`.
pub fn read_entity_component_raw<'a>(
    entity: &'a world::Entity,
    short_name: &str,
) -> Option<&'a Value> {
    let key = format!("vegetation.{short_name}");
    entity.components.plugin_data.get(&key)
}

// ============================================================================
// Entity Components (PluginComponent derive — exact schema parity)
// ============================================================================

/// Live vegetation ecology plot attached to an entity (`vegetation.Plot`).
/// Preserves 100% field parity with legacy `Extensions.vegetation.Plot`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "vegetation.Plot",
    summary = "Live vegetation specimen or colony plot participating in canopy competition, soil moisture, seasonal phenology, and regrowth."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct PlotComponent {
    /// Ecological dispersal guild (`0` auto by biome, `1` broadleaf, `2` conifer, `3` meadow, `4` reed).
    #[pe(min = 0, max = 4)]
    pub guild: u32,
    /// Initial normalized maturity at establishment (`0..=1`).
    #[pe(min = 0.0, max = 1.0)]
    #[serde(default = "default_plot_initial")]
    pub initial: f32,
    /// Local sky exposure multiplier (`0..=1`).
    #[pe(min = 0.0, max = 1.0)]
    #[serde(default = "default_plot_exposure")]
    pub exposure: f32,
    /// Baseline soil humus/fertility (`0..=1`).
    #[pe(min = 0.0, max = 1.0)]
    #[serde(default = "default_plot_fertility")]
    pub fertility: f32,
    /// Supplemental irrigation in mm/day (`0..=40`).
    #[pe(min = 0.0, max = 40.0)]
    pub irrigation: f32,
    /// Active public species ID (output / runtime state).
    pub species: u32,
    /// Nonzero project-stable specimen identity persisted across cell transitions.
    pub stable: u32,
    /// Species profile slot (`0` default guild archetype, `>= 1` registered profile).
    #[pe(min = 0)]
    pub profile: u32,
    /// True when this plot represents a multi-stem patch/colony rather than a single specimen.
    pub patch: bool,
    /// Current specimen age in simulated days.
    pub age_days: u32,
    /// Current normalized flowering intensity (`0..=1`).
    #[pe(min = 0.0, max = 1.0)]
    pub flowering: f32,
    /// Whether this stable specimen has been permanently retired/harvested.
    pub removed: bool,
    /// Current classified habitat biome (`0` barren, `1..=4` guild habitat).
    #[pe(min = 0, max = 4)]
    pub biome: u32,
    /// Normalized specimen stature (`0..=1`).
    #[pe(min = 0.0, max = 1.0)]
    pub size: f32,
    /// Normalized foliage cover (`0..=1`).
    #[pe(min = 0.0, max = 1.0)]
    pub leaves: f32,
    /// Linear RGB seasonal foliage pigment multiplier.
    pub tint: [f32; 3],
    /// Normalized root-zone soil moisture (`0..=1`).
    #[pe(min = 0.0, max = 1.0)]
    pub water: f32,
    /// Effective light fraction after canopy shading (`0..=1`).
    #[pe(min = 0.0, max = 1.0)]
    pub light: f32,
    /// Normalized plant health (`0..=1`).
    #[pe(min = 0.0, max = 1.0)]
    pub health: f32,
}

impl Default for PlotComponent {
    fn default() -> Self {
        Self {
            guild: 0,
            initial: default_plot_initial(),
            exposure: default_plot_exposure(),
            fertility: default_plot_fertility(),
            irrigation: 0.0,
            species: 0,
            stable: 0,
            profile: 0,
            patch: false,
            age_days: 0,
            flowering: 0.0,
            removed: false,
            biome: 0,
            size: 0.0,
            leaves: 0.0,
            tint: [0.0; 3],
            water: 0.0,
            light: 0.0,
            health: 0.0,
        }
    }
}

impl PlotComponent {
    pub fn validate(&self) -> Result<()> {
        if self.guild > 4 {
            return Err("vegetation.Plot.guild must be within [0, 4]".into());
        }
        if self.profile > MAX_SPECIES as u32 {
            return Err(format!("vegetation.Plot.profile must be within [0, {MAX_SPECIES}]"));
        }
        if self.biome > 4 {
            return Err("vegetation.Plot.biome must be within [0, 4]".into());
        }
        if !valid_range(self.initial, 0.0, 1.0)
            || !valid_range(self.exposure, 0.0, 1.0)
            || !valid_range(self.fertility, 0.0, 1.0)
            || !valid_range(self.irrigation, 0.0, 40.0)
            || !valid_range(self.flowering, 0.0, 1.0)
            || !valid_range(self.size, 0.0, 1.0)
            || !valid_range(self.leaves, 0.0, 1.0)
            || !valid_range(self.water, 0.0, 1.0)
            || !valid_range(self.light, 0.0, 1.0)
            || !valid_range(self.health, 0.0, 1.0)
            || !valid_vec3(self.tint, 0.0, 8.0)
        {
            return Err("vegetation.Plot field out of valid bounds".into());
        }
        Ok(())
    }
}

/// Procedural groundcover/canopy stand attached to an entity (`vegetation.Stand`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "vegetation.Stand",
    summary = "Procedural foliage stand volume spawning GPU groundcover tufts and canopy clusters around an entity."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct StandComponent {
    #[serde(default = "default_stand_biome")]
    pub biome: String,
    #[pe(min = 0.5, max = 512.0)]
    #[serde(default = "default_stand_radius")]
    pub radius_m: f32,
    #[pe(min = 0.0, max = 4.0)]
    #[serde(default = "default_one")]
    pub density: f32,
    #[pe(min = 0.05, max = 120.0)]
    #[serde(default = "default_canopy_height")]
    pub canopy_height_m: f32,
    #[pe(min = 0.02, max = 6.0)]
    #[serde(default = "default_blade_height")]
    pub blade_height_m: [f32; 2],
    #[pe(min = 0.0, max = 89.0)]
    #[serde(default = "default_max_slope")]
    pub max_slope_deg: f32,
    pub seed: u32,
    #[pe(min = 0.0, max = 4.0)]
    #[serde(default = "default_summer_color")]
    pub tint: [f32; 3],
    #[pe(min = 0.0, max = 4.0)]
    #[serde(default = "default_one")]
    pub wind_scale: f32,
}

impl Default for StandComponent {
    fn default() -> Self {
        Self {
            biome: default_stand_biome(),
            radius_m: default_stand_radius(),
            density: default_one(),
            canopy_height_m: default_canopy_height(),
            blade_height_m: default_blade_height(),
            max_slope_deg: default_max_slope(),
            seed: 0,
            tint: default_summer_color(),
            wind_scale: default_one(),
        }
    }
}

impl StandComponent {
    pub fn validate(&self) -> Result<()> {
        if !valid_id(&self.biome) {
            return Err("vegetation.Stand.biome must be a valid identifier".into());
        }
        if !valid_range(self.radius_m, 0.5, 512.0)
            || !valid_range(self.density, 0.0, 4.0)
            || !valid_range(self.canopy_height_m, 0.05, 120.0)
            || !valid_vec2(self.blade_height_m, 0.02, 6.0)
            || self.blade_height_m[0] > self.blade_height_m[1]
            || !valid_range(self.max_slope_deg, 0.0, 89.0)
            || !valid_vec3(self.tint, 0.0, 4.0)
            || !valid_range(self.wind_scale, 0.0, 4.0)
        {
            return Err("vegetation.Stand field out of valid bounds".into());
        }
        Ok(())
    }
}

/// Dynamic foliage trampling / bend emitter attached to a character, wheel, or actor (`vegetation.Trampler`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "vegetation.Trampler",
    summary = "Swept-disk foliage trampling emitter that bends grass and understory along the entity's motion path."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct TramplerComponent {
    #[pe(min = 0.05, max = 32.0)]
    #[serde(default = "default_trampler_radius")]
    pub radius: f32,
    #[pe(min = 0.0, max = 1.0)]
    #[serde(default = "default_trample_strength")]
    pub strength: f32,
    #[pe(min = 0.05, max = 20.0)]
    #[serde(default = "default_trampler_height")]
    pub height_m: f32,
    #[pe(min = -100.0, max = 100.0)]
    pub offset: [f32; 3],
    /// Optional fallback XZ heading `[x, z]` for stationary landings.
    #[pe(min = -1.0, max = 1.0)]
    pub heading: [f32; 2],
}

impl Default for TramplerComponent {
    fn default() -> Self {
        Self {
            radius: default_trampler_radius(),
            strength: default_trample_strength(),
            height_m: default_trampler_height(),
            offset: [0.0; 3],
            heading: [0.0, 1.0],
        }
    }
}

impl TramplerComponent {
    pub fn validate(&self) -> Result<()> {
        if !valid_range(self.radius, 0.05, 32.0)
            || !valid_range(self.strength, 0.0, 1.0)
            || !valid_range(self.height_m, 0.05, 20.0)
            || !valid_vec3(self.offset, -100.0, 100.0)
            || !valid_vec2(self.heading, -1.0, 1.0)
        {
            return Err("vegetation.Trampler field out of valid bounds".into());
        }
        Ok(())
    }
}
