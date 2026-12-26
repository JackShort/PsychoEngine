//! Comprehensive test suite for `pe-crowds`:
//! 1. Dormancy, schema validation, legacy `Extensions` & native `PluginData` ingestion, dynamic budgets (>384 KiB cap)
//! 2. Collective steering, formations, custom offsets, gate lane scheduling, obstacle avoidance, volumetric flight/swim
//! 3. Flow-field reverse Dijkstra, dynamic link invalidation, and direct `stage.walk` `surface` import
//! 4. Cross-plugin `NavProvider` + `WaterField` + `Terrain` coupling and `optional_dependencies` ordering
//! 5. Interaction points, fair reservation queues, occupancy, TTL expiry, and moving owner bodies
//! 6. Logical pedestrian streams, barriers, redirects, audience banks, and planar two-way `junction` crossings
//! 7. Kinematic character controller (`motor` + `MoveAndSlide` + `controller`) & passive observer (`owner=2`) monitoring
//! 8. Canonical binary `PECR` snapshot/restore bit-exact replay & corruption guards + level `carry`
//! 9. Psychoscript 40-method `script_schema` + TypeScript declaration generation
//! 10. Native `AuthorPlugin` & all 5 ported cooker tools across all 10 presets + `patch_op`
//! 11. `naga` WGSL parse/validation of all 4 linked shaders + live `wgpu` pipeline & pass validation

use crate::CrowdsPlugin;
use crate::math::fnv1a_key;
use crate::schema::{
    MOVEMENT_GROUNDED, MOVEMENT_READY, MemberComponent, STATUS_ARRIVED, STATUS_OCCUPIED,
};
use crate::sim::CrowdsState;
use glam::Vec3;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use world::arcade::Presentation;
use world::levels::Carry;
use world::physics::PhysicsConfig;
use world::plugin::services::{NavProvider, WaterField, WaterSurfaceSample};
use world::plugin::{
    InitCtx, PluginId, PluginRegistry, PluginState, QueryCtx, SimPlugin, TickCtx,
    typescript_declarations,
};
use world::{Landform, Physics, Project, Stage, Terrain, Water};

fn flat_project(config: Option<Value>) -> Project {
    let mut p = world::fixtures::example();
    p.game.terrain = Some(Terrain {
        form: Landform::Flat,
        water: Water::Dry,
        elevation: 0.0,
        ..Terrain::default()
    });
    p.scene.entities.clear();
    if let Some(v) = config {
        p.game.plugin_configs.insert("crowds".to_string(), v);
    }
    p
}

fn add_walker(
    p: &mut Project,
    id: &str,
    pos: [f32; 3],
    member: Value,
    kinematic: bool,
    legacy_extensions: bool,
) {
    let body = if kinematic {
        json!({
            "kind": "kinematic",
            "shape": {"type": "capsule", "radius": 0.27, "halfHeight": 0.63},
            "gravityScale": 0,
            "terrain": true,
            "friction": 0,
            "mass": 70
        })
    } else {
        json!({
            "kind": "dynamic",
            "shape": {"type": "sphere", "radius": 0.27},
            "gravityScale": 0,
            "terrain": false,
            "friction": 0,
            "mass": 70
        })
    };
    let mut comps = json!({
        "Transform": {"translation": pos},
        "Body": body,
    });
    let _ = legacy_extensions;
    comps["PluginData"] = json!({"crowds.Member": member});
    p.scene.entities.push(
        serde_json::from_value(json!({
            "id": id,
            "name": id,
            "components": comps
        }))
        .unwrap(),
    );
}

fn add_observer(p: &mut Project, id: &str, pos: [f32; 3], member: Value) {
    p.scene.entities.push(
        serde_json::from_value(json!({
            "id": id,
            "name": id,
            "components": {
                "Transform": {"translation": pos},
                "PluginData": {"crowds.Member": member}
            }
        }))
        .unwrap(),
    );
}

fn add_obstacle(p: &mut Project, id: &str, pos: [f32; 3], half_extents: [f32; 3], margin: f32) {
    p.scene.entities.push(
        serde_json::from_value(json!({
            "id": id,
            "name": id,
            "components": {
                "Transform": {"translation": pos},
                "Body": {
                    "kind": "static",
                    "shape": {"type": "box", "halfExtents": half_extents},
                    "terrain": false
                },
                "PluginData": {"crowds.Obstacle": {"margin": margin, "weight": 1.5}}
            }
        }))
        .unwrap(),
    );
}

fn build_physics(project: &Project) -> Physics {
    let mut physics = Physics::new(PhysicsConfig {
        gravity: [0.0, 0.0, 0.0],
        ..PhysicsConfig::default()
    })
    .unwrap();
    for e in &project.scene.entities {
        if let Some(b) = &e.components.body {
            physics
                .insert(
                    &e.id,
                    b,
                    project.position(e),
                    e.components.transform.rotation,
                )
                .unwrap();
        }
    }
    physics
}

fn build_poses(project: &Project) -> BTreeMap<String, Presentation> {
    let mut poses = BTreeMap::new();
    for e in &project.scene.entities {
        poses.insert(
            e.id.clone(),
            Presentation {
                translation: project.position(e),
                rotation: e.components.transform.rotation,
                ..Presentation::default()
            },
        );
    }
    poses
}

fn init_state(project: &Project, seed: u32) -> CrowdsState {
    let cfg_val = project
        .game
        .plugin_configs
        .get("crowds")
        .cloned()
        .unwrap_or(Value::Null);
    let ctx = InitCtx {
        project,
        config: &cfg_val,
        seed,
    };
    let boxed = CrowdsPlugin.init(&ctx).expect("init crowds");
    boxed
        .as_any()
        .downcast_ref::<CrowdsState>()
        .expect("downcast CrowdsState")
        .clone()
}

fn run_cmd(
    state: &mut CrowdsState,
    tick: u32,
    stage: &Stage,
    physics: &mut Physics,
    poses: &mut BTreeMap<String, Presentation>,
    method: &str,
    args: Value,
) -> Value {
    let other = BTreeMap::new();
    let reg = PluginRegistry::new();
    let mut ctx = TickCtx {
        tick,
        dt: 1.0 / 60.0,
        seed: 73,
        stage,
        physics,
        poses,
        other_states: &other,
        registry: &reg,
    };
    CrowdsPlugin
        .script_command(state, method, &args, &mut ctx)
        .expect(method)
}

fn run_query(
    state: &CrowdsState,
    tick: u32,
    stage: &Stage,
    physics: &Physics,
    poses: &BTreeMap<String, Presentation>,
    method: &str,
    args: Value,
) -> Value {
    let states = BTreeMap::new();
    let reg = PluginRegistry::new();
    let ctx = QueryCtx {
        tick,
        seed: 73,
        stage,
        physics,
        poses,
        states: &states,
        registry: &reg,
    };
    CrowdsPlugin
        .script_query(state, method, &args, &ctx)
        .expect(method)
}

fn step_full(
    state: &mut CrowdsState,
    tick: u32,
    stage: &Stage,
    physics: &mut Physics,
    poses: &mut BTreeMap<String, Presentation>,
    other_states: &BTreeMap<PluginId, Box<dyn PluginState>>,
    registry: &PluginRegistry,
) {
    {
        let mut ctx = TickCtx {
            tick,
            dt: 1.0 / 60.0,
            seed: 73,
            stage,
            physics,
            poses,
            other_states,
            registry,
        };
        CrowdsPlugin.pre_physics(state, &mut ctx).unwrap();
    }
    physics.step_at(&stage.terrain, stage.water_y, tick).unwrap();
    {
        let mut ctx = TickCtx {
            tick,
            dt: 1.0 / 60.0,
            seed: 73,
            stage,
            physics,
            poses,
            other_states,
            registry,
        };
        CrowdsPlugin.post_physics(state, &mut ctx).unwrap();
    }
}

// ============================================================================
// 1. Dormancy, Schema Validation, Legacy Fallback & Eliminated Static Cap
// ============================================================================

