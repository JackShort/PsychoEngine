//! Comprehensive tests for `pe-cloth`:
//! - Dormancy, schema validation, and `PluginComponent` registration
//! - Split-leaf solver, indexed XPBD solver, seam tearing, collision, and reaction transfer
//! - Lifted multi-garment/panel/sheet capacity (>2 panels, >4 sheets, >10 garments)
//! - `AtmosphereField` wind coupling and `PoseProvider` skeletal bone anchoring
//! - Canonical binary `snapshot`/`restore` bit-exact replay + `-0.0` normalization
//! - Full 22-method Psychoscript API parity
//! - `naga` validation of ALL 6 native WGSL shaders + live `wgpu` pipeline validation
//! - Ported cooker tests (`tool_tests.rs`) + `AuthorPlugin` command/schema/`patch_op` tests

use crate::ClothPlugin;
use crate::schema::{
    ClothColliderConfig, ClothConfig, FabricComponent, GarmentComponent, GarmentPresetConfig,
    PanelConfig,
};
use crate::sim::ClothState;
use glam::{Mat4, Vec3};
use serde_json::{Value, json};
use std::any::Any;
use std::collections::BTreeMap;
use world::arcade::Presentation;
use world::physics::{Body, BodyKind, PhysicsConfig, Shape};
use world::plugin::services::{AtmosphereField, AtmosphereSample, PoseProvider};
use world::plugin::{
    InitCtx, PluginId, PluginRegistry, PluginState, QueryCtx, SimPlugin, TickCtx,
};
use world::{Entity, Physics, Project, Result, Stage};

fn blank_project() -> Project {
    let mut p = world::fixtures::example();
    p.game.plugin_configs.clear();
    p.scene.entities.clear();
    p
}

fn make_entity(id: &str, pos: [f32; 3], body: Option<Body>) -> Entity {
    let mut components = world::Components::default();
    components.transform = world::Transform {
        translation: pos,
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    };
    components.body = body;
    Entity {
        id: id.into(),
        name: id.into(),
        parent: None,
        tags: Vec::new(),
        components,
    }
}

fn attach_plugin_data(entity: &mut Entity, short_name: &str, val: Value) {
    entity
        .components
        .plugin_data
        .insert(format!("cloth.{short_name}"), val);
}

fn build_physics(project: &Project) -> Physics {
    let mut phys = Physics::new(PhysicsConfig::default()).unwrap();
    for e in &project.scene.entities {
        if let Some(body) = &e.components.body {
            let pos = project.position(e);
            let rot = e.components.transform.rotation;
            phys.insert(&e.id, body, pos, rot).unwrap();
        }
    }
    phys
}

fn step_sim(
    plugin: &ClothPlugin,
    state: &mut Box<dyn PluginState>,
    stage: &Stage,
    physics: &mut Physics,
    poses: &mut BTreeMap<String, Presentation>,
    registry: &PluginRegistry,
    other_states: &BTreeMap<PluginId, Box<dyn PluginState>>,
    tick: u32,
) {
    let dt = 1.0 / world::HZ as f32;
    {
        let mut ctx = TickCtx {
            tick,
            dt,
            seed: 1,
            stage,
            physics,
            poses,
            other_states,
            registry,
        };
        plugin.pre_physics(state.as_mut(), &mut ctx).unwrap();
    }
    physics.step(&stage.terrain, stage.water_y).unwrap();
    {
        let mut ctx = TickCtx {
            tick,
            dt,
            seed: 1,
            stage,
            physics,
            poses,
            other_states,
            registry,
        };
        plugin.animation(state.as_mut(), &mut ctx).unwrap();
        plugin.post_physics(state.as_mut(), &mut ctx).unwrap();
    }
}

fn run_query(
    plugin: &ClothPlugin,
    state: &dyn PluginState,
    method: &str,
    args: Value,
    stage: &Stage,
    physics: &Physics,
    poses: &BTreeMap<String, Presentation>,
    registry: &PluginRegistry,
    tick: u32,
) -> Value {
    let states = BTreeMap::new();
    let qctx = QueryCtx {
        tick,
        seed: 1,
        stage,
        physics,
        poses,
        states: &states,
        registry,
    };
    plugin.script_query(state, method, &args, &qctx).unwrap()
}

fn run_cmd(
    plugin: &ClothPlugin,
    state: &mut dyn PluginState,
    method: &str,
    args: Value,
    stage: &Stage,
    physics: &mut Physics,
    poses: &mut BTreeMap<String, Presentation>,
    registry: &PluginRegistry,
    other_states: &BTreeMap<PluginId, Box<dyn PluginState>>,
    tick: u32,
) -> Value {
    let mut ctx = TickCtx {
        tick,
        dt: 1.0 / world::HZ as f32,
        seed: 1,
        stage,
        physics,
        poses,
        other_states,
        registry,
    };
    plugin.script_command(state, method, &args, &mut ctx).unwrap()
}

// ============================================================================
// Mock Sibling Plugins (`AtmosphereField` + `PoseProvider`)
// ============================================================================

#[derive(Clone)]
struct MockAtmoState {
    wind: Vec3,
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
    fn restore(&mut self, _bytes: &[u8]) -> Result<()> {
        Ok(())
    }
}
impl AtmosphereField for MockAtmoState {
    fn sample(&self, _point: Vec3, _seconds: f32) -> AtmosphereSample {
        AtmosphereSample {
            wind: self.wind,
            ..Default::default()
        }
    }
}
struct MockAtmoPlugin;
impl SimPlugin for MockAtmoPlugin {
    fn id(&self) -> PluginId {
        "atmosphere"
    }
    fn init(&self, _ctx: &InitCtx<'_>) -> Result<Box<dyn PluginState>> {
        Ok(Box::new(MockAtmoState { wind: Vec3::ZERO }))
    }
    fn atmosphere_field<'a>(&self, state: &'a dyn PluginState) -> Option<&'a dyn AtmosphereField> {
        state
            .as_any()
            .downcast_ref::<MockAtmoState>()
            .map(|s| s as &dyn AtmosphereField)
    }
}

#[derive(Clone)]
struct MockPoseState {
    joints: BTreeMap<(String, u32), Mat4>,
}
impl PluginState for MockPoseState {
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
    fn restore(&mut self, _bytes: &[u8]) -> Result<()> {
        Ok(())
    }
}
impl PoseProvider for MockPoseState {
    fn joint_world_matrix(&self, entity: &str, joint: u32) -> Option<Mat4> {
        self.joints.get(&(entity.to_string(), joint)).copied()
    }
}
struct MockPosePlugin;
impl SimPlugin for MockPosePlugin {
    fn id(&self) -> PluginId {
        "character-animation"
    }
    fn init(&self, _ctx: &InitCtx<'_>) -> Result<Box<dyn PluginState>> {
        Ok(Box::new(MockPoseState {
            joints: BTreeMap::new(),
        }))
    }
    fn pose_provider<'a>(&self, state: &'a dyn PluginState) -> Option<&'a dyn PoseProvider> {
        state
            .as_any()
            .downcast_ref::<MockPoseState>()
            .map(|s| s as &dyn PoseProvider)
    }
}

// ============================================================================
// 1. Dormancy, Schema, and PluginComponent Tests
// ============================================================================

#[test]
fn dormant_without_config_or_components_and_active_when_configured() {
    let mut proj = blank_project();
    assert!(!ClothPlugin.is_active(&proj));

    // Enabling via pluginConfigs["cloth"] activates.
    proj.game.plugin_configs.insert("cloth".into(), json!({}));
    assert!(ClothPlugin.is_active(&proj));

    // Explicitly false keeps plugin dormant even if entities carry components.
    let mut e = make_entity("banner", [0.0, 3.0, 0.0], None);
    attach_plugin_data(&mut e, "Fabric", json!({}));
    proj.scene.entities.push(e);
    proj.game
        .plugin_configs
        .insert("cloth".into(), Value::Bool(false));
    assert!(!ClothPlugin.is_active(&proj));

    // Removing pluginConfigs["cloth"] lets entity PluginData components activate it.
    proj.game.plugin_configs.remove("cloth");
    assert!(ClothPlugin.is_active(&proj));

    // A build for a game takes the crate for models whose cloth or hair moves.
    let with = |settings: Value| {
        let mut p = blank_project();
        let asset = json!({"digest":"","format":"glb","source":"","license":"","settings":settings});
        p.assets.insert("banner".into(), serde_json::from_value(asset).unwrap());
        assert!(!ClothPlugin.is_active(&p));
        ClothPlugin.is_used(&p)
    };
    assert!(with(json!({"liveCloth": true})));
    assert!(with(json!({"recipe": {"liveGroom": {"drag": 0.5}}})));
    assert!(with(json!({"materials": {"hair": {"groom": {"segments": 6}}}})));
    assert!(with(json!({"materials": {"Red Cape": {"family": "fabric"}}})));
    assert!(!with(json!({"liveCloth": false, "materials": {"Escape hatch": {}}})));
}

