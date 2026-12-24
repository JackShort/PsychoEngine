#![deny(clippy::all)]
//! End-to-end integration tests verifying all 11 compiled Tier 1 Group A plugins
//! registered together inside `pe`:
//! `pe-ocean`, `pe-atmosphere`, `pe-vfx`, `pe-cloth`, `pe-fluids`, `pe-vegetation`,
//! `pe-audio`, `pe-animation`, `pe-vehicles`, `pe-destruction`, and `pe-crowds`.

use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU32, Ordering},
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let root = std::env::temp_dir().join(format!(
            "pe-group-a-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        Self(root.canonicalize().unwrap())
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn register_all_group_a() {
    pe_atmosphere::register_all();
    pe_ocean::register_all();
    pe_vfx::register_all();
    pe_animation::register_all();
    pe_cloth::register_all();
    pe_fluids::register_all();
    pe_vegetation::register_all();
    pe_audio::register_all();
    pe_vehicles::register_all();
    pe_destruction::register_all();
    pe_crowds::register_all();
}

const ALL_PLUGIN_IDS: [&str; 11] = [
    "ocean",
    "atmosphere",
    "vfx",
    "cloth",
    "fluids",
    "vegetation",
    "audio",
    "character-animation",
    "vehicles",
    "destruction",
    "crowds",
];

fn call(root: &Path, session: Option<&str>, op: &str, args: Option<Value>) -> Value {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_engine"));
    cmd.env("ENGINE_STATE", root.join("state"))
        .env_remove("ENGINE_SOCKET")
        .env_remove("ENGINE_SESSION");
    if let Some(sid) = session {
        cmd.args(["--session", sid]);
    }
    cmd.arg(op);
    if let Some(payload) = args {
        cmd.arg(payload.to_string());
    }
    let out = cmd.output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "{op} failed (status {:?})\nstdout: {stdout}\nstderr: {stderr}",
        out.status.code()
    );
    serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("{op} returned non-JSON: {e}\nstdout: {stdout}"))
}

