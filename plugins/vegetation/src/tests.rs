//! Comprehensive unit test suite for `pe-vegetation`:
//! 1. Dormancy, schema validation, legacy `Extensions` & native `PluginData` ingestion
//! 2. Ecology simulation parity (species profiles, seasons, flowering, disturbance, sowing,
//!    permanent removal, 128-plot spatial index, cross-cell `carry` & dormant overflow)
//! 3. Cross-plugin `AtmosphereField` & `WaterField` coupling + `optional_dependencies` ordering
//! 4. Swept-disk trampling, physics body bending, recovery, and GPU instance placement
//! 5. Canonical binary `PEVG` snapshot/restore bit-exact replay & corruption guards
//! 6. Psychoscript schema & TypeScript `.d.ts` generation
//! 7. Native `AuthorPlugin` & all 6 ported cooker tools (`all_presets_round_trip`, etc.)
//! 8. `naga` WGSL parse/validation of EVERY shader + live `wgpu` pipeline & pass validation

use crate::VegetationPlugin;
use crate::bend::{BendContact, apply_coating, sweep_bend};
use crate::schema::PlotComponent;
use crate::sim::VegetationState;
use glam::{Quat, Vec3};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use world::arcade::Presentation;
use world::levels::Carry;
use world::physics::{Body, BodyKind, Shape};
use world::plugin::services::{AtmosphereField, AtmosphereSample, WaterField, WaterSurfaceSample};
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
        p.game.plugin_configs.insert("vegetation".to_string(), v);
    }
    p
}

fn add_plot_entity(
    p: &mut Project,
    id: &str,
    pos: [f32; 3],
    plot: Value,
    _unused: bool,
) {
    let comps = json!({
        "Transform": {"translation": pos},
        "PluginData": {"vegetation.Plot": plot}
    });
    p.scene.entities.push(
        serde_json::from_value(json!({
            "id": id,
            "name": id,
            "components": comps
        }))
        .unwrap(),
    );
}

fn init_state(project: &Project, seed: u32) -> VegetationState {
    let cfg_val = project
        .game
        .plugin_configs
        .get("vegetation")
        .cloned()
        .unwrap_or(Value::Null);
    let ctx = InitCtx {
        project,
        config: &cfg_val,
        seed,
    };
    let boxed = VegetationPlugin.init(&ctx).expect("init vegetation");
    boxed
        .as_any()
        .downcast_ref::<VegetationState>()
        .expect("downcast VegetationState")
        .clone()
}

fn step_tick(
    state: &mut VegetationState,
    tick: u32,
    seed: u32,
    stage: &Stage,
    physics: &mut Physics,
    poses: &mut BTreeMap<String, Presentation>,
    other_states: &BTreeMap<PluginId, Box<dyn PluginState>>,
    registry: &PluginRegistry,
) -> world::Result<()> {
    let mut ctx = TickCtx {
        tick,
        dt: 1.0 / 60.0,
        seed,
        stage,
        physics,
        poses,
        other_states,
        registry,
    };
    VegetationPlugin.pre_physics(state, &mut ctx)?;
    VegetationPlugin.post_physics(state, &mut ctx)
}

fn run_cmd(
    state: &mut VegetationState,
    tick: u32,
    seed: u32,
    method: &str,
    args: Value,
    stage: &Stage,
    physics: &mut Physics,
    poses: &mut BTreeMap<String, Presentation>,
    other_states: &BTreeMap<PluginId, Box<dyn PluginState>>,
    registry: &PluginRegistry,
) -> Value {
    let mut ctx = TickCtx {
        tick,
        dt: 1.0 / 60.0,
        seed,
        stage,
        physics,
        poses,
        other_states,
        registry,
    };
    VegetationPlugin
        .script_command(state, method, &args, &mut ctx)
        .expect("script command")
}

fn run_query(
    state: &VegetationState,
    tick: u32,
    seed: u32,
    method: &str,
    args: Value,
    stage: &Stage,
    physics: &Physics,
    poses: &BTreeMap<String, Presentation>,
    states: &BTreeMap<PluginId, Box<dyn PluginState>>,
    registry: &PluginRegistry,
) -> Value {
    let ctx = QueryCtx {
        tick,
        seed,
        stage,
        physics,
        poses,
        states,
        registry,
    };
    VegetationPlugin
        .script_query(state, method, &args, &ctx)
        .expect("script query")
}

fn oak_profile(slot: u32, species: u32) -> Value {
    json!({
        "slot": slot,
        "species": species,
        "guild": 1,
        "matureDays": 11200,
        "heightM": 18.0,
        "radiusM": 9.0,
        "winterCover": 0.0,
        "leafOn": [78, 119],
        "leafOff": [253, 316],
        "flower": [108, 136],
        "sizeAtQuarters": [0.38, 0.75, 0.94, 1.0],
        "summerColor": [1.0, 1.0, 1.0],
        "fallColor": [2.75, 0.39, 0.10]
    })
}

fn poppy_profile(slot: u32, species: u32) -> Value {
    json!({
        "slot": slot,
        "species": species,
        "guild": 3,
        "matureDays": 45,
        "heightM": 0.89,
        "radiusM": 0.73,
        "winterCover": 0.12,
        "leafOn": [78, 119],
        "leafOff": [253, 316],
        "flower": [88, 190],
        "sizeAtQuarters": [0.38, 0.75, 0.94, 1.0],
        "summerColor": [1.0, 1.0, 1.0],
        "fallColor": [2.17, 0.47, 0.18]
    })
}

// ============================================================================
// 1. Dormancy, Validation & Legacy/Native Component Ingestion
// ============================================================================

#[test]
fn dormant_by_default_and_activates_on_config_or_components() {
    let dormant = flat_project(None);
    assert!(!VegetationPlugin.is_active(&dormant));

    let disabled = flat_project(Some(json!(false)));
    assert!(!VegetationPlugin.is_active(&disabled));

    let enabled = flat_project(Some(json!({})));
    assert!(VegetationPlugin.is_active(&enabled));
    assert!(VegetationPlugin.validate_project(&enabled).is_empty());

    // Native PluginData["vegetation.Plot"] activates cleanly without pluginConfigs.
    let mut plot_proj = flat_project(None);
    add_plot_entity(
        &mut plot_proj,
        "oak-plot",
        [2.0, 0.0, -3.0],
        json!({"stable": 701, "guild": 1, "initial": 0.8}),
        false,
    );
    assert!(VegetationPlugin.is_active(&plot_proj));
    assert!(VegetationPlugin.validate_project(&plot_proj).is_empty());
    let st = init_state(&plot_proj, 73);
    assert!(st.roster.contains_key("oak-plot"));
    assert_eq!(st.roster["oak-plot"].input.stable, 701);

    // Native PluginData["vegetation.Plot"] ingests cleanly.
    let mut native = flat_project(None);
    add_plot_entity(
        &mut native,
        "oak-native",
        [4.0, 0.0, 1.0],
        json!({"stable": 702, "guild": 2, "initial": 0.65, "patch": true}),
        false,
    );
    assert!(VegetationPlugin.is_active(&native));
    assert!(VegetationPlugin.validate_project(&native).is_empty());
    let st2 = init_state(&native, 73);
    assert_eq!(st2.roster["oak-native"].input.guild, 2);
    assert!(st2.roster["oak-native"].input.patch);
}

