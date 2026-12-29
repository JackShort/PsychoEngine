//! Comprehensive unit test suite for `pe-animation` (`plugins/character-animation/`).
//!
//! Covers:
//! 1. Dormant activation, `AnimationConfig`, schema validation & `Extensions` fallback
//! 2. Legacy `MotionBank` + `Performer` + `speech::articulate` (>16 unbounded actors)
//! 3. `Rig` + `Posture` 2-bone IK, foot planting, digits, springs, `Adaptation`, `PoseProvider`
//! 4. Paged motion matching (`Library` + `MotionPage` + `ContactIndex` + `Mover` + `Follower` + `Warp`)
//! 5. Spatial budgeted gaze (`AttentionPlan` + individual `Attention` + shared `AttentionStyle`/`AttentionMember`)
//! 6. Physical `Puppet` + `Drive` PD actuation, cone projection & floor-clearance `recover`
//! 7. Paired `Ensemble` + `Role` choreography (`enter`/`retime`/`interrupt`/`phase`)
//! 8. Source-time speech (`Utterance` + `SpeechPage` + `Dialogue`) + `PoseInput` + `Attachments`
//! 9. Canonical `PEAN` v1 binary snapshot/restore, `-0.0` normalization, bit-exact replay & `carry()`
//! 10. `#[cfg(feature = "render")]` dormant-safe `RenderPlugin` telemetry
//! 11. `#[cfg(feature = "author")]` all 7 cooker checks + `AuthorPlugin` commands/schemas/`patch_op`

use crate::AnimationPlugin;
use crate::schema::{
    ALL_COMPONENT_NAMES, AnimationConfig, AttachmentsComponent, AttentionComponent,
    AttentionMemberComponent, AttentionPlanComponent, AttentionStyleComponent,
    ContactIndexComponent, DialogueComponent, DriveComponent, EnsembleComponent, FollowerComponent,
    LibraryComponent, MotionBankComponent, MotionDetailsComponent, MotionPageComponent,
    MoverComponent, PLUGIN_ID, PerformerComponent, PoseInputComponent, PostureComponent,
    PuppetComponent, RigComponent, RoleComponent, SpeechPageComponent, UtteranceComponent,
    WarpComponent,
};
use crate::sim::AnimationState;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use world::arcade::Presentation;
use world::physics::{Body as Rigid, BodyKind, Physics, Shape as Collider};
use world::plugin::services::PoseProvider;
use world::plugin::{InitCtx, PluginRegistry, PluginState, QueryCtx, SimPlugin, TickCtx};
use world::{Components, Entity, Landform, Project, Stage, Terrain, Transform, Water};

fn flat_terrain() -> Terrain {
    Terrain {
        form: Landform::Flat,
        water: Water::Dry,
        ..Default::default()
    }
}

fn base_project(enabled: bool) -> Project {
    let mut p = world::fixtures::example();
    p.game.terrain = Some(flat_terrain());
    p.scene.entities.clear();
    if enabled {
        p.game
            .plugin_configs
            .insert(PLUGIN_ID.to_string(), json!({"enabled": true}));
    }
    p
}

fn entity_with_plugin_data(
    id: &str,
    pos: [f32; 3],
    components: Vec<(&str, Value)>,
) -> Entity {
    let mut map = BTreeMap::new();
    for (short, val) in components {
        map.insert(format!("{PLUGIN_ID}.{short}"), val);
    }
    Entity {
        id: id.to_string(),
        name: id.to_string(),
        parent: None,
        tags: Vec::new(),
        components: Components {
            transform: Transform::at(pos[0], pos[1], pos[2]),
            plugin_data: map,
            ..Components::default()
        },
    }
}

struct SimHarness {
    state: Box<dyn PluginState>,
    physics: Physics,
    stage: Stage,
    poses: BTreeMap<String, Presentation>,
    registry: PluginRegistry,
    other_states: BTreeMap<&'static str, Box<dyn PluginState>>,
    tick: u32,
    seed: u32,
}

impl SimHarness {
    fn new(project: &Project) -> Self {
        let cfg = project
            .game
            .plugin_configs
            .get(PLUGIN_ID)
            .cloned()
            .unwrap_or(Value::Null);
        let init_ctx = InitCtx {
            project,
            config: &cfg,
            seed: 1978,
        };
        let state = AnimationPlugin.init(&init_ctx).unwrap();
        let physics = Physics::new(Default::default()).unwrap();
        let mut stage = Stage::from_project(project);
        stage.terrain = project.game.terrain().clone();
        let mut poses = BTreeMap::new();
        for e in &project.scene.entities {
            poses.insert(
                e.id.clone(),
                Presentation {
                    translation: project.position(e),
                    rotation: e.components.transform.rotation,
                    scale: e.components.transform.scale,
                    ..Presentation::default()
                },
            );
        }
        Self {
            state,
            physics,
            stage,
            poses,
            registry: PluginRegistry::new(),
            other_states: BTreeMap::new(),
            tick: 0,
            seed: 1978,
        }
    }

    fn anim(&self) -> &AnimationState {
        self.state.as_any().downcast_ref::<AnimationState>().unwrap()
    }

    fn step_one(&mut self) {
        self.tick += 1;
        let dt = 1.0 / world::HZ as f32;
        {
            let mut ctx = TickCtx {
                tick: self.tick,
                dt,
                seed: self.seed,
                stage: &self.stage,
                physics: &mut self.physics,
                poses: &mut self.poses,
                other_states: &self.other_states,
                registry: &self.registry,
            };
            AnimationPlugin
                .pre_physics(self.state.as_mut(), &mut ctx)
                .unwrap();
        }
        self.physics.step(&self.stage.terrain, dt).unwrap();
        {
            let mut ctx = TickCtx {
                tick: self.tick,
                dt,
                seed: self.seed,
                stage: &self.stage,
                physics: &mut self.physics,
                poses: &mut self.poses,
                other_states: &self.other_states,
                registry: &self.registry,
            };
            AnimationPlugin
                .animation(self.state.as_mut(), &mut ctx)
                .unwrap();
            AnimationPlugin
                .post_physics(self.state.as_mut(), &mut ctx)
                .unwrap();
        }
    }

    fn command(&mut self, method: &str, args: Value) -> Value {
        let mut ctx = TickCtx {
            tick: self.tick,
            dt: 1.0 / world::HZ as f32,
            seed: self.seed,
            stage: &self.stage,
            physics: &mut self.physics,
            poses: &mut self.poses,
            other_states: &self.other_states,
            registry: &self.registry,
        };
        AnimationPlugin
            .script_command(self.state.as_mut(), method, &args, &mut ctx)
            .unwrap()
    }

    fn query(&self, method: &str, args: Value) -> Value {
        let ctx = QueryCtx {
            tick: self.tick,
            seed: self.seed,
            stage: &self.stage,
            physics: &self.physics,
            poses: &self.poses,
            states: &self.other_states,
            registry: &self.registry,
        };
        AnimationPlugin
            .script_query(self.state.as_ref(), method, &args, &ctx)
            .unwrap()
    }
}

/// Build a simple 7-joint biped rig (0=hip, 1=spine, 2=thighL, 3=kneeL, 4=ankleL, 5=armL, 6=elbowL, 7=wristL, 8=fingerL, 9=tailSpring)
fn test_rig_component() -> RigComponent {
    let mut bind = vec![[0.0; 4]; 10];
    bind[0] = [0.0, 0.90, 0.0, 0.0]; // hip (root)
    bind[1] = [0.0, 1.10, 0.0, 1.0]; // spine -> parent hip(0)+1
    bind[2] = [0.14, 0.86, 0.0, 1.0]; // thigh.L -> hip
    bind[3] = [0.14, 0.48, 0.03, 3.0]; // knee.L -> thigh.L(2)+1
    bind[4] = [0.14, 0.13, 0.0, 4.0]; // ankle.L -> knee.L(3)+1
    bind[5] = [0.30, 1.35, 0.0, 2.0]; // arm.L -> spine(1)+1
    bind[6] = [0.36, 1.10, 0.02, 6.0]; // elbow.L -> arm.L(5)+1
    bind[7] = [0.40, 0.86, 0.05, 7.0]; // wrist.L -> elbow.L(6)+1
    bind[8] = [0.40, 0.80, 0.08, 8.0]; // index.L -> wrist.L(7)+1
    bind[9] = [0.0, 0.85, -0.25, 1.0]; // tail -> hip(0)+1

    let frame = vec![[0.0, 0.0, 0.0, 1.0]; 10];
    let mut axis = vec![[0.0, 1.0, 0.0, 0.025]; 10];
    axis[8] = [1.0, 0.0, 0.0, 0.01];
    let mut limits = vec![[0.0, 0.0, -1.0, 0.62]; 10];
    // leg knee limits
    limits[3] = [0.12, 0.72, -1.0, 0.62];
    limits[2] = [0.0, 0.0, -0.5, 0.62];
    // arm elbow limits
    limits[6] = [0.10, 0.50, -1.0, 0.62];
    limits[5] = [0.0, 0.0, -0.8, 0.62];
    // spring tail swing limit
    limits[9] = [0.0, 0.0, 0.5, 0.62];

    let chains = vec![
        [2.0, 3.0, 4.0, 1.0], // slot 0: support leg
        [5.0, 6.0, 7.0, 2.0], // slot 1: palm arm
    ];
    let poles = vec![[0.0, 0.0, 1.0, 0.0], [0.4, -0.85, -0.4, 0.0]];
    let tips = vec![[0.0, -0.13, 0.07, 0.02], [0.0, -0.04, 0.03, 0.02]];
    let digits = vec![[9.0, 1.0, 0.0, 1.2]]; // joint 8 (1-based=9), chain 1 (palm), finger 0, curl 1.2
    let mut springs = [[0.0; 4]; 8];
    springs[0] = [10.0, 65.0, 6.5, 0.35]; // joint 9 (1-based=10)
    let mut colliders = [[0.0; 4]; 8];
    colliders[0] = [1.0, 0.16, 0.0, 0.0]; // hip collider

    RigComponent {
        version: 1,
        joints: 10,
        count: 2,
        spine: 1,
        bind,
        frame,
        limits,
        chains,
        tips,
        digits,
        poles,
        springs: springs.to_vec(),
        colliders: colliders.to_vec(),
        axis,
        mirror: (0..10).collect(),
        control: [0.18, 0.31, 0.25, 0.84],
    }
}

