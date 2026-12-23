//! Comprehensive tests for `qa.check` (static preflight audit) and `qa.playtest`
//! (deterministic multi-seed autonomous headless playtester).
use super::*;
use crate::service::{GRANTS, Service};
use std::cell::Cell;
use std::path::PathBuf;

struct QaLab {
    root: PathBuf,
    service: Service,
    session: String,
    keys: Cell<u32>,
}

impl Drop for QaLab {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl QaLab {
    fn new() -> Result<Self> {
        let root = std::env::temp_dir().join(store::token(
            &rusqlite::Connection::open_in_memory()?,
            "engine_qa",
        )?);
        std::fs::create_dir(&root)?;
        let root = root.canonicalize()?;
        let service = Service {
            actor: "qa_tester".into(),
            allowed: GRANTS
                .iter()
                .filter(|g| !matches!(**g, "acquire" | "native"))
                .map(|g| g.to_string())
                .collect(),
            scope: Some(root.clone()),
            state: root.join("state"),
            submitted_namespace: None,
        };
        let path = root.join("game");
        service.call(
            "project.create",
            json!({"path": path, "template": "blank", "id": "qalab", "requestKey": "create"}),
        )?;
        let opened = service.call(
            "session.open",
            json!({"project": path, "requestKey": "open"}),
        )?;
        Ok(Self {
            root,
            service,
            session: opened.text("session")?.to_string(),
            keys: Cell::new(0),
        })
    }

    fn call(&self, op: &str, mut a: Value) -> Result<Value> {
        a["session"] = json!(self.session);
        self.service.call(op, a)
    }

    fn put(&self, op: &str, mut a: Value) -> Result<Value> {
        self.keys.set(self.keys.get() + 1);
        a["requestKey"] = json!(format!("qk{}", self.keys.get()));
        self.call(op, a)
    }

    fn head(&self) -> Result<String> {
        Ok(self.call("session.attach", json!({}))?.text("revision")?.to_string())
    }

