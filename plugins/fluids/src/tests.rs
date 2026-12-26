//! Comprehensive test suite for `pe-fluids`:
//! - Coarse & high-resolution native grids (>320 cells, >96 parcels) across all 5 solvers
//! - Fire, smoke, liquid, mud presets & detailed 3D GPU specification packing
//! - Thermal blackbody `LightFeed` emission & centroid tracking
//! - Deterministic binary `snapshot`/`restore` bit-exact replay (`b"PEFL"` v1)
//! - Full 29-method Psychoscript API parity (`METHODS.md`)
//! - Entity `PluginData["fluids.*"]` + legacy `Extensions["fluids"]` fallback & dormant zero-cost
//! - Authoring cooker (`feature = "author"`): all 10 `fluids.*` commands, schemas, `patch_op`
//! - Render (`feature = "render"`): `naga` validation of ALL 30 WGSL shaders + live `wgpu` pipeline & lazy `DetailGpu` verification

use crate::FluidsPlugin;
use crate::schema::{
    FluidColliderComponent, FluidDomainComponent, FluidEmitterComponent, FluidFieldComponent,
    FluidWatcherComponent, FluidsConfig, GPU_FLOW_ROWS_PER_SLOT, SOLVER_FLIP2D, SOLVER_FLIP3D,
    SOLVER_GAS2D, SOLVER_GAS3D, SOLVER_SHALLOW, project_uses_fluids,
};
use crate::sim::FluidsState;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use world::plugin::services::{LightFeed, PluginLight};
use world::plugin::{InitCtx, PluginId, PluginRegistry, PluginState, QueryCtx, SimPlugin, TickCtx};
use world::{Entity, Project};

fn empty_project() -> Project {
    let mut p = world::fixtures::example();
    p.game.plugin_configs.clear();
    for e in &mut p.scene.entities {
        e.components.plugin_data.clear();
    }
    p
}

fn step_state(state: &mut FluidsState, project: &Project, ticks: u32) {
    let stage = world::Stage::from_project(project);
    let mut physics = world::Physics::new(world::PhysicsConfig::default()).unwrap();
    let mut poses = BTreeMap::new();
    let other_states: BTreeMap<PluginId, Box<dyn PluginState>> = BTreeMap::new();
    let registry = PluginRegistry::default();
    let plugin = FluidsPlugin;
    for t in 1..=ticks {
        let mut ctx = TickCtx {
            tick: state.tick + 1,
            dt: 1.0 / world::HZ as f32,
            seed: 41,
            stage: &stage,
            physics: &mut physics,
            poses: &mut poses,
            other_states: &other_states,
            registry: &registry,
        };
        let _ = t;
        plugin.pre_physics(state, &mut ctx).unwrap();
        plugin.post_physics(state, &mut ctx).unwrap();
    }
}

fn run_cmd(state: &mut FluidsState, project: &Project, method: &str, args: Value) -> Value {
    let stage = world::Stage::from_project(project);
    let mut physics = world::Physics::new(world::PhysicsConfig::default()).unwrap();
    let mut poses = BTreeMap::new();
    let other_states: BTreeMap<PluginId, Box<dyn PluginState>> = BTreeMap::new();
    let registry = PluginRegistry::default();
    let mut ctx = TickCtx {
        tick: state.tick.max(1),
        dt: 1.0 / world::HZ as f32,
        seed: 41,
        stage: &stage,
        physics: &mut physics,
        poses: &mut poses,
        other_states: &other_states,
        registry: &registry,
    };
    FluidsPlugin
        .script_command(state, method, &args, &mut ctx)
        .unwrap()
}

fn run_query(state: &FluidsState, project: &Project, method: &str, args: Value) -> Value {
    let stage = world::Stage::from_project(project);
    let physics = world::Physics::new(world::PhysicsConfig::default()).unwrap();
    let poses = BTreeMap::new();
    let states: BTreeMap<PluginId, Box<dyn PluginState>> = BTreeMap::new();
    let registry = PluginRegistry::default();
    let ctx = QueryCtx {
        tick: state.tick,
        seed: 41,
        stage: &stage,
        physics: &physics,
        poses: &poses,
        states: &states,
        registry: &registry,
    };
    FluidsPlugin
        .script_query(state, method, &args, &ctx)
        .unwrap()
}

#[test]
fn dormant_activation_and_entity_component_fallback() {
    let mut proj = empty_project();
    assert!(!FluidsPlugin.is_active(&proj));
    assert!(!project_uses_fluids(&proj));

    // Enabling via pluginConfigs activates plugin
    proj.game.plugin_configs.insert("fluids".into(), json!({}));
    assert!(FluidsPlugin.is_active(&proj));

    // Explicitly disabling returns dormant
    proj.game
        .plugin_configs
        .insert("fluids".into(), json!(false));
    assert!(!FluidsPlugin.is_active(&proj));
    proj.game.plugin_configs.clear();

    // Entity PluginData["fluids.Domain"] activates plugin
    let mut ent = Entity {
        id: "basin_entity".into(),
        name: "Basin".into(),
        parent: None,
        tags: Vec::new(),
        components: world::Components::default(),
    };
    ent.components.plugin_data.insert(
        "fluids.Domain".into(),
        serde_json::to_value(FluidDomainComponent {
            region: 7,
            solver: SOLVER_SHALLOW,
            initial_volume: 1.5,
            ..FluidDomainComponent::default()
        })
        .unwrap(),
    );
    proj.scene.entities.push(ent);
    assert!(FluidsPlugin.is_active(&proj));

    // Entity PluginData["fluids.Emitter"] attaches to region 7
    let mut em_ent = Entity {
        id: "tap_emitter".into(),
        name: "Tap".into(),
        parent: None,
        tags: Vec::new(),
        components: world::Components::default(),
    };
    em_ent.components.plugin_data.insert(
        "fluids.Emitter".into(),
        json!({
            "region": 7,
            "id": 9,
            "flowM3s": 0.25,
            "velocity": [0.0, 0.0, 1.0]
        }),
    );
    proj.scene.entities.push(em_ent);

    let ctx = InitCtx {
        project: &proj,
        config: &Value::Null,
        seed: 7,
    };
    let boxed = FluidsPlugin.init(&ctx).unwrap();
    let state = boxed.as_any().downcast_ref::<FluidsState>().unwrap();
    assert_eq!(state.regions.len(), 1);
    assert_eq!(state.regions[0].domain.id, 7);
    assert_eq!(state.regions[0].sources.len(), 1);
    assert_eq!(state.regions[0].sources[0].id, 9);
}

#[test]
fn native_large_grid_removes_wasm_caps_and_packs_gpu_cleanly() {
    let proj = empty_project();
    let mut state = FluidsState::from_project(&proj, FluidsConfig::default(), 13).unwrap();

    // Create a 12x12x12 = 1728-cell (>320 old Wasm cap!) FLIP3D region with 256 parcels (>96 old Wasm cap!)
    let ack = run_cmd(
        &mut state,
        &proj,
        "create",
        json!({
            "region": 1,
            "solver": SOLVER_FLIP3D,
            "mode": 3,
            "size": [6.0, 6.0, 6.0],
            "resolution": [12, 12, 12],
            "particles": 256,
            "maxSubsteps": 4,
            "maxSpeed": 8.0,
            "center": [0.0, 3.0, 0.0]
        }),
    );
    assert_eq!(ack["accepted"], true, "large native FLIP3D rejected: {ack}");
    assert_eq!(state.regions[0].cells.len(), 1728);
    assert_eq!(state.regions[0].parcels.len(), 256);

    // Add emitter & step 10 ticks
    let em = run_cmd(
        &mut state,
        &proj,
        "emitter",
        json!({
            "region": 1,
            "id": 1,
            "shape": 1,
            "center": [0.0, 4.0, 0.0],
            "velocity": [1.0, 0.0, 0.0],
            "flowM3s": 0.4
        }),
    );
    assert_eq!(em["accepted"], true);
    step_state(&mut state, &proj, 10);

    let vol = run_query(&state, &proj, "volume", json!({"region": 1}));
    assert_eq!(vol["liquid"], true);
    assert!(vol["contained"].as_f64().unwrap() > 0.0);
    assert!(vol["particles"].as_u64().unwrap() > 0);

    // Verify GPU presentation packet packs 12x12x12 = 1728 cells & 256 parcels 1:1 without crushing to 320/96
    let header_shape = state.gpu_flow[0].rows[3];
    let gpu_cells = header_shape[0] * header_shape[1] * header_shape[2];
    assert_eq!(header_shape[0], 12.0);
    assert_eq!(header_shape[1], 12.0);
    assert_eq!(header_shape[2], 12.0);
    assert_eq!(gpu_cells, 1728.0);
    assert_eq!(header_shape[3], 256.0);
    assert_eq!(state.gpu_flow[0].rows[15][1], (16 + 2 * 1728) as f32);
    assert!(state.gpu_flow_stride() >= (16 + 2 * 1728 + 2 * 256) as u32);
}