fn test_motion_bank() -> MotionBankComponent {
    let mut first = vec![[0.0; 4]; 256];
    // Clip 0 (idle): 2 samples at t=0.0, 0.5, duration=1.0, contact=3, refSpeed=0
    for s in 0..2 {
        let base = s * 8;
        first[base] = [0.0, s as f32 * 0.5, 1.0, 3.0];
        first[base + 2] = [0.0, 0.0, 0.0, 1.0];
        first[base + 3] = [0.15, 0.0, 0.0, 0.0];
        first[base + 4] = [-0.15, 0.0, 0.0, 0.0];
        first[base + 6] = [0.35, 0.9, 0.1, 0.0];
        first[base + 7] = [-0.35, 0.9, 0.1, 0.0];
    }
    // Clip 1 (walk): 4 samples at t=0.0, 0.25, 0.5, 0.75, duration=1.0, refSpeed=1.5
    for s in 0..4 {
        let base = (2 + s) * 8;
        let speed = 1.5f32;
        first[base] = [1.0, s as f32 * 0.25, 1.0, if s % 2 == 0 { 1.0 } else { 2.0 }];
        first[base + 1] = [0.0, 0.2 * speed, 0.0, 0.4 * speed];
        first[base + 2] = [0.0, 0.7 * speed, 0.0, 1.0];
        first[base + 3] = [0.15, 0.05 * (s % 2) as f32, 0.2, 0.2];
        first[base + 4] = [-0.15, 0.05 * ((s + 1) % 2) as f32, -0.2, speed];
        first[base + 6] = [0.35, 0.95, 0.25, 0.0];
        first[base + 7] = [-0.35, 0.95, -0.25, 0.0];
    }
    MotionBankComponent {
        count: 6,
        first,
        middle: Vec::new(),
        last: Vec::new(),
    }
}

fn test_paged_library() -> (LibraryComponent, ContactIndexComponent, Vec<(String, MotionPageComponent)>) {
    // 2 clips (clip 1 = idle, clip 2 = walk), 1 page each, 8 samples per page
    let mut page_idle = vec![[0.0; 4]; 256];
    let mut page_walk = vec![[0.0; 4]; 256];
    for i in 0..8 {
        let t = i as f32 / 8.0;
        let b = i * 16;
        // Idle
        page_idle[b] = [t, 1.0, 3.0, 0.0];
        page_idle[b + 1] = [0.0, 0.0, 0.0, 1.0];
        page_idle[b + 3] = [0.0, 0.0, 1.0, 0.0];
        page_idle[b + 4] = [0.15, 0.0, 0.0, 0.0];
        page_idle[b + 5] = [-0.15, 0.0, 0.0, 0.0];
        // Walk
        let speed = 1.4f32;
        let contact = if i < 4 { 1.0 } else { 2.0 };
        page_walk[b] = [t, 1.0, contact, (1.0 - t) * speed];
        page_walk[b + 1] = [0.0, speed, 0.0, 1.0];
        page_walk[b + 2] = [0.0, 0.2 * speed, 0.0, 0.4 * speed];
        page_walk[b + 3] = [0.0, 0.7 * speed, 1.0, 0.0];
        page_walk[b + 4] = [0.15, 0.08 * (i % 2) as f32, 0.2, 0.0];
        page_walk[b + 5] = [-0.15, 0.08 * ((i + 1) % 2) as f32, -0.2, 0.0];
    }
    let lib = LibraryComponent {
        count: 2,
        points: 2,
        pages: vec![Some("libPage0".into()), Some("libPage1".into())],
        tags: vec![
            [1.0, 1.0, 1.0, (4096 | 3) as f32],
            [2.0, 1.0, 2.0, (4096 | 3) as f32],
        ],
        format: vec![[8.0, 0.0, 8.0, 8.0], [8.0, 0.0, 8.0, 8.0]],
        centroid: vec![[0.0, 0.0, 0.0, 1.0], [0.0, 1.4, 0.0, 1.0]],
        span: vec![[0.0, 0.0, 1.0, 1.0], [0.0, 1.4, 1.0, 1.0]],
        fallback: 1,
        normalization: [0.26, 2.8, 0.7, 0.65],
    };
    let ci = ContactIndexComponent {
        common: vec![3, 0],
    };
    let pages = vec![
        ("libPage0".to_string(), MotionPageComponent { samples: page_idle }),
        ("libPage1".to_string(), MotionPageComponent { samples: page_walk }),
    ];
    (lib, ci, pages)
}

// ============================================================================
// 1. Dormancy, Config, Schema & Legacy Extensions Fallback
// ============================================================================

#[test]
fn dormant_activation_and_config_validation() {
    let dormant = base_project(false);
    assert!(!SimPlugin::is_active(&AnimationPlugin, &dormant));

    let mut disabled_bool = base_project(false);
    disabled_bool
        .game
        .plugin_configs
        .insert(PLUGIN_ID.into(), json!(false));
    assert!(!SimPlugin::is_active(&AnimationPlugin, &disabled_bool));

    let mut disabled_obj = base_project(false);
    disabled_obj
        .game
        .plugin_configs
        .insert(PLUGIN_ID.into(), json!({"enabled": false}));
    assert!(!SimPlugin::is_active(&AnimationPlugin, &disabled_obj));

    let active = base_project(true);
    assert!(SimPlugin::is_active(&AnimationPlugin, &active));

    // Config validation rejects invalid Hz and bad profile IDs
    let bad_hz = AnimationConfig {
        sample_rate_hz: 5,
        ..Default::default()
    };
    assert!(bad_hz.validate().is_err());

    let mut bad_proj = base_project(false);
    bad_proj
        .game
        .plugin_configs
        .insert(PLUGIN_ID.into(), json!({"sampleRateHz": 999}));
    let issues = AnimationPlugin.validate_project(&bad_proj);
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].rule, "animation.config");
}

#[test]
fn script_schema_exports_all_25_components_and_legacy_methods() {
    let schema = AnimationPlugin.script_schema();
    assert_eq!(schema.components.len(), 25);
    for short in ALL_COMPONENT_NAMES {
        let full = format!("{PLUGIN_ID}.{short}");
        assert!(
            schema.components.iter().any(|c| c.name == full),
            "missing schema for {full}"
        );
    }
    let expected_methods = [
        "steer", "speak", "reset", "articulate", "inspect", "reach", "release", "grip",
        "constraint", "joint", "intent", "match", "clocks", "gazeState", "enter", "interrupt",
        "retime", "phase", "physical", "recover", "physicalState", "line", "transport", "gaze",
        "expression", "direct", "face", "sampleBone", "presentation", "readComponent",
        "writeComponent", "members",
    ];
    for m in expected_methods {
        assert!(
            schema.methods.iter().any(|desc| desc.name == m),
            "missing script method {m}"
        );
    }
}

// ============================================================================
// 2. Legacy MotionBank + Performer + Speech Articulation (>16 Unbounded Actors)
// ============================================================================

#[test]
fn motion_bank_performer_unbounded_actors_and_psychoscript_commands() {
    let mut proj = base_project(true);
    let bank = test_motion_bank();
    proj.scene.entities.push(entity_with_plugin_data(
        "bank",
        [0.0; 3],
        vec![("MotionBank", serde_json::to_value(&bank).unwrap())],
    ));
    // Spawn 20 performers (> legacy 16-actor cap!)
    for i in 0..20 {
        let perf = PerformerComponent {
            bank: Some("bank".into()),
            ..PerformerComponent::default()
        };
        proj.scene.entities.push(entity_with_plugin_data(
            &format!("actor_{i:02}"),
            [i as f32, 0.0, 0.0],
            vec![("Performer", serde_json::to_value(&perf).unwrap())],
        ));
    }

    let mut h = SimHarness::new(&proj);
    h.step_one();
    assert_eq!(h.anim().legacy_tracks.len(), 20);

    // Articulate pure query
    let art = h.query(
        "articulate",
        json!({
            "seconds": 0.15,
            "speech": [
                [0.10, 0.12, 1.0, 1.0],
                [0.0, 0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0, 0.0]
            ]
        }),
    );
    assert_eq!(art["valid"], true);
    assert_eq!(art["active"], 1);
    assert!(art["mouth"][0].as_f64().unwrap() > 0.5);

    // Steer actor_19 into walk clip & speak
    let steer_res = h.command(
        "steer",
        json!({"actor": "actor_19", "velocity": [0.0, 1.5], "facing": [0.0, 1.0], "style": 0.2, "holdFeet": 0}),
    );
    assert_eq!(steer_res["accepted"], true);
    let speak_res = h.command(
        "speak",
        json!({
            "actor": "actor_19",
            "speechRate": 1.0,
            "speech": [
                [0.0, 0.3, 1.0, 1.0],
                [0.0, 0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0, 0.0]
            ]
        }),
    );
    assert_eq!(speak_res["accepted"], true);

    for _ in 0..8 {
        h.step_one();
    }
    let ins = h.query("inspect", json!({"actor": "actor_19"}));
    assert_eq!(ins["available"], true);
    assert_eq!(ins["status"], 0);
    assert_eq!(ins["clip"], 1);
    assert!(ins["mouth"][0].as_f64().unwrap() > 0.2);

    // Reset clears legacy track
    assert_eq!(
        h.command("reset", json!({"actor": "actor_19"}))["accepted"],
        true
    );
    assert_eq!(h.query("inspect", json!({"actor": "actor_19"}))["available"], false);
}

// ============================================================================
// 3. Rig / Posture IK, Foot Planting, Digits, Springs & PoseProvider
// ============================================================================

#[test]
fn rig_posture_ik_foot_planting_digits_and_pose_provider() {
    let mut proj = base_project(true);
    proj.game.plugin_configs.insert(
        PLUGIN_ID.into(),
        json!({"enabled": true, "publishPoses": true, "writePresentation": true}),
    );
    let rig = test_rig_component();
    proj.scene.entities.push(entity_with_plugin_data(
        "bipedRig",
        [0.0; 3],
        vec![("Rig", serde_json::to_value(&rig).unwrap())],
    ));
    let posture = PostureComponent {
        rig: Some("bipedRig".into()),
        plant_mask: 1, // plant support leg slot 0 on flat ground
        ..PostureComponent::default()
    };
    proj.scene.entities.push(entity_with_plugin_data(
        "hero",
        [2.0, 0.0, 3.0],
        vec![("Posture", serde_json::to_value(&posture).unwrap())],
    ));

    let mut h = SimHarness::new(&proj);

    // PoseProvider works immediately after init (bind pose at [2, 0, 3])
    let provider = AnimationPlugin.pose_provider(h.state.as_ref()).unwrap();
    let hip_m0 = provider.joint_world_matrix("hero", 0).unwrap();
    assert!((hip_m0.w_axis.x - 2.0).abs() < 1e-4);
    assert!((hip_m0.w_axis.y - 0.90).abs() < 1e-4);
    assert!((hip_m0.w_axis.z - 3.0).abs() < 1e-4);
    // An actor's height counts from the ground below it.
    let mut high = proj.clone();
    high.game.terrain.as_mut().unwrap().elevation = 4.0;
    let high = SimHarness::new(&high);
    let hip = high.anim().joint_world_matrix("hero", 0).unwrap();
    assert!((hip.w_axis.y - 4.90).abs() < 1e-4);

    // Issue palm reach (slot 1) + finger grip
    let reach = h.command(
        "reach",
        json!({
            "actor": "hero",
            "id": 7,
            "slot": 1,
            "space": 1,
            "point": [0.38, 1.15, 0.25],
            "orientation": [0.0, 0.0, 0.0, 1.0],
            "weight": 1.0,
            "tolerance": 0.03,
            "fadeTicks": 2,
            "releaseTicks": 3
        }),
    );
    assert_eq!(reach["accepted"], true);
    let grip = h.command(
        "grip",
        json!({"actor": "hero", "id": 7, "name": 1, "fingers": [0.9, 0.8, 0.7, 0.6], "thumb": 0.85}),
    );
    assert_eq!(grip["accepted"], true);

    for _ in 0..8 {
        h.step_one();
    }

    // Palm constraint converged within tolerance
    let c1 = h.query("constraint", json!({"actor": "hero", "slot": 1}));
    assert_eq!(c1["found"], true);
    assert_eq!(c1["converged"], true);
    assert!(c1["error"].as_f64().unwrap() <= 0.03);

    // Support foot (slot 0) planted onto flat ground y=0
    let c0 = h.query("constraint", json!({"actor": "hero", "slot": 0}));
    assert_eq!(c0["found"], true);
    assert!(c0["achieved"][1].as_f64().unwrap().abs() < 0.03);

    // Digit joint 8 rotated from identity by finger curl
    let j8 = h.query("joint", json!({"actor": "hero", "index": 8}));
    assert_eq!(j8["found"], true);
    assert!(j8["rotation"][3].as_f64().unwrap() < 0.99);

    // PoseProvider reflects solved wrist world position
    let provider = AnimationPlugin.pose_provider(h.state.as_ref()).unwrap();
    let wrist_m = provider.joint_world_matrix("hero", 7).unwrap();
    assert!((wrist_m.w_axis.x - 2.38).abs() < 0.15);
    assert!((wrist_m.w_axis.z - 3.25).abs() < 0.15);

    // writePresentation populated Presentation.animation.ik
    let pres_anim = h.poses["hero"].animation.as_ref().unwrap();
    assert!(!pres_anim.ik.is_empty());

    // Release palm reach smoothly
    assert_eq!(
        h.command("release", json!({"actor": "hero", "id": 7, "fadeTicks": 2}))["accepted"],
        true
    );
    for _ in 0..4 {
        h.step_one();
    }
    assert_eq!(h.query("constraint", json!({"actor": "hero", "slot": 1}))["found"], false);
}

