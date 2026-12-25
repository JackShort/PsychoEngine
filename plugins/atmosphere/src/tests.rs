use crate::AtmospherePlugin;
use crate::schema::{
    AtmosphereConfig, CloudConfig, FlowConfig, GlobalRegionConfig, PrecipConfig, RegionConfig,
    StrikeConfig, SurfaceConfig, effect_bits, lane_bits, region_bits,
};
use crate::sim::AtmosphereState;
use glam::Vec3;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use world::arcade::Presentation;
use world::plugin::{
    InitCtx, PluginRegistry, PluginState, QueryCtx, SimPlugin, TickCtx,
    services::{AtmosphereField, LightFeed},
    typescript_declarations,
};
use world::{Physics, Project, Stage};

fn base_project(config: Option<Value>) -> Project {
    let mut p = world::fixtures::example();
    if let Some(v) = config {
        p.game
            .plugin_configs
            .insert("atmosphere".to_string(), v);
    }
    p
}

fn init_state(project: &Project) -> AtmosphereState {
    let cfg_val = project
        .game
        .plugin_configs
        .get("atmosphere")
        .cloned()
        .unwrap_or(Value::Null);
    let ctx = InitCtx {
        project,
        config: &cfg_val,
        seed: 73,
    };
    let boxed = AtmospherePlugin.init(&ctx).expect("init atmosphere");
    boxed
        .as_any()
        .downcast_ref::<AtmosphereState>()
        .expect("downcast AtmosphereState")
        .clone()
}

fn make_query_ctx<'a>(
    tick: u32,
    stage: &'a Stage,
    physics: &'a Physics,
    poses: &'a BTreeMap<String, Presentation>,
    states: &'a BTreeMap<&'static str, Box<dyn PluginState>>,
    registry: &'a PluginRegistry,
) -> QueryCtx<'a> {
    QueryCtx {
        tick,
        seed: 73,
        stage,
        physics,
        poses,
        states,
        registry,
    }
}

fn make_tick_ctx<'a>(
    tick: u32,
    stage: &'a Stage,
    physics: &'a mut Physics,
    poses: &'a mut BTreeMap<String, Presentation>,
    other_states: &'a BTreeMap<&'static str, Box<dyn PluginState>>,
    registry: &'a PluginRegistry,
) -> TickCtx<'a> {
    TickCtx {
        tick,
        dt: 1.0 / 60.0,
        seed: 73,
        stage,
        physics,
        poses,
        other_states,
        registry,
    }
}

// ============================================================================
// 1. Dormancy, Config Validation & Entity Component Ingestion
// ============================================================================

#[test]
fn dormant_by_default_and_activates_on_config_or_components() {
    let dormant = base_project(None);
    assert!(!AtmospherePlugin.is_active(&dormant));

    let disabled = base_project(Some(json!(false)));
    assert!(!AtmospherePlugin.is_active(&disabled));

    let enabled = base_project(Some(json!({})));
    assert!(AtmospherePlugin.is_active(&enabled));

    // Entity `PluginData["atmosphere.WeatherRegion"]` activates and ingests cleanly without pluginConfigs.
    let mut with_region = base_project(None);
    with_region.scene.entities.push(
        serde_json::from_value(json!({
            "id": "storm-beacon",
            "name": "StormBeacon",
            "components": {
                "Transform": {"translation": [15, 10, -5]},
                "PluginData": {
                    "atmosphere.WeatherRegion": {
                        "id": 7,
                        "shape": 2,
                        "radii": [40, 40, 40],
                        "rain": 0.9,
                        "wind": [12, 0, -4]
                    }
                }
            }
        }))
        .unwrap(),
    );
    assert!(AtmospherePlugin.is_active(&with_region));
    assert!(AtmospherePlugin.validate_project(&with_region).is_empty());

    let state = init_state(&with_region);
    let sample = state.sample(Vec3::new(15.0, 10.0, -5.0), 0.0);
    assert!((sample.rain - 0.9).abs() < 1e-5);
    assert!((sample.wind.x - 12.0).abs() < 1e-5);
    assert!((sample.wind.z + 4.0).abs() < 1e-5);

    // Native `pluginData["atmosphere.*"]` components ingest cleanly too.
    let mut with_native = base_project(Some(json!({})));
    with_native.scene.entities.push(
        serde_json::from_value(json!({
            "id": "shelter-shed",
            "name": "ShelterShed",
            "components": {
                "Transform": {"translation": [30, 2, 0]},
                "PluginData": {
                    "atmosphere.SurfaceReceiver": {
                        "id": 3,
                        "radii": [5, 3, 5],
                        "wetness": 0.65,
                        "snowCover": 0.2,
                        "shelter": true
                    }
                }
            }
        }))
        .unwrap(),
    );
    assert!(AtmospherePlugin.validate_project(&with_native).is_empty());
    let state2 = init_state(&with_native);
    let inside = state2.evaluate([30.0, 2.0, 0.0], false);
    assert_eq!(inside.surface, 1);
    assert_eq!(inside.sheltered, 1);
    assert!((inside.wet - 0.65).abs() < 1e-5);
    assert_eq!(inside.rain, 0.0);
}

#[test]
fn config_validation_catches_bad_bounds_and_missing_attach_targets() {
    let bad_wind_axis = base_project(Some(json!({
        "lanes": 255,
        "windAxis": [0, 0, 0]
    })));
    assert!(!AtmospherePlugin.validate_project(&bad_wind_axis).is_empty());

    let bad_attach = base_project(Some(json!({
        "regions": [{
            "id": 1,
            "attach": "nonexistent-actor"
        }]
    })));
    let issues = AtmospherePlugin.validate_project(&bad_attach);
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].rule, "atmosphere.attach");
}

// ============================================================================
// 2. Weather Field Sampling (`AtmosphereField`), Clouds, Flow, Shelter
// ============================================================================

