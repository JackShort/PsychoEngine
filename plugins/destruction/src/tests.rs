//! Comprehensive unit test suite for `pe-destruction`:
//! 1. Schema validation, PluginData & legacy Extensions fallback, dormant activation
//! 2. Partition preflight & contact-ranking randomized oracle tests (migrated from legacy probes)
//! 3. Fracture graph, damage modes 0..=4, spatial shapes 0..=4, scheduled fields, support paths
//! 4. Two-phase body handoff, ownerMotion, impulse, real world::Physics collisions, landings,
//!    ContactTail overflow pagination, restoration clearance & abortRestore
//! 5. Cosmetic debris (cue, retire, bursts, emission, landings, FragmentPolicy, wind/water coupling)
//! 6. Deterministic binary `PEDE` snapshot/restore bit-exact replay + `-0.0` canon + level carry
//! 7. All 25 Psychoscript methods & TypeScript `.d.ts` generation
//! 8. Native WGSL static Naga validation + live `wgpu` pipeline & command encoding (`feature = "render"`)
//! 9. Native `AuthorPlugin` 16 commands, 9 component schemas, `patch_op`, and cooker (`feature = "author"`)

use crate::events;
use crate::graph::{Graph, Spec};
use crate::partition;
use crate::rank;
use crate::schema::{
    CollectionComponent, DebrisComponent, DispatchComponent, FragmentPolicyComponent,
    LinksComponent, NodeComponent,
};
use crate::sets::Flags;
use crate::sim::DestructionState;
use crate::{BLOCKED, DestructionPlugin, H, N};
use glam::Vec3;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use world::arcade::Presentation;
use world::physics::{Body, BodyAction, BodyKind, Shape};
use world::plugin::services::{AtmosphereField, AtmosphereSample, WaterField, WaterSurfaceSample};
use world::plugin::{
    InitCtx, PluginId, PluginRegistry, PluginState, QueryCtx, SimPlugin, TickCtx,
    typescript_declarations,
};
use world::{Entity, Landform, Physics, Project, Stage, Terrain, Water};

fn flat_terrain() -> Terrain {
    Terrain {
        form: Landform::Flat,
        water: Water::Dry,
        ..Default::default()
    }
}

fn make_tick_ctx<'a>(
    tick: u32,
    stage: &'a Stage,
    physics: &'a mut Physics,
    poses: &'a mut BTreeMap<String, Presentation>,
    other_states: &'a BTreeMap<PluginId, Box<dyn PluginState>>,
    registry: &'a PluginRegistry,
) -> TickCtx<'a> {
    TickCtx {
        tick,
        dt: 1.0 / world::HZ as f32,
        seed: 7,
        stage,
        physics,
        poses,
        other_states,
        registry,
    }
}

fn make_query_ctx<'a>(
    tick: u32,
    stage: &'a Stage,
    physics: &'a Physics,
    poses: &'a BTreeMap<String, Presentation>,
    states: &'a BTreeMap<PluginId, Box<dyn PluginState>>,
    registry: &'a PluginRegistry,
) -> QueryCtx<'a> {
    QueryCtx {
        tick,
        seed: 7,
        stage,
        physics,
        poses,
        states,
        registry,
    }
}

/// Build a canonical 2-part anchored panel assembly (part 0 anchored, part 1 bonded to part 0)
/// with 2 kinematic holders (`panel.pin0`, `panel.pin1`) and 3 dynamic pool bodies
/// (`panel.piece1`, `panel.piece2`, `panel.piece3`) + live `world::Physics` bodies.
fn make_entity(id: &str) -> Entity {
    Entity {
        id: id.into(),
        name: id.into(),
        parent: None,
        tags: Vec::new(),
        components: world::Components::default(),
    }
}

fn build_panel_fixture() -> (Project, Physics) {
    let mut proj = world::fixtures::example();
    proj.game.terrain = Some(flat_terrain());
    proj.scene.entities.clear();

    let rev = 4097u32;
    let mat_stone = 106_271_751u32;
    let part0 = 1001u32;
    let part1 = 1002u32;
    let bond0 = 5001u32;

    let mut col = CollectionComponent {
        revision: rev,
        count: 2,
        bonds: 1,
        free: false,
        part: vec![part0, part1],
        local: vec![[-0.5, 0.0, 0.0], [0.5, 0.0, 0.0]],
        material: vec![mat_stone, mat_stone],
        hold: vec![Some("panel.pin0".into()), Some("panel.pin1".into())],
        radius: vec![[0.5, 0.5, 0.2], [0.5, 0.5, 0.2]],
        rest: [0.0, 1.2, 0.0],
        rotation: [0.0, 0.0, 0.0, 1.0],
        original: 1.into(),
        active: 32,
        rate: 8,
        impulse_scale: 0.5,
        impact_radius: 1.5,
        impact_floor: 0.1,
        layer: 16,
        mask: u32::MAX,
        ..Default::default()
    };
    col.normalize();

    let mut links = LinksComponent {
        id: vec![bond0],
        edge: vec![0b11.into()],
        centre: vec![[0.0, 0.0, 0.0]],
        material: vec![mat_stone],
        threshold: vec![1.0],
        original: vec![1.0],
        retention: vec![0.9],
        brittle: vec![0.6],
        ..Default::default()
    };
    links.normalize();

    let mut disp = DispatchComponent {
        members: vec![1.into(), 2.into(), 3.into()],
        bodies: vec![
            Some("panel.piece1".into()),
            Some("panel.piece2".into()),
            Some("panel.piece3".into()),
        ],
        centre: vec![[-0.5, 0.0, 0.0], [0.5, 0.0, 0.0], [0.0, 0.0, 0.0]],
        orientation: vec![[0.0, 0.0, 0.0, 1.0]; 3],
        pool_size: 3,
        now: vec![Some("panel.pin0".into()), Some("panel.pin1".into())],
        supported: 0b11.into(),
        pins: 0b01.into(),
        goal_pins: 0b01.into(),
        load: 0,
        ..Default::default()
    };
    disp.normalize();

    let mut deb = DebrisComponent {
        revision: rev,
        materials: vec![mat_stone],
        styles: vec![[0.68, 0.54, 0.39, 0.0]],
        finish: vec![[0.81, 0.01, 0.0, 0.26]],
        counts: vec![6],
        capacity: 800,
        floor: 0.0,
        splash: true,
        ..Default::default()
    };
    deb.normalize();

    let mut fp = FragmentPolicyComponent {
        length: 1,
        keys: vec![bond0],
        styles: vec![2],
        counts: vec![9],
    };
    fp.normalize();

    let mut panel_ent = make_entity("panel");
    panel_ent
        .components
        .plugin_data
        .insert("destruction.Collection".into(), serde_json::to_value(&col).unwrap());
    panel_ent
        .components
        .plugin_data
        .insert("destruction.Links".into(), serde_json::to_value(&links).unwrap());
    panel_ent
        .components
        .plugin_data
        .insert("destruction.Dispatch".into(), serde_json::to_value(&disp).unwrap());
    panel_ent
        .components
        .plugin_data
        .insert("destruction.Debris".into(), serde_json::to_value(&deb).unwrap());
    panel_ent
        .components
        .plugin_data
        .insert("destruction.FragmentPolicy".into(), serde_json::to_value(&fp).unwrap());
    proj.scene.entities.push(panel_ent);

    let mut physics = Physics::new(Default::default()).unwrap();

    let mut add_node_actor = |id: &str,
                              members: u32,
                              kind: BodyKind,
                              pos: [f32; 3],
                              half: [f32; 3],
                              enabled: bool| {
        let mut ent = make_entity(id);
        let node = NodeComponent {
            owner: Some("panel".into()),
            members: members.into(),
        };
        ent.components
            .plugin_data
            .insert("destruction.Node".into(), serde_json::to_value(&node).unwrap());
        let body = Body {
            kind,
            shape: Shape::Box { half_extents: half },
            enabled,
            layer: 16,
            mask: u32::MAX,
            mass: 50.0,
            friction: 0.7,
            restitution: 0.15,
            ..Body::default()
        };
        physics.insert(id, &body, pos, [0.0, 0.0, 0.0, 1.0]).unwrap();
        ent.components.body = Some(body);
        proj.scene.entities.push(ent);
    };

    add_node_actor("panel.pin0", 1, BodyKind::Kinematic, [-0.5, 1.2, 0.0], [0.5, 0.5, 0.2], true);
    add_node_actor("panel.pin1", 2, BodyKind::Kinematic, [0.5, 1.2, 0.0], [0.5, 0.5, 0.2], true);
    add_node_actor("panel.piece1", 1, BodyKind::Dynamic, [-0.5, 1.2, 0.0], [0.5, 0.5, 0.2], false);
    add_node_actor("panel.piece2", 2, BodyKind::Dynamic, [0.5, 1.2, 0.0], [0.5, 0.5, 0.2], false);
    add_node_actor("panel.piece3", 3, BodyKind::Dynamic, [0.0, 1.2, 0.0], [1.0, 0.5, 0.2], false);

    (proj, physics)
}