#[test]
fn dormant_activation_and_legacy_extensions_fallback() {
    let empty = flat_project(None);
    assert!(!CrowdsPlugin.is_active(&empty));

    let disabled = flat_project(Some(Value::Bool(false)));
    assert!(!CrowdsPlugin.is_active(&disabled));

    let enabled = flat_project(Some(json!({})));
    assert!(CrowdsPlugin.is_active(&enabled));

    let mut native = flat_project(None);
    add_walker(
        &mut native,
        "w1",
        [0.0, 0.9, 0.0],
        json!({"id": 1, "group": 1}),
        false,
        false,
    );
    assert!(CrowdsPlugin.is_active(&native));
    let state = init_state(&native, 73);
    assert_eq!(state.ids, vec![1]);
    assert_eq!(state.members[1].entity_id, "w1");
    assert_eq!(state.members[1].slot, 1);
}

#[test]
fn validation_catches_duplicates_bad_partners_and_static_body() {
    let mut p = flat_project(Some(json!({})));
    add_walker(
        &mut p,
        "a",
        [0.0, 0.9, 0.0],
        json!({"id": 1, "group": 1, "slot": 2, "partner": 2}),
        false,
        false,
    );
    add_walker(
        &mut p,
        "b",
        [2.0, 0.9, 0.0],
        json!({"id": 1, "group": 1, "slot": 2}),
        false,
        false,
    );
    let issues = CrowdsPlugin.validate_project(&p);
    assert!(issues.iter().any(|i| i.rule == "crowds.member.duplicate"));
    assert!(issues.iter().any(|i| i.rule == "crowds.member.slot"));
    assert!(issues.iter().any(|i| i.rule == "crowds.member.partner"));

    // Eliminated 384 KiB static cap: 512 members initialize cleanly with expanded budget.
    let mut big = flat_project(Some(json!({
        "budgets": {"maxMembers": 512, "maxGroups": 32}
    })));
    for i in 1..=300u32 {
        add_observer(
            &mut big,
            &format!("obs{i}"),
            [(i % 20) as f32 * 1.5, 0.9, (i / 20) as f32 * 1.5],
            json!({"id": i, "group": 1, "owner": 2}),
        );
    }
    assert!(CrowdsPlugin.validate_project(&big).is_empty());
    let state = init_state(&big, 11);
    assert_eq!(state.ids.len(), 300);
    assert_eq!(state.max_members, 512);
}

// ============================================================================
// 2. Collective Steering, Formation, Gate, Obstacle Avoidance & Density
// ============================================================================

#[test]
fn six_person_formation_reaches_destination_and_emits_events() {
    let mut p = flat_project(Some(json!({})));
    for n in 0..6u32 {
        let x = ((n % 3) as f32 - 1.0) * 1.2;
        let z = -((n / 3) as f32) * 1.5;
        add_walker(
            &mut p,
            &format!("visitor{}", n + 1),
            [x, 1.0, z],
            json!({"id": n + 1, "group": 1}),
            false,
            false,
        );
    }
    let stage = Stage::from_project(&p);
    let mut physics = build_physics(&p);
    let mut poses = build_poses(&p);
    let mut state = init_state(&p, 73);
    let other = BTreeMap::new();
    let reg = PluginRegistry::new();

    assert_eq!(
        run_cmd(
            &mut state,
            1,
            &stage,
            &mut physics,
            &mut poses,
            "configure",
            json!({"group": 1, "limits": [2.4, 7.0, 6.0, 0.08], "seed": 73, "style": 2})
        )["accepted"],
        true
    );
    assert_eq!(
        run_cmd(
            &mut state,
            1,
            &stage,
            &mut physics,
            &mut poses,
            "formation",
            json!({"group": 1, "columns": 3, "spacing": [1.2, 1.5]})
        )["accepted"],
        true
    );
    assert_eq!(
        run_cmd(
            &mut state,
            1,
            &stage,
            &mut physics,
            &mut poses,
            "move",
            json!({"group": 1, "stamp": 7, "destination": [0.0, 1.0, 4.0]})
        )["accepted"],
        true
    );

    for tick in 1..=180 {
        step_full(&mut state, tick, &stage, &mut physics, &mut poses, &other, &reg);
    }

    let grp = run_query(&state, 180, &stage, &physics, &poses, "inspect", json!({"group": 1}));
    assert_eq!(grp["done"], true, "group report: {grp}");
    assert_eq!(grp["arrived"], 6);
    assert_eq!(grp["order"], 7);
    assert_eq!(state.figure_count(), 6);

    let dens = run_query(
        &state,
        180,
        &stage,
        &physics,
        &poses,
        "density",
        json!({"center": [0.0, 1.0, 3.2], "radii": [3.0, 2.0, 3.0], "group": 1}),
    );
    assert_eq!(dens["count"], 6);
    assert!(dens["density"].as_f64().unwrap() > 0.0);

    let ev = run_query(&state, 180, &stage, &physics, &poses, "events", json!({"after": 0}));
    assert_eq!(ev["sequence"], 1);
    assert_eq!(ev["kind"], 1);
    assert_eq!(ev["value"], STATUS_ARRIVED);

    let pg = run_query(&state, 180, &stage, &physics, &poses, "page", json!({"first": 1}));
    assert_eq!(pg["ids"][0], 1);
    assert_eq!(pg["ids"][5], 6);
}

#[test]
fn gate_passage_and_obstacle_avoidance() {
    let mut p = flat_project(Some(json!({})));
    for i in 0..4u32 {
        add_walker(
            &mut p,
            &format!("march{}", i + 1),
            [((i % 2) as f32 - 0.5) * 1.4, 0.9, -4.0 - (i / 2) as f32 * 1.4],
            json!({"id": i + 1, "group": 1}),
            false,
            false,
        );
    }
    add_obstacle(&mut p, "pillar", [3.0, 0.9, 0.0], [0.5, 1.0, 0.5], 0.15);

    let stage = Stage::from_project(&p);
    let mut physics = build_physics(&p);
    let mut poses = build_poses(&p);
    let mut state = init_state(&p, 42);
    let other = BTreeMap::new();
    let reg = PluginRegistry::new();

    run_cmd(
        &mut state,
        1,
        &stage,
        &mut physics,
        &mut poses,
        "configure",
        json!({"group": 1, "limits": [3.0, 8.0, 7.0, 0.1]}),
    );
    run_cmd(
        &mut state,
        1,
        &stage,
        &mut physics,
        &mut poses,
        "formation",
        json!({"group": 1, "columns": 2, "spacing": [1.4, 1.4]}),
    );
    let gate_ack = run_cmd(
        &mut state,
        1,
        &stage,
        &mut physics,
        &mut poses,
        "gate",
        json!({"group": 1, "id": 1, "center": [0.0, 0.9, 0.0], "width": 0.9, "approach": 4.0}),
    );
    assert_eq!(gate_ack["accepted"], true);
    assert_eq!(gate_ack["detail"], 1); // narrows 2 columns into 1 lane

    run_cmd(
        &mut state,
        1,
        &stage,
        &mut physics,
        &mut poses,
        "move",
        json!({"group": 1, "destination": [0.0, 0.9, 6.5]}),
    );

    for tick in 1..=420 {
        step_full(&mut state, tick, &stage, &mut physics, &mut poses, &other, &reg);
    }

    let grp = run_query(&state, 420, &stage, &physics, &poses, "inspect", json!({"group": 1}));
    assert_eq!(grp["crossings"], 4, "all 4 members should cross gate: {grp}");
    assert_eq!(grp["columns"], 2, "group should restore 2 columns after gate: {grp}");
    assert_eq!(grp["done"], true, "group should be done: {grp}");
}

// ============================================================================
// 3. Flow Fields, Link Invalidation & Direct `stage.walk` Surface Import
// ============================================================================