/// Water, smoke, and all that belongs to them stay where they are when the origin of a streamed
/// world moves.
#[test]
fn regions_keep_their_place_when_the_frame_origin_moves() {
    let source = r#"
        const region = (id, more) => ({ region: id, size: [4, 4, 4], ...more })
        function step(f) {
            const v = f.plugin("fluids")
            if (f.tick === 1) {
                v.create("gas", region(1, { solver: 2, resolution: [6, 6, 6], center: [40, 3, -8], initialHeat: 0.8, initialConcentration: 0.5 }))
                v.create("pool", region(2, { solver: 3, mode: 3, resolution: [8, 1, 8], center: [-6, 2, 5], initialVolume: 8 }))
                v.create("drops", region(3, { solver: 5, resolution: [6, 6, 6], center: [12, 2, 30], particles: 96 }))
                v.create("lake", region(4, { solver: 3, mode: 3, resolution: [8, 1, 8], center: [-2, 2, 5], initialVolume: 1 }))
            }
            if (f.tick === 2) {
                v.radiator("glow", { region: 1, enabled: true, ambientK: 290, fullHeatK: 1800, emissivity: 0.9 })
                v.detail("flames", { region: 1, enabled: true })
                v.emitter("fire", { region: 1, id: 1, center: [40, 2, -8], half: [0.5, 0.5, 0.5], flowM3s: 0.4, heat: 1, concentration: 0.6, velocity: [0, 1, 0] })
                v.nozzle("mouth", { region: 1, source: 1, center: [40, 2, -8], half: [0.4, 0.2, 0.4], velocity: [0, 1, 0] })
                v.field("push", { region: 1, id: 1, kind: 1, center: [40.5, 3, -8], half: [1, 1, 1], vector: [1, 0, 0], strength: 2 })
                v.emitter("tap", { region: 2, id: 1, center: [-7, 2, 5], half: [0.5, 1, 0.5], flowM3s: 0.3 })
                v.drain("sink", { region: 2, id: 2, center: [-5, 2, 5], half: [0.5, 1, 0.5], flowM3s: 0.2 })
                v.collider("post", { region: 2, id: 1, center: [-6, 2, 6], half: [0.4, 2, 0.4] })
                v.emitter("rain", { region: 3, id: 1, center: [12, 3, 30], half: [0.5, 0.5, 0.5], flowM3s: 0.2, velocity: [0.5, -1, 0] })
                v.watch("float", { region: 3, id: 1, center: [12, 0.5, 30], half: [0.4, 0.4, 0.4] })
            }
            return { state: { errors: Object.values(f.results).filter(r => r && r.accepted === false) } }
        }
        return { step }
    "#;
    let mut p = empty_project();
    p.game.plugin_configs.insert("fluids".into(), json!({}));
    let mut registry = PluginRegistry::new();
    registry.register(FluidsPlugin).unwrap();
    world::fixtures::streamed(p, source, registry, 240, |run| {
        let state = run.plugin_state("fluids").unwrap().as_any().downcast_ref::<FluidsState>().unwrap();
        let mut places = Vec::new();
        for r in &state.regions {
            places.push(r.domain.center);
            places.extend(r.sources.iter().map(|x| x.geo.center).chain(r.colliders.iter().map(|x| x.geo.center)));
            places.extend(r.sensors.iter().map(|x| x.geo.center).chain(r.detail.nozzles.iter().map(|x| x.geo.center)));
            places.extend(r.fields.iter().map(|x| x.center));
            places.extend(r.emission.light.iter().flat_map(|x| [x.position.to_array(), x.previous_position.to_array()]));
        }
        for (slot, _) in state.gpu_slot_region_ids.iter().enumerate().filter(|(_, id)| **id != 0) {
            let row = state.gpu_flow[slot].rows[1];
            places.push([row[0], row[1], row[2]]);
        }
        places
    });
}