#[test]
fn validation_catches_bad_configs_duplicate_stables_and_capacity_overflows() {
    let bad_calendar = flat_project(Some(json!({"calendar": {"day": 400}})));
    assert!(!VegetationPlugin.validate_project(&bad_calendar).is_empty());

    let bad_climate = flat_project(Some(json!({"climate": {"mean": 99.0}})));
    assert!(!VegetationPlugin.validate_project(&bad_climate).is_empty());

    let mut dup_stable = flat_project(Some(json!({})));
    add_plot_entity(&mut dup_stable, "a", [0.0, 0.0, 0.0], json!({"stable": 42}), false);
    add_plot_entity(&mut dup_stable, "b", [5.0, 0.0, 0.0], json!({"stable": 42}), false);
    let issues = VegetationPlugin.validate_project(&dup_stable);
    assert!(issues.iter().any(|i| i.rule == "vegetation.duplicate_stable"));

    // Default budgets are unconstrained: 129 plots validate cleanly out of the box.
    let mut over_default = flat_project(Some(json!({})));
    for i in 0..129 {
        add_plot_entity(
            &mut over_default,
            &format!("p{i:03}"),
            [i as f32 * 2.0, 0.0, 0.0],
            json!({"stable": 1000 + i}),
            false,
        );
    }
    assert!(VegetationPlugin.validate_project(&over_default).is_empty());

    // Opt-in explicit budget limits are still enforced when configured.
    let mut over_cap = flat_project(Some(json!({"budgets": {"maxPlots": 128}})));
    for i in 0..129 {
        add_plot_entity(
            &mut over_cap,
            &format!("p{i:03}"),
            [i as f32 * 2.0, 0.0, 0.0],
            json!({"stable": 1000 + i}),
            false,
        );
    }
    let cap_issues = VegetationPlugin.validate_project(&over_cap);
    assert!(cap_issues.iter().any(|i| i.rule == "vegetation.capacity"));

    // PlotComponent schema sanity check
    let schema = PlotComponent::component_schema();
    assert_eq!(schema["title"], "vegetation.Plot");
    assert!(schema["properties"]["ageDays"].is_object());
    assert!(schema["properties"]["seedBank"].is_null()); // seedBank is query-only, not Plot field
    assert!(schema["properties"]["tint"].is_object());
}

// ============================================================================
// 2. Full Ecology Simulation Parity & 128-Plot Stress Test
// ============================================================================

#[test]
fn plots_lifecycle_seasons_flowering_airflow_removal_disturb_and_sow() {
    let mut proj = flat_project(Some(json!({})));
    let spacing = 3.8f32;
    for i in 0..128usize {
        let x = ((i % 16) as f32 - 8.0) * spacing;
        let z = ((i / 16) as f32 - 4.0) * spacing;
        add_plot_entity(
            &mut proj,
            &format!("p{i:03}"),
            [x, 0.0, z],
            json!({
                "profile": (i % 2) + 1,
                "stable": 4500 + i,
                "patch": (i % 2) == 1,
                "initial": if i == 0 { 0.88 } else { 0.73 }
            }),
            true,
        );
    }

    let stage = Stage::from_project(&proj);
    let mut physics = Physics::new(Default::default()).unwrap();
    let mut poses = BTreeMap::new();
    let other_states = BTreeMap::new();
    let reg = PluginRegistry::new();
    let mut state = init_state(&proj, 73);

    // Tick 1: define 2 profiles (oak + poppy) and pause calendar on summer day 145.
    let r1 = run_cmd(
        &mut state,
        1,
        73,
        "species",
        oak_profile(1, 101),
        &stage,
        &mut physics,
        &mut poses,
        &other_states,
        &reg,
    );
    let r2 = run_cmd(
        &mut state,
        1,
        73,
        "species",
        poppy_profile(2, 103),
        &stage,
        &mut physics,
        &mut poses,
        &other_states,
        &reg,
    );
    assert_eq!(r1["accepted"], true);
    assert_eq!(r2["accepted"], true);

    // Duplicate species ID in another slot must be rejected.
    let dup_sp = run_cmd(
        &mut state,
        1,
        73,
        "species",
        oak_profile(3, 101),
        &stage,
        &mut physics,
        &mut poses,
        &other_states,
        &reg,
    );
    assert_eq!(dup_sp["accepted"], false);

    let cal = run_cmd(
        &mut state,
        1,
        73,
        "calendar",
        json!({"day": 145, "days": 0, "interval": 4}),
        &stage,
        &mut physics,
        &mut poses,
        &other_states,
        &reg,
    );
    assert_eq!(cal["accepted"], true);
    step_tick(&mut state, 1, 73, &stage, &mut physics, &mut poses, &other_states, &reg).unwrap();

    // Tick 2: inspect progress, poppy flowering, and summer oak leaves.
    let prog2 = run_query(&state, 2, 73, "progress", json!({}), &stage, &physics, &poses, &other_states, &reg);
    assert_eq!(prog2["profiles"], 2);
    assert_eq!(prog2["paused"], true);
    let pheno2 = run_query(&state, 2, 73, "phenotype", json!({"plot": "p001"}), &stage, &physics, &poses, &other_states, &reg);
    assert_eq!(pheno2["found"], true);
    assert_eq!(pheno2["species"], 103);
    assert!(pheno2["flowering"].as_f64().unwrap() > 0.0);
    let summer = run_query(&state, 2, 73, "plant", json!({"plot": "p000"}), &stage, &physics, &poses, &other_states, &reg);
    assert!(summer["leaves"].as_f64().unwrap() > 0.7);

    // Pagination check: 128 plots across 4 pages of 32.
    let page0 = run_query(&state, 2, 73, "page", json!({"offset": 0}), &stage, &physics, &poses, &other_states, &reg);
    assert_eq!(page0["total"], 128);
    assert_eq!(page0["count"], 32);
    assert_eq!(page0["next"], 32);
    assert_eq!(page0["plots"][0], "p000");

    // Tick 3: switch to winter day 5 with days=0 -> leaves drop to 0 without changing age or size.
    run_cmd(&mut state, 3, 73, "calendar", json!({"day": 5, "days": 0, "interval": 4}), &stage, &mut physics, &mut poses, &other_states, &reg);
    step_tick(&mut state, 3, 73, &stage, &mut physics, &mut poses, &other_states, &reg).unwrap();
    let winter = run_query(&state, 4, 73, "plant", json!({"plot": "p000"}), &stage, &physics, &poses, &other_states, &reg);
    assert_eq!(winter["age"], summer["age"]);
    assert_eq!(winter["size"], summer["size"]);
    assert_eq!(winter["leaves"], 0.0);

    // Tick 6..9: unpause calendar (day 121, days=7, interval=2) + enable airflow.
    run_cmd(&mut state, 6, 73, "calendar", json!({"day": 121, "days": 7, "interval": 2}), &stage, &mut physics, &mut poses, &other_states, &reg);
    step_tick(&mut state, 6, 73, &stage, &mut physics, &mut poses, &other_states, &reg).unwrap();

    // Future sourceTick must be rejected; valid sourceTick=6 accepted.
    let bad_air = run_cmd(
        &mut state,
        7,
        73,
        "airflow",
        json!({"enabled": true, "mean": [3, 0, 1], "gust": [2, 0, -2], "sourceTick": 99, "responseTicks": 0}),
        &stage,
        &mut physics,
        &mut poses,
        &other_states,
        &reg,
    );
    assert_eq!(bad_air["accepted"], false);

    let ok_air = run_cmd(
        &mut state,
        7,
        73,
        "airflow",
        json!({"enabled": true, "mean": [3, 0, 1], "gust": [2, 0, -2], "sourceTick": 6, "responseTicks": 0}),
        &stage,
        &mut physics,
        &mut poses,
        &other_states,
        &reg,
    );
    assert_eq!(ok_air["accepted"], true);
    step_tick(&mut state, 7, 73, &stage, &mut physics, &mut poses, &other_states, &reg).unwrap();
    let flow8 = run_query(&state, 8, 73, "flow", json!({}), &stage, &physics, &poses, &other_states, &reg);
    assert_eq!(flow8["active"], true);
    assert_eq!(flow8["wind"], json!([5.0, 0.0, -1.0]));

    step_tick(&mut state, 8, 73, &stage, &mut physics, &mut poses, &other_states, &reg).unwrap();
    let prog9 = run_query(&state, 9, 73, "progress", json!({}), &stage, &physics, &poses, &other_states, &reg);
    assert_eq!(prog9["elapsedDays"], 7);

    // Tick 10: idempotent remove of p000 + disturb + sow + recruitment over subsequent ticks.
    let rem10 = run_cmd(&mut state, 10, 73, "remove", json!({"plot": "p000", "event": 31}), &stage, &mut physics, &mut poses, &other_states, &reg);
    assert_eq!(rem10["accepted"], true);
    assert_eq!(rem10["effectiveTick"], 10);
    assert_eq!(rem10["stable"], 4500);
    step_tick(&mut state, 10, 73, &stage, &mut physics, &mut poses, &other_states, &reg).unwrap();

    let rem11 = run_cmd(&mut state, 11, 73, "remove", json!({"plot": "p000", "event": 31}), &stage, &mut physics, &mut poses, &other_states, &reg);
    assert_eq!(rem10, rem11);

    let dist = run_cmd(&mut state, 11, 73, "disturb", json!({"center": [0, 0], "radius": 8, "amount": 1.0}), &stage, &mut physics, &mut poses, &other_states, &reg);
    assert!(dist["affected"].as_u64().unwrap() > 0);
    step_tick(&mut state, 11, 73, &stage, &mut physics, &mut poses, &other_states, &reg).unwrap();

    run_cmd(&mut state, 12, 73, "sow", json!({"center": [0, 0], "radius": 8, "amount": 1.0, "guild": 1}), &stage, &mut physics, &mut poses, &other_states, &reg);
    run_cmd(&mut state, 12, 73, "sow", json!({"center": [0, 0], "radius": 8, "amount": 1.0, "guild": 3}), &stage, &mut physics, &mut poses, &other_states, &reg);
    run_cmd(&mut state, 12, 73, "airflow", json!({"enabled": false, "mean": [0, 0, 0], "gust": [0, 0, 0], "sourceTick": 11, "responseTicks": 0}), &stage, &mut physics, &mut poses, &other_states, &reg);

    for t in 12..=40 {
        step_tick(&mut state, t, 73, &stage, &mut physics, &mut poses, &other_states, &reg).unwrap();
    }
    let flow_off = run_query(&state, 41, 73, "flow", json!({}), &stage, &physics, &poses, &other_states, &reg);
    assert_eq!(flow_off["wind"], json!([0.0, 0.0, 0.0]));
    let status = run_query(&state, 41, 73, "status", json!({}), &stage, &physics, &poses, &other_states, &reg);
    assert!(status["recruits"].as_u64().unwrap() > 0);
    let removed_pheno = run_query(&state, 41, 73, "phenotype", json!({"plot": "p000"}), &stage, &physics, &poses, &other_states, &reg);
    assert_eq!(removed_pheno["removed"], true);
    assert_eq!(removed_pheno["event"], 31);
}

