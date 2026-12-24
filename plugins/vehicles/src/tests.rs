//! Comprehensive unit test suite for `pe-vehicles`:
//! 1. Dormant activation, optional dependencies, and schema validation
//! 2. Suspension, swept/ray contacts, tire dynamics, electric acceleration & braking (`use.psy` / `cases.json`)
//! 3. Combustion engine, gearbox shifts, differential, neutral/reverse, arcade mode
//! 4. Modular parts: thrusters, hover cushions, wings/propwash, marine screws & rudders
//! 5. Native `WaterField` and `AtmosphereField` service coupling
//! 6. Ownership, handover, hold timeout, detach/activate, tune, fleet (>16 lifted cap)
//! 7. Composite mass frame & energy-conserving physical separation
//! 8. Canonical `PEVH` binary `snapshot`/`restore` bit-exact replay and `carry`
//! 9. Native authoring & cooker commands (`#[cfg(feature = "author")]`)

use crate::VehiclesPlugin;
#[cfg(feature = "author")]
use crate::schema::GroundComponent;
use crate::schema::{
    DriveComponent, MassComponent, PartsComponent, SurfaceGrip,
    VehicleComponent, VehiclesBudgets, VehiclesConfig, event_kind,
};
use crate::sim::VehiclesState;
use glam::Vec3;
use serde_json::{Value, json};
use std::any::Any;
use std::collections::BTreeMap;
use world::physics::{Body, BodyKind, Joint, JointKind, Shape};
use world::plugin::services::{AtmosphereField, AtmosphereSample, WaterField, WaterSurfaceSample};
use world::plugin::{InitCtx, PluginId, PluginRegistry, PluginState, QueryCtx, SimPlugin, TickCtx};
use world::{Entity, Landform, Physics, Project, Stage, Terrain, Water};

fn flat_terrain() -> Terrain {
    Terrain {
        form: Landform::Flat,
        water: Water::Dry,
        ..Default::default()
    }
}

fn void_terrain() -> Terrain {
    Terrain {
        form: Landform::Void,
        water: Water::Dry,
        ..Default::default()
    }
}

fn car_body(mass: f32) -> Body {
    Body {
        kind: BodyKind::Dynamic,
        shape: Shape::Box {
            half_extents: [0.88, 0.30, 1.90],
        },
        mass,
        can_sleep: false,
        ccd: true,
        ..Body::default()
    }
}

fn make_entity(id: &str, translation: [f32; 3], body: Body, plugin_data: BTreeMap<String, Value>) -> Entity {
    let mut components = world::Components::default();
    components.transform.translation = translation;
    components.body = Some(body);
    components.plugin_data = plugin_data;
    Entity {
        id: id.to_owned(),
        name: id.to_owned(),
        parent: None,
        tags: Vec::new(),
        components,
    }
}

fn make_project(terrain: Terrain, entities: Vec<Entity>, cfg: Option<VehiclesConfig>) -> Project {
    let mut p = world::fixtures::example();
    p.game.terrain = Some(terrain);
    p.game.environment.water_y = 0.0;
    p.scene.entities = entities;
    if let Some(c) = cfg {
        p.game
            .plugin_configs
            .insert("vehicles".to_string(), serde_json::to_value(c).unwrap());
    }
    p
}

struct Harness {
    stage: Stage,
    physics: Physics,
    poses: BTreeMap<String, world::arcade::Presentation>,
    registry: PluginRegistry,
    state: Box<dyn PluginState>,
    other_states: BTreeMap<PluginId, Box<dyn PluginState>>,
    tick: u32,
}

impl Harness {
    fn new(project: &Project, extra_plugins: Vec<(Box<dyn SimPlugin>, Box<dyn PluginState>)>) -> Self {
        let mut registry = PluginRegistry::new();
        let mut other_states = BTreeMap::new();
        for (plug, st) in extra_plugins {
            let id = plug.id();
            registry.register_arc(std::sync::Arc::from(plug)).unwrap();
            other_states.insert(id, st);
        }
        registry.register(VehiclesPlugin).unwrap();

        let stage = Stage::from_project_with_plugins(project, std::sync::Arc::new(registry.clone()));
        let mut physics = Physics::new(Default::default()).unwrap();
        for e in &project.scene.entities {
            if let Some(b) = &e.components.body {
                physics
                    .insert(
                        &e.id,
                        b,
                        e.components.transform.translation,
                        e.components.transform.rotation,
                    )
                    .unwrap();
            }
        }
        let cfg_val = project
            .game
            .plugin_configs
            .get("vehicles")
            .cloned()
            .unwrap_or(Value::Null);
        let ctx = InitCtx {
            project,
            config: &cfg_val,
            seed: 42,
        };
        let state = VehiclesPlugin.init(&ctx).unwrap();
        Self {
            stage,
            physics,
            poses: BTreeMap::new(),
            registry,
            state,
            other_states,
            tick: 0,
        }
    }

    fn command(&mut self, method: &str, args: Value) -> Value {
        let mut ctx = TickCtx {
            tick: self.tick + 1,
            dt: 1.0 / world::HZ as f32,
            seed: 42,
            stage: &self.stage,
            physics: &mut self.physics,
            poses: &mut self.poses,
            other_states: &self.other_states,
            registry: &self.registry,
        };
        VehiclesPlugin
            .script_command(self.state.as_mut(), method, &args, &mut ctx)
            .unwrap()
    }

    fn query(&self, method: &str, args: Value) -> Value {
        let mut states = BTreeMap::new();
        states.insert("vehicles", self.state.clone());
        let ctx = QueryCtx {
            tick: self.tick,
            seed: 42,
            stage: &self.stage,
            physics: &self.physics,
            poses: &self.poses,
            states: &states,
            registry: &self.registry,
        };
        VehiclesPlugin
            .script_query(self.state.as_ref(), method, &args, &ctx)
            .unwrap()
    }

    fn step_one(&mut self) {
        self.tick += 1;
        let dt = 1.0 / world::HZ as f32;
        {
            let mut ctx = TickCtx {
                tick: self.tick,
                dt,
                seed: 42,
                stage: &self.stage,
                physics: &mut self.physics,
                poses: &mut self.poses,
                other_states: &self.other_states,
                registry: &self.registry,
            };
            VehiclesPlugin
                .pre_physics(self.state.as_mut(), &mut ctx)
                .unwrap();
        }
        let water_field: Option<&dyn WaterField> = self.registry.iter().find_map(|p| {
            let st = self.other_states.get(p.id())?;
            p.water_field(st.as_ref())
        });
        self.physics
            .step_at_with_water(&self.stage.terrain, self.stage.water_y, self.tick, water_field)
            .unwrap();
        {
            let mut ctx = TickCtx {
                tick: self.tick,
                dt,
                seed: 42,
                stage: &self.stage,
                physics: &mut self.physics,
                poses: &mut self.poses,
                other_states: &self.other_states,
                registry: &self.registry,
            };
            VehiclesPlugin
                .post_physics(self.state.as_mut(), &mut ctx)
                .unwrap();
        }
    }

    fn step_n(&mut self, n: u32) {
        for _ in 0..n {
            self.step_one();
        }
    }
}

// --- Synthetic AtmosphereField & WaterField service mocks for coupling tests ---

#[derive(Clone)]
struct MockAtmoState {
    wind: Vec3,
    wetness: f32,
}

impl PluginState for MockAtmoState {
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
        Vec::new()
    }
    fn restore(&mut self, _bytes: &[u8]) -> world::Result<()> {
        Ok(())
    }
}

impl AtmosphereField for MockAtmoState {
    fn sample(&self, _point: Vec3, _seconds: f32) -> AtmosphereSample {
        AtmosphereSample {
            wind: self.wind,
            wetness: self.wetness,
            rain: self.wetness,
            ..Default::default()
        }
    }
}

struct MockAtmoPlugin;
impl SimPlugin for MockAtmoPlugin {
    fn id(&self) -> PluginId {
        "atmosphere"
    }
    fn init(&self, _ctx: &InitCtx<'_>) -> world::Result<Box<dyn PluginState>> {
        Ok(Box::new(MockAtmoState {
            wind: Vec3::ZERO,
            wetness: 0.0,
        }))
    }
    fn atmosphere_field<'a>(&self, state: &'a dyn PluginState) -> Option<&'a dyn AtmosphereField> {
        state
            .as_any()
            .downcast_ref::<MockAtmoState>()
            .map(|s| s as &dyn AtmosphereField)
    }
}

#[derive(Clone)]
struct MockWaterState {
    height: f32,
    velocity: Vec3,
    density: f32,
}

impl PluginState for MockWaterState {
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
        Vec::new()
    }
    fn restore(&mut self, _bytes: &[u8]) -> world::Result<()> {
        Ok(())
    }
}

impl WaterField for MockWaterState {
    fn sample(&self, _point: Vec3, _seconds: f32) -> Option<WaterSurfaceSample> {
        Some(WaterSurfaceSample {
            height: self.height,
            normal: Vec3::Y,
            velocity: self.velocity,
            density: self.density,
            drag: 2.5,
            kind: 1,
            ..Default::default()
        })
    }
}

