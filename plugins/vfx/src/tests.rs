use crate::cook::{self, Files};
use crate::engine;
use crate::modules::{compiler, runtime as ir};
use crate::plan::SLOTS;
use crate::schema::{
    self, VfxBudgets, VfxConfig, VfxDecalComponent, VfxInstanceSpec, VfxSourceComponent,
};
use crate::sim::VfxState;
use crate::VfxPlugin;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use world::levels::Carry;
use world::plugin::services::PluginLight;
use world::plugin::{InitCtx, PluginRegistry, QueryCtx, SimPlugin, TickCtx};
use world::{Landform, Physics, PhysicsConfig, Project, Stage, Terrain, Water};

fn empty_project() -> Project {
    let mut proj = world::fixtures::example();
    proj.game.terrain = Some(Terrain {
        form: Landform::Void,
        water: Water::Dry,
        ..Default::default()
    });
    proj.scene.entities.clear();
    proj
}

fn blank_entity(id: &str) -> world::Entity {
    let mut e = world::fixtures::example().scene.entities.into_iter().next().unwrap();
    e.id = id.into();
    e.components.plugin_data.clear();
    e
}

fn project_with_vfx(cfg: VfxConfig) -> Project {
    let mut proj = empty_project();
    proj.game
        .plugin_configs
        .insert("vfx".into(), serde_json::to_value(cfg).unwrap());
    proj
}

fn native_light_effect_doc() -> Value {
    json!({
        "schema": 1,
        "id": "torch_lights",
        "seed": 42,
        "emitters": [{
            "id": "lanterns",
            "capacity": 32,
            "spawn": {
                "rate": 0,
                "bursts": [{"time": 0.0, "count": 4}]
            },
            "shape": {"type": "point", "at": [0.0, 1.5, 0.0]},
            "init": {
                "life": 2.0,
                "width": 0.3,
                "velocity": [0.5, 0.2, 0.0],
                "tint": [1.0, 0.65, 0.25, 0.8]
            },
            "render": [{
                "type": "light",
                "transport": "native",
                "lumens": 1500.0,
                "radius": 6.0,
                "priority": 25,
                "scattering": 0.3
            }]
        }]
    })
}

#[test]
fn particles_fall_through_a_3d_opening_and_collide_with_slab_below() {
    // Place, start and gravity of a drop, and the height where it ends against a
    // 3D floor/ceiling slab (y in [2.9, 3.0], x in [4, 14]) leaving an open shaft at x = 0.
    // Slow smoke slides along the underside of the slab.
    let cases = [
        (0.0, 5.0, -9.8, None),
        (0.0, 1.0, -9.8, None),
        (9.0, 5.0, -9.8, Some(3.0)),
        (9.0, 1.0, -9.8, None),
        (9.0, 2.5, 1.0, Some(2.9)),
    ];
    let emitters: Vec<Value> = cases
        .iter()
        .enumerate()
        .map(|(i, (x, y, g, _))| {
            let response = if *g < 0.0 { "stick" } else { "slide" };
            json!({"id": format!("e{i}"), "capacity": 4, "spawn": {"rate": 0, "bursts": [{"time": 0.0, "count": 1}]},
                "shape": {"type": "point", "at": [x, y, 0.0]}, "init": {"life": 9.0, "width": 0.1},
                "update": [{"id": "fall", "type": "gravity", "value": [0, g, 0]},
                    {"id": "hit", "type": "collide", "surface": "scene", "response": response, "radius": 0.02}],
                "render": [{"type": "sprite"}]})
        })
        .collect();
    let mut proj = project_with_vfx(VfxConfig {
        enabled: true,
        effect: Some(json!({"schema": 1, "id": "drops", "seed": 4, "emitters": emitters})),
        instances: vec![VfxInstanceSpec::default()],
        ..Default::default()
    });
    proj.game.terrain = Some(
        serde_json::from_value(json!({"form": "void", "water": "dry"})).unwrap(),
    );
    let mut state = VfxPlugin
        .init(&InitCtx { project: &proj, config: &proj.game.plugin_configs["vfx"], seed: 1 })
        .unwrap();
    let stage = Stage::from_project(&proj);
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
    let (mut poses, other_states, registry) = (BTreeMap::new(), BTreeMap::new(), PluginRegistry::new());
    for tick in 1..=90 {
        let mut ctx = TickCtx {
            tick,
            dt: 1.0 / 60.0,
            seed: 1,
            stage: &stage,
            physics: &mut physics,
            poses: &mut poses,
            other_states: &other_states,
            registry: &registry,
        };
        VfxPlugin.pre_physics(state.as_mut(), &mut ctx).unwrap();
        VfxPlugin.post_physics(state.as_mut(), &mut ctx).unwrap();
    }
    let ctx = QueryCtx { tick: 90, seed: 1, stage: &stage, physics: &physics, poses: &poses, states: &other_states, registry: &registry };
    for (i, (x, y, _, rest)) in cases.into_iter().enumerate() {
        let key = format!("e{i}").bytes().fold(0x811c_9dc5u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193));
        let p = VfxPlugin.script_query(state.as_ref(), "particle", &json!({"emitter": key, "index": 0}), &ctx).unwrap();
        let end = p["position"][1].as_f64().unwrap_or_else(|| panic!("{p}"));
        match rest {
            Some(h) => assert!((end - h).abs() < 0.05, "{x} {y}: {end}"),
            None => assert!(end < -4.0, "{x} {y}: {end}"),
        }
    }
}

// ============================================================================
// 1. Pure-Rust SHA-256 Determinism & Parity
// ============================================================================

#[test]
fn sha256_matches_fips_180_4_vectors() {
    assert_eq!(
        crate::sha256::hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        crate::sha256::hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        crate::sha256::hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
        "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
    );
}

#[cfg(feature = "author")]
#[test]
fn sha256_matches_sha2_crate_across_lengths() {
    use sha2::{Digest, Sha256};
    for len in [0usize, 1, 55, 56, 63, 64, 65, 119, 120, 128, 513] {
        let data: Vec<u8> = (0..len).map(|i| ((i * 73 + 19) & 0xff) as u8).collect();
        let expected = format!("{:x}", Sha256::digest(&data));
        assert_eq!(crate::sha256::hex(&data), expected, "mismatch at len {len}");
    }
}

// ============================================================================
// 2. Module Compiler, VIR1 Runtime, and Generated WGSL Validation
// ============================================================================

#[test]
fn module_compiler_vir1_runtime_and_wgsl_validation() {
    let def = json!({
        "version": 1,
        "id": "swirl_cool",
        "stage": "particleUpdate",
        "attributes": {
            "heat": {"type": "number", "slot": 0, "initial": 1.0, "min": 0.0, "max": 2.0}
        },
        "inputs": {
            "decay": {"type": "number", "value": 0.5},
            "lift": {"type": "vec3", "value": [0.0, 2.0, 0.0]}
        },
        "writes": ["velocity", "size", "heat"],
        "source": "function swirl_cool(p, inputs, dt) { const nextHeat = clamp(p.heat - inputs.decay * dt, 0, 2); const v = p.velocity + inputs.lift * (dt * nextHeat); return { velocity: v, size: max(0.05, p.size * (0.5 + 0.5 * nextHeat)), heat: nextHeat }; }"
    });
    let (program, report) = compiler::compile(&def).expect("compile custom module");
    assert!(report["instructions"].as_u64().unwrap() > 0);
    let wgsl = report["wgsl"].as_str().expect("generated WGSL");
    assert!(wgsl.contains("fn vfx_mod_swirl_cool("), "unexpected generated WGSL:\n{wgsl}");
    let full_wgsl = format!(
        "struct VfxParticle {{ position:vec3f, previous:vec3f, velocity:vec3f, age:f32, life:f32, size:f32, rotation:f32, tint:vec4f, attrs:vec4f, }}\n{wgsl}"
    );
    validate_wgsl("generated_custom_module.wgsl", &full_wgsl);

    let mut p = ir::Particle {
        position: [0.0, 1.0, 0.0],
        previous: [0.0, 1.0, 0.0],
        velocity: [1.0, 0.0, 0.0],
        age: 0.1,
        life: 2.0,
        size: 0.4,
        rotation: 0.0,
        tint: [1.0, 0.5, 0.2, 1.0],
        attrs: [1.0, 0.0, 0.0, 0.0],
    };
    let ok = ir::evaluate_bound(&program, &mut p, 1.0 / 60.0, 0, &[]);
    assert!(ok, "VIR1 runtime evaluation failed");
    assert!(p.attrs[0] < 1.0 && p.attrs[0] > 0.98);
    assert!(p.velocity[1] > 0.02);
    assert!(p.size > 0.05 && p.size <= 0.4);
}

#[test]
fn module_compiler_rejects_loops_and_undeclared_writes() {
    let bad_loop = json!({
        "version": 1,
        "id": "bad",
        "stage": "particleUpdate",
        "writes": ["size"],
        "source": "function bad(p, inputs, dt) { for (let i = 0; i < 4; i++) {} return { size: p.size }; }"
    });
    assert!(compiler::compile(&bad_loop).is_err());

    let bad_write = json!({
        "version": 1,
        "id": "bad_w",
        "stage": "particleUpdate",
        "writes": ["size"],
        "source": "function bad_w(p, inputs, dt) { return { velocity: p.velocity }; }"
    });
    assert!(compiler::compile(&bad_write).is_err());
}

// ============================================================================
// 3. Presets, Schema Validation, Legacy Fallback & Dormancy
// ============================================================================

