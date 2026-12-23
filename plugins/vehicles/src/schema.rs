//! Unified schema for `pe-vehicles`: project config (`game.pluginConfigs["vehicles"]`),
//! surface grip tables, fluid/wind coupling, budgets, and all 6 entity components
//! (`vehicles.Vehicle`, `vehicles.Ground`, `vehicles.Drive`, `vehicles.Parts`,
//! `vehicles.Road`, `vehicles.Mass`).
//!
//! Coordinate convention: body-local XYZ metres, +X right, +Y up, -Z forward.
//! Positive steering turns right. Times are seconds at 60 Hz, forces N, torques N·m,
//! power kW, angles rad, angular speeds rad/s unless explicitly named RPM.

use crate::math::{Q, V, sqrt_f32};
use pe_macros::PluginComponent;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use world::{Issue, Project, Result, valid_id};

pub const N: usize = 12;
pub const MAX_AXLES: usize = N / 2;
pub const MAX_GEARS: usize = 8;
pub const MAX_EVENTS: usize = 16;
pub const MAX_FLEET_BATCH: usize = 64;

pub const DEFAULT_MAX_VEHICLES: usize = 64;
pub const DEFAULT_MAX_PROBES: usize = 512;
pub const DEFAULT_MAX_FUEL: u64 = 10_000_000;

/// Part kinds for `PartsComponent::kind`.
pub mod part_kind {
    pub const NONE: u32 = 0;
    pub const THRUSTER: u32 = 1;
    pub const WING: u32 = 2;
    pub const AIR_PROP: u32 = 3;
    pub const SCREW: u32 = 4;
    pub const RUDDER: u32 = 5;
    pub const HOVER: u32 = 6;
}

/// Medium provider codes for `setMedium` and `part`/`wheel` telemetry.
pub mod medium_provider {
    pub const FALLBACK: u32 = 0;
    pub const PROJECT: u32 = 1;
    pub const ATMOSPHERE: u32 = 2;
    pub const WATER: u32 = 3;
    pub const OCEAN: u32 = 4;
    pub const VACUUM: u32 = 5;
}

/// Vehicle event codes emitted into the 16-entry ring buffer.
pub mod event_kind {
    pub const TOUCHDOWN: u32 = 1;
    pub const CONTACT_LOST: u32 = 2;
    pub const GEAR_COMMITTED: u32 = 3;
    pub const DETACHED: u32 = 4;
    pub const ACTIVATED: u32 = 5;
    pub const OWNER_CHANGED: u32 = 6;
}

/// Part diagnostic limit bitflags (`PartsRuntime::limit`).
pub mod part_limit {
    pub const MISSING_MEDIUM: u32 = 1;
    pub const DRY: u32 = 2;
    pub const CAPPED: u32 = 4;
    pub const STALL: u32 = 8;
    pub const DETACHED: u32 = 16;
    pub const EXPIRED: u32 = 32;
    pub const NO_SUPPORT: u32 = 64;
    pub const NO_REACTION: u32 = 128;
    pub const INACTIVE: u32 = 256;
}

/// Wheel contact limit bitflags (`GroundRuntime::contact_limit`).
pub mod wheel_limit {
    pub const INACTIVE: u32 = 1;
    pub const NO_REACTION: u32 = 2;
}

// ============================================================================
// Project-Level Config (`game.pluginConfigs["vehicles"]`)
// ============================================================================

/// Configurable runtime budgets (lifts the legacy Wasm 16-vehicle cap).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct VehiclesBudgets {
    pub max_vehicles: usize,
    pub max_wheels: usize,
    pub max_parts: usize,
    pub max_probes: usize,
    pub max_fuel: u64,
}

impl Default for VehiclesBudgets {
    fn default() -> Self {
        Self {
            max_vehicles: DEFAULT_MAX_VEHICLES,
            max_wheels: N,
            max_parts: N,
            max_probes: DEFAULT_MAX_PROBES,
            max_fuel: DEFAULT_MAX_FUEL,
        }
    }
}

impl VehiclesBudgets {
    pub fn validate(&self) -> Result<()> {
        if !(1..=4096).contains(&self.max_vehicles) {
            return Err("vehicles.budgets.maxVehicles must be within [1, 4096]".into());
        }
        if !(1..=N).contains(&self.max_wheels) {
            return Err(format!("vehicles.budgets.maxWheels must be within [1, {N}]"));
        }
        if !(1..=N).contains(&self.max_parts) {
            return Err(format!("vehicles.budgets.maxParts must be within [1, {N}]"));
        }
        if !(1..=32768).contains(&self.max_probes) {
            return Err("vehicles.budgets.maxProbes must be within [1, 32768]".into());
        }
        if !(100_000..=1_000_000_000).contains(&self.max_fuel) {
            return Err("vehicles.budgets.maxFuel must be within [100000, 1000000000]".into());
        }
        Ok(())
    }
}

/// Surface material grip & rolling resistance override indexed by `Hit::surface` name.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct SurfaceGrip {
    pub grip: f32,
    pub rolling: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wet_loss: Option<f32>,
    pub material: u32,
}

impl Default for SurfaceGrip {
    fn default() -> Self {
        Self {
            grip: 1.0,
            rolling: 0.015,
            wet_loss: None,
            material: 0,
        }
    }
}

impl SurfaceGrip {
    pub fn validate(&self, name: &str) -> Result<()> {
        if !self.grip.is_finite() || !(0.0..=4.0).contains(&self.grip) {
            return Err(format!("vehicles.surfaces.{name}.grip must be in [0, 4]"));
        }
        if !self.rolling.is_finite() || !(0.0..=1.0).contains(&self.rolling) {
            return Err(format!("vehicles.surfaces.{name}.rolling must be in [0, 1]"));
        }
        if let Some(wl) = self.wet_loss
            && (!wl.is_finite() || !(0.0..=1.0).contains(&wl))
        {
            return Err(format!("vehicles.surfaces.{name}.wetLoss must be in [0, 1]"));
        }
        Ok(())
    }
}

/// Native `WaterField` coupling settings for marine parts, wading tires, and hulls.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct WaterCouplingConfig {
    /// Automatically query `WaterField` for marine screws and rudders when no explicit
    /// `setMedium` sample is fresh.
    pub auto_water_parts: bool,
    /// Hydrodynamic drag scale applied to wheels wading through water (`0` disables).
    pub wheel_water_drag: f32,
    /// Automatically increase wheel surface wetness when submerged in `WaterField`.
    pub wheel_water_wetness: bool,
    /// Optional quadratic hydrodynamic drag coefficient on the chassis center of mass
    /// when submerged in `WaterField` (`0` disables; keep `0` when using `ocean.Hull`).
    pub chassis_water_drag: f32,
}

impl Default for WaterCouplingConfig {
    fn default() -> Self {
        Self {
            auto_water_parts: true,
            wheel_water_drag: 1.0,
            wheel_water_wetness: true,
            chassis_water_drag: 0.0,
        }
    }
}

impl WaterCouplingConfig {
    pub fn validate(&self) -> Result<()> {
        if !self.wheel_water_drag.is_finite() || !(0.0..=50.0).contains(&self.wheel_water_drag) {
            return Err("vehicles.waterCoupling.wheelWaterDrag must be in [0, 50]".into());
        }
        if !self.chassis_water_drag.is_finite() || !(0.0..=100.0).contains(&self.chassis_water_drag)
        {
            return Err("vehicles.waterCoupling.chassisWaterDrag must be in [0, 100]".into());
        }
        Ok(())
    }
}

/// Native `AtmosphereField` coupling settings for aerodynamic drag, wings, and tire wetness.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct WindCouplingConfig {
    /// Automatically query `AtmosphereField` (falling back to `Stage.weather` + volumes)
    /// when no explicit `setMedium` wind sample is fresh.
    pub auto_atmosphere: bool,
    /// Scalar multiplier on atmospheric wind velocity (`1.0` = physical SI).
    pub wind_scale: f32,
}

impl Default for WindCouplingConfig {
    fn default() -> Self {
        Self {
            auto_atmosphere: true,
            wind_scale: 1.0,
        }
    }
}

impl WindCouplingConfig {
    pub fn validate(&self) -> Result<()> {
        if !self.wind_scale.is_finite() || !(0.0..=10.0).contains(&self.wind_scale) {
            return Err("vehicles.windCoupling.windScale must be in [0, 10]".into());
        }
        Ok(())
    }
}

/// Inline config-level vehicle binding (alternative or override to entity `PluginData`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct VehicleDefinition {
    pub vehicle: VehicleComponent,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ground: Option<GroundComponent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub drive: Option<DriveComponent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parts: Option<PartsComponent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mass: Option<MassComponent>,
}

