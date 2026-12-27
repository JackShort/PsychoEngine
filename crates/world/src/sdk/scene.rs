//! Immediate, read-only queries against the same barrier as component reads.
//! The VM requires static host callbacks. The guard moves the staged physics
//! snapshot and the navigation budget into this thread for the duration of
//! dispatch. No pointer, lifetime extension or per-callback world clone is used.
use super::*;
use crate::{
    Physics,
    navigation::walk::Agents,
    physics::{CharacterMove, FrameQueries, PhysicsQuery, ScanStats},
};
use psychoscript::{Args, HostCtx, HostFunction, Val};
use std::{
    cell::RefCell,
    sync::{Arc, Mutex},
};

const ITEMS: usize = usize::MAX / 2;
const PREVIEWS: usize = usize::MAX / 2;
const HITS: usize = usize::MAX / 2;
const INPUT: usize = usize::MAX / 2;
const TRANSFER: usize = usize::MAX / 2;

thread_local! {
    static CURRENT:RefCell<Option<Scene>>=const{RefCell::new(None)};
}

#[derive(Default, Debug, Copy, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Meter {
    calls: u64,
    items: u64,
    hits: u64,
    previews: u64,
    routes: u64,
    input_units: u64,
    output_bytes: u64,
    scans: u64,
    builds: u64,
    bounds_tests: u64,
    candidates: u64,
    full_scan: u64,
}
impl Meter {
    pub(super) fn merge(&mut self, s: Self) {
        self.calls += s.calls;
        self.items += s.items;
        self.hits += s.hits;
        self.previews += s.previews;
        self.routes += s.routes;
        self.input_units += s.input_units;
        self.output_bytes += s.output_bytes;
        self.scans += s.scans;
        self.builds += s.builds;
        self.bounds_tests += s.bounds_tests;
        self.candidates += s.candidates;
        self.full_scan += s.full_scan;
    }
}
#[derive(Default)]
pub(super) struct Reservation {
    /// Only a world-only live step can consume actor data directly. Nothing
    /// here is part of the world, recording, save or retry.
    pub direct: bool,
    pub actor_rows: Option<crate::rules::ActorRows>,
    pub queries: usize,
    pub cache: FrameQueries,
    pub poses: crate::physics::animated::PoseCache,
}
#[derive(Default)]
struct Invocation {
    preserve_f32: bool,
    allowed: bool,
    transforms: bool,
    bodies: bool,
    plugins: Option<Set<String>>,
    busy: bool,
    fault: Option<String>,
    before: ScanStats,
    meter: Meter,
}
/// The state from before the tick. All calls of a tick read it, on any thread.
pub(super) struct Frozen {
    pub(super) tick: u32,
    seed: u32,
    pub(super) physics: Physics,
    pub(super) poses: crate::Shared<Presentation>,
    previous: crate::Patched<Presentation>,
    pub(super) locals: Map<String, crate::Transform>,
    pub(super) members: crate::Shared<super::Member>,
    pub(super) npc: Option<crate::npc::Storage>,
    native_states: Map<crate::plugin::PluginId, Box<dyn crate::plugin::PluginState>>,
    native_extra: Map<String, Box<dyn crate::plugin::PluginState>>,
    weather: crate::climate::Weather,
    pub(super) navigation: Option<Agents>,
    pub(super) stage: Arc<Stage>,
    pub(super) places: Mutex<world_view::Places>,
}
/// What makes the order of the calls count. Route searches share a budget, and the first one of a
/// tick can rebuild a part of the navigation mesh.
#[derive(Default)]
pub(super) struct Turn {
    /// A call asked for a route ahead of its turn.
    pub early: bool,
    /// A call read what a route search can change.
    pub mesh: std::cell::Cell<bool>,
    /// A route was searched in its turn.
    searched: bool,
}
/// What the calls on one thread see and use.
pub(super) struct Scene {
    frozen: Arc<Frozen>,
    access: Invocation,
    pub(super) world: world_view::WorldScope,
    pub(super) reservation: Reservation,
    turn: Turn,
    hits: usize,
    previews: usize,
    traffic: usize,
}
impl std::ops::Deref for Scene {
    type Target = Frozen;
    fn deref(&self) -> &Frozen {
        &self.frozen
    }
}
impl Scene {
    fn new(frozen: Arc<Frozen>) -> Self {
        Self {
            frozen,
            access: Invocation::default(),
            world: world_view::WorldScope::default(),
            reservation: Reservation::default(),
            turn: Turn::default(),
            hits: 0,
            previews: 0,
            traffic: 0,
        }
    }
    pub(super) fn previous_poses(&self) -> &crate::Patched<Presentation> {
        &self.previous
    }
    /// How an actor gets on with its route.
    pub(super) fn route_report(&self, id: &str) -> Option<Value> {
        self.turn.mesh.set(true);
        self.navigation.as_ref()?.report(id)
    }
}

