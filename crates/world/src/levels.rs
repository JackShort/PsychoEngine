//! Authored scene partitions and atomic swaps at a declared simulation tick.
//! The source catalog is immutable. Only the active level participates in
//! local physics and queries. Explicit world activity may span unloaded scenes.
//! Network, GPU and worker readiness never enter a recording.
use crate::{
    Arcade, Environment, Event, Navigation, Project, Result, Stage, State, Step, Terrain,
    sdk::Handle, valid_id,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap as Map, BTreeSet as Set},
    sync::Arc,
};

pub mod cells;
pub mod window;
pub mod stream;
mod layout;
pub(crate) mod loader;
#[cfg(test)]
mod tests;
mod transfer;

pub use layout::Layout;
pub const MAX_SCENES: usize = 4096;
pub const MAX_REFERENCES: usize = 4096;
pub const MAX_TRANSFERS: usize = 4096;
pub const MAX_LEAD: u32 = 600;
fn lead() -> u32 {
    2
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Config {
    pub version: u32,
    pub initial: String,
    pub scenes: Map<String, Definition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cells: Option<cells::Grid>,
    /// Root templates available on every level. A template only retains its
    /// runtime changes when the transition explicitly names that actor.
    #[serde(default)]
    pub shared: Vec<String>,
    /// Stable IDs to observe even when their level is unloaded.
    #[serde(default)]
    pub references: Vec<String>,
    #[serde(default = "lead")]
    pub lead_ticks: u32,
    /// Optional input axis. Cancels even when the browser is waiting for data.
    #[serde(default)]
    pub cancel_input: Option<String>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Definition {
    pub roots: Vec<String>,
    pub tags: Vec<String>,
    pub camera: Option<String>,
    pub state: Map<String, Value>,
    pub terrain: Option<Terrain>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub navigation:Option<crate::navigation::walk::Config>,
    pub environment: Option<Environment>,
}

/// Immutable metadata attached to a level's navigation and gameplay stage.
#[derive(Clone, Debug)]
pub struct Context {
    pub cells: Option<cells::Plan>,
    /// Authoritative entity count. Render-only projections append beyond this prefix.
    pub members:usize,
    pub id: String,
    pub world: String,
    pub names: Set<String>,
    pub shared: Set<String>,
    pub references: Map<String, Option<String>>,
    /// Fixed-tick animation queries distinguish known dormant identities.
    pub inactive_animation: Set<u32>,
    pub lead_ticks: u32,
    pub cancel_input: Option<String>,
    /// The live region of a streamed world.
    pub stream: Option<Arc<stream::Region>>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Carry {
    pub entities: Set<String>,
    pub state: Set<String>,
    pub camera: bool,
    pub weather: bool,
    pub world_timers: bool,
    pub world_streams: bool,
    /// Private guest buffers and channel state for selected simulation plugins.
    #[serde(skip_serializing_if = "Set::is_empty")]
    pub extensions: Set<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub rebase: bool,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Placement {
    pub translation: Option<[f32; 3]>,
    pub rotation: Option<[f32; 4]>,
    pub stop: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Request {
    pub to: String,
    #[serde(default)]
    pub carry: Carry,
    #[serde(default)]
    pub place: Map<String, Placement>,
    #[serde(default)]
    pub lead_ticks: Option<u32>,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Directive {
    Load(Request),
    Cancel { cancel: bool },
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Pending {
    pub at: u32,
    pub requested: u32,
    pub request: Request,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Receipt {
    pub tick: u32,
    pub from: String,
    pub to: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Active {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cells: Option<cells::Storage>,
    pub id: String,
    pub serial: u32,
    pub entered: u32,
    pub pending: Option<Pending>,
    pub last: Option<Receipt>,
    /// Generation counters for games without a component SDK. SDK games use
    /// Storage.generations, including the tombstones of unloaded actors.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub generations: Map<String, u32>,
    /// Live cells, parked actors and the frame origin of a streamed world.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream: Option<stream::Live>,
}
fn label(s: &str) -> bool {
    valid_id(s) && !matches!(s, "constructor" | "prototype" | "__proto__")
}
impl Active {
    pub(crate) fn start(stage: &Stage) -> Option<Self> {
        let c = stage.level.as_ref()?;
        let generations = if stage.plan.is_none() {
            stage.actors.keys().map(|k| (k.clone(), 1)).collect()
        } else {
            Map::new()
        };
        Some(Self {
            id: c.id.clone(),
            cells: c.cells.as_ref().map(cells::Storage::new),
            serial: 1,
            entered: 0,
            pending: None,
            last: None,
            generations,
            stream: None,
        })
    }
    pub fn summary(&self) -> Value {
        let mut summary = json!({"id":self.id,"serial":self.serial,"entered":self.entered,"last":self.last,
            "pending":self.pending.as_ref().map(|p|json!({"to":p.request.to,"at":p.at,"requested":p.requested}))});
        if let Some(cells) = &self.cells { summary["cell"] = cells.summary() }
        summary
    }
    pub(crate) fn receipt(
        &mut self,
        step: &mut Step,
        tick: u32,
        to: &str,
        status: &str,
        reason: Option<String>,
    ) {
        let last = Receipt {
            tick,
            from: self.id.clone(),
            to: to.into(),
            status: status.into(),
            reason,
        };
        step.events.push(Event::new(
            tick,
            &format!("level.{status}"),
            &json!(&last).to_string(),
        ));
        self.last = Some(last);
    }
}

impl Arcade {
    pub fn level_handle(&self, stage: &Stage, id: &str) -> Option<Handle> {
        let level = self.level.as_ref()?;
        self.poses.get(id)?;
        if let Some(sdk) = &self.sdk {
            return Some(sdk.members.get(id)?.handle.clone());
        }
        Some(Handle {
            world: stage.level.as_ref()?.world.clone(),
            id: id.into(),
            generation: *level.generations.get(id)?,
        })
    }
    pub fn level_view(&self, stage: &Stage) -> Option<Value> {
        let active = self.level.as_ref()?;
        let context = stage.level.as_ref()?;
        let mut view = active.summary();
        let refs = context
            .references
            .iter()
            .map(|(id, owner)| {
                let handle = self.level_handle(stage, id);
                let streamed = active.stream.is_some() && owner.is_some();
                let status = if streamed {
                    if self.poses.contains_key(id) { "loaded" } else { "unloaded" }
                } else if owner.as_ref().is_some_and(|v| *v != active.id) {
                    "unloaded"
                } else if handle.is_none() && self.poses.contains_key(id) {
                    "inactive"
                } else {
                    "loaded"
                };
                (
                    id.clone(),
                    json!({"id":id,"level":owner,"status":status,"handle":handle}),
                )
            })
            .collect();
        view["refs"] = Value::Object(refs);
        if context.cells.as_ref().is_some_and(|x|x.grid.collision.is_some()) {
            for id in context.references.keys(){
                if let Some(owner)=self.physics.cell_owner(id){
                    view["refs"][id]["collision"]=json!({"owner":owner,"borrowed":owner!=active.id});
                }
            }
        }
        if let (Some(live), Some(region)) = (&active.stream, &context.stream) {
            let foci = stream::live_foci(self, region).unwrap_or_default();
            view["stream"] = live.view(&region.world, &foci);
        }
        if let (Some(state), Some(plan)) = (&active.cells, &context.cells) {
            view["cell"]["size"] = json!(plan.grid.size);
            view["cell"]["neighbors"] = json!(plan.neighbors);
            view["distant"] = state.view(plan);
        }
        Some(view)
    }
}

impl Request {
    fn check(&self, c: &Context, tick: u32, limit: u32) -> Result<u32> {
        if !c.names.contains(&self.to) && !c.stream.as_ref().is_some_and(|r| r.resolve(&self.to).is_some()) {
            return Err(format!("unknown level {}", self.to));
        }
        if self.carry.rebase && c.cells.is_none(){return Err("carry.rebase needs a level cell grid".into())}
        let lead = self.lead_ticks.unwrap_or(c.lead_ticks);
        if !(1..=MAX_LEAD).contains(&lead) || tick.saturating_add(lead) > limit {
            return Err("transition needs 1–600 ticks of lead time before the game limit".into());
        }
        if self.carry.entities.len() > MAX_TRANSFERS
            || self.carry.state.len() > MAX_TRANSFERS
            || self.carry.state.iter().any(|k| !label(k))
        {
            return Err(format!(
                "carry needs up to {MAX_TRANSFERS} actors and {MAX_TRANSFERS} named state fields"
            ));
        }
        for id in &self.carry.entities {
            if !c.shared.contains(id) {
                return Err(format!("carry requires a shared root actor: {id}"));
            }
        }
        for (id, place) in &self.place {
            if !self.carry.entities.contains(id) {
                return Err(format!("place requires a carried actor: {id}"));
            }
            if place
                .translation
                .is_some_and(|t| !t.into_iter().all(|v| v.is_finite() && v.abs() <= 100_000.))
                || place.rotation.is_some_and(|q| {
                    !(0.999..=1.001).contains(&glam::Quat::from_array(q).length_squared())
                })
            {
                return Err(format!("invalid arrival transform for {id}"));
            }
        }
        Ok(tick + lead)
    }
}
impl Arcade {
    pub(crate) fn request_level(
        &mut self,
        stage: &Stage,
        step: &mut Step,
        tick: u32,
        limit: u32,
        directive: Directive,
    ) -> Result<()> {
        let context = stage
            .level
            .as_ref()
            .ok_or("level transition requires game.play.levels")?;
        let level = self.level.as_mut().ok_or("missing active level")?;
        match directive {
            Directive::Cancel { cancel: true } => {
                if let Some(old) = level.pending.take() {
                    level.receipt(step, tick, &old.request.to, "cancelled", None)
                }
            }
            Directive::Cancel { cancel: false } => {
                return Err("use {cancel:true} to withdraw a pending transition".into());
            }
            Directive::Load(request) => {
                if !label(&request.to) {
                    return Err("level.to needs a valid level ID".into());
                }
                if level.pending.is_some() {
                    return Err("a transition is already pending".into());
                }
                match Arcade::check_carry_plugins(&self.native_states, &request.carry).and_then(|()|request.check(context, tick, limit)) {
                    Ok(at) => {
                        step.events.push(Event::new(
                            tick,
                            "level.requested",
                            &json!({
                                "from":level.id,"to":request.to,"at":at
                            })
                            .to_string(),
                        ));
                        level.pending = Some(Pending {
                            request,
                            requested: tick,
                            at,
                        });
                    }
                    Err(message) => level.receipt(step, tick, &request.to, "failed", Some(message)),
                }
            }
        }
        Ok(())
    }
}

pub fn config(p: &Project) -> Option<&Config> {
    p.game.play.as_ref()?.levels.as_ref()
}
/// Authoritative projected scene, without presentation-only neighbors.
pub fn project(p: &Project, id: &str) -> Result<Project> {
    if stream::enabled(p) {
        return stream::region::open(p, id).map(|v| v.0);
    }
    let config = config(p).ok_or("project has no levels")?;
    Layout::new(p, config)?.project(p, config, id)
}
/// Render-only projection, including opt-in static scenery in the surrounding cells.
pub fn presentation(p:&Project,id:&str)->Result<Project>{
    if stream::enabled(p) {
        return stream::region::shell(&Arc::new(stream::World::new(Arc::new(p.clone()))?), id);
    }
    let c=config(p).ok_or("project has no levels")?;
    Layout::new(p,c)?.presentation(p,c,id)
}
pub(crate) fn scoped_with_plugins(
    p: &Project,
    id: &str,
    plugins: Arc<crate::plugin::PluginRegistry>,
) -> Result<(Project, Navigation)> {
    let config = config(p).ok_or("project has no levels")?;
    scoped_in(p, config, &Layout::new(p, config)?, id, plugins)
}
fn scoped_in(
    p: &Project,
    config: &Config,
    layout: &Layout,
    id: &str,
    plugins: Arc<crate::plugin::PluginRegistry>,
) -> Result<(Project, Navigation)> {
    let active = layout.project(p, config, id)?;
    let mut nav = Navigation::cook_with_plugins(&active, plugins);
    let stage = nav
        .stage
        .as_mut()
        .ok_or("level requires a gameplay stage")?;
    Arc::make_mut(stage).level = Some(layout.context(p, config, id)?);
    Ok((active, nav))
}
/// A project's first level as it is before anything has happened in it. A run
/// can start in it again and again.
pub(crate) struct Opening {
    pub project: Arc<Project>,
    /// The part of the project that is loaded, if it has levels.
    active: Option<Project>,
    pub nav: Navigation,
    live: Option<stream::Live>,
}
impl Opening {
    pub fn new(
        p: &Arc<Project>,
        source: Option<Arc<stream::World>>,
        plugins: Arc<crate::plugin::PluginRegistry>,
    ) -> Result<Self> {
        let project = p.clone();
        let Some(c) = config(p) else {
            return Ok(Self { nav: Navigation::cook_with_plugins(p, plugins), project, active: None, live: None });
        };
        if !stream::enabled(p) {
            let (active, nav) = scoped_with_plugins(p, &c.initial, plugins)?;
            return Ok(Self { project, active: Some(active), nav, live: None });
        }
        // Only the catalog and its derived data can survive a change of cells. Open
        // the original ones even if the current stage has the same level name.
        let world = match source {
            Some(w) if Arc::ptr_eq(&w.project, p) => w,
            _ => Arc::new(stream::World::new(p.clone())?),
        };
        let (active, mut nav, live) = stream::region::open_in(&world, &c.initial)?;
        if let Some(stage) = nav.stage.as_mut() {
            Arc::make_mut(stage).native_plugins = plugins;
        }
        Ok(Self { project, active: Some(active), nav, live: Some(live) })
    }
    pub fn streamed(&self) -> bool {
        self.live.is_some()
    }
    pub fn state(&self, seed: u32, seat: u8) -> Result<State> {
        let mut state = State::start(self.active.as_ref().unwrap_or(&self.project), &self.nav, seed, seat)?;
        if let Some(live) = &self.live {
            let level = state.play.as_mut().and_then(|g| g.level.as_mut()).ok_or("missing streamed level")?;
            level.stream = Some(live.clone());
        }
        Ok(state)
    }
}
/// Construct the active level with a blank runtime. All activation and transfer
/// checks finish before the owner replaces either gameplay or navigation.
pub(crate) fn load(p: &Project, id: &str) -> Result<(Arcade, Navigation)> {
    load_with(p, id, None)
}

pub(crate) fn load_with(
    p: &Project, id: &str, source: Option<&Arc<stream::World>>,
) -> Result<(Arcade, Navigation)> {
    load_with_plugins(
        p,
        id,
        source,
        Arc::new(crate::plugin::global_sim_registry()),
        p.game.seed,
    )
}

pub(crate) fn load_with_plugins(
    p: &Project,
    id: &str,
    source: Option<&Arc<stream::World>>,
    plugins: Arc<crate::plugin::PluginRegistry>,
    seed: u32,
) -> Result<(Arcade, Navigation)> {
    if stream::enabled(p) {
        let (active, mut nav, live) = match source {
            Some(w) if std::ptr::eq(w.project.as_ref(), p) => stream::region::open_in(w, id)?,
            _ => stream::region::open(p, id)?,
        };
        if let Some(stage) = nav.stage.as_mut() {
            Arc::make_mut(stage).native_plugins = plugins;
        }
        return stream::region::arcade_with_seed(&active, nav, live, seed);
    }
    opened(scoped_with_plugins(p, id, plugins)?, seed)
}
fn opened((active, nav): (Project, Navigation), seed: u32) -> Result<(Arcade, Navigation)> {
    let stage = nav.stage.as_deref().ok_or("missing level stage")?;
    let game = Arcade::start_with_seed(
        &active,
        stage,
        active.game.play.as_ref().ok_or("missing play contract")?,
        seed,
    )?;
    Ok((game, nav))
}
/// Preflight dormant scenes before publication without retaining their state.
pub fn preflight(p: &Project) -> Result<()> {
    if stream::enabled(p) {
        let c = config(p).unwrap();
        // Named cells are checked by validation. Open the first region.
        return load(p, &c.initial).map(|_| ()).map_err(|e| format!("game.play.levels.cells.stream: {e}"));
    }
    if let Some(c) = config(p) {
        // Who owns what is the same for every level.
        let layout = Layout::new(p, c)?;
        let plugins = Arc::new(crate::plugin::global_sim_registry());
        for name in c.scenes.keys().filter(|k| **k != c.initial) {
            let scoped = scoped_in(p, c, &layout, name, plugins.clone());
            scoped.and_then(|s| opened(s, p.game.seed)).map_err(|e| format!("game.play.levels.scenes.{name}: {e}"))?;
        }
    }
    Ok(())
}

/// Ownership changes can affect collision, AI and camera state even when all
/// body definitions are unchanged. Bind the layout to replays and hot reloads.
pub(crate) fn layout_signature(p: &Project) -> Option<String> {
    let plan = config(p)?;
    let ids = p
        .scene
        .entities
        .iter()
        .map(|e| {
            (
                &e.id,
                &e.parent,
                &e.tags,
                &e.components.camera,
                e.components.camera.as_ref().map(|_| p.position(e)),
            )
        })
        .collect::<Vec<_>>();
    let layout = crate::fingerprint(&(&p.game.id, &p.game.environment, ids));
    let Some(stream) = plan.cells.as_ref().and_then(|grid| grid.stream.as_ref()) else {
        return Some(layout);
    };
    let prefabs: Set<_> = stream.stamps.iter().map(|s| s.prefab.as_str()).collect();
    if prefabs.is_empty() {
        return Some(layout);
    }
    // Stamps store names in the level plan. Their actual bodies and parent
    // transforms live in the prefab catalog and can change independently.
    // Expand each referenced tree once, including nested overrides, without
    // materializing a copy per cell or hashing unrelated workshop assets.
    let graph = p.uses_scene_graph();
    let mut sources = Vec::with_capacity(prefabs.len());
    for name in prefabs {
        let nodes = p.scene.expand_prefab(name).unwrap_or_default();
        let mut parts = Vec::with_capacity(nodes.len());
        for node in nodes {
            let mut components = node.components;
            let motion = crate::visual::signature(p, components.visual.as_ref());
            components.visual = None;
            components.decal = None;
            components.gas = None;
            if !graph {
                components.light = None;
            }
            parts.push((node.path, node.parent, node.name, node.tags, components, motion));
        }
        sources.push((name, crate::fingerprint(&parts)));
    }
    Some(crate::fingerprint(&(layout, "stream-stamps.v1", sources)))
}