#[test]
fn all_five_solvers_run_and_satisfy_queries() {
    let proj = empty_project();
    let cases = [
        (SOLVER_GAS2D, [6, 6, 1], 0, 0.0, 0.5, 0.6),
        (SOLVER_GAS3D, [4, 5, 4], 0, 0.0, 0.6, 0.8),
        (SOLVER_SHALLOW, [6, 1, 6], 0, 1.2, 0.0, 0.0),
        (SOLVER_FLIP2D, [6, 6, 1], 48, 0.0, 0.0, 0.0),
        (SOLVER_FLIP3D, [4, 4, 4], 64, 0.0, 0.0, 0.0),
    ];
    for (solver, res, particles, init_vol, init_c, init_h) in cases {
        let mut state = FluidsState::from_project(&proj, FluidsConfig::default(), 99).unwrap();
        let ack = run_cmd(
            &mut state,
            &proj,
            "create",
            json!({
                "region": 1,
                "solver": solver,
                "size": [4.0, 4.0, 4.0],
                "resolution": res,
                "particles": particles,
                "maxSubsteps": 2,
                "initialVolume": init_vol,
                "initialConcentration": init_c,
                "initialHeat": init_h,
                "center": [0.0, 2.0, 0.0]
            }),
        );
        assert_eq!(ack["accepted"], true, "solver {solver} create failed: {ack}");
        if solver >= SOLVER_FLIP2D {
            run_cmd(
                &mut state,
                &proj,
                "emitter",
                json!({"region": 1, "id": 1, "center": [0.0, 3.0, 0.0], "flowM3s": 0.2, "velocity": [0.5, -1.0, 0.0]}),
            );
        }
        step_state(&mut state, &proj, 6);
        let sample = run_query(
            &state,
            &proj,
            "sample",
            json!({"region": 1, "point": [0.0, 2.0, 0.0]}),
        );
        assert_eq!(sample["found"], true);
        assert_eq!(sample["inside"], true);
        assert_eq!(sample["solver"], solver);

        let prof = run_query(&state, &proj, "profile", json!({"region": 1}));
        assert_eq!(prof["found"], true);
        assert_eq!(prof["steps"], 6);

        // A closed tank keeps its liquid. What went in must still be there after the sloshing.
        if solver >= SOLVER_SHALLOW {
            if solver == SOLVER_SHALLOW {
                run_cmd(&mut state, &proj, "emitter",
                    json!({"region": 1, "id": 1, "center": [-1.5, 1.0, 1.5], "flowM3s": 0.8, "velocity": [2.0, 0.0, 0.0]}));
            }
            step_state(&mut state, &proj, 60);
            run_cmd(&mut state, &proj, "setFlow", json!({"region": 1, "source": 1, "flowM3s": 0.0}));
            step_state(&mut state, &proj, 180);
            let v = run_query(&state, &proj, "volume", json!({"region": 1}));
            let of = |k: &str| v[k].as_f64().unwrap();
            assert!(of("admitted") > 0.1, "solver {solver}: {v}");
            let missing = of("initial") + of("admitted") - of("contained");
            assert!(missing.abs() < 1e-3 * of("contained"), "solver {solver} lost {missing} m3: {v}");
        }
    }

    // On a Void baseline (3D mesh terrain / subterranean rooms) there is no
    // legacy heightfield bed: terrain:true is rejected, while terrain:false
    // stands on its own floor at any height. On flat ground at y = 3, the ground
    // forms the bed.
    let mut proj = empty_project();
    proj.game.terrain = Some(serde_json::from_value(json!({"form": "void", "water": "dry"})).unwrap());
    let mut void_state = FluidsState::from_project(&proj, FluidsConfig::default(), 99).unwrap();
    let rejected = run_cmd(
        &mut void_state,
        &proj,
        "create",
        json!({"region": 1, "solver": SOLVER_SHALLOW, "size": [8.0, 4.0, 4.0],
            "resolution": [8, 1, 4], "initialVolume": 16.0, "center": [4.0, -1.0, 0.0], "terrain": true}),
    );
    assert_eq!(rejected["accepted"], false, "void terrain:true should be rejected: {rejected}");
    for (terrain_json, use_terrain, center, expected_bed) in [
        (json!({"form": "void", "water": "dry"}), false, [4.0, -1.0, 0.0], 0.0),
        (json!({"form": "flat", "elevation": 3}), true, [4.0, 3.0, 0.0], 2.0),
        (json!({"form": "flat", "elevation": 3}), true, [4.0, 6.0, 0.0], -1.0),
    ] {
        proj.game.terrain = Some(serde_json::from_value(terrain_json).unwrap());
        let mut state = FluidsState::from_project(&proj, FluidsConfig::default(), 99).unwrap();
        let region = json!({"region": 1, "solver": SOLVER_SHALLOW, "size": [8.0, 4.0, 4.0],
            "resolution": [8, 1, 4], "initialVolume": 16.0, "center": center, "terrain": use_terrain});
        let ack = run_cmd(&mut state, &proj, "create", region);
        assert_eq!(ack["accepted"], true, "{center:?}: {ack}");
        let r = &state.regions[0];
        let ground = crate::detail::sample_ground(&r.domain, Some(proj.game.terrain()));
        assert_eq!([r.cells[0].bed, r.cells[7].bed], [expected_bed, expected_bed], "{center:?}");
        assert_eq!([ground[0], ground[31]], [expected_bed, expected_bed], "{center:?}");
        step_state(&mut state, &proj, 60);
    }

    // A region on an entity stands on the ground, like its emitters and like
    // everything else. A hill through its top stays dry, and nothing is lost.
    proj.game.terrain = Some(
        serde_json::from_value(json!({"form": "flat", "elevation": 5,
            "brushes": [{"center": [3, 0], "radius": 3, "core": 0.4, "add": 3}]})).unwrap(),
    );
    let pool = proj.scene.entities.iter_mut().find(|e| e.parent.is_none()).unwrap();
    pool.components.transform.translation = [-2.0, 1.0, 0.0];
    pool.components.transform.rotation = [0.0, 0.0, 0.0, 1.0];
    pool.components.plugin_data.insert(
        "fluids.Domain".into(),
        json!({"region": 1, "solver": SOLVER_SHALLOW, "size": [14.0, 2.0, 4.0],
            "resolution": [28, 1, 8], "initialVolume": 14.0, "terrain": true}),
    );
    let config = FluidsConfig::default();
    let mut state = FluidsState::from_project(&proj, config, 99).unwrap();
    assert_eq!(state.regions[0].domain.center, [-2.0, 6.0, 0.0]);
    step_state(&mut state, &proj, 240);
    let at = |x: f32, y: f32| run_query(&state, &proj, "sample", json!({"region": 1, "point": [x, y, 0.25]}));
    let (low, high) = (at(-6.0, 5.1), at(3.0, 6.0));
    assert!(low["bedY"] == 5.0 && low["wet"] == true, "{low}");
    assert!(high["bedY"].as_f64().unwrap() > 7.0 && high["depthM"] == 0.0, "{high}");
    let volume = run_query(&state, &proj, "volume", json!({"region": 1}));
    let part = |k: &str| volume[k].as_f64().unwrap();
    assert!((part("contained") + part("escaped") - 14.0).abs() < 0.01, "{volume}");
}

#[test]
fn thermal_radiator_publishes_light_feed_and_tracks_motion() {
    let proj = empty_project();
    let mut state = FluidsState::from_project(&proj, FluidsConfig::default(), 17).unwrap();

    assert_eq!(
        run_cmd(
            &mut state,
            &proj,
            "create",
            json!({
                "region": 1,
                "solver": SOLVER_GAS3D,
                "mode": 3,
                "size": [2.0, 3.0, 2.0],
                "resolution": [4, 6, 4],
                "center": [0.0, 1.5, 0.0],
                "initialConcentration": 0.8,
                "initialHeat": 0.9,
                "maxSubsteps": 2
            }),
        )["accepted"],
        true
    );
    assert_eq!(
        run_cmd(
            &mut state,
            &proj,
            "radiator",
            json!({
                "region": 1,
                "enabled": true,
                "ambientK": 300.0,
                "fullHeatK": 2100.0,
                "areaPerM3": 0.02,
                "emissivity": 0.8,
                "cutoffLux": 1.0,
                "maxRadius": 8.0,
                "scattering": 0.35,
                "priority": 12
            }),
        )["accepted"],
        true
    );

    step_state(&mut state, &proj, 3);

    // Verify LightFeed exposes a live warm fire light
    let mut lights: Vec<PluginLight> = Vec::new();
    state.collect_lights(&mut lights);
    assert_eq!(lights.len(), 1);
    assert_eq!(lights[0].id, 1);
    assert_eq!(lights[0].priority, 12);
    assert!(lights[0].lumens > 1.0);
    assert!(lights[0].radius >= 0.1 && lights[0].radius <= 8.0);
    assert!(lights[0].color.x >= lights[0].color.z, "fire light should be warm");

    // Verify radiation query agrees
    let rad = run_query(&state, &proj, "radiation", json!({"region": 1}));
    assert_eq!(rad["found"], true);
    assert_eq!(rad["enabled"], true);
    assert_eq!(rad["published"], true);
    assert!(rad["lumens"].as_f64().unwrap() > 1.0);
    assert!(rad["powerW"].as_f64().unwrap() > 10.0);

    // Move region and check centroid tracks new world location
    let old_x = lights[0].position.x;
    assert_eq!(
        run_cmd(
            &mut state,
            &proj,
            "move",
            json!({"region": 1, "center": [5.0, 1.5, 0.0]}),
        )["accepted"],
        true
    );
    step_state(&mut state, &proj, 1);
    lights.clear();
    state.collect_lights(&mut lights);
    assert_eq!(lights.len(), 1);
    assert!(lights[0].position.x > old_x + 4.0);

    // Disable radiator -> extinguishes LightFeed immediately
    assert_eq!(
        run_cmd(&mut state, &proj, "radiator", json!({"region": 1, "enabled": false}))["accepted"],
        true
    );
    lights.clear();
    state.collect_lights(&mut lights);
    assert!(lights.is_empty());
}

#[test]
fn deterministic_snapshot_restore_bit_exact_replay() {
    let proj = empty_project();
    let cfg_json: Value =
        serde_json::from_str(include_str!("data/presets/campfire.json")).unwrap();
    let cfg: FluidsConfig = serde_json::from_value(cfg_json).unwrap();

    let mut run_a = FluidsState::from_project(&proj, cfg.clone(), 42).unwrap();
    step_state(&mut run_a, &proj, 15);
    let snap = run_a.snapshot();
    assert_eq!(&snap[0..4], b"PEFL");

    // Continue run_a for 20 more ticks
    step_state(&mut run_a, &proj, 20);
    let final_a = run_a.snapshot();

    // Restore into fresh run_b and advance the same 20 ticks
    let mut run_b = FluidsState::from_project(&proj, FluidsConfig::default(), 0).unwrap();
    run_b.restore(&snap).unwrap();
    assert_eq!(run_b.snapshot(), snap, "snapshot round-trip must be bit-exact");

    step_state(&mut run_b, &proj, 20);
    let final_b = run_b.snapshot();
    assert_eq!(final_a, final_b, "restored replay must be bit-exact");

    // Reject corrupted magic & truncated snapshots
    let mut bad = snap.clone();
    bad[0] = b'X';
    assert!(run_b.restore(&bad).is_err());
    assert!(run_b.restore(&snap[..12]).is_err());
}