struct MockWaterPlugin;
impl SimPlugin for MockWaterPlugin {
    fn id(&self) -> PluginId {
        "ocean"
    }
    fn init(&self, _ctx: &InitCtx<'_>) -> world::Result<Box<dyn PluginState>> {
        Ok(Box::new(MockWaterState {
            height: 0.0,
            velocity: Vec3::ZERO,
            density: 1.0,
        }))
    }
    fn water_field<'a>(&self, state: &'a dyn PluginState) -> Option<&'a dyn WaterField> {
        state
            .as_any()
            .downcast_ref::<MockWaterState>()
            .map(|s| s as &dyn WaterField)
    }
}

// ============================================================================
// 1. Dormant Activation, Optional Dependencies & Schema Validation
// ============================================================================

#[test]
fn dormant_activation_and_optional_dependencies() {
    assert_eq!(VehiclesPlugin.id(), "vehicles");
    assert_eq!(VehiclesPlugin.dependencies(), &[] as &[&str]);
    assert_eq!(
        VehiclesPlugin.optional_dependencies(),
        &["atmosphere", "ocean"]
    );

    let empty = make_project(flat_terrain(), vec![], None);
    assert!(!VehiclesPlugin.is_active(&empty));

    let configured = make_project(flat_terrain(), vec![], Some(VehiclesConfig::default()));
    assert!(VehiclesPlugin.is_active(&configured));

    let mut disabled = make_project(
        flat_terrain(),
        vec![make_entity(
            "rover",
            [0.0, 0.63, 0.0],
            car_body(1450.0),
            BTreeMap::from([("vehicles.Vehicle".into(), json!({}))]),
        )],
        None,
    );
    assert!(VehiclesPlugin.is_active(&disabled));
    disabled
        .game
        .plugin_configs
        .insert("vehicles".into(), Value::Bool(false));
    assert!(!VehiclesPlugin.is_active(&disabled));
}

#[test]
fn component_schemas_and_validation_rules() {
    let schema = VehiclesPlugin.script_schema();
    assert_eq!(schema.components.len(), 6);
    assert_eq!(schema.methods.len(), 20);
    let vs = VehicleComponent::component_schema();
    assert!(vs["properties"]["powerKW"].is_object());
    let ds = DriveComponent::component_schema();
    assert!(ds["properties"]["idleRPM"].is_object());
    assert!(ds["properties"]["upRPM"].is_object());
    assert!(ds["properties"]["downRPM"].is_object());

    // Invalid config & component values produce structured project issues.
    let mut bad_proj = make_project(
        flat_terrain(),
        vec![make_entity(
            "bad",
            [0.0, 0.63, 0.0],
            car_body(1450.0),
            BTreeMap::from([
                ("vehicles.Vehicle".into(), json!({"count": 99})),
                ("vehicles.Drive".into(), json!({"upRPM": 1000, "downRPM": 2000})),
                ("vehicles.Road".into(), json!({"grip": 99.0})),
            ]),
        )],
        None,
    );
    bad_proj.game.plugin_configs.insert(
        "vehicles".into(),
        json!({"surfaces": {"ice": {"grip": -1.0}}}),
    );
    let issues = VehiclesPlugin.validate_project(&bad_proj);
    assert!(issues.len() >= 4, "expected >= 4 validation issues, got {issues:?}");

    // Lifted budgets above the old 4096 / 12 / 32768 / 1e9 ceilings validate cleanly.
    let big_budgets = VehiclesBudgets {
        max_vehicles: 10_000,
        max_wheels: 32,
        max_parts: 48,
        max_probes: 100_000,
        max_fuel: 5_000_000_000,
    };
    big_budgets.validate().unwrap();
}

// ============================================================================
// 2. Suspension, Tire Dynamics, Acceleration, Braking & Cases.json Parity
// ============================================================================

#[test]
fn electric_straight_line_acceleration_and_braking_parity() {
    // Reproduces `plugins/vehicles/examples/use.psy` directly.
    let proj = make_project(
        flat_terrain(),
        vec![make_entity(
            "rover",
            [0.0, 0.63, 0.0],
            car_body(1450.0),
            BTreeMap::from([("vehicles.Vehicle".into(), json!({}))]),
        )],
        Some(VehiclesConfig::default()),
    );
    let mut h = Harness::new(&proj, vec![]);
    let ack = h.command(
        "drive",
        json!({"target": "rover", "throttle": 0.8, "steer": 0.0, "brake": 0.0, "park": 0.0}),
    );
    assert_eq!(ack["accepted"], true);
    h.step_n(120);

    let tel = h.query("telemetry", json!({"target": "rover"}));
    assert_eq!(tel["contacts"], 4);
    let speed = tel["speed"].as_f64().unwrap();
    assert!(
        (8.0..=10.5).contains(&speed),
        "expected straight-line speed near 8..10 m/s, got {speed}"
    );
    assert!(tel["motorRPM"].as_f64().unwrap() > 1000.0);
    assert!(tel["driveKW"].as_f64().unwrap() > 10.0);
    assert_eq!(tel["rpmAvailable"], true);

    // Apply full service brakes for 60 ticks and verify significant deceleration.
    h.command(
        "drive",
        json!({"target": "rover", "throttle": 0.0, "steer": 0.0, "brake": 1.0, "park": 0.0}),
    );
    h.step_n(60);
    let slowed = h.query("telemetry", json!({"target": "rover"}));
    assert!(
        slowed["speed"].as_f64().unwrap() < speed * 0.35,
        "expected braking to cut speed from {speed}, got {}",
        slowed["speed"]
    );
}

/// The wheels of a turning car roll about one point, so the inner one turns
/// further, wherever the wheels sit that steer.
#[test]
fn the_inner_wheel_turns_further_whichever_axle_steers() {
    let turned = |front: f32, rear: f32| {
        let mut cfg = VehicleComponent::default();
        let mounts = cfg.mounts[..cfg.count as usize].to_vec();
        let (min, max) = mounts.iter().fold((f32::MAX, f32::MIN), |(a, b), m| (a.min(m[2]), b.max(m[2])));
        for (role, m) in cfg.roles.iter_mut().zip(&mounts) {
            role[0] = if m[2] == min { front } else { rear };
        }
        let half = mounts[0][0].abs();
        let spread = 2.0 * cfg.ackermann * half / (max - min);
        let car = make_entity(
            "car",
            [0.0, 0.63, 0.0],
            car_body(1450.0),
            BTreeMap::from([("vehicles.Vehicle".into(), serde_json::to_value(&cfg).unwrap())]),
        );
        let mut h = Harness::new(&make_project(flat_terrain(), vec![car], Some(VehiclesConfig::default())), vec![]);
        // To the right, which is +X.
        h.command("drive", json!({"target": "car", "throttle": 0.1, "steer": 1.0, "brake": 0.0, "park": 0.0}));
        h.step_n(60);
        for (axle, role) in [(min, front), (max, rear)] {
            let angle = |right: bool| {
                let i = mounts.iter().position(|m| m[2] == axle && (m[0] > 0.0) == right).unwrap();
                h.query("wheel", json!({"target": "car", "index": i}))["state"][1].as_f64().unwrap() as f32
            };
            let (inner, outer) = (angle(true), angle(false));
            println!("steers {role}: inner {inner}, outer {outer}");
            if role == 0.0 {
                assert_eq!((inner, outer), (0.0, 0.0));
                continue;
            }
            assert!(inner * role > 0.0 && inner.abs() > outer.abs() + 0.01, "{inner} {outer}");
            let off = 1.0 / outer.abs().tan() - 1.0 / inner.abs().tan() - spread;
            assert!(off.abs() < 1e-3, "{off} of {spread}");
        }
    };
    turned(1.0, 0.0);
    turned(0.0, -1.0);
    turned(1.0, -0.4);
}

/// Something heavy in front hangs on a joint. The tires know nothing of it, but
/// must not take its pull for a slide.
#[test]
fn a_parked_car_with_a_load_on_a_joint_stands_still() {
    let load = |mass: f32| Body {
        shape: Shape::Box {
            half_extents: [0.4, 0.25, 0.05],
        },
        ..car_body(mass)
    };
    for (kind, mass) in [
        (JointKind::Fixed { rotation: [0.0, 0.0, 0.0, 1.0] }, 400.0),
        (JointKind::Fixed { rotation: [0.0, 0.0, 0.0, 1.0] }, 900.0),
    ] {
        let controls = json!({"controls": [0.0, 0.0, 0.0, 1.0]});
        let entities = vec![
            make_entity("car", [0.0, 0.63, 0.0], car_body(1450.0), BTreeMap::from([("vehicles.Vehicle".into(), controls)])),
            make_entity("load", [0.0, 0.63, -2.2], load(mass), BTreeMap::new()),
        ];
        let mut h = Harness::new(&make_project(flat_terrain(), entities, Some(VehiclesConfig::default())), vec![]);
        h.physics
            .add_joint(Joint {
                a: "load".into(),
                b: "car".into(),
                anchor_b: [0.0, 0.0, -2.2],
                kind,
                ..Joint::default()
            })
            .unwrap();
        let mut seen = vec![];
        for second in 1..=10 {
            h.step_n(60);
            let pose = h.physics.pose("car").unwrap();
            let up = glam::Quat::from_array(pose.rotation) * Vec3::Y;
            println!("{mass} kg, {second} s: at {:?} lean {:.2}", pose.translation, up.y.min(1.0).acos().to_degrees());
            seen.push((Vec3::from_array(pose.translation), up));
        }
        let (then, now) = (seen[3], seen[9]);
        assert!((then.0 - now.0).length() < 0.002, "{mass} kg crept from {} to {}", then.0, now.0);
        assert!((then.1 - now.1).length() < 0.001, "{mass} kg nods");

        // A save keeps what the tires expect.
        let saved = h.state.snapshot();
        assert_eq!(saved[4..8], 3u32.to_le_bytes());
        let mut again = h.state.clone();
        again.restore(&saved).unwrap();
        assert!(again.snapshot() == saved);
        h.physics.remove_joint(0).unwrap();
        h.step_one();
        assert_eq!(h.state.snapshot()[4..8], 2u32.to_le_bytes());
    }
}