    /// Commit an arbitrary Project mutation directly into the branch so static audit tests
    /// can inject broken references that scene.patch's own validator would normally refuse.
    fn commit_raw(&self, edit: impl FnOnce(&mut world::Project)) -> Result<String> {
        let (db, s) = self.service.connect(&self.session)?;
        let base = s.head.clone();
        let mut p = store::read(&db.sql, &base)?;
        edit(&mut p);
        let bytes = serde_json::to_vec(&p)?;
        let tree = world::digest(&bytes);
        db.sql.execute(
            "insert or ignore into trees(digest,bytes) values(?,?)",
            params![tree, bytes],
        )?;
        let rev = store::token(&db.sql, "rev")?;
        db.sql.execute(
            "insert into revisions(id,tree,parent,merged,actor,message,created) values(?,?,?,null,?,?,?)",
            params![rev, tree, base, s.actor, "raw-test-fixture", store::now()],
        )?;
        db.sql.execute(
            "update branches set head=? where name=?",
            params![rev, s.branch],
        )?;
        Ok(rev)
    }
}

fn comparable_playtest(report: &Value) -> Value {
    let mut v = report.clone();
    v.as_object_mut()
        .unwrap()
        .retain(|k, _| !matches!(k.as_str(), "execution" | "receipt"));
    v
}

#[test]
fn qa_check_passes_clean_project_and_catches_broken_references() -> Result<()> {
    let lab = QaLab::new()?;
    let clean = lab.call("qa.check", json!({}))?;
    assert_eq!(clean["verdict"], "pass", "clean template should pass: {clean}");
    assert_eq!(clean["summary"]["errors"], 0);

    // Inject broken asset, clip, audio cue, script, behavior, and entity references.
    let broken_rev = lab.commit_raw(|p| {
        // 1. Model asset with only "idle" clip, plus entity requesting missing "dance" clip.
        p.assets.insert(
            "hero_rig".into(),
            serde_json::from_value(json!({
                "format": "model",
                "source": "hero.glb",
                "license": "Test",
                "digest": "stub",
                "settings": {"motion": {"idle": {"seconds": 1.0}}}
            }))
            .unwrap(),
        );
        p.scene.entities.push(
            serde_json::from_value(json!({
                "id": "hero",
                "name": "Hero",
                "parent": "ghost_parent",
                "components": {
                    "Transform": {"translation": [0, 0, 0]},
                    "Prop": {"kind": "mesh", "asset": "missing_mesh_asset"},
                    "Visual": {"kind": "model", "asset": "hero_rig", "clip": "dance"},
                    "Driver": {"bindings": {"brain": {"module": "missing_behavior", "params": {}, "state": {}}}}
                }
            }))
            .unwrap(),
        );
        // 2. Broken SDK behavior script reference + broken audio cue + script cue reference.
        let play = p.game.play.as_mut().unwrap();
        play.sdk = Some(
            serde_json::from_value(json!({
                "version": 1,
                "behaviors": {
                    "patrol": {"script": "missing_patrol_script", "hooks": ["onTick"]}
                }
            }))
            .unwrap(),
        );
        play.audio = json!({
            "cues": {
                "boom": {"file": "missing_wav_asset"}
            }
        });
        p.scripts.insert(
            "game".into(),
            "function step(f){ const n = f.tick; return { sounds: [
                { cue: 'phantom_cue' }, { cue: 'phantom-' + n }, { cue: `${n}-phantom` },
                { cue: 'bo' + n }, { cue: n + 'om' }, { cue: `b${n}m` }, { cue: 'bo' + 'om' },
            ] } }\nreturn { step }".into(),
        );
    })?;

    let report = lab.call("qa.check", json!({"revision": broken_rev}))?;
    assert_eq!(report["verdict"], "fail", "{report}");
    let issues = report["issues"].as_array().unwrap();
    let kinds: Vec<&str> = issues
        .iter()
        .filter_map(|i| i["kind"].as_str())
        .collect();
    assert!(kinds.contains(&"broken_entity_reference"), "missing entity ref: {issues:?}");
    assert!(kinds.contains(&"broken_asset_reference"), "missing asset ref: {issues:?}");
    assert!(kinds.contains(&"broken_clip_reference"), "missing clip ref: {issues:?}");
    assert!(kinds.contains(&"broken_audio_cue_reference"), "missing audio cue ref: {issues:?}");
    assert!(kinds.contains(&"broken_script_reference"), "missing script ref: {issues:?}");
    assert!(kinds.contains(&"broken_behavior_reference"), "missing behavior ref: {issues:?}");

    // A name built at run time is broken only when no declared cue can match it.
    let cues: Vec<&str> = issues
        .iter()
        .filter_map(|i| i["target"].as_str()?.strip_prefix("script/game/cue/"))
        .collect();
    assert_eq!(cues, ["*-phantom", "phantom-*", "phantom_cue"], "{issues:?}");

    // Every issue carries required structured fields.
    for issue in issues {
        assert!(matches!(issue["severity"].as_str(), Some("error" | "warning" | "info")));
        assert!(!issue["kind"].as_str().unwrap_or_default().is_empty());
        assert!(!issue["target"].as_str().unwrap_or_default().is_empty());
        assert!(!issue["message"].as_str().unwrap_or_default().is_empty());
        assert!(!issue["hint"].as_str().unwrap_or_default().is_empty());
    }
    // Deterministic across repeated runs.
    let again = lab.call("qa.check", json!({"revision": broken_rev}))?;
    assert_eq!(report, again);

    // Each script loads in its own role: a library is a record of functions or plain data, a
    // behavior a record of hooks, and only the game needs `step`.
    let scripts = |list: &[(&str, &str)]| -> Result<Vec<Value>> {
        let rev = lab.commit_raw(|p| {
            p.scripts.clear();
            for (id, source) in list {
                p.scripts.insert(id.to_string(), source.to_string());
            }
            p.game.rules = "game".into();
            p.scene.entities.retain(|e| e.id != "hero");
            p.assets.clear();
            let play = p.game.play.as_mut().unwrap();
            play.audio = Value::Null;
            play.sdk = Some(serde_json::from_value(json!({
                "version": 1,
                "libraries": {"rules": "rules_lib", "table": "table_lib"},
                "behaviors": {"patrol": {"script": "patrol", "hooks": ["onTick"]}}
            })).unwrap());
        })?;
        let report = lab.call("qa.check", json!({"revision": rev}))?;
        Ok(report["issues"].as_array().unwrap().iter().filter(|i| i["severity"] == "error").cloned().collect())
    };
    let good = [
        ("game", "const rules = useLibrary('rules')\nreturn {step(f) { return {state: {n: rules.next(1)}} }}"),
        ("rules_lib", "const table = useLibrary('table')\nreturn {next(n) { return table.values[n] }}"),
        ("table_lib", "return {\"values\": [1, 2, 3]}"),
        ("patrol", "const speed = 2\nreturn {onTick(c) { c.state.x = speed }}"),
        ("spare", "return {helper(n) { return n + 1 }}"),
    ];
    assert_eq!(scripts(&good)?, Vec::<Value>::new());
    for (id, source, expected) in [
        ("rules_lib", "return {next(n) { return n + }}", "failed to compile"),
        ("rules_lib", "const n = missing.value\nreturn {next() { return n }}", "missing"),
        ("patrol", "const hooks = {onTick(c) {}}", "returns nothing"),
        ("patrol", "return {onTick(c) { c.state.x = Date.now() }}", "scripts/patrol.psy:1:33 unsupported gameplay identifier Date"),
        ("spare", "return {helper(n) { return n + 1 }", "failed to compile"),
        ("spare", "return missing", "missing"),
        ("game", "return {tick(f) { return {} }}", "Provide step"),
    ] {
        let mut list = good;
        list.iter_mut().find(|s| s.0 == id).unwrap().1 = source;
        let issues = scripts(&list)?;
        let found = issues.iter().filter(|i| i["message"].as_str().unwrap().starts_with("Script ")).collect::<Vec<_>>();
        let target = format!("script/{id}");
        assert!(found.iter().any(|i| i["target"] == target.as_str() && i["message"].as_str().unwrap().contains(expected)), "{id}: {issues:?}");
        // Only the scripts that load the broken one while loading fail with it.
        assert!(found.iter().all(|i| i["target"] == target.as_str() || id == "rules_lib" && i["target"] == "script/game"), "{id}: {issues:?}");
    }
    Ok(())
}