#[test]
fn config_validation_and_script_schema_coverage() {
    let mut cfg = ClothConfig::default();
    assert!(cfg.validate().is_ok());

    cfg.substeps = 0;
    assert!(cfg.validate().is_err());
    cfg.substeps = 2;

    cfg.wind = [100.0, 0.0, 0.0];
    assert!(cfg.validate().is_err());
    cfg.wind = [0.0; 3];

    cfg.colliders.push(ClothColliderConfig::Sphere {
        id: "orb".into(),
        follow: None,
        center: [0.0, 1.0, 0.0],
        radius: 0.4,
    });
    assert!(cfg.validate().is_ok());

    let schema = ClothPlugin.script_schema();
    assert_eq!(schema.components.len(), 16);
    assert_eq!(schema.methods.len(), 22);
    assert_eq!(ClothPlugin.id(), "cloth");
    assert_eq!(
        ClothPlugin.optional_dependencies(),
        &["atmosphere", "character-animation"]
    );
}

// ============================================================================
// 2. Procedural Split-Leaf Solver, Seam Lifecycle & Reaction Transfer
// ============================================================================

#[test]
fn sail_pressure_seam_lifecycle_and_reaction_transfer() {
    let mut proj = blank_project();
    let mut rig = make_entity(
        "rig",
        [-1.3, 3.0, 0.0],
        Some(Body {
            kind: BodyKind::Dynamic,
            gravity_scale: 0.0,
            mass: 100.0,
            shape: Shape::Box {
                half_extents: [1.3, 0.2, 1.0],
            },
            ..Default::default()
        }),
    );
    attach_plugin_data(
        &mut rig,
        "Fabric",
        json!({
            "kind": 2,
            "pins": 49,
            "width": 3.0,
            "height": 2.0,
            "transfer": 1.0,
            "wind": [0.0, 0.0, 5.0],
            "climate": [0.0, 0.0, 0.0],
            "density": 0.66
        }),
    );

    let mut panel = make_entity("panel", [2.0, 3.0, 0.0], None);
    attach_plugin_data(&mut panel, "Fabric", json!({}));

    let mut dummy = make_entity(
        "dummy",
        [5.0, 1.4, 0.0],
        Some(Body {
            kind: BodyKind::Static,
            shape: Shape::Capsule {
                radius: 0.26,
                half_height: 0.37,
            },
            ..Default::default()
        }),
    );
    attach_plugin_data(
        &mut dummy,
        "Fabric",
        json!({
            "kind": 1,
            "collideOwner": true,
            "offset": [0.0, 0.55, 0.29],
            "width": 0.71,
            "hem": 1.2,
            "height": 1.4
        }),
    );

    proj.scene.entities.extend([rig, panel, dummy]);

    let mut phys = build_physics(&proj);
    let stage = Stage::from_project(&proj);
    let mut poses = BTreeMap::new();
    let reg = PluginRegistry::new();
    let other = BTreeMap::new();

    let mut state = ClothPlugin
        .init(&InitCtx {
            project: &proj,
            config: &Value::Null,
            seed: 1,
        })
        .unwrap();

    // Cut rows 2..=6 on `panel` on tick 1
    let cut_ack = run_cmd(
        &ClothPlugin,
        state.as_mut(),
        "cut",
        json!({"target": "panel", "first": 2, "last": 6}),
        &stage,
        &mut phys,
        &mut poses,
        &reg,
        &other,
        1,
    );
    assert_eq!(cut_ack["accepted"], true);

    for tick in 1..=6 {
        step_sim(
            &ClothPlugin,
            &mut state,
            &stage,
            &mut phys,
            &mut poses,
            &reg,
            &other,
            tick,
        );
    }

    // Verify rig pressure & reaction transfer
    let rig_insp = run_query(
        &ClothPlugin,
        state.as_ref(),
        "inspect",
        json!({"target": "rig"}),
        &stage,
        &phys,
        &poses,
        &reg,
        6,
    );
    assert_eq!(rig_insp["ready"], true);
    assert_eq!(rig_insp["pins"], 10);
    assert_eq!(rig_insp["torn"], 0);
    assert_eq!(rig_insp["transferred"], true);
    assert_eq!(rig_insp["wind"], json!([0.0, 0.0, 5.0]));
    assert!(rig_insp["air"][2].as_f64().unwrap() > 10.0);
    // Rigid body received positive +Z momentum from sail reaction!
    assert!(phys.pose("rig").unwrap().velocity[2] > 0.0);

    // Verify panel seam lifecycle
    let vtx = run_query(
        &ClothPlugin,
        state.as_ref(),
        "vertex",
        json!({"target": "panel", "column": 3, "row": 5, "right": true}),
        &stage,
        &phys,
        &poses,
        &reg,
        6,
    );
    assert_eq!(vtx["ready"], true);
    assert_eq!(vtx["split"], true);
    assert_eq!(vtx["pinned"], false);

    let panel_insp = run_query(
        &ClothPlugin,
        state.as_ref(),
        "inspect",
        json!({"target": "panel"}),
        &stage,
        &phys,
        &poses,
        &reg,
        6,
    );
    assert_eq!(panel_insp["torn"], 124);

    // Pluck panel and reset
    let pluck_ack = run_cmd(
        &ClothPlugin,
        state.as_mut(),
        "pluck",
        json!({"target": "panel", "point": [2.0, 2.0, 0.0], "delta": [0.0, 0.0, 4.0], "radius": 2.0}),
        &stage,
        &mut phys,
        &mut poses,
        &reg,
        &other,
        6,
    );
    assert_eq!(pluck_ack["accepted"], true);

    let reset_ack = run_cmd(
        &ClothPlugin,
        state.as_mut(),
        "reset",
        json!({"target": "panel"}),
        &stage,
        &mut phys,
        &mut poses,
        &reg,
        &other,
        6,
    );
    assert_eq!(reset_ack["accepted"], true);
    step_sim(
        &ClothPlugin,
        &mut state,
        &stage,
        &mut phys,
        &mut poses,
        &reg,
        &other,
        7,
    );
    let after_reset = run_query(
        &ClothPlugin,
        state.as_ref(),
        "inspect",
        json!({"target": "panel"}),
        &stage,
        &phys,
        &poses,
        &reg,
        7,
    );
    assert_eq!(after_reset["torn"], 0);
    assert_eq!(after_reset["pins"], 8);

    // Verify 3 panels (> legacy MAX=2!) all produced GPU packets!
    let cloth = state.as_any().downcast_ref::<ClothState>().unwrap();
    assert_eq!(cloth.panel_packets.len(), 3);
}

// ============================================================================
// 3. Multi-Garment / Multi-Panel / Multi-Sheet (>2 & >4 Caps Lifted!)
// ============================================================================

fn minimal_indexed_components() -> Value {
    let cases: Value = serde_json::from_str(include_str!("../tests/cases.json")).unwrap();
    cases[3]["case"]["entities"][0]["components"].clone()
}