#[test]
fn weather_field_evaluates_regions_priority_flow_clouds_and_shelter() {
    let cfg = AtmosphereConfig {
        seed: 73,
        lanes: lane_bits::ALL,
        wind_axis: [1.0, 0.0, 0.0],
        global: Some(GlobalRegionConfig {
            wind: Some([2.0, 0.0, 0.0]),
            rain: Some(0.1),
            ..Default::default()
        }),
        regions: vec![
            RegionConfig {
                id: 1,
                center: [0.0, 10.0, 0.0],
                radii: [50.0, 50.0, 50.0],
                shape: 1,
                priority: 1,
                fade: 10.0,
                wind: Some([10.0, 0.0, 4.0]),
                rain: Some(0.85),
                extinction: Some(0.05),
                flow: Some(FlowConfig {
                    axis: [0.0, 1.0, 0.0],
                    radius: 40.0,
                    radial: 0.0,
                    swirl: 15.0,
                    falloff: 1.0,
                }),
                precip: Some(PrecipConfig::default()),
                ..Default::default()
            },
            RegionConfig {
                id: 2,
                center: [0.0, 10.0, 0.0],
                radii: [15.0, 15.0, 15.0],
                shape: 2,
                priority: 10,
                fade: 0.0,
                snow: Some(0.9),
                rain: Some(0.0),
                ..Default::default()
            },
        ],
        clouds: vec![CloudConfig {
            id: 1,
            center: [0.0, 40.0, 0.0],
            extent: [80.0, 30.0, 80.0],
            shape: 2,
            coverage: 0.95,
            density: 0.5,
            shadow: 0.8,
            ..Default::default()
        }],
        surfaces: vec![SurfaceConfig {
            id: 1,
            center: [25.0, 2.0, 0.0],
            radii: [4.0, 4.0, 4.0],
            wetness: 0.25,
            shelter: true,
            ..Default::default()
        }],
        ..Default::default()
    };

    let proj = base_project(Some(serde_json::to_value(&cfg).unwrap()));
    let state = AtmosphereState::from_project(&proj, &cfg).unwrap();

    // Outside local regions: global baseline applies.
    let far = state.sample(Vec3::new(200.0, 10.0, 0.0), 1.0);
    assert!((far.wind.x - 2.0).abs() < 1e-4);
    assert!((far.rain - 0.1).abs() < 1e-4);
    assert_eq!(far.snow, 0.0);

    // Inside region 1 (outside sphere 2, off swirl axis): rain + swirl wind + cloud shadow!
    // Right-handed cross((0, 1, 0), (+20, 0, 0)) points along -Z, reducing Z wind below baseline 4.0.
    let storm = state.sample(Vec3::new(20.0, 10.0, 0.0), 1.0);
    assert!((storm.rain - 0.85).abs() < 1e-4);
    assert!(
        storm.wind.z < 4.0 - 0.5,
        "swirl should add tangential -Z wind at +X (got {:?})",
        storm.wind
    );
    assert!(storm.sun_strength < proj.game.environment.sun_strength);

    // Inside high-priority sphere 2: snow overrides rain!
    let eye = state.sample(Vec3::new(0.0, 10.0, 0.0), 1.0);
    assert!((eye.snow - 0.9).abs() < 1e-4);
    assert!(eye.rain < 1e-5);

    // Inside cloud bank altitude [40, 70]: nonzero cloud density!
    let in_cloud = state.sample(Vec3::new(0.0, 55.0, 0.0), 1.0);
    assert!(in_cloud.cloud_density > 0.05);

    // Inside shelter receiver: precipitation zeroed, wetness read from surface.
    let sheltered = state.sample(Vec3::new(25.0, 2.0, 0.0), 1.0);
    assert_eq!(sheltered.rain, 0.0);
    assert_eq!(sheltered.snow, 0.0);
    assert!((sheltered.wetness - 0.25).abs() < 1e-4);
}

/// Weather stays where it is when the origin of a streamed world moves, gusts and all.
#[test]
fn weather_keeps_its_place_when_the_frame_origin_moves() {
    let source = r#"function step(f) {
        const v = f.plugin("atmosphere"), o = f.level.stream.origin.map(c => c * 64), at = (x, y, z) => v.sample({ point: [x - o[0], y, z - o[2]] })
        if (f.tick === 1) {
            v.transition("drift", { id: 1, field: 8192, value: [12, 10, 0], duration: 300 })
            v.strike("bolt", { id: 4, startTick: 100, point: [14, 0, -8], height: 80, intensity: 1, decay: 60, lightLumens: 90000, lightRadius: 60 })
        }
        if (f.tick === 150) v.setSurface("pond", { id: 2, mask: 11, center: [-30 - o[0], 0, 5 - o[2]], radii: [4, 2, 4], wetness: 0.8 })
        const seen = [at(20, 10, 0), at(0, 55, 0), at(25, 2, 0), at(200, 10, 40), at(-30, 1, 5), at(61, 4, 12)]
        return { state: { seen, errors: Object.entries(f.results).filter(r => r[1] && r[1].accepted === false) } }
    }
    return { step }"#;
    let shed = json!({"id": "shed", "name": "Shed", "components": {"Transform": {"translation": [60, 2, 12]},
        "PluginData": {"atmosphere.SurfaceReceiver": {"id": 3, "radii": [5, 3, 5], "wetness": 0.65, "shelter": true}}}});
    let mut proj = base_project(Some(json!({
        "global": {"wind": [2, 0, 0], "gust": [3, 0, 1], "rain": 0.1},
        "regions": [{"id": 1, "center": [0, 10, 0], "radii": [50, 50, 50], "shape": 1, "priority": 1, "fade": 10, "wind": [10, 0, 4],
            "gust": [4, 1, 2], "rain": 0.85, "extinction": 0.05, "flow": {"axis": [0, 1, 0], "radius": 40, "swirl": 15, "falloff": 1}, "precip": {}}],
        "clouds": [{"id": 1, "center": [0, 40, 0], "extent": [80, 30, 80], "shape": 2, "coverage": 0.95, "density": 0.5, "shadow": 0.8}],
        "surfaces": [{"id": 1, "center": [25, 2, 0], "radii": [4, 4, 4], "wetness": 0.25, "shelter": true}],
    })));
    proj.scene.entities.push(serde_json::from_value(shed).unwrap());
    let mut registry = PluginRegistry::new();
    registry.register(AtmospherePlugin).unwrap();
    world::fixtures::streamed(proj, source, registry, 180, |run| {
        let state = run.plugin_state("atmosphere").unwrap().as_any().downcast_ref::<AtmosphereState>().unwrap();
        let mut places: Vec<_> = state.lights.iter().flat_map(|l| [l.position.to_array(), l.previous_position.to_array()]).collect();
        use crate::schema::{CLOUD, EVENT, REGION, SURFACE};
        for (group, center) in [(REGION, 1), (CLOUD, 1), (SURFACE, 0), (EVENT, 0)] {
            for j in 0..state.n[group] as usize {
                let row = state.p[crate::field::at(&state.p, group, j) + center];
                places.push([row[0], row[1], row[2]]);
            }
        }
        places
    });
}

// ============================================================================
// 3. Dynamic Lightning `LightFeed` & Flash Envelope
// ============================================================================