// ============================================================================
// 4. Motion Matching (Library, ContactIndex, Mover, MotionDetails, Follower, Warp)
// ============================================================================

#[test]
fn paged_motion_matching_follower_clocks_and_warp() {
    let mut proj = base_project(true);
    let (lib, ci, pages) = test_paged_library();
    proj.scene.entities.push(entity_with_plugin_data(
        "locoLib",
        [0.0; 3],
        vec![
            ("Library", serde_json::to_value(&lib).unwrap()),
            ("ContactIndex", serde_json::to_value(&ci).unwrap()),
        ],
    ));
    for (pid, pcomp) in pages {
        proj.scene.entities.push(entity_with_plugin_data(
            &pid,
            [0.0; 3],
            vec![("MotionPage", serde_json::to_value(&pcomp).unwrap())],
        ));
    }
    let mover = MoverComponent {
        library: Some("locoLib".into()),
        input: [
            [0.0, 0.0, 0.0, 1.0],
            [0.0; 4],
            [0.0; 4],
            [1.0, 1.0, 0.0, 0.0],
            [2.0, 4.0, 0.18, 0.0],
            [0.0; 4],
        ],
        ..MoverComponent::default()
    };
    let warp = WarpComponent {
        point: [0.0, 0.0, 2.0],
        heading: [0.0, 1.0],
        window: [1.0, 20.0, 1.4, 1.0],
        bounds: [4.0, 4.0, 1.5, 0.05],
        ..WarpComponent::default()
    };
    proj.scene.entities.push(entity_with_plugin_data(
        "leader",
        [0.0, 0.0, 0.0],
        vec![
            ("Mover", serde_json::to_value(&mover).unwrap()),
            ("MotionDetails", serde_json::to_value(MotionDetailsComponent::default()).unwrap()),
            ("Warp", serde_json::to_value(&warp).unwrap()),
        ],
    ));
    proj.scene.entities.push(entity_with_plugin_data(
        "wingman",
        [1.5, 0.0, 0.0],
        vec![(
            "Follower",
            serde_json::to_value(FollowerComponent {
                leader: Some("leader".into()),
                phase: 0.5,
                ..FollowerComponent::default()
            })
            .unwrap(),
        )],
    ));

    let mut h = SimHarness::new(&proj);
    h.step_one();
    assert_eq!(h.query("match", json!({"actor": "leader"}))["state"][0][0], 1.0);

    // Switch intent to walking speed 1.4 m/s
    let ok = h.command(
        "intent",
        json!({
            "actor": "leader",
            "input": [
                [0.0, 1.4, 0.0, 1.0],
                [0.0, 0.28, 0.0, 0.56],
                [0.0, 0.98, 1.0, 0.0],
                [1.0, 2.0, 0.0, 0.0],
                [2.0, 4.0, 0.18, 0.0],
                [0.0, 0.0, 0.0, 0.0]
            ]
        }),
    );
    assert_eq!(ok["accepted"], true);
    h.step_one();
    h.step_one();

    let m = h.query("match", json!({"actor": "leader"}));
    assert_eq!(m["found"], true);
    assert_eq!(m["state"][0][0], 2.0); // switched to walk clip 2

    let clocks = h.query("clocks", json!({"actors": ["leader", "wingman"]}));
    assert_eq!(clocks["bindings"], 3);
    assert_eq!(clocks["clock"][0][0], 2.0);
    assert_eq!(clocks["clock"][1][0], 2.0);
    // Warp is active and steering toward +Z
    let w = &h.anim().warps["leader"];
    assert!(w.active);
    assert!(w.requested[2] > 0.0);
}

// ============================================================================
// 5. Spatial Budgeted Gaze (AttentionPlan, Shared Styles, Pairs, HeadingHistory)
// ============================================================================

#[test]
fn attention_plan_shared_styles_pairs_and_pose_provider_update() {
    let mut proj = base_project(true);
    let rig = test_rig_component();
    proj.scene.entities.push(entity_with_plugin_data(
        "gazeRig",
        [0.0; 3],
        vec![("Rig", serde_json::to_value(&rig).unwrap())],
    ));

    let style = AttentionStyleComponent {
        placement: [1, 0, 1, 2], // node=1 (spine), tip=2
        point: [3.0, 1.4, 2.0],
        limits: [0.8, 0.4],
        response: [12.0, 3.0],
        noise: 0.01,
        weight: 1.0,
        ..AttentionStyleComponent::default()
    };
    proj.scene.entities.push(entity_with_plugin_data(
        "styleA",
        [0.0; 3],
        vec![("AttentionStyle", serde_json::to_value(&style).unwrap())],
    ));

    let plan = AttentionPlanComponent {
        point: [0.0, 1.4, 0.0],
        keep: vec![Some("a0".into())],
        pairs: vec![Some("a0".into()), Some("a1".into())],
        slots: 2,
        changes: 2,
        interval: 6,
        fade: 4,
        margin: 0.5,
        radius: 10.0,
        heading_history: true,
        ..AttentionPlanComponent::default()
    };
    let member = AttentionMemberComponent {
        style: Some("styleA".into()),
        cadence: 1,
        capture: true,
    };

    for (idx, (name, x)) in [("a0", 0.5), ("a1", 8.0), ("a2", 1.0)].into_iter().enumerate() {
        let mut comps = vec![
            (
                "Posture",
                serde_json::to_value(PostureComponent {
                    rig: Some("gazeRig".into()),
                    plant_mask: 0,
                    ..PostureComponent::default()
                })
                .unwrap(),
            ),
            ("AttentionMember", serde_json::to_value(&member).unwrap()),
        ];
        if idx == 0 {
            comps.push(("AttentionPlan", serde_json::to_value(&plan).unwrap()));
        }
        proj.scene
            .entities
            .push(entity_with_plugin_data(name, [x, 0.0, 0.0], comps));
    }

    let mut h = SimHarness::new(&proj);
    for _ in 0..8 {
        h.step_one();
    }

    // Because interval=6 and we stepped 8 ticks, epoch advanced to 2;
    // because a0 is reserved AND paired with a1, both a0 and a1 occupy the 2 slots despite a2 being closer!
    let active_plan = &h.anim().attention_plans["a0"];
    assert_eq!(active_plan.epoch, 2);
    assert!(active_plan.active.iter().any(|x| x.as_deref() == Some("a0")));
    assert!(active_plan.active.iter().any(|x| x.as_deref() == Some("a1")));

    // Gaze filter updated a0's yaw toward target [3, 1.4, 2]
    let gs = h.query("gazeState", json!({"actor": "a0"}));
    assert_eq!(gs["found"], true);
    assert_eq!(gs["shared"], true);
    assert!(gs["motion"][0].as_f64().unwrap().abs() > 0.05);

    // Individual mode also works cleanly
    let mut proj2 = base_project(true);
    proj2.scene.entities.push(entity_with_plugin_data(
        "solo",
        [0.0, 0.0, 0.0],
        vec![(
            "Attention",
            serde_json::to_value(AttentionComponent {
                placement: [1, 0, 0, 1],
                point: [2.0, 1.0, 2.0],
                cadence: 1,
                capture: true,
                weight: 1.0,
                ..AttentionComponent::default()
            })
            .unwrap(),
        )],
    ));
    let mut h2 = SimHarness::new(&proj2);
    for _ in 0..6 {
        h2.step_one();
    }
    let gs2 = h2.query("gazeState", json!({"actor": "solo"}));
    assert_eq!(gs2["found"], true);
    assert_eq!(gs2["shared"], false);
    assert!(gs2["motion"][0].as_f64().unwrap().abs() > 0.05);
}

// ============================================================================
// 6. Physical Puppet + Drive Actuation, Projection & Floor-Clearance Recovery
// ============================================================================

#[test]
fn physical_puppet_ragdoll_cone_projection_and_recovery() {
    let mut proj = base_project(true);
    let rig = test_rig_component();
    proj.scene.entities.push(entity_with_plugin_data(
        "physRig",
        [0.0; 3],
        vec![("Rig", serde_json::to_value(&rig).unwrap())],
    ));
    let bodies = vec![Some("pelvisBody".into()), Some("spineBody".into())];
    let puppet = PuppetComponent {
        count: 2,
        root: 0,
        bodies,
        axis: [0.0, 0.0, 1.0],
        clearance: [0.25, 0.4, 0.9],
        world_mask: 1, // world/terrain layer only; ragdoll bodies live on layer 2
        recovery_clips: [11, 12],
        ..PuppetComponent::default()
    };
    proj.scene.entities.push(entity_with_plugin_data(
        "ragdoll",
        [0.0, 0.0, 0.0],
        vec![
            (
                "Posture",
                serde_json::to_value(PostureComponent {
                    rig: Some("physRig".into()),
                    ..PostureComponent::default()
                })
                .unwrap(),
            ),
            ("Puppet", serde_json::to_value(&puppet).unwrap()),
        ],
    ));
    proj.scene.entities.push(entity_with_plugin_data(
        "pelvisBody",
        [0.0, 0.9, 0.0],
        vec![(
            "Drive",
            serde_json::to_value(DriveComponent {
                puppet: Some("ragdoll".into()),
                joint: 0,
                ..DriveComponent::default()
            })
            .unwrap(),
        )],
    ));
    proj.scene.entities.push(entity_with_plugin_data(
        "spineBody",
        [0.0, 1.1, 0.0],
        vec![(
            "Drive",
            serde_json::to_value(DriveComponent {
                puppet: Some("ragdoll".into()),
                relative_to: Some("pelvisBody".into()),
                joint: 1,
                cone: [0.6, 40.0, 6.0, 100.0],
                ..DriveComponent::default()
            })
            .unwrap(),
        )],
    ));

    let mut h = SimHarness::new(&proj);
    let dyn_body = Rigid {
        kind: BodyKind::Dynamic,
        shape: Collider::Sphere { radius: 0.2 },
        mass: 10.0,
        layer: 2,
        ..Rigid::default()
    };
    h.physics
        .insert("pelvisBody", &dyn_body, [0.0, 0.9, 0.0], [0.0, 0.0, 0.0, 1.0])
        .unwrap();
    h.physics
        .insert("spineBody", &dyn_body, [0.0, 1.1, 0.0], [0.0, 0.0, 0.0, 1.0])
        .unwrap();

    // Prime one kinematic tick then enter full ragdoll (mask = 0b11, strength = 1.0)
    h.step_one();
    let enter = h.command(
        "physical",
        json!({
            "actor": "ragdoll",
            "mask": 3,
            "strength": 1.0,
            "ticks": 2,
            "linear": [1.5, 0.0, 0.0],
            "angular": [0.0, 0.2, 0.0]
        }),
    );
    assert_eq!(enter["accepted"], true);
    for _ in 0..5 {
        h.step_one();
    }
    let st = h.query("physicalState", json!({"actor": "ragdoll"}));
    assert_eq!(st["mode"], 2);
    assert_eq!(st["owner"], 1);

    // Trigger recovery -> raycast hits flat ground y=0 -> transitions to mode 4 then 0
    let rec = h.command("recover", json!({"actor": "ragdoll", "ticks": 3}));
    assert_eq!(rec["accepted"], true);
    h.step_one();
    let st_rec = h.query("physicalState", json!({"actor": "ragdoll"}));
    assert_eq!(st_rec["blocked"], 0);
    assert!(st_rec["clip"] == 11 || st_rec["clip"] == 12);
    for _ in 0..5 {
        h.step_one();
    }
    assert_eq!(h.query("physicalState", json!({"actor": "ragdoll"}))["mode"], 0);
}