/// Apply the planned body handoff onto `physics` (mirroring `destructionStep` in Psychoscript)
/// and acknowledge via `destruction.commit`.
fn perform_handoff(
    state: &mut Box<dyn PluginState>,
    target: &str,
    revision: u32,
    tick: u32,
    stage: &Stage,
    physics: &mut Physics,
    poses: &mut BTreeMap<String, Presentation>,
    reg: &PluginRegistry,
) -> bool {
    let mut states = BTreeMap::new();
    states.insert("destruction", state.clone());
    let qctx = make_query_ctx(tick, stage, physics, poses, &states, reg);
    let h = DestructionPlugin
        .script_query(state.as_ref(), "handoff", &json!({"target": target}), &qctx)
        .unwrap();
    if h["effective"].as_u64() != Some(tick as u64) {
        return false;
    }
    let now: Vec<Option<String>> = serde_json::from_value(h["now"].clone()).unwrap();
    let next: Vec<Option<String>> = serde_json::from_value(h["next"].clone()).unwrap();

    for old in now.iter().flatten() {
        if !next.iter().flatten().any(|n| n == old) {
            physics.apply(old, BodyAction::Enabled(false)).unwrap();
        }
    }
    for (i, new_opt) in next.iter().enumerate() {
        if let Some(new_id) = new_opt
            && now.get(i).and_then(|o| o.as_deref()) != Some(new_id.as_str())
        {
            let prev_id = now[i].as_deref().unwrap();
            let prev_pose = physics.pose(prev_id).unwrap().clone();
            physics
                .apply(
                    new_id,
                    BodyAction::Teleport {
                        translation: prev_pose.translation,
                        rotation: prev_pose.rotation,
                    },
                )
                .unwrap();
            physics.apply(new_id, BodyAction::Enabled(true)).unwrap();
        }
    }

    let other_states = BTreeMap::new();
    let mut tctx = make_tick_ctx(tick, stage, physics, poses, &other_states, reg);
    let ack = DestructionPlugin
        .script_command(
            state.as_mut(),
            "commit",
            &json!({"target": target, "revision": revision, "effective": tick}),
            &mut tctx,
        )
        .unwrap();
    assert_eq!(ack["accepted"], true, "commit failed: {ack}");
    true
}

// ============================================================================
// 1. Schema Validation, PluginData / Legacy Extensions Fallback & Dormant Mode
// ============================================================================

#[test]
fn dormant_activation_and_legacy_extension_fallback() {
    let mut proj = world::fixtures::example();
    proj.scene.entities.clear();
    assert!(!DestructionPlugin.is_active(&proj));

    proj.game
        .plugin_configs
        .insert("destruction".into(), json!(false));
    assert!(!DestructionPlugin.is_active(&proj));

    proj.game
        .plugin_configs
        .insert("destruction".into(), json!({"enabled": false}));
    assert!(!DestructionPlugin.is_active(&proj));

    proj.game
        .plugin_configs
        .insert("destruction".into(), json!({}));
    assert!(DestructionPlugin.is_active(&proj));

    // Lifted maxDebrisPackets (up to MAX_DEBRIS_PACKETS = 4096) validates cleanly; out-of-range fails.
    proj.game
        .plugin_configs
        .insert("destruction".into(), json!({"maxDebrisPackets": 999}));
    assert!(DestructionPlugin.validate_project(&proj).is_empty());

    proj.game.plugin_configs.insert(
        "destruction".into(),
        json!({"maxDebrisPackets": crate::MAX_DEBRIS_PACKETS + 1}),
    );
    let issues = DestructionPlugin.validate_project(&proj);
    assert!(!issues.is_empty());

    // Entity PluginData["destruction.*"] activates without pluginConfigs["destruction"].
    let (panel_proj, _) = build_panel_fixture();
    assert!(DestructionPlugin.is_active(&panel_proj));
    let ctx = InitCtx {
        project: &panel_proj,
        config: &Value::Null,
        seed: 1,
    };
    let boxed = DestructionPlugin.init(&ctx).unwrap();
    let st = boxed.as_any().downcast_ref::<DestructionState>().unwrap();
    assert!(st.collections.contains_key("panel"));
    assert_eq!(st.nodes.len(), 5);
}

// ============================================================================
// 2. Partition Preflight & Contact Ranking Randomized Oracles
// ============================================================================

#[test]
fn partition_preflight_matches_bfs_oracle_across_random_topologies() {
    fn oracle(g: &Spec, start: &Flags, goal: &Flags, pins: u32) -> Vec<u32> {
        let (n, b) = (g.part_ids.len(), g.bonds.len());
        let mask_of = |e: usize| g.edge[e].ends().unwrap().iter().fold(0, |m, i| m | 1u32 << i);
        let mut broken: Vec<_> = (0..b).map(|i| start.has(i)).collect();
        let changes: Vec<_> = (0..b).filter(|&i| broken[i] != goal.has(i)).collect();
        let mut needs = vec![];
        for batch in changes.chunks(g.rate as usize) {
            for i in batch {
                broken[*i] = goal.has(*i);
            }
            let mut found = 0u32;
            let mut detached = 0;
            for root in 0..n {
                if found & (1 << root) != 0 {
                    continue;
                }
                let mut mask = 1u32 << root;
                loop {
                    let prior = mask;
                    for (e, x) in broken.iter().enumerate() {
                        if !x && mask & mask_of(e) != 0 {
                            mask |= mask_of(e);
                        }
                    }
                    if mask == prior {
                        break;
                    }
                }
                found |= mask;
                if mask & pins == 0 {
                    detached += 1;
                    if !needs.contains(&mask) {
                        needs.push(mask);
                    }
                } else if (0..n).any(|i| mask & (1 << i) != 0 && g.hold[i].is_none()) {
                    return vec![0];
                }
            }
            if detached > g.limit {
                return vec![0];
            }
        }
        needs
    }

    fn next(seed: &mut u32) -> u32 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 17;
        *seed ^= *seed << 5;
        *seed
    }

    let mut seed = 425_189_123u32;
    let (mut passed, mut rejected) = (0usize, 0usize);
    for trial in 0..4_000 {
        let n = (next(&mut seed) % 31 + 2) as usize;
        let b = (next(&mut seed) % 96 + 1) as usize;
        let bits = u32::MAX >> (32 - n);
        let mut g = Spec {
            revision: 1,
            part_ids: (1..=n as u32).collect(),
            bonds: (1..=b as u32).collect(),
            edge: vec![0.into(); b],
            hold: (0..n).map(|i| Some(format!("h{i}"))).collect(),
            free: false,
            split: false,
            rate: next(&mut seed) % 8 + 1,
            limit: n as u32,
            masks: Vec::new(),
            pool: Vec::new(),
        };
        let mut pins = next(&mut seed) & bits;
        if trial % 4 == 0 {
            pins = 0;
            g.free = true;
        }
        if trial % 5 == 0 {
            g.limit = next(&mut seed) % n as u32 + 1;
        }
        if trial % 6 == 0 {
            g.hold[(next(&mut seed) as usize) % n] = None;
        }
        for e in &mut g.edge[..b] {
            let i = next(&mut seed) as usize % n;
            let j = (i + 1 + next(&mut seed) as usize % (n - 1)) % n;
            *e = ((1u32 << i) | (1u32 << j)).into();
        }
        let mut a: [u32; 3] = std::array::from_fn(|_| next(&mut seed));
        let mut z: [u32; 3] = std::array::from_fn(|_| next(&mut seed));
        match trial % 4 {
            0 => z = [u32::MAX; 3],
            1 => a = [u32::MAX; 3],
            _ => {}
        }
        if (0..b).all(|k| Flags::from(a).has(k) == Flags::from(z).has(k)) {
            a[0] ^= 1;
        }
        let (a, z) = (Flags::from(a), Flags::from(z));
        let needs = oracle(&g, &a, &z, pins);
        let mut granted = needs.clone();
        if trial % 3 == 0 && !granted.is_empty() {
            granted.swap_remove(next(&mut seed) as usize % granted.len());
        }
        granted.truncate(64);
        g.masks = granted.iter().map(|mask| (*mask).into()).collect();
        g.pool = (0..granted.len()).map(|i| Some(format!("p{i}"))).collect();
        let expected = needs.iter().all(|m| *m != 0 && granted.contains(m));
        let got = partition::preflight(&Graph::new(g), &a, &z, &pins.into()).is_ok();
        assert_eq!(got, expected, "topology {trial}, seed {seed}");
        if got {
            passed += 1;
        } else {
            rejected += 1;
        }
    }
    assert!(passed > 800 && rejected > 800);
}