#[test]
fn all_eight_stock_presets_compile_and_simulate_deterministically() {
    let names = cook::preset_names();
    assert_eq!(names.len(), 8);
    for name in names {
        let doc = cook::preset_doc(name).unwrap_or_else(|e| panic!("preset {name}: {e}"));
        let compiled = cook::compile_doc(&doc, &Files::new())
            .unwrap_or_else(|e| panic!("compile preset {name}: {e}"));
        assert!(compiled.plan.emitter_count >= 1);
        assert!(compiled.plan.encoded_len() <= std::mem::size_of::<crate::plan::Plan>());

        // Deterministic fixed-tick step check across two independent states
        let mut s1 = engine::State::boxed_empty();
        let mut s2 = engine::State::boxed_empty();
        let r1 = s1.start(&compiled.plan, 0, 1, 7, [0.0, 1.0, 0.0], 0);
        let r2 = s2.start(&compiled.plan, 0, 1, 7, [0.0, 1.0, 0.0], 0);
        assert_eq!(r1, r2);
        assert_eq!(r1.status, engine::ACCEPTED);
        for tick in 1..=20 {
            s1.step(&compiled.plan, tick, &mut engine::Empty);
            s2.step(&compiled.plan, tick, &mut engine::Empty);
        }
        let mut b1 = Vec::new();
        let mut b2 = Vec::new();
        s1.encode_canonical(&compiled.plan, &mut b1);
        s2.encode_canonical(&compiled.plan, &mut b2);
        assert_eq!(b1, b2, "nondeterministic step on preset {name}");
    }
}

#[test]
fn dormancy_component_lookup_and_legacy_extensions_fallback() {
    let dry = empty_project();
    assert!(!VfxPlugin.is_active(&dry));
    assert!(VfxPlugin.validate_project(&dry).is_empty());

    // Disabled config keeps plugin dormant
    let disabled = project_with_vfx(VfxConfig {
        enabled: false,
        preset: Some("campfire".into()),
        ..Default::default()
    });
    assert!(!VfxPlugin.is_active(&disabled));

    // Entity with native PluginData["vfx.Source"] activates VFX cleanly
    let mut ent_proj = empty_project();
    let mut e = blank_entity("torch_1");
    e.components.plugin_data.insert(
        VfxSourceComponent::COMPONENT_NAME.into(),
        serde_json::to_value(VfxSourceComponent {
            rate: 12.0,
            capacity: 64,
            light_lumens: 800.0,
            light_radius: 5.0,
            ..Default::default()
        })
        .unwrap(),
    );
    ent_proj.scene.entities.push(e);
    assert!(VfxPlugin.is_active(&ent_proj));
    assert!(VfxPlugin.validate_project(&ent_proj).is_empty());

    // Entity with native PluginData["vfx.Decal"] also activates and validates
    let mut decal_proj = empty_project();
    let mut de = blank_entity("scorch_mark");
    de.components.plugin_data.insert(
        VfxDecalComponent::COMPONENT_NAME.into(),
        json!({
            "size": [2.0, 0.4, 2.0],
            "opacity": 0.9,
            "filterMode": "allow",
            "materialIds": [2, 5]
        }),
    );
    decal_proj.scene.entities.push(de);
    assert!(VfxPlugin.is_active(&decal_proj));
    assert!(VfxPlugin.validate_project(&decal_proj).is_empty());
    let bundle = schema::compile_project_vfx(&decal_proj).unwrap();
    assert!(!bundle.compiled.surfaces.is_empty(), "filtered decal must emit surfaces table");
}

// ============================================================================
// 4. SimPlugin Lifecycle, Snapshot/Restore, LightFeed, & Psychoscript API
// ============================================================================

/// Particles, forces, contacts, programs and lights stay where they are when the origin of a
/// streamed world moves, also those of an effect that starts in that tick.
#[test]
fn particles_keep_their_place_when_the_frame_origin_moves() {
    let source = r#"function step(f) {
        const v = f.plugin("vfx"), o = f.level.stream.origin, position = [5 - o[0] * 64, 1, 4 - o[2] * 64]
        if (f.tick === 3) v.play("cart", { request: 7, seed: 5, owner: CART })
        for (const tick of [2, 48, 90]) if (f.tick === tick) v.play("p" + tick, { request: tick, seed: tick, position })
        return {}
    }
    return { step }"#;
    let key = b"cart".iter().fold(0x811c_9dc5u32, |h, b| (h ^ u32::from(*b)).wrapping_mul(0x0100_0193));
    let source = &source.replace("CART", &key.to_string());
    let emitter = |(i, update): (usize, Value)| {
        json!({"id": format!("e{i}"), "capacity": 48, "spawn": {"rate": 12}, "shape": {"type": "sphere", "radius": 0.6},
            "init": {"life": 1.6, "width": 0.1, "velocity": [0.4, 1.0, 0.2]}, "update": update,
            "render": [{"type": "light", "transport": "native", "lumens": 900.0, "radius": 4.0}]})
    };
    let values: Vec<_> = (0..8).map(|i| [i % 2 * 2 - 1, 1, i / 4 * 2 - 1]).collect();
    let gravity = json!({"id": "fall", "type": "gravity", "value": [0, -9, 0]});
    let updates = [
        json!([{"id": "pull", "type": "attract", "origin": [2, 2, -3], "strength": 6}, {"id": "slow", "type": "drag", "value": 1}]),
        json!([{"id": "turn", "type": "vortex", "origin": [2, 0, -3], "strength": 5}, {"id": "ring", "type": "orbit", "origin": [5, 0, 4], "strength": 1}]),
        json!([{"id": "curl", "type": "curlNoise", "strength": 3, "frequency": 0.7, "speed": 0.5}]),
        json!([{"id": "grid", "type": "vectorField", "origin": [1, 0, -4], "spacing": 2, "dimensions": [2, 2, 2], "values": values}]),
        json!([gravity, {"id": "hit", "type": "collide", "surface": "terrain", "response": "bounce", "radius": 0.05}]),
        json!([{"id": "own", "type": "custom", "module": "home"}]),
        json!([gravity, {"id": "slab", "type": "collide", "surface": "sdf", "asset": "slab", "response": "bounce", "radius": 0.05}]),
        json!([gravity, {"id": "floor", "type": "collide", "surface": "plane", "planeY": 0.4, "response": "bounce", "radius": 0.05}]),
    ];
    let mut emitters: Vec<_> = updates.into_iter().enumerate().map(emitter).collect();
    emitters[4]["events"] = json!([{"on": "firstContact", "emit": "e5", "count": 2}]);
    emitters[5]["spawn"] = json!({"eventOnly": true, "modules": [{"id": "lift", "module": "lift"}, {"id": "splash", "module": "splash"}]});
    let mut proj = project_with_vfx(VfxConfig {
        enabled: true,
        effect: Some(json!({
            "schema": 1, "id": "many", "seed": 4, "emitters": emitters,
            "resources": {"slab": {"type": "distanceField", "data": {"origin": [-2, 0, -6], "spacing": 12, "dimensions": [2, 2, 2], "values": [-1.3, 1.6, 10.3, 13.2, -1.3, 1.6, 10.3, 13.2]}}},
            "modules": [{"version": 1, "id": "home", "stage": "particleUpdate", "writes": ["position", "velocity"],
                "source": "function home(p, inputs, dt) { return { velocity: p.velocity + (vec3(2, 1, -3) - p.position) * dt, position: p.position + vec3(0, dt * 0.1, 0) } }"},
            {"version": 1, "id": "lift", "stage": "particleSpawn", "writes": ["position", "velocity"],
                "source": "function lift(p, inputs, dt) { return { position: p.position + vec3(0, 0.5, 0), velocity: p.position * 0.1 } }"},
            {"version": 1, "id": "splash", "stage": "particleEvent", "writes": ["position"],
                "source": "function splash(p, inputs, dt) { return { position: p.eventPosition + vec3(0, 0.2, 0) } }"}]
        })),
        instances: vec![VfxInstanceSpec { position: [2.0, 1.0, -3.0], seed: 99, ..Default::default() }],
        ..Default::default()
    });
    proj.game.terrain.as_mut().unwrap().form = Landform::Flat;
    let cart = json!({"id": "cart", "name": "Cart", "components": {"Transform": {"translation": [-6, 2, 0]},
        "Body": {"kind": "dynamic", "gravityScale": 0, "terrain": false, "linearDamping": 0, "velocity": [1, 0, 0], "shape": {"type": "sphere", "radius": 0.3}}}});
    proj.scene.entities.push(serde_json::from_value(cart).unwrap());
    let mut registry = PluginRegistry::new();
    registry.register(VfxPlugin).unwrap();
    world::fixtures::streamed(proj, source, registry, 180, |run| {
        let state = run.plugin_state("vfx").unwrap().as_any().downcast_ref::<VfxState>().unwrap();
        let mut places: Vec<_> = state.active_lights.iter().flat_map(|l| [l.position.to_array(), l.previous_position.to_array()]).collect();
        for emitter in 0..state.plan.emitter_count as usize {
            let live = (0..).map_while(|i| state.runtime.particle(&state.plan, emitter, i));
            places.extend(live.flat_map(|p| [p.body.position, p.body.previous, p.origin]));
        }
        places.extend(state.packed_rows.iter().map(|row| [row[0], row[1], row[2]].map(f32::from_bits)));
        places
    });
}

