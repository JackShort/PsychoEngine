use super::*;
use crate::{Body, BodyKind, Play, Project, Run, Shape, Terrain, cook_rules, fixtures, sdk};
use glam::Vec3;
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

// ---------------------------------------------------------------------------
// Synthetic TestOceanPlugin (WaterField + LightFeed + queries/commands + carry)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
struct TestOceanState {
    base_height: f32,
    wave_amp: f32,
    current_x: f32,
    storm_level: u32,
    pre_ticks: u32,
    anim_ticks: u32,
    post_ticks: u32,
    phase: f32,
    seed: u32,
    fail_pre_at: u32,
    fail_post_at: u32,
}

impl TestOceanState {
    fn surface_height(&self, x: f32, seconds: f32) -> f32 {
        let storm_scale = 1.0 + 0.5 * self.storm_level as f32;
        self.base_height + self.wave_amp * storm_scale * (x * 0.25 + seconds * 2.0 + self.phase).sin()
    }
}

impl PluginState for TestOceanState {
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
    fn clone_box(&self) -> Box<dyn PluginState> {
        Box::new(self.clone())
    }
    fn snapshot(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(44);
        out.extend_from_slice(&self.base_height.to_le_bytes());
        out.extend_from_slice(&self.wave_amp.to_le_bytes());
        out.extend_from_slice(&self.current_x.to_le_bytes());
        out.extend_from_slice(&self.storm_level.to_le_bytes());
        out.extend_from_slice(&self.pre_ticks.to_le_bytes());
        out.extend_from_slice(&self.anim_ticks.to_le_bytes());
        out.extend_from_slice(&self.post_ticks.to_le_bytes());
        out.extend_from_slice(&self.phase.to_le_bytes());
        out.extend_from_slice(&self.seed.to_le_bytes());
        out.extend_from_slice(&self.fail_pre_at.to_le_bytes());
        out.extend_from_slice(&self.fail_post_at.to_le_bytes());
        out
    }
    fn restore(&mut self, bytes: &[u8]) -> Result<()> {
        if bytes.len() != 44 {
            return Err(format!("expected 44 bytes for TestOceanState, got {}", bytes.len()));
        }
        let f = |i: usize| f32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
        let u = |i: usize| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
        self.base_height = f(0);
        self.wave_amp = f(4);
        self.current_x = f(8);
        self.storm_level = u(12);
        self.pre_ticks = u(16);
        self.anim_ticks = u(20);
        self.post_ticks = u(24);
        self.phase = f(28);
        self.seed = u(32);
        self.fail_pre_at = u(36);
        self.fail_post_at = u(40);
        Ok(())
    }
}

impl services::WaterField for TestOceanState {
    fn sample(&self, point: Vec3, seconds: f32) -> Option<services::WaterSurfaceSample> {
        let height = self.surface_height(point.x, seconds);
        Some(services::WaterSurfaceSample {
            height,
            normal: Vec3::Y,
            velocity: Vec3::new(self.current_x, 0.0, 0.0),
            foam: (0.1 * self.storm_level as f32).clamp(0.0, 1.0),
            wake: 0.0,
            edge: 1.0e6,
            density: 1.0,
            drag: 2.0,
            is_waterfall: false,
            kind: 1,
        })
    }
}

impl services::LightFeed for TestOceanState {
    fn collect_lights(&self, out: &mut Vec<services::PluginLight>) {
        let lumens = 120.0 + 40.0 * self.storm_level as f32;
        out.push(services::PluginLight {
            id: 7,
            priority: 1,
            position: Vec3::new(0.0, self.base_height + 1.0, 0.0),
            previous_position: Vec3::new(0.0, self.base_height + 1.0, 0.0),
            radius: 12.0,
            color: Vec3::new(0.2, 0.6, 1.0),
            lumens,
            previous_lumens: lumens,
            scattering: 0.5,
        });
    }
}

struct TestOceanPlugin {
    trace: Option<Arc<Mutex<Vec<String>>>>,
}

impl TestOceanPlugin {
    fn new() -> Self {
        Self { trace: None }
    }
    fn with_trace(trace: Arc<Mutex<Vec<String>>>) -> Self {
        Self { trace: Some(trace) }
    }
    fn log(&self, event: &str) {
        if let Some(t) = &self.trace {
            t.lock().unwrap().push(event.to_owned());
        }
    }
}

impl SimPlugin for TestOceanPlugin {
    fn id(&self) -> PluginId {
        "test.ocean"
    }

    fn init(&self, ctx: &InitCtx<'_>) -> Result<Box<dyn PluginState>> {
        self.log("ocean.init");
        let base_height = ctx
            .config
            .get("baseHeight")
            .and_then(Value::as_f64)
            .unwrap_or(4.0) as f32;
        let wave_amp = ctx
            .config
            .get("waveAmp")
            .and_then(Value::as_f64)
            .unwrap_or(0.25) as f32;
        let current_x = ctx
            .config
            .get("currentX")
            .and_then(Value::as_f64)
            .unwrap_or(1.5) as f32;
        let storm_level = ctx
            .config
            .get("stormLevel")
            .and_then(Value::as_u64)
            .unwrap_or(0) as u32;
        let fail_pre_at = ctx
            .config
            .get("failPreAt")
            .and_then(Value::as_u64)
            .unwrap_or(0) as u32;
        let fail_post_at = ctx
            .config
            .get("failPostAt")
            .and_then(Value::as_u64)
            .unwrap_or(0) as u32;
        Ok(Box::new(TestOceanState {
            base_height,
            wave_amp,
            current_x,
            storm_level,
            pre_ticks: 0,
            anim_ticks: 0,
            post_ticks: 0,
            phase: 0.0,
            seed: ctx.seed,
            fail_pre_at,
            fail_post_at,
        }))
    }

    fn pre_physics(&self, state: &mut dyn PluginState, ctx: &mut TickCtx<'_>) -> Result<()> {
        self.log(&format!("ocean.pre.{}", ctx.tick));
        let s = state.as_any_mut().downcast_mut::<TestOceanState>().unwrap();
        if s.fail_pre_at != 0 && ctx.tick == s.fail_pre_at {
            return Err("simulated ocean pre_physics fault".into());
        }
        s.pre_ticks += 1;
        s.phase = (s.pre_ticks as f32) * ctx.dt;
        Ok(())
    }

    fn animation(&self, state: &mut dyn PluginState, ctx: &mut TickCtx<'_>) -> Result<()> {
        self.log(&format!("ocean.anim.{}", ctx.tick));
        let s = state.as_any_mut().downcast_mut::<TestOceanState>().unwrap();
        s.anim_ticks += 1;
        Ok(())
    }

    fn post_physics(&self, state: &mut dyn PluginState, ctx: &mut TickCtx<'_>) -> Result<()> {
        self.log(&format!("ocean.post.{}", ctx.tick));
        let s = state.as_any_mut().downcast_mut::<TestOceanState>().unwrap();
        if s.fail_post_at != 0 && ctx.tick == s.fail_post_at {
            return Err("simulated ocean post_physics fault".into());
        }
        s.post_ticks += 1;
        Ok(())
    }