#[test]
fn pe_api_registers_all_eleven_plugins_without_command_collisions() {
    let tmp = TempDir::new("api");

    let api = call(&tmp.0, None, "api", None);
    let commands = api["commands"].as_array().expect("commands array");

    let mut seen = HashSet::new();
    for cmd in commands {
        let name = cmd["name"].as_str().expect("command name");
        assert!(
            seen.insert(name.to_string()),
            "duplicate command registered in pe api: {name}"
        );
    }

    let required_ops = [
        "ocean.describe",
        "water.configure",
        "water.clear",
        "atmosphere.describe",
        "atmosphere.configure",
        "atmosphere.clear",
        "vfx.describe",
        "vfx.configure",
        "vfx.clear",
        "cloth.describe",
        "cloth.configure",
        "cloth.clear",
        "fluids.describe",
        "fluids.configure",
        "fluids.clear",
        "vegetation.describe",
        "vegetation.configure",
        "vegetation.clear",
        "audio.describe",
        "audio.configure",
        "audio.clear",
        "animation.describe",
        "animation.configure",
        "animation.clear",
        "vehicles.describe",
        "vehicles.configure",
        "vehicles.clear",
        "destruction.describe",
        "destruction.configure",
        "destruction.clear",
        "crowds.describe",
        "crowds.configure",
        "crowds.clear",
        "network.open",
        "network.services",
        "network.listen",
        "network.standby",
        "sequence.create",
        "film.direct",
        "film.plan",
        "film.render",
        "view.arm",
    ];
    for op in required_ops {
        assert!(
            seen.contains(op),
            "pe api missing compiled plugin command {op}"
        );
    }

    // Search surfaces compiled pe-cinema and pe-network commands end-to-end.
    for (query, want) in [
        ("timeline", "sequence.create"),
        ("projected prediction", "network.open"),
    ] {
        let res = call(&tmp.0, None, "search", Some(json!({"query": query, "limit": 20})));
        let names: Vec<&str> = res["matches"]
            .as_array()
            .expect("matches array")
            .iter()
            .filter_map(|m| m["name"].as_str())
            .collect();
        assert!(
            names.contains(&want),
            "pe search {query:?} missing {want:?}; got {names:?}"
        );
    }

    // Cinema schema & example enrichments propagate through pe describe.
    let film_direct = call(&tmp.0, None, "describe", Some(json!({"name": "film.direct"})));
    assert_eq!(
        film_direct["inputSchema"]["properties"]["samplingSeed"]["maximum"],
        json!(u32::MAX)
    );
    assert_eq!(film_direct["examples"][0]["action"], json!("still"));

    // Every plugin's sessionless `.describe` runs natively via Rust without Wasm.
    for op in [
        "ocean.describe",
        "atmosphere.describe",
        "vfx.describe",
        "cloth.describe",
        "fluids.describe",
        "vegetation.describe",
        "audio.describe",
        "animation.describe",
        "vehicles.describe",
        "destruction.describe",
        "crowds.describe",
    ] {
        let desc = call(&tmp.0, None, op, Some(json!({})));
        assert!(
            desc.is_object(),
            "{op} must return a JSON object; got {desc}"
        );
    }

    // Every plugin exposes at least one compiled `PluginComponent` in `schema.list`.
    let schemas = call(&tmp.0, None, "schema.list", Some(json!({})));
    let comps: Vec<&str> = schemas["components"]
        .as_array()
        .expect("components list")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    for (label, prefixes) in [
        ("ocean", &["ocean."][..]),
        ("atmosphere", &["atmosphere."][..]),
        ("vfx", &["vfx."][..]),
        ("cloth", &["cloth."][..]),
        ("fluids", &["fluids."][..]),
        ("vegetation", &["vegetation."][..]),
        ("audio", &["audio."][..]),
        ("character-animation", &["character-animation.", "animation."][..]),
        ("vehicles", &["vehicles."][..]),
        ("destruction", &["destruction."][..]),
        ("crowds", &["crowds."][..]),
    ] {
        assert!(
            comps
                .iter()
                .any(|c| prefixes.iter().any(|p| c.starts_with(p))),
            "schema.list missing any component for plugin {label}; got {comps:?}"
        );
    }
}

#[test]
fn all_eleven_plugins_topologically_order_and_stay_dormant_on_blank_project() {
    register_all_group_a();

    let reg = world::plugin::global_sim_registry();
    for id in ALL_PLUGIN_IDS {
        assert!(
            reg.get(id).is_some(),
            "global SimPlugin registry missing {id}"
        );
    }
    let order: Vec<&'static str> = reg.iter().map(|p| p.id()).collect();

    let pos = |id: &str| {
        order
            .iter()
            .position(|&x| x == id)
            .unwrap_or_else(|| panic!("{id} missing from topological order {order:?}"))
    };

    // Atmosphere precedes ocean and every weather consumer.
    for consumer in [
        "ocean",
        "audio",
        "cloth",
        "crowds",
        "destruction",
        "fluids",
        "vegetation",
        "vehicles",
        "vfx",
    ] {
        assert!(
            pos("atmosphere") < pos(consumer),
            "atmosphere must tick before {consumer}; order={order:?}"
        );
    }

    // Ocean precedes every water-field consumer.
    for consumer in [
        "audio",
        "crowds",
        "destruction",
        "fluids",
        "vegetation",
        "vehicles",
        "vfx",
    ] {
        assert!(
            pos("ocean") < pos(consumer),
            "ocean must tick before {consumer}; order={order:?}"
        );
    }

    // Character animation (`PoseProvider`) precedes cloth and crowds.
    for consumer in ["cloth", "crowds"] {
        assert!(
            pos("character-animation") < pos(consumer),
            "character-animation must tick before {consumer}; order={order:?}"
        );
    }

    // Dormancy invariant: a blank project allocates ZERO runtime plugin state across all 11 plugins.
    let dry = engine::project::template("blank").unwrap();
    let module = engine::project::compile(&dry).unwrap();
    let mut run = engine::project::run(&dry, &module, 1, world::PLAYER_NONE).unwrap();
    run.advance(4).unwrap();
    for id in ALL_PLUGIN_IDS {
        assert!(
            run.plugin_state(id).is_none(),
            "plugin {id} must remain dormant on a blank project"
        );
    }
}