#[test]
fn multi_garment_and_multi_panel_lift_legacy_caps() {
    let mut proj = blank_project();
    let mut cfg = ClothConfig::default();

    // 4 procedural panels via ClothConfig.panels + 4 via scene entities = 8 panels (> old MAX = 2!)
    for i in 0..4 {
        cfg.panels.push(PanelConfig {
            id: format!("cfg_panel_{i}"),
            follow: None,
            position: [i as f32 * 2.0, 3.0, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            fabric: FabricComponent {
                wind: [0.0, 0.0, 4.0],
                climate: [0.0; 3],
                ..Default::default()
            },
        });
    }
    for i in 0..4 {
        let mut e = make_entity(&format!("ent_panel_{i}"), [i as f32 * 2.0, 3.0, 3.0], None);
        attach_plugin_data(
            &mut e,
            "Fabric",
            json!({"wind": [1.0, 0.0, 3.0], "climate": [0.0, 0.0, 0.0]}),
        );
        proj.scene.entities.push(e);
    }

    // 6 indexed sheets (> old LIVE = 4!)
    let comps = minimal_indexed_components();
    for i in 0..6 {
        let mut e = make_entity(&format!("sheet_{i}"), [i as f32 * 2.0, 2.5, -3.0], None);
        for (k, v) in comps.as_object().unwrap() {
            attach_plugin_data(&mut e, k, v.clone());
        }
        proj.scene.entities.push(e);
    }

    // 10 cosmetic garments (6 via ClothConfig.garments + 4 via entity cloth.Garment)
    for i in 0..6 {
        cfg.garments.push(GarmentPresetConfig {
            id: format!("cfg_garment_{i}"),
            actor: None,
            position: [i as f32, 1.8, -6.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            garment: GarmentComponent::default(),
        });
    }
    for i in 0..4 {
        let mut e = make_entity(&format!("hero_{i}"), [i as f32, 1.8, -9.0], None);
        attach_plugin_data(&mut e, "Garment", serde_json::to_value(GarmentComponent::default()).unwrap());
        proj.scene.entities.push(e);
    }

    proj.game
        .plugin_configs
        .insert("cloth".into(), serde_json::to_value(&cfg).unwrap());

    let mut phys = build_physics(&proj);
    let stage = Stage::from_project(&proj);
    let mut poses = BTreeMap::new();
    let reg = PluginRegistry::new();
    let other = BTreeMap::new();

    let mut state = ClothPlugin
        .init(&InitCtx {
            project: &proj,
            config: &Value::Null,
            seed: 42,
        })
        .unwrap();

    for tick in 1..=4 {
        step_sim(
            &ClothPlugin,
            &mut state,
            &stage,
            &mut phys,
            &mut poses,
            &reg,
            &other,
            tick,
        );
    }

    let cloth = state.as_any().downcast_ref::<ClothState>().unwrap();
    assert_eq!(cloth.panel_packets.len(), 8);
    assert_eq!(cloth.indexed.sheet_bases.len(), 6);
    assert_eq!(cloth.garment_packets.len(), 10);
}

/// Cloth, its colliders and what it hangs on stay where they are when the origin of a streamed
/// world moves.
#[test]
fn cloth_keeps_its_place_when_the_frame_origin_moves() {
    let mut proj = blank_project();
    let mut cfg = ClothConfig { wind: [1.5, 0.0, 0.5], ..Default::default() };
    cfg.panels.push(PanelConfig {
        id: "curtain".into(),
        position: [4.0, 2.5, -7.0],
        ..Default::default()
    });
    cfg.colliders.push(ClothColliderConfig::Sphere {
        id: "ball".into(),
        follow: None,
        center: [4.0, 2.0, -6.8],
        radius: 0.45,
    });
    cfg.colliders.push(ClothColliderConfig::Capsule {
        id: "rail".into(),
        follow: None,
        a: [-8.0, 1.6, 3.2],
        b: [-7.0, 1.6, 3.2],
        radius: 0.2,
    });
    cfg.garments.push(GarmentPresetConfig {
        id: "coat".into(),
        actor: None,
        position: [11.0, 1.8, -6.0],
        rotation: [0.0, 0.0, 0.0, 1.0],
        garment: GarmentComponent::default(),
    });
    let mut banner = make_entity("banner", [20.0, 3.0, 2.0], None);
    attach_plugin_data(&mut banner, "Fabric", json!({}));
    let mut hero = make_entity("hero", [-15.0, 1.8, 9.0], None);
    attach_plugin_data(&mut hero, "Garment", serde_json::to_value(GarmentComponent::default()).unwrap());
    proj.scene.entities.extend([banner, hero]);
    for (id, at) in [("sheet", [-7.5, 2.5, 3.0]), ("seen", [30.0, 2.5, 3.0])] {
        let mut e = make_entity(id, at, None);
        for (k, v) in minimal_indexed_components().as_object().unwrap() {
            attach_plugin_data(&mut e, k, v.clone());
        }
        if id == "seen" {
            e.components.visual = Some(serde_json::from_value(json!({"kind": "box"})).unwrap());
        }
        proj.scene.entities.push(e);
    }
    proj.game.plugin_configs.insert("cloth".into(), serde_json::to_value(&cfg).unwrap());
    let mut registry = PluginRegistry::new();
    registry.register(ClothPlugin).unwrap();
    world::fixtures::streamed(proj, "return { step() { return {} } }", registry, 180, |run| {
        let state = run.plugin_state("cloth").unwrap().as_any().downcast_ref::<ClothState>().unwrap();
        let mut places = Vec::new();
        for panel in state.panels.values() {
            places.extend(panel.x.iter().chain([&panel.origin, &panel.m.center]).map(|x| x.to_array()));
        }
        places.extend(state.sheets.values().flat_map(|sheet| [sheet.origin.to_array(), sheet.m.center.to_array()]));
        places.extend(state.garment_history.values().map(|garment| garment.center.to_array()));
        for row in state.panel_packets.iter().flat_map(|p| &p[4..]).chain(state.garment_packets.iter().map(|p| &p[0])) {
            places.push([row[0], row[1], row[2]]);
        }
        places
    });
}

// ============================================================================
// 4. AtmosphereField Wind Coupling & Analytical Colliders
// ============================================================================

#[test]
fn atmosphere_field_wind_coupling_and_config_sphere_collider() {
    let mut proj = blank_project();
    let mut cfg = ClothConfig::default();
    cfg.wind_coupling = 1.0;
    cfg.colliders.push(ClothColliderConfig::Sphere {
        id: "ball".into(),
        follow: None,
        center: [0.0, 2.0, 0.35],
        radius: 0.45,
    });
    proj.game
        .plugin_configs
        .insert("cloth".into(), serde_json::to_value(&cfg).unwrap());

    let mut e = make_entity("banner", [0.0, 3.0, 0.0], None);
    attach_plugin_data(
        &mut e,
        "Fabric",
        json!({"wind": [0.0, 0.0, 0.0], "advection": 1.0, "climate": [0.0, 0.0, 1.0]}),
    );
    proj.scene.entities.push(e);

    let mut reg = PluginRegistry::new();
    reg.register(MockAtmoPlugin).unwrap();
    let mut other: BTreeMap<PluginId, Box<dyn PluginState>> = BTreeMap::new();
    other.insert(
        "atmosphere",
        Box::new(MockAtmoState {
            wind: Vec3::new(0.0, 0.0, 12.0),
        }),
    );

    let mut phys = build_physics(&proj);
    let stage = Stage::from_project(&proj);
    let mut poses = BTreeMap::new();
    let mut state = ClothPlugin
        .init(&InitCtx {
            project: &proj,
            config: &Value::Null,
            seed: 7,
        })
        .unwrap();

    for tick in 1..=8 {
        step_sim(
            &ClothPlugin,
            &mut state,
            &stage,
            &mut phys,
            &mut poses,
            &reg,
            &other,
            tick,
        );
    }

    let insp = run_query(
        &ClothPlugin,
        state.as_ref(),
        "inspect",
        json!({"target": "banner"}),
        &stage,
        &phys,
        &poses,
        &reg,
        8,
    );
    assert!((insp["wind"][2].as_f64().unwrap() - 12.0).abs() < 1e-3);
    assert!(insp["air"][2].as_f64().unwrap() > 10.0);
    // Cloth was blown into the analytical sphere collider at z=0.35 and recorded contacts.
    assert!(insp["contacts"].as_u64().unwrap() > 0);
}

// ============================================================================
// 5. PoseProvider Skeletal Bone Anchoring
// ============================================================================

#[test]
fn pose_provider_drives_skeletal_cloth_and_garment_anchors() {
    let mut proj = blank_project();
    let mut comps = minimal_indexed_components();
    // Switch MiniAnchors[0] to space = 3 (bone), node = 7, target = "actor"
    comps["MiniAnchors"]["spaces"] = json!([3, 0, 0, 0]);
    comps["MiniAnchors"]["nodes"] = json!([7, 0, 0, 0]);
    comps["MiniAnchors"]["targets"] = json!(["actor", null, null, null]);

    let mut actor = make_entity("actor", [0.0, 2.0, 0.0], None);
    for (k, v) in comps.as_object().unwrap() {
        attach_plugin_data(&mut actor, k, v.clone());
    }
    attach_plugin_data(
        &mut actor,
        "Garment",
        serde_json::to_value(GarmentComponent {
            joint: [1, 1, 7],
            ..Default::default()
        })
        .unwrap(),
    );
    proj.scene.entities.push(actor);

    let mut reg = PluginRegistry::new();
    reg.register(MockPosePlugin).unwrap();

    let mut other: BTreeMap<PluginId, Box<dyn PluginState>> = BTreeMap::new();
    let mut joints = BTreeMap::new();
    joints.insert(
        ("actor".to_string(), 7u32),
        Mat4::from_translation(Vec3::new(3.5, 4.0, -1.0)),
    );
    other.insert("character-animation", Box::new(MockPoseState { joints }));

    let mut phys = build_physics(&proj);
    let stage = Stage::from_project(&proj);
    let mut poses = BTreeMap::new();
    let mut state = ClothPlugin
        .init(&InitCtx {
            project: &proj,
            config: &Value::Null,
            seed: 9,
        })
        .unwrap();

    for tick in 1..=3 {
        // Move the bone along +X each tick
        let bone_x = 3.5 + tick as f32 * 0.2;
        other
            .get_mut("character-animation")
            .unwrap()
            .as_any_mut()
            .downcast_mut::<MockPoseState>()
            .unwrap()
            .joints
            .insert(
                ("actor".to_string(), 7u32),
                Mat4::from_translation(Vec3::new(bone_x, 4.0, -1.0)),
            );
        step_sim(
            &ClothPlugin,
            &mut state,
            &stage,
            &mut phys,
            &mut poses,
            &reg,
            &other,
            tick,
        );
    }

    let nodes = run_query(
        &ClothPlugin,
        state.as_ref(),
        "nodes",
        json!({"target": "actor"}),
        &stage,
        &phys,
        &poses,
        &reg,
        3,
    );
    assert_eq!(nodes["ready"], true);
    // Vertex 1 has local [0,0,0] in bone space -> must sit right at bone world position (4.1, 4.0, -1.0)!
    let v1 = &nodes["positions"][1];
    assert!((v1[0].as_f64().unwrap() - 4.1).abs() < 1e-3);
    assert!((v1[1].as_f64().unwrap() - 4.0).abs() < 1e-3);
    assert!((v1[2].as_f64().unwrap() - (-1.0)).abs() < 1e-3);

    // Cosmetic garment root also tracked the moving bone.
    let cloth = state.as_any().downcast_ref::<ClothState>().unwrap();
    assert_eq!(cloth.garment_packets.len(), 1);
    assert!((cloth.garment_packets[0][0][0] - 4.1).abs() < 1e-3);
}

// ============================================================================
// 6. Indexed Cloth Airflow, Material Override & Full Psychoscript Parity
// ============================================================================

#[test]
fn indexed_airflow_and_crease_material_overrides() {
    let cases: Value = serde_json::from_str(include_str!("../tests/cases.json")).unwrap();
    let crease_case = &cases[4]["case"];
    let mut proj = blank_project();
    let mut rig = make_entity("rig", [0.0, 3.0, 0.0], None);
    for (k, v) in crease_case["entities"][0]["components"].as_object().unwrap() {
        attach_plugin_data(&mut rig, k, v.clone());
    }
    proj.scene.entities.push(rig);

    let mut phys = build_physics(&proj);
    let stage = Stage::from_project(&proj);
    let mut poses = BTreeMap::new();
    let reg = PluginRegistry::new();
    let other = BTreeMap::new();
    let mut state = ClothPlugin
        .init(&InitCtx {
            project: &proj,
            config: &Value::Null,
            seed: 1,
        })
        .unwrap();

    // Exact match to `indexed_crease` in tests/cases.json:
    // region 196391361 (hem edge group) has no bending hinges -> rejected!
    let r1 = run_cmd(
        &ClothPlugin,
        state.as_mut(),
        "setMaterial",
        json!({"target": "rig", "region": 196391361, "property": 8, "value": 0.0}),
        &stage,
        &mut phys,
        &mut poses,
        &reg,
        &other,
        1,
    );
    assert_eq!(r1, json!({"accepted": false, "changed": 0, "recook": false}));

    // region 648973674 (interior crease edge group) has hinges -> accepted!
    let r2 = run_cmd(
        &ClothPlugin,
        state.as_mut(),
        "setMaterial",
        json!({"target": "rig", "region": 648973674, "property": 8, "value": 0.0}),
        &stage,
        &mut phys,
        &mut poses,
        &reg,
        &other,
        1,
    );
    assert_eq!(r2, json!({"accepted": true, "changed": 1, "recook": false}));

    // Airflow override
    let air_ack = run_cmd(
        &ClothPlugin,
        state.as_mut(),
        "airflow",
        json!({"target": "rig", "enabled": true, "mean": [1.0, 0.0, 5.0], "gust": [0.0, 1.0, 2.0], "sourceTick": 9, "responseTicks": 0}),
        &stage,
        &mut phys,
        &mut poses,
        &reg,
        &other,
        1,
    );
    assert_eq!(air_ack["accepted"], true);

    for tick in 1..=4 {
        step_sim(
            &ClothPlugin,
            &mut state,
            &stage,
            &mut phys,
            &mut poses,
            &reg,
            &other,
            tick,
        );
    }

    let flow = run_query(
        &ClothPlugin,
        state.as_ref(),
        "flow",
        json!({"target": "rig"}),
        &stage,
        &phys,
        &poses,
        &reg,
        4,
    );
    assert_eq!(flow["active"], true);
    assert_eq!(flow["sourceTick"], 9);
    assert_eq!(flow["wind"], json!([1.0, 1.0, 7.0]));

    let budget = run_query(
        &ClothPlugin,
        state.as_ref(),
        "budget",
        json!({"target": "rig"}),
        &stage,
        &phys,
        &poses,
        &reg,
        4,
    );
    assert_eq!(budget["ready"], true);
    assert_eq!(budget["authority"], true);
    assert_eq!(budget["vertices"], 9);
    assert_eq!(budget["triangles"], 8);

    // Exercise remaining query & command methods
    let att = run_query(
        &ClothPlugin,
        state.as_ref(),
        "attachment",
        json!({"target": "rig", "attachment": 845761475u32}),
        &stage,
        &phys,
        &poses,
        &reg,
        4,
    );
    assert_eq!(att["available"], true);
    assert_eq!(att["attached"], true);
    assert_eq!(att["pinned"], 3);

    let contacts = run_query(
        &ClothPlugin,
        state.as_ref(),
        "contacts",
        json!({"target": "rig"}),
        &stage,
        &phys,
        &poses,
        &reg,
        4,
    );
    assert_eq!(contacts["ready"], true);

    let events = run_query(
        &ClothPlugin,
        state.as_ref(),
        "events",
        json!({"target": "rig", "offset": 0}),
        &stage,
        &phys,
        &poses,
        &reg,
        4,
    );
    assert_eq!(events["ready"], true);
    assert_eq!(events["count"], 0);
}

// ============================================================================
// 7. Deterministic Binary Snapshot / Restore Bit-Exact Replay & Level Carry
// ============================================================================

#[test]
fn ground_and_3d_slab_colliders_carry_cloth_from_above_and_below() {
    use crate::contact::{Environment, GroundSample, Obstacle};
    let flat: world::Terrain =
        serde_json::from_value(json!({"form": "flat", "elevation": 3})).unwrap();
    let void_land: world::Terrain =
        serde_json::from_value(json!({"form": "void", "water": "dry"})).unwrap();
    let mut physics = Physics::new(PhysicsConfig::default()).unwrap();
    physics
        .insert(
            "upper_slab",
            &world::Body {
                kind: world::BodyKind::Static,
                shape: world::physics::Shape::Box {
                    half_extents: [5.0, 0.05, 5.0],
                },
                ..world::Body::default()
            },
            [9.0, 2.95, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        )
        .unwrap();
    let slab = Obstacle::read(&physics, Some("upper_slab"));
    let fabric = crate::schema::PanelFabric::from(&FabricComponent {
        terrain: true,
        ..Default::default()
    });
    let clear = fabric.clearance;

    // On flat heightfield ground, cloth settles above elevation = 3.
    let at = [Vec3::new(9.0, 3.2, 0.0); crate::pattern::N];
    let env = Environment::load(&fabric, "sheet", &at, &physics, &flat, &[]);
    let mut q = Vec3::new(9.0, 2.0, 0.0);
    env.project(&mut q, 0, &fabric);
    assert!((q.y - (3.0 + clear)).abs() < 1e-5, "flat ground: {}", q.y);

    // On a Void baseline with a 3D static upper slab (y in [2.9, 3.0], x in [4, 14]),
    // cloth collides from above and below the slab while falling freely through the open shaft at x = 0.
    for (x, to, rest) in [
        (9.0, 2.97, 3.0 + clear),
        (9.0, 0.5, 0.5),
        (9.0, 2.92, 2.9 - clear),
        (0.0, 2.0, 2.0),
    ] {
        let at = [Vec3::new(x, to, 0.0); crate::pattern::N];
        let env = Environment::load(&fabric, "sheet", &at, &physics, &void_land, &[slab]);
        let mut q = Vec3::new(x, to, 0.0);
        env.project(&mut q, 0, &fabric);
        assert!((q.y - rest).abs() < 1e-5, "{x} {to}: got {}, want {rest}", q.y);
    }

    // Cloth can hang on an entity that never moves. Its height counts from flat ground too.
    let mut proj = blank_project();
    proj.game.terrain = Some(flat.clone());
    proj.scene.entities.push(make_entity("post", [9.0, 2.0, 0.0], None));
    let state = ClothState::from_project(&proj, ClothConfig::default(), 1).unwrap();
    assert_eq!(state.entity_poses["post"].translation, Vec3::new(9.0, 5.0, 0.0));

    // Flat ground has ground without legacy below-sheet ceilings; Void has no heightfield ground.
    let deep = Vec3::new(9.0, -9.0, 0.0);
    let ground = GroundSample::sample(&flat, deep, deep);
    assert!(ground.has_ground && !ground.below);
    assert!(!GroundSample::sample(&void_land, deep, deep).has_ground);
}

#[test]
fn deterministic_snapshot_restore_bit_exact_replay_and_carry() {
    let mut proj = blank_project();
    let mut panel = make_entity("banner", [0.0, 3.0, 0.0], None);
    attach_plugin_data(
        &mut panel,
        "Fabric",
        json!({"wind": [1.5, 0.0, 6.0], "climate": [0.0, 0.0, 0.0]}),
    );
    let mut sheet = make_entity("flag", [3.0, 2.0, 0.0], None);
    for (k, v) in minimal_indexed_components().as_object().unwrap() {
        attach_plugin_data(&mut sheet, k, v.clone());
    }
    proj.scene.entities.extend([panel, sheet]);

    let stage = Stage::from_project(&proj);
    let reg = PluginRegistry::new();
    let other = BTreeMap::new();

    let mut phys_a = build_physics(&proj);
    let mut poses_a = BTreeMap::new();
    let mut state_a = ClothPlugin
        .init(&InitCtx {
            project: &proj,
            config: &Value::Null,
            seed: 123,
        })
        .unwrap();

    for tick in 1..=5 {
        step_sim(
            &ClothPlugin,
            &mut state_a,
            &stage,
            &mut phys_a,
            &mut poses_a,
            &reg,
            &other,
            tick,
        );
    }

    let snap = state_a.snapshot();
    assert_eq!(&snap[0..4], b"PECL");
    assert_eq!(u32::from_le_bytes(snap[4..8].try_into().unwrap()), 2);

    // Restore into a fresh state and verify bit-exact snapshot + replay over ticks 6..=10.
    let mut state_b = ClothPlugin
        .init(&InitCtx {
            project: &proj,
            config: &Value::Null,
            seed: 123,
        })
        .unwrap();
    state_b.restore(&snap).unwrap();
    assert_eq!(state_b.snapshot(), snap);

    let mut phys_b = phys_a.clone();
    let mut poses_b = poses_a.clone();
    for tick in 6..=10 {
        step_sim(
            &ClothPlugin,
            &mut state_a,
            &stage,
            &mut phys_a,
            &mut poses_a,
            &reg,
            &other,
            tick,
        );
        step_sim(
            &ClothPlugin,
            &mut state_b,
            &stage,
            &mut phys_b,
            &mut poses_b,
            &reg,
            &other,
            tick,
        );
    }
    assert_eq!(state_a.snapshot(), state_b.snapshot());
    assert_eq!(state_a.digest(), state_b.digest());

    // Corrupt snapshots must be rejected cleanly.
    assert!(state_b.restore(b"BAD!").is_err());
    assert!(state_b.restore(&snap[..12]).is_err());

    // Negative zero normalization check: -0.0 and +0.0 serialize identically.
    let mut st_neg = state_a.as_any().downcast_ref::<ClothState>().unwrap().clone();
    st_neg.panels.get_mut("banner").unwrap().v[0] = Vec3::new(-0.0, -0.0, -0.0);
    let mut st_pos = st_neg.clone();
    st_pos.panels.get_mut("banner").unwrap().v[0] = Vec3::new(0.0, 0.0, 0.0);
    assert_eq!(st_neg.snapshot(), st_pos.snapshot());

    // Level carry transfers named entities.
    let mut next_state = ClothPlugin
        .init(&InitCtx {
            project: &proj,
            config: &Value::Null,
            seed: 999,
        })
        .unwrap();
    let mut carry = world::levels::Carry::default();
    carry.entities.insert("banner".into());
    ClothPlugin
        .carry(state_a.as_ref(), next_state.as_mut(), &carry)
        .unwrap();
    let next_cloth = next_state.as_any().downcast_ref::<ClothState>().unwrap();
    let old_cloth = state_a.as_any().downcast_ref::<ClothState>().unwrap();
    assert_eq!(
        next_cloth.panels["banner"].x,
        old_cloth.panels["banner"].x
    );
}

/// Build an arbitrary `cols × rows` quad grid indexed cloth surface (`(cols+1)*(rows+1)` vertices,
/// `2*cols*rows` triangles) pinned along the top row (`j == 0`) with unpacked 32-bit render indices.
fn build_grid_indexed_components(cols: usize, rows: usize) -> Value {
    let nx = cols + 1;
    let ny = rows + 1;
    let n = nx * ny;
    let mut rest = Vec::with_capacity(n);
    let mut uv = Vec::with_capacity(n);
    for j in 0..ny {
        for i in 0..nx {
            let u = i as f32 / cols as f32;
            let v = j as f32 / rows as f32;
            rest.push([u - 0.5, -v, 0.0]);
            uv.push([u, 1.0 - v]);
        }
    }

    let mut faces = Vec::with_capacity(cols * rows * 6);
    let mut tri_list = Vec::with_capacity(cols * rows * 2);
    for j in 0..rows {
        for i in 0..cols {
            let a = j * nx + i;
            let b = a + 1;
            let c = a + nx;
            let d = c + 1;
            tri_list.push([a, c, b]);
            tri_list.push([b, c, d]);
            faces.extend([a as u32, c as u32, b as u32, b as u32, c as u32, d as u32]);
        }
    }

    let mut sides: BTreeMap<(usize, usize), Vec<(usize, usize, usize)>> = BTreeMap::new();
    let mut first_bind: Vec<Option<[f32; 4]>> = vec![None; n];
    let mut mass = vec![0.0f32; n];
    for (ti, &[a, b, c]) in tri_list.iter().enumerate() {
        let pa = Vec3::from_array(rest[a]);
        let pb = Vec3::from_array(rest[b]);
        let pc = Vec3::from_array(rest[c]);
        let area = (pb - pa).cross(pc - pa).length() * 0.5;
        let share = area * 0.24 / 3.0;
        mass[a] += share;
        mass[b] += share;
        mass[c] += share;
        let tri = [a, b, c];
        for k in 0..3 {
            let u = tri[k];
            let v = tri[(k + 1) % 3];
            sides.entry((u.min(v), u.max(v))).or_default().push((u, v, ti));
            if first_bind[u].is_none() {
                first_bind[u] = Some([
                    ti as f32,
                    f32::from(u8::from(k == 1)),
                    f32::from(u8::from(k == 2)),
                    0.0,
                ]);
            }
        }
    }

    let mut links = Vec::with_capacity(sides.len() * 2);
    let mut directions = Vec::with_capacity(sides.len());
    let mut hinges = Vec::new();
    for (&(a, b), incident) in &sides {
        links.push(a as u32);
        links.push(b as u32);
        let du = uv[b][0] - uv[a][0];
        let dv = uv[b][1] - uv[a][1];
        let mag = (du * du + dv * dv).sqrt();
        directions.push(if mag > 1e-6 { [du / mag, dv / mag] } else { [1.0, 0.0] });
        if incident.len() == 2 {
            let (p, q, f0) = incident[0];
            let (_, _, f1) = incident[1];
            let opp = |fi: usize| tri_list[fi].into_iter().find(|&x| x != p && x != q).unwrap();
            hinges.extend([p as u32, q as u32, opp(f0) as u32, opp(f1) as u32]);
        }
    }
    let edges = sides.len();
    let bends = hinges.len() / 4;

    let mut slots = vec![0u32; n];
    let mut local = vec![[0.0f32; 3]; n];
    let normal = vec![[0.0f32, 0.0, 1.0]; n];
    let mut weight = vec![0.0f32; n];
    let mut region = vec![0u32; n];
    for i in 0..nx {
        slots[i] = 1;
        local[i] = rest[i];
        weight[i] = 1.0;
        region[i] = 1001;
    }

    let map_a: Vec<[f32; 4]> = first_bind.into_iter().map(|b| b.unwrap()).collect();

    json!({
        "Fabric": {
            "width": 1.0,
            "height": 1.0,
            "wind": [0.0, 0.0, 6.0],
            "climate": [0.0, 0.0, 0.0],
            "terrain": false,
        },
        "Surface": {
            "version": 1,
            "topology": 987_654_321u32,
            "binding": 123_456_789u32,
            "vertices": n,
            "triangles": tri_list.len(),
            "edges": edges,
            "bends": bends,
            "rest": rest,
            "uv": uv,
            "faces": faces,
            "links": links,
            "hinges": hinges,
            "directions": directions,
            "active": true,
            "authority": true,
            "substeps": 2,
            "iterations": 2,
            "contactBudget": 256,
            "collisionGroup": 1,
            "collisionMask": u32::MAX,
            "teleport": 3.0,
        },
        "Textile": {
            "fabric": vec![[0.24f32, 0.0035, 0.41, 1.1]; n],
            "mass": mass,
            "compliance": vec![[5e-5f32, 2e-5, 1.8e-4, 0.0]; edges],
            "bend": vec![0.12f32; bends],
            "grain": vec![[1.0f32, 0.0]; edges],
            "region": region,
            "edgeGroup": vec![0u32; edges],
        },
        "Anchors": {
            "count": 1,
            "ids": [777u32],
            "targets": [null],
            "spaces": [0],
            "nodes": [0],
            "modes": [0],
            "auto": [false],
            "params": [[0.0, 0.0, 0.0, 0.0]],
            "slots": slots,
            "local": local,
            "normal": normal,
            "weight": weight,
        },
        "Render": {
            "vertices": n,
            "triangles": tri_list.len(),
            "uv": uv,
            "mapA": map_a,
            "indices": faces,
        },
    })
}

#[test]
fn large_256_vertex_cloth_and_1024_max_panels_validate_step_and_snapshot_cleanly() {
    // 1) Verify lifted ClothConfig ceilings (maxPanels = 1024, maxSheets = 512, maxGarments = 8192)
    let mut cfg = ClothConfig::default();
    cfg.max_panels = 1024;
    cfg.max_sheets = 512;
    cfg.max_garments = 8192;
    cfg.vertex_budget = 65_536;
    cfg.work_budget = 1_000_000_000;
    cfg.scene_cast_budget = 16_384;
    assert!(cfg.validate().is_ok());

    // 2) Build a 16x16 grid cloth surface (256 vertices > legacy 96, 450 tris > 160, 705 edges > 256, 645 bends > 224)
    let mut proj = blank_project();
    proj.game.plugin_configs.insert(
        "cloth".into(),
        serde_json::to_value(&cfg).unwrap(),
    );
    let mut banner = make_entity("banner256", [0.0, 2.5, 0.0], None);
    let comps = build_grid_indexed_components(15, 15);
    for (k, v) in comps.as_object().unwrap() {
        attach_plugin_data(&mut banner, k, v.clone());
    }
    proj.scene.entities.push(banner);

    let issues = ClothPlugin.validate_project(&proj);
    assert!(issues.is_empty(), "unexpected validation issues: {issues:?}");

    let mut phys_a = build_physics(&proj);
    let stage = Stage::from_project(&proj);
    let mut poses_a = BTreeMap::new();
    let reg = PluginRegistry::new();
    let other = BTreeMap::new();

    let mut state_a = ClothPlugin
        .init(&InitCtx {
            project: &proj,
            config: &Value::Null,
            seed: 42,
        })
        .unwrap();

    for tick in 1..=5 {
        step_sim(
            &ClothPlugin,
            &mut state_a,
            &stage,
            &mut phys_a,
            &mut poses_a,
            &reg,
            &other,
            tick,
        );
    }

    // Verify queries report all 256 vertices, 450 triangles, dynamic GPU packet bytes, and wind billow
    let nodes = run_query(
        &ClothPlugin,
        state_a.as_ref(),
        "nodes",
        json!({"target": "banner256"}),
        &stage,
        &phys_a,
        &poses_a,
        &reg,
        5,
    );
    assert_eq!(nodes["ready"], true);
    assert_eq!(nodes["count"], 256);
    assert_eq!(nodes["positions"].as_array().unwrap().len(), 256);
    // Bottom corner (index 255) billows forward (+Z) under +6 m/s wind
    let hem_z = nodes["positions"][255][2].as_f64().unwrap();
    assert!(hem_z > 1e-4, "expected +Z wind deflection on 256-vertex cloth, got {hem_z}");

    let mesh = run_query(
        &ClothPlugin,
        state_a.as_ref(),
        "mesh",
        json!({"target": "banner256"}),
        &stage,
        &phys_a,
        &poses_a,
        &reg,
        5,
    );
    assert_eq!(mesh["ready"], true);
    assert_eq!(mesh["positions"].as_array().unwrap().len(), 256);

    let budget = run_query(
        &ClothPlugin,
        state_a.as_ref(),
        "budget",
        json!({"target": "banner256"}),
        &stage,
        &phys_a,
        &poses_a,
        &reg,
        5,
    );
    assert_eq!(budget["vertices"], 256);
    assert_eq!(budget["triangles"], 450);
    assert_eq!(budget["renderVertices"], 256);
    assert_eq!(budget["renderFaces"], 450);
    assert!(budget["bytes"].as_u64().unwrap() > 0);

    // Verify bit-exact snapshot / restore and deterministic replay over ticks 6..=10!
    let snap = state_a.snapshot();
    assert_eq!(&snap[0..4], b"PECL");
    let mut state_b = ClothPlugin
        .init(&InitCtx {
            project: &proj,
            config: &Value::Null,
            seed: 42,
        })
        .unwrap();
    state_b.restore(&snap).unwrap();
    assert_eq!(state_b.snapshot(), snap);
    assert_eq!(state_b.digest(), state_a.digest());

    let mut phys_b = phys_a.clone();
    let mut poses_b = poses_a.clone();
    for tick in 6..=10 {
        step_sim(
            &ClothPlugin,
            &mut state_a,
            &stage,
            &mut phys_a,
            &mut poses_a,
            &reg,
            &other,
            tick,
        );
        step_sim(
            &ClothPlugin,
            &mut state_b,
            &stage,
            &mut phys_b,
            &mut poses_b,
            &reg,
            &other,
            tick,
        );
        assert_eq!(
            state_a.digest(),
            state_b.digest(),
            "256-vertex cloth replay diverged at tick {tick}"
        );
    }
}

// ============================================================================
// 8. Native WGSL Shader Hygiene & `naga` Validation
// ============================================================================

#[test]
fn shaders_contain_no_legacy_macros_or_inv_screen_hacks() {
    let raw_shaders = [
        ("lighting.wgsl", include_str!("../shaders/lighting.wgsl")),
        ("wardrobe.wgsl", include_str!("../shaders/wardrobe.wgsl")),
        ("garments.wgsl", include_str!("../shaders/garments.wgsl")),
        ("woven.wgsl", include_str!("../shaders/woven.wgsl")),
        ("indexed.wgsl", include_str!("../shaders/indexed.wgsl")),
        ("scatter.wgsl", include_str!("../shaders/scatter.wgsl")),
    ];
    for (name, src) in raw_shaders {
        assert!(
            !src.contains("oe:repeat"),
            "{name} still contains legacy oe:repeat macro"
        );
        assert!(
            !src.contains("oe.screen.zw"),
            "{name} still contains legacy oe.screen.zw"
        );
        assert!(
            !src.contains("oe_local_light"),
            "{name} still contains legacy oe_local_light"
        );
        assert!(
            !src.contains("oe_surface"),
            "{name} still contains legacy oe_surface"
        );
    }

    // Always validate standalone compute shaders via naga even without `--features render`.
    for (name, src) in [
        ("wardrobe.wgsl", include_str!("../shaders/wardrobe.wgsl")),
        ("scatter.wgsl", include_str!("../shaders/scatter.wgsl")),
    ] {
        let module = naga::front::wgsl::parse_str(src)
            .unwrap_or_else(|e| panic!("{name} WGSL parse error:\n{}", e.emit_to_string(src)));
        let mut validator = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        );
        validator
            .validate(&module)
            .unwrap_or_else(|e| panic!("{name} WGSL validation error:\n{}", e.emit_to_string(src)));
    }
}

#[cfg(feature = "render")]
#[test]
fn all_six_linked_wgsl_shaders_pass_naga_validation() {
    let mut validator = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    );
    for (name, src) in crate::render::shaders::all_linked_shaders() {
        let module = naga::front::wgsl::parse_str(&src)
            .unwrap_or_else(|e| panic!("{name} parse error:\n{}", e.emit_to_string(&src)));
        validator
            .validate(&module)
            .unwrap_or_else(|e| panic!("{name} validation error:\n{}", e.emit_to_string(&src)));
    }
}

#[cfg(all(feature = "render", not(target_arch = "wasm32")))]
#[test]
fn live_wgpu_cloth_pipelines_and_passes_validate() {
    use render::plugin::{
        FrameView, GpuCtx, RenderPassCtx, RenderPlugin, RenderStage,
        create_plugin_frame_bind_group_layout,
    };

    let Some((device, queue)) = crate::xpbd::tests::gpu() else { return };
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

    // Active project with panel + sheet + garment
    let mut proj = blank_project();
    let mut e1 = make_entity("banner", [0.0, 3.0, 0.0], None);
    attach_plugin_data(&mut e1, "Fabric", json!({"wind": [0.0, 0.0, 4.0]}));
    let mut e2 = make_entity("flag", [2.0, 2.0, 0.0], None);
    for (k, v) in minimal_indexed_components().as_object().unwrap() {
        attach_plugin_data(&mut e2, k, v.clone());
    }
    // Also add a 256-vertex (16x16 grid) sheet to verify dynamic GPU buffer growth & variable-length ABI!
    let mut e2_big = make_entity("banner256", [4.0, 2.5, 0.0], None);
    for (k, v) in build_grid_indexed_components(15, 15).as_object().unwrap() {
        attach_plugin_data(&mut e2_big, k, v.clone());
    }
    let mut e3 = make_entity("hero", [-2.0, 1.5, 0.0], None);
    attach_plugin_data(
        &mut e3,
        "Garment",
        serde_json::to_value(GarmentComponent::default()).unwrap(),
    );
    proj.scene.entities.extend([e1, e2, e2_big, e3]);

    assert!(RenderPlugin::is_active(&ClothPlugin, &proj));
    let mut render_inst = ClothPlugin.create(&gpu, &proj).unwrap();

    // Step simulation once to populate panel_packets, indexed packets, and garment_packets.
    let mut phys = build_physics(&proj);
    let stage = Stage::from_project(&proj);
    let mut poses = BTreeMap::new();
    let reg = PluginRegistry::new();
    let other = BTreeMap::new();
    let mut sim_state = ClothPlugin
        .init(&InitCtx {
            project: &proj,
            config: &Value::Null,
            seed: 1,
        })
        .unwrap();
    step_sim(
        &ClothPlugin,
        &mut sim_state,
        &stage,
        &mut phys,
        &mut poses,
        &reg,
        &other,
        1,
    );

    let frame = FrameView {
        eye: Vec3::new(0.0, 2.0, 6.0),
        dt: 1.0 / 60.0,
        tick: 1,
        alpha: 1.0,
        ..Default::default()
    };
    render_inst.prepare(&gpu, Some(sim_state.as_ref()), &frame);
    let report = render_inst.report();
    assert_eq!(report["panels"], 1);
    assert_eq!(report["sheets"], 2);
    assert_eq!(report["garments"], 1);

    // Encode VertexDeform compute pass (wardrobe + scatter) and verify zero wgpu validation errors.
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("pe-cloth.test.encoder"),
    });
    let hdr_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test.hdr"),
        size: wgpu::Extent3d {
            width: 64,
            height: 64,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let motion_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test.motion"),
        size: wgpu::Extent3d {
            width: 64,
            height: 64,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let depth_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test.depth"),
        size: wgpu::Extent3d {
            width: 64,
            height: 64,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let dummy_frame_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("test.frame"),
        size: 65536,
        usage: wgpu::BufferUsages::UNIFORM,
        mapped_at_creation: false,
    });
    let dummy_storage = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("test.storage"),
        size: 256,
        usage: wgpu::BufferUsages::STORAGE,
        mapped_at_creation: false,
    });
    let dummy_cmp = device.create_sampler(&wgpu::SamplerDescriptor {
        compare: Some(wgpu::CompareFunction::LessEqual),
        ..Default::default()
    });
    let dummy_filt = device.create_sampler(&wgpu::SamplerDescriptor {
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    let dummy_2d = device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("test.2d"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
        .create_view(&wgpu::TextureViewDescriptor::default());
    let dummy_2d_arr = device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("test.2d_arr"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 2,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
        .create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
    let dummy_depth_arr = device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("test.depth_arr"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 2,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
        .create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
    let frame_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("test.frame_bg"),
        layout: &group0_layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: dummy_frame_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::Sampler(&dummy_cmp),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: dummy_storage.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 13,
                resource: dummy_storage.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 22,
                resource: wgpu::BindingResource::TextureView(&dummy_2d),
            },
            wgpu::BindGroupEntry {
                binding: 23,
                resource: wgpu::BindingResource::Sampler(&dummy_filt),
            },
            wgpu::BindGroupEntry {
                binding: 28,
                resource: dummy_storage.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 29,
                resource: dummy_storage.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 33,
                resource: wgpu::BindingResource::TextureView(&dummy_depth_arr),
            },
            wgpu::BindGroupEntry {
                binding: 34,
                resource: wgpu::BindingResource::Sampler(&dummy_cmp),
            },
            wgpu::BindGroupEntry {
                binding: 37,
                resource: wgpu::BindingResource::TextureView(&dummy_depth_arr),
            },
            wgpu::BindGroupEntry {
                binding: 39,
                resource: wgpu::BindingResource::TextureView(&dummy_depth_arr),
            },
            wgpu::BindGroupEntry {
                binding: 44,
                resource: dummy_frame_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 45,
                resource: wgpu::BindingResource::TextureView(&dummy_2d_arr),
            },
            wgpu::BindGroupEntry {
                binding: 46,
                resource: dummy_frame_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 47,
                resource: wgpu::BindingResource::TextureView(&dummy_2d),
            },
        ],
    });
    let hdr_view = hdr_tex.create_view(&Default::default());
    let motion_view = motion_tex.create_view(&Default::default());
    let depth_view = depth_tex.create_view(&Default::default());
    let pass_ctx = RenderPassCtx {
        device: &device,
        queue: &queue,
        frame_uniform: &dummy_frame_buf,
        frame_bind_group: &frame_bg,
        hdr_color_view: &hdr_view,
        hdr_color_texture: &hdr_tex,
        depth_view: &depth_view,
        depth_texture: &depth_tex,
        motion_view: &motion_view,
        sampler_repeat: &dummy_filt,
        sampler_clamp: &dummy_filt,
        shadow_near_view: None,
        shadow_far_view: None,
        shadow_filter_sampler: None,
        lights_buffer: None,
        light_clusters_buffer: None,
        box_bvh_buffer: None,
        vertex_delta_buffer: None,
        extent: [64, 64],
    };

    render_inst.encode(RenderStage::VertexDeform, &mut encoder, &pass_ctx);
    render_inst.encode(RenderStage::Opaque, &mut encoder, &pass_ctx);
    queue.submit(Some(encoder.finish()));

    if let Some(err) = crate::xpbd::tests::wait(None, scope.pop()) {
        panic!("pe-cloth wgpu pipeline/pass creation or encoding failed validation: {err}");
    }
}