    fn water_field<'a>(&self, state: &'a dyn PluginState) -> Option<&'a dyn services::WaterField> {
        state
            .as_any()
            .downcast_ref::<TestOceanState>()
            .map(|s| s as &dyn services::WaterField)
    }

    fn light_feed<'a>(&self, state: &'a dyn PluginState) -> Option<&'a dyn services::LightFeed> {
        state
            .as_any()
            .downcast_ref::<TestOceanState>()
            .map(|s| s as &dyn services::LightFeed)
    }

    fn carry(
        &self,
        prev: &dyn PluginState,
        next: &mut dyn PluginState,
        carry: &crate::levels::Carry,
    ) -> Result<()> {
        if carry.extensions.contains(self.id()) {
            let p = prev.as_any().downcast_ref::<TestOceanState>().unwrap();
            let n = next.as_any_mut().downcast_mut::<TestOceanState>().unwrap();
            n.base_height = p.base_height;
            n.storm_level = p.storm_level;
            n.phase = p.phase;
            n.pre_ticks = p.pre_ticks;
        }
        Ok(())
    }

    fn script_schema(&self) -> PluginScriptSchema {
        PluginScriptSchema {
            components: vec![ComponentSchemaDesc {
                name: "Hull",
                summary: "Floating hull drag parameters.",
                schema: json!({
                    "type": "object",
                    "properties": {
                        "buoyancy": { "type": "number" },
                        "label": { "type": "string" }
                    },
                    "required": ["buoyancy"]
                }),
            }],
            methods: vec![
                ScriptMethodDesc::query(
                    "sampleHeight",
                    "Sample ocean surface elevation at a world position.",
                    json!({
                        "type": "object",
                        "properties": {
                            "point": { "type": "vec3" }
                        },
                        "required": ["point"]
                    }),
                    json!({
                        "type": "object",
                        "properties": {
                            "height": { "type": "number" },
                            "stormLevel": { "type": "integer" },
                            "preTicks": { "type": "integer" }
                        },
                        "required": ["height", "stormLevel", "preTicks"]
                    }),
                ),
                ScriptMethodDesc::command(
                    "setStorm",
                    "Set ocean storm intensity level (0-10).",
                    json!({
                        "type": "object",
                        "properties": {
                            "level": { "type": "integer" },
                            "fail": { "type": "boolean" }
                        },
                        "required": ["level"]
                    }),
                    json!({
                        "type": "object",
                        "properties": {
                            "stormLevel": { "type": "integer" },
                            "tick": { "type": "integer" }
                        },
                        "required": ["stormLevel", "tick"]
                    }),
                ),
            ],
        }
    }

    fn script_query(
        &self,
        state: &dyn PluginState,
        method: &str,
        args: &Value,
        ctx: &QueryCtx<'_>,
    ) -> Result<Value> {
        let s = state.as_any().downcast_ref::<TestOceanState>().unwrap();
        match method {
            "sampleHeight" => {
                let point = args
                    .get("point")
                    .and_then(Value::as_array)
                    .filter(|a| a.len() == 3)
                    .ok_or("sampleHeight requires point: [x, y, z]")?;
                let x = point[0].as_f64().ok_or("invalid point.x")? as f32;
                let seconds = ctx.tick.saturating_sub(1) as f32 / crate::HZ as f32;
                let height = s.surface_height(x, seconds);
                Ok(json!({
                    "height": height,
                    "stormLevel": s.storm_level,
                    "preTicks": s.pre_ticks
                }))
            }
            _ => Err(format!("unknown plugin query {}.{}", self.id(), method)),
        }
    }

    fn script_command(
        &self,
        state: &mut dyn PluginState,
        method: &str,
        args: &Value,
        ctx: &mut TickCtx<'_>,
    ) -> Result<Value> {
        let s = state.as_any_mut().downcast_mut::<TestOceanState>().unwrap();
        match method {
            "setStorm" => {
                if args.get("fail").and_then(Value::as_bool) == Some(true) {
                    return Err("storm command rejected".into());
                }
                let level = args
                    .get("level")
                    .and_then(Value::as_u64)
                    .ok_or("setStorm requires integer level")? as u32;
                if level > 10 {
                    return Err("storm level must be 0..=10".into());
                }
                s.storm_level = level;
                Ok(json!({
                    "stormLevel": s.storm_level,
                    "tick": ctx.tick
                }))
            }
            _ => Err(format!("unknown plugin command {}.{}", self.id(), method)),
        }
    }
}

// ---------------------------------------------------------------------------
// Synthetic TestDependentPlugin (depends on TestOceanPlugin)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq)]
struct TestDependentState {
    observed_ocean_pre_ticks: u32,
    observed_water_height: f32,
    observed_lights: u32,
    tick_count: u32,
}

impl PluginState for TestDependentState {
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
    fn clone_box(&self) -> Box<dyn PluginState> {
        Box::new(self.clone())
    }
    fn snapshot(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(16);
        out.extend_from_slice(&self.observed_ocean_pre_ticks.to_le_bytes());
        out.extend_from_slice(&self.observed_water_height.to_le_bytes());
        out.extend_from_slice(&self.observed_lights.to_le_bytes());
        out.extend_from_slice(&self.tick_count.to_le_bytes());
        out
    }
    fn restore(&mut self, bytes: &[u8]) -> Result<()> {
        if bytes.len() != 16 {
            return Err(format!(
                "expected 16 bytes for TestDependentState, got {}",
                bytes.len()
            ));
        }
        self.observed_ocean_pre_ticks = u32::from_le_bytes(bytes[0..4].try_into().unwrap());
        self.observed_water_height = f32::from_le_bytes(bytes[4..8].try_into().unwrap());
        self.observed_lights = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
        self.tick_count = u32::from_le_bytes(bytes[12..16].try_into().unwrap());
        Ok(())
    }
}

struct TestDependentPlugin {
    trace: Option<Arc<Mutex<Vec<String>>>>,
}

impl TestDependentPlugin {
    fn new() -> Self {
        Self { trace: None }
    }
    fn with_trace(trace: Arc<Mutex<Vec<String>>>) -> Self {
        Self { trace: Some(trace) }
    }
    fn log(&self, event: &str) {
        if let Some(t) = &self.trace {
            t.lock().unwrap().push(event.to_owned());
        }
    }
}

