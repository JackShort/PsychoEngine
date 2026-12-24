//! Unified schema for `pe-destruction`: project-level `DestructionConfig`
//! (`game.pluginConfigs["destruction"]`) and all 9 entity components
//! (`destruction.Collection`, `destruction.Links`, `destruction.Dispatch`,
//! `destruction.Scheduled`, `destruction.History`, `destruction.ContactTail`,
//! `destruction.Node`, `destruction.FragmentPolicy`, `destruction.Debris`).
//!
//! All spatial quantities are SI metres (world Y up), impulses N·s, densities kg/m³,
//! and fixed simulation ticks run at 60 Hz.

use crate::{
    BitSet, DEFAULT_DEBRIS_CHIPS, DEFAULT_DEBRIS_PACKETS, DEFAULT_HISTORY_CAPACITY, DEFAULT_PARTS,
    Flags, PAYLOAD_WORDS, history_capacity,
};
use pe_macros::PluginComponent;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use world::budgets::{SAFE_MAX_COUNT, SAFE_MAX_U32};
use world::{Issue, Project, Result, valid_id};

/// Short component names recognized under `PluginData["destruction.<Name>"]`.
pub const COMPONENT_NAMES: [&str; 9] = [
    "Collection",
    "Links",
    "Dispatch",
    "Scheduled",
    "History",
    "ContactTail",
    "Node",
    "FragmentPolicy",
    "Debris",
];