#[test]
fn sim_plugin_snapshot_restore_light_feed_and_psychoscript_parity() {
    let cfg = VfxConfig {
        enabled: true,
        effect: Some(native_light_effect_doc()),
        instances: vec![VfxInstanceSpec {
            position: [2.0, 1.0, -3.0],
            seed: 99,
            priority: 10,
            ..Default::default()
        }],
        budgets: VfxBudgets {
            max_slots: SLOTS as u32,
            max_lights: 8,
            ..Default::default()
        },
        ..Default::default()
    };
    let proj = project_with_vfx(cfg);
    assert!(VfxPlugin.is_active(&proj));
    assert!(VfxPlugin.validate_project(&proj).is_empty());

    // Schema exposes 21 commands + 8 queries = 29 methods and 3 PluginComponents
    let schema = VfxPlugin.script_schema();
    assert_eq!(schema.methods.len(), 29);
    assert_eq!(schema.components.len(), 3);

    let init_ctx = InitCtx {
        project: &proj,
        config: &proj.game.plugin_configs["vfx"],
        seed: 123,
    };
    let mut boxed = VfxPlugin.init(&init_ctx).unwrap();

    let stage = Stage::from_project(&proj);
    let mut physics = Physics::new(PhysicsConfig::default()).unwrap();
    let mut poses = BTreeMap::new();
    let other_states = BTreeMap::new();
    let reg = PluginRegistry::new();

    for tick in 1..=5u32 {
        let mut tctx = TickCtx {
            tick,
            dt: 1.0 / 60.0,
            seed: 123,
            stage: &stage,
            physics: &mut physics,
            poses: &mut poses,
            other_states: &other_states,
            registry: &reg,
        };
        VfxPlugin.pre_physics(boxed.as_mut(), &mut tctx).unwrap();
        VfxPlugin.post_physics(boxed.as_mut(), &mut tctx).unwrap();
    }

    // LightFeed exposes dynamic native point lights with previous_position & previous_lumens continuity
    let feed = VfxPlugin.light_feed(boxed.as_ref()).expect("VfxPlugin must expose LightFeed");
    let mut lights: Vec<PluginLight> = Vec::new();
    feed.collect_lights(&mut lights);
    assert_eq!(lights.len(), 4, "4 native torch burst particles should emit 4 dynamic lights");
    for l in &lights {
        assert_eq!(l.priority, 25);
        assert!((l.radius - 6.0).abs() < 1e-4);
        assert!(l.lumens > 1000.0);
        assert!(l.previous_lumens > 1000.0, "previous_lumens continuity across ticks");
        assert!((l.position.x - l.previous_position.x).abs() > 1e-4, "motion continuity");
    }

    // Canonical binary snapshot/restore with magic b"PEVX" and -0.0 normalization
    let snap = boxed.snapshot();
    assert_eq!(&snap[0..4], b"PEVX");
    assert_eq!(u32::from_le_bytes(snap[4..8].try_into().unwrap()), 2);

    let mut fresh = VfxPlugin.init(&init_ctx).unwrap();
    fresh.restore(&snap).unwrap();
    assert_eq!(fresh.snapshot(), snap, "snapshot -> restore -> snapshot must be byte-identical");

    // Verify LightFeed & packed GPU outputs were rebuilt on restore
    let mut restored_lights = Vec::new();
    VfxPlugin
        .light_feed(fresh.as_ref())
        .unwrap()
        .collect_lights(&mut restored_lights);
    assert_eq!(restored_lights.len(), lights.len());
    let s_orig = boxed.as_any().downcast_ref::<VfxState>().unwrap();
    let s_rest = fresh.as_any().downcast_ref::<VfxState>().unwrap();
    assert_eq!(s_orig.packed_rows, s_rest.packed_rows);

    // Reject truncated/corrupted snapshots
    assert!(fresh.restore(&snap[..16]).is_err());
    let mut bad_magic = snap.clone();
    bad_magic[0] = b'X';
    assert!(fresh.restore(&bad_magic).is_err());

    // Verify Carry transfers state only when "vfx" is listed in carry.extensions
    let mut carried_no = VfxPlugin.init(&init_ctx).unwrap();
    VfxPlugin
        .carry(boxed.as_ref(), carried_no.as_mut(), &Carry::default())
        .unwrap();
    assert_eq!(carried_no.as_any().downcast_ref::<VfxState>().unwrap().tick, 0);

    let mut carry_yes = Carry::default();
    carry_yes.extensions.insert("vfx".into());
    let mut carried_ok = VfxPlugin.init(&init_ctx).unwrap();
    VfxPlugin
        .carry(boxed.as_ref(), carried_ok.as_mut(), &carry_yes)
        .unwrap();
    assert_eq!(carried_ok.snapshot(), snap);

    // Exercise Psychoscript runtime commands & queries
    let handle;
    {
        let mut tctx = TickCtx {
            tick: 6,
            dt: 1.0 / 60.0,
            seed: 123,
            stage: &stage,
            physics: &mut physics,
            poses: &mut poses,
            other_states: &other_states,
            registry: &reg,
        };
        let play_r = VfxPlugin
            .script_command(
                boxed.as_mut(),
                "play",
                &json!({"request": 500, "seed": 77, "position": [0.0, 2.0, 0.0]}),
                &mut tctx,
            )
            .unwrap();
        assert_eq!(play_r["status"], engine::ACCEPTED);
        handle = play_r["handle"].as_u64().unwrap() as u32;
        assert!(handle > 0);

        let burst_r = VfxPlugin
            .script_command(
                boxed.as_mut(),
                "burst",
                &json!({"handle": handle, "request": 501, "emitter": "lanterns", "count": 2}),
                &mut tctx,
            )
            .unwrap();
        assert_eq!(burst_r["status"], engine::QUEUED);

        assert_eq!(
            VfxPlugin
                .script_command(boxed.as_mut(), "priority", &json!({"handle": handle, "priority": 90}), &mut tctx)
                .unwrap()["status"],
            engine::ACCEPTED
        );
        assert_eq!(
            VfxPlugin
                .script_command(boxed.as_mut(), "place", &json!({"handle": handle, "position": [1.0, 3.0, 2.0]}), &mut tctx)
                .unwrap()["status"],
            engine::ACCEPTED
        );
        assert_eq!(
            VfxPlugin
                .script_command(boxed.as_mut(), "comfort", &json!({"handle": handle, "reducedFlash": true}), &mut tctx)
                .unwrap()["status"],
            engine::ACCEPTED
        );
        VfxPlugin.post_physics(boxed.as_mut(), &mut tctx).unwrap();
    }

    let qctx = QueryCtx {
        tick: 6,
        seed: 123,
        stage: &stage,
        physics: &physics,
        poses: &poses,
        states: &other_states,
        registry: &reg,
    };
    let insp = VfxPlugin
        .script_query(boxed.as_ref(), "inspect", &json!({"handle": handle}), &qctx)
        .unwrap();
    assert_eq!(insp["status"], engine::ACCEPTED);
    assert_eq!(insp["priority"], 90);
    assert_eq!(insp["reducedFlash"], 1);

    let st = VfxPlugin
        .script_query(boxed.as_ref(), "stats", &json!({"emitter": "lanterns"}), &qctx)
        .unwrap();
    assert_eq!(st["status"], engine::ACCEPTED);
    assert!(st["live"].as_u64().unwrap() >= 6);

    let ls = VfxPlugin
        .script_query(boxed.as_ref(), "lightStats", &json!({}), &qctx)
        .unwrap();
    assert_eq!(ls["status"], engine::ACCEPTED);
    assert_eq!(ls["submitted"], 4, "reducedFlash suppresses lights on handle 2 while handle 1 emits 4");
    assert!(ls["policy"].as_u64().unwrap() >= 2);

    let pt = VfxPlugin
        .script_query(boxed.as_ref(), "particle", &json!({"emitter": "lanterns", "index": 0}), &qctx)
        .unwrap();
    assert_eq!(pt["status"], engine::ACCEPTED);

    let samp = VfxPlugin
        .script_query(
            boxed.as_ref(),
            "sample",
            &json!({"emitter": "lanterns", "seed": 1, "ordinal": 0, "position": [0.0, 1.0, 0.0], "ageTicks": 10}),
            &qctx,
        )
        .unwrap();
    assert_eq!(samp["status"], engine::ACCEPTED);

    // Reconfigure dynamically onto a modified compatible plan
    let mut updated_doc = native_light_effect_doc();
    updated_doc["emitters"][0]["capacity"] = json!(48);
    {
        let mut tctx = TickCtx {
            tick: 7,
            dt: 1.0 / 60.0,
            seed: 123,
            stage: &stage,
            physics: &mut physics,
            poses: &mut poses,
            other_states: &other_states,
            registry: &reg,
        };
        let rec = VfxPlugin
            .script_command(boxed.as_mut(), "reconfigure", &json!({"effect": updated_doc}), &mut tctx)
            .unwrap();
        assert_eq!(rec["status"], engine::ACCEPTED);
        assert_eq!(rec["keptInstances"], 2);
    }
}

