//! Deterministic actor perception, memory and decision evidence. All owners
//! observe one frozen world. Psychoscript supplies policy and explicit writes.
//! Hearing is independent of platform audio and visibility is independent of
//! render quality or graphics-device readback.
use glam::{DQuat, DVec2, DVec3};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::any::Any;
use std::collections::{BTreeMap as Map, BTreeSet as Set};
use std::sync::Arc;
use world::npc::{
    Changes as RawChanges, NpcHost, NpcPlanHandle, NpcStorageHandle, Plan as WorldPlan,
    SpotsContext as WorldSpotsContext, Storage as WorldStorage,
};
use world::plugin::shift_place;
use world::typed_json::TypedJson;
use world::{
    Arcade, MAX_PLAY_TICKS, MAX_TICKS, Presentation, Project, Result, Stage, Terrain, sdk::Handle,
    valid_id,
};

pub mod claims;
pub mod config;
pub mod facts;
pub mod perception;
pub mod policy;
pub mod spots;
pub mod trace;

pub use claims::{Claim, ClaimRequest, ClaimedSpot, ReleaseRequest, ResolvedSpot, Spot, SpotSpec};
pub use config::{NpcPlan, validate_config, validate_project, validate_project_entities};
pub use facts::{Fact, Forget, Recipients, Reference, Share, Write};
pub use perception::{Heard, Near, Probe, Sound, Visible};
pub use policy::{
    CompareOp, FactField, Mode, Policy, PolicyBinding, PolicyCondition, PolicyCursor,
    ResponseCurve, ScoreTerm, Sensor, Transition,
};
pub use spots::{
    Criterion, CriterionScore, Generator, RejectedCandidate, ScoredCandidate, SpotsContext,
    SpotsQuery, SpotsReport, TargetRef,
};
use trace::History;
pub use trace::{Alternative, Condition, Decision, Trace};
pub use world::npc::{Agent, Config, FactKind, FactSpec, Light, Profile, Sharing, Sun, Target};

const MAX_AGENTS: usize = usize::MAX / 2;
const MAX_ACTIONS: usize = usize::MAX / 2;

fn name(key: &str) -> bool {
    valid_id(key) && !matches!(key, "constructor" | "prototype" | "__proto__")
}
fn coordinate(v: [f32; 3]) -> bool {
    v.iter().all(|x| x.abs() <= 100_000.)
}
fn zero(v: f32) -> f32 {
    if v == 0. { 0. } else { v }
}
fn vector(v: [f32; 3]) -> DVec3 {
    DVec3::from_array(v.map(f64::from))
}
fn position(v: DVec3) -> [f32; 3] {
    v.as_vec3().to_array().map(zero)
}
fn rotation(p: &Presentation) -> DQuat {
    DQuat::from_array(p.rotation.map(f64::from)).normalize()
}
fn local(p: &Presentation, offset: [f32; 3]) -> DVec3 {
    vector(p.translation) + rotation(p) * (vector(p.scale) * vector(offset))
}
pub(crate) fn project_plane(plane: world::physics::Plane, p: DVec3) -> DVec3 {
    match plane {
        world::physics::Plane::Xy => DVec3::new(p.x, p.y, 0.),
        world::physics::Plane::Xz => DVec3::new(p.x, 0., p.z),
    }
}

/// Downcast a `world::npc::Plan` handle to the concrete [`NpcPlan`].
pub fn downcast_plan(plan: &WorldPlan) -> Result<&NpcPlan> {
    plan.handle()
        .as_any()
        .downcast_ref::<NpcPlan>()
        .ok_or_else(|| "npc: incompatible plan handle".to_string())
}

/// Downcast a `world::npc::Storage` handle to the concrete [`NpcStorage`].
pub fn downcast_storage(storage: &WorldStorage) -> Option<&NpcStorage> {
    storage.handle().as_any().downcast_ref::<NpcStorage>()
}

/// Mutably downcast a `world::npc::Storage` handle to the concrete [`NpcStorage`].
pub fn downcast_storage_mut(storage: &mut WorldStorage) -> Option<&mut NpcStorage> {
    storage.handle_mut().as_any_mut().downcast_mut::<NpcStorage>()
}