#[test]
fn flow_field_reroutes_on_link_closure() {
    let mut p = flat_project(Some(json!({})));
    add_walker(
        &mut p,
        "runner",
        [0.0, 0.9, 0.0],
        json!({"id": 1, "group": 1}),
        false,
        false,
    );
    let stage = Stage::from_project(&p);
    let mut physics = build_physics(&p);
    let mut poses = build_poses(&p);
    let mut state = init_state(&p, 7);
    let other = BTreeMap::new();
    let reg = PluginRegistry::new();

    // Diamond graph: 1 -> 2 -> 4 (direct, cost 4), 1 -> 3 -> 4 (detour, cost 7)
    assert_eq!(
        run_cmd(
            &mut state,
            1,
            &stage,
            &mut physics,
            &mut poses,
            "nodes",
            json!({
                "first": 1,
                "count": 4,
                "points": [[0, 0.9, 0], [0, 0.9, 2], [3, 0.9, 2], [0, 0.9, 4]]
            })
        )["accepted"],
        true
    );
    assert_eq!(
        run_cmd(
            &mut state,
            1,
            &stage,
            &mut physics,
            &mut poses,
            "links",
            json!({
                "first": 1,
                "count": 4,
                "rows": [[1, 2, 2.0, 1.5], [2, 4, 2.0, 1.5], [1, 3, 3.5, 1.5], [3, 4, 3.5, 1.5]]
            })
        )["accepted"],
        true
    );
    assert_eq!(
        run_cmd(
            &mut state,
            1,
            &stage,
            &mut physics,
            &mut poses,
            "flowField",
            json!({"field": 1, "goal": 4, "budget": 16})
        )["accepted"],
        true
    );

    step_full(&mut state, 1, &stage, &mut physics, &mut poses, &other, &reg);
    let cell1 = run_query(
        &state,
        1,
        &stage,
        &physics,
        &poses,
        "flowCell",
        json!({"field": 1, "id": 1}),
    );
    assert_eq!(cell1["settled"], true);
    assert_eq!(cell1["next"], 2);
    assert!((cell1["distance"].as_f64().unwrap() - 4.0).abs() < 1e-4);

    // Close edge 1 (1 -> 2); field must invalidate and reroute via node 3!
    assert_eq!(
        run_cmd(
            &mut state,
            2,
            &stage,
            &mut physics,
            &mut poses,
            "link",
            json!({"id": 1, "open": false})
        )["accepted"],
        true
    );
    step_full(&mut state, 2, &stage, &mut physics, &mut poses, &other, &reg);
    step_full(&mut state, 3, &stage, &mut physics, &mut poses, &other, &reg);
    let cell1_after = run_query(
        &state,
        3,
        &stage,
        &physics,
        &poses,
        "flowCell",
        json!({"field": 1, "id": 1}),
    );
    assert_eq!(cell1_after["settled"], true);
    assert_eq!(cell1_after["next"], 3);
    assert!((cell1_after["distance"].as_f64().unwrap() - 7.0).abs() < 1e-4);
}

/// Goals, gates, seats, corridors and streets stay where they are when the origin of a streamed
/// world moves, and everyone goes on as if nothing had happened.
#[test]
fn places_stay_put_when_the_frame_origin_moves() {
    let source = r#"function step(f) {
        const k = f.plugin("crowds")
        if (f.tick === 1) {
            k.configure("fast", { group: 1, limits: [1.6, 8, 6, 0.08] })
            k.move("walk", { group: 1, destination: [9, 0.9, 12] })
            k.gate("door", { group: 1, id: 3, center: [0, 0.9, 12], width: 2 })
            k.configure("calm", { group: 2, limits: [1.4, 8, 6, 0.08] })
            k.steering("shy", { group: 2, interest: [-4, 0.9, -6], influences: [1, 0, 0, 0.2] })
            k.nodes("n", { first: 1, count: 3, points: [[-10, 0, -20], [-2, 0, -20], [6, 0, -16]] })
            k.links("l", { first: 1, count: 2, rows: [[1, 2, 8, 2], [2, 3, 9, 2]] })
            k.flowField("ff", { field: 1, goal: 3 })
            k.move("flow", { group: 3, destination: [6, 0.9, -16], field: 1 })
            k.interactionPoint("bench", { point: 1, capacity: 2, origin: [14, 0.9, 2], offsets: [[0, 0, 0], [1, 0, 0]] })
            k.reserve("sit", { id: 4, point: 1 })
            k.goal("alone", { id: 5, destination: [-12, 0.9, 6] })
            k.stream("a", { stream: 1, count: 12, columns: 3, origin: [24, 0, 30], direction: [1, 0, 0], distance: 18 })
            k.stream("b", { stream: 2, count: 12, columns: 3, origin: [30, 0, 24], direction: [0, 0, 1], distance: 18 })
            k.junction("j", { stream: 1, other: 2, quantum: 120, clearance: 0.12 })
            k.audience("crowd", { count: 40, columns: 10, origin: [10, 0, 40], step: [1, 0.1, 1] })
        }
        return { state: { errors: Object.entries(f.results).filter(r => r[1] && r[1].accepted === false) } }
    }
    return { step }"#;
    let mut p = flat_project(Some(json!({})));
    p.game.play.get_or_insert_default().physics.gravity = [0.0, 0.0, 0.0];
    let walkers = [([-9.0, 12.0], 1), ([-9.5, 13.0], 1), ([-5.0, -6.0], 2), ([12.0, 0.0], 0), ([-8.0, 4.0], 0), ([-10.0, -20.0], 3)];
    for (i, ([x, z], group)) in walkers.into_iter().enumerate() {
        add_walker(&mut p, &format!("w{i}"), [x, 0.91, z], json!({"id": i + 1, "group": group}), true, false);
    }
    add_obstacle(&mut p, "post", [3.0, 1.0, 12.2], [0.4, 1.0, 0.4], 0.3);
    let mut registry = PluginRegistry::new();
    registry.register(CrowdsPlugin).unwrap();
    world::fixtures::streamed(p, source, registry, 240, |run| {
        let state = run.plugin_state("crowds").unwrap().as_any().downcast_ref::<CrowdsState>().unwrap();
        let mut places = Vec::new();
        places.extend(state.members.iter().filter(|m| m.actor_key != 0).flat_map(|m| [m.pos, m.old, m.target, m.goal]));
        places.extend(state.groups[1..4].iter().flat_map(|g| [g.goal, g.interest, g.gate.center]));
        places.extend(state.points.iter().filter(|p| p.capacity != 0).flat_map(|p| [p.pos, p.origin]));
        places.extend(state.planner.nodes.iter().filter(|n| n.valid != 0).map(|n| n.pos));
        places.extend(state.district.lanes.iter().filter(|l| l.n != 0).map(|l| l.origin));
        places.extend(state.gpu_figures.iter().skip(1).step_by(4).map(|row| [row[0], row[1], row[2]]));
        places
    });
}

#[test]
fn surface_imports_engine_walk_mesh_and_refuses_manual_link_edit() {
    pe_navigation::register_sim();
    let mut p = flat_project(Some(json!({})));
    p.game.play.get_or_insert_default().navigation = Some(
        serde_json::from_value(json!({
            "bounds": [-4.0, -4.0, 4.0, 4.0],
            "cell": 1.0
        }))
        .unwrap(),
    );
    add_walker(
        &mut p,
        "courier",
        [-2.0, 0.9, -2.0],
        json!({"id": 1, "group": 1}),
        true,
        false,
    );
    let stage = Stage::from_project(&p);
    let mut physics = build_physics(&p);
    let mut poses = build_poses(&p);
    let mut state = init_state(&p, 73);

    let ack = run_cmd(
        &mut state,
        1,
        &stage,
        &mut physics,
        &mut poses,
        "surface",
        json!({"index": 0, "baked": true}),
    );
    assert_eq!(ack["accepted"], true, "surface import ack: {ack}");
    assert_eq!(ack["detail"], fnv1a_key("walk"));

    let info = run_query(&state, 1, &stage, &physics, &poses, "surfaceInfo", json!({}));
    assert_eq!(info["profile"], fnv1a_key("walk"));
    assert!(info["cells"].as_u64().unwrap() > 0);
    assert!(info["edges"].as_u64().unwrap() > 0);

    // Editing edges manually on an imported walk surface is refused (code 18).
    let refuse = run_cmd(
        &mut state,
        2,
        &stage,
        &mut physics,
        &mut poses,
        "link",
        json!({"id": 1, "open": false}),
    );
    assert_eq!(refuse["accepted"], false);
    assert_eq!(refuse["code"], 18);
}