// ============================================================================
// 7. Ensemble + Role Choreography & Dialogue + SpeechPage + PoseInput + Attachments
// ============================================================================

#[test]
fn ensemble_choreography_and_dialogue_voice_and_bindings() {
    let mut proj = base_project(true);
    // Ensemble of 2 actors
    let mut ens = EnsembleComponent {
        count: 2,
        duration: 20,
        speed: 1.0,
        people: vec![Some("alice".into()), Some("bob".into())],
        anchors: vec![Some("alice".into()), Some("alice".into())],
        offsets: vec![[0.0; 4], [0.0, 0.0, 1.0, 0.0]],
        clips: vec![101, 102],
        seconds: vec![1.0, 1.0],
        windows: vec![[0.0, 20.0, 2.0, 2.0], [0.0, 20.0, 2.0, 2.0]],
        limits: [5.0, 3.14, 0.0, 0.0],
        ..EnsembleComponent::default()
    };
    ens.markers.push([3.0, 1.0, 3.0, 0.0]); // marker at cursor=3 for both actors

    // Speech page + Utterance (quality 2)
    let mut frames = vec![[0.0; 4]; 256];
    for f in 0..64 {
        frames[f * 4] = [0.8, 0.2, 0.1, 0.0]; // jaw=0.8
        frames[f * 4 + 2] = [0.8, 0.9, 1.0, f as f32 / 60.0];
    }
    let utt = UtteranceComponent {
        pages: vec![Some("sp0".into())],
        size: 64,
        fps: 60,
        quality: 2,
        track: 42,
    };
    let dlg = DialogueComponent {
        line: Some("utt0".into()),
        requested: 2,
        allowed: 7,
        channels: 15,
        ..DialogueComponent::default()
    };

    let rig = test_rig_component();
    proj.scene.entities.push(entity_with_plugin_data(
        "sharedRig",
        [0.0; 3],
        vec![("Rig", serde_json::to_value(&rig).unwrap())],
    ));
    proj.scene.entities.push(entity_with_plugin_data(
        "sp0",
        [0.0; 3],
        vec![("SpeechPage", serde_json::to_value(SpeechPageComponent { frames }).unwrap())],
    ));
    proj.scene.entities.push(entity_with_plugin_data(
        "utt0",
        [0.0; 3],
        vec![("Utterance", serde_json::to_value(&utt).unwrap())],
    ));
    proj.scene.entities.push(entity_with_plugin_data(
        "duet",
        [0.0; 3],
        vec![("Ensemble", serde_json::to_value(&ens).unwrap())],
    ));
    proj.scene.entities.push(entity_with_plugin_data(
        "alice",
        [0.0, 0.0, 0.0],
        vec![
            (
                "Role",
                serde_json::to_value(RoleComponent {
                    group: Some("duet".into()),
                    ..RoleComponent::default()
                })
                .unwrap(),
            ),
            ("Dialogue", serde_json::to_value(&dlg).unwrap()),
            (
                "Posture",
                serde_json::to_value(PostureComponent {
                    rig: Some("sharedRig".into()),
                    ..PostureComponent::default()
                })
                .unwrap(),
            ),
            (
                "PoseInput",
                serde_json::to_value(PoseInputComponent {
                    source: Some("alice".into()),
                    nodes: (0..10).collect(),
                    feed: true,
                    stage: 1,
                    weights: vec![1.0; 10],
                    capture: true,
                    ..PoseInputComponent::default()
                })
                .unwrap(),
            ),
        ],
    ));
    proj.scene.entities.push(entity_with_plugin_data(
        "bob",
        [0.0, 0.0, 1.0],
        vec![
            (
                "Role",
                serde_json::to_value(RoleComponent {
                    group: Some("duet".into()),
                    ..RoleComponent::default()
                })
                .unwrap(),
            ),
            (
                "Attachments",
                serde_json::to_value(AttachmentsComponent {
                    source: Some("alice".into()),
                    role: true,
                    mask: 1,
                    nodes: vec![7],
                    ..AttachmentsComponent::default()
                })
                .unwrap(),
            ),
        ],
    ));

    let mut h = SimHarness::new(&proj);
    // Start ensemble occurrence 1
    assert_eq!(
        h.command("enter", json!({"group": "duet", "occurrence": 1}))["accepted"],
        true
    );
    // Direct bilabial seal override on dialogue mouth channel
    assert_eq!(
        h.command(
            "direct",
            json!({"actor": "alice", "channel": 0, "value": [0.0, 0.0, 0.0, 1.0], "mask": 8, "ticks": 4, "fadeTicks": 2})
        )["accepted"],
        true
    );
    for _ in 0..5 {
        h.step_one();
    }

    // Ensemble marker raised & phase progressed
    let ph = h.query("phase", json!({"group": "duet"}));
    assert_eq!(ph["playing"], true);
    assert_eq!(ph["events"], 2); // fired for both alice & bob

    // Retime & interrupt
    assert_eq!(
        h.command("retime", json!({"group": "duet", "occurrence": 1, "speed": 2.0}))["accepted"],
        true
    );
    assert_eq!(
        h.command("interrupt", json!({"group": "duet", "occurrence": 1}))["accepted"],
        true
    );
    for _ in 0..5 {
        h.step_one();
    }
    assert_eq!(h.query("phase", json!({"group": "duet"}))["status"], 4);

    // Dialogue face & compact presentation queries
    let face = h.query("face", json!({"actor": "alice"}));
    assert_eq!(face["found"], true);
    assert_eq!(face["delivered"], 2);
    assert_eq!(face["active"], true);

    let pres = h.query("presentation", json!({"actor": "alice"}));
    assert_eq!(pres["speaking"], true);
    assert_eq!(pres["written"], 10);

    // sampleBone & PoseInput capture
    let bone = h.query("sampleBone", json!({"actor": "alice", "node": 7}));
    assert_eq!(bone["found"], true);
    assert_eq!(h.anim().pose_inputs["alice"].final_pose.len(), 10);
    assert_eq!(h.anim().attachments["bob"].status, 1);
}

/// Planted feet, reaches, gazes, warps, groups and ragdolls stay where they are when the origin of
/// a streamed world moves.
#[test]
fn poses_keep_their_place_when_the_frame_origin_moves() {
    poses_in_a_moving_frame(true);
    poses_in_a_moving_frame(false);
}

