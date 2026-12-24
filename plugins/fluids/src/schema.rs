//! Unified schema for `pe-fluids`: coarse local fluid regions (gas2d, gas3d, shallow,
//! flip2d, flip3d), thermal blackbody radiators, optional detailed 3D GPU fire/smoke/water/mud
//! solver settings, materials, emitters/drains, colliders, fields, watchers, and entity
//! components (`fluids.Domain`, `fluids.Emitter`, `fluids.Collider`, `fluids.Field`,
//! `fluids.Watcher`).
//!
//! Removes the legacy 40 KiB static Wasm cap and rigid 320-cell / 96-parcel limits with clean
//! bounded `Vec` storage while preserving full backward compatibility with all existing
//! Fluids recipes and Psychoscript APIs.

use crate::math::{IDENTITY_Q, check_unit_quat, check_yaw_quat, fnv1a_24};
use pe_macros::PluginComponent;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use world::{Issue, Project, Result, valid_id};

// ============================================================================
// Native Unconstrained Capacities
// ============================================================================

pub const MAX_REGIONS: usize = world::budgets::SAFE_MAX_COUNT;
pub const MAX_RESOLUTION_AXIS: usize = 512;
pub const MAX_CELLS: usize = 1_048_576;
pub const MAX_PARCELS: usize = 1_048_576;
pub const MAX_SOURCES: usize = world::budgets::SAFE_MAX_COUNT;
pub const MAX_COLLIDERS: usize = world::budgets::SAFE_MAX_COUNT;
pub const MAX_FIELDS: usize = world::budgets::SAFE_MAX_COUNT;
pub const MAX_SENSORS: usize = world::budgets::SAFE_MAX_COUNT;
pub const MAX_NOZZLES: usize = world::budgets::SAFE_MAX_COUNT;
pub const MAX_TRANSFERS: usize = world::budgets::SAFE_MAX_COUNT;
pub const MAX_CUSTOM_MATERIALS: usize = world::budgets::SAFE_MAX_COUNT;

/// Default/minimum GPU presentation slots; both coarse and detailed presentation grow dynamically.
pub const GPU_SLOTS: usize = 2;
/// Maximum simultaneous detailed 3D GPU fluid slots (hardware-bounded at runtime with
/// camera-distance prioritization when a scene exceeds device GPU memory budget).
pub const MAX_DETAIL_SLOTS: usize = 64;
/// Default detailed 3D GPU brick pool capacity (configurable via `FluidsConfig::detail_bricks`).
pub const DEFAULT_DETAIL_BRICKS: u32 = 512;
pub const MIN_DETAIL_BRICKS: u32 = 128;
pub const MAX_DETAIL_BRICKS: u32 = 16_384;
/// Default detailed 3D GPU liquid particle pool capacity (configurable via `FluidsConfig::detail_particles`).
pub const DEFAULT_DETAIL_PARTICLES: u32 = 131_072;
pub const MIN_DETAIL_PARTICLES: u32 = 2_048;
pub const MAX_DETAIL_PARTICLES: u32 = 4_194_304;
/// Legacy 848-row `cacheFrame` wire format cell/parcel counts.
pub const LEGACY_GPU_CELLS: usize = 320;
pub const LEGACY_GPU_PARCELS: usize = 96;
/// Coarse presentation cell slots per GPU region (dynamically packed up to device storage limits).
pub const GPU_CELLS: usize = 16_384;
/// Coarse presentation parcel slots per GPU region (dynamically packed up to device storage limits).
pub const GPU_PARCELS: usize = 16_384;
/// Minimum / legacy `cacheFrame` `vec4f` rows per region in the coarse GPU `flow` storage buffer (16 + 2*320 + 2*96 = 848).
pub const GPU_FLOW_ROWS_PER_SLOT: usize = 16 + 2 * LEGACY_GPU_CELLS + 2 * LEGACY_GPU_PARCELS;
/// Byte size of the 2-slot coarse GPU `flow` buffer (27,136 B).
pub const GPU_FLOW_BYTES: u32 = (GPU_SLOTS * GPU_FLOW_ROWS_PER_SLOT * 16) as u32;
/// `vec4f` rows per region in the detailed GPU `spec` storage buffer.
pub const GPU_DETAIL_ROWS_PER_SLOT: usize = 80;
/// Terrain height grid width per region in the detailed GPU `ground` buffer (32x32).
pub const GPU_GROUND_GRID: usize = 32;
/// Byte size of both detailed GPU buffers combined (`detail` + `ground` = 10,752 B).
pub const GPU_DETAIL_CHANNEL_BYTES: u32 =
    (GPU_SLOTS * (GPU_DETAIL_ROWS_PER_SLOT * 16 + GPU_GROUND_GRID * GPU_GROUND_GRID * 4)) as u32;
/// Legacy light channel bytes reported by `validate` / `profile` (2 * 64 B = 128 B).
pub const GPU_LIGHT_BYTES: u32 = (GPU_SLOTS * 64) as u32;

// Solver codes (see METHODS.md)
pub const SOLVER_GAS2D: u32 = 1;
pub const SOLVER_GAS3D: u32 = 2;
pub const SOLVER_SHALLOW: u32 = 3;
pub const SOLVER_FLIP2D: u32 = 4;
pub const SOLVER_FLIP3D: u32 = 5;

// Mode codes
pub const MODE_VISUAL: u32 = 1;
pub const MODE_GAMEPLAY: u32 = 2;
pub const MODE_COMBINED: u32 = 3;

// Availability channel bitmask
pub const CH_POINT: u32 = 1;
pub const CH_FLOW: u32 = 2;
pub const CH_DEPTH: u32 = 4;
pub const CH_CONCENTRATION: u32 = 8;
pub const CH_HEAT: u32 = 16;
pub const CH_OCCUPANCY: u32 = 32;
pub const CH_IMMERSION: u32 = 64;

pub fn solver_channels(solver: u32) -> u32 {
    CH_POINT
        | CH_FLOW
        | if solver == SOLVER_SHALLOW {
            CH_DEPTH | CH_IMMERSION
        } else if solver >= SOLVER_FLIP2D {
            CH_OCCUPANCY | CH_IMMERSION
        } else {
            CH_CONCENTRATION | CH_HEAT
        }
}

pub fn parse_solver_str(s: &str) -> Option<u32> {
    match s {
        "gas2d" => Some(SOLVER_GAS2D),
        "gas3d" => Some(SOLVER_GAS3D),
        "shallow" => Some(SOLVER_SHALLOW),
        "flip2d" => Some(SOLVER_FLIP2D),
        "flip3d" => Some(SOLVER_FLIP3D),
        _ => None,
    }
}

pub fn solver_name(code: u32) -> &'static str {
    match code {
        SOLVER_GAS2D => "gas2d",
        SOLVER_GAS3D => "gas3d",
        SOLVER_SHALLOW => "shallow",
        SOLVER_FLIP2D => "flip2d",
        SOLVER_FLIP3D => "flip3d",
        _ => "unknown",
    }
}

pub fn parse_mode_str(s: &str) -> Option<u32> {
    match s {
        "visual" => Some(MODE_VISUAL),
        "gameplay" => Some(MODE_GAMEPLAY),
        "combined" => Some(MODE_COMBINED),
        _ => None,
    }
}

// ============================================================================
// Built-in Material Library (embedded from src/data/materials.json)
// ============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MaterialProps {
    pub density: f32,
    pub viscosity: f32,
    pub drag: f32,
    pub dissipation: f32,
    pub cooling: f32,
    pub buoyancy: f32,
    pub vorticity: f32,
    pub extinction: f32,
    pub absorption: [f32; 3],
    pub tint: [f32; 3],
    pub scattering: f32,
    pub roughness: f32,
    pub ior: f32,
    pub emission: f32,
}