#[test]
fn all_nine_presets_parse_validate_and_step() {
    let proj = empty_project();
    let presets = [
        ("fire", include_str!("data/presets/fire.json")),
        ("flood", include_str!("data/presets/flood.json")),
        ("fountain", include_str!("data/presets/fountain.json")),
        ("volcano", include_str!("data/presets/volcano.json")),
        ("vortex", include_str!("data/presets/vortex.json")),
        ("campfire", include_str!("data/presets/campfire.json")),
        ("blaze", include_str!("data/presets/blaze.json")),
        ("burst", include_str!("data/presets/burst.json")),
        ("mud", include_str!("data/presets/mud.json")),
    ];
    for (name, raw) in presets {
        let cfg: FluidsConfig = serde_json::from_str(raw)
            .unwrap_or_else(|e| panic!("preset {name} deserialize failed: {e}"));
        cfg.validate()
            .unwrap_or_else(|e| panic!("preset {name} validate failed: {e}"));
        let mut state = FluidsState::from_project(&proj, cfg, 41)
            .unwrap_or_else(|e| panic!("preset {name} init failed: {e}"));
        step_state(&mut state, &proj, 5);
        assert!(
            !state.regions.is_empty(),
            "preset {name} should create at least 1 region"
        );
        let is_detail = matches!(name, "campfire" | "blaze" | "burst" | "mud");
        assert_eq!(state.has_detail(), is_detail, "preset {name} detail mismatch");
        assert_eq!(
            state.gpu_detail.is_some(),
            is_detail,
            "preset {name} gpu_detail cache mismatch"
        );
    }
}

#[test]
fn full_psychoscript_command_and_query_parity() {
    // `profile` reports the same bytes in a browser, so these are numbers and not `size_of`.
    #[cfg(target_pointer_width = "64")]
    {
        use crate::{observe::*, solve::*};
        use std::mem::size_of;
        assert_eq!(
            [STATE_BYTES, SLOT_BYTES, SOURCE_BYTES, SOLID_BYTES, SENSOR_BYTES],
            [size_of::<FluidsState>(), size_of::<GpuDisplaySlot>(), size_of::<Source>(), size_of::<Solid>(), size_of::<Sensor>()],
        );
    }
    let proj = empty_project();
    let mut state = FluidsState::from_project(&proj, FluidsConfig::default(), 7).unwrap();

    // Schema exposes all 29 methods and all 5 components
    let schema = FluidsPlugin.script_schema();
    assert_eq!(schema.methods.len(), 29);
    assert_eq!(schema.components.len(), 5);

    // 1. validate
    let val = run_query(
        &state,
        &proj,
        "validate",
        json!({"region": 1, "solver": 3, "size": [4, 2, 4], "resolution": [4, 1, 4]}),
    );
    assert_eq!(val["accepted"], true);

    // 2. create two shallow regions for release/transfer + detail + watch + field + flux + slice
    assert_eq!(
        run_cmd(
            &mut state,
            &proj,
            "create",
            json!({"region": 1, "solver": 3, "size": [4, 2, 4], "resolution": [4, 1, 4], "center": [-2, 1, 0], "initialVolume": 8.0, "openFaces": 2}),
        )["accepted"],
        true
    );
    assert_eq!(
        run_cmd(
            &mut state,
            &proj,
            "create",
            json!({"region": 2, "solver": 3, "size": [4, 2, 4], "resolution": [4, 1, 4], "center": [2, 1, 0], "initialVolume": 0.0}),
        )["accepted"],
        true
    );

    // 3. material, emitter, drain, setFlow, collider, watch, field, boundary
    assert_eq!(run_cmd(&mut state, &proj, "material", json!({"region": 1, "density": 1025.0, "roughness": 0.12}))["accepted"], true);
    assert_eq!(run_cmd(&mut state, &proj, "emitter", json!({"region": 1, "id": 10, "center": [-2, 1, 0], "flowM3s": 0.5}))["accepted"], true);
    assert_eq!(run_cmd(&mut state, &proj, "setFlow", json!({"region": 1, "source": 10, "flowM3s": 0.25}))["accepted"], true);
    assert_eq!(run_cmd(&mut state, &proj, "drain", json!({"region": 2, "id": 11, "center": [2, 1, 0], "flowM3s": 0.1}))["accepted"], true);
    assert_eq!(run_cmd(&mut state, &proj, "collider", json!({"region": 1, "id": 20, "shape": 1, "center": [-0.5, 1, 0], "half": [0.6, 0.8, 0.6]}))["accepted"], true);
    assert_eq!(run_cmd(&mut state, &proj, "watch", json!({"region": 1, "id": 30, "center": [-2, 0.25, 0], "half": [0.4, 0.2, 0.4], "enter": 0.5, "exit": 0.2}))["accepted"], true);
    assert_eq!(run_cmd(&mut state, &proj, "field", json!({"region": 1, "id": 40, "kind": 5, "center": [-2, 1, 0], "half": [2, 2, 2], "vector": [1, 0, 0], "strength": 2.0}))["accepted"], true);
    assert_eq!(run_cmd(&mut state, &proj, "boundary", json!({"region": 1, "face": 1, "provider": 4, "height": 0.5, "velocity": [0.2, 0, 0], "stamp": 0}))["accepted"], true);

    // 4. detail + nozzle + detailInfo
    assert_eq!(run_cmd(&mut state, &proj, "detail", json!({"region": 1, "enabled": true, "share": 1, "foam": 1.1, "capacity": 10.0}))["accepted"], true);
    assert_eq!(run_cmd(&mut state, &proj, "nozzle", json!({"region": 1, "source": 10, "shape": 2, "center": [-2, 1, 0], "half": [0.1, 0.1, 0.1]}))["accepted"], true);
    let dinfo = run_query(&state, &proj, "detailInfo", json!({"region": 1}));
    assert_eq!(dinfo["found"], true);
    assert_eq!(dinfo["enabled"], true);
    assert_eq!(dinfo["liquid"], true);
    assert!(dinfo["particles"].as_u64().unwrap() > 0);

    step_state(&mut state, &proj, 4);

    // 5. Queries: inspect, contact, sampleBatch, flux, slice, fieldAt
    let insp = run_query(&state, &proj, "inspect", json!({"region": 1, "source": 10}));
    assert_eq!(insp["sourceFound"], true);
    assert!((insp["flowM3s"].as_f64().unwrap() - 0.25).abs() < 1e-5);

    let cont = run_query(&state, &proj, "contact", json!({"region": 1, "id": 30}));
    assert_eq!(cont["found"], true);
    assert_eq!(cont["samples"], 27);

    let batch = run_query(
        &state,
        &proj,
        "sampleBatch",
        json!({"region": 1, "points": [[-2, 0.2, 0], [-1.5, 0.2, 0], [10, 10, 10], [-2, 1.8, 0]]}),
    );
    assert_eq!(batch["inside"][0], true);
    assert_eq!(batch["inside"][2], false);

    let flx = run_query(
        &state,
        &proj,
        "flux",
        json!({"region": 1, "center": [-2, 0.25, 0], "axis": [1, 0, 0], "extent": [2, 1, 0]}),
    );
    assert_eq!(flx["available"], true);
    assert_eq!(flx["samples"], 16);

    let slc = run_query(&state, &proj, "slice", json!({"region": 1, "start": 0, "particles": false}));
    assert_eq!(slc["count"], 16);

    let fa = run_query(&state, &proj, "fieldAt", json!({"region": 1, "point": [-2, 1, 0], "id": 40}));
    assert_eq!(fa["found"], true);
    assert!(fa["acceleration"][0].as_f64().unwrap() > 0.0);

    // 6. release + transfer idempotency & conflict detection
    let rel1 = run_cmd(
        &mut state,
        &proj,
        "release",
        json!({"source": 1, "destination": 2, "gate": 20, "event": 77, "stamp": 1, "volume": 2.0, "spill": false}),
    );
    assert_eq!(rel1["accepted"], true);
    // Exact replay increments duplicates
    let rel_dup = run_cmd(
        &mut state,
        &proj,
        "release",
        json!({"source": 1, "destination": 2, "gate": 20, "event": 77, "stamp": 1, "volume": 2.0, "spill": false}),
    );
    assert_eq!(rel_dup["accepted"], true);
    // Changed terms on same event ID returns code 8
    let rel_bad = run_cmd(
        &mut state,
        &proj,
        "release",
        json!({"source": 1, "destination": 2, "gate": 20, "event": 77, "stamp": 1, "volume": 3.0, "spill": false}),
    );
    assert_eq!(rel_bad["accepted"], false);
    assert_eq!(rel_bad["code"], 8);

    let tr = run_query(&state, &proj, "transfer", json!({"event": 77}));
    assert_eq!(tr["found"], true);
    assert_eq!(tr["duplicates"], 1);
    assert!(tr["credited"].as_f64().unwrap() > 1.9);

    // 7. gas visibility query + visual-only cacheFrame
    assert_eq!(
        run_cmd(
            &mut state,
            &proj,
            "create",
            json!({"region": 3, "solver": 2, "mode": 3, "size": [2, 2, 2], "resolution": [3, 3, 3], "initialConcentration": 0.5}),
        )["accepted"],
        true
    );
    let vis = run_query(
        &state,
        &proj,
        "visibility",
        json!({"region": 3, "start": [-1, 0, 0], "end": [1, 0, 0], "steps": 8}),
    );
    assert_eq!(vis["available"], true);
    assert!(vis["opticalDepth"].as_f64().unwrap() > 0.0);
    assert!(vis["transmittance"].as_f64().unwrap() < 1.0);

    // Visual-only cacheFrame
    assert_eq!(
        run_cmd(
            &mut state,
            &proj,
            "create",
            json!({"region": 4, "solver": 2, "mode": 1, "size": [2, 2, 2], "resolution": [2, 2, 2], "material": 5}),
        )["accepted"],
        true
    );
    let mut rows = vec![[0.0f32; 4]; GPU_FLOW_ROWS_PER_SLOT];
    rows[0] = [4.0, 2.0, 1.0, 10.0];
    rows[1] = [0.0, 0.0, 0.0, 5.0];
    rows[2] = [2.0, 2.0, 2.0, 0.0];
    rows[3] = [2.0, 2.0, 2.0, 0.0];
    rows[4] = [0.0, 0.0, 0.0, 1.0];
    rows[7] = [1.33, 0.2, 0.7, 0.0];
    let cf = run_cmd(
        &mut state,
        &proj,
        "cacheFrame",
        json!({
            "region": 4,
            "first": &rows[0..212],
            "second": &rows[212..424],
            "third": &rows[424..636],
            "fourth": &rows[636..848],
        }),
    );
    assert_eq!(cf["accepted"], true, "cacheFrame rejected: {cf}");
    let insp4 = run_query(&state, &proj, "inspect", json!({"region": 4}));
    assert_eq!(insp4["cached"], true);
    assert_eq!(insp4["cacheTick"], 10);
}