#[test]
fn rank_strongest_matches_sorted_oracle() {
    let mut rng = 55u32;
    let mut roll = || {
        rng = rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        rng
    };
    for run in 0..8_000 {
        let n = run % 65;
        let mut rows = Vec::new();
        for i in 0..n {
            if run % 3 == 0 && roll() % 5 == 0 {
                continue;
            }
            let priority = run % 5 != 0 && roll() % 2 != 0;
            let impulse = match run % 6 {
                0 => 0.0,
                1 => -0.0,
                2 => i as f32,
                3 => (64 - i) as f32,
                4 => (roll() % 4) as f32,
                _ => f32::from_bits(roll() % 0x7f80_0000),
            };
            rows.push((i, priority, impulse));
        }
        let (mask, dropped) = rank::strongest(rows.iter().copied());
        rows.sort_by(|a, b| {
            b.1.cmp(&a.1)
                .then_with(|| b.2.partial_cmp(&a.2).unwrap())
                .then(a.0.cmp(&b.0))
        });
        assert_eq!(dropped, rows.len().saturating_sub(16) as u32);
        assert_eq!(
            mask,
            rows.iter().take(16).fold(0u64, |m, x| m | (1u64 << x.0))
        );
    }
}

// ============================================================================
// 3. Fracture, Support, Handoff, Physics Impact, Clearance, Debris & 25 Methods
// ============================================================================