#[test]
fn large_slot_pool_4500_compiles_simulates_packs_and_snapshots_deterministically() {
    let doc = json!({
        "schema": 1,
        "id": "mega_burst",
        "seed": 73,
        "emitters": [
            {
                "id": "core",
                "capacity": 3000,
                "spawn": { "rate": 0, "bursts": [{ "time": 0.0, "count": 3000 }] },
                "shape": { "type": "sphere", "radius": 1.5 },
                "init": { "life": 2.0, "width": 0.12, "velocity": [0.0, 2.0, 0.0], "spread": [1.0, 1.0, 1.0] },
                "render": [{ "type": "sprite" }]
            },
            {
                "id": "embers",
                "capacity": 1500,
                "spawn": { "rate": 0, "bursts": [{ "time": 0.0, "count": 1500 }] },
                "shape": { "type": "sphere", "radius": 2.0 },
                "init": { "life": 2.0, "width": 0.08, "velocity": [0.0, 1.0, 0.0], "spread": [2.0, 2.0, 2.0] },
                "render": [{ "type": "sprite", "blend": "add" }]
            }
        ]
    });

    // Leave default VfxBudgets (max_slots = 2048): VfxPlugin must auto-expand to plan.total_slots() = 4500.
    let proj = project_with_vfx(VfxConfig {
        enabled: true,
        effect: Some(doc),
        instances: vec![VfxInstanceSpec {
            position: [0.0, 1.0, 0.0],
            seed: 19,
            ..Default::default()
        }],
        ..Default::default()
    });
    assert!(VfxPlugin.is_active(&proj));
    assert!(VfxPlugin.validate_project(&proj).is_empty());

    let init_ctx = InitCtx {
        project: &proj,
        config: &proj.game.plugin_configs["vfx"],
        seed: 55,
    };
    let mut state_a = VfxPlugin.init(&init_ctx).unwrap();
    let mut state_b = VfxPlugin.init(&init_ctx).unwrap();

    let stage = Stage::from_project(&proj);
    let mut physics = Physics::new(PhysicsConfig::default()).unwrap();
    let mut poses = BTreeMap::new();
    let other_states = BTreeMap::new();
    let reg = PluginRegistry::new();

    for tick in 1..=4u32 {
        for st in [&mut state_a, &mut state_b] {
            let mut tctx = TickCtx {
                tick,
                dt: 1.0 / 60.0,
                seed: 55,
                stage: &stage,
                physics: &mut physics,
                poses: &mut poses,
                other_states: &other_states,
                registry: &reg,
            };
            VfxPlugin.pre_physics(st.as_mut(), &mut tctx).unwrap();
            VfxPlugin.post_physics(st.as_mut(), &mut tctx).unwrap();
        }
    }

    let sa = state_a.as_any().downcast_ref::<VfxState>().unwrap();
    assert_eq!(sa.effective_slots(), 4500);
    assert_eq!(sa.runtime.stats(0).live, 3000);
    assert_eq!(sa.runtime.stats(1).live, 1500);
    assert_eq!(sa.packed_rows.len(), 4500);
    assert_eq!(sa.packed_extras.len(), 4500);

    let mut ids = std::collections::BTreeSet::new();
    for row in &sa.packed_rows {
        assert!(f32::from_bits(row[15]).is_normal(), "particle ID must be a normal f32");
        ids.insert(row[15]);
    }
    assert_eq!(ids.len(), 4500, "all 4500 live particles must have distinct IDs");

    let snap_a = state_a.snapshot();
    let snap_b = state_b.snapshot();
    assert_eq!(snap_a, snap_b, "4500-slot simulation must be deterministic");

    let mut restored = VfxPlugin.init(&init_ctx).unwrap();
    restored.restore(&snap_a).unwrap();
    assert_eq!(restored.snapshot(), snap_a);
    let sr = restored.as_any().downcast_ref::<VfxState>().unwrap();
    assert_eq!(sa.packed_rows, sr.packed_rows);
}

#[test]
fn runtime_emitter_shape_resizing_scales_spawn_volumes_live() {
    let key_of = |s: &str| {
        s.bytes().fold(2166136261u32, |h, b| {
            (h ^ u32::from(b)).wrapping_mul(16777619)
        })
    };

    // 1. Sphere emitter with shape.radius bound to a parameter
    let sphere_doc = json!({
        "schema": 1,
        "id": "expanding_blast",
        "seed": 11,
        "params": {
            "r": { "type": "number", "min": 0.0, "max": 10.0, "default": 0.5 }
        },
        "emitters": [{
            "id": "fireball",
            "capacity": 128,
            "spawn": { "rate": 0 },
            "shape": { "type": "sphere", "at": [0.0, 0.0, 0.0], "radius": { "param": "r", "scale": 2.0 } },
            "init": { "life": 4.0, "width": 0.2 },
            "render": [{ "type": "sprite" }]
        }]
    });
    let compiled = cook::compile_doc(&sphere_doc, &Files::new()).unwrap();
    assert_eq!(compiled.report["parameters"][0]["changes"]["affects"], "new");
    assert_eq!(compiled.plan.emitters[0].shape_scale_param, 1);
    assert_eq!(compiled.plan.emitters[0].radius, 2.0);
    assert_eq!(compiled.plan.emitters[0].shape_scale, 1.0);

    let mut state = engine::State::boxed_empty();
    let h = state.play(&compiled.plan, 1, 7, [0.0; 3], 0).handle;
    assert_ne!(h, 0);
    // At default r = 0.5, effective radius = 2.0 * 0.5 = 1.0
    assert_eq!(state.burst(&compiled.plan, h, 2, key_of("fireball"), 32).status, engine::QUEUED);
    state.step(&compiled.plan, 1, &mut engine::Empty);
    assert_eq!(state.stats(0).live, 32);
    for i in 0..32 {
        let pos = state.particle(&compiled.plan, 0, i).unwrap().origin;
        let dist = (pos[0] * pos[0] + pos[1] * pos[1] + pos[2] * pos[2]).sqrt();
        assert!(dist <= 1.0 + 1e-4, "small-radius particle {i} exceeded 1.0: {dist}");
    }

    // Grow radius live to r = 5.0 -> effective radius = 10.0
    assert_eq!(
        state.set(&compiled.plan, h, key_of("r"), [5.0, 0.0, 0.0, 0.0]).status,
        engine::ACCEPTED
    );
    assert_eq!(state.burst(&compiled.plan, h, 3, key_of("fireball"), 32).status, engine::QUEUED);
    state.step(&compiled.plan, 2, &mut engine::Empty);
    assert_eq!(state.stats(0).live, 64);
    // Older 32 particles keep their original <= 1.0 origins
    for i in 0..32 {
        let pos = state.particle(&compiled.plan, 0, i).unwrap().origin;
        let dist = (pos[0] * pos[0] + pos[1] * pos[1] + pos[2] * pos[2]).sqrt();
        assert!(dist <= 1.0 + 1e-4, "old particle {i} shifted after radius resize: {dist}");
    }
    // New 32 particles expand up to radius 10.0
    let mut max_new = 0.0f32;
    for i in 32..64 {
        let pos = state.particle(&compiled.plan, 0, i).unwrap().origin;
        let dist = (pos[0] * pos[0] + pos[1] * pos[1] + pos[2] * pos[2]).sqrt();
        assert!(dist <= 10.0 + 1e-4, "large-radius particle {i} exceeded 10.0: {dist}");
        max_new = max_new.max(dist);
    }
    assert!(max_new > 3.0, "expected resized sphere spawns well past old radius 1.0, got max {max_new}");

    // 2. Box emitter with shape.scale bound to a parameter (also verify "both" when also bound to init.width)
    let mut box_doc = json!({
        "schema": 1,
        "id": "scaling_box",
        "seed": 23,
        "params": {
            "s": { "type": "number", "min": 0.0, "max": 5.0, "default": 0.5 }
        },
        "emitters": [{
            "id": "dust",
            "capacity": 128,
            "spawn": { "rate": 0 },
            "shape": { "type": "box", "from": [1.0, 1.0, 1.0], "to": [3.0, 3.0, 3.0], "scale": { "param": "s" } },
            "init": { "life": 4.0, "width": 0.1 },
            "render": [{ "type": "sprite" }]
        }]
    });
    let box_compiled = cook::compile_doc(&box_doc, &Files::new()).unwrap();
    assert_eq!(box_compiled.report["parameters"][0]["changes"]["affects"], "new");
    let mut bs = engine::State::boxed_empty();
    let bh = bs.play(&box_compiled.plan, 1, 9, [0.0; 3], 0).handle;
    bs.burst(&box_compiled.plan, bh, 2, key_of("dust"), 32);
    bs.step(&box_compiled.plan, 1, &mut engine::Empty);
    for i in 0..32 {
        let p = bs.particle(&box_compiled.plan, 0, i).unwrap().origin;
        for d in 0..3 {
            assert!((1.5 - 1e-4..=2.5 + 1e-4).contains(&p[d]), "small box axis {d} out of [1.5, 2.5]: {p:?}");
        }
    }
    bs.set(&box_compiled.plan, bh, key_of("s"), [3.0, 0.0, 0.0, 0.0]);
    bs.burst(&box_compiled.plan, bh, 3, key_of("dust"), 32);
    bs.step(&box_compiled.plan, 2, &mut engine::Empty);
    let mut max_offset = 0.0f32;
    for i in 32..64 {
        let p = bs.particle(&box_compiled.plan, 0, i).unwrap().origin;
        for d in 0..3 {
            assert!((-1.0 - 1e-4..=5.0 + 1e-4).contains(&p[d]), "scaled box axis {d} out of [-1, 5]: {p:?}");
            max_offset = max_offset.max((p[d] - 2.0).abs());
        }
    }
    assert!(max_offset > 1.5, "expected scaled box extents past 1.0 half-extent, got {max_offset}");

    // When the same param drives both shape.scale and init.width, usage reports "both"
    box_doc["emitters"][0]["init"]["width"] = json!({"param": "s", "scale": 0.2});
    let both_compiled = cook::compile_doc(&box_doc, &Files::new()).unwrap();
    assert_eq!(both_compiled.report["parameters"][0]["changes"]["affects"], "both");

    // 3. Composed library qualifies shape.radius and shape.scale param names cleanly
    let lib_doc = json!({
        "schema": 1,
        "id": "resize_lib",
        "members": [
            { "id": "blast", "source": sphere_doc },
            { "id": "cloud", "source": box_doc }
        ]
    });
    let lib_compiled = cook::compile_doc(&lib_doc, &Files::new()).unwrap();
    assert!(lib_compiled.param_slots.contains_key("blast.r"));
    assert!(lib_compiled.param_slots.contains_key("cloud.s"));

    // 4. Reject conflicting dual bindings and invalid shape types for radius param
    let mut bad_dual = sphere_doc.clone();
    bad_dual["emitters"][0]["shape"]["scale"] = json!({"param": "r"});
    assert!(cook::compile_doc(&bad_dual, &Files::new()).is_err());

    let mut bad_box_radius = box_doc.clone();
    bad_box_radius["emitters"][0]["shape"] = json!({
        "type": "box", "from": [0, 0, 0], "to": [1, 1, 1], "radius": {"param": "s"}
    });
    assert!(cook::compile_doc(&bad_box_radius, &Files::new()).is_err());
}