#[test]
fn component_validation_covers_all_five_structs() {
    assert!(FluidDomainComponent::default().validate().is_ok());
    assert!(FluidEmitterComponent::default().validate().is_ok());
    assert!(FluidColliderComponent::default().validate().is_ok());
    assert!(FluidFieldComponent::default().validate().is_ok());
    assert!(FluidWatcherComponent::default().validate().is_ok());

    let mut bad_watch = FluidWatcherComponent::default();
    bad_watch.enter = 0.2;
    bad_watch.exit = 0.5;
    assert!(bad_watch.validate().is_err());
}

// ============================================================================
// Authoring / Cooker Tests (`feature = "author"`)
// ============================================================================

#[cfg(feature = "author")]
mod author_tests {
    use super::*;
    use crate::author::{PRESETS, cook_handle};
    use engine::plugin::{AuthorPlugin, CommandRegistry, SchemaRegistry};

    #[test]
    fn author_registers_all_commands_and_schemas() {
        let mut cmds = CommandRegistry::new();
        FluidsPlugin.register_commands(&mut cmds).unwrap();
        for expected in [
            "fluids.describe",
            "fluids.create",
            "fluids.edit",
            "fluids.translate",
            "fluids.validate",
            "fluids.budget",
            "fluids.compile",
            "fluids.configure",
            "fluids.clear",
            "fluids.inspect",
        ] {
            assert!(cmds.get(expected).is_some(), "missing command {expected}");
        }

        let mut schemas = SchemaRegistry::new();
        FluidsPlugin.register_schemas(&mut schemas).unwrap();
        for expected in [
            "fluids.Domain",
            "fluids.Emitter",
            "fluids.Collider",
            "fluids.Field",
            "fluids.Watcher",
        ] {
            assert!(schemas.get(expected).is_some(), "missing schema {expected}");
        }
    }

    #[test]
    fn cooker_handles_all_nine_presets_and_edit_translate_patch_op() {
        let desc = cook_handle("describe", &json!({})).unwrap();
        assert_eq!(desc["id"], "fluids");
        assert_eq!(desc["presets"].as_array().unwrap().len(), 9);

        for name in PRESETS {
            let compiled = cook_handle(
                "compile",
                &json!({"preset": name, "entities": ["baffle"]}),
            )
            .unwrap_or_else(|e| panic!("compile preset {name} failed: {e}"));
            assert_eq!(compiled["ok"], true);
            assert!(compiled["plan"]["calls"].is_array());
            assert!(compiled["pluginConfig"]["regions"].is_array());
            let detailed = matches!(name, "campfire" | "blaze" | "burst" | "mud");
            assert_eq!(compiled["allocation"].get("detail").is_some(), detailed);
        }

        // JSON Pointer atomic edit + expected SHA-256 check
        let created = cook_handle("create", &json!({"preset": "flood"})).unwrap();
        let sha = created["documentSha256"].as_str().unwrap();
        let edited = cook_handle(
            "edit",
            &json!({
                "source": created["source"],
                "expected": sha,
                "ops": [
                    {"op": "replace", "path": "/regions/0/emitters/0/flowM3s", "value": 1.25}
                ]
            }),
        )
        .unwrap();
        assert_eq!(edited["source"]["regions"][0]["emitters"][0]["flowM3s"], 1.25);

        // Translate shifts world coordinates cleanly
        let moved = cook_handle(
            "translate",
            &json!({"preset": "vortex", "offset": [3.0, 1.0, -2.0]}),
        )
        .unwrap();
        let orig = cook_handle("create", &json!({"preset": "vortex"})).unwrap();
        let ox = orig["source"]["regions"][0]["center"][0].as_f64().unwrap();
        let mx = moved["source"]["regions"][0]["center"][0].as_f64().unwrap();
        assert!((mx - (ox + 3.0)).abs() < 1e-6);

        // Invalid validate returns ok: false with issues instead of error
        let bad = cook_handle("validate", &json!({"source": {"schema": 1, "name": "bad", "regions": []}})).unwrap();
        assert_eq!(bad["ok"], false);
        assert!(!bad["issues"].as_array().unwrap().is_empty());

        // patch_op configures and clears game.pluginConfigs["fluids"]
        let mut proj = empty_project();
        FluidsPlugin
            .patch_op("fluids.configure", &json!({"preset": "campfire"}), &mut proj)
            .unwrap()
            .unwrap();
        assert!(proj.game.plugin_configs.contains_key("fluids"));
        assert!(FluidsPlugin.is_active(&proj));

        FluidsPlugin
            .patch_op("fluids.clear", &json!({}), &mut proj)
            .unwrap()
            .unwrap();
        assert!(!proj.game.plugin_configs.contains_key("fluids"));
        assert!(!FluidsPlugin.is_active(&proj));
    }