#[test]
fn end_to_end_fracture_handoff_physics_landing_clearance_restore_and_debris() {
    let (proj, mut physics) = build_panel_fixture();
    let stage = Stage::from_project(&proj);
    let mut poses = BTreeMap::new();
    let other_states = BTreeMap::new();
    let mut reg = PluginRegistry::new();
    reg.register(DestructionPlugin).unwrap();

    // Verify all components and methods in script_schema & generated .d.ts!
    let schema = DestructionPlugin.script_schema();
    assert_eq!(schema.components.len(), 10);
    assert_eq!(schema.methods.len(), 45);
    let unique_names: std::collections::BTreeSet<&str> = schema.methods.iter().map(|m| m.name).collect();
    assert_eq!(unique_names.len(), schema.methods.len(), "plugin script method names must be globally unique");
    let dts = typescript_declarations(&reg);
    for method in [
        "condition",
        "breaks",
        "holdWrecks",
        "strike",
        "collapse",
        "repair",
        "applyField",
        "cancelField",
        "fields",
        "union",
        "unweld",
        "unions",
        "inspectBreakable",
        "cacheRecord",
        "cachePlay",
        "cacheSeek",
        "cacheStop",
        "cacheLoad",
        "cacheExport",
        "caches",
        "event",
        "events",
        "ownerMotion",
        "handoff",
        "signal",
        "inspect",
        "connection",
        "select",
        "field",
        "clearance",
        "support",
        "emission",
        "bursts",
        "landings",
        "apply",
        "cancel",
        "detach",
        "anchor",
        "connect",
        "restore",
        "impulse",
        "cue",
        "retire",
        "commit",
        "abortRestore",
    ] {
        assert!(dts.contains(method), "missing {method} in .d.ts");
    }

    let mut state = DestructionPlugin
        .init(&InitCtx {
            project: &proj,
            config: &Value::Null,
            seed: 7,
        })
        .unwrap();

    // Tick 1: initial validation + pre_physics + post_physics
    {
        let mut ctx = make_tick_ctx(1, &stage, &mut physics, &mut poses, &other_states, &reg);
        DestructionPlugin.pre_physics(state.as_mut(), &mut ctx).unwrap();
    }
    physics.step_at(&stage.terrain, stage.water_y, 1).unwrap();
    {
        let mut ctx = make_tick_ctx(1, &stage, &mut physics, &mut poses, &other_states, &reg);
        DestructionPlugin.post_physics(state.as_mut(), &mut ctx).unwrap();
    }

    // Query support path from part 1002 -> anchor 1001 via bond 5001
    {
        let mut states = BTreeMap::new();
        states.insert("destruction", state.clone());
        let qctx = make_query_ctx(1, &stage, &physics, &poses, &states, &reg);
        let sup = DestructionPlugin
            .script_query(
                state.as_ref(),
                "support",
                &json!({"target": "panel", "part": 1002}),
                &qctx,
            )
            .unwrap();
        assert_eq!(sup["available"], true);
        assert_eq!(sup["supported"], true);
        assert_eq!(sup["anchor"], 1001);
        assert_eq!(sup["count"], 2);
        assert_eq!(sup["parts"][0], 1002);
        assert_eq!(sup["parts"][1], 1001);
        assert_eq!(sup["bonds"][0], 5001);

        // Query emission with FragmentPolicy override on bond 5001
        let em = DestructionPlugin
            .script_query(
                state.as_ref(),
                "emission",
                &json!({"target": "panel", "material": 106_271_751u32, "bond": 5001}),
                &qctx,
            )
            .unwrap();
        assert_eq!(em["available"], true);
        assert_eq!(em["specific"], true);
        assert_eq!(em["style"], 2);
        assert_eq!(em["count"], 9);

        // Query ownerMotion for panel.pin0
        let om = DestructionPlugin
            .script_query(
                state.as_ref(),
                "ownerMotion",
                &json!({"target": "panel", "source": "panel.pin0"}),
                &qctx,
            )
            .unwrap();
        assert_eq!(om["available"], true);
        assert_eq!(om["enabled"], true);
        let tr = om["translation"].as_array().unwrap();
        assert!((tr[0].as_f64().unwrap() - (-0.5)).abs() < 1e-5);
        assert!((tr[1].as_f64().unwrap() - 1.2).abs() < 1e-5);
        assert!(tr[2].as_f64().unwrap().abs() < 1e-5);

        // Dry-run select
        let sel = DestructionPlugin
            .script_query(
                state.as_ref(),
                "select",
                &json!({"target": "panel", "shape": 1, "point": [0.0, 0.0, 0.0], "extent": [1.0, 0.0, 0.0], "falloff": 0.5}),
                &qctx,
            )
            .unwrap();
        assert_eq!(sel["selected"], 1);
        assert_eq!(sel["code"], 0);
    }

    // Apply partial damage (0.4 < threshold 1.0) + verify idempotent retry with -0.0!
    {
        let mut ctx = make_tick_ctx(1, &stage, &mut physics, &mut poses, &other_states, &reg);
        let r1 = DestructionPlugin
            .script_command(
                state.as_mut(),
                "apply",
                &json!({"target": "panel", "revision": 4097, "request": 1, "amount": 0.4, "point": [0.0, 0.0, 0.0]}),
                &mut ctx,
            )
            .unwrap();
        assert_eq!(r1["accepted"], true);
        assert_eq!(r1["affected"], 1);

        // Retry same request=1 with -0.0 -> must return identical ack!
        let r1_retry = DestructionPlugin
            .script_command(
                state.as_mut(),
                "apply",
                &json!({"target": "panel", "revision": 4097, "request": 1, "amount": 0.4, "point": [-0.0, 0.0, 0.0]}),
                &mut ctx,
            )
            .unwrap();
        assert_eq!(r1_retry, r1);
    }

    // Schedule a multi-tick field (request 2, start tick 2, duration 3, amount 0.4 -> breaks on tick 3!)
    {
        let mut ctx = make_tick_ctx(1, &stage, &mut physics, &mut poses, &other_states, &reg);
        let r2 = DestructionPlugin
            .script_command(
                state.as_mut(),
                "apply",
                &json!({"target": "panel", "revision": 4097, "request": 2, "amount": 0.4, "delay": 1, "duration": 3, "cause": 77}),
                &mut ctx,
            )
            .unwrap();
        assert_eq!(r2["accepted"], true);
        assert_eq!(r2["effective"], 2);
    }

    // Tick 2: scheduled field runs first pulse -> retained = 0.4 * 0.9 + 0.4 = 0.76 (< 1.0)
    // Tick 3: scheduled field runs second pulse -> retained = 0.76 * 0.9 + 0.4 = 1.084 (>= 1.0!) -> proposes handoff for tick 4!
    for tick in 2..=3 {
        let mut ctx = make_tick_ctx(tick, &stage, &mut physics, &mut poses, &other_states, &reg);
        DestructionPlugin.pre_physics(state.as_mut(), &mut ctx).unwrap();
        physics.step_at(&stage.terrain, stage.water_y, tick).unwrap();
        let mut ctx = make_tick_ctx(tick, &stage, &mut physics, &mut poses, &other_states, &reg);
        DestructionPlugin.post_physics(state.as_mut(), &mut ctx).unwrap();
    }

    // Tick 4: perform handoff (panel.pin1 -> panel.piece2) and commit!
    assert!(perform_handoff(
        &mut state,
        "panel",
        4097,
        4,
        &stage,
        &mut physics,
        &mut poses,
        &reg
    ));

    // Queue an impulse onto detached part 1 (group = 2) on tick 4!
    {
        let mut ctx = make_tick_ctx(4, &stage, &mut physics, &mut poses, &other_states, &reg);
        let imp = DestructionPlugin
            .script_command(
                state.as_mut(),
                "impulse",
                &json!({"target": "panel", "revision": 4097, "request": 3, "group": 2, "point": [0.5, 1.2, 0.0], "vector": [20.0, 0.0, 0.0]}),
                &mut ctx,
            )
            .unwrap();
        assert_eq!(imp["accepted"], true);
    }

    // Step ticks 4..=65 so panel.piece2 launches sideways, falls to flat floor (y=0), and lands!
    for tick in 4..=65 {
        let mut ctx = make_tick_ctx(tick, &stage, &mut physics, &mut poses, &other_states, &reg);
        DestructionPlugin.pre_physics(state.as_mut(), &mut ctx).unwrap();
        physics.step_at(&stage.terrain, stage.water_y, tick).unwrap();
        let mut ctx = make_tick_ctx(tick, &stage, &mut physics, &mut poses, &other_states, &reg);
        DestructionPlugin.post_physics(state.as_mut(), &mut ctx).unwrap();
    }

    // Verify BREAK, DETACH, and LAND events recorded + debris packets published!
    let st = state.as_any().downcast_ref::<DestructionState>().unwrap();
    assert_eq!(st.collections["panel"].dispatch.topology, 1);
    assert_eq!(st.collections["panel"].dispatch.supported, 0b01);
    assert!(st.collections["panel"].dispatch.landed.has(1), "expected piece2 landing");
    assert!(!st.debris_packets.is_empty(), "expected GPU debris packets published");

    // Verify events pagination, bursts, landings, and field inspection queries
    {
        let mut states = BTreeMap::new();
        states.insert("destruction", state.clone());
        let qctx = make_query_ctx(65, &stage, &physics, &poses, &states, &reg);
        let page = DestructionPlugin
            .script_query(
                state.as_ref(),
                "events",
                &json!({"target": "panel", "after": 0}),
                &qctx,
            )
            .unwrap();
        let count = page["count"].as_u64().unwrap() as usize;
        assert!(count >= 3, "expected BREAK + DETACH + LAND events, got {count}");
        let kinds: Vec<u64> = page["kind"]
            .as_array()
            .unwrap()
            .iter()
            .take(count)
            .map(|v| v.as_u64().unwrap())
            .collect();
        assert!(kinds.contains(&(events::BREAK as u64)));
        assert!(kinds.contains(&(events::DETACH as u64)));
        assert!(kinds.contains(&(events::LAND as u64)));

        let bursts = DestructionPlugin
            .script_query(state.as_ref(), "bursts", &json!({"target": "panel"}), &qctx)
            .unwrap();
        assert_eq!(bursts["available"], true);
        assert!(bursts["allocated"].as_u64().unwrap() > 0);

        // Forecast landings for the BREAK event (sequence 1)
        let landings = DestructionPlugin
            .script_query(
                state.as_ref(),
                "landings",
                &json!({"target": "panel", "sequence": 1, "wind": 2.0}),
                &qctx,
            )
            .unwrap();
        assert_eq!(landings["available"], true);
        assert!(landings["admitted"].as_u64().unwrap() > 0);
        assert!(landings["count"].as_u64().unwrap() > 0);

        let fld = DestructionPlugin
            .script_query(
                state.as_ref(),
                "field",
                &json!({"target": "panel", "field": 2}),
                &qctx,
            )
            .unwrap();
        assert_eq!(fld["available"], true);
        assert_eq!(fld["active"], false);
    }

    // Insert a third-party blocker right inside part 1's rest slot [0.5, 1.2, 0.0] -> clearance must fail with BLOCKED!
    let blocker = Body {
        kind: BodyKind::Kinematic,
        shape: Shape::Box {
            half_extents: [0.4, 0.4, 0.4],
        },
        enabled: true,
        layer: 16,
        mask: u32::MAX,
        ..Body::default()
    };
    physics
        .insert("cart", &blocker, [0.5, 1.2, 0.0], [0.0, 0.0, 0.0, 1.0])
        .unwrap();
    {
        let mut states = BTreeMap::new();
        states.insert("destruction", state.clone());
        let qctx = make_query_ctx(66, &stage, &physics, &poses, &states, &reg);
        let clr = DestructionPlugin
            .script_query(
                state.as_ref(),
                "clearance",
                &json!({"target": "panel", "group": 2}),
                &qctx,
            )
            .unwrap();
        assert_eq!(clr["clear"], false);
        assert_eq!(clr["code"], BLOCKED);
    }
    // Attempting restore while blocked fails cleanly with BLOCKED!
    {
        let mut ctx = make_tick_ctx(66, &stage, &mut physics, &mut poses, &other_states, &reg);
        let r = DestructionPlugin
            .script_command(
                state.as_mut(),
                "restore",
                &json!({"target": "panel", "revision": 4097, "request": 4, "group": 2}),
                &mut ctx,
            )
            .unwrap();
        assert_eq!(r["accepted"], false);
        assert_eq!(r["code"], BLOCKED);
    }

    // Move cart out of the way -> restore succeeds!
    physics
        .apply(
            "cart",
            BodyAction::Teleport {
                translation: [20.0, 1.2, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
        )
        .unwrap();
    {
        let mut ctx = make_tick_ctx(66, &stage, &mut physics, &mut poses, &other_states, &reg);
        let r = DestructionPlugin
            .script_command(
                state.as_mut(),
                "restore",
                &json!({"target": "panel", "revision": 4097, "request": 4, "group": 2}),
                &mut ctx,
            )
            .unwrap();
        assert_eq!(r["accepted"], true);
    }
    // Propose on tick 66, commit handoff on tick 67
    {
        let mut ctx = make_tick_ctx(66, &stage, &mut physics, &mut poses, &other_states, &reg);
        DestructionPlugin.pre_physics(state.as_mut(), &mut ctx).unwrap();
    }
    assert!(perform_handoff(
        &mut state,
        "panel",
        4097,
        67,
        &stage,
        &mut physics,
        &mut poses,
        &reg
    ));
    {
        let mut ctx = make_tick_ctx(67, &stage, &mut physics, &mut poses, &other_states, &reg);
        DestructionPlugin.pre_physics(state.as_mut(), &mut ctx).unwrap();
    }
    let st = state.as_any().downcast_ref::<DestructionState>().unwrap();
    assert_eq!(st.collections["panel"].dispatch.supported, 0b11);
    assert_eq!(st.collections["panel"].links.retained[0], 0.0);
    assert_eq!(st.collections["panel"].dispatch.topology, 2);

    // Cosmetic cue + retire
    {
        let mut ctx = make_tick_ctx(68, &stage, &mut physics, &mut poses, &other_states, &reg);
        let cue = DestructionPlugin
            .script_command(
                state.as_mut(),
                "cue",
                &json!({"target": "panel", "revision": 4097, "request": 1, "material": 106_271_751u32, "point": [0.0, 2.0, 0.0]}),
                &mut ctx,
            )
            .unwrap();
        assert_eq!(cue["accepted"], true);
        let ret = DestructionPlugin
            .script_command(
                state.as_mut(),
                "retire",
                &json!({"target": "panel", "revision": 4097, "request": 2, "shape": 0}),
                &mut ctx,
            )
            .unwrap();
        assert_eq!(ret["accepted"], true);
        assert!(ret["affected"].as_u64().unwrap() >= 1);
    }
}

/// A broken panel, its debris and what is known of its events stay where they are when the
/// origin of a streamed world moves.
#[test]
fn fractures_keep_their_place_when_the_frame_origin_moves() {
    let source = r#"function step(f) {
        const v = f.plugin("destruction"), target = "panel", revision = 4097, o = f.level.stream.origin.map(c => c * 64), at = (x, y, z) => [x - o[0], y, z - o[2]]
        const actors = {}, plan = v.handoff({ target })
        if (plan.effective === f.tick) {
            for (const old of plan.now) if (!plan.next.includes(old)) actors[old] = { enabled: false }
            plan.next.forEach((id, i) => {
                if (id === plan.now[i]) return
                const { translation, rotation } = f.actors[plan.now[i]]
                actors[id] = { enabled: true, translation, rotation }
            })
            v.commit("commit" + f.tick, { target, revision, effective: f.tick })
        }
        if (f.tick === 40) v.apply("blow", { target, revision, request: 1, amount: 4, point: [0, 0, 0] })
        if (f.tick > 44 && f.tick < 54) v.impulse("kick" + f.tick, { target, revision, request: f.tick, group: 2, point: at(0.5, 1.3, 0), vector: [6, 0, 2] })
        if (f.tick === 100) v.cue("chips", { target, revision, request: 1, material: 106271751, point: at(3, 2, 1) })
        if (f.tick === 130) v.retire("sweep", { target, revision, request: 2, shape: 1, point: at(3, 1, 1), extent: [2, 2, 2] })
        const events = v.events({ target, after: 0 }), landings = v.landings({ target, sequence: 1, wind: 2 })
        const chips = landings.points.slice(0, landings.count).map(([x, y, z]) => [x + o[0], y, z + o[2]])
        return { actors, state: { kinds: events.kind.slice(0, events.count), bursts: v.bursts({ target }), chips, turned: f.actors["panel.piece2"].rotation } }
    }
    return { step }"#;
    let (mut proj, physics) = build_panel_fixture();
    for entity in &mut proj.scene.entities {
        if let Some(pose) = physics.pose(&entity.id) {
            entity.components.transform.translation = pose.translation;
        }
    }
    let mut registry = PluginRegistry::new();
    registry.register(DestructionPlugin).unwrap();
    world::fixtures::streamed(proj, source, registry, 180, |run| {
        let state = run.plugin_state("destruction").unwrap().as_any().downcast_ref::<DestructionState>().unwrap();
        let panel = &state.collections["panel"];
        let seen = panel.history.kind.iter().zip(&panel.history.point).filter(|(kind, _)| **kind != 0);
        let mut places: Vec<_> = seen.map(|(_, point)| *point).chain([panel.collection.rest]).collect();
        places.extend(state.debris_packets.iter().map(|p| [p[0][0], p[0][1], p[0][2]]));
        places
    });
}

// ============================================================================
// 4. Deterministic `b"PEDE"` Binary Snapshot / Restore & Level Carry
// ============================================================================

#[test]
fn snapshot_restore_pede_is_bit_exact_and_replays_deterministically() {
    let (proj, mut physics_a) = build_panel_fixture();
    let stage = Stage::from_project(&proj);
    let mut poses_a = BTreeMap::new();
    let mut poses_b = BTreeMap::new();
    let other_states = BTreeMap::new();
    let mut reg = PluginRegistry::new();
    reg.register(DestructionPlugin).unwrap();

    let mut state_a = DestructionPlugin
        .init(&InitCtx {
            project: &proj,
            config: &Value::Null,
            seed: 42,
        })
        .unwrap();

    // Tick 1 + detach group 2 + tick 2 handoff
    {
        let mut ctx = make_tick_ctx(1, &stage, &mut physics_a, &mut poses_a, &other_states, &reg);
        DestructionPlugin.pre_physics(state_a.as_mut(), &mut ctx).unwrap();
        DestructionPlugin
            .script_command(
                state_a.as_mut(),
                "detach",
                &json!({"target": "panel", "revision": 4097, "request": 1, "group": 2, "cause": 9}),
                &mut ctx,
            )
            .unwrap();
    }
    physics_a.step_at(&stage.terrain, stage.water_y, 1).unwrap();
    {
        let mut ctx = make_tick_ctx(1, &stage, &mut physics_a, &mut poses_a, &other_states, &reg);
        DestructionPlugin.post_physics(state_a.as_mut(), &mut ctx).unwrap();
    }

    // Tick 2 proposes handoff for tick 3
    {
        let mut ctx = make_tick_ctx(2, &stage, &mut physics_a, &mut poses_a, &other_states, &reg);
        DestructionPlugin.pre_physics(state_a.as_mut(), &mut ctx).unwrap();
    }
    physics_a.step_at(&stage.terrain, stage.water_y, 2).unwrap();
    {
        let mut ctx = make_tick_ctx(2, &stage, &mut physics_a, &mut poses_a, &other_states, &reg);
        DestructionPlugin.post_physics(state_a.as_mut(), &mut ctx).unwrap();
    }

    // Inject -0.0 and confirm canonicalization gives bit-identical snapshot & digest!
    let mut neg_zero = state_a
        .as_any()
        .downcast_ref::<DestructionState>()
        .unwrap()
        .clone();
    neg_zero.collections.get_mut("panel").unwrap().collection.rest[0] = -0.0;
    neg_zero.config.default_floor = -0.0;
    let snap_a = state_a.snapshot();
    assert_eq!(&snap_a[0..4], b"PEDE");
    assert_eq!(state_a.digest(), neg_zero.digest());
    assert_eq!(snap_a, neg_zero.snapshot());

    // Restore into a fresh blank DestructionState and verify bit-exact replay!
    let mut state_b: Box<dyn PluginState> = Box::new(DestructionState::default());
    state_b.restore(&snap_a).unwrap();
    assert_eq!(state_b.snapshot(), snap_a);
    let mut physics_b = physics_a.clone();

    // Commit handoff on tick 3 on both timelines and simulate through tick 40.
    assert!(perform_handoff(
        &mut state_a,
        "panel",
        4097,
        3,
        &stage,
        &mut physics_a,
        &mut poses_a,
        &reg
    ));
    assert!(perform_handoff(
        &mut state_b,
        "panel",
        4097,
        3,
        &stage,
        &mut physics_b,
        &mut poses_b,
        &reg
    ));

    for tick in 3..=40 {
        {
            let mut ctx = make_tick_ctx(tick, &stage, &mut physics_a, &mut poses_a, &other_states, &reg);
            DestructionPlugin.pre_physics(state_a.as_mut(), &mut ctx).unwrap();
        }
        {
            let mut ctx = make_tick_ctx(tick, &stage, &mut physics_b, &mut poses_b, &other_states, &reg);
            DestructionPlugin.pre_physics(state_b.as_mut(), &mut ctx).unwrap();
        }
        physics_a.step_at(&stage.terrain, stage.water_y, tick).unwrap();
        physics_b.step_at(&stage.terrain, stage.water_y, tick).unwrap();
        {
            let mut ctx = make_tick_ctx(tick, &stage, &mut physics_a, &mut poses_a, &other_states, &reg);
            DestructionPlugin.post_physics(state_a.as_mut(), &mut ctx).unwrap();
        }
        {
            let mut ctx = make_tick_ctx(tick, &stage, &mut physics_b, &mut poses_b, &other_states, &reg);
            DestructionPlugin.post_physics(state_b.as_mut(), &mut ctx).unwrap();
        }
        assert_eq!(state_a.digest(), state_b.digest(), "diverged at tick {tick}");
    }

    // Corrupt magic & truncated snapshots rejected cleanly without panic.
    let mut bad = snap_a.clone();
    bad[0] = b'X';
    assert!(state_b.restore(&bad).is_err());
    assert!(state_b.restore(&snap_a[..8]).is_err());

    // Verify level carry preserves carried entity state cleanly.
    let mut next_level = DestructionState::default();
    let mut carry = world::levels::Carry::default();
    carry.entities.insert("panel".into());
    DestructionPlugin
        .carry(state_a.as_ref(), &mut next_level, &carry)
        .unwrap();
    assert!(next_level.collections.contains_key("panel"));
    assert_eq!(next_level.collections["panel"].dispatch.topology, 1);
}

// ============================================================================
// 5. Cross-Plugin Atmosphere Wind & Ocean Splash Coupling
// ============================================================================

#[test]
fn optional_atmosphere_and_ocean_services_couple_into_debris() {
    #[derive(Clone)]
    struct StubAtmo;
    impl PluginState for StubAtmo {
        fn as_any(&self) -> &dyn std::any::Any { self }
        fn as_any_mut(&mut self) -> &mut dyn std::any::Any { self }
        fn clone_box(&self) -> Box<dyn PluginState> { Box::new(self.clone()) }
        fn snapshot(&self) -> Vec<u8> { Vec::new() }
        fn restore(&mut self, _: &[u8]) -> world::Result<()> { Ok(()) }
    }
    impl AtmosphereField for StubAtmo {
        fn sample(&self, _p: Vec3, _s: f32) -> AtmosphereSample {
            AtmosphereSample {
                wind: Vec3::new(12.0, 0.0, -4.0),
                ..Default::default()
            }
        }
    }
    struct StubAtmoPlugin;
    impl SimPlugin for StubAtmoPlugin {
        fn id(&self) -> PluginId { "atmosphere" }
        fn init(&self, _: &InitCtx<'_>) -> world::Result<Box<dyn PluginState>> { Ok(Box::new(StubAtmo)) }
        fn atmosphere_field<'a>(&self, s: &'a dyn PluginState) -> Option<&'a dyn AtmosphereField> {
            s.as_any().downcast_ref::<StubAtmo>().map(|x| x as &dyn AtmosphereField)
        }
    }

    #[derive(Clone)]
    struct StubWater;
    impl PluginState for StubWater {
        fn as_any(&self) -> &dyn std::any::Any { self }
        fn as_any_mut(&mut self) -> &mut dyn std::any::Any { self }
        fn clone_box(&self) -> Box<dyn PluginState> { Box::new(self.clone()) }
        fn snapshot(&self) -> Vec<u8> { Vec::new() }
        fn restore(&mut self, _: &[u8]) -> world::Result<()> { Ok(()) }
    }
    impl WaterField for StubWater {
        fn sample(&self, _p: Vec3, _s: f32) -> Option<WaterSurfaceSample> {
            Some(WaterSurfaceSample {
                height: 1.0,
                normal: Vec3::Y,
                ..Default::default()
            })
        }
    }
    struct StubOceanPlugin;
    impl SimPlugin for StubOceanPlugin {
        fn id(&self) -> PluginId { "ocean" }
        fn init(&self, _: &InitCtx<'_>) -> world::Result<Box<dyn PluginState>> { Ok(Box::new(StubWater)) }
        fn water_field<'a>(&self, s: &'a dyn PluginState) -> Option<&'a dyn WaterField> {
            s.as_any().downcast_ref::<StubWater>().map(|x| x as &dyn WaterField)
        }
    }

    let (proj, mut physics) = build_panel_fixture();
    let stage = Stage::from_project(&proj);
    let mut poses = BTreeMap::new();
    let mut reg = PluginRegistry::new();
    reg.register(StubAtmoPlugin).unwrap();
    reg.register(StubOceanPlugin).unwrap();
    reg.register(DestructionPlugin).unwrap();
    // Confirm optional_dependencies places destruction after atmosphere & ocean!
    let ids: Vec<_> = reg.iter().map(|p| p.id()).collect();
    assert_eq!(ids.last().copied(), Some("destruction"));

    let mut other_states: BTreeMap<PluginId, Box<dyn PluginState>> = BTreeMap::new();
    other_states.insert("atmosphere", Box::new(StubAtmo));
    other_states.insert("ocean", Box::new(StubWater));

    let mut state = DestructionPlugin
        .init(&InitCtx {
            project: &proj,
            config: &Value::Null,
            seed: 1,
        })
        .unwrap();

    // Emit a cue -> post_physics couples StubAtmo wind into the debris packet!
    {
        let mut ctx = make_tick_ctx(1, &stage, &mut physics, &mut poses, &other_states, &reg);
        DestructionPlugin.pre_physics(state.as_mut(), &mut ctx).unwrap();
        DestructionPlugin
            .script_command(
                state.as_mut(),
                "cue",
                &json!({"target": "panel", "revision": 4097, "request": 1, "material": 106_271_751u32, "point": [0.0, 2.0, 0.0]}),
                &mut ctx,
            )
            .unwrap();
    }
    physics.step_at(&stage.terrain, stage.water_y, 1).unwrap();
    {
        let mut ctx = make_tick_ctx(1, &stage, &mut physics, &mut poses, &other_states, &reg);
        DestructionPlugin.post_physics(state.as_mut(), &mut ctx).unwrap();
    }
    let st = state.as_any().downcast_ref::<DestructionState>().unwrap();
    assert_eq!(st.debris_packets.len(), 1);
    // Packet row 6 holds [cues, drift_x = 12 * 0.1 = 1.2, drift_z = -4 * 0.1 = -0.4, salt_hi]
    assert!((st.debris_packets[0][6][1] - 1.2).abs() < 1e-4);
    assert!((st.debris_packets[0][6][2] - (-0.4)).abs() < 1e-4);

    // Ensure H and N constants match expectations
    assert_eq!(N, 32);
    assert_eq!(H, 336);
}

