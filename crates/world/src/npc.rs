//! Deterministic actor perception, memory and decision evidence. All owners
//! observe one frozen world. Psychoscript supplies policy and explicit writes.
//! Hearing is independent of platform audio and visibility is independent of
//! render quality or graphics-device readback.
use crate::{Arcade, MAX_TICKS, Presentation, Project, Result, Terrain, sdk::Handle, valid_id};
use glam::{DQuat, DVec2, DVec3};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap as Map, BTreeSet as Set};
use std::sync::Arc;

pub mod claims;
mod config;
mod facts;
mod perception;
pub mod policy;
pub mod spots;
mod trace;
pub use claims::{Claim, ClaimRequest, ClaimedSpot, ReleaseRequest, ResolvedSpot, Spot, SpotSpec};
pub use config::{
    Agent, Config, FactKind, FactSpec, Light, Plan, Profile, Sharing, Sun, Target,
    validate_project_entities,
};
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

const MAX_AGENTS: usize = 512;
const MAX_SIGNALS: usize = 32;
const MAX_ACTIONS: usize = 2048;
const MAX_BYTES: usize = 1_048_576;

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
pub struct Storage {
    pub tick: u32,
    pub agents: Map<String, AgentState>,
    pub stats: Stats,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub claims: Map<String, Vec<Claim>>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Changes {
    pub write: Vec<Write>,
    pub forget: Vec<Forget>,
    pub share: Vec<Share>,
    pub sounds: Vec<Sound>,
    pub decisions: Vec<Decision>,
    pub claims: Vec<ClaimRequest>,
    pub releases: Vec<ReleaseRequest>,
}

/// Handle resolution uses the same generations as runtime SDK pools.
struct Scope<'a> {
    game: &'a Arcade,
    plan: &'a Plan,
    terrain: &'a Terrain,
    field: Option<crate::climate::field::Field<'a>>,
    mesh: Option<&'a crate::navigation::walk::Mesh>,
}
impl Scope<'_> {
    fn generation(&self, id: &str) -> Option<u32> {
        if let Some(s) = &self.game.sdk {
            Some(s.members.get(id)?.handle.generation)
        } else {
            self.game.poses.get(id)?;
            self.game.level.as_ref().map_or(Some(1), |level| level.generations.get(id).copied())
        }
    }
    fn pose(&self, id: &str) -> Option<&Presentation> {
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

impl Storage {
    pub fn start(plan: &Plan, game: &Arcade, terrain: &Terrain) -> Result<Self> {
        plan.check_actors(game)?;
        let mut storage = Self::default();
        storage.sync(&Scope {
            game,
            plan,
            terrain,
            field: None,
            mesh: None,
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
        let mut bytes = 0;
        for (id, state) in &self.agents {
            if state.view.sense {
                sense.push(id)
            }
            if state.view.decide {
                decide.push(id)
            }
            let view = json!(&state.view);
            bytes += id.len() * 3 + view.to_string().len() + 16;
            if bytes > MAX_BYTES {
                return Err(
                    "NPC frame exceeds 1 MiB. Reduce per-profile maxSignals or stored facts".into(),
                );
            }
            agents.insert(id.clone(), view);
        }
        Ok(json!({"agents":agents,"sense":sense,"decide":decide}))
    }
    pub(crate) fn frame_with(
        &self,
        plan: &Plan,
        game: &Arcade,
        stage: &crate::Stage,
    ) -> Result<Value> {
        let mut out = self.frame()?;
        if !plan.spots.is_empty() {
            let scope = Scope {
                game,
                plan,
                terrain: &stage.terrain,
                field: None,
                mesh: game.walk_mesh(stage),
            };
            let resolved = self.resolve_spots(
                plan,
                &game.poses,
                |id| scope.pose(id).is_some(),
                &stage.terrain,
                scope.mesh,
            );
            let spots_val = json!(resolved);
            let total = out.to_string().len() + spots_val.to_string().len();
            if total > MAX_BYTES {
                return Err(
                    "NPC frame exceeds 1 MiB. Reduce spots, maxSignals or stored facts".into(),
                );
            }
            out["spots"] = spots_val;
        }
        Ok(out)
    }
    pub fn inspect(&self, id: &str) -> Option<Value> {
        Some(self.agents.get(id)?.inspect())
    }
    pub(crate) fn sense(
        &mut self,
        plan: &Plan,
        game: &Arcade,
        terrain: &Terrain,
        tick: u32,
        field: Option<crate::climate::field::Field<'_>>,
        mesh: Option<&crate::navigation::walk::Mesh>,
    ) -> Result<()> {
        self.sense_chunks(
            &Scope {
                game,
                plan,
                terrain,
                field,
                mesh,
            },
            tick,
            128,
        )
    }
    fn sense_chunks(&mut self, s: &Scope<'_>, tick: u32, chunk: usize) -> Result<()> {
        if self.tick.checked_add(1) != Some(tick) || tick > MAX_TICKS {
            return Err("Out-of-order NPC tick".into());
        }
        self.tick = tick;
        self.stats = Stats::default();
        self.sync(s);
        self.prune(s, tick);
        self.prune_claims(s, tick);
        self.observe(s, chunk)?;
        self.refresh_agent_claims(s);
        self.evaluate_policies(s);
        Ok(())
    }
    pub(crate) fn commit(
        &mut self,
        plan: &Plan,
        game: &Arcade,
        terrain: &Terrain,
        mesh: Option<&crate::navigation::walk::Mesh>,
        changes: Changes,
    ) -> Result<()> {
        let s = Scope {
            game,
            plan,
            terrain,
            field: None,
            mesh,
        };
        let Changes {
            write,
            forget,
            share,
            sounds,
            decisions,
            claims,
            releases,
        } = changes;
        if write.len()
            + forget.len()
            + share.len()
            + sounds.len()
            + decisions.len()
            + claims.len()
            + releases.len()
            > MAX_ACTIONS
            || sounds.len() > 64
            || decisions.len() > MAX_AGENTS
        {
            return Err(
                "NPC effect budget is 2048 operations, 64 sounds and 512 decisions per tick".into(),
            );
        }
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

#[cfg(test)]
mod tests;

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
    pub(crate) fn sense_npc(&mut self, stage: &crate::Stage, tick: u32) -> Result<()> {
        if let Some(plan) = &stage.npc {
            let mut state = self.npc.take().ok_or("Missing NPC state")?;
            let field = self.extensions.atmosphere(stage).and_then(|b| b.field);
            let mesh = self.walk_mesh(stage);
            state.sense(plan, self, &stage.terrain, tick, field, mesh)?;
            self.npc = Some(state);
        }
        Ok(())
    }
    pub(crate) fn commit_npc(
        &mut self,
        stage: &crate::Stage,
        changes: Option<Changes>,
    ) -> Result<()> {
        if let Some(plan) = &stage.npc {
            let mut state = self.npc.take().ok_or("Missing NPC state")?;
            let mesh = self.walk_mesh(stage);
            state.commit(plan, self, &stage.terrain, mesh, changes.unwrap_or_default())?;
            self.npc = Some(state);
        } else if changes.is_some() {
            return Err("NPC intents require game.play.npc or entity Policy/Spot components".into());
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