    #[test]
    fn cooker_accepts_more_than_two_detailed_regions_and_lifted_detail_bricks() {
        let regions: Vec<Value> = (1..=4u32)
            .map(|i| {
                json!({
                    "id": format!("fire_{i}"),
                    "solver": "gas3d",
                    "material": "fire",
                    "mode": "combined",
                    "size": [3.0, 4.0, 3.0],
                    "resolution": [4, 6, 4],
                    "center": [i as f64 * 5.0, 2.0, 0.0],
                    "initialConcentration": 0.5,
                    "initialHeat": 0.7,
                    "detail": {"enabled": true, "share": 4}
                })
            })
            .collect();
        let source = json!({
            "schema": 1,
            "name": "four_fires",
            "detailBricks": 4096,
            "regions": regions
        });
        let compiled = cook_handle("compile", &json!({"source": source}))
            .expect("4 detailed regions + 4096 detailBricks must compile cleanly");
        assert_eq!(compiled["ok"], true);
        let detail_list = compiled["allocation"]["detail"].as_array().unwrap();
        assert_eq!(detail_list.len(), 4);
    }
}

// ============================================================================
// Render & WGSL Validation Tests (`feature = "render"`)
// ============================================================================

#[cfg(feature = "render")]
mod render_tests {
    use super::*;
    use crate::render::{FluidsRenderInstance, shaders};
    use render::plugin::{
        FrameView, GpuCtx, RenderPlugin, RenderPluginInstance, RenderStage,
        create_plugin_frame_bind_group_layout,
    };