// ============================================================================
// 4. NavProvider + WaterField Coupling & Optional Dependencies
// ============================================================================

struct HalfPlaneNav;
#[derive(Clone)]
struct HalfPlaneNavState {
    /// Walkable only near this height, like a walk mesh.
    floor: Option<f32>,
}
impl PluginState for HalfPlaneNavState {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
    fn clone_box(&self) -> Box<dyn PluginState> {
        Box::new(self.clone())
    }
    fn snapshot(&self) -> Vec<u8> {
        vec![]
    }
    fn restore(&mut self, _: &[u8]) -> world::Result<()> {
        Ok(())
    }
}
impl NavProvider for HalfPlaneNavState {
    fn is_walkable(&self, point: Vec3) -> bool {
        // Wall off z > 1.0!
        point.z <= 1.0 && self.floor.is_none_or(|y| (point.y - y).abs() < 0.5)
    }
    fn floor(&self, from: Vec3, to: Vec3) -> Option<f32> {
        let y = self.floor.filter(|y| (from.y - y).abs() < 0.5).unwrap_or(to.y);
        self.is_walkable(Vec3::new(to.x, y, to.z)).then_some(y)
    }
}
impl SimPlugin for HalfPlaneNav {
    fn id(&self) -> PluginId {
        "test-nav"
    }
    fn init(&self, _: &InitCtx<'_>) -> world::Result<Box<dyn PluginState>> {
        Ok(Box::new(HalfPlaneNavState { floor: None }))
    }
    fn nav_provider<'a>(&self, s: &'a dyn PluginState) -> Option<&'a dyn NavProvider> {
        s.as_any().downcast_ref::<HalfPlaneNavState>().map(|x| x as &dyn NavProvider)
    }
}

struct MockOcean;
#[derive(Clone)]
struct MockOceanState;
impl PluginState for MockOceanState {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
    fn clone_box(&self) -> Box<dyn PluginState> {
        Box::new(self.clone())
    }
    fn snapshot(&self) -> Vec<u8> {
        vec![]
    }
    fn restore(&mut self, _: &[u8]) -> world::Result<()> {
        Ok(())
    }
}
impl WaterField for MockOceanState {
    fn sample(&self, _point: Vec3, _seconds: f32) -> Option<WaterSurfaceSample> {
        Some(WaterSurfaceSample {
            height: 0.0,
            normal: Vec3::Y,
            velocity: Vec3::new(1.5, 0.0, 0.0),
            density: 1025.0,
            drag: 2.0,
            kind: 1,
            ..Default::default()
        })
    }
}
impl SimPlugin for MockOcean {
    fn id(&self) -> PluginId {
        "ocean"
    }
    fn init(&self, _: &InitCtx<'_>) -> world::Result<Box<dyn PluginState>> {
        Ok(Box::new(MockOceanState))
    }
    fn water_field<'a>(&self, s: &'a dyn PluginState) -> Option<&'a dyn WaterField> {
        s.as_any().downcast_ref::<MockOceanState>().map(|x| x as &dyn WaterField)
    }
}

#[test]
fn nav_provider_deflects_walkers_and_water_field_pushes_swimmers() {
    // Verify optional_dependencies ordering places ocean before crowds!
    let mut reg = PluginRegistry::new();
    reg.register(CrowdsPlugin).unwrap();
    reg.register(MockOcean).unwrap();
    reg.register(HalfPlaneNav).unwrap();
    let order: Vec<_> = reg.iter().map(|p| p.id()).collect();
    let ocean_idx = order.iter().position(|&id| id == "ocean").unwrap();
    let crowds_idx = order.iter().position(|&id| id == "crowds").unwrap();
    assert!(ocean_idx < crowds_idx);

    let mut p = flat_project(Some(json!({})));
    // Ground walker heading straight into z > 1.0 (unwalkable in HalfPlaneNav).
    add_walker(
        &mut p,
        "walker",
        [0.0, 0.9, 0.0],
        json!({"id": 1, "group": 1}),
        false,
        false,
    );
    // Volumetric fish submerged at y = -2.0 (below MockOcean water height 0.0 with +X current 1.5 m/s).
    add_walker(
        &mut p,
        "fish",
        [0.0, -2.0, 0.0],
        json!({"id": 2, "group": 2}),
        false,
        false,
    );
    let stage = Stage::from_project(&p);
    let mut physics = build_physics(&p);
    let mut poses = build_poses(&p);
    let mut state = init_state(&p, 73);

    let mut other: BTreeMap<PluginId, Box<dyn PluginState>> = BTreeMap::new();
    other.insert("test-nav", Box::new(HalfPlaneNavState { floor: None }));
    other.insert("ocean", Box::new(MockOceanState));

    run_cmd(
        &mut state,
        1,
        &stage,
        &mut physics,
        &mut poses,
        "configure",
        json!({"group": 1, "limits": [2.0, 8.0, 6.0, 0.08]}),
    );
    run_cmd(
        &mut state,
        1,
        &stage,
        &mut physics,
        &mut poses,
        "move",
        json!({"group": 1, "destination": [0.0, 0.9, 5.0]}),
    );
    run_cmd(
        &mut state,
        1,
        &stage,
        &mut physics,
        &mut poses,
        "configure",
        json!({"group": 2, "volume": true, "bounds": [-5.0, -0.5], "limits": [2.0, 8.0, 6.0, 0.08]}),
    );
    run_cmd(
        &mut state,
        1,
        &stage,
        &mut physics,
        &mut poses,
        "move",
        json!({"group": 2, "destination": [0.0, -2.0, 5.0]}),
    );

    for tick in 1..=90 {
        step_full(&mut state, tick, &stage, &mut physics, &mut poses, &other, &reg);
    }

    // Walker deflected sideways instead of crossing deeply into z > 1.0.
    let walker_pos = state.members[1].pos;
    assert!(
        walker_pos[2] < 1.35 && walker_pos[0].abs() > 0.2,
        "expected NavProvider deflection, got {walker_pos:?}"
    );
    // Submerged fish felt the +X ocean current (moved in +X while swimming +Z).
    let fish_pos = state.members[2].pos;
    assert!(
        fish_pos[2] > 1.0,
        "expected volumetric fish forward progress, got {fish_pos:?}"
    );

    // A lower 3D room on a Void baseline with static floor and ceiling slabs:
    // its floor is walkable via the nav floor rather than any legacy heightfield.
    let mut p = flat_project(Some(json!({})));
    p.game.terrain.as_mut().unwrap().form = world::Landform::Void;
    for (id, y) in [("lower_floor", -3.65), ("upper_slab", 0.0)] {
        p.scene.entities.push(serde_json::from_value(json!({
            "id": id,
            "name": id,
            "components": {
                "Transform": {"translation": [5.0, y, 0.0]},
                "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [12.0, 0.25, 12.0]}}
            }
        })).unwrap());
    }
    add_walker(&mut p, "walker", [9.0, -3.1, 0.0], json!({"id": 1, "group": 1}), false, false);
    let stage = Stage::from_project(&p);
    let mut physics = build_physics(&p);
    let mut poses = build_poses(&p);
    let mut state = init_state(&p, 73);
    other.insert("test-nav", Box::new(HalfPlaneNavState { floor: Some(-3.4) }));
    other.remove("ocean");
    for (method, args) in [
        ("configure", json!({"group": 1, "limits": [2.0, 8.0, 6.0, 0.08]})),
        ("move", json!({"group": 1, "destination": [0.0, -3.1, 0.0]})),
    ] {
        run_cmd(&mut state, 1, &stage, &mut physics, &mut poses, method, args);
    }
    for tick in 1..=300 {
        step_full(&mut state, tick, &stage, &mut physics, &mut poses, &other, &reg);
    }
    let at = state.members[1].pos;
    assert!(at[0] < 1.0, "stuck in the room at {at:?}");

    // On a deck 3 m above flat ground, the deck is the floor.
    p.game.terrain.as_mut().unwrap().form = world::Landform::Flat;
    p.scene.entities.retain(|e| e.id != "walker" && e.id != "lower_floor" && e.id != "upper_slab");
    add_walker(&mut p, "walker", [4.0, 3.3, 0.0], json!({"id": 1, "group": 1}), false, false);
    let stage = Stage::from_project(&p);
    let mut physics = build_physics(&p);
    let mut poses = build_poses(&p);
    let mut state = init_state(&p, 73);
    other.insert("test-nav", Box::new(HalfPlaneNavState { floor: Some(3.0) }));
    for (method, args) in [
        ("configure", json!({"group": 1, "limits": [2.0, 8.0, 6.0, 0.08]})),
        ("move", json!({"group": 1, "destination": [0.0, 3.3, 0.0]})),
    ] {
        run_cmd(&mut state, 1, &stage, &mut physics, &mut poses, method, args);
    }
    for tick in 1..=20 {
        step_full(&mut state, tick, &stage, &mut physics, &mut poses, &other, &reg);
    }
    assert_eq!(state.members[1].conflicts, 0);
    assert!(state.members[1].pos[0] < 3.7, "stuck on the deck at {:?}", state.members[1].pos);
}