/// Gazes are planned for a group or set for each actor; a world has one kind of them.
fn poses_in_a_moving_frame(planned: bool) {
    let source = r#"function step(f) {
        const v = f.plugin("character-animation"), o = f.level.stream.origin.map(c => c * 64)
        const fixed = p => [p[0] + o[0], p[1], p[2] + o[2]]
        if (f.tick === 5) {
            v.reach("hold", { actor: "hero", id: 7, slot: 1, space: 0, point: [2.38 - o[0], 1.15, 3.25 - o[2]], orientation: [0, 0, 0, 1],
                weight: 1, tolerance: 0.03, fadeTicks: 2, releaseTicks: 3 })
            v.intent("walk", { actor: "leader", input: [[0, 1.4, 0, 1], [0, 0.28, 0, 0.56], [0, 0.98, 1, 0], [1, 2, 0, 0], [2, 4, 0.18, 0], [0, 0, 0, 0]] })
        }
        if (f.tick === 40) v.enter("dance", { group: "duet", occurrence: 1 })
        if (f.tick === 44) v.physical("fall", { actor: "ragdoll", mask: 3, strength: 1, ticks: 2, linear: [1.5, 0, 0], angular: [0, 0.2, 0] })
        if (f.tick === 110) v.recover("rise", { actor: "ragdoll", ticks: 6 })
        const held = v.constraint({ actor: "hero", slot: 1 }), foot = v.constraint({ actor: "hero", slot: 0 })
        const { mode, blocked, clip } = v.physicalState({ actor: "ragdoll" })
        return { state: {
            held: f.tick > 8 ? [fixed(held.achieved), held.error, held.converged] : [], foot: f.tick > 8 ? [fixed(foot.achieved), foot.error] : [],
            fall: [mode, blocked, clip], gaze: (f.actors.solo ? ["solo"] : ["a0", "a1"]).map(actor => v.gazeState({ actor }).motion), phase: v.phase({ group: "duet" }), match: v.match({ actor: "leader" }).state,
        } }
    }
    return { step }"#;
    let mut proj = base_project(true);
    proj.game.plugin_configs.insert(
        PLUGIN_ID.into(),
        json!({"enabled": true, "publishPoses": true, "writePresentation": true}),
    );
    let mut add = |id: &str, pos: [f32; 3], parts: Vec<(&str, Value)>| proj.scene.entities.push(entity_with_plugin_data(id, pos, parts));
    let posture = |plant_mask: u32| {
        json!(PostureComponent { rig: Some("rig".into()), plant_mask, ..PostureComponent::default() })
    };
    add("rig", [0.0; 3], vec![("Rig", json!(test_rig_component()))]);
    add("hero", [2.0, 0.0, 3.0], vec![("Posture", posture(1))]);

    let (lib, contacts, pages) = test_paged_library();
    add("locoLib", [0.0; 3], vec![("Library", json!(lib)), ("ContactIndex", json!(contacts))]);
    for (id, page) in pages {
        add(&id, [0.0; 3], vec![("MotionPage", json!(page))]);
    }
    let mover = MoverComponent {
        library: Some("locoLib".into()),
        input: [[0.0, 0.0, 0.0, 1.0], [0.0; 4], [0.0; 4], [1.0, 1.0, 0.0, 0.0], [2.0, 4.0, 0.18, 0.0], [0.0; 4]],
        ..MoverComponent::default()
    };
    let warp = WarpComponent {
        point: [-4.0, 0.0, 2.0],
        heading: [0.0, 1.0],
        window: [1.0, 170.0, 1.4, 1.0],
        bounds: [4.0, 4.0, 1.5, 0.05],
        ..WarpComponent::default()
    };
    add("leader", [-4.0, 0.0, 0.0], vec![("Mover", json!(mover)), ("MotionDetails", json!(MotionDetailsComponent::default())), ("Warp", json!(warp))]);

    if planned {
    let style = AttentionStyleComponent {
        placement: [1, 0, 1, 2],
        point: [3.0, 1.4, 2.0],
        limits: [0.8, 0.4],
        response: [12.0, 3.0],
        weight: 1.0,
        ..AttentionStyleComponent::default()
    };
    add("style", [0.0; 3], vec![("AttentionStyle", json!(style))]);
    let plan = AttentionPlanComponent {
        point: [0.0, 1.4, 0.0],
        slots: 2,
        changes: 2,
        interval: 6,
        fade: 4,
        margin: 0.5,
        radius: 10.0,
        heading_history: true,
        ..AttentionPlanComponent::default()
    };
    let member = json!(AttentionMemberComponent { style: Some("style".into()), cadence: 1, capture: true });
    add("a0", [0.5, 0.0, -3.0], vec![("Posture", posture(0)), ("AttentionMember", member.clone()), ("AttentionPlan", json!(plan))]);
    add("a1", [6.0, 0.0, -3.0], vec![("Posture", posture(0)), ("AttentionMember", member)]);
    } else {
    let gaze = AttentionComponent { placement: [1, 0, 0, 1], point: [2.0, 1.0, 2.0], cadence: 1, capture: true, weight: 1.0, ..AttentionComponent::default() };
    add("solo", [0.0, 0.0, 6.0], vec![("Attention", json!(gaze))]);
    }

    let duet = EnsembleComponent {
        count: 2,
        duration: 120,
        speed: 1.0,
        people: vec![Some("alice".into()), Some("bob".into())],
        anchors: vec![Some("alice".into()), Some("alice".into())],
        offsets: vec![[0.0; 4], [0.0, 0.0, 1.0, 0.0]],
        clips: vec![101, 102],
        seconds: vec![1.0, 1.0],
        windows: vec![[0.0, 120.0, 2.0, 2.0], [0.0, 120.0, 2.0, 2.0]],
        limits: [5.0, 3.14, 0.0, 0.0],
        ..EnsembleComponent::default()
    };
    add("duet", [0.0; 3], vec![("Ensemble", json!(duet))]);
    let role = json!(RoleComponent { group: Some("duet".into()), ..RoleComponent::default() });
    let input = PoseInputComponent {
        source: Some("alice".into()),
        nodes: (0..10).collect(),
        feed: true,
        stage: 1,
        weights: vec![1.0; 10],
        capture: true,
        ..PoseInputComponent::default()
    };
    add("alice", [8.0, 0.0, 0.0], vec![("Role", role.clone()), ("Posture", posture(0)), ("PoseInput", json!(input))]);
    let attached = AttachmentsComponent { source: Some("alice".into()), role: true, mask: 1, nodes: vec![7], ..AttachmentsComponent::default() };
    add("bob", [8.0, 0.0, 1.0], vec![("Role", role), ("Attachments", json!(attached))]);

    let bodies = vec![Some("pelvis".into()), Some("chest".into())];
    let puppet = PuppetComponent { count: 2, bodies, clearance: [0.25, 0.4, 0.9], recovery_clips: [11, 12], ..PuppetComponent::default() };
    add("ragdoll", [12.0, 0.0, 0.0], vec![("Posture", posture(0)), ("Puppet", json!(puppet))]);
    let drive = |joint: u32, relative_to: Option<String>| json!(DriveComponent { puppet: Some("ragdoll".into()), relative_to, joint, ..DriveComponent::default() });
    add("pelvis", [12.0, 0.9, 0.0], vec![("Drive", drive(0, None))]);
    add("chest", [12.0, 1.1, 0.0], vec![("Drive", drive(1, Some("pelvis".into())))]);
    for entity in proj.scene.entities.iter_mut().filter(|e| ["pelvis", "chest"].contains(&e.id.as_str())) {
        entity.components.body = Some(Rigid { kind: BodyKind::Dynamic, shape: Collider::Sphere { radius: 0.2 }, mass: 10.0, layer: 2, ..Rigid::default() });
    }
    let mut registry = PluginRegistry::new();
    registry.register(AnimationPlugin).unwrap();
    world::fixtures::streamed(proj, source, registry, 130, |run| {
        let state = run.plugin_state("character-animation").unwrap().as_any().downcast_ref::<AnimationState>().unwrap();
        let row = |r: &[f32; 4]| [r[0], r[1], r[2]];
        let mut places: Vec<_> = state.warps.values().flat_map(|w| [w.origin, w.point]).collect();
        places.extend(state.attention_plans.values().flat_map(|p| [p.focus, p.point]));
        places.extend(state.attention_styles.values().map(|s| s.point));
        places.extend(state.attentions.values().flat_map(|g| [g.incoming, g.solved, g.point]));
        places.extend(state.attention_roster.rows.values().flat_map(|g| [g.incoming, g.solved]));
        places.extend(state.drives.values().flat_map(|d| [d.animated, d.solved]));
        places.extend(state.roles.values().map(|r| r.goal));
        for body in state.body_room.actors.values() {
            places.push(body.root);
            places.extend(body.goals.iter().filter(|g| g.id != 0).flat_map(|g| [g.endpoint, g.achieved, g.point]));
        }
        places.extend(state.pose_inputs.values().flat_map(|i| i.current.iter().chain(&i.prior)).map(row));
        places.extend(state.pose_cache.values().flat_map(|c| &c.current).map(|joint| joint.w_axis.truncate().to_array()));
        places
    });
}

// ============================================================================
// 8. Canonical Binary `PEAN` v1 Snapshot / Restore, Bit-Exact Replay & `carry()`
// ============================================================================

#[test]
fn binary_snapshot_restore_bit_exact_replay_and_carry() {
    let mut proj = base_project(true);
    let rig = test_rig_component();
    let bank = test_motion_bank();
    proj.scene.entities.push(entity_with_plugin_data(
        "rigA",
        [0.0; 3],
        vec![("Rig", serde_json::to_value(&rig).unwrap())],
    ));
    proj.scene.entities.push(entity_with_plugin_data(
        "bankA",
        [0.0; 3],
        vec![("MotionBank", serde_json::to_value(&bank).unwrap())],
    ));
    proj.scene.entities.push(entity_with_plugin_data(
        "runner",
        [1.0, 0.0, -2.0],
        vec![
            (
                "Posture",
                serde_json::to_value(PostureComponent {
                    rig: Some("rigA".into()),
                    plant_mask: 1,
                    ..PostureComponent::default()
                })
                .unwrap(),
            ),
            (
                "Performer",
                serde_json::to_value(PerformerComponent {
                    bank: Some("bankA".into()),
                    velocity: [-0.0, 1.4], // contains -0.0 to test canonical normalization
                    ..PerformerComponent::default()
                })
                .unwrap(),
            ),
        ],
    ));

    let mut h1 = SimHarness::new(&proj);
    h1.command(
        "reach",
        json!({"actor": "runner", "id": 1, "slot": 1, "space": 1, "point": [0.35, 1.1, 0.25], "fadeTicks": 2}),
    );
    for _ in 0..6 {
        h1.step_one();
    }

    let snap = h1.state.snapshot();
    assert_eq!(&snap[..4], b"PEAN");
    assert_eq!(u32::from_le_bytes(snap[4..8].try_into().unwrap()), 1);

    // Reject corrupted magic, truncated data, and trailing bytes
    let mut bad_magic = snap.clone();
    bad_magic[0] = b'X';
    let mut probe = AnimationState::default();
    assert!(probe.restore(&bad_magic).is_err());
    assert!(probe.restore(&snap[..snap.len() - 4]).is_err());
    let mut trailing = snap.clone();
    trailing.push(0);
    assert!(probe.restore(&trailing).is_err());

    // Restore into fresh harness and verify bit-exact replay over 8 more ticks
    let mut h2 = SimHarness::new(&proj);
    h2.state.restore(&snap).unwrap();
    h2.tick = h1.tick;
    assert_eq!(h1.state.snapshot(), h2.state.snapshot());
    assert_eq!(
        AnimationPlugin
            .pose_provider(h1.state.as_ref())
            .unwrap()
            .joint_world_matrix("runner", 7),
        AnimationPlugin
            .pose_provider(h2.state.as_ref())
            .unwrap()
            .joint_world_matrix("runner", 7)
    );
    for _ in 0..8 {
        h1.step_one();
        h2.step_one();
    }
    assert_eq!(h1.state.snapshot(), h2.state.snapshot());
    assert_eq!(h1.state.digest(), h2.state.digest());

    // Test carry() transfers carried actor components & runtime state
    let empty_proj = base_project(true);
    let mut next_state = AnimationState::from_project(&empty_proj, AnimationConfig::default(), 7).unwrap();
    let mut carry = world::levels::Carry::default();
    carry.entities.insert("runner".into());
    AnimationPlugin
        .carry(h1.state.as_ref(), &mut next_state, &carry)
        .unwrap();
    assert!(next_state.postures.contains_key("runner"));
    assert!(next_state.performers.contains_key("runner"));
    assert!(next_state.legacy_tracks.contains_key("runner"));
    assert!(next_state.body_room.actors.contains_key("runner"));
    assert!(next_state.joint_world_matrix("runner", 7).is_some());
}

// ============================================================================
// 8b. Lifted Caps Verification (120-joint rig, 16-actor ensemble, 32-body puppet)
// ============================================================================

