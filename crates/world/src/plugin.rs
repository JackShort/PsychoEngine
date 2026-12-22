//! Native compiled plugin contracts for PsychoEngine (Unreal-style Tier 1 plugin crates).
//! Core crates depend only on these traits; plugin crates implement them and register
//! at target startup (`pe`, `player`, `desktop`). Zero secondary VM or ABI marshalling.
mod states;
mod ts;
#[cfg(test)]
mod tests;

pub use states::PluginStates;
pub use ts::typescript_declarations;

use crate::Result;
use serde_json::Value;
use std::any::Any;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::{Arc, OnceLock, RwLock};

pub type PluginId = &'static str;

/// Deterministic, typed per-plugin runtime state living inside `Arcade` / `world::State`.
/// Cloned on branch/fork, snapshotted for checkpoints/saves, and hashed for replay verification.
pub trait PluginState: Any + Send + Sync {
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
    fn clone_box(&self) -> Box<dyn PluginState>;
    /// Canonical deterministic bytes for checkpoints, save/restore, and BLAKE3 state digests.
    fn snapshot(&self) -> Vec<u8>;
    fn restore(&mut self, bytes: &[u8]) -> Result<()>;
    fn digest(&self) -> String {
        crate::digest(&self.snapshot())
    }
}

impl Clone for Box<dyn PluginState> {
    fn clone(&self) -> Self {
        self.clone_box()
    }
}

/// Cross-domain engine service interfaces (Unreal `IModularFeatures` equivalent).
/// Lets core (e.g. Physics buoyancy) and sibling plugins query each other with zero crate cycles.
pub mod services {
    use glam::{Mat4, Vec3};

    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub struct WaterSurfaceSample {
        pub height: f32,
        pub normal: Vec3,
        pub velocity: Vec3,
        pub foam: f32,
        pub wake: f32,
        pub edge: f32,
        pub density: f32,
        pub drag: f32,
    }

    pub trait WaterField: Send + Sync {
        fn sample(&self, point: Vec3, seconds: f32) -> Option<WaterSurfaceSample>;
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub struct AtmosphereSample {
        pub wind: Vec3,
        pub rain: f32,
        pub snow: f32,
        pub clouds: f32,
        pub fog: f32,
        pub wetness: f32,
        pub snow_cover: f32,
        pub sun: Vec3,
        pub sun_strength: f32,
        pub cloud_density: f32,
        pub mist_density: f32,
    }

    pub trait AtmosphereField: Send + Sync {
        fn sample(&self, point: Vec3, seconds: f32) -> AtmosphereSample;
    }

    pub trait PoseProvider: Send + Sync {
        fn joint_world_matrix(&self, entity: &str, joint: u32) -> Option<Mat4>;
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub struct PluginLight {
        pub id: u32,
        pub priority: u32,
        pub position: Vec3,
        pub previous_position: Vec3,
        pub radius: f32,
        pub color: Vec3,
        pub lumens: f32,
        pub previous_lumens: f32,
        pub scattering: f32,
    }

    pub trait LightFeed: Send + Sync {
        fn collect_lights(&self, out: &mut Vec<PluginLight>);
    }