#[test]
fn cross_cell_carry_freezes_dormant_plots_and_enforces_dormant_capacity() {
    let build_cell = |prefix: &str, base_stable: u32, count: usize| {
        let mut p = flat_project(Some(json!({})));
        for i in 0..count {
            add_plot_entity(
                &mut p,
                &format!("{prefix}{i}"),
                [(i % 12) as f32 * 4.0, 0.0, (i / 12) as f32 * 4.0],
                json!({"stable": base_stable + i as u32, "guild": 1, "initial": 0.62}),
                false,
            );
        }
        p
    };

    let hill_proj = build_cell("hill", 1000, 3);
    let lake_proj = build_cell("lake", 1500, 3);
    let hill_stage = Stage::from_project(&hill_proj);
    let lake_stage = Stage::from_project(&lake_proj);
    let mut physics = Physics::new(Default::default()).unwrap();
    let mut poses = BTreeMap::new();
    let other = BTreeMap::new();
    let reg = PluginRegistry::new();

    let mut hill = init_state(&hill_proj, 73);
    run_cmd(&mut hill, 1, 73, "calendar", json!({"day": 151, "days": 6, "interval": 1}), &hill_stage, &mut physics, &mut poses, &other, &reg);
    step_tick(&mut hill, 1, 73, &hill_stage, &mut physics, &mut poses, &other, &reg).unwrap();
    run_cmd(&mut hill, 2, 73, "sow", json!({"center": [0, 0], "radius": 2, "amount": 0.94, "guild": 4}), &hill_stage, &mut physics, &mut poses, &other, &reg);
    step_tick(&mut hill, 2, 73, &hill_stage, &mut physics, &mut poses, &other, &reg).unwrap();
    run_cmd(&mut hill, 3, 73, "calendar", json!({"day": 163, "days": 0, "interval": 1}), &hill_stage, &mut physics, &mut poses, &other, &reg);
    step_tick(&mut hill, 3, 73, &hill_stage, &mut physics, &mut poses, &other, &reg).unwrap();

    let before = run_query(&hill, 4, 73, "plant", json!({"plot": "hill0"}), &hill_stage, &physics, &poses, &other, &reg);

    // Carry hill -> lake.
    let mut carry = Carry::default();
    carry.extensions.insert("vegetation".to_string());
    let mut lake = init_state(&lake_proj, 73);
    VegetationPlugin.carry(&hill, &mut lake, &carry).unwrap();
    step_tick(&mut lake, 4, 73, &lake_stage, &mut physics, &mut poses, &other, &reg).unwrap();
    let prog_lake = run_query(&lake, 5, 73, "progress", json!({}), &lake_stage, &physics, &poses, &other, &reg);
    assert_eq!(prog_lake["dormant"], 3);

    // Carry lake -> hill: hill0 wakes up with identical frozen seedBank, age, and health!
    let mut hill_back = init_state(&hill_proj, 73);
    VegetationPlugin.carry(&lake, &mut hill_back, &carry).unwrap();
    step_tick(&mut hill_back, 5, 73, &hill_stage, &mut physics, &mut poses, &other, &reg).unwrap();
    let after = run_query(&hill_back, 6, 73, "plant", json!({"plot": "hill0"}), &hill_stage, &physics, &poses, &other, &reg);
    assert_eq!(before, after);
    assert_eq!(hill_back.dormant.len(), 3);

    // Explicit dormant budget test: with budgets.maxDormant = 128, 128 active + 128 dormant -> 3rd cell triggers status 25!
    let build_cell_with_cfg = |prefix: &str, base_stable: u32, count: usize, cfg: Value| {
        let mut p = flat_project(Some(cfg));
        for i in 0..count {
            add_plot_entity(
                &mut p,
                &format!("{prefix}{i}"),
                [(i % 12) as f32 * 4.0, 0.0, (i / 12) as f32 * 4.0],
                json!({"stable": base_stable + i as u32, "guild": 1, "initial": 0.62}),
                false,
            );
        }
        p
    };
    let capped_cfg = json!({"budgets": {"maxDormant": 128}});
    let full_a = build_cell_with_cfg("a", 10_000, 128, capped_cfg.clone());
    let full_b = build_cell_with_cfg("b", 20_000, 128, capped_cfg.clone());
    let full_c = build_cell_with_cfg("c", 30_000, 1, capped_cfg);
    let stage_a = Stage::from_project(&full_a);
    let stage_b = Stage::from_project(&full_b);
    let stage_c = Stage::from_project(&full_c);

    let mut sa = init_state(&full_a, 1);
    step_tick(&mut sa, 1, 1, &stage_a, &mut physics, &mut poses, &other, &reg).unwrap();
    let mut sb = init_state(&full_b, 1);
    VegetationPlugin.carry(&sa, &mut sb, &carry).unwrap();
    step_tick(&mut sb, 2, 1, &stage_b, &mut physics, &mut poses, &other, &reg).unwrap();
    assert_eq!(sb.dormant.len(), 128);

    let mut sc = init_state(&full_c, 1);
    VegetationPlugin.carry(&sb, &mut sc, &carry).unwrap();
    let err = step_tick(&mut sc, 3, 1, &stage_c, &mut physics, &mut poses, &other, &reg).unwrap_err();
    assert!(err.contains("status 25"), "expected status 25 overflow, got {err}");

    // Default unconstrained budgets carry > 128 dormant plots cleanly!
    let unc_a = build_cell("ua", 40_000, 140);
    let unc_b = build_cell("ub", 50_000, 140);
    let unc_c = build_cell("uc", 60_000, 5);
    let mut usa = init_state(&unc_a, 1);
    step_tick(&mut usa, 1, 1, &Stage::from_project(&unc_a), &mut physics, &mut poses, &other, &reg).unwrap();
    let mut usb = init_state(&unc_b, 1);
    VegetationPlugin.carry(&usa, &mut usb, &carry).unwrap();
    step_tick(&mut usb, 2, 1, &Stage::from_project(&unc_b), &mut physics, &mut poses, &other, &reg).unwrap();
    assert_eq!(usb.dormant.len(), 140);
    let mut usc = init_state(&unc_c, 1);
    VegetationPlugin.carry(&usb, &mut usc, &carry).unwrap();
    step_tick(&mut usc, 3, 1, &Stage::from_project(&unc_c), &mut physics, &mut poses, &other, &reg).unwrap();
    assert_eq!(usc.dormant.len(), 280);
}

