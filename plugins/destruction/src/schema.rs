//! Unified schema for `pe-destruction`: project-level `DestructionConfig`
//! (`game.pluginConfigs["destruction"]`) and all 9 entity components
//! (`destruction.Collection`, `destruction.Links`, `destruction.Dispatch`,
//! `destruction.Scheduled`, `destruction.History`, `destruction.ContactTail`,
//! `destruction.Node`, `destruction.FragmentPolicy`, `destruction.Debris`).
//!
//! All spatial quantities are SI metres (world Y up), impulses N·s, densities kg/m³,
//! and fixed simulation ticks run at 60 Hz.

use crate::sets::{Edge, Flags, PartSet, Size};
use crate::{
    B, DEBRIS_PALETTE, DEFAULT_DEBRIS_PACKETS, H, MAX_BONDS, MAX_DEBRIS_PACKETS,
    MAX_DEBRIS_PALETTE, MAX_PARTS, MAX_POOL, MAX_SCHEDULED_FIELDS, N, P, PAYLOAD_WORDS, S,
};
use pe_macros::PluginComponent;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use world::{Issue, Project, Result, valid_id};

/// Short component names recognized under `PluginData["destruction.<Name>"]`
/// and legacy `Extensions["destruction"]["<Name>"]`.
pub const COMPONENT_NAMES: [&str; 10] = [
    "Collection",
    "Links",
    "Dispatch",
    "Scheduled",
    "History",
    "ContactTail",
    "Node",
    "FragmentPolicy",
    "Debris",
    "Breakable",
];

fn is_false(value: &bool) -> bool {
    !value
}
fn is_true(value: &bool) -> bool {
    *value
}
fn is_zero_u32(value: &u32) -> bool {
    *value == 0
}
fn is_zero_f32(value: &f32) -> bool {
    *value == 0.0
}
fn default_one_f32() -> f32 {
    1.0
}
fn is_one_f32(value: &f32) -> bool {
    (*value - 1.0).abs() < 1e-6
}
fn default_true() -> bool {
    true
}
fn default_max_debris_packets() -> u32 {
    DEFAULT_DEBRIS_PACKETS as u32
}
fn default_max_debris_fragments() -> u32 {
    2048
}
fn default_wind() -> f32 {
    0.1
}
fn default_one_u32() -> u32 {
    1
}
fn default_active() -> u32 {
    N as u32
}
fn default_rate() -> u32 {
    8
}
fn default_layer() -> u32 {
    16
}
fn default_mask() -> u32 {
    u32::MAX
}
fn default_quat() -> [f32; 4] {
    [0.0, 0.0, 0.0, 1.0]
}
fn default_launch() -> [f32; 4] {
    [0.0, 2.2, 0.0, 2.4]
}
fn default_physics() -> [f32; 4] {
    [0.054, 11.0, 9.81, 0.38]
}
fn default_cleanup() -> [f32; 4] {
    [4.6, 0.4, 3.4, 1.0]
}
fn default_capacity() -> u32 {
    800
}
fn default_cues() -> u32 {
    2
}

/// Optional material response override in `DestructionConfig::materials`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct MaterialOverride {
    pub density: Option<f32>,
    pub friction: Option<f32>,
    pub restitution: Option<f32>,
    pub brittleness: Option<f32>,
    pub resistance: Option<f32>,
    pub retention: Option<f32>,
    pub interior: Option<String>,
}

impl MaterialOverride {
    pub fn validate(&self, name: &str) -> Result<()> {
        if let Some(v) = self.density
            && (!v.is_finite() || !(0.001..=1.0e5).contains(&v))
        {
            return Err(format!("destruction.materials.{name}.density out of [0.001, 100000]"));
        }
        if let Some(v) = self.friction
            && (!v.is_finite() || !(0.0..=4.0).contains(&v))
        {
            return Err(format!("destruction.materials.{name}.friction out of [0, 4]"));
        }
        if let Some(v) = self.restitution
            && (!v.is_finite() || !(0.0..=1.0).contains(&v))
        {
            return Err(format!("destruction.materials.{name}.restitution out of [0, 1]"));
        }
        if let Some(v) = self.brittleness
            && (!v.is_finite() || !(0.0..=1.0).contains(&v))
        {
            return Err(format!("destruction.materials.{name}.brittleness out of [0, 1]"));
        }
        if let Some(v) = self.resistance
            && (!v.is_finite() || !(1.0e-5..=1.0e4).contains(&v))
        {
            return Err(format!("destruction.materials.{name}.resistance out of [1e-5, 10000]"));
        }
        if let Some(v) = self.retention
            && (!v.is_finite() || !(0.0..=1.0).contains(&v))
        {
            return Err(format!("destruction.materials.{name}.retention out of [0, 1]"));
        }
        if let Some(ref s) = self.interior
            && !valid_id(s)
        {
            return Err(format!("destruction.materials.{name}.interior must be a valid id"));
        }
        Ok(())
    }
}

/// Inline destructible assembly specification optionally declared in `DestructionConfig::assemblies`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct AssemblySpec {
    pub id: String,
    pub collection: CollectionComponent,
    pub links: LinksComponent,
    pub dispatch: DispatchComponent,
    #[serde(default)]
    pub scheduled: ScheduledComponent,
    #[serde(default)]
    pub history: HistoryComponent,
    #[serde(default)]
    pub contact_tail: ContactTailComponent,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fragment_policy: Option<FragmentPolicyComponent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub debris: Option<DebrisComponent>,
}

impl AssemblySpec {
    pub fn validate(&self) -> Result<()> {
        if !valid_id(&self.id) {
            return Err(format!("destruction.assemblies id {:?} is invalid", self.id));
        }
        self.collection.validate()?;
        self.links.validate()?;
        self.dispatch.validate()?;
        self.scheduled.validate()?;
        if let Some(ref fp) = self.fragment_policy {
            fp.validate()?;
        }
        if let Some(ref d) = self.debris {
            d.validate()?;
        }
        Ok(())
    }
}