// ============================================================================
// 6. Native WGSL Static Naga Validation & Live wgpu Pipeline Verification
// ============================================================================

#[cfg(feature = "render")]
#[test]
fn all_native_wgsl_shaders_parse_and_validate_with_naga() {
    for (name, wgsl) in crate::render::shaders::all_linked_shaders() {
        assert!(
            !wgsl.contains("oe:repeat"),
            "{name} still contains legacy // oe:repeat macro"
        );
        assert!(
            !wgsl.contains("oe.screen.zw"),
            "{name} still contains legacy oe.screen.zw"
        );
        let module = naga::front::wgsl::parse_str(&wgsl).unwrap_or_else(|e| {
            panic!("{name} WGSL parse error:\n{}", e.emit_to_string(&wgsl))
        });
        let mut validator = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        );
        validator.validate(&module).unwrap_or_else(|e| {
            panic!("{name} WGSL validation error:\n{}", e.emit_to_string(&wgsl))
        });
    }
}

#[cfg(all(feature = "render", not(target_arch = "wasm32")))]
#[test]
fn live_wgpu_pipelines_bind_groups_and_command_encoding_validate() {
    use ::render::plugin::{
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

    // Dormant check on RenderPlugin
    let mut empty_proj = world::fixtures::example();
    empty_proj.scene.entities.clear();
    assert!(!RenderPlugin::is_active(&DestructionPlugin, &empty_proj));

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
        extent: [256, 144],
        frame_bind_group_layout: &group0_layout,
    };

    let (proj, _) = build_panel_fixture();
    assert!(RenderPlugin::is_active(&DestructionPlugin, &proj));
    let mut sim_state =
        DestructionState::from_project(&proj, crate::schema::DestructionConfig::default()).unwrap();
    // Seed one active debris packet so PreCompute + Opaque passes encode!
    sim_state.debris_packets.push([
        [0.0, 1.2, 0.0, 1.0],
        [0.68, 0.54, 0.39, 0.0],
        [0.0, 2.2, 0.0, 2.4],
        [0.054, 11.0, 9.81, 0.38],
        [4.6, 0.4, 3.4, 1.0],
        [0.0, 1234.0, 6.0, 6.0],
        [2.0, 0.1, -8192.0, 0.0],
        [0.81, 0.01, 0.0, 0.26],
    ]);
    sim_state.tick = 5;

    let mut inst = DestructionPlugin.create(&gpu, &proj).unwrap();
    inst.prepare(&gpu, Some(&sim_state), &FrameView::default());
    assert_eq!(inst.report()["activePackets"], 1);
    inst.resize(&gpu, [320, 180]);
    assert_eq!(inst.report()["extent"], json!([320, 180]));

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
        [320, 180, 1],
        wgpu::TextureFormat::Rgba16Float,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
    );
    let motion_tex = mk_tex(
        "test-motion",
        [320, 180, 1],
        wgpu::TextureFormat::Rgba16Float,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    let depth_tex = mk_tex(
        "test-depth",
        [320, 180, 1],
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
        extent: [320, 180],
    };

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("test-pe-destruction-encode"),
    });
    inst.encode(RenderStage::PreCompute, &mut encoder, &pass_ctx);
    inst.encode(RenderStage::Opaque, &mut encoder, &pass_ctx);
    queue.submit(Some(encoder.finish()));
    assert_eq!(inst.report()["passesEncoded"], 3);

    let err = wait(scope.pop());
    assert!(
        err.is_none(),
        "pe-destruction wgpu pipeline/bind-group validation failed: {err:?}"
    );
}