#[test]
fn lifted_caps_support_over_128_plots_over_16_species_and_over_16384_gpu_budget() {
    // > 16 species (24), > 32 stands (40), > 64 canopies (72), > 16,384 GPU instance budget (65,536),
    // > 16 bend contacts (24), > 12 visit limit (24), and > 256 plots (300, verifying u32 spatial links).
    let species: Vec<Value> = (1..=24u32)
        .map(|slot| oak_profile(slot, 1000 + slot))
        .collect();
    let stands: Vec<Value> = (0..40u32)
        .map(|i| {
            let x = (i as f32) * 10.0;
            json!({
                "id": format!("stand_{i}"),
                "biome": "woodland",
                "bounds": [x, 0.0, x + 8.0, 8.0],
                "density": 1.0
            })
        })
        .collect();
    let canopies: Vec<Value> = (0..72u32)
        .map(|i| {
            json!({
                "id": format!("canopy_{i}"),
                "center": [(i as f32) * 5.0, 0.0, 20.0],
                "radiusM": 4.0,
                "heightM": 6.0,
                "guild": 1
            })
        })
        .collect();

    let mut proj = flat_project(Some(json!({
        "species": species,
        "stands": stands,
        "canopies": canopies,
        "trampling": {"maxSources": 24},
        "groundcover": {"enabled": true, "maxDistanceM": 260.0, "density": 1.5},
        "budgets": {
            "maxPlots": 512,
            "maxDormant": 512,
            "maxRetired": 512,
            "maxGpuInstances": 65536,
            "maxBendContacts": 32,
            "maxVisits": 24
        }
    })));
    for i in 0..300u32 {
        let x = ((i % 20) as f32) * 2.5;
        let z = ((i / 20) as f32) * 2.5;
        add_plot_entity(
            &mut proj,
            &format!("p{i:03}"),
            [x, 0.0, z],
            json!({"stable": 8000 + i, "profile": (i % 24) + 1, "initial": 0.7}),
            false,
        );
    }
    assert!(
        VegetationPlugin.validate_project(&proj).is_empty(),
        "lifted vegetation config should validate cleanly: {:?}",
        VegetationPlugin.validate_project(&proj)
    );

    let stage = Stage::from_project(&proj);
    let mut physics = Physics::new(Default::default()).unwrap();
    let mut poses = BTreeMap::new();
    let other = BTreeMap::new();
    let reg = PluginRegistry::new();
    let mut state = init_state(&proj, 42);

    // Register an additional 25th species profile dynamically via script command.
    let reg25 = run_cmd(
        &mut state,
        1,
        42,
        "species",
        poppy_profile(25, 2025),
        &stage,
        &mut physics,
        &mut poses,
        &other,
        &reg,
    );
    assert_eq!(reg25["accepted"], true);

    // Emit 24 distinct trampling contacts (> old 16 ceiling).
    for c in 0..24u32 {
        let tr = run_cmd(
            &mut state,
            1,
            42,
            "trample",
            json!({"from": [c as f32 * 2.0, 0.0], "to": [c as f32 * 2.0 + 0.5, 0.0], "radius": 1.0, "strength": 0.9}),
            &stage,
            &mut physics,
            &mut poses,
            &other,
            &reg,
        );
        assert_eq!(tr["accepted"], true);
    }
    assert_eq!(state.contacts.len(), 24);
    assert_eq!(state.gpu_bend_sources.len(), 24);

    run_cmd(
        &mut state,
        1,
        42,
        "calendar",
        json!({"day": 150, "days": 4, "interval": 1}),
        &stage,
        &mut physics,
        &mut poses,
        &other,
        &reg,
    );
    step_tick(&mut state, 1, 42, &stage, &mut physics, &mut poses, &other, &reg).unwrap();
    step_tick(&mut state, 2, 42, &stage, &mut physics, &mut poses, &other, &reg).unwrap();

    assert_eq!(state.plants.len(), 300);
    assert!(
        state.gpu_instances.len() > 16_384,
        "expected > 16384 GPU instances, got {}",
        state.gpu_instances.len()
    );

    // Pagination works past 128 and 256.
    let page = run_query(
        &state,
        3,
        42,
        "page",
        json!({"offset": 288}),
        &stage,
        &physics,
        &poses,
        &other,
        &reg,
    );
    assert_eq!(page["total"], 300);
    assert_eq!(page["count"], 12);
    assert_eq!(page["plots"][11], "p299");

    // Species profile in slot 24 (> 16) resolves cleanly in phenotype query.
    let pheno24 = run_query(
        &state,
        3,
        42,
        "phenotype",
        json!({"plot": "p023"}),
        &stage,
        &physics,
        &poses,
        &other,
        &reg,
    );
    assert_eq!(pheno24["found"], true);
    assert_eq!(pheno24["profile"], 24);
    assert_eq!(pheno24["species"], 1024);

    // PEVG snapshot & restore round-trips > 128 plots, > 16 species, and > 16 bend contacts bit-exact.
    let snap = state.snapshot();
    let mut restored = init_state(&proj, 42);
    restored.restore(&snap).unwrap();
    assert_eq!(state.digest(), restored.digest());
    assert_eq!(restored.plants.len(), 300);
    assert_eq!(restored.book.len(), 25);
    assert_eq!(restored.contacts.len(), 24);
}

// ============================================================================
// 3. Cross-Plugin AtmosphereField & WaterField Coupling + Ordering
// ============================================================================

