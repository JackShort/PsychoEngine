//! Comprehensive unit test suite for `pe-ocean`:
//! 1. Bounded hydrology tests (1:1 port of `crates/world/src/water/tests.rs`)
//! 2. Spectral JONSWAP ocean, shelf, wake trail, hydrodynamics (Hull/Piece/Compound),
//!    Psychoscript API, dormant activation, and deterministic binary snapshot/restore
//! 3. Native authoring & cooker commands (`water.*`, `ocean.*`, schemas, `patch_op`)
//! 4. Static Naga parse & validation of ALL 14 native WGSL shaders

use crate::OceanPlugin;
use crate::hydrology::{CompiledHydrology, validate_point};
use crate::schema::{
    HYDRO_GPU_BYTES, OceanConfig, SpectralConfig, WaterKind, source_bits,
};
use crate::sim::OceanState;
use crate::waves;
use glam::{Quat, Vec3, vec3};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::f32::consts::TAU;
use world::physics::{Body as Rigid, BodyKind, Shape as Collider};
use world::plugin::services::WaterField;
use world::plugin::{InitCtx, PluginRegistry, PluginState, QueryCtx, SimPlugin, TickCtx};
use world::{Landform, Physics, Project, Terrain, Water};

fn close(a: f32, b: f32) {
    assert!((a - b).abs() < 1e-4, "{a} != {b}");
}

fn close_tight(a: f32, b: f32) {
    assert!((a - b).abs() < 1e-5, "{a} != {b}");
}

fn void_terrain() -> Terrain {
    Terrain {
        form: Landform::Void,
        water: Water::Dry,
        ..Default::default()
    }
}

fn parse_ocean_config(v: Value) -> OceanConfig {
    let cfg: OceanConfig = serde_json::from_value(v).unwrap();
    cfg.validate().unwrap();
    cfg
}

fn make_project_with(terrain: Terrain, cfg: Option<OceanConfig>, water_y: f32) -> Project {
    let mut p = world::fixtures::example();
    p.game.terrain = Some(terrain);
    p.game.environment.water_y = water_y;
    p.scene.entities.clear();
    if let Some(c) = cfg {
        p.game
            .plugin_configs
            .insert("ocean".to_string(), serde_json::to_value(c).unwrap());
    }
    p
}

fn sea_config() -> OceanConfig {
    parse_ocean_config(json!({"bodies":[{"id":"channel","kind":"ocean","height":0}]}))
}

fn waves_config() -> OceanConfig {
    parse_ocean_config(json!({
        "bodies": [{
            "id": "wind",
            "kind": "ocean",
            "height": 0,
            "flow": [2, 1],
            "waves": [{"amplitude": 0.2, "direction": [1, 0], "wavelength": 8, "speed": 2}]
        }]
    }))
}

fn vessel(shape: Collider) -> Rigid {
    Rigid {
        shape,
        buoyancy: 2.0,
        linear_damping: 0.0,
        angular_damping: 0.0,
        ..Rigid::default()
    }
}

fn body_world(shape: Collider, rotation: Quat) -> Physics {
    let mut scene = Physics::new(Default::default()).unwrap();
    scene
        .insert("hull", &vessel(shape), [0.0; 3], rotation.to_array())
        .unwrap();
    scene
}

// ============================================================================
// 1. Bounded Hydrology Tests (Migrated from crates/world/src/water/tests.rs)
// ============================================================================

#[test]
fn decoded_fields_enforce_geometry_ranges_and_budgets() {
    for value in [
        json!({"bodies":[]}),
        json!({"bodies":[{"kind":"river","id":"water","points":[[0,3,1],[0,2,1]],"width":5}]}),
        json!({"bodies":[{"kind":"waterfall","id":"water","top":1,"bottom":2,"edge":[[0,1],[2,3]]}]}),
        json!({"bodies":[{"kind":"lake","id":"lake","radius":[1,0],"center":[2,-2]}]}),
        json!({"bodies":[{"kind":"ocean","id":"sea","waves":[{"amplitude":2,"wavelength":2,"direction":[0,1]}]}]}),
        json!({"bodies":[{"kind":"ocean","id":"a"},{"kind":"lake","id":"a","radius":[2,2],"center":[0,0]}]}),
        json!({"bodies":[{"kind":"ocean","id":"a","oops":1}]}),
        json!({"bodies":[{"kind":"ocean","id":"a","shoreFoam":1.5}]}),
        json!({"bodies":[{"kind":"ocean","id":"a"}],"dry":[{"center":[0,0,0],"size":[1,-1,1]}]}),
    ] {
        if let Ok(c) = serde_json::from_value::<OceanConfig>(value.clone()) {
            assert!(c.validate_non_empty().is_err(), "accepted {value}");
        }
    }
    let cfg = waves_config();
    let round: OceanConfig = serde_json::from_value(json!(cfg)).unwrap();
    assert_eq!(round, cfg);
}

#[test]
fn traveling_wave_shares_derivatives_and_flow() {
    let t = void_terrain();
    let cfg = waves_config();
    let hydro = CompiledHydrology::from_physics(&cfg.bodies, &cfg.dry, -2.0, None);
    let top = hydro.sample(&t, [2.0, -0.25, 0.0], 0.0).unwrap();
    close_tight(top.height, 0.2);
    close_tight(top.depth, 0.45);
    assert!(top.submerged && top.water_depth.is_none());
    close_tight(top.normal[0], 0.0);
    close_tight(top.normal[1], 1.0);

    let first = hydro.sample(&t, [0.0, 1.0, 0.0], 0.0).unwrap();
    close_tight(first.height, 0.0);
    close_tight(first.normal[0] / first.normal[1], -0.2 * TAU / 8.0);
    assert_eq!(first.velocity, [2.0, 0.0, 1.0]);
    close_tight(hydro.sample(&t, [0.0, 0.0, 0.0], 1.0).unwrap().height, -0.2);
    close_tight(hydro.rest_height(&t, 0.0, 0.0).unwrap(), 0.0);

    let gpu = hydro.pack_gpu(&t, 0.0, [2.0, -0.25, 0.0]);
    assert_eq!(HYDRO_GPU_BYTES, 4096);
    close_tight(gpu[1][1], top.depth);
}

#[test]
fn rotated_lakes_sloped_channels_and_vertical_sheets() {
    let t = void_terrain();
    let cfg = parse_ocean_config(json!({
        "bodies": [
            {"kind":"lake","id":"pool","center":[0,0],"radius":[3,1],"yaw":1.5707964,"height":1.5},
            {"kind":"river","id":"run","points":[[8,5,0],[12,4,0],[12,4,4]],"width":2,"speed":2},
            {"kind":"waterfall","id":"spill","edge":[[-2,0],[2,0]],"top":4,"bottom":1.5,"speed":6}
        ],
        "dry": [{"center":[0,1.5,-2],"size":[1,1,1]}]
    }));
    let p = make_project_with(t.clone(), Some(cfg.clone()), 0.0);
    let state = OceanState::from_project(&p, cfg, 0, None).unwrap();
    let hydro = &state.compiled_hydrology;

    assert_eq!(hydro.sample(&t, [0.0, 0.0, 2.0], 0.0).unwrap().kind, WaterKind::Lake);
    assert!(hydro.sample(&t, [2.0, 0.0, 0.0], 0.0).is_none());
    assert!(hydro.sample(&t, [0.0, 0.0, -2.0], 0.0).is_none());

    let chute = hydro.sample(&t, [10.0, 4.0, 0.0], 2.0).unwrap();
    assert_eq!(chute.id, "run");
    assert_eq!(chute.velocity, [2.0, -0.5, 0.0]);
    close_tight(chute.height, 4.5);
    close_tight(chute.normal[0] / chute.normal[1], 0.25);

    let pour = hydro.sample(&t, [0.0, 3.0, 0.0], 2.0).unwrap();
    assert!(!pour.submerged);
    assert_eq!(pour.kind, WaterKind::Waterfall);
    assert_eq!(pour.velocity, [0.0, -6.0, 0.0]);

    // Verify WaterField::waterfall and sample_for_body return the falling curtain contract.
    let fall_sample = state.waterfall(vec3(0.0, 3.0, 0.0), None, None).unwrap();
    assert!(fall_sample.is_waterfall);
    assert_eq!(fall_sample.kind, WaterKind::Waterfall as u8);
    assert_eq!(fall_sample.velocity, vec3(0.0, -6.0, 0.0));
    let body_sample = state
        .sample_for_body(vec3(0.0, 3.0, 0.0), 2.0, None, None)
        .unwrap();
    assert!(body_sample.is_waterfall);
    assert_eq!(body_sample.velocity, vec3(0.0, -6.0, 0.0));

    // Less foam on one shore changes that body's drawing record and nothing else.
    let tags = |h: &CompiledHydrology| {
        let words = h.pack_gpu(&t, 0.0, [0.0; 3]);
        (0..h.patches.len()).map(|i| words[crate::hydrology::PATCH_OFFSET + i * 5][3] as u32).collect::<Vec<_>>()
    };
    let mut calm = state.config.clone();
    calm.bodies[0].shore_foam = 0.0;
    calm.bodies[1].shore_foam = 0.6;
    let still = OceanState::from_project(&p, calm, 0, None).unwrap();
    let still = &still.compiled_hydrology;
    let (before, after) = (tags(hydro), tags(still));
    assert!(before.iter().all(|tag| tag >> 7 == 0));
    assert_eq!(after.iter().map(|tag| tag >> 7).collect::<Vec<_>>(), [255, 102, 102, 0]);
    assert!(before.iter().zip(&after).all(|(a, b)| a & 127 == b & 127));
    let pool = |h: &CompiledHydrology| format!("{:?}", h.sample(&t, [0.0, 0.0, 2.0], 0.0));
    assert_eq!(pool(still), pool(hydro));
}