// ============================================================================
// 9. Ported Cooker Tests (`cook/tool_tests.rs`) & `AuthorPlugin` Tests
// ============================================================================

#[cfg(feature = "author")]
mod author_tests {
    use super::*;
    use crate::author::{CookProduct, canonical_sha256, cook_tool, describe_cloth, stable_token};
    use engine::plugin::{AuthorPlugin, CommandRegistry, SchemaRegistry};

    fn run(method: &str, args: Value) -> (Value, Vec<CookProduct>) {
        cook_tool(method, &args).unwrap()
    }

    fn read_prod(list: &[CookProduct], id: &str) -> Value {
        list.iter().find(|p| p.id == id).unwrap().json()
    }

    #[test]
    fn examples_execute() {
        let schema = describe_cloth().unwrap();
        for (method, tool) in schema["methods"].as_object().unwrap() {
            let _ = run(method, tool["example"].clone());
        }
    }

    #[test]
    fn templates_match_installed_patterns() {
        for (preset, n, f) in [
            ("banner", 20, 24),
            ("sheet", 36, 50),
            ("sail", 54, 64),
            ("curtain", 32, 42),
            ("net", 36, 42),
            ("cape", 49, 72),
        ] {
            let (report, products) = run("create", json!({"preset": preset}));
            assert_eq!(report["counts"]["nodes"], n);
            assert_eq!(report["counts"]["triangles"], f);
            assert_eq!(report["layout"], "full");
            assert_eq!(report["probeAvailable"], true);
            let source = read_prod(&products, "source");
            let records = read_prod(&products, "records");
            assert_eq!(canonical_sha256(&records).unwrap(), report["assetSha256"]);
            assert_eq!(
                read_prod(&products, "probe")["case"]["entities"][0]["components"],
                records
            );
            let (second, derived) = run("compile", json!({"source": source}));
            assert_eq!(report, second);
            assert_eq!(read_prod(&derived, "records"), records);
            if preset == "net" {
                assert_eq!(report["diagnostics"]["boundaryLoops"], 5);
            }
            if preset == "sail" {
                assert_eq!(records["Stitches"]["count"], 9);
                assert_eq!(records["Stitches"]["segment"][8], 8);
                assert_eq!(
                    records["Stitches"]["seam"][0],
                    stable_token("curved").unwrap()
                );
            }
        }
    }