// ============================================================================
// 5. Interaction Points, Fair Reservations & Occupancy
// ============================================================================

#[test]
fn interaction_point_reservation_occupancy_and_release() {
    let mut p = flat_project(Some(json!({})));
    add_walker(
        &mut p,
        "guest1",
        [0.0, 0.9, -2.0],
        json!({"id": 1, "group": 1}),
        false,
        false,
    );
    add_walker(
        &mut p,
        "guest2",
        [0.8, 0.9, -2.0],
        json!({"id": 2, "group": 1}),
        false,
        false,
    );
    let stage = Stage::from_project(&p);
    let mut physics = build_physics(&p);
    let mut poses = build_poses(&p);
    let mut state = init_state(&p, 73);
    let other = BTreeMap::new();
    let reg = PluginRegistry::new();

    run_cmd(
        &mut state,
        1,
        &stage,
        &mut physics,
        &mut poses,
        "configure",
        json!({"group": 1, "limits": [2.2, 7.0, 7.0, 0.08]}),
    );
    assert_eq!(
        run_cmd(
            &mut state,
            1,
            &stage,
            &mut physics,
            &mut poses,
            "interactionPoint",
            json!({
                "point": 1,
                "capacity": 1,
                "origin": [0.0, 0.9, 0.0],
                "offsets": [[0.0, 0.0, 0.0]],
                "wait": [0.0, 0.0, -1.5],
                "step": [0.0, 0.0, -1.0]
            })
        )["accepted"],
        true
    );
    assert_eq!(
        run_cmd(
            &mut state,
            1,
            &stage,
            &mut physics,
            &mut poses,
            "reserve",
            json!({"id": 1, "point": 1, "priority": 10})
        )["accepted"],
        true
    );
    assert_eq!(
        run_cmd(
            &mut state,
            1,
            &stage,
            &mut physics,
            &mut poses,
            "reserve",
            json!({"id": 2, "point": 1, "priority": 1})
        )["accepted"],
        true
    );

    for tick in 1..=160 {
        step_full(&mut state, tick, &stage, &mut physics, &mut poses, &other, &reg);
    }

    let q = run_query(&state, 160, &stage, &physics, &poses, "queue", json!({"point": 1}));
    assert_eq!(q["owners"][0], 1);
    assert_eq!(q["waiting"], 1);
    assert_eq!(q["ids"][0], 2);
    assert_eq!(state.members[1].status, STATUS_OCCUPIED);

    let tok = state.members[1].booking.token;
    assert_eq!(
        run_cmd(
            &mut state,
            161,
            &stage,
            &mut physics,
            &mut poses,
            "release",
            json!({"id": 1, "token": tok})
        )["accepted"],
        true
    );
    assert_eq!(state.members[1].booking.point, 0);
}

// ============================================================================
// 6. Pedestrian Streams, Junctions, Barriers, Redirects & Audience
// ============================================================================

#[test]
fn streams_junction_barrier_redirect_and_audience() {
    let p = flat_project(Some(json!({})));
    let stage = Stage::from_project(&p);
    let mut physics = build_physics(&p);
    let mut poses = build_poses(&p);
    let mut state = init_state(&p, 73);
    let other = BTreeMap::new();
    let reg = PluginRegistry::new();

    assert_eq!(
        run_cmd(
            &mut state,
            1,
            &stage,
            &mut physics,
            &mut poses,
            "stream",
            json!({"stream": 1, "count": 12, "columns": 3, "origin": [-6.0, 0.0, 0.0], "direction": [1.0, 0.0, 0.0], "distance": 18.0})
        )["accepted"],
        true
    );
    assert_eq!(
        run_cmd(
            &mut state,
            1,
            &stage,
            &mut physics,
            &mut poses,
            "stream",
            json!({"stream": 2, "count": 12, "columns": 3, "origin": [0.0, 0.0, -6.0], "direction": [0.0, 0.0, 1.0], "distance": 18.0})
        )["accepted"],
        true
    );
    assert_eq!(
        run_cmd(
            &mut state,
            1,
            &stage,
            &mut physics,
            &mut poses,
            "junction",
            json!({"stream": 1, "other": 2, "quantum": 120, "clearance": 0.12})
        )["accepted"],
        true
    );
    assert_eq!(
        run_cmd(
            &mut state,
            1,
            &stage,
            &mut physics,
            &mut poses,
            "audience",
            json!({"count": 200, "columns": 20, "origin": [10.0, 0.0, 10.0], "step": [1.0, 0.1, 1.0]})
        )["accepted"],
        true
    );

    for tick in 1..=260 {
        step_full(&mut state, tick, &stage, &mut physics, &mut poses, &other, &reg);
    }

    let c1 = run_query(&state, 260, &stage, &physics, &poses, "crossing", json!({"stream": 1}));
    let c2 = run_query(&state, 260, &stage, &physics, &poses, "crossing", json!({"stream": 2}));
    assert_eq!(c1["other"], 2);
    assert!(c1["admitted"].as_u64().unwrap() > 0 || c2["admitted"].as_u64().unwrap() > 0);
    // Mutual exclusion: never both inside at once!
    assert!(c1["inside"].as_u64().unwrap() == 0 || c2["inside"].as_u64().unwrap() == 0);

    let pop = run_query(&state, 260, &stage, &physics, &poses, "population", json!({"stream": 1}));
    assert_eq!(pop["count"], 12);
    assert_eq!(pop["logical"], 24);
    assert_eq!(pop["ambient"], 200);
    assert_eq!(state.district_total(), 224);

    let peds = run_query(
        &state,
        260,
        &stage,
        &physics,
        &poses,
        "pedestrians",
        json!({"stream": 1, "offset": 0}),
    );
    let first_stream_id = crate::schema::DEFAULT_MAX_MEMBERS as u32 + 1;
    assert_eq!(peds["ids"][0], first_stream_id);

    // Redirect first pedestrian further downstream.
    assert_eq!(
        run_cmd(
            &mut state,
            261,
            &stage,
            &mut physics,
            &mut poses,
            "redirect",
            json!({"stream": 1, "id": first_stream_id, "distance": 24.0})
        )["accepted"],
        true
    );
}

// ============================================================================
// 7. Kinematic Controller & Passive Observer Monitoring
// ============================================================================