    pub trait NavProvider: Send + Sync {
        fn is_walkable(&self, point: Vec3) -> bool;
    }
}

/// Simulation hook phase within a fixed 60 Hz tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NativePhase {
    PrePhysics,
    Animation,
    PostPhysics,
}

impl fmt::Display for NativePhase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PrePhysics => f.write_str("pre_physics"),
            Self::Animation => f.write_str("animation"),
            Self::PostPhysics => f.write_str("post_physics"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScriptMethodMode {
    Query,
    Command,
}

#[derive(Clone, Debug, Default)]
pub struct ScriptMethodDesc {
    pub name: &'static str,
    pub mode: Option<ScriptMethodMode>,
    pub summary: &'static str,
    pub params_schema: Value,
    pub result_schema: Value,
}

impl ScriptMethodDesc {
    pub fn query(
        name: &'static str,
        summary: &'static str,
        params_schema: Value,
        result_schema: Value,
    ) -> Self {
        Self {
            name,
            mode: Some(ScriptMethodMode::Query),
            summary,
            params_schema,
            result_schema,
        }
    }

    pub fn command(
        name: &'static str,
        summary: &'static str,
        params_schema: Value,
        result_schema: Value,
    ) -> Self {
        Self {
            name,
            mode: Some(ScriptMethodMode::Command),
            summary,
            params_schema,
            result_schema,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ComponentSchemaDesc {
    pub name: &'static str,
    pub summary: &'static str,
    pub schema: Value,
}

#[derive(Clone, Debug, Default)]
pub struct PluginScriptSchema {
    pub components: Vec<ComponentSchemaDesc>,
    pub methods: Vec<ScriptMethodDesc>,
}

/// Initialization context passed once per stage/level load when building typed `PluginState`.
pub struct InitCtx<'a> {
    pub project: &'a crate::Project,
    pub config: &'a Value,
    pub seed: u32,
}

/// Read-only query context for Psychoscript queries and inspections.
pub struct QueryCtx<'a> {
    pub tick: u32,
    pub seed: u32,
    pub stage: &'a crate::Stage,
    pub physics: &'a crate::Physics,
    pub poses: &'a BTreeMap<String, crate::arcade::Presentation>,
    pub states: &'a BTreeMap<PluginId, Box<dyn PluginState>>,
    pub registry: &'a PluginRegistry,
}

/// Mutable tick context for `pre_physics`, `animation`, `post_physics`, and script commands.
pub struct TickCtx<'a> {
    pub tick: u32,
    pub dt: f32,
    pub seed: u32,
    pub stage: &'a crate::Stage,
    pub physics: &'a mut crate::Physics,
    pub poses: &'a mut BTreeMap<String, crate::arcade::Presentation>,
    pub other_states: &'a BTreeMap<PluginId, Box<dyn PluginState>>,
    pub registry: &'a PluginRegistry,
}

/// Shared service lookup abstraction over sibling plugin states and the active `PluginRegistry`.
pub trait ServiceLookup {
    fn raw_state(&self, id: &str) -> Option<&dyn PluginState>;
    fn water(&self) -> Option<&dyn services::WaterField>;
    fn atmosphere(&self) -> Option<&dyn services::AtmosphereField>;
    fn pose(&self) -> Option<&dyn services::PoseProvider>;
    fn nav(&self) -> Option<&dyn services::NavProvider>;
    fn collect_lights(&self, out: &mut Vec<services::PluginLight>);

    fn state<T: PluginState + 'static>(&self, id: &str) -> Option<&T>
    where
        Self: Sized,
    {
        self.raw_state(id)?.as_any().downcast_ref::<T>()
    }
}

fn lookup_state<'a, T: PluginState + 'static>(
    states: &'a BTreeMap<PluginId, Box<dyn PluginState>>,
    id: &str,
) -> Option<&'a T> {
    states.get(id)?.as_any().downcast_ref::<T>()
}

fn lookup_water<'a>(
    registry: &'a PluginRegistry,
    states: &'a BTreeMap<PluginId, Box<dyn PluginState>>,
) -> Option<&'a dyn services::WaterField> {
    for plugin in registry.iter() {
        if let Some(state) = states.get(plugin.id())
            && let Some(field) = plugin.water_field(state.as_ref())
        {
            return Some(field);
        }
    }
    None
}

fn lookup_atmosphere<'a>(
    registry: &'a PluginRegistry,
    states: &'a BTreeMap<PluginId, Box<dyn PluginState>>,
) -> Option<&'a dyn services::AtmosphereField> {
    for plugin in registry.iter() {
        if let Some(state) = states.get(plugin.id())
            && let Some(field) = plugin.atmosphere_field(state.as_ref())
        {
            return Some(field);
        }
    }
    None
}

fn lookup_pose<'a>(
    registry: &'a PluginRegistry,
    states: &'a BTreeMap<PluginId, Box<dyn PluginState>>,
) -> Option<&'a dyn services::PoseProvider> {
    for plugin in registry.iter() {
        if let Some(state) = states.get(plugin.id())
            && let Some(provider) = plugin.pose_provider(state.as_ref())
        {
            return Some(provider);
        }
    }
    None
}

fn lookup_nav<'a>(
    registry: &'a PluginRegistry,
    states: &'a BTreeMap<PluginId, Box<dyn PluginState>>,
) -> Option<&'a dyn services::NavProvider> {
    for plugin in registry.iter() {
        if let Some(state) = states.get(plugin.id())
            && let Some(provider) = plugin.nav_provider(state.as_ref())
        {
            return Some(provider);
        }
    }
    None
}

fn lookup_lights(
    registry: &PluginRegistry,
    states: &BTreeMap<PluginId, Box<dyn PluginState>>,
    out: &mut Vec<services::PluginLight>,
) {
    for plugin in registry.iter() {
        if let Some(state) = states.get(plugin.id())
            && let Some(feed) = plugin.light_feed(state.as_ref())
        {
            feed.collect_lights(out);
        }
    }
}

impl<'a> QueryCtx<'a> {
    pub fn state<T: PluginState + 'static>(&self, id: &str) -> Option<&'a T> {
        lookup_state(self.states, id)
    }