#[derive(Clone)]
struct MockAtmosphere {
    sample: AtmosphereSample,
}
impl PluginState for MockAtmosphere {
    fn as_any(&self) -> &dyn std::any::Any { self }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any { self }
    fn clone_box(&self) -> Box<dyn PluginState> { Box::new(self.clone()) }
    fn snapshot(&self) -> Vec<u8> { Vec::new() }
    fn restore(&mut self, _: &[u8]) -> world::Result<()> { Ok(()) }
}
impl AtmosphereField for MockAtmosphere {
    fn sample(&self, _point: Vec3, _seconds: f32) -> AtmosphereSample {
        self.sample
    }
}
struct MockAtmospherePlugin;
impl SimPlugin for MockAtmospherePlugin {
    fn id(&self) -> PluginId { "atmosphere" }
    fn init(&self, _: &InitCtx<'_>) -> world::Result<Box<dyn PluginState>> {
        Ok(Box::new(MockAtmosphere { sample: AtmosphereSample::default() }))
    }
    fn atmosphere_field<'a>(&self, state: &'a dyn PluginState) -> Option<&'a dyn AtmosphereField> {
        state.as_any().downcast_ref::<MockAtmosphere>().map(|s| s as &dyn AtmosphereField)
    }
}

#[derive(Clone)]
struct MockOcean {
    level: f32,
}
impl PluginState for MockOcean {
    fn as_any(&self) -> &dyn std::any::Any { self }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any { self }
    fn clone_box(&self) -> Box<dyn PluginState> { Box::new(self.clone()) }
    fn snapshot(&self) -> Vec<u8> { Vec::new() }
    fn restore(&mut self, _: &[u8]) -> world::Result<()> { Ok(()) }
}
impl WaterField for MockOcean {
    fn sample(&self, point: Vec3, _seconds: f32) -> Option<WaterSurfaceSample> {
        if point.x < 0.0 {
            Some(WaterSurfaceSample {
                height: self.level,
                normal: Vec3::Y,
                density: 1.0,
                drag: 2.5,
                kind: 1,
                ..Default::default()
            })
        } else {
            None
        }
    }
    fn rest_height(&self, x: f32, _z: f32) -> Option<f32> {
        (x < 0.0).then_some(self.level)
    }
    fn bank(&self, x: f32, _z: f32) -> f32 {
        if x < 0.0 { -0.5 } else { x * 0.5 }
    }
}
struct MockOceanPlugin;
impl SimPlugin for MockOceanPlugin {
    fn id(&self) -> PluginId { "ocean" }
    fn init(&self, _: &InitCtx<'_>) -> world::Result<Box<dyn PluginState>> {
        Ok(Box::new(MockOcean { level: 0.45 }))
    }
    fn water_field<'a>(&self, state: &'a dyn PluginState) -> Option<&'a dyn WaterField> {
        state.as_any().downcast_ref::<MockOcean>().map(|s| s as &dyn WaterField)
    }
}

#[test]
fn atmosphere_and_water_field_coupling_and_optional_dependency_ordering() {
    let mut reg = PluginRegistry::new();
    // Register vegetation first, then atmosphere and ocean: topological order must place vegetation LAST!
    reg.register(VegetationPlugin).unwrap();
    reg.register(MockAtmospherePlugin).unwrap();
    reg.register(MockOceanPlugin).unwrap();
    let order: Vec<_> = reg.iter().map(|p| p.id()).collect();
    let veg_idx = order.iter().position(|&id| id == "vegetation").unwrap();
    let atmo_idx = order.iter().position(|&id| id == "atmosphere").unwrap();
    let ocean_idx = order.iter().position(|&id| id == "ocean").unwrap();
    assert!(veg_idx > atmo_idx && veg_idx > ocean_idx, "bad plugin order: {order:?}");

    let proj = flat_project(Some(json!({})));
    let stage = Stage::from_project(&proj);
    let mut physics = Physics::new(Default::default()).unwrap();
    let mut poses = BTreeMap::new();
    let mut state = init_state(&proj, 73);

    let mut other_states: BTreeMap<PluginId, Box<dyn PluginState>> = BTreeMap::new();
    other_states.insert(
        "atmosphere",
        Box::new(MockAtmosphere {
            sample: AtmosphereSample {
                wind: Vec3::new(11.0, 0.0, -4.5),
                rain: 0.85,
                snow: 0.25,
                clouds: 0.6,
                wetness: 0.9,
                snow_cover: 0.35,
                sun: Vec3::Y,
                sun_strength: 0.7,
                ..Default::default()
            },
        }),
    );
    other_states.insert("ocean", Box::new(MockOcean { level: 0.45 }));

    step_tick(&mut state, 1, 73, &stage, &mut physics, &mut poses, &other_states, &reg).unwrap();
    assert!((state.resolved_wind[0] - 11.0).abs() < 1e-4);
    assert!((state.resolved_wind[2] + 4.5).abs() < 1e-4);
    assert!((state.resolved_wetness - 0.9).abs() < 1e-4);
    assert!((state.resolved_snow - 0.35).abs() < 1e-4);

    // WaterField site coupling: x = -2 is submerged (flood > 0, reed biome = 4), x = +20 is dry inland.
    let wet_site = run_query(&state, 1, 73, "site", json!({"point": [-2.0, 0.0]}), &stage, &physics, &poses, &other_states, &reg);
    let shore_site = run_query(&state, 1, 73, "site", json!({"point": [1.0, 0.0]}), &stage, &physics, &poses, &other_states, &reg);
    let dry_site = run_query(&state, 1, 73, "site", json!({"point": [20.0, 0.0]}), &stage, &physics, &poses, &other_states, &reg);
    assert!(wet_site["flood"].as_f64().unwrap() > 0.4);
    assert_eq!(wet_site["biome"], 4); // Marsh/reed dominates shallow submerged zone
    assert!(
        shore_site["soil"].as_f64().unwrap() > dry_site["soil"].as_f64().unwrap(),
        "shoreline bank dampness must enrich soil moisture"
    );
    // Atmosphere rain coupling elevates site rain above baseline 2.5 mm/day.
    assert!(dry_site["rain"].as_f64().unwrap() > 6.0);

    // GPU groundcover placement excludes deeply submerged points (`bank < shore_clearance_m`).
    assert!(!state.gpu_instances.is_empty());
    assert!(
        state.gpu_instances.iter().all(|inst| inst.pos_height[0] >= 0.0),
        "groundcover should not spawn in submerged ocean region"
    );
}