    #[test]
    fn naga_validates_all_30_wgsl_shaders_with_zero_legacy_macros() {
        let all = shaders::all_linked_shaders();
        assert_eq!(all.len(), 30, "expected all 30 coarse + detail shaders");

        for (name, src) in &all {
            assert!(
                !src.contains("oe:repeat"),
                "{name} still contains legacy oe:repeat macro"
            );
            assert!(
                !src.contains("oe.screen.zw"),
                "{name} still contains legacy oe.screen.zw"
            );

            let module = naga::front::wgsl::parse_str(src).unwrap_or_else(|e| {
                panic!(
                    "WGSL parse error in {name}:\n{}",
                    e.emit_to_string(src)
                )
            });
            let mut validator = naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::all(),
            );
            validator.validate(&module).unwrap_or_else(|e| {
                panic!(
                    "WGSL naga validation error in {name}:\n{}",
                    e.emit_to_string(src)
                )
            });
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn live_wgpu_pipelines_and_lazy_detail_allocation() {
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
        let opened = wait(render::broken_off::request_device(&adapter, &wgpu::DeviceDescriptor {
            label: Some("pe-fluids test device"),
            required_limits: wgpu::Limits::default(),
            ..Default::default()
        }));
        let (device, queue) = opened.unwrap_or_else(|e| panic!("the graphics card did not open: {e}"));

        let frame_bgl = create_plugin_frame_bind_group_layout(&device);
        let gpu = GpuCtx {
            device: &device,
            queue: &queue,
            hdr_format: wgpu::TextureFormat::Rgba16Float,
            depth_format: wgpu::TextureFormat::Depth32Float,
            extent: [128, 72],
            frame_bind_group_layout: &frame_bgl,
        };

        // 1. Dormant project is inactive
        let dormant = empty_project();
        assert!(!<FluidsPlugin as RenderPlugin>::is_active(&FluidsPlugin, &dormant));
        assert_eq!(
            <FluidsPlugin as RenderPlugin>::stages(&FluidsPlugin),
            &[RenderStage::PreCompute, RenderStage::Translucent]
        );

        // 2. Coarse-only project allocates ONLY CoarseGpu (lazy detail == false!)
        let mut coarse_proj = empty_project();
        coarse_proj.game.plugin_configs.insert(
            "fluids".into(),
            serde_json::from_str(include_str!("data/presets/flood.json")).unwrap(),
        );
        assert!(<FluidsPlugin as RenderPlugin>::is_active(
            &FluidsPlugin,
            &coarse_proj
        ));

        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mut coarse_inst = FluidsRenderInstance::new(&gpu, &coarse_proj).unwrap();
        assert!(
            !coarse_inst.has_detail_gpu(),
            "coarse-only project must NOT allocate DetailGpu"
        );
        let err = wait(scope.pop());
        assert!(err.is_none(), "CoarseGpu wgpu validation error: {err:?}");

        // 3. Runtime detail activation lazily allocates all 21 DetailGpu pipelines with zero errors!
        let mut detail_proj = empty_project();
        detail_proj.game.plugin_configs.insert(
            "fluids".into(),
            serde_json::from_str(include_str!("data/presets/campfire.json")).unwrap(),
        );
        let detail_cfg = FluidsConfig::from_project(&detail_proj).unwrap().unwrap();
        let mut detail_state = FluidsState::from_project(&detail_proj, detail_cfg, 41).unwrap();
        step_state(&mut detail_state, &detail_proj, 2);
        assert!(detail_state.has_detail_active);

        let scope2 = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let frame = FrameView::default();
        coarse_inst.prepare(&gpu, Some(&detail_state), &frame);
        assert!(
            coarse_inst.has_detail_gpu(),
            "prepare() must lazily allocate DetailGpu when detail activates"
        );
        coarse_inst.resize(&gpu, [256, 144]);
        let report = coarse_inst.report();
        assert_eq!(report["detailAllocated"], true);
        assert_eq!(report["detailActive"], true);
        assert_eq!(report["detailBricks"], 512);
        assert_eq!(report["detailParticles"], 131_072);

        // 4. Dynamic coarse GPU slot growth (> 2 visible coarse regions) & custom detail pool sizing!
        let mut multi_cfg = FluidsConfig {
            detail_bricks: Some(1024),
            detail_particles: Some(262_144),
            ..FluidsConfig::default()
        };
        for i in 1..=4u32 {
            multi_cfg.regions.push(crate::schema::RegionConfig {
                id: crate::schema::IdSpec::Num(i),
                solver: crate::schema::SolverSpec::Code(SOLVER_SHALLOW),
                size: [4.0, 2.0, 4.0],
                resolution: [6, 1, 6],
                center: [i as f32 * 6.0, 1.0, 0.0],
                initial_volume: 4.0,
                detail: if i == 1 {
                    Some(crate::schema::DetailConfig::default())
                } else {
                    None
                },
                ..Default::default()
            });
        }
        let mut multi_state =
            FluidsState::from_project(&empty_project(), multi_cfg, 19).unwrap();
        step_state(&mut multi_state, &empty_project(), 1);
        assert_eq!(multi_state.gpu_flow.len(), 4);
        coarse_inst.prepare(&gpu, Some(&multi_state), &frame);
        let rep2 = coarse_inst.report();
        assert_eq!(rep2["coarseSlots"], 4);
        assert_eq!(rep2["detailBricks"], 1024);
        assert_eq!(rep2["detailParticles"], 262_144);

        // 5. > 2 simultaneous detailed 3D GPU regions (4 active detail slots) prepare cleanly.
        let mut four_det_cfg = FluidsConfig {
            detail_bricks: Some(1024),
            detail_particles: Some(262_144),
            ..FluidsConfig::default()
        };
        for i in 1..=4u32 {
            four_det_cfg.regions.push(crate::schema::RegionConfig {
                id: crate::schema::IdSpec::Num(i),
                solver: crate::schema::SolverSpec::Code(SOLVER_GAS3D),
                size: [3.0, 4.0, 3.0],
                resolution: [4, 6, 4],
                center: [i as f32 * 5.0, 2.0, 0.0],
                initial_concentration: 0.5,
                initial_heat: 0.7,
                detail: Some(crate::schema::DetailConfig::default()),
                ..Default::default()
            });
        }
        let mut four_det_state =
            FluidsState::from_project(&empty_project(), four_det_cfg, 23).unwrap();
        step_state(&mut four_det_state, &empty_project(), 1);
        coarse_inst.prepare(&gpu, Some(&four_det_state), &frame);
        let rep3 = coarse_inst.report();
        assert_eq!(rep3["detailActive"], true);
        assert_eq!(rep3["detailSlots"], 4);

        let err2 = wait(scope2.pop());
        assert!(err2.is_none(), "DetailGpu wgpu validation error: {err2:?}");

        // 6. A film can put a fire or a burst of water back to where it was, or start it again.
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        // Mud also shows that the viscosity reads nothing that an earlier workgroup left behind.
        for preset in [
            include_str!("data/presets/campfire.json"),
            include_str!("data/presets/burst.json"),
            include_str!("data/presets/mud.json"),
        ] {
            let mut project = empty_project();
            project.game.plugin_configs.insert("fluids".into(), serde_json::from_str(preset).unwrap());
            let cfg = FluidsConfig::from_project(&project).unwrap().unwrap();
            let mut state = FluidsState::from_project(&project, cfg, 41).unwrap();
            step_state(&mut state, &project, 30);
            let first = state.tick + 1;
            let states: Vec<Box<dyn PluginState>> = (0..40)
                .map(|_| {
                    step_state(&mut state, &project, 1);
                    Box::new(state.clone()) as _
                })
                .collect();
            // The moment may be from a time with more detail.
            let more = render::plugin::Kept { tick: first, origin: glam::Vec3::ZERO, size: [5, 1_024, 262_144] };
            coarse_inst.resume(&gpu, Some(more));
            assert_eq!(coarse_inst.history_size(), more.size);
            render::plugin::check_history(&mut coarse_inst, &gpu, &project, first, &states);
        }
        let err = wait(scope.pop());
        assert!(err.is_none(), "history validation error: {err:?}");
    }
}

#[test]
fn lifted_caps_many_regions_large_grids_parcels_and_inputs() {
    let proj = empty_project();

    // 1. > 8 fluid regions (12 visible regions) pack all 12 coarse GPU slots and snapshot cleanly.
    let mut multi_state = FluidsState::from_project(&proj, FluidsConfig::default(), 5).unwrap();
    for i in 1..=12u32 {
        let ack = run_cmd(
            &mut multi_state,
            &proj,
            "create",
            json!({
                "region": i,
                "solver": SOLVER_SHALLOW,
                "size": [4.0, 2.0, 4.0],
                "resolution": [4, 1, 4],
                "center": [i as f32 * 8.0, 1.0, 0.0],
                "initialVolume": 2.0
            }),
        );
        assert_eq!(ack["accepted"], true, "region {i} rejected: {ack}");
    }
    assert_eq!(multi_state.regions.len(), 12);
    assert_eq!(multi_state.gpu_flow.len(), 12);
    assert_eq!(multi_state.gpu_slot_region_ids.len(), 12);
    step_state(&mut multi_state, &proj, 2);
    let snap = multi_state.snapshot();
    let mut restored = FluidsState::from_project(&proj, FluidsConfig::default(), 0).unwrap();
    restored.restore(&snap).unwrap();
    assert_eq!(restored.regions.len(), 12);
    assert_eq!(restored.gpu_flow.len(), 12);
    assert_eq!(restored.snapshot(), snap);

    // 2. > 4096 cells (128x1x64 = 8192 shallow cells AND 20x20x20 = 8000 gas3d cells).
    let mut grid_state = FluidsState::from_project(&proj, FluidsConfig::default(), 6).unwrap();
    let val_big = run_query(
        &grid_state,
        &proj,
        "validate",
        json!({
            "region": 1,
            "solver": SOLVER_SHALLOW,
            "size": [64.0, 2.0, 32.0],
            "resolution": [128, 1, 64],
            "maxSubsteps": 2
        }),
    );
    assert_eq!(val_big["accepted"], true, "8192-cell shallow validate failed: {val_big}");
    assert_eq!(val_big["cells"], 8192);

    let create_shallow = run_cmd(
        &mut grid_state,
        &proj,
        "create",
        json!({
            "region": 1,
            "solver": SOLVER_SHALLOW,
            "size": [64.0, 2.0, 32.0],
            "resolution": [128, 1, 64],
            "initialVolume": 64.0,
            "maxSubsteps": 2
        }),
    );
    assert_eq!(create_shallow["accepted"], true, "8192-cell shallow create failed: {create_shallow}");
    assert_eq!(grid_state.regions[0].cells.len(), 8192);

    let create_gas = run_cmd(
        &mut grid_state,
        &proj,
        "create",
        json!({
            "region": 2,
            "solver": SOLVER_GAS3D,
            "size": [20.0, 20.0, 20.0],
            "resolution": [20, 20, 20],
            "initialConcentration": 0.4,
            "initialHeat": 0.6,
            "maxSubsteps": 2
        }),
    );
    assert_eq!(create_gas["accepted"], true, "8000-cell gas3d create failed: {create_gas}");
    assert_eq!(grid_state.regions[1].cells.len(), 8000);
    step_state(&mut grid_state, &proj, 2);

    // 3. > 2048 parcels (4096 FLIP3D parcels) validate, create, emit, and step cleanly.
    let mut flip_state = FluidsState::from_project(&proj, FluidsConfig::default(), 7).unwrap();
    let create_flip = run_cmd(
        &mut flip_state,
        &proj,
        "create",
        json!({
            "region": 1,
            "solver": SOLVER_FLIP3D,
            "size": [6.0, 6.0, 6.0],
            "resolution": [8, 8, 8],
            "particles": 4096,
            "maxSubsteps": 2
        }),
    );
    assert_eq!(create_flip["accepted"], true, "4096-parcel FLIP3D failed: {create_flip}");
    assert_eq!(flip_state.regions[0].parcels.len(), 4096);

    // 4. > 16 sources (20 emitters + 4 drains), > 16 colliders (20), > 16 fields (20), > 16 watchers (20).
    for id in 1..=20u32 {
        let em = run_cmd(
            &mut flip_state,
            &proj,
            "emitter",
            json!({"region": 1, "id": id, "center": [0.0, 2.0, 0.0], "flowM3s": 0.05, "velocity": [0.5, 0.0, 0.0]}),
        );
        assert_eq!(em["accepted"], true, "emitter {id} rejected: {em}");
        let col = run_cmd(
            &mut flip_state,
            &proj,
            "collider",
            json!({"region": 1, "id": id, "shape": 1, "center": [2.0, 0.0, 0.0], "half": [0.5, 0.5, 0.5]}),
        );
        assert_eq!(col["accepted"], true, "collider {id} rejected: {col}");
        let fld = run_cmd(
            &mut flip_state,
            &proj,
            "field",
            json!({"region": 1, "id": id, "kind": 5, "center": [0.0, 0.0, 0.0], "half": [2.0, 2.0, 2.0], "vector": [0.1, 0.0, 0.0], "strength": 1.0}),
        );
        assert_eq!(fld["accepted"], true, "field {id} rejected: {fld}");
        let wt = run_cmd(
            &mut flip_state,
            &proj,
            "watch",
            json!({"region": 1, "id": id, "center": [0.0, 0.0, 0.0], "half": [0.5, 0.5, 0.5], "enter": 0.5, "exit": 0.2}),
        );
        assert_eq!(wt["accepted"], true, "watcher {id} rejected: {wt}");
    }
    for id in 21..=24u32 {
        let dr = run_cmd(
            &mut flip_state,
            &proj,
            "drain",
            json!({"region": 1, "id": id, "center": [0.0, -2.0, 0.0], "flowM3s": 0.01}),
        );
        assert_eq!(dr["accepted"], true, "drain {id} rejected: {dr}");
    }
    assert_eq!(flip_state.regions[0].sources.len(), 24);
    assert_eq!(flip_state.regions[0].colliders.len(), 20);
    assert_eq!(flip_state.regions[0].fields.len(), 20);
    assert_eq!(flip_state.regions[0].sensors.len(), 20);
    step_state(&mut flip_state, &proj, 3);
    let vol = run_query(&flip_state, &proj, "volume", json!({"region": 1}));
    assert!(vol["particles"].as_u64().unwrap() > 0);
}

#[test]
fn configurable_detail_bricks_and_particles_preserve_defaults_and_scale() {
    let proj = empty_project();

    // Omitted detailBricks / detailParticles preserve exact defaults (512 / 131_072).
    let default_cfg: FluidsConfig =
        serde_json::from_str(include_str!("data/presets/burst.json")).unwrap();
    let default_state = FluidsState::from_project(&proj, default_cfg, 11).unwrap();
    assert_eq!(default_state.detail_bricks(), 512);
    assert_eq!(default_state.detail_particles(), 131_072);
    let default_info = run_query(&default_state, &proj, "detailInfo", json!({"region": default_state.regions[0].domain.id}));
    assert_eq!(default_info["bricks"], 512);
    assert_eq!(default_info["particles"], 131_072);

    // Custom detailBricks / detailParticles scale the fitted pool and pack into spec row 79.
    let mut custom_cfg: FluidsConfig =
        serde_json::from_str(include_str!("data/presets/burst.json")).unwrap();
    custom_cfg.detail_bricks = Some(1024);
    custom_cfg.detail_particles = Some(262_144);
    custom_cfg.validate().unwrap();

    let custom_state = FluidsState::from_project(&proj, custom_cfg, 11).unwrap();
    assert_eq!(custom_state.detail_bricks(), 1024);
    assert_eq!(custom_state.detail_particles(), 262_144);
    let custom_info = run_query(&custom_state, &proj, "detailInfo", json!({"region": custom_state.regions[0].domain.id}));
    assert_eq!(custom_info["bricks"], 1024);
    assert_eq!(custom_info["particles"], 262_144);

    let spec_row_79 = custom_state.gpu_detail.as_ref().unwrap().spec[0][79];
    assert_eq!(spec_row_79, [1024.0, 262_144.0, 1280.0, 64.0]);

    let snap = custom_state.snapshot();
    let mut restored = FluidsState::from_project(&proj, FluidsConfig::default(), 0).unwrap();
    restored.restore(&snap).unwrap();
    assert_eq!(restored.detail_bricks(), 1024);
    assert_eq!(restored.detail_particles(), 262_144);
    assert_eq!(restored.snapshot(), snap);
}

#[test]
fn more_than_two_detailed_3d_regions_pack_and_snapshot_cleanly() {
    let proj = empty_project();

    // 4 simultaneous detailed 3D GPU regions + lifted detailBricks (> old 2048 ceiling)
    let mut cfg = FluidsConfig {
        detail_bricks: Some(4096),
        detail_particles: Some(262_144),
        ..FluidsConfig::default()
    };
    for i in 1..=4u32 {
        cfg.regions.push(crate::schema::RegionConfig {
            id: crate::schema::IdSpec::Num(i),
            solver: crate::schema::SolverSpec::Code(if i % 2 == 0 {
                SOLVER_SHALLOW
            } else {
                SOLVER_GAS3D
            }),
            size: [4.0, 4.0, 4.0],
            resolution: if i % 2 == 0 { [6, 1, 6] } else { [4, 6, 4] },
            center: [i as f32 * 6.0, 2.0, 0.0],
            initial_volume: if i % 2 == 0 { 4.0 } else { 0.0 },
            initial_concentration: if i % 2 == 0 { 0.0 } else { 0.6 },
            initial_heat: if i % 2 == 0 { 0.0 } else { 0.8 },
            detail: Some(crate::schema::DetailConfig::default()),
            ..Default::default()
        });
    }
    cfg.validate().expect("4 detailed regions + 4096 bricks must validate");

    let mut state = FluidsState::from_project(&proj, cfg, 77).unwrap();
    step_state(&mut state, &proj, 2);
    assert!(state.has_detail_active);
    assert_eq!(state.detail_bricks(), 4096);

    let packets = state.gpu_detail.as_ref().expect("gpu_detail must be populated");
    assert_eq!(packets.spec.len(), 4);
    assert_eq!(packets.ground.len(), 4);
    assert_eq!(packets.region_ids, vec![1, 2, 3, 4]);
    for s in 0..4usize {
        assert_eq!(packets.spec[s][0][0], (s + 1) as f32);
        assert_eq!(packets.spec[s][1][3], 4.0);
        assert_eq!(packets.spec[s][4][3], (s as u32 * 1024) as f32);
        assert_eq!(packets.spec[s][79][0], 4096.0);
    }

    // Bit-exact snapshot/restore round-trip with 4 detailed regions
    let snap = state.snapshot();
    let mut restored = FluidsState::from_project(&proj, FluidsConfig::default(), 0).unwrap();
    restored.restore(&snap).unwrap();
    assert_eq!(restored.gpu_detail.as_ref().unwrap().spec.len(), 4);
    assert_eq!(restored.snapshot(), snap);

    // Dynamic Psychoscript command path also accepts > 2 detailed regions
    let mut dyn_state = FluidsState::from_project(&proj, FluidsConfig::default(), 78).unwrap();
    for i in 1..=4u32 {
        assert_eq!(
            run_cmd(
                &mut dyn_state,
                &proj,
                "create",
                json!({
                    "region": i,
                    "solver": SOLVER_GAS3D,
                    "size": [3.0, 3.0, 3.0],
                    "resolution": [4, 4, 4],
                    "center": [i as f32 * 5.0, 1.5, 0.0],
                    "initialConcentration": 0.5,
                    "initialHeat": 0.5
                }),
            )["accepted"],
            true
        );
        let det_ack = run_cmd(
            &mut dyn_state,
            &proj,
            "detail",
            json!({"region": i, "enabled": true}),
        );
        assert_eq!(det_ack["accepted"], true, "detail command rejected for region {i}: {det_ack}");
    }
    assert_eq!(dyn_state.gpu_detail.as_ref().unwrap().spec.len(), 4);

    // Lifted MAX_DETAIL_BRICKS = 16_384 validates cleanly
    let max_cfg = FluidsConfig {
        detail_bricks: Some(crate::schema::MAX_DETAIL_BRICKS),
        ..FluidsConfig::default()
    };
    assert_eq!(crate::schema::MAX_DETAIL_BRICKS, 16_384);
    max_cfg.validate().unwrap();
}

#[test]
fn coarse_gpu_presentation_packs_above_320_cells_and_96_parcels() {
    let proj = empty_project();
    let mut state = FluidsState::from_project(&proj, FluidsConfig::default(), 91).unwrap();

    // 16x16x16 = 4096 cells (> old 320 cap) and 1024 parcels (> old 96 cap) pack 1:1
    let ack = run_cmd(
        &mut state,
        &proj,
        "create",
        json!({
            "region": 1,
            "solver": SOLVER_FLIP3D,
            "mode": 3,
            "size": [8.0, 8.0, 8.0],
            "resolution": [16, 16, 16],
            "particles": 1024,
            "maxSubsteps": 2,
            "center": [0.0, 4.0, 0.0]
        }),
    );
    assert_eq!(ack["accepted"], true, "4096-cell FLIP3D rejected: {ack}");
    assert_eq!(state.gpu_flow[0].rows[3], [16.0, 16.0, 16.0, 1024.0]);
    let expected_parcel_off = 16 + 2 * 4096;
    let expected_rows = expected_parcel_off + 2 * 1024;
    assert_eq!(state.gpu_flow[0].rows[15][1], expected_parcel_off as f32);
    assert_eq!(state.gpu_flow[0].rows.len(), expected_rows);
    assert_eq!(state.gpu_flow_stride(), expected_rows as u32);

    // 32x32x32 = 32,768 cells (> GPU_CELLS = 16,384) downsamples cleanly to 16,384 cells
    let ack2 = run_cmd(
        &mut state,
        &proj,
        "create",
        json!({
            "region": 2,
            "solver": SOLVER_GAS3D,
            "mode": 3,
            "size": [16.0, 16.0, 16.0],
            "resolution": [32, 32, 32],
            "maxSubsteps": 2,
            "center": [20.0, 8.0, 0.0]
        }),
    );
    assert_eq!(ack2["accepted"], true, "32768-cell GAS3D rejected: {ack2}");
    let shape2 = state.gpu_flow[1].rows[3];
    let gpu_cells2 = shape2[0] * shape2[1] * shape2[2];
    assert!(gpu_cells2 <= crate::schema::GPU_CELLS as f32);
    assert!(gpu_cells2 > 320.0, "must preserve high resolution above old 320 cap: {gpu_cells2}");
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
