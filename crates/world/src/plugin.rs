//! Native compiled plugin contracts for PsychoEngine (Tier 1 plugin crates).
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

/// FNV-1a 32-bit hash over the exact UTF-8 identifier.
pub const fn entity_key(id: &str) -> u32 {
    let bytes = id.as_bytes();
    let mut value = 2166136261u32;
    let mut i = 0;
    while i < bytes.len() {
        value = (value ^ bytes[i] as u32).wrapping_mul(16777619);
        i += 1;
    }
    value
}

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
    /// Where the pieces of an entity's broken model are, or `None` while it is whole.
    /// `alpha` runs from the tick before to this one. See [`crate::visual::Form`].
    fn pieces(&self, _entity: &str, _alpha: f32) -> Option<crate::visual::Pieces> {
        None
    }
    /// Whether `pieces` has an answer now. It is asked of every breakable entity in every picture,
    /// so a state that puts its pieces together for that should answer this by itself.
    fn broken(&self, entity: &str) -> bool {
        self.pieces(entity, 1.).is_some()
    }
}

impl Clone for Box<dyn PluginState> {
    fn clone(&self) -> Self {
        self.clone_box()
    }
}

/// Cross-domain engine service interfaces.
/// Lets core (e.g. Physics buoyancy) and sibling plugins query each other with zero crate cycles.
pub mod services {
    use glam::{Mat4, Quat, Vec3};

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
        pub is_waterfall: bool,
        pub kind: u8,
    }

    pub trait WaterField: Send + Sync {
        fn sample(&self, point: Vec3, seconds: f32) -> Option<WaterSurfaceSample>;

        /// Owner-aware buoyancy query (ignores DryDecks with `follow == Some(owner)`).
        fn sample_for_body(
            &self,
            point: Vec3,
            seconds: f32,
            owner: Option<&str>,
            deck_pose: Option<&dyn Fn(&str) -> Option<(Vec3, Quat)>>,
        ) -> Option<WaterSurfaceSample> {
            let _ = (owner, deck_pose);
            self.sample(point, seconds)
        }

        /// Owner-aware dry-deck clip test (used by `fluid.rs::Vessel::contribute`).
        fn is_clipped(
            &self,
            _point: Vec3,
            _owner: Option<&str>,
            _deck_pose: Option<&dyn Fn(&str) -> Option<(Vec3, Quat)>>,
        ) -> bool {
            false
        }

        /// Waterfall sheet hit test (used by `fluid.rs::Rigid::water_kick`).
        fn waterfall(
            &self,
            _point: Vec3,
            _owner: Option<&str>,
            _deck_pose: Option<&dyn Fn(&str) -> Option<(Vec3, Quat)>>,
        ) -> Option<WaterSurfaceSample> {
            None
        }

        /// Time-independent still water height for navmesh baking, PCG, and scatter.
        fn rest_height(&self, x: f32, z: f32) -> Option<f32> {
            self.sample(Vec3::new(x, 0.0, z), 0.0).map(|s| s.height)
        }

        /// Shoreline dampness profile (<0 submerged, >0 bank) for vegetation & terrain surfaces.
        fn bank(&self, x: f32, z: f32) -> f32 {
            let _ = (x, z);
            1000.0
        }

        /// Shoreline sand blend fraction [0,1] for terrain mesh vertex colors & GI terrain map.
        fn sand_fraction(&self, x: f32, z: f32, height: f32, noise: f32) -> f32 {
            let _ = (x, z, height, noise);
            0.0
        }
    }

    /// Borrowed zero-copy fallback `WaterField` for legacy `Terrain.water` (`Dry` / `Sea` / `River`).
    #[derive(Clone, Copy, Debug)]
    pub struct TerrainWaterRef<'a> {
        pub terrain: &'a crate::Terrain,
        pub water_y: f32,
    }

    impl WaterField for TerrainWaterRef<'_> {
        fn sample(&self, point: Vec3, _seconds: f32) -> Option<WaterSurfaceSample> {
            if !self.terrain.water_at(point.x, point.z) {
                return None;
            }
            let kind = if self.terrain.water == crate::Water::Sea {
                1
            } else {
                3
            };
            Some(WaterSurfaceSample {
                height: self.water_y,
                normal: Vec3::Y,
                velocity: Vec3::ZERO,
                foam: 0.0,
                wake: 0.0,
                edge: 1.0e6,
                density: 1.0,
                drag: 2.5,
                is_waterfall: false,
                kind,
            })
        }

        fn rest_height(&self, x: f32, z: f32) -> Option<f32> {
            self.terrain.water_at(x, z).then_some(self.water_y)
        }

        fn bank(&self, x: f32, z: f32) -> f32 {
            self.terrain.bank(x, z, self.water_y)
        }

        fn sand_fraction(&self, _x: f32, _z: f32, height: f32, noise: f32) -> f32 {
            if self.terrain.water == crate::Water::Sea {
                1.0 - crate::terrain::smooth(
                    self.water_y + 0.04,
                    self.water_y + 0.55,
                    height + (noise - 0.48) * 0.28,
                )
            } else {
                0.0
            }
        }
    }

    /// Legacy `Terrain.water` (`Dry` / `Sea` / `River`) fallback `WaterField` used when no
    /// compiled water plugin supplies a field.
    #[derive(Clone, Debug)]
    pub struct TerrainWaterFallback {
        pub terrain: crate::Terrain,
        pub water_y: f32,
    }

    impl TerrainWaterFallback {
        fn as_ref(&self) -> TerrainWaterRef<'_> {
            TerrainWaterRef {
                terrain: &self.terrain,
                water_y: self.water_y,
            }
        }
    }

    impl WaterField for TerrainWaterFallback {
        fn sample(&self, point: Vec3, seconds: f32) -> Option<WaterSurfaceSample> {
            self.as_ref().sample(point, seconds)
        }

        fn rest_height(&self, x: f32, z: f32) -> Option<f32> {
            self.as_ref().rest_height(x, z)
        }

        fn bank(&self, x: f32, z: f32) -> f32 {
            self.as_ref().bank(x, z)
        }

        fn sand_fraction(&self, x: f32, z: f32, height: f32, noise: f32) -> f32 {
            self.as_ref().sand_fraction(x, z, height, noise)
        }
    }

    /// Validate that a world XYZ water query point has finite coordinates within ±10000 m.
    pub fn validate_water_point(point: [f32; 3]) -> crate::Result<()> {
        if point.into_iter().all(|v| v.is_finite() && v.abs() <= 10000.0) {
            Ok(())
        } else {
            Err("water point must contain finite XYZ coordinates within ±10000 m".into())
        }
    }

    pub(crate) fn validate_water_sample(sample: &WaterSurfaceSample) -> crate::Result<Vec3> {
        let n = sample.normal.normalize_or_zero();
        if !sample.height.is_finite()
            || sample.height.abs() > 10000.0
            || !sample.velocity.is_finite()
            || sample.velocity.abs().max_element() > 10000.0
            || !n.is_finite()
            || (!sample.is_waterfall && n.y <= 0.0)
            || !sample.density.is_finite()
            || sample.density < 0.0
            || !sample.drag.is_finite()
            || sample.drag < 0.0
            || !sample.foam.is_finite()
            || !sample.wake.is_finite()
            || !sample.edge.is_finite()
        {
            return Err("native WaterField returned invalid surface sample".into());
        }
        Ok(n)
    }

    fn water_kind_name(sample: &WaterSurfaceSample) -> &'static str {
        if sample.is_waterfall {
            return "waterfall";
        }
        match sample.kind {
            2 => "lake",
            3 => "river",
            4 => "waterfall",
            _ => "ocean",
        }
    }

    /// Evaluate a `{type: "water", point: [x, y, z]}` script/SDK query against the active
    /// `WaterField` (falling back to legacy `Terrain.water` when `stage.terrain.water != Dry`).
    pub(crate) fn query_water_request(
        stage: &crate::Stage,
        tick: u32,
        query: &serde_json::Value,
        native: Option<&dyn WaterField>,
    ) -> crate::Result<serde_json::Value> {
        #[derive(serde::Deserialize)]
        #[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
        enum Request {
            Water { point: [f32; 3] },
        }
        let Request::Water { point } =
            crate::parse_json_value(query).map_err(|e| format!("water request: {e}"))?;
        validate_water_point(point)?;
        let seconds = tick.saturating_sub(1) as f32 / crate::HZ as f32;
        let p = Vec3::from_array(point);
        let floor = stage.terrain.ground_at(p, 0.);
        if floor.is_some_and(|h| p.y < h) {
            return Ok(serde_json::Value::Null);
        }
        let fallback = TerrainWaterRef {
            terrain: &stage.terrain,
            water_y: stage.water_y,
        };
        let field: Option<&dyn WaterField> = match native {
            Some(f) => Some(f),
            None if stage.terrain.water != crate::Water::Dry => Some(&fallback),
            None => None,
        };
        let Some(sample) = field.and_then(|f| f.sample(p, seconds)) else {
            return Ok(serde_json::Value::Null);
        };
        let n = validate_water_sample(&sample)?;
        if floor.is_some_and(|h| h >= sample.height) {
            return Ok(serde_json::Value::Null);
        }
        let fall = sample.is_waterfall || sample.kind == 4;
        let water_depth = if fall {
            Some(0.0f32)
        } else {
            floor.map(|v| (sample.height - v).max(0.0))
        };
        let depth = if fall {
            0.0f32
        } else {
            (sample.height - p.y).max(0.0)
        };
        Ok(serde_json::json!({
            "height": sample.height,
            "normal": n.to_array(),
            "velocity": sample.velocity.to_array(),
            "depth": depth,
            "waterDepth": water_depth,
            "foam": sample.foam.clamp(0.0, 1.0),
            "wake": sample.wake.clamp(0.0, 1.0),
            "edge": sample.edge,
            "kind": water_kind_name(&sample),
            "submerged": depth > 0.0,
            "seconds": seconds,
        }))
    }

    /// Build a static `WaterField` for offline/bake contexts (navmesh, PCG, scatter, art, terrain
    /// queries), consulting globally registered `SimPlugin`s first and falling back to
    /// [`TerrainWaterFallback`].
    pub fn static_water_field(
        project: &crate::Project,
        physics: Option<&crate::Physics>,
    ) -> Box<dyn WaterField> {
        if let Some(field) = super::global_sim_registry().build_static_water_field(project, physics)
        {
            return field;
        }
        Box::new(TerrainWaterFallback {
            terrain: project.game.terrain().clone(),
            water_y: project.game.environment.water_y,
        })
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
        /// Height of the clear floor that a walker standing at `from` finds at the x and z of
        /// `to`, `None` if there is none. `to.y` is the height to expect without a map of the
        /// floors, usually the ground's.
        fn floor(&self, _from: Vec3, to: Vec3) -> Option<f32> {
            self.is_walkable(to).then_some(to.y)
        }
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

type PoseMap = BTreeMap<String, crate::arcade::Presentation>;

/// The actor poses of a native tick. Both a stand-alone map and a live
/// snapshot dereference to the same map. Taking a context (for instance for
/// a command that only reads the scene) must not itself copy every pose.
pub trait TickPoses: Send + Sync {
    fn as_map(&self) -> &PoseMap;
    fn as_map_mut(&mut self) -> &mut PoseMap;
}
impl TickPoses for PoseMap {
    fn as_map(&self) -> &PoseMap { self }
    fn as_map_mut(&mut self) -> &mut PoseMap { self }
}
impl TickPoses for crate::Shared<crate::arcade::Presentation> {
    fn as_map(&self) -> &PoseMap { self }
    fn as_map_mut(&mut self) -> &mut PoseMap { self }
}
impl std::ops::Deref for dyn TickPoses + '_ {
    type Target = PoseMap;
    fn deref(&self) -> &Self::Target { self.as_map() }
}
impl std::ops::DerefMut for dyn TickPoses + '_ {
    fn deref_mut(&mut self) -> &mut Self::Target { self.as_map_mut() }
}