/// The pull of the last tick must not build up when the load is much heavier
/// than the car.
#[test]
fn a_car_with_a_heavy_load_speeds_up_and_brakes_without_jerks() {
    let run = |mass: f32| {
        let load = Body {
            shape: Shape::Box {
                half_extents: [0.4, 0.25, 0.4],
            },
            // It is only slow to move. Its weight would crush the springs.
            gravity_scale: 0.0,
            ..car_body(mass)
        };
        let entities = vec![
            make_entity("car", [0.0, 0.63, 0.0], car_body(1450.0), BTreeMap::from([("vehicles.Vehicle".into(), json!({}))])),
            make_entity("load", [0.0, 0.63, 3.0], load, BTreeMap::new()),
        ];
        let mut h = Harness::new(&make_project(flat_terrain(), entities, Some(VehiclesConfig::default())), vec![]);
        h.physics
            .add_joint(Joint {
                a: "load".into(),
                b: "car".into(),
                anchor_a: [0.0, 0.0, -0.8],
                anchor_b: [0.0, 0.0, 2.2],
                kind: JointKind::Ball,
                ..Joint::default()
            })
            .unwrap();
        let mut speeds = vec![];
        for (throttle, brake) in [(0.0, 1.0), (0.8, 0.0), (0.0, 1.0), (0.0, 1.0), (0.0, 1.0)] {
            h.command("drive", json!({"target": "car", "throttle": throttle, "steer": 0.0, "brake": brake, "park": 0.0}));
            for _ in 0..240 {
                h.step_one();
                speeds.push(-h.physics.pose("car").unwrap().velocity[2]);
            }
        }
        speeds
    };
    for mass in [100.0, 1450.0, 5800.0] {
        let speeds = run(mass);
        let steps: Vec<f32> = speeds.windows(2).map(|w| (w[1] - w[0]) * 60.0).collect();
        // Half a second after each change, the car only does what it is told.
        let jerk = |from: usize, to: usize| steps[from..to].windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        let least = |from: usize, to: usize| steps[from..to].iter().copied().fold(f32::MAX, f32::min);
        println!(
            "{mass} kg: {:.2} m/s after 4 s, at rest {:.4}, jerk {:.3} going and {:.3} braking, hardest braking {:.2} m/s2, end {:.4}",
            speeds[479], speeds[239], jerk(270, 479), jerk(490, 540), least(480, 719), speeds[719]
        );
        // The load swings on its joint for a while after a stop.
        let last = speeds[1140..].iter().fold(0.0f32, |a, v| a.max(v.abs()));
        assert!(speeds[239].abs() < 1e-3 && last < 0.005, "{mass} kg does not stand: {last}");
        assert!(jerk(270, 479) < 0.5, "{mass} kg jerks");
    }
}

#[test]
fn raycast_mode_airborne_ten_wheel_and_surface_grip_table() {
    // Airborne (void terrain)
    let void_proj = make_project(
        void_terrain(),
        vec![make_entity(
            "rig",
            [0.0, 0.63, 0.0],
            car_body(1450.0),
            BTreeMap::from([("vehicles.Vehicle".into(), json!({"sweep": false}))]),
        )],
        Some(VehiclesConfig::default()),
    );
    let mut hv = Harness::new(&void_proj, vec![]);
    hv.command("drive", json!({"target": "rig", "throttle": 1.0}));
    hv.step_n(3);
    let tel = hv.query("telemetry", json!({"target": "rig"}));
    assert_eq!(tel["contacts"], 0);
    assert_eq!(tel["tick"], 3);
    assert_eq!(tel["resultTick"], 3);
    assert!(tel["airtime"].as_f64().unwrap() > 0.04);

    // Ten-wheel rig with Ground + raycast mode
    let ten_proj = make_project(
        flat_terrain(),
        vec![make_entity(
            "rig",
            [0.0, 0.63, 0.0],
            car_body(1450.0),
            BTreeMap::from([
                ("vehicles.Vehicle".into(), json!({"count": 10, "sweep": false})),
                ("vehicles.Ground".into(), json!({})),
            ]),
        )],
        Some(VehiclesConfig::default()),
    );
    let mut ht = Harness::new(&ten_proj, vec![]);
    ht.step_n(3);
    assert_eq!(ht.query("telemetry", json!({"target": "rig"}))["contacts"], 10);

    // Surface grip table via `VehiclesConfig::surfaces` + Road belt velocity
    let mut cfg = VehiclesConfig::default();
    cfg.surfaces.insert(
        "ice".into(),
        SurfaceGrip {
            grip: 0.25,
            rolling: 0.005,
            wet_loss: Some(0.1),
            material: 7,
        },
    );
    let road_body = Body {
        kind: BodyKind::Static,
        shape: Shape::Box {
            half_extents: [20.0, 0.5, 20.0],
        },
        surface: Some("ice".into()),
        ..Body::default()
    };
    let ice_proj = make_project(
        void_terrain(),
        vec![
            make_entity("slab", [0.0, -0.5, 0.0], road_body, BTreeMap::new()),
            make_entity(
                "car",
                [0.0, 0.63, 0.0],
                car_body(1450.0),
                BTreeMap::from([("vehicles.Vehicle".into(), json!({}))]),
            ),
        ],
        Some(cfg),
    );
    let mut hi = Harness::new(&ice_proj, vec![]);
    hi.step_n(10);
    let w0 = hi.query("wheel", json!({"target": "car", "index": 0}));
    assert_eq!(w0["found"], true);
    assert_eq!(w0["material"], 7);
    assert!(w0["grip"].as_f64().unwrap() < 0.45);
}

// ============================================================================
// 3. Combustion Engine, Gearbox Shifts, Reverse, Neutral & Arcade Mode
// ============================================================================

#[test]
fn combustion_neutral_reverse_and_automatic_upshift() {
    let proj = make_project(
        flat_terrain(),
        vec![make_entity(
            "rig",
            [0.0, 0.63, 0.0],
            car_body(1450.0),
            BTreeMap::from([
                ("vehicles.Vehicle".into(), json!({})),
                ("vehicles.Drive".into(), json!({})),
            ]),
        )],
        Some(VehiclesConfig::default()),
    );

    // Neutral shift
    let mut hn = Harness::new(&proj, vec![]);
    assert_eq!(hn.command("shift", json!({"target": "rig", "gear": 0}))["accepted"], true);
    // Negative throttle rejected with code 7 when Drive is bound.
    let bad_rev = hn.command("drive", json!({"target": "rig", "throttle": -0.5}));
    assert_eq!(bad_rev["accepted"], false);
    assert_eq!(bad_rev["code"], 7);
    hn.command("drive", json!({"target": "rig", "throttle": 1.0}));
    hn.step_n(14);
    let tn = hn.query("telemetry", json!({"target": "rig"}));
    assert_eq!(tn["gear"], 0);
    assert_eq!(tn["axleTorque"], 0.0);
    let ev = hn.query("events", json!({"target": "rig", "after": 0}));
    assert_eq!(ev["found"], true);
    assert_eq!(ev["kind"], event_kind::GEAR_COMMITTED);

    // Reverse shift
    let mut hr = Harness::new(&proj, vec![]);
    assert_eq!(hr.command("shift", json!({"target": "rig", "gear": -1}))["accepted"], true);
    hr.command("drive", json!({"target": "rig", "throttle": 1.0}));
    hr.step_n(45);
    let tr = hr.query("telemetry", json!({"target": "rig"}));
    assert_eq!(tr["gear"], -1);
    assert!(
        tr["signedSpeed"].as_f64().unwrap() < -0.5,
        "expected reverse motion, got {}",
        tr["signedSpeed"]
    );

    // Automatic upshift under sustained full throttle in gear 1
    let mut ha = Harness::new(&proj, vec![]);
    ha.command("drive", json!({"target": "rig", "throttle": 1.0}));
    ha.step_n(220);
    let ta = ha.query("telemetry", json!({"target": "rig"}));
    assert!(
        ta["gear"].as_i64().unwrap() >= 2,
        "expected automatic upshift from gear 1, got gear={} rpm={}",
        ta["gear"],
        ta["motorRPM"]
    );
}

#[test]
fn arcade_drive_model_and_assists() {
    let proj = make_project(
        flat_terrain(),
        vec![make_entity(
            "arc",
            [0.0, 0.63, 0.0],
            car_body(1450.0),
            BTreeMap::from([
                ("vehicles.Vehicle".into(), json!({})),
                ("vehicles.Drive".into(), json!({"model": 3})),
            ]),
        )],
        Some(VehiclesConfig::default()),
    );
    let mut h = Harness::new(&proj, vec![]);
    h.command("drive", json!({"target": "arc", "throttle": 1.0, "steer": 0.4}));
    h.step_n(30);
    let t = h.query("telemetry", json!({"target": "arc"}));
    assert_eq!(t["model"], 3);
    assert_eq!(t["rpmAvailable"], false);
    assert!(t["assisted"][3].as_f64().unwrap() > 0.0);
    assert!(t["speed"].as_f64().unwrap() > 1.0);
}