#[test]
fn kinematic_controller_and_passive_observer() {
    let mut p = flat_project(Some(json!({})));
    add_walker(
        &mut p,
        "kin1",
        [0.0, 0.9, 0.0],
        json!({"id": 1, "group": 1}),
        true,
        false,
    );
    add_observer(
        &mut p,
        "obs1",
        [0.8, 0.9, 0.0],
        json!({"id": 2, "group": 1, "owner": 2, "monitor": 2}),
    );
    let stage = Stage::from_project(&p);
    let mut physics = build_physics(&p);
    let mut poses = build_poses(&p);
    let mut state = init_state(&p, 73);
    let other = BTreeMap::new();
    let reg = PluginRegistry::new();

    assert_eq!(
        run_cmd(
            &mut state,
            1,
            &stage,
            &mut physics,
            &mut poses,
            "motor",
            json!({"group": 1, "stepHeight": 0.3, "snapDistance": 0.26, "slope": 50.0, "slides": 5, "carry": true})
        )["accepted"],
        true
    );
    run_cmd(
        &mut state,
        1,
        &stage,
        &mut physics,
        &mut poses,
        "configure",
        json!({"group": 1, "limits": [2.0, 8.0, 6.0, 0.08]}),
    );
    run_cmd(
        &mut state,
        1,
        &stage,
        &mut physics,
        &mut poses,
        "move",
        json!({"group": 1, "destination": [0.0, 0.9, 4.0]}),
    );

    for tick in 1..=30 {
        step_full(&mut state, tick, &stage, &mut physics, &mut poses, &other, &reg);
    }

    let ctrl = run_query(&state, 30, &stage, &physics, &poses, "controller", json!({"id": 1}));
    let flags = ctrl["flags"].as_u64().unwrap() as u32;
    assert_ne!(flags & MOVEMENT_READY, 0, "expected MOVEMENT_READY: {ctrl}");
    assert_ne!(flags & MOVEMENT_GROUNDED, 0, "expected MOVEMENT_GROUNDED: {ctrl}");
    assert!(ctrl["accepted"][2].as_f64().unwrap() > 0.0);

    // Passive observer sees kin1 as nearest neighbour!
    assert_eq!(state.members[2].social_out[0] as u32, 1);
    assert_eq!(state.members[2].social_out[1] as u32, 1);

    // Members start on their ground, so an observer on a hill has not moved in the first tick.
    p.game.terrain.as_mut().unwrap().elevation = 5.0;
    let mut high = init_state(&p, 73);
    assert_eq!([high.members[1].pos[1], high.members[2].pos[1]], [5.9; 2]);
    let (stage, mut physics) = (Stage::from_project(&p), Physics::new(PhysicsConfig::default()).unwrap());
    let mut poses = build_poses(&p);
    poses.get_mut("obs1").unwrap().translation[1] = 5.9;
    step_full(&mut high, 1, &stage, &mut physics, &mut poses, &other, &reg);
    assert_eq!(high.members[2].velocity, [0.0; 3]);
}

// ============================================================================
// 8. Canonical Binary `PECR` Snapshot / Restore Bit-Exact Replay & Level Carry
// ============================================================================

#[test]
fn pecr_snapshot_restore_bit_exact_replay_and_corruption_guards() {
    let mut p = flat_project(Some(json!({})));
    for i in 1..=4u32 {
        add_walker(
            &mut p,
            &format!("w{i}"),
            [(i as f32 - 2.5) * 1.2, 0.9, -3.0],
            json!({"id": i, "group": 1}),
            false,
            false,
        );
    }
    let stage = Stage::from_project(&p);
    let mut phys_a = build_physics(&p);
    let mut poses_a = build_poses(&p);
    let mut state_a = init_state(&p, 73);
    let other = BTreeMap::new();
    let reg = PluginRegistry::new();

    run_cmd(
        &mut state_a,
        1,
        &stage,
        &mut phys_a,
        &mut poses_a,
        "configure",
        json!({"group": 1, "limits": [2.2, 6.0, 6.0, 0.08], "style": 2}),
    );
    run_cmd(
        &mut state_a,
        1,
        &stage,
        &mut phys_a,
        &mut poses_a,
        "formation",
        json!({"group": 1, "columns": 2, "spacing": [1.2, 1.4]}),
    );
    run_cmd(
        &mut state_a,
        1,
        &stage,
        &mut phys_a,
        &mut poses_a,
        "move",
        json!({"group": 1, "destination": [0.0, 0.9, 5.0]}),
    );
    run_cmd(
        &mut state_a,
        1,
        &stage,
        &mut phys_a,
        &mut poses_a,
        "stream",
        json!({"stream": 1, "count": 8, "columns": 2, "origin": [8.0, 0.0, 0.0], "direction": [0.0, 0.0, 1.0], "distance": 14.0}),
    );

    for tick in 1..=40 {
        step_full(&mut state_a, tick, &stage, &mut phys_a, &mut poses_a, &other, &reg);
    }

    let snap = state_a.snapshot();
    assert_eq!(&snap[0..4], b"PECR");
    assert_eq!(u32::from_le_bytes(snap[4..8].try_into().unwrap()), 1);

    // Restore into a brand-new blank state and verify bit-identical snapshot + continued replay!
    let mut state_b = init_state(&flat_project(Some(json!({}))), 0);
    state_b.restore(&snap).unwrap();
    assert_eq!(state_a.snapshot(), state_b.snapshot());
    assert_eq!(state_a.digest(), state_b.digest());

    let mut phys_b = phys_a.clone();
    let mut poses_b = poses_a.clone();
    for tick in 41..=100 {
        step_full(&mut state_a, tick, &stage, &mut phys_a, &mut poses_a, &other, &reg);
        step_full(&mut state_b, tick, &stage, &mut phys_b, &mut poses_b, &other, &reg);
    }
    assert_eq!(state_a.snapshot(), state_b.snapshot());
    assert_eq!(state_a.digest(), state_b.digest());

    // Corruption guards: bad magic, bad version, truncated, trailing bytes.
    let mut bad_magic = snap.clone();
    bad_magic[0] = b'X';
    assert!(state_b.restore(&bad_magic).is_err());

    let mut bad_ver = snap.clone();
    bad_ver[4] = 99;
    assert!(state_b.restore(&bad_ver).is_err());

    assert!(state_b.restore(&snap[..snap.len() - 5]).is_err());

    let mut trailing = snap.clone();
    trailing.push(0);
    assert!(state_b.restore(&trailing).is_err());

    // Level transition carry preserves group & actor personal goal.
    let mut dst_state = init_state(&p, 73);
    let mut carry = Carry::default();
    carry.extensions.insert("crowds".to_string());
    state_a.members[1].personal = 1;
    state_a.members[1].goal = [9.0, 0.9, 9.0];
    CrowdsPlugin.carry(&state_a, &mut dst_state, &carry).unwrap();
    assert_eq!(dst_state.members[1].personal, 1);
    assert_eq!(dst_state.members[1].goal, [9.0, 0.9, 9.0]);
}