pub(super) struct Guard<'a>(Option<&'a mut Arcade>);
impl<'a> Guard<'a> {
    pub fn enter(
        game: &'a mut Arcade,
        store: &Storage,
        nav: &Navigation,
        tick: u32,
        seed: u32,
    ) -> Result<Self> {
        let stage = nav.stage.clone().ok_or("scene needs a gameplay stage")?;
        CURRENT.with(|cell| -> Result<()> {
            let mut slot = cell.borrow_mut();
            if slot.is_some() {
                return Err("nested SDK scene dispatch".into());
            }
            let (native_states, native_extra) = game.native_states.take_for_registry(&stage.native_plugins);
            *slot = Some(Scene::new(Arc::new(Frozen {
                tick,
                seed,
                weather: game.weather(&stage).clone(),
                native_states,
                native_extra,
                stage,
                physics: std::mem::take(&mut game.physics),
                poses: std::mem::take(&mut game.poses),
                previous: std::mem::take(&mut game.previous),
                locals: std::mem::take(&mut game.locals),
                members: store.members.clone(),
                npc: game.npc.take(),
                navigation: game.navigation.take(),
                places: Mutex::default(),
            })));
            Ok(())
        })?;
        Ok(Self(Some(game)))
    }
    fn restore(&mut self) -> Option<Reservation> {
        let game = self.0.take()?;
        let Scene { frozen, reservation, .. } = CURRENT.with(RefCell::take)?;
        // The seats of other threads are gone by now.
        let scene = Arc::into_inner(frozen)?;
        game.native_states
            .restore_from_registry(scene.native_states, scene.native_extra);
        game.poses = scene.poses;
        game.previous = scene.previous;
        game.locals = scene.locals;
        game.physics = scene.physics;
        game.npc = scene.npc;
        game.navigation = scene.navigation;
        Some(reservation)
    }
    pub fn finish(mut self) -> Result<Reservation> {
        self.restore().ok_or("lost SDK scene barrier".into())
    }
}
impl Drop for Guard<'_> {
    fn drop(&mut self) {
        self.restore();
    }
}

/// A place at the same frozen state for the calls of one thread, until it is dropped.
pub(super) struct Seat(Option<Scene>);
impl Seat {
    pub fn take(frozen: &Arc<Frozen>) -> Self {
        Self(CURRENT.with(|cell| cell.replace(Some(Scene::new(frozen.clone())))))
    }
}
impl Drop for Seat {
    fn drop(&mut self) {
        CURRENT.with(|cell| *cell.borrow_mut() = self.0.take());
    }
}
/// The state that the calls of this tick read.
pub(super) fn frozen() -> Result<Arc<Frozen>> {
    current(|s| Ok(s.frozen.clone()))
}
/// What the calls since the last question did that depends on their turn.
pub(super) fn turn() -> Result<Turn> {
    current(|s| Ok(std::mem::take(&mut s.turn)))
}
/// Whether a route was searched in this tick, in its turn.
pub(super) fn searched() -> bool {
    current(|s| Ok(s.turn.searched)).unwrap_or(true)
}
/// Count the scene queries of a call that another thread made.
pub(super) fn add_queries(n: usize) -> Result<()> {
    current(|s| {
        s.reservation.queries += n;
        Ok(())
    })
}

pub(super) fn with_current<T>(f: impl FnOnce(&mut Scene) -> Result<T>) -> Result<T> {
    current(f)
}

fn current<T>(f: impl FnOnce(&mut Scene) -> Result<T>) -> Result<T> {
    CURRENT.with(|cell| {
        let mut slot = cell
            .try_borrow_mut()
            .map_err(|_| "recursive scene request")?;
        f(slot
            .as_mut()
            .ok_or("scene() requires an active Gameplay SDK invocation")?)
    })
}

// Look up the numeric policy once per detached graph. It is fixed by the
// scheduler before calling any script and cleared with the invocation.
pub(crate) fn preserve_f32() -> bool {
    CURRENT.with(|cell| cell.borrow().as_ref().is_some_and(|s| s.access.preserve_f32))
}