/// Project-level configuration stored under `game.pluginConfigs["destruction"]`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct DestructionConfig {
    /// Master enable switch (`true` by default).
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Global maximum GPU debris impact packets emitted per tick (`1..=4096`, default `64`).
    #[serde(default = "default_max_debris_packets")]
    pub max_debris_packets: u32,
    /// Global cosmetic debris fragment budget (`0..=65536`, default `2048`).
    #[serde(default = "default_max_debris_fragments")]
    pub max_debris_fragments: u32,
    /// Default cosmetic debris landing floor height in metres.
    #[serde(default)]
    pub default_floor: f32,
    /// Default cosmetic debris wind coupling factor (`0..=4`).
    #[serde(default = "default_wind")]
    pub default_wind: f32,
    /// Automatically sample `AtmosphereField` wind when available for debris drift.
    #[serde(default = "default_true")]
    pub couple_atmosphere: bool,
    /// Automatically sample `WaterField` for dynamic fragment water-entry splash bursts.
    #[serde(default = "default_true")]
    pub couple_ocean: bool,
    /// Global minimum normal impulse floor (N·s) applied to contact loads (`>= 0`).
    #[serde(default)]
    pub min_impact_floor: f32,
    /// Optional material response overrides keyed by material name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub materials: BTreeMap<String, MaterialOverride>,
    /// Optional inline destructible assemblies (merged with entity-attached components).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assemblies: Vec<AssemblySpec>,
    /// Lumps of breakable models that may be physics bodies at one time (`0..=4096`, default
    /// `160`). More of them fall on their own and hit only the ground.
    #[serde(default = "default_loose_bodies", skip_serializing_if = "is_default_loose_bodies")]
    pub loose_bodies: u32,
}

fn default_loose_bodies() -> u32 {
    160
}
fn is_default_loose_bodies(n: &u32) -> bool {
    *n == default_loose_bodies()
}

impl Default for DestructionConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_debris_packets: default_max_debris_packets(),
            max_debris_fragments: default_max_debris_fragments(),
            default_floor: 0.0,
            default_wind: default_wind(),
            couple_atmosphere: true,
            couple_ocean: true,
            min_impact_floor: 0.0,
            materials: BTreeMap::new(),
            assemblies: Vec::new(),
            loose_bodies: default_loose_bodies(),
        }
    }
}

impl DestructionConfig {
    /// Parse `game.pluginConfigs["destruction"]`, tolerating `null`/`true` or a JSON object.
    pub fn from_value(value: &Value) -> Result<Self> {
        match value {
            Value::Null | Value::Bool(true) => Ok(Self::default()),
            Value::Bool(false) => Err("destruction plugin is explicitly disabled".into()),
            other => world::parse_json_value::<Self>(other)
                .map_err(|e| format!("invalid destruction plugin config: {e}")),
        }
    }