/// Mutable tick context for `pre_physics`, `animation`, `post_physics`, and script commands.
pub struct TickCtx<'a> {
    pub tick: u32,
    pub dt: f32,
    pub seed: u32,
    pub stage: &'a crate::Stage,
    pub physics: &'a mut crate::Physics,
    pub poses: &'a mut dyn TickPoses,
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

/// Add `delta` to the point that `row` starts with, for [`SimPlugin::shift_frame`].
pub fn shift_place(row: &mut [f32], delta: [f32; 3]) {
    for (value, by) in row.iter_mut().zip(delta) {
        *value += by;
    }
}

/// Trait implemented by every Tier 1 compiled simulation plugin crate (`plugins/*`).
pub trait SimPlugin: Send + Sync + 'static {
    fn id(&self) -> PluginId;
    fn dependencies(&self) -> &'static [PluginId] {
        &[]
    }
    /// Optional ordering dependencies: if registered, topological ordering places this plugin
    /// after them without requiring them to be registered or enabled in `game.pluginConfigs`.
    fn optional_dependencies(&self) -> &'static [PluginId] {
        &[]
    }
    /// Whether this plugin should be instantiated for `project` (default: enabled in `game.plugin_configs`).
    fn is_active(&self, project: &crate::Project) -> bool {
        project.game.plugin_configs.contains_key(self.id())
    }
    /// Whether a player built for `project` alone needs this crate. A crate that also supplies
    /// what fields of the engine ask for, such as the clouds of the sky or an `emitter`, adds
    /// those, also when `pluginConfigs` turns its own simulation off.
    fn is_used(&self, project: &crate::Project) -> bool {
        self.is_active(project)
    }
    /// Optional project-level validation issues (config bounds, owner refs, component caps).
    fn validate_project(&self, _project: &crate::Project) -> Vec<crate::Issue> {
        Vec::new()
    }
    /// Nodes that sound graphs may use with `{type:"plugin",plugin:<id>,node:<name>}`,
    /// as a library of plain graph nodes. See `crate::audio::link_libraries`.
    fn dsp_library(&self) -> Option<Value> {
        None
    }
    /// Build a static `WaterField` for offline/bake contexts (navmesh, PCG, scatter, art, terrain query).
    fn build_static_water_field(
        &self,
        _project: &crate::Project,
        _physics: Option<&crate::Physics>,
    ) -> Option<Box<dyn services::WaterField>> {
        None
    }
    fn init(&self, ctx: &InitCtx<'_>) -> Result<Box<dyn PluginState>>;
    /// The call that starts a run. Override it to reuse what the engine has already prepared for
    /// the scene, such as the baked walking mesh in `stage.walk`. The default calls [`init`](Self::init).
    fn init_on_stage(
        &self,
        ctx: &InitCtx<'_>,
        _stage: &crate::Stage,
    ) -> Result<Box<dyn PluginState>> {
        self.init(ctx)
    }

    fn pre_physics(&self, _state: &mut dyn PluginState, _ctx: &mut TickCtx<'_>) -> Result<()> {
        Ok(())
    }
    fn animation(&self, _state: &mut dyn PluginState, _ctx: &mut TickCtx<'_>) -> Result<()> {
        Ok(())
    }
    fn post_physics(&self, _state: &mut dyn PluginState, _ctx: &mut TickCtx<'_>) -> Result<()> {
        Ok(())
    }

    /// Move every place that `state` keeps in world coordinates by `delta` metres, because the
    /// origin of a streamed world has moved. This is the last call of a tick that emits
    /// `level.rebased`. Poses, bodies and cameras have moved by then, and no other hook runs
    /// before the frame is drawn, so also move what this tick prepared for drawing. Leave out
    /// directions, and points relative to an entity. [`shift_place`] moves one point.
    fn shift_frame(&self, _state: &mut dyn PluginState, _delta: [f32; 3]) -> Result<()> {
        Ok(())
    }

    /// Make again what a snapshot leaves out and what is read before the next tick prepares it:
    /// by the queries of a script, by the scene's own, or by the picture. Called after a restore,
    /// when a streamed level opens, and after a tick in which its cells gave it other ground.
    fn refresh(&self, _state: &mut dyn PluginState, _stage: &crate::Stage, _physics: &crate::Physics) -> Result<()> {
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
    /// What each plugin offers to scripts. A plugin writes it out anew whenever it is asked, and
    /// every tick and every query want to know.
    schemas: BTreeMap<PluginId, Arc<OnceLock<PluginScriptSchema>>>,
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
        self.schemas.insert(id, Arc::default());
        if let Err(err) = self.rebuild_order() {
            self.plugins.remove(id);
            self.schemas.remove(id);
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
                for &dep in p.dependencies().iter().chain(p.optional_dependencies()) {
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

    /// The `script_schema` of a registered plugin, asked for once.
    pub fn script_schema(&self, id: &str) -> Option<&PluginScriptSchema> {
        let plugin = self.plugins.get(id)?;
        Some(self.schemas.get(id)?.get_or_init(|| plugin.script_schema()))
    }
    /// Whether a method of a plugin is a query or a command, if it has one of that name.
    pub(crate) fn script_mode(&self, id: &str, method: &str) -> Option<ScriptMethodMode> {
        self.script_schema(id)?.methods.iter().find(|m| m.name == method)?.mode
    }

    pub fn iter(&self) -> impl Iterator<Item = &Arc<dyn SimPlugin>> {
        self.order.iter().filter_map(|id| self.plugins.get(id))
    }

    pub fn ids(&self) -> &[PluginId] {
        &self.order
    }

    /// Build a static `WaterField` from the first active registered plugin that provides one.
    pub fn build_static_water_field(
        &self,
        project: &crate::Project,
        physics: Option<&crate::Physics>,
    ) -> Option<Box<dyn services::WaterField>> {
        for plugin in self.iter() {
            if plugin.is_active(project)
                && let Some(field) = plugin.build_static_water_field(project, physics)
            {
                return Some(field);
            }
        }
        None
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