// ============================================================================
// 4. Modular Parts: Thrusters, Hover Cushions & Aerofoils
// ============================================================================

#[test]
fn thruster_and_hover_parts_apply_forces_and_dynamic_reactions() {
    // Thruster parity (`cases.json` "thruster")
    let mut zero_g = car_body(1450.0);
    zero_g.gravity_scale = 0.0;
    let mut tuning = [[0.0; 4]; 12];
    tuning[0] = [500.0, 0.0, 0.0, 0.0];
    let mut kinds = [0u32; 12];
    kinds[0] = 1; // THRUSTER
    let thrust_proj = make_project(
        void_terrain(),
        vec![make_entity(
            "pod",
            [0.0, 0.63, 0.0],
            zero_g,
            BTreeMap::from([
                ("vehicles.Vehicle".into(), json!({"count": 0, "aero": [0.0, 0.0]})),
                ("vehicles.Parts".into(), json!({"count": 1, "kind": kinds, "tuning": tuning})),
            ]),
        )],
        Some(VehiclesConfig::default()),
    );
    let mut ht = Harness::new(&thrust_proj, vec![]);
    ht.command("setInputs", json!({"target": "pod", "id": 1, "value": [1.0, 0.0]}));
    ht.step_n(2);
    let part = ht.query("part", json!({"target": "pod", "id": 1}));
    assert_eq!(part["found"], true);
    assert!((part["force"][2].as_f64().unwrap() + 500.0).abs() < 1e-3);
    assert!(ht.physics.pose("pod").unwrap().velocity[2] < -0.01);

    // Hover cushion over dynamic Road platform with reaction:true
    let mut h_kinds = [0u32; 12];
    let mut h_mounts = [[0.0; 3]; 12];
    let mut h_axes = [[0.0, 1.0, 0.0]; 12];
    let mut h_tuning = [[0.0; 4]; 12];
    let mut h_extra = [[0.0; 4]; 12];
    let corners = [[-0.8, 0.0, -1.2], [0.8, 0.0, -1.2], [-0.8, 0.0, 1.2], [0.8, 0.0, 1.2]];
    for i in 0..4 {
        h_kinds[i] = 6; // HOVER
        h_mounts[i] = corners[i];
        h_axes[i] = [0.0, 1.0, 0.0];
        h_tuning[i] = [1.2, 15000.0, 3800.0, 8500.0];
        h_extra[i] = [3.0, 0.1, 0.0, 0.0];
    }
    let mut barge = Body {
        kind: BodyKind::Dynamic,
        shape: Shape::Box {
            half_extents: [10.0, 0.5, 10.0],
        },
        mass: 5000.0,
        gravity_scale: 0.0,
        can_sleep: false,
        ..Body::default()
    };
    barge.enabled = true;
    let h_controls = [[1.0f32, 0.0]; 12];
    let hover_proj = make_project(
        void_terrain(),
        vec![
            make_entity(
                "barge",
                [0.0, -0.5, 0.0],
                barge,
                BTreeMap::from([("vehicles.Road".into(), json!({"reaction": true}))]),
            ),
            make_entity(
                "skimmer",
                [0.0, 1.1, 0.0],
                car_body(1000.0),
                BTreeMap::from([
                    ("vehicles.Vehicle".into(), json!({"count": 0})),
                    (
                        "vehicles.Parts".into(),
                        json!({
                            "count": 4,
                            "kind": h_kinds,
                            "mounts": h_mounts,
                            "axes": h_axes,
                            "tuning": h_tuning,
                            "extra": h_extra,
                            "controls": h_controls,
                        }),
                    ),
                ]),
            ),
        ],
        Some(VehiclesConfig::default()),
    );
    let mut hh = Harness::new(&hover_proj, vec![]);
    hh.step_n(10);
    let p1 = hh.query("part", json!({"target": "skimmer", "id": 1}));
    assert_eq!(p1["available"], true);
    assert!(p1["thrust"].as_f64().unwrap() > 1000.0);
    // Equal-and-opposite downward reaction pushed the zero-G dynamic barge downward!
    assert!(
        hh.physics.pose("barge").unwrap().velocity[1] < -0.05,
        "expected hover reaction to push dynamic barge downward"
    );
}

/// The contacts of wheels and cushions stay where they are when the origin of a streamed world
/// moves, and driving goes on as before.
#[test]
fn contacts_keep_their_place_when_the_frame_origin_moves() {
    let source = r#"function step(f) {
        const v = f.plugin("vehicles")
        if (f.tick % 4 === 1) v.drive("go" + f.tick, { target: "rover", throttle: 0.6, steer: 0.2, brake: 0, park: 0 })
        const { speed, contacts, motorRPM } = v.telemetry({ target: "rover" }), { thrust } = v.part({ target: "skimmer", id: 1 })
        return { state: { drive: [speed, contacts, motorRPM], hover: thrust, places: ["rover", "skimmer"].map(id => f.actors[id].rotation) } }
    }
    return { step }"#;
    let corners = [[-0.8, 0.0, -1.2], [0.8, 0.0, -1.2], [-0.8, 0.0, 1.2], [0.8, 0.0, 1.2]];
    let rows = |v: Value, rest: Value| Value::from((0..12).map(|i| if i < 4 { v.clone() } else { rest.clone() }).collect::<Vec<_>>());
    let parts = json!({
        "count": 4, "kind": rows(json!(6), json!(0)),
        "mounts": (0..12).map(|i| corners.get(i).copied().unwrap_or_default()).collect::<Vec<_>>(),
        "axes": rows(json!([0, 1, 0]), json!([0, 1, 0])), "tuning": rows(json!([1.2, 15000, 3800, 8500]), json!([0, 0, 0, 0])),
        "extra": rows(json!([3, 0.1, 0, 0]), json!([0, 0, 0, 0])), "controls": rows(json!([1, 0]), json!([0, 0])),
    });
    let proj = make_project(
        flat_terrain(),
        vec![
            make_entity("rover", [0.0, 0.63, 0.0], car_body(1450.0), BTreeMap::from([("vehicles.Vehicle".into(), json!({})), ("vehicles.Ground".into(), json!({}))])),
            make_entity("skimmer", [9.0, 1.1, 0.0], car_body(1000.0), BTreeMap::from([("vehicles.Vehicle".into(), json!({"count": 0})), ("vehicles.Parts".into(), parts)])),
        ],
        Some(VehiclesConfig::default()),
    );
    let mut registry = PluginRegistry::new();
    registry.register(VehiclesPlugin).unwrap();
    world::fixtures::streamed(proj, source, registry, 180, |run| {
        let state = run.plugin_state("vehicles").unwrap().as_any().downcast_ref::<VehiclesState>().unwrap();
        let mut places = Vec::new();
        for entry in state.vehicles.values() {
            let wheels = entry.runtime.points.iter().zip(&entry.runtime.normals);
            places.extend(wheels.filter(|(_, normal)| **normal != [0.0; 3]).map(|(point, _)| *point));
            places.extend(entry.parts.iter().flat_map(|parts| parts.runtime.point[..4].to_vec()));
        }
        places
    });
}

// ============================================================================
// 5. Native `WaterField` & `AtmosphereField` Coupling
// ============================================================================