/// Plants, trodden grass and the climate of a place stay where they are when the origin of a
/// streamed world moves.
#[test]
fn plants_keep_their_place_when_the_frame_origin_moves() {
    let source = r#"function step(f) {
        const v = f.plugin("vegetation"), o = f.level.stream.origin, at = (x, z) => [x - o[0] * 64, z - o[2] * 64]
        if (f.tick === 1) {
            v.calendar("fast", { day: 100, interval: 20, days: 2 })
            v.trample("path", { from: at(-3, 1), to: at(3, 1), radius: 1.2, strength: 1 })
        }
        if (f.tick === 90) v.sow("seeds", { center: at(8, 2), radius: 6, amount: 0.8, guild: 2 })
        if (f.tick === 100) v.disturb("fire", { center: at(-9, -4), radius: 4, amount: 0.7 })
        if (f.tick === 120) v.trample("trail", { from: at(5, -2), to: at(9, -2), radius: 1, strength: 0.8 })
        return { state: { sites: [at(8, 2), at(-9, -4), at(20, 0)].map(point => v.site({ point })), total: v.page({}).total } }
    }
    return { step }"#;
    let mut proj = flat_project(Some(json!({
        "canopies": [{"id": "wood", "center": [30, 0, 10], "radiusM": 8, "heightM": 6, "guild": 3}],
        "stands": [{"id": "grove", "biome": "woodland", "bounds": [-22, -12, -8, 12]}]
    })));
    for (i, [x, z]) in [[8.0, 2.0], [-9.0, -4.0], [9.5, 3.0]].into_iter().enumerate() {
        add_plot_entity(&mut proj, &format!("plot{i}"), [x, 0.0, z], json!({}), false);
    }
    let more = [
        json!({"id": "cart", "name": "Cart", "components": {"Transform": {"translation": [2, 0.5, 6]},
            "Body": {"kind": "dynamic", "gravityScale": 0, "terrain": false, "linearDamping": 0, "velocity": [1.5, 0, 0], "shape": {"type": "sphere", "radius": 0.4}},
            "PluginData": {"vegetation.Trampler": {"radius": 0.9}}}}),
        json!({"id": "stone", "name": "Stone", "components": {"Transform": {"translation": [4, 0, -6]}, "PluginData": {"vegetation.Trampler": {"radius": 1.1}}}}),
        json!({"id": "copse", "name": "Copse", "components": {"Transform": {"translation": [-30, 0, 20]}, "PluginData": {"vegetation.Stand": {"radiusM": 6}}}}),
    ];
    proj.scene.entities.extend(more.map(|e| serde_json::from_value(e).unwrap()));
    let mut registry = PluginRegistry::new();
    registry.register(VegetationPlugin).unwrap();
    world::fixtures::streamed(proj, source, registry, 180, |run| {
        let state = run.plugin_state("vegetation").unwrap().as_any().downcast_ref::<VegetationState>().unwrap();
        let flat = |xz: [f32; 2]| [xz[0], 0.0, xz[1]];
        let mut places: Vec<_> = state.roster.values().map(|plot| plot.authored_pos).chain(state.plants.iter().map(|p| [p.x, 0.0, p.z])).collect();
        places.extend(state.contacts.iter().flat_map(|c| [flat(c.from), flat(c.to)]));
        places.extend(state.body_prev_xz.values().copied().map(flat).chain(state.stand_entities.iter().map(|(at, _)| at.to_array())));
        places.extend(state.gpu_instances.iter().map(|i| [i.pos_height[0], i.pos_height[1], i.pos_height[2]]));
        places.extend(state.gpu_bend_sources.iter().flat_map(|b| [[b.segment[0], 0.0, b.segment[1]], [b.segment[2], 0.0, b.segment[3]]]));
        // The gust front stands over the same plant, whatever the coordinates are.
        let [x, _, z] = state.resolved_wind;
        let at = &state.plants[0];
        let front = (at.x * x + at.z * z) / x.hypot(z) * 0.09 - state.front;
        places.push([state.frame[0] + front.cos(), state.frame[1] + front.sin(), state.frame[2]]);
        places
    });
}

// ============================================================================
// 4. Swept-Disk Trampling, Bend Recovery & Coating
// ============================================================================

#[test]
fn trampling_sweep_recovery_and_physics_body_bending() {
    let moving = BendContact {
        from: [0.0, -1.0],
        to: [0.0, 1.0],
        radius: 1.0,
        strength: 1.0,
        heading: [0.0, 1.0],
        born_tick: 4,
    };
    let sources = vec![moving; 9];
    let hit = sweep_bend([0.0, 0.0], &sources, None, 4, 42, 8);
    assert!(hit.clipped);
    assert!((hit.bend[0]).abs() < 1e-5);
    assert!((hit.bend[1] - 1.0).abs() < 1e-5);

    let mid = sweep_bend([0.0, 0.0], &[], Some(hit.last), 25, 42, 8);
    assert!((mid.bend[1] - 0.5).abs() < 1e-5);
    let rest = sweep_bend([0.0, 0.0], &[], Some(hit.last), 46, 42, 8);
    assert!(rest.bend[1].abs() < 1e-5);

    // Coating parity: wetness darkens 45%, snow blends toward [1.75, 1.84, 2.0].
    let wet = apply_coating([1.0, 1.0, 1.0], 1.0, 0.0);
    assert!((wet[0] - 0.55).abs() < 1e-5);
    let frosty = apply_coating([1.0, 1.0, 1.0], 0.0, 1.0);
    assert!((frosty[2] - 2.0).abs() < 1e-5);

    // Live moving physics body automatically creates a swept bend contact.
    let proj = flat_project(Some(json!({})));
    let stage = Stage::from_project(&proj);
    let mut physics = Physics::new(Default::default()).unwrap();
    let runner = Body {
        kind: BodyKind::Kinematic,
        velocity: [3.0, 0.0, 0.0],
        shape: Shape::Sphere { radius: 0.7 },
        ..Body::default()
    };
    physics
        .insert("runner", &runner, [1.0, 0.5, 0.0], Quat::IDENTITY.to_array())
        .unwrap();
    let mut poses = BTreeMap::new();
    let other = BTreeMap::new();
    let reg = PluginRegistry::new();
    let mut state = init_state(&proj, 1);

    step_tick(&mut state, 1, 1, &stage, &mut physics, &mut poses, &other, &reg).unwrap();
    assert!(!state.contacts.is_empty());
    let b = run_query(&state, 1, 1, "bend", json!({"point": [1.0, 0.0]}), &stage, &physics, &poses, &other, &reg);
    assert!(b["angle"].as_f64().unwrap() > 0.1);

    // Nobody in a room below bends foliage growing on the ground above,
    // and heightfield groundcover does not spawn on a Void baseline.
    let mut proj = flat_project(Some(json!({"groundcover": {"enabled": true, "density": 2.0},
        "stands": [{"bounds": [-6, -6, 6, 6], "density": 4.0}]})));
    let land = Stage::from_project(&proj);
    let mut room = Physics::new(Default::default()).unwrap();
    room.insert("runner", &runner, [9.0, -3.0, 0.0], Quat::IDENTITY.to_array()).unwrap();
    let mut lawn = init_state(&proj, 1);
    step_tick(&mut lawn, 1, 1, &land, &mut room, &mut poses, &other, &reg).unwrap();
    assert!(lawn.gpu_instances.len() > 100, "expected foliage instances");
    assert!(lawn.contacts.is_empty(), "{:?}", lawn.contacts);

    proj.game.terrain.as_mut().unwrap().form = world::Landform::Void;
    let void_stage = Stage::from_project(&proj);
    let mut void_lawn = init_state(&proj, 1);
    step_tick(&mut void_lawn, 1, 1, &void_stage, &mut room, &mut poses, &other, &reg).unwrap();
    assert!(void_lawn.gpu_instances.is_empty(), "void baseline should not emit heightfield groundcover");

    // Explicit script trample command also bends foliage.
    let ack = run_cmd(
        &mut state,
        2,
        1,
        "trample",
        json!({"from": [10.0, 10.0], "to": [11.0, 10.0], "radius": 1.2, "strength": 1.0}),
        &stage,
        &mut physics,
        &mut poses,
        &other,
        &reg,
    );
    assert_eq!(ack["accepted"], true);
    let b2 = run_query(&state, 2, 1, "bend", json!({"point": [10.5, 10.0]}), &stage, &physics, &poses, &other, &reg);
    assert!(b2["bend"][0].as_f64().unwrap() > 0.5);
}

// ============================================================================
// 5. Canonical Binary PEVG Snapshot / Restore Bit-Exact Replay
// ============================================================================