#[test]
fn qa_check_catches_disconnected_nav_regions_and_unreachable_spawns() -> Result<()> {
    let lab = QaLab::new()?;
    let base = lab.head()?;
    // Void terrain + two separate floor islands separated by a wide gap + actor off the mesh.
    lab.put(
        "scene.patch",
        json!({
            "base": base,
            "ops": [
                {"op": "terrain.configure", "value": {"form": "void", "water": "dry"}},
                {"op": "create", "id": "island_a", "at": [-5, 0, 0], "components": {
                    "Body": {"kind": "static", "terrain": false, "shape": {"type": "box", "halfExtents": [2.0, 0.25, 2.0]}}
                }},
                {"op": "create", "id": "island_b", "at": [5, 0, 0], "components": {
                    "Body": {"kind": "static", "terrain": false, "shape": {"type": "box", "halfExtents": [2.0, 0.25, 2.0]}}
                }},
                {"op": "create", "id": "walker_ok", "at": [-5, 1.15, 0], "components": {
                    "Driver": {},
                    "Body": {"kind": "kinematic", "terrain": false, "shape": {"type": "capsule", "radius": 0.3, "halfHeight": 0.6}}
                }},
                {"op": "create", "id": "walker_void", "at": [0, 1.15, 0], "components": {
                    "Driver": {},
                    "Body": {"kind": "kinematic", "terrain": false, "shape": {"type": "capsule", "radius": 0.3, "halfHeight": 0.6}}
                }},
                {"op": "game.set", "field": "play.navigation", "value": {
                    "bounds": [-8, -4, 8, 4],
                    "cell": 0.5,
                    "profiles": {"walk": {"terrain": false}}
                }}
            ]
        }),
    )?;

    let report = lab.call("qa.check", json!({}))?;
    assert_eq!(report["verdict"], "fail", "{report}");
    let issues = report["issues"].as_array().unwrap();
    let has_disconnected = issues.iter().any(|i| i["kind"] == "disconnected_nav_region");
    let has_unreachable = issues
        .iter()
        .any(|i| i["kind"] == "unreachable_spawn" && i["target"] == "entity/walker_void");
    assert!(has_disconnected, "expected disconnected_nav_region: {issues:?}");
    assert!(has_unreachable, "expected unreachable_spawn for walker_void: {issues:?}");
    Ok(())
}