#[test]
fn multi_plugin_coexecution_and_snapshot_restore_are_deterministic() {
    register_all_group_a();

    let mut project = engine::project::template("blank").unwrap();
    for id in ALL_PLUGIN_IDS {
        project.game.plugin_configs.insert(id.to_string(), json!({}));
    }
    engine::project::validate(&project).expect("default multi-plugin project must validate");

    let module = engine::project::compile(&project).unwrap();

    // Baseline uninterrupted 16-tick run with all 11 plugins active simultaneously.
    let mut baseline = engine::project::run(&project, &module, 42, world::PLAYER_NONE).unwrap();
    for id in ALL_PLUGIN_IDS {
        assert!(
            baseline.plugin_state(id).is_some(),
            "plugin {id} should be active when present in pluginConfigs"
        );
    }
    baseline.advance(16).unwrap();
    let baseline_digest = baseline.state.digest();

    // Split run: 8 ticks -> binary plugin snapshot + State checkpoint -> restore into fresh run -> 8 more ticks.
    let mut split = engine::project::run(&project, &module, 42, world::PLAYER_NONE).unwrap();
    split.advance(8).unwrap();
    let snaps = split
        .state
        .play
        .as_ref()
        .expect("play state")
        .native_states
        .snapshot_map();
    assert_eq!(
        snaps.len(),
        ALL_PLUGIN_IDS.len(),
        "expected binary snapshots for all 11 plugins"
    );
    for id in ALL_PLUGIN_IDS {
        assert!(
            snaps.get(id).is_some_and(|b| !b.is_empty()),
            "expected non-empty binary snapshot for plugin {id}"
        );
    }
    let checkpoint = split.state.clone();
    let checkpoint_digest = split.state.digest();

    let mut restored = engine::project::run(&project, &module, 42, world::PLAYER_NONE).unwrap();
    world::network_view::restore_verified_state(&mut restored, checkpoint, &checkpoint_digest)
        .unwrap();
    restored
        .state
        .play
        .as_mut()
        .expect("play state")
        .native_states
        .restore_from_snapshots(&snaps)
        .unwrap();
    restored.advance(8).unwrap();

    assert_eq!(
        restored.state.digest(),
        baseline_digest,
        "all-11-plugin snapshot/restore replay digest must match uninterrupted baseline bit-for-bit"
    );

    // What a run saved is enough to go on from, plugins included.
    let bytes = split.saved().unwrap();
    let mut resumed = engine::project::run(&project, &module, 42, world::PLAYER_NONE).unwrap();
    resumed.resume(&bytes).unwrap();
    assert_eq!(resumed.state.digest(), checkpoint_digest);
    resumed.advance(8).unwrap();
    assert_eq!(resumed.state.digest(), baseline_digest);

    // Deterministic Recording replay parity with all 11 plugins active.
    let recording = baseline.recording();
    let mut replayed = engine::project::run(&project, &module, 42, world::PLAYER_NONE).unwrap();
    replayed.restore(&recording).unwrap();
    assert_eq!(
        replayed.state.digest(),
        baseline_digest,
        "recording replay digest must match uninterrupted 16-tick baseline"
    );
}