#[test]
fn soft_fade_distance_compiles_validates_and_sets_soft_bit() {
    let make_doc = |render: Value| {
        json!({
            "schema": 1,
            "id": "smoke_fade",
            "seed": 5,
            "emitters": [{
                "id": "plume",
                "capacity": 32,
                "spawn": { "rate": 10 },
                "init": { "life": 2.0, "width": 0.6 },
                "render": render
            }]
        })
    };

    // Sprite with explicit softFadeDistance (soft omitted -> auto-sets bit 512)
    let sprite = cook::compile_doc(
        &make_doc(json!([{"type": "sprite", "softFadeDistance": 1.75}])),
        &Files::new(),
    )
    .unwrap();
    assert_ne!(sprite.plan.emitters[0].render & 512, 0);
    assert_eq!(sprite.plan.emitters[0].soft_fade_distance, 1.75);
    assert_eq!(sprite.report["emitters"][0]["softFadeDistance"], 1.75);

    // Ribbon with softFadeDistance + soft: true
    let ribbon = cook::compile_doc(
        &make_doc(json!([{"type": "ribbon", "soft": true, "softFadeDistance": 0.6}])),
        &Files::new(),
    )
    .unwrap();
    assert_ne!(ribbon.plan.emitters[0].render & 512, 0);
    assert_eq!(ribbon.plan.emitters[0].soft_fade_distance, 0.6);

    // Legacy soft: true without softFadeDistance preserves 0.0 sentinel (0.46 * size default)
    let default_soft = cook::compile_doc(
        &make_doc(json!([{"type": "sprite", "soft": true}])),
        &Files::new(),
    )
    .unwrap();
    assert_ne!(default_soft.plan.emitters[0].render & 512, 0);
    assert_eq!(default_soft.plan.emitters[0].soft_fade_distance, 0.0);

    // Invalid configurations must be rejected
    for bad_render in [
        json!([{"type": "sprite", "softFadeDistance": 0.0}]),
        json!([{"type": "sprite", "softFadeDistance": -0.5}]),
        json!([{"type": "sprite", "soft": false, "softFadeDistance": 1.0}]),
        json!([
            {"type": "sprite", "softFadeDistance": 1.0},
            {"type": "ribbon", "softFadeDistance": 2.0}
        ]),
    ] {
        assert!(
            cook::compile_doc(&make_doc(bad_render.clone()), &Files::new()).is_err(),
            "expected invalid softFadeDistance config to fail: {bad_render}"
        );
    }
}

#[test]
fn lifted_instances_lamps_and_budgets_work_beyond_legacy_16_cap() {
    // 1. Validate lifted VfxBudgets ceilings (max_slots, max_lights = 1024, max_casts)
    let budgets = VfxBudgets {
        max_slots: 100_000,
        max_lights: 1024,
        max_casts: 4096,
        ..VfxBudgets::default()
    };
    assert!(budgets.validate().is_ok());
    let too_many_lights = VfxBudgets {
        max_lights: (crate::plan::LAMP_CAPACITY as u32) + 1,
        ..VfxBudgets::default()
    };
    assert!(too_many_lights.validate().is_err());

    // 2. Launch 256 simultaneous instances (testing > 16 and the wraparound slot index 255)
    let inst_doc = json!({
        "schema": 1,
        "id": "swarm",
        "seed": 3,
        "emitters": [{
            "id": "mote",
            "capacity": 512,
            "spawn": { "rate": 0, "bursts": [{ "time": 0.0, "count": 1 }] },
            "init": { "life": 2.0, "width": 0.1 },
            "render": [{ "type": "sprite" }]
        }]
    });
    let compiled = cook::compile_doc(&inst_doc, &Files::new()).unwrap();
    let mut state = engine::State::boxed_empty();
    let mut handles = Vec::with_capacity(engine::INSTANCES);
    for i in 0..engine::INSTANCES {
        let r = state.play(&compiled.plan, (i + 1) as u32, i as u32, [i as f32, 0.0, 0.0], 0);
        assert_eq!(r.status, engine::ACCEPTED, "failed to launch instance {i}");
        assert_ne!(r.handle, 0);
        assert!(state.inspect(r.handle).is_some(), "inspect failed for slot {i}");
        handles.push(r.handle);
    }

    state.step(&compiled.plan, 1, &mut engine::Empty);
    assert_eq!(state.stats(0).live, 256);

    let mut rows = vec![[0u32; 16]; 512];
    let mut extras = vec![[0u32; 4]; 512];
    let packed = state.pack(&compiled.plan, &mut rows, &mut extras);
    assert_eq!(packed, 256);

    // Verify 8-bit instance decoding matches common.wgsl::vfx_instance(flags)
    let mut decoded_instances = std::collections::BTreeSet::new();
    for row in &rows[..packed] {
        let flags = row[14];
        let emitter = (flags >> 16) & 15;
        let inst = ((flags >> 24) & 15) | (((flags >> 20) & 15) << 4);
        assert_eq!(emitter, 0);
        decoded_instances.insert(inst);
    }
    assert_eq!(decoded_instances.len(), 256);
    assert!(decoded_instances.contains(&0));
    assert!(decoded_instances.contains(&17));
    assert!(decoded_instances.contains(&255));

    let mut disp = vec![[[0.0f32; 4]; 17]; engine::INSTANCES];
    assert_eq!(state.display(&compiled.plan, &mut disp), 256);

    // 257th equal-priority instance triggers Significance Manager eviction of oldest (handles[0])
    let r257 = state.play(&compiled.plan, 999, 0, [0.0; 3], 0);
    assert_eq!(r257.status, engine::ACCEPTED);
    assert!(state.inspect(handles[0]).is_none(), "oldest instance must be evicted");
    assert!(state.inspect(r257.handle).is_some(), "new instance must be active");
    assert_eq!(state.stats(0).live, 255, "evicted instance's particle must be retired cleanly");

    // Stopping instance 255 works cleanly
    assert_eq!(state.stop(&compiled.plan, handles[255], engine::CLEAR, 0).status, engine::ACCEPTED);
    assert!(state.inspect(handles[255]).is_none());

    // Priority protection: lower-priority spawn does NOT evict higher-priority PLAYING instances,
    // while equal/higher priority or DRAINING instances ARE evicted cleanly.
    let mut prio_state = engine::State::boxed_empty();
    let mut prio_handles = Vec::with_capacity(engine::INSTANCES);
    for i in 0..engine::INSTANCES {
        let r = prio_state.start_priority_slice(
            &compiled.plan,
            0,
            (i + 1) as u32,
            i as u32,
            [i as f32, 0.0, 0.0],
            0,
            100,
            &[],
        );
        assert_eq!(r.status, engine::ACCEPTED);
        prio_handles.push(r.handle);
    }
    assert_eq!(
        prio_state.play(&compiled.plan, 900, 0, [0.0; 3], 0).status,
        engine::FULL,
        "priority-0 spawn must not evict priority-100 playing instances"
    );
    let r_high = prio_state.start_priority_slice(
        &compiled.plan,
        0,
        901,
        0,
        [0.0; 3],
        0,
        150,
        &[],
    );
    assert_eq!(r_high.status, engine::ACCEPTED);
    assert!(prio_state.inspect(prio_handles[0]).is_none());

    // Mark prio_handles[10] as DRAINING -> even a priority-0 spawn evicts the draining slot first
    assert_eq!(
        prio_state.stop(&compiled.plan, prio_handles[10], engine::DRAIN, 0).status,
        engine::ACCEPTED
    );
    let r_low = prio_state.play(&compiled.plan, 902, 0, [0.0; 3], 0);
    assert_eq!(r_low.status, engine::ACCEPTED);
    assert!(prio_state.inspect(prio_handles[10]).is_none());
    assert!(prio_state.inspect(prio_handles[1]).is_some());

    // 3. Native point lights beyond legacy LAMP_CAPACITY = 256 (300 simultaneous native lights)
    let mut lamp_doc = native_light_effect_doc();
    lamp_doc["emitters"][0]["capacity"] = json!(512);
    lamp_doc["emitters"][0]["spawn"]["bursts"] = json!([{"time": 0.0, "count": 300}]);
    let proj = project_with_vfx(VfxConfig {
        enabled: true,
        effect: Some(lamp_doc),
        instances: vec![VfxInstanceSpec::default()],
        budgets: VfxBudgets {
            max_slots: 2048,
            max_lights: 1024,
            max_casts: 256,
            ..VfxBudgets::default()
        },
        ..Default::default()
    });
    assert!(VfxPlugin.validate_project(&proj).is_empty());
    let init_ctx = InitCtx {
        project: &proj,
        config: &proj.game.plugin_configs["vfx"],
        seed: 9,
    };
    let mut boxed = VfxPlugin.init(&init_ctx).unwrap();
    let stage = Stage::from_project(&proj);
    let mut physics = Physics::new(PhysicsConfig::default()).unwrap();
    let mut poses = BTreeMap::new();
    let other_states = BTreeMap::new();
    let reg = PluginRegistry::new();
    let mut tctx = TickCtx {
        tick: 1,
        dt: 1.0 / 60.0,
        seed: 9,
        stage: &stage,
        physics: &mut physics,
        poses: &mut poses,
        other_states: &other_states,
        registry: &reg,
    };
    VfxPlugin.pre_physics(boxed.as_mut(), &mut tctx).unwrap();
    VfxPlugin.post_physics(boxed.as_mut(), &mut tctx).unwrap();
    let mut lights: Vec<PluginLight> = Vec::new();
    VfxPlugin.light_feed(boxed.as_ref()).unwrap().collect_lights(&mut lights);
    assert_eq!(
        lights.len(),
        300,
        "must emit > 256 native lights after lifting LAMP_CAPACITY to 1024"
    );
}