#[test]
fn qa_check_catches_dead_ui_unfocusable_nodes_and_unmapped_controls() -> Result<()> {
    let lab = QaLab::new()?;
    let base = lab.head()?;
    let dead_jsx = r#"
function view(u) {
  return <screen id="root">
    <button id="play_btn" onPress="start">Play</button>
    <button id="dead_noop" onPress="unhandled_action">Broken</button>
    <button id="dead_no_handler">NoHandler</button>
    <button id="unfocusable_btn" onPress="start" tabIndex={-1}>HiddenTab</button>
  </screen>
}
function handle(e) {
  if (e.action === "start") command("start")
}
"#;
    let css = "screen { align-items: center; justify-content: center; gap: 12px } button { padding: 12px 20px; background: #223344; color: #ffffff }";
    lab.put(
        "scene.patch",
        json!({
            "base": base,
            "ops": [
                {"op": "game.set", "field": "play.controls", "value": {
                    "move": false,
                    "actions": [{"id": "orphan_action", "key": [], "button": null}]
                }},
                {"op": "script.set", "id": "game", "source": "function step(f){ const v = f.pressed.undeclared_jump ? 1 : 0; return { state: { v } } }\nreturn { step }"}
            ]
        }),
    )?;
    lab.commit_raw(|p| {
        p.ui = json!({"version": 1, "jsx": dead_jsx, "css": css});
    })?;

    let report = lab.call("qa.check", json!({}))?;
    assert_eq!(report["verdict"], "fail", "{report}");
    let issues = report["issues"].as_array().unwrap();
    assert!(
        issues.iter().any(|i| i["kind"] == "unmapped_control_action" && i["target"].as_str().unwrap_or("").contains("orphan_action")),
        "expected unmapped_control_action for orphan_action: {issues:?}"
    );
    assert!(
        issues.iter().any(|i| i["kind"] == "unmapped_control_action" && i["target"].as_str().unwrap_or("").contains("undeclared_jump")),
        "expected unmapped_control_action for undeclared_jump: {issues:?}"
    );
    assert!(
        issues.iter().any(|i| i["kind"] == "dead_ui_control" && i["target"].as_str().unwrap_or("").contains("dead_noop")),
        "expected dead_ui_control for dead_noop: {issues:?}"
    );
    assert!(
        issues.iter().any(|i| i["kind"] == "dead_ui_control" && i["target"].as_str().unwrap_or("").contains("dead_no_handler")),
        "expected dead_ui_control for dead_no_handler: {issues:?}"
    );
    assert!(
        issues.iter().any(|i| i["kind"] == "unfocusable_ui_node" && i["target"].as_str().unwrap_or("").contains("unfocusable_btn")),
        "expected unfocusable_ui_node for unfocusable_btn: {issues:?}"
    );
    Ok(())
}

#[test]
fn qa_playtest_detects_soft_locks_and_reproducer_replays_exact_tick() -> Result<()> {
    let lab = QaLab::new()?;
    let base = lab.head()?;
    // Actor moves until tick 15, then freezes forever regardless of inputs (classic soft-lock).
    let softlock_script = r#"
function step(f) {
  const s = Object.assign({ pos: 0 }, f.state)
  if (f.tick <= 15) {
    s.pos = s.pos + 1
  }
  return { state: s, actors: { hero: { translation: [s.pos * 0.2, 0, 0] } } }
}
return { step }
"#;
    lab.put(
        "scene.patch",
        json!({
            "base": base,
            "ops": [
                {"op": "game.set", "field": "play", "value": {"state": {"pos": 0}, "controls": {"move": true}}},
                {"op": "create", "id": "hero", "at": [0, 0, 0], "components": {"Driver": {}}},
                {"op": "script.set", "id": "game", "source": softlock_script}
            ]
        }),
    )?;
    lab.commit_raw(|p| {
        p.ui = Value::Null;
    })?;

    let report = lab.put(
        "qa.playtest",
        json!({
            "seeds": [11, 22],
            "ticks": 80,
            "stagnationWindow": 20,
            "actionEvery": 10,
            "workers": 2,
            "persist": true
        }),
    )?;
    assert_eq!(report["verdict"], "fail", "{report}");
    let findings = report["findings"].as_array().unwrap();
    let soft = findings
        .iter()
        .find(|f| f["kind"] == "soft_lock")
        .expect("expected soft_lock finding");
    // Last progress at tick 15 -> 20 stagnant ticks hits tick 35.
    assert_eq!(soft["tick"], 35, "{soft}");
    assert_eq!(soft["reproducer"]["verified"], true);
    assert_eq!(soft["reproducer"]["failureTick"], 35);
    assert_eq!(soft["reproducer"]["trimmedInputs"], 0);
    // Persisted run handle exists and is inspectable.
    let persisted_run = soft["reproducer"]["run"].as_str().expect("expected persisted run handle");
    let insp = lab.call("run.inspect", json!({"run": persisted_run}))?;
    assert_eq!(insp["tick"], 35);
    Ok(())
}

