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
use std::collections::{BTreeMap, BTreeSet};
use world::{Issue, Project, Result, valid_id};

pub const DEFAULT_SLOTS: usize = 12;
pub const DEFAULT_AXLES: usize = DEFAULT_SLOTS / 2;
pub const DEFAULT_GEARS: usize = 8;
pub const DEFAULT_EVENTS: usize = 16;
pub const DEFAULT_FLEET_BATCH: usize = 64;

pub const N: usize = DEFAULT_SLOTS;
pub const MAX_WHEELS: usize = world::budgets::SAFE_MAX_COUNT;
pub const MAX_PARTS: usize = world::budgets::SAFE_MAX_COUNT;
pub const MAX_AXLES: usize = world::budgets::SAFE_MAX_COUNT;
pub const MAX_GEARS: usize = world::budgets::SAFE_MAX_COUNT;
pub const MAX_EVENTS: usize = 1024;
pub const MAX_FLEET_BATCH: usize = world::budgets::SAFE_MAX_COUNT;

pub const DEFAULT_MAX_VEHICLES: usize = 512;
pub const DEFAULT_MAX_PROBES: usize = 4096;
pub const DEFAULT_MAX_FUEL: u64 = 10_000_000;
pub const MAX_FUEL_BUDGET: u64 = world::budgets::SAFE_MAX_BYTES;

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

/// Configurable runtime budgets (unconstrained by default unless explicitly set).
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
            max_vehicles: world::budgets::SAFE_MAX_COUNT,
            max_wheels: MAX_WHEELS,
            max_parts: MAX_PARTS,
            max_probes: world::budgets::SAFE_MAX_COUNT,
            max_fuel: MAX_FUEL_BUDGET,
        }
    }
}