#[test]
fn pressure_restores_a_tilted_hull_and_leaves_neutral_shapes_in_equilibrium() {
    let t = void_terrain();
    let cfg = sea_config();
    let proj = make_project_with(t.clone(), Some(cfg.clone()), 0.0);
    let state = OceanState::from_project(&proj, cfg, 0, None).unwrap();

    for (shape, rotation) in [
        (Collider::Sphere { radius: 1.0 }, Quat::IDENTITY),
        (
            Collider::Capsule {
                radius: 0.5,
                half_height: 0.8,
            },
            Quat::IDENTITY,
        ),
        (
            Collider::Capsule {
                radius: 0.5,
                half_height: 0.8,
            },
            Quat::from_rotation_z(TAU * 0.25),
        ),
        (
            Collider::Box {
                half_extents: [2.0, 0.5, 1.0],
            },
            Quat::IDENTITY,
        ),
    ] {
        let mut w = body_world(shape, rotation);
        for tick in 1..=120 {
            w.step_at_with_water(&t, 0.0, tick, Some(&state)).unwrap();
        }
        let pose = w.pose("hull").unwrap();
        assert!(
            pose.translation.iter().all(|v| v.abs() < 1e-4)
                && pose.angular_velocity.iter().all(|v| v.abs() < 1e-4),
            "{pose:?}"
        );
    }

    let mut w = body_world(
        Collider::Box {
            half_extents: [1.6, 0.35, 2.0],
        },
        Quat::from_rotation_z(0.2),
    );
    w.step_at_with_water(&t, 0.0, 1, Some(&state)).unwrap();
    assert!(w.pose("hull").unwrap().angular_velocity[2] < 0.0);
    for tick in 2..=501 {
        w.step_at_with_water(&t, 0.0, tick, Some(&state)).unwrap();
    }
    let pose = w.pose("hull").unwrap();
    assert!(
        pose.rotation[2].abs() < 0.01 && pose.translation[1].abs() < 0.01,
        "{pose:?}"
    );
}

#[test]
fn following_cutout_excludes_water_without_lifting_the_passenger() {
    let t = void_terrain();
    let cfg = parse_ocean_config(json!({
        "bodies": [{"id":"sea","kind":"ocean","flow":[3,0],"height":0}],
        "dry": [{"center":[0,0,0],"size":[4,3,4],"follow":"boat"}]
    }));
    let mut w = Physics::new(Default::default()).unwrap();
    let hull = Rigid {
        mask: 0,
        ..vessel(Collider::Box {
            half_extents: [1.5, 0.4, 1.0],
        })
    };
    w.insert("boat", &hull, [0.0; 3], Quat::IDENTITY.to_array())
        .unwrap();
    w.insert(
        "bag",
        &vessel(Collider::Sphere { radius: 0.15 }),
        [0.0; 3],
        Quat::IDENTITY.to_array(),
    )
    .unwrap();

    // Build Project with the boat entity so validate_owners passes.
    let mut proj = make_project_with(t.clone(), Some(cfg.clone()), 0.0);
    proj.scene.entities.push(serde_json::from_value(json!({
        "id": "boat",
        "name": "Boat",
        "components": {
            "Transform": {"translation": [0, 0, 0]},
            "Body": {
                "kind": "dynamic",
                "buoyancy": 2,
                "shape": {"type": "box", "halfExtents": [1.5, 0.4, 1.0]}
            }
        }
    })).unwrap());
    let mut state = OceanState::from_project(&proj, cfg, 0, Some(&w)).unwrap();

    // Owner-aware dry-deck contract: boat ignores its own following deck, passenger bag is clipped.
    let deck_pose = |id: &str| {
        w.pose(id)
            .filter(|p| p.enabled)
            .map(|p| (Vec3::from(p.translation), Quat::from_array(p.rotation)))
    };
    assert!(!state.is_clipped(Vec3::ZERO, Some("boat"), Some(&deck_pose)));
    assert!(state.is_clipped(Vec3::ZERO, Some("bag"), Some(&deck_pose)));
    let boat_sample = state
        .sample_for_body(Vec3::ZERO, 0.0, Some("boat"), Some(&deck_pose))
        .unwrap();
    assert_eq!(boat_sample.velocity, vec3(3.0, 0.0, 0.0));
    assert!(state
        .sample_for_body(Vec3::ZERO, 0.0, Some("bag"), Some(&deck_pose))
        .is_none());
    assert!(state.sample(Vec3::ZERO, 0.0).is_none());

    w.apply(
        "boat",
        world::BodyAction::Teleport {
            translation: [9.0, 0.0, 0.0],
            rotation: Quat::IDENTITY.to_array(),
        },
    )
    .unwrap();
    // Dynamic deck_pose closure immediately reflects teleported boat pose without rebuilding!
    let deck_pose_moved = |id: &str| {
        w.pose(id)
            .filter(|p| p.enabled)
            .map(|p| (Vec3::from(p.translation), Quat::from_array(p.rotation)))
    };
    assert!(state
        .sample_for_body(Vec3::ZERO, 0.0, Some("bag"), Some(&deck_pose_moved))
        .is_some());
    assert!(state
        .sample_for_body(vec3(9.0, 0.0, 0.0), 0.0, Some("bag"), Some(&deck_pose_moved))
        .is_none());
    assert!(state
        .sample_for_body(vec3(9.0, 0.0, 0.0), 0.0, Some("boat"), Some(&deck_pose_moved))
        .is_some());

    state.rebuild_derived(Some(&w));
    assert!(state.sample(Vec3::ZERO, 0.0).is_some());
    assert!(state.sample(Vec3::new(9.0, 0.0, 0.0), 0.0).is_none());
}

#[test]
fn wake_is_visual_and_clock_is_checkpointed() {
    let t = void_terrain();
    let cfg = waves_config();
    let proj = make_project_with(t.clone(), Some(cfg.clone()), 0.0);
    let mut w = Physics::new(Default::default()).unwrap();
    let ship = Rigid {
        kind: BodyKind::Kinematic,
        velocity: [7.0, 0.0, 1.0],
        ..vessel(Collider::Box {
            half_extents: [2.0, 0.5, 1.0],
        })
    };
    w.insert("boat", &ship, [0.0; 3], Quat::IDENTITY.to_array())
        .unwrap();

    let bare = CompiledHydrology::from_physics(&cfg.bodies, &cfg.dry, 0.0, Some(&w));
    let mut wake = bare.clone();
    wake.update_wakes(&t, Some(&w), 0.0);

    let p = bare.sample(&t, [-2.0, 0.0, 1.25], 0.0).unwrap();
    let q = wake.sample(&t, [-2.0, 0.0, 1.25], 0.0).unwrap();
    assert!(q.wake > 0.1);
    assert_eq!(p.height, q.height);
    assert_eq!(p.normal, q.normal);
    assert_eq!(p.velocity, q.velocity);
    assert_eq!(wake.pack_gpu(&t, 0.0, [0.0; 3])[0][3], 1.0);

    let state = OceanState::from_project(&proj, cfg, 0, None).unwrap();
    let mut floating = body_world(Collider::Sphere { radius: 1.0 }, Quat::IDENTITY);
    floating
        .step_at_with_water(&t, 0.0, 120, Some(&state))
        .unwrap();
    let mut copy: Physics = serde_json::from_value(json!(floating)).unwrap();
    for i in 121..220 {
        floating
            .step_at_with_water(&t, 0.0, i, Some(&state))
            .unwrap();
        copy.step_at_with_water(&t, 0.0, i, Some(&state)).unwrap();
        assert_eq!(floating, copy);
    }
}

#[test]
fn drifting_buoy_recovers_after_water_entry_and_stays_afloat() {
    let t = void_terrain();
    let base_cfg = parse_ocean_config(json!({
        "bodies": [{
            "id": "bay",
            "kind": "lake",
            "center": [0, 0],
            "radius": [12, 9],
            "height": 0,
            "waves": [
                {"direction": [1, 0.4], "amplitude": 0.143, "wavelength": 5.6, "speed": 1.29},
                {"direction": [-0.41, 1], "amplitude": 0.056, "wavelength": 2.57, "speed": 1.75}
            ],
            "flow": [0.2, 0.17]
        }]
    }));
    for drag in [2.5, 6.0, 9.0] {
        let mut cfg = base_cfg.clone();
        cfg.bodies[0].drag = drag;
        let proj = make_project_with(t.clone(), Some(cfg.clone()), 0.0);
        let state = OceanState::from_project(&proj, cfg, 0, None).unwrap();

        let mut w = Physics::new(Default::default()).unwrap();
        let buoy = Rigid {
            buoyancy: 2.1,
            can_sleep: false,
            shape: Collider::Sphere { radius: 0.47 },
            ..Rigid::default()
        };
        w.insert("buoy", &buoy, [-2.0, 1.0, 2.4], Quat::IDENTITY.to_array())
            .unwrap();
        for tick in 1..=600 {
            w.step_at_with_water(&t, 0.0, tick, Some(&state)).unwrap();
            let p = w.pose("buoy").unwrap();
            let q = state
                .compiled_hydrology
                .sample(&t, p.translation, tick as f32 / 60.0)
                .unwrap();
            if tick == 45 {
                assert_eq!(p.translation[1] + 0.47 < q.height, drag < 6.0);
            }
            if tick == 91 {
                assert!(p.translation[1] > q.height);
            }
            if tick > 105 {
                assert!(
                    (p.translation[1] - q.height).abs() < 0.47,
                    "{tick} {p:?} {q:?}"
                );
            }
        }
        assert!(w.pose("buoy").unwrap().translation[0] > -0.5);
    }
}