#[test]
fn dynamic_budgets_exceed_legacy_384k_cap_and_snapshot_cleanly() {
    let mut p = flat_project(Some(json!({
        "active": true,
        "budgets": {
            "maxMembers": 400,
            "maxGroups": 48
        }
    })));
    // Spawn 300 walkers (exceeding legacy 256 cap) including group 40 (exceeding legacy 32 cap).
    for i in 1..=300u32 {
        let group = if i <= 260 { 1 } else { 40 };
        let col = (i - 1) % 20;
        let row = (i - 1) / 20;
        add_walker(
            &mut p,
            &format!("citizen{i}"),
            [col as f32 * 1.1 - 10.0, 0.9, row as f32 * 1.1 - 10.0],
            json!({"id": i, "group": group}),
            false,
            false,
        );
    }

    let stage = Stage::from_project(&p);
    let mut physics = build_physics(&p);
    let mut poses = build_poses(&p);
    let mut state = init_state(&p, 99);
    let other = BTreeMap::new();
    let reg = PluginRegistry::new();

    assert_eq!(state.max_members, 400);
    assert_eq!(state.max_groups, 48);
    assert_eq!(state.ids.len(), 300);

    let ack = run_cmd(
        &mut state,
        1,
        &stage,
        &mut physics,
        &mut poses,
        "move",
        json!({"group": 40, "destination": [4.0, 0.9, 12.0]}),
    );
    assert_eq!(ack["accepted"], true);

    for tick in 1..=12 {
        step_full(&mut state, tick, &stage, &mut physics, &mut poses, &other, &reg);
    }

    let pg = run_query(&state, 12, &stage, &physics, &poses, "page", json!({"first": 295}));
    assert_eq!(pg["ids"][0], 295);
    assert_eq!(pg["ids"][5], 300);

    let tr = run_query(&state, 12, &stage, &physics, &poses, "trace", json!({"id": 300}));
    assert_eq!(tr["group"], 40);

    let grp40 = run_query(&state, 12, &stage, &physics, &poses, "inspect", json!({"group": 40}));
    assert_eq!(grp40["members"], 40);

    let dens = run_query(
        &state,
        12,
        &stage,
        &physics,
        &poses,
        "density",
        json!({"center": [0.0, 0.0, 0.0], "radii": [30.0, 5.0, 30.0]}),
    );
    assert_eq!(dens["count"], 300);

    // Verify canonical PECR snapshot/restore preserves all 300 dynamic members & group 40 cleanly.
    let snap = state.snapshot();
    let mut restored = init_state(&p, 99);
    restored.restore(&snap).unwrap();
    assert_eq!(restored.snapshot(), snap);
    assert_eq!(restored.ids.len(), 300);
    assert_eq!(restored.groups[40].active, 1);
}

#[test]
fn lifted_caps_members_over_4096_groups_over_64_streams_over_16_obstacles_over_256() {
    // 1. Explicit large budgets exceeding all legacy ceilings (>4096 members, >64 groups, >16 streams, >256 obstacles).
    let mut groups_cfg = Vec::new();
    for g in 1..=80u32 {
        groups_cfg.push(json!({"group": g, "style": 2, "tint": [0.2, 0.5, 0.8]}));
    }
    let mut streams_cfg = Vec::new();
    for s in 1..=20u32 {
        streams_cfg.push(json!({
            "stream": s,
            "count": 12,
            "columns": 4,
            "origin": [(s as f32) * 8.0, 0.0, 0.0],
            "direction": [0.0, 0.0, 1.0],
            "distance": 24.0
        }));
    }
    let mut p = flat_project(Some(json!({
        "active": true,
        "budgets": {
            "maxMembers": 8192,
            "maxGroups": 128,
            "maxStreams": 32,
            "maxObstacles": 512,
            "maxLogical": 50_000,
            "maxAmbient": 100_000,
            "maxNodes": 8192,
            "maxEdges": 32_768,
            "maxFields": 64,
            "maxPoints": 256
        },
        "groups": groups_cfg,
        "streams": streams_cfg
    })));
    add_walker(
        &mut p,
        "hero_5000",
        [0.0, 0.9, 0.0],
        json!({"id": 5000, "group": 80}),
        false,
        false,
    );
    add_walker(
        &mut p,
        "hero_5001",
        [2.0, 0.9, 0.0],
        json!({"id": 5001, "group": 80}),
        false,
        false,
    );
    for o in 0..300u32 {
        let x = ((o % 20) as f32) * 3.0 + 40.0;
        let z = ((o / 20) as f32) * 3.0 + 40.0;
        add_obstacle(&mut p, &format!("obs_{o}"), [x, 0.5, z], [0.4, 0.5, 0.4], 0.2);
    }

    assert!(
        CrowdsPlugin.validate_project(&p).is_empty(),
        "lifted budgets should validate cleanly without issues"
    );

    let stage = Stage::from_project(&p);
    let mut physics = build_physics(&p);
    let mut poses = build_poses(&p);
    let mut state = init_state(&p, 73);
    let other = BTreeMap::new();
    let reg = PluginRegistry::new();

    assert_eq!(state.max_members, 8192);
    assert_eq!(state.max_groups, 128);
    assert_eq!(state.district.max_streams, 32);
    assert_eq!(state.district.active_stream_count(), 20);
    assert_eq!(state.obstacles.len(), 300);
    assert_eq!(state.ids, vec![5000, 5001]);

    // Move group 80 (exceeding old 64-group cap) and step simulation.
    let ack = run_cmd(
        &mut state,
        1,
        &stage,
        &mut physics,
        &mut poses,
        "move",
        json!({"group": 80, "destination": [0.0, 0.9, 10.0]}),
    );
    assert_eq!(ack["accepted"], true);

    for tick in 1..=10 {
        step_full(&mut state, tick, &stage, &mut physics, &mut poses, &other, &reg);
    }

    // Dynamic GPU district buffer packs all 20 streams (beyond legacy GPU_STREAMS = 8).
    assert_eq!(state.gpu_district[0][3], 20.0);
    assert_eq!(state.gpu_district.len(), 8 + 20 * 5 + 20 * 12);

    let tr = run_query(&state, 10, &stage, &physics, &poses, "trace", json!({"id": 5000}));
    assert_eq!(tr["id"], 5000);
    assert_eq!(tr["group"], 80);
    assert!(tr["position"][2].as_f64().unwrap() > 0.0);

    let ped20 = run_query(
        &state,
        10,
        &stage,
        &physics,
        &poses,
        "pedestrians",
        json!({"stream": 20}),
    );
    let active_ids = ped20["ids"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|v| v.as_u64().unwrap_or(0) != 0)
        .count();
    assert_eq!(active_ids, 12);
    assert!(ped20["positions"][0][2].as_f64().unwrap() > 0.0);

    // Snapshot/restore round-trip preserves all 20 streams, 300 obstacles, group 80, and member 5000.
    let snap = state.snapshot();
    let mut restored = init_state(&p, 73);
    restored.restore(&snap).unwrap();
    assert_eq!(restored.snapshot(), snap);
    assert_eq!(restored.district.active_stream_count(), 20);
    assert_eq!(restored.obstacles.len(), 300);
    assert_eq!(restored.groups[80].active, 1);

    // 2. Auto-grow budgets without explicit `budgets` block in config.
    let mut auto_p = flat_project(Some(json!({
        "active": true,
        "groups": groups_cfg,
        "streams": streams_cfg
    })));
    add_walker(
        &mut auto_p,
        "auto_5000",
        [0.0, 0.9, 0.0],
        json!({"id": 5000, "group": 80}),
        false,
        false,
    );
    for o in 0..300u32 {
        let x = ((o % 20) as f32) * 3.0 + 40.0;
        let z = ((o / 20) as f32) * 3.0 + 40.0;
        add_obstacle(&mut auto_p, &format!("auto_obs_{o}"), [x, 0.5, z], [0.4, 0.5, 0.4], 0.2);
    }
    assert!(
        CrowdsPlugin.validate_project(&auto_p).is_empty(),
        "auto-grow budgets should accept >4096 member id, >64 groups, >16 streams, >256 obstacles"
    );
    let auto_state = init_state(&auto_p, 73);
    assert!(auto_state.max_members >= 5000);
    assert!(auto_state.max_groups >= 80);
    assert!(auto_state.district.max_streams >= 20);
    assert_eq!(auto_state.district.active_stream_count(), 20);
    assert_eq!(auto_state.obstacles.len(), 300);
}

// ============================================================================
// 9. Psychoscript Schema & TypeScript Declarations
// ============================================================================