impl Default for MaterialProps {
    fn default() -> Self {
        Self {
            density: 1000.0,
            viscosity: 1e-6,
            drag: 0.05,
            dissipation: 0.15,
            cooling: 0.25,
            buoyancy: 3.0,
            vorticity: 0.4,
            extinction: 1.0,
            absorption: [0.35, 0.16, 0.08],
            tint: [0.13, 0.58, 0.74],
            scattering: 0.7,
            roughness: 0.17,
            ior: 1.33,
            emission: 0.0,
        }
    }
}

impl MaterialProps {
    pub fn validate(&self) -> Result<()> {
        if !self.density.is_finite()
            || !(0.01..=30_000.0).contains(&self.density)
            || !self.viscosity.is_finite()
            || !(0.0..=100.0).contains(&self.viscosity)
            || !self.drag.is_finite()
            || !(0.0..=50.0).contains(&self.drag)
            || !self.dissipation.is_finite()
            || !(0.0..=100.0).contains(&self.dissipation)
            || !self.cooling.is_finite()
            || !(0.0..=100.0).contains(&self.cooling)
            || !self.buoyancy.is_finite()
            || !(-50.0..=50.0).contains(&self.buoyancy)
            || !self.vorticity.is_finite()
            || !(0.0..=10.0).contains(&self.vorticity)
            || !self.extinction.is_finite()
            || !(0.0..=200.0).contains(&self.extinction)
            || !self
                .absorption
                .iter()
                .all(|v| v.is_finite() && (0.0..=100.0).contains(v))
            || !self
                .tint
                .iter()
                .all(|v| v.is_finite() && (0.0..=30.0).contains(v))
            || !self.scattering.is_finite()
            || !(0.0..=1.0).contains(&self.scattering)
            || !self.roughness.is_finite()
            || !(0.0..=1.0).contains(&self.roughness)
            || !self.ior.is_finite()
            || !(1.0..=3.0).contains(&self.ior)
            || !self.emission.is_finite()
            || !(0.0..=100.0).contains(&self.emission)
        {
            return Err("fluids material property out of valid range".into());
        }
        Ok(())
    }