    pub fn water(&self) -> Option<&'a dyn services::WaterField> {
        lookup_water(self.registry, self.states)
    }

    pub fn atmosphere(&self) -> Option<&'a dyn services::AtmosphereField> {
        lookup_atmosphere(self.registry, self.states)
    }

    pub fn pose(&self) -> Option<&'a dyn services::PoseProvider> {
        lookup_pose(self.registry, self.states)
    }

    pub fn nav(&self) -> Option<&'a dyn services::NavProvider> {
        lookup_nav(self.registry, self.states)
    }

    pub fn collect_lights(&self, out: &mut Vec<services::PluginLight>) {
        lookup_lights(self.registry, self.states, out);
    }
}

impl ServiceLookup for QueryCtx<'_> {
    fn raw_state(&self, id: &str) -> Option<&dyn PluginState> {
        self.states.get(id).map(Box::as_ref)
    }
    fn water(&self) -> Option<&dyn services::WaterField> {
        QueryCtx::water(self)
    }
    fn atmosphere(&self) -> Option<&dyn services::AtmosphereField> {
        QueryCtx::atmosphere(self)
    }
    fn pose(&self) -> Option<&dyn services::PoseProvider> {
        QueryCtx::pose(self)
    }
    fn nav(&self) -> Option<&dyn services::NavProvider> {
        QueryCtx::nav(self)
    }
    fn collect_lights(&self, out: &mut Vec<services::PluginLight>) {
        QueryCtx::collect_lights(self, out);
    }
}

impl<'a> TickCtx<'a> {
    pub fn state<T: PluginState + 'static>(&self, id: &str) -> Option<&'a T> {
        lookup_state(self.other_states, id)
    }

    pub fn water(&self) -> Option<&'a dyn services::WaterField> {
        lookup_water(self.registry, self.other_states)
    }

    pub fn atmosphere(&self) -> Option<&'a dyn services::AtmosphereField> {
        lookup_atmosphere(self.registry, self.other_states)
    }

    pub fn pose(&self) -> Option<&'a dyn services::PoseProvider> {
        lookup_pose(self.registry, self.other_states)
    }

    pub fn nav(&self) -> Option<&'a dyn services::NavProvider> {
        lookup_nav(self.registry, self.other_states)
    }

    pub fn collect_lights(&self, out: &mut Vec<services::PluginLight>) {
        lookup_lights(self.registry, self.other_states, out);
    }
}

impl ServiceLookup for TickCtx<'_> {
    fn raw_state(&self, id: &str) -> Option<&dyn PluginState> {
        self.other_states.get(id).map(Box::as_ref)
    }
    fn water(&self) -> Option<&dyn services::WaterField> {
        TickCtx::water(self)
    }
    fn atmosphere(&self) -> Option<&dyn services::AtmosphereField> {
        TickCtx::atmosphere(self)
    }
    fn pose(&self) -> Option<&dyn services::PoseProvider> {
        TickCtx::pose(self)
    }
    fn nav(&self) -> Option<&dyn services::NavProvider> {
        TickCtx::nav(self)
    }
    fn collect_lights(&self, out: &mut Vec<services::PluginLight>) {
        TickCtx::collect_lights(self, out);
    }
}

/// Trait implemented by every Tier 1 compiled simulation plugin crate (`plugins/*`).
pub trait SimPlugin: Send + Sync + 'static {
    fn id(&self) -> PluginId;
    fn dependencies(&self) -> &'static [PluginId] {
        &[]
    }
    fn init(&self, ctx: &InitCtx<'_>) -> Result<Box<dyn PluginState>>;

    fn pre_physics(&self, _state: &mut dyn PluginState, _ctx: &mut TickCtx<'_>) -> Result<()> {
        Ok(())
    }
    fn animation(&self, _state: &mut dyn PluginState, _ctx: &mut TickCtx<'_>) -> Result<()> {
        Ok(())
    }
    fn post_physics(&self, _state: &mut dyn PluginState, _ctx: &mut TickCtx<'_>) -> Result<()> {
        Ok(())
    }

    fn water_field<'a>(&self, _state: &'a dyn PluginState) -> Option<&'a dyn services::WaterField> {
        None
    }
    fn atmosphere_field<'a>(
        &self,
        _state: &'a dyn PluginState,
    ) -> Option<&'a dyn services::AtmosphereField> {
        None
    }
    fn pose_provider<'a>(
        &self,
        _state: &'a dyn PluginState,
    ) -> Option<&'a dyn services::PoseProvider> {
        None
    }
    fn light_feed<'a>(&self, _state: &'a dyn PluginState) -> Option<&'a dyn services::LightFeed> {
        None
    }
    fn nav_provider<'a>(
        &self,
        _state: &'a dyn PluginState,
    ) -> Option<&'a dyn services::NavProvider> {
        None
    }

    fn carry(
        &self,
        _prev: &dyn PluginState,
        _next: &mut dyn PluginState,
        _carry: &crate::levels::Carry,
    ) -> Result<()> {
        Ok(())
    }

    fn script_schema(&self) -> PluginScriptSchema {
        PluginScriptSchema::default()
    }
    fn script_query(
        &self,
        _state: &dyn PluginState,
        method: &str,
        _args: &Value,
        _ctx: &QueryCtx<'_>,
    ) -> Result<Value> {
        Err(format!("unknown plugin query {}.{}", self.id(), method))
    }
    fn script_command(
        &self,
        _state: &mut dyn PluginState,
        method: &str,
        _args: &Value,
        _ctx: &mut TickCtx<'_>,
    ) -> Result<Value> {
        Err(format!("unknown plugin command {}.{}", self.id(), method))
    }
}