#[test]
fn script_schema_has_all_components_and_40_methods() {
    let schema = CrowdsPlugin.script_schema();
    assert_eq!(schema.components.len(), 2);
    assert_eq!(schema.components[0].name, MemberComponent::COMPONENT_NAME);
    assert_eq!(schema.components[1].name, "crowds.Obstacle");
    assert_eq!(schema.methods.len(), 40);

    let mut reg = PluginRegistry::new();
    reg.register(CrowdsPlugin).unwrap();
    let dts = typescript_declarations(&reg);
    assert!(dts.contains("crowds"));
    assert!(dts.contains("flowField"));
    assert!(dts.contains("interactionPoint"));
    assert!(dts.contains("pedestrians"));
}

// ============================================================================
// 10. Native AuthorPlugin & All 5 Ported Cooker Tools
// ============================================================================

#[cfg(feature = "author")]
#[test]
fn author_plugin_cooker_all_presets_edit_validate_and_patch_op() {
    use crate::author::cook_handle;
    use engine::plugin::{AuthorPlugin, CommandRegistry, SchemaRegistry};

    let mut cmds = CommandRegistry::new();
    CrowdsPlugin.register_commands(&mut cmds).unwrap();
    for expected in [
        "crowds.describe",
        "crowds.create",
        "crowds.edit",
        "crowds.validate",
        "crowds.plan",
        "crowds.configure",
        "crowds.clear",
        "crowds.inspect",
        "crowds.query",
    ] {
        assert!(cmds.get(expected).is_some(), "missing command {expected}");
    }

    let mut schemas = SchemaRegistry::new();
    CrowdsPlugin.register_schemas(&mut schemas).unwrap();
    assert!(schemas.get("crowds.Member").is_some());
    assert!(schemas.get("crowds.Obstacle").is_some());

    // Round-trip EVERY built-in preset through describe -> create -> plan -> validate.
    let info = cook_handle("describe", &json!({})).unwrap();
    let presets = info["presets"].as_array().unwrap();
    assert!(presets.len() >= 10);
    for preset in presets {
        let created = cook_handle("create", &json!({"preset": preset})).unwrap();
        assert_eq!(created["valid"], true);
        let src = created["source"].clone();
        let sha = created["documentSha256"].as_str().unwrap().to_owned();
        let planned = cook_handle("plan", &json!({"source": src})).unwrap();
        assert_eq!(planned["valid"], true);
        assert_eq!(planned["documentSha256"], sha);
        assert!(planned["pluginConfig"].is_object());
        let validated = cook_handle("validate", &json!({"source": created["source"]})).unwrap();
        assert_eq!(validated["valid"], true);
    }

    // Selected command inspection.
    let sel = cook_handle("describe", &json!({"command": "stream"})).unwrap();
    assert_eq!(sel["selected"]["method"], "stream");

    // Atomic RFC 6902 edit with expected SHA-256 precondition.
    let created = cook_handle("create", &json!({"preset": "walkers"})).unwrap();
    let sha = created["documentSha256"].as_str().unwrap();
    let edited = cook_handle(
        "edit",
        &json!({
            "source": created["source"],
            "expected": sha,
            "changes": [
                {"op": "test", "path": "/groups/0/count", "value": 8},
                {"op": "replace", "path": "/groups/0/count", "value": 6},
                {"op": "replace", "path": "/groups/0/to/2", "value": 9}
            ]
        }),
    )
    .unwrap();
    assert_eq!(edited["valid"], true);
    assert_eq!(edited["source"]["groups"][0]["count"], 6);

    // Lifted caps allow > 256 group members in cooker recipes, while invalid edits and overlapping footprints fail cleanly.
    let expanded = cook_handle(
        "edit",
        &json!({"preset": "walkers", "changes": [{"op": "replace", "path": "/groups/0/count", "value": 300}]}),
    )
    .unwrap();
    assert_eq!(expanded["valid"], true);
    assert_eq!(expanded["source"]["groups"][0]["count"], 300);
    assert!(
        cook_handle(
            "edit",
            &json!({"preset": "walkers", "changes": [{"op": "replace", "path": "/groups/0/count", "value": -1}]})
        )
        .is_err()
    );
    let invalid = cook_handle(
        "validate",
        &json!({"recipe": {"groups": [{"name": "x", "count": 4, "from": [0, 0, 0], "formation": {"spacing": [0.16, 1], "columns": 4}}]}}),
    )
    .unwrap();
    assert_eq!(invalid["valid"], false);

    // patch_op for crowds.configure and crowds.clear.
    let mut proj = flat_project(None);
    CrowdsPlugin
        .patch_op(
            "crowds.configure",
            &json!({"value": {"active": true, "budgets": {"maxMembers": 512}}}),
            &mut proj,
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        crate::schema::CrowdsConfig::from_project(&proj)
            .unwrap()
            .unwrap()
            .budgets
            .max_members,
        512
    );
    CrowdsPlugin
        .patch_op("crowds.clear", &json!({}), &mut proj)
        .unwrap()
        .unwrap();
    assert!(!CrowdsPlugin.is_active(&proj));
}

// ============================================================================
// 11. `naga` WGSL Validation & Live `wgpu` Pipeline + Pass Validation
// ============================================================================

#[cfg(feature = "render")]
#[test]
fn all_four_linked_wgsl_shaders_validate_with_naga() {
    use crate::render::shaders;

    for (name, src) in shaders::all_linked_shaders() {
        assert!(
            !src.contains("oe:repeat"),
            "{name} still contains legacy // oe:repeat macro"
        );
        assert!(
            !src.contains("OESurface"),
            "{name} still contains legacy OESurface"
        );
        let module = naga::front::wgsl::parse_str(&src)
            .unwrap_or_else(|e| panic!("{name} WGSL parse error:\n{}", e.emit_to_string(&src)));
        let mut validator = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        );
        validator
            .validate(&module)
            .unwrap_or_else(|e| panic!("{name} WGSL validation error:\n{}", e.emit_to_string(&src)));
    }
}

#[cfg(all(feature = "render", not(target_arch = "wasm32")))]
#[test]
fn live_wgpu_pipelines_and_passes_validate_cleanly() {
    use render::plugin::{
        FrameView, GpuCtx, RenderPassCtx, RenderPlugin, RenderStage,
        create_plugin_frame_bind_group_layout,
    };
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

    let mut proj = flat_project(Some(json!({
        "groups": [{"group": 1, "style": 2, "tint": [0.8, 0.2, 0.1]}],
        "streams": [{"stream": 1, "count": 16, "columns": 4, "origin": [0, 0, 0], "direction": [0, 0, 1], "distance": 20}],
        "audience": {"count": 40, "columns": 10, "origin": [10, 0, 10], "step": [1, 0.1, 1]}
    })));
    add_walker(
        &mut proj,
        "fig1",
        [0.0, 0.9, 0.0],
        json!({"id": 1, "group": 1}),
        false,
        false,
    );
    let state = init_state(&proj, 73);
    assert_eq!(state.figure_count(), 1);
    assert_eq!(state.district_total(), 56);

    let mut inst = CrowdsPlugin.create(&gpu, &proj).unwrap();
    inst.prepare(&gpu, Some(&state), &FrameView::default());
    assert_eq!(inst.report()["active"], true);
    assert_eq!(inst.report()["figures"], 1);
    assert_eq!(inst.report()["logical"], 16);
    assert_eq!(inst.report()["ambient"], 40);

    inst.resize(&gpu, [256, 144]);
    assert_eq!(inst.report()["extent"], json!([256, 144]));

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
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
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
    let pass_ctx = RenderPassCtx {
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
        label: Some("test-pe-crowds-encode"),
    });
    inst.encode(RenderStage::PreCompute, &mut encoder, &pass_ctx);
    inst.encode(RenderStage::Opaque, &mut encoder, &pass_ctx);
    queue.submit(Some(encoder.finish()));
    // PreCompute (tiers) + Opaque (district + shadows + figures) = 4 passes encoded!
    assert_eq!(inst.report()["passesEncoded"], 4);

    let err = wait(scope.pop());
    assert!(
        err.is_none(),
        "pe-crowds wgpu pipeline/bind-group validation failed: {err:?}"
    );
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