#[test]
fn shoreline_static_navigation_and_authored_samples_agree() {
    let mut t = void_terrain();
    t.form = Landform::Flat;
    let cfg = parse_ocean_config(json!({
        "bodies": [{
            "kind": "lake",
            "id": "water",
            "height": 1,
            "center": [0, 0],
            "radius": [4, 4],
            "waves": [{"direction": [1, 0], "amplitude": 0.2, "wavelength": 8, "speed": 2}]
        }],
        "dry": [{"center": [0, 1, 0], "size": [2, 2, 2]}]
    }));
    let proj = make_project_with(t.clone(), Some(cfg.clone()), -2.0);
    let field = OceanPlugin.build_static_water_field(&proj, None).unwrap();

    assert!(field.bank(2.0, 0.0) < 0.0);
    assert!(field.bank(4.5, 0.0) > 0.0);
    assert!(field.sand_fraction(4.5, 0.0, 0.0, 0.5) > 0.2);
    assert!(field.rest_height(0.0, 0.0).is_none());
    close_tight(field.rest_height(2.0, 0.0).unwrap(), 1.0);

    let hydro = CompiledHydrology::from_physics(&cfg.bodies, &cfg.dry, -2.0, None);
    assert!(hydro.sample(&t, [2.0, -1.0, 0.0], 0.0).is_none());
    assert!(hydro.sample(&t, [0.0, 0.0, 0.0], 0.0).is_none());
    let top = hydro.sample(&t, [2.0, 0.1, 0.0], 0.0).unwrap();
    close_tight(top.depth, 1.1);
    close_tight(top.water_depth.unwrap(), 1.2);
}

#[test]
fn a_lake_in_void_3d_terrain_answers_queries_and_solid_ground_blocks_underground() {
    let void_land: Terrain = serde_json::from_value(json!({
        "form": "void", "water": "dry",
    }))
    .unwrap();
    let solid: Terrain = serde_json::from_value(json!({
        "form": "flat", "elevation": 3, "water": "dry",
    }))
    .unwrap();
    let cfg = parse_ocean_config(json!({"bodies":[
        {"id":"pool","kind":"lake","height":0,"center":[0,0],"radius":[30,30]}]}));
    let water = CompiledHydrology::from_physics(&cfg.bodies, &cfg.dry, 0.0, None);
    let pool = water.sample(&void_land, [0., -1., 0.], 0.).expect("water in void 3D basin");
    close(pool.depth, 1.);
    assert!(pool.submerged && pool.water_depth.is_none());
    let beside = water.sample(&void_land, [20., -1., 0.], 0.).expect("water across basin");
    assert!(beside.submerged && beside.water_depth.is_none());
    assert!(water.sample(&solid, [20., 3.5, 0.], 0.).is_none(), "bank");
    assert!(water.sample(&solid, [20., -1., 0.], 0.).is_none(), "soil");
}

#[test]
fn the_open_sea_spans_void_3d_terrain_and_stops_at_solid_ground() {
    let cfg = parse_ocean_config(json!({"spectral": {"wind": [6, 0]}}));
    let state = |terrain: &Terrain| {
        let project = make_project_with(terrain.clone(), Some(cfg.clone()), 0.0);
        OceanState::from_project(&project, cfg.clone(), 7, None).unwrap()
    };
    let open_land: Terrain =
        serde_json::from_value(json!({"form": "void", "water": "sea"})).unwrap();
    let solid_land: Terrain =
        serde_json::from_value(json!({"form": "flat", "elevation": 3, "water": "sea"})).unwrap();
    let (open, whole) = (state(&open_land), state(&solid_land));
    for x in [0., 20., 90.] {
        let p = Vec3::new(x, -1., 0.);
        let sea = open.sample(p, 0.).unwrap_or_else(|| panic!("no sea at {x}"));
        assert!(sea.height.is_finite() && sea.height > p.y, "expected sea above {p:?} at {x}, got {}", sea.height);
        assert!(whole.sample(p, 0.).is_none(), "soil at {x}");
    }
    assert!(whole.sample(Vec3::new(20., 3.5, 0.), 0.).is_none(), "bank");
    assert!(open.rest_height(0., 0.).is_some() && whole.rest_height(20., 0.).is_none());
}

#[test]
fn gpu_agreement_fixture() {
    let t = void_terrain();
    let moving = parse_ocean_config(json!({
        "bodies": [{
            "id": "sound",
            "kind": "ocean",
            "height": 0.2,
            "flow": [0.75, -0.4],
            "waves": [
                {"direction": [1, 0.4], "amplitude": 0.19, "wavelength": 5.6, "speed": 1.29},
                {"direction": [-0.41, 1], "amplitude": 0.056, "wavelength": 2.57, "phase": 1.25},
                {"direction": [0, 1], "amplitude": 0.43, "wavelength": 31, "speed": 3.8, "phase": -0.6}
            ]
        }],
        "dry": [{"center": [0, 0, 0], "size": [3.1, 2.6, 1.5], "follow": "boat"}]
    }));
    let basin = parse_ocean_config(json!({
        "bodies": [
            {"id": "lake", "kind": "lake", "center": [-2, 1], "radius": [4.7, 2.5], "yaw": 0.35, "height": 0.1,
             "waves": [{"direction": [-0.41, 1], "amplitude": 0.12, "wavelength": 2.57, "speed": 1.7}]},
            {"id": "river", "kind": "river", "points": [[5, 3, -4], [6, 2, 2], [7, 2, 4]], "width": 2.4, "speed": 1.2},
            {"id": "falls", "kind": "waterfall", "edge": [[-4, -1], [-1, -1]], "top": 4, "bottom": 0.23, "speed": 3.7}
        ],
        "dry": [{"center": [-1, 0, 1], "size": [1, 1, 1.6], "yaw": -0.5}]
    }));

    let mut w = Physics::new(Default::default()).unwrap();
    let ship = Rigid {
        kind: BodyKind::Kinematic,
        velocity: [7.0, 0.0, 2.0],
        ..vessel(Collider::Box {
            half_extents: [1.55, 0.6, 0.75],
        })
    };
    let orientation = Quat::from_rotation_z(0.3) * Quat::from_rotation_y(-0.35);
    w.insert("boat", &ship, [1.0, 0.2, 0.5], orientation.to_array())
        .unwrap();

    for (cfg, seconds, eye, falls) in [
        (&moving, 0.0, [-2.0, -2.0, 1.0], false),
        (&moving, 41.7, [2.0, 1.0, 3.0], false),
        (&moving, 153.4, [1.0, 0.2, 0.5], false),
        (&basin, 1.2, [-2.0, -1.0, 0.0], true),
        (&basin, 70.0, [-1.0, -0.1, 1.0], true),
    ] {
        let mut hydro = CompiledHydrology::from_physics(&cfg.bodies, &cfg.dry, 0.0, Some(&w));
        hydro.update_wakes(&t, Some(&w), seconds);
        let depth = hydro.sample(&t, eye, seconds).map_or(0.0, |s| s.depth);
        let packed = hydro.pack_gpu(&t, seconds, eye);
        assert_eq!(packed[1][0], 1.0);
        assert_eq!(packed[1][1], depth);
        if falls {
            for y in [0.48, 1.0, 2.8, 3.95] {
                for x in [-3.9, -2.0, -1.06] {
                    let s = hydro.fall(vec3(x, y, -1.0), None, None).unwrap();
                    assert_eq!(s.kind, WaterKind::Waterfall);
                }
            }
        }
    }
    assert!(validate_point([1.0, 0.0, 10_001.0]).is_ok());
    assert!(validate_point([1.0, 0.0, 100_001.0]).is_err());
    assert!(validate_point([0.0, f32::NAN, 0.0]).is_err());
}

// ============================================================================
// 2. Spectral JONSWAP Ocean, Snapshot/Restore, Hydrodynamics, Psychoscript
// ============================================================================

#[test]
fn spectral_jonswap_waves_and_periodic_evaluation() {
    let mut sea = [[0.0f32; 4]; 46];
    let spec = crate::sim::SpectralRuntime::from_config(&SpectralConfig::default(), 7);
    spec.pack_header(120, &mut sea);
    let basis = waves::prepare(&sea, [0.0; 2]);
    assert!(basis.count() > 0);
    let packed = waves::pack_modes(&basis);
    assert!(packed[0][0] >= 0.0);

    let (h0, n0, v0) = waves::sample(&basis, 5.0, -3.0);
    assert!(h0.is_finite());
    assert!(n0[1] > 0.5 && n0.iter().all(|v| v.is_finite()));
    assert!(v0.iter().all(|v| v.is_finite()));

    // All three tiles (192 m, 48 m, 8 m) divide 192 m evenly -> exact periodicity at +192 m!
    let (h1, n1, v1) = waves::sample(&basis, 5.0 + 192.0, -3.0 + 192.0);
    close(h0, h1);
    for i in 0..3 {
        close(n0[i], n1[i]);
        close(v0[i], v1[i]);
    }
}

#[test]
fn dormant_activation_and_optional_dependencies() {
    assert_eq!(OceanPlugin.id(), "ocean");
    assert_eq!(OceanPlugin.dependencies(), &[] as &[&str]);
    assert_eq!(OceanPlugin.optional_dependencies(), &["atmosphere"]);

    let dry_project = make_project_with(void_terrain(), None, 0.0);
    assert!(!OceanPlugin.is_active(&dry_project));
    assert!(OceanPlugin.build_static_water_field(&dry_project, None).is_none());

    let mut sea_terrain = void_terrain();
    sea_terrain.water = Water::Sea;
    let legacy_sea = make_project_with(sea_terrain, None, 0.0);
    assert!(OceanPlugin.is_active(&legacy_sea));
    assert!(OceanPlugin.build_static_water_field(&legacy_sea, None).is_some());

    let configured = make_project_with(
        void_terrain(),
        Some(OceanConfig {
            spectral: Some(SpectralConfig::default()),
            ..Default::default()
        }),
        0.0,
    );
    assert!(OceanPlugin.is_active(&configured));
}