// ============================================================================
// 7. Native AuthorPlugin Registration, Cooker Commands & Patch Ops
// ============================================================================

#[cfg(feature = "author")]
#[test]
fn author_plugin_registers_its_commands_and_schemas_and_executes_cooker_and_patch_ops() {
    use engine::plugin::AuthorPluginRegistry;

    let mut reg = AuthorPluginRegistry::new();
    reg.register(DestructionPlugin).unwrap();
    assert_eq!(reg.commands().len(), 17);
    assert_eq!(reg.schemas().len(), 10);

    for cmd in [
        "destruction.describe",
        "destruction.material",
        "destruction.create",
        "destruction.edit",
        "destruction.fracture",
        "destruction.connections",
        "destruction.inspect",
        "destruction.validate",
        "destruction.prepare",
        "destruction.inspectSolid",
        "destruction.compileSolid",
        "destruction.compile",
        "destruction.breakable",
        "destruction.configure",
        "destruction.clear",
        "destruction.status",
        "destruction.query",
    ] {
        assert!(reg.command(cmd).is_some(), "missing command {cmd}");
    }

    for schema_name in [
        "destruction.Collection",
        "destruction.Links",
        "destruction.Dispatch",
        "destruction.Scheduled",
        "destruction.History",
        "destruction.ContactTail",
        "destruction.Node",
        "destruction.FragmentPolicy",
        "destruction.Debris",
        "destruction.Breakable",
    ] {
        assert!(reg.schema(schema_name).is_some(), "missing schema {schema_name}");
    }

    // Run cook_handle across describe, material, create, compile, and compileSolid
    let desc = crate::author::cook_handle("describe", &json!({})).unwrap();
    assert_eq!(desc["version"], 1);
    assert_eq!(desc["presets"], json!(["lintel", "wall", "rail", "free"]));

    let mat = crate::author::cook_handle(
        "material",
        &json!({"name": "brick", "properties": {"retention": 0.42}}),
    )
    .unwrap();
    assert_eq!(mat["values"]["retention"], 0.42);
    assert_eq!(mat["origin"]["retention"], "overrides");

    let compiled = crate::author::cook_handle("compile", &json!({"preset": "lintel"})).unwrap();
    assert_eq!(compiled["ok"], true);
    assert!(compiled["binding"].is_object());
    assert!(compiled["probe"].is_object());
    assert!(compiled["recipe"].is_object());

    let solid = crate::author::cook_handle("compileSolid", &json!({})).unwrap();
    assert_eq!(solid["ok"], true);
    assert!(solid["surfaces"].is_object());
    assert!(solid["binding"].is_object());

    // Test patch_op configure + validate_project + clear
    let mut proj = world::fixtures::example();
    proj.scene.entities.clear();
    reg.apply_patch_op(
        "destruction.configure",
        &json!({"value": {"maxDebrisPackets": 32, "defaultFloor": -0.5}}),
        &mut proj,
    )
    .unwrap()
    .unwrap();
    assert!(proj.game.plugin_configs.contains_key("destruction"));
    let mut issues = Vec::new();
    reg.validate_project(&proj, &mut issues);
    assert!(issues.is_empty());

    reg.apply_patch_op("destruction.clear", &json!({}), &mut proj)
        .unwrap()
        .unwrap();
    assert!(!proj.game.plugin_configs.contains_key("destruction"));
}