#[test]
fn round2_auto_instance_params_entity_dedup_and_decal_filter_128() {
    // 1. Auto-instance applies ALL >4 parameters (no silent `.take(4)` truncation!)
    let mut params_obj = serde_json::Map::new();
    let mut inst_params = BTreeMap::new();
    for i in 0..6 {
        let name = format!("p{i}");
        params_obj.insert(
            name.clone(),
            json!({ "type": "number", "min": 0.0, "max": 100.0, "default": 0.0, "smooth": 0.5 }),
        );
        inst_params.insert(name, json!((i + 1) as f64));
    }
    let param_doc = json!({
        "schema": 1,
        "id": "six_params",
        "seed": 1,
        "params": params_obj,
        "emitters": [{
            "id": "spark",
            "capacity": 16,
            "spawn": { "rate": 0 },
            "init": { "life": 1.0, "width": 0.1 },
            "render": [{ "type": "sprite" }]
        }]
    });
    let proj = project_with_vfx(VfxConfig {
        enabled: true,
        effect: Some(param_doc),
        instances: vec![VfxInstanceSpec {
            params: inst_params,
            ..Default::default()
        }],
        ..Default::default()
    });
    assert!(VfxPlugin.validate_project(&proj).is_empty());
    let boxed = VfxPlugin
        .init(&InitCtx {
            project: &proj,
            config: &proj.game.plugin_configs["vfx"],
            seed: 1,
        })
        .unwrap();
    let st = boxed.as_any().downcast_ref::<VfxState>().unwrap();
    let inst = st.runtime.active_instances().next().expect("auto-instance active");
    for i in 0..6 {
        let name = format!("p{i}");
        let slot = st.param_slots[&name] as usize;
        let expected = (i + 1) as f32;
        assert_eq!(inst.params[slot][0], expected, "param {name} truncated or missing");
        assert_eq!(inst.targets[slot][0], expected, "target {name} truncated or missing");
    }

    // 2. >16 vfx.Source / vfx.Decal entities deduplicate into shared library members (zero drops)
    //    and 64/128-ID decal filters validate cleanly.
    let mut scene_proj = empty_project();
    let shared_source = serde_json::to_value(VfxSourceComponent {
        rate: 8.0,
        capacity: 16,
        ..Default::default()
    })
    .unwrap();
    for i in 0..24 {
        let mut e = blank_entity(&format!("torch_{i}"));
        e.components
            .plugin_data
            .insert(VfxSourceComponent::COMPONENT_NAME.into(), shared_source.clone());
        scene_proj.scene.entities.push(e);
    }
    let filter_ids_64: Vec<u32> = (1..=64u32).collect();
    let shared_decal = serde_json::to_value(VfxDecalComponent {
        filter_mode: Some("allow".into()),
        material_ids: filter_ids_64,
        ..Default::default()
    })
    .unwrap();
    for i in 0..10 {
        let mut e = blank_entity(&format!("scorch_{i}"));
        e.components
            .plugin_data
            .insert(VfxDecalComponent::COMPONENT_NAME.into(), shared_decal.clone());
        scene_proj.scene.entities.push(e);
    }
    assert!(VfxPlugin.validate_project(&scene_proj).is_empty());
    let bundle = schema::compile_project_vfx(&scene_proj).unwrap();
    assert_eq!(bundle.auto_instances.len(), 34, "all 34 entities must spawn instances");
    assert_eq!(bundle.compiled.plan.emitter_count, 2, "deduplicated into 2 member emitters");
    assert_eq!(bundle.compiled.plan.emitters[0].capacity, 24 * 16);
    assert_eq!(bundle.compiled.plan.emitters[1].capacity, 10 * 4);
    assert_eq!(bundle.compiled.surfaces.len(), 8256);

    let boxed_scene = VfxPlugin
        .init(&InitCtx {
            project: &scene_proj,
            config: &Value::Null,
            seed: 1,
        })
        .unwrap();
    let st_scene = boxed_scene.as_any().downcast_ref::<VfxState>().unwrap();
    assert_eq!(st_scene.runtime.active_instances().count(), 34);

    // 3. >16 DISTINCT vfx.Source archetypes return an explicit error rather than silently dropping
    let mut distinct_proj = empty_project();
    for i in 0..17 {
        let mut e = blank_entity(&format!("unique_src_{i}"));
        e.components.plugin_data.insert(
            VfxSourceComponent::COMPONENT_NAME.into(),
            serde_json::to_value(VfxSourceComponent {
                rate: (i + 1) as f32,
                capacity: 16,
                ..Default::default()
            })
            .unwrap(),
        );
        distinct_proj.scene.entities.push(e);
    }
    assert!(
        schema::compile_project_vfx(&distinct_proj).is_err(),
        ">16 distinct vfx.Source archetypes must report an error instead of silently dropping"
    );
    assert!(!VfxPlugin.validate_project(&distinct_proj).is_empty());

    // 4. Decal filter accepts up to 128 IDs and rejects 129
    let decal_128 = VfxDecalComponent {
        filter_mode: Some("deny".into()),
        material_ids: (1..=128).collect(),
        ..Default::default()
    };
    assert!(decal_128.validate().is_ok());
    let decal_129 = VfxDecalComponent {
        filter_mode: Some("deny".into()),
        material_ids: (1..=129).collect(),
        ..Default::default()
    };
    assert!(decal_129.validate().is_err());
}

#[test]
fn quality_command_defaults_omitted_thresholds_and_rates() {
    let cfg = VfxConfig {
        enabled: true,
        effect: Some(native_light_effect_doc()),
        instances: vec![VfxInstanceSpec {
            position: [0.0, 1.0, 0.0],
            seed: 7,
            ..Default::default()
        }],
        ..Default::default()
    };
    let proj = project_with_vfx(cfg);
    let init_ctx = InitCtx {
        project: &proj,
        config: &proj.game.plugin_configs["vfx"],
        seed: 42,
    };
    let mut boxed = VfxPlugin.init(&init_ctx).unwrap();
    let stage = Stage::from_project(&proj);
    let mut physics = Physics::new(PhysicsConfig::default()).unwrap();
    let mut poses = BTreeMap::new();
    let other_states = BTreeMap::new();
    let reg = PluginRegistry::new();

    let handle = boxed
        .as_any()
        .downcast_ref::<VfxState>()
        .unwrap()
        .runtime
        .active_instances()
        .next()
        .unwrap()
        .handle;

    {
        let mut tctx = TickCtx {
            tick: 1,
            dt: 1.0 / 60.0,
            seed: 42,
            stage: &stage,
            physics: &mut physics,
            poses: &mut poses,
            other_states: &other_states,
            registry: &reg,
        };
        // Omitting thresholds & rates must use Policy::default() ([1, 8, 32] and [0, 0.25, 0.5, 1])
        // instead of [0, 0, 0]/[0, 0, 0, 0] which previously always returned REJECTED.
        let qr = VfxPlugin
            .script_command(
                boxed.as_mut(),
                "quality",
                &json!({"handle": handle, "pixels": 2.0, "distance": 15.0}),
                &mut tctx,
            )
            .unwrap();
        assert_eq!(qr["status"], engine::ACCEPTED);

        // Explicit invalid thresholds must still be rejected.
        let bad_qr = VfxPlugin
            .script_command(
                boxed.as_mut(),
                "quality",
                &json!({"handle": handle, "pixels": 2.0, "thresholds": [0.0, 8.0, 32.0]}),
                &mut tctx,
            )
            .unwrap();
        assert_eq!(bad_qr["status"], engine::REJECTED);
    }

    let qctx = QueryCtx {
        tick: 1,
        seed: 42,
        stage: &stage,
        physics: &physics,
        poses: &poses,
        states: &other_states,
        registry: &reg,
    };
    let insp = VfxPlugin
        .script_query(boxed.as_ref(), "inspect", &json!({"handle": handle}), &qctx)
        .unwrap();
    assert_eq!(insp["status"], engine::ACCEPTED);
    // score = 2.0 / (1.0 + 15.0 / 40.0) = 1.4545... -> tier 1 under default [1, 8, 32], rate = 0.25
    assert_eq!(insp["tier"], 1);
    assert!((insp["qualityScale"].as_f64().unwrap() - 0.25).abs() < 1e-6);
    assert!((insp["score"].as_f64().unwrap() - (2.0 / 1.375)).abs() < 1e-4);
}