#[test]
fn deterministic_snapshot_restore_and_negative_zero_canonicalization() {
    let mut cfg = OceanConfig {
        spectral: Some(SpectralConfig {
            level: -0.0,
            wind: [-12.0, 2.5],
            fetch: 95_000.0,
            ..Default::default()
        }),
        bodies: vec![serde_json::from_value(json!({
            "id": "harbor",
            "kind": "lake",
            "center": [20.0, 0.0],
            "radius": [10.0, 8.0],
            "height": 1.0
        }))
        .unwrap()],
        dry: vec![serde_json::from_value(json!({
            "center": [20.0, 1.0, 0.0],
            "size": [2.0, 2.0, 2.0]
        }))
        .unwrap()],
        ripples: vec![serde_json::from_value(json!({
            "tick": 3,
            "point": [4.0, -2.0],
            "amplitude": 0.4,
            "radius": 0.8
        }))
        .unwrap()],
    };
    let mut proj = make_project_with(void_terrain(), Some(cfg.clone()), 0.0);
    proj.scene.entities.push(
        serde_json::from_value(json!({
            "id": "reef",
            "name": "Reef",
            "components": {
                "Transform": {"translation": [-8.0, 0.0, 2.0]},
                "PluginData": {"ocean.Rock": {"radius": 2.0, "top": 1.5}}
            }
        }))
        .unwrap(),
    );

    let mut state_a = OceanState::from_project(&proj, cfg.clone(), 42, None).unwrap();
    state_a.tick = 17;
    state_a.spectral.level = -0.0;
    state_a.impulses.push(crate::sim::RippleImpulse {
        point: [-0.0, 3.5],
        amplitude: 0.5,
        radius: 1.2,
        born_tick: 15,
    });
    state_a.rebuild_derived(None);

    let snap_a = state_a.snapshot();
    assert_eq!(&snap_a[0..4], b"PEOC");

    // Mutate state_b completely, then restore from snap_a.
    cfg.spectral.as_mut().unwrap().level = 12.0;
    let mut state_b = OceanState::from_project(&proj, cfg, 99, None).unwrap();
    assert_ne!(state_a.digest(), state_b.digest());

    state_b.restore(&snap_a).unwrap();
    assert_eq!(state_a.snapshot(), state_b.snapshot());
    assert_eq!(state_a.digest(), state_b.digest());
    assert_eq!(state_b.tick, 17);
    assert_eq!(state_b.spectral.level.to_bits(), 0.0f32.to_bits());
    assert_eq!(state_b.impulses.len(), 1);
    assert_eq!(state_b.impulses[0].point[0].to_bits(), 0.0f32.to_bits());
    assert_eq!(state_b.rocks.len(), 1);
    // A rock's height counts from the ground below it, before the first tick as well.
    proj.game.terrain = Some(Terrain { form: Landform::Flat, elevation: 3.0, ..void_terrain() });
    let high = OceanState::from_project(&proj, state_b.config.clone(), 42, None).unwrap();
    let rock_off = high.sea_packet[6][2] as usize;
    assert_eq!(high.sea_packet[rock_off], [-8.0, 2.0, 2.0, 4.5]);

    // Derived wave evaluation must match bit-for-bit after restore.
    let s_a = state_a.sample(Vec3::new(3.0, 0.0, -4.0), 17.0 / 60.0).unwrap();
    let s_b = state_b.sample(Vec3::new(3.0, 0.0, -4.0), 17.0 / 60.0).unwrap();
    assert_eq!(s_a, s_b);
}

#[test]
fn hull_piece_and_compound_buoyancy_and_psychoscript_api() {
    let cfg = OceanConfig {
        spectral: Some(SpectralConfig {
            level: 0.0,
            wind: [-8.0, 0.0],
            fetch: 90_000.0,
            sources: source_bits::ALL,
            ..Default::default()
        }),
        ..Default::default()
    };
    let mut proj = make_project_with(void_terrain(), Some(cfg), 0.0);

    // Hull entity (box submerged slightly below sea level so buoyancy pushes it up).
    proj.scene.entities.push(
        serde_json::from_value(json!({
            "id": "packet",
            "name": "Packet",
            "components": {
                "Transform": {"translation": [0.0, -1.0, 0.0]},
                "Body": {
                    "kind": "dynamic",
                    "mass": 50000.0,
                    "canSleep": false,
                    "buoyancy": 0.0,
                    "velocity": [5.0, 0.0, 0.0],
                    "shape": {"type": "box", "halfExtents": [8.0, 3.0, 2.5]}
                },
                "PluginData": {
                    "ocean.Hull": {}
                }
            }
        }))
        .unwrap(),
    );

    // Detached Piece (prism) submerged at y = -0.8.
    proj.scene.entities.push(
        serde_json::from_value(json!({
            "id": "crate1",
            "name": "Crate",
            "components": {
                "Transform": {"translation": [15.0, -0.8, 4.0]},
                "Body": {
                    "kind": "dynamic",
                    "mass": 200.0,
                    "canSleep": false,
                    "buoyancy": 0.0,
                    "shape": {"type": "box", "halfExtents": [0.6, 0.6, 0.6]}
                },
                "PluginData": {
                    "ocean.Piece": {
                        "model": 1,
                        "column": [0.0, 0.0, 0.0, 1.728],
                        "halfExtents": [0.6, 0.6, 0.6]
                    }
                }
            }
        }))
        .unwrap(),
    );

    // Compound multi-part Piece + PieceParts.
    let cube_verts: Vec<[f32; 3]> = vec![
        [-0.5, -0.5, -0.5],
        [0.5, -0.5, -0.5],
        [0.5, 0.5, -0.5],
        [-0.5, 0.5, -0.5],
        [-0.5, -0.5, 0.5],
        [0.5, -0.5, 0.5],
        [0.5, 0.5, 0.5],
        [-0.5, 0.5, 0.5],
    ];
    let cube_tris: Vec<[u32; 3]> = vec![
        [0, 2, 1],
        [0, 3, 2],
        [4, 5, 6],
        [4, 6, 7],
        [0, 1, 5],
        [0, 5, 4],
        [2, 3, 7],
        [2, 7, 6],
        [1, 2, 6],
        [1, 6, 5],
        [3, 0, 4],
        [3, 4, 7],
    ];
    let shifted_verts: Vec<[f32; 3]> = cube_verts
        .iter()
        .map(|&[x, y, z]| [x + 1.2, y, z])
        .collect();
    proj.scene.entities.push(
        serde_json::from_value(json!({
            "id": "raft",
            "name": "Raft",
            "components": {
                "Transform": {"translation": [-15.0, -0.5, -3.0]},
                "Body": {
                    "kind": "dynamic",
                    "mass": 400.0,
                    "canSleep": false,
                    "buoyancy": 0.0,
                    "shape": {
                        "type": "compound",
                        "parts": [
                            {"type": "convex", "vertices": cube_verts, "triangles": cube_tris},
                            {"type": "convex", "vertices": shifted_verts, "triangles": cube_tris}
                        ]
                    }
                },
                "PluginData": {
                    "ocean.Piece": {"model": 0},
                    "ocean.PieceParts": {"count": 2}
                }
            }
        }))
        .unwrap(),
    );

    // Initialize via SimPlugin::init.
    let reg = PluginRegistry::new();
    let cfg_val = proj.game.plugin_configs["ocean"].clone();
    let init_ctx = InitCtx {
        project: &proj,
        config: &cfg_val,
        seed: 7,
    };
    let mut boxed = OceanPlugin.init(&init_ctx).unwrap();

    let mut physics = Physics::new(Default::default()).unwrap();
    for e in &proj.scene.entities {
        let body = e.components.body.as_ref().unwrap();
        let pos = proj.position(e);
        physics
            .insert(&e.id, body, pos, Quat::IDENTITY.to_array())
            .unwrap();
    }
    let stage = world::Stage::from_project(&proj);
    let other_states: BTreeMap<&'static str, Box<dyn PluginState>> = BTreeMap::new();
    let mut poses: BTreeMap<String, world::arcade::Presentation> = BTreeMap::new();

    // Advance 5 ticks with pre_physics -> physics.step -> post_physics.
    for tick in 1..=5u32 {
        {
            let mut tctx = TickCtx {
                tick,
                dt: 1.0 / 60.0,
                seed: 7,
                stage: &stage,
                physics: &mut physics,
                poses: &mut poses,
                other_states: &other_states,
                registry: &reg,
            };
            OceanPlugin.pre_physics(boxed.as_mut(), &mut tctx).unwrap();
        }
        physics.step_at(&stage.terrain, 0.0, tick).unwrap();
        {
            let mut tctx = TickCtx {
                tick,
                dt: 1.0 / 60.0,
                seed: 7,
                stage: &stage,
                physics: &mut physics,
                poses: &mut poses,
                other_states: &other_states,
                registry: &reg,
            };
            OceanPlugin.post_physics(boxed.as_mut(), &mut tctx).unwrap();
        }
    }

    let state = boxed.as_any().downcast_ref::<OceanState>().unwrap();
    // Verify buoyancy acted on Hull, Piece, and Compound Piece!
    let hull_diag = state.hulls["packet"].diag;
    assert!(hull_diag.displacement > 10.0, "{hull_diag:?}");
    assert!(hull_diag.buoyancy[1] > 100_000.0, "{hull_diag:?}");

    let piece_diag = state.pieces["crate1"].diag;
    assert!(piece_diag.displacement > 0.1, "{piece_diag:?}");
    assert!(piece_diag.buoyancy[1] > 1000.0, "{piece_diag:?}");

    let raft_diag = state.pieces["raft"].diag;
    assert!(raft_diag.displacement > 0.2, "{raft_diag:?}");
    assert!(raft_diag.buoyancy[1] > 2000.0, "{raft_diag:?}");

    // Moving hull at 5 m/s emitted pressure dipoles into TrailState.
    assert!(state.trail.packets.iter().any(|p| p.impulse > 0.0));

    // Verify Psychoscript schema exposes all 8 methods & 4 component schemas.
    let schema = OceanPlugin.script_schema();
    assert_eq!(schema.methods.len(), 8);
    assert_eq!(schema.components.len(), 4);

    // Exercise all 8 Psychoscript methods!
    {
        let mut tctx = TickCtx {
            tick: 6,
            dt: 1.0 / 60.0,
            seed: 7,
            stage: &stage,
            physics: &mut physics,
            poses: &mut poses,
            other_states: &other_states,
            registry: &reg,
        };
        // 1. configure
        let r = OceanPlugin
            .script_command(
                boxed.as_mut(),
                "configure",
                &json!({"level": 0.5, "wind": [-14.0, 2.0]}),
                &mut tctx,
            )
            .unwrap();
        assert_eq!(r["accepted"], true);

        // 2. sources
        let r = OceanPlugin
            .script_command(boxed.as_mut(), "sources", &json!({"enabled": 255}), &mut tctx)
            .unwrap();
        assert_eq!(r["accepted"], true);
        assert!(OceanPlugin
            .script_command(boxed.as_mut(), "sources", &json!({"enabled": 512}), &mut tctx)
            .is_err());

        // 3. airflow
        let r = OceanPlugin
            .script_command(
                boxed.as_mut(),
                "airflow",
                &json!({
                    "enabled": true,
                    "mean": [-9.0, 0.0, 1.5],
                    "gust": [-2.0, 0.0, 0.5],
                    "rain": 0.4,
                    "sourceTick": 6,
                    "responseTicks": 10
                }),
                &mut tctx,
            )
            .unwrap();
        assert_eq!(r["accepted"], true);

        // 4. ripple (no artificial 8-per-20-tick ceiling)
        for i in 0..9 {
            let r = OceanPlugin
                .script_command(
                    boxed.as_mut(),
                    "ripple",
                    &json!({"point": [i as f32, 0.0], "amplitude": 0.3, "radius": 0.6}),
                    &mut tctx,
                )
                .unwrap();
            assert_eq!(r["accepted"], true, "ripple {i} rejected");
        }
    }

    // Queries: flow, status, surface, sample
    let qctx = QueryCtx {
        tick: 6,
        seed: 7,
        stage: &stage,
        physics: &physics,
        poses: &poses,
        states: &other_states,
        registry: &reg,
    };
    let flow = OceanPlugin
        .script_query(boxed.as_ref(), "flow", &json!({}), &qctx)
        .unwrap();
    assert_eq!(flow["active"], true);

    let status = OceanPlugin
        .script_query(boxed.as_ref(), "status", &json!({}), &qctx)
        .unwrap();
    assert_eq!(status["sources"], 255);
    assert_eq!(status["impulses"], 9);
    assert_eq!(status["hulls"], 1);

    let surf = OceanPlugin
        .script_query(boxed.as_ref(), "surface", &json!({"point": [0.0, 0.0, 0.0]}), &qctx)
        .unwrap();
    assert_eq!(surf["wet"], true);
    assert!(surf["height"].as_f64().unwrap().is_finite());

    let samp = OceanPlugin
        .script_query(boxed.as_ref(), "sample", &json!({"point": [0.0, -1.0, 0.0]}), &qctx)
        .unwrap();
    assert_eq!(samp["wet"], true);
    assert!(samp["depth"].as_f64().unwrap() > 0.0);
}

