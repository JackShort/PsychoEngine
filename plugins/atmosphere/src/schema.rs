//! Unified schema for `pe-atmosphere`: local weather regions, wind/gust/swirl flow,
//! precipitation profiles, volumetric cloud banks, surface coating & shelter receivers,
//! timed lightning strikes, global climate optics/clouds overrides, and entity components
//! (`atmosphere.WeatherRegion`, `atmosphere.CloudVolume`, `atmosphere.SurfaceReceiver`,
//! `atmosphere.LightningAnchor`).
//!
//! All spatial quantities are SI metres (world Y up), velocities m/s, and fixed simulation
//! ticks run at 60 Hz.

use pe_macros::PluginComponent;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;
use world::{Issue, Project, Result};

pub const CAP: usize = world::budgets::SAFE_MAX_COUNT;
pub const U24: u32 = 16_777_215;
pub const MAX_GRID_AXIS: u32 = 512;
pub const MAX_GRID_CELLS: u32 = 16_777_216;
/// Minimum/initial GPU `storm` storage buffer row count (`256 × vec4f` = 4 KiB).
/// Grows dynamically whenever a scene has > 8 regions, clouds, surfaces, or strikes.
pub const STORM_ROWS: usize = 256;
pub const STORM_GPU_BYTES: u64 = (STORM_ROWS as u64) * 16;
pub const TRAVEL_STRIDE: usize = 16;
pub const TRAVEL_LIFE: u32 = 45;
/// Minimum/initial GPU `stormTravel` row count (`(8 + 1) × 16 = 144`).
/// Grows dynamically whenever a scene has > 8 local regions.
pub const TRAVEL_ROWS: usize = 9 * TRAVEL_STRIDE;
pub const TRAVEL_GPU_BYTES: u64 = (TRAVEL_ROWS as u64) * 16;
pub const UNSUPPORTED_FIELD_V1_BITS: u32 = 31;

/// Packet group indices matching the GPU `storm` buffer layout.
pub const REGION: usize = 0;
pub const CLOUD: usize = 1;
pub const SURFACE: usize = 2;
pub const EVENT: usize = 3;
pub const BEGIN: [usize; 4] = [12, 132, 180, 212];
pub const STRIDE: [usize; 4] = [13, 6, 4, 5];

/// Bitmask for `AtmosphereConfig::effects` (`0..=63`).
pub mod effect_bits {
    pub const CLOUDS: u32 = 1 << 0;
    pub const PRECIPITATION: u32 = 1 << 1;
    pub const SURFACES: u32 = 1 << 2;
    pub const LIGHTNING: u32 = 1 << 3;
    pub const FLOW_TRACERS: u32 = 1 << 4;
    pub const IMPACTS: u32 = 1 << 5;
    pub const ALL: u32 = 63;
}

/// Bitmask for climate field v1 lanes (`1..=255`).
pub mod lane_bits {
    pub const DENSITY: u32 = 1 << 0;
    pub const EXTINCTION: u32 = 1 << 1;
    pub const WIND: u32 = 1 << 2;
    pub const CLOUDS: u32 = 1 << 3;
    pub const RAIN: u32 = 1 << 4;
    pub const SNOW: u32 = 1 << 5;
    pub const DIRECT: u32 = 1 << 6;
    pub const AMBIENT: u32 = 1 << 7;
    pub const DEFAULT: u32 = 251;
    pub const ALL: u32 = 255;
}

/// Bitmask bits for `setRegion` fields (`0..=524287`).
pub mod region_bits {
    pub const DENSITY: u32 = 1 << 0;
    pub const EXTINCTION: u32 = 1 << 1;
    pub const WIND: u32 = 1 << 2;
    pub const COVERAGE: u32 = 1 << 3;
    pub const RAIN: u32 = 1 << 4;
    pub const SNOW: u32 = 1 << 5;
    pub const DIRECT: u32 = 1 << 6;
    pub const AMBIENT: u32 = 1 << 7;
    pub const HAIL: u32 = 1 << 8;
    pub const GUST: u32 = 1 << 9;
    pub const TURBULENCE: u32 = 1 << 10;
    pub const SCALE: u32 = 1 << 11;
    pub const PERIOD: u32 = 1 << 12;
    pub const CENTER: u32 = 1 << 13;
    pub const RADII: u32 = 1 << 14;
    pub const SHAPE: u32 = 1 << 15;
    pub const ROTATION: u32 = 1 << 16;
    pub const PRIORITY: u32 = 1 << 17;
    pub const FADE: u32 = 1 << 18;
    pub const GLOBAL_MAX: u32 = 8191;
    pub const LOCAL_MAX: u32 = 524_287;
}

fn default_true() -> bool {
    true
}
fn default_seed() -> u32 {
    73
}
fn default_center() -> [f32; 3] {
    [0.0, 40.0, 0.0]
}
fn default_span() -> [f32; 3] {
    [800.0, 240.0, 600.0]
}
fn default_resolution() -> [u32; 3] {
    [7, 5, 7]
}
fn default_lanes() -> u32 {
    lane_bits::DEFAULT
}
fn default_effects() -> u32 {
    effect_bits::ALL
}
fn default_one() -> f32 {
    1.0
}
fn default_layers() -> u32 {
    1
}
fn default_quat() -> [f32; 4] {
    [0.0, 0.0, 0.0, 1.0]
}
fn default_radii() -> [f32; 3] {
    [50.0, 50.0, 50.0]
}
fn default_flow_axis() -> [f32; 3] {
    [0.0, 1.0, 0.0]
}
fn default_flow_radius() -> f32 {
    50.0
}
fn default_precip_size() -> [f32; 3] {
    [0.025, 0.05, 0.04]
}
fn default_precip_speed() -> [f32; 3] {
    [8.0, 2.0, 12.0]
}
fn default_precip_response() -> [f32; 3] {
    [0.8, 1.0, 0.35]
}
fn default_cloud_extent() -> [f32; 3] {
    [100.0, 40.0, 100.0]
}
fn default_cloud_shape() -> u32 {
    3
}
fn default_cloud_seed() -> u32 {
    9
}
fn default_cloud_coverage() -> f32 {
    0.85
}
fn default_cloud_erosion() -> f32 {
    0.25
}
fn default_cloud_softness() -> f32 {
    0.2
}
fn default_cloud_deformation() -> f32 {
    0.1
}
fn default_cloud_shadow() -> f32 {
    0.55
}
fn default_strike_height() -> f32 {
    80.0
}
fn default_strike_attack() -> u32 {
    1
}
fn default_strike_decay() -> u32 {
    15
}
fn default_strike_speed() -> f32 {
    343.0
}
fn default_strike_light_radius() -> f32 {
    32.0
}

