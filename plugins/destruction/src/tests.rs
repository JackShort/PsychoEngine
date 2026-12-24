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
use crate::graph::{Flags, Graph};
use crate::partition;
use crate::rank;
use crate::schema::{
    CollectionComponent, DebrisComponent, DispatchComponent, FragmentPolicyComponent,
    LinksComponent, NodeComponent,
};
use crate::sim::DestructionState;
use crate::{BLOCKED, BitSet, DEFAULT_HISTORY_CAPACITY, DEFAULT_PARTS, DestructionPlugin};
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
        original: BitSet::from_u32(1),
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
        edge: vec![BitSet::from_u32(0b11)],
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
        members: vec![
            BitSet::from_u32(1),
            BitSet::from_u32(2),
            BitSet::from_u32(3),
        ],
        bodies: vec![
            Some("panel.piece1".into()),
            Some("panel.piece2".into()),
            Some("panel.piece3".into()),
        ],
        centre: vec![[-0.5, 0.0, 0.0], [0.5, 0.0, 0.0], [0.0, 0.0, 0.0]],
        orientation: vec![[0.0, 0.0, 0.0, 1.0]; 3],
        pool_size: 3,
        now: vec![Some("panel.pin0".into()), Some("panel.pin1".into())],
        supported: BitSet::from_u32(0b11),
        pins: BitSet::from_u32(0b01),
        goal_pins: BitSet::from_u32(0b01),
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
                              members: BitSet,
                              kind: BodyKind,
                              pos: [f32; 3],
                              half: [f32; 3],
                              enabled: bool| {
        let mut ent = make_entity(id);
        let node = NodeComponent {
            owner: Some("panel".into()),
            members,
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

    add_node_actor("panel.pin0", BitSet::from_u32(1), BodyKind::Kinematic, [-0.5, 1.2, 0.0], [0.5, 0.5, 0.2], true);
    add_node_actor("panel.pin1", BitSet::from_u32(2), BodyKind::Kinematic, [0.5, 1.2, 0.0], [0.5, 0.5, 0.2], true);
    add_node_actor("panel.piece1", BitSet::from_u32(1), BodyKind::Dynamic, [-0.5, 1.2, 0.0], [0.5, 0.5, 0.2], false);
    add_node_actor("panel.piece2", BitSet::from_u32(2), BodyKind::Dynamic, [0.5, 1.2, 0.0], [0.5, 0.5, 0.2], false);
    add_node_actor("panel.piece3", BitSet::from_u32(3), BodyKind::Dynamic, [0.0, 1.2, 0.0], [1.0, 0.5, 0.2], false);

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

    // Large packet budgets are valid (dynamically growable up to hardware limits).
    proj.game
        .plugin_configs
        .insert("destruction".into(), json!({"maxDebrisPackets": 999}));
    assert!(DestructionPlugin.validate_project(&proj).is_empty());

    // Invalid config (zero packet budget) produces structured validation issues.
    proj.game
        .plugin_configs
        .insert("destruction".into(), json!({"maxDebrisPackets": 0}));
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
    fn oracle(g: &Graph, start: &Flags, goal: &Flags, pins: &BitSet) -> Option<Vec<BitSet>> {
        let mut broken: Vec<_> = (0..g.b).map(|i| start.has(i)).collect();
        let changes: Vec<_> = (0..g.b).filter(|&i| broken[i] != goal.has(i)).collect();
        let mut needs = vec![];
        for batch in changes.chunks(g.rate as usize) {
            for &i in batch {
                broken[i] = goal.has(i);
            }
            let mut found = BitSet::new();
            let mut detached = 0;
            for root in 0..g.n {
                if found.has(root) {
                    continue;
                }
                let mut mask = BitSet::from_bit(root);
                loop {
                    let prior = mask.clone();
                    for (e, &x) in broken.iter().enumerate() {
                        if !x && mask.intersects(&g.edge[e]) {
                            mask.union_with(&g.edge[e]);
                        }
                    }
                    if mask == prior {
                        break;
                    }
                }
                found.union_with(&mask);
                if !mask.intersects(pins) {
                    detached += 1;
                    if !needs.contains(&mask) {
                        needs.push(mask);
                    }
                } else if mask.iter().any(|i| g.hold[i].is_none()) {
                    return None;
                }
            }
            if detached > g.limit {
                return None;
            }
        }
        Some(needs)
    }

    fn next(seed: &mut u32) -> u32 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 17;
        *seed ^= *seed << 5;
        *seed
    }

    fn random_bitset(seed: &mut u32, len: usize) -> BitSet {
        let words = len.div_ceil(32);
        let mut out = Vec::with_capacity(words);
        for _ in 0..words {
            out.push(next(seed));
        }
        if len % 32 != 0
            && let Some(last) = out.last_mut()
        {
            *last &= (1u32 << (len % 32)) - 1;
        }
        BitSet::from_words(out)
    }

    let mut seed = 425_189_123u32;
    let (mut passed, mut rejected) = (0usize, 0usize);
    for trial in 0..2_000 {
        // Cover both <= 32-part legacy topologies and > 32-part / > 96-bond topologies!
        let (n, b) = if trial % 5 == 0 {
            (
                (next(&mut seed) % 40 + 33) as usize,
                (next(&mut seed) % 48 + 97) as usize,
            )
        } else {
            (
                (next(&mut seed) % 31 + 2) as usize,
                (next(&mut seed) % 96 + 1) as usize,
            )
        };
        let bits = BitSet::low(n);
        let mut edge = Vec::with_capacity(b);
        for _ in 0..b {
            let i = next(&mut seed) as usize % n;
            let j = (i + 1 + next(&mut seed) as usize % (n - 1)) % n;
            edge.push(BitSet::from_pair(i, j));
        }
        let mut g = Graph {
            revision: 1,
            n,
            b,
            bits,
            part_ids: (1..=n as u32).collect(),
            bonds: (1..=b as u32).collect(),
            edge,
            thresholds: vec![1.0; b],
            hold: (0..n).map(|i| Some(format!("h{i}"))).collect(),
            free: false,
            rate: next(&mut seed) % 8 + 1,
            limit: n as u32,
            masks: Vec::new(),
            pool: Vec::new(),
            len: 0,
        };
        let mut pins = random_bitset(&mut seed, n);
        if trial % 4 == 0 {
            pins.clear();
            g.free = true;
        }
        if trial % 5 == 0 {
            g.limit = next(&mut seed) % n as u32 + 1;
        }
        if trial % 6 == 0 {
            g.hold[(next(&mut seed) as usize) % n] = None;
        }
        let mut a = Flags(random_bitset(&mut seed, b));
        let mut z = Flags(random_bitset(&mut seed, b));
        match trial % 4 {
            0 => z = Flags(BitSet::low(b)),
            1 => a = Flags(BitSet::low(b)),
            _ => {}
        }
        if (0..b).all(|k| a.has(k) == z.has(k)) {
            a.mark(0, !a.has(0));
        }
        let needs = oracle(&g, &a, &z, &pins);
        let mut granted = needs.clone().unwrap_or_default();
        if trial % 3 == 0 && !granted.is_empty() {
            granted.swap_remove(next(&mut seed) as usize % granted.len());
        }
        g.len = granted.len();
        g.masks = granted.clone();
        g.pool = (0..g.len).map(|i| Some(format!("p{i}"))).collect();
        let expected = needs
            .as_ref()
            .is_some_and(|list| list.iter().all(|m| !m.is_empty() && granted.contains(m)));
        let got = partition::preflight(&g, &a, &z, &pins).is_ok();
        assert_eq!(got, expected, "topology {trial}, n={n}, b={b}, seed {seed}");
        if got {
            passed += 1;
        } else {
            rejected += 1;
        }
    }
    assert!(passed > 400 && rejected > 400);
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

    // Verify all 9 components and 25 methods in script_schema & generated .d.ts!
    let schema = DestructionPlugin.script_schema();
    assert_eq!(schema.components.len(), 9);
    assert_eq!(schema.methods.len(), 25);
    let dts = typescript_declarations(&reg);
    for method in [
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
    assert_eq!(
        st.collections["panel"].dispatch.supported,
        BitSet::from_u32(0b01)
    );
    assert!(
        st.collections["panel"].dispatch.landed.has(1),
        "expected piece2 landing"
    );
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
    assert_eq!(
        st.collections["panel"].dispatch.supported,
        BitSet::from_u32(0b11)
    );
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

    // Ensure default soft sizing constants match expectations
    assert_eq!(DEFAULT_PARTS, 32);
    assert_eq!(DEFAULT_HISTORY_CAPACITY, 336);
}

#[test]
fn large_64_part_124_bond_assembly_fractures_steps_snapshots_and_emits_over_64_debris_packets() {
    let mut proj = world::fixtures::example();
    proj.game.terrain = Some(flat_terrain());
    proj.scene.entities.clear();
    proj.game.plugin_configs.insert(
        "destruction".into(),
        json!({
            "maxDebrisPackets": 128,
            "maxDebrisFragments": 4096,
        }),
    );

    let rev = 9001u32;
    let part_count = 64usize; // 8x8 grid (> legacy 32)
    let idx = |x: usize, y: usize| y * 8 + x;

    // 24 distinct debris palette materials (> legacy 16)
    let palette_mats: Vec<u32> = (0..24).map(|i| 200_001 + i as u32).collect();

    let mut part_ids = Vec::with_capacity(part_count);
    let mut local = Vec::with_capacity(part_count);
    let mut radius = Vec::with_capacity(part_count);
    let mut material = Vec::with_capacity(part_count);
    let mut hold = Vec::with_capacity(part_count);
    for y in 0..8 {
        for x in 0..8 {
            let i = idx(x, y);
            part_ids.push(1001 + i as u32);
            local.push([x as f32 - 3.5, y as f32 + 0.5, 0.0]);
            radius.push([0.45, 0.45, 0.25]);
            material.push(palette_mats[i % palette_mats.len()]);
            hold.push(Some(format!("wall.pin{i}")));
        }
    }

    // Build 124 bonds (> legacy 96): 56 horizontal + 56 vertical + 12 lower diagonal braces.
    let mut bond_ids = Vec::new();
    let mut edges = Vec::new();
    let mut centres = Vec::new();
    let mut bond_mats = Vec::new();
    let mut next_bond_id = 5001u32;
    let mut push_bond = |a: usize, b: usize| {
        bond_ids.push(next_bond_id);
        next_bond_id += 1;
        edges.push(BitSet::from_pair(a, b));
        centres.push([
            0.5 * (local[a][0] + local[b][0]),
            0.5 * (local[a][1] + local[b][1]),
            0.0,
        ]);
        bond_mats.push(palette_mats[(a + b) % palette_mats.len()]);
    };
    for y in 0..8 {
        for x in 0..7 {
            push_bond(idx(x, y), idx(x + 1, y));
        }
    }
    for y in 0..7 {
        for x in 0..8 {
            push_bond(idx(x, y), idx(x, y + 1));
        }
    }
    for y in 0..2 {
        for x in 0..6 {
            push_bond(idx(x, y), idx(x + 1, y + 1));
        }
    }
    let bond_count = bond_ids.len();
    assert_eq!(bond_count, 124);

    let mut col = CollectionComponent {
        revision: rev,
        count: part_count as u32,
        bonds: bond_count as u32,
        free: false,
        part: part_ids,
        local: local.clone(),
        material,
        hold: hold.clone(),
        radius: radius.clone(),
        rest: [0.0, 1.0, 0.0],
        rotation: [0.0, 0.0, 0.0, 1.0],
        original: BitSet::low(8),
        active: 64,
        rate: 32,
        impulse_scale: 0.5,
        impact_radius: 1.5,
        impact_floor: 0.1,
        layer: 16,
        mask: u32::MAX,
        ..Default::default()
    };
    col.normalize();

    let mut links = LinksComponent {
        id: bond_ids,
        edge: edges,
        centre: centres,
        material: bond_mats,
        threshold: vec![1.0; bond_count],
        original: vec![1.0; bond_count],
        retention: vec![0.9; bond_count],
        brittle: vec![0.6; bond_count],
        ..Default::default()
    };
    links.normalize_len(bond_count);

    // 66 dynamic pool slots (> legacy 64): 64 singletons + row7 island (parts 56..64) + row6_left (parts 48..52)
    let mut row7_mask = BitSet::new();
    for i in 56..64 {
        row7_mask.insert(i);
    }
    let mut row6_left_mask = BitSet::new();
    for i in 48..52 {
        row6_left_mask.insert(i);
    }
    let mut pool_members: Vec<BitSet> = (0..part_count).map(BitSet::from_bit).collect();
    let mut pool_bodies: Vec<Option<String>> = (0..part_count)
        .map(|i| Some(format!("wall.piece_s{i}")))
        .collect();
    let mut pool_centres = local.clone();
    pool_members.push(row7_mask.clone());
    pool_bodies.push(Some("wall.piece_row7".into()));
    pool_centres.push([0.0, 7.5, 0.0]);
    pool_members.push(row6_left_mask.clone());
    pool_bodies.push(Some("wall.piece_row6l".into()));
    pool_centres.push([-2.0, 6.5, 0.0]);
    let pool_size = pool_members.len();
    assert_eq!(pool_size, 66);

    let mut disp = DispatchComponent {
        members: pool_members.clone(),
        bodies: pool_bodies.clone(),
        centre: pool_centres.clone(),
        orientation: vec![[0.0, 0.0, 0.0, 1.0]; pool_size],
        pool_size: pool_size as u32,
        now: hold.clone(),
        supported: BitSet::low(part_count),
        pins: BitSet::low(8),
        goal_pins: BitSet::low(8),
        load: 0,
        ..Default::default()
    };
    disp.normalize_len(part_count);

    let mut deb = DebrisComponent {
        revision: rev,
        materials: palette_mats.clone(),
        styles: vec![[0.68, 0.54, 0.39, 0.0]; palette_mats.len()],
        finish: vec![[0.81, 0.01, 0.0, 0.26]; palette_mats.len()],
        counts: vec![8; palette_mats.len()],
        capacity: 4096,
        floor: 0.0,
        splash: false,
        ..Default::default()
    };
    deb.normalize();

    let mut wall_ent = make_entity("wall");
    wall_ent
        .components
        .plugin_data
        .insert("destruction.Collection".into(), serde_json::to_value(&col).unwrap());
    wall_ent
        .components
        .plugin_data
        .insert("destruction.Links".into(), serde_json::to_value(&links).unwrap());
    wall_ent
        .components
        .plugin_data
        .insert("destruction.Dispatch".into(), serde_json::to_value(&disp).unwrap());
    wall_ent
        .components
        .plugin_data
        .insert("destruction.Debris".into(), serde_json::to_value(&deb).unwrap());
    proj.scene.entities.push(wall_ent);

    let mut physics = Physics::new(Default::default()).unwrap();
    let mut add_body = |id: &str,
                        members: BitSet,
                        kind: BodyKind,
                        pos: [f32; 3],
                        half: [f32; 3],
                        enabled: bool| {
        let mut ent = make_entity(id);
        let node = NodeComponent {
            owner: Some("wall".into()),
            members,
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
            mass: 20.0,
            friction: 0.7,
            restitution: 0.15,
            ..Body::default()
        };
        physics.insert(id, &body, pos, [0.0, 0.0, 0.0, 1.0]).unwrap();
        ent.components.body = Some(body);
        proj.scene.entities.push(ent);
    };

    for i in 0..part_count {
        let world_pos = [local[i][0], local[i][1] + 1.0, local[i][2]];
        add_body(
            &format!("wall.pin{i}"),
            BitSet::from_bit(i),
            BodyKind::Kinematic,
            world_pos,
            [0.45, 0.45, 0.25],
            true,
        );
        add_body(
            &format!("wall.piece_s{i}"),
            BitSet::from_bit(i),
            BodyKind::Dynamic,
            world_pos,
            [0.45, 0.45, 0.25],
            false,
        );
    }
    add_body(
        "wall.piece_row7",
        row7_mask.clone(),
        BodyKind::Dynamic,
        [0.0, 8.5, 0.0],
        [4.0, 0.45, 0.25],
        false,
    );
    add_body(
        "wall.piece_row6l",
        row6_left_mask.clone(),
        BodyKind::Dynamic,
        [-2.0, 7.5, 0.0],
        [2.0, 0.45, 0.25],
        false,
    );

    // 1) Project validation passes with 64 parts, 124 bonds, 66 pool slots, 24 palette materials!
    let issues = DestructionPlugin.validate_project(&proj);
    assert!(issues.is_empty(), "unexpected validation issues: {issues:?}");

    let stage = Stage::from_project(&proj);
    let mut poses = BTreeMap::new();
    let other_states = BTreeMap::new();
    let mut reg = PluginRegistry::new();
    reg.register(DestructionPlugin).unwrap();

    let mut state = DestructionPlugin
        .init(&InitCtx {
            project: &proj,
            config: &Value::Null,
            seed: 99,
        })
        .unwrap();

    // Dynamic history capacity automatically scales beyond legacy 336!
    {
        let st = state.as_any().downcast_ref::<DestructionState>().unwrap();
        assert!(st.collections["wall"].history.ring_cap() >= 124 + 64 * 4 + 64);
    }

    // 2) Schedule 8 concurrent damage fields (> legacy 4-slot cap) on tick 1!
    {
        let mut ctx = make_tick_ctx(1, &stage, &mut physics, &mut poses, &other_states, &reg);
        DestructionPlugin.pre_physics(state.as_mut(), &mut ctx).unwrap();
        for req in 1..=8u32 {
            let ack = DestructionPlugin
                .script_command(
                    state.as_mut(),
                    "apply",
                    &json!({
                        "target": "wall",
                        "revision": rev,
                        "request": req,
                        "amount": 0.05,
                        "delay": 1,
                        "duration": 5,
                        "shape": 1,
                        "point": [req as f32 - 4.5, 2.0, 0.0],
                        "extent": [0.3, 0.3, 0.3],
                    }),
                    &mut ctx,
                )
                .unwrap();
            assert_eq!(ack["accepted"], true, "scheduled field {req} rejected: {ack}");
        }
        // Detach row 7 (parts 56..64, bits >= 32, maps to pool slot 64 > 64!)
        let det = DestructionPlugin
            .script_command(
                state.as_mut(),
                "detach",
                &json!({
                    "target": "wall",
                    "revision": rev,
                    "request": 100,
                    "group": row7_mask,
                    "cause": 17,
                }),
                &mut ctx,
            )
            .unwrap();
        assert_eq!(det["accepted"], true, "detach row7 failed: {det}");
        assert_eq!(det["affected"], 8);
    }
    physics.step_at(&stage.terrain, stage.water_y, 1).unwrap();
    {
        let mut ctx = make_tick_ctx(1, &stage, &mut physics, &mut poses, &other_states, &reg);
        DestructionPlugin.post_physics(state.as_mut(), &mut ctx).unwrap();
    }

    // Confirm all 8 scheduled fields are active simultaneously!
    {
        let st = state.as_any().downcast_ref::<DestructionState>().unwrap();
        let active_slots = st.collections["wall"].scheduled.active.iter().count();
        assert_eq!(active_slots, 8);
    }

    // Tick 2 proposes handoff for tick 3; snapshot before handoff and verify bit-exact restore + replay!
    {
        let mut ctx = make_tick_ctx(2, &stage, &mut physics, &mut poses, &other_states, &reg);
        DestructionPlugin.pre_physics(state.as_mut(), &mut ctx).unwrap();
    }
    physics.step_at(&stage.terrain, stage.water_y, 2).unwrap();
    {
        let mut ctx = make_tick_ctx(2, &stage, &mut physics, &mut poses, &other_states, &reg);
        DestructionPlugin.post_physics(state.as_mut(), &mut ctx).unwrap();
    }

    let snap = state.snapshot();
    let mut restored: Box<dyn PluginState> = Box::new(DestructionState::default());
    restored.restore(&snap).unwrap();
    assert_eq!(restored.snapshot(), snap);
    assert_eq!(restored.digest(), state.digest());

    let mut physics_b = physics.clone();
    let mut poses_b = poses.clone();
    assert!(perform_handoff(
        &mut state, "wall", rev, 3, &stage, &mut physics, &mut poses, &reg
    ));
    assert!(perform_handoff(
        &mut restored, "wall", rev, 3, &stage, &mut physics_b, &mut poses_b, &reg
    ));

    // Also detach row6_left (parts 48..52, pool slot 65) on tick 4 and step both timelines!
    for tick in 3..=10 {
        if tick == 6 {
            assert!(perform_handoff(
                &mut state, "wall", rev, 6, &stage, &mut physics, &mut poses, &reg
            ));
            assert!(perform_handoff(
                &mut restored, "wall", rev, 6, &stage, &mut physics_b, &mut poses_b, &reg
            ));
        }
        {
            let mut ctx = make_tick_ctx(tick, &stage, &mut physics, &mut poses, &other_states, &reg);
            DestructionPlugin.pre_physics(state.as_mut(), &mut ctx).unwrap();
            if tick == 4 {
                let ack = DestructionPlugin
                    .script_command(
                        state.as_mut(),
                        "detach",
                        &json!({"target": "wall", "revision": rev, "request": 101, "group": row6_left_mask}),
                        &mut ctx,
                    )
                    .unwrap();
                assert_eq!(ack["accepted"], true);
            }
        }
        {
            let mut ctx = make_tick_ctx(tick, &stage, &mut physics_b, &mut poses_b, &other_states, &reg);
            DestructionPlugin.pre_physics(restored.as_mut(), &mut ctx).unwrap();
            if tick == 4 {
                let ack = DestructionPlugin
                    .script_command(
                        restored.as_mut(),
                        "detach",
                        &json!({"target": "wall", "revision": rev, "request": 101, "group": row6_left_mask}),
                        &mut ctx,
                    )
                    .unwrap();
                assert_eq!(ack["accepted"], true);
            }
        }
        physics.step_at(&stage.terrain, stage.water_y, tick).unwrap();
        physics_b.step_at(&stage.terrain, stage.water_y, tick).unwrap();
        {
            let mut ctx = make_tick_ctx(tick, &stage, &mut physics, &mut poses, &other_states, &reg);
            DestructionPlugin.post_physics(state.as_mut(), &mut ctx).unwrap();
        }
        {
            let mut ctx = make_tick_ctx(tick, &stage, &mut physics_b, &mut poses_b, &other_states, &reg);
            DestructionPlugin.post_physics(restored.as_mut(), &mut ctx).unwrap();
        }
        assert_eq!(state.digest(), restored.digest(), "64-part replay diverged at tick {tick}");
    }

    // Verify both upper islands detached properly (52 supported parts remain across 2 bitset words)
    {
        let st = state.as_any().downcast_ref::<DestructionState>().unwrap();
        let sup = &st.collections["wall"].dispatch.supported;
        assert_eq!(sup.count(), 52);
        assert!(!sup.intersects(&row7_mask));
        assert!(!sup.intersects(&row6_left_mask));
        assert!(sup.has(55)); // part 55 (row 6 right) still supported!
    }

    // 3) Emit 80 cosmetic debris cues (> legacy 64 packet cap) across all 24 materials (> legacy 16)!
    {
        let mut ctx = make_tick_ctx(11, &stage, &mut physics, &mut poses, &other_states, &reg);
        DestructionPlugin.pre_physics(state.as_mut(), &mut ctx).unwrap();
        for i in 0..80u32 {
            let mat = palette_mats[(i as usize) % palette_mats.len()];
            let ack = DestructionPlugin
                .script_command(
                    state.as_mut(),
                    "cue",
                    &json!({
                        "target": "wall",
                        "revision": rev,
                        "request": 1 + i,
                        "material": mat,
                        "point": [(i % 8) as f32 - 3.5, 4.0, (i / 8) as f32 * 0.2],
                    }),
                    &mut ctx,
                )
                .unwrap();
            assert_eq!(ack["accepted"], true, "cue {i} rejected: {ack}");
        }
    }
    physics.step_at(&stage.terrain, stage.water_y, 11).unwrap();
    {
        let mut ctx = make_tick_ctx(11, &stage, &mut physics, &mut poses, &other_states, &reg);
        DestructionPlugin.post_physics(state.as_mut(), &mut ctx).unwrap();
    }
    let st = state.as_any().downcast_ref::<DestructionState>().unwrap();
    assert!(
        st.debris_packets.len() >= 80,
        "expected >= 80 debris packets (> 64), got {}",
        st.debris_packets.len()
    );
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

    let instance = wgpu::Instance::default();
    let adapter = match wait(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) {
        Ok(adapter) => adapter,
        Err(e) => {
            without_gpu(e);
            return;
        }
    };
    let opened = wait(adapter.request_device(&wgpu::DeviceDescriptor::default()));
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

    // Dynamically grow GPU storage buffers beyond legacy 64 packets (e.g. 96 packets = 3072 chips)!
    let base_pkt = sim_state.debris_packets[0];
    while sim_state.debris_packets.len() < 96 {
        sim_state.debris_packets.push(base_pkt);
    }
    inst.prepare(&gpu, Some(&sim_state), &FrameView::default());
    assert_eq!(inst.report()["activePackets"], 96);
    assert!(inst.report()["packetCapacity"].as_u64().unwrap() >= 96);
    let mut encoder2 = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("test-pe-destruction-encode-grown"),
    });
    inst.encode(RenderStage::PreCompute, &mut encoder2, &pass_ctx);
    inst.encode(RenderStage::Opaque, &mut encoder2, &pass_ctx);
    queue.submit(Some(encoder2.finish()));
    assert_eq!(inst.report()["passesEncoded"], 6);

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
fn author_plugin_registers_16_commands_9_schemas_and_executes_cooker_and_patch_ops() {
    use engine::plugin::AuthorPluginRegistry;

    let mut reg = AuthorPluginRegistry::new();
    reg.register(DestructionPlugin).unwrap();
    assert_eq!(reg.commands().len(), 16);
    assert_eq!(reg.schemas().len(), 9);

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