#[test]
fn lightning_strike_emits_dynamic_plugin_lights_and_tracks_previous_lumens() {
    let cfg = AtmosphereConfig {
        strikes: vec![StrikeConfig {
            id: 42,
            start_tick: 10,
            point: [12.0, 0.0, -8.0],
            height: 80.0,
            intensity: 1.0,
            attack: 2,
            decay: 8,
            seed: 9,
            listener: [0.0, 0.0, 0.0],
            speed: 343.0,
            cue: 1,
            light_lumens: 120_000.0,
            light_radius: 40.0,
        }],
        ..Default::default()
    };
    let proj = base_project(Some(serde_json::to_value(&cfg).unwrap()));
    let stage = Stage::from_project(&proj);
    let physics = Physics::new(Default::default()).unwrap();
    let poses = BTreeMap::new();
    let mut state = AtmosphereState::from_project(&proj, &cfg).unwrap();

    // Before start_tick (tick 9): no lights emitted.
    state.step_tick(9, &stage.weather, &physics, &poses);
    let mut lights = Vec::new();
    state.collect_lights(&mut lights);
    assert!(lights.is_empty());

    // During attack (tick 11): ramping up.
    state.step_tick(11, &stage.weather, &physics, &poses);
    lights.clear();
    state.collect_lights(&mut lights);
    assert_eq!(lights.len(), 1);
    let l11 = lights[0];
    assert_eq!(l11.id, 42);
    assert_eq!(l11.priority, 20);
    assert_eq!(l11.position, Vec3::new(12.0, 0.0, -8.0));
    assert!((l11.lumens - 60_000.0).abs() < 1.0);
    assert_eq!(l11.previous_lumens, 0.0);

    // At peak (tick 12): full 120k lumens, previous_lumens == tick 11 lumens!
    state.step_tick(12, &stage.weather, &physics, &poses);
    lights.clear();
    state.collect_lights(&mut lights);
    assert_eq!(lights.len(), 1);
    assert!((lights[0].lumens - 120_000.0).abs() < 1.0);
    assert!((lights[0].previous_lumens - l11.lumens).abs() < 1.0);

    // After decay completes (tick 21): lights cleared cleanly.
    state.step_tick(21, &stage.weather, &physics, &poses);
    lights.clear();
    state.collect_lights(&mut lights);
    assert!(lights.is_empty());
    assert_eq!(state.light_count, 0);

    // Lightning effect bit disabled suppresses flash light even at peak.
    let mut state2 = AtmosphereState::from_project(&proj, &cfg).unwrap();
    state2.p[3][0] = (effect_bits::ALL & !effect_bits::LIGHTNING) as f32;
    state2.step_tick(12, &stage.weather, &physics, &poses);
    lights.clear();
    state2.collect_lights(&mut lights);
    assert!(lights.is_empty());
}

// ============================================================================
// 4. Deterministic Binary Snapshot / Restore (`b"PEAT"`, `-0.0` Canon, Replay)
// ============================================================================

#[test]
fn snapshot_restore_is_bit_exact_and_replays_deterministically() {
    let cfg = AtmosphereConfig {
        preset: Some("harbour".into()),
        strikes: vec![StrikeConfig {
            id: 99,
            start_tick: 5,
            point: [4.0, 0.0, -10.0],
            light_lumens: 80_000.0,
            light_radius: 25.0,
            ..Default::default()
        }],
        ..Default::default()
    };
    let proj = base_project(Some(serde_json::to_value(&cfg).unwrap()));
    let stage = Stage::from_project(&proj);
    let physics = Physics::new(Default::default()).unwrap();
    let poses = BTreeMap::new();

    let mut a = AtmosphereState::from_project(&proj, &cfg).unwrap();
    for tick in 1..=6 {
        a.step_tick(tick, &stage.weather, &physics, &poses);
    }

    // Inject -0.0 and verify canonicalization produces identical digest.
    let mut a_neg_zero = a.clone();
    a_neg_zero.p[0][0] = -0.0;
    let snap_a = a.snapshot();
    assert_eq!(&snap_a[0..4], b"PEAT");
    assert_eq!(a.digest(), a_neg_zero.digest());

    // Restore into a blank state and confirm identical snapshot, lights, field grid, and future replay.
    let mut b = AtmosphereState::default();
    b.restore(&snap_a).unwrap();
    assert_eq!(b.snapshot(), snap_a);
    assert_eq!(b.grid_len, a.grid_len);
    assert_eq!(&b.grid[..b.grid_len], &a.grid[..a.grid_len]);
    assert_eq!(b.lights.len(), a.lights.len());
    assert_eq!(b.lights.len(), 1);

    for tick in 7..=40 {
        a.step_tick(tick, &stage.weather, &physics, &poses);
        b.step_tick(tick, &stage.weather, &physics, &poses);
        assert_eq!(a.digest(), b.digest(), "diverged at tick {tick}");
        assert_eq!(
            a.sample(Vec3::new(0.0, 10.0, 0.0), tick as f32 / 60.0),
            b.sample(Vec3::new(0.0, 10.0, 0.0), tick as f32 / 60.0),
        );
    }

    // Corrupt magic rejected cleanly.
    let mut bad = snap_a.clone();
    bad[0] = b'X';
    assert!(b.restore(&bad).is_err());
}

// ============================================================================
// 5. Psychoscript 27-Method Parity, Attachments, Transitions & TypeScript .d.ts
// ============================================================================