    #[test]
    fn identity_channels_and_patch_replay() {
        let (a, products) = run(
            "create",
            json!({"preset": "sheet", "shape": {"rows": 2, "columns": 2}}),
        );
        let src = read_prod(&products, "source");
        let records = read_prod(&products, "records");
        assert_eq!(a["layout"], "mini");
        assert_eq!(records["MiniSurface"]["rest"].as_array().unwrap().len(), 16);
        assert_eq!(
            records["MiniTextile"]["compliance"]
                .as_array()
                .unwrap()
                .len(),
            40
        );
        assert!(records["MiniRender"].get("mapB").is_none());
        let (b, edited) = run(
            "edit",
            json!({"source": src, "patch": {"material": {"density": 0.43}}, "expected": a["sourceSha256"]}),
        );
        assert_ne!(a["assetSha256"], b["assetSha256"]);
        assert_eq!(a["binding"], b["binding"]);
        assert!((b["massKg"].as_f64().unwrap() - 0.43).abs() < 1e-9);
        let (undo, _) = run(
            "edit",
            json!({"source": read_prod(&edited, "source"), "patch": {"material": null}}),
        );
        assert_eq!(a, undo);
        let (c, _) = run("edit", json!({"source": src, "patch": {"attachments": []}}));
        assert_eq!(a["topology"], c["topology"]);
        assert_ne!(a["binding"], c["binding"]);
    }