impl SimPlugin for TestDependentPlugin {
    fn id(&self) -> PluginId {
        "test.dependent"
    }
    fn dependencies(&self) -> &'static [PluginId] {
        &["test.ocean"]
    }

    fn init(&self, _ctx: &InitCtx<'_>) -> Result<Box<dyn PluginState>> {
        self.log("dep.init");
        Ok(Box::new(TestDependentState::default()))
    }

    fn pre_physics(&self, state: &mut dyn PluginState, ctx: &mut TickCtx<'_>) -> Result<()> {
        self.log(&format!("dep.pre.{}", ctx.tick));
        let s = state
            .as_any_mut()
            .downcast_mut::<TestDependentState>()
            .unwrap();
        let ocean = ctx
            .state::<TestOceanState>("test.ocean")
            .ok_or("missing sibling TestOceanState")?;
        // Dependency `test.ocean` must already have run `pre_physics` on this tick.
        if ocean.pre_ticks != ctx.tick {
            return Err(format!(
                "topological order violation: ocean.pre_ticks={} != tick={}",
                ocean.pre_ticks, ctx.tick
            ));
        }
        let water = ctx.water().ok_or("missing WaterField service")?;
        let sample = water
            .sample(Vec3::ZERO, ctx.tick as f32 * ctx.dt)
            .ok_or("expected water sample")?;
        let mut lights = Vec::new();
        ctx.collect_lights(&mut lights);

        s.observed_ocean_pre_ticks = ocean.pre_ticks;
        s.observed_water_height = sample.height;
        s.observed_lights = lights.len() as u32;
        s.tick_count += 1;
        Ok(())
    }

    fn animation(&self, _state: &mut dyn PluginState, ctx: &mut TickCtx<'_>) -> Result<()> {
        self.log(&format!("dep.anim.{}", ctx.tick));
        Ok(())
    }

    fn post_physics(&self, _state: &mut dyn PluginState, ctx: &mut TickCtx<'_>) -> Result<()> {
        self.log(&format!("dep.post.{}", ctx.tick));
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Synthetic DormantPlugin & Cycle Plugins
// ---------------------------------------------------------------------------

struct DormantPlugin {
    calls: Arc<AtomicUsize>,
}

#[derive(Clone, Default)]
struct DummyState;
impl PluginState for DummyState {
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
    fn clone_box(&self) -> Box<dyn PluginState> {
        Box::new(Self)
    }
    fn snapshot(&self) -> Vec<u8> {
        vec![]
    }
    fn restore(&mut self, _bytes: &[u8]) -> Result<()> {
        Ok(())
    }
}

impl SimPlugin for DormantPlugin {
    fn id(&self) -> PluginId {
        "test.dormant"
    }
    fn init(&self, _ctx: &InitCtx<'_>) -> Result<Box<dyn PluginState>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(DummyState))
    }
    fn pre_physics(&self, _state: &mut dyn PluginState, _ctx: &mut TickCtx<'_>) -> Result<()> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn animation(&self, _state: &mut dyn PluginState, _ctx: &mut TickCtx<'_>) -> Result<()> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn post_physics(&self, _state: &mut dyn PluginState, _ctx: &mut TickCtx<'_>) -> Result<()> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

struct CyclePlugin(&'static str, &'static [PluginId]);
impl SimPlugin for CyclePlugin {
    fn id(&self) -> PluginId {
        self.0
    }
    fn dependencies(&self) -> &'static [PluginId] {
        self.1
    }
    fn init(&self, _ctx: &InitCtx<'_>) -> Result<Box<dyn PluginState>> {
        Ok(Box::new(DummyState))
    }
}

// ---------------------------------------------------------------------------
// Helpers to build test projects
// ---------------------------------------------------------------------------

fn base_scripted_project(script: &str) -> Project {
    let mut p = fixtures::example();
    p.kits.clear();
    p.game.requirements.clear();
    p.game.terrain = Some(Terrain::default());
    p.game.play = Some(Play::default());
    p.scene = serde_json::from_value(json!({
        "schema": 1,
        "scene": p.game.scene,
        "entities": [
            {
                "id": "camera",
                "name": "Cam",
                "components": {
                    "Transform": { "translation": [0, 6, 12] },
                    "Camera": { "target": [0, 0, 0], "fov": 50 }
                }
            },
            {
                "id": "buoy",
                "name": "Buoy",
                "components": {
                    "Transform": { "translation": [0, 3, 0] },
                    "Driver": {},
                    "Body": {
                        "kind": "dynamic",
                        "shape": { "type": "sphere", "radius": 0.5 },
                        "mass": 1.0,
                        "buoyancy": 2.0,
                        "canSleep": false
                    }
                }
            }
        ]
    }))
    .unwrap();
    p.scripts.insert(p.game.rules.clone(), script.into());
    p
}

fn sdk_project(world_src: &str, behavior_src: Option<(&str, Vec<&str>)>) -> Project {
    let mut p = base_scripted_project(world_src);
    let mut behaviors = serde_json::Map::new();
    let mut bindings = serde_json::Map::new();
    if let Some((src, plugins)) = behavior_src {
        p.scripts.insert("beh.psy".into(), src.into());
        behaviors.insert(
            "sailor".into(),
            json!({
                "script": "beh.psy",
                "hooks": ["onTick"],
                "plugins": plugins,
                "state": {
                    "type": "object",
                    "properties": {
                        "height": { "type": "number", "default": 0 },
                        "storm": { "type": "integer", "default": 0 },
                        "cmdStorm": { "type": "integer", "default": -1 }
                    }
                }
            }),
        );
        bindings.insert("s".into(), json!({ "module": "sailor" }));
    }
    p.game.play.as_mut().unwrap().sdk = Some(
        serde_json::from_value(json!({
            "version": 1,
            "behaviors": behaviors
        }))
        .unwrap(),
    );
    if !bindings.is_empty() {
        p.scene.entities[1]
            .components
            .driver
            .as_mut()
            .unwrap()
            .bindings = serde_json::from_value(Value::Object(bindings)).unwrap();
    }
    p
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn topological_ordering_and_cycle_rejection() {
    // Register dependent BEFORE its dependency: topological sort must still place ocean first.
    let trace = Arc::new(Mutex::new(Vec::new()));
    let mut reg = PluginRegistry::new();
    reg.register(TestDependentPlugin::with_trace(trace.clone()))
        .unwrap();
    reg.register(TestOceanPlugin::with_trace(trace.clone()))
        .unwrap();
    assert_eq!(reg.ids(), &["test.ocean", "test.dependent"]);

    // Duplicate ID rejected.
    assert!(reg.register(TestOceanPlugin::new()).is_err());

    // Missing dependency rejected at validation & run construction.
    assert!(reg.validate_enabled(["test.dependent"]).is_err());
    assert!(reg.validate_enabled(["test.dependent", "test.ocean"]).is_ok());

    // Cycle rejection (2-node cycle & self-cycle) must not corrupt registry.
    let mut cyc = PluginRegistry::new();
    cyc.register(CyclePlugin("a", &["b"])).unwrap();
    let err = cyc.register(CyclePlugin("b", &["a"])).unwrap_err();
    assert!(err.contains("cyclic"), "got: {err}");
    assert!(cyc.get("b").is_none(), "failed cyclic registration must roll back");
    assert_eq!(cyc.ids(), &["a"]);

    let err_self = cyc.register(CyclePlugin("self", &["self"])).unwrap_err();
    assert!(err_self.contains("cyclic"), "got: {err_self}");
    assert!(cyc.get("self").is_none());

    // Verify runtime execution order: ocean always runs before dependent in init, pre, anim, post.
    let script = "return { step() { return {} } }";
    let mut p = base_scripted_project(script);
    p.game
        .plugin_configs
        .insert("test.dependent".into(), json!({}));
    p.game
        .plugin_configs
        .insert("test.ocean".into(), json!({ "baseHeight": 5.0 }));

    let code = cook_rules(script).unwrap();
    let mut run = Run::new_with_plugins(&p, &code, 7, 0, Arc::new(reg)).unwrap();
    run.step().unwrap();

    let events = trace.lock().unwrap().clone();
    assert_eq!(
        events,
        vec![
            "ocean.init",
            "dep.init",
            "ocean.pre.1",
            "dep.pre.1",
            "ocean.anim.1",
            "dep.anim.1",
            "ocean.post.1",
            "dep.post.1",
        ]
    );

    // Dependent plugin observed ocean's state, WaterField, and LightFeed via TickCtx helpers.
    let dep_state = run
        .plugin_state("test.dependent")
        .unwrap()
        .as_any()
        .downcast_ref::<TestDependentState>()
        .unwrap();
    assert_eq!(dep_state.observed_ocean_pre_ticks, 1);
    assert_eq!(dep_state.observed_lights, 1);
    assert!((dep_state.observed_water_height - 5.0).abs() < 0.5);
}

#[test]
fn dormant_plugin_has_zero_cost_and_allocates_no_state() {
    let calls = Arc::new(AtomicUsize::new(0));
    let mut reg = PluginRegistry::new();
    reg.register(DormantPlugin {
        calls: calls.clone(),
    })
    .unwrap();
    reg.register(TestOceanPlugin::new()).unwrap();

    let script = "return { step() { return {} } }";
    let p = base_scripted_project(script);
    // Neither plugin is in `game.plugin_configs`!
    let code = cook_rules(script).unwrap();
    let mut run = Run::new_with_plugins(&p, &code, 42, 0, Arc::new(reg)).unwrap();
    run.advance(20).unwrap();

    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(run.plugin_state("test.dormant").is_none());
    assert!(run.plugin_state("test.ocean").is_none());
    assert!(run.native_water_field().is_none());
    let mut lights = Vec::new();
    run.collect_plugin_lights(&mut lights);
    assert!(lights.is_empty());

    // Empty `native_states` must not leak into serialized State JSON.
    let state_json = serde_json::to_string(&run.state).unwrap();
    assert!(
        !state_json.contains("nativeStates"),
        "dormant plugins leaked nativeStates into JSON"
    );
}

#[test]
fn direct_water_field_buoyancy_lifts_dynamic_body_and_drifts_with_current() {
    let script = "return { step() { return {} } }";
    let code = cook_rules(script).unwrap();

    // Baseline WITHOUT ocean plugin: sphere at y=3.0 falls under gravity.
    let p_dry = base_scripted_project(script);
    let mut run_dry = Run::new_with_plugins(&p_dry, &code, 13, 0, Arc::new(PluginRegistry::new())).unwrap();
    run_dry.advance(45).unwrap();
    let dry_pos = run_dry.state.play.as_ref().unwrap().physics.pose("buoy").unwrap().translation;
    assert!(
        dry_pos[1] < 1.0,
        "without WaterField, buoy should fall near ground, got y={}",
        dry_pos[1]
    );
    assert!(dry_pos[0].abs() < 1e-4, "without current, x should stay 0, got {}", dry_pos[0]);

    // WITH TestOceanPlugin at baseHeight=5.0, currentX=2.0: sphere at y=3.0 (buoyancy=2.0) rises & drifts +X!
    let mut reg = PluginRegistry::new();
    reg.register(TestOceanPlugin::new()).unwrap();
    let mut p_wet = base_scripted_project(script);
    p_wet.game.plugin_configs.insert(
        "test.ocean".into(),
        json!({ "baseHeight": 5.0, "waveAmp": 0.1, "currentX": 2.0 }),
    );
    let mut run_wet = Run::new_with_plugins(&p_wet, &code, 13, 0, Arc::new(reg)).unwrap();
    assert!(run_wet.native_water_field().is_some());

    let mut lights = Vec::new();
    run_wet.collect_plugin_lights(&mut lights);
    assert_eq!(lights.len(), 1);
    assert_eq!(lights[0].id, 7);

    run_wet.advance(45).unwrap();
    let wet_pos = run_wet.state.play.as_ref().unwrap().physics.pose("buoy").unwrap().translation;
    assert!(
        wet_pos[1] > 4.2,
        "buoy should rise toward water surface at y=5.0 via direct WaterField, got y={}",
        wet_pos[1]
    );
    assert!(
        wet_pos[0] > 0.3,
        "buoy should drift in +X due to WaterField current, got x={}",
        wet_pos[0]
    );

    // Direct standalone Physics::step_at_with_water also applies WaterField buoyancy with zero clone.
    let mut phys = crate::Physics::new(Default::default()).unwrap();
    phys.insert(
        "ball",
        &Body {
            kind: BodyKind::Dynamic,
            shape: Shape::Sphere { radius: 0.5 },
            buoyancy: 2.0,
            can_sleep: false,
            ..Default::default()
        },
        [0.0, 2.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    )
    .unwrap();
    let ocean = TestOceanState {
        base_height: 5.0,
        wave_amp: 0.0,
        current_x: 1.0,
        storm_level: 0,
        pre_ticks: 0,
        anim_ticks: 0,
        post_ticks: 0,
        phase: 0.0,
        seed: 1,
        fail_pre_at: 0,
        fail_post_at: 0,
    };
    let terrain = Terrain::default();
    for tick in 1..=30 {
        phys.step_at_with_water(&terrain, -1.0, tick, Some(&ocean)).unwrap();
    }
    let pos = phys.pose("ball").unwrap().translation;
    assert!(pos[1] > 2.5, "direct step_at_with_water must lift submerged body, got {pos:?}");
    assert!(pos[0] > 0.1, "direct step_at_with_water must apply flow drag, got {pos:?}");
}

#[test]
fn plugin_states_snapshot_restore_seek_and_replay_digest_parity() {
    let mut reg = PluginRegistry::new();
    reg.register(TestOceanPlugin::new()).unwrap();
    reg.register(TestDependentPlugin::new()).unwrap();
    let reg = Arc::new(reg);

    let world_src = r#"
        return {
            step(f) {
                const ocean = f.plugin("test.ocean")
                const sample = ocean.sampleHeight({ point: [0, 0, 0] })
                if (f.tick === 10) ocean.setStorm("s10", { level: 3 })
                if (f.tick === 125) ocean.setStorm("s125", { level: 7 })
                return {
                    state: {
                        tick: f.tick,
                        storm: sample.stormLevel,
                        height: Math.round(sample.height * 1000) / 1000,
                        lastCmd: f.results.s10?.stormLevel ?? f.results.s125?.stormLevel ?? null
                    }
                }
            }
        }
    "#;
    let mut p = sdk_project(world_src, None);
    p.game
        .plugin_configs
        .insert("test.ocean".into(), json!({ "baseHeight": 4.5, "waveAmp": 0.2 }));
    p.game
        .plugin_configs
        .insert("test.dependent".into(), json!({}));

    let code = cook_rules(&sdk::link(&p, world_src).unwrap()).unwrap();
    let mut run = Run::new_with_plugins(&p, &code, 99, 0, reg.clone()).unwrap();

    // Advance past SNAP_INTERVAL (120) so checkpoint cache holds cloned PluginStates.
    run.advance(135).unwrap();
    let digest_135 = run.state.digest();
    let rec_135 = run.recording();

    // Verify PluginStates snapshot_map & atomic restore_from_snapshots.
    let mut states_copy = run.state.play.as_ref().unwrap().native_states.clone();
    let snap_135 = states_copy.snapshot_map();
    let ocean_mut = states_copy.get_mut::<TestOceanState>("test.ocean").unwrap();
    ocean_mut.storm_level = 999;
    assert_ne!(states_copy, run.state.play.as_ref().unwrap().native_states);

    // Invalid restore length fails atomically without mutating states_copy.
    let mut bad_snap = snap_135.clone();
    bad_snap.insert("test.ocean".into(), vec![1, 2, 3]);
    assert!(states_copy.restore_from_snapshots(&bad_snap).is_err());
    assert_eq!(
        states_copy.get::<TestOceanState>("test.ocean").unwrap().storm_level,
        999
    );

    // Valid restore restores exact equality and digest.
    states_copy.restore_from_snapshots(&snap_135).unwrap();
    assert_eq!(states_copy, run.state.play.as_ref().unwrap().native_states);

    // Serde JSON roundtrip preserves equality and State::digest().
    let json_text = serde_json::to_string(&run.state).unwrap();
    let decoded: crate::State = serde_json::from_str(&json_text).unwrap();
    assert_eq!(decoded, run.state);
    assert_eq!(decoded.digest(), digest_135);

    // Seek backwards across SNAP_INTERVAL and re-advance: BLAKE3 digest must match bit-for-bit!
    run.seek(50).unwrap();
    assert_eq!(
        run.plugin_state("test.ocean")
            .unwrap()
            .as_any()
            .downcast_ref::<TestOceanState>()
            .unwrap()
            .storm_level,
        3
    );
    run.advance(85).unwrap();
    assert_eq!(run.state.digest(), digest_135);

    // Seek all the way back to tick 0 and re-advance: BLAKE3 digest must match bit-for-bit!
    run.seek(0).unwrap();
    assert_eq!(
        run.plugin_state("test.ocean")
            .unwrap()
            .as_any()
            .downcast_ref::<TestOceanState>()
            .unwrap()
            .storm_level,
        0
    );
    run.advance(135).unwrap();
    assert_eq!(run.state.digest(), digest_135);

    // Restore recording onto a fresh Run with same plugin registry: exact parity!
    let mut replay = Run::new_with_plugins(&p, &code, 99, 0, reg).unwrap();
    replay.restore(&rec_135).unwrap();
    assert_eq!(replay.state.digest(), digest_135);
    assert_eq!(replay.recording(), rec_135);
}

#[test]
fn tick_poses_detach_only_on_write_and_accept_plain_maps() {
    fn read(poses: &PoseMap) -> f32 { poses["a"].seconds }
    fn write(poses: &mut PoseMap) { poses.get_mut("a").unwrap().seconds += 1.; }
    fn edit(poses: &mut dyn TickPoses) {
        assert_eq!(read(poses), 0.);
        write(poses);
        assert_eq!(poses["a"].seconds, 1.);
    }
    let mut plain = BTreeMap::from([("a".to_owned(), crate::arcade::Presentation::default())]);
    let mut live = crate::Shared::from(plain.clone());
    let saved = live.clone();
    let view: &mut dyn TickPoses = &mut live;
    assert_eq!(read(view), 0.);
    assert!(live.shares(&saved));
    edit(&mut plain);
    edit(&mut live);
    assert_eq!(*live, plain);
    assert_eq!(read(&saved), 0.);
}

#[test]
fn psychoscript_plugin_queries_commands_behaviors_and_atomic_rollback() {
    let mut reg = PluginRegistry::new();
    reg.register(TestOceanPlugin::new()).unwrap();
    let reg = Arc::new(reg);

    // 1. World step `f.plugin(...)` + Behavior `c.plugin(...)` query & command execution.
    let world_src = r#"
        return {
            step(f) {
                const ocean = f.plugin("test.ocean")
                const h1 = ocean.sampleHeight({ point: [1, 0, 0] })
                const h2 = ocean.methods.sampleHeight({ point: [1, 0, 0] })
                if (h1.height !== h2.height) throw new Error("mismatch")
                if (f.tick === 1) ocean.setStorm("wcmd", { level: 4 })
                return {
                    state: {
                        storm: h1.stormLevel,
                        preTicks: h1.preTicks,
                        mailbox: f.results.wcmd ?? null
                    }
                }
            }
        }
    "#;
    let beh_src = r#"
        return {
            onTick(c) {
                const ocean = c.plugin("test.ocean")
                const sample = ocean.sampleHeight({ point: [0, 0, 0] })
                c.state.height = Math.round(sample.height * 100) / 100
                c.state.storm = sample.stormLevel
                if (c.results.bcmd) c.state.cmdStorm = c.results.bcmd.stormLevel
                if (c.tick === 2) ocean.setStorm("bcmd", { level: 6 })
            }
        }
    "#;
    let mut p = sdk_project(world_src, Some((beh_src, vec!["test.ocean"])));
    p.game
        .plugin_configs
        .insert("test.ocean".into(), json!({ "baseHeight": 3.0, "waveAmp": 0.0 }));

    let code = cook_rules(&sdk::link(&p, world_src).unwrap()).unwrap();
    let mut run = Run::new_with_plugins(&p, &code, 5, 0, reg.clone()).unwrap();

    // Tick 1: world queues setStorm(4). Query sees pre-commit stormLevel=0, command runs at commit.
    let before = run.state.play.as_ref().unwrap().poses.clone();
    run.step().unwrap();
    let play1 = run.state.play.as_ref().unwrap();
    assert!(play1.previous.shares(&before), "a plugin-only command copied the actor snapshot");
    assert_eq!(play1.state["storm"], 0);
    assert_eq!(play1.state["mailbox"], Value::Null);
    assert_eq!(
        run.plugin_state("test.ocean")
            .unwrap()
            .as_any()
            .downcast_ref::<TestOceanState>()
            .unwrap()
            .storm_level,
        4
    );

    // Tick 2: world mailbox receives wcmd result {stormLevel:4, tick:1}; behavior sees storm=4 and queues setStorm(6).
    run.step().unwrap();
    let play2 = run.state.play.as_ref().unwrap();
    assert_eq!(play2.state["storm"], 4);
    assert_eq!(play2.state["mailbox"], json!({ "stormLevel": 4, "tick": 1 }));
    assert_eq!(
        run.plugin_state("test.ocean")
            .unwrap()
            .as_any()
            .downcast_ref::<TestOceanState>()
            .unwrap()
            .storm_level,
        6
    );

    // Tick 3: behavior mailbox receives bcmd result {stormLevel:6, tick:2}; light lumens reflect storm=6.
    run.step().unwrap();
    let sailor_state = &run.state.play.as_ref().unwrap().sdk.as_ref().unwrap().members["buoy"]
        .bindings["s"]
        .state;
    assert_eq!(sailor_state["storm"], 6);
    assert_eq!(sailor_state["cmdStorm"], 6);
    let mut lights = Vec::new();
    run.collect_plugin_lights(&mut lights);
    assert!((lights[0].lumens - (120.0 + 40.0 * 6.0)).abs() < 1e-4);

    // 2. Atomic rollback on failing plugin command (even after an earlier command in the same tick mutated state!).
    let rollback_src = r#"
        return {
            step(f) {
                const ocean = f.plugin("test.ocean")
                if (f.tick === 1) {
                    ocean.setStorm("ok", { level: 2 })
                } else if (f.tick === 2) {
                    ocean.setStorm("first", { level: 9 })
                    ocean.setStorm("second", { level: 1, fail: true })
                }
                return { state: { tick: f.tick } }
            }
        }
    "#;
    let mut p_rb = sdk_project(rollback_src, None);
    p_rb.game
        .plugin_configs
        .insert("test.ocean".into(), json!({ "baseHeight": 3.0 }));
    let code_rb = cook_rules(&sdk::link(&p_rb, rollback_src).unwrap()).unwrap();
    let mut run_rb = Run::new_with_plugins(&p_rb, &code_rb, 5, 0, reg.clone()).unwrap();
    run_rb.step().unwrap();
    let digest_t1 = run_rb.state.digest();
    assert_eq!(
        run_rb
            .plugin_state("test.ocean")
            .unwrap()
            .as_any()
            .downcast_ref::<TestOceanState>()
            .unwrap()
            .storm_level,
        2
    );
    let err = run_rb.step().unwrap_err();
    assert!(err.contains("storm command rejected"), "got: {err}");
    // Committed state, digest, and plugin state MUST remain untouched at tick 1 (level=2, NOT 9!).
    assert_eq!(run_rb.state.tick, 1);
    assert_eq!(run_rb.state.digest(), digest_t1);
    assert_eq!(
        run_rb
            .plugin_state("test.ocean")
            .unwrap()
            .as_any()
            .downcast_ref::<TestOceanState>()
            .unwrap()
            .storm_level,
        2
    );

    // 3. Querying a command method is rejected even if script tries to catch it.
    let bad_query_src = r#"
        return {
            step(f) {
                try { f.plugin("test.ocean").query("setStorm", { level: 2 }) } catch (e) {}
                return {}
            }
        }
    "#;
    let mut p_bq = sdk_project(bad_query_src, None);
    p_bq.game.plugin_configs.insert("test.ocean".into(), json!({}));
    let code_bq = cook_rules(&sdk::link(&p_bq, bad_query_src).unwrap()).unwrap();
    let mut run_bq = Run::new_with_plugins(&p_bq, &code_bq, 5, 0, reg.clone()).unwrap();
    let err_bq = run_bq.step().unwrap_err();
    assert!(err_bq.contains("is a command"), "got: {err_bq}");

    // 4. Behavior without declared plugin access cannot invoke `c.plugin("test.ocean")`.
    let undeclared_beh = r#"
        return {
            onTick(c) {
                c.scene({ type: "nativePlugin", plugin: "test.ocean", method: "sampleHeight", args: { point: [0,0,0] } })
            }
        }
    "#;
    let mut p_un = sdk_project("return { step() { return {} } }", Some((undeclared_beh, vec![])));
    p_un.game.plugin_configs.insert("test.ocean".into(), json!({}));
    let code_un = cook_rules(&sdk::link(&p_un, "return { step() { return {} } }").unwrap()).unwrap();
    let mut run_un = Run::new_with_plugins(&p_un, &code_un, 5, 0, reg).unwrap();
    let err_un = run_un.step().unwrap_err();
    assert!(err_un.contains("undeclared plugin test.ocean"), "got: {err_un}");
}

#[test]
fn atomic_rollback_on_plugin_tick_hook_error() {
    let mut reg = PluginRegistry::new();
    reg.register(TestOceanPlugin::new()).unwrap();
    let reg = Arc::new(reg);

    let script = "return { step(f) { return { state: { t: f.tick } } } }";
    let code = cook_rules(script).unwrap();

    // Fault during pre_physics at tick 3 leaves tick 2 committed state intact.
    let mut p = base_scripted_project(script);
    p.game
        .plugin_configs
        .insert("test.ocean".into(), json!({ "failPreAt": 3 }));
    let mut run = Run::new_with_plugins(&p, &code, 1, 0, reg.clone()).unwrap();
    run.advance(2).unwrap();
    let digest_2 = run.state.digest();
    let err = run.step().unwrap_err();
    assert!(err.contains("simulated ocean pre_physics fault"), "got: {err}");
    assert_eq!(run.state.tick, 2);
    assert_eq!(run.state.digest(), digest_2);

    // Fault during post_physics at tick 2 leaves tick 1 committed state intact (even after pre_physics + physics ran!).
    let mut p2 = base_scripted_project(script);
    p2.game
        .plugin_configs
        .insert("test.ocean".into(), json!({ "failPostAt": 2 }));
    let mut run2 = Run::new_with_plugins(&p2, &code, 1, 0, reg).unwrap();
    run2.step().unwrap();
    let digest_1 = run2.state.digest();
    let err2 = run2.step().unwrap_err();
    assert!(err2.contains("simulated ocean post_physics fault"), "got: {err2}");
    assert_eq!(run2.state.tick, 1);
    assert_eq!(run2.state.digest(), digest_1);
    assert_eq!(
        run2.plugin_state("test.ocean")
            .unwrap()
            .as_any()
            .downcast_ref::<TestOceanState>()
            .unwrap()
            .pre_ticks,
        1
    );
}

#[test]
fn level_transition_calls_native_plugin_carry() {
    let mut reg = PluginRegistry::new();
    reg.register(TestOceanPlugin::new()).unwrap();
    let reg = Arc::new(reg);

    let world_src = r#"
        return {
            step(f) {
                const ocean = f.plugin("test.ocean")
                const h = ocean.sampleHeight({ point: [0, 0, 0] })
                if (f.tick === 1) {
                    ocean.setStorm("s1", { level: 5 })
                    return { level: { to: "harbor", carry: { entities: ["buoy"], extensions: ["test.ocean"] } } }
                }
                if (f.tick === 4) {
                    return { level: { to: "entry", carry: { entities: ["buoy"] } } }
                }
                return { state: { storm: h.stormLevel } }
            }
        }
    "#;
    let mut p = sdk_project(world_src, None);
    p.game
        .plugin_configs
        .insert("test.ocean".into(), json!({ "baseHeight": 3.0 }));
    p.game.play.as_mut().unwrap().levels = Some(
        serde_json::from_value(json!({
            "version": 1,
            "initial": "entry",
            "shared": ["camera", "buoy"],
            "leadTicks": 2,
            "scenes": { "entry": {}, "harbor": {} }
        }))
        .unwrap(),
    );

    let code = cook_rules(&sdk::link(&p, world_src).unwrap()).unwrap();
    let mut run = Run::new_with_plugins(&p, &code, 17, 0, reg).unwrap();

    // Tick 1 requests harbor with leadTicks=2 -> arrives at tick 3 carrying storm_level=5.
    run.advance(3).unwrap();
    assert_eq!(run.active_level().unwrap().id, "harbor");
    assert_eq!(
        run.plugin_state("test.ocean")
            .unwrap()
            .as_any()
            .downcast_ref::<TestOceanState>()
            .unwrap()
            .storm_level,
        5
    );

    // Tick 4 requests entry WITHOUT carrying "test.ocean" -> arrives at tick 6 with fresh storm_level=0.
    run.advance(3).unwrap();
    assert_eq!(run.active_level().unwrap().id, "entry");
    assert_eq!(
        run.plugin_state("test.ocean")
            .unwrap()
            .as_any()
            .downcast_ref::<TestOceanState>()
            .unwrap()
            .storm_level,
        0
    );
}

#[test]
fn schema_fingerprinting_validation_and_typescript_declarations() {
    let script = "return { step() { return {} } }";
    let p_base = base_scripted_project(script);
    let id_base = p_base.simulation_id();

    // Adding plugin_configs changes simulation_id.
    let mut p_cfg = p_base.clone();
    p_cfg
        .game
        .plugin_configs
        .insert("test.ocean".into(), json!({ "baseHeight": 4.0 }));
    let id_cfg = p_cfg.simulation_id();
    assert_ne!(id_base, id_cfg);

    // Changing plugin_configs value changes simulation_id.
    let mut p_cfg2 = p_cfg.clone();
    p_cfg2
        .game
        .plugin_configs
        .insert("test.ocean".into(), json!({ "baseHeight": 6.0 }));
    assert_ne!(id_cfg, p_cfg2.simulation_id());

    // Adding entity plugin_data changes simulation_id.
    let mut p_data = p_base.clone();
    p_data.scene.entities[1]
        .components
        .plugin_data
        .insert("test.ocean".into(), json!({ "buoyancy": 1.5 }));
    assert_ne!(id_base, p_data.simulation_id());

    // Invalid plugin_configs key fails Project::validate().
    let mut p_bad = p_base.clone();
    p_bad
        .game
        .plugin_configs
        .insert("bad plugin id!".into(), json!({}));
    let err = p_bad.validate().unwrap_err();
    assert!(err.contains("plugin.id"), "got: {err}");

    // Invalid entity plugin_data key fails Project::validate().
    let mut p_bad_data = p_base.clone();
    p_bad_data.scene.entities[1]
        .components
        .plugin_data
        .insert("$invalid".into(), json!({}));
    let err_data = p_bad_data.validate().unwrap_err();
    assert!(err_data.contains("plugin.data_id"), "got: {err_data}");

    // TypeScript declarations generation & dependency validation via validate_with_plugins.
    let mut reg = PluginRegistry::new();
    assert_eq!(typescript_declarations(&reg), "");
    reg.register(TestOceanPlugin::new()).unwrap();
    reg.register(TestDependentPlugin::new()).unwrap();

    let mut p_missing_dep = p_base.clone();
    p_missing_dep
        .game
        .plugin_configs
        .insert("test.dependent".into(), json!({}));
    let err_dep = p_missing_dep.validate_with_plugins(&reg).unwrap_err();
    assert!(err_dep.contains("plugin.dependency"), "got: {err_dep}");
    p_missing_dep
        .game
        .plugin_configs
        .insert("test.ocean".into(), json!({}));
    p_missing_dep.validate_with_plugins(&reg).unwrap();

    let dts = typescript_declarations(&reg);
    assert!(dts.contains("interface GameplayCalls"), "{dts}");
    assert!(dts.contains("plugin(id: \"test.ocean\")"), "{dts}");
    assert!(dts.contains("sampleHeight(args: { point: [number, number, number] }): { height: number; preTicks: number; stormLevel: number };"), "{dts}");
    assert!(dts.contains("setStorm(key: string, args: { fail?: boolean; level: number }): void;"), "{dts}");
    assert!(dts.contains("query(method: \"sampleHeight\""), "{dts}");
    assert!(dts.contains("command(key: string, method: \"setStorm\""), "{dts}");
    assert!(dts.contains("type TestOceanHullData = { buoyancy: number; label?: string };"), "{dts}");
}

#[test]
fn optional_dependencies_is_active_validate_project_and_water_fallback() {
    use services::WaterField;
    // 1. Optional dependency orders after dependency when registered, but does not fail when absent.
    struct OptDepPlugin {
        id: PluginId,
        opt_deps: &'static [PluginId],
    }
    impl SimPlugin for OptDepPlugin {
        fn id(&self) -> PluginId {
            self.id
        }
        fn optional_dependencies(&self) -> &'static [PluginId] {
            self.opt_deps
        }
        fn init(&self, _ctx: &InitCtx<'_>) -> Result<Box<dyn PluginState>> {
            Ok(Box::new(DummyState))
        }
    }

    let mut reg_alone = PluginRegistry::new();
    reg_alone
        .register(OptDepPlugin {
            id: "test.opt_ocean",
            opt_deps: &["test.atmosphere"],
        })
        .unwrap();
    assert_eq!(reg_alone.ids(), &["test.opt_ocean"]);
    assert!(reg_alone.validate_enabled(["test.opt_ocean"]).is_ok());

    let mut reg_both = PluginRegistry::new();
    // Register ocean BEFORE atmosphere: optional_dependencies still orders atmosphere first.
    reg_both
        .register(OptDepPlugin {
            id: "test.opt_ocean",
            opt_deps: &["test.atmosphere"],
        })
        .unwrap();
    reg_both
        .register(OptDepPlugin {
            id: "test.atmosphere",
            opt_deps: &[],
        })
        .unwrap();
    assert_eq!(reg_both.ids(), &["test.atmosphere", "test.opt_ocean"]);
    // Still validates when only ocean is enabled (atmosphere absent from pluginConfigs).
    assert!(reg_both.validate_enabled(["test.opt_ocean"]).is_ok());

    // Optional dependency cycle is still rejected and rolled back.
    let mut reg_cyc = PluginRegistry::new();
    reg_cyc
        .register(OptDepPlugin {
            id: "opt.a",
            opt_deps: &["opt.b"],
        })
        .unwrap();
    let err = reg_cyc
        .register(OptDepPlugin {
            id: "opt.b",
            opt_deps: &["opt.a"],
        })
        .unwrap_err();
    assert!(err.contains("cyclic"), "got: {err}");
    assert!(reg_cyc.get("opt.b").is_none());

    // 2. Custom `is_active`, `validate_project`, and `build_static_water_field`.
    #[derive(Clone)]
    struct StaticWaterField(f32);
    impl services::WaterField for StaticWaterField {
        fn sample(&self, _point: Vec3, _seconds: f32) -> Option<services::WaterSurfaceSample> {
            Some(services::WaterSurfaceSample {
                height: self.0,
                normal: Vec3::Y,
                density: 1.0,
                drag: 2.5,
                kind: 1,
                ..Default::default()
            })
        }
    }
    struct LegacyWaterPlugin;
    impl SimPlugin for LegacyWaterPlugin {
        fn id(&self) -> PluginId {
            "test.legacy_water"
        }
        fn is_active(&self, project: &Project) -> bool {
            project.game.plugin_configs.contains_key(self.id())
                || project.game.terrain().water != crate::Water::Dry
        }
        fn validate_project(&self, project: &Project) -> Vec<crate::Issue> {
            if project.game.environment.water_y > 500.0 {
                vec![crate::Issue {
                    rule: "test.water_height".into(),
                    path: "game.environment.waterY".into(),
                    message: "waterY too high".into(),
                }]
            } else {
                Vec::new()
            }
        }
        fn build_static_water_field(
            &self,
            project: &Project,
            _physics: Option<&crate::Physics>,
        ) -> Option<Box<dyn services::WaterField>> {
            Some(Box::new(StaticWaterField(project.game.environment.water_y + 1.5)))
        }
        fn init(&self, ctx: &InitCtx<'_>) -> Result<Box<dyn PluginState>> {
            assert!(ctx.config.is_null());
            Ok(Box::new(DummyState))
        }
    }

    let mut reg_legacy = PluginRegistry::new();
    reg_legacy.register(LegacyWaterPlugin).unwrap();
    let script = "return { step() { return {} } }";
    let code = cook_rules(script).unwrap();

    // Dry terrain and no plugin_configs -> dormant!
    let p_dry = base_scripted_project(script);
    assert!(reg_legacy.build_static_water_field(&p_dry, None).is_none());
    let run_dry = Run::new_with_plugins(&p_dry, &code, 1, 0, Arc::new(reg_legacy.clone())).unwrap();
    assert!(run_dry.plugin_state("test.legacy_water").is_none());

    // Sea terrain without plugin_configs -> active with Null config!
    let mut p_sea = base_scripted_project(script);
    p_sea.game.terrain.as_mut().unwrap().water = crate::Water::Sea;
    p_sea.game.environment.water_y = 2.0;
    let static_field = reg_legacy.build_static_water_field(&p_sea, None).unwrap();
    assert_eq!(static_field.rest_height(0.0, 0.0), Some(3.5));
    let run_sea = Run::new_with_plugins(&p_sea, &code, 1, 0, Arc::new(reg_legacy.clone())).unwrap();
    assert!(run_sea.plugin_state("test.legacy_water").is_some());

    // validate_project issues surfaced by Project::issues_with_plugins & Run::new_with_plugins.
    let mut p_bad = p_sea.clone();
    p_bad.game.environment.water_y = 999.0;
    let issues = p_bad.issues_with_plugins(&reg_legacy);
    assert!(issues.iter().any(|i| i.rule == "test.water_height"));
    let err = Run::new_with_plugins(&p_bad, &code, 1, 0, Arc::new(reg_legacy)).err().unwrap();
    assert!(err.contains("test.water_height"), "got: {err}");

    // 3. TerrainWaterFallback & TerrainWaterRef match legacy Dry, Sea, and River behavior.
    let dry_t = Terrain {
        water: crate::Water::Dry,
        ..Terrain::default()
    };
    let dry_fb = services::TerrainWaterFallback {
        terrain: dry_t.clone(),
        water_y: 1.0,
    };
    assert!(dry_fb.sample(Vec3::ZERO, 0.0).is_none());
    assert!(dry_fb.rest_height(0.0, 0.0).is_none());
    assert_eq!(dry_fb.bank(0.0, 0.0), 1000.0);
    assert_eq!(dry_fb.sand_fraction(0.0, 0.0, 1.0, 0.5), 0.0);

    let sea_t = Terrain {
        form: crate::Landform::Island,
        water: crate::Water::Sea,
        ..Terrain::default()
    };
    let sea_fb = services::TerrainWaterFallback {
        terrain: sea_t.clone(),
        water_y: -0.5,
    };
    let sea_ref = services::TerrainWaterRef {
        terrain: &sea_t,
        water_y: -0.5,
    };
    let s = sea_fb.sample(Vec3::new(10.0, 0.0, 10.0), 0.0).unwrap();
    assert_eq!(s.height, -0.5);
    assert_eq!(s.kind, 1);
    assert!(!s.is_waterfall);
    assert_eq!(s.density, 1.0);
    assert_eq!(s.drag, 2.5);
    assert_eq!(sea_fb.rest_height(10.0, 10.0), Some(-0.5));
    assert_eq!(sea_fb.rest_height(10.0, 10.0), sea_ref.rest_height(10.0, 10.0));
    assert_eq!(sea_fb.bank(10.0, 10.0), sea_t.bank(10.0, 10.0, -0.5));
    assert_eq!(sea_fb.bank(10.0, 10.0), sea_ref.bank(10.0, 10.0));
    assert!(sea_fb.sand_fraction(10.0, 10.0, -0.3, 0.5) > 0.0);
    assert_eq!(
        sea_fb.sand_fraction(10.0, 10.0, -0.3, 0.5),
        sea_ref.sand_fraction(10.0, 10.0, -0.3, 0.5)
    );

    let valley_t = Terrain::valley();
    let river_fb = services::TerrainWaterFallback {
        terrain: valley_t.clone(),
        water_y: -1.1,
    };
    let river_ref = services::TerrainWaterRef {
        terrain: &valley_t,
        water_y: -1.1,
    };
    let rx = crate::terrain::stream(0.0);
    let rs = river_fb.sample(Vec3::new(rx, 0.0, 0.0), 0.0).unwrap();
    assert_eq!(rs.kind, 3);
    assert_eq!(rs.height, -1.1);
    assert!(river_fb.sample(Vec3::new(0.0, 0.0, 0.0), 0.0).is_none());
    assert_eq!(river_fb.rest_height(rx, 0.0), Some(-1.1));
    assert_eq!(river_fb.rest_height(0.0, 0.0), None);
    assert_eq!(river_fb.bank(rx, 0.0), valley_t.bank(rx, 0.0, -1.1));
    assert_eq!(river_fb.bank(rx, 0.0), river_ref.bank(rx, 0.0));
    assert_eq!(river_fb.sand_fraction(rx, 0.0, -1.0, 0.5), 0.0);
    assert_eq!(river_ref.sand_fraction(rx, 0.0, -1.0, 0.5), 0.0);

    // static_water_field falls back cleanly to TerrainWaterFallback when no ocean plugin is registered globally.
    let fallback_field = services::static_water_field(&p_sea, None);
    assert_eq!(fallback_field.rest_height(0.0, 0.0), Some(2.0));
}

#[test]
fn water_queries_reach_a_pool_below_a_deck_and_skip_dry_ground() {
    let script = r#"
        return {
            step(f) {
                const at=(x,y)=>({ type: "water", point: [x, y, 0] })
                return {
                    state: f.hits.pool !== undefined ? { pool: f.hits.pool, beside: f.hits.beside, above: f.hits.above } : {},
                    queries: { pool: at(0,-1), beside: at(20,-1), above: at(20,4) }
                }
            }
        }
    "#;
    let code = cook_rules(script).unwrap();

    // On a Void level with a static deck over x=20, water queries reach the pool
    // both through the opening and under the deck with no height-field floor.
    let mut p = base_scripted_project(script);
    p.game.environment.water_y = 0.;
    p.game.terrain = Some(Terrain {
        form: crate::Landform::Void,
        water: crate::Water::Sea,
        ..Default::default()
    });
    p.scene.entities.push(crate::Entity {
        id: "deck".into(),
        name: "Deck".into(),
        parent: None,
        tags: vec![],
        components: crate::Components {
            transform: crate::Transform::at(20., 3., 0.),
            body: Some(Body {
                kind: BodyKind::Static,
                shape: Shape::Box { half_extents: [10., 0.25, 10.] },
                ..Default::default()
            }),
            ..Default::default()
        },
    });
    let mut run = Run::new_with_plugins(&p, &code, 7, 0, Arc::new(PluginRegistry::new())).unwrap();
    run.advance(2).unwrap();
    let state = &run.state.play.as_ref().unwrap().state;
    for at in ["pool", "beside"] {
        assert_eq!(state[at]["depth"].as_f64(), Some(1.), "{at} {state:?}");
        assert_eq!(state[at]["waterDepth"], json!(null));
    }
    assert_eq!(state["above"]["depth"].as_f64(), Some(0.), "{state:?}");

    // On dry height-field ground above water_y, water queries return null.
    let mut dry = base_scripted_project(script);
    dry.game.environment.water_y = 0.;
    dry.game.terrain = Some(Terrain {
        form: crate::Landform::Flat,
        elevation: 3.,
        water: crate::Water::Sea,
        ..Default::default()
    });
    let mut run = Run::new_with_plugins(&dry, &code, 7, 0, Arc::new(PluginRegistry::new())).unwrap();
    run.advance(2).unwrap();
    let state = &run.state.play.as_ref().unwrap().state;
    assert_eq!(state["above"], json!(null), "{state:?}");
}

#[test]
fn water_field_waterfall_applies_drag_without_buoyancy_and_script_query_shape() {
    use services::{WaterField, WaterSurfaceSample};

    struct WaterfallField;
    impl WaterField for WaterfallField {
        fn sample(&self, point: Vec3, _seconds: f32) -> Option<WaterSurfaceSample> {
            (point.y <= 5.0 && point.y >= 0.0).then_some(WaterSurfaceSample {
                height: 5.0,
                normal: Vec3::Z,
                velocity: Vec3::new(1.5, -4.0, 0.0),
                foam: 0.75,
                wake: 0.0,
                edge: 1.0,
                density: 1.0,
                drag: 3.0,
                is_waterfall: true,
                kind: 4,
            })
        }
        fn waterfall(
            &self,
            point: Vec3,
            _owner: Option<&str>,
            _deck_pose: Option<&dyn Fn(&str) -> Option<(Vec3, glam::Quat)>>,
        ) -> Option<WaterSurfaceSample> {
            self.sample(point, 0.0)
        }
    }

    let terrain = Terrain {
        form: crate::Landform::Void,
        ..Terrain::default()
    };
    let mut phys = crate::Physics::new(Default::default()).unwrap();
    phys.insert(
        "drop",
        &Body {
            kind: BodyKind::Dynamic,
            shape: Shape::Sphere { radius: 0.5 },
            buoyancy: 3.0,
            can_sleep: false,
            ..Default::default()
        },
        [0.0, 3.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    )
    .unwrap();
    for tick in 1..=10 {
        phys.step_at_with_water(&terrain, -10.0, tick, Some(&WaterfallField))
            .unwrap();
    }
    let pose = phys.pose("drop").unwrap();
    assert!(
        pose.velocity[1] < -1.0,
        "waterfall must not apply upward buoyancy, got vy={}",
        pose.velocity[1]
    );
    assert!(
        pose.velocity[0] > 0.2,
        "waterfall must impart horizontal flow drag, got vx={}",
        pose.velocity[0]
    );

    // Script {type:"water", point} query returns exact JSON contract and validates coordinates.
    let mut reg = PluginRegistry::new();
    reg.register(TestOceanPlugin::new()).unwrap();
    let script = r#"
        return {
            step(f) {
                return {
                    state: f.hits.bay ? { probe: f.hits.bay } : {},
                    queries: { bay: { type: "water", point: [0, 3, 0] } }
                }
            }
        }
    "#;
    let mut p = base_scripted_project(script);
    p.game.plugin_configs.insert(
        "test.ocean".into(),
        json!({ "baseHeight": 5.0, "waveAmp": 0.0, "currentX": 1.25 }),
    );
    let code = cook_rules(script).unwrap();
    let mut run = Run::new_with_plugins(&p, &code, 7, 0, Arc::new(reg)).unwrap();
    run.advance(2).unwrap();
    let probe = &run.state.play.as_ref().unwrap().state["probe"];
    for key in [
        "height",
        "normal",
        "velocity",
        "depth",
        "waterDepth",
        "foam",
        "wake",
        "edge",
        "kind",
        "submerged",
        "seconds",
    ] {
        assert!(probe.get(key).is_some(), "missing water query field {key}: {probe}");
    }
    assert_eq!(probe["submerged"], json!(true));
    assert_eq!(probe["kind"], json!("ocean"));
    assert!((probe["height"].as_f64().unwrap() - 5.0).abs() < 1e-4);
    assert!((probe["depth"].as_f64().unwrap() - 2.0).abs() < 1e-4);
    assert!((probe["velocity"][0].as_f64().unwrap() - 1.25).abs() < 1e-4);

    // Out-of-range point is rejected cleanly without mutating state.
    let bad_script = r#"return { step() { return { queries: { bad: { type: "water", point: [0, 0, 10001] } } } } }"#;
    let p_bad = base_scripted_project(bad_script);
    let bad_code = cook_rules(bad_script).unwrap();
    let mut bad_run = Run::new_with_plugins(&p_bad, &bad_code, 1, 0, Arc::new(PluginRegistry::new())).unwrap();
    let before = bad_run.state.digest();
    let err = bad_run.step().unwrap_err();
    assert!(err.contains("water"), "expected water validation error, got: {err}");
    assert_eq!(before, bad_run.state.digest());
}