#[test]
fn qa_playtest_detects_script_fault_minimizes_ledger_and_replays_exact_tick() -> Result<()> {
    let lab = QaLab::new()?;
    let base = lab.head()?;
    // Script faults ONLY when the `explode` action is pressed after tick 10.
    let fault_script = r#"
function step(f) {
  const s = Object.assign({ x: 0, armed: false }, f.state)
  s.x = s.x + (f.input.moveX || 0) * 0.5 + 0.01
  if (f.tick >= 10) s.armed = true
  if (s.armed && f.pressed.explode) {
    throw new Error("triggered_kaboom")
  }
  return { state: s, actors: { pawn: { translation: [s.x, 0, 0] } } }
}
return { step }
"#;
    lab.put(
        "scene.patch",
        json!({
            "base": base,
            "ops": [
                {"op": "game.set", "field": "play", "value": {
                    "state": {"x": 0, "armed": false},
                    "controls": {"move": true, "actions": [{"id": "explode", "key": "Space"}]}
                }},
                {"op": "create", "id": "pawn", "at": [0, 0, 0], "components": {"Driver": {}}},
                {"op": "script.set", "id": "game", "source": fault_script}
            ]
        }),
    )?;
    lab.commit_raw(|p| {
        p.ui = Value::Null;
    })?;

    let report = lab.put(
        "qa.playtest",
        json!({
            "seeds": [5, 6, 7, 8],
            "ticks": 120,
            "stagnationWindow": 0,
            "actionEvery": 8,
            "workers": 1,
            "minimize": true
        }),
    )?;
    assert_eq!(report["verdict"], "fail", "{report}");
    let fault = report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["kind"] == "script_fault")
        .expect("expected script_fault finding");
    assert!(fault["message"].as_str().unwrap().contains("triggered_kaboom"));
    let repro = &fault["reproducer"];
    assert_eq!(repro["verified"], true);
    let fail_tick = repro["failureTick"].as_u64().unwrap() as u32;
    let last_valid = repro["lastValidTick"].as_u64().unwrap() as u32;
    assert_eq!(fail_tick, last_valid + 1);
    assert!(
        repro["trimmedInputs"].as_u64().unwrap() <= repro["originalInputs"].as_u64().unwrap(),
        "trimmed inputs should be <= original: {repro}"
    );
    assert!(
        repro["trimmedInputs"].as_u64().unwrap() >= 1,
        "fault requires at least the explode input: {repro}"
    );

    // Independently replay the reproducer via run.start + run.input + run.step and verify exact failure tick!
    let run = lab
        .put(
            "run.start",
            json!({"seed": repro["seed"], "seat": repro["seat"]}),
        )?
        .text("run")?
        .to_string();
    for cmd in repro["inputs"].as_array().unwrap() {
        lab.put(
            "run.input",
            json!({"run": run, "expectedTick": 0, "command": cmd}),
        )?;
    }
    let stepped = lab.put(
        "run.step",
        json!({"run": run, "expectedTick": 0, "ticks": fail_tick}),
    )?;
    assert_eq!(stepped["tick"], last_valid, "must stop right before failing tick: {stepped}");
    assert_eq!(stepped["failure"]["lastValidTick"], last_valid);
    assert!(
        stepped["failure"]["message"]
            .as_str()
            .unwrap()
            .contains("triggered_kaboom"),
        "{stepped}"
    );

    // Byte-identical reports across 1, 2, 4, and 8 workers!
    let one = lab.put(
        "qa.playtest",
        json!({"seeds": [5, 6, 7, 8], "ticks": 120, "stagnationWindow": 0, "actionEvery": 8, "workers": 1}),
    )?;
    for w in [2u32, 4, 8] {
        let many = lab.put(
            "qa.playtest",
            json!({"seeds": [5, 6, 7, 8], "ticks": 120, "stagnationWindow": 0, "actionEvery": 8, "workers": w}),
        )?;
        assert_eq!(
            serde_json::to_string(&comparable_playtest(&one))?,
            serde_json::to_string(&comparable_playtest(&many))?,
            "report must be byte-identical for 1 vs {w} workers"
        );
    }

    // Background job mode produces the exact same findings (except mode="job").
    let queued = lab.put(
        "qa.playtest",
        json!({"seeds": [5, 6, 7, 8], "ticks": 120, "stagnationWindow": 0, "actionEvery": 8, "workers": 2, "background": true}),
    )?;
    assert_eq!(queued["mode"], "job");
    let waited = lab.call("job.wait", json!({"job": queued["id"], "timeoutMs": 30000}))?;
    assert_eq!(waited["state"], "succeeded", "{waited}");
    let mut inline_cmp = comparable_playtest(&one);
    let mut job_cmp = comparable_playtest(&waited["result"]);
    inline_cmp["mode"] = json!("normalized");
    job_cmp["mode"] = json!("normalized");
    assert_eq!(inline_cmp, job_cmp);
    Ok(())
}