/// The runtime-facing evidence for one actor. Reading this snapshot cannot
/// reveal other owners' private memories through a behavior binding.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Observation {
    pub profile: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team: Option<String>,
    pub sense: bool,
    pub decide: bool,
    pub sense_tick: Option<u32>,
    pub visible: Vec<Visible>,
    pub proximity: Vec<Near>,
    pub heard: Vec<Heard>,
    pub facts: Map<String, Fact>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<PolicyCursor>,
    #[serde(default)]
    pub claims: Vec<ClaimedSpot>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentState {
    pub generation: u32,
    pub view: Observation,
    pub probes: Vec<Probe>,
    pending: Vec<Heard>,
    history: History,
    pub dropped_sounds: u32,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    cooldown_until: Map<String, u32>,
    #[serde(skip)]
    pending_decision: Option<Decision>,
}
impl AgentState {
    pub fn traces(&self) -> impl ExactSizeIterator<Item = &Trace> {
        self.history.0.iter().map(AsRef::as_ref)
    }
    fn inspect(&self) -> Value {
        let mut data = json!(&self.view);
        data["generation"] = json!(self.generation);
        data["probes"] = json!(&self.probes);
        data["traces"] = json!(&self.history);
        data["pendingSounds"] = json!(self.pending.len());
        data["droppedSounds"] = json!(self.dropped_sounds);
        data
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Stats {
    pub active: usize,
    pub sensed: usize,
    pub scheduled: usize,
    pub targets: usize,
    pub sight_rays: usize,
    pub light_rays: usize,
    pub sound_rays: usize,
    pub emitted: usize,
    pub delivered: usize,
    pub expired: usize,
    pub invalidated: usize,
    pub shared: usize,
    pub decisions: usize,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NpcStorage {
    pub tick: u32,
    pub agents: Map<String, AgentState>,
    pub stats: Stats,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub claims: Map<String, Vec<Claim>>,
    /// How far the origin of a streamed world has moved since the level opened, for the
    /// spots of `play.npc.spots` that have a place in the world.
    #[serde(default, skip_serializing_if = "still")]
    moved: [f32; 3],
}

fn still(moved: &[f32; 3]) -> bool {
    *moved == [0.; 3]
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct NpcChanges {
    pub write: Vec<Write>,
    pub forget: Vec<Forget>,
    pub share: Vec<Share>,
    pub sounds: Vec<Sound>,
    pub decisions: Vec<Decision>,
    pub claims: Vec<ClaimRequest>,
    pub releases: Vec<ReleaseRequest>,
}

/// Handle resolution uses the same generations as runtime SDK pools.
pub(crate) struct Scope<'a> {
    game: &'a Arcade,
    plan: &'a NpcPlan,
    terrain: &'a Terrain,
    mesh: Option<&'a world::navigation::walk::Mesh>,
    /// How far the origin of a streamed world has moved. Fog volumes and the lamps of the
    /// settings keep the frame that it opened in.
    moved: [f32; 3],
}
impl<'a> Scope<'a> {
    fn weather(&self) -> &world::climate::Weather {
        self.game.weather.as_ref().unwrap_or(&self.plan.weather)
    }
    /// How much light the air lets through between two points.
    fn through_air(&self, air: &world::climate::Atmosphere, line: [DVec3; 2], tick: u32) -> f32 {
        let [a, b] = line.map(|p| position(p - vector(self.moved)));
        air.visibility(a, b, tick, self.weather())
    }
    fn generation(&self, id: &str) -> Option<u32> {
        if let Some(s) = &self.game.sdk {
            Some(s.members.get(id)?.handle.generation)
        } else {
            self.game.poses.get(id)?;
            self.game
                .level
                .as_ref()
                .map_or(Some(1), |level| level.generations.get(id).copied())
        }
    }
    fn pose(&self, id: &str) -> Option<&'a Presentation> {
        self.generation(id)?;
        if self.game.physics.pose(id).is_some_and(|p| !p.enabled) {
            return None;
        }
        self.game.poses.get(id)
    }
    fn handle(&self, id: &str) -> Result<Handle> {
        let generation = self
            .generation(id)
            .ok_or_else(|| format!("npc: actor {id} does not exist or is inactive"))?;
        Ok(Handle {
            world: self.plan.world.clone(),
            id: id.to_owned(),
            generation,
        })
    }
    fn live(&self, h: &Handle) -> bool {
        self.plan.world == h.world && self.generation(&h.id) == Some(h.generation)
    }
}

impl NpcStorage {
    /// Move what the characters know and remember. Traces stay as they were recorded.
    fn shift(&mut self, delta: [f32; 3]) {
        shift_place(&mut self.moved, delta);
        for agent in self.agents.values_mut() {
            let view = &mut agent.view;
            for seen in &mut view.visible {
                shift_place(&mut seen.position, delta);
                shift_place(&mut seen.sample, delta);
            }
            for near in &mut view.proximity {
                shift_place(&mut near.position, delta);
            }
            for sound in view.heard.iter_mut().chain(&mut agent.pending) {
                shift_place(&mut sound.origin, delta);
            }
            for claim in &mut view.claims {
                shift_place(&mut claim.position, delta);
            }
            for fact in view.facts.values_mut().filter(|f| f.kind == FactKind::Position) {
                if let Ok(mut place) = serde_json::from_value::<[f32; 3]>(fact.value.clone()) {
                    shift_place(&mut place, delta);
                    fact.value = json!(place.map(zero));
                }
            }
        }
    }
    pub fn start(plan: &NpcPlan, game: &Arcade, terrain: &Terrain) -> Result<Self> {
        plan.check_actors(game)?;
        let mut storage = Self::default();
        storage.sync(&Scope {
            game,
            plan,
            terrain,
            mesh: None,
            moved: [0.; 3],
        });
        Ok(storage)
    }
    fn sync(&mut self, s: &Scope<'_>) {
        self.agents.retain(|id, state| {
            s.generation(id) == Some(state.generation) && s.plan.config.agents.contains_key(id)
        });
        for (id, a) in &s.plan.config.agents {
            let Some(generation) = s.generation(id) else {
                continue;
            };
            if !self.agents.contains_key(id) {
                let policy = s.plan.policies.get(id).map(policy::BoundPolicy::initial_cursor);
                self.agents.insert(
                    id.clone(),
                    AgentState {
                        generation,
                        view: Observation {
                            profile: a.profile.clone(),
                            team: a.team.clone(),
                            policy,
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                );
            }
        }
        self.stats.active = self.agents.len();
    }
    pub fn frame(&self) -> Result<Value> {
        let mut agents = serde_json::Map::new();
        let mut sense = vec![];
        let mut decide = vec![];
        let states = self.agents.iter().collect::<Vec<_>>();
        let views = world::parallel::par_map_indexed(&states, 32, |_, (_, state)| json!(&state.view));
        for ((id, state), view) in states.into_iter().zip(views) {
            if state.view.sense {
                sense.push(id)
            }
            if state.view.decide {
                decide.push(id)
            }
            agents.insert(id.clone(), view);
        }
        Ok(json!({"agents":agents,"sense":sense,"decide":decide}))
    }
    pub(crate) fn frame_with(
        &self,
        plan: &NpcPlan,
        game: &Arcade,
        stage: &Stage,
    ) -> Result<Value> {
        let mut out = self.frame()?;
        if !plan.spots.is_empty() {
            let scope = Scope {
                game,
                plan,
                terrain: &stage.terrain,
                mesh: game.walk_mesh(stage),
                moved: self.moved,
            };
            let resolved = self.resolve_spots(
                plan,
                &game.poses,
                |id| scope.pose(id).is_some(),
                &stage.terrain,
                scope.mesh,
            );
            out["spots"] = json!(resolved);
        }
        Ok(out)
    }
    pub fn inspect(&self, id: &str) -> Option<Value> {
        Some(self.agents.get(id)?.inspect())
    }
    pub(crate) fn sense(
        &mut self,
        plan: &NpcPlan,
        game: &Arcade,
        terrain: &Terrain,
        tick: u32,
        mesh: Option<&world::navigation::walk::Mesh>,
    ) -> Result<()> {
        self.sense_all(
            &Scope {
                game,
                plan,
                terrain,
                mesh,
                moved: self.moved,
            },
            tick,
        )
    }
    fn sense_all(&mut self, s: &Scope<'_>, tick: u32) -> Result<()> {
        if self.tick.checked_add(1) != Some(tick) || tick > MAX_PLAY_TICKS {
            return Err("Out-of-order NPC tick".into());
        }
        self.tick = tick;
        self.stats = Stats::default();
        self.sync(s);
        self.prune(s, tick);
        self.prune_claims(s, tick);
        self.observe(s)?;
        self.refresh_agent_claims(s);
        self.evaluate_policies(s);
        Ok(())
    }
    pub(crate) fn commit(
        &mut self,
        plan: &NpcPlan,
        game: &Arcade,
        terrain: &Terrain,
        mesh: Option<&world::navigation::walk::Mesh>,
        changes: NpcChanges,
    ) -> Result<()> {
        let s = Scope {
            game,
            plan,
            terrain,
            mesh,
            moved: self.moved,
        };
        let NpcChanges {
            write,
            forget,
            share,
            sounds,
            decisions,
            claims,
            releases,
        } = changes;
        // Trace the exact evidence seen by policy, before writes or referrals.
        self.record(plan, decisions)?;
        self.write_facts(&s, write, forget, share)?;
        self.apply_claims(&s, claims, releases)?;
        self.emit(&s, sounds)?;
        self.sync(&s);
        self.prune(&s, self.tick);
        self.prune_claims(&s, self.tick);
        self.refresh_agent_claims(&s);
        Ok(())
    }
}

impl NpcPlanHandle for NpcPlan {
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn clone_arc(&self) -> Arc<dyn NpcPlanHandle> {
        Arc::new(self.clone())
    }
}

impl NpcStorageHandle for NpcStorage {
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
    fn clone_box(&self) -> Box<dyn NpcStorageHandle> {
        Box::new(self.clone())
    }
    fn eq_handle(&self, other: &dyn NpcStorageHandle) -> bool {
        other
            .as_any()
            .downcast_ref::<Self>()
            .is_some_and(|o| o == self)
    }
    fn to_typed_json(&self) -> Result<TypedJson> {
        world::typed_json::to_typed_json(self)
    }
    fn frame(&self) -> Result<Value> {
        NpcStorage::frame(self)
    }
    fn frame_with(&self, plan: &WorldPlan, game: &Arcade, stage: &Stage) -> Result<Value> {
        let plan = downcast_plan(plan)?;
        NpcStorage::frame_with(self, plan, game, stage)
    }
    fn inspect(&self, id: &str) -> Option<Value> {
        NpcStorage::inspect(self, id)
    }
    fn sense(
        &mut self,
        plan: &WorldPlan,
        game: &Arcade,
        terrain: &Terrain,
        tick: u32,
        mesh: Option<&world::navigation::walk::Mesh>,
    ) -> Result<()> {
        let plan = downcast_plan(plan)?;
        NpcStorage::sense(self, plan, game, terrain, tick, mesh)
    }
    fn commit(
        &mut self,
        plan: &WorldPlan,
        game: &Arcade,
        terrain: &Terrain,
        mesh: Option<&world::navigation::walk::Mesh>,
        changes: RawChanges,
    ) -> Result<()> {
        let plan = downcast_plan(plan)?;
        let parsed: NpcChanges =
            world::parse_json_value(&changes.0).map_err(|e| format!("step result: {e}"))?;
        NpcStorage::commit(self, plan, game, terrain, mesh, parsed)
    }
    fn shift(&mut self, delta: [f32; 3]) {
        NpcStorage::shift(self, delta)
    }
    fn carry_from(&mut self, old: Option<&WorldStorage>, carried: &Set<String>, tick: u32) {
        self.tick = tick.saturating_sub(1);
        let prev = old.and_then(downcast_storage);
        for id in carried {
            if let (Some(agent), Some(before)) = (
                self.agents.get_mut(id),
                prev.and_then(|s| s.agents.get(id)),
            ) {
                // Perception and queued sounds belong to the old space. Typed
                // memories are pruned against fresh handles before dispatch.
                agent.view.facts.clone_from(&before.view.facts);
            }
        }
    }
}

/// Zero-sized runtime host registered into `world::npc` by `pe_npc::register_sim()`.
pub struct Host;

/// Global static [`NpcHost`] instance wired by [`crate::register_sim`].
pub static HOST: Host = Host;

impl NpcHost for Host {
    fn validate_config(&self, config: &Config) -> Result<()> {
        config::validate_config(config)
    }
    fn validate_project(&self, config: &Config, p: &Project) -> Result<()> {
        config::validate_project(config, p)
    }
    fn validate_project_entities(&self, p: &Project) -> Result<()> {
        config::validate_project_entities(p)
    }
    fn compile_plan(&self, p: &Project) -> Option<Arc<dyn NpcPlanHandle>> {
        NpcPlan::from_project(p).map(|plan| Arc::new(plan) as Arc<dyn NpcPlanHandle>)
    }
    fn start_storage(
        &self,
        plan: &WorldPlan,
        game: &Arcade,
        terrain: &Terrain,
    ) -> Result<Box<dyn NpcStorageHandle>> {
        let plan = downcast_plan(plan)?;
        NpcStorage::start(plan, game, terrain).map(|s| Box::new(s) as Box<dyn NpcStorageHandle>)
    }
    fn deserialize_storage(&self, value: Value) -> Result<Box<dyn NpcStorageHandle>> {
        let storage: NpcStorage = serde_json::from_value(value).map_err(|e| e.to_string())?;
        Ok(Box::new(storage))
    }
    fn evaluate_spots(&self, ctx: &WorldSpotsContext<'_>, query: &Value) -> Result<Value> {
        let rt_ctx = spots::SpotsContext::from_world(ctx)?;
        spots::evaluate(&rt_ctx, query)
    }
    fn evaluate_project_spots(&self, p: &Project, query: &Value) -> Result<Value> {
        spots::evaluate_project(p, query)
    }
}

#[cfg(test)]
mod tests;