impl VehiclesBudgets {
    pub fn validate(&self) -> Result<()> {
        if !(1..=world::budgets::SAFE_MAX_COUNT).contains(&self.max_vehicles) {
            return Err(format!(
                "vehicles.budgets.maxVehicles must be within [1, {}]",
                world::budgets::SAFE_MAX_COUNT
            ));
        }
        if !(1..=MAX_WHEELS).contains(&self.max_wheels) {
            return Err(format!(
                "vehicles.budgets.maxWheels must be within [1, {MAX_WHEELS}]"
            ));
        }
        if !(1..=MAX_PARTS).contains(&self.max_parts) {
            return Err(format!(
                "vehicles.budgets.maxParts must be within [1, {MAX_PARTS}]"
            ));
        }
        if !(1..=world::budgets::SAFE_MAX_COUNT).contains(&self.max_probes) {
            return Err(format!(
                "vehicles.budgets.maxProbes must be within [1, {}]",
                world::budgets::SAFE_MAX_COUNT
            ));
        }
        if !(100_000..=MAX_FUEL_BUDGET).contains(&self.max_fuel) {
            return Err(format!(
                "vehicles.budgets.maxFuel must be within [100000, {MAX_FUEL_BUDGET}]"
            ));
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
        let mut vehicle_ids: BTreeMap<String, (usize, usize, usize)> = BTreeMap::new();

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
                        let (parts_n, hover) = def
                            .parts
                            .as_ref()
                            .map_or((0, 0), |p| (p.count as usize, p.hover_count()));
                        vehicle_ids.insert(
                            id.clone(),
                            (def.vehicle.count as usize, parts_n, hover),
                        );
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

            let mut parts_count = 0usize;
            let mut hover_count = 0usize;
            if let Some(raw) = read_entity_component_raw(entity, "Parts") {
                match world::parse_json_value::<PartsComponent>(raw) {
                    Ok(c) => {
                        parts_count = c.count as usize;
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
                vehicle_ids.insert(entity.id.clone(), (wheel_count, parts_count, hover_count));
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
        for (id, &(w, p, _)) in &vehicle_ids {
            if w > budgets.max_wheels {
                issues.push(Issue {
                    rule: "vehicles.capacity".into(),
                    path: format!("scene.entities.{id}"),
                    message: format!(
                        "vehicles budget allows at most {} wheels per vehicle (found {w})",
                        budgets.max_wheels
                    ),
                });
            }
            if p > budgets.max_parts {
                issues.push(Issue {
                    rule: "vehicles.capacity".into(),
                    path: format!("scene.entities.{id}"),
                    message: format!(
                        "vehicles budget allows at most {} parts per vehicle (found {p})",
                        budgets.max_parts
                    ),
                });
            }
        }
        let total_probes: usize = vehicle_ids.values().map(|(w, _, h)| w + h).sum();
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

/// Read a vehicles component from `plugin_data["vehicles.<Name>"]`.
pub fn read_entity_component_raw<'a>(
    entity: &'a world::Entity,
    short_name: &str,
) -> Option<&'a Value> {
    let key = format!("vehicles.{short_name}");
    entity.components.plugin_data.get(&key)
}

// ============================================================================
// Entity Component 1: `vehicles.Vehicle`
// ============================================================================

pub fn default_mount_at(i: usize) -> Q {
    let zs = [-1.29, 1.29, -0.43, 0.43, -2.15, 2.15];
    let xs = [-0.865, 0.865];
    let axle = i / 2;
    let x = xs[i % 2];
    let z = if axle < zs.len() {
        zs[axle]
    } else {
        let extra = (axle - zs.len() + 1) as f32;
        if axle % 2 == 0 {
            -2.15 - 0.86 * extra
        } else {
            2.15 + 0.86 * extra
        }
    };
    [x, 0.12, z, 0.365]
}

pub fn default_mounts() -> Vec<Q> {
    (0..DEFAULT_SLOTS).map(default_mount_at).collect()
}

pub fn default_struts() -> Vec<Q> {
    vec![[0.48, 0.27, 36500.0, 3200.0]; DEFAULT_SLOTS]
}

pub fn default_rubber() -> Vec<Q> {
    vec![[1.45, 1.13, 14.0, 17.0]; DEFAULT_SLOTS]
}

pub fn default_roles() -> Vec<Q> {
    let mut out = vec![[0.0, 1.0, 0.68, 1.0]; DEFAULT_SLOTS];
    out[0] = [1.0, 1.0, 1.0, 0.0];
    out[1] = [1.0, 1.0, 1.0, 0.0];
    out
}

pub fn default_anti_roll() -> Vec<f32> {
    vec![8500.0, 6500.0, 4500.0, 4500.0, 4500.0, 4500.0]
}

/// Core vehicle chassis, suspension, tire, brake, fixed electric drive, aero, and assist config.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "vehicles.Vehicle",
    summary = "Core vehicle chassis suspension, tires, brakes, electric powertrain, aerodynamics, and assists."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct VehicleComponent {
    /// Active wheel slot count (`>= 0`). Zero permits thruster/wing/hover/marine-only rigs.
    #[pe(min = 0)]
    pub count: u32,
    /// Use swept sphere patches (`true`) or vertical raycasts (`false`).
    pub sweep: bool,
    /// Collision layer bitmask intersected with `Body.mask`.
    #[pe(min = 1, max = 4294967295)]
    pub mask: u32,
    /// Per-wheel local mount `[x, y, z, radius]` in metres.
    #[pe(min = -500.0, max = 500.0)]
    pub mounts: Vec<Q>,
    /// Per-wheel suspension `[restLength, travel, springNPerM, bumpDampingNsPerM]`.
    #[pe(min = 0.0, max = 500000.0)]
    pub struts: Vec<Q>,
    /// Per-wheel tire `[inertiaKgM2, grip, longitudinalStiffness, lateralStiffness]`.
    #[pe(min = 0.0, max = 300.0)]
    pub rubber: Vec<Q>,
    /// Per-wheel role weights `[steer, drive, serviceBrake, parkingBrake]`.
    #[pe(min = -4.0, max = 4.0)]
    pub roles: Vec<Q>,
    /// Anti-roll bar stiffness per axle pair (N/m).
    #[pe(min = 0.0, max = 100000.0)]
    pub anti_roll: Vec<f32>,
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
    pub fn ensure_len(&mut self) {
        let n = (self.count as usize).max(DEFAULT_SLOTS);
        while self.mounts.len() < n {
            self.mounts.push(default_mount_at(self.mounts.len()));
        }
        if self.struts.len() < n {
            self.struts.resize(n, [0.48, 0.27, 36500.0, 3200.0]);
        }
        if self.rubber.len() < n {
            self.rubber.resize(n, [1.45, 1.13, 14.0, 17.0]);
        }
        if self.roles.len() < n {
            self.roles.resize(n, [0.0, 1.0, 0.68, 1.0]);
        }
        let axles = (self.count as usize).div_ceil(2).max(DEFAULT_AXLES);
        if self.anti_roll.len() < axles {
            self.anti_roll.resize(axles, 4500.0);
        }
    }

    pub fn validate(&self) -> Result<()> {
        let count = self.count as usize;
        if count > MAX_WHEELS {
            return Err(format!("vehicles.Vehicle.count must be in 0..={MAX_WHEELS}"));
        }
        if count > self.mounts.len() {
            return Err(format!(
                "vehicles.Vehicle.mounts has {} entries, need at least {count}",
                self.mounts.len()
            ));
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
        for i in 0..count {
            let m = self.mounts[i];
            if !m.iter().all(|v| v.is_finite() && (-500.0..=500.0).contains(v))
                || !(0.03..=4.0).contains(&m[3])
            {
                return Err(format!("vehicles.Vehicle.mounts[{i}] invalid position or radius"));
            }
            let strut = self
                .struts
                .get(i)
                .copied()
                .unwrap_or([0.48, 0.27, 36500.0, 3200.0]);
            let [rest, travel, k, bump] = strut;
            if !strut
                .iter()
                .all(|v| v.is_finite() && (0.0..=500000.0).contains(v))
                || !(0.02..=4.0).contains(&rest)
                || travel > rest
                || k <= 0.0
                || bump < 0.0
            {
                return Err(format!("vehicles.Vehicle.struts[{i}] invalid spring/travel parameters"));
            }
            let r = self
                .rubber
                .get(i)
                .copied()
                .unwrap_or([1.45, 1.13, 14.0, 17.0]);
            if !r.iter().all(|v| v.is_finite() && (0.0..=300.0).contains(v)) || r[0] < 0.01 {
                return Err(format!("vehicles.Vehicle.rubber[{i}] invalid tire parameters"));
            }
            let role = self
                .roles
                .get(i)
                .copied()
                .unwrap_or([0.0, 1.0, 0.68, 1.0]);
            if !role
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

pub fn default_sequential_ids() -> Vec<u32> {
    (0..DEFAULT_SLOTS).map(|i| i as u32 + 1).collect()
}

pub fn default_axles() -> Vec<u32> {
    (0..DEFAULT_SLOTS).map(|i| (i as u32) / 2 + 1).collect()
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
    pub ids: Vec<u32>,
    /// Low-32-bit bitmask of active wheel slots (`bit i`; slots `>= 32` default active or use `activeSlots`).
    #[pe(min = 0)]
    pub active: u32,
    /// Optional arbitrary-length per-wheel active flags (overrides `active` when non-empty).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub active_slots: Vec<bool>,
    /// Per-wheel suspension axis in body frame (must point downward, `y < -0.1`).
    #[pe(min = -1.0, max = 1.0)]
    pub axes: Vec<V>,
    /// Per-wheel tread width (m).
    #[pe(min = 0.01, max = 3.0)]
    pub widths: Vec<f32>,
    /// Per-wheel independent steering group (`0` = primary rack, `1..=3` = secondary groups).
    #[pe(min = 0, max = 3)]
    pub groups: Vec<u32>,
    /// Secondary steering group inputs (`[-1, 1]`).
    #[pe(min = -1.0, max = 1.0)]
    pub group_inputs: V,
    /// Per-wheel axle index (`0` = independent, `>= 1` = paired anti-roll/differential axle).
    #[pe(min = 0)]
    pub axle: Vec<u32>,
    /// Per-wheel slip curve `[peakSlip, slideSlip, tailFraction, loadSensitivity]`.
    #[pe(min = 0.0, max = 10.0)]
    pub curve: Vec<Q>,
    /// Per-wheel signed drive torque scale (`[-1, 1]`).
    #[pe(min = -1.0, max = 1.0)]
    pub drive_scale: Vec<f32>,
    /// Initial surface wetness override per wheel (`0..=1`).
    #[pe(min = 0.0, max = 1.0)]
    pub surface_wet: Vec<f32>,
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
            active: u32::MAX,
            active_slots: Vec::new(),
            axes: vec![[0.0, -1.0, 0.0]; DEFAULT_SLOTS],
            widths: vec![0.22; DEFAULT_SLOTS],
            groups: vec![0; DEFAULT_SLOTS],
            group_inputs: [0.0; 3],
            axle: default_axles(),
            curve: vec![[0.11, 0.75, 0.88, 0.1]; DEFAULT_SLOTS],
            drive_scale: vec![1.0; DEFAULT_SLOTS],
            surface_wet: vec![0.0; DEFAULT_SLOTS],
            wind: [0.0; 3],
            ambient: [0.0; 3],
            aero_point: [0.0; 3],
            normal_area: [0.0; 3],
        }
    }
}

impl GroundComponent {
    pub fn ensure_len(&mut self, wheel_count: usize) {
        let n = wheel_count.max(DEFAULT_SLOTS);
        while self.ids.len() < n {
            self.ids.push(self.ids.len() as u32 + 1);
        }
        if self.axes.len() < n {
            self.axes.resize(n, [0.0, -1.0, 0.0]);
        }
        if self.widths.len() < n {
            self.widths.resize(n, 0.22);
        }
        if self.groups.len() < n {
            self.groups.resize(n, 0);
        }
        while self.axle.len() < n {
            self.axle.push((self.axle.len() as u32) / 2 + 1);
        }
        if self.curve.len() < n {
            self.curve.resize(n, [0.11, 0.75, 0.88, 0.1]);
        }
        if self.drive_scale.len() < n {
            self.drive_scale.resize(n, 1.0);
        }
        if self.surface_wet.len() < n {
            self.surface_wet.resize(n, 0.0);
        }
    }

    pub fn is_slot_active(&self, i: usize) -> bool {
        if let Some(&b) = self.active_slots.get(i) {
            b
        } else if i < 32 {
            (self.active & (1u32 << i)) != 0
        } else {
            true
        }
    }

    pub fn set_slot_active(&mut self, i: usize, on: bool, count: usize) {
        if i < 32 {
            if on {
                self.active |= 1u32 << i;
            } else {
                self.active &= !(1u32 << i);
            }
        }
        if !self.active_slots.is_empty() || i >= 32 {
            let len = count.max(i + 1);
            if self.active_slots.len() < len {
                let start = self.active_slots.len();
                self.active_slots.reserve(len - start);
                for k in start..len {
                    let bit = if k < 32 {
                        (self.active & (1u32 << k)) != 0
                    } else {
                        true
                    };
                    self.active_slots.push(bit);
                }
            }
            self.active_slots[i] = on;
        }
    }

    pub fn validate(&self, wheel_count: usize) -> Result<()> {
        if wheel_count > MAX_WHEELS {
            return Err(format!("vehicles.Ground wheel count exceeds {MAX_WHEELS}"));
        }
        if !self.ambient.iter().all(|v| v.is_finite() && (-1000.0..=1000.0).contains(v))
            || !self.wind.iter().all(|v| v.is_finite() && (-1000.0..=1000.0).contains(v))
            || !self.aero_point.iter().all(|v| v.is_finite() && (-500.0..=500.0).contains(v))
            || !self.normal_area.iter().all(|v| v.is_finite() && (0.0..=1000.0).contains(v))
            || !self.group_inputs.iter().all(|v| v.is_finite() && (-1.0..=1.0).contains(v))
        {
            return Err("vehicles.Ground aerodynamic or group parameter out of range".into());
        }
        let mut seen_ids = BTreeSet::new();
        for i in 0..wheel_count {
            let id = self.ids.get(i).copied().unwrap_or(i as u32 + 1);
            if id == 0 || id > 16_777_215 || !seen_ids.insert(id) {
                return Err(format!("vehicles.Ground.ids[{i}] must be unique and in 1..=16777215"));
            }
            let ax = self.axes.get(i).copied().unwrap_or([0.0, -1.0, 0.0]);
            let len = sqrt_f32(ax[0] * ax[0] + ax[1] * ax[1] + ax[2] * ax[2]);
            if !ax.iter().all(|v| v.is_finite() && (-1.0..=1.0).contains(v))
                || len < 0.01
                || ax[1] >= -0.1
            {
                return Err(format!(
                    "vehicles.Ground.axes[{i}] must point downward with length >= 0.01"
                ));
            }
            let width = self.widths.get(i).copied().unwrap_or(0.22);
            if !width.is_finite() || !(0.01..=3.0).contains(&width) {
                return Err(format!("vehicles.Ground.widths[{i}] must be in [0.01, 3]"));
            }
            let group = self.groups.get(i).copied().unwrap_or(0);
            let axle = self.axle.get(i).copied().unwrap_or((i as u32) / 2 + 1);
            if group > 3 || axle as usize > MAX_AXLES {
                return Err(format!("vehicles.Ground group or axle out of range at slot {i}"));
            }
            let c = self
                .curve
                .get(i)
                .copied()
                .unwrap_or([0.11, 0.75, 0.88, 0.1]);
            if !c.iter().all(|v| v.is_finite() && (0.0..=10.0).contains(v))
                || c[1] <= c[0]
                || c[2] > 1.0
            {
                return Err(format!(
                    "vehicles.Ground.curve[{i}] requires slideSlip > peakSlip and tail <= 1"
                ));
            }
            let ds = self.drive_scale.get(i).copied().unwrap_or(1.0);
            if !ds.is_finite() || !(-1.0..=1.0).contains(&ds) {
                return Err(format!("vehicles.Ground.driveScale[{i}] must be in [-1, 1]"));
            }
            let sw = self.surface_wet.get(i).copied().unwrap_or(0.0);
            if !sw.is_finite() || !(0.0..=1.0).contains(&sw) {
                return Err(format!("vehicles.Ground.surfaceWet[{i}] must be in [0, 1]"));
            }
        }
        Ok(())
    }
}

// ============================================================================
// Entity Component 3: `vehicles.Drive`
// ============================================================================

pub fn default_torque_curve() -> Vec<[f32; 2]> {
    vec![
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

pub fn default_gear_ratios() -> Vec<f32> {
    vec![3.42, 2.19, 1.54, 1.16, 0.92, 0.75, 0.65, 0.55]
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
    /// Strictly increasing `[rpm, torqueNm]` points for combustion engine (at least 2).
    #[pe(min = 0.0, max = 50000.0)]
    pub curve: Vec<[f32; 2]>,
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
    /// Number of forward gears (`>= 1`).
    #[pe(min = 1)]
    pub gear_count: u32,
    /// Initial engaged gear (`-1` reverse, `0` neutral, `1..=gearCount`).
    #[pe(min = -1)]
    pub gear: i32,
    /// Initial pending gear target.
    #[pe(min = -1)]
    pub pending_gear: i32,
    /// Forward gear ratios (at least `gearCount` entries).
    #[pe(min = 0.01, max = 100.0)]
    pub ratios: Vec<f32>,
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
            return Err(format!("vehicles.Drive.gearCount must be in 1..={MAX_GEARS}"));
        }
        if self.ratios.len() < self.gear_count as usize {
            return Err(format!(
                "vehicles.Drive.ratios has {} entries, need at least {}",
                self.ratios.len(),
                self.gear_count
            ));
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
                .take(self.gear_count as usize)
                .all(|r| r.is_finite() && (0.01..=100.0).contains(r))
        {
            return Err("vehicles.Drive parameter out of valid range".into());
        }
        if self.model == 1 {
            if self.idle_rpm >= self.redline {
                return Err("vehicles.Drive combustion requires idleRPM < redline".into());
            }
            if self.curve.len() < 2 || self.curve.len() > MAX_GEARS {
                return Err("vehicles.Drive.curve must contain at least 2 RPM/torque points".into());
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

/// Modular propulsion, aerofoils, rudders, and hover cushion slots (`>= 0`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "vehicles.Parts",
    summary = "Modular thrusters (1), wings (2), air props (3), marine screws (4), rudders (5), and hover cushions (6)."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct PartsComponent {
    /// Active part count (`>= 0`).
    #[pe(min = 0)]
    pub count: u32,
    /// Stable numeric part IDs (`1..=16777215`).
    #[pe(min = 0, max = 16777215)]
    pub ids: Vec<u32>,
    /// Part kind per slot (`1` thruster, `2` wing, `3` air prop, `4` screw, `5` rudder, `6` hover).
    #[pe(min = 0, max = 6)]
    pub kind: Vec<u32>,
    /// Local mount position per part in body frame (m).
    #[pe(min = -5000.0, max = 5000.0)]
    pub mounts: Vec<V>,
    /// Local primary axis (thrust / chord / hover up) per part.
    #[pe(min = -1.0, max = 1.0)]
    pub axes: Vec<V>,
    /// Local lift/steering reference normal per part.
    #[pe(min = -1.0, max = 1.0)]
    pub up: Vec<V>,
    /// Primary tuning parameters per part kind.
    #[pe(min = -10000000.0, max = 10000000.0)]
    pub tuning: Vec<Q>,
    /// Secondary parameters per part kind (freeSpeed/rpm/radius/wash, or hover range/radius).
    #[pe(min = -100000.0, max = 16777215.0)]
    pub extra: Vec<Q>,
    /// Aerofoil/rudder 4-point lift coefficient curve.
    #[pe(min = -8.0, max = 8.0)]
    pub lift: Vec<Q>,
    /// Aerofoil/rudder 4-point drag coefficient curve.
    #[pe(min = 0.0, max = 10.0)]
    pub drag: Vec<Q>,
    /// Initial `[primary, vector]` control values per slot (`[-1, 1]`).
    #[pe(min = -1.0, max = 1.0)]
    pub controls: Vec<[f32; 2]>,
    /// Control authority owner ID (`1..=16777215`).
    #[pe(min = 1, max = 16777215)]
    pub owner: u32,
    /// Authored ambient wind vector (m/s).
    #[pe(min = -1000.0, max = 1000.0)]
    pub wind: V,
    /// Hover probe collision layer mask.
    #[pe(min = 1, max = 4294967295)]
    pub mask: u32,
    /// Low-32-bit active part bitmask (`bit i`; slots `>= 32` default active or use `activeSlots`).
    #[pe(min = 0)]
    pub active: u32,
    /// Optional arbitrary-length per-part active flags (overrides `active` when non-empty).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub active_slots: Vec<bool>,
    /// Control hold timeout in ticks (`0` holds indefinitely).
    #[pe(min = 0, max = 36000)]
    pub hold: u32,
}

impl Default for PartsComponent {
    fn default() -> Self {
        Self {
            count: 0,
            ids: default_sequential_ids(),
            kind: vec![0; DEFAULT_SLOTS],
            mounts: vec![[0.0; 3]; DEFAULT_SLOTS],
            axes: vec![[0.0, 0.0, -1.0]; DEFAULT_SLOTS],
            up: vec![[0.0, 1.0, 0.0]; DEFAULT_SLOTS],
            tuning: vec![[0.0; 4]; DEFAULT_SLOTS],
            extra: vec![[0.0; 4]; DEFAULT_SLOTS],
            lift: vec![[0.0, 1.1, 0.62, 0.0]; DEFAULT_SLOTS],
            drag: vec![[0.018, 0.11, 0.5, 1.4]; DEFAULT_SLOTS],
            controls: vec![[0.0; 2]; DEFAULT_SLOTS],
            owner: 1,
            wind: [0.0; 3],
            mask: u32::MAX,
            active: u32::MAX,
            active_slots: Vec::new(),
            hold: 0,
        }
    }
}

impl PartsComponent {
    pub fn ensure_len(&mut self) {
        let n = (self.count as usize).max(DEFAULT_SLOTS);
        while self.ids.len() < n {
            self.ids.push(self.ids.len() as u32 + 1);
        }
        if self.kind.len() < n {
            self.kind.resize(n, 0);
        }
        if self.mounts.len() < n {
            self.mounts.resize(n, [0.0; 3]);
        }
        if self.axes.len() < n {
            self.axes.resize(n, [0.0, 0.0, -1.0]);
        }
        if self.up.len() < n {
            self.up.resize(n, [0.0, 1.0, 0.0]);
        }
        if self.tuning.len() < n {
            self.tuning.resize(n, [0.0; 4]);
        }
        if self.extra.len() < n {
            self.extra.resize(n, [0.0; 4]);
        }
        if self.lift.len() < n {
            self.lift.resize(n, [0.0, 1.1, 0.62, 0.0]);
        }
        if self.drag.len() < n {
            self.drag.resize(n, [0.018, 0.11, 0.5, 1.4]);
        }
        if self.controls.len() < n {
            self.controls.resize(n, [0.0; 2]);
        }
    }

    pub fn is_slot_active(&self, i: usize) -> bool {
        if let Some(&b) = self.active_slots.get(i) {
            b
        } else if i < 32 {
            (self.active & (1u32 << i)) != 0
        } else {
            true
        }
    }

    pub fn set_slot_active(&mut self, i: usize, on: bool, count: usize) {
        if i < 32 {
            if on {
                self.active |= 1u32 << i;
            } else {
                self.active &= !(1u32 << i);
            }
        }
        if !self.active_slots.is_empty() || i >= 32 {
            let len = count.max(i + 1);
            if self.active_slots.len() < len {
                let start = self.active_slots.len();
                self.active_slots.reserve(len - start);
                for k in start..len {
                    let bit = if k < 32 {
                        (self.active & (1u32 << k)) != 0
                    } else {
                        true
                    };
                    self.active_slots.push(bit);
                }
            }
            self.active_slots[i] = on;
        }
    }

    pub fn hover_count(&self) -> usize {
        let n = (self.count as usize).min(self.kind.len());
        self.kind[..n]
            .iter()
            .filter(|&&k| k == part_kind::HOVER)
            .count()
    }

    pub fn validate(&self) -> Result<()> {
        let n = self.count as usize;
        if n > MAX_PARTS {
            return Err(format!("vehicles.Parts.count must be in 0..={MAX_PARTS}"));
        }
        if n > self.kind.len() {
            return Err(format!(
                "vehicles.Parts.kind has {} entries, need at least {n}",
                self.kind.len()
            ));
        }
        if !(1..=16_777_215).contains(&self.owner) {
            return Err("vehicles.Parts.owner must be in 1..=16777215".into());
        }
        if self.mask == 0 || self.hold > 36_000 {
            return Err("vehicles.Parts mask or hold out of range".into());
        }
        if !self.wind.iter().all(|v| v.is_finite() && (-1000.0..=1000.0).contains(v)) {
            return Err("vehicles.Parts.wind out of [-1000, 1000]".into());
        }
        let mut seen_ids = BTreeSet::new();
        for i in 0..n {
            let id = self.ids.get(i).copied().unwrap_or(i as u32 + 1);
            if id == 0 || id > 16_777_215 || !seen_ids.insert(id) {
                return Err(format!("vehicles.Parts.ids[{i}] must be unique and in 1..=16777215"));
            }
            let k = self.kind[i];
            if !(part_kind::THRUSTER..=part_kind::HOVER).contains(&k) {
                return Err(format!("vehicles.Parts.kind[{i}] must be in 1..=6"));
            }
            let mount = self.mounts.get(i).copied().unwrap_or([0.0; 3]);
            if !mount.iter().all(|v| v.is_finite() && (-5000.0..=5000.0).contains(v)) {
                return Err(format!("vehicles.Parts.mounts[{i}] out of [-5000, 5000]"));
            }
            let ax = self.axes.get(i).copied().unwrap_or([0.0, 0.0, -1.0]);
            if !ax.iter().all(|v| v.is_finite() && (-1.0..=1.0).contains(v))
                || sqrt_f32(ax[0] * ax[0] + ax[1] * ax[1] + ax[2] * ax[2]) < 1e-5
            {
                return Err(format!("vehicles.Parts.axes[{i}] must be a nonzero vector in [-1, 1]"));
            }
            let up = self.up.get(i).copied().unwrap_or([0.0, 1.0, 0.0]);
            let tuning = self.tuning.get(i).copied().unwrap_or([0.0; 4]);
            let extra = self.extra.get(i).copied().unwrap_or([0.0; 4]);
            let lift = self
                .lift
                .get(i)
                .copied()
                .unwrap_or([0.0, 1.1, 0.62, 0.0]);
            let drag = self
                .drag
                .get(i)
                .copied()
                .unwrap_or([0.018, 0.11, 0.5, 1.4]);
            let ctrl = self.controls.get(i).copied().unwrap_or([0.0; 2]);
            if !up.iter().all(|v| v.is_finite() && (-1.0..=1.0).contains(v))
                || !tuning.iter().all(|v| v.is_finite() && (-1e7..=1e7).contains(v))
                || !extra.iter().all(|v| v.is_finite() && (-1e5..=16_777_215.0).contains(v))
                || !lift.iter().all(|v| v.is_finite() && (-8.0..=8.0).contains(v))
                || !drag.iter().all(|v| v.is_finite() && (0.0..=10.0).contains(v))
                || !ctrl.iter().all(|v| v.is_finite() && (-1.0..=1.0).contains(v))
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

fn default_wheel_slot_offset() -> u32 {
    DEFAULT_SLOTS as u32
}

/// Composite rigid-body mass distribution and prepared detachable sub-bodies.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "vehicles.Mass",
    summary = "Composite rigid-body mass frame, off-diagonal inertia products, and prepared detachable child bodies."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct MassComponent {
    /// Number of prepared detachable solid entries (`>= 0`).
    #[pe(min = 0)]
    pub count: u32,
    /// Permanent base `[massKg, cx, cy, cz]` in body coordinates.
    #[pe(min = -1000000.0, max = 1000000.0)]
    pub base: Q,
    /// Permanent base body-space diagonal inertia `[Ixx, Iyy, Izz]` (kg·m²).
    #[pe(min = 0.0, max = 10000000000000.0)]
    pub inertia: V,
    /// Slot offset separating Parts slots (`< wheelSlotOffset`) from Ground wheel slots (`>= wheelSlotOffset`).
    #[serde(default = "default_wheel_slot_offset")]
    #[pe(min = 1)]
    pub wheel_slot_offset: u32,
    /// Detachable slot indices (`< wheelSlotOffset` = Parts slot, `>= wheelSlotOffset` = Ground wheel slot).
    #[pe(min = 0)]
    pub slots: Vec<u32>,
    /// Prepared independent child body entity IDs for each detachable solid.
    pub free: Vec<Option<String>>,
    /// Detachable solid `[massKg, x, y, z]` in body coordinates.
    #[pe(min = -1000000.0, max = 1000000.0)]
    pub solids: Vec<Q>,
    /// Detachable solid body-space diagonal inertia `[Ixx, Iyy, Izz]`.
    #[pe(min = 0.0, max = 10000000000000.0)]
    pub moments: Vec<V>,
    /// Permanent base body-space off-diagonal inertia products `[Iyz, Izx, Ixy]`.
    #[pe(min = -10000000000000.0, max = 10000000000000.0)]
    pub fixed_products: V,
    /// Detachable solid off-diagonal inertia products `[Iyz, Izx, Ixy]`.
    #[pe(min = -10000000000000.0, max = 10000000000000.0)]
    pub products: Vec<V>,
}

impl Default for MassComponent {
    fn default() -> Self {
        Self {
            count: 0,
            base: [0.0; 4],
            inertia: [0.0; 3],
            wheel_slot_offset: default_wheel_slot_offset(),
            slots: vec![0; DEFAULT_SLOTS],
            free: vec![None; DEFAULT_SLOTS],
            solids: vec![[0.0; 4]; DEFAULT_SLOTS],
            moments: vec![[0.0; 3]; DEFAULT_SLOTS],
            fixed_products: [0.0; 3],
            products: vec![[0.0; 3]; DEFAULT_SLOTS],
        }
    }
}

impl MassComponent {
    pub fn ensure_len(&mut self) {
        let n = (self.count as usize).max(DEFAULT_SLOTS);
        if self.slots.len() < n {
            self.slots.resize(n, 0);
        }
        if self.free.len() < n {
            self.free.resize(n, None);
        }
        if self.solids.len() < n {
            self.solids.resize(n, [0.0; 4]);
        }
        if self.moments.len() < n {
            self.moments.resize(n, [0.0; 3]);
        }
        if self.products.len() < n {
            self.products.resize(n, [0.0; 3]);
        }
    }

    pub fn validate(&self, owner_id: &str) -> Result<()> {
        let n = self.count as usize;
        if n > MAX_PARTS {
            return Err(format!("vehicles.Mass.count must be in 0..={MAX_PARTS}"));
        }
        if self.wheel_slot_offset == 0 {
            return Err("vehicles.Mass.wheelSlotOffset must be >= 1".into());
        }
        if self.slots.len() < n
            || self.free.len() < n
            || self.solids.len() < n
            || self.moments.len() < n
            || self.products.len() < n
        {
            return Err(format!("vehicles.Mass arrays must have at least {n} entries"));
        }
        if !self.base.iter().all(|v| v.is_finite() && (-1e6..=1e6).contains(v))
            || !self.inertia.iter().all(|v| v.is_finite() && (0.0..=1e13).contains(v))
            || !self.fixed_products.iter().all(|v| v.is_finite() && (-1e13..=1e13).contains(v))
        {
            return Err("vehicles.Mass base mass/inertia out of valid range".into());
        }
        let mut seen_slots = BTreeSet::new();
        let mut seen_free = BTreeSet::new();
        for i in 0..n {
            if !seen_slots.insert(self.slots[i]) {
                return Err(format!("vehicles.Mass.slots[{i}] duplicate slot {}", self.slots[i]));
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
            if !seen_free.insert(child) {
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
    pub wheels: Vec<Q>,
    pub forces: Vec<Q>,
    pub slip: Vec<Q>,
    pub torques: Vec<Q>,
    pub points: Vec<V>,
    pub normals: Vec<V>,
    pub support: Vec<u32>,
    pub material: Vec<u32>,
    pub contact_speed: Vec<V>,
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
    pub events: Vec<Q>,
    pub sequence: u32,
    pub assisted: Q,
    /// By how much what hangs on the car changed its velocity and its turning
    /// speed in the last tick. The tires expect the same again.
    pub pull: [V; 2],
    /// The velocities that the plugin expects after this tick. Only set while
    /// the tick runs.
    pub foreseen: Option<[V; 2]>,
}

impl VehicleRuntime {
    pub fn for_count(count: usize) -> Self {
        let n = count.max(DEFAULT_SLOTS);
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
            wheels: vec![[0.0; 4]; n],
            forces: vec![[0.0; 4]; n],
            slip: vec![[0.0; 4]; n],
            torques: vec![[0.0; 4]; n],
            points: vec![[0.0; 3]; n],
            normals: vec![[0.0; 3]; n],
            support: vec![0; n],
            material: vec![0; n],
            contact_speed: vec![[0.0; 3]; n],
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
            events: Vec::new(),
            sequence: 0,
            assisted: [0.0; 4],
            pull: [[0.0; 3]; 2],
            foreseen: None,
        }
    }

    pub fn ensure_len(&mut self, count: usize) {
        let n = count.max(DEFAULT_SLOTS);
        if self.wheels.len() < n {
            self.wheels.resize(n, [0.0; 4]);
        }
        if self.forces.len() < n {
            self.forces.resize(n, [0.0; 4]);
        }
        if self.slip.len() < n {
            self.slip.resize(n, [0.0; 4]);
        }
        if self.torques.len() < n {
            self.torques.resize(n, [0.0; 4]);
        }
        if self.points.len() < n {
            self.points.resize(n, [0.0; 3]);
        }
        if self.normals.len() < n {
            self.normals.resize(n, [0.0; 3]);
        }
        if self.support.len() < n {
            self.support.resize(n, 0);
        }
        if self.material.len() < n {
            self.material.resize(n, 0);
        }
        if self.contact_speed.len() < n {
            self.contact_speed.resize(n, [0.0; 3]);
        }
    }
}

impl Default for VehicleRuntime {
    fn default() -> Self {
        Self::for_count(DEFAULT_SLOTS)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct GroundRuntime {
    pub detached: Vec<u32>,
    pub assistance: Vec<[f32; 2]>,
    pub condition: Vec<f32>,
    pub contact_limit: Vec<u32>,
    pub wet_stamp: Vec<u32>,
    pub wet_source: Vec<u32>,
    pub wind_stamp: u32,
    pub wind_source: u32,
}

impl GroundRuntime {
    pub fn for_count(count: usize) -> Self {
        let n = count.max(DEFAULT_SLOTS);
        Self {
            detached: vec![0; n],
            assistance: vec![[0.0; 2]; n],
            condition: vec![0.0; n],
            contact_limit: vec![0; n],
            wet_stamp: vec![0; n],
            wet_source: vec![0; n],
            wind_stamp: 0,
            wind_source: 0,
        }
    }

    pub fn ensure_len(&mut self, count: usize) {
        let n = count.max(DEFAULT_SLOTS);
        if self.detached.len() < n {
            self.detached.resize(n, 0);
        }
        if self.assistance.len() < n {
            self.assistance.resize(n, [0.0; 2]);
        }
        if self.condition.len() < n {
            self.condition.resize(n, 0.0);
        }
        if self.contact_limit.len() < n {
            self.contact_limit.resize(n, 0);
        }
        if self.wet_stamp.len() < n {
            self.wet_stamp.resize(n, 0);
        }
        if self.wet_source.len() < n {
            self.wet_source.resize(n, 0);
        }
    }
}

impl Default for GroundRuntime {
    fn default() -> Self {
        Self::for_count(DEFAULT_SLOTS)
    }
}

#[derive(Clone, Debug, PartialEq)]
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
    pub axles: Vec<Q>,
}

impl Default for DriveRuntime {
    fn default() -> Self {
        Self {
            crank: 0.0,
            remaining: 0,
            next_shift: 0,
            shaft: 0.0,
            slip: 0.0,
            engagement: 0.0,
            engine_torque: 0.0,
            axle_torque: 0.0,
            phase: 0.0,
            axles: vec![[0.0; 4]; DEFAULT_AXLES],
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PartsRuntime {
    pub provider: Vec<u32>,
    pub stamp: Vec<u32>,
    pub height: Vec<f32>,
    pub flow: Vec<V>,
    pub wetness: Vec<f32>,
    pub applied: Vec<[f32; 2]>,
    pub force: Vec<V>,
    pub moment: Vec<V>,
    pub point: Vec<V>,
    pub velocity: Vec<V>,
    pub relative: Vec<V>,
    pub motion: Vec<Q>,
    pub state: Vec<Q>,
    pub limit: Vec<u32>,
    pub source: Vec<u32>,
    pub source_tick: Vec<u32>,
    pub available: Vec<u32>,
    pub body: Vec<u32>,
    pub tick: u32,
    pub detached: Vec<u32>,
    pub input_tick: Vec<u32>,
}

impl PartsRuntime {
    pub fn for_count(count: usize) -> Self {
        let n = count.max(DEFAULT_SLOTS);
        Self {
            provider: vec![0; n],
            stamp: vec![0; n],
            height: vec![0.0; n],
            flow: vec![[0.0; 3]; n],
            wetness: vec![0.0; n],
            applied: vec![[0.0; 2]; n],
            force: vec![[0.0; 3]; n],
            moment: vec![[0.0; 3]; n],
            point: vec![[0.0; 3]; n],
            velocity: vec![[0.0; 3]; n],
            relative: vec![[0.0; 3]; n],
            motion: vec![[0.0; 4]; n],
            state: vec![[0.0; 4]; n],
            limit: vec![0; n],
            source: vec![0; n],
            source_tick: vec![0; n],
            available: vec![0; n],
            body: vec![0; n],
            tick: 0,
            detached: vec![0; n],
            input_tick: vec![0; n],
        }
    }

    pub fn ensure_len(&mut self, count: usize) {
        let n = count.max(DEFAULT_SLOTS);
        if self.provider.len() < n {
            self.provider.resize(n, 0);
        }
        if self.stamp.len() < n {
            self.stamp.resize(n, 0);
        }
        if self.height.len() < n {
            self.height.resize(n, 0.0);
        }
        if self.flow.len() < n {
            self.flow.resize(n, [0.0; 3]);
        }
        if self.wetness.len() < n {
            self.wetness.resize(n, 0.0);
        }
        if self.applied.len() < n {
            self.applied.resize(n, [0.0; 2]);
        }
        if self.force.len() < n {
            self.force.resize(n, [0.0; 3]);
        }
        if self.moment.len() < n {
            self.moment.resize(n, [0.0; 3]);
        }
        if self.point.len() < n {
            self.point.resize(n, [0.0; 3]);
        }
        if self.velocity.len() < n {
            self.velocity.resize(n, [0.0; 3]);
        }
        if self.relative.len() < n {
            self.relative.resize(n, [0.0; 3]);
        }
        if self.motion.len() < n {
            self.motion.resize(n, [0.0; 4]);
        }
        if self.state.len() < n {
            self.state.resize(n, [0.0; 4]);
        }
        if self.limit.len() < n {
            self.limit.resize(n, 0);
        }
        if self.source.len() < n {
            self.source.resize(n, 0);
        }
        if self.source_tick.len() < n {
            self.source_tick.resize(n, 0);
        }
        if self.available.len() < n {
            self.available.resize(n, 0);
        }
        if self.body.len() < n {
            self.body.resize(n, 0);
        }
        if self.detached.len() < n {
            self.detached.resize(n, 0);
        }
        if self.input_tick.len() < n {
            self.input_tick.resize(n, 0);
        }
    }
}

impl Default for PartsRuntime {
    fn default() -> Self {
        Self::for_count(DEFAULT_SLOTS)
    }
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
    pub attached: Vec<bool>,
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
            attached: Vec::new(),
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
        Self::new_for_wheels(config, DEFAULT_SLOTS)
    }

    pub fn new_for_wheels(mut config: GroundComponent, wheel_count: usize) -> Self {
        config.ensure_len(wheel_count);
        let runtime = GroundRuntime::for_count(wheel_count);
        Self { config, runtime }
    }

    pub fn is_slot_active(&self, i: usize) -> bool {
        self.config.is_slot_active(i)
    }

    pub fn set_slot_active(&mut self, i: usize, on: bool, count: usize) {
        self.config.set_slot_active(i, on, count);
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
    pub fn new(mut config: PartsComponent) -> Self {
        config.ensure_len();
        let runtime = PartsRuntime::for_count(config.count as usize);
        Self { config, runtime }
    }

    pub fn is_slot_active(&self, i: usize) -> bool {
        self.config.is_slot_active(i)
    }

    pub fn set_slot_active(&mut self, i: usize, on: bool, count: usize) {
        self.config.set_slot_active(i, on, count);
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
    pub fn new(mut config: MassComponent) -> Self {
        config.ensure_len();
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
            "wheelSlotOffset": self.config.wheel_slot_offset,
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
        mut vehicle: VehicleComponent,
        ground: Option<GroundComponent>,
        drive: Option<DriveComponent>,
        parts: Option<PartsComponent>,
        mass: Option<MassComponent>,
    ) -> Self {
        vehicle.ensure_len();
        let wheel_count = vehicle.count as usize;
        Self {
            vehicle,
            runtime: VehicleRuntime::for_count(wheel_count),
            ground: ground.map(|g| GroundEntry::new_for_wheels(g, wheel_count)),
            drive: drive.map(DriveEntry::new),
            parts: parts.map(PartsEntry::new),
            mass: mass.map(MassEntry::new),
        }
    }

    pub fn ensure_len(&mut self) {
        self.vehicle.ensure_len();
        let wheel_count = self.vehicle.count as usize;
        self.runtime.ensure_len(wheel_count);
        if let Some(g) = &mut self.ground {
            g.config.ensure_len(wheel_count);
            g.runtime.ensure_len(wheel_count);
        }
        if let Some(p) = &mut self.parts {
            p.config.ensure_len();
            p.runtime.ensure_len(p.config.count as usize);
        }
        if let Some(m) = &mut self.mass {
            m.config.ensure_len();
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