#[test]
fn qa_playtest_detects_dead_ui_and_audio_issues() -> Result<()> {
    let lab = QaLab::new()?;
    let base = lab.head()?;
    let jsx = r#"
function view(u) {
  if (u.game.phase === "menu") {
    return <screen id="menu">
      <button id="begin" onPress="start">Play</button>
      <button id="dead_btn" onPress="do_nothing">Dead</button>
    </screen>
  }
  return <screen id="hud"><text id="lbl">Playing</text></screen>
}
function handle(e) {
  if (e.action === "start") command("start")
}
"#;
    let css = "screen { align-items: center; justify-content: center; gap: 10px } button { padding: 12px; background: #223344; color: #ffffff }";
    let script = r#"
function step(f) {
  const s = Object.assign({ n: 0 }, f.state)
  s.n += 1
  const sounds = []
  if (f.tick === 3) sounds.push({ cue: "ghost_undeclared_cue" })
  if (f.tick === 6) {
    // Exceed voice limit of 2 simultaneous voices.
    sounds.push({ cue: "ping_bell" }, { cue: "ping_bell" }, { cue: "ping_bell" }, { cue: "ping_bell" })
  }
  return { state: s, sounds }
}
return { step }
"#;
    lab.put(
        "scene.patch",
        json!({
            "base": base,
            "ops": [
                {"op": "game.set", "field": "play", "value": {
                    "state": {"n": 0},
                    "controls": {"move": false},
                    "audio": {
                        "graphMix": {"voices": 2},
                        "graphs": {
                            "ping_bell": {
                                "duration": 0.5,
                                "bus": "effects",
                                "nodes": [{"id": "o", "type": "oscillator", "hz": 440}]
                            },
                            "never_played_cue": {
                                "duration": 0.3,
                                "bus": "effects",
                                "nodes": [{"id": "o", "type": "oscillator", "hz": 330}]
                            }
                        }
                    }
                }},
                {"op": "script.set", "id": "game", "source": script}
            ]
        }),
    )?;
    lab.commit_raw(|p| {
        p.ui = json!({"version": 1, "jsx": jsx, "css": css});
    })?;

    let report = lab.put(
        "qa.playtest",
        json!({
            "seeds": [1, 2],
            "ticks": 25,
            "stagnationWindow": 0,
            "workers": 2
        }),
    )?;
    assert_eq!(report["verdict"], "fail", "{report}");
    let findings = report["findings"].as_array().unwrap();
    let has = |k: &str| findings.iter().any(|f| f["kind"] == k);
    assert!(has("dead_ui_control"), "expected dead_ui_control: {findings:?}");
    assert!(has("audio_invalid_trigger"), "expected audio_invalid_trigger: {findings:?}");
    assert!(has("audio_voice_overflow"), "expected audio_voice_overflow: {findings:?}");
    assert!(has("audio_unused_cue"), "expected audio_unused_cue: {findings:?}");

    // Verify exact ticks for audio findings and verified reproducers.
    let invalid = findings.iter().find(|f| f["kind"] == "audio_invalid_trigger").unwrap();
    assert_eq!(invalid["tick"], 3);
    assert_eq!(invalid["reproducer"]["verified"], true);
    let overflow = findings.iter().find(|f| f["kind"] == "audio_voice_overflow").unwrap();
    assert_eq!(overflow["tick"], 6);
    assert_eq!(overflow["reproducer"]["verified"], true);
    let dead = findings.iter().find(|f| f["kind"] == "dead_ui_control").unwrap();
    assert_eq!(dead["reproducer"]["verified"], true);

    // Check MCP toolset discovery includes the `qa` domain.
    let toolsets = lab.call("toolset.list", json!({}))?;
    let domains = toolsets["domains"].as_array().unwrap();
    let qa_domain = domains
        .iter()
        .find(|d| d["domain"] == "qa")
        .expect("qa domain missing from toolset.list");
    assert_eq!(qa_domain["count"], 2);
    Ok(())
}