/// A script asks for the water around a boat, on a coast whose ground differs from cell to cell.
#[test]
fn a_script_sees_the_same_sea_after_a_resume() {
    register_all_group_a();
    let source = r#"return { step(f) {
        const o = f.level?.stream?.origin.map(c => c * 16) || [0, 0, 0], boat = f.actors.boat?.translation
        const seen = !boat ? [] : [[0, 0], [3, 1], [-5, 0], [9, 6]].map(([x, z]) => f.plugin("ocean").surface({ point: [boat[0] + x, 0, boat[2] + z] }))
        return { state: { seen, o } }
    } }"#;
    for streamed in [false, true] {
        let mut p = engine::project::template("blank").unwrap();
        p.game.plugin_configs.insert("ocean".into(), json!({"spectral": {"level": 0, "wind": [9, 3], "fetch": 80000, "seed": 7}}));
        p.game.terrain = Some(serde_json::from_value(json!({"form": "flat", "water": "dry", "elevation": -3})).unwrap());
        p.scene.entities.push(serde_json::from_value(json!({"id": "boat", "name": "Boat", "components": {
            "Transform": {"translation": [0, -0.2, 0]}, "PluginData": {"ocean.Hull": {}},
            "Body": {"kind": "dynamic", "mass": 30000, "canSleep": false, "buoyancy": 0, "velocity": [7, 0, 0],
                "shape": {"type": "box", "halfExtents": [4, 1.5, 1.5]}}}})).unwrap());
        let play = p.game.play.get_or_insert_default();
        play.sdk = Some(serde_json::from_value(json!({"version": 1})).unwrap());
        if streamed {
            let shared: Vec<_> = p.scene.entities.iter().map(|e| e.id.clone()).collect();
            play.levels = Some(serde_json::from_value(json!({"version": 1, "initial": "start", "shared": shared, "references": ["boat"],
                "scenes": {"start": {}}, "cells": {"size": 16, "origins": {"start": [0, 0, 0]}, "focus": "boat",
                "terrain": {"segments": 8, "relief": 4, "ridges": 0}, "stream": {"extent": {"min": [-8, 0, -8], "max": [23, 0, 7]}, "recenter": 1}}})).unwrap());
        }
        p.scripts.insert(p.game.rules.clone(), source.into());
        engine::project::validate(&p).unwrap();
        let module = engine::project::compile(&p).unwrap();
        let open = || engine::project::run(&p, &module, 3, world::PLAYER_NONE).unwrap();
        let (mut run, mut saved, mut digests, mut moves) = (open(), vec![], vec![], vec![]);
        for tick in 0..600 {
            let before = run.frame_shift();
            run.step().unwrap();
            if run.frame_shift() != before {
                moves.push(tick);
            }
            saved.push(run.saved().unwrap());
            digests.push(run.state.digest());
        }
        assert_eq!(!moves.is_empty(), streamed, "{moves:?}");
        let last = moves.last().copied().unwrap_or(300);
        for from in [119, last - 1, last, last + 1, 479] {
            let mut resumed = open();
            resumed.resume(&saved[from]).unwrap();
            for (tick, digest) in digests.iter().enumerate().take(from + 5).skip(from + 1) {
                resumed.step().unwrap();
                assert_eq!(&resumed.state.digest(), digest, "streamed: {streamed}, tick {tick} after a resume at {from}");
            }
        }
    }
}