impl VehicleDefinition {
    pub fn validate(&self, id: &str) -> Result<()> {
        self.vehicle
            .validate()
            .map_err(|e| format!("vehicles.vehicles.{id}.vehicle: {e}"))?;
        if let Some(g) = &self.ground {
            g.validate(self.vehicle.count as usize)
                .map_err(|e| format!("vehicles.vehicles.{id}.ground: {e}"))?;
        }
        if let Some(d) = &self.drive {
            d.validate()
                .map_err(|e| format!("vehicles.vehicles.{id}.drive: {e}"))?;
        }
        if let Some(p) = &self.parts {
            p.validate()
                .map_err(|e| format!("vehicles.vehicles.{id}.parts: {e}"))?;
        }
        if let Some(m) = &self.mass {
            m.validate(id)
                .map_err(|e| format!("vehicles.vehicles.{id}.mass: {e}"))?;
        }
        Ok(())
    }
}

fn default_true() -> bool {
    true
}

/// Project-level configuration stored under `game.pluginConfigs["vehicles"]`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct VehiclesConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub budgets: VehiclesBudgets,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub surfaces: BTreeMap<String, SurfaceGrip>,
    pub water_coupling: WaterCouplingConfig,
    pub wind_coupling: WindCouplingConfig,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub vehicles: BTreeMap<String, VehicleDefinition>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub roads: BTreeMap<String, RoadComponent>,
}

impl Default for VehiclesConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            budgets: VehiclesBudgets::default(),
            surfaces: BTreeMap::new(),
            water_coupling: WaterCouplingConfig::default(),
            wind_coupling: WindCouplingConfig::default(),
            vehicles: BTreeMap::new(),
            roads: BTreeMap::new(),
        }
    }
}

impl VehiclesConfig {
    pub fn from_value(value: &Value) -> Result<Self> {
        match value {
            Value::Null | Value::Bool(true) => Ok(Self::default()),
            Value::Bool(false) => Err("vehicles plugin is explicitly disabled".into()),
            other => world::parse_json_value::<Self>(other)
                .map_err(|e| format!("invalid vehicles plugin config: {e}")),
        }
    }

    pub fn from_project(project: &Project) -> Result<Option<Self>> {
        let Some(raw) = project.game.plugin_configs.get("vehicles") else {
            return Ok(None);
        };
        if matches!(raw, Value::Bool(false)) {
            return Ok(None);
        }
        let cfg = Self::from_value(raw)?;
        if !cfg.enabled {
            return Ok(None);
        }
        Ok(Some(cfg))
    }

    pub fn validate(&self) -> Result<()> {
        self.budgets.validate()?;
        self.water_coupling.validate()?;
        self.wind_coupling.validate()?;
        for (name, surf) in &self.surfaces {
            if name.trim().is_empty() || name.len() > 64 {
                return Err(format!("vehicles.surfaces.{name}: invalid surface name"));
            }
            surf.validate(name)?;
        }
        for (id, def) in &self.vehicles {
            if !valid_id(id) {
                return Err(format!("vehicles.vehicles.{id}: invalid entity ID"));
            }
            def.validate(id)?;
        }
        for (id, road) in &self.roads {
            if !valid_id(id) {
                return Err(format!("vehicles.roads.{id}: invalid entity ID"));
            }
            road.validate()
                .map_err(|e| format!("vehicles.roads.{id}: {e}"))?;
        }
        Ok(())
    }