#[test]
fn round2_lifted_debris_packets_palette_scheduled_fields_and_clearance() {
    // 1. Debris packets > 64 (100 simultaneous packets) + dynamic palette > 16 (24 materials)
    let (mut proj, mut physics) = build_panel_fixture();
    proj.game.plugin_configs.insert(
        "destruction".into(),
        json!({"maxDebrisPackets": 256, "maxDebrisFragments": 65_536}),
    );
    let palette_mats: Vec<u32> = (1..=24u32).map(|k| 106_271_750 + k).collect();
    let panel_ent = proj
        .scene
        .entities
        .iter_mut()
        .find(|e| e.id == "panel")
        .unwrap();
    let mut deb: DebrisComponent = serde_json::from_value(
        panel_ent.components.plugin_data["destruction.Debris"].clone(),
    )
    .unwrap();
    deb.materials = palette_mats.clone();
    deb.styles = vec![[0.6, 0.5, 0.4, 0.0]; 24];
    deb.finish = vec![[0.7, 0.05, 0.0, 0.2]; 24];
    deb.counts = vec![4; 24];
    deb.capacity = 65_536;
    assert!(deb.validate().is_ok());
    deb.normalize();
    assert_eq!(deb.materials.len(), 24);
    panel_ent
        .components
        .plugin_data
        .insert("destruction.Debris".into(), serde_json::to_value(&deb).unwrap());

    // Palette > MAX_DEBRIS_PALETTE is rejected cleanly
    let mut too_many_pal = deb.clone();
    too_many_pal.materials.resize(crate::MAX_DEBRIS_PALETTE + 1, 1);
    assert!(too_many_pal.validate().is_err());

    assert!(DestructionPlugin.validate_project(&proj).is_empty());
    let stage = Stage::from_project(&proj);
    let mut poses = BTreeMap::new();
    let other_states = BTreeMap::new();
    let mut reg = PluginRegistry::new();
    reg.register(DestructionPlugin).unwrap();

    let mut state = DestructionPlugin
        .init(&InitCtx {
            project: &proj,
            config: &proj.game.plugin_configs["destruction"],
            seed: 1,
        })
        .unwrap();

    // Emit 100 cues using all 24 materials (including the 24th entry beyond legacy 16!)
    {
        let mut ctx = make_tick_ctx(1, &stage, &mut physics, &mut poses, &other_states, &reg);
        DestructionPlugin.pre_physics(state.as_mut(), &mut ctx).unwrap();
        for req in 1..=100u32 {
            let mat = palette_mats[(req as usize - 1) % 24];
            let r = DestructionPlugin
                .script_command(
                    state.as_mut(),
                    "cue",
                    &json!({
                        "target": "panel",
                        "revision": 4097,
                        "request": req,
                        "material": mat,
                        "point": [0.0, 2.0, 0.0]
                    }),
                    &mut ctx,
                )
                .unwrap();
            assert_eq!(r["accepted"], true, "cue {req} failed: {r}");
        }
    }
    physics.step_at(&stage.terrain, stage.water_y, 1).unwrap();
    {
        let mut ctx = make_tick_ctx(1, &stage, &mut physics, &mut poses, &other_states, &reg);
        DestructionPlugin.post_physics(state.as_mut(), &mut ctx).unwrap();
    }
    let st = state.as_any().downcast_ref::<DestructionState>().unwrap();
    assert_eq!(
        st.debris_packets.len(),
        100,
        "expected > 64 GPU debris packets when maxDebrisPackets=256"
    );

    // 2. Concurrent scheduled damage fields > 4 (enqueue 40 fields, exercising active_hi >= bit 32!)
    {
        let mut ctx = make_tick_ctx(2, &stage, &mut physics, &mut poses, &other_states, &reg);
        for req in 1..=40u32 {
            let r = DestructionPlugin
                .script_command(
                    state.as_mut(),
                    "apply",
                    &json!({
                        "target": "panel",
                        "revision": 4097,
                        "request": req,
                        "amount": 0.01,
                        "delay": 100,
                        "duration": 5,
                        "cause": req
                    }),
                    &mut ctx,
                )
                .unwrap();
            assert_eq!(r["accepted"], true, "scheduled field {req} failed: {r}");
        }
    }
    let st = state.as_any().downcast_ref::<DestructionState>().unwrap();
    assert_eq!(st.collections["panel"].scheduled.slots(), 40);
    assert_ne!(st.collections["panel"].scheduled.active_hi, 0);

    // PEDE v2 snapshot/restore preserves >16 palette, 100 debris packets, and 40 scheduled fields!
    let snap = state.snapshot();
    assert_eq!(&snap[..8], b"PEDE\x02\0\0\0");
    let mut restored = DestructionState::default();
    restored.restore(&snap).unwrap();
    assert_eq!(restored.snapshot(), snap);
    assert_eq!(restored.debris_packets.len(), 100);
    assert_eq!(restored.collections["panel"].debris.as_ref().unwrap().materials.len(), 24);
    assert_eq!(restored.collections["panel"].scheduled.slots(), 40);
    assert_eq!(
        restored.collections["panel"].scheduled.active_mask().count_ones(),
        40
    );

    // Cancel field #40 (in active_hi) cleanly
    {
        let mut ctx = make_tick_ctx(2, &stage, &mut physics, &mut poses, &other_states, &reg);
        let cancel = DestructionPlugin
            .script_command(
                state.as_mut(),
                "cancel",
                &json!({"target": "panel", "revision": 4097, "request": 41, "field": 40}),
                &mut ctx,
            )
            .unwrap();
        assert_eq!(cancel["accepted"], true);
    }
    let st = state.as_any().downcast_ref::<DestructionState>().unwrap();
    assert_eq!(
        st.collections["panel"].scheduled.active_mask().count_ones(),
        39
    );

    // 3. Clearance query with > 64 overlapping own-assembly parts passes without false BLOCKED!
    let mut wide_physics = Physics::new(Default::default()).unwrap();
    let count = 72usize;
    let mut col = CollectionComponent {
        revision: 7,
        count: count as u32,
        bonds: 0,
        part: (1..=count as u32).collect(),
        local: vec![[0.0, 1.0, 0.0]; count],
        material: vec![1; count],
        hold: (0..count).map(|i| Some(format!("w.pin{i}"))).collect(),
        radius: vec![[0.5, 0.5, 0.5]; count],
        rest: [0.0, 0.0, 0.0],
        rotation: [0.0, 0.0, 0.0, 1.0],
        original: crate::sets::PartSet::first_n(count),
        active: count as u32,
        rate: 8,
        layer: 16,
        mask: u32::MAX,
        ..Default::default()
    };
    let mut disp = DispatchComponent {
        now: (0..count).map(|i| Some(format!("w.pin{i}"))).collect(),
        supported: crate::sets::PartSet::first_n(count),
        pins: crate::sets::PartSet::first_n(count),
        goal_pins: crate::sets::PartSet::first_n(count),
        ..Default::default()
    };
    col.normalize();
    disp.normalize();
    for i in 0..count {
        let body = Body {
            kind: BodyKind::Kinematic,
            shape: Shape::Box {
                half_extents: [0.4, 0.4, 0.4],
            },
            enabled: true,
            layer: 16,
            mask: u32::MAX,
            ..Body::default()
        };
        wide_physics
            .insert(&format!("w.pin{i}"), &body, [0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0])
            .unwrap();
    }
    let mut rt = crate::sim::CollectionRuntime {
        id: "w".into(),
        collection: col,
        dispatch: disp,
        ..Default::default()
    };
    rt.normalize();
    let g = rt.graph();
    let terrain = flat_terrain();
    let one = crate::sets::PartSet::one(count, 0);
    // All 72 overlapping bodies are own holders -> clearance MUST succeed!
    assert_eq!(crate::damage::clearance(&rt, &g, &one, &wide_physics, &terrain), Ok(()));
    // Adding 1 third-party blocker triggers BLOCKED!
    let blocker = Body {
        kind: BodyKind::Kinematic,
        shape: Shape::Box {
            half_extents: [0.4, 0.4, 0.4],
        },
        enabled: true,
        layer: 16,
        mask: u32::MAX,
        ..Body::default()
    };
    wide_physics
        .insert("intruder", &blocker, [0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0])
        .unwrap();
    assert_eq!(
        crate::damage::clearance(&rt, &g, &one, &wide_physics, &terrain),
        Err(BLOCKED)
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

/// A glTF file of boxes, each its own solid.
#[cfg(feature = "author")]
fn boxes_glb(boxes: &[(Vec3, Vec3)]) -> Vec<u8> {
    let (mut places, mut normals, mut indices) = (vec![], vec![], vec![]);
    for &(lo, hi) in boxes {
        for axis in 0..3 {
            for side in [0., 1.] {
                let mut n = Vec3::ZERO;
                n[axis] = side * 2. - 1.;
                let first = places.len() as u32;
                for (u, v) in [(0., 0.), (1., 0.), (1., 1.), (0., 1.)] {
                    let mut p = Vec3::ZERO;
                    (p[axis], p[(axis + 1) % 3], p[(axis + 2) % 3]) = (side, u, v);
                    places.push((lo + (hi - lo) * p).to_array());
                    normals.push(n.to_array());
                }
                let q = if side > 0. { [0, 1, 2, 0, 2, 3] } else { [0, 2, 1, 0, 3, 2] };
                indices.extend(q.map(|i| first + i));
            }
        }
    }
    let (n, k) = (places.len(), indices.len());
    let (lo, hi) = places.iter().fold((Vec3::MAX, Vec3::MIN), |b, p| (b.0.min((*p).into()), b.1.max((*p).into())));
    let bytes = |v: &[[f32; 3]]| v.iter().flatten().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>();
    let mut bin = [bytes(&places), bytes(&normals)].concat();
    bin.extend(indices.iter().flat_map(|i| i.to_le_bytes()));
    let mut text = json!({"asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0]}], "nodes": [{"mesh": 0}],
        "meshes": [{"primitives": [{"attributes": {"POSITION": 0, "NORMAL": 1}, "indices": 2}]}], "buffers": [{"byteLength": bin.len()}],
        "bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": n * 12}, {"buffer": 0, "byteOffset": n * 12, "byteLength": n * 12}, {"buffer": 0, "byteOffset": n * 24, "byteLength": k * 4}],
        "accessors": [{"bufferView": 0, "componentType": 5126, "count": n, "type": "VEC3", "min": lo.to_array(), "max": hi.to_array()},
            {"bufferView": 1, "componentType": 5126, "count": n, "type": "VEC3"}, {"bufferView": 2, "componentType": 5125, "count": k, "type": "SCALAR"}]})
    .to_string()
    .into_bytes();
    text.resize(text.len().next_multiple_of(4), b' ');
    let mut out = b"glTF\x02\0\0\0".to_vec();
    out.extend((28 + text.len() as u32 + bin.len() as u32).to_le_bytes());
    for (kind, part) in [(b"JSON", &text), (b"BIN\0", &bin)] {
        out.extend((part.len() as u32).to_le_bytes());
        out.extend(kind);
        out.extend(part);
    }
    out
}