    #[test]
    fn steady_loading() {
        let (a, _) = run(
            "load",
            json!({"source": {"schema": 1, "preset": "sheet"}, "wind": [0, 0, 8]}),
        );
        let z = a["load"]["forceN"][2].as_f64().unwrap();
        assert!((z - 0.6125 * 1.18 * 64.0).abs() < 1e-8);
        assert!((a["load"]["torqueNm"][0].as_f64().unwrap() + z * 0.5).abs() < 1e-8);
        assert!(a["load"]["firstTick60HzN"][2].as_f64().unwrap() < z);
    }

    #[test]
    fn malformed_input_fails_without_products() {
        for args in [
            json!({"preset": "bad"}),
            json!({"fabric": {"wind": [0, 0, 41]}}),
            json!({"solver": {"iterations": 0}}),
            json!({"preset": "sheet", "compact": "mini"}),
            json!({"mesh": {"positions": [[0,0,0],[1,0,0],[0,1,0],[1,1,0]], "triangles": [[0,1,2],[1,2,3]]}}),
            json!({"attachments": [{"id": "a", "group": "rail"}, {"id": "b", "group": "rail"}]}),
        ] {
            assert!(cook_tool("create", &args).is_err());
        }
    }

    #[test]
    fn cooker_handles_256_vertex_and_over_1024_vertex_cloth_surfaces() {
        // 16x16 vertices (15x15 cells -> 256 verts, 450 tris, 705 edges, 645 bends)
        let (report, products) = run(
            "create",
            json!({"preset": "sheet", "shape": {"columns": 15, "rows": 15}}),
        );
        assert_eq!(report["valid"], true);
        assert_eq!(report["counts"]["nodes"], 256);
        assert_eq!(report["counts"]["triangles"], 450);
        assert_eq!(report["layout"], "full");
        let records = read_prod(&products, "records");
        assert_eq!(records["Surface"]["vertices"], 256);
        assert_eq!(records["Surface"]["rest"].as_array().unwrap().len(), 256);

        // Cape with selfContact enabled (previously rejected by legacy 3,850,000 work ceiling)
        let (cape_rep, _) = run(
            "create",
            json!({"preset": "cape", "solver": {"selfContact": true}}),
        );
        assert_eq!(cape_rep["valid"], true);

        // 33x33 vertices (1089 verts > 1024 -> uses unpacked 32-bit `indices` instead of 10-bit `faces`)
        let (big_rep, big_prods) = run(
            "create",
            json!({"preset": "sheet", "shape": {"columns": 32, "rows": 32}}),
        );
        assert_eq!(big_rep["valid"], true);
        assert_eq!(big_rep["counts"]["nodes"], 1089);
        let big_records = read_prod(&big_prods, "records");
        assert_eq!(big_records["Render"]["vertices"], 1089);
        assert_eq!(
            big_records["Render"]["indices"].as_array().unwrap().len(),
            32 * 32 * 2 * 3
        );
    }