#[test]
fn water_field_drives_marine_screw_and_wading_drag() {
    // 1) Marine boat automatically couples with WaterField (zero setMedium calls!)
    let mut kinds = [0u32; 12];
    kinds[0] = 4; // SCREW
    kinds[1] = 5; // RUDDER
    let mut mounts = [[0.0; 3]; 12];
    mounts[0] = [0.0, -0.35, 1.65];
    mounts[1] = [0.0, -0.35, 2.02];
    let mut up = [[0.0, 1.0, 0.0]; 12];
    up[1] = [1.0, 0.0, 0.0];
    let mut tuning = [[0.0; 4]; 12];
    tuning[0] = [2400.0, 0.0, 0.55, 0.0];
    tuning[1] = [0.29, 0.49, 0.42, 0.0];
    let mut extra = [[0.0; 4]; 12];
    extra[0] = [19.0, 2250.0, 0.27, 2.6];
    extra[1] = [0.25, 1.0, 0.055, 0.0]; // washFrom screw id 1

    let mut boat_body = car_body(1070.0);
    boat_body.gravity_scale = 0.0;
    let boat_proj = make_project(
        void_terrain(),
        vec![make_entity(
            "launch",
            [0.0, 0.0, 0.0],
            boat_body,
            BTreeMap::from([
                ("vehicles.Vehicle".into(), json!({"count": 0})),
                (
                    "vehicles.Parts".into(),
                    json!({
                        "count": 2,
                        "kind": kinds,
                        "mounts": mounts,
                        "up": up,
                        "tuning": tuning,
                        "extra": extra,
                    }),
                ),
            ]),
        )],
        Some(VehiclesConfig::default()),
    );
    let mut hb = Harness::new(
        &boat_proj,
        vec![(
            Box::new(MockWaterPlugin),
            Box::new(MockWaterState {
                height: 0.5,
                velocity: Vec3::ZERO,
                density: 1.025,
            }),
        )],
    );
    hb.command("setInputs", json!({"target": "launch", "id": 1, "value": [1.0, 0.0]}));
    hb.command("setInputs", json!({"target": "launch", "id": 2, "value": [0.5, 0.0]}));
    hb.step_n(15);
    let screw = hb.query("part", json!({"target": "launch", "id": 1}));
    let rudder = hb.query("part", json!({"target": "launch", "id": 2}));
    assert_eq!(screw["available"], true);
    assert_eq!(screw["provider"], 4); // OCEAN WaterField provider!
    assert!(screw["immersion"].as_f64().unwrap() > 0.99);
    assert!(screw["thrust"].as_f64().unwrap() > 1000.0);
    assert!(rudder["force"][0].as_f64().unwrap().abs() > 10.0);
    assert!(hb.physics.pose("launch").unwrap().velocity[2] < -0.4);

    // 2) Wading wheeled rover feels WaterField wetness & wading drag
    let rover_proj = make_project(
        flat_terrain(),
        vec![make_entity(
            "wader",
            [0.0, 0.63, 0.0],
            car_body(1450.0),
            BTreeMap::from([
                ("vehicles.Vehicle".into(), json!({})),
                ("vehicles.Ground".into(), json!({})),
            ]),
        )],
        Some(VehiclesConfig::default()),
    );
    let mut dry_h = Harness::new(&rover_proj, vec![]);
    let mut wet_h = Harness::new(
        &rover_proj,
        vec![(
            Box::new(MockWaterPlugin),
            Box::new(MockWaterState {
                height: 0.45, // half-submerges wheels on y=0 flat terrain
                velocity: Vec3::ZERO,
                density: 1.0,
            }),
        )],
    );
    dry_h.command("drive", json!({"target": "wader", "throttle": 0.9}));
    wet_h.command("drive", json!({"target": "wader", "throttle": 0.9}));
    dry_h.step_n(60);
    wet_h.step_n(60);
    let dry_speed = dry_h.query("telemetry", json!({"target": "wader"}))["speed"]
        .as_f64()
        .unwrap();
    let wet_speed = wet_h.query("telemetry", json!({"target": "wader"}))["speed"]
        .as_f64()
        .unwrap();
    let w0 = wet_h.query("wheel", json!({"target": "wader", "index": 0}));
    assert!(w0["wetness"].as_f64().unwrap() > 0.4);
    assert!(
        wet_speed < dry_speed,
        "expected wading water drag & wetness to slow rover ({wet_speed} vs {dry_speed})"
    );
}

#[test]
fn atmosphere_field_applies_wind_drag_and_wetness() {
    let proj = make_project(
        flat_terrain(),
        vec![make_entity(
            "car",
            [0.0, 0.63, 0.0],
            car_body(1450.0),
            BTreeMap::from([
                ("vehicles.Vehicle".into(), json!({})),
                ("vehicles.Ground".into(), json!({})),
            ]),
        )],
        Some(VehiclesConfig::default()),
    );
    let mut h = Harness::new(
        &proj,
        vec![(
            Box::new(MockAtmoPlugin),
            Box::new(MockAtmoState {
                wind: Vec3::new(0.0, 0.0, 25.0), // strong headwind (+Z blows against -Z forward)
                wetness: 0.85,
            }),
        )],
    );
    h.step_n(5);
    let tel = h.query("telemetry", json!({"target": "car"}));
    let w0 = h.query("wheel", json!({"target": "car", "index": 0}));
    assert!(
        tel["drag"][2].as_f64().unwrap() > 100.0,
        "expected +Z headwind drag force, got {:?}",
        tel["drag"]
    );
    assert!((w0["wetness"].as_f64().unwrap() - 0.85).abs() < 1e-4);
}

// ============================================================================
// 6. Ownership, Handover, Timeout, Detach/Activate, Tune & Lifted Fleet Cap
// ============================================================================

#[test]
fn ownership_handover_timeout_detach_tune_and_lifted_20_car_fleet() {
    // Handover + timeout + detach/activate + tune
    let proj = make_project(
        flat_terrain(),
        vec![make_entity(
            "rig",
            [0.0, 0.63, 0.0],
            car_body(1450.0),
            BTreeMap::from([
                ("vehicles.Vehicle".into(), json!({"hold": 2})),
                ("vehicles.Ground".into(), json!({})),
            ]),
        )],
        Some(VehiclesConfig::default()),
    );
    let mut h = Harness::new(&proj, vec![]);
    assert_eq!(h.command("drive", json!({"target": "rig", "throttle": 1.0}))["accepted"], true);
    h.step_n(4); // hold=2 expired by tick 4
    let tel = h.query("telemetry", json!({"target": "rig"}));
    assert_eq!(tel["requested"], json!([0.0, 0.0, 0.0, 0.0]));

    // Handover at tick 6 -> owner becomes 2
    assert_eq!(
        h.command("handover", json!({"target": "rig", "to": 2, "at": 6}))["accepted"],
        true
    );
    h.step_n(2);
    assert_eq!(
        h.command("drive", json!({"target": "rig", "throttle": 1.0, "owner": 1}))["code"],
        2
    );
    assert_eq!(
        h.command("drive", json!({"target": "rig", "throttle": 0.5, "owner": 2}))["accepted"],
        true
    );

    // Detach wheel 1 once succeeds, second returns code 3, contacts drops to 3, activate restores 4.
    assert_eq!(
        h.command("detach", json!({"target": "rig", "id": 1, "wheel": true, "owner": 2}))["accepted"],
        true
    );
    assert_eq!(
        h.command("detach", json!({"target": "rig", "id": 1, "wheel": true, "owner": 2}))["code"],
        3
    );
    h.step_n(2);
    assert_eq!(h.query("telemetry", json!({"target": "rig"}))["contacts"], 3);
    assert_eq!(
        h.command("activate", json!({"target": "rig", "id": 1, "wheel": true, "owner": 2}))["accepted"],
        true
    );
    assert_eq!(
        h.command(
            "tune",
            json!({"target": "rig", "id": 1, "wheel": true, "owner": 2, "field": 2, "value": [1.5, 1.3, 15.0, 18.0]})
        )["accepted"],
        true
    );
    h.step_n(2);
    assert_eq!(h.query("telemetry", json!({"target": "rig"}))["contacts"], 4);

    // Lifted cap: 20 vehicles (> legacy 16 Wasm cap!) controlled atomically via `fleet`.
    let mut entities = Vec::new();
    let mut targets = Vec::new();
    let mut inputs = Vec::new();
    for i in 0..20 {
        let id = format!("car_{i:02}");
        entities.push(make_entity(
            &id,
            [i as f32 * 5.0, 0.63, 0.0],
            car_body(1450.0),
            BTreeMap::from([("vehicles.Vehicle".into(), json!({}))]),
        ));
        targets.push(Value::String(id));
        inputs.push(json!([0.75, 0.0, 0.0, 0.0]));
    }
    let fleet_proj = make_project(
        flat_terrain(),
        entities,
        Some(VehiclesConfig {
            budgets: VehiclesBudgets {
                max_vehicles: 32,
                ..Default::default()
            },
            ..Default::default()
        }),
    );
    let mut hf = Harness::new(&fleet_proj, vec![]);
    let ack = hf.command(
        "fleet",
        json!({"count": 20, "targets": targets, "inputs": inputs, "owner": 1}),
    );
    assert_eq!(ack["accepted"], true);
    hf.step_n(30);
    let budget = hf.query("budget", json!({}));
    assert_eq!(budget["vehicles"], 20);
    assert_eq!(budget["wheels"], 80);
    assert_eq!(budget["withinBounds"], true);
    assert!(
        hf.query("telemetry", json!({"target": "car_19"}))["speed"]
            .as_f64()
            .unwrap()
            > 1.5
    );
}

// ============================================================================
// 7. Composite Mass Frame & Energy-Conserving Physical Separation
// ============================================================================