#[test]
fn pevg_snapshot_restore_is_bit_exact_and_rejects_corrupt_bytes() {
    let mut proj = flat_project(Some(json!({})));
    add_plot_entity(&mut proj, "oak0", [0.0, 0.0, 0.0], json!({"stable": 501, "guild": 1, "initial": 0.7}), false);
    add_plot_entity(&mut proj, "poppy0", [2.5, 0.0, 1.0], json!({"stable": 502, "guild": 3, "initial": 0.6}), false);
    let stage = Stage::from_project(&proj);
    let mut physics = Physics::new(Default::default()).unwrap();
    let mut poses = BTreeMap::new();
    let other = BTreeMap::new();
    let reg = PluginRegistry::new();

    let mut a = init_state(&proj, 99);
    run_cmd(&mut a, 1, 99, "species", oak_profile(1, 101), &stage, &mut physics, &mut poses, &other, &reg);
    run_cmd(&mut a, 1, 99, "calendar", json!({"day": 140, "days": 5, "interval": 2}), &stage, &mut physics, &mut poses, &other, &reg);
    run_cmd(&mut a, 1, 99, "trample", json!({"from": [-0.5, 0.0], "to": [0.5, 0.0], "radius": 1.0, "strength": 0.8}), &stage, &mut physics, &mut poses, &other, &reg);
    for t in 1..=6 {
        step_tick(&mut a, t, 99, &stage, &mut physics, &mut poses, &other, &reg).unwrap();
    }

    // Inject -0.0 and verify canonical snapshot normalizes it identically to +0.0.
    a.resolved_wind[1] = -0.0;
    let snap = a.snapshot();
    assert_eq!(&snap[..4], b"PEVG");

    let mut b = init_state(&proj, 99);
    b.restore(&snap).unwrap();
    assert_eq!(a.digest(), b.digest());
    assert_eq!(snap, b.snapshot());

    // Continue both for 10 more ticks -> bit-exact replay!
    for t in 7..=16 {
        step_tick(&mut a, t, 99, &stage, &mut physics, &mut poses, &other, &reg).unwrap();
        step_tick(&mut b, t, 99, &stage, &mut physics, &mut poses, &other, &reg).unwrap();
    }
    assert_eq!(a.digest(), b.digest());
    assert_eq!(a.snapshot(), b.snapshot());

    // Corrupt snapshots rejected cleanly without mutating state.
    let mut c = b.clone();
    assert!(c.restore(b"BAD!").is_err());
    assert!(c.restore(&snap[..12]).is_err());
    let mut bad_ver = snap.clone();
    bad_ver[4] = 99;
    assert!(c.restore(&bad_ver).is_err());
    let mut trailing = snap.clone();
    trailing.push(0);
    assert!(c.restore(&trailing).is_err());
    assert_eq!(c.digest(), b.digest());
}

// ============================================================================
// 6. Psychoscript Schema & TypeScript Declarations
// ============================================================================

#[test]
fn typescript_declarations_include_all_vegetation_methods_and_components() {
    let mut reg = PluginRegistry::new();
    reg.register(VegetationPlugin).unwrap();
    let dts = typescript_declarations(&reg);
    for expected in [
        "plugin(id: \"vegetation\")",
        "species(",
        "remove(",
        "airflow(",
        "climate(",
        "calendar(",
        "disturb(",
        "sow(",
        "trample(",
        "page(",
        "progress(",
        "phenotype(",
        "flow(",
        "status(",
        "plant(",
        "site(",
        "survey(",
        "bend(",
        "VegetationPlotData",
        "VegetationStandData",
        "VegetationTramplerData",
    ] {
        assert!(dts.contains(expected), "missing {expected} in generated .d.ts:\n{dts}");
    }
}

// ============================================================================
// 7. Native AuthorPlugin & All 6 Ported Cooker Tools
// ============================================================================

#[cfg(feature = "author")]
mod author_tests {
    use super::*;
    use crate::author::{apply_vegetation_edit, cook_handle, inspect_authored, site_authored};
    use engine::plugin::{AuthorPlugin, CommandRegistry, SchemaRegistry};

    #[test]
    fn author_plugin_registers_all_commands_schemas_and_patch_ops() {
        let mut cmds = CommandRegistry::new();
        let mut schemas = SchemaRegistry::new();
        VegetationPlugin.register_commands(&mut cmds).unwrap();
        VegetationPlugin.register_schemas(&mut schemas).unwrap();

        for name in [
            "vegetation.describe",
            "vegetation.create",
            "vegetation.edit",
            "vegetation.validate",
            "vegetation.compile",
            "vegetation.sample",
            "vegetation.configure",
            "vegetation.clear",
            "vegetation.inspect",
            "vegetation.site",
            "vegetation.query",
        ] {
            assert!(cmds.get(name).is_some(), "missing registered command {name}");
        }
        assert!(schemas.get("vegetation.Plot").is_some());
        assert!(schemas.get("vegetation.Stand").is_some());
        assert!(schemas.get("vegetation.Trampler").is_some());

        // Project configure / inspect / site / patch_op clear round-trip.
        let mut proj = flat_project(None);
        let details = apply_vegetation_edit(
            &mut proj,
            "vegetation.configure",
            &json!({"value": {"climate": {"mean": 15.0, "rain": 4.2}, "stands": [{"id": "north", "biome": "woodland"}]}}),
        )
        .unwrap();
        assert_eq!(details["stands"], 1);
        let inspected = inspect_authored(&proj, "rev-1").unwrap();
        assert_eq!(inspected["configured"], true);
        assert_eq!(inspected["active"], true);

        let sites = site_authored(&proj, "rev-1", &json!({"day": 160, "points": [[0.0, 0.0], [10.0, -5.0]]})).unwrap();
        assert_eq!(sites["samples"].as_array().unwrap().len(), 2);
        assert_eq!(sites["samples"][0]["ground"], true);

        VegetationPlugin
            .patch_op("vegetation.clear", &json!({}), &mut proj)
            .unwrap()
            .unwrap();
        assert!(!proj.game.plugin_configs.contains_key("vegetation"));
    }

    #[test]
    fn cooker_all_25_presets_round_trip_and_compile() {
        let index = cook_handle("describe", &json!({})).unwrap();
        let mut commands = engine::plugin::CommandRegistry::new();
        crate::author::register_cooker_commands(&mut commands).unwrap();
        let mut n = 0usize;
        for x in index["species"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| &v["id"])
            .chain(index["biomes"].as_array().unwrap())
        {
            let created = cook_handle("create", &json!({"preset": x})).unwrap();
            let src = &created["source"];
            let next = created["report"]["readyFor"].as_str().unwrap();
            assert!(commands.get(next).is_some(), "{next} is no command");
            let validated = cook_handle("validate", &json!({"source": src})).unwrap();
            assert_eq!(created["report"], validated);
            let compiled = cook_handle("compile", &json!({"source": src})).unwrap();
            assert!(compiled["pluginConfig"].is_object());
            // Compiled pluginConfig must validate against VegetationConfig!
            let parsed = crate::schema::VegetationConfig::from_value(&compiled["pluginConfig"]).unwrap();
            parsed.validate().unwrap();
            n += 1;
        }
        assert_eq!(n, 25);
    }