    pub fn apply_override(&mut self, patch: &MaterialOverride) {
        if let Some(v) = patch.density {
            self.density = v;
        }
        if let Some(v) = patch.viscosity {
            self.viscosity = v;
        }
        if let Some(v) = patch.drag {
            self.drag = v;
        }
        if let Some(v) = patch.dissipation {
            self.dissipation = v;
        }
        if let Some(v) = patch.cooling {
            self.cooling = v;
        }
        if let Some(v) = patch.buoyancy {
            self.buoyancy = v;
        }
        if let Some(v) = patch.vorticity {
            self.vorticity = v;
        }
        if let Some(v) = patch.extinction {
            self.extinction = v;
        }
        if let Some(v) = patch.absorption {
            self.absorption = v;
        }
        if let Some(v) = patch.tint {
            self.tint = v;
        }
        if let Some(v) = patch.scattering {
            self.scattering = v;
        }
        if let Some(v) = patch.roughness {
            self.roughness = v;
        }
        if let Some(v) = patch.ior {
            self.ior = v;
        }
        if let Some(v) = patch.emission {
            self.emission = v;
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct MaterialOverride {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub density: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub viscosity: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub drag: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dissipation: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cooling: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub buoyancy: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vorticity: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extinction: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub absorption: Option<[f32; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tint: Option<[f32; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scattering: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub roughness: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ior: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub emission: Option<f32>,
}

/// Embedded stock material library (`water`, `mud`, `oil`, `slime`, `lava`, `ink`,
/// `moltenMetal`, `smoke`, `fire`, `steam`, `dust`, `mist`, `magicalVapour`).
pub fn stock_materials() -> BTreeMap<String, MaterialProps> {
    let raw: BTreeMap<String, MaterialOverride> =
        serde_json::from_str(include_str!("data/materials.json"))
            .expect("embedded fluids materials.json");
    let mut out = BTreeMap::new();
    for (name, ov) in raw {
        let mut mat = MaterialProps::default();
        mat.apply_override(&ov);
        out.insert(name, mat);
    }
    out
}

// ============================================================================
// Project-Level Config (`game.pluginConfigs["fluids"]`)
// ============================================================================

/// Unified project configuration stored under `game.pluginConfigs["fluids"]`.
///
/// Accepts both empty `{}` (script-driven regions) and complete declarative recipes
/// (coarse regions, thermal radiators, detailed 3D GPU window settings, emitters/drains,
/// nozzles, colliders, fields, watchers, and custom material overrides).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct FluidsConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schema: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Optional detailed 3D GPU brick pool size (defaults to 512 when omitted; valid 128..=2048).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail_bricks: Option<u32>,
    /// Optional detailed 3D GPU liquid particle pool size (defaults to 131_072 when omitted; valid 2_048..=4_194_304).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail_particles: Option<u32>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub materials: BTreeMap<String, MaterialOverride>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub regions: Vec<RegionConfig>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub shared_fields: Vec<FieldConfig>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SolverSpec {
    Code(u32),
    Name(String),
}

impl Default for SolverSpec {
    fn default() -> Self {
        Self::Code(SOLVER_SHALLOW)
    }
}

impl SolverSpec {
    pub fn to_code(&self) -> Result<u32> {
        match self {
            Self::Code(c) if (1..=5).contains(c) => Ok(*c),
            Self::Code(c) => Err(format!("invalid solver code {c}; expected 1..=5")),
            Self::Name(s) => parse_solver_str(s)
                .ok_or_else(|| format!("unknown solver {s:?}; expected gas2d/gas3d/shallow/flip2d/flip3d")),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ModeSpec {
    Code(u32),
    Name(String),
}

impl Default for ModeSpec {
    fn default() -> Self {
        Self::Code(MODE_COMBINED)
    }
}

impl ModeSpec {
    pub fn to_code(&self) -> Result<u32> {
        match self {
            Self::Code(c) if (1..=3).contains(c) => Ok(*c),
            Self::Code(c) => Err(format!("invalid mode code {c}; expected 1..=3")),
            Self::Name(s) => parse_mode_str(s)
                .ok_or_else(|| format!("unknown mode {s:?}; expected visual/gameplay/combined")),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum IdSpec {
    Num(u32),
    Name(String),
}

impl IdSpec {
    pub fn to_handle(&self) -> Result<u32> {
        match self {
            Self::Num(n) if (1..=16_777_215).contains(n) => Ok(*n),
            Self::Num(n) => Err(format!("invalid fluid handle {n}; expected 1..=16777215")),
            Self::Name(s) => {
                if s.is_empty() || s.len() > 64 {
                    return Err(format!("invalid fluid identifier {s:?}"));
                }
                Ok(fnv1a_24(s))
            }
        }
    }

    pub fn name(&self) -> Option<&str> {
        match self {
            Self::Name(s) => Some(s.as_str()),
            Self::Num(_) => None,
        }
    }
}

fn default_size() -> [f32; 3] {
    [4.0, 2.0, 5.0]
}
fn default_resolution() -> [u32; 3] {
    [8, 1, 10]
}
fn default_iterations() -> u32 {
    3
}
fn default_interval() -> u32 {
    1
}
fn default_max_substeps() -> u32 {
    1
}
fn default_max_speed() -> f32 {
    8.0
}
fn default_quat() -> [f32; 4] {
    IDENTITY_Q
}
fn default_gravity() -> [f32; 3] {
    [0.0, -9.81, 0.0]
}
fn default_half() -> [f32; 3] {
    [0.5, 0.5, 0.5]
}
fn default_one_u32() -> u32 {
    1
}
fn default_two_u32() -> u32 {
    2
}
fn default_one_f32() -> f32 {
    1.0
}
fn default_axis() -> [f32; 3] {
    [0.0, 1.0, 0.0]
}
fn default_enter() -> f32 {
    0.6
}
fn default_exit() -> f32 {
    0.4
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct RegionConfig {
    pub id: IdSpec,
    pub solver: SolverSpec,
    pub mode: ModeSpec,
    pub material: IdSpec,
    pub size: [f32; 3],
    pub resolution: [u32; 3],
    pub center: [f32; 3],
    pub rotation: [f32; 4],
    pub particles: u32,
    pub iterations: u32,
    pub interval: u32,
    pub max_substeps: u32,
    pub max_speed: f32,
    pub required: u32,
    pub seed: u32,
    pub open_faces: u32,
    pub terrain: bool,
    pub slope: [f32; 3],
    pub initial_volume: f32,
    pub return_ticks: u32,
    pub initial_concentration: f32,
    pub initial_heat: f32,
    pub gravity: [f32; 3],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response: Option<MaterialOverride>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub radiator: Option<RadiatorConfig>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<DetailConfig>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub requires: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub emitters: Vec<SourceConfig>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub drains: Vec<SourceConfig>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub colliders: Vec<ColliderConfig>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<FieldConfig>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub watchers: Vec<WatcherConfig>,
}

impl Default for RegionConfig {
    fn default() -> Self {
        Self {
            id: IdSpec::Num(1),
            solver: SolverSpec::default(),
            mode: ModeSpec::default(),
            material: IdSpec::Name("water".into()),
            size: default_size(),
            resolution: default_resolution(),
            center: [0.0; 3],
            rotation: default_quat(),
            particles: 0,
            iterations: default_iterations(),
            interval: default_interval(),
            max_substeps: default_max_substeps(),
            max_speed: default_max_speed(),
            required: 0,
            seed: 0,
            open_faces: 0,
            terrain: false,
            slope: [0.0; 3],
            initial_volume: 0.0,
            return_ticks: 0,
            initial_concentration: 0.0,
            initial_heat: 0.0,
            gravity: default_gravity(),
            response: None,
            radiator: None,
            detail: None,
            requires: Vec::new(),
            emitters: Vec::new(),
            drains: Vec::new(),
            colliders: Vec::new(),
            fields: Vec::new(),
            watchers: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct RadiatorConfig {
    pub enabled: bool,
    pub ambient_k: f32,
    pub full_heat_k: f32,
    pub emissivity: f32,
    pub area_per_m3: f32,
    pub cutoff_lux: f32,
    pub max_radius: f32,
    pub scattering: f32,
    pub priority: u32,
}

impl Default for RadiatorConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            ambient_k: 293.15,
            full_heat_k: 2100.0,
            emissivity: 0.75,
            area_per_m3: 0.01,
            cutoff_lux: 1.0,
            max_radius: 12.0,
            scattering: 0.35,
            priority: 5,
        }
    }
}

impl RadiatorConfig {
    pub fn validate(&self) -> Result<()> {
        if !self.ambient_k.is_finite()
            || !(150.0..=500.0).contains(&self.ambient_k)
            || !self.full_heat_k.is_finite()
            || !(600.0..=3200.0).contains(&self.full_heat_k)
            || !self.emissivity.is_finite()
            || !(0.0..=1.0).contains(&self.emissivity)
            || !self.area_per_m3.is_finite()
            || !(0.0..=100.0).contains(&self.area_per_m3)
            || !self.cutoff_lux.is_finite()
            || !(0.01..=500.0).contains(&self.cutoff_lux)
            || !self.max_radius.is_finite()
            || !(0.1..=100.0).contains(&self.max_radius)
            || !self.scattering.is_finite()
            || !(0.0..=4.0).contains(&self.scattering)
            || self.priority > 65_535
        {
            return Err("fluids radiator parameter out of valid range".into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct DetailConfig {
    pub enabled: bool,
    pub share: u32,
    pub follow: f32,
    pub shadow: f32,
    pub turbulence: f32,
    pub fuel_ratio: f32,
    pub ignition: f32,
    pub burn_rate: f32,
    pub cooling_gain: f32,
    pub buoyancy_gain: f32,
    pub heat_release: f32,
    pub expansion: f32,
    pub soot: f32,
    pub flame_k: f32,
    pub cohesion: f32,
    pub yield_stress: f32,
    pub splash: f32,
    pub foam: f32,
    pub capacity: f32,
    /// Optional override for the shared detailed GPU brick pool size (defaults to 512).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bricks: Option<u32>,
    /// Optional override for the shared detailed GPU liquid particle pool size (defaults to 131_072).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub particles: Option<u32>,
}

impl Default for DetailConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            share: 1,
            follow: 0.6,
            shadow: 1.0,
            turbulence: 0.0,
            fuel_ratio: 0.0,
            ignition: 0.15,
            burn_rate: 3.0,
            cooling_gain: 1.0,
            buoyancy_gain: 1.0,
            heat_release: 1.6,
            expansion: 0.8,
            soot: 0.6,
            flame_k: 1900.0,
            cohesion: 0.0,
            yield_stress: 0.0,
            splash: 0.95,
            foam: 0.6,
            capacity: 0.0,
            bricks: None,
            particles: None,
        }
    }
}

impl DetailConfig {
    pub fn validate(&self) -> Result<()> {
        if let Some(b) = self.bricks
            && !(MIN_DETAIL_BRICKS..=MAX_DETAIL_BRICKS).contains(&b)
        {
            return Err(format!(
                "fluids detail.bricks must be within {MIN_DETAIL_BRICKS}..={MAX_DETAIL_BRICKS}"
            ));
        }
        if let Some(p) = self.particles
            && !(MIN_DETAIL_PARTICLES..=MAX_DETAIL_PARTICLES).contains(&p)
        {
            return Err(format!(
                "fluids detail.particles must be within {MIN_DETAIL_PARTICLES}..={MAX_DETAIL_PARTICLES}"
            ));
        }
        if !(1..=MAX_DETAIL_SLOTS as u32).contains(&self.share)
            || !self.follow.is_finite()
            || !(0.0..=20.0).contains(&self.follow)
            || !self.shadow.is_finite()
            || !(0.0..=1.0).contains(&self.shadow)
            || !self.turbulence.is_finite()
            || !(0.0..=40.0).contains(&self.turbulence)
            || !self.fuel_ratio.is_finite()
            || !(0.0..=20.0).contains(&self.fuel_ratio)
            || !self.ignition.is_finite()
            || !(0.0..=1.0).contains(&self.ignition)
            || !self.burn_rate.is_finite()
            || !(0.0..=60.0).contains(&self.burn_rate)
            || !self.cooling_gain.is_finite()
            || !(0.0..=50.0).contains(&self.cooling_gain)
            || !self.buoyancy_gain.is_finite()
            || !(0.0..=10.0).contains(&self.buoyancy_gain)
            || !self.heat_release.is_finite()
            || !(0.0..=20.0).contains(&self.heat_release)
            || !self.expansion.is_finite()
            || !(0.0..=10.0).contains(&self.expansion)
            || !self.soot.is_finite()
            || !(0.0..=10.0).contains(&self.soot)
            || !self.flame_k.is_finite()
            || !(800.0..=6000.0).contains(&self.flame_k)
            || !self.cohesion.is_finite()
            || !(0.0..=50.0).contains(&self.cohesion)
            || !self.yield_stress.is_finite()
            || !(0.0..=5000.0).contains(&self.yield_stress)
            || !self.splash.is_finite()
            || !(0.0..=1.0).contains(&self.splash)
            || !self.foam.is_finite()
            || !(0.0..=4.0).contains(&self.foam)
            || !self.capacity.is_finite()
            || !(0.0..=1_000_000.0).contains(&self.capacity)
        {
            return Err("fluids detail parameter out of valid range".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct NozzleConfig {
    pub shape: u32,
    pub center: [f32; 3],
    pub half: [f32; 3],
    pub rotation: [f32; 4],
    pub velocity: [f32; 3],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
}

impl Default for NozzleConfig {
    fn default() -> Self {
        Self {
            shape: default_two_u32(),
            center: [0.0; 3],
            half: default_half(),
            rotation: default_quat(),
            velocity: [0.0; 3],
            target: None,
        }
    }
}

impl NozzleConfig {
    pub fn validate(&self) -> Result<()> {
        if !(1..=4).contains(&self.shape)
            || !valid_point(self.center)
            || !valid_extents(self.half)
            || !check_unit_quat(self.rotation)
            || !valid_velocity(self.velocity)
        {
            return Err("fluids nozzle parameter out of valid range".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct SourceConfig {
    pub id: IdSpec,
    pub shape: u32,
    pub center: [f32; 3],
    pub half: [f32; 3],
    pub rotation: [f32; 4],
    pub velocity: [f32; 3],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    pub flow_m3s: f32,
    pub heat: f32,
    pub concentration: f32,
    pub start: u32,
    pub end: u32,
    pub ramp_ticks: u32,
    pub pulse_ticks: u32,
    pub duty: f32,
    pub seed: u32,
    pub supply: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nozzle: Option<NozzleConfig>,
}

impl Default for SourceConfig {
    fn default() -> Self {
        Self {
            id: IdSpec::Num(1),
            shape: default_one_u32(),
            center: [0.0; 3],
            half: default_half(),
            rotation: default_quat(),
            velocity: [0.0; 3],
            target: None,
            flow_m3s: 0.0,
            heat: 0.0,
            concentration: default_one_f32(),
            start: 0,
            end: 0,
            ramp_ticks: 0,
            pulse_ticks: 0,
            duty: default_one_f32(),
            seed: 0,
            supply: 0,
            nozzle: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct ColliderConfig {
    pub id: IdSpec,
    pub shape: u32,
    pub center: [f32; 3],
    pub half: [f32; 3],
    pub rotation: [f32; 4],
    pub velocity: [f32; 3],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
}

impl Default for ColliderConfig {
    fn default() -> Self {
        Self {
            id: IdSpec::Num(1),
            shape: default_one_u32(),
            center: [0.0; 3],
            half: default_half(),
            rotation: default_quat(),
            velocity: [0.0; 3],
            target: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct FieldConfig {
    pub id: IdSpec,
    pub kind: u32,
    pub operation: u32,
    pub priority: u32,
    pub start: u32,
    pub end: u32,
    pub center: [f32; 3],
    pub half: [f32; 3],
    pub axis: [f32; 3],
    pub vector: [f32; 3],
    pub strength: f32,
    pub falloff: f32,
}

impl Default for FieldConfig {
    fn default() -> Self {
        Self {
            id: IdSpec::Num(1),
            kind: default_one_u32(),
            operation: default_one_u32(),
            priority: 0,
            start: 0,
            end: 0,
            center: [0.0; 3],
            half: default_half(),
            axis: default_axis(),
            vector: [0.0; 3],
            strength: 0.0,
            falloff: default_one_f32(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct WatcherConfig {
    pub id: IdSpec,
    pub center: [f32; 3],
    pub half: [f32; 3],
    pub rotation: [f32; 4],
    pub velocity: [f32; 3],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    pub enter: f32,
    pub exit: f32,
}

impl Default for WatcherConfig {
    fn default() -> Self {
        Self {
            id: IdSpec::Num(1),
            center: [0.0; 3],
            half: default_half(),
            rotation: default_quat(),
            velocity: [0.0; 3],
            target: None,
            enter: default_enter(),
            exit: default_exit(),
        }
    }
}

pub fn valid_point(v: [f32; 3]) -> bool {
    v.iter().all(|c| c.is_finite() && (-10_000.0..=10_000.0).contains(c))
}

pub fn valid_extents(v: [f32; 3]) -> bool {
    v.iter().all(|c| c.is_finite() && (0.001..=10_000.0).contains(c))
}

pub fn valid_velocity(v: [f32; 3]) -> bool {
    v.iter().all(|c| c.is_finite() && (-120.0..=120.0).contains(c))
}

impl FluidsConfig {
    pub fn from_value(value: &Value) -> Result<Self> {
        match value {
            Value::Null | Value::Bool(true) => Ok(Self::default()),
            Value::Bool(false) => Err("fluids plugin is explicitly disabled".into()),
            other => world::parse_json_value::<Self>(other)
                .map_err(|e| format!("invalid fluids plugin config: {e}")),
        }
    }

    pub fn from_project(project: &Project) -> Result<Option<Self>> {
        let Some(raw) = project.game.plugin_configs.get("fluids") else {
            return Ok(None);
        };
        if matches!(raw, Value::Bool(false)) {
            return Ok(None);
        }
        if let Value::Object(map) = raw
            && map.get("enabled") == Some(&Value::Bool(false))
        {
            return Ok(None);
        }
        Self::from_value(raw).map(Some)
    }

    pub fn has_detail(&self) -> bool {
        self.regions
            .iter()
            .any(|r| r.detail.is_some_and(|d| d.enabled))
    }

    pub fn resolved_detail_bricks(&self) -> u32 {
        let mut raw = self.detail_bricks.unwrap_or(DEFAULT_DETAIL_BRICKS);
        for r in &self.regions {
            if let Some(d) = r.detail
                && d.enabled
                && let Some(b) = d.bricks
            {
                raw = raw.max(b);
            }
        }
        crate::detail::normalize_bricks(raw)
    }

    pub fn resolved_detail_particles(&self) -> u32 {
        let mut raw = self.detail_particles.unwrap_or(DEFAULT_DETAIL_PARTICLES);
        for r in &self.regions {
            if let Some(d) = r.detail
                && d.enabled
                && let Some(p) = d.particles
            {
                raw = raw.max(p);
            }
        }
        crate::detail::normalize_particles(raw)
    }

    pub fn validate(&self) -> Result<()> {
        if let Some(b) = self.detail_bricks
            && !(MIN_DETAIL_BRICKS..=MAX_DETAIL_BRICKS).contains(&b)
        {
            return Err(format!(
                "fluids.detailBricks must be within {MIN_DETAIL_BRICKS}..={MAX_DETAIL_BRICKS}"
            ));
        }
        if let Some(p) = self.detail_particles
            && !(MIN_DETAIL_PARTICLES..=MAX_DETAIL_PARTICLES).contains(&p)
        {
            return Err(format!(
                "fluids.detailParticles must be within {MIN_DETAIL_PARTICLES}..={MAX_DETAIL_PARTICLES}"
            ));
        }
        if self.materials.len() > MAX_CUSTOM_MATERIALS {
            return Err(format!(
                "fluids.materials supports at most {MAX_CUSTOM_MATERIALS} custom entries"
            ));
        }
        let mut library = stock_materials();
        for (name, ov) in &self.materials {
            if !valid_id(name) {
                return Err(format!("invalid fluids material name {name:?}"));
            }
            let entry = library.entry(name.clone()).or_default();
            entry.apply_override(ov);
            entry.validate()?;
        }
        if self.regions.len() > MAX_REGIONS {
            return Err(format!(
                "fluids supports at most {MAX_REGIONS} regions (found {})",
                self.regions.len()
            ));
        }
        if self.shared_fields.len() > MAX_FIELDS {
            return Err(format!(
                "fluids.sharedFields supports at most {MAX_FIELDS} entries"
            ));
        }
        let mut region_handles = BTreeSet::new();
        let mut detail_shares: Vec<u32> = Vec::new();
        for (idx, r) in self.regions.iter().enumerate() {
            let handle = r.id.to_handle()?;
            if !region_handles.insert(handle) {
                return Err(format!("fluids.regions[{idx}] duplicates region handle {handle}"));
            }
            r.validate(&library, &self.shared_fields, &mut detail_shares)
                .map_err(|e| format!("fluids.regions[{idx}]: {e}"))?;
        }
        Ok(())
    }

    /// Collect structured `world::Issue` items for project validation (`SimPlugin::validate_project`
    /// and `AuthorPlugin::validate_project`).
    pub fn validate_project_issues(project: &Project) -> Vec<Issue> {
        let mut issues = Vec::new();
        let mut cfg_regions = 0usize;
        if let Some(raw) = project.game.plugin_configs.get("fluids") {
            match Self::from_value(raw) {
                Ok(cfg) => {
                    cfg_regions = cfg.regions.len();
                    if let Err(msg) = cfg.validate() {
                        issues.push(Issue {
                            rule: "fluids.config".into(),
                            path: "game.pluginConfigs.fluids".into(),
                            message: msg,
                        });
                    }
                    // Verify optional entity targets exist in project scene when specified.
                    for (ri, r) in cfg.regions.iter().enumerate() {
                        for (si, s) in r.emitters.iter().enumerate() {
                            if let Some(t) = &s.target
                                && project.by_id(t).is_none()
                            {
                                issues.push(Issue {
                                    rule: "fluids.target".into(),
                                    path: format!("game.pluginConfigs.fluids.regions[{ri}].emitters[{si}].target"),
                                    message: format!("unknown target entity {t}"),
                                });
                            }
                        }
                        for (si, s) in r.drains.iter().enumerate() {
                            if let Some(t) = &s.target
                                && project.by_id(t).is_none()
                            {
                                issues.push(Issue {
                                    rule: "fluids.target".into(),
                                    path: format!("game.pluginConfigs.fluids.regions[{ri}].drains[{si}].target"),
                                    message: format!("unknown target entity {t}"),
                                });
                            }
                        }
                        for (ci, c) in r.colliders.iter().enumerate() {
                            if let Some(t) = &c.target
                                && project.by_id(t).is_none()
                            {
                                issues.push(Issue {
                                    rule: "fluids.target".into(),
                                    path: format!("game.pluginConfigs.fluids.regions[{ri}].colliders[{ci}].target"),
                                    message: format!("unknown target entity {t}"),
                                });
                            }
                        }
                        for (wi, w) in r.watchers.iter().enumerate() {
                            if let Some(t) = &w.target
                                && project.by_id(t).is_none()
                            {
                                issues.push(Issue {
                                    rule: "fluids.target".into(),
                                    path: format!("game.pluginConfigs.fluids.regions[{ri}].watchers[{wi}].target"),
                                    message: format!("unknown target entity {t}"),
                                });
                            }
                        }
                    }
                }
                Err(msg) => {
                    if !matches!(raw, Value::Bool(false)) {
                        issues.push(Issue {
                            rule: "fluids.config".into(),
                            path: "game.pluginConfigs.fluids".into(),
                            message: msg,
                        });
                    }
                }
            }
        }

        let mut domain_entities = 0usize;
        for entity in &project.scene.entities {
            if let Some(val) = read_entity_component_raw(entity, "Domain") {
                domain_entities += 1;
                match world::parse_json_value::<FluidDomainComponent>(val) {
                    Ok(c) => {
                        if let Err(msg) = c.validate() {
                            issues.push(Issue {
                                rule: "fluids.domain".into(),
                                path: format!("scene.entities.{}.components.PluginData.fluids.Domain", entity.id),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "fluids.domain".into(),
                        path: format!("scene.entities.{}.components.PluginData.fluids.Domain", entity.id),
                        message: format!("invalid fluids.Domain: {e}"),
                    }),
                }
            }
            if let Some(val) = read_entity_component_raw(entity, "Emitter") {
                match world::parse_json_value::<FluidEmitterComponent>(val) {
                    Ok(c) => {
                        if let Err(msg) = c.validate() {
                            issues.push(Issue {
                                rule: "fluids.emitter".into(),
                                path: format!("scene.entities.{}.components.PluginData.fluids.Emitter", entity.id),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "fluids.emitter".into(),
                        path: format!("scene.entities.{}.components.PluginData.fluids.Emitter", entity.id),
                        message: format!("invalid fluids.Emitter: {e}"),
                    }),
                }
            }
            if let Some(val) = read_entity_component_raw(entity, "Collider") {
                match world::parse_json_value::<FluidColliderComponent>(val) {
                    Ok(c) => {
                        if let Err(msg) = c.validate() {
                            issues.push(Issue {
                                rule: "fluids.collider".into(),
                                path: format!("scene.entities.{}.components.PluginData.fluids.Collider", entity.id),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "fluids.collider".into(),
                        path: format!("scene.entities.{}.components.PluginData.fluids.Collider", entity.id),
                        message: format!("invalid fluids.Collider: {e}"),
                    }),
                }
            }
            if let Some(val) = read_entity_component_raw(entity, "Field") {
                match world::parse_json_value::<FluidFieldComponent>(val) {
                    Ok(c) => {
                        if let Err(msg) = c.validate() {
                            issues.push(Issue {
                                rule: "fluids.field".into(),
                                path: format!("scene.entities.{}.components.PluginData.fluids.Field", entity.id),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "fluids.field".into(),
                        path: format!("scene.entities.{}.components.PluginData.fluids.Field", entity.id),
                        message: format!("invalid fluids.Field: {e}"),
                    }),
                }
            }
            if let Some(val) = read_entity_component_raw(entity, "Watcher") {
                match world::parse_json_value::<FluidWatcherComponent>(val) {
                    Ok(c) => {
                        if let Err(msg) = c.validate() {
                            issues.push(Issue {
                                rule: "fluids.watcher".into(),
                                path: format!("scene.entities.{}.components.PluginData.fluids.Watcher", entity.id),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "fluids.watcher".into(),
                        path: format!("scene.entities.{}.components.PluginData.fluids.Watcher", entity.id),
                        message: format!("invalid fluids.Watcher: {e}"),
                    }),
                }
            }
        }
        if cfg_regions + domain_entities > MAX_REGIONS {
            issues.push(Issue {
                rule: "fluids.capacity".into(),
                path: "scene.entities".into(),
                message: format!(
                    "fluids supports at most {MAX_REGIONS} combined config + entity regions (found {})",
                    cfg_regions + domain_entities
                ),
            });
        }
        issues
    }
}

impl RegionConfig {
    pub fn validate(
        &self,
        library: &BTreeMap<String, MaterialProps>,
        shared_fields: &[FieldConfig],
        detail_shares: &mut Vec<u32>,
    ) -> Result<()> {
        let solver = self.solver.to_code()?;
        let mode = self.mode.to_code()?;
        let _handle = self.id.to_handle()?;
        let _mat_handle = self.material.to_handle()?;
        if let Some(mat_name) = self.material.name()
            && !library.contains_key(mat_name)
        {
            return Err(format!("unknown material {mat_name:?}"));
        }
        if let Some(ov) = &self.response {
            let mut m = self
                .material
                .name()
                .and_then(|n| library.get(n))
                .copied()
                .unwrap_or_default();
            m.apply_override(ov);
            m.validate()?;
        }
        if !self
            .size
            .iter()
            .all(|v| v.is_finite() && (0.01..=1000.0).contains(v))
        {
            return Err("size must be finite within [0.01, 1000] m".into());
        }
        if !valid_point(self.center) {
            return Err("center out of ±10000 m bounds".into());
        }
        if !check_yaw_quat(self.rotation) {
            return Err("rotation must be a normalized yaw quaternion".into());
        }
        let planar = solver == SOLVER_GAS2D || solver == SOLVER_FLIP2D;
        let mut cells = 1usize;
        let mut min_dx = f32::MAX;
        for k in 0..3 {
            let n = self.resolution[k] as usize;
            let flat = (planar && k == 2) || (solver == SOLVER_SHALLOW && k == 1);
            if n == 0 || n > MAX_RESOLUTION_AXIS || (flat && n != 1) || (!flat && n < 2) {
                return Err(format!(
                    "resolution[{k}]={n} disagrees with solver {}",
                    solver_name(solver)
                ));
            }
            cells = cells.saturating_mul(n);
            let dx = self.size[k] / n as f32;
            if !flat {
                min_dx = min_dx.min(dx);
            }
        }
        if cells > MAX_CELLS {
            return Err(format!("resolution requests {cells} cells, limit {MAX_CELLS}"));
        }
        let particles = self.particles as usize;
        if particles > MAX_PARCELS || (solver >= SOLVER_FLIP2D) != (particles > 0) {
            return Err(format!(
                "particles must be 1..={MAX_PARCELS} for FLIP and 0 otherwise"
            ));
        }
        if !(1..=16).contains(&self.iterations)
            || !(1..=12).contains(&self.interval)
            || !(1..=8).contains(&self.max_substeps)
            || !self.max_speed.is_finite()
            || !(0.001..=1000.0).contains(&self.max_speed)
        {
            return Err("iterations, interval, maxSubsteps, or maxSpeed out of range".into());
        }
        let avail = if mode == MODE_VISUAL {
            0
        } else {
            solver_channels(solver)
        };
        if self.required & !avail != 0 {
            return Err(format!("required channels exceed mask {avail}"));
        }
        let ratio = self.max_speed * self.interval as f32 / (60.0 * min_dx * 0.8);
        let substeps = (ratio as u32 + u32::from(ratio > ratio as u32 as f32)).max(1);
        if substeps > self.max_substeps {
            return Err(format!(
                "Courant condition requires {substeps} substeps (maxSubsteps={})",
                self.max_substeps
            ));
        }
        if self.open_faces > 63
            || (planar && self.open_faces & 48 != 0)
            || (solver == SOLVER_SHALLOW && self.open_faces & 12 != 0)
        {
            return Err("openFaces opens an invalid or out-of-plane face".into());
        }
        if self.terrain && solver != SOLVER_SHALLOW {
            return Err("terrain requires shallow solver".into());
        }
        if !self
            .slope
            .iter()
            .all(|v| v.is_finite() && (-4.0..=4.0).contains(v))
            || !self
                .gravity
                .iter()
                .all(|v| v.is_finite() && (-30.0..=30.0).contains(v))
            || !self.initial_concentration.is_finite()
            || !(0.0..=1.0).contains(&self.initial_concentration)
            || !self.initial_heat.is_finite()
            || !(0.0..=1.0).contains(&self.initial_heat)
            || !self.initial_volume.is_finite()
            || !(0.0..=1.0e8).contains(&self.initial_volume)
        {
            return Err("slope, gravity, or initial fill out of valid range".into());
        }
        if self.return_ticks > 0
            && (solver < SOLVER_FLIP2D || self.interval != 1 || self.return_ticks > self.particles)
        {
            return Err("returnTicks requires full-rate FLIP with particles >= returnTicks".into());
        }
        let area = self.size[0] * self.size[2];
        if self.initial_volume > 0.0
            && (solver < SOLVER_SHALLOW
                || (solver >= SOLVER_FLIP2D && self.return_ticks == 0)
                || self.initial_volume / area > self.size[1])
        {
            return Err("initialVolume requires sufficient shallow or delayed-FLIP capacity".into());
        }
        if let Some(rad) = &self.radiator {
            rad.validate()?;
            if solver >= SOLVER_SHALLOW || mode != MODE_COMBINED {
                return Err("radiator requires gas2d or gas3d in combined mode".into());
            }
        }
        if let Some(det) = &self.detail {
            det.validate()?;
            if det.enabled {
                if !matches!(solver, SOLVER_GAS3D | SOLVER_SHALLOW | SOLVER_FLIP3D)
                    || mode == MODE_GAMEPLAY
                {
                    return Err(
                        "detail requires gas3d, shallow, or flip3d in visual or combined mode"
                            .into(),
                    );
                }
                if detail_shares.len() >= MAX_DETAIL_SLOTS {
                    return Err(format!(
                        "at most {MAX_DETAIL_SLOTS} detailed regions are supported"
                    ));
                }
                detail_shares.push(det.share);
            }
        }
        if self.emitters.len() + self.drains.len() > MAX_SOURCES {
            return Err(format!(
                "emitters + drains exceed limit {MAX_SOURCES}"
            ));
        }
        if self.colliders.len() > MAX_COLLIDERS {
            return Err(format!("colliders exceed limit {MAX_COLLIDERS}"));
        }
        if self.fields.len() + shared_fields.len() > MAX_FIELDS {
            return Err(format!(
                "fields + sharedFields exceed limit {MAX_FIELDS}"
            ));
        }
        if self.watchers.len() > MAX_SENSORS {
            return Err(format!("watchers exceed limit {MAX_SENSORS}"));
        }
        for s in self.emitters.iter().chain(&self.drains) {
            if let Some(n) = &s.nozzle {
                n.validate()?;
            }
        }
        Ok(())
    }
}

/// Read a fluids component from `plugin_data["fluids.<Name>"]`.
pub fn read_entity_component_raw<'a>(
    entity: &'a world::Entity,
    short_name: &str,
) -> Option<&'a Value> {
    let key = format!("fluids.{short_name}");
    entity.components.plugin_data.get(&key)
}

/// Collect structured `world::Issue` items for project validation (`SimPlugin::validate_project`
/// and `AuthorPlugin::validate_project`).
pub fn validate_project_issues(project: &Project) -> Vec<Issue> {
    FluidsConfig::validate_project_issues(project)
}

/// Returns `true` if `project` configures `fluids` or attaches any `fluids.*` entity component.
pub fn project_uses_fluids(project: &Project) -> bool {
    let configured = project
        .game
        .plugin_configs
        .get("fluids")
        .is_some_and(|v| {
            !matches!(v, Value::Bool(false))
                && !matches!(v, Value::Object(m) if m.get("enabled") == Some(&Value::Bool(false)))
        });
    if configured {
        return true;
    }
    project.scene.entities.iter().any(|e| {
        ["Domain", "Emitter", "Collider", "Field", "Watcher"]
            .iter()
            .any(|c| read_entity_component_raw(e, c).is_some())
    })
}

// ============================================================================
// Entity Components (#[derive(PluginComponent)])
// ============================================================================

/// Entity-attached local fluid simulation domain (`PluginData["fluids.Domain"]`).
/// The entity's height counts from the ground below it, as everywhere. `center` in
/// `pluginConfigs.fluids.regions` and in `create` is a world position.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "fluids.Domain",
    summary = "Local deterministic gas, shallow water, or FLIP liquid region centered on its entity, whose y counts from the ground below it."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct FluidDomainComponent {
    /// Stable nonzero 24-bit region handle (0 auto-derives FNV-1a from entity ID).
    #[pe(min = 0, max = 16777215)]
    pub region: u32,
    /// Solver code: 1=gas2d, 2=gas3d, 3=shallow, 4=flip2d, 5=flip3d.
    #[pe(min = 1, max = 5)]
    pub solver: u32,
    /// Mode code: 1=visual, 2=gameplay, 3=combined.
    #[pe(min = 1, max = 3)]
    pub mode: u32,
    /// Stock material name (e.g. "water", "fire", "smoke", "mud", "lava").
    pub material: String,
    /// Box extents in metres `[x, y, z]`.
    #[pe(min = 0.01, max = 1000.0)]
    pub size: [f32; 3],
    /// Grid cells `[nx, ny, nz]` (collapsed axis must be 1).
    #[pe(min = 1, max = 512)]
    pub resolution: [u32; 3],
    /// FLIP parcel capacity (1..=1048576 for FLIP, 0 otherwise).
    #[pe(min = 0, max = 1048576)]
    pub particles: u32,
    /// Pressure iterations per substep.
    #[pe(min = 1, max = 16)]
    pub iterations: u32,
    /// Fixed 60 Hz tick interval between simulation updates.
    #[pe(min = 1, max = 12)]
    pub interval: u32,
    /// Maximum Courant substeps per update.
    #[pe(min = 1, max = 8)]
    pub max_substeps: u32,
    /// Speed clamp in m/s used for Courant substep planning.
    #[pe(min = 0.001, max = 1000.0)]
    pub max_speed: f32,
    /// 6-bit open boundary mask (-X, +X, -Y, +Y, -Z, +Z).
    #[pe(min = 0, max = 63)]
    pub open_faces: u32,
    /// Sample scene terrain as the shallow-water bed.
    pub terrain: bool,
    /// Analytic bed slope `[sx, 0, sz]` when `terrain` is false.
    #[pe(min = -4.0, max = 4.0)]
    pub slope: [f32; 3],
    /// Initial liquid volume in m³.
    #[pe(min = 0.0, max = 100000000.0)]
    pub initial_volume: f32,
    /// Delayed FLIP circulation return delay in ticks.
    #[pe(min = 0, max = 1000000)]
    pub return_ticks: u32,
    /// Initial gas tracer concentration `[0, 1]`.
    #[pe(min = 0.0, max = 1.0)]
    pub initial_concentration: f32,
    /// Initial normalized heat `[0, 1]`.
    #[pe(min = 0.0, max = 1.0)]
    pub initial_heat: f32,
    /// World gravity vector in m/s².
    #[pe(min = -30.0, max = 30.0)]
    pub gravity: [f32; 3],
    /// Deterministic RNG seed.
    pub seed: u32,
    /// Optional optical/physical material property overrides.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response: Option<MaterialOverride>,
    /// Optional thermal blackbody light radiator (`LightFeed`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub radiator: Option<RadiatorConfig>,
    /// Optional presentation-only detailed 3D GPU fire/smoke/water/mud solver settings.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<DetailConfig>,
}

impl Default for FluidDomainComponent {
    fn default() -> Self {
        Self {
            region: 0,
            solver: SOLVER_SHALLOW,
            mode: MODE_COMBINED,
            material: "water".into(),
            size: default_size(),
            resolution: default_resolution(),
            particles: 0,
            iterations: default_iterations(),
            interval: default_interval(),
            max_substeps: default_max_substeps(),
            max_speed: default_max_speed(),
            open_faces: 0,
            terrain: false,
            slope: [0.0; 3],
            initial_volume: 0.0,
            return_ticks: 0,
            initial_concentration: 0.0,
            initial_heat: 0.0,
            gravity: default_gravity(),
            seed: 0,
            response: None,
            radiator: None,
            detail: None,
        }
    }
}

impl FluidDomainComponent {
    pub fn to_region_config(&self, entity_id: &str, center: [f32; 3], rotation: [f32; 4]) -> RegionConfig {
        let id = if self.region != 0 {
            IdSpec::Num(self.region)
        } else {
            IdSpec::Name(entity_id.to_string())
        };
        RegionConfig {
            id,
            solver: SolverSpec::Code(self.solver),
            mode: ModeSpec::Code(self.mode),
            material: IdSpec::Name(self.material.clone()),
            size: self.size,
            resolution: self.resolution,
            center,
            rotation,
            particles: self.particles,
            iterations: self.iterations,
            interval: self.interval,
            max_substeps: self.max_substeps,
            max_speed: self.max_speed,
            required: 0,
            seed: self.seed,
            open_faces: self.open_faces,
            terrain: self.terrain,
            slope: self.slope,
            initial_volume: self.initial_volume,
            return_ticks: self.return_ticks,
            initial_concentration: self.initial_concentration,
            initial_heat: self.initial_heat,
            gravity: self.gravity,
            response: self.response,
            radiator: self.radiator,
            detail: self.detail,
            requires: Vec::new(),
            emitters: Vec::new(),
            drains: Vec::new(),
            colliders: Vec::new(),
            fields: Vec::new(),
            watchers: Vec::new(),
        }
    }

    pub fn validate(&self) -> Result<()> {
        let lib = stock_materials();
        let cfg = self.to_region_config("domain", [0.0; 3], IDENTITY_Q);
        let mut shares = Vec::new();
        cfg.validate(&lib, &[], &mut shares)
    }
}

/// Entity-attached fluid emitter or drain (`PluginData["fluids.Emitter"]`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "fluids.Emitter",
    summary = "Fluid emitter or drain following its owning entity Transform/Body."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct FluidEmitterComponent {
    /// Target fluid region handle (1..=16777215).
    #[pe(min = 1, max = 16777215)]
    pub region: u32,
    /// Stable input handle (0 auto-derives FNV-1a from entity ID).
    #[pe(min = 0, max = 16777215)]
    pub id: u32,
    /// Set true to act as a drain sink rather than an emitter.
    pub drain: bool,
    /// Shape code: 1=point, 2=box, 3=footprint, 4=moving socket.
    #[pe(min = 1, max = 4)]
    pub shape: u32,
    /// Local offset from entity Transform in metres.
    #[pe(min = -10000.0, max = 10000.0)]
    pub center: [f32; 3],
    /// Box half extents in metres.
    #[pe(min = 0.001, max = 10000.0)]
    pub half: [f32; 3],
    /// Local orientation quaternion `[x, y, z, w]`.
    #[pe(min = -1.0, max = 1.0)]
    pub rotation: [f32; 4],
    /// Emission velocity in m/s.
    #[pe(min = -120.0, max = 120.0)]
    pub velocity: [f32; 3],
    /// Volumetric flow rate in m³/s.
    #[pe(min = 0.0, max = 10000.0)]
    pub flow_m3s: f32,
    /// Normalized injected heat `[0, 1]`.
    #[pe(min = 0.0, max = 1.0)]
    pub heat: f32,
    /// Normalized injected tracer concentration `[0, 1]`.
    #[pe(min = 0.0, max = 1.0)]
    pub concentration: f32,
    /// Inclusive start tick.
    pub start: u32,
    /// Inclusive end tick (0 = unbounded).
    pub end: u32,
    /// Linear ramp duration in ticks.
    pub ramp_ticks: u32,
    /// Pulse period in ticks (0 = continuous).
    pub pulse_ticks: u32,
    /// Pulse duty cycle `[0, 1]`.
    #[pe(min = 0.0, max = 1.0)]
    pub duty: f32,
    /// Deterministic jitter seed.
    pub seed: u32,
    /// Supply policy: 0=external, 1=delayed reservoir.
    #[pe(min = 0, max = 1)]
    pub supply: u32,
    /// Optional detailed-layer nozzle geometry override.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nozzle: Option<NozzleConfig>,
}

impl Default for FluidEmitterComponent {
    fn default() -> Self {
        Self {
            region: 1,
            id: 0,
            drain: false,
            shape: 1,
            center: [0.0; 3],
            half: default_half(),
            rotation: default_quat(),
            velocity: [0.0; 3],
            flow_m3s: 0.0,
            heat: 0.0,
            concentration: 1.0,
            start: 0,
            end: 0,
            ramp_ticks: 0,
            pulse_ticks: 0,
            duty: 1.0,
            seed: 0,
            supply: 0,
            nozzle: None,
        }
    }
}

impl FluidEmitterComponent {
    pub fn validate(&self) -> Result<()> {
        if !(1..=16_777_215).contains(&self.region)
            || self.id > 16_777_215
            || !(1..=4).contains(&self.shape)
            || !valid_point(self.center)
            || !valid_extents(self.half)
            || !check_unit_quat(self.rotation)
            || !valid_velocity(self.velocity)
            || !self.flow_m3s.is_finite()
            || !(0.0..=10_000.0).contains(&self.flow_m3s)
            || !self.heat.is_finite()
            || !(0.0..=1.0).contains(&self.heat)
            || !self.concentration.is_finite()
            || !(0.0..=1.0).contains(&self.concentration)
            || !self.duty.is_finite()
            || !(0.0..=1.0).contains(&self.duty)
            || self.supply > 1
            || (self.end != 0 && self.end < self.start)
        {
            return Err("fluids.Emitter parameter out of valid range".into());
        }
        if let Some(n) = &self.nozzle {
            n.validate()?;
        }
        Ok(())
    }
}

/// Entity-attached fluid solid collider proxy (`PluginData["fluids.Collider"]`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "fluids.Collider",
    summary = "Fluid solid obstacle proxy bound to its owning entity Transform or Body."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct FluidColliderComponent {
    /// Target fluid region handle (1..=16777215).
    #[pe(min = 1, max = 16777215)]
    pub region: u32,
    /// Stable input handle (0 auto-derives FNV-1a from entity ID).
    #[pe(min = 0, max = 16777215)]
    pub id: u32,
    /// Shape code: 1=box, 2=sphere (radius=half[0]), 3=auto from Body collider.
    #[pe(min = 1, max = 3)]
    pub shape: u32,
    /// Local offset in metres.
    #[pe(min = -10000.0, max = 10000.0)]
    pub center: [f32; 3],
    /// Box half extents or sphere radius (`half[0]`) in metres.
    #[pe(min = 0.001, max = 10000.0)]
    pub half: [f32; 3],
    /// Local orientation quaternion `[x, y, z, w]`.
    #[pe(min = -1.0, max = 1.0)]
    pub rotation: [f32; 4],
    /// Prescribed linear velocity in m/s when no physics Body is attached.
    #[pe(min = -120.0, max = 120.0)]
    pub velocity: [f32; 3],
}

impl Default for FluidColliderComponent {
    fn default() -> Self {
        Self {
            region: 1,
            id: 0,
            shape: 1,
            center: [0.0; 3],
            half: default_half(),
            rotation: default_quat(),
            velocity: [0.0; 3],
        }
    }
}

impl FluidColliderComponent {
    pub fn validate(&self) -> Result<()> {
        if !(1..=16_777_215).contains(&self.region)
            || self.id > 16_777_215
            || !(1..=3).contains(&self.shape)
            || !valid_point(self.center)
            || !valid_extents(self.half)
            || !check_unit_quat(self.rotation)
            || !valid_velocity(self.velocity)
        {
            return Err("fluids.Collider parameter out of valid range".into());
        }
        Ok(())
    }
}

/// Entity-attached ellipsoidal force/thermal/tracer field (`PluginData["fluids.Field"]`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "fluids.Field",
    summary = "Ellipsoidal velocity, swirl, turbulence, drag, heat, density, or custom angular field."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct FluidFieldComponent {
    /// Target fluid region handle (1..=16777215).
    #[pe(min = 1, max = 16777215)]
    pub region: u32,
    /// Stable field handle (0 auto-derives FNV-1a from entity ID).
    #[pe(min = 0, max = 16777215)]
    pub id: u32,
    /// Field kind (1..=9: relax, radial, swirl, turbulence, vector, drag, heat, density, custom).
    #[pe(min = 1, max = 9)]
    pub kind: u32,
    /// Operation: 1=add, 2=replace.
    #[pe(min = 1, max = 2)]
    pub operation: u32,
    /// Ascending priority order (ties broken by id).
    #[pe(min = 0, max = 65535)]
    pub priority: u32,
    /// Inclusive start tick.
    pub start: u32,
    /// Inclusive end tick (0 = unbounded).
    pub end: u32,
    /// Local offset from entity Transform in metres.
    #[pe(min = -10000.0, max = 10000.0)]
    pub center: [f32; 3],
    /// Ellipsoid half-axes in metres.
    #[pe(min = 0.001, max = 10000.0)]
    pub half: [f32; 3],
    /// Swirl or custom angular axis.
    #[pe(min = -1.0, max = 1.0)]
    pub axis: [f32; 3],
    /// Target velocity or vector acceleration in m/s or m/s².
    #[pe(min = -120.0, max = 120.0)]
    pub vector: [f32; 3],
    /// Field strength multiplier.
    #[pe(min = -120.0, max = 120.0)]
    pub strength: f32,
    /// Radial falloff coefficient in `(1 - r2) / (1 + falloff * r2)`.
    #[pe(min = 0.0, max = 12.0)]
    pub falloff: f32,
}

impl Default for FluidFieldComponent {
    fn default() -> Self {
        Self {
            region: 1,
            id: 0,
            kind: 1,
            operation: 1,
            priority: 0,
            start: 0,
            end: 0,
            center: [0.0; 3],
            half: default_half(),
            axis: default_axis(),
            vector: [0.0; 3],
            strength: 0.0,
            falloff: 1.0,
        }
    }
}

impl FluidFieldComponent {
    pub fn validate(&self) -> Result<()> {
        let axis_len2 = self.axis[0] * self.axis[0]
            + self.axis[1] * self.axis[1]
            + self.axis[2] * self.axis[2];
        if !(1..=16_777_215).contains(&self.region)
            || self.id > 16_777_215
            || !(1..=9).contains(&self.kind)
            || !(1..=2).contains(&self.operation)
            || self.priority > 65_535
            || (self.end != 0 && self.end < self.start)
            || !valid_point(self.center)
            || !valid_extents(self.half)
            || !self.axis.iter().all(|v| v.is_finite() && (-1.0..=1.0).contains(v))
            || axis_len2 < 1e-8
            || !valid_velocity(self.vector)
            || !self.strength.is_finite()
            || !(-120.0..=120.0).contains(&self.strength)
            || !self.falloff.is_finite()
            || !(0.0..=12.0).contains(&self.falloff)
        {
            return Err("fluids.Field parameter out of valid range".into());
        }
        Ok(())
    }
}

/// Entity-attached 3×3×3 liquid contact watcher (`PluginData["fluids.Watcher"]`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "fluids.Watcher",
    summary = "3x3x3 liquid immersion contact sensor bound to its owning entity Transform."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct FluidWatcherComponent {
    /// Target fluid region handle (1..=16777215).
    #[pe(min = 1, max = 16777215)]
    pub region: u32,
    /// Stable watcher handle (0 auto-derives FNV-1a from entity ID).
    #[pe(min = 0, max = 16777215)]
    pub id: u32,
    /// Local offset from entity Transform in metres.
    #[pe(min = -10000.0, max = 10000.0)]
    pub center: [f32; 3],
    /// Sensor box half extents in metres.
    #[pe(min = 0.001, max = 10000.0)]
    pub half: [f32; 3],
    /// Local orientation quaternion `[x, y, z, w]`.
    #[pe(min = -1.0, max = 1.0)]
    pub rotation: [f32; 4],
    /// Hysteresis enter threshold fraction `(exit, 1]`.
    #[pe(min = 0.0, max = 1.0)]
    pub enter: f32,
    /// Hysteresis exit threshold fraction `[0, enter)`.
    #[pe(min = 0.0, max = 1.0)]
    pub exit: f32,
}

impl Default for FluidWatcherComponent {
    fn default() -> Self {
        Self {
            region: 1,
            id: 0,
            center: [0.0; 3],
            half: default_half(),
            rotation: default_quat(),
            enter: default_enter(),
            exit: default_exit(),
        }
    }
}

impl FluidWatcherComponent {
    pub fn validate(&self) -> Result<()> {
        if !(1..=16_777_215).contains(&self.region)
            || self.id > 16_777_215
            || !valid_point(self.center)
            || !valid_extents(self.half)
            || !check_unit_quat(self.rotation)
            || !self.enter.is_finite()
            || !(0.0..=1.0).contains(&self.enter)
            || !self.exit.is_finite()
            || !(0.0..=1.0).contains(&self.exit)
            || self.enter <= self.exit
        {
            return Err("fluids.Watcher parameter out of valid range (enter must exceed exit)".into());
        }
        Ok(())
    }
}