    #[test]
    fn author_plugin_registers_commands_schemas_and_patch_ops() {
        let mut cmds = CommandRegistry::new();
        ClothPlugin.register_commands(&mut cmds).unwrap();
        for expected in [
            "cloth.describe",
            "cloth.create",
            "cloth.edit",
            "cloth.validate",
            "cloth.compile",
            "cloth.load",
            "cloth.configure",
            "cloth.clear",
            "cloth.inspect",
        ] {
            assert!(cmds.get(expected).is_some(), "missing command {expected}");
        }

        let mut schemas = SchemaRegistry::new();
        ClothPlugin.register_schemas(&mut schemas).unwrap();
        assert_eq!(schemas.len(), 16);
        assert!(schemas.get("cloth.Fabric").is_some());
        assert!(schemas.get("cloth.Garment").is_some());

        let mut proj = blank_project();
        ClothPlugin
            .patch_op(
                "cloth.configure",
                &json!({"value": {"substeps": 3, "maxPanels": 128, "wind": [2.0, 0.0, 4.0]}}),
                &mut proj,
            )
            .unwrap()
            .unwrap();
        assert!(ClothPlugin.is_active(&proj));
        assert_eq!(proj.game.plugin_configs["cloth"]["substeps"], 3);

        let mut issues = Vec::new();
        AuthorPlugin::validate_project(&ClothPlugin, &proj, &mut issues);
        assert!(issues.is_empty());

        ClothPlugin
            .patch_op("cloth.clear", &json!({}), &mut proj)
            .unwrap()
            .unwrap();
        assert!(!ClothPlugin.is_active(&proj));

        // Lifted cook_load wind cap (48 -> 340 m/s): 120 m/s succeeds, 350 m/s fails.
        let (high_wind, _) = run(
            "load",
            json!({"source": {"schema": 1, "preset": "sheet"}, "wind": [0, 0, 120]}),
        );
        assert!(high_wind["load"]["forceN"][2].as_f64().unwrap() > 1000.0);
        assert!(
            cook_tool(
                "load",
                &json!({"source": {"schema": 1, "preset": "sheet"}, "wind": [0, 0, 350]})
            )
            .is_err()
        );
    }
}