#[test]
fn lifted_caps_120_joint_rig_validates_solves_and_snapshots() {
    let mut proj = base_project(true);
    let n = 120usize;
    let mut bind = vec![[0.0f32; 4]; n];
    bind[0] = [0.0, 0.9, 0.0, 0.0];
    bind[1] = [0.0, 1.1, 0.0, 1.0];
    for j in 2..90 {
        bind[j] = [0.0, 1.1 + (j - 1) as f32 * 0.01, 0.0, j as f32];
    }
    // 2-link arm chain on joints 90 -> 91 -> 92 (all > 64) + finger digit on joint 93.
    bind[90] = [0.2, 1.4, 0.0, 2.0];
    bind[91] = [0.5, 1.4, 0.0, 91.0];
    bind[92] = [0.8, 1.4, 0.0, 92.0];
    bind[93] = [0.9, 1.4, 0.0, 93.0];
    // Secondary spring chain ending at joint 119.
    bind[94] = [-0.2, 1.4, 0.0, 2.0];
    for j in 95..n {
        bind[j] = [-0.2, 1.4 - (j - 94) as f32 * 0.02, 0.0, j as f32];
    }
    let rig = RigComponent {
        version: 1,
        joints: n as u32,
        count: 1,
        spine: 1,
        bind,
        frame: vec![[0.0, 0.0, 0.0, 1.0]; n],
        limits: vec![[0.0, 0.0, -1.0, 0.62]; n],
        axis: vec![[1.0, 0.0, 0.0, 0.025]; n],
        chains: vec![[90.0, 91.0, 92.0, 2.0]],
        poles: vec![[0.0, 0.0, -1.0, 0.0]],
        tips: vec![[0.05, 0.0, 0.0, 0.01]],
        digits: vec![[94.0, 0.0, 0.0, 1.2]],
        springs: vec![[120.0, 80.0, 8.0, 0.3]],
        colliders: vec![[2.0, 0.12, 0.0, 0.0]],
        mirror: (0..n as u32).collect(),
        control: [0.18, 0.31, 0.2, 0.84],
    };
    proj.scene.entities.push(entity_with_plugin_data(
        "metaRig",
        [0.0; 3],
        vec![("Rig", serde_json::to_value(&rig).unwrap())],
    ));
    proj.scene.entities.push(entity_with_plugin_data(
        "metahuman",
        [0.0; 3],
        vec![(
            "Posture",
            serde_json::to_value(PostureComponent {
                rig: Some("metaRig".into()),
                ..PostureComponent::default()
            })
            .unwrap(),
        )],
    ));

    assert!(
        AnimationPlugin.validate_project(&proj).is_empty(),
        "120-joint rig should validate cleanly"
    );

    let mut h = SimHarness::new(&proj);
    let reach = h.command(
        "reach",
        json!({
            "actor": "metahuman",
            "id": 1,
            "slot": 0,
            "space": 1,
            "point": [0.65, 1.55, 0.25],
            "weight": 1.0,
            "fadeTicks": 2
        }),
    );
    assert_eq!(reach["accepted"], true);
    let grip = h.command(
        "grip",
        json!({"actor": "metahuman", "id": 1, "fingers": [0.8, 0.7, 0.6, 0.5], "thumb": 0.9}),
    );
    assert_eq!(grip["accepted"], true);

    for _ in 0..4 {
        h.step_one();
    }
    let j92 = h.query("joint", json!({"actor": "metahuman", "index": 92}));
    assert_eq!(j92["found"], true);
    let j119 = h.query("joint", json!({"actor": "metahuman", "index": 119}));
    assert_eq!(j119["found"], true);
    assert!(
        AnimationPlugin
            .pose_provider(h.state.as_ref())
            .unwrap()
            .joint_world_matrix("metahuman", 119)
            .is_some()
    );

    let snap = h.state.snapshot();
    let mut restored = AnimationState::default();
    restored.restore(&snap).unwrap();
    assert_eq!(restored.snapshot(), snap);
}

#[test]
fn lifted_caps_16_participant_ensemble_validates_and_steps() {
    let mut proj = base_project(true);
    let count = 16usize;
    let mut people = Vec::with_capacity(count);
    let mut anchors = Vec::with_capacity(count);
    let mut offsets = Vec::with_capacity(count);
    let mut clips = Vec::with_capacity(count);
    let mut seconds = Vec::with_capacity(count);
    let mut windows = Vec::with_capacity(count);
    for i in 0..count {
        let name = format!("dancer_{i}");
        people.push(Some(name.clone()));
        anchors.push(Some("dancer_0".to_string()));
        offsets.push([i as f32 * 0.5, 0.0, 0.0, 0.0]);
        clips.push(100 + i as u32);
        seconds.push(1.0);
        windows.push([0.0, 60.0, 2.0, 2.0]);
        proj.scene.entities.push(entity_with_plugin_data(
            &name,
            [i as f32 * 0.5, 0.0, 0.0],
            vec![(
                "Role",
                serde_json::to_value(RoleComponent {
                    group: Some("troupe".into()),
                    ..RoleComponent::default()
                })
                .unwrap(),
            )],
        ));
    }
    // 40 markers (> old 24 cap and > 32 bitmask width) targeting all 16 participants (mask = 65535).
    let mut markers = Vec::with_capacity(40);
    for j in 0..40usize {
        let at = if j < 2 {
            1.0
        } else if j == 35 {
            2.0
        } else {
            10.0 + j as f32
        };
        markers.push([at, (j + 1) as f32, 65535.0, 0.0]);
    }
    let ens = EnsembleComponent {
        count: count as u32,
        duration: 60,
        speed: 1.0,
        people,
        anchors,
        offsets,
        clips,
        seconds,
        windows,
        markers,
        limits: [16.0, 3.14, 0.0, 0.0],
        ..EnsembleComponent::default()
    };
    proj.scene.entities.push(entity_with_plugin_data(
        "troupe",
        [0.0; 3],
        vec![("Ensemble", serde_json::to_value(&ens).unwrap())],
    ));

    assert!(
        AnimationPlugin.validate_project(&proj).is_empty(),
        "16-participant ensemble with 40 markers should validate cleanly"
    );

    let mut h = SimHarness::new(&proj);
    let entered = h.command("enter", json!({"group": "troupe", "occurrence": 1}));
    assert_eq!(entered["accepted"], true);

    for _ in 0..5 {
        h.step_one();
    }
    let ph = h.query("phase", json!({"group": "troupe"}));
    assert_eq!(ph["playing"], true);
    // Markers 0, 1 (at=1.0) and marker 35 (at=2.0, bit >= 32) each fired once for all 16 actors = 48.
    assert_eq!(ph["events"], 48);
    assert_eq!(ph["participants"].as_array().unwrap().len(), 16);
    assert_eq!(ph["locks"].as_array().unwrap().len(), 16);

    let snap = h.state.snapshot();
    let mut restored = AnimationState::default();
    restored.restore(&snap).unwrap();
    assert_eq!(restored.snapshot(), snap);
}