    #[test]
    fn cooker_profiles_epochs_unsafe_edits_scatter_and_authored_sites() {
        let oak = cook_handle("create", &json!({"preset": "valley-oak"})).unwrap()["source"].clone();
        let compiled = cook_handle("compile", &json!({"source": oak, "slot": 2, "species": 936})).unwrap();
        assert_eq!(compiled["profile"]["slot"], 2);
        assert_eq!(compiled["profile"]["species"], 936);
        assert_eq!(compiled["profile"]["sizeAtQuarters"], json!([0.38, 0.75, 0.94, 1]));

        let sampled = cook_handle("sample", &json!({"source": oak, "days": [0, 180, 364]})).unwrap();
        assert_eq!(sampled["samples"]["season"][0]["leaves"], 0.0);
        assert_eq!(sampled["samples"]["season"][1]["leaves"], 1.0);
        assert_eq!(sampled["samples"]["season"][2]["leaves"], 0.0);

        for bad in [
            json!({"source": oak, "slot": 0}),
            json!({"source": oak, "guild": 5}),
            json!({"source": oak, "species": 3}),
        ] {
            assert!(cook_handle("compile", &bad).is_err());
        }

        // Unsafe species edits rejected.
        for patch in [
            json!({"trunk": {"count": 0}}),
            json!({"leaves": {"color": "#12hg98"}}),
            json!({"wind": {"degrees": [2]}}),
            json!({"growth": {"ageSize": [0.05, 0.8, 0.1, 0.9, 1]}}),
            json!({"grant": {"distribute": true}}),
            json!({"growth": {"leafOn": [91, 210], "leafOff": [189, 280]}}),
            json!({"root": {"flare": 1}}),
        ] {
            assert!(cook_handle("edit", &json!({"source": oak, "patch": patch})).is_err());
        }

        // Population scatter limits & layer edits.
        let wood = cook_handle("create", &json!({"preset": "woodland"})).unwrap();
        assert_eq!(wood["report"]["candidates"], 763);
        let src = &wood["source"];
        assert!(cook_handle("edit", &json!({"source": src, "patch": {"cellM": 0.2}})).is_err());
        assert!(
            cook_handle(
                "edit",
                &json!({"source": src, "layer": {"name": "cover", "fields": {"densityHa": 200000}}})
            )
            .is_err()
        );
        let edited = cook_handle(
            "edit",
            &json!({"source": src, "layer": {"name": "cover", "fields": {"species": {"poppy": 1}, "cluster": 7}}}),
        )
        .unwrap();
        assert_eq!(edited["report"]["candidates"], wood["report"]["candidates"]);
        assert_ne!(edited["report"]["scatterCentres"], wood["report"]["scatterCentres"]);

        // Authored sites (masks, holes, exclusions, propagation, overrides).
        let site_args = json!({
            "preset": "woodland",
            "patch": {
                "masks": [{"kind": "sunlight", "bounds": [-10, -8, 6, 8], "grid": [[0.0, 1.0], [1.0, 0.5]]}],
                "region": {"holes": [[[0, 0], [4, 6], [15, 1]]]},
                "exclusions": [{"center": [0, 8], "radiusM": 3.5}],
                "propagation": {"steps": 2, "chance": 1, "radiusM": 4}
            }
        });
        let a = cook_handle("create", &site_args).unwrap();
        let n = a["report"]["propagated"].as_u64().unwrap();
        assert!(n > 0);
        assert_eq!(a["report"]["candidates"], 763 + n);
        assert_eq!(a["report"]["siteInputs"]["maskSamples"], 4);

        let id = "survey/0.0/0/canopy/0";
        let b = cook_handle(
            "edit",
            &json!({"source": a["source"], "patch": {"overrides": {(id): {"remove": true}}}}),
        )
        .unwrap();
        assert_eq!(b["report"]["unmatchedCount"], 0);
        assert_eq!(b["report"]["propagated"], n - 2);
        let c = cook_handle(
            "edit",
            &json!({"source": b["source"], "patch": {"overrides": {(id): null}}}),
        )
        .unwrap();
        assert_eq!(c["report"]["candidates"], a["report"]["candidates"]);
    }
}

// ============================================================================
// 8. Naga WGSL Validation of EVERY Shader + Live wgpu Pipeline Validation
// ============================================================================

fn validate_wgsl(name: &str, src: &str) {
    assert!(
        !src.contains("// oe:repeat"),
        "shader {name} must not contain legacy // oe:repeat macro hacks"
    );
    assert!(
        !src.contains("oe.screen.zw"),
        "shader {name} must not reference legacy oe.screen.zw"
    );
    let module = naga::front::wgsl::parse_str(src)
        .unwrap_or_else(|e| panic!("WGSL parse error in {name}:\n{}", e.emit_to_string(src)));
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
fn standalone_wgsl_shaders_validate_with_naga() {
    let common = include_str!("../shaders/common.wgsl");
    let clear = format!("{common}\n{}", include_str!("../shaders/clear_indirect.wgsl"));
    validate_wgsl("common.wgsl", common);
    validate_wgsl("clear_indirect.wgsl", &clear);
}

#[cfg(feature = "render")]
#[test]
fn all_5_linked_wgsl_shaders_validate_with_naga_and_render_plugin_dormancy() {
    use render::plugin::RenderPlugin;

    let all = crate::render::shaders::all_linked_shaders();
    assert_eq!(all.len(), 5);
    for (name, src) in &all {
        validate_wgsl(name, src);
    }

    let dormant = flat_project(None);
    assert!(!RenderPlugin::is_active(&VegetationPlugin, &dormant));
    let active = flat_project(Some(json!({})));
    assert!(RenderPlugin::is_active(&VegetationPlugin, &active));
}

#[cfg(all(feature = "render", not(target_arch = "wasm32")))]
#[test]
fn wgpu_all_pipelines_bind_groups_and_passes_validate_cleanly() {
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

    let proj = flat_project(Some(json!({
        "groundcover": {"enabled": true, "density": 0.5},
        "stands": [{"id": "grove", "biome": "woodland", "bounds": [-12, -12, 12, 12]}]
    })));
    let mut state = init_state(&proj, 73);
    assert!(!state.gpu_instances.is_empty());

    let mut inst = VegetationPlugin.create(&gpu, &proj).unwrap();
    inst.prepare(&gpu, Some(&state), &FrameView::default());
    assert_eq!(inst.report()["active"], true);
    assert_eq!(inst.report()["extent"], json!([128, 72]));

    inst.resize(&gpu, [256, 144]);
    assert_eq!(inst.report()["extent"], json!([256, 144]));

    // Build live core @group(0) frame bind group + targets and execute all 3 stages!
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
        label: Some("test-pe-vegetation-encode"),
    });
    inst.encode(RenderStage::PreCompute, &mut encoder, &pass_ctx);
    inst.encode(RenderStage::PreShadow, &mut encoder, &pass_ctx);
    inst.encode(RenderStage::Opaque, &mut encoder, &pass_ctx);
    queue.submit(Some(encoder.finish()));
    assert_eq!(inst.report()["passesEncoded"], 4);

    // Dynamically grow GPU storage buffers past the old 16,384 instance / 16 bend ceilings.
    let sample_inst = state.gpu_instances[0];
    state.gpu_instances.resize(20_000, sample_inst);
    state.gpu_instances_generation = state.gpu_instances_generation.wrapping_add(1);
    state.gpu_bend_sources = (0..32)
        .map(|i| crate::bend::GpuBendSource {
            segment: [i as f32, 0.0, i as f32 + 0.5, 0.0],
            params: [1.0, 0.8, 1.0, 0.0],
        })
        .collect();
    inst.prepare(&gpu, Some(&state), &FrameView::default());
    assert!(inst.report()["capacity"].as_u64().unwrap() >= 20_000);
    assert!(inst.report()["bendCapacity"].as_u64().unwrap() >= 32);
    assert_eq!(inst.report()["sourceInstances"], 20_000);
    assert_eq!(inst.report()["bendContacts"], 32);

    let mut encoder2 = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("test-pe-vegetation-encode-grown"),
    });
    inst.encode(RenderStage::PreCompute, &mut encoder2, &pass_ctx);
    inst.encode(RenderStage::PreShadow, &mut encoder2, &pass_ctx);
    inst.encode(RenderStage::Opaque, &mut encoder2, &pass_ctx);
    queue.submit(Some(encoder2.finish()));
    assert_eq!(inst.report()["passesEncoded"], 8);

    let err = wait(scope.pop());
    assert!(
        err.is_none(),
        "pe-vegetation wgpu pipeline/bind-group validation failed: {err:?}"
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