#[test]
fn source_and_decal_validate_wind_drag_and_emissive_bounds() {
    // Valid boundary values
    for (drag, wind) in [(0.0, 0.0), (100.0, 10.0), (0.5, 2.5)] {
        let s = VfxSourceComponent {
            drag,
            wind,
            ..Default::default()
        };
        assert!(s.validate().is_ok(), "drag={drag}, wind={wind} should be valid");
    }
    // Invalid drag values
    for bad_drag in [-0.01, 100.01, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let s = VfxSourceComponent {
            drag: bad_drag,
            ..Default::default()
        };
        assert!(s.validate().is_err(), "drag={bad_drag} must be rejected");
    }
    // Invalid wind values
    for bad_wind in [-0.01, 10.01, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let s = VfxSourceComponent {
            wind: bad_wind,
            ..Default::default()
        };
        assert!(s.validate().is_err(), "wind={bad_wind} must be rejected");
    }
    // Valid and invalid decal emissive values
    for good_em in [0.0, 1.0, 100.0] {
        let d = VfxDecalComponent {
            emissive: good_em,
            ..Default::default()
        };
        assert!(d.validate().is_ok(), "emissive={good_em} should be valid");
    }
    for bad_em in [-0.01, 100.01, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let d = VfxDecalComponent {
            emissive: bad_em,
            ..Default::default()
        };
        assert!(d.validate().is_err(), "emissive={bad_em} must be rejected");
    }
}

// ============================================================================
// 5. AuthorPlugin, 24 Native Commands, Patch Ops & Flipbook PNG Baking
// ============================================================================

#[cfg(feature = "author")]
mod author_tests {
    use super::*;
    use crate::author::{apply_vfx_edit, cook_handle, register_vfx_commands};
    use base64::{Engine, engine::general_purpose::STANDARD};
    use ::engine::plugin::{AuthorPlugin, CommandRegistry, SchemaRegistry};

    fn make_solid_png(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut out, width, height);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut writer = enc.write_header().unwrap();
            let pixels: Vec<u8> = std::iter::repeat_n(rgba, (width * height) as usize)
                .flatten()
                .collect();
            writer.write_image_data(&pixels).unwrap();
            writer.finish().unwrap();
        }
        out
    }

    #[test]
    fn author_plugin_registers_schemas_commands_and_patch_ops() {
        let mut schemas = SchemaRegistry::new();
        VfxPlugin.register_schemas(&mut schemas).unwrap();
        assert_eq!(schemas.len(), 3);
        for name in ["vfx.Emitter", "vfx.Source", "vfx.Decal"] {
            assert!(schemas.get(name).is_some(), "missing schema {name}");
        }

        let mut cmds = CommandRegistry::new();
        register_vfx_commands(&mut cmds).unwrap();
        assert_eq!(cmds.len(), 24, "expected vfx.configure + vfx.clear + 22 cooker/baker methods");
        for name in [
            "vfx.configure",
            "vfx.clear",
            "vfx.describe",
            "vfx.list",
            "vfx.create",
            "vfx.validate",
            "vfx.read",
            "vfx.patch",
            "vfx.derive",
            "vfx.rebase",
            "vfx.flatten",
            "vfx.compose",
            "vfx.resource",
            "vfx.sample",
            "vfx.previewBirth",
            "vfx.previewDisplay",
            "vfx.report",
            "vfx.baseline",
            "vfx.check",
            "vfx.diff",
            "vfx.publish",
            "vfx.sheet",
            "vfx.bake",
            "vfx.clip",
        ] {
            assert!(cmds.get(name).is_some(), "missing command {name}");
        }

        // Transactional patch_op: vfx.configure + validate + vfx.clear
        let mut proj = empty_project();
        VfxPlugin
            .patch_op("vfx.configure", &json!({"value": {"preset": "campfire"}}), &mut proj)
            .unwrap()
            .unwrap();
        assert!(proj.game.plugin_configs.contains_key("vfx"));
        let mut issues = Vec::new();
        AuthorPlugin::validate_project(&VfxPlugin, &proj, &mut issues);
        assert!(issues.is_empty(), "unexpected validation issues: {issues:?}");

        let cleared = apply_vfx_edit(&mut proj, "vfx.clear", &json!({})).unwrap();
        assert_eq!(cleared["cleared"], true);
        assert!(!proj.game.plugin_configs.contains_key("vfx"));
        assert!(VfxPlugin.patch_op("vfx.clear", &json!({}), &mut proj).unwrap().is_err());
    }

    #[test]
    fn author_cooker_workflows_and_png_flipbook_atlas_bake() {
        // 1. describe & list
        let desc = cook_handle("describe", &json!({"topic": "overview"})).unwrap();
        assert_eq!(desc["ok"], true);
        let runtime_doc = cook_handle("describe", &json!({"topic": "runtime"})).unwrap();
        assert!(runtime_doc["report"]["details"]["methods"].is_object());

        let list = cook_handle("list", &json!({})).unwrap();
        assert_eq!(list["report"]["presets"].as_array().unwrap().len(), 8);

        // 2. create + patch + derive + flatten
        let created = cook_handle("create", &json!({"preset": "campfire"})).unwrap();
        let digest = created["report"]["digest"].as_str().unwrap().to_string();
        let patched = cook_handle(
            "patch",
            &json!({
                "preset": "campfire",
                "expected": digest,
                "changes": [{"path": "emitters/glow/capacity", "value": 96}]
            }),
        )
        .unwrap();
        assert_eq!(patched["ok"], true);

        let derived = cook_handle(
            "derive",
            &json!({
                "id": "blue_campfire",
                "preset": "campfire",
                "expected": digest,
                "changes": [{"path": "emitters/glow/capacity", "value": 80}]
            }),
        )
        .unwrap();
        assert_eq!(derived["report"]["id"], "blue_campfire");

        // 3. compose multi-member library
        let composed = cook_handle(
            "compose",
            &json!({
                "id": "hearth_and_falls",
                "members": [
                    {"id": "fire", "preset": "campfire"},
                    {"id": "water", "preset": "waterfall"}
                ]
            }),
        )
        .unwrap();
        assert_eq!(composed["report"]["members"].as_array().unwrap().len(), 2);

        // 4. deterministic report & publish
        let rep = cook_handle("report", &json!({"preset": "waterfall", "seconds": 1.0})).unwrap();
        assert!(rep["report"]["measurement"]["emitters"].is_object());

        let pub_res = cook_handle("publish", &json!({"preset": "leaves"})).unwrap();
        assert!(pub_res["products"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["id"] == "asset"));

        // 5. Native flipbook PNG atlas bake (png 0.18 decode + gutter extrude + encode)
        let f0 = make_solid_png(4, 4, [255, 64, 0, 255]);
        let f1 = make_solid_png(4, 4, [0, 128, 255, 255]);
        let baked = cook_handle(
            "bake",
            &json!({
                "preset": "campfire",
                "files": {
                    "frame0": STANDARD.encode(&f0),
                    "frame1": STANDARD.encode(&f1)
                },
                "atlas": {
                    "camera": {"eye": [0, 1, 4], "target": [0, 1, 0], "fov": 45},
                    "width": 4,
                    "height": 4,
                    "padding": 1,
                    "fps": 12,
                    "columns": 2,
                    "images": ["frame0", "frame1"],
                    "alpha": "straight"
                }
            }),
        )
        .unwrap();
        assert_eq!(baked["report"]["bake"]["status"], "baked");
        assert_eq!(baked["report"]["bake"]["size"], json!([12, 6]));
        let atlas_prod = baked["products"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == "atlas")
            .expect("baked atlas PNG product");
        let atlas_bytes = STANDARD
            .decode(atlas_prod["base64"].as_str().unwrap())
            .unwrap();
        let decoder = png::Decoder::new(std::io::Cursor::new(atlas_bytes.as_slice()));
        let reader = decoder.read_info().unwrap();
        assert_eq!(reader.info().width, 12);
        assert_eq!(reader.info().height, 6);

        // 6. An effect with this atlas and a mesh carries both to the renderer, without a file.
        let effect = json!({"schema": 1, "id": "own", "graphics": {
            "geometry": {"fine": [[0, 0, 0], [2, 0, 0], [0, 2, 0]], "material": [0.5, 0.25, 1, 0.75]},
            "sheet": {"file": "atlas", "sha256": atlas_prod["sha256"], "tileWidth": 6, "tileHeight": 6, "columns": 2,
                "frames": 2, "padding": 1, "fps": 12, "loop": true, "colorSpace": "srgb"}},
            "emitters": [{"id": "puff", "capacity": 4, "spawn": {"rate": 1}, "init": {"life": 1, "width": 1},
                "render": [{"type": "sprite", "appearance": "flipbook"}]}]});
        let error = crate::cook::compile_doc(&effect, &Default::default()).err().unwrap();
        assert!(error.contains("pictures are missing"), "{error}");
        let made = cook_handle("create", &json!({"effect": effect, "files": {"atlas": atlas_prod["base64"]}})).unwrap();
        let source = &made["products"].as_array().unwrap().iter().find(|p| p["id"] == "source").unwrap()["json"];
        let compiled = crate::cook::compile_doc(source, &Default::default()).unwrap();
        assert_eq!(made["report"]["graphics"], compiled.report["graphics"]);
        let bank = &compiled.bank;
        assert_eq!(bank.atlas.len(), 32 + 12 * 6 * 4);
        let head: Vec<u32> = bank.atlas[..32].chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect();
        assert_eq!(head, [6, 6, 2, 1, 2, 1, 12f32.to_bits(), 3]);
        assert_eq!(bank.atlas[32..36], [255, 64, 0, 255]);
        assert_eq!(bank.atlas[32 + 44..32 + 48], [0, 128, 255, 255]);
        let rows: Vec<f32> = bank.forms.chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect();
        assert_eq!((rows.len(), &rows[..8]), (4 * (2 + 2 * 3), &[0.5, 0.25, 1.0, 0.75, 3.0, 3.0, 3.0, 0.0][..]));
        // The renderer uploads by this hash.
        let mut plain = source.clone();
        plain.as_object_mut().unwrap().remove("graphics");
        assert_ne!(crate::cook::compile_doc(&plain, &Default::default()).unwrap().hash(), compiled.hash());
        // Pictures that do not fill the sheet are refused.
        let mut short = source.clone();
        short["graphics"]["sheet"]["columns"] = json!(3);
        assert!(crate::cook::compile_doc(&short, &Default::default()).is_err());
    }

    #[test]
    fn flipbook_sheet_larger_than_512_and_large_mesh_cook_cleanly() {
        // 1. 1024x1024 flipbook sheet cooks cleanly (exceeding legacy 512x512 cap)
        let sheet_png = make_solid_png(1024, 1024, [240, 120, 40, 255]);
        let sheet_sha = crate::sha256::hex(&sheet_png);
        // 300 triangles (900 vertices, exceeding legacy 768-vert / 256-tri cap)
        let mut verts = Vec::with_capacity(900);
        for i in 0..300 {
            let a = (i as f32) * 0.02;
            verts.push(json!([a, 0.0, 0.0]));
            verts.push(json!([a + 0.01, 0.02, 0.0]));
            verts.push(json!([a, 0.0, 0.01]));
        }
        let doc = json!({
            "schema": 1,
            "id": "hi_res_explosion",
            "graphics": {
                "geometry": { "fine": verts, "material": [0.5, 0.25, 1.0, 0.8] },
                "sheet": {
                    "file": "big_atlas",
                    "sha256": sheet_sha,
                    "tileWidth": 256,
                    "tileHeight": 256,
                    "columns": 4,
                    "rows": 4,
                    "frames": 16,
                    "padding": 0,
                    "fps": 24,
                    "loop": false,
                    "colorSpace": "srgb"
                }
            },
            "emitters": [{
                "id": "blast",
                "capacity": 64,
                "spawn": { "rate": 10 },
                "init": { "life": 1.0, "width": 1.0 },
                "render": [{ "type": "sprite", "appearance": "flipbook" }, { "type": "mesh" }]
            }]
        });
        let made = cook_handle(
            "create",
            &json!({"effect": doc, "files": {"big_atlas": STANDARD.encode(&sheet_png)}}),
        )
        .unwrap();
        let source = &made["products"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == "source")
            .unwrap()["json"];
        let compiled = crate::cook::compile_doc(source, &Default::default()).unwrap();
        assert_eq!(compiled.bank.atlas.len(), 32 + 1024 * 1024 * 4);
        assert_eq!(compiled.bank.forms.len(), 4 * 4 * (2 + 2 * 900));

        // 2. Native atlas bake of 4x 512x512 frames -> 1024x1024 atlas (exceeding legacy 512*1024 cap)
        let tile = make_solid_png(512, 512, [64, 180, 255, 255]);
        let tile_b64 = STANDARD.encode(&tile);
        let baked = cook_handle(
            "bake",
            &json!({
                "preset": "campfire",
                "files": { "f0": tile_b64 },
                "atlas": {
                    "camera": {"eye": [0, 1, 4], "target": [0, 1, 0], "fov": 45},
                    "width": 512,
                    "height": 512,
                    "padding": 0,
                    "fps": 24,
                    "columns": 2,
                    "images": ["f0", "f0", "f0", "f0"],
                    "alpha": "straight"
                }
            }),
        )
        .unwrap();
        assert_eq!(baked["report"]["bake"]["status"], "baked");
        assert_eq!(baked["report"]["bake"]["size"], json!([1024, 1024]));
    }
}