fn default_true() -> bool {
    true
}
fn default_max_debris_packets() -> u32 {
    DEFAULT_DEBRIS_PACKETS as u32
}
fn default_max_debris_fragments() -> u32 {
    DEFAULT_DEBRIS_CHIPS as u32
}
fn default_wind() -> f32 {
    0.1
}
fn default_one_u32() -> u32 {
    1
}
fn default_active() -> u32 {
    DEFAULT_PARTS as u32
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
            return Err(format!(
                "destruction.materials.{name}.density out of [0.001, 100000]"
            ));
        }
        if let Some(v) = self.friction
            && (!v.is_finite() || !(0.0..=4.0).contains(&v))
        {
            return Err(format!(
                "destruction.materials.{name}.friction out of [0, 4]"
            ));
        }
        if let Some(v) = self.restitution
            && (!v.is_finite() || !(0.0..=1.0).contains(&v))
        {
            return Err(format!(
                "destruction.materials.{name}.restitution out of [0, 1]"
            ));
        }
        if let Some(v) = self.brittleness
            && (!v.is_finite() || !(0.0..=1.0).contains(&v))
        {
            return Err(format!(
                "destruction.materials.{name}.brittleness out of [0, 1]"
            ));
        }
        if let Some(v) = self.resistance
            && (!v.is_finite() || !(1.0e-5..=1.0e4).contains(&v))
        {
            return Err(format!(
                "destruction.materials.{name}.resistance out of [1e-5, 10000]"
            ));
        }
        if let Some(v) = self.retention
            && (!v.is_finite() || !(0.0..=1.0).contains(&v))
        {
            return Err(format!(
                "destruction.materials.{name}.retention out of [0, 1]"
            ));
        }
        if let Some(ref s) = self.interior
            && !valid_id(s)
        {
            return Err(format!(
                "destruction.materials.{name}.interior must be a valid id"
            ));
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
    /// Global maximum GPU debris impact packets emitted per tick (default `64`, dynamically growable).
    #[serde(default = "default_max_debris_packets")]
    pub max_debris_packets: u32,
    /// Global cosmetic debris fragment budget (default `2048`, dynamically growable).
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
    /// carries a `destruction.*` component.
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
        if !(1..=SAFE_MAX_U32).contains(&self.max_debris_packets) {
            return Err(format!(
                "destruction.maxDebrisPackets must be within [1, {SAFE_MAX_U32}]"
            ));
        }
        if self.max_debris_fragments > SAFE_MAX_U32 {
            return Err(format!(
                "destruction.maxDebrisFragments must be within [0, {SAFE_MAX_U32}]"
            ));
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
                return Err(format!(
                    "destruction.materials key {name:?} is not a valid id"
                ));
            }
            mat.validate(name)?;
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

        for entity in &project.scene.entities {
            let eid = &entity.id;
            if let Some(val) = read_entity_component_raw(entity, "Collection") {
                match world::parse_json_value::<CollectionComponent>(val) {
                    Ok(c) => {
                        if let Err(msg) = c.validate() {
                            issues.push(Issue {
                                rule: "destruction.collection".into(),
                                path: format!(
                                    "scene.entities.{eid}.components.PluginData.destruction.Collection"
                                ),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "destruction.collection".into(),
                        path: format!(
                            "scene.entities.{eid}.components.PluginData.destruction.Collection"
                        ),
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
                                path: format!(
                                    "scene.entities.{eid}.components.PluginData.destruction.Links"
                                ),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "destruction.links".into(),
                        path: format!(
                            "scene.entities.{eid}.components.PluginData.destruction.Links"
                        ),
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
                                path: format!(
                                    "scene.entities.{eid}.components.PluginData.destruction.Dispatch"
                                ),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "destruction.dispatch".into(),
                        path: format!(
                            "scene.entities.{eid}.components.PluginData.destruction.Dispatch"
                        ),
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
                                path: format!(
                                    "scene.entities.{eid}.components.PluginData.destruction.Scheduled"
                                ),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "destruction.scheduled".into(),
                        path: format!(
                            "scene.entities.{eid}.components.PluginData.destruction.Scheduled"
                        ),
                        message: format!("invalid destruction.Scheduled: {e}"),
                    }),
                }
            }
            if let Some(val) = read_entity_component_raw(entity, "History") {
                if let Err(e) = world::parse_json_value::<HistoryComponent>(val) {
                    issues.push(Issue {
                        rule: "destruction.history".into(),
                        path: format!(
                            "scene.entities.{eid}.components.PluginData.destruction.History"
                        ),
                        message: format!("invalid destruction.History: {e}"),
                    });
                }
            }
            if let Some(val) = read_entity_component_raw(entity, "ContactTail") {
                if let Err(e) = world::parse_json_value::<ContactTailComponent>(val) {
                    issues.push(Issue {
                        rule: "destruction.contact_tail".into(),
                        path: format!(
                            "scene.entities.{eid}.components.PluginData.destruction.ContactTail"
                        ),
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
                                path: format!(
                                    "scene.entities.{eid}.components.PluginData.destruction.Node"
                                ),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "destruction.node".into(),
                        path: format!(
                            "scene.entities.{eid}.components.PluginData.destruction.Node"
                        ),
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
                                path: format!(
                                    "scene.entities.{eid}.components.PluginData.destruction.FragmentPolicy"
                                ),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "destruction.fragment_policy".into(),
                        path: format!(
                            "scene.entities.{eid}.components.PluginData.destruction.FragmentPolicy"
                        ),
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
                                path: format!(
                                    "scene.entities.{eid}.components.PluginData.destruction.Debris"
                                ),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "destruction.debris".into(),
                        path: format!(
                            "scene.entities.{eid}.components.PluginData.destruction.Debris"
                        ),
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

/// Structural assembly descriptor binding an arbitrary number of physical parts, holders, support, and contact scaling.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "destruction.Collection",
    summary = "Destructible structural assembly with dynamically sized physical parts, holders, support frame, and impact scaling."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct CollectionComponent {
    /// Authored assembly revision identifier (nonzero when bound).
    pub revision: u32,
    /// Number of physical parts in this assembly (`>= 1`).
    #[serde(default = "default_one_u32")]
    #[pe(min = 1)]
    pub count: u32,
    /// Number of structural bonds in `Links` (`>= 0`).
    #[pe(min = 0)]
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
    /// Initial anchor pin bitset for restoration.
    pub original: BitSet,
    /// Maximum concurrent dynamic fragment bodies (`>= 1`).
    #[serde(default = "default_active")]
    #[pe(min = 1)]
    pub active: u32,
    /// Maximum bond state changes committed per tick (`>= 1`).
    #[serde(default = "default_rate")]
    #[pe(min = 1)]
    pub rate: u32,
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
            original: BitSet::new(),
            active: default_active(),
            rate: default_rate(),
            impulse_scale: 0.0,
            impact_radius: 0.0,
            impact_floor: 0.0,
            layer: default_layer(),
            mask: default_mask(),
        }
    }
}

impl CollectionComponent {
    pub fn normalize(&mut self) {
        let n = self.count as usize;
        self.part.resize(n, 0);
        self.local.resize(n, [0.0; 3]);
        self.material.resize(n, 0);
        self.hold.resize(n, None);
        self.radius.resize(n, [0.0; 3]);
        self.holder_pivot.resize(n, [0.0; 3]);
        self.holder_rotation.resize(n, default_quat());
        if self.rotation == [0.0; 4] {
            self.rotation = default_quat();
        }
    }

    pub fn validate(&self) -> Result<()> {
        if !(1..=SAFE_MAX_U32).contains(&self.count) {
            return Err(format!(
                "destruction.Collection.count must be within [1, {SAFE_MAX_U32}]"
            ));
        }
        if self.bonds > SAFE_MAX_U32 {
            return Err(format!(
                "destruction.Collection.bonds must be within [0, {SAFE_MAX_U32}]"
            ));
        }
        if !(1..=SAFE_MAX_U32).contains(&self.active) {
            return Err(format!(
                "destruction.Collection.active must be within [1, {SAFE_MAX_U32}]"
            ));
        }
        if !(1..=SAFE_MAX_U32).contains(&self.rate) {
            return Err(format!(
                "destruction.Collection.rate must be within [1, {SAFE_MAX_U32}]"
            ));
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
        if self.part.len() > SAFE_MAX_COUNT
            || self.local.len() > SAFE_MAX_COUNT
            || self.material.len() > SAFE_MAX_COUNT
            || self.hold.len() > SAFE_MAX_COUNT
            || self.radius.len() > SAFE_MAX_COUNT
            || self.holder_pivot.len() > SAFE_MAX_COUNT
            || self.holder_rotation.len() > SAFE_MAX_COUNT
        {
            return Err("destruction.Collection part arrays exceed SAFE_MAX_COUNT".into());
        }
        Ok(())
    }
}

/// Structural bond graph, material parameters, accumulated damage, and failed/goal bitsets.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "destruction.Links",
    summary = "Structural bond graph connecting assembly parts with strength thresholds, brittleness, retention, and dynamic failure bitsets."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct LinksComponent {
    pub id: Vec<u32>,
    pub edge: Vec<BitSet>,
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
    pub failed: Flags,
    pub goal: Flags,
}

impl LinksComponent {
    pub fn normalize_len(&mut self, bonds: usize) {
        self.id.resize(bonds, 0);
        self.edge.resize(bonds, BitSet::new());
        self.centre.resize(bonds, [0.0; 3]);
        self.material.resize(bonds, 0);
        self.threshold.resize(bonds, 0.0);
        self.original.resize(bonds, 0.0);
        self.retention.resize(bonds, 0.0);
        self.brittle.resize(bonds, 0.0);
        self.retained.resize(bonds, 0.0);
        self.input.resize(bonds, 0.0);
        self.weight.resize(bonds, 0.0);
        self.cause.resize(bonds, 0);
        self.at.resize(bonds, 0);
    }

    pub fn normalize(&mut self) {
        let len = self
            .id
            .len()
            .max(self.edge.len())
            .max(self.centre.len())
            .max(self.material.len())
            .max(self.threshold.len())
            .max(self.original.len())
            .max(self.retention.len())
            .max(self.brittle.len())
            .max(self.retained.len())
            .max(self.input.len())
            .max(self.weight.len())
            .max(self.cause.len())
            .max(self.at.len());
        self.normalize_len(len);
    }

    pub fn validate(&self) -> Result<()> {
        if self.id.len() > SAFE_MAX_COUNT
            || self.edge.len() > SAFE_MAX_COUNT
            || self.centre.len() > SAFE_MAX_COUNT
            || self.material.len() > SAFE_MAX_COUNT
            || self.threshold.len() > SAFE_MAX_COUNT
            || self.original.len() > SAFE_MAX_COUNT
            || self.retention.len() > SAFE_MAX_COUNT
            || self.brittle.len() > SAFE_MAX_COUNT
            || self.retained.len() > SAFE_MAX_COUNT
            || self.input.len() > SAFE_MAX_COUNT
            || self.weight.len() > SAFE_MAX_COUNT
            || self.cause.len() > SAFE_MAX_COUNT
            || self.at.len() > SAFE_MAX_COUNT
        {
            return Err("destruction.Links arrays exceed SAFE_MAX_COUNT".into());
        }
        if !self
            .threshold
            .iter()
            .all(|v| v.is_finite() && (0.0..=1.0e6).contains(v))
            || !self
                .original
                .iter()
                .all(|v| v.is_finite() && (0.0..=1.0e6).contains(v))
            || !self
                .retention
                .iter()
                .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
            || !self
                .brittle
                .iter()
                .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
            || !self
                .retained
                .iter()
                .all(|v| v.is_finite() && (0.0..=1.0e8).contains(v))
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
    summary = "Dynamic fragment body pool, two-phase handoff ledger, contact telemetry, and idempotent request cache."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct DispatchComponent {
    pub members: Vec<BitSet>,
    pub bodies: Vec<Option<String>>,
    pub centre: Vec<[f32; 3]>,
    pub orientation: Vec<[f32; 4]>,
    #[pe(min = 0)]
    pub pool_size: u32,
    pub now: Vec<Option<String>>,
    pub next: Vec<Option<String>>,
    pub supported: BitSet,
    pub next_supported: BitSet,
    pub pins: BitSet,
    pub goal_pins: BitSet,
    pub effective: u32,
    pub commit: u32,
    pub abort: u32,
    pub plan: Flags,
    pub plan_pins: BitSet,
    pub pin_cause: Vec<u32>,
    pub plan_pin_cause: Vec<u32>,
    pub pending: u32,
    pub restoring: BitSet,
    pub state_tick: u32,
    pub topology: u32,
    pub moved: BitSet,
    pub status: u32,
    pub load: u32,
    pub landed: BitSet,
    pub sleep: BitSet,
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
    pub impulse_part: BitSet,
    pub impulse_point: [f32; 3],
    pub impulse: [f32; 3],
}

impl DispatchComponent {
    pub fn normalize_len(&mut self, parts: usize) {
        let pool_cap = (self.pool_size as usize)
            .max(self.members.len())
            .max(self.bodies.len());
        self.members.resize(pool_cap, BitSet::new());
        self.bodies.resize(pool_cap, None);
        self.centre.resize(pool_cap, [0.0; 3]);
        self.orientation.resize(pool_cap, default_quat());
        self.now.resize(parts, None);
        self.next.resize(parts, None);
        self.pin_cause.resize(parts, 0);
        self.plan_pin_cause.resize(parts, 0);
        if self.last_payload.len() < PAYLOAD_WORDS {
            self.last_payload.resize(PAYLOAD_WORDS, 0);
        }
    }

    pub fn normalize(&mut self) {
        let parts = self
            .now
            .len()
            .max(self.next.len())
            .max(self.pin_cause.len())
            .max(self.plan_pin_cause.len());
        self.normalize_len(parts);
    }

    pub fn validate(&self) -> Result<()> {
        if self.now.len() > SAFE_MAX_COUNT
            || self.next.len() > SAFE_MAX_COUNT
            || self.members.len() > SAFE_MAX_COUNT
            || self.bodies.len() > SAFE_MAX_COUNT
            || self.last_payload.len() > SAFE_MAX_COUNT
        {
            return Err("destruction.Dispatch arrays exceed SAFE_MAX_COUNT".into());
        }
        if !self.impulse.iter().all(|v| v.is_finite())
            || !self.impulse_point.iter().all(|v| v.is_finite())
        {
            return Err("destruction.Dispatch impulse vectors must be finite".into());
        }
        Ok(())
    }
}

/// Dynamic timed/delayed damage fields with stable request IDs.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "destruction.Scheduled",
    summary = "Dynamically sized scheduled delayed and multi-tick damage fields with persistent per-bond selection weights."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct ScheduledComponent {
    pub active: BitSet,
    pub request: Vec<u32>,
    pub end: Vec<u32>,
    pub start: Vec<u32>,
    pub amount: Vec<f32>,
    pub mode: Vec<u32>,
    pub affected: Vec<Flags>,
    pub weights: Vec<Vec<f32>>,
    pub cause: Vec<u32>,
    pub reason: Vec<u32>,
    pub last: Vec<u32>,
    pub code: Vec<u32>,
}

impl ScheduledComponent {
    pub fn slot_count(&self) -> usize {
        self.request
            .len()
            .max(self.end.len())
            .max(self.start.len())
            .max(self.amount.len())
            .max(self.mode.len())
            .max(self.affected.len())
            .max(self.weights.len())
            .max(self.cause.len())
            .max(self.reason.len())
            .max(self.last.len())
            .max(self.code.len())
    }

    pub fn normalize(&mut self) {
        let len = self.slot_count();
        self.resize_slots(len);
    }

    pub fn resize_slots(&mut self, len: usize) {
        self.request.resize(len, 0);
        self.end.resize(len, 0);
        self.start.resize(len, 0);
        self.amount.resize(len, 0.0);
        self.mode.resize(len, 0);
        self.affected.resize(len, Flags::new());
        self.weights.resize(len, Vec::new());
        self.cause.resize(len, 0);
        self.reason.resize(len, 0);
        self.last.resize(len, 0);
        self.code.resize(len, 0);
    }

    pub fn validate(&self) -> Result<()> {
        if self.slot_count() > SAFE_MAX_COUNT {
            return Err("destruction.Scheduled slot count exceeds SAFE_MAX_COUNT".into());
        }
        if !self.amount.iter().all(|v| v.is_finite())
            || !self
                .weights
                .iter()
                .all(|row| row.iter().all(|v| v.is_finite()))
        {
            return Err("destruction.Scheduled numeric weights/amounts must be finite".into());
        }
        Ok(())
    }
}

/// Dynamically sized ring journal of authoritative structural, contact, sleep/wake, and cosmetic cue events.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "destruction.History",
    summary = "Deterministic dynamically sized ring journal of structural breaks, detaches, restores, landings, contacts, and debris cues."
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
    #[inline]
    pub fn ring_cap(&self) -> usize {
        if self.tick.is_empty() {
            DEFAULT_HISTORY_CAPACITY
        } else {
            self.tick.len()
        }
    }

    pub fn normalize_for(&mut self, parts: usize, bonds: usize) {
        let desired = history_capacity(parts, bonds);
        let cap = if self.regular > 0 && !self.tick.is_empty() {
            // Preserve existing modular ring size once events have been recorded.
            self.tick.len()
        } else {
            desired.max(self.tick.len())
        };
        self.tick.resize(cap, 0);
        self.kind.resize(cap, 0);
        self.part.resize(cap, 0);
        self.bond.resize(cap, 0);
        self.point.resize(cap, [0.0; 3]);
        self.cause.resize(cap, 0);
        self.material.resize(cap, 0);
        self.input.resize(cap, 0.0);
        self.applied.resize(cap, 0.0);
    }

    pub fn normalize(&mut self) {
        self.normalize_for(0, 0);
    }
}

/// Common-tick contact overflow appendix preserving contacts beyond the ring budget (unbounded dynamic storage).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "destruction.ContactTail",
    summary = "Contiguous dynamically sized single-tick contact overflow appendix for high-pressure collision frames."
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
    pub fn normalize(&mut self) {
        let len = self
            .part
            .len()
            .max(self.material.len())
            .max(self.cause.len())
            .max(self.x.len())
            .max(self.y.len())
            .max(self.z.len())
            .max(self.input.len());
        self.part.resize(len, 0);
        self.material.resize(len, 0);
        self.cause.resize(len, 0);
        self.x.resize(len, 0.0);
        self.y.resize(len, 0.0);
        self.z.resize(len, 0.0);
        self.input.resize(len, 0.0);
    }
}

/// Ownership link attached to each holder and dynamic pool body in an assembly.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "destruction.Node",
    summary = "Associates a kinematic holder or dynamic fragment pool body with its owning Collection and part bitset."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct NodeComponent {
    /// Entity ID of the owning destructible Collection.
    pub owner: Option<String>,
    /// Bitset of physical parts represented by this body.
    pub members: BitSet,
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

/// Sparse per-part or per-bond cosmetic debris style/count overrides (sorted by key).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "destruction.FragmentPolicy",
    summary = "Sparse sorted override table mapping specific part or bond keys to custom cosmetic debris styles and counts."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct FragmentPolicyComponent {
    #[pe(min = 0)]
    pub length: u32,
    pub keys: Vec<u32>,
    #[pe(min = 0, max = 5)]
    pub styles: Vec<u32>,
    #[pe(min = 0, max = 1024)]
    pub counts: Vec<u32>,
}

impl FragmentPolicyComponent {
    pub fn normalize(&mut self) {
        let cap = (self.length as usize)
            .max(self.keys.len())
            .max(self.styles.len())
            .max(self.counts.len());
        self.keys.resize(cap, 0);
        self.styles.resize(cap, 0);
        self.counts.resize(cap, 0);
    }

    pub fn validate(&self) -> Result<()> {
        let len = self.length as usize;
        if len > SAFE_MAX_COUNT {
            return Err("destruction.FragmentPolicy.length exceeds SAFE_MAX_COUNT".into());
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
    #[pe(min = 0)]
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
    pub fn normalize_for(&mut self, history_cap: usize) {
        let pal_len = self
            .materials
            .len()
            .max(self.styles.len())
            .max(self.finish.len())
            .max(self.counts.len());
        self.materials.resize(pal_len, 0);
        self.styles.resize(pal_len, [0.0; 4]);
        self.finish.resize(pal_len, [0.0; 4]);
        self.counts.resize(pal_len, 0);
        let ring_len = history_cap.max(self.generation.len());
        self.drift.resize(ring_len, [0.0; 3]);
        self.generation.resize(ring_len, 0);
        self.admitted.resize(ring_len, 0);
        self.reason.resize(ring_len, 0);
        self.last_change.resize(ring_len, 0);
        if self.last_payload.len() < PAYLOAD_WORDS {
            self.last_payload.resize(PAYLOAD_WORDS, 0);
        }
    }

    pub fn normalize(&mut self) {
        let cap = self.generation.len().max(DEFAULT_HISTORY_CAPACITY);
        self.normalize_for(cap);
    }

    pub fn validate(&self) -> Result<()> {
        if self.materials.len() > SAFE_MAX_COUNT
            || self.styles.len() > SAFE_MAX_COUNT
            || self.finish.len() > SAFE_MAX_COUNT
            || self.counts.len() > SAFE_MAX_COUNT
        {
            return Err("destruction.Debris palette arrays exceed SAFE_MAX_COUNT".into());
        }
        if self.capacity > SAFE_MAX_U32 {
            return Err(format!(
                "destruction.Debris.capacity must be within [0, {SAFE_MAX_U32}]"
            ));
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