#[test]
fn composite_mass_separation_conserves_energy_and_momentum() {
    // Base body (mass 100 kg, box 1x1x1 => inertia 66.6667) + detachable thruster pod
    // (mass 20 kg at [2, 0, 0], solid half-extents [0.2, 0.2, 0.2] => local box inertia 0.533333).
    let base_mass = 100.0f32;
    let base_i = [100.0 * (1.0 + 1.0) / 3.0; 3];
    let pod_mass = 20.0f32;
    let pod_half = [0.2f32; 3];
    let pod_i = [pod_mass * (0.04 + 0.04) / 3.0; 3];
    let pod_pos = [2.0f32, 0.0, 0.0];

    let total_mass = base_mass + pod_mass;
    let com = [pod_mass * 2.0 / total_mass, 0.0, 0.0];
    let dx_b = f64::from(-com[0]);
    let dx_p = f64::from(2.0 - com[0]);
    let combined_i = [
        (f64::from(base_i[0]) + f64::from(pod_i[0])) as f32,
        (f64::from(base_i[1])
            + f64::from(base_mass) * dx_b * dx_b
            + f64::from(pod_i[1])
            + f64::from(pod_mass) * dx_p * dx_p) as f32,
        (f64::from(base_i[2])
            + f64::from(base_mass) * dx_b * dx_b
            + f64::from(pod_i[2])
            + f64::from(pod_mass) * dx_p * dx_p) as f32,
    ];

    let mut root_body = Body {
        kind: BodyKind::Dynamic,
        shape: Shape::Box { half_extents: [1.0; 3] },
        mass: total_mass,
        inertia: Some(combined_i),
        center_of_mass: com,
        gravity_scale: 0.0,
        angular_velocity: [0.0, 1.5, 0.0],
        can_sleep: false,
        ..Body::default()
    };
    root_body.velocity = [0.0, 0.0, 0.0];

    let pod_body = Body {
        kind: BodyKind::Dynamic,
        shape: Shape::Box { half_extents: pod_half },
        mass: pod_mass,
        inertia: Some(pod_i),
        gravity_scale: 0.0,
        enabled: false,
        can_sleep: false,
        ..Body::default()
    };

    let mut mass_comp = MassComponent::default();
    mass_comp.count = 1;
    mass_comp.base = [base_mass, 0.0, 0.0, 0.0];
    mass_comp.inertia = base_i;
    mass_comp.slots[0] = 0; // Parts slot 0
    mass_comp.free[0] = Some("pod_free".into());
    mass_comp.solids[0] = [pod_mass, pod_pos[0], pod_pos[1], pod_pos[2]];
    mass_comp.moments[0] = pod_i;

    let mut parts_comp = PartsComponent::default();
    parts_comp.count = 1;
    parts_comp.kind[0] = 1;
    parts_comp.mounts[0] = pod_pos;
    parts_comp.tuning[0] = [500.0, 0.0, 0.0, 0.0];

    let proj = make_project(
        void_terrain(),
        vec![
            make_entity(
                "ship",
                [0.0, 0.0, 0.0],
                root_body,
                BTreeMap::from([
                    ("vehicles.Vehicle".into(), json!({"count": 0, "aero": [0.0, 0.0]})),
                    ("vehicles.Parts".into(), serde_json::to_value(&parts_comp).unwrap()),
                    ("vehicles.Mass".into(), serde_json::to_value(&mass_comp).unwrap()),
                ]),
            ),
            make_entity("pod_free", [0.0, 0.0, 0.0], pod_body, BTreeMap::new()),
        ],
        Some(VehiclesConfig::default()),
    );

    let mut h = Harness::new(&proj, vec![]);
    h.step_n(3);

    // Prepare exact passive release of `pod_free` matching mount pose and rigid velocity field.
    let pose = h.physics.pose("ship").unwrap().clone();
    let ship_body = h.physics.body("ship").unwrap().clone();
    let axes = crate::math::Axes::of(pose.rotation);
    let mount_world = Vec3::from_array(pose.translation) + axes.world(Vec3::from_array(pod_pos));
    let lever = axes.world(Vec3::from_array(pod_pos) - Vec3::from_array(ship_body.center_of_mass));
    let pod_vel = Vec3::from_array(pose.velocity)
        + Vec3::from_array(pose.angular_velocity).cross(lever);

    h.physics
        .apply(
            "pod_free",
            world::BodyAction::Teleport {
                translation: mount_world.to_array(),
                rotation: pose.rotation,
            },
        )
        .unwrap();
    h.physics
        .apply("pod_free", world::BodyAction::Velocity(pod_vel.to_array()))
        .unwrap();
    h.physics
        .apply(
            "pod_free",
            world::BodyAction::AngularVelocity(pose.angular_velocity),
        )
        .unwrap();
    h.physics
        .apply("pod_free", world::BodyAction::Enabled(true))
        .unwrap();
    assert_eq!(
        h.command("detach", json!({"target": "ship", "id": 1, "wheel": false}))["accepted"],
        true
    );

    h.step_one();
    assert!((h.physics.body("ship").unwrap().mass - base_mass).abs() < 1e-4);
    let mass_json = h.query("component", json!({"target": "ship", "component": "Mass"}));
    assert_eq!(mass_json["handoffTick"], 4);
    let delta_j = mass_json["handoffEnergy"][2].as_f64().unwrap().abs();
    let limit_j = mass_json["handoffEnergy"][3].as_f64().unwrap();
    assert!(
        delta_j <= limit_j && delta_j < 1e-3,
        "expected energy conservation within {limit_j} J, got {delta_j} J"
    );

    // The ship turned around the common centre of mass, so the two parts now move apart and their momentum stays zero.
    let speeds = ["ship", "pod_free"].map(|id| Vec3::from_array(h.physics.pose(id).unwrap().velocity));
    assert!(speeds[1].length() > 2.0, "pod speed {}", speeds[1]);
    let momentum = speeds[0] * base_mass + speeds[1] * pod_mass;
    assert!(momentum.length() < 0.05, "momentum {momentum} after the separation");
}

// ============================================================================
// 8. Canonical `PEVH` Binary Snapshot / Restore Bit-Exact Replay & Carry
// ============================================================================

#[test]
fn snapshot_restore_bit_exact_replay_and_carry() {
    let proj = make_project(
        flat_terrain(),
        vec![make_entity(
            "rover",
            [0.0, 0.63, 0.0],
            car_body(1450.0),
            BTreeMap::from([
                ("vehicles.Vehicle".into(), json!({})),
                ("vehicles.Ground".into(), json!({})),
                ("vehicles.Drive".into(), json!({})),
            ]),
        )],
        Some(VehiclesConfig::default()),
    );

    let mut h1 = Harness::new(&proj, vec![]);
    h1.command("drive", json!({"target": "rover", "throttle": 0.9, "steer": 0.2}));
    h1.step_n(30);

    let snap_bytes = h1.state.snapshot();
    assert_eq!(&snap_bytes[0..4], b"PEVH");
    assert_eq!(u32::from_le_bytes(snap_bytes[4..8].try_into().unwrap()), 2);
    let mid_physics = h1.physics.clone();
    let mid_tick = h1.tick;

    h1.step_n(30);
    let end_snap_1 = h1.state.snapshot();
    let end_digest_1 = h1.state.digest();
    let end_pose_1 = h1.physics.pose("rover").unwrap().clone();
    let end_tel_1 = h1.query("telemetry", json!({"target": "rover"}));

    // Restore into a completely fresh harness at tick 30 and replay ticks 31..=60.
    let mut h2 = Harness::new(&proj, vec![]);
    h2.state.restore(&snap_bytes).unwrap();
    h2.physics = mid_physics;
    h2.tick = mid_tick;
    h2.step_n(30);

    assert_eq!(h2.state.snapshot(), end_snap_1);
    assert_eq!(h2.state.digest(), end_digest_1);
    assert_eq!(h2.physics.pose("rover").unwrap(), &end_pose_1);
    assert_eq!(h2.query("telemetry", json!({"target": "rover"})), end_tel_1);

    // Reject corrupt magic, version, truncation, and trailing bytes cleanly.
    let mut bad_magic = snap_bytes.clone();
    bad_magic[0] = b'X';
    assert!(h2.state.restore(&bad_magic).is_err());

    let mut bad_ver = snap_bytes.clone();
    bad_ver[4] = 99;
    assert!(h2.state.restore(&bad_ver).is_err());

    assert!(h2.state.restore(&snap_bytes[..snap_bytes.len() - 5]).is_err());

    let mut trailing = snap_bytes.clone();
    trailing.push(0);
    assert!(h2.state.restore(&trailing).is_err());

    // Verify level `carry` preserves carried vehicle state across scenes.
    let next_proj = make_project(flat_terrain(), vec![], Some(VehiclesConfig::default()));
    let mut next_state: Box<dyn PluginState> = VehiclesPlugin
        .init(&InitCtx {
            project: &next_proj,
            config: &Value::Null,
            seed: 99,
        })
        .unwrap();
    let mut carry = world::levels::Carry::default();
    carry.entities.insert("rover".into());
    VehiclesPlugin
        .carry(h1.state.as_ref(), next_state.as_mut(), &carry)
        .unwrap();
    let carried = next_state.as_any().downcast_ref::<VehiclesState>().unwrap();
    assert!(carried.vehicles.contains_key("rover"));
    assert_eq!(
        carried.vehicles["rover"].runtime.tick,
        h1.state.as_any().downcast_ref::<VehiclesState>().unwrap().vehicles["rover"].runtime.tick
    );
}

// ============================================================================
// 9. Native Authoring & Cooker Commands (`#[cfg(feature = "author")]`)
// ============================================================================