/// The sea, lakes, rivers, falls and decks stay where they are when the origin of a streamed world
/// moves, and so do the wakes and ripples on them.
#[test]
fn water_keeps_its_place_when_the_frame_origin_moves() {
    let source = r#"function step(f) {
        const v = f.plugin("ocean"), o = f.level.stream.origin.map(c => c * 64), at = (x, y, z) => [x - o[0], y, z - o[2]]
        if (f.tick === 60) v.ripple("stone", { point: [60 - o[0], -45 - o[2]], amplitude: 0.6, radius: 3 })
        if (f.tick === 100) v.configure("more", { dry: [{ center: at(6, 1, -20), size: [3, 4, 3] }] })
        const seen = [at(-33, 2, 2), at(-60, 3, 0), f.tick > 100 ? at(6, 0, -20) : at(4, 0, -20)].map(point => v.surface({ point }))
        return { state: { seen } }
    }
    return { step }"#;
    let cfg = parse_ocean_config(json!({
        "spectral": {"level": 0, "wind": [9, 3], "fetch": 80000, "seed": 7},
        "bodies": [
            {"id": "tarn", "kind": "lake", "center": [-34, 2], "radius": [6, 4], "height": 2,
                "waves": [{"amplitude": 0.1, "direction": [1, 0], "wavelength": 5, "speed": 1}]},
            {"id": "beck", "kind": "river", "points": [[-70, 4, 0], [-50, 3, 0]], "width": 5, "speed": 1.5},
            {"id": "spill", "kind": "waterfall", "edge": [[-49, -2], [-49, 2]], "top": 3, "bottom": 0.5, "speed": 4}
        ],
        "dry": [{"center": [4, 0, -20], "size": [2, 6, 2]}],
        "ripples": [{"tick": 130, "point": [70, 30], "amplitude": 0.4, "radius": 4}]
    }));
    let bed = Terrain { form: Landform::Flat, water: Water::Dry, elevation: -12.0, ..Default::default() };
    let mut proj = make_project_with(bed, Some(cfg), 0.0);
    let body = |mass: f32, half: [f32; 3], velocity: [f32; 3]| {
        json!({"kind": "dynamic", "mass": mass, "canSleep": false, "buoyancy": 0, "velocity": velocity, "shape": {"type": "box", "halfExtents": half}})
    };
    let more = [
        json!({"id": "packet", "name": "Packet", "components": {"Transform": {"translation": [0, -1, 0]},
            "Body": body(50000.0, [8.0, 3.0, 2.5], [5.0, 0.0, 0.0]), "PluginData": {"ocean.Hull": {}}}}),
        json!({"id": "crate", "name": "Crate", "components": {"Transform": {"translation": [15, -0.8, 14]},
            "Body": body(200.0, [0.6, 0.6, 0.6], [0.0; 3]),
            "PluginData": {"ocean.Piece": {"model": 1, "column": [0, 0, 0, 1.728], "halfExtents": [0.6, 0.6, 0.6]}}}}),
        json!({"id": "skerry", "name": "Skerry", "components": {"Transform": {"translation": [26, 0, 8]}, "PluginData": {"ocean.Rock": {"radius": 2, "top": 1.5}}}}),
    ];
    proj.scene.entities.extend(more.map(|e| serde_json::from_value(e).unwrap()));
    let mut registry = PluginRegistry::new();
    registry.register(OceanPlugin).unwrap();
    world::fixtures::streamed(proj, source, registry, 180, |run| {
        let state = run.plugin_state("ocean").unwrap().as_any().downcast_ref::<OceanState>().unwrap();
        let [dx, _, dz] = run.frame_shift();
        // The courier leaves the packet behind, whose wake then needs detailed water of its own.
        let own = state.shores.iter().flatten().any(|shore| shore.owner == "packet" && shore.weight == 1.0);
        assert!(if own { run.state.tick > 90 } else { run.state.tick < 160 }, "tick {}", run.state.tick);
        let [x, _, z] = state.hulls["packet"].diag.center;
        // Waves are interpolated between points 1.5 m apart, so they differ by a centimetre. Two
        // are in the surf beside the skerry, while the courier is near, and one is in the wake.
        let wake = [x - dx - 12.0, z - dz];
        let sea = [[60.0, -45.0], [70.0, 30.0], [130.5, -70.0], [-90.0, 50.0], [28.3, 7.2], [24.4, 9.4], wake].map(|[x, z]| {
            let at = vec3(x + dx, 0.0, z + dz);
            [at.x, state.sample(at, run.state.tick as f32 / 60.0).unwrap().height, at.z]
        });
        let mut places: Vec<_> = sea.into_iter().chain(state.rocks.values().map(|rock| rock.position)).collect();
        places.extend(state.hulls.values().map(|h| h.diag.center).chain(state.pieces.values().map(|p| p.diag.center)));
        places.extend(state.impulses.iter().map(|i| [i.point[0], 0.0, i.point[1]]));
        places
    });
    // Two steps up. A lake without a height of its own rests on the still water of the world.
    let cfg = parse_ocean_config(json!({"bodies": [{"id": "tarn", "kind": "lake", "center": [-34, 2], "radius": [6, 4]}]}));
    let proj = make_project_with(Terrain { form: Landform::Void, ..Default::default() }, Some(cfg.clone()), -1.5);
    let mut state = OceanState::from_project(&proj, cfg, 7, None).unwrap();
    for level in [-33.5, -65.5] {
        OceanPlugin.shift_frame(&mut state, [0.0, -32.0, 0.0]).unwrap();
        let bytes = state.snapshot();
        for state in [&state.clone(), &{ state.restore(&bytes).unwrap(); state.clone() }] {
            let lake = state.sample(vec3(-34.0, level, 2.0), 0.0).unwrap();
            assert_eq!((state.water_y, state.compiled_hydrology.level, lake.height), (level, level, level));
        }
    }
}