/// Project-level configuration stored under `game.pluginConfigs["atmosphere"]`.
///
/// Unifies deterministic local weather regions, storm clouds, wind/gust/swirl flow,
/// precipitation profiles, surface coating & shelter receivers, timed lightning strikes,
/// and optional global sky optics/volumetric cloud defaults.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct AtmosphereConfig {
    /// Whether the atmosphere simulation starts enabled (`true` by default).
    #[serde(default = "default_true")]
    pub active: bool,
    /// Optional built-in weather preset name (`"harbour"` or `"mountain"`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    /// Deterministic master seed (`0..=16777215`).
    #[serde(default = "default_seed")]
    pub seed: u32,
    /// World-space center of the projected climate field grid (metres).
    #[serde(default = "default_center")]
    pub center: [f32; 3],
    /// World-space span of the projected climate field grid (metres).
    #[serde(default = "default_span")]
    pub span: [f32; 3],
    /// Grid resolution per axis (`1..=8`, product `<= 256`).
    #[serde(default = "default_resolution")]
    pub resolution: [u32; 3],
    /// Inward edge fade distance for the projected grid (metres).
    #[serde(default)]
    pub fade: f32,
    /// Enabled climate field v1 lane bitmask (`1..=255`).
    #[serde(default = "default_lanes")]
    pub lanes: u32,
    /// Unit axis onto which 3D wind is projected when lane bit 4 (`WIND`) is enabled.
    #[serde(default)]
    pub wind_axis: [f32; 3],
    /// Presentation effect bitmask (`0..=63`: clouds, precip, surfaces, lightning, tracers, impacts).
    #[serde(default = "default_effects")]
    pub effects: u32,
    /// Global flash wash & lightning emission multiplier (`0..=1`).
    #[serde(default = "default_one")]
    pub flash_gain: f32,
    /// Active volumetric cloud layer count (`1..=2`).
    #[serde(default = "default_layers")]
    pub layers: u32,
    /// Optional global atmospheric optics parameters (unified with core `world::climate`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub optics: Option<world::climate::light::Optics>,
    /// Optional global planetary cloud shell parameters (unified with core `world::climate`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sky_clouds: Option<world::climate::Clouds>,
    /// Optional global weather region overrides (slot 0).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub global: Option<GlobalRegionConfig>,
    /// Local weather regions (up to 8).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub regions: Vec<RegionConfig>,
    /// Volumetric storm cloud banks (up to 8).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clouds: Vec<CloudConfig>,
    /// Surface coating and shelter receivers (up to 8).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub surfaces: Vec<SurfaceConfig>,
    /// Scheduled lightning strike events (up to 8).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub strikes: Vec<StrikeConfig>,
}