#[test]
fn lifted_caps_32_body_puppet_validates_and_steps() {
    let mut proj = base_project(true);
    let n = 32usize;
    let mut bind = vec![[0.0f32; 4]; n];
    for j in 0..n {
        bind[j] = [0.0, 0.5 + j as f32 * 0.05, 0.0, j as f32];
    }
    let rig = RigComponent {
        version: 1,
        joints: n as u32,
        count: 0,
        spine: 0,
        bind,
        frame: vec![[0.0, 0.0, 0.0, 1.0]; n],
        limits: vec![[0.0, 0.0, -1.0, 0.62]; n],
        axis: vec![[0.0, 1.0, 0.0, 0.025]; n],
        mirror: (0..n as u32).collect(),
        ..RigComponent::default()
    };
    proj.scene.entities.push(entity_with_plugin_data(
        "ragRig32",
        [0.0; 3],
        vec![("Rig", serde_json::to_value(&rig).unwrap())],
    ));
    let bodies: Vec<Option<String>> = (0..n).map(|i| Some(format!("pbody_{i}"))).collect();
    let puppet = PuppetComponent {
        count: n as u32,
        root: 0,
        bodies,
        axis: [0.0, 0.0, 1.0],
        clearance: [0.25, 0.4, 0.9],
        world_mask: 1,
        recovery_clips: [11, 12],
        ..PuppetComponent::default()
    };
    proj.scene.entities.push(entity_with_plugin_data(
        "ragdoll32",
        [0.0; 3],
        vec![
            (
                "Posture",
                serde_json::to_value(PostureComponent {
                    rig: Some("ragRig32".into()),
                    ..PostureComponent::default()
                })
                .unwrap(),
            ),
            ("Puppet", serde_json::to_value(&puppet).unwrap()),
        ],
    ));
    for i in 0..n {
        proj.scene.entities.push(entity_with_plugin_data(
            &format!("pbody_{i}"),
            [0.0, 0.5 + i as f32 * 0.05, 0.0],
            vec![(
                "Drive",
                serde_json::to_value(DriveComponent {
                    puppet: Some("ragdoll32".into()),
                    joint: i as u32,
                    ..DriveComponent::default()
                })
                .unwrap(),
            )],
        ));
    }

    assert!(
        AnimationPlugin.validate_project(&proj).is_empty(),
        "32-body puppet should validate cleanly"
    );

    let mut h = SimHarness::new(&proj);
    let dyn_body = Rigid {
        kind: BodyKind::Dynamic,
        shape: Collider::Sphere { radius: 0.1 },
        mass: 5.0,
        layer: 2,
        ..Rigid::default()
    };
    for i in 0..n {
        h.physics
            .insert(
                &format!("pbody_{i}"),
                &dyn_body,
                [0.0, 0.5 + i as f32 * 0.05, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            )
            .unwrap();
    }

    h.step_one();
    let enter = h.command(
        "physical",
        json!({
            "actor": "ragdoll32",
            "mask": u32::MAX,
            "strength": 1.0,
            "ticks": 2,
            "linear": [0.5, 0.0, 0.0]
        }),
    );
    assert_eq!(enter["accepted"], true);
    for _ in 0..4 {
        h.step_one();
    }
    let st = h.query("physicalState", json!({"actor": "ragdoll32"}));
    assert_eq!(st["mode"], 2);
    assert_eq!(st["owner"], 1);
    assert_eq!(st["mask"], u32::MAX);

    let rec = h.command("recover", json!({"actor": "ragdoll32", "ticks": 3}));
    assert_eq!(rec["accepted"], true);
    h.step_one();
    assert_eq!(h.query("physicalState", json!({"actor": "ragdoll32"}))["blocked"], 0);
    for _ in 0..5 {
        h.step_one();
    }
    assert_eq!(h.query("physicalState", json!({"actor": "ragdoll32"}))["mode"], 0);

    let snap = h.state.snapshot();
    let mut restored = AnimationState::default();
    restored.restore(&snap).unwrap();
    assert_eq!(restored.snapshot(), snap);
}

// ============================================================================
// 9. Render Plugin Feature Tests (`#[cfg(feature = "render")]`)
// ============================================================================

#[cfg(feature = "render")]
#[test]
fn render_plugin_dormancy_and_zero_gpu_telemetry() {
    use render::plugin::RenderPlugin;

    let dormant = base_project(false);
    assert!(!RenderPlugin::is_active(&AnimationPlugin, &dormant));

    let active = base_project(true);
    assert!(RenderPlugin::is_active(&AnimationPlugin, &active));
    assert_eq!(RenderPlugin::id(&AnimationPlugin), PLUGIN_ID);
    assert!(RenderPlugin::stages(&AnimationPlugin).is_empty());

    let inst = crate::render::AnimationRenderInstance::default();
    assert_eq!(render::plugin::RenderPluginInstance::id(&inst), PLUGIN_ID);
    assert_eq!(
        render::plugin::RenderPluginInstance::report(&inst)["gpuBytes"],
        0
    );
}

// ============================================================================
// 10. Authoring & Cooker Tests (`#[cfg(feature = "author")]`)
// ============================================================================

#[cfg(feature = "author")]
mod author_tests {
    use super::*;
    use crate::author::{apply_animation_edit, inspect_authored_config, run_cook_command};
    use crate::cook::{Files, MAX_DOC, handle, preset};
    use engine::plugin::{AuthorPlugin, CommandRegistry, SchemaRegistry};

    fn run_raw(method: &str, args: Value) -> (Value, BTreeMap<String, Value>) {
        let (report, files) =
            handle(method, &args, &Files::new()).unwrap_or_else(|e| panic!("{method}: {e}"));
        let docs = files
            .into_iter()
            .map(|f| (f.id, serde_json::from_slice(&f.data).unwrap()))
            .collect();
        (report, docs)
    }

    #[test]
    fn cook_presets_are_executable() {
        for name in ["guide", "limb", "dialogue", "cycles", "attention"] {
            let (r, d) = run_raw("create", json!({"preset": name}));
            let (v, files) = run_raw("validate", json!({"source": d["source"]}));
            assert!(files.is_empty());
            assert_eq!(v["sourceSha256"], r["sourceSha256"]);
            let (_, c) = run_raw("compile", json!({"source": d["source"]}));
            assert_eq!(d["source"], c["source"]);
            assert!(!c.contains_key("config"));
            let (_, p) = run_raw("probe", json!({"source": d["source"]}));
            if name == "attention" {
                assert_eq!(p["request"]["apply"], false);
            } else {
                assert!(p["case"]["calls"].is_array());
            }
        }
    }

    #[test]
    fn cook_pairs_use_actor_slots() {
        let mut v = preset("attention").unwrap();
        v["plan"]["pairs"] = json!([["lead", "peer"]]);
        v["plan"]["radius"] = json!(3);
        v["plan"]["headingHistory"] = json!(true);
        assert!(handle("validate", &json!({"source": v}), &Files::new()).is_err());
        v["plan"]["changes"] = json!(2);
        let (report, d) = run_raw("compile", json!({"source": v}));
        assert_eq!(report["pairs"], 1);
        assert_eq!(report["reserved"], 2);
        assert_eq!(report["fadeUpperBound"], 2);
        assert_eq!(d["request"]["apply"], false);
        v["plan"]["keep"] = json!(["lead", "peer"]);
        for invalid in [
            json!([["lead"]]),
            json!([["lead", "absent"]]),
            json!([["peer", "extra"]]),
            json!([["lead", "lead"]]),
            json!([["lead", "peer"], ["lead", "extra"]]),
        ] {
            v["plan"]["pairs"] = invalid;
            assert!(handle("compile", &json!({"source": v}), &Files::new()).is_err());
        }
    }

    #[test]
    fn cook_coherent_rig_and_loads_into_native_sim() {
        let (v, p) = run_raw("compile", json!({"source": preset("guide").unwrap()}));
        assert_eq!(v["jointCount"], 16);
        assert_eq!(v["plantMask"], 3);
        assert_eq!(v["skipped"], json!(["eyes"]));
        assert_eq!(p["profile"]["rig"], p["entities"][0]["components"]["Rig"]);

        // Verify cooked Rig entity deserializes & validates directly into AnimationState!
        let mut proj = base_project(true);
        let cooked_rig = p["entities"][0]["components"]["Rig"].clone();
        proj.scene.entities.push(entity_with_plugin_data(
            "guide",
            [0.0; 3],
            vec![("Rig", cooked_rig)],
        ));
        proj.scene.entities.push(entity_with_plugin_data(
            "actor",
            [0.0; 3],
            vec![("Posture", json!({"rig": "guide", "plantMask": 3}))],
        ));
        let mut h = SimHarness::new(&proj);
        h.step_one();
        assert_eq!(h.anim().rigs["guide"].joints, 16);
        assert!(AnimationPlugin.pose_provider(h.state.as_ref()).unwrap().joint_world_matrix("actor", 15).is_some());

        let mut broken = preset("limb").unwrap();
        broken["joints"][0]["parent"] = json!("tip");
        let r = handle("validate", &json!({"source": broken}), &Files::new());
        assert!(r.err().unwrap().contains("cyclic"));
    }

    #[test]
    fn cook_closure_survives_coarticulation() {
        let v = json!({
            "version": 1,
            "kind": "speech",
            "id": "test",
            "fps": 60,
            "duration": 2,
            "cues": [[0.9, "EE", 0.32], [1, "MBP", 0.18], [1.1, "AA", 0.32]]
        });
        let (p, _) = run_raw("probe", json!({"source": v, "time": 1}));
        assert_eq!(p["preview"]["cue"], 2);
        assert_eq!(p["preview"]["mouth"], json!([0.0, 0.0, 0.0, 1.0]));
        assert_eq!(p["frames"], 121);
    }

    #[test]
    fn cook_reject_stale_edits_and_large_documents() {
        let (r, v) = run_raw("create", json!({"preset": "limb"}));
        let (s, _) = run_raw(
            "edit",
            json!({
                "source": v["source"],
                "expectedSha256": r["sourceSha256"],
                "replace": [{"path": ["joints", 1, "position", 1], "value": 1.12}]
            }),
        );
        assert_ne!(r["sourceSha256"], s["sourceSha256"]);
        assert!(
            handle(
                "edit",
                &json!({"source": v["source"], "expectedSha256": "stale", "patch": {"scale": 2}}),
                &Files::new()
            )
            .is_err()
        );
        let bytes = vec![b' '; MAX_DOC + 1];
        let files = Files::from([("source".into(), bytes.as_slice())]);
        assert!(handle("validate", &json!({}), &files).is_err());
    }

    #[test]
    fn cook_trajectory_contacts_and_optional_contact_index() {
        let (r, c) = run_raw("compile", json!({"source": preset("cycles").unwrap()}));
        assert_eq!(r["samples"], 32);
        assert_eq!(r["pages"], 2);
        let rows = &c["entities"][2]["components"]["MotionPage"]["samples"];
        assert_eq!(rows[0][2], 3.0);
        assert_eq!(rows[1][1], 1.25);
        assert!((rows[3][1].as_f64().unwrap() - 0.875).abs() < 1e-12);

        let (_, docs) = run_raw("create", json!({"preset": "cycles"}));
        let mut src = docs["source"].clone();
        let (before, ordinary) = run_raw("compile", json!({"source": src}));
        assert!(ordinary["entities"][0]["components"].get("ContactIndex").is_none());

        src["contactBounds"] = json!(true);
        let (result, mut proposed) = run_raw("compile", json!({"source": src}));
        let node = proposed.get_mut("entities").unwrap()[0]["components"]
            .as_object_mut()
            .unwrap();
        let held = node.remove("ContactIndex").unwrap();
        assert_eq!(held["common"].as_array().unwrap().len(), 2);
        assert_eq!(held["common"][0], 3);
        assert_eq!(held["common"][1], 0);
        assert_eq!(ordinary["entities"], proposed["entities"]);
        assert_eq!(result["contactIndexBytes"], 8);
        assert_eq!(
            result["componentBytes"].as_u64().unwrap(),
            before["componentBytes"].as_u64().unwrap() + 8
        );
        src["contactBounds"] = json!(1);
        assert!(handle("compile", &json!({"source": src}), &Files::new()).is_err());
    }

    #[test]
    fn author_plugin_registers_commands_schemas_and_patch_ops() {
        let mut cmds = CommandRegistry::new();
        AnimationPlugin.register_commands(&mut cmds).unwrap();
        for name in [
            "animation.describe",
            "animation.create",
            "animation.edit",
            "animation.validate",
            "animation.compile",
            "animation.probe",
            "animation.configure",
            "animation.clear",
            "animation.config",
        ] {
            assert!(cmds.get(name).is_some(), "missing registered command {name}");
        }
        // Confirm zero collision with core animation.set/remove/inspect
        assert!(cmds.get("animation.set").is_none());
        assert!(cmds.get("animation.remove").is_none());
        assert!(cmds.get("animation.inspect").is_none());

        let mut schemas = SchemaRegistry::new();
        AnimationPlugin.register_schemas(&mut schemas).unwrap();
        assert_eq!(schemas.len(), 25);

        // Execute cooker commands via run_cook_command wrapper
        let desc = run_cook_command("describe", &json!({})).unwrap();
        assert_eq!(desc["ok"], true);
        assert_eq!(desc["id"], PLUGIN_ID);

        let created = run_cook_command("create", &json!({"preset": "guide", "id": "heroRig"})).unwrap();
        assert_eq!(created["ok"], true);
        assert_eq!(created["report"]["id"], "heroRig");
        let compiled = run_cook_command("compile", &json!({"source": created["files"]["source"]})).unwrap();
        assert_eq!(compiled["ok"], true);
        assert!(compiled["files"]["entities"].is_array());

        // Project config edit, inspect, and patch_op
        let mut proj = base_project(false);
        let cfg_res = apply_animation_edit(
            &mut proj,
            "animation.configure",
            &json!({"value": {"enabled": true, "publishPoses": true, "writePresentation": true}}),
        )
        .unwrap();
        assert_eq!(cfg_res["writePresentation"], true);
        let info = inspect_authored_config(&proj, "rev1", &json!({})).unwrap();
        assert_eq!(info["configured"], true);
        assert_eq!(info["active"], true);

        AnimationPlugin
            .patch_op("animation.clear", &json!({}), &mut proj)
            .unwrap()
            .unwrap();
        assert!(!proj.game.plugin_configs.contains_key(PLUGIN_ID));
        assert!(
            AnimationPlugin
                .patch_op("animation.clear", &json!({}), &mut proj)
                .unwrap()
                .is_err()
        );
    }
}

#[test]
fn clocks_query_handles_more_than_32_motion_matched_characters() {
    let mut proj = base_project(true);
    let (lib, ci, pages) = test_paged_library();
    proj.scene.entities.push(entity_with_plugin_data(
        "locoLib",
        [0.0; 3],
        vec![
            ("Library", serde_json::to_value(&lib).unwrap()),
            ("ContactIndex", serde_json::to_value(&ci).unwrap()),
        ],
    ));
    for (pid, pcomp) in pages {
        proj.scene.entities.push(entity_with_plugin_data(
            &pid,
            [0.0; 3],
            vec![("MotionPage", serde_json::to_value(&pcomp).unwrap())],
        ));
    }
    let mover = MoverComponent {
        library: Some("locoLib".into()),
        input: [
            [0.0, 0.0, 0.0, 1.0],
            [0.0; 4],
            [0.0; 4],
            [1.0, 1.0, 0.0, 0.0],
            [2.0, 4.0, 0.18, 0.0],
            [0.0; 4],
        ],
        ..MoverComponent::default()
    };
    let mut actor_ids = Vec::new();
    for i in 0..48usize {
        let id = format!("char_{i:02}");
        if i % 2 == 0 {
            proj.scene.entities.push(entity_with_plugin_data(
                &id,
                [i as f32, 0.0, 0.0],
                vec![("Mover", serde_json::to_value(&mover).unwrap())],
            ));
        } else {
            let leader = format!("char_{:02}", i - 1);
            proj.scene.entities.push(entity_with_plugin_data(
                &id,
                [i as f32, 0.0, 0.0],
                vec![(
                    "Follower",
                    serde_json::to_value(FollowerComponent {
                        leader: Some(leader),
                        phase: 0.25,
                        ..FollowerComponent::default()
                    })
                    .unwrap(),
                )],
            ));
        }
        actor_ids.push(id);
    }

    let mut h = SimHarness::new(&proj);
    h.step_one();
    let res = h.query("clocks", json!({"actors": actor_ids}));
    assert_eq!(res["boundCount"], 48);
    assert_eq!(res["clock"].as_array().unwrap().len(), 48);
    assert_eq!(res["meta"].as_array().unwrap().len(), 48);
    assert_eq!(res["bound"].as_array().unwrap().len(), 48);
    assert_eq!(res["bound"][47], true);
    assert_eq!(res["clock"][0][0], 1.0);
    assert_eq!(res["clock"][46][0], 1.0);
    assert_eq!(res["clock"][47][0], 1.0);
}

#[test]
fn multiple_attention_plans_keyed_by_entity_id_coexist() {
    let mut proj = base_project(true);
    let rig = test_rig_component();
    proj.scene.entities.push(entity_with_plugin_data(
        "gazeRig",
        [0.0; 3],
        vec![("Rig", serde_json::to_value(&rig).unwrap())],
    ));

    let style = AttentionStyleComponent {
        placement: [1, 0, 1, 2],
        point: [0.0, 1.4, 5.0],
        limits: [0.8, 0.4],
        response: [12.0, 3.0],
        noise: 0.01,
        weight: 1.0,
        ..AttentionStyleComponent::default()
    };
    proj.scene.entities.push(entity_with_plugin_data(
        "styleShared",
        [0.0; 3],
        vec![("AttentionStyle", serde_json::to_value(&style).unwrap())],
    ));

    let plan_west = AttentionPlanComponent {
        point: [0.0, 1.4, 0.0],
        slots: 2,
        changes: 2,
        interval: 6,
        fade: 4,
        margin: 0.5,
        radius: 10.0,
        heading_history: true,
        ..AttentionPlanComponent::default()
    };
    let plan_east = AttentionPlanComponent {
        point: [100.0, 1.4, 0.0],
        slots: 2,
        changes: 2,
        interval: 6,
        fade: 4,
        margin: 0.5,
        radius: 10.0,
        heading_history: true,
        ..AttentionPlanComponent::default()
    };
    let member = AttentionMemberComponent {
        style: Some("styleShared".into()),
        cadence: 1,
        capture: true,
    };

    for (name, x, maybe_plan) in [
        ("w0", 0.5, Some(&plan_west)),
        ("w1", 2.0, None),
        ("e0", 100.5, Some(&plan_east)),
        ("e1", 102.0, None),
    ] {
        let mut comps = vec![
            (
                "Posture",
                serde_json::to_value(PostureComponent {
                    rig: Some("gazeRig".into()),
                    plant_mask: 0,
                    ..PostureComponent::default()
                })
                .unwrap(),
            ),
            ("AttentionMember", serde_json::to_value(&member).unwrap()),
        ];
        if let Some(p) = maybe_plan {
            comps.push(("AttentionPlan", serde_json::to_value(p).unwrap()));
        }
        proj.scene
            .entities
            .push(entity_with_plugin_data(name, [x, 0.0, 0.0], comps));
    }

    let issues = AnimationPlugin.validate_project(&proj);
    assert!(issues.is_empty(), "multiple AttentionPlans should validate cleanly: {issues:?}");

    let mut h = SimHarness::new(&proj);
    for _ in 0..8 {
        h.step_one();
    }

    assert_eq!(h.anim().attention_plans.len(), 2);
    let pw = &h.anim().attention_plans["w0"];
    let pe = &h.anim().attention_plans["e0"];
    assert_eq!(pw.epoch, 2);
    assert_eq!(pe.epoch, 2);
    assert!(pw.active.iter().any(|x| x.as_deref() == Some("w0")));
    assert!(pw.active.iter().any(|x| x.as_deref() == Some("w1")));
    assert!(pe.active.iter().any(|x| x.as_deref() == Some("e0")));
    assert!(pe.active.iter().any(|x| x.as_deref() == Some("e1")));
}

#[test]
fn ensemble_over_64_participants_never_panics_or_wraps_marker_bits() {
    let mut proj = base_project(true);
    let count = 72usize;
    let mut people = Vec::with_capacity(count);
    let mut anchors = Vec::with_capacity(count);
    let mut offsets = Vec::with_capacity(count);
    let mut clips = Vec::with_capacity(count);
    let mut seconds = Vec::with_capacity(count);
    let mut windows = Vec::with_capacity(count);
    for i in 0..count {
        let name = format!("dancer_{i:02}");
        people.push(Some(name.clone()));
        anchors.push(Some("dancer_00".to_string()));
        offsets.push([i as f32 * 0.25, 0.0, 0.0, 0.0]);
        clips.push(100 + i as u32);
        seconds.push(1.0);
        windows.push([0.0, 60.0, 2.0, 2.0]);
        proj.scene.entities.push(entity_with_plugin_data(
            &name,
            [i as f32 * 0.25, 0.0, 0.0],
            vec![(
                "Role",
                serde_json::to_value(RoleComponent {
                    group: Some("big_troupe".into()),
                    ..RoleComponent::default()
                })
                .unwrap(),
            )],
        ));
    }
    // Target participant 0 (bit 0), participant 1 (bit 1), and participant 55 (extra bit 23 = 2^23 <= 16_777_215).
    // Participants 64..72 must NOT panic on shift overflow (debug) or wrap onto bits 0..7 (release).
    let markers = vec![
        [1.0, 1.0, 3.0, (1u32 << 23) as f32],
    ];
    let ens = EnsembleComponent {
        count: count as u32,
        duration: 60,
        speed: 1.0,
        people,
        anchors,
        offsets,
        clips,
        seconds,
        windows,
        markers,
        limits: [32.0, 3.14, 0.0, 0.0],
        ..EnsembleComponent::default()
    };
    proj.scene.entities.push(entity_with_plugin_data(
        "big_troupe",
        [0.0; 3],
        vec![("Ensemble", serde_json::to_value(&ens).unwrap())],
    ));

    let issues = AnimationPlugin.validate_project(&proj);
    assert!(
        issues.is_empty(),
        "72-participant ensemble should validate cleanly: {issues:?}"
    );

    let mut h = SimHarness::new(&proj);
    let entered = h.command("enter", json!({"group": "big_troupe", "occurrence": 1}));
    assert_eq!(entered["accepted"], true);

    for _ in 0..5 {
        h.step_one();
    }
    let ph = h.query("phase", json!({"group": "big_troupe"}));
    assert_eq!(ph["playing"], true);
    assert_eq!(ph["events"], 3, "only participants 0, 1, and 55 should fire the marker");
    let ens_state = &h.anim().ensembles["big_troupe"];
    assert_eq!(ens_state.seen[0], 1);
    assert_eq!(ens_state.seen[1], 1);
    assert_eq!(ens_state.seen[55], 1);
    for idx in 64..count {
        assert_eq!(ens_state.seen[idx], 0, "participant {idx} must not wrap marker bit");
        assert_eq!(
            h.anim().roles[&format!("dancer_{idx:02}")].raised,
            0,
            "participant {idx} must not raise wrapped marker"
        );
    }

    let snap = h.state.snapshot();
    let mut restored = AnimationState::default();
    restored.restore(&snap).unwrap();
    assert_eq!(restored.snapshot(), snap);
}

#[test]
fn carry_preserves_attention_plans_for_carried_entities() {
    let mut proj = base_project(true);
    let plan_keep = AttentionPlanComponent {
        point: [3.0, 1.5, -2.0],
        slots: 4,
        changes: 2,
        interval: 6,
        fade: 3,
        epoch: 5,
        ..AttentionPlanComponent::default()
    };
    let plan_drop = AttentionPlanComponent {
        point: [10.0, 1.0, 0.0],
        slots: 2,
        ..AttentionPlanComponent::default()
    };
    proj.scene.entities.push(entity_with_plugin_data(
        "carried_owner",
        [0.0; 3],
        vec![("AttentionPlan", serde_json::to_value(&plan_keep).unwrap())],
    ));
    proj.scene.entities.push(entity_with_plugin_data(
        "local_owner",
        [5.0, 0.0, 0.0],
        vec![("AttentionPlan", serde_json::to_value(&plan_drop).unwrap())],
    ));

    let h = SimHarness::new(&proj);
    let empty_proj = base_project(true);
    let mut next_state =
        AnimationState::from_project(&empty_proj, AnimationConfig::default(), 7).unwrap();
    let mut carry = world::levels::Carry::default();
    carry.entities.insert("carried_owner".into());
    AnimationPlugin
        .carry(h.state.as_ref(), &mut next_state, &carry)
        .unwrap();

    assert_eq!(
        next_state.attention_plans.get("carried_owner"),
        Some(&plan_keep),
        "carried entity must retain its AttentionPlan"
    );
    assert!(
        !next_state.attention_plans.contains_key("local_owner"),
        "uncarried entity must not leak its AttentionPlan"
    );
}

#[test]
fn steer_validates_all_arguments_before_mutating_performer() {
    let mut proj = base_project(true);
    let bank = test_motion_bank();
    proj.scene.entities.push(entity_with_plugin_data(
        "bank",
        [0.0; 3],
        vec![("MotionBank", serde_json::to_value(&bank).unwrap())],
    ));
    proj.scene.entities.push(entity_with_plugin_data(
        "hero",
        [0.0; 3],
        vec![(
            "Performer",
            serde_json::to_value(PerformerComponent {
                bank: Some("bank".into()),
                ..PerformerComponent::default()
            })
            .unwrap(),
        )],
    ));

    let mut h = SimHarness::new(&proj);
    let ok = h.command(
        "steer",
        json!({
            "actor": "hero",
            "velocity": [2.5, -1.25],
            "facing": [0.6, 0.8],
            "style": 0.4,
            "holdFeet": 2
        }),
    );
    assert_eq!(ok["accepted"], true);

    let run_steer = |h: &mut SimHarness, args: Value| {
        let mut ctx = TickCtx {
            tick: h.tick,
            dt: 1.0 / world::HZ as f32,
            seed: h.seed,
            stage: &h.stage,
            physics: &mut h.physics,
            poses: &mut h.poses,
            other_states: &h.other_states,
            registry: &h.registry,
        };
        AnimationPlugin.script_command(h.state.as_mut(), "steer", &args, &mut ctx)
    };

    // Invalid facing must not corrupt velocity
    assert!(
        run_steer(
            &mut h,
            json!({"actor": "hero", "velocity": [9.0, 9.0], "facing": [2.0, 0.0], "style": 0.1, "holdFeet": 1})
        )
        .is_err()
    );
    // Invalid style must not corrupt velocity or facing
    assert!(
        run_steer(
            &mut h,
            json!({"actor": "hero", "velocity": [9.0, 9.0], "facing": [0.0, 1.0], "style": 1.5, "holdFeet": 1})
        )
        .is_err()
    );
    // Invalid holdFeet (both > 3 and u64 > u32::MAX) must not corrupt velocity, facing, or style
    assert!(
        run_steer(
            &mut h,
            json!({"actor": "hero", "velocity": [9.0, 9.0], "facing": [0.0, 1.0], "style": 0.9, "holdFeet": 4})
        )
        .is_err()
    );
    assert!(
        run_steer(
            &mut h,
            json!({"actor": "hero", "velocity": [9.0, 9.0], "facing": [0.0, 1.0], "style": 0.9, "holdFeet": 4_294_967_296u64})
        )
        .is_err()
    );

    let perf = &h.anim().performers["hero"];
    assert_eq!(perf.velocity, [2.5, -1.25]);
    assert_eq!(perf.facing, [0.6, 0.8]);
    assert_eq!(perf.style, 0.4);
    assert_eq!(perf.hold_feet, 2);
}