/// Hulls too far from the coast get detailed water of their own, the nearest ones first. The rest
/// leave no wake, and a hull near the coast changes nothing.
#[test]
fn far_hulls_get_detailed_water_of_their_own() {
    let play = |boats: &[(f32, f32)], ticks: u32| {
        let cfg = parse_ocean_config(json!({"spectral": {"level": 0, "wind": [6, 0], "fetch": 40000, "seed": 7}}));
        let bed = Terrain { form: Landform::Flat, water: Water::Dry, elevation: -30.0, ..Default::default() };
        let mut p = make_project_with(bed, Some(cfg), 0.0);
        for (i, &(x, speed)) in boats.iter().enumerate() {
            let e = json!({"id": format!("boat{i}"), "name": "Boat", "components": {"Transform": {"translation": [x, 30, 0]},
                "Body": {"kind": "dynamic", "mass": 50000, "canSleep": false, "buoyancy": 0, "velocity": [speed, 0, 0],
                    "shape": {"type": "box", "halfExtents": [8, 3, 2.5]}}, "PluginData": {"ocean.Hull": {"drag": [0, 1.1, 1.05]}}}});
            p.scene.entities.push(serde_json::from_value(e).unwrap());
        }
        p.scene.entities.append(&mut world::fixtures::example().scene.entities);
        p.game.play.get_or_insert_default();
        let code = world::cook_rules("return { step(f) { return { state: {} } } }").unwrap();
        let mut registry = PluginRegistry::new();
        registry.register(OceanPlugin).unwrap();
        let mut run = world::Run::new_with_plugins(&p, &code, 17, 0, std::sync::Arc::new(registry)).unwrap();
        for _ in 0..ticks {
            run.step().unwrap();
        }
        run.plugin_state("ocean").unwrap().as_any().downcast_ref::<OceanState>().unwrap().clone()
    };
    let owners = |s: &OceanState| s.shores.clone().map(|shore| shore.map(|shore| shore.owner));
    let wakes = |s: &OceanState| -> Vec<bool> {
        let of = |id: &String| s.trail.packets.iter().any(|p| p.impulse > 0.0 && p.owner == crate::trail::owner_key(id));
        s.hulls.keys().map(of).collect()
    };

    let near = play(&[(10.0, 5.0)], 60);
    assert_eq!((owners(&near), wakes(&near)), ([None, None, None], vec![true]));
    assert_eq!(near.sea_packet[7], [0.0; 4]);

    // One near, one that lies still, and four far ones of which the last is the farthest.
    let boats = [(10.0, 5.0), (150.0, 0.0), (-300.0, 5.0), (400.0, 5.0), (520.0, 5.0), (700.0, 5.0)];
    let far = play(&boats, 120);
    assert_eq!(owners(&far), [Some("boat2".into()), Some("boat3".into()), Some("boat4".into())]);
    assert_eq!(wakes(&far), [true, false, true, true, true, false]);
    for shore in far.shores.iter().flatten() {
        let [x, _, z] = far.hulls[&shore.owner].diag.center;
        assert!((x - shore.middle[0]).abs().max((z - shore.middle[1]).abs()) < 4.0, "{shore:?} at {x} {z}");
        assert_eq!(shore.weight, 1.0);
        assert_eq!(crate::shelf::share(&far.sea_packet, x, z), 1.0);
    }
    assert_eq!(crate::shelf::share(&far.sea_packet, 700.0, 0.0), 0.0);

    // A hull that comes to the coast gives its own back.
    let back = |ticks| play(&[(70.0, -12.0)], ticks).shores[0].clone().map(|shore| (shore.owner, shore.weight));
    assert_eq!(back(90), Some(("boat0".into(), 1.0)));
    let closing = back(240).expect("still closing");
    assert!(closing.0.is_empty() && closing.1 < 1.0 && closing.1 > 0.0, "{closing:?}");
    assert_eq!(back(480), None);
}

// ============================================================================
// 3. Authoring & Cooker Tests (feature = "author")
// ============================================================================

#[cfg(feature = "author")]
mod author_tests {
    use super::*;
    use crate::author::{
        apply_water_edit, cook_handle, cook_swell, document_digest, inspect_authored,
        normalize_document, patch_document, preset_document, register_ocean_commands,
        sample_authored,
    };
    use engine::plugin::{AuthorPlugin, CommandRegistry, SchemaRegistry};