#[test]
fn psychoscript_commands_queries_attachments_transitions_and_dts() {
    let proj = base_project(Some(json!({})));
    let stage = Stage::from_project(&proj);
    let mut physics = Physics::new(Default::default()).unwrap();
    let mut poses = BTreeMap::new();
    poses.insert(
        "ship".into(),
        Presentation {
            translation: [100.0, 5.0, -20.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    );
    let mut reg = PluginRegistry::new();
    reg.register(AtmospherePlugin).unwrap();

    // TypeScript declarations include all 27 methods & 4 component schemas.
    let schema = AtmospherePlugin.script_schema();
    assert_eq!(schema.components.len(), 4);
    assert_eq!(schema.methods.len(), 27);
    let dts = typescript_declarations(&reg);
    for method in [
        "configure",
        "attach",
        "attachment",
        "branch",
        "budget",
        "cloud",
        "contribution",
        "effects",
        "enabled",
        "events",
        "field",
        "inspect",
        "profile",
        "removeCloud",
        "removeRegion",
        "removeSurface",
        "sample",
        "sampleBatch",
        "setCloud",
        "setFlow",
        "setPrecip",
        "setRegion",
        "setSurface",
        "status",
        "strike",
        "surface",
        "transition",
    ] {
        assert!(dts.contains(method), "missing {method} in generated .d.ts");
    }

    let other_states = BTreeMap::new();
    let mut state: Box<dyn PluginState> = Box::new(init_state(&proj));

    let run_cmd = |state: &mut Box<dyn PluginState>,
                   tick: u32,
                   method: &str,
                   args: Value,
                   physics: &mut Physics,
                   poses: &mut BTreeMap<String, Presentation>|
     -> Value {
        let mut ctx = make_tick_ctx(tick, &stage, physics, poses, &other_states, &reg);
        AtmospherePlugin
            .script_command(state.as_mut(), method, &args, &mut ctx)
            .unwrap()
    };

    let run_query = |state: &Box<dyn PluginState>,
                     tick: u32,
                     method: &str,
                     args: Value,
                     physics: &Physics,
                     poses: &BTreeMap<String, Presentation>|
     -> Value {
        let mut states = BTreeMap::new();
        states.insert("atmosphere", state.clone());
        let ctx = make_query_ctx(tick, &stage, physics, poses, &states, &reg);
        AtmospherePlugin
            .script_query(state.as_ref(), method, &args, &ctx)
            .unwrap()
    };

    // 1. configure
    let r = run_cmd(
        &mut state,
        1,
        "configure",
        json!({"seed": 123, "lanes": 255, "windAxis": [1, 0, 0], "layers": 2}),
        &mut physics,
        &mut poses,
    );
    assert_eq!(r["accepted"], true);

    // 2. setRegion + setFlow + setPrecip
    let r = run_cmd(
        &mut state,
        1,
        "setRegion",
        json!({
            "id": 1,
            "mask": region_bits::CENTER | region_bits::RADII | region_bits::RAIN | region_bits::WIND,
            "center": [0, 10, 0],
            "radii": [30, 30, 30],
            "rain": 0.75,
            "wind": [8, 0, 0]
        }),
        &mut physics,
        &mut poses,
    );
    assert_eq!(r["accepted"], true);
    assert_eq!(
        run_cmd(
            &mut state,
            1,
            "setFlow",
            json!({"id": 1, "axis": [0, 1, 0], "radius": 25, "swirl": 6}),
            &mut physics,
            &mut poses,
        )["accepted"],
        true
    );
    assert_eq!(
        run_cmd(
            &mut state,
            1,
            "setPrecip",
            json!({"id": 1, "size": [0.03, 0.06, 0.04], "speed": [10, 2.5, 14], "response": [0.9, 1.0, 0.4], "impact": 0.8, "splash": 0.7}),
            &mut physics,
            &mut poses,
        )["accepted"],
        true
    );

    // 3. attach region 1 to live actor "ship" + verify controlled center edit rejected!
    assert_eq!(
        run_cmd(
            &mut state,
            1,
            "attach",
            json!({"id": 1, "kind": 1, "target": "ship", "offset": [0, 2, 0], "orient": true}),
            &mut physics,
            &mut poses,
        )["accepted"],
        true
    );
    assert_eq!(
        run_cmd(
            &mut state,
            1,
            "setRegion",
            json!({"id": 1, "mask": region_bits::CENTER, "center": [5, 5, 5]}),
            &mut physics,
            &mut poses,
        )["accepted"],
        false,
        "editing center while attached must be rejected"
    );

    // Step tick 1: region 1 follows ship to [100, 7, -20]
    {
        let mut ctx = make_tick_ctx(1, &stage, &mut physics, &mut poses, &other_states, &reg);
        AtmospherePlugin
            .post_physics(state.as_mut(), &mut ctx)
            .unwrap();
    }
    let att = run_query(
        &state,
        1,
        "attachment",
        json!({"id": 1, "kind": 1}),
        &physics,
        &poses,
    );
    assert_eq!(att["attached"], true);
    assert_eq!(att["available"], true);
    assert_eq!(att["target"], "ship");
    let insp = run_query(&state, 1, "inspect", json!({"id": 1}), &physics, &poses);
    assert_eq!(insp["center"], json!([100.0, 7.0, -20.0]));

    // 4. transition on rain: 0.75 -> 0.25 over 10 ticks (linear)
    assert_eq!(
        run_cmd(
            &mut state,
            1,
            "transition",
            json!({"id": 1, "cloud": false, "field": region_bits::RAIN, "value": [0.25, 0, 0], "duration": 10, "easing": 0}),
            &mut physics,
            &mut poses,
        )["accepted"],
        true
    );
    for tick in 2..=6 {
        let mut ctx = make_tick_ctx(tick, &stage, &mut physics, &mut poses, &other_states, &reg);
        AtmospherePlugin
            .post_physics(state.as_mut(), &mut ctx)
            .unwrap();
    }
    let mid = run_query(
        &state,
        6,
        "sample",
        json!({"point": [100, 7, -20]}),
        &physics,
        &poses,
    );
    assert!((mid["rain"].as_f64().unwrap() - 0.5).abs() < 1e-4);

    // 5. setCloud, setSurface, strike, queries (sampleBatch, field, status, budget, profile, cloud, surface, events, branch, contribution)
    assert_eq!(
        run_cmd(
            &mut state,
            6,
            "setCloud",
            json!({"id": 1, "mask": 3, "center": [100, 40, -20], "extent": [60, 30, 60]}),
            &mut physics,
            &mut poses,
        )["accepted"],
        true
    );
    assert_eq!(
        run_cmd(
            &mut state,
            6,
            "setSurface",
            json!({"id": 1, "mask": 11, "center": [100, 7, -20], "radii": [10, 10, 10], "wetness": 0.4}),
            &mut physics,
            &mut poses,
        )["accepted"],
        true
    );
    assert_eq!(
        run_cmd(
            &mut state,
            6,
            "strike",
            json!({"id": 5, "startTick": 8, "point": [100, 0, -20], "lightLumens": 50000}),
            &mut physics,
            &mut poses,
        )["accepted"],
        true
    );
    {
        let mut ctx = make_tick_ctx(8, &stage, &mut physics, &mut poses, &other_states, &reg);
        AtmospherePlugin
            .post_physics(state.as_mut(), &mut ctx)
            .unwrap();
    }

    let batch = run_query(
        &state,
        8,
        "sampleBatch",
        json!({"size": 2, "points": [[100, 7, -20], [500, 0, 500], [0, 0, 0], [0, 0, 0]]}),
        &physics,
        &poses,
    );
    assert_eq!(batch["size"], 2);
    assert_eq!(batch["surfaceAvailable"][0], true);
    assert_eq!(batch["surfaceAvailable"][1], false);

    let field_q = run_query(
        &state,
        8,
        "field",
        json!({"point": [0, 40, 0]}),
        &physics,
        &poses,
    );
    assert_eq!(field_q["inside"], true);

    let status_q = run_query(&state, 8, "status", json!({}), &physics, &poses);
    assert_eq!(status_q["regions"], 1);
    assert_eq!(status_q["clouds"], 1);
    assert_eq!(status_q["surfaces"], 1);
    assert_eq!(status_q["events"], 1);

    let budget_q = run_query(&state, 8, "budget", json!({}), &physics, &poses);
    assert_eq!(budget_q["stormBytes"], 4096);
    assert!(budget_q["activeTransitions"].as_u64().unwrap() >= 1);

    let prof_q = run_query(&state, 8, "profile", json!({"id": 1}), &physics, &poses);
    assert_eq!(prof_q["authored"], true);

    let cloud_q = run_query(&state, 8, "cloud", json!({"id": 1}), &physics, &poses);
    assert_eq!(cloud_q["found"], true);

    let surf_q = run_query(&state, 8, "surface", json!({"id": 1}), &physics, &poses);
    assert_eq!(surf_q["found"], true);

    let ev_q = run_query(
        &state,
        8,
        "events",
        json!({"from": 0, "to": 100}),
        &physics,
        &poses,
    );
    assert_eq!(ev_q["found"], true);
    assert_eq!(ev_q["id"], 5);

    let br_q = run_query(
        &state,
        8,
        "branch",
        json!({"id": 5, "index": 2}),
        &physics,
        &poses,
    );
    assert_eq!(br_q["found"], true);
    assert!(br_q["branchId"].as_u64().unwrap() >= 1);

    let contrib_q = run_query(
        &state,
        8,
        "contribution",
        json!({"point": [100, 7, -20], "kind": 1}),
        &physics,
        &poses,
    );
    assert_eq!(contrib_q["found"], true);

    // 6. effects, enabled, remove*
    assert_eq!(
        run_cmd(
            &mut state,
            8,
            "effects",
            json!({"effects": 15, "flashGain": 0.5, "layers": 1}),
            &mut physics,
            &mut poses,
        )["accepted"],
        true
    );
    assert_eq!(
        run_cmd(
            &mut state,
            8,
            "enabled",
            json!({"active": false}),
            &mut physics,
            &mut poses,
        )["accepted"],
        true
    );
    assert_eq!(
        run_cmd(&mut state, 8, "removeRegion", json!({"id": 1}), &mut physics, &mut poses)["accepted"],
        true
    );
    assert_eq!(
        run_cmd(&mut state, 8, "removeCloud", json!({"id": 1}), &mut physics, &mut poses)["accepted"],
        true
    );
    assert_eq!(
        run_cmd(&mut state, 8, "removeSurface", json!({"id": 1}), &mut physics, &mut poses)["accepted"],
        true
    );
}

#[test]
fn carry_preserves_atmosphere_state_across_levels_when_requested() {
    let cfg = AtmosphereConfig {
        preset: Some("mountain".into()),
        ..Default::default()
    };
    let proj = base_project(Some(serde_json::to_value(&cfg).unwrap()));
    let prev: Box<dyn PluginState> = Box::new(AtmosphereState::from_project(&proj, &cfg).unwrap());
    let mut next: Box<dyn PluginState> = Box::new(AtmosphereState::default());

    let mut carry = world::levels::Carry::default();
    AtmospherePlugin.carry(prev.as_ref(), next.as_mut(), &carry).unwrap();
    assert!(!next.as_any().downcast_ref::<AtmosphereState>().unwrap().initialized);

    carry.weather = true;
    AtmospherePlugin.carry(prev.as_ref(), next.as_mut(), &carry).unwrap();
    assert_eq!(prev.digest(), next.digest());
}

// ============================================================================
// 6. Authoring & Cooker Tests (`#[cfg(feature = "author")]`)
// ============================================================================

#[cfg(feature = "author")]
mod author_tests {
    use super::*;
    use crate::author::{
        apply_atmosphere_edit, cook_handle, inspect_authored, preset_deck, sample_authored,
        thunder_audio_preset,
    };
    use engine::plugin::{AuthorPlugin, CommandRegistry, SchemaRegistry};

    #[test]
    fn registries_accept_all_atmosphere_commands_and_schemas() {
        let mut cmds = CommandRegistry::new();
        let mut schemas = SchemaRegistry::new();
        AtmospherePlugin.register_commands(&mut cmds).unwrap();
        AtmospherePlugin.register_schemas(&mut schemas).unwrap();

        for name in [
            "atmosphere.describe",
            "atmosphere.create",
            "atmosphere.edit",
            "atmosphere.validate",
            "atmosphere.frames",
            "atmosphere.compile",
            "atmosphere.timeline",
            "atmosphere.configure",
            "atmosphere.clear",
            "atmosphere.inspect",
            "atmosphere.sample",
            "atmosphere.query",
        ] {
            assert!(cmds.get(name).is_some(), "missing command {name}");
        }
        for comp in [
            "atmosphere.WeatherRegion",
            "atmosphere.CloudVolume",
            "atmosphere.SurfaceReceiver",
            "atmosphere.LightningAnchor",
        ] {
            assert!(schemas.get(comp).is_some(), "missing schema {comp}");
        }
    }

    #[test]
    fn cooker_presets_describe_validate_and_compile() {
        let desc = cook_handle("describe", &json!({"section": "region"})).unwrap();
        assert_eq!(desc["schema"], 1);
        assert_eq!(desc["presets"], json!(["harbour", "mountain"]));
        assert!(desc["fields"]["wind"].is_object());
        assert_eq!(desc["audioPresets"]["thunder"], thunder_audio_preset());

        for name in ["harbour", "mountain"] {
            let created = cook_handle("create", &json!({"preset": name})).unwrap();
            let deck = &created["source"];
            assert_eq!(*deck, preset_deck(name).unwrap());

            let validated = cook_handle("validate", &json!({"source": deck})).unwrap();
            assert_eq!(validated["gridCells"], 245);

            let compiled = cook_handle("compile", &json!({"source": deck, "count": 2})).unwrap();
            assert_eq!(
                compiled["commands"]["rows"][0]["commands"]
                    .as_array()
                    .unwrap()
                    .len(),
                7
            );
            if name == "harbour" {
                assert_eq!(
                    compiled["commands"]["rows"][1]["commands"],
                    json!([{"name": "setRegion", "args": {"id": 1, "mask": 8192, "center": [-239.6, 40.0, 0.0]}}])
                );
            }
            // Compiled pluginConfig must itself validate as a native AtmosphereConfig!
            let pcfg = AtmosphereConfig::from_value(&compiled["pluginConfig"]).unwrap();
            pcfg.validate().unwrap();
        }
    }

    #[test]
    fn cooker_interruption_switch_timing_and_constraints() {
        let created = cook_handle(
            "create",
            &json!({
                "preset": "harbour",
                "patch": {
                    "region": {"rain": 0},
                    "tracks": [
                        {"section": "region", "start": 0, "ticks": 120, "ease": "linear", "fields": {"rain": 1}},
                        {"section": "cloud", "start": 20, "ticks": 40, "ease": "smoothstep", "switchTick": 43, "fields": {"shape": 4, "density": 0.29}},
                        {"section": "region", "start": 60, "ticks": 60, "ease": "linear", "fields": {"rain": 0}}
                    ]
                }
            }),
        )
        .unwrap();
        let frames = cook_handle(
            "frames",
            &json!({"source": created["source"], "ticks": [90, 43, 42, 60, 120]}),
        )
        .unwrap();
        let q = &frames["frames"]["rows"];
        assert_eq!(q[0]["frame"]["region"]["rain"], 0.25);
        assert_eq!(q[1]["frame"]["cloud"]["shape"], 4);
        assert_eq!(q[2]["frame"]["cloud"]["shape"], 2);
        assert_eq!(q[3]["frame"]["region"]["rain"], 0.5);
        assert_eq!(q[4]["frame"]["region"]["rain"], 0);

        // 48 kHz sample-accurate thunder delay timing
        let mut d = preset_deck("harbour").unwrap();
        d["audio"]["timing"] = json!("sample");
        d["strikes"][0]["point"] = json!([0, 0, 0]);
        let tl = cook_handle("timeline", &json!({"source": d, "listener": [0, 0, 4]})).unwrap();
        let e = &tl["timeline"]["events"][0];
        assert_eq!(e["offsetSamples"], 560);
        assert_eq!(e["dueTick"], 601);
        assert_eq!(e["guestThunderTick"], 602);
        assert_eq!(e["lateIfConfirmedNextTick"], true);

        // Field & curve constraint rejections
        let mtn = preset_deck("mountain").unwrap();
        // Lifted grid resolution cap: [8, 8, 8] (512 cells) and [512, 1, 1] are accepted.
        let large_grid = cook_handle(
            "edit",
            &json!({"source": mtn, "patch": {"configure": {"resolution": [8, 8, 8]}}}),
        )
        .unwrap();
        assert_eq!(large_grid["report"]["gridCells"], 512);
        let wide_grid = cook_handle(
            "edit",
            &json!({"source": mtn, "patch": {"configure": {"resolution": [512, 1, 1]}}}),
        )
        .unwrap();
        assert_eq!(wide_grid["report"]["gridCells"], 512);

        for patch in [
            json!({"configure": {"windAxis": [0, 0, 0], "lanes": 255}}),
            json!({"configure": {"resolution": [513, 1, 1]}}),
            json!({"configure": {"span": [9, 0.1, 20], "fade": 2}}),
            json!({"open": {"id": 3}}),
            json!({"region": {"fade": 700}}),
            json!({"upper": {"id": 1}}),
            json!({"region": {"snwo": 0.3}}),
            json!({"tracks": [{"section": "cloud", "start": 22, "ticks": 2, "ease": "linear", "fields": {"shape": 3}}]}),
            json!({"tracks": [{"section": "region", "start": 22, "ticks": 2, "ease": "linear", "fields": {"fade": 700}}]}),
        ] {
            assert!(cook_handle("edit", &json!({"source": mtn, "patch": patch})).is_err());
        }
    }

    #[test]
    fn project_configure_inspect_sample_and_clear_via_patch_op() {
        let mut proj = base_project(None);
        let edit_res = apply_atmosphere_edit(
            &mut proj,
            "atmosphere.configure",
            &json!({"value": {"preset": "harbour"}}),
        )
        .unwrap();
        assert_eq!(edit_res["preset"], "harbour");
        assert!(proj.game.plugin_configs.contains_key("atmosphere"));

        let insp = inspect_authored(&proj, "rev-1").unwrap();
        assert_eq!(insp["configured"], true);
        assert_eq!(insp["active"], true);

        let sampled = sample_authored(
            &proj,
            "rev-1",
            &json!({"tick": 10, "points": [[-240, 40, 0], [0, 2, 0]]}),
        )
        .unwrap();
        assert_eq!(sampled["samples"].as_array().unwrap().len(), 2);
        assert!(sampled["samples"][0]["rain"].as_f64().unwrap() > 0.5);

        AtmospherePlugin
            .patch_op("atmosphere.clear", &json!({}), &mut proj)
            .unwrap()
            .unwrap();
        assert!(!proj.game.plugin_configs.contains_key("atmosphere"));
        assert!(
            AtmospherePlugin
                .patch_op("atmosphere.clear", &json!({}), &mut proj)
                .unwrap()
                .is_err()
        );
    }
}

// ============================================================================
// 7. Naga WGSL Parse & Validation of EVERY Shader
// ============================================================================

fn validate_wgsl(name: &str, src: &str) {
    assert!(
        !src.contains("oe:repeat"),
        "{name} still contains legacy oe:repeat macro!"
    );
    let module = naga::front::wgsl::parse_str(src).unwrap_or_else(|e| {
        panic!("WGSL parse error in {name}:\n{}", e.emit_to_string(src))
    });
    let mut validator = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    );
    validator.validate(&module).unwrap_or_else(|e| {
        panic!(
            "WGSL validation error in {name}:\n{}",
            e.emit_to_string(src)
        )
    });
}

#[test]
fn standalone_noise_shader_validates_with_naga() {
    let src = format!(
        "{}\n{}",
        include_str!("../shaders/hash.wgsl"),
        include_str!("../shaders/stormNoise.wgsl")
    );
    validate_wgsl("stormNoise.wgsl", &src);
}

#[cfg(feature = "render")]
#[test]
fn all_10_linked_wgsl_shaders_validate_with_naga_and_render_plugin_dormancy() {
    use render::plugin::RenderPlugin;

    let all = crate::render::shaders::all_linked_shaders();
    assert_eq!(all.len(), 10);
    for (name, src) in &all {
        validate_wgsl(name, src);
    }

    let dormant = base_project(None);
    assert!(!RenderPlugin::is_active(&AtmospherePlugin, &dormant));
    let disabled = base_project(Some(json!(false)));
    assert!(!RenderPlugin::is_active(&AtmospherePlugin, &disabled));
    let active = base_project(Some(json!({})));
    assert!(RenderPlugin::is_active(&AtmospherePlugin, &active));
}

// ============================================================================
// 8. Live wgpu Pipeline & Bind Group Validation Against Core Group 0 Layout
// ============================================================================

#[cfg(all(feature = "render", not(target_arch = "wasm32")))]
#[test]
fn wgpu_all_10_pipelines_and_bind_groups_validate_against_core_group0() {
    use render::plugin::{FrameView, GpuCtx, RenderPlugin, create_plugin_frame_bind_group_layout};
    use std::sync::Arc;
    use std::task::{Context, Poll, Wake, Waker};

    struct NoopWake;
    impl Wake for NoopWake {
        fn wake(self: Arc<Self>) {}
    }
    fn wait<F: std::future::Future>(f: F) -> F::Output {
        let mut f = std::pin::pin!(f);
        let waker = Waker::from(Arc::new(NoopWake));
        let mut cx = Context::from_waker(&waker);
        loop {
            if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                return v;
            }
            std::thread::yield_now();
        }
    }

    card_turn::take();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter = match wait(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) {
        Ok(adapter) => adapter,
        Err(e) => {
            without_gpu(e);
            return;
        }
    };
    let opened = wait(render::broken_off::request_device(&adapter, &wgpu::DeviceDescriptor::default()));
    let (device, queue) = opened.unwrap_or_else(|e| panic!("the graphics card did not open: {e}"));

    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let group0_layout = create_plugin_frame_bind_group_layout(&device);
    let gpu = GpuCtx {
        device: &device,
        queue: &queue,
        hdr_format: wgpu::TextureFormat::Rgba16Float,
        depth_format: wgpu::TextureFormat::Depth32Float,
        extent: [128, 72],
        frame_bind_group_layout: &group0_layout,
    };

    let proj = base_project(Some(json!({"preset": "harbour"})));
    let state = init_state(&proj);
    let mut inst = AtmospherePlugin.create(&gpu, &proj).unwrap();
    inst.prepare(&gpu, Some(&state), &FrameView::default());
    assert_eq!(inst.report()["active"], true);
    assert_eq!(inst.report()["extent"], json!([128, 72]));

    inst.resize(&gpu, [256, 144]);
    assert_eq!(inst.report()["extent"], json!([256, 144]));

    // Build a valid core @group(0) frame bind group + live HDR/motion/depth targets
    // and encode all 3 render stages (all 10 compute + draw passes) on a real CommandEncoder.
    let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("test-frame-uniform"),
        size: 65_536,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let storage_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("test-frame-storage"),
        size: 65_536,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mk_tex = |label, extent: [u32; 3], format, usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: extent[0],
                height: extent[1],
                depth_or_array_layers: extent[2],
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
    };
    let hdr_tex = mk_tex(
        "test-hdr",
        [256, 144, 1],
        wgpu::TextureFormat::Rgba16Float,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::TEXTURE_BINDING,
    );
    let motion_tex = mk_tex(
        "test-motion",
        [256, 144, 1],
        wgpu::TextureFormat::Rgba16Float,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    let depth_tex = mk_tex(
        "test-depth",
        [256, 144, 1],
        wgpu::TextureFormat::Depth32Float,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
    );
    let sky_tex = mk_tex(
        "test-sky",
        [8, 8, 1],
        wgpu::TextureFormat::Rgba16Float,
        wgpu::TextureUsages::TEXTURE_BINDING,
    );
    let float_arr_tex = mk_tex(
        "test-float-arr",
        [8, 8, 2],
        wgpu::TextureFormat::Rgba16Float,
        wgpu::TextureUsages::TEXTURE_BINDING,
    );
    let depth_arr_tex = mk_tex(
        "test-depth-arr",
        [8, 8, 2],
        wgpu::TextureFormat::Depth32Float,
        wgpu::TextureUsages::TEXTURE_BINDING,
    );
    let hdr_view = hdr_tex.create_view(&Default::default());
    let motion_view = motion_tex.create_view(&Default::default());
    let depth_view = depth_tex.create_view(&Default::default());
    let sky_view = sky_tex.create_view(&Default::default());
    let float_arr_view = float_arr_tex.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    });
    let depth_arr_view = depth_arr_tex.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    });
    let filter_sam = device.create_sampler(&wgpu::SamplerDescriptor {
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    let cmp_sam = device.create_sampler(&wgpu::SamplerDescriptor {
        compare: Some(wgpu::CompareFunction::LessEqual),
        ..Default::default()
    });
    let frame_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("test-frame-bg"),
        layout: &group0_layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: uniform_buf.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::Sampler(&cmp_sam) },
            wgpu::BindGroupEntry { binding: 6, resource: storage_buf.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 13, resource: storage_buf.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 22, resource: wgpu::BindingResource::TextureView(&sky_view) },
            wgpu::BindGroupEntry { binding: 23, resource: wgpu::BindingResource::Sampler(&filter_sam) },
            wgpu::BindGroupEntry { binding: 28, resource: storage_buf.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 29, resource: storage_buf.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 33, resource: wgpu::BindingResource::TextureView(&depth_arr_view) },
            wgpu::BindGroupEntry { binding: 34, resource: wgpu::BindingResource::Sampler(&cmp_sam) },
            wgpu::BindGroupEntry { binding: 37, resource: wgpu::BindingResource::TextureView(&depth_arr_view) },
            wgpu::BindGroupEntry { binding: 39, resource: wgpu::BindingResource::TextureView(&depth_arr_view) },
            wgpu::BindGroupEntry { binding: 44, resource: uniform_buf.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 45, resource: wgpu::BindingResource::TextureView(&float_arr_view) },
            wgpu::BindGroupEntry { binding: 46, resource: uniform_buf.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 47, resource: wgpu::BindingResource::TextureView(&sky_view) },
        ],
    });
    let pass_ctx = render::plugin::RenderPassCtx {
        device: &device,
        queue: &queue,
        frame_uniform: &uniform_buf,
        frame_bind_group: &frame_bg,
        hdr_color_view: &hdr_view,
        hdr_color_texture: &hdr_tex,
        depth_view: &depth_view,
        depth_texture: &depth_tex,
        motion_view: &motion_view,
        sampler_repeat: &filter_sam,
        sampler_clamp: &filter_sam,
        shadow_near_view: None,
        shadow_far_view: None,
        shadow_filter_sampler: None,
        lights_buffer: None,
        light_clusters_buffer: None,
        box_bvh_buffer: None,
        vertex_delta_buffer: None,
        extent: [256, 144],
    };
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("test-pe-atmosphere-encode"),
    });
    inst.encode(render::plugin::RenderStage::PreCompute, &mut encoder, &pass_ctx);
    inst.encode(render::plugin::RenderStage::SkyAndAtmosphere, &mut encoder, &pass_ctx);
    inst.encode(render::plugin::RenderStage::Translucent, &mut encoder, &pass_ctx);
    queue.submit(Some(encoder.finish()));
    assert_eq!(inst.report()["noiseReady"], true);
    assert_eq!(inst.report()["passesEncoded"], 10);

    // Also exercise dynamic GPU buffer & 2-column cloud atlas growth with > 8
    // regions, clouds, surfaces, and strikes on the live wgpu device.
    let big_cfg = json!({
        "resolution": [10, 8, 8],
        "layers": 2,
        "regions": (1..=12).map(|i| json!({
            "id": i, "center": [i as f32 * 30.0, 10.0, 0.0], "radii": [20.0, 20.0, 20.0],
            "rain": 0.6, "wind": [5.0, 0.0, 1.0],
            "flow": {"axis": [0.0, 1.0, 0.0], "radius": 18.0, "swirl": 6.0, "falloff": 1.0}
        })).collect::<Vec<_>>(),
        "clouds": (1..=12).map(|i| json!({
            "id": i, "center": [i as f32 * 30.0, 60.0, 0.0], "extent": [25.0, 15.0, 25.0],
            "coverage": 0.8, "density": 0.6, "layer": if i <= 6 { 1 } else { 2 }
        })).collect::<Vec<_>>(),
        "surfaces": (1..=12).map(|i| json!({
            "id": i, "center": [i as f32 * 30.0, 0.0, 0.0], "radii": [8.0, 2.0, 8.0],
            "wetness": 0.7
        })).collect::<Vec<_>>(),
        "strikes": (1..=12).map(|i| json!({
            "id": i, "startTick": 0, "point": [i as f32 * 30.0, 0.0, 0.0],
            "height": 60.0, "intensity": 1.0, "attack": 1, "decay": 15,
            "lightLumens": 50000.0, "lightRadius": 24.0
        })).collect::<Vec<_>>(),
    });
    let big_proj = base_project(Some(big_cfg));
    let mut big_state = init_state(&big_proj);
    let big_stage = Stage::from_project(&big_proj);
    let big_phys = Physics::new(Default::default()).unwrap();
    let big_poses = BTreeMap::new();
    big_state.step_tick(1, &big_stage.weather, &big_phys, &big_poses);
    inst.prepare(&gpu, Some(&big_state), &FrameView::default());
    assert_eq!(inst.report()["cloudAtlasSlots"], 16);
    assert_eq!(inst.report()["spriteSlots"], 19_968);
    assert!(inst.report()["stormBufferBytes"].as_u64().unwrap() > crate::schema::STORM_GPU_BYTES);

    let mut big_encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("test-pe-atmosphere-encode-big"),
    });
    inst.encode(render::plugin::RenderStage::PreCompute, &mut big_encoder, &pass_ctx);
    inst.encode(render::plugin::RenderStage::SkyAndAtmosphere, &mut big_encoder, &pass_ctx);
    inst.encode(render::plugin::RenderStage::Translucent, &mut big_encoder, &pass_ctx);
    queue.submit(Some(big_encoder.finish()));

    let err = wait(scope.pop());
    assert!(
        err.is_none(),
        "pe-atmosphere wgpu pipeline/bind-group validation failed: {err:?}"
    );
}