#[cfg(feature = "author")]
#[test]
fn author_plugin_cooker_all_presets_edits_fleet_and_patch_ops() {
    use crate::author;
    use engine::plugin::{AuthorPlugin, AuthorPluginRegistry};

    let mut reg = AuthorPluginRegistry::new();
    reg.register(VehiclesPlugin).unwrap();
    assert_eq!(reg.schemas().len(), 6);
    assert_eq!(reg.commands().len(), 9);
    for cmd in [
        "vehicles.describe",
        "vehicles.create",
        "vehicles.edit",
        "vehicles.validate",
        "vehicles.plan",
        "vehicles.fleet",
        "vehicles.configure",
        "vehicles.clear",
        "vehicles.inspect",
    ] {
        assert!(reg.command(cmd).is_some(), "missing command {cmd}");
    }

    // Describe
    let desc = author::cook_handle("describe", &json!({"type": "wheel"})).unwrap();
    assert!(desc["presets"].as_array().unwrap().len() >= 9);
    assert_eq!(desc["part"]["type"], "wheel");

    // Plan EVERY embedded preset and verify every emitted native PluginData component
    // deserializes cleanly into our `#[derive(PluginComponent)]` structs and validates!
    let cat = author::catalog();
    for (preset_name, _) in cat["presets"].as_object().unwrap() {
        let out = author::cook_handle("plan", &json!({"preset": preset_name}))
            .unwrap_or_else(|e| panic!("preset {preset_name} plan failed: {e}"));
        assert_eq!(out["ok"], true);
        let plan = &out["plan"];
        assert_eq!(plan["preview"]["plan"]["ok"], true);
        let pd = plan["pluginData"].as_object().unwrap();

        let v: VehicleComponent = serde_json::from_value(pd["vehicles.Vehicle"].clone())
            .unwrap_or_else(|e| panic!("{preset_name} VehicleComponent: {e}"));
        v.validate()
            .unwrap_or_else(|e| panic!("{preset_name} VehicleComponent validate: {e}"));
        if let Some(g_val) = pd.get("vehicles.Ground") {
            let g: GroundComponent = serde_json::from_value(g_val.clone())
                .unwrap_or_else(|e| panic!("{preset_name} GroundComponent: {e}"));
            g.validate(v.count as usize)
                .unwrap_or_else(|e| panic!("{preset_name} GroundComponent validate: {e}"));
        }
        if let Some(d_val) = pd.get("vehicles.Drive") {
            let d: DriveComponent = serde_json::from_value(d_val.clone())
                .unwrap_or_else(|e| panic!("{preset_name} DriveComponent: {e}"));
            d.validate()
                .unwrap_or_else(|e| panic!("{preset_name} DriveComponent validate: {e}"));
        }
        if let Some(p_val) = pd.get("vehicles.Parts") {
            let p: PartsComponent = serde_json::from_value(p_val.clone())
                .unwrap_or_else(|e| panic!("{preset_name} PartsComponent: {e}"));
            p.validate()
                .unwrap_or_else(|e| panic!("{preset_name} PartsComponent validate: {e}"));
        }
        if let Some(m_val) = pd.get("vehicles.Mass") {
            let m: MassComponent = serde_json::from_value(m_val.clone())
                .unwrap_or_else(|e| panic!("{preset_name} MassComponent: {e}"));
            m.validate(plan["actor"]["target"].as_str().unwrap())
                .unwrap_or_else(|e| panic!("{preset_name} MassComponent validate: {e}"));
        }
    }

    // Create + Plan provenance + Edit with SHA-256 expected check + atomic error rejection
    let created = author::cook_handle(
        "create",
        &json!({"recipe": {"preset": "coupe", "parts": {"motor": {"powerKW": 146}}}}),
    )
    .unwrap();
    let sha = created["documentSha256"].as_str().unwrap().to_owned();
    let src = created["source"].clone();

    let planned = author::cook_handle("plan", &json!({"source": src})).unwrap();
    assert_eq!(planned["plan"]["provenance"]["parts.motor.powerKW"], "project");
    assert_eq!(planned["plan"]["provenance"]["parts.motor.outputs"], "preset");
    assert_eq!(planned["plan"]["provenance"]["parts.motor.efficiency"], "default");

    let edited = author::cook_handle(
        "edit",
        &json!({
            "source": src,
            "expected": sha,
            "changes": [
                {"op": "test", "path": "/parts/motor/powerKW", "value": 146},
                {"op": "replace", "path": "/parts/motor/powerKW", "value": 160}
            ]
        }),
    )
    .unwrap();
    assert_eq!(edited["source"]["parts"]["motor"]["powerKW"], 160);

    // Invalid edit rejected atomically
    assert!(
        author::cook_handle(
            "edit",
            &json!({
                "source": src,
                "changes": [{"op": "replace", "path": "/parts/motor/powerKW", "value": -5}]
            })
        )
        .is_err()
    );

    // Fleet capacity calculation (lifted past legacy 16-vehicle Wasm cap)
    let fleet_ok =
        author::cook_handle("fleet", &json!({"entries": [{"preset": "coupe", "count": 17}]}))
            .unwrap();
    assert_eq!(fleet_ok["ok"], true);
    assert_eq!(fleet_ok["demand"]["vehicles"], 17);

    // Exceeding the lifted capacity still reports structured capacity errors.
    let fleet_over = author::cook_handle(
        "fleet",
        &json!({"entries": [
            {"preset": "coupe", "count": 40_000},
            {"preset": "coupe", "count": 40_000}
        ]}),
    )
    .unwrap();
    assert_eq!(fleet_over["ok"], false);
    assert!(fleet_over["remaining"]["vehicles"].as_i64().unwrap() < 0);
    assert_eq!(fleet_over["errors"][0]["path"], "capacity.vehicles");

    // Patch ops (`vehicles.configure` / `vehicles.clear`)
    let mut proj = make_project(flat_terrain(), vec![], None);
    VehiclesPlugin
        .patch_op(
            "vehicles.configure",
            &json!({"value": {"budgets": {"maxVehicles": 32}}}),
            &mut proj,
        )
        .unwrap()
        .unwrap();
    assert!(proj.game.plugin_configs.contains_key("vehicles"));
    VehiclesPlugin
        .patch_op("vehicles.clear", &json!({}), &mut proj)
        .unwrap()
        .unwrap();
    assert!(!proj.game.plugin_configs.contains_key("vehicles"));
}

#[test]
fn aerofoil_propwash_moving_belt_secondary_steer_setmedium_and_ts_decl() {
    // 1) Air propeller + wing propwash + setChannels + setMedium + reset
    let mut kinds = [0u32; 12];
    kinds[0] = 3; // AIR_PROP
    kinds[1] = 2; // WING
    let mut mounts = [[0.0; 3]; 12];
    mounts[0] = [0.0, 0.0, -1.8];
    mounts[1] = [0.0, 0.1, 0.0];
    let mut tuning = [[0.0; 4]; 12];
    tuning[0] = [3600.0, 0.0, 0.0, 0.0];
    tuning[1] = [8.0, 0.26, 0.30, 0.08];
    let mut extra = [[0.0; 4]; 12];
    extra[0] = [89.0, 2150.0, 0.69, 8.0]; // wash = 8 m/s
    extra[1] = [0.25, 1.0, 0.055, 0.0]; // washFrom part id 1

    let mut plane_body = car_body(790.0);
    plane_body.gravity_scale = 0.0;
    plane_body.velocity = [0.0, 0.0, -25.0];
    let air_proj = make_project(
        void_terrain(),
        vec![make_entity(
            "airframe",
            [0.0, 10.0, 0.0],
            plane_body,
            BTreeMap::from([
                ("vehicles.Vehicle".into(), json!({"count": 0, "aero": [0.29, 0.0]})),
                (
                    "vehicles.Parts".into(),
                    json!({
                        "count": 2,
                        "kind": kinds,
                        "mounts": mounts,
                        "tuning": tuning,
                        "extra": extra,
                    }),
                ),
            ]),
        )],
        Some(VehiclesConfig::default()),
    );
    let mut ha = Harness::new(&air_proj, vec![]);
    let mut ch_vals = [[0.0f32, 0.0]; 12];
    ch_vals[0] = [1.0, 0.0];
    ch_vals[1] = [0.5, 0.0];
    assert_eq!(
        ha.command("setChannels", json!({"target": "airframe", "mask": 3, "values": ch_vals}))["accepted"],
        true
    );
    ha.step_n(5);
    let wing = ha.query("part", json!({"target": "airframe", "id": 2}));
    assert_eq!(wing["available"], true);
    assert!(
        wing["force"][1].as_f64().unwrap() > 500.0,
        "expected strong upward aerodynamic lift from wing + propwash, got {:?}",
        wing["force"]
    );
    // Explicit vacuum medium disables air part cleanly
    assert_eq!(
        ha.command(
            "setMedium",
            json!({"target": "airframe", "id": 2, "provider": 5, "stamp": 5, "water": false})
        )["accepted"],
        true
    );
    ha.step_one();
    let vac_wing = ha.query("part", json!({"target": "airframe", "id": 2}));
    assert_eq!(vac_wing["available"], false);
    assert_eq!(ha.command("reset", json!({"target": "airframe"}))["accepted"], true);

    // 2) Moving belt RoadComponent + setGroup + wheelById + setMedium(wheel:true)
    let belt_body = Body {
        kind: BodyKind::Static,
        shape: Shape::Box {
            half_extents: [30.0, 0.5, 30.0],
        },
        ..Body::default()
    };
    let mut groups = [0u32; 12];
    groups[2] = 1;
    groups[3] = 1;
    let mut roles = crate::schema::default_roles();
    roles[2][0] = 0.5;
    roles[3][0] = 0.5;
    let belt_proj = make_project(
        void_terrain(),
        vec![
            make_entity(
                "conveyor",
                [0.0, -0.5, 0.0],
                belt_body,
                BTreeMap::from([(
                    "vehicles.Road".into(),
                    json!({"belt": [0.0, 0.0, -6.0], "grip": 1.2, "material": 3}),
                )]),
            ),
            make_entity(
                "rover",
                [0.0, 0.63, 0.0],
                car_body(1450.0),
                BTreeMap::from([
                    ("vehicles.Vehicle".into(), json!({"roles": roles})),
                    ("vehicles.Ground".into(), json!({"groups": groups})),
                ]),
            ),
        ],
        Some(VehiclesConfig::default()),
    );
    let mut hb = Harness::new(&belt_proj, vec![]);
    assert_eq!(
        hb.command("setGroup", json!({"target": "rover", "group": 1, "steer": 0.8}))["accepted"],
        true
    );
    assert_eq!(
        hb.command(
            "setMedium",
            json!({"target": "rover", "id": 1, "provider": 1, "stamp": 1, "wetness": 0.6, "wheel": true})
        )["accepted"],
        true
    );
    // Reject water provider on wheel setMedium with code 4
    assert_eq!(
        hb.command(
            "setMedium",
            json!({"target": "rover", "id": 1, "provider": 4, "stamp": 1, "wetness": 0.6, "wheel": true})
        )["code"],
        4
    );
    hb.step_n(20);
    let w_by_id = hb.query("wheelById", json!({"target": "rover", "id": 3}));
    assert_eq!(w_by_id["found"], true);
    assert_eq!(w_by_id["material"], 3);
    assert!(w_by_id["state"][1].as_f64().unwrap().abs() > 0.05);
    assert_eq!(
        hb.query("wheelById", json!({"target": "rover", "id": 999}))["found"],
        false
    );

    // 3) Verify Psychoscript TypeScript declaration generation
    let mut reg = PluginRegistry::new();
    reg.register(VehiclesPlugin).unwrap();
    let dts = world::plugin::typescript_declarations(&reg);
    assert!(dts.contains("plugin(id: \"vehicles\")"));
    assert!(dts.contains("telemetry("));
    assert!(dts.contains("wheelById("));
    assert!(dts.contains("setMedium("));
    assert!(dts.contains("VehiclesVehiclesVehicleData"));
}