    #[test]
    fn author_cooker_all_seven_methods_and_invariants() {
        // 1. describe
        let desc = cook_handle("describe", &json!({})).unwrap();
        assert_eq!(desc["id"], "ocean");
        let preset_names: Vec<_> = desc["presets"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        assert_eq!(preset_names.len(), 5);

        // 2. create all 5 stock presets
        for name in &preset_names {
            let r = cook_handle("create", &json!({"preset": name})).unwrap();
            assert_eq!(r["ok"], true);
            assert!(r["source"].is_object());
            assert!(r["plan"].is_object());
            assert!(r["documentSha256"].as_str().unwrap().len() == 64);
        }

        // 3. trim on passage floats near origin
        let trim = cook_handle("trim", &json!({"preset": "passage"})).unwrap();
        assert_eq!(trim["hulls"][0]["canFloat"], true);
        assert!(
            trim["hulls"][0]["originAboveWaterM"]
                .as_f64()
                .unwrap()
                .abs()
                < 0.01
        );

        // 4. spectrum & snapped swell bin
        assert_eq!(cook_swell(&json!([-1, 0, 2, 24]))["bin"], json!([-8, 0]));
        let spec = cook_handle(
            "spectrum",
            &json!({"preset": "passage", "weatherWind": 1.7, "volumeVelocity": [0.4, -0.2]}),
        )
        .unwrap();
        assert!(spec["spectrum"]["estimatedSignificantHeightM"].as_f64().unwrap() > 0.5);

        // 5. edit atomic RFC 6902 patch + SHA-256 expected check
        let created = cook_handle("create", &json!({"preset": "passage"})).unwrap();
        let sha = created["documentSha256"].as_str().unwrap().to_string();
        let edited = cook_handle(
            "edit",
            &json!({
                "source": created["source"],
                "expected": sha,
                "ops": [{"op": "replace", "path": "/sea/wind", "value": [-11, 3]}]
            }),
        )
        .unwrap();
        assert_eq!(edited["source"]["sea"]["wind"], json!([-11, 3]));
        // Wrong expected fingerprint fails atomically
        assert!(cook_handle(
            "edit",
            &json!({
                "source": edited["source"],
                "expected": sha,
                "ops": [{"op": "replace", "path": "/sea/wind", "value": [-5, 0]}]
            }),
        )
        .is_err());

        // Numeric token normalization & RFC 6902 leading-zero rejection
        let mut num = json!({"x": [0.0, -0.0, 1.0, 2.5, [-3.0]]});
        normalize_document(&mut num);
        assert_eq!(num, json!({"x": [0, 0, 1, 2.5, [-3]]}));
        assert!(patch_document(
            num,
            &json!({"ops": [{"op": "test", "path": "/x/00", "value": 0}]})
        )
        .is_err());

        let v = json!({"a": [2], "b/c": "ok"});
        let p = patch_document(
            v.clone(),
            &json!({
                "expected": document_digest(&v),
                "ops": [
                    {"op": "test", "path": "/b~1c", "value": "ok"},
                    {"op": "replace", "path": "/a/0", "value": 4},
                    {"op": "add", "path": "/a/-", "value": 5},
                    {"op": "remove", "path": "/a/0"}
                ]
            }),
        )
        .unwrap();
        assert_eq!(p["a"], json!([5]));

        // 6. validate accepts > 8 simultaneous ripples and still rejects unsorted ticks
        let mut shore = preset_document("shore").unwrap();
        shore["ripples"] = json!(vec![shore["ripples"][0].clone(); 12]);
        let many = cook_handle("validate", &json!({"source": shore})).unwrap();
        assert_eq!(many["ok"], true);

        shore["ripples"][11]["tick"] = json!(1);
        let unsorted = cook_handle("validate", &json!({"source": shore})).unwrap();
        assert_eq!(unsorted["ok"], false);
        assert!(!unsorted["issues"].as_array().unwrap().is_empty());

        // 7. compile emits valid OceanConfig pluginConfig + patchOps + native pluginData
        let compiled = cook_handle("compile", &json!({"preset": "passage"})).unwrap();
        let cfg: OceanConfig = serde_json::from_value(compiled["pluginConfig"].clone()).unwrap();
        cfg.validate().unwrap();
        assert!(cfg.spectral.is_some());
        assert_eq!(compiled["plan"]["actors"][0]["PluginData"]["ocean.Hull"], json!({}));
        // scene.patch takes the ID, the place and the components side by side.
        let hull = &compiled["plan"]["patchOps"][1];
        assert_eq!(hull["op"], "create");
        assert_eq!(hull["id"], compiled["plan"]["actors"][0]["id"]);
        assert_eq!(hull["at"], compiled["plan"]["actors"][0]["center"]);

        // 8. >512 KiB ocean source & compiled plan accepted under 64 MiB COOK_LIMIT,
        //    plus coordinates beyond ±10_000 m and lifted buoyancy hull caps.
        let mut big = preset_document("shore").unwrap();
        let ripples: Vec<Value> = (0..10_000u32)
            .map(|i| {
                json!({
                    "tick": i + 1,
                    "point": [(i % 200) as f64 * 100.0 - 50_000.0, 25_000.0],
                    "amplitude": 0.2,
                    "radius": 1.0
                })
            })
            .collect();
        big["ripples"] = json!(ripples);
        assert!(serde_json::to_vec(&big).unwrap().len() > 512 * 1024);
        let big_compiled = cook_handle("compile", &json!({"source": big})).unwrap();
        assert_eq!(big_compiled["ok"], true);
        assert!(serde_json::to_vec(&big_compiled["plan"]).unwrap().len() > 512 * 1024);
        assert!(validate_point([50_000.0, 12_000.0, -75_000.0]).is_ok());
        assert_eq!(crate::geometry::VERTICES, 256);
        assert_eq!(crate::geometry::TRIANGLES, 508);
        assert_eq!(hull["components"]["PluginData"]["ocean.Hull"], json!({}));
    }

    #[test]
    fn author_water_commands_patch_op_and_schemas() {
        // Register all 4 PluginComponent schemas
        let mut schemas = SchemaRegistry::new();
        OceanPlugin.register_schemas(&mut schemas).unwrap();
        assert_eq!(schemas.len(), 4);
        for name in ["ocean.Hull", "ocean.Piece", "ocean.PieceParts", "ocean.Rock"] {
            assert!(schemas.get(name).is_some(), "missing schema {name}");
        }

        // Register all 7 ocean.* commands (no collision with built-in commands)
        let mut cmds = CommandRegistry::new();
        register_ocean_commands(&mut cmds).unwrap();
        assert_eq!(cmds.len(), 7);
        for name in [
            "ocean.describe",
            "ocean.create",
            "ocean.edit",
            "ocean.validate",
            "ocean.spectrum",
            "ocean.trim",
            "ocean.compile",
        ] {
            assert!(cmds.get(name).is_some(), "missing command {name}");
        }

        // Test water.configure / inspect / sample / patch_op / clear
        let mut proj = make_project_with(void_terrain(), None, 0.0);
        let cfg_args = json!({
            "value": {
                "spectral": {"level": 0.25, "wind": [-8, 0], "fetch": 80000},
                "bodies": [{
                    "id": "bay",
                    "kind": "lake",
                    "center": [0, 0],
                    "radius": [8, 6],
                    "height": 1.0,
                    "flow": [0.7, 0.0]
                }]
            }
        });
        OceanPlugin
            .patch_op("water.configure", &cfg_args, &mut proj)
            .unwrap()
            .unwrap();
        assert!(proj.game.plugin_configs.contains_key("ocean"));

        let insp = inspect_authored(&proj, "rev1", &json!({})).unwrap();
        assert_eq!(insp["configured"], true);
        assert_eq!(insp["spectral"], true);
        assert_eq!(insp["limits"]["storageBytes"], HYDRO_GPU_BYTES);

        let samp = sample_authored(
            &proj,
            "rev1",
            &json!({"tick": 0, "points": [[0.0, 0.5, 0.0], [20.0, -1.0, 0.0]]}),
        )
        .unwrap();
        let rows = samp["samples"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["id"], "bay");
        assert_eq!(rows[0]["submerged"], true);
        assert_eq!(rows[1]["id"], "ocean");
        assert_eq!(rows[1]["submerged"], true);

        // Clear only bounded bodies while keeping spectral
        let keep = apply_water_edit(&mut proj, "water.clear", &json!({"keepSpectral": true})).unwrap();
        assert_eq!(keep["spectral"], true);
        assert_eq!(keep["bodies"], 0);

        // Full clear via patch_op
        OceanPlugin
            .patch_op("water.clear", &json!({}), &mut proj)
            .unwrap()
            .unwrap();
        assert!(!proj.game.plugin_configs.contains_key("ocean"));
        // Clearing again fails
        assert!(OceanPlugin
            .patch_op("water.clear", &json!({}), &mut proj)
            .unwrap()
            .is_err());
    }
}

// ============================================================================
// 4. Naga WGSL Parse & Validation of ALL 14 Native Shaders
// ============================================================================

fn validate_wgsl(name: &str, src: &str) {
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
fn all_compute_and_common_wgsl_shaders_validate_with_naga() {
    let common = include_str!("../shaders/common.wgsl");
    let with_common = |src: &str| format!("{common}\n{src}");
    let grids = include_str!("../shaders/coast_grids.wgsl");
    let with_coast = |src: &str| format!("{common}\n{grids}\n{src}");

    let shaders: [(&str, String); 10] = [
        ("common.wgsl", common.to_string()),
        ("fft_rows.wgsl", include_str!("../shaders/fft_rows.wgsl").to_string()),
        ("fft_columns.wgsl", include_str!("../shaders/fft_columns.wgsl").to_string()),
        ("froth.wgsl", include_str!("../shaders/froth.wgsl").to_string()),
        ("coast_floor.wgsl", with_coast(include_str!("../shaders/coast_floor.wgsl"))),
        ("coast_force.wgsl", with_coast(include_str!("../shaders/coast_force.wgsl"))),
        ("coast_step.wgsl", with_coast(include_str!("../shaders/coast_step.wgsl"))),
        ("coast_finish.wgsl", with_common(include_str!("../shaders/coast_finish.wgsl"))),
        ("spray_clear.wgsl", include_str!("../shaders/spray_clear.wgsl").to_string()),
        ("spray_flight.wgsl", with_coast(include_str!("../shaders/spray_flight.wgsl"))),
    ];

    for (name, src) in &shaders {
        validate_wgsl(name, src);
    }
}

#[cfg(feature = "render")]
#[test]
fn all_14_linked_wgsl_shaders_validate_with_naga_and_render_plugin_dormancy() {
    use render::plugin::RenderPlugin;

    let all = crate::render::shaders::all_linked_shaders();
    assert_eq!(all.len(), 14);
    for (name, src) in &all {
        validate_wgsl(name, src);
    }

    // Verify RenderPlugin dormancy contract matches SimPlugin
    let dry = make_project_with(void_terrain(), None, 0.0);
    assert!(!RenderPlugin::is_active(&OceanPlugin, &dry));
    let mut sea_terrain = void_terrain();
    sea_terrain.water = Water::Sea;
    let legacy = make_project_with(sea_terrain, None, 0.0);
    assert!(RenderPlugin::is_active(&OceanPlugin, &legacy));
}

#[cfg(all(feature = "render", not(target_arch = "wasm32")))]
#[test]
fn wgpu_all_pipelines_and_bind_groups_validate_and_lazy_spectral_allocation_works() {
    use render::plugin::{GpuCtx, RenderPlugin, create_plugin_frame_bind_group_layout};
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
        extent: [64, 64],
        frame_bind_group_layout: &group0_layout,
    };

    // 1. Bounded-only scene must NOT allocate spectral resources (~7.76 MiB deferred!).
    let bounded_proj = make_project_with(void_terrain(), Some(sea_config()), 0.0);
    let bounded_inst = OceanPlugin.create(&gpu, &bounded_proj).unwrap();
    assert_eq!(bounded_inst.water_records_buffer().unwrap().size(), HYDRO_GPU_BYTES);
    assert_eq!(bounded_inst.report()["spectralAllocated"], false);
    assert_eq!(bounded_inst.report()["boundedActive"], true);

    // 2. Spectral scene allocates and validates all 9 compute + 4 render pipelines & bind groups!
    let spectral_proj = make_project_with(
        void_terrain(),
        Some(OceanConfig {
            spectral: Some(SpectralConfig::default()),
            ..Default::default()
        }),
        0.0,
    );
    let mut spectral_inst = OceanPlugin.create(&gpu, &spectral_proj).unwrap();
    assert_eq!(spectral_inst.report()["spectralAllocated"], true);
    assert_eq!(spectral_inst.report()["spectralActive"], true);

    // Verify resize rebuilds scene_copy & dependent bind groups without validation errors.
    spectral_inst.resize(&gpu, [128, 96]);
    assert_eq!(spectral_inst.report()["extent"], json!([128, 96]));

    let err = wait(scope.pop());
    assert!(
        err.is_none(),
        "pe-ocean wgpu pipeline/bind-group validation failed: {err:?}"
    );

    // 3. A film can put foam, swash and spray back to where they were, or start them again.
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let cfg = OceanConfig {
        spectral: Some(SpectralConfig { wind: [-22.0, 4.0], ..Default::default() }),
        ..Default::default()
    };
    let shallows = Terrain { form: Landform::Flat, elevation: -1.2, ..void_terrain() };
    let proj = make_project_with(shallows, Some(cfg.clone()), 0.0);
    let mut state = OceanState::from_project(&proj, cfg, 7, None).unwrap();
    let states: Vec<Box<dyn PluginState>> = (30..90)
        .map(|tick| {
            state.tick = tick;
            state.rebuild_derived(None);
            Box::new(state.clone()) as _
        })
        .collect();
    let mut sea = OceanPlugin.create(&gpu, &proj).unwrap();
    render::plugin::check_history(sea.as_mut(), &gpu, &proj, 30, &states);
    // The moment may be from a time with fewer drops.
    let few = render::plugin::Kept { tick: 29, origin: glam::Vec3::ZERO, size: [4_096, 0, 0] };
    sea.resume(&gpu, Some(few));
    assert_eq!(sea.history_size(), few.size);
    render::plugin::check_history(sea.as_mut(), &gpu, &proj, 30, &states);
    let err = wait(scope.pop());
    assert!(err.is_none(), "history validation error: {err:?}");
}

/// Leaves a test out for want of a graphics card. The test runner hides what a passing test prints, so
/// this writes past it. `PSYCHOENGINE_TESTS_NEED_GPU=1` makes the missing card a failure.
#[cfg(all(feature = "render", not(target_arch = "wasm32")))]
fn without_gpu(why: impl std::fmt::Display) {
    let need = std::env::var("PSYCHOENGINE_TESTS_NEED_GPU").is_ok_and(|v| v == "1");
    assert!(!need, "no graphics card for this test, and PSYCHOENGINE_TESTS_NEED_GPU=1 asks for one: {why}");
    let thread = std::thread::current();
    let test = thread.name().unwrap_or("test");
    let _ = std::io::Write::write_all(&mut std::io::stderr(), format!("{test}: skipped without a graphics card: {why}\n").as_bytes());
}

#[test]
fn lifted_caps_many_hulls_rocks_pieces_compound_and_ripples() {
    let cfg = OceanConfig {
        spectral: Some(SpectralConfig {
            level: 0.0,
            wind: [-8.0, 1.0],
            fetch: 90_000.0,
            sources: source_bits::ALL,
            spray_capacity: 24_576,
            ..Default::default()
        }),
        ripples: (0..16u32)
            .map(|i| crate::schema::ScheduledRipple {
                tick: 1,
                point: [i as f32 * 2.0 - 16.0, 3.0],
                amplitude: 0.25,
                radius: 0.8,
            })
            .collect(),
        ..Default::default()
    };
    cfg.validate().unwrap();
    let mut proj = make_project_with(void_terrain(), Some(cfg.clone()), 0.0);

    // 6 Hull entities (> old cap of 4)
    for i in 0..6usize {
        proj.scene.entities.push(
            serde_json::from_value(json!({
                "id": format!("hull_{i}"),
                "name": format!("Hull {i}"),
                "components": {
                    "Transform": {"translation": [-20.0 + i as f32 * 8.0, -1.0, -10.0]},
                    "Body": {
                        "kind": "dynamic",
                        "mass": 50000.0,
                        "canSleep": false,
                        "buoyancy": 0.0,
                        "velocity": [4.0, 0.0, 0.0],
                        "shape": {"type": "box", "halfExtents": [4.0, 2.0, 1.8]}
                    },
                    "PluginData": {"ocean.Hull": {}}
                }
            }))
            .unwrap(),
        );
    }

    // 12 Rock entities (> old cap of 8)
    for i in 0..12usize {
        proj.scene.entities.push(
            serde_json::from_value(json!({
                "id": format!("rock_{i}"),
                "name": format!("Rock {i}"),
                "components": {
                    "Transform": {"translation": [-30.0 + i as f32 * 5.0, 0.0, 20.0]},
                    "PluginData": {"ocean.Rock": {"radius": 1.5, "top": 1.2}}
                }
            }))
            .unwrap(),
        );
    }

    // 48 buoyant Piece entities (> old cap of 40)
    for i in 0..48usize {
        let x = -24.0 + (i % 12) as f32 * 4.0;
        let z = 4.0 + (i / 12) as f32 * 3.0;
        proj.scene.entities.push(
            serde_json::from_value(json!({
                "id": format!("piece_{i}"),
                "name": format!("Piece {i}"),
                "components": {
                    "Transform": {"translation": [x, -0.6, z]},
                    "Body": {
                        "kind": "dynamic",
                        "mass": 150.0,
                        "canSleep": false,
                        "buoyancy": 0.0,
                        "shape": {"type": "box", "halfExtents": [0.5, 0.5, 0.5]}
                    },
                    "PluginData": {
                        "ocean.Piece": {
                            "model": 1,
                            "column": [0.0, 0.0, 0.0, 1.0],
                            "halfExtents": [0.5, 0.5, 0.5]
                        }
                    }
                }
            }))
            .unwrap(),
        );
    }

    // Compound Piece with 20 parts (> old cap of 16)
    let cube_verts: Vec<[f32; 3]> = vec![
        [-0.25, -0.25, -0.25],
        [0.25, -0.25, -0.25],
        [0.25, 0.25, -0.25],
        [-0.25, 0.25, -0.25],
        [-0.25, -0.25, 0.25],
        [0.25, -0.25, 0.25],
        [0.25, 0.25, 0.25],
        [-0.25, 0.25, 0.25],
    ];
    let cube_tris: Vec<[u32; 3]> = vec![
        [0, 2, 1],
        [0, 3, 2],
        [4, 5, 6],
        [4, 6, 7],
        [0, 1, 5],
        [0, 5, 4],
        [2, 3, 7],
        [2, 7, 6],
        [1, 2, 6],
        [1, 6, 5],
        [3, 0, 4],
        [3, 4, 7],
    ];
    let compound_parts: Vec<Value> = (0..20usize)
        .map(|k| {
            let offset = (k as f32 - 9.5) * 0.6;
            let shifted: Vec<[f32; 3]> = cube_verts
                .iter()
                .map(|&[x, y, z]| [x + offset, y, z])
                .collect();
            json!({"type": "convex", "vertices": shifted, "triangles": cube_tris})
        })
        .collect();
    proj.scene.entities.push(
        serde_json::from_value(json!({
            "id": "pontoon_20",
            "name": "Pontoon 20",
            "components": {
                "Transform": {"translation": [0.0, -0.3, -24.0]},
                "Body": {
                    "kind": "dynamic",
                    "mass": 600.0,
                    "canSleep": false,
                    "buoyancy": 0.0,
                    "shape": {"type": "compound", "parts": compound_parts}
                },
                "PluginData": {
                    "ocean.Piece": {"model": 0},
                    "ocean.PieceParts": {"count": 20}
                }
            }
        }))
        .unwrap(),
    );

    // Project validation must report zero issues.
    let issues = OceanPlugin.validate_project(&proj);
    assert!(issues.is_empty(), "unexpected validation issues: {issues:?}");

    let reg = PluginRegistry::new();
    let cfg_val = proj.game.plugin_configs["ocean"].clone();
    let init_ctx = InitCtx {
        project: &proj,
        config: &cfg_val,
        seed: 13,
    };
    let mut boxed = OceanPlugin.init(&init_ctx).unwrap();

    let mut physics = Physics::new(Default::default()).unwrap();
    for e in &proj.scene.entities {
        if let Some(body) = e.components.body.as_ref() {
            let pos = proj.position(e);
            physics
                .insert(&e.id, body, pos, Quat::IDENTITY.to_array())
                .unwrap();
        }
    }
    let stage = world::Stage::from_project(&proj);
    let other_states: BTreeMap<&'static str, Box<dyn PluginState>> = BTreeMap::new();
    let mut poses: BTreeMap<String, world::arcade::Presentation> = BTreeMap::new();

    for tick in 1..=3u32 {
        {
            let mut tctx = TickCtx {
                tick,
                dt: 1.0 / 60.0,
                seed: 13,
                stage: &stage,
                physics: &mut physics,
                poses: &mut poses,
                other_states: &other_states,
                registry: &reg,
            };
            OceanPlugin.pre_physics(boxed.as_mut(), &mut tctx).unwrap();
        }
        physics.step_at(&stage.terrain, 0.0, tick).unwrap();
        {
            let mut tctx = TickCtx {
                tick,
                dt: 1.0 / 60.0,
                seed: 13,
                stage: &stage,
                physics: &mut physics,
                poses: &mut poses,
                other_states: &other_states,
                registry: &reg,
            };
            OceanPlugin.post_physics(boxed.as_mut(), &mut tctx).unwrap();
        }
    }

    let state = boxed.as_any().downcast_ref::<OceanState>().unwrap();
    assert_eq!(state.hulls.len(), 6);
    assert_eq!(state.rocks.len(), 12);
    assert_eq!(state.pieces.len(), 49);
    assert_eq!(state.impulses.len(), 16);
    assert_eq!(state.sea_packet[5][0] as usize, 6);
    assert_eq!(state.sea_packet[5][1] as usize, 16);
    assert_eq!(state.sea_packet[5][2] as usize, 12);
    assert!(
        state.sea_packet.len() > 48,
        "sea_packet must grow past 48 words for 6 hulls + 16 impulses + 12 rocks, got {}",
        state.sea_packet.len()
    );
    for i in 0..6 {
        assert!(
            state.hulls[&format!("hull_{i}")].diag.buoyancy[1] > 0.0,
            "hull_{i} should experience buoyancy"
        );
    }
    assert!(state.pieces["pontoon_20"].diag.buoyancy[1] > 0.0);
    assert_eq!(state.trail.active_count, 6);

    // Deterministic snapshot / restore round-trip with dynamic trail & piece_parts.
    let snap = state.snapshot();
    let mut restored = OceanState::from_project(&proj, cfg, 13, None).unwrap();
    restored.restore(&snap).unwrap();
    assert_eq!(restored.snapshot(), snap);
    assert_eq!(restored.digest(), state.digest());
}

#[test]
fn lifted_caps_bounded_hydrology_many_bodies_waves_dry_and_wakes() {
    let t = void_terrain();
    let mut bodies = Vec::new();
    // 36 lakes (> old cap of 24 and > 31 to verify extended 14-bit body tag)
    for i in 0..36usize {
        let waves: Vec<Value> = if i == 0 {
            // 6 waves on a single body (> old per-body cap of 4)
            (0..6usize)
                .map(|w| {
                    json!({
                        "amplitude": 0.05,
                        "direction": [1.0, (w as f32) * 0.2],
                        "wavelength": 6.0 + w as f32 * 2.0,
                        "speed": 1.5
                    })
                })
                .collect()
        } else {
            vec![json!({
                "amplitude": 0.04,
                "direction": [1.0, 0.0],
                "wavelength": 8.0,
                "speed": 1.0
            })]
        };
        bodies.push(json!({
            "id": format!("lake_{i}"),
            "kind": "lake",
            "center": [(i % 6) as f32 * 20.0, (i / 6) as f32 * 20.0],
            "radius": [6.0, 6.0],
            "height": 1.0,
            "shoreFoam": if i == 35 { 0.5 } else { 1.0 },
            "waves": waves
        }));
    }
    // 16 dry decks (> old cap of 12)
    let dry: Vec<Value> = (0..16usize)
        .map(|i| {
            json!({
                "center": [200.0 + i as f32 * 5.0, 1.0, 0.0],
                "size": [2.0, 2.0, 2.0]
            })
        })
        .collect();

    let cfg = parse_ocean_config(json!({"bodies": bodies, "dry": dry}));
    let mut physics = Physics::new(Default::default()).unwrap();
    // 20 wake-emitting bodies (> old cap of 16)
    for i in 0..20usize {
        let ship = Rigid {
            kind: BodyKind::Kinematic,
            velocity: [5.0, 0.0, 0.0],
            ..vessel(Collider::Box {
                half_extents: [1.0, 0.5, 0.6],
            })
        };
        let cx = (i % 6) as f32 * 20.0;
        let cz = (i / 6) as f32 * 20.0;
        physics
            .insert(&format!("wake_boat_{i}"), &ship, [cx, 1.0, cz], Quat::IDENTITY.to_array())
            .unwrap();
    }

    let mut hydro = CompiledHydrology::from_physics(&cfg.bodies, &cfg.dry, 0.0, Some(&physics));
    hydro.update_wakes(&t, Some(&physics), 0.0);
    assert_eq!(hydro.patches.len(), 36);
    assert_eq!(hydro.waves.len(), 41);
    assert_eq!(hydro.dry.len(), 16);
    assert_eq!(hydro.wakes.len(), 20);

    let packed = hydro.pack_gpu(&t, 0.0, [0.0, 0.5, 0.0]);
    assert!(packed.len() > 256, "expected dynamic GPU buffer > 256 words, got {}", packed.len());
    assert_eq!(packed[0], [36.0, 41.0, 16.0, 20.0]);
    let patch_off = packed[2][0] as usize;
    let wave_off = packed[2][1] as usize;
    let dry_off = packed[2][2] as usize;
    let wake_off = packed[2][3] as usize;
    assert_eq!(patch_off, 4);
    assert_eq!(wave_off, 4 + 36 * 5);
    assert_eq!(dry_off, wave_off + 41 * 2);
    assert_eq!(wake_off, dry_off + 16 * 3);
    assert_eq!(packed.len(), wake_off + 20 * 2);

    // Verify extended body index (>= 32) and shore_foam round-trip in Patch::tag()!
    let tag35 = packed[patch_off + 35 * 5][3] as u32;
    let decoded_body = (tag35 & 31) | ((tag35 >> 15) << 5);
    let decoded_lacking = (tag35 >> 7) & 255;
    assert_eq!(decoded_body, 35);
    assert_eq!(decoded_lacking, 128);
}