#[test]
fn cloth_display_triangle_u32_packing_exceeds_legacy_96_vertex_base96_limit() {
    use crate::indexed::{Sheet, SheetLayout, zero_deformation_packet};
    use crate::levels;
    use crate::records::{Data, Render, Surface};
    use crate::schema::{PanelFabric, QualityRangeComponent};

    // Reconstructed display mesh with 300 vertices (> 96 legacy base-96 AND > 255 u8 limit)
    // driven by a 64-vertex lower simulation sheet.
    let sim_n: u32 = 64;
    let display_n: u32 = 300;
    let rv: u32 = 300;
    let rf: u32 = 100;

    let mut d = Data::default();
    d.level = 2;
    d.display = display_n;
    d.surface = Box::new(Surface {
        vertices: sim_n,
        triangles: 2,
        faces: vec![0, 1, 2, 1, 2, 3],
        ..Default::default()
    });
    let mut display_faces = Vec::with_capacity(rv as usize);
    let mut map = Vec::with_capacity(rv as usize);
    let mut uv = Vec::with_capacity(rv as usize);
    for v in 0..rv {
        let a = v % display_n;
        let b = (v + 1) % display_n;
        let c = (v + 2) % display_n;
        display_faces.push([a, b, c]);
        map.push([v as f32, 0.25, 0.25, 0.0]);
        uv.push([0.0, 0.0]);
    }
    let mut face_indices = Vec::with_capacity((rf * 3) as usize);
    for f in 0..rf {
        face_indices.extend_from_slice(&[f % rv, (f + 1) % rv, (f + 2) % rv]);
    }
    d.render = Box::new(Render {
        vertices: rv,
        triangles: rf,
        uv,
        map,
        face_indices,
        display_faces,
    });

    // Verify triangle resolution for indices well beyond 96 (e.g., 298, 299, 0).
    assert!(levels::valid_triangle(&d, 298.0));
    assert_eq!(levels::resolve_display_triangle(&d, 298.0), Some([298, 299, 0]));
    assert!(levels::valid_triangle(&d, 299.0));
    assert_eq!(levels::resolve_display_triangle(&d, 299.0), Some([299, 0, 1]));

    // Verify full QualityRange presentation reconstruction + GPU packet packing for 300 display vertices.
    let mut qr = QualityRangeComponent::default();
    qr.reconstruct = display_n;
    for low in 0..sim_n {
        qr.outward_triples.push([low, low, low]);
        qr.to_lower.push([0.0, 0.0, 0.0]);
    }
    for hi in 0..display_n {
        if hi < sim_n {
            qr.inward_triples.push([hi, hi, hi]);
            qr.to_upper.push([0.0, 0.0, 0.0]);
        } else {
            let base = hi % (sim_n - 2);
            qr.inward_triples.push([base, base + 1, base + 2]);
            qr.to_upper.push([0.3, 0.3, 0.0]);
        }
    }

    let mut sheet = Sheet::new("cape300".into());
    sheet.n = sim_n;
    sheet.triangles = 2;
    sheet.rv = rv;
    sheet.rf = rf;
    sheet.topology = 11;
    sheet.binding = 22;
    sheet.tick = 1;
    sheet.x = (0..sim_n)
        .map(|i| {
            Vec3::new(
                (i % 8) as f32 * 0.2,
                (i / 8) as f32 * 0.2,
                ((i % 3) as f32) * 0.01,
            )
        })
        .collect();
    sheet.v = vec![Vec3::ZERO; sim_n as usize];
    sheet.pinned = vec![0; sim_n as usize];
    sheet.depth = vec![0.0; sim_n as usize];
    sheet.strain = vec![0.0; sim_n as usize];
    let normals = vec![Vec3::Z; sim_n as usize];

    let layout = SheetLayout::for_counts(display_n, sheet.triangles, rv, rf, true);
    assert!(layout.off_display_faces > 0);
    assert_eq!(layout.display_face_count, rv as usize);

    let mut pkt = zero_deformation_packet(layout);
    sheet.pack_packet(
        &PanelFabric::from(&FabricComponent::default()),
        &d,
        0,
        layout,
        &mut pkt,
        &normals,
        Vec3::ZERO,
    );
    levels::presentation(&sheet, None, &d, Some(&qr), 0, &mut pkt, &normals).unwrap();

    // Check GPU header word 10 and explicit u32 display face indices for vertex 298 (>96!).
    assert_eq!(pkt[4][3], 2 | (display_n << 8));
    assert_eq!(pkt[10][0], layout.off_display_faces as u32);
    assert_eq!(pkt[10][1], rv);
    assert_eq!(pkt[layout.off_display_faces + 298], [298, 299, 0, 0]);
    assert_eq!(pkt[layout.off_display_faces + 299], [299, 0, 1, 0]);

    // Legacy base-96 packing for <= 96-vertex meshes still decodes cleanly when display_faces is empty.
    let mut legacy = Data::default();
    legacy.display = 64;
    let code = (256 + 10 + 96 * 20 + 9216 * 63) as f32;
    assert_eq!(levels::resolve_display_triangle(&legacy, code), Some([10, 20, 63]));
}

#[test]
fn cloth_lifted_defaults_auto_grow_and_respect_explicit_small_budget() {
    assert_eq!(crate::schema::DEFAULT_MAX_PANELS, 512);
    assert_eq!(crate::schema::DEFAULT_MAX_SHEETS, 256);
    assert_eq!(crate::schema::DEFAULT_MAX_GARMENTS, 4096);
    assert_eq!(crate::schema::DEFAULT_VERTEX_BUDGET, 131_072);
    assert_eq!(crate::schema::DEFAULT_SCENE_CAST_BUDGET, 16_384);

    // Explicit small budget (maxPanels = 2) is preserved and rejects 3 panels.
    let mut small_proj = blank_project();
    small_proj.game.plugin_configs.insert(
        "cloth".into(),
        json!({"maxPanels": 2}),
    );
    for i in 0..3 {
        let mut e = make_entity(&format!("p{i}"), [i as f32, 2.0, 0.0], None);
        attach_plugin_data(&mut e, "Fabric", json!({}));
        small_proj.scene.entities.push(e);
    }
    assert!(
        ClothState::from_project(
            &small_proj,
            ClothConfig::from_project(&small_proj).unwrap().unwrap(),
            1
        )
        .is_err()
    );

    // Unconstrained default auto-grows cleanly past DEFAULT_MAX_PANELS without hard-crashing.
    let mut big_proj = blank_project();
    for i in 0..520 {
        let mut e = make_entity(&format!("panel_{i}"), [(i % 32) as f32, 2.0, (i / 32) as f32], None);
        attach_plugin_data(&mut e, "Fabric", json!({}));
        big_proj.scene.entities.push(e);
    }
    assert!(ClothPlugin.validate_project(&big_proj).is_empty());
    let st = ClothState::from_project(&big_proj, ClothConfig::default(), 1).unwrap();
    assert_eq!(st.panels.len(), 520);
    assert!(st.config.max_panels >= 520);
}