/// From a plain glTF file to a building that loses pieces.
#[cfg(feature = "author")]
#[test]
fn a_finished_model_is_cut_attached_and_breaks_in_a_run() {
    pe_importers::register_all();
    let root = std::env::temp_dir().join(format!("pe-breakable-{}", std::process::id()));
    std::fs::create_dir_all(root.join("assets")).unwrap();
    let v = Vec3::new;
    let glb = boxes_glb(&[
        (v(-6., 0., -6.), v(6., 0.3, 6.)),
        (v(-6., 0.3, -6.), v(6., 9., -5.6)),
        (v(-6., 0.3, 5.6), v(6., 9., 6.)),
        (v(-6., 0.3, -5.6), v(-5.6, 9., 5.6)),
        (v(5.6, 0.3, -5.6), v(6., 9., 5.6)),
        (v(-6., 9., -6.), v(6., 9.3, 6.)),
    ]);
    let digest = world::digest(&glb);
    engine::assets::persist(&root, &digest, &glb).unwrap();
    let mut p = world::fixtures::example();
    p.game.terrain = Some(flat_terrain());
    p.scene.entities.clear();
    let asset = json!({"source": engine::assets::source_name(&digest, "glb"), "digest": digest, "format": "glb", "bytes": glb.len(),
        "license": "own", "author": "own", "distribute": true, "settings": {"visual": true, "pivot": "source"}});
    p.assets.insert("hut".into(), serde_json::from_value(asset).unwrap());
    let mut e = make_entity("hut");
    e.components.transform.translation = [20., 0., 0.];
    e.components.visual = serde_json::from_value(json!({"kind": "model", "asset": "hut"})).unwrap();
    p.scene.entities.push(e);
    let made = crate::author::breakable(&root, &mut p, &json!({"asset": "hut", "health": 500, "recipe": {"pieces": 40, "seed": 5}})).unwrap();
    assert_eq!((&made["asset"], &made["entities"]), (&json!("hut.broken"), &json!(["hut"])), "{made}");
    let pieces = made["report"]["pieces"].as_u64().unwrap();
    assert!((20..80).contains(&pieces) && made["report"]["onGround"] == 1, "{made}");
    assert!(DestructionPlugin.validate_project(&p).is_empty(), "{:?}", DestructionPlugin.validate_project(&p));
    // A second cut replaces the first and attaches only once.
    crate::author::breakable(&root, &mut p, &json!({"asset": "hut", "health": 500, "recipe": {"pieces": 40, "seed": 5}})).unwrap();
    assert_eq!(p.scene.entities[0].components.visual.as_ref().unwrap().parts.len(), 1);
    std::fs::remove_dir_all(&root).unwrap();

    let mut state = DestructionPlugin.init(&InitCtx { project: &p, config: &json!({}), seed: 7 }).unwrap();
    let (stage, registry, others) = (Stage::from_project(&p), PluginRegistry::new(), BTreeMap::new());
    let mut physics = Physics::new(Default::default()).unwrap();
    let mut poses = BTreeMap::from([("hut".to_owned(), Presentation { translation: [20., 0., 0.], ..Default::default() })]);
    let args = json!({"target": "hut", "point": [26, 5, 0], "radius": 3, "damage": 60});
    let state = state.as_mut();
    let reply = DestructionPlugin.script_command(state, "strike", &args, &mut make_tick_ctx(0, &stage, &mut physics, &mut poses, &others, &registry)).unwrap();
    assert!(reply["accepted"] == true && reply["affected"] == 1, "{reply}");
    for tick in 1..400 {
        DestructionPlugin.pre_physics(state, &mut make_tick_ctx(tick, &stage, &mut physics, &mut poses, &others, &registry)).unwrap();
        physics.step(&stage.terrain, -100.).unwrap();
        DestructionPlugin.post_physics(state, &mut make_tick_ctx(tick, &stage, &mut physics, &mut poses, &others, &registry)).unwrap();
    }
    let now = DestructionPlugin.script_query(state, "condition", &json!({"target": "hut"}), &make_query_ctx(400, &stage, &physics, &poses, &others, &registry)).unwrap();
    assert!(now["broken"] == true && now["moving"] == 0 && now["health"].as_f64().unwrap() <= 440., "{now}");
    let shown = state.pieces("hut", 1.).unwrap();
    assert_eq!(shown.joints.len() as u64, pieces + made["report"]["heaps"].as_u64().unwrap());
}

#[cfg(feature = "render")]
#[test]
fn a_chip_keeps_its_twelve_faces_with_shared_corners() {
    // The corners of every face, as the shader lists them for its twelve vertices.
    let source = crate::render::shaders::FRAGMENT_DRAW;
    let table = source.split("var faces = array<vec3u, 12>(").nth(1).unwrap();
    let table = table.split(");\n").next().unwrap();
    let numbers: Vec<[u32; 3]> = table
        .split("vec3u(")
        .skip(1)
        .map(|face| {
            let n: Vec<u32> = face
                .split(')')
                .next()
                .unwrap()
                .split(',')
                .map(|n| n.trim().trim_end_matches('u').parse().unwrap())
                .collect();
            [n[0], n[1], n[2]]
        })
        .collect();
    assert_eq!(numbers.len(), 12);
    for (face, own) in crate::render::CHIP_INDICES.chunks_exact(3).zip(0u16..) {
        // The first vertex is the face's own, so its flat normal is the face's.
        assert_eq!(face[0], own);
        let drawn = [0, 1, 2].map(|k| numbers[face[k] as usize][0]);
        assert_eq!(drawn, numbers[own as usize], "face {own}");
    }
    // The solid is closed: every edge is walked once each way.
    let mut edges = std::collections::HashSet::new();
    for [a, b, c] in &numbers {
        for edge in [(a, b), (b, c), (c, a)] {
            assert!(edges.insert(edge));
        }
    }
    assert!(edges.iter().all(|(a, b)| edges.contains(&(*b, *a))));
}