// ============================================================================
// 6. Naga WGSL Validation of ALL Native Shaders + Live wgpu Pipeline Validation
// ============================================================================

fn validate_wgsl(name: &str, src: &str) {
    assert!(
        !src.contains("oe:repeat"),
        "shader {name} still contains forbidden // oe:repeat macro"
    );
    assert!(
        !src.contains("oe.screen.zw"),
        "shader {name} still contains forbidden oe.screen.zw"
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
fn all_compute_and_common_wgsl_shaders_validate_with_naga_and_no_legacy_macros() {
    let common = include_str!("../shaders/common.wgsl");
    let with_common = |src: &str| format!("{common}\n{src}");

    let compute_shaders: [(&str, String); 9] = [
        ("common.wgsl", common.to_string()),
        ("generate.wgsl", with_common(include_str!("../shaders/generate.wgsl"))),
        ("publish.wgsl", with_common(include_str!("../shaders/publish.wgsl"))),
        ("display.wgsl", with_common(include_str!("../shaders/display.wgsl"))),
        ("reset.wgsl", with_common(include_str!("../shaders/reset.wgsl"))),
        ("classify.wgsl", with_common(include_str!("../shaders/classify.wgsl"))),
        ("rank.wgsl", with_common(include_str!("../shaders/rank.wgsl"))),
        ("link.wgsl", with_common(include_str!("../shaders/link.wgsl"))),
        ("accumulate.wgsl", with_common(include_str!("../shaders/accumulate.wgsl"))),
    ];
    for (name, src) in &compute_shaders {
        validate_wgsl(name, src);
    }

    // Also verify raw draw shader files have zero oe:repeat / oe.screen.zw
    for (name, raw) in [
        ("light.wgsl", include_str!("../shaders/light.wgsl")),
        ("mesh.wgsl", include_str!("../shaders/mesh.wgsl")),
        ("veil.wgsl", include_str!("../shaders/veil.wgsl")),
        ("sheets.wgsl", include_str!("../shaders/sheets.wgsl")),
        ("receiver.wgsl", include_str!("../shaders/receiver.wgsl")),
        ("trail.wgsl", include_str!("../shaders/trail.wgsl")),
    ] {
        assert!(!raw.contains("oe:repeat"), "{name} contains oe:repeat");
        assert!(!raw.contains("oe.screen.zw"), "{name} contains oe.screen.zw");
    }
}

#[cfg(feature = "render")]
#[test]
fn all_14_linked_wgsl_shaders_validate_with_naga_and_render_dormancy() {
    use render::plugin::RenderPlugin;

    let all = crate::render::shaders::all_linked_shaders();
    assert_eq!(all.len(), 14);
    for (name, src) in &all {
        validate_wgsl(name, src);
    }

    let dry = empty_project();
    assert!(!RenderPlugin::is_active(&VfxPlugin, &dry));
    let active = project_with_vfx(VfxConfig {
        preset: Some("campfire".into()),
        ..Default::default()
    });
    assert!(RenderPlugin::is_active(&VfxPlugin, &active));
}

#[cfg(all(feature = "render", not(target_arch = "wasm32")))]
#[test]
fn wgpu_all_vfx_pipelines_bind_groups_and_resize_validate() {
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
        extent: [64, 64],
        frame_bind_group_layout: &group0_layout,
    };

    let proj = project_with_vfx(VfxConfig {
        preset: Some("campfire".into()),
        instances: vec![VfxInstanceSpec::default()],
        ..Default::default()
    });
    let mut render_inst = VfxPlugin.create(&gpu, &proj).unwrap();
    assert_eq!(render_inst.report()["computePipelines"], 8);
    assert_eq!(render_inst.report()["renderPipelines"], 8);

    // Prepare against live VfxState and resize targets cleanly
    let init_ctx = InitCtx {
        project: &proj,
        config: &proj.game.plugin_configs["vfx"],
        seed: 7,
    };
    let sim_state = VfxPlugin.init(&init_ctx).unwrap();
    let frame = FrameView {
        screen: glam::Vec4::new(64.0, 64.0, 1.0 / 64.0, 1.0 / 64.0),
        ..Default::default()
    };
    render_inst.prepare(&gpu, Some(sim_state.as_ref()), &frame);
    render_inst.resize(&gpu, [128, 96]);
    assert_eq!(render_inst.report()["extent"], json!([128, 96]));

    // Exercise dynamic GPU buffer growth past legacy 2048 slots
    let big_proj = project_with_vfx(VfxConfig {
        enabled: true,
        effect: Some(json!({
            "schema": 1,
            "id": "gpu_4500",
            "seed": 1,
            "emitters": [
                {
                    "id": "sparks",
                    "capacity": 3500,
                    "spawn": { "rate": 0, "bursts": [{ "time": 0.0, "count": 3500 }] },
                    "init": { "life": 2.0, "width": 0.1 },
                    "render": [{ "type": "sprite", "softFadeDistance": 1.2 }]
                },
                {
                    "id": "trails",
                    "capacity": 1000,
                    "spawn": { "rate": 0, "bursts": [{ "time": 0.0, "count": 1000 }] },
                    "init": { "life": 2.0, "width": 0.08 },
                    "render": [{ "type": "ribbon", "softFadeDistance": 0.8 }]
                }
            ]
        })),
        instances: vec![VfxInstanceSpec::default()],
        ..Default::default()
    });
    let big_init = InitCtx {
        project: &big_proj,
        config: &big_proj.game.plugin_configs["vfx"],
        seed: 7,
    };
    let big_state = VfxPlugin.init(&big_init).unwrap();
    render_inst.prepare(&gpu, Some(big_state.as_ref()), &frame);
    assert!(
        render_inst.report()["slots"].as_u64().unwrap() >= 4500,
        "GPU slot capacity must grow dynamically for 4500-slot effects: {}",
        render_inst.report()
    );

    let err = wait(scope.pop());
    assert!(
        err.is_none(),
        "pe-vfx wgpu pipeline/bind-group validation failed: {err:?}"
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