    pub fn from_project(project: &Project) -> Result<Option<Self>> {
        let Some(raw) = project.game.plugin_configs.get("destruction") else {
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

    /// Returns `true` when `destruction` is enabled in `game.plugin_configs` OR any entity
    /// carries a `destruction.*` component (via `PluginData` or legacy `Extensions`).
    pub fn is_project_active(project: &Project) -> bool {
        if let Some(raw) = project.game.plugin_configs.get("destruction") {
            match raw {
                Value::Bool(false) => return false,
                Value::Object(m) if m.get("enabled") == Some(&Value::Bool(false)) => return false,
                _ => return true,
            }
        }
        project.scene.entities.iter().any(|e| {
            COMPONENT_NAMES
                .iter()
                .any(|short| read_entity_component_raw(e, short).is_some())
        })
    }

    pub fn validate(&self) -> Result<()> {
        if !(1..=MAX_DEBRIS_PACKETS as u32).contains(&self.max_debris_packets) {
            return Err(format!(
                "destruction.maxDebrisPackets must be within [1, {MAX_DEBRIS_PACKETS}]"
            ));
        }
        if self.max_debris_fragments > 65_536 {
            return Err("destruction.maxDebrisFragments must be within [0, 65536]".into());
        }
        if !self.default_floor.is_finite() || !(-1.0e5..=1.0e5).contains(&self.default_floor) {
            return Err("destruction.defaultFloor must be finite within [-100000, 100000]".into());
        }
        if !self.default_wind.is_finite() || !(0.0..=4.0).contains(&self.default_wind) {
            return Err("destruction.defaultWind must be within [0, 4]".into());
        }
        if !self.min_impact_floor.is_finite() || !(0.0..=1.0e7).contains(&self.min_impact_floor) {
            return Err("destruction.minImpactFloor must be within [0, 10000000]".into());
        }
        for (name, mat) in &self.materials {
            if !valid_id(name) {
                return Err(format!("destruction.materials key {name:?} is not a valid id"));
            }
            mat.validate(name)?;
        }
        if self.loose_bodies > 4096 {
            return Err("destruction.looseBodies must be within [0, 4096]".into());
        }
        let mut seen = BTreeSet::new();
        for asm in &self.assemblies {
            if !seen.insert(asm.id.as_str()) {
                return Err(format!("duplicate destruction assembly id {:?}", asm.id));
            }
            asm.validate()?;
        }
        Ok(())
    }

    /// Collect structured `world::Issue` entries for `SimPlugin::validate_project` and `AuthorPlugin::validate_project`.
    pub fn validate_project_issues(project: &Project) -> Vec<Issue> {
        let mut issues = Vec::new();
        if let Some(raw) = project.game.plugin_configs.get("destruction")
            && !matches!(raw, Value::Bool(false))
        {
            match Self::from_value(raw) {
                Ok(cfg) => {
                    if let Err(msg) = cfg.validate() {
                        issues.push(Issue {
                            rule: "destruction.config".into(),
                            path: "game.pluginConfigs.destruction".into(),
                            message: msg,
                        });
                    }
                }
                Err(msg) => issues.push(Issue {
                    rule: "destruction.config".into(),
                    path: "game.pluginConfigs.destruction".into(),
                    message: msg,
                }),
            }
        }

        issues.extend(crate::wreck::Wrecks::check(project).into_iter().map(|(id, message)| Issue {
            rule: "destruction.breakable".into(),
            path: format!("scene.entities.{id}.components.PluginData.destruction.Breakable"),
            message,
        }));
        for entity in &project.scene.entities {
            let eid = &entity.id;
            if let Some(val) = read_entity_component_raw(entity, "Collection") {
                match world::parse_json_value::<CollectionComponent>(val) {
                    Ok(c) => {
                        if let Err(msg) = c.validate() {
                            issues.push(Issue {
                                rule: "destruction.collection".into(),
                                path: format!("scene.entities.{eid}.components.PluginData.destruction.Collection"),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "destruction.collection".into(),
                        path: format!("scene.entities.{eid}.components.PluginData.destruction.Collection"),
                        message: format!("invalid destruction.Collection: {e}"),
                    }),
                }
            }
            if let Some(val) = read_entity_component_raw(entity, "Links") {
                match world::parse_json_value::<LinksComponent>(val) {
                    Ok(c) => {
                        if let Err(msg) = c.validate() {
                            issues.push(Issue {
                                rule: "destruction.links".into(),
                                path: format!("scene.entities.{eid}.components.PluginData.destruction.Links"),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "destruction.links".into(),
                        path: format!("scene.entities.{eid}.components.PluginData.destruction.Links"),
                        message: format!("invalid destruction.Links: {e}"),
                    }),
                }
            }
            if let Some(val) = read_entity_component_raw(entity, "Dispatch") {
                match world::parse_json_value::<DispatchComponent>(val) {
                    Ok(c) => {
                        if let Err(msg) = c.validate() {
                            issues.push(Issue {
                                rule: "destruction.dispatch".into(),
                                path: format!("scene.entities.{eid}.components.PluginData.destruction.Dispatch"),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "destruction.dispatch".into(),
                        path: format!("scene.entities.{eid}.components.PluginData.destruction.Dispatch"),
                        message: format!("invalid destruction.Dispatch: {e}"),
                    }),
                }
            }
            if let Some(val) = read_entity_component_raw(entity, "Scheduled") {
                match world::parse_json_value::<ScheduledComponent>(val) {
                    Ok(c) => {
                        if let Err(msg) = c.validate() {
                            issues.push(Issue {
                                rule: "destruction.scheduled".into(),
                                path: format!("scene.entities.{eid}.components.PluginData.destruction.Scheduled"),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "destruction.scheduled".into(),
                        path: format!("scene.entities.{eid}.components.PluginData.destruction.Scheduled"),
                        message: format!("invalid destruction.Scheduled: {e}"),
                    }),
                }
            }
            if let Some(val) = read_entity_component_raw(entity, "History") {
                if let Err(e) = world::parse_json_value::<HistoryComponent>(val) {
                    issues.push(Issue {
                        rule: "destruction.history".into(),
                        path: format!("scene.entities.{eid}.components.PluginData.destruction.History"),
                        message: format!("invalid destruction.History: {e}"),
                    });
                }
            }
            if let Some(val) = read_entity_component_raw(entity, "ContactTail") {
                if let Err(e) = world::parse_json_value::<ContactTailComponent>(val) {
                    issues.push(Issue {
                        rule: "destruction.contact_tail".into(),
                        path: format!("scene.entities.{eid}.components.PluginData.destruction.ContactTail"),
                        message: format!("invalid destruction.ContactTail: {e}"),
                    });
                }
            }
            if let Some(val) = read_entity_component_raw(entity, "Node") {
                match world::parse_json_value::<NodeComponent>(val) {
                    Ok(c) => {
                        if let Err(msg) = c.validate() {
                            issues.push(Issue {
                                rule: "destruction.node".into(),
                                path: format!("scene.entities.{eid}.components.PluginData.destruction.Node"),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "destruction.node".into(),
                        path: format!("scene.entities.{eid}.components.PluginData.destruction.Node"),
                        message: format!("invalid destruction.Node: {e}"),
                    }),
                }
            }
            if let Some(val) = read_entity_component_raw(entity, "FragmentPolicy") {
                match world::parse_json_value::<FragmentPolicyComponent>(val) {
                    Ok(c) => {
                        if let Err(msg) = c.validate() {
                            issues.push(Issue {
                                rule: "destruction.fragment_policy".into(),
                                path: format!("scene.entities.{eid}.components.PluginData.destruction.FragmentPolicy"),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "destruction.fragment_policy".into(),
                        path: format!("scene.entities.{eid}.components.PluginData.destruction.FragmentPolicy"),
                        message: format!("invalid destruction.FragmentPolicy: {e}"),
                    }),
                }
            }
            if let Some(val) = read_entity_component_raw(entity, "Debris") {
                match world::parse_json_value::<DebrisComponent>(val) {
                    Ok(c) => {
                        if let Err(msg) = c.validate() {
                            issues.push(Issue {
                                rule: "destruction.debris".into(),
                                path: format!("scene.entities.{eid}.components.PluginData.destruction.Debris"),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "destruction.debris".into(),
                        path: format!("scene.entities.{eid}.components.PluginData.destruction.Debris"),
                        message: format!("invalid destruction.Debris: {e}"),
                    }),
                }
            }
        }
        issues
    }
}

/// Read a destruction component from `plugin_data["destruction.<Name>"]`.
pub fn read_entity_component_raw<'a>(
    entity: &'a world::Entity,
    short_name: &str,
) -> Option<&'a Value> {
    let key = format!("destruction.{short_name}");
    entity.components.plugin_data.get(&key)
}

// ============================================================================
// Entity Components (9 PluginComponent Structs)
// ============================================================================

/// Structural assembly descriptor binding parts, holders, support, and contact scaling.
///
/// Assemblies of up to 32 parts and 96 bonds write every set of parts as one integer mask. Wider
/// ones write arrays of words. `sets` has the forms and the array lengths of each size.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "destruction.Collection",
    summary = "Destructible structural assembly of up to 4096 physical parts, with holders, support frame, and impact scaling."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct CollectionComponent {
    /// Authored assembly revision identifier (nonzero when bound).
    pub revision: u32,
    /// Number of physical parts in this assembly (`1..=4096`).
    #[serde(default = "default_one_u32")]
    #[pe(min = 1, max = 4096)]
    pub count: u32,
    /// Number of structural bonds in `Links` (`0..=16384`).
    #[pe(min = 0, max = 16384)]
    pub bonds: u32,
    /// True when the assembly is unanchored/free-floating from creation.
    pub free: bool,
    /// Stable numeric key per physical part.
    pub part: Vec<u32>,
    /// Local-space proxy center per part in metres.
    pub local: Vec<[f32; 3]>,
    /// Stable numeric material tag per part.
    pub material: Vec<u32>,
    /// Kinematic holder entity IDs for supported parts.
    pub hold: Vec<Option<String>>,
    /// Local-space conservative proxy half-extents per part in metres.
    pub radius: Vec<[f32; 3]>,
    /// Rest translation of the assembly relative to world or `support`.
    pub rest: [f32; 3],
    /// Rest orientation quaternion `[x, y, z, w]`.
    #[serde(default = "default_quat")]
    pub rotation: [f32; 4],
    /// Whether explicit per-holder pivots/rotations differ from `local`/identity.
    pub holder_frames: bool,
    /// Explicit local-space holder pivots.
    pub holder_pivot: Vec<[f32; 3]>,
    /// Explicit local-space holder rotations `[x, y, z, w]`.
    pub holder_rotation: Vec<[f32; 4]>,
    /// Optional external supporting body entity ID.
    pub support: Option<String>,
    /// Initial anchored parts for restoration. An integer mask, or words of 32 parts in a wider assembly.
    #[pe(schema = "crate::sets::part_set_schema")]
    pub original: PartSet,
    /// Maximum concurrent dynamic fragment bodies (`1..=8192`).
    #[serde(default = "default_active")]
    #[pe(min = 1, max = 8192)]
    pub active: u32,
    /// Maximum bond state changes committed per tick (`1..=16384`). Bonds that `split` breaks do not count.
    #[serde(default = "default_rate")]
    #[pe(min = 1, max = 16384)]
    pub rate: u32,
    /// Divide a loose group that no pool body was made for between smaller pool bodies, and break
    /// the bonds between them. Without it such a break is refused with code 6.
    #[serde(skip_serializing_if = "is_false")]
    pub split: bool,
    /// Scale converting observed normal contact impulse (N·s) into bond load (`0..=10000`).
    #[pe(min = 0.0, max = 10000.0)]
    pub impulse_scale: f32,
    /// World-space radius (m) over which a contact distributes load to incident bonds (`0..=10000`).
    #[pe(min = 0.0, max = 10000.0)]
    pub impact_radius: f32,
    /// Minimum normal impulse (N·s) required before a contact loads bonds (`0..=10000000`).
    #[pe(min = 0.0, max = 10000000.0)]
    pub impact_floor: f32,
    /// Collision layer bitmask used for restoration clearance overlaps.
    #[serde(default = "default_layer")]
    pub layer: u32,
    /// Collision filter mask used for restoration clearance overlaps.
    #[serde(default = "default_mask")]
    pub mask: u32,
}

impl Default for CollectionComponent {
    fn default() -> Self {
        Self {
            revision: 0,
            count: default_one_u32(),
            bonds: 0,
            free: false,
            part: Vec::new(),
            local: Vec::new(),
            material: Vec::new(),
            hold: Vec::new(),
            radius: Vec::new(),
            rest: [0.0; 3],
            rotation: default_quat(),
            holder_frames: false,
            holder_pivot: Vec::new(),
            holder_rotation: Vec::new(),
            support: None,
            original: PartSet::default(),
            active: default_active(),
            rate: default_rate(),
            split: false,
            impulse_scale: 0.0,
            impact_radius: 0.0,
            impact_floor: 0.0,
            layer: default_layer(),
            mask: default_mask(),
        }
    }
}

impl CollectionComponent {
    /// Give every array the length for this assembly. See `sets::Size`.
    pub fn normalize(&mut self) {
        let size = Size::of(self);
        let rows = size.part_rows();
        self.part.resize(rows, 0);
        self.local.resize(rows, [0.0; 3]);
        self.material.resize(rows, 0);
        self.hold.resize(rows, None);
        self.radius.resize(rows, [0.0; 3]);
        self.holder_pivot.resize(rows, [0.0; 3]);
        self.holder_rotation.resize(rows, default_quat());
        self.original.fit(size.parts);
        if self.rotation == [0.0; 4] {
            self.rotation = default_quat();
        }
    }

    pub fn validate(&self) -> Result<()> {
        if !(1..=MAX_PARTS as u32).contains(&self.count) {
            return Err(format!("destruction.Collection.count must be within [1, {MAX_PARTS}]"));
        }
        if self.bonds as usize > MAX_BONDS {
            return Err(format!("destruction.Collection.bonds must be within [0, {MAX_BONDS}]"));
        }
        if !(1..=MAX_POOL as u32).contains(&self.active) {
            return Err(format!("destruction.Collection.active must be within [1, {MAX_POOL}]"));
        }
        if !(1..=MAX_BONDS as u32).contains(&self.rate) {
            return Err(format!("destruction.Collection.rate must be within [1, {MAX_BONDS}]"));
        }
        if !self.impulse_scale.is_finite() || !(0.0..=1.0e4).contains(&self.impulse_scale) {
            return Err("destruction.Collection.impulseScale must be within [0, 10000]".into());
        }
        if !self.impact_radius.is_finite() || !(0.0..=1.0e4).contains(&self.impact_radius) {
            return Err("destruction.Collection.impactRadius must be within [0, 10000]".into());
        }
        if !self.impact_floor.is_finite() || !(0.0..=1.0e7).contains(&self.impact_floor) {
            return Err("destruction.Collection.impactFloor must be within [0, 10000000]".into());
        }
        if !self.rest.iter().all(|v| v.is_finite()) || !self.rotation.iter().all(|v| v.is_finite())
        {
            return Err("destruction.Collection.rest/rotation must be finite".into());
        }
        let rows = Size::of(self).part_rows();
        let longest = [
            self.part.len(),
            self.local.len(),
            self.material.len(),
            self.hold.len(),
            self.radius.len(),
            self.holder_pivot.len(),
            self.holder_rotation.len(),
        ];
        if longest.into_iter().any(|len| len > rows) {
            return Err(format!("destruction.Collection part arrays exceed {rows} entries"));
        }
        Ok(())
    }
}

/// Structural bond graph, material parameters, accumulated damage, and failed/goal bond sets.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "destruction.Links",
    summary = "Structural bond graph connecting assembly parts with strength thresholds, brittleness, retention, and failure bitmasks."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct LinksComponent {
    pub id: Vec<u32>,
    /// Both parts of each bond: an integer mask, or `[part, part]` indices in an assembly of more than 32.
    #[pe(schema = "crate::sets::edges_schema")]
    pub edge: Vec<Edge>,
    pub centre: Vec<[f32; 3]>,
    pub material: Vec<u32>,
    #[pe(min = 0.0, max = 1000000.0)]
    pub threshold: Vec<f32>,
    #[pe(min = 0.0, max = 1000000.0)]
    pub original: Vec<f32>,
    #[pe(min = 0.0, max = 1.0)]
    pub retention: Vec<f32>,
    #[pe(min = 0.0, max = 1.0)]
    pub brittle: Vec<f32>,
    #[pe(min = 0.0, max = 100000000.0)]
    pub retained: Vec<f32>,
    pub input: Vec<f32>,
    pub weight: Vec<f32>,
    pub cause: Vec<u32>,
    pub at: Vec<u32>,
    /// Broken bonds, one bit each. Three words up to 96 bonds.
    #[pe(schema = "crate::sets::flags_schema")]
    pub failed: Flags,
    /// Bonds that are to be broken.
    #[pe(schema = "crate::sets::flags_schema")]
    pub goal: Flags,
}

impl LinksComponent {
    fn rows(&self) -> usize {
        let arrays = [self.id.len(), self.edge.len(), self.centre.len(), self.material.len(), self.threshold.len(), self.original.len(), self.retention.len(), self.brittle.len(), self.retained.len(), self.input.len(), self.weight.len(), self.cause.len(), self.at.len()];
        arrays.into_iter().fold(0, usize::max)
    }

    /// Pad every array to at least the length for a small assembly.
    pub fn normalize(&mut self) {
        self.fit(Size { parts: 0, bonds: self.rows() });
    }

    pub fn fit(&mut self, size: Size) {
        let rows = size.bond_rows();
        self.id.resize(rows, 0);
        self.edge.resize(rows, Edge::default());
        self.centre.resize(rows, [0.0; 3]);
        self.material.resize(rows, 0);
        self.threshold.resize(rows, 0.0);
        self.original.resize(rows, 0.0);
        self.retention.resize(rows, 0.0);
        self.brittle.resize(rows, 0.0);
        self.retained.resize(rows, 0.0);
        self.input.resize(rows, 0.0);
        self.weight.resize(rows, 0.0);
        self.cause.resize(rows, 0);
        self.at.resize(rows, 0);
        self.failed.fit(rows);
        self.goal.fit(rows);
        if size.parts > 0 {
            self.edge.iter_mut().for_each(|edge| edge.fit(size.parts));
        }
    }

    pub fn validate(&self) -> Result<()> {
        if self.rows() > MAX_BONDS {
            return Err(format!("destruction.Links arrays exceed {MAX_BONDS} entries"));
        }
        if !self.threshold.iter().all(|v| v.is_finite() && (0.0..=1.0e6).contains(v))
            || !self.original.iter().all(|v| v.is_finite() && (0.0..=1.0e6).contains(v))
            || !self.retention.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v))
            || !self.brittle.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v))
            || !self.retained.iter().all(|v| v.is_finite() && (0.0..=1.0e8).contains(v))
        {
            return Err("destruction.Links scalar field out of valid range".into());
        }
        Ok(())
    }
}

/// Preallocated dynamic collider pool, active/planned body handoff map, and per-tick telemetry.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "destruction.Dispatch",
    summary = "Preallocated fragment body pool, two-phase handoff ledger, contact telemetry, and idempotent request cache."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct DispatchComponent {
    /// Parts of each pool body. An integer mask each, or words of 32 parts in a wider assembly.
    #[pe(schema = "crate::sets::part_sets_schema")]
    pub members: Vec<PartSet>,
    pub bodies: Vec<Option<String>>,
    pub centre: Vec<[f32; 3]>,
    pub orientation: Vec<[f32; 4]>,
    #[pe(min = 0, max = 8192)]
    pub pool_size: u32,
    pub now: Vec<Option<String>>,
    pub next: Vec<Option<String>>,
    #[pe(schema = "crate::sets::part_set_schema")]
    pub supported: PartSet,
    #[pe(schema = "crate::sets::part_set_schema")]
    pub next_supported: PartSet,
    #[pe(schema = "crate::sets::part_set_schema")]
    pub pins: PartSet,
    #[pe(schema = "crate::sets::part_set_schema")]
    pub goal_pins: PartSet,
    pub effective: u32,
    pub commit: u32,
    pub abort: u32,
    #[pe(schema = "crate::sets::flags_schema")]
    pub plan: Flags,
    #[pe(schema = "crate::sets::part_set_schema")]
    pub plan_pins: PartSet,
    pub pin_cause: Vec<u32>,
    pub plan_pin_cause: Vec<u32>,
    pub pending: u32,
    #[pe(schema = "crate::sets::part_set_schema")]
    pub restoring: PartSet,
    pub state_tick: u32,
    pub topology: u32,
    #[pe(schema = "crate::sets::part_set_schema")]
    pub moved: PartSet,
    pub status: u32,
    pub load: u32,
    #[pe(schema = "crate::sets::part_set_schema")]
    pub landed: PartSet,
    #[pe(schema = "crate::sets::part_set_schema")]
    pub sleep: PartSet,
    pub contact_count: u32,
    pub truncated: u32,
    pub extra_contacts: u32,
    pub overflow_bodies: u32,
    pub impact_count: u32,
    pub loaded_bonds: u32,
    pub last_request: u32,
    pub last_payload: Vec<u32>,
    pub last_method: u32,
    pub last_code: u32,
    pub last_affected: u32,
    pub last_tick: u32,
    #[pe(schema = "crate::sets::part_set_schema")]
    pub impulse_part: PartSet,
    pub impulse_point: [f32; 3],
    pub impulse: [f32; 3],
}

impl DispatchComponent {
    /// Pad every array to at least the length for a small assembly.
    pub fn normalize(&mut self) {
        let parts = self.now.len().max(self.next.len()).max(self.pin_cause.len()).max(self.plan_pin_cause.len());
        self.fit(Size { parts, bonds: 0 });
    }

    pub fn fit(&mut self, size: Size) {
        let pool_cap = (self.pool_size as usize)
            .max(self.members.len())
            .max(self.bodies.len())
            .max(P);
        self.members.resize(pool_cap, PartSet::default());
        self.bodies.resize(pool_cap, None);
        self.centre.resize(pool_cap, [0.0; 3]);
        self.orientation.resize(pool_cap, default_quat());
        let rows = size.part_rows();
        self.now.resize(rows, None);
        self.next.resize(rows, None);
        self.pin_cause.resize(rows, 0);
        self.plan_pin_cause.resize(rows, 0);
        let own = [
            &mut self.supported,
            &mut self.next_supported,
            &mut self.pins,
            &mut self.goal_pins,
            &mut self.plan_pins,
            &mut self.restoring,
            &mut self.moved,
            &mut self.landed,
            &mut self.sleep,
            &mut self.impulse_part,
        ];
        for set in own.into_iter().chain(&mut self.members) {
            set.fit(size.parts);
        }
        self.plan.fit(size.bond_rows());
        self.last_payload.resize(self.last_payload.len().max(PAYLOAD_WORDS), 0);
    }

    pub fn validate(&self) -> Result<()> {
        if self.now.len() > MAX_PARTS || self.next.len() > MAX_PARTS {
            return Err(format!("destruction.Dispatch owner maps exceed {MAX_PARTS} entries"));
        }
        if (self.pool_size as usize).max(self.members.len()).max(self.bodies.len()) > MAX_POOL {
            return Err(format!("destruction.Dispatch pool exceeds {MAX_POOL} bodies"));
        }
        if self.last_payload.len() > PAYLOAD_WORDS + MAX_PARTS / 32 {
            return Err(format!("destruction.Dispatch.lastPayload exceeds {} words", PAYLOAD_WORDS + MAX_PARTS / 32));
        }
        if !self.impulse.iter().all(|v| v.is_finite())
            || !self.impulse_point.iter().all(|v| v.is_finite())
        {
            return Err("destruction.Dispatch impulse vectors must be finite".into());
        }
        Ok(())
    }
}

/// Concurrent timed/delayed damage fields with stable request IDs (`4` by default, growing dynamically up to `64`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "destruction.Scheduled",
    summary = "Scheduled delayed and multi-tick damage fields with persistent per-bond selection weights."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct ScheduledComponent {
    pub active: u32,
    /// Active bitmask for scheduled field slots `32..64` (omitted when zero to preserve narrow/v1 JSON).
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub active_hi: u32,
    pub request: Vec<u32>,
    pub end: Vec<u32>,
    pub start: Vec<u32>,
    pub amount: Vec<f32>,
    pub mode: Vec<u32>,
    pub affected: Vec<u32>,
    pub weights: Vec<f32>,
    pub cause: Vec<u32>,
    pub reason: Vec<u32>,
    pub last: Vec<u32>,
    pub code: Vec<u32>,
}

/// Give each of the `slots` fields `rows` rows in one array.
fn restride<T: Copy + Default>(all: &mut Vec<T>, slots: usize, rows: usize) {
    let old = all.len().div_ceil(slots);
    if all.len() != rows * slots {
        let field = |i: usize| (0..rows).map(move |k| (k < old).then_some(i * old + k));
        *all = (0..slots)
            .flat_map(field)
            .map(|at| at.and_then(|at| all.get(at)).copied().unwrap_or_default())
            .collect();
    }
}

impl ScheduledComponent {
    /// Number of allocated scheduled field slots (`S..=MAX_SCHEDULED_FIELDS`).
    #[inline]
    pub fn slots(&self) -> usize {
        self.request
            .len()
            .max(self.end.len())
            .max(self.start.len())
            .max(self.amount.len())
            .max(self.mode.len())
            .max(self.cause.len())
            .max(self.reason.len())
            .max(self.last.len())
            .max(self.code.len())
            .clamp(S, MAX_SCHEDULED_FIELDS)
    }

    #[inline]
    pub fn active_mask(&self) -> u64 {
        u64::from(self.active) | (u64::from(self.active_hi) << 32)
    }

    #[inline]
    pub fn set_active_mask(&mut self, mask: u64) {
        self.active = mask as u32;
        self.active_hi = (mask >> 32) as u32;
    }

    #[inline]
    pub fn mask_to_slots(&mut self) {
        let slots = self.slots() as u32;
        let allowed = if slots >= 64 {
            u64::MAX
        } else {
            (1u64 << slots) - 1
        };
        let masked = self.active_mask() & allowed;
        self.set_active_mask(masked);
    }

    /// Pad every array to at least the length for a small assembly.
    pub fn normalize(&mut self) {
        let slots = self.slots();
        self.fit(Size {
            parts: 0,
            bonds: (self.weights.len() / slots).max(self.affected.len() / slots * 32),
        });
    }

    pub fn fit(&mut self, size: Size) {
        let slots = self.slots();
        self.request.resize(slots, 0);
        self.end.resize(slots, 0);
        self.start.resize(slots, 0);
        self.amount.resize(slots, 0.0);
        self.mode.resize(slots, 0);
        restride(&mut self.affected, slots, size.flag_words());
        restride(&mut self.weights, slots, size.bond_rows());
        self.cause.resize(slots, 0);
        self.reason.resize(slots, 0);
        self.last.resize(slots, 0);
        self.code.resize(slots, 0);
    }

    pub fn validate(&self) -> Result<()> {
        if self.request.len() > MAX_SCHEDULED_FIELDS
            || self.end.len() > MAX_SCHEDULED_FIELDS
            || self.start.len() > MAX_SCHEDULED_FIELDS
            || self.amount.len() > MAX_SCHEDULED_FIELDS
            || self.mode.len() > MAX_SCHEDULED_FIELDS
            || self.cause.len() > MAX_SCHEDULED_FIELDS
            || self.reason.len() > MAX_SCHEDULED_FIELDS
            || self.last.len() > MAX_SCHEDULED_FIELDS
            || self.code.len() > MAX_SCHEDULED_FIELDS
            || self.affected.len() > MAX_BONDS.div_ceil(32) * MAX_SCHEDULED_FIELDS
            || self.weights.len() > MAX_BONDS * MAX_SCHEDULED_FIELDS
        {
            return Err(format!(
                "destruction.Scheduled exceeds {MAX_SCHEDULED_FIELDS} timed field slots"
            ));
        }
        if !self.amount.iter().all(|v| v.is_finite())
            || !self.weights.iter().all(|v| v.is_finite())
        {
            return Err("destruction.Scheduled numeric weights/amounts must be finite".into());
        }
        Ok(())
    }
}

/// Bounded ring journal of authoritative structural, contact, sleep/wake, and cosmetic cue events.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "destruction.History",
    summary = "Deterministic ring journal, 336 rows or more by the size of the assembly, of structural breaks, detaches, restores, landings, contacts, and debris cues."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct HistoryComponent {
    pub sequence: u32,
    pub regular: u32,
    pub lost: u32,
    pub extra_from: u32,
    pub extra_to: u32,
    pub tick: Vec<u32>,
    pub kind: Vec<u32>,
    pub part: Vec<u32>,
    pub bond: Vec<u32>,
    pub point: Vec<[f32; 3]>,
    pub cause: Vec<u32>,
    pub material: Vec<u32>,
    pub input: Vec<f32>,
    pub applied: Vec<f32>,
}

impl HistoryComponent {
    /// Rows of the ring. Fixed by the size of the assembly.
    pub fn rows(&self) -> usize {
        self.tick.len().max(H)
    }

    /// Pad every array to at least the length for a small assembly.
    pub fn normalize(&mut self) {
        self.resize(self.rows());
    }

    pub fn fit(&mut self, size: Size) {
        self.resize(size.ring_rows());
    }

    fn resize(&mut self, rows: usize) {
        self.tick.resize(rows, 0);
        self.kind.resize(rows, 0);
        self.part.resize(rows, 0);
        self.bond.resize(rows, 0);
        self.point.resize(rows, [0.0; 3]);
        self.cause.resize(rows, 0);
        self.material.resize(rows, 0);
        self.input.resize(rows, 0.0);
        self.applied.resize(rows, 0.0);
    }
}

/// Common-tick contact overflow appendix preserving contacts beyond the ring budget.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "destruction.ContactTail",
    summary = "Contiguous single-tick contact overflow appendix for high-pressure collision frames."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct ContactTailComponent {
    pub tick: u32,
    pub part: Vec<u32>,
    pub material: Vec<u32>,
    pub cause: Vec<u32>,
    pub x: Vec<f32>,
    pub y: Vec<f32>,
    pub z: Vec<f32>,
    pub input: Vec<f32>,
}

impl ContactTailComponent {
    /// Pad every array to at least the length for a small assembly.
    pub fn normalize(&mut self) {
        self.resize(self.part.len().max(Size::SMALL.tail_rows()));
    }

    pub fn fit(&mut self, size: Size) {
        self.resize(size.tail_rows());
    }

    fn resize(&mut self, rows: usize) {
        self.part.resize(rows, 0);
        self.material.resize(rows, 0);
        self.cause.resize(rows, 0);
        self.x.resize(rows, 0.0);
        self.y.resize(rows, 0.0);
        self.z.resize(rows, 0.0);
        self.input.resize(rows, 0.0);
    }
}

/// Ownership link attached to each holder and dynamic pool body in an assembly.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "destruction.Node",
    summary = "Associates a kinematic holder or dynamic fragment pool body with its owning Collection and set of parts."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct NodeComponent {
    /// Entity ID of the owning destructible Collection.
    pub owner: Option<String>,
    /// Parts that this body stands for. An integer mask, or words of 32 parts in a wider assembly.
    #[pe(schema = "crate::sets::part_set_schema")]
    pub members: PartSet,
}

impl NodeComponent {
    pub fn validate(&self) -> Result<()> {
        if let Some(ref o) = self.owner
            && !valid_id(o)
        {
            return Err(format!("destruction.Node.owner {o:?} is not a valid id"));
        }
        Ok(())
    }
}

/// A finished model that hits knock pieces off, until what is left cannot stand.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "destruction.Breakable",
    summary = "A finished model that breaks into pieces where it is hit and falls when it loses its support. destruction.breakable makes the pieces."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct BreakableComponent {
    /// The asset with the pieces.
    pub model: String,
    /// Damage that wears all of it down. Each piece holds a share that grows with its size.
    pub health: f32,
    /// How many times its own load a join carries before it gives way.
    pub reserve: f32,
    /// Share of the pieces' health at which the rest comes down by itself. 0 never does that.
    pub collapse: f32,
    /// Make what still stands solid. An authored Body keeps its layers and is replaced once a
    /// piece is gone.
    pub collision: bool,
    /// Automatically damage this model from strong physics collisions.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub impact_damage: bool,
    /// Optional minimum normal impulse (N·s) for automatic collision damage. When unset, scales
    /// automatically from piece mass and material resistance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub impact_threshold: Option<f32>,
    /// Optional damage per N·s above `impactThreshold`. When unset, scales from material resistance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub impact_scale: Option<f32>,
    /// Optional impact radius in metres around a collision contact (`None` uses 1.25 * piece pitch).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub impact_radius: Option<f32>,
    /// Automatically emit WebGPU cosmetic shard debris on breaks, crumbles, and hard landings.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub debris: bool,
    /// Share of damage/shock propagated across neighboring joins (`0..=1`, default `0`).
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub propagation: f32,
    /// Strength multiplier applied per hierarchy cluster level (default `1`).
    #[serde(default = "default_one_f32", skip_serializing_if = "is_one_f32")]
    pub cluster_strength: f32,
    /// Tip a large unsupported section away from its last footing and let an
    /// overloaded, weakened seam split it into two connected rigid bodies.
    #[serde(default, skip_serializing_if = "is_false")]
    pub fracture_on_release: bool,
    /// Optional ticks after which isolated resting single pieces dissolve into rubble (`0` = keep).
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub remove_after_ticks: u32,
    /// Optional shared union name welding multiple breakable entities into one structural graph.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cluster_group: Option<String>,
}

impl Default for BreakableComponent {
    fn default() -> Self {
        Self {
            model: String::new(),
            health: 1000.,
            reserve: 2.5,
            collapse: 0.3,
            collision: true,
            impact_damage: true,
            impact_threshold: None,
            impact_scale: None,
            impact_radius: None,
            debris: true,
            propagation: 0.0,
            cluster_strength: 1.0,
            fracture_on_release: false,
            remove_after_ticks: 0,
            cluster_group: None,
        }
    }
}

impl BreakableComponent {
    pub fn read(raw: &Value) -> Result<Self> {
        let c: Self = world::parse_json_value(raw).map_err(|e| format!("destruction.Breakable: {e}"))?;
        if !valid_id(&c.model) {
            return Err("destruction.Breakable.model must name the asset that destruction.breakable made".into());
        }
        if !(0.001..=1e9).contains(&c.health) || !(1.0..=1000.).contains(&c.reserve) || !(0.0..=1.).contains(&c.collapse) {
            return Err("destruction.Breakable needs health above 0, reserve of 1 or more and collapse in 0..=1".into());
        }
        if let Some(v) = c.impact_threshold
            && (!v.is_finite() || !(0.0..=1e9).contains(&v))
        {
            return Err("destruction.Breakable.impactThreshold must be within [0, 1e9]".into());
        }
        if let Some(v) = c.impact_scale
            && (!v.is_finite() || !(0.0..=1e6).contains(&v))
        {
            return Err("destruction.Breakable.impactScale must be within [0, 1e6]".into());
        }
        if let Some(v) = c.impact_radius
            && (!v.is_finite() || !(0.05..=1e4).contains(&v))
        {
            return Err("destruction.Breakable.impactRadius must be within [0.05, 10000]".into());
        }
        if !c.propagation.is_finite() || !(0.0..=1.0).contains(&c.propagation) {
            return Err("destruction.Breakable.propagation must be within [0, 1]".into());
        }
        if !c.cluster_strength.is_finite() || !(0.1..=100.0).contains(&c.cluster_strength) {
            return Err("destruction.Breakable.clusterStrength must be within [0.1, 100]".into());
        }
        if let Some(ref g) = c.cluster_group
            && !valid_id(g)
        {
            return Err(format!("destruction.Breakable.clusterGroup {g:?} is not a valid id"));
        }
        Ok(c)
    }
}

/// Sparse per-part or per-bond cosmetic debris style/count overrides (sorted by key).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "destruction.FragmentPolicy",
    summary = "Sparse sorted override table mapping specific part or bond keys to custom cosmetic debris styles and counts."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct FragmentPolicyComponent {
    #[pe(min = 0, max = 20480)]
    pub length: u32,
    pub keys: Vec<u32>,
    #[pe(min = 0, max = 5)]
    pub styles: Vec<u32>,
    #[pe(min = 0, max = 1024)]
    pub counts: Vec<u32>,
}

impl FragmentPolicyComponent {
    pub fn normalize(&mut self) {
        let cap = (N + B).max(self.length as usize);
        self.keys.resize(cap, 0);
        self.styles.resize(cap, 0);
        self.counts.resize(cap, 0);
    }

    pub fn validate(&self) -> Result<()> {
        let len = self.length as usize;
        if len > MAX_PARTS + MAX_BONDS {
            return Err(format!("destruction.FragmentPolicy.length exceeds {}", MAX_PARTS + MAX_BONDS));
        }
        if len > 0 {
            if self.keys.len() < len || self.styles.len() < len || self.counts.len() < len {
                return Err("destruction.FragmentPolicy arrays shorter than length".into());
            }
            if self.keys[0] == 0 || self.keys[..len].windows(2).any(|w| w[0] >= w[1]) {
                return Err(
                    "destruction.FragmentPolicy.keys must be strictly ascending nonzero keys"
                        .into(),
                );
            }
            if self.styles[..len].iter().any(|&s| s > 5) {
                return Err("destruction.FragmentPolicy.styles must be within [0, 5]".into());
            }
            if self.counts[..len].iter().any(|&c| c > 1024) {
                return Err("destruction.FragmentPolicy.counts must be within [0, 1024]".into());
            }
        }
        Ok(())
    }
}

/// Cosmetic GPU debris palette, ballistic parameters, budget admission ledger, and wind/splash settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "destruction.Debris",
    summary = "Cosmetic GPU debris emitter palette, launch/physics/cleanup curves, budget ledger, and wind/water coupling."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct DebrisComponent {
    pub revision: u32,
    pub materials: Vec<u32>,
    pub styles: Vec<[f32; 4]>,
    pub finish: Vec<[f32; 4]>,
    pub counts: Vec<u32>,
    #[serde(default = "default_launch")]
    pub launch: [f32; 4],
    #[serde(default = "default_physics")]
    pub physics: [f32; 4],
    #[serde(default = "default_cleanup")]
    pub cleanup: [f32; 4],
    pub floor: f32,
    #[serde(default = "default_capacity")]
    #[pe(min = 0, max = 65536)]
    pub capacity: u32,
    #[serde(default = "default_cues")]
    #[pe(min = 0, max = 32)]
    pub cues: u32,
    #[serde(default = "default_wind")]
    #[pe(min = 0.0, max = 4.0)]
    pub wind: f32,
    pub splash: bool,
    pub air: [f32; 3],
    pub air_tick: u32,
    pub drift: Vec<[f32; 3]>,
    pub generation: Vec<u32>,
    pub admitted: Vec<u32>,
    pub reason: Vec<u32>,
    pub last_change: Vec<u32>,
    pub sources: u32,
    pub allocated: u32,
    pub dropped: u32,
    pub expired: u32,
    pub cleaned: u32,
    pub evicted: u32,
    pub through: u32,
    pub regular: u32,
    pub lost: u32,
    pub extra_from: u32,
    pub extra_to: u32,
    pub last_request: u32,
    pub last_payload: Vec<u32>,
    pub last_tick: u32,
    pub last_affected: u32,
    pub last_method: u32,
}

impl Default for DebrisComponent {
    fn default() -> Self {
        Self {
            revision: 0,
            materials: Vec::new(),
            styles: Vec::new(),
            finish: Vec::new(),
            counts: Vec::new(),
            launch: default_launch(),
            physics: default_physics(),
            cleanup: default_cleanup(),
            floor: 0.0,
            capacity: default_capacity(),
            cues: default_cues(),
            wind: default_wind(),
            splash: false,
            air: [0.0; 3],
            air_tick: 0,
            drift: Vec::new(),
            generation: Vec::new(),
            admitted: Vec::new(),
            reason: Vec::new(),
            last_change: Vec::new(),
            sources: 0,
            allocated: 0,
            dropped: 0,
            expired: 0,
            cleaned: 0,
            evicted: 0,
            through: 0,
            regular: 0,
            lost: 0,
            extra_from: 0,
            extra_to: 0,
            last_request: 0,
            last_payload: Vec::new(),
            last_tick: 0,
            last_affected: 0,
            last_method: 0,
        }
    }
}

impl DebrisComponent {
    /// Pad every array to at least the length for a small assembly.
    pub fn normalize(&mut self) {
        self.resize(self.generation.len().max(H));
    }

    pub fn fit(&mut self, size: Size) {
        self.resize(size.ring_rows());
    }

    fn resize(&mut self, rows: usize) {
        let palette = self
            .materials
            .len()
            .max(self.styles.len())
            .max(self.finish.len())
            .max(self.counts.len())
            .clamp(DEBRIS_PALETTE, MAX_DEBRIS_PALETTE);
        self.materials.resize(palette, 0);
        self.styles.resize(palette, [0.0; 4]);
        self.finish.resize(palette, [0.0; 4]);
        self.counts.resize(palette, 0);
        self.drift.resize(rows, [0.0; 3]);
        self.generation.resize(rows, 0);
        self.admitted.resize(rows, 0);
        self.reason.resize(rows, 0);
        self.last_change.resize(rows, 0);
        self.last_payload.resize(PAYLOAD_WORDS, 0);
    }

    pub fn validate(&self) -> Result<()> {
        if self.materials.len() > MAX_DEBRIS_PALETTE
            || self.styles.len() > MAX_DEBRIS_PALETTE
            || self.finish.len() > MAX_DEBRIS_PALETTE
            || self.counts.len() > MAX_DEBRIS_PALETTE
        {
            return Err(format!(
                "destruction.Debris palette arrays exceed {MAX_DEBRIS_PALETTE} entries"
            ));
        }
        if self.capacity > 65_536 {
            return Err("destruction.Debris.capacity must be within [0, 65536]".into());
        }
        if self.cues > 32 {
            return Err("destruction.Debris.cues must be within [0, 32]".into());
        }
        if !self.wind.is_finite() || !(0.0..=4.0).contains(&self.wind) {
            return Err("destruction.Debris.wind must be within [0, 4]".into());
        }
        if !self.floor.is_finite() || !self.launch.iter().all(|v| v.is_finite()) {
            return Err("destruction.Debris floor/launch must be finite".into());
        }
        if !self.physics.iter().all(|v| v.is_finite())
            || self.physics[0] <= 0.0
            || self.physics[2] <= 0.0
            || !(0.0..=1.0).contains(&self.physics[3])
        {
            return Err("destruction.Debris.physics out of valid range".into());
        }
        if !self.cleanup.iter().all(|v| v.is_finite())
            || self.cleanup[0] < 0.0
            || self.cleanup[1] < 0.0
            || self.cleanup[2] <= 0.0
            || self.cleanup[2] > 60.0
        {
            return Err("destruction.Debris.cleanup out of valid range".into());
        }
        if !self
            .air
            .iter()
            .all(|v| v.is_finite() && (-1000.0..=1000.0).contains(v))
        {
            return Err("destruction.Debris.air must be within [-1000, 1000]".into());
        }
        for row in &self.finish {
            if !row.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v)) {
                return Err("destruction.Debris.finish values must be within [0, 1]".into());
            }
        }
        if self.counts.iter().any(|&c| c > 1024) {
            return Err("destruction.Debris.counts must be within [0, 1024]".into());
        }
        Ok(())
    }
}