#[test]
fn eighteen_wheel_twelve_gear_sixteen_part_heavy_rig_validates_steps_and_snapshots() {
    // 18 wheels across 9 axles (2 wheels per axle).
    let wheel_count = 18usize;
    let mut mounts = Vec::with_capacity(wheel_count);
    let mut struts = Vec::with_capacity(wheel_count);
    let mut rubber = Vec::with_capacity(wheel_count);
    let mut roles = Vec::with_capacity(wheel_count);
    let mut axles = Vec::with_capacity(wheel_count);
    let mut wheel_ids = Vec::with_capacity(wheel_count);
    for axle in 0..9usize {
        let z = -6.0 + (axle as f32) * 1.5;
        for side in 0..2usize {
            let x = if side == 0 { -1.1 } else { 1.1 };
            mounts.push([x, 0.12, z, 0.42]);
            struts.push([0.52, 0.28, 42_000.0, 3_600.0]);
            rubber.push([2.2, 1.05, 14.0, 16.0]);
            let steer = if axle == 0 { 1.0 } else { 0.0 };
            let drive = if axle >= 1 { 1.0 } else { 0.0 };
            roles.push([steer, drive, 1.0, if axle >= 5 { 1.0 } else { 0.0 }]);
            axles.push(axle as u32 + 1);
            wheel_ids.push((axle * 2 + side + 1) as u32);
        }
    }
    let anti_roll = vec![8500.0f32; 9];

    // 12-speed heavy transmission with 10-point combustion torque curve.
    let ratios: Vec<f32> = vec![
        12.8, 9.6, 7.2, 5.4, 4.1, 3.1, 2.4, 1.85, 1.42, 1.12, 0.90, 0.74,
    ];
    let curve: Vec<[f32; 2]> = vec![
        [0.0, 320.0],
        [600.0, 680.0],
        [1000.0, 1450.0],
        [1300.0, 1950.0],
        [1600.0, 2100.0],
        [1900.0, 2000.0],
        [2200.0, 1780.0],
        [2500.0, 1400.0],
        [2800.0, 800.0],
        [3100.0, 0.0],
    ];

    // 16 modular thruster parts (> old 12 cap).
    let part_count = 16usize;
    let part_ids: Vec<u32> = (1..=part_count as u32).collect();
    let part_kinds = vec![1u32; part_count]; // THRUSTER
    let part_mounts: Vec<[f32; 3]> = (0..part_count)
        .map(|i| [if i % 2 == 0 { -0.9 } else { 0.9 }, 0.8, -5.0 + (i as f32) * 0.7])
        .collect();
    let part_tuning = vec![[250.0f32, 0.0, 0.0, 0.0]; part_count];

    let truck_body = Body {
        kind: BodyKind::Dynamic,
        shape: Shape::Box {
            half_extents: [1.25, 0.6, 7.0],
        },
        mass: 12_000.0,
        can_sleep: false,
        ccd: true,
        ..Body::default()
    };

    let proj = make_project(
        flat_terrain(),
        vec![make_entity(
            "hauler",
            [0.0, 0.72, 0.0],
            truck_body,
            BTreeMap::from([
                (
                    "vehicles.Vehicle".into(),
                    json!({
                        "count": wheel_count,
                        "mounts": mounts,
                        "struts": struts,
                        "rubber": rubber,
                        "roles": roles,
                        "antiRoll": anti_roll,
                        "brakeTorque": 48000.0,
                        "parkTorque": 32000.0
                    }),
                ),
                (
                    "vehicles.Ground".into(),
                    json!({
                        "ids": wheel_ids,
                        "axle": axles
                    }),
                ),
                (
                    "vehicles.Drive".into(),
                    json!({
                        "model": 1,
                        "automatic": false,
                        "curve": curve,
                        "idleRPM": 600.0,
                        "redline": 3000.0,
                        "upRPM": 2200.0,
                        "downRPM": 1000.0,
                        "gearCount": 12,
                        "gear": 1,
                        "ratios": ratios,
                        "shiftTicks": 2,
                        "capacity": 2600.0
                    }),
                ),
                (
                    "vehicles.Parts".into(),
                    json!({
                        "count": part_count,
                        "ids": part_ids,
                        "kind": part_kinds,
                        "mounts": part_mounts,
                        "tuning": part_tuning
                    }),
                ),
            ]),
        )],
        Some(VehiclesConfig {
            budgets: VehiclesBudgets {
                max_vehicles: 8192,
                max_wheels: 24,
                max_parts: 24,
                max_probes: 65536,
                max_fuel: 2_000_000_000,
            },
            ..Default::default()
        }),
    );

    let issues = VehiclesPlugin.validate_project(&proj);
    assert!(issues.is_empty(), "18-wheel heavy rig should validate cleanly: {issues:?}");

    let mut h = Harness::new(&proj, vec![]);
    // Accelerate in 1st gear and fire 16th thruster (> old 12-part ceiling), then shift to 12th gear (> old 8-gear ceiling).
    assert_eq!(
        h.command("drive", json!({"target": "hauler", "throttle": 0.9}))["accepted"],
        true
    );
    assert_eq!(
        h.command("setInputs", json!({"target": "hauler", "id": 16, "value": [1.0, 0.0]}))["accepted"],
        true
    );
    h.step_n(20);
    assert_eq!(
        h.command("shift", json!({"target": "hauler", "gear": 12}))["accepted"],
        true
    );
    h.step_n(4);

    let tel = h.query("telemetry", json!({"target": "hauler"}));
    assert_eq!(tel["contacts"], 18);
    assert_eq!(tel["gear"], 12);
    assert!(tel["speed"].as_f64().unwrap() > 0.2, "unexpected speed: {tel}");

    // Inspect 18th wheel (index 17, > old 11 ceiling) and 16th part (id 16, > old 12 ceiling).
    let w17 = h.query("wheel", json!({"target": "hauler", "index": 17}));
    assert_eq!(w17["found"], true);
    assert_eq!(w17["id"], 18);
    assert_eq!(w17["airborne"], false);

    let p16 = h.query("part", json!({"target": "hauler", "id": 16}));
    assert_eq!(p16["found"], true);
    assert!((p16["force"][2].as_f64().unwrap() + 250.0).abs() < 1e-3);

    // Emit > 16 events (detach/activate wheel 18 repeatedly) and verify dynamic ring retains > 16 events.
    for _ in 0..10 {
        assert_eq!(
            h.command("detach", json!({"target": "hauler", "id": 18, "wheel": true}))["accepted"],
            true
        );
        assert_eq!(
            h.command("activate", json!({"target": "hauler", "id": 18, "wheel": true}))["accepted"],
            true
        );
    }
    let first_ev = h.query("events", json!({"target": "hauler", "after": 0}));
    assert_eq!(first_ev["found"], true);
    assert_eq!(first_ev["truncated"], false);
    assert_eq!(first_ev["sequence"], 1);

    // Verify PEVH v2 snapshot/restore bit-exact parity for 18 wheels, 12 gears, 16 parts, > 16 events.
    let snap = h.state.snapshot();
    let mid_physics = h.physics.clone();
    let mid_tick = h.tick;
    h.step_n(10);
    let end_digest = h.state.digest();

    let mut h2 = Harness::new(&proj, vec![]);
    h2.state.restore(&snap).unwrap();
    h2.physics = mid_physics;
    h2.tick = mid_tick;
    h2.step_n(10);
    assert_eq!(h2.state.digest(), end_digest);
}

#[cfg(feature = "render")]
#[test]
fn render_noop_registration_works() {
    crate::register_render();
    assert!(crate::render::STAGES.is_empty());
}
