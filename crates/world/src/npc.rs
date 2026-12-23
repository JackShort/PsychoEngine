//! Lean NPC schema DTOs and runtime host seam (`NpcHost`).
//!
//! All deterministic perception, fact memory, declarative utility policies,
//! entity-owned spots/claims, and scored-point spatial queries live in the
//! Tier-1 `pe-npc` plugin crate (`plugins/npc`), which registers its runtime
//! via [`register_npc_host`] inside `pe_npc::register_sim()`.
use crate::typed_json::TypedJson;
use crate::{Arcade, Physics, Presentation, Project, Result, Terrain};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::any::Any;
use std::collections::{BTreeMap as Map, BTreeSet as Set};
use std::sync::{Arc, OnceLock};

const MISSING_HOST: &str = "npc requires the pe-npc plugin to be registered";

fn one() -> f32 {
    1.
}
fn depth() -> usize {
    4
}
fn enabled() -> bool {
    true
}
fn mask() -> u32 {
    u32::MAX
}
fn sun_distance() -> f32 {
    256.
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Profile {
    pub range: f32,
    pub fov: f32,
    pub eye: [f32; 3],
    pub forward: [f32; 3],
    pub min_exposure: f32,
    pub proximity: f32,
    pub hearing: f32,
    pub threshold: f32,
    pub obstruction: f32,
    pub categories: Vec<String>,
    pub occlusion: bool,
    pub terrain: bool,
    pub layer: u32,
    pub mask: u32,
    pub sense_every: u32,
    pub decide_every: u32,
    pub stagger: bool,
    pub max_signals: usize,
    pub targets: Vec<String>,
}
impl Default for Profile {
    fn default() -> Self {
        Self {
            range: 20.,
            fov: 120.,
            eye: [0.; 3],
            forward: [0., 0., -1.],
            min_exposure: 0.,
            proximity: 0.,
            hearing: 20.,
            threshold: 0.001,
            obstruction: 0.35,
            categories: vec![],
            occlusion: true,
            terrain: true,
            layer: u32::MAX,
            mask: u32::MAX,
            sense_every: 1,
            decide_every: 1,
            stagger: false,
            max_signals: 12,
            targets: vec![],
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Agent {
    pub profile: String,
    #[serde(default)]
    pub targets: Vec<String>,
    #[serde(default)]
    pub team: Option<String>,
    #[serde(default)]
    pub phase: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Target {
    #[serde(default)]
    pub offset: [f32; 3],
    #[serde(default = "one")]
    pub exposure: f32,
}
impl Default for Target {
    fn default() -> Self {
        Self {
            offset: [0.; 3],
            exposure: 1.,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Light {
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub origin: Option<[f32; 3]>,
    #[serde(default)]
    pub offset: [f32; 3],
    pub radius: f32,
    #[serde(default = "one")]
    pub intensity: f32,
    #[serde(default = "enabled")]
    pub shadows: bool,
    #[serde(default = "mask")]
    pub mask: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Sun {
    pub direction: [f32; 3],
    #[serde(default = "one")]
    pub intensity: f32,
    #[serde(default = "sun_distance")]
    pub distance: f32,
    #[serde(default = "mask")]
    pub mask: u32,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum FactKind {
    Number,
    Integer,
    Boolean,
    String,
    Position,
    Entity,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Sharing {
    #[default]
    Private,
    Team,
    All,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct FactSpec {
    #[serde(rename = "type")]
    pub kind: FactKind,
    #[serde(default)]
    pub ttl: Option<u32>,
    #[serde(default)]
    pub share: Sharing,
}

/// Transparent schema carrier for an entity's `Policy` component; validated and
/// compiled by `pe-npc`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(transparent)]
pub struct PolicyBinding(pub Value);

/// Transparent schema carrier for an entity's `Spot` component; validated and
/// compiled by `pe-npc`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(transparent)]
pub struct Spot(pub Value);

/// Transparent schema carrier for per-tick script NPC intents; parsed and
/// validated strictly by `pe-npc`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(transparent)]
pub struct Changes(pub Value);

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Config {
    pub profiles: Map<String, Profile>,
    pub agents: Map<String, Agent>,
    pub targets: Map<String, Target>,
    pub facts: Map<String, FactSpec>,
    #[serde(default = "one")]
    pub ambient: f32,
    pub lights: Map<String, Light>,
    pub sun: Option<Sun>,
    #[serde(default = "depth")]
    pub trace_depth: usize,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub policies: Map<String, Value>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub spots: Map<String, Value>,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            profiles: Map::new(),
            agents: Map::new(),
            targets: Map::new(),
            facts: Map::new(),
            ambient: 1.,
            lights: Map::new(),
            sun: None,
            trace_depth: depth(),
            policies: Map::new(),
            spots: Map::new(),
        }
    }
}

impl Config {
    pub fn validate(&self) -> Result<()> {
        npc_host().ok_or_else(|| MISSING_HOST.to_string())?.validate_config(self)
    }
    pub fn validate_project(&self, p: &Project) -> Result<()> {
        npc_host()
            .ok_or_else(|| MISSING_HOST.to_string())?
            .validate_project(self, p)
    }
}

pub fn validate_project_entities(p: &Project) -> Result<()> {
    let has_npc = p.game.play.as_ref().is_some_and(|v| v.npc.is_some())
        || p.scene
            .entities
            .iter()
            .any(|e| e.components.policy.is_some() || e.components.spot.is_some());
    if !has_npc {
        return Ok(());
    }
    npc_host()
        .ok_or_else(|| MISSING_HOST.to_string())?
        .validate_project_entities(p)
}

pub struct SpotsContext<'a> {
    pub world: &'a str,
    pub physics: &'a Physics,
    pub terrain: &'a Terrain,
    pub poses: &'a Map<String, Presentation>,
    pub tags: &'a Map<String, Vec<String>>,
    pub plan: Option<&'a Plan>,
    pub storage: Option<&'a Storage>,
    pub mesh: Option<&'a crate::navigation::walk::Mesh>,
    pub generation: &'a dyn Fn(&str) -> Option<u32>,
}

pub trait NpcPlanHandle: Send + Sync + std::fmt::Debug {
    fn as_any(&self) -> &dyn Any;
    fn clone_arc(&self) -> Arc<dyn NpcPlanHandle>;
}

pub trait NpcStorageHandle: Send + Sync + std::fmt::Debug {
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
    fn clone_box(&self) -> Box<dyn NpcStorageHandle>;
    fn eq_handle(&self, other: &dyn NpcStorageHandle) -> bool;
    fn to_typed_json(&self) -> Result<TypedJson>;
    fn frame(&self) -> Result<Value>;
    fn frame_with(&self, plan: &Plan, game: &Arcade, stage: &crate::Stage) -> Result<Value>;
    fn inspect(&self, id: &str) -> Option<Value>;
    fn sense(
        &mut self,
        plan: &Plan,
        game: &Arcade,
        terrain: &Terrain,
        tick: u32,
        field: Option<crate::climate::field::Field<'_>>,
        mesh: Option<&crate::navigation::walk::Mesh>,
    ) -> Result<()>;
    fn commit(
        &mut self,
        plan: &Plan,
        game: &Arcade,
        terrain: &Terrain,
        mesh: Option<&crate::navigation::walk::Mesh>,
        changes: Changes,
    ) -> Result<()>;
    fn carry_from(&mut self, old: Option<&Storage>, carried: &Set<String>, tick: u32);
    /// The origin of a streamed world has moved: add `delta` to every place in the world.
    fn shift(&mut self, delta: [f32; 3]);
}

pub trait NpcHost: Send + Sync {
    fn validate_config(&self, config: &Config) -> Result<()>;
    fn validate_project(&self, config: &Config, p: &Project) -> Result<()>;
    fn validate_project_entities(&self, p: &Project) -> Result<()>;
    fn compile_plan(&self, p: &Project) -> Option<Arc<dyn NpcPlanHandle>>;
    fn start_storage(
        &self,
        plan: &Plan,
        game: &Arcade,
        terrain: &Terrain,
    ) -> Result<Box<dyn NpcStorageHandle>>;
    fn deserialize_storage(&self, value: Value) -> Result<Box<dyn NpcStorageHandle>>;
    fn evaluate_spots(&self, ctx: &SpotsContext<'_>, query: &Value) -> Result<Value>;
    fn evaluate_project_spots(&self, p: &Project, query: &Value) -> Result<Value>;
}

static NPC_HOST: OnceLock<&'static dyn NpcHost> = OnceLock::new();

/// Whether the project has characters of its own: `play.npc`, a policy or a spot.
pub fn is_configured(p: &Project) -> bool {
    p.game.play.as_ref().is_some_and(|v| v.npc.is_some())
        || p.scene
            .entities
            .iter()
            .any(|e| e.components.policy.is_some() || e.components.spot.is_some())
}

pub fn register_npc_host(host: &'static dyn NpcHost) {
    let _ = NPC_HOST.set(host);
}

pub fn npc_host() -> Option<&'static dyn NpcHost> {
    NPC_HOST.get().copied()
}

#[derive(Debug)]
pub struct Plan(Arc<dyn NpcPlanHandle>);

impl Clone for Plan {
    fn clone(&self) -> Self {
        Self(self.0.clone_arc())
    }
}

impl Plan {
    pub fn from_handle(handle: Arc<dyn NpcPlanHandle>) -> Self {
        Self(handle)
    }
    pub fn handle(&self) -> &dyn NpcPlanHandle {
        self.0.as_ref()
    }
    pub fn from_project(p: &Project) -> Option<Self> {
        if !is_configured(p) {
            return None;
        }
        npc_host()?.compile_plan(p).map(Self)
    }
}

#[derive(Debug)]
pub struct Storage(Box<dyn NpcStorageHandle>);

impl Clone for Storage {
    fn clone(&self) -> Self {
        Self(self.0.clone_box())
    }
}

impl PartialEq for Storage {
    fn eq(&self, other: &Self) -> bool {
        self.0.eq_handle(other.0.as_ref())
    }
}

impl Serialize for Storage {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        let typed = self
            .0
            .to_typed_json()
            .map_err(serde::ser::Error::custom)?;
        typed.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Storage {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        let host = npc_host().ok_or_else(|| serde::de::Error::custom(MISSING_HOST))?;
        host.deserialize_storage(value)
            .map(Self)
            .map_err(serde::de::Error::custom)
    }
}

impl Storage {
    pub fn from_handle(handle: Box<dyn NpcStorageHandle>) -> Self {
        Self(handle)
    }
    pub fn handle(&self) -> &dyn NpcStorageHandle {
        self.0.as_ref()
    }
    pub fn handle_mut(&mut self) -> &mut (dyn NpcStorageHandle + 'static) {
        self.0.as_mut()
    }
    pub fn start(plan: &Plan, game: &Arcade, terrain: &Terrain) -> Result<Self> {
        npc_host()
            .ok_or_else(|| MISSING_HOST.to_string())?
            .start_storage(plan, game, terrain)
            .map(Self)
    }
    pub fn frame(&self) -> Result<Value> {
        self.0.frame()
    }
    pub fn frame_with(&self, plan: &Plan, game: &Arcade, stage: &crate::Stage) -> Result<Value> {
        self.0.frame_with(plan, game, stage)
    }
    pub fn inspect(&self, id: &str) -> Option<Value> {
        self.0.inspect(id)
    }
    pub fn sense(
        &mut self,
        plan: &Plan,
        game: &Arcade,
        terrain: &Terrain,
        tick: u32,
        field: Option<crate::climate::field::Field<'_>>,
        mesh: Option<&crate::navigation::walk::Mesh>,
    ) -> Result<()> {
        self.0.sense(plan, game, terrain, tick, field, mesh)
    }
    pub fn commit(
        &mut self,
        plan: &Plan,
        game: &Arcade,
        terrain: &Terrain,
        mesh: Option<&crate::navigation::walk::Mesh>,
        changes: Changes,
    ) -> Result<()> {
        self.0.commit(plan, game, terrain, mesh, changes)
    }
    pub fn carry_from(&mut self, old: Option<&Storage>, carried: &Set<String>, tick: u32) {
        self.0.carry_from(old, carried, tick)
    }
    pub fn shift(&mut self, delta: [f32; 3]) {
        self.0.shift(delta)
    }
}

pub mod spots {
    use super::*;

    pub fn evaluate(ctx: &SpotsContext<'_>, raw: &Value) -> Result<Value> {
        npc_host()
            .ok_or_else(|| MISSING_HOST.to_string())?
            .evaluate_spots(ctx, raw)
    }

    pub fn evaluate_project(p: &Project, query: &Value) -> Result<Value> {
        npc_host()
            .ok_or_else(|| MISSING_HOST.to_string())?
            .evaluate_project_spots(p, query)
    }
}

impl Arcade {
    pub fn evaluate_spots(&self, stage: &crate::Stage, query: &Value) -> Result<Value> {
        let generation = |id: &str| -> Option<u32> {
            if let Some(s) = &self.sdk {
                Some(s.members.get(id)?.handle.generation)
            } else {
                self.poses.get(id)?;
                self.level
                    .as_ref()
                    .map_or(Some(1), |level| level.generations.get(id).copied())
            }
        };
        let ctx = SpotsContext {
            world: &stage.world_id,
            physics: &self.physics,
            terrain: &stage.terrain,
            poses: &self.poses,
            tags: &stage.actor_tags,
            plan: stage.npc.as_ref(),
            storage: self.npc.as_ref(),
            mesh: self.walk_mesh(stage),
            generation: &generation,
        };
        spots::evaluate(&ctx, query)
    }
    pub fn sense_npc(&mut self, stage: &crate::Stage, tick: u32) -> Result<()> {
        if let Some(plan) = &stage.npc {
            let mut state = self.npc.take().ok_or("Missing NPC state")?;
            let mesh = self.walk_mesh(stage);
            state.sense(plan, self, &stage.terrain, tick, None, mesh)?;
            self.npc = Some(state);
        }
        Ok(())
    }
    pub fn commit_npc(
        &mut self,
        stage: &crate::Stage,
        changes: Option<Changes>,
    ) -> Result<()> {
        if let Some(plan) = &stage.npc {
            let mut state = self.npc.take().ok_or("Missing NPC state")?;
            let mesh = self.walk_mesh(stage);
            state.commit(
                plan,
                self,
                &stage.terrain,
                mesh,
                changes.unwrap_or_else(|| Changes(json!({}))),
            )?;
            self.npc = Some(state);
        } else if changes.is_some() {
            return Err(
                "NPC intents require game.play.npc or entity Policy/Spot components".into(),
            );
        }
        Ok(())
    }
}

/// The SDK's owner identity is supplied by the validated binding. A behavior
/// cannot redirect a private write or impersonate another sound source.
pub(crate) fn append_sdk(owner: &str, command: &Value, out: &mut Value) -> Result<()> {
    let (id, _) = owner
        .split_once('/')
        .ok_or("Use the world's npc changes for unbound actions")?;
    let field = command["field"]
        .as_str()
        .ok_or("NPC effect needs a field")?;
    let actor = match field {
        "write" | "forget" | "share" | "decisions" | "claims" | "releases" => "agent",
        "sounds" => "source",
        _ => return Err(format!("Unsupported NPC effect {field}")),
    };
    let mut effect = command["value"].clone();
    if !effect.is_object() || effect.get(actor).is_some_and(|v| v != id) {
        return Err(format!(
            "{owner} cannot submit an NPC effect for another actor"
        ));
    }
    effect[actor] = json!(id);
    if out.get("npc").is_none() {
        out["npc"] = json!({})
    }
    let npc = out["npc"].as_object_mut().ok_or("Expected npc changes")?;
    npc.entry(field)
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or("Expected an NPC effect list")?
        .push(effect);
    Ok(())
}