/// The bed of the sea is the same whichever cells are live, and in whichever layer the origin is.
#[test]
fn a_streamed_sea_keeps_its_bed() {
    register_all_group_a();
    let source = r#"return { step(f) {
        const o = f.level.stream.origin.map(c => c * 16), at = f.actors.courier?.translation, bed = []
        if (at) for (let i = 0; i < 24; i++) {
            const r = 4 + 2.4 * i, p = [at[0] + r * Math.cos(i * 2.4), -o[1], at[2] + r * Math.sin(i * 2.4)]
            const w = f.plugin("ocean").sample({ point: p })
            bed.push(w.wet ? w.height - w.waterDepth + o[1] : null)
        }
        return { state: { bed } }
    } }"#;
    let fly = |stream: Value| {
        let mut p = engine::project::template("blank").unwrap();
        p.game.plugin_configs.insert("ocean".into(), json!({"spectral": {"level": 0, "wind": [2, 0], "fetch": 2000, "seed": 7}}));
        p.game.terrain = Some(serde_json::from_value(json!({"form": "flat", "water": "dry", "elevation": -4})).unwrap());
        p.scene.entities.push(serde_json::from_value(json!({"id": "courier", "name": "Courier", "components": {
            "Transform": {"translation": [0, 2, 0]},
            "Body": {"sensor": true, "terrain": false, "gravityScale": 0, "linearDamping": 0, "canSleep": false,
                "velocity": [12, 6, 5], "shape": {"type": "sphere", "radius": 0.4}}}})).unwrap());
        let shared: Vec<_> = p.scene.entities.iter().map(|e| e.id.clone()).collect();
        let play = p.game.play.get_or_insert_default();
        play.sdk = Some(serde_json::from_value(json!({"version": 1})).unwrap());
        play.levels = Some(serde_json::from_value(json!({"version": 1, "initial": "start", "shared": shared, "references": ["courier"],
            "scenes": {"start": {}}, "cells": {"size": 16, "origins": {"start": [0, 0, 0]}, "focus": "courier",
            "terrain": {"segments": 8, "relief": 6, "ridges": 0}, "stream": stream}})).unwrap());
        p.scripts.insert(p.game.rules.clone(), source.into());
        engine::project::validate(&p).unwrap();
        let module = engine::project::compile(&p).unwrap();
        let mut run = engine::project::run(&p, &module, 3, world::PLAYER_NONE).unwrap();
        let mut beds = vec![];
        for _ in 0..480 {
            run.step().unwrap();
            beds.push(run.state.play.as_ref().unwrap().state["bed"].as_array().unwrap().clone());
        }
        (beds, run.frame_shift())
    };
    let extent = json!({"min": [-12, 0, -12], "max": [23, 0, 12]});
    let (near, shift) = fly(json!({"extent": extent}));
    let (wide, still) = fly(json!({"extent": extent, "load": 64, "recenter": 8}));
    assert!(still == [0.; 3] && shift.iter().all(|v| *v < 0.), "{shift:?}");
    let mut wet = 0;
    for (tick, (a, b)) in near.iter().zip(&wide).enumerate() {
        for (i, (a, b)) in a.iter().zip(b).enumerate() {
            // A wave decides whether a point at the waterline is wet.
            if let (Some(a), Some(b)) = (a.as_f64(), b.as_f64()) {
                assert!((a - b).abs() < 0.02, "tick {tick}, point {i}: the bed is at {a} and not at {b}");
                wet += 1;
            } else {
                let bed = a.as_f64().or(b.as_f64());
                assert!(bed.is_none_or(|v| v > -1.), "tick {tick}, point {i}: {a} {b}");
            }
        }
    }
    assert!(wet > 4000, "{wet}");
}

// Each `plugins/<id>/tests/cases.json` holds small scenes with the answers that the plugin must give.
// A game script makes the calls, so a case covers the whole way from a script to the plugin and back.
// Commands go out at the tick of the call. Queries read the state that the tick before left.
const CASE_SCRIPT: &str = r#"
return {
  step(f) {
    const plugin = f.plugin(ID)
    const answers = f.state.answers || {}
    for (const [key, value] of Object.entries(f.results)) answers[key] = value;
    CALLS.forEach((c, i) => {
      if (c.command && c.tick === f.tick) plugin.command("call" + i, c.method, c.args || {})
      if (!c.command && c.tick === f.tick) answers["call" + i] = plugin.query(c.method, c.args || {})
    })
    return { state: { answers } }
  }
}
"#;