impl Default for AtmosphereConfig {
    fn default() -> Self {
        Self {
            active: true,
            preset: None,
            seed: default_seed(),
            center: default_center(),
            span: default_span(),
            resolution: default_resolution(),
            fade: 0.0,
            lanes: default_lanes(),
            wind_axis: [0.0; 3],
            effects: default_effects(),
            flash_gain: 1.0,
            layers: default_layers(),
            optics: None,
            sky_clouds: None,
            global: None,
            regions: Vec::new(),
            clouds: Vec::new(),
            surfaces: Vec::new(),
            strikes: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct GlobalRegionConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub density: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extinction: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wind: Option<[f32; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coverage: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rain: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snow: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direct: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ambient: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hail: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gust: Option<[f32; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turbulence: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scale: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub period: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub precip: Option<PrecipConfig>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct FlowConfig {
    #[serde(default = "default_flow_axis")]
    pub axis: [f32; 3],
    #[serde(default = "default_flow_radius")]
    pub radius: f32,
    #[serde(default)]
    pub radial: f32,
    #[serde(default)]
    pub swirl: f32,
    #[serde(default = "default_one")]
    pub falloff: f32,
}

impl Default for FlowConfig {
    fn default() -> Self {
        Self {
            axis: default_flow_axis(),
            radius: default_flow_radius(),
            radial: 0.0,
            swirl: 0.0,
            falloff: 1.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct PrecipConfig {
    #[serde(default = "default_precip_size")]
    pub size: [f32; 3],
    #[serde(default = "default_precip_speed")]
    pub speed: [f32; 3],
    #[serde(default = "default_precip_response")]
    pub response: [f32; 3],
    #[serde(default = "default_one")]
    pub impact: f32,
    #[serde(default = "default_one")]
    pub splash: f32,
}

impl Default for PrecipConfig {
    fn default() -> Self {
        Self {
            size: default_precip_size(),
            speed: default_precip_speed(),
            response: default_precip_response(),
            impact: 1.0,
            splash: 1.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct RegionConfig {
    pub id: u32,
    #[serde(default)]
    pub center: [f32; 3],
    #[serde(default = "default_radii")]
    pub radii: [f32; 3],
    #[serde(default = "default_quat")]
    pub rotation: [f32; 4],
    /// 1 = box, 2 = sphere, 3 = ellipsoid.
    #[serde(default = "default_layers")]
    pub shape: u32,
    #[serde(default)]
    pub priority: i32,
    #[serde(default)]
    pub fade: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub density: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extinction: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wind: Option<[f32; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coverage: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rain: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snow: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direct: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ambient: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hail: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gust: Option<[f32; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turbulence: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scale: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub period: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flow: Option<FlowConfig>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub precip: Option<PrecipConfig>,
    /// Optional entity ID to attach this region to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attach: Option<String>,
    #[serde(default)]
    pub attach_offset: [f32; 3],
    #[serde(default = "default_true")]
    pub attach_orient: bool,
}

impl Default for RegionConfig {
    fn default() -> Self {
        Self {
            id: 1,
            center: [0.0; 3],
            radii: default_radii(),
            rotation: default_quat(),
            shape: 1,
            priority: 0,
            fade: 0.0,
            density: None,
            extinction: None,
            wind: None,
            coverage: None,
            rain: None,
            snow: None,
            direct: None,
            ambient: None,
            hail: None,
            gust: None,
            turbulence: None,
            scale: None,
            period: None,
            flow: None,
            precip: None,
            attach: None,
            attach_offset: [0.0; 3],
            attach_orient: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct CloudConfig {
    pub id: u32,
    #[serde(default)]
    pub center: [f32; 3],
    #[serde(default = "default_cloud_extent")]
    pub extent: [f32; 3],
    /// 1 = stratus box, 2 = smooth oval, 3 = cumulus, 4 = anvil tower.
    #[serde(default = "default_cloud_shape")]
    pub shape: u32,
    #[serde(default = "default_cloud_seed")]
    pub seed: u32,
    #[serde(default = "default_cloud_coverage")]
    pub coverage: f32,
    #[serde(default = "default_one")]
    pub density: f32,
    #[serde(default)]
    pub anvil: f32,
    #[serde(default = "default_cloud_erosion")]
    pub erosion: f32,
    #[serde(default = "default_cloud_softness")]
    pub softness: f32,
    #[serde(default = "default_cloud_deformation")]
    pub deformation: f32,
    #[serde(default)]
    pub drift: [f32; 3],
    #[serde(default = "default_cloud_shadow")]
    pub shadow: f32,
    #[serde(default)]
    pub procedural: bool,
    #[serde(default = "default_layers")]
    pub layer: u32,
    /// Optional entity ID to attach this cloud bank to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attach: Option<String>,
    #[serde(default)]
    pub attach_offset: [f32; 3],
}

impl Default for CloudConfig {
    fn default() -> Self {
        Self {
            id: 1,
            center: [0.0; 3],
            extent: default_cloud_extent(),
            shape: default_cloud_shape(),
            seed: default_cloud_seed(),
            coverage: default_cloud_coverage(),
            density: 1.0,
            anvil: 0.0,
            erosion: default_cloud_erosion(),
            softness: default_cloud_softness(),
            deformation: default_cloud_deformation(),
            drift: [0.0; 3],
            shadow: default_cloud_shadow(),
            procedural: false,
            layer: 1,
            attach: None,
            attach_offset: [0.0; 3],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct SurfaceConfig {
    pub id: u32,
    #[serde(default)]
    pub center: [f32; 3],
    #[serde(default = "default_radii")]
    pub radii: [f32; 3],
    #[serde(default = "default_quat")]
    pub rotation: [f32; 4],
    #[serde(default)]
    pub wetness: f32,
    #[serde(default)]
    pub standing: f32,
    #[serde(default)]
    pub snow_cover: f32,
    #[serde(default)]
    pub shelter: bool,
    /// Optional entity ID to attach this receiver to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attach: Option<String>,
    #[serde(default)]
    pub attach_offset: [f32; 3],
    #[serde(default = "default_true")]
    pub attach_orient: bool,
}

impl Default for SurfaceConfig {
    fn default() -> Self {
        Self {
            id: 1,
            center: [0.0; 3],
            radii: default_radii(),
            rotation: default_quat(),
            wetness: 0.0,
            standing: 0.0,
            snow_cover: 0.0,
            shelter: false,
            attach: None,
            attach_offset: [0.0; 3],
            attach_orient: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct StrikeConfig {
    pub id: u32,
    #[serde(default)]
    pub start_tick: u32,
    #[serde(default)]
    pub point: [f32; 3],
    #[serde(default = "default_strike_height")]
    pub height: f32,
    #[serde(default = "default_one")]
    pub intensity: f32,
    #[serde(default = "default_strike_attack")]
    pub attack: u32,
    #[serde(default = "default_strike_decay")]
    pub decay: u32,
    #[serde(default = "default_cloud_seed")]
    pub seed: u32,
    #[serde(default)]
    pub listener: [f32; 3],
    #[serde(default = "default_strike_speed")]
    pub speed: f32,
    #[serde(default)]
    pub cue: u32,
    #[serde(default)]
    pub light_lumens: f32,
    #[serde(default = "default_strike_light_radius")]
    pub light_radius: f32,
}

impl Default for StrikeConfig {
    fn default() -> Self {
        Self {
            id: 1,
            start_tick: 0,
            point: [0.0; 3],
            height: default_strike_height(),
            intensity: 1.0,
            attack: default_strike_attack(),
            decay: default_strike_decay(),
            seed: default_cloud_seed(),
            listener: [0.0; 3],
            speed: default_strike_speed(),
            cue: 0,
            light_lumens: 0.0,
            light_radius: default_strike_light_radius(),
        }
    }
}

// ============================================================================
// Validation Helpers
// ============================================================================

pub(crate) fn valid_range(v: f32, lo: f32, hi: f32) -> bool {
    v.is_finite() && (lo..=hi).contains(&v)
}

pub(crate) fn valid_vec3(v: [f32; 3], lo: f32, hi: f32) -> bool {
    v.into_iter().all(|c| valid_range(c, lo, hi))
}

pub(crate) fn valid_unit_quat(q: [f32; 4]) -> bool {
    if !q.into_iter().all(|c| valid_range(c, -1.0, 1.0)) {
        return false;
    }
    let len2: f32 = q.iter().map(|c| c * c).sum();
    (libm::sqrtf(len2) - 1.0).abs() <= 1e-3
}

pub(crate) fn vec3_len(v: [f32; 3]) -> f32 {
    libm::sqrtf(v[0] * v[0] + v[1] * v[1] + v[2] * v[2])
}

impl FlowConfig {
    pub fn validate(&self, prefix: &str) -> Result<()> {
        if !valid_vec3(self.axis, -1.0, 1.0) || vec3_len(self.axis) < 0.00001 {
            return Err(format!("{prefix}.axis must be a nonzero vector with components in [-1, 1]"));
        }
        if !valid_range(self.radius, 0.001, 100_000.0) {
            return Err(format!("{prefix}.radius must be within [0.001, 100000] m"));
        }
        if !valid_range(self.radial, -120.0, 120.0) || !valid_range(self.swirl, -120.0, 120.0) {
            return Err(format!("{prefix}.radial/swirl must be within [-120, 120] m/s"));
        }
        if !valid_range(self.falloff, 0.05, 20.0) {
            return Err(format!("{prefix}.falloff must be within [0.05, 20]"));
        }
        Ok(())
    }
}

impl PrecipConfig {
    pub fn validate(&self, prefix: &str) -> Result<()> {
        if !valid_vec3(self.size, 0.0001, 2.0) {
            return Err(format!("{prefix}.size must be within [0.0001, 2] m"));
        }
        if !valid_vec3(self.speed, 0.01, 200.0) {
            return Err(format!("{prefix}.speed must be within [0.01, 200] m/s"));
        }
        if !valid_vec3(self.response, 0.0, 4.0) {
            return Err(format!("{prefix}.response must be within [0, 4]"));
        }
        if !valid_range(self.impact, 0.0, 1.0) || !valid_range(self.splash, 0.0, 1.0) {
            return Err(format!("{prefix}.impact/splash must be within [0, 1]"));
        }
        Ok(())
    }
}

fn validate_optional_weather_fields(
    prefix: &str,
    density: Option<f32>,
    extinction: Option<f32>,
    wind: Option<[f32; 3]>,
    coverage: Option<f32>,
    rain: Option<f32>,
    snow: Option<f32>,
    direct: Option<f32>,
    ambient: Option<f32>,
    hail: Option<f32>,
    gust: Option<[f32; 3]>,
    turbulence: Option<f32>,
    scale: Option<f32>,
    period: Option<f32>,
) -> Result<()> {
    if let Some(v) = density
        && !valid_range(v, 0.0, 4.0)
    {
        return Err(format!("{prefix}.density must be within [0, 4]"));
    }
    if let Some(v) = extinction
        && !valid_range(v, 0.0, 1.0)
    {
        return Err(format!("{prefix}.extinction must be within [0, 1]"));
    }
    if let Some(v) = wind
        && !valid_vec3(v, -120.0, 120.0)
    {
        return Err(format!("{prefix}.wind must be within [-120, 120] m/s"));
    }
    if let Some(v) = coverage
        && !valid_range(v, 0.0, 1.0)
    {
        return Err(format!("{prefix}.coverage must be within [0, 1]"));
    }
    if let Some(v) = rain
        && !valid_range(v, 0.0, 1.0)
    {
        return Err(format!("{prefix}.rain must be within [0, 1]"));
    }
    if let Some(v) = snow
        && !valid_range(v, 0.0, 1.0)
    {
        return Err(format!("{prefix}.snow must be within [0, 1]"));
    }
    if let Some(v) = direct
        && !valid_range(v, 0.0, 4.0)
    {
        return Err(format!("{prefix}.direct must be within [0, 4]"));
    }
    if let Some(v) = ambient
        && !valid_range(v, 0.0, 4.0)
    {
        return Err(format!("{prefix}.ambient must be within [0, 4]"));
    }
    if let Some(v) = hail
        && !valid_range(v, 0.0, 1.0)
    {
        return Err(format!("{prefix}.hail must be within [0, 1]"));
    }
    if let Some(v) = gust
        && !valid_vec3(v, -120.0, 120.0)
    {
        return Err(format!("{prefix}.gust must be within [-120, 120] m/s"));
    }
    if let Some(v) = turbulence
        && !valid_range(v, 0.0, 120.0)
    {
        return Err(format!("{prefix}.turbulence must be within [0, 120]"));
    }
    if let Some(v) = scale
        && !valid_range(v, 0.1, 100_000.0)
    {
        return Err(format!("{prefix}.scale must be within [0.1, 100000] m"));
    }
    if let Some(v) = period
        && !valid_range(v, 0.05, 3600.0)
    {
        return Err(format!("{prefix}.period must be within [0.05, 3600] s"));
    }
    Ok(())
}

impl GlobalRegionConfig {
    pub fn validate(&self) -> Result<()> {
        validate_optional_weather_fields(
            "atmosphere.global",
            self.density,
            self.extinction,
            self.wind,
            self.coverage,
            self.rain,
            self.snow,
            self.direct,
            self.ambient,
            self.hail,
            self.gust,
            self.turbulence,
            self.scale,
            self.period,
        )?;
        if let Some(p) = &self.precip {
            p.validate("atmosphere.global.precip")?;
        }
        Ok(())
    }
}

impl RegionConfig {
    pub fn validate(&self, prefix: &str) -> Result<()> {
        if self.id == 0 || self.id > U24 {
            return Err(format!("{prefix}.id must be within [1, {U24}]"));
        }
        if !valid_vec3(self.center, -100_000.0, 100_000.0) {
            return Err(format!("{prefix}.center must be within [-100000, 100000] m"));
        }
        if !valid_vec3(self.radii, 0.001, 100_000.0) {
            return Err(format!("{prefix}.radii must be within [0.001, 100000] m"));
        }
        if !valid_unit_quat(self.rotation) {
            return Err(format!("{prefix}.rotation must be a unit XYZW quaternion"));
        }
        if !(1..=3).contains(&self.shape) {
            return Err(format!("{prefix}.shape must be 1 (box), 2 (sphere), or 3 (ellipsoid)"));
        }
        if !(-32768..=32767).contains(&self.priority) {
            return Err(format!("{prefix}.priority must be within [-32768, 32767]"));
        }
        let max_fade = if self.shape == 2 {
            self.radii[0]
        } else {
            self.radii[0].min(self.radii[1]).min(self.radii[2])
        };
        if !valid_range(self.fade, 0.0, max_fade) {
            return Err(format!(
                "{prefix}.fade must be within [0, {max_fade}] (smallest active radius)"
            ));
        }
        validate_optional_weather_fields(
            prefix,
            self.density,
            self.extinction,
            self.wind,
            self.coverage,
            self.rain,
            self.snow,
            self.direct,
            self.ambient,
            self.hail,
            self.gust,
            self.turbulence,
            self.scale,
            self.period,
        )?;
        if let Some(f) = &self.flow {
            f.validate(&format!("{prefix}.flow"))?;
        }
        if let Some(p) = &self.precip {
            p.validate(&format!("{prefix}.precip"))?;
        }
        if !valid_vec3(self.attach_offset, -100_000.0, 100_000.0) {
            return Err(format!("{prefix}.attachOffset must be within [-100000, 100000] m"));
        }
        Ok(())
    }
}

impl CloudConfig {
    pub fn validate(&self, prefix: &str) -> Result<()> {
        if self.id == 0 || self.id > U24 {
            return Err(format!("{prefix}.id must be within [1, {U24}]"));
        }
        if !valid_vec3(self.center, -100_000.0, 100_000.0) {
            return Err(format!("{prefix}.center must be within [-100000, 100000] m"));
        }
        if !valid_vec3(self.extent, 0.001, 100_000.0) {
            return Err(format!("{prefix}.extent must be within [0.001, 100000] m"));
        }
        if !(1..=4).contains(&self.shape) {
            return Err(format!("{prefix}.shape must be within [1, 4]"));
        }
        if self.seed > U24 {
            return Err(format!("{prefix}.seed must be within [0, {U24}]"));
        }
        if !valid_range(self.coverage, 0.0, 1.0)
            || !valid_range(self.density, 0.0, 4.0)
            || !valid_range(self.anvil, 0.0, 1.0)
            || !valid_range(self.erosion, 0.0, 1.0)
            || !valid_range(self.softness, 0.0, 1.0)
            || !valid_range(self.deformation, 0.0, 1.0)
            || !valid_range(self.shadow, 0.0, 1.0)
        {
            return Err(format!("{prefix} scalar cloud parameter out of range"));
        }
        if !valid_vec3(self.drift, -120.0, 120.0) {
            return Err(format!("{prefix}.drift must be within [-120, 120] m/s"));
        }
        if !(1..=2).contains(&self.layer) {
            return Err(format!("{prefix}.layer must be 1 or 2"));
        }
        if !valid_vec3(self.attach_offset, -100_000.0, 100_000.0) {
            return Err(format!("{prefix}.attachOffset must be within [-100000, 100000] m"));
        }
        Ok(())
    }
}

impl SurfaceConfig {
    pub fn validate(&self, prefix: &str) -> Result<()> {
        if self.id == 0 || self.id > U24 {
            return Err(format!("{prefix}.id must be within [1, {U24}]"));
        }
        if !valid_vec3(self.center, -100_000.0, 100_000.0) {
            return Err(format!("{prefix}.center must be within [-100000, 100000] m"));
        }
        if !valid_vec3(self.radii, 0.001, 100_000.0) {
            return Err(format!("{prefix}.radii must be within [0.001, 100000] m"));
        }
        if !valid_unit_quat(self.rotation) {
            return Err(format!("{prefix}.rotation must be a unit XYZW quaternion"));
        }
        if !valid_range(self.wetness, 0.0, 1.0)
            || !valid_range(self.standing, 0.0, 1.0)
            || !valid_range(self.snow_cover, 0.0, 1.0)
        {
            return Err(format!("{prefix}.wetness/standing/snowCover must be within [0, 1]"));
        }
        if !valid_vec3(self.attach_offset, -100_000.0, 100_000.0) {
            return Err(format!("{prefix}.attachOffset must be within [-100000, 100000] m"));
        }
        Ok(())
    }
}

impl StrikeConfig {
    pub fn validate(&self, prefix: &str) -> Result<()> {
        if self.id == 0 || self.id > U24 {
            return Err(format!("{prefix}.id must be within [1, {U24}]"));
        }
        if self.start_tick > U24 || self.seed > U24 || self.cue > U24 {
            return Err(format!("{prefix}.startTick/seed/cue must be within [0, {U24}]"));
        }
        if !valid_vec3(self.point, -100_000.0, 100_000.0)
            || !valid_vec3(self.listener, -100_000.0, 100_000.0)
        {
            return Err(format!("{prefix}.point/listener must be within [-100000, 100000] m"));
        }
        if !valid_range(self.height, 0.01, 100_000.0) {
            return Err(format!("{prefix}.height must be within [0.01, 100000] m"));
        }
        if !valid_range(self.intensity, 0.0, 1.0) {
            return Err(format!("{prefix}.intensity must be within [0, 1]"));
        }
        if self.attack > 3600 || !(1..=3600).contains(&self.decay) {
            return Err(format!("{prefix}.attack must be 0..=3600 and decay 1..=3600"));
        }
        if !valid_range(self.speed, 1.0, 10_000.0) {
            return Err(format!("{prefix}.speed must be within [1, 10000] m/s"));
        }
        if !valid_range(self.light_lumens, 0.0, 200_000.0)
            || !valid_range(self.light_radius, 0.1, 100.0)
        {
            return Err(format!(
                "{prefix}.lightLumens (0..=200000) or lightRadius (0.1..=100) out of range"
            ));
        }
        if self.light_lumens > 0.0 && self.point.iter().any(|x| x.abs() > 10_000.0) {
            return Err(format!(
                "{prefix}.point must lie within ±10000 m when lightLumens > 0"
            ));
        }
        Ok(())
    }
}

impl AtmosphereConfig {
    /// Parse `game.pluginConfigs["atmosphere"]`, tolerating `null`/`true` (defaults) or JSON object.
    pub fn from_value(value: &Value) -> Result<Self> {
        match value {
            Value::Null | Value::Bool(true) => Ok(Self::default()),
            Value::Bool(false) => Err("atmosphere plugin is explicitly disabled".into()),
            other => world::parse_json_value::<Self>(other)
                .map_err(|e| format!("invalid atmosphere plugin config: {e}")),
        }
    }

    pub fn from_project(project: &Project) -> Result<Option<Self>> {
        let Some(raw) = project.game.plugin_configs.get("atmosphere") else {
            return Ok(None);
        };
        if matches!(raw, Value::Bool(false)) {
            return Ok(None);
        }
        Self::from_value(raw).map(Some)
    }

    /// True when the atmosphere plugin is active on `project` (via `game.pluginConfigs["atmosphere"]`
    /// or entity `atmosphere.*` components, unless explicitly disabled with `false`).
    pub fn is_project_active(project: &Project) -> bool {
        if let Some(raw) = project.game.plugin_configs.get("atmosphere") {
            return !matches!(raw, Value::Bool(false));
        }
        project.scene.entities.iter().any(|e| {
            read_entity_component_raw(e, "WeatherRegion").is_some()
                || read_entity_component_raw(e, "CloudVolume").is_some()
                || read_entity_component_raw(e, "SurfaceReceiver").is_some()
                || read_entity_component_raw(e, "LightningAnchor").is_some()
        })
    }

    /// Validate all fields, precision bounds, caps, and distinct IDs.
    pub fn validate(&self) -> Result<()> {
        if let Some(preset) = &self.preset
            && !matches!(preset.as_str(), "harbour" | "mountain")
        {
            return Err(format!(
                "atmosphere.preset must be \"harbour\" or \"mountain\" (got {preset:?})"
            ));
        }
        if self.seed > U24 {
            return Err(format!("atmosphere.seed must be within [0, {U24}]"));
        }
        if !valid_vec3(self.center, -100_000.0, 100_000.0) {
            return Err("atmosphere.center must be within [-100000, 100000] m".into());
        }
        if !valid_vec3(self.span, 0.01, 200_000.0) {
            return Err("atmosphere.span must be within [0.01, 200000] m".into());
        }
        let mut total = 1u32;
        for i in 0..3 {
            if !(1..=MAX_GRID_AXIS).contains(&self.resolution[i]) {
                return Err(format!(
                    "atmosphere.resolution components must be within [1, {MAX_GRID_AXIS}]"
                ));
            }
            total = total.saturating_mul(self.resolution[i]);
            let lo = self.center[i] - self.span[i] * 0.5;
            let hi = self.center[i] + self.span[i] * 0.5;
            if hi > 1e5 || lo < -1e5 || hi - lo < 0.01 || !valid_range(self.fade, 0.0, (hi - lo) * 0.5)
            {
                return Err(
                    "atmosphere.span/fade exceeds ±100000 m field limits or half shortest span"
                        .into(),
                );
            }
        }
        if total > MAX_GRID_CELLS {
            return Err(format!(
                "atmosphere.resolution product {total} exceeds {MAX_GRID_CELLS} cells"
            ));
        }
        if !(1..=lane_bits::ALL).contains(&self.lanes) {
            return Err("atmosphere.lanes must be within [1, 255]".into());
        }
        if !valid_vec3(self.wind_axis, -1.0, 1.0) {
            return Err("atmosphere.windAxis components must be within [-1, 1]".into());
        }
        if (self.lanes & lane_bits::WIND) != 0 && vec3_len(self.wind_axis) < 0.00001 {
            return Err("atmosphere.windAxis must be nonzero when wind lane (bit 4) is enabled".into());
        }
        if self.effects > effect_bits::ALL {
            return Err("atmosphere.effects must be within [0, 63]".into());
        }
        if !valid_range(self.flash_gain, 0.0, 1.0) {
            return Err("atmosphere.flashGain must be within [0, 1]".into());
        }
        if !(1..=2).contains(&self.layers) {
            return Err("atmosphere.layers must be 1 or 2".into());
        }
        if let Some(o) = self.optics {
            o.validate()?;
        }
        if let Some(c) = self.sky_clouds {
            c.validate()?;
        }
        if let Some(g) = &self.global {
            g.validate()?;
        }
        if self.regions.len() > CAP {
            return Err(format!("atmosphere supports at most {CAP} local regions"));
        }
        if self.clouds.len() > CAP {
            return Err(format!("atmosphere supports at most {CAP} cloud banks"));
        }
        if self.surfaces.len() > CAP {
            return Err(format!("atmosphere supports at most {CAP} surface receivers"));
        }
        if self.strikes.len() > CAP {
            return Err(format!("atmosphere supports at most {CAP} lightning strikes"));
        }
        let mut r_ids = BTreeSet::new();
        for (i, r) in self.regions.iter().enumerate() {
            r.validate(&format!("atmosphere.regions[{i}]"))?;
            if !r_ids.insert(r.id) {
                return Err(format!("duplicate atmosphere region id {}", r.id));
            }
        }
        let mut c_ids = BTreeSet::new();
        for (i, c) in self.clouds.iter().enumerate() {
            c.validate(&format!("atmosphere.clouds[{i}]"))?;
            if !c_ids.insert(c.id) {
                return Err(format!("duplicate atmosphere cloud id {}", c.id));
            }
        }
        let mut s_ids = BTreeSet::new();
        for (i, s) in self.surfaces.iter().enumerate() {
            s.validate(&format!("atmosphere.surfaces[{i}]"))?;
            if !s_ids.insert(s.id) {
                return Err(format!("duplicate atmosphere surface id {}", s.id));
            }
        }
        let mut e_ids = BTreeSet::new();
        for (i, e) in self.strikes.iter().enumerate() {
            e.validate(&format!("atmosphere.strikes[{i}]"))?;
            if !e_ids.insert(e.id) {
                return Err(format!("duplicate atmosphere strike id {}", e.id));
            }
        }
        Ok(())
    }

    /// Validate full project-level atmosphere configuration, entity components, and caps.
    pub fn validate_project_issues(project: &Project) -> Vec<Issue> {
        let mut issues = Vec::new();
        let entity_ids: BTreeSet<&str> = project
            .scene
            .entities
            .iter()
            .map(|e| e.id.as_str())
            .collect();

        let mut region_count = 0usize;
        let mut cloud_count = 0usize;
        let mut surface_count = 0usize;
        let mut strike_count = 0usize;

        if let Some(raw) = project.game.plugin_configs.get("atmosphere")
            && !matches!(raw, Value::Bool(false))
        {
            match Self::from_value(raw) {
                Ok(cfg) => {
                    if let Err(msg) = cfg.validate() {
                        issues.push(Issue {
                            rule: "atmosphere.config".into(),
                            path: "game.pluginConfigs.atmosphere".into(),
                            message: msg,
                        });
                    }
                    region_count += cfg.regions.len();
                    cloud_count += cfg.clouds.len();
                    surface_count += cfg.surfaces.len();
                    strike_count += cfg.strikes.len();

                    for (i, r) in cfg.regions.iter().enumerate() {
                        if let Some(target) = &r.attach
                            && !entity_ids.contains(target.as_str())
                        {
                            issues.push(Issue {
                                rule: "atmosphere.attach".into(),
                                path: format!("game.pluginConfigs.atmosphere.regions[{i}].attach"),
                                message: format!("attached entity {target:?} not found in scene"),
                            });
                        }
                    }
                    for (i, c) in cfg.clouds.iter().enumerate() {
                        if let Some(target) = &c.attach
                            && !entity_ids.contains(target.as_str())
                        {
                            issues.push(Issue {
                                rule: "atmosphere.attach".into(),
                                path: format!("game.pluginConfigs.atmosphere.clouds[{i}].attach"),
                                message: format!("attached entity {target:?} not found in scene"),
                            });
                        }
                    }
                    for (i, s) in cfg.surfaces.iter().enumerate() {
                        if let Some(target) = &s.attach
                            && !entity_ids.contains(target.as_str())
                        {
                            issues.push(Issue {
                                rule: "atmosphere.attach".into(),
                                path: format!("game.pluginConfigs.atmosphere.surfaces[{i}].attach"),
                                message: format!("attached entity {target:?} not found in scene"),
                            });
                        }
                    }
                }
                Err(msg) => {
                    issues.push(Issue {
                        rule: "atmosphere.config".into(),
                        path: "game.pluginConfigs.atmosphere".into(),
                        message: msg,
                    });
                }
            }
        }

        for entity in &project.scene.entities {
            if let Some(raw) = read_entity_component_raw(entity, "WeatherRegion") {
                region_count += 1;
                match world::parse_json_value::<WeatherRegionComponent>(raw) {
                    Ok(c) => {
                        if let Err(msg) = c.validate() {
                            issues.push(Issue {
                                rule: "atmosphere.component".into(),
                                path: format!("scene.entities.{}.WeatherRegion", entity.id),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "atmosphere.component".into(),
                        path: format!("scene.entities.{}.WeatherRegion", entity.id),
                        message: format!("invalid atmosphere.WeatherRegion: {e}"),
                    }),
                }
            }
            if let Some(raw) = read_entity_component_raw(entity, "CloudVolume") {
                cloud_count += 1;
                match world::parse_json_value::<CloudVolumeComponent>(raw) {
                    Ok(c) => {
                        if let Err(msg) = c.validate() {
                            issues.push(Issue {
                                rule: "atmosphere.component".into(),
                                path: format!("scene.entities.{}.CloudVolume", entity.id),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "atmosphere.component".into(),
                        path: format!("scene.entities.{}.CloudVolume", entity.id),
                        message: format!("invalid atmosphere.CloudVolume: {e}"),
                    }),
                }
            }
            if let Some(raw) = read_entity_component_raw(entity, "SurfaceReceiver") {
                surface_count += 1;
                match world::parse_json_value::<SurfaceReceiverComponent>(raw) {
                    Ok(c) => {
                        if let Err(msg) = c.validate() {
                            issues.push(Issue {
                                rule: "atmosphere.component".into(),
                                path: format!("scene.entities.{}.SurfaceReceiver", entity.id),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "atmosphere.component".into(),
                        path: format!("scene.entities.{}.SurfaceReceiver", entity.id),
                        message: format!("invalid atmosphere.SurfaceReceiver: {e}"),
                    }),
                }
            }
            if let Some(raw) = read_entity_component_raw(entity, "LightningAnchor") {
                strike_count += 1;
                match world::parse_json_value::<LightningAnchorComponent>(raw) {
                    Ok(c) => {
                        if let Err(msg) = c.validate() {
                            issues.push(Issue {
                                rule: "atmosphere.component".into(),
                                path: format!("scene.entities.{}.LightningAnchor", entity.id),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "atmosphere.component".into(),
                        path: format!("scene.entities.{}.LightningAnchor", entity.id),
                        message: format!("invalid atmosphere.LightningAnchor: {e}"),
                    }),
                }
            }
        }

        if region_count > CAP {
            issues.push(Issue {
                rule: "atmosphere.capacity".into(),
                path: "scene.entities".into(),
                message: format!("atmosphere supports at most {CAP} local regions (found {region_count})"),
            });
        }
        if cloud_count > CAP {
            issues.push(Issue {
                rule: "atmosphere.capacity".into(),
                path: "scene.entities".into(),
                message: format!("atmosphere supports at most {CAP} cloud volumes (found {cloud_count})"),
            });
        }
        if surface_count > CAP {
            issues.push(Issue {
                rule: "atmosphere.capacity".into(),
                path: "scene.entities".into(),
                message: format!(
                    "atmosphere supports at most {CAP} surface receivers (found {surface_count})"
                ),
            });
        }
        if strike_count > CAP {
            issues.push(Issue {
                rule: "atmosphere.capacity".into(),
                path: "scene.entities".into(),
                message: format!(
                    "atmosphere supports at most {CAP} lightning strikes (found {strike_count})"
                ),
            });
        }

        issues
    }
}

/// Read an atmosphere component from `plugin_data["atmosphere.<Name>"]`.
pub fn read_entity_component_raw<'a>(
    entity: &'a world::Entity,
    short_name: &str,
) -> Option<&'a Value> {
    let key = format!("atmosphere.{short_name}");
    entity.components.plugin_data.get(&key)
}

// ============================================================================
// Entity Components (PluginComponent derive)
// ============================================================================

/// Local weather volume attached to an entity (`atmosphere.WeatherRegion`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "atmosphere.WeatherRegion",
    summary = "Local weather volume (wind, gusts, swirl, precipitation, fog, lighting) attached to an entity."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct WeatherRegionComponent {
    #[pe(min = 1, max = 16777215)]
    pub id: u32,
    /// 1 = box, 2 = sphere, 3 = ellipsoid.
    #[pe(min = 1, max = 3)]
    pub shape: u32,
    #[pe(min = 0.001, max = 100000.0)]
    pub radii: [f32; 3],
    #[pe(min = -32768, max = 32767)]
    pub priority: i32,
    #[pe(min = 0.0, max = 100000.0)]
    pub fade: f32,
    #[pe(min = -100000.0, max = 100000.0)]
    pub offset: [f32; 3],
    pub follow: bool,
    pub orient: bool,
    #[pe(min = 0.0, max = 4.0)]
    pub density: Option<f32>,
    #[pe(min = 0.0, max = 1.0)]
    pub extinction: Option<f32>,
    #[pe(min = -120.0, max = 120.0)]
    pub wind: Option<[f32; 3]>,
    #[pe(min = 0.0, max = 1.0)]
    pub coverage: Option<f32>,
    #[pe(min = 0.0, max = 1.0)]
    pub rain: Option<f32>,
    #[pe(min = 0.0, max = 1.0)]
    pub snow: Option<f32>,
    #[pe(min = 0.0, max = 4.0)]
    pub direct: Option<f32>,
    #[pe(min = 0.0, max = 4.0)]
    pub ambient: Option<f32>,
    #[pe(min = 0.0, max = 1.0)]
    pub hail: Option<f32>,
    #[pe(min = -120.0, max = 120.0)]
    pub gust: Option<[f32; 3]>,
    #[pe(min = 0.0, max = 120.0)]
    pub turbulence: Option<f32>,
    #[pe(min = 0.1, max = 100000.0)]
    pub scale: Option<f32>,
    #[pe(min = 0.05, max = 3600.0)]
    pub period: Option<f32>,
    pub flow: Option<FlowConfig>,
    pub precip: Option<PrecipConfig>,
}

impl Default for WeatherRegionComponent {
    fn default() -> Self {
        Self {
            id: 1,
            shape: 1,
            radii: default_radii(),
            priority: 0,
            fade: 0.0,
            offset: [0.0; 3],
            follow: true,
            orient: true,
            density: None,
            extinction: None,
            wind: None,
            coverage: None,
            rain: None,
            snow: None,
            direct: None,
            ambient: None,
            hail: None,
            gust: None,
            turbulence: None,
            scale: None,
            period: None,
            flow: None,
            precip: None,
        }
    }
}

impl WeatherRegionComponent {
    pub fn validate(&self) -> Result<()> {
        let cfg = RegionConfig {
            id: self.id,
            center: [0.0; 3],
            radii: self.radii,
            rotation: default_quat(),
            shape: self.shape,
            priority: self.priority,
            fade: self.fade,
            density: self.density,
            extinction: self.extinction,
            wind: self.wind,
            coverage: self.coverage,
            rain: self.rain,
            snow: self.snow,
            direct: self.direct,
            ambient: self.ambient,
            hail: self.hail,
            gust: self.gust,
            turbulence: self.turbulence,
            scale: self.scale,
            period: self.period,
            flow: self.flow,
            precip: self.precip,
            attach: None,
            attach_offset: self.offset,
            attach_orient: self.orient,
        };
        cfg.validate("atmosphere.WeatherRegion")
    }
}

/// Volumetric storm cloud bank attached to an entity (`atmosphere.CloudVolume`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "atmosphere.CloudVolume",
    summary = "Seeded volumetric storm cloud bank with erosion, anvil crown, shadows, and optional actor following."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct CloudVolumeComponent {
    #[pe(min = 1, max = 16777215)]
    pub id: u32,
    #[pe(min = 0.001, max = 100000.0)]
    pub extent: [f32; 3],
    /// 1 = stratus, 2 = oval, 3 = cumulus, 4 = anvil tower.
    #[pe(min = 1, max = 4)]
    pub shape: u32,
    #[pe(min = 0, max = 16777215)]
    pub seed: u32,
    #[pe(min = 0.0, max = 1.0)]
    pub coverage: f32,
    #[pe(min = 0.0, max = 4.0)]
    pub density: f32,
    #[pe(min = 0.0, max = 1.0)]
    pub anvil: f32,
    #[pe(min = 0.0, max = 1.0)]
    pub erosion: f32,
    #[pe(min = 0.0, max = 1.0)]
    pub softness: f32,
    #[pe(min = 0.0, max = 1.0)]
    pub deformation: f32,
    #[pe(min = -120.0, max = 120.0)]
    pub drift: [f32; 3],
    #[pe(min = 0.0, max = 1.0)]
    pub shadow: f32,
    pub procedural: bool,
    #[pe(min = 1, max = 2)]
    pub layer: u32,
    #[pe(min = -100000.0, max = 100000.0)]
    pub offset: [f32; 3],
    pub follow: bool,
}

impl Default for CloudVolumeComponent {
    fn default() -> Self {
        Self {
            id: 1,
            extent: default_cloud_extent(),
            shape: default_cloud_shape(),
            seed: default_cloud_seed(),
            coverage: default_cloud_coverage(),
            density: 1.0,
            anvil: 0.0,
            erosion: default_cloud_erosion(),
            softness: default_cloud_softness(),
            deformation: default_cloud_deformation(),
            drift: [0.0; 3],
            shadow: default_cloud_shadow(),
            procedural: false,
            layer: 1,
            offset: [0.0; 3],
            follow: true,
        }
    }
}

impl CloudVolumeComponent {
    pub fn validate(&self) -> Result<()> {
        let cfg = CloudConfig {
            id: self.id,
            center: [0.0; 3],
            extent: self.extent,
            shape: self.shape,
            seed: self.seed,
            coverage: self.coverage,
            density: self.density,
            anvil: self.anvil,
            erosion: self.erosion,
            softness: self.softness,
            deformation: self.deformation,
            drift: self.drift,
            shadow: self.shadow,
            procedural: self.procedural,
            layer: self.layer,
            attach: None,
            attach_offset: self.offset,
        };
        cfg.validate("atmosphere.CloudVolume")
    }
}

/// Surface wetness, standing-water, snow-cover, or shelter volume attached to an entity (`atmosphere.SurfaceReceiver`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "atmosphere.SurfaceReceiver",
    summary = "Oriented box defining surface rain wetness, puddles, snow cover, or precipitation shelter."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct SurfaceReceiverComponent {
    #[pe(min = 1, max = 16777215)]
    pub id: u32,
    #[pe(min = 0.001, max = 100000.0)]
    pub radii: [f32; 3],
    #[pe(min = 0.0, max = 1.0)]
    pub wetness: f32,
    #[pe(min = 0.0, max = 1.0)]
    pub standing: f32,
    #[pe(min = 0.0, max = 1.0)]
    pub snow_cover: f32,
    pub shelter: bool,
    #[pe(min = -100000.0, max = 100000.0)]
    pub offset: [f32; 3],
    pub follow: bool,
    pub orient: bool,
}

impl Default for SurfaceReceiverComponent {
    fn default() -> Self {
        Self {
            id: 1,
            radii: default_radii(),
            wetness: 0.0,
            standing: 0.0,
            snow_cover: 0.0,
            shelter: false,
            offset: [0.0; 3],
            follow: true,
            orient: true,
        }
    }
}

impl SurfaceReceiverComponent {
    pub fn validate(&self) -> Result<()> {
        let cfg = SurfaceConfig {
            id: self.id,
            center: [0.0; 3],
            radii: self.radii,
            rotation: default_quat(),
            wetness: self.wetness,
            standing: self.standing,
            snow_cover: self.snow_cover,
            shelter: self.shelter,
            attach: None,
            attach_offset: self.offset,
            attach_orient: self.orient,
        };
        cfg.validate("atmosphere.SurfaceReceiver")
    }
}

/// Lightning strike emitter / anchor attached to an entity (`atmosphere.LightningAnchor`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "atmosphere.LightningAnchor",
    summary = "Scheduled lightning strike anchor emitting branched bolt visuals, thunder timing, and dynamic point light."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct LightningAnchorComponent {
    #[pe(min = 1, max = 16777215)]
    pub id: u32,
    #[pe(min = 0, max = 16777215)]
    pub start_tick: u32,
    #[pe(min = 0.01, max = 100000.0)]
    pub height: f32,
    #[pe(min = 0.0, max = 1.0)]
    pub intensity: f32,
    #[pe(min = 0, max = 3600)]
    pub attack: u32,
    #[pe(min = 1, max = 3600)]
    pub decay: u32,
    #[pe(min = 0, max = 16777215)]
    pub seed: u32,
    #[pe(min = 1.0, max = 10000.0)]
    pub speed: f32,
    #[pe(min = 0, max = 16777215)]
    pub cue: u32,
    #[pe(min = 0.0, max = 200000.0)]
    pub light_lumens: f32,
    #[pe(min = 0.1, max = 100.0)]
    pub light_radius: f32,
    #[pe(min = -100000.0, max = 100000.0)]
    pub offset: [f32; 3],
}

impl Default for LightningAnchorComponent {
    fn default() -> Self {
        Self {
            id: 1,
            start_tick: 0,
            height: default_strike_height(),
            intensity: 1.0,
            attack: default_strike_attack(),
            decay: default_strike_decay(),
            seed: default_cloud_seed(),
            speed: default_strike_speed(),
            cue: 0,
            light_lumens: 0.0,
            light_radius: default_strike_light_radius(),
            offset: [0.0; 3],
        }
    }
}

impl LightningAnchorComponent {
    pub fn validate(&self) -> Result<()> {
        let cfg = StrikeConfig {
            id: self.id,
            start_tick: self.start_tick,
            point: self.offset,
            height: self.height,
            intensity: self.intensity,
            attack: self.attack,
            decay: self.decay,
            seed: self.seed,
            listener: [0.0; 3],
            speed: self.speed,
            cue: self.cue,
            light_lumens: self.light_lumens,
            light_radius: self.light_radius,
        };
        cfg.validate("atmosphere.LightningAnchor")
    }
}