// ============================================================================
// 9. Lifted Caps Verification (> 8 Regions/Clouds/Surfaces/Strikes, > 256 Grid Cells)
// ============================================================================

#[test]
fn lifted_caps_many_regions_clouds_surfaces_strikes_and_large_grid() {
    use crate::schema::{CLOUD, EVENT, REGION, STORM_ROWS, SURFACE, TRAVEL_STRIDE};

    let mut cfg = AtmosphereConfig {
        resolution: [10, 8, 8], // 640 cells > legacy 256
        layers: 2,
        ..Default::default()
    };
    for i in 1..=12u32 {
        let x = i as f32 * 40.0;
        cfg.regions.push(RegionConfig {
            id: i,
            center: [x, 10.0, 0.0],
            radii: [15.0, 15.0, 15.0],
            fade: 2.0,
            rain: Some(0.1 + 0.05 * i as f32),
            wind: Some([i as f32, 0.0, 0.0]),
            flow: Some(FlowConfig {
                axis: [0.0, 1.0, 0.0],
                radius: 12.0,
                radial: 0.0,
                swirl: 4.0,
                falloff: 1.0,
            }),
            ..Default::default()
        });
        cfg.clouds.push(CloudConfig {
            id: i,
            center: [x, 40.0, 0.0],
            extent: [20.0, 15.0, 20.0],
            coverage: 0.9,
            density: 0.8,
            shadow: 0.7,
            layer: if i <= 6 { 1 } else { 2 },
            ..Default::default()
        });
        cfg.surfaces.push(SurfaceConfig {
            id: i,
            center: [x, 0.0, 0.0],
            radii: [8.0, 4.0, 8.0],
            wetness: 0.05 * i as f32,
            shelter: i == 12,
            ..Default::default()
        });
        cfg.strikes.push(StrikeConfig {
            id: i,
            start_tick: 1,
            point: [x, 0.0, 0.0],
            height: 60.0,
            intensity: 1.0,
            attack: 1,
            decay: 15,
            seed: i,
            listener: [0.0, 0.0, 0.0],
            speed: 343.0,
            cue: i,
            light_lumens: 60_000.0,
            light_radius: 25.0,
        });
    }
    cfg.validate().expect("12-each atmosphere config must validate");

    let proj = base_project(Some(serde_json::to_value(&cfg).unwrap()));
    let stage = Stage::from_project(&proj);
    let physics = Physics::new(Default::default()).unwrap();
    let poses = BTreeMap::new();
    let mut state = AtmosphereState::from_project(&proj, &cfg).unwrap();

    assert_eq!(state.n[REGION], 13); // 1 global + 12 local
    assert_eq!(state.n[CLOUD], 12);
    assert_eq!(state.n[SURFACE], 12);
    assert_eq!(state.n[EVENT], 12);
    assert!(state.p.len() > STORM_ROWS);
    assert_eq!(state.resolution, [10, 8, 8]);
    assert!(state.grid_len > 12);
    assert_eq!(
        state.sprite_partition(),
        [12_288, 12_288 + 12 * 256, 12_288 + 24 * 256, 12_288 + 24 * 256 + 12 * 128]
    );

    // Step tick 2 (strikes peak & travel cohorts populate for all 13 regions).
    state.step_tick(2, &stage.weather, &physics, &poses);
    assert!(state.travel.len() >= 13 * TRAVEL_STRIDE);

    // All 12 lightning strikes emit active dynamic lights.
    let mut lights = Vec::new();
    state.collect_lights(&mut lights);
    assert_eq!(lights.len(), 12);

    // Sampling at the 11th region/cloud/surface (beyond old CAP=8) reflects authored values.
    let s11 = state.sample(Vec3::new(11.0 * 40.0, 10.0, 0.0), 2.0 / 60.0);
    assert!((s11.rain - 0.65).abs() < 1e-3);
    assert!(s11.wind.x > 10.0);
    let surf12 = state.sample(Vec3::new(12.0 * 40.0, 1.0, 0.0), 2.0 / 60.0);
    assert_eq!(surf12.rain, 0.0, "12th surface shelter must occlude rain");
    assert!((surf12.wetness - 0.6).abs() < 1e-3);

    // Schedule 12 simultaneous transitions (> old CAP=8).
    for i in 1..=12u32 {
        let ack = state.execute_command(
            "transition",
            &json!({"id": i, "cloud": false, "field": 16, "value": [0.9, 0.0, 0.0], "duration": 20}),
            2,
            &physics,
            &poses,
        );
        assert_eq!(ack["accepted"], true, "transition {i} must be accepted");
    }
    assert_eq!(state.transitions.len(), 12);
    state.step_tick(12, &stage.weather, &physics, &poses);

    // Snapshot & restore must round-trip dynamically grown state bit-for-bit.
    let snap = state.snapshot();
    let mut restored = AtmosphereState::default();
    restored.restore(&snap).expect("restore grown atmosphere snapshot");
    assert_eq!(restored.n, state.n);
    assert_eq!(restored.p, state.p);
    assert_eq!(restored.travel, state.travel);
    assert_eq!(restored.transitions.len(), state.transitions.len());
    assert_eq!(
        restored.sample(Vec3::new(11.0 * 40.0, 10.0, 0.0), 12.0 / 60.0).rain,
        state.sample(Vec3::new(11.0 * 40.0, 10.0, 0.0), 12.0 / 60.0).rain,
    );
}

/// Leaves a test out for want of a graphics card. The test runner hides what a passing test prints, so
/// this writes past it. `PSYCHOENGINE_TESTS_NEED_GPU=1` makes the missing card a failure.
#[cfg(all(feature = "render", not(target_arch = "wasm32")))]
pub(crate) fn without_gpu(why: impl std::fmt::Display) {
    let need = std::env::var("PSYCHOENGINE_TESTS_NEED_GPU").is_ok_and(|v| v == "1");
    assert!(!need, "no graphics card for this test, and PSYCHOENGINE_TESTS_NEED_GPU=1 asks for one: {why}");
    let thread = std::thread::current();
    let test = thread.name().unwrap_or("test");
    let _ = std::io::Write::write_all(&mut std::io::stderr(), format!("{test}: skipped without a graphics card: {why}\n").as_bytes());
}