fn case_project(id: &str, case: &Value, commands: &HashSet<&str>) -> world::Project {
    let mut p = engine::project::template("blank").unwrap();
    let config = case.get("config").cloned().unwrap_or(json!({}));
    p.game.plugin_configs.insert(id.to_string(), config);
    if let Some(terrain) = case.get("terrain") {
        p.game.terrain = Some(serde_json::from_value(terrain.clone()).unwrap());
    }
    p.scene.entities.retain(|e| e.components.camera.is_some());
    for e in case["entities"].as_array().into_iter().flatten() {
        let mut components = json!({"Transform": {
            "translation": e.get("at").cloned().unwrap_or(json!([0, 0, 0])),
            "rotation": e.get("rotation").cloned().unwrap_or(json!([0, 0, 0, 1])),
        }});
        if let Some(body) = e.get("body") {
            components["Body"] = body.clone();
        }
        let own = e["components"].as_object().unwrap();
        components["PluginData"] = own
            .iter()
            .map(|(k, v)| (format!("{id}.{k}"), v.clone()))
            .collect::<serde_json::Map<_, _>>()
            .into();
        p.scene.entities.push(
            serde_json::from_value(json!({"id": e["id"], "name": e["id"], "components": components}))
                .unwrap(),
        );
    }
    let calls: Vec<Value> = case["calls"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| {
            let mut c = c.clone();
            c["command"] = json!(commands.contains(c["method"].as_str().unwrap()));
            c
        })
        .collect();
    let script = CASE_SCRIPT
        .replace("ID", &json!(id).to_string())
        .replace("CALLS", &json!(calls).to_string());
    p.scripts.insert(p.game.rules.clone(), script);
    p
}

/// Every field that `want` names must be in `got`. Numbers may differ by rounding.
fn agrees(got: &Value, want: &Value) -> bool {
    match (got, want) {
        (Value::Object(g), Value::Object(w)) => {
            w.iter().all(|(k, w)| g.get(k).is_some_and(|g| agrees(g, w)))
        }
        (Value::Array(g), Value::Array(w)) => {
            g.len() == w.len() && g.iter().zip(w).all(|(g, w)| agrees(g, w))
        }
        (Value::Number(g), Value::Number(w)) => {
            (g.as_f64().unwrap() - w.as_f64().unwrap()).abs() <= 1e-4
        }
        _ => got == want,
    }
}

#[test]
fn recorded_cases_hold_in_the_compiled_plugins() {
    register_all_group_a();
    let reg = world::plugin::global_sim_registry();
    let plugins = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
    let mut wrong = vec![];
    for id in ALL_PLUGIN_IDS {
        let Ok(text) = fs::read_to_string(plugins.join(id).join("tests/cases.json")) else {
            continue;
        };
        let schema = reg.get(id).unwrap().script_schema();
        let commands: HashSet<&str> = schema
            .methods
            .iter()
            .filter(|m| m.mode == Some(world::plugin::ScriptMethodMode::Command))
            .map(|m| m.name)
            .collect();
        for row in serde_json::from_str::<Vec<Value>>(&text).unwrap() {
            let name = format!("{id}/{}", row["name"].as_str().unwrap());
            let case = &row["case"];
            let ticks = case["ticks"].as_u64().unwrap() as u32;
            let seed = case["seed"].as_u64().unwrap_or(1) as u32;
            let project = case_project(id, case, &commands);
            let module = engine::project::compile(&project).unwrap();
            let answers = engine::project::run(&project, &module, seed, world::PLAYER_NONE)
                .map_err(|e| e.to_string())
                .and_then(|mut run| {
                    run.advance(ticks + 1).map_err(|e| e.to_string())?;
                    Ok(run.state.play.as_ref().unwrap().state["answers"].clone())
                });
            let answers = match answers {
                Ok(answers) => answers,
                Err(e) => {
                    wrong.push(format!("{name}: {e}"));
                    continue;
                }
            };
            for (i, want) in row["expect"]["methods"].as_array().into_iter().flatten().enumerate() {
                let got = &answers[format!("call{i}")];
                let method = &case["calls"][i]["method"];
                if want.get("result").is_some_and(|want| !agrees(got, want)) || got.is_null() {
                    wrong.push(format!("{name}: {method} gave {got}, not {}", want["result"]));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