pub(crate) fn direct_actors() -> bool {
    CURRENT.with(|cell| cell.borrow().as_ref().is_some_and(|s| s.reservation.direct))
}

pub(crate) fn actor_rows(rows: crate::rules::ActorRows) -> Result<()> {
    current(|s| {
        s.reservation.actor_rows = Some(rows);
        Ok(())
    })
}

/// Permissions are assigned by the Rust scheduler. Script arguments never
/// choose a module, caller, component read set or owner.
pub(super) fn begin(
    spec: Option<&Behavior>,
    mode: &str,
    preserve_f32: bool,
    world: world_view::WorldScope,
) -> Result<()> {
    current(|s| {
        s.access = Invocation {
            preserve_f32,
            allowed: mode == "step",
            transforms: spec.is_none_or(|m| m.read.contains("Transform")),
            bodies: spec.is_none_or(|m| m.read.contains("Body")),
            plugins: spec
                .filter(|_| !s.native_states.is_empty())
                .map(|m| m.plugins.clone()),
            before: s.reservation.cache.stats(),
            ..Default::default()
        };
        s.world = world;
        Ok(())
    })
}
/// What the calls of a tick have used of its scene limits.
pub(super) struct Used(pub [usize; 4]);
pub(super) fn used() -> Result<Used> {
    current(|s| Ok(Used([s.reservation.queries, s.hits, s.previews, s.traffic])))
}
/// Forget what was used since, for a call that is made again.
pub(super) fn rewind(to: &Used) -> Result<()> {
    current(|s| {
        s.reservation.actor_rows = None;
        [s.reservation.queries, s.hits, s.previews, s.traffic] = to.0;
        Ok(())
    })
}
pub(super) fn end(result: Result<Value>) -> (Result<Value>, Meter, world_view::ReadReport) {
    current(|s| {
        let mut call = std::mem::take(&mut s.access);
        let world = std::mem::take(&mut s.world);
        let now = s.reservation.cache.stats();
        let m = &mut call.meter;
        m.scans = now.scans - call.before.scans;
        m.builds = now.builds - call.before.builds;
        m.bounds_tests = now.bounds_tests - call.before.bounds_tests;
        m.candidates = now.candidates - call.before.candidates;
        m.full_scan = now.full_scan - call.before.full_scan;
        // A caught VM exception cannot be used to exceed a host budget.
        let outcome = match call.fault.or(world.fault) {
            Some(e) => Err(e),
            None => result,
        };
        Ok((
            outcome,
            call.meter,
            world_view::ReadReport {
                read_bytes: world.read_bytes,
                taken: world.slots.taken,
            },
        ))
    })
    .unwrap_or_else(|e| (Err(e), Meter::default(), world_view::ReadReport::default()))
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
enum Extra {
    Terrain { point: [f32; 2] },
    Atmosphere { point: [f32; 3], to: Option<[f32; 3]> },
    PreviewMove { actor: String, value: CharacterMove },
    Bone { actor: String, bone: String },
    HitRegions { actor: String },
}

impl Scene {
    fn charge(&mut self, n: usize) -> Result<()> {
        self.traffic = self.traffic.checked_add(n).ok_or("scene data overflow")?;
        if self.traffic > TRANSFER {
            return Err("scene() exceeds 256 KiB of query and response data in one tick".into());
        }
        Ok(())
    }
    fn count_hits(&mut self, n: usize) -> Result<()> {
        self.hits += n;
        self.access.meter.hits += n as u64;
        if self.hits > HITS {
            return Err("scene() exceeds 512 hits per tick".into());
        }
        Ok(())
    }
    fn query<'a>(
        &mut self,
        request: &Value,
        stage: &'a Stage,
    ) -> Result<Value> {
        let kind = request["type"]
            .as_str()
            .ok_or("scene item needs a query type")?;
        if kind == "nativePlugin" {
            fn default_args() -> Value {
                json!({})
            }
            #[derive(Deserialize)]
            #[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
            enum NativeQuery {
                NativePlugin {
                    plugin: String,
                    method: String,
                    #[serde(default = "default_args")]
                    args: Value,
                },
            }
            let NativeQuery::NativePlugin {
                plugin,
                method,
                args,
            } = crate::parse_json_value(request).map_err(|e| e.to_string())?;
            if self
                .access
                .plugins
                .as_ref()
                .is_some_and(|names| !names.contains(&plugin))
            {
                return Err(format!("undeclared plugin {plugin}"));
            }
            let sim_plugin = stage
                .native_plugins
                .get(&plugin)
                .ok_or_else(|| format!("unknown plugin {plugin}"))?;
            let state = self
                .native_states
                .get(sim_plugin.id())
                .ok_or_else(|| format!("inactive plugin {plugin}"))?;
            if stage.native_plugins.script_mode(sim_plugin.id(), &method)
                == Some(crate::plugin::ScriptMethodMode::Command)
            {
                return Err(format!(
                    "{plugin}.{method} is a command. Queue a command instead of querying it"
                ));
            }
            let ctx = crate::plugin::QueryCtx {
                tick: self.tick,
                seed: self.seed,
                stage,
                physics: &self.physics,
                poses: &self.poses,
                states: &self.native_states,
                registry: &stage.native_plugins,
            };
            return sim_plugin
                .script_query(state.as_ref(), &method, &args, &ctx)
                .map_err(|e| format!("{plugin}.{method}: {e}"));
        }
        if !self.access.transforms {
            return Err("scene() requires Transform read access".into());
        }
        if !self.access.bodies && !matches!(kind,"terrain"|"atmosphere"|"bone") {
            return Err("scene() requires Body read access".into());
        }
        let terrain = &stage.terrain;
        let pose_tick = self.tick.saturating_sub(1);
        match kind {
            "terrain" | "atmosphere" | "previewMove" | "bone" | "hitRegions" => match crate::parse_json_value::<Extra>(request)
                .map_err(|e| e.to_string())?
            {
                Extra::Atmosphere { point, to } => {
                    let to = to.unwrap_or(point);
                    if !point.iter().chain(&to).all(|x| x.abs() <= 100000.) {
                        return Err("scene atmosphere coordinates outside ±100 km".into());
                    }
                    Ok(stage.sample_atmosphere(point, to, self.tick, &self.weather))
                }
                Extra::Terrain { point: [x, z] } => {
                    crate::plugin::services::validate_water_point([x, 0., z])?;
                    let normal = terrain.normal(x, z);
                    let mut v = json!({"height":terrain.height(x,z),"normal":normal.to_array(),"road":terrain.road(x,z),
                              "ground":terrain.has_ground()});
                    terrain.describe(x, z, &mut v);
                    Ok(v)
                }
                Extra::PreviewMove { actor, value } => {
                    self.previews += 1;
                    self.access.meter.previews += 1;
                    if self.previews > PREVIEWS {
                        return Err("scene() allows at most 8 controller previews per tick".into());
                    }
                    let movement = self.physics.move_with_cache(
                        terrain,
                        &actor,
                        &value,
                        Some(&self.reservation.cache),
                    )?;
                    self.count_hits(movement.hits.len())?;
                    Ok(json!(movement))
                }
                Extra::Bone { actor, bone } => {
                    let sample = crate::physics::animated::query_bone(
                        stage,
                        &self.physics,
                        &self.poses,
                        pose_tick,
                        &self.reservation.poses,
                        &actor,
                        &bone,
                    )?;
                    Ok(json!(sample))
                }
                Extra::HitRegions { actor } => {
                    let regions = crate::physics::animated::query_hit_regions(
                        stage,
                        &self.physics,
                        &self.poses,
                        pose_tick,
                        &self.reservation.poses,
                        &actor,
                    )?;
                    self.count_hits(regions.len())?;
                    Ok(json!(regions))
                }
            },
            "water" => {
                let native = stage.native_plugins.iter().find_map(|p| {
                    let state = self.native_states.get(p.id())?;
                    p.water_field(state.as_ref())
                });
                crate::plugin::services::query_water_request(stage, self.tick, request, native)
            }
            "route" | "routeCheck" => {
                self.access.meter.routes += 1;
                let mesh = stage
                    .walk
                    .as_ref()
                    .map_err(Clone::clone)?
                    .as_ref()
                    .ok_or("route queries need play.navigation")?;
                // Ahead of its turn a call fails here, even if its script catches the error.
                let Some(frozen) = Arc::get_mut(&mut self.frozen) else {
                    self.turn.early = true;
                    return Err("route searches wait for their turn".into());
                };
                self.turn.searched = true;
                let Frozen { navigation, native_states, physics, tick, .. } = frozen;
                let native = stage.native_plugins.iter().find_map(|p| {
                    let state = native_states.get(p.id())?;
                    p.water_field(state.as_ref())
                });
                navigation
                    .as_mut()
                    .ok_or("navigation state unavailable")?
                    .query_with_water(mesh, terrain, physics, *tick, request, &crate::navigation::walk::Frame::of(stage), native)
            }
            "spots" => {
                self.turn.mesh.set(true);
                let mesh = stage
                    .walk
                    .as_ref()
                    .ok()
                    .and_then(|opt| opt.as_deref())
                    .map(|base| self.navigation.as_ref().map_or(base, |a| a.mesh(base)));
                let members = &self.members;
                let generation = |id: &str| members.get(id).map(|m| m.handle.generation);
                let ctx = crate::npc::SpotsContext {
                    world: &stage.world_id,
                    physics: &self.physics,
                    terrain,
                    poses: &self.poses,
                    actors: &stage.actors,
                    plan: stage.npc.as_ref(),
                    storage: self.npc.as_ref(),
                    mesh,
                    generation: &generation,
                };
                let report = crate::npc::spots::evaluate(&ctx, request)?;
                let rays = report["rays"].as_u64().unwrap_or(0) as usize;
                self.count_hits(rays)?;
                Ok(report)
            }
            _ => {
                let q: PhysicsQuery =
                    crate::parse_json_value(request).map_err(|e| format!("scene query: {e}"))?;
                let hits = crate::physics::animated::query_physics_at(
                    stage,
                    &self.physics,
                    &self.poses,
                    Some(&self.previous),
                    pose_tick,
                    &self.reservation.cache,
                    &self.reservation.poses,
                    &q,
                )?;
                self.count_hits(hits.len())?;
                Ok(json!(hits))
            }
        }
    }
    fn evaluate(&mut self, data: &Value, units: usize) -> Result<Value> {
        let many = data.as_array();
        let requests = many.map_or_else(|| std::slice::from_ref(data), Vec::as_slice);
        if requests.is_empty() {
            return Err("scene() expects a query or a nonempty query array".into());
        }
        if requests.len() > ITEMS - self.reservation.queries {
            return Err("at most 64 SDK queries per tick".into());
        }
        self.reservation.queries += requests.len();
        self.access.meter.calls += 1;
        self.access.meter.items += requests.len() as u64;
        self.access.meter.input_units += units as u64;
        self.charge(units)?;
        self.reservation.cache.expect(requests.len());
        let mut replies = Vec::with_capacity(requests.len());
        let stage = self.stage.clone();
        for (i, item) in requests.iter().enumerate() {
            let reply = self
                .query(item, &stage)
                .map_err(|e| format!("scene[{i}]: {e}"))?;
            let size = crate::json_byte_len(&reply);
            self.charge(size)?;
            self.access.meter.output_bytes += size as u64;
            replies.push(reply);
        }
        if many.is_some() {
            Ok(Value::Array(replies))
        } else {
            Ok(replies.pop().unwrap())
        }
    }
}
fn invoke<'a>(cx: &mut HostCtx<'a>, args: Args<'a>) -> Result<Val<'a>> {
    current(|s| {
        if let Some(e) = &s.access.fault {
            return Err(e.clone());
        }
        if !s.access.allowed {
            return Err("scene() is only available in gameplay callbacks".into());
        }
        if s.access.busy {
            return Err("recursive scene request".into());
        }
        s.access.busy = true;
        Ok(())
    })?;
    if args.len() != 1 {
        return Err("scene() accepts one query or query array".into());
    }
    // Reading a script object can execute getters. Keep the thread-local
    // borrow closed during both VM conversions and reject recursive requests.
    let mut left = INPUT;
    let data = crate::rules::detached(
        cx,
        args.get(0),
        &mut left,
        0,
        "exceeds the 64 KiB allowance",
    )
    .map_err(|e| format!("invalid scene input: {e}"))?;
    let result = current(|s| s.evaluate(&data, INPUT - left))?;
    crate::rules::component(cx, &result, 0)
}
pub(crate) fn host() -> HostFunction {
    HostFunction::direct(|cx, args| {
        let answer = invoke(cx, args);
        let _ = current(|s| {
            s.access.busy = false;
            if let Err(e) = &answer {
                s.access.fault.get_or_insert_with(|| e.clone());
            }
            Ok(())
        });
        answer.map_err(|e| cx.error(&e))
    })
}