    /// Collect structured `world::Issue` items for project validation (`SimPlugin::validate_project`
    /// and `AuthorPlugin::validate_project`).
    pub fn validate_project_issues(project: &Project) -> Vec<Issue> {
        let mut issues = Vec::new();
        let mut budgets = VehiclesBudgets::default();
        let mut vehicle_ids: BTreeMap<String, (usize, usize)> = BTreeMap::new();

        if let Some(raw) = project.game.plugin_configs.get("vehicles") {
            match Self::from_value(raw) {
                Ok(cfg) => {
                    budgets = cfg.budgets;
                    if let Err(msg) = cfg.validate() {
                        issues.push(Issue {
                            rule: "vehicles.config".into(),
                            path: "game.pluginConfigs.vehicles".into(),
                            message: msg,
                        });
                    }
                    for (id, def) in &cfg.vehicles {
                        let hover = def
                            .parts
                            .as_ref()
                            .map_or(0, |p| p.hover_count());
                        vehicle_ids.insert(id.clone(), (def.vehicle.count as usize, hover));
                    }
                }
                Err(msg) => {
                    if !matches!(raw, Value::Bool(false)) {
                        issues.push(Issue {
                            rule: "vehicles.config".into(),
                            path: "game.pluginConfigs.vehicles".into(),
                            message: msg,
                        });
                    }
                }
            }
        }

        for entity in &project.scene.entities {
            let mut wheel_count = 0usize;
            let mut has_vehicle = false;
            if let Some(raw) = read_entity_component_raw(entity, "Vehicle") {
                has_vehicle = true;
                match world::parse_json_value::<VehicleComponent>(raw) {
                    Ok(c) => {
                        wheel_count = c.count as usize;
                        if let Err(msg) = c.validate() {
                            issues.push(Issue {
                                rule: "vehicles.vehicle".into(),
                                path: format!(
                                    "scene.entities.{}.components.PluginData.vehicles.Vehicle",
                                    entity.id
                                ),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "vehicles.vehicle".into(),
                        path: format!(
                            "scene.entities.{}.components.PluginData.vehicles.Vehicle",
                            entity.id
                        ),
                        message: format!("invalid vehicles.Vehicle: {e}"),
                    }),
                }
            }

            if let Some(raw) = read_entity_component_raw(entity, "Ground") {
                match world::parse_json_value::<GroundComponent>(raw) {
                    Ok(c) => {
                        if let Err(msg) = c.validate(wheel_count) {
                            issues.push(Issue {
                                rule: "vehicles.ground".into(),
                                path: format!(
                                    "scene.entities.{}.components.PluginData.vehicles.Ground",
                                    entity.id
                                ),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "vehicles.ground".into(),
                        path: format!(
                            "scene.entities.{}.components.PluginData.vehicles.Ground",
                            entity.id
                        ),
                        message: format!("invalid vehicles.Ground: {e}"),
                    }),
                }
            }

            if let Some(raw) = read_entity_component_raw(entity, "Drive") {
                match world::parse_json_value::<DriveComponent>(raw) {
                    Ok(c) => {
                        if let Err(msg) = c.validate() {
                            issues.push(Issue {
                                rule: "vehicles.drive".into(),
                                path: format!(
                                    "scene.entities.{}.components.PluginData.vehicles.Drive",
                                    entity.id
                                ),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "vehicles.drive".into(),
                        path: format!(
                            "scene.entities.{}.components.PluginData.vehicles.Drive",
                            entity.id
                        ),
                        message: format!("invalid vehicles.Drive: {e}"),
                    }),
                }
            }

            let mut hover_count = 0usize;
            if let Some(raw) = read_entity_component_raw(entity, "Parts") {
                match world::parse_json_value::<PartsComponent>(raw) {
                    Ok(c) => {
                        hover_count = c.hover_count();
                        if let Err(msg) = c.validate() {
                            issues.push(Issue {
                                rule: "vehicles.parts".into(),
                                path: format!(
                                    "scene.entities.{}.components.PluginData.vehicles.Parts",
                                    entity.id
                                ),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "vehicles.parts".into(),
                        path: format!(
                            "scene.entities.{}.components.PluginData.vehicles.Parts",
                            entity.id
                        ),
                        message: format!("invalid vehicles.Parts: {e}"),
                    }),
                }
            }

            if let Some(raw) = read_entity_component_raw(entity, "Road") {
                match world::parse_json_value::<RoadComponent>(raw) {
                    Ok(c) => {
                        if let Err(msg) = c.validate() {
                            issues.push(Issue {
                                rule: "vehicles.road".into(),
                                path: format!(
                                    "scene.entities.{}.components.PluginData.vehicles.Road",
                                    entity.id
                                ),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "vehicles.road".into(),
                        path: format!(
                            "scene.entities.{}.components.PluginData.vehicles.Road",
                            entity.id
                        ),
                        message: format!("invalid vehicles.Road: {e}"),
                    }),
                }
            }

            if let Some(raw) = read_entity_component_raw(entity, "Mass") {
                match world::parse_json_value::<MassComponent>(raw) {
                    Ok(c) => {
                        if let Err(msg) = c.validate(&entity.id) {
                            issues.push(Issue {
                                rule: "vehicles.mass".into(),
                                path: format!(
                                    "scene.entities.{}.components.PluginData.vehicles.Mass",
                                    entity.id
                                ),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "vehicles.mass".into(),
                        path: format!(
                            "scene.entities.{}.components.PluginData.vehicles.Mass",
                            entity.id
                        ),
                        message: format!("invalid vehicles.Mass: {e}"),
                    }),
                }
            }

            if has_vehicle {
                vehicle_ids.insert(entity.id.clone(), (wheel_count, hover_count));
            }
        }

        if vehicle_ids.len() > budgets.max_vehicles {
            issues.push(Issue {
                rule: "vehicles.capacity".into(),
                path: "scene.entities".into(),
                message: format!(
                    "vehicles budget allows at most {} vehicles (found {})",
                    budgets.max_vehicles,
                    vehicle_ids.len()
                ),
            });
        }
        let total_probes: usize = vehicle_ids.values().map(|(w, h)| w + h).sum();
        if total_probes > budgets.max_probes {
            issues.push(Issue {
                rule: "vehicles.capacity".into(),
                path: "scene.entities".into(),
                message: format!(
                    "vehicles budget allows at most {} probes (found {total_probes})",
                    budgets.max_probes
                ),
            });
        }

        issues
    }
}

/// Read a vehicles component from `plugin_data["vehicles.<Name>"]`, falling back
/// to legacy `extensions["vehicles"]["<Name>"]` for seamless scene migration.
pub fn read_entity_component_raw<'a>(
    entity: &'a world::Entity,
    short_name: &str,
) -> Option<&'a Value> {
    let key = format!("vehicles.{short_name}");
    if let Some(v) = entity.components.plugin_data.get(&key) {
        return Some(v);
    }
    entity
        .components
        .extensions
        .get("vehicles")
        .and_then(|ext| ext.get(short_name))
}

// ============================================================================
// Entity Component 1: `vehicles.Vehicle`
// ============================================================================

pub fn default_mounts() -> [Q; N] {
    let zs = [-1.29, 1.29, -0.43, 0.43, -2.15, 2.15];
    let xs = [-0.865, 0.865];
    let mut out = [[0.0; 4]; N];
    let mut idx = 0;
    for z in zs {
        for x in xs {
            out[idx] = [x, 0.12, z, 0.365];
            idx += 1;
        }
    }
    out
}

pub fn default_struts() -> [Q; N] {
    [[0.48, 0.27, 36500.0, 3200.0]; N]
}

pub fn default_rubber() -> [Q; N] {
    [[1.45, 1.13, 14.0, 17.0]; N]
}

pub fn default_roles() -> [Q; N] {
    let mut out = [[0.0, 1.0, 0.68, 1.0]; N];
    out[0] = [1.0, 1.0, 1.0, 0.0];
    out[1] = [1.0, 1.0, 1.0, 0.0];
    out
}

pub fn default_anti_roll() -> [f32; MAX_AXLES] {
    [8500.0, 6500.0, 4500.0, 4500.0, 4500.0, 4500.0]
}

/// Core vehicle chassis, suspension, tire, brake, fixed electric drive, aero, and assist config.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "vehicles.Vehicle",
    summary = "Core vehicle chassis suspension, tires, brakes, electric powertrain, aerodynamics, and assists."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct VehicleComponent {
    /// Active wheel slot count (`0..=12`). Zero permits thruster/wing/hover/marine-only rigs.
    #[pe(min = 0, max = 12)]
    pub count: u32,
    /// Use swept sphere patches (`true`) or vertical raycasts (`false`).
    pub sweep: bool,
    /// Collision layer bitmask intersected with `Body.mask`.
    #[pe(min = 1, max = 4294967295)]
    pub mask: u32,
    /// Per-wheel local mount `[x, y, z, radius]` in metres.
    #[pe(min = -40.0, max = 40.0)]
    pub mounts: [Q; N],
    /// Per-wheel suspension `[restLength, travel, springNPerM, bumpDampingNsPerM]`.
    #[pe(min = 0.0, max = 500000.0)]
    pub struts: [Q; N],
    /// Per-wheel tire `[inertiaKgM2, grip, longitudinalStiffness, lateralStiffness]`.
    #[pe(min = 0.0, max = 300.0)]
    pub rubber: [Q; N],
    /// Per-wheel role weights `[steer, drive, serviceBrake, parkingBrake]`.
    #[pe(min = -4.0, max = 4.0)]
    pub roles: [Q; N],
    /// Anti-roll bar stiffness per axle pair (N/m).
    #[pe(min = 0.0, max = 100000.0)]
    pub anti_roll: [f32; MAX_AXLES],
    /// Rebound damping multiplier relative to bump damping.
    #[pe(min = 0.0, max = 5.0)]
    pub rebound: f32,
    /// Progressive bump-stop stiffness multiplier beyond travel.
    #[pe(min = 0.0, max = 10.0)]
    pub bump_stop: f32,
    /// Maximum steering angle at zero speed (rad).
    #[pe(min = 0.0, max = 1.25)]
    pub steer_limit: f32,
    /// Steering rack angular rate (rad/s).
    #[pe(min = 0.01, max = 40.0)]
    pub steer_rate: f32,
    /// Speed-dependent steering fade characteristic speed (m/s, `0` disables).
    #[pe(min = 0.0, max = 300.0)]
    pub speed_fade: f32,
    /// Ackermann steering geometry factor (`0..=1`).
    #[pe(min = 0.0, max = 1.0)]
    pub ackermann: f32,
    /// Peak electric motor torque (N·m) when using electric/arcade drive.
    #[pe(min = 0.0, max = 50000.0)]
    pub motor_torque: f32,
    /// Peak electric motor power (kW).
    #[serde(rename = "powerKW")]
    #[pe(min = 0.0, max = 5000.0)]
    pub power_kw: f32,
    /// Fixed electric final-drive reduction ratio.
    #[pe(min = 0.1, max = 100.0)]
    pub reduction: f32,
    /// Driveline mechanical efficiency (`0..=1`).
    #[pe(min = 0.0, max = 1.0)]
    pub efficiency: f32,
    /// Electric motor RPM ceiling.
    #[pe(min = 100.0, max = 50000.0)]
    pub rpm_limit: f32,
    /// Viscous axle coupling gain (N·m·s/rad).
    #[pe(min = 0.0, max = 500.0)]
    pub coupling: f32,
    /// Total service brake torque budget (N·m).
    #[pe(min = 0.0, max = 500000.0)]
    pub brake_torque: f32,
    /// Total parking brake torque budget (N·m).
    #[pe(min = 0.0, max = 500000.0)]
    pub park_torque: f32,
    /// Traction control intervention strength (`0..=1`).
    #[pe(min = 0.0, max = 1.0)]
    pub traction: f32,
    /// Anti-lock braking intervention strength (`0..=1`).
    #[pe(min = 0.0, max = 1.0)]
    pub abs: f32,
    /// Electronic yaw stability intervention strength (`0..=1`).
    #[pe(min = 0.0, max = 1.0)]
    pub stability: f32,
    /// Default terrain `[grip, rollingResistance]`.
    #[pe(min = 0.0, max = 4.0)]
    pub terrain: [f32; 2],
    /// Maximum fractional tire grip loss at wetness 1.0 (`0..=1`).
    #[pe(min = 0.0, max = 1.0)]
    pub wet_loss: f32,
    /// Aerodynamic `[dragAreaCdA, downforceAreaClA]` (m²).
    #[pe(min = 0.0, max = 25.0)]
    pub aero: [f32; 2],
    /// Initial control authority owner ID (`1..=16777215`).
    #[pe(min = 1, max = 16777215)]
    pub owner: u32,
    /// Control hold timeout in ticks (`0` holds indefinitely).
    #[pe(min = 0, max = 36000)]
    pub hold: u32,
    /// Initial control inputs `[throttle, steer, brake, park]`.
    #[pe(min = -1.0, max = 1.0)]
    pub controls: Q,
}

impl Default for VehicleComponent {
    fn default() -> Self {
        Self {
            count: 4,
            sweep: true,
            mask: u32::MAX,
            mounts: default_mounts(),
            struts: default_struts(),
            rubber: default_rubber(),
            roles: default_roles(),
            anti_roll: default_anti_roll(),
            rebound: 1.28,
            bump_stop: 4.0,
            steer_limit: 0.56,
            steer_rate: 2.2,
            speed_fade: 12.0,
            ackermann: 0.9,
            motor_torque: 360.0,
            power_kw: 170.0,
            reduction: 9.4,
            efficiency: 0.93,
            rpm_limit: 14500.0,
            coupling: 18.0,
            brake_torque: 8100.0,
            park_torque: 4400.0,
            traction: 0.85,
            abs: 0.95,
            stability: 0.0,
            terrain: [1.0, 0.015],
            wet_loss: 0.24,
            aero: [0.78, 0.24],
            owner: 1,
            hold: 0,
            controls: [0.0; 4],
        }
    }
}

impl VehicleComponent {
    pub fn validate(&self) -> Result<()> {
        if self.count as usize > N {
            return Err(format!("vehicles.Vehicle.count must be in 0..={N}"));
        }
        if self.mask == 0 {
            return Err("vehicles.Vehicle.mask must be nonzero".into());
        }
        if !(1..=16_777_215).contains(&self.owner) {
            return Err("vehicles.Vehicle.owner must be in 1..=16777215".into());
        }
        if self.hold > 36_000 {
            return Err("vehicles.Vehicle.hold must be in 0..=36000".into());
        }
        if !self.rebound.is_finite() || !(0.0..=5.0).contains(&self.rebound)
            || !self.bump_stop.is_finite() || !(0.0..=10.0).contains(&self.bump_stop)
            || !self.steer_limit.is_finite() || !(0.0..=1.25).contains(&self.steer_limit)
            || !self.steer_rate.is_finite() || !(0.01..=40.0).contains(&self.steer_rate)
            || !self.speed_fade.is_finite() || !(0.0..=300.0).contains(&self.speed_fade)
            || !self.ackermann.is_finite() || !(0.0..=1.0).contains(&self.ackermann)
            || !self.motor_torque.is_finite() || !(0.0..=50000.0).contains(&self.motor_torque)
            || !self.power_kw.is_finite() || !(0.0..=5000.0).contains(&self.power_kw)
            || !self.reduction.is_finite() || !(0.1..=100.0).contains(&self.reduction)
            || !self.efficiency.is_finite() || !(0.0..=1.0).contains(&self.efficiency)
            || !self.rpm_limit.is_finite() || !(100.0..=50000.0).contains(&self.rpm_limit)
            || !self.coupling.is_finite() || !(0.0..=500.0).contains(&self.coupling)
            || !self.brake_torque.is_finite() || !(0.0..=500000.0).contains(&self.brake_torque)
            || !self.park_torque.is_finite() || !(0.0..=500000.0).contains(&self.park_torque)
            || !self.traction.is_finite() || !(0.0..=1.0).contains(&self.traction)
            || !self.abs.is_finite() || !(0.0..=1.0).contains(&self.abs)
            || !self.stability.is_finite() || !(0.0..=1.0).contains(&self.stability)
            || !self.wet_loss.is_finite() || !(0.0..=1.0).contains(&self.wet_loss)
            || !self.terrain.iter().all(|v| v.is_finite() && (0.0..=4.0).contains(v))
            || !self.aero.iter().all(|v| v.is_finite() && (0.0..=25.0).contains(v))
            || !self.anti_roll.iter().all(|v| v.is_finite() && (0.0..=100000.0).contains(v))
            || !self.controls.iter().all(|v| v.is_finite() && (-1.0..=1.0).contains(v))
        {
            return Err("vehicles.Vehicle scalar parameter out of valid range".into());
        }
        for i in 0..self.count as usize {
            let m = self.mounts[i];
            if !m.iter().all(|v| v.is_finite() && (-40.0..=40.0).contains(v))
                || !(0.03..=4.0).contains(&m[3])
            {
                return Err(format!("vehicles.Vehicle.mounts[{i}] invalid position or radius"));
            }
            let [rest, travel, k, bump] = self.struts[i];
            if !self.struts[i]
                .iter()
                .all(|v| v.is_finite() && (0.0..=500000.0).contains(v))
                || !(0.02..=4.0).contains(&rest)
                || travel > rest
                || k <= 0.0
                || bump < 0.0
            {
                return Err(format!("vehicles.Vehicle.struts[{i}] invalid spring/travel parameters"));
            }
            let r = self.rubber[i];
            if !r.iter().all(|v| v.is_finite() && (0.0..=300.0).contains(v)) || r[0] < 0.01 {
                return Err(format!("vehicles.Vehicle.rubber[{i}] invalid tire parameters"));
            }
            if !self.roles[i]
                .iter()
                .all(|v| v.is_finite() && (-4.0..=4.0).contains(v))
            {
                return Err(format!("vehicles.Vehicle.roles[{i}] out of [-4, 4]"));
            }
        }
        Ok(())
    }
}

// ============================================================================
// Entity Component 2: `vehicles.Ground`
// ============================================================================

pub fn default_sequential_ids() -> [u32; N] {
    core::array::from_fn(|i| i as u32 + 1)
}

pub fn default_axles() -> [u32; N] {
    core::array::from_fn(|i| (i as u32) / 2 + 1)
}

/// Optional per-wheel suspension axes, tire widths, axle groups, slip curves, and aero frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "vehicles.Ground",
    summary = "Per-wheel suspension axes, tire widths, axle pairs, slip falloff curves, steering groups, and aerodynamic reference."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct GroundComponent {
    /// Stable numeric ID per wheel slot (`1..=16777215` for active slots).
    #[pe(min = 0, max = 16777215)]
    pub ids: [u32; N],
    /// Bitmask of active wheel slots (`bit i`).
    #[pe(min = 0, max = 4095)]
    pub active: u32,
    /// Per-wheel suspension axis in body frame (must point downward, `y < -0.1`).
    #[pe(min = -1.0, max = 1.0)]
    pub axes: [V; N],
    /// Per-wheel tread width (m).
    #[pe(min = 0.01, max = 3.0)]
    pub widths: [f32; N],
    /// Per-wheel independent steering group (`0` = primary rack, `1..=3` = secondary groups).
    #[pe(min = 0, max = 3)]
    pub groups: [u32; N],
    /// Secondary steering group inputs (`[-1, 1]`).
    #[pe(min = -1.0, max = 1.0)]
    pub group_inputs: V,
    /// Per-wheel axle index (`0` = independent, `1..=6` = paired anti-roll/differential axle).
    #[pe(min = 0, max = 6)]
    pub axle: [u32; N],
    /// Per-wheel slip curve `[peakSlip, slideSlip, tailFraction, loadSensitivity]`.
    #[pe(min = 0.0, max = 10.0)]
    pub curve: [Q; N],
    /// Per-wheel signed drive torque scale (`[-1, 1]`).
    #[pe(min = -1.0, max = 1.0)]
    pub drive_scale: [f32; N],
    /// Initial surface wetness override per wheel (`0..=1`).
    #[pe(min = 0.0, max = 1.0)]
    pub surface_wet: [f32; N],
    /// Explicit wind vector override (m/s).
    #[pe(min = -1000.0, max = 1000.0)]
    pub wind: V,
    /// Authored ambient wind vector (m/s).
    #[pe(min = -1000.0, max = 1000.0)]
    pub ambient: V,
    /// Local aerodynamic center of pressure in body frame (m).
    #[pe(min = -500.0, max = 500.0)]
    pub aero_point: V,
    /// Directional aerodynamic drag area `[Ax, Ay, Az]` (m²).
    #[pe(min = 0.0, max = 1000.0)]
    pub normal_area: V,
}

impl Default for GroundComponent {
    fn default() -> Self {
        Self {
            ids: default_sequential_ids(),
            active: (1 << N) - 1,
            axes: [[0.0, -1.0, 0.0]; N],
            widths: [0.22; N],
            groups: [0; N],
            group_inputs: [0.0; 3],
            axle: default_axles(),
            curve: [[0.11, 0.75, 0.88, 0.1]; N],
            drive_scale: [1.0; N],
            surface_wet: [0.0; N],
            wind: [0.0; 3],
            ambient: [0.0; 3],
            aero_point: [0.0; 3],
            normal_area: [0.0; 3],
        }
    }
}

impl GroundComponent {
    pub fn validate(&self, wheel_count: usize) -> Result<()> {
        if self.active >= (1 << N) {
            return Err("vehicles.Ground.active bitmask exceeds 12 wheel slots".into());
        }
        if !self.ambient.iter().all(|v| v.is_finite() && (-1000.0..=1000.0).contains(v))
            || !self.wind.iter().all(|v| v.is_finite() && (-1000.0..=1000.0).contains(v))
            || !self.aero_point.iter().all(|v| v.is_finite() && (-500.0..=500.0).contains(v))
            || !self.normal_area.iter().all(|v| v.is_finite() && (0.0..=1000.0).contains(v))
            || !self.group_inputs.iter().all(|v| v.is_finite() && (-1.0..=1.0).contains(v))
        {
            return Err("vehicles.Ground aerodynamic or group parameter out of range".into());
        }
        let n = wheel_count.min(N);
        for i in 0..n {
            let id = self.ids[i];
            if id == 0 || id > 16_777_215 || self.ids[..i].contains(&id) {
                return Err(format!("vehicles.Ground.ids[{i}] must be unique and in 1..=16777215"));
            }
            let ax = self.axes[i];
            let len = sqrt_f32(ax[0] * ax[0] + ax[1] * ax[1] + ax[2] * ax[2]);
            if !ax.iter().all(|v| v.is_finite() && (-1.0..=1.0).contains(v))
                || len < 0.01
                || ax[1] >= -0.1
            {
                return Err(format!(
                    "vehicles.Ground.axes[{i}] must point downward with length >= 0.01"
                ));
            }
            if !self.widths[i].is_finite() || !(0.01..=3.0).contains(&self.widths[i]) {
                return Err(format!("vehicles.Ground.widths[{i}] must be in [0.01, 3]"));
            }
            if self.groups[i] > 3 || self.axle[i] as usize > MAX_AXLES {
                return Err(format!("vehicles.Ground group or axle out of range at slot {i}"));
            }
            let c = self.curve[i];
            if !c.iter().all(|v| v.is_finite() && (0.0..=10.0).contains(v))
                || c[1] <= c[0]
                || c[2] > 1.0
            {
                return Err(format!(
                    "vehicles.Ground.curve[{i}] requires slideSlip > peakSlip and tail <= 1"
                ));
            }
            if !self.drive_scale[i].is_finite() || !(-1.0..=1.0).contains(&self.drive_scale[i]) {
                return Err(format!("vehicles.Ground.driveScale[{i}] must be in [-1, 1]"));
            }
            if !self.surface_wet[i].is_finite() || !(0.0..=1.0).contains(&self.surface_wet[i]) {
                return Err(format!("vehicles.Ground.surfaceWet[{i}] must be in [0, 1]"));
            }
        }
        Ok(())
    }
}

// ============================================================================
// Entity Component 3: `vehicles.Drive`
// ============================================================================

pub fn default_torque_curve() -> [[f32; 2]; MAX_GEARS] {
    [
        [0.0, 98.0],
        [900.0, 210.0],
        [2200.0, 320.0],
        [3600.0, 350.0],
        [4800.0, 330.0],
        [5600.0, 285.0],
        [6600.0, 221.0],
        [7200.0, 0.0],
    ]
}

pub fn default_gear_ratios() -> [f32; MAX_GEARS] {
    [3.42, 2.19, 1.54, 1.16, 0.92, 0.75, 0.65, 0.55]
}

/// Optional combustion, geared-electric, or arcade transmission, clutch, and differential.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "vehicles.Drive",
    summary = "Combustion (1), geared electric (2), or arcade (3) transmission, clutch, torque curve, gearbox, and differential."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct DriveComponent {
    /// Powertrain model: `1` = combustion, `2` = geared electric, `3` = arcade.
    #[pe(min = 1, max = 3)]
    pub model: u32,
    /// Enable automatic upshift/downshift logic.
    pub automatic: bool,
    /// Eight strictly increasing `[rpm, torqueNm]` points for combustion engine.
    #[pe(min = 0.0, max = 50000.0)]
    pub curve: [[f32; 2]; MAX_GEARS],
    /// Engine idle speed (RPM).
    #[serde(rename = "idleRPM")]
    #[pe(min = 100.0, max = 10000.0)]
    pub idle_rpm: f32,
    /// Engine redline (RPM).
    #[pe(min = 200.0, max = 50000.0)]
    pub redline: f32,
    /// Crankshaft rotational inertia (kg·m²).
    #[pe(min = 0.01, max = 500.0)]
    pub inertia: f32,
    /// Off-throttle engine braking torque (N·m).
    #[pe(min = 0.0, max = 10000.0)]
    pub engine_brake: f32,
    /// Clutch engagement fraction (`0..=1`).
    #[pe(min = 0.0, max = 1.0)]
    pub clutch: f32,
    /// Clutch torque capacity (N·m).
    #[pe(min = 0.0, max = 50000.0)]
    pub capacity: f32,
    /// Number of forward gears (`1..=8`).
    #[pe(min = 1, max = 8)]
    pub gear_count: u32,
    /// Initial engaged gear (`-1` reverse, `0` neutral, `1..=gearCount`).
    #[pe(min = -1, max = 8)]
    pub gear: i32,
    /// Initial pending gear target.
    #[pe(min = -1, max = 8)]
    pub pending_gear: i32,
    /// Forward gear ratios (`1..=8`).
    #[pe(min = 0.01, max = 100.0)]
    pub ratios: [f32; MAX_GEARS],
    /// Reverse gear ratio magnitude.
    #[pe(min = 0.01, max = 100.0)]
    pub reverse: f32,
    /// Final drive ratio.
    #[pe(min = 0.01, max = 100.0)]
    pub final_drive: f32,
    /// Automatic upshift threshold (RPM).
    #[serde(rename = "upRPM")]
    #[pe(min = 0.0, max = 50000.0)]
    pub up_rpm: f32,
    /// Automatic downshift threshold (RPM).
    #[serde(rename = "downRPM")]
    #[pe(min = 0.0, max = 50000.0)]
    pub down_rpm: f32,
    /// Gear shift duration in 60 Hz ticks (`0..=300`).
    #[pe(min = 0, max = 300)]
    pub shift_ticks: u32,
    /// Automatic re-shift lockout cooldown in 60 Hz ticks (`0..=600`).
    #[pe(min = 0, max = 600)]
    pub lockout: u32,
    /// Differential mode: `0` = open, `1` = locked, `2` = limited-slip.
    #[pe(min = 0, max = 2)]
    pub differential: u32,
    /// Limited-slip torque bias ratio (`1..=20`).
    #[pe(min = 1.0, max = 20.0)]
    pub bias: f32,
    /// Arcade model target top speed (m/s).
    #[pe(min = 0.1, max = 500.0)]
    pub top_speed: f32,
    /// Arcade lateral damping aid (`0..=1`).
    #[pe(min = 0.0, max = 1.0)]
    pub lateral_aid: f32,
    /// Arcade yaw tracking aid (`0..=1`).
    #[pe(min = 0.0, max = 1.0)]
    pub yaw_aid: f32,
}

impl Default for DriveComponent {
    fn default() -> Self {
        Self {
            model: 1,
            automatic: true,
            curve: default_torque_curve(),
            idle_rpm: 850.0,
            redline: 7000.0,
            inertia: 0.35,
            engine_brake: 45.0,
            clutch: 1.0,
            capacity: 510.0,
            gear_count: 6,
            gear: 1,
            pending_gear: 1,
            ratios: default_gear_ratios(),
            reverse: 3.15,
            final_drive: 3.73,
            up_rpm: 5500.0,
            down_rpm: 2050.0,
            shift_ticks: 12,
            lockout: 30,
            differential: 2,
            bias: 2.7,
            top_speed: 48.0,
            lateral_aid: 0.45,
            yaw_aid: 0.32,
        }
    }
}

impl DriveComponent {
    pub fn validate(&self) -> Result<()> {
        if !(1..=3).contains(&self.model) {
            return Err("vehicles.Drive.model must be 1 (combustion), 2 (electric), or 3 (arcade)".into());
        }
        if !(1..=MAX_GEARS as u32).contains(&self.gear_count) {
            return Err("vehicles.Drive.gearCount must be in 1..=8".into());
        }
        let n = self.gear_count as i32;
        if !(-1..=n).contains(&self.gear) || !(-1..=n).contains(&self.pending_gear) {
            return Err("vehicles.Drive gear/pendingGear must be in -1..=gearCount".into());
        }
        if !self.up_rpm.is_finite()
            || !self.down_rpm.is_finite()
            || !(0.0..=50000.0).contains(&self.up_rpm)
            || !(0.0..=50000.0).contains(&self.down_rpm)
            || self.up_rpm <= self.down_rpm
        {
            return Err("vehicles.Drive requires upRPM > downRPM in [0, 50000]".into());
        }
        if !self.idle_rpm.is_finite()
            || !(100.0..=10000.0).contains(&self.idle_rpm)
            || !self.redline.is_finite()
            || !(200.0..=50000.0).contains(&self.redline)
            || !self.inertia.is_finite()
            || !(0.01..=500.0).contains(&self.inertia)
            || !self.engine_brake.is_finite()
            || !(0.0..=10000.0).contains(&self.engine_brake)
            || !self.clutch.is_finite()
            || !(0.0..=1.0).contains(&self.clutch)
            || !self.capacity.is_finite()
            || !(0.0..=50000.0).contains(&self.capacity)
            || !self.reverse.is_finite()
            || !(0.01..=100.0).contains(&self.reverse)
            || !self.final_drive.is_finite()
            || !(0.01..=100.0).contains(&self.final_drive)
            || self.shift_ticks > 300
            || self.lockout > 600
            || self.differential > 2
            || !self.bias.is_finite()
            || !(1.0..=20.0).contains(&self.bias)
            || !self.top_speed.is_finite()
            || !(0.1..=500.0).contains(&self.top_speed)
            || !self.lateral_aid.is_finite()
            || !(0.0..=1.0).contains(&self.lateral_aid)
            || !self.yaw_aid.is_finite()
            || !(0.0..=1.0).contains(&self.yaw_aid)
            || !self
                .ratios
                .iter()
                .all(|r| r.is_finite() && (0.01..=100.0).contains(r))
        {
            return Err("vehicles.Drive parameter out of valid range".into());
        }
        if self.model == 1 {
            if self.idle_rpm >= self.redline {
                return Err("vehicles.Drive combustion requires idleRPM < redline".into());
            }
            for pair in &self.curve {
                if !pair
                    .iter()
                    .all(|v| v.is_finite() && (0.0..=50000.0).contains(v))
                {
                    return Err("vehicles.Drive.curve values must be in [0, 50000]".into());
                }
            }
            if !self.curve.windows(2).all(|w| w[1][0] > w[0][0]) {
                return Err("vehicles.Drive.curve RPM points must be strictly increasing".into());
            }
        }
        Ok(())
    }
}

// ============================================================================
// Entity Component 4: `vehicles.Parts`
// ============================================================================

/// Modular propulsion, aerofoils, rudders, and hover cushion slots (`0..=12`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "vehicles.Parts",
    summary = "Modular thrusters (1), wings (2), air props (3), marine screws (4), rudders (5), and hover cushions (6)."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct PartsComponent {
    /// Active part count (`0..=12`).
    #[pe(min = 0, max = 12)]
    pub count: u32,
    /// Stable numeric part IDs (`1..=16777215`).
    #[pe(min = 0, max = 16777215)]
    pub ids: [u32; N],
    /// Part kind per slot (`1` thruster, `2` wing, `3` air prop, `4` screw, `5` rudder, `6` hover).
    #[pe(min = 0, max = 6)]
    pub kind: [u32; N],
    /// Local mount position per part in body frame (m).
    #[pe(min = -500.0, max = 500.0)]
    pub mounts: [V; N],
    /// Local primary axis (thrust / chord / hover up) per part.
    #[pe(min = -1.0, max = 1.0)]
    pub axes: [V; N],
    /// Local lift/steering reference normal per part.
    #[pe(min = -1.0, max = 1.0)]
    pub up: [V; N],
    /// Primary tuning parameters per part kind.
    #[pe(min = -10000000.0, max = 10000000.0)]
    pub tuning: [Q; N],
    /// Secondary parameters per part kind (freeSpeed/rpm/radius/wash, or hover range/radius).
    #[pe(min = -100000.0, max = 16777215.0)]
    pub extra: [Q; N],
    /// Aerofoil/rudder 4-point lift coefficient curve.
    #[pe(min = -8.0, max = 8.0)]
    pub lift: [Q; N],
    /// Aerofoil/rudder 4-point drag coefficient curve.
    #[pe(min = 0.0, max = 10.0)]
    pub drag: [Q; N],
    /// Initial `[primary, vector]` control values per slot (`[-1, 1]`).
    #[pe(min = -1.0, max = 1.0)]
    pub controls: [[f32; 2]; N],
    /// Control authority owner ID (`1..=16777215`).
    #[pe(min = 1, max = 16777215)]
    pub owner: u32,
    /// Authored ambient wind vector (m/s).
    #[pe(min = -1000.0, max = 1000.0)]
    pub wind: V,
    /// Hover probe collision layer mask.
    #[pe(min = 1, max = 4294967295)]
    pub mask: u32,
    /// Active part bitmask (`bit i`).
    #[pe(min = 0, max = 4095)]
    pub active: u32,
    /// Control hold timeout in ticks (`0` holds indefinitely).
    #[pe(min = 0, max = 36000)]
    pub hold: u32,
}

impl Default for PartsComponent {
    fn default() -> Self {
        Self {
            count: 0,
            ids: default_sequential_ids(),
            kind: [0; N],
            mounts: [[0.0; 3]; N],
            axes: [[0.0, 0.0, -1.0]; N],
            up: [[0.0, 1.0, 0.0]; N],
            tuning: [[0.0; 4]; N],
            extra: [[0.0; 4]; N],
            lift: [[0.0, 1.1, 0.62, 0.0]; N],
            drag: [[0.018, 0.11, 0.5, 1.4]; N],
            controls: [[0.0; 2]; N],
            owner: 1,
            wind: [0.0; 3],
            mask: u32::MAX,
            active: (1 << N) - 1,
            hold: 0,
        }
    }
}

impl PartsComponent {
    pub fn hover_count(&self) -> usize {
        let n = (self.count as usize).min(N);
        self.kind[..n]
            .iter()
            .filter(|&&k| k == part_kind::HOVER)
            .count()
    }

    pub fn validate(&self) -> Result<()> {
        let n = self.count as usize;
        if n > N {
            return Err(format!("vehicles.Parts.count must be in 0..={N}"));
        }
        if !(1..=16_777_215).contains(&self.owner) {
            return Err("vehicles.Parts.owner must be in 1..=16777215".into());
        }
        if self.mask == 0 || self.active >= (1 << N) || self.hold > 36_000 {
            return Err("vehicles.Parts mask, active, or hold out of range".into());
        }
        if !self.wind.iter().all(|v| v.is_finite() && (-1000.0..=1000.0).contains(v)) {
            return Err("vehicles.Parts.wind out of [-1000, 1000]".into());
        }
        for i in 0..n {
            let id = self.ids[i];
            if id == 0 || id > 16_777_215 || self.ids[..i].contains(&id) {
                return Err(format!("vehicles.Parts.ids[{i}] must be unique and in 1..=16777215"));
            }
            let k = self.kind[i];
            if !(part_kind::THRUSTER..=part_kind::HOVER).contains(&k) {
                return Err(format!("vehicles.Parts.kind[{i}] must be in 1..=6"));
            }
            if !self.mounts[i].iter().all(|v| v.is_finite() && (-500.0..=500.0).contains(v)) {
                return Err(format!("vehicles.Parts.mounts[{i}] out of [-500, 500]"));
            }
            let ax = self.axes[i];
            if !ax.iter().all(|v| v.is_finite() && (-1.0..=1.0).contains(v))
                || sqrt_f32(ax[0] * ax[0] + ax[1] * ax[1] + ax[2] * ax[2]) < 1e-5
            {
                return Err(format!("vehicles.Parts.axes[{i}] must be a nonzero vector in [-1, 1]"));
            }
            if !self.up[i].iter().all(|v| v.is_finite() && (-1.0..=1.0).contains(v))
                || !self.tuning[i].iter().all(|v| v.is_finite() && (-1e7..=1e7).contains(v))
                || !self.extra[i].iter().all(|v| v.is_finite() && (-1e5..=16_777_215.0).contains(v))
                || !self.lift[i].iter().all(|v| v.is_finite() && (-8.0..=8.0).contains(v))
                || !self.drag[i].iter().all(|v| v.is_finite() && (0.0..=10.0).contains(v))
                || !self.controls[i].iter().all(|v| v.is_finite() && (-1.0..=1.0).contains(v))
            {
                return Err(format!("vehicles.Parts slot {i} parameter out of valid range"));
            }
        }
        Ok(())
    }
}

// ============================================================================
// Entity Component 5: `vehicles.Road`
// ============================================================================

/// Surface grip, rolling resistance, moving belt velocity, and dynamic reaction opt-in.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "vehicles.Road",
    summary = "Surface friction multiplier, rolling resistance, moving belt velocity, dynamic reaction opt-in, and material tag."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct RoadComponent {
    /// Grip multiplier (`0..=4`).
    #[pe(min = 0.0, max = 4.0)]
    pub grip: f32,
    /// Rolling resistance coefficient (`0..=1`).
    #[pe(min = 0.0, max = 1.0)]
    pub rolling: f32,
    /// World-space surface belt velocity (m/s).
    #[pe(min = -150.0, max = 150.0)]
    pub belt: V,
    /// Apply equal-and-opposite wheel/hover reaction forces to this dynamic road body.
    pub reaction: bool,
    /// User-defined numeric surface material tag reported in wheel telemetry.
    pub material: u32,
}

impl Default for RoadComponent {
    fn default() -> Self {
        Self {
            grip: 1.0,
            rolling: 0.015,
            belt: [0.0; 3],
            reaction: false,
            material: 0,
        }
    }
}

impl RoadComponent {
    pub fn validate(&self) -> Result<()> {
        if !self.grip.is_finite()
            || !(0.0..=4.0).contains(&self.grip)
            || !self.rolling.is_finite()
            || !(0.0..=1.0).contains(&self.rolling)
            || !self.belt.iter().all(|v| v.is_finite() && (-150.0..=150.0).contains(v))
        {
            return Err("vehicles.Road grip [0,4], rolling [0,1], or belt [-150,150] out of range".into());
        }
        Ok(())
    }
}

// ============================================================================
// Entity Component 6: `vehicles.Mass`
// ============================================================================

/// Composite rigid-body mass distribution and prepared detachable sub-bodies.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "vehicles.Mass",
    summary = "Composite rigid-body mass frame, off-diagonal inertia products, and prepared detachable child bodies."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct MassComponent {
    /// Number of prepared detachable solid entries (`0..=12`).
    #[pe(min = 0, max = 12)]
    pub count: u32,
    /// Permanent base `[massKg, cx, cy, cz]` in body coordinates.
    #[pe(min = -1000000.0, max = 1000000.0)]
    pub base: Q,
    /// Permanent base body-space diagonal inertia `[Ixx, Iyy, Izz]` (kg·m²).
    #[pe(min = 0.0, max = 10000000000000.0)]
    pub inertia: V,
    /// Detachable slot bit indices (`0..12` = Parts slot, `12..24` = Ground wheel slot).
    #[pe(min = 0, max = 23)]
    pub slots: [u32; N],
    /// Prepared independent child body entity IDs for each detachable solid.
    pub free: [Option<String>; N],
    /// Detachable solid `[massKg, x, y, z]` in body coordinates.
    #[pe(min = -1000000.0, max = 1000000.0)]
    pub solids: [Q; N],
    /// Detachable solid body-space diagonal inertia `[Ixx, Iyy, Izz]`.
    #[pe(min = 0.0, max = 10000000000000.0)]
    pub moments: [V; N],
    /// Permanent base body-space off-diagonal inertia products `[Iyz, Izx, Ixy]`.
    #[pe(min = -10000000000000.0, max = 10000000000000.0)]
    pub fixed_products: V,
    /// Detachable solid off-diagonal inertia products `[Iyz, Izx, Ixy]`.
    #[pe(min = -10000000000000.0, max = 10000000000000.0)]
    pub products: [V; N],
}

impl Default for MassComponent {
    fn default() -> Self {
        Self {
            count: 0,
            base: [0.0; 4],
            inertia: [0.0; 3],
            slots: [0; N],
            free: core::array::from_fn(|_| None),
            solids: [[0.0; 4]; N],
            moments: [[0.0; 3]; N],
            fixed_products: [0.0; 3],
            products: [[0.0; 3]; N],
        }
    }
}

impl MassComponent {
    pub fn validate(&self, owner_id: &str) -> Result<()> {
        let n = self.count as usize;
        if n > N {
            return Err(format!("vehicles.Mass.count must be in 0..={N}"));
        }
        if !self.base.iter().all(|v| v.is_finite() && (-1e6..=1e6).contains(v))
            || !self.inertia.iter().all(|v| v.is_finite() && (0.0..=1e13).contains(v))
            || !self.fixed_products.iter().all(|v| v.is_finite() && (-1e13..=1e13).contains(v))
        {
            return Err("vehicles.Mass base mass/inertia out of valid range".into());
        }
        for i in 0..n {
            if self.slots[i] >= (2 * N) as u32 || self.slots[..i].contains(&self.slots[i]) {
                return Err(format!("vehicles.Mass.slots[{i}] invalid or duplicate"));
            }
            if !self.solids[i].iter().all(|v| v.is_finite() && (-1e6..=1e6).contains(v))
                || self.solids[i][0] < 0.001
            {
                return Err(format!("vehicles.Mass.solids[{i}] requires mass >= 0.001 kg"));
            }
            if !self.moments[i].iter().all(|v| v.is_finite() && (0.0..=1e13).contains(v))
                || !self.products[i].iter().all(|v| v.is_finite() && (-1e13..=1e13).contains(v))
            {
                return Err(format!("vehicles.Mass inertia out of range at slot {i}"));
            }
            let Some(child) = self.free[i].as_deref() else {
                return Err(format!("vehicles.Mass.free[{i}] requires a release body ID"));
            };
            if !valid_id(child) || child == owner_id {
                return Err(format!("vehicles.Mass.free[{i}] invalid release body ID {child:?}"));
            }
            if self.free[..i].iter().any(|prev| prev.as_deref() == Some(child)) {
                return Err(format!("vehicles.Mass.free[{i}] duplicates release body {child}"));
            }
        }
        Ok(())
    }
}

// ============================================================================
// Live Per-Entity Runtime State Structs (Stored in `VehiclesState`)
// ============================================================================

#[derive(Clone, Debug, PartialEq)]
pub struct VehicleRuntime {
    pub ready: bool,
    pub rack: f32,
    pub contacts: u32,
    pub speed: f32,
    pub lateral_speed: f32,
    pub yaw_rate: f32,
    pub motor_rpm: f32,
    pub drive_kw: f32,
    pub downforce: f32,
    pub drag: V,
    pub wheels: [Q; N],
    pub forces: [Q; N],
    pub slip: [Q; N],
    pub torques: [Q; N],
    pub points: [V; N],
    pub normals: [V; N],
    pub support: [u32; N],
    pub material: [u32; N],
    pub contact_speed: [V; N],
    pub pending_owner: u32,
    pub handover_tick: u32,
    pub input_tick: u32,
    pub tick: u32,
    pub result_tick: u32,
    pub previous: Q,
    pub acceleration: V,
    pub proper_g: V,
    pub rates: V,
    pub kinematics: Q,
    pub landing: Q,
    pub events: [Q; MAX_EVENTS],
    pub sequence: u32,
    pub assisted: Q,
}

impl Default for VehicleRuntime {
    fn default() -> Self {
        Self {
            ready: false,
            rack: 0.0,
            contacts: 0,
            speed: 0.0,
            lateral_speed: 0.0,
            yaw_rate: 0.0,
            motor_rpm: 0.0,
            drive_kw: 0.0,
            downforce: 0.0,
            drag: [0.0; 3],
            wheels: [[0.0; 4]; N],
            forces: [[0.0; 4]; N],
            slip: [[0.0; 4]; N],
            torques: [[0.0; 4]; N],
            points: [[0.0; 3]; N],
            normals: [[0.0; 3]; N],
            support: [0; N],
            material: [0; N],
            contact_speed: [[0.0; 3]; N],
            pending_owner: 0,
            handover_tick: 0,
            input_tick: 0,
            tick: 0,
            result_tick: 0,
            previous: [0.0; 4],
            acceleration: [0.0; 3],
            proper_g: [0.0; 3],
            rates: [0.0; 3],
            kinematics: [0.0; 4],
            landing: [0.0; 4],
            events: [[0.0; 4]; MAX_EVENTS],
            sequence: 0,
            assisted: [0.0; 4],
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GroundRuntime {
    pub detached: [u32; N],
    pub assistance: [[f32; 2]; N],
    pub condition: [f32; N],
    pub contact_limit: [u32; N],
    pub wet_stamp: [u32; N],
    pub wet_source: [u32; N],
    pub wind_stamp: u32,
    pub wind_source: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DriveRuntime {
    pub crank: f32,
    pub remaining: u32,
    pub next_shift: u32,
    pub shaft: f32,
    pub slip: f32,
    pub engagement: f32,
    pub engine_torque: f32,
    pub axle_torque: f32,
    pub phase: f32,
    pub axles: [Q; MAX_AXLES],
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PartsRuntime {
    pub provider: [u32; N],
    pub stamp: [u32; N],
    pub height: [f32; N],
    pub flow: [V; N],
    pub wetness: [f32; N],
    pub applied: [[f32; 2]; N],
    pub force: [V; N],
    pub moment: [V; N],
    pub point: [V; N],
    pub velocity: [V; N],
    pub relative: [V; N],
    pub motion: [Q; N],
    pub state: [Q; N],
    pub limit: [u32; N],
    pub source: [u32; N],
    pub source_tick: [u32; N],
    pub available: [u32; N],
    pub body: [u32; N],
    pub tick: u32,
    pub detached: [u32; N],
    pub input_tick: [u32; N],
}

#[derive(Clone, Debug, PartialEq)]
pub struct MassRuntime {
    pub current: Q,
    pub current_inertia: V,
    pub current_principal: V,
    pub current_orientation: Q,
    pub handoff_energy: Q,
    pub handoff_tick: u32,
    pub mask: u32,
    pub updated: u32,
}

impl Default for MassRuntime {
    fn default() -> Self {
        Self {
            current: [0.0; 4],
            current_inertia: [0.0; 3],
            current_principal: [0.0; 3],
            current_orientation: [0.0, 0.0, 0.0, 1.0],
            handoff_energy: [0.0; 4],
            handoff_tick: 0,
            mask: 0,
            updated: 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct GroundEntry {
    pub config: GroundComponent,
    pub runtime: GroundRuntime,
}

impl GroundEntry {
    pub fn new(config: GroundComponent) -> Self {
        Self {
            config,
            runtime: GroundRuntime::default(),
        }
    }

    pub fn to_component_json(&self) -> Value {
        json!({
            "ids": self.config.ids,
            "active": self.config.active,
            "detached": self.runtime.detached,
            "axes": self.config.axes,
            "widths": self.config.widths,
            "groups": self.config.groups,
            "groupInputs": self.config.group_inputs,
            "axle": self.config.axle,
            "curve": self.config.curve,
            "driveScale": self.config.drive_scale,
            "assistance": self.runtime.assistance,
            "condition": self.runtime.condition,
            "contactLimit": self.runtime.contact_limit,
            "surfaceWet": self.config.surface_wet,
            "wetStamp": self.runtime.wet_stamp,
            "wetSource": self.runtime.wet_source,
            "wind": self.config.wind,
            "windStamp": self.runtime.wind_stamp,
            "windSource": self.runtime.wind_source,
            "ambient": self.config.ambient,
            "aeroPoint": self.config.aero_point,
            "normalArea": self.config.normal_area,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DriveEntry {
    pub config: DriveComponent,
    pub runtime: DriveRuntime,
}

impl DriveEntry {
    pub fn new(mut config: DriveComponent) -> Self {
        // Keep pending_gear aligned with initial gear when no shift is active.
        config.pending_gear = config.gear;
        Self {
            config,
            runtime: DriveRuntime::default(),
        }
    }

    pub fn to_component_json(&self) -> Value {
        json!({
            "model": self.config.model,
            "automatic": self.config.automatic,
            "curve": self.config.curve,
            "idleRPM": self.config.idle_rpm,
            "redline": self.config.redline,
            "inertia": self.config.inertia,
            "engineBrake": self.config.engine_brake,
            "clutch": self.config.clutch,
            "capacity": self.config.capacity,
            "gearCount": self.config.gear_count,
            "gear": self.config.gear,
            "pendingGear": self.config.pending_gear,
            "ratios": self.config.ratios,
            "reverse": self.config.reverse,
            "finalDrive": self.config.final_drive,
            "upRPM": self.config.up_rpm,
            "downRPM": self.config.down_rpm,
            "shiftTicks": self.config.shift_ticks,
            "lockout": self.config.lockout,
            "differential": self.config.differential,
            "bias": self.config.bias,
            "topSpeed": self.config.top_speed,
            "lateralAid": self.config.lateral_aid,
            "yawAid": self.config.yaw_aid,
            "crank": self.runtime.crank,
            "remaining": self.runtime.remaining,
            "nextShift": self.runtime.next_shift,
            "shaft": self.runtime.shaft,
            "slip": self.runtime.slip,
            "engagement": self.runtime.engagement,
            "engineTorque": self.runtime.engine_torque,
            "axleTorque": self.runtime.axle_torque,
            "phase": self.runtime.phase,
            "axles": self.runtime.axles,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PartsEntry {
    pub config: PartsComponent,
    pub runtime: PartsRuntime,
}

impl PartsEntry {
    pub fn new(config: PartsComponent) -> Self {
        Self {
            config,
            runtime: PartsRuntime::default(),
        }
    }

    pub fn to_component_json(&self) -> Value {
        json!({
            "count": self.config.count,
            "ids": self.config.ids,
            "kind": self.config.kind,
            "mounts": self.config.mounts,
            "axes": self.config.axes,
            "up": self.config.up,
            "tuning": self.config.tuning,
            "extra": self.config.extra,
            "lift": self.config.lift,
            "drag": self.config.drag,
            "controls": self.config.controls,
            "owner": self.config.owner,
            "wind": self.config.wind,
            "mask": self.config.mask,
            "active": self.config.active,
            "hold": self.config.hold,
            "provider": self.runtime.provider,
            "stamp": self.runtime.stamp,
            "height": self.runtime.height,
            "flow": self.runtime.flow,
            "wetness": self.runtime.wetness,
            "applied": self.runtime.applied,
            "force": self.runtime.force,
            "moment": self.runtime.moment,
            "point": self.runtime.point,
            "velocity": self.runtime.velocity,
            "relative": self.runtime.relative,
            "motion": self.runtime.motion,
            "state": self.runtime.state,
            "limit": self.runtime.limit,
            "source": self.runtime.source,
            "sourceTick": self.runtime.source_tick,
            "available": self.runtime.available,
            "body": self.runtime.body,
            "tick": self.runtime.tick,
            "detached": self.runtime.detached,
            "inputTick": self.runtime.input_tick,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MassEntry {
    pub config: MassComponent,
    pub runtime: MassRuntime,
}

impl MassEntry {
    pub fn new(config: MassComponent) -> Self {
        Self {
            config,
            runtime: MassRuntime::default(),
        }
    }

    pub fn to_component_json(&self) -> Value {
        json!({
            "count": self.config.count,
            "base": self.config.base,
            "inertia": self.config.inertia,
            "slots": self.config.slots,
            "free": self.config.free,
            "solids": self.config.solids,
            "moments": self.config.moments,
            "fixedProducts": self.config.fixed_products,
            "products": self.config.products,
            "current": self.runtime.current,
            "currentInertia": self.runtime.current_inertia,
            "currentPrincipal": self.runtime.current_principal,
            "currentOrientation": self.runtime.current_orientation,
            "handoffEnergy": self.runtime.handoff_energy,
            "handoffTick": self.runtime.handoff_tick,
            "mask": self.runtime.mask,
            "updated": self.runtime.updated,
        })
    }
}

/// Complete per-vehicle record managed inside `VehiclesState::vehicles`.
#[derive(Clone, Debug, PartialEq)]
pub struct VehicleEntry {
    pub vehicle: VehicleComponent,
    pub runtime: VehicleRuntime,
    pub ground: Option<GroundEntry>,
    pub drive: Option<DriveEntry>,
    pub parts: Option<PartsEntry>,
    pub mass: Option<MassEntry>,
}

impl VehicleEntry {
    pub fn new(
        vehicle: VehicleComponent,
        ground: Option<GroundComponent>,
        drive: Option<DriveComponent>,
        parts: Option<PartsComponent>,
        mass: Option<MassComponent>,
    ) -> Self {
        Self {
            vehicle,
            runtime: VehicleRuntime::default(),
            ground: ground.map(GroundEntry::new),
            drive: drive.map(DriveEntry::new),
            parts: parts.map(PartsEntry::new),
            mass: mass.map(MassEntry::new),
        }
    }

    pub fn to_vehicle_json(&self) -> Value {
        let mut map = match serde_json::to_value(&self.vehicle) {
            Ok(Value::Object(m)) => m,
            _ => serde_json::Map::new(),
        };
        let rt = json!({
            "ready": self.runtime.ready,
            "rack": self.runtime.rack,
            "contacts": self.runtime.contacts,
            "speed": self.runtime.speed,
            "lateralSpeed": self.runtime.lateral_speed,
            "yawRate": self.runtime.yaw_rate,
            "motorRPM": self.runtime.motor_rpm,
            "driveKW": self.runtime.drive_kw,
            "downforce": self.runtime.downforce,
            "drag": self.runtime.drag,
            "wheels": self.runtime.wheels,
            "forces": self.runtime.forces,
            "slip": self.runtime.slip,
            "torques": self.runtime.torques,
            "points": self.runtime.points,
            "normals": self.runtime.normals,
            "support": self.runtime.support,
            "material": self.runtime.material,
            "contactSpeed": self.runtime.contact_speed,
            "pendingOwner": self.runtime.pending_owner,
            "handoverTick": self.runtime.handover_tick,
            "inputTick": self.runtime.input_tick,
            "tick": self.runtime.tick,
            "resultTick": self.runtime.result_tick,
            "previous": self.runtime.previous,
            "acceleration": self.runtime.acceleration,
            "properG": self.runtime.proper_g,
            "rates": self.runtime.rates,
            "kinematics": self.runtime.kinematics,
            "landing": self.runtime.landing,
            "events": self.runtime.events,
            "sequence": self.runtime.sequence,
            "assisted": self.runtime.assisted,
        });
        if let Value::Object(rt_map) = rt {
            map.extend(rt_map);
        }
        Value::Object(map)
    }
}