/// Ordered registry of compiled-in `SimPlugin` implementations.
#[derive(Default, Clone)]
pub struct PluginRegistry {
    plugins: BTreeMap<PluginId, Arc<dyn SimPlugin>>,
    order: Vec<PluginId>,
}

impl fmt::Debug for PluginRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginRegistry")
            .field("order", &self.order)
            .finish()
    }
}

impl PluginRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register<P: SimPlugin>(&mut self, plugin: P) -> Result<()> {
        self.register_arc(Arc::new(plugin))
    }

    pub fn register_arc(&mut self, plugin: Arc<dyn SimPlugin>) -> Result<()> {
        let id = plugin.id();
        if !crate::valid_id(id) {
            return Err(format!("invalid sim plugin id: {id:?}"));
        }
        if self.plugins.contains_key(id) {
            return Err(format!("duplicate sim plugin registration: {id}"));
        }
        self.plugins.insert(id, plugin);
        if let Err(err) = self.rebuild_order() {
            self.plugins.remove(id);
            return Err(err);
        }
        Ok(())
    }

    fn rebuild_order(&mut self) -> Result<()> {
        let mut ordered = Vec::with_capacity(self.plugins.len());
        let mut visiting = BTreeSet::new();
        let mut visited = BTreeSet::new();
        fn visit(
            id: PluginId,
            plugins: &BTreeMap<PluginId, Arc<dyn SimPlugin>>,
            visiting: &mut BTreeSet<PluginId>,
            visited: &mut BTreeSet<PluginId>,
            ordered: &mut Vec<PluginId>,
        ) -> Result<()> {
            if visited.contains(id) {
                return Ok(());
            }
            if !visiting.insert(id) {
                return Err(format!("cyclic plugin dependency involving {id}"));
            }
            if let Some(p) = plugins.get(id) {
                for &dep in p.dependencies() {
                    if plugins.contains_key(dep) {
                        visit(dep, plugins, visiting, visited, ordered)?;
                    }
                }
            }
            visiting.remove(id);
            visited.insert(id);
            ordered.push(id);
            Ok(())
        }
        for &id in self.plugins.keys() {
            visit(id, &self.plugins, &mut visiting, &mut visited, &mut ordered)?;
        }
        self.order = ordered;
        Ok(())
    }

    /// Validate that every enabled plugin registered in this registry also has
    /// all of its declared `dependencies()` enabled.
    pub fn validate_enabled<I, S>(&self, enabled: I) -> Result<()>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let enabled_set: BTreeSet<String> =
            enabled.into_iter().map(|s| s.as_ref().to_owned()).collect();
        for id in &enabled_set {
            if let Some(plugin) = self.get(id) {
                for &dep in plugin.dependencies() {
                    if !enabled_set.contains(dep) {
                        return Err(format!(
                            "plugin {id} requires dependency {dep} to be enabled in game.pluginConfigs"
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    pub fn get(&self, id: &str) -> Option<&Arc<dyn SimPlugin>> {
        self.plugins.get(id)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Arc<dyn SimPlugin>> {
        self.order.iter().filter_map(|id| self.plugins.get(id))
    }

    pub fn ids(&self) -> &[PluginId] {
        &self.order
    }

    pub fn is_empty(&self) -> bool {
        self.plugins.is_empty()
    }
}

fn global_store() -> &'static RwLock<PluginRegistry> {
    static GLOBAL: OnceLock<RwLock<PluginRegistry>> = OnceLock::new();
    GLOBAL.get_or_init(|| RwLock::new(PluginRegistry::new()))
}

/// Register a compiled-in `SimPlugin` globally (idempotent for duplicate IDs during startup).
pub fn register_global_sim_plugin<P: SimPlugin>(plugin: P) {
    let mut reg = global_store().write().expect("sim plugin registry lock");
    if reg.get(plugin.id()).is_none() {
        reg.register(plugin)
            .expect("valid compiled plugin dependency graph");
    }
}

/// Snapshot of all globally registered compiled `SimPlugin`s.
pub fn global_sim_registry() -> PluginRegistry {
    global_store()
        .read()
        .expect("sim plugin registry lock")
        .clone()
}
