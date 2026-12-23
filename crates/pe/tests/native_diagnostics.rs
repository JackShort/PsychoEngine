#![deny(clippy::all)]
//! End-to-end integration tests for 100% native multi-pass diagnostic buffers
//! (`render.capture { passes: [...] }` and `view.diagnose`) via the warm
//! headless `psychoengine-player --preview-worker`, plus clean `measureDraw` /
//! `extensionQueries` rejection.

use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::atomic::{AtomicU32, Ordering},
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let root = std::env::temp_dir().join(format!(
            "pe-native-diag-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        Self(engine::project::canonical(&root).unwrap())
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Close the warm preview worker even if an assertion fails mid-test.
struct SessionGuard {
    state_root: PathBuf,
    player_bin: PathBuf,
    session: String,
}

impl Drop for SessionGuard {
    fn drop(&mut self) {
        let _ = pe_cmd(&self.state_root, &self.player_bin, Some(&self.session))
            .arg("render.close")
            .arg("{}")
            .output();
    }
}

fn engine_root() -> PathBuf {
    engine::project::canonical(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

/// Locate the freshly built `psychoengine-player` binary beside the test target
/// directory (works with custom `CARGO_TARGET_DIR`) or via `engine::desktop::local()`.
fn player_bin() -> PathBuf {
    if let Ok(explicit) = std::env::var("PSYCHOENGINE_PLAYER_BIN")
        && !explicit.is_empty()
    {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            return p;
        }
    }
    let name = if cfg!(windows) {
        "psychoengine-player.exe"
    } else {
        "psychoengine-player"
    };
    if let Ok(exe) = std::env::current_exe()
        && let Some(target_profile_dir) = exe.parent().and_then(Path::parent)
    {
        let candidate = target_profile_dir.join(name);
        if candidate.is_file() {
            return candidate;
        }
    }
    engine::desktop::local().expect(
        "psychoengine-player binary not found; build it with `cargo build -p desktop --bin psychoengine-player`",
    )
}

fn pe_cmd(state_root: &Path, player: &Path, session: Option<&str>) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_engine"));
    cmd.env("ENGINE_HOME", engine_root())
        .env("ENGINE_STATE", state_root.join("state"))
        .env("PSYCHOENGINE_PLAYER_BIN", player)
        .env_remove("ENGINE_SOCKET")
        .env_remove("ENGINE_SESSION")
        .env_remove("PSYCHOENGINE_PREVIEW_BACKEND");
    if let Some(sid) = session {
        cmd.args(["--session", sid]);
    }
    cmd
}

fn call_raw(state_root: &Path, player: &Path, session: Option<&str>, op: &str, args: Value) -> Output {
    pe_cmd(state_root, player, session)
        .arg(op)
        .arg(args.to_string())
        .output()
        .unwrap()
}

fn call_ok(state_root: &Path, player: &Path, session: Option<&str>, op: &str, args: Value) -> Value {
    let out = call_raw(state_root, player, session, op, args);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "pe {op} failed (status {:?})\nstdout: {stdout}\nstderr: {stderr}",
        out.status.code()
    );
    serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("pe {op} returned non-JSON: {e}\nstdout: {stdout}"))
}

fn call_err(state_root: &Path, player: &Path, session: Option<&str>, op: &str, args: Value) -> String {
    let out = call_raw(state_root, player, session, op, args);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success(),
        "expected pe {op} to fail, but succeeded\nstdout: {stdout}\nstderr: {stderr}"
    );
    format!("{stdout}\n{stderr}")
}

/// Create a blank project with a centered visible `pillar` entity (Prop + Visual)
/// and open a full-grant session ready for native diagnostic captures.
fn create_diagnostic_scene(tmp: &TempDir, player: &Path) -> (PathBuf, String, String, SessionGuard) {
    let project_dir = tmp.0.join("proj");
    call_ok(
        &tmp.0,
        player,
        None,
        "project.create",
        json!({
            "path": project_dir,
            "template": "blank",
            "id": "diag-demo",
            "name": "Diag Demo",
            "requestKey": "create-proj"
        }),
    );
    let opened = call_ok(
        &tmp.0,
        player,
        None,
        "session.open",
        json!({
            "project": project_dir,
            "branch": "main",
            "capabilities": ["read", "stage", "commit", "execute"],
            "requestKey": "open-sess"
        }),
    );
    let session = opened["session"].as_str().unwrap().to_string();
    let rev0 = opened["revision"].as_str().unwrap().to_string();
    let guard = SessionGuard {
        state_root: tmp.0.clone(),
        player_bin: player.to_path_buf(),
        session: session.clone(),
    };

    // Add a large centered static Prop (`pillar`) and a companion Visual (`marker`)
    // directly in front of the opening camera ([0, 8, 16] -> [0, 1, 0]).
    let patched = call_ok(
        &tmp.0,
        player,
        Some(&session),
        "scene.patch",
        json!({
            "base": rev0,
            "requestKey": "add-entities",
            "ops": [
                {
                    "op": "create",
                    "id": "pillar",
                    "name": "Pillar",
                    "components": {
                        "Transform": {"translation": [0.0, 1.5, 0.0]},
                        "Prop": {
                            "kind": "box",
                            "tint": "#d45533",
                            "roughness": 0.55,
                            "metallic": 0.1,
                            "castsShadow": true,
                            "size": [3.5, 3.0, 3.5],
                            "variant": 0
                        }
                    }
                },
                {
                    "op": "create",
                    "id": "marker",
                    "name": "Marker",
                    "components": {
                        "Transform": {"translation": [4.5, 1.2, 2.0]},
                        "Visual": {
                            "kind": "box",
                            "size": [2.2, 2.2, 2.2],
                            "color": "#3388cc",
                            "roughness": 0.4
                        }
                    }
                }
            ]
        }),
    );
    let rev1 = patched["revision"].as_str().unwrap().to_string();
    (project_dir, session, rev1, guard)
}

#[test]
fn native_multipass_capture_and_export_without_browser_or_build_create() {
    let tmp = TempDir::new("capture-passes");
    let player = player_bin();
    let (project_dir, session, _rev, _guard) = create_diagnostic_scene(&tmp, &player);

    // Confirm ZERO sealed web builds exist before capture.
    let builds_before = call_ok(&tmp.0, &player, Some(&session), "build.list", json!({}));
    assert_eq!(builds_before["builds"].as_array().unwrap().len(), 0);

    // 1. Multi-pass render.capture with backend: "native" and NO build argument.
    let cap = call_ok(
        &tmp.0,
        &player,
        Some(&session),
        "render.capture",
        json!({
            "requestKey": "mp-cap-1",
            "backend": "native",
            "resolution": [320, 180],
            "warmup": 2,
            "passes": ["beauty", "normals", "depth", "albedo", "objectIds", "cost"]
        }),
    );

    assert_eq!(cap["backend"], "native", "expected native backend: {cap}");
    assert_eq!(cap["runner"], "native", "expected native runner: {cap}");
    assert!(
        cap["build"].as_str().is_some_and(|b| b.starts_with("stage-")),
        "expected fast native preview stage build ID, got {}",
        cap["build"]
    );
    assert_eq!(cap["unavailable"], json!([]));
    assert!(cap["image"]["id"].is_string());
    assert!(cap["manifest"].is_string());

    for pass in ["beauty", "normals", "depth", "albedo", "objectIds", "cost"] {
        assert!(
            cap["captures"][pass].as_str().is_some_and(|id| id.starts_with("ev_")),
            "missing capture PNG handle for {pass}: {}",
            cap["captures"]
        );
    }
    for buf in ["sight", "normals", "depth", "albedo", "objectIds", "cost"] {
        assert!(
            cap["buffers"][buf].as_str().is_some_and(|id| id.starts_with("ev_")),
            "missing raw buffer handle for {buf}: {}",
            cap["buffers"]
        );
    }

    // Confirm ZERO `build.create` sealed builds were created!
    let builds_after = call_ok(&tmp.0, &player, Some(&session), "build.list", json!({}));
    assert_eq!(
        builds_after["builds"].as_array().unwrap().len(),
        0,
        "native multi-pass render.capture must NOT invoke build.create"
    );

    // 2. render.export writes valid PNGs + sight.bin + raw .bin files + frame.json.
    let exported = call_ok(
        &tmp.0,
        &player,
        Some(&session),
        "render.export",
        json!({
            "manifest": cap["manifest"],
            "path": "./native-diag-export",
            "requestKey": "mp-export-1"
        }),
    );
    let export_dir = PathBuf::from(exported["path"].as_str().unwrap());
    assert!(export_dir.starts_with(project_dir.join(".engine/captures")));
    assert!(export_dir.join("frame.json").is_file());

    for png_name in [
        "beauty.png",
        "normals.png",
        "depth.png",
        "albedo.png",
        "objectIds.png",
        "cost.png",
    ] {
        let p = export_dir.join(png_name);
        let bytes = fs::read(&p).unwrap_or_else(|e| panic!("missing {png_name}: {e}"));
        let img = engine::image::Image::decode(&bytes)
            .unwrap_or_else(|e| panic!("invalid PNG {png_name}: {e}"));
        assert_eq!((img.w, img.h), (320, 180), "wrong dimensions for {png_name}");
    }

    for bin_name in ["sight.bin", "normals.bin", "albedo.bin", "cost.bin"] {
        let p = export_dir.join(bin_name);
        let bytes = fs::read(&p).unwrap_or_else(|e| panic!("missing {bin_name}: {e}"));
        assert!(!bytes.is_empty(), "empty buffer {bin_name}");
    }

    // Cleanly close the warm worker.
    let closed = call_ok(&tmp.0, &player, Some(&session), "render.close", json!({}));
    assert_eq!(closed["closed"], true);
}

#[test]
fn native_view_diagnose_isolation_warm_reuse_and_downstream_inspection_tools() {
    let tmp = TempDir::new("view-diagnose");
    let player = player_bin();
    let (_project_dir, session, rev, _guard) = create_diagnostic_scene(&tmp, &player);

    // 1. Cold native view.diagnose with entity isolation & bounds overlay (no explicit build).
    let d1 = call_ok(
        &tmp.0,
        &player,
        Some(&session),
        "view.diagnose",
        json!({
            "requestKey": "diag-cold-1",
            "backend": "native",
            "width": 320,
            "height": 180,
            "warmup": 2,
            "entity": "pillar",
            "isolate": true,
            "passes": ["color", "ids", "depth", "normals", "albedo", "material", "cost"],
            "overlays": ["bounds"]
        }),
    );

    assert_eq!(d1["verdict"], "pass", "view.diagnose failed: {d1}");
    assert_eq!(d1["runner"], "native");
    assert_eq!(d1["backend"], "native");
    assert_eq!(d1["reloaded"], "full");
    assert_eq!(d1["warm"], false);
    assert!(d1["build"].as_str().is_some_and(|b| b.starts_with("stage-")));
    assert_eq!(d1["subject"]["entity"], "pillar");

    // Verify all 7 read-only probe invariance checks are strictly true.
    let unchanged = d1["unchanged"].as_object().expect("unchanged map");
    for key in [
        "sameTick",
        "digest",
        "recording",
        "gameCamera",
        "sceneCameras",
        "sameLevel",
        "presentation",
    ] {
        assert_eq!(
            unchanged.get(key),
            Some(&json!(true)),
            "probe invariant {key} failed: {unchanged:?}"
        );
    }

    // Verify visibility measurement found the centered pillar.
    assert_eq!(d1["visibility"]["available"], true, "visibility: {}", d1["visibility"]);
    assert!(
        d1["visibility"]["projected"].as_u64().unwrap_or(0) > 100,
        "expected pillar to cover >100 pixels: {}",
        d1["visibility"]
    );
    assert!(
        d1["visibility"]["visibleFraction"].as_f64().unwrap_or(0.0) > 0.5,
        "expected pillar mostly visible: {}",
        d1["visibility"]
    );

    let evidence_id = d1["evidence"].as_str().unwrap();
    let sight_id = d1["buffers"]["context"]["sight"].as_str().unwrap();
    let normals_id = d1["buffers"]["context"]["normals"].as_str().unwrap();
    let presented_id = d1["captures"]["presented"].as_str().unwrap();
    let ctx_color_id = d1["captures"]["context-color"].as_str().unwrap();
    let iso_color_id = d1["captures"]["isolated-color"].as_str().unwrap();

    // 2. view.buffer on retained sight and normals buffers.
    let sight_buf = call_ok(
        &tmp.0,
        &player,
        Some(&session),
        "view.buffer",
        json!({
            "artifact": sight_id,
            "selection": "subject",
            "samples": true,
            "limit": 8
        }),
    );
    assert_eq!(sight_buf["buffer"], "sight");
    assert_eq!(sight_buf["dimensions"], json!([320, 180]));
    assert!(sight_buf["selected"].as_u64().unwrap_or(0) > 100);
    assert!(!sight_buf["rows"].as_array().unwrap().is_empty());

    let normals_buf = call_ok(
        &tmp.0,
        &player,
        Some(&session),
        "view.buffer",
        json!({
            "artifact": normals_id,
            "selection": "covered"
        }),
    );
    assert_eq!(normals_buf["buffer"], "normals");
    assert!(normals_buf["selected"].as_u64().unwrap_or(0) > 100);

    // 3. view.records across labels, draws, coverage, conditions.
    for table in ["labels", "draws", "coverage", "conditions"] {
        let rec = call_ok(
            &tmp.0,
            &player,
            Some(&session),
            "view.records",
            json!({
                "evidence": evidence_id,
                "table": table
            }),
        );
        assert_eq!(rec["table"], table);
        assert!(
            !rec["rows"].as_array().unwrap().is_empty(),
            "expected non-empty rows for table {table}: {rec}"
        );
        if table == "conditions" {
            let cond = &rec["rows"][0];
            assert!(cond["browser"].as_str().is_some_and(|s| s.starts_with("native-wgpu/")));
            assert!(cond["module"].as_str().is_some_and(|s| s.len() == 64));
            assert!(cond["platform"].as_str().is_some_and(|s| !s.is_empty()));
            assert!(cond["adapter"].is_object());
        }
    }

    // 4. view.compare between paired context-color and isolated-color confirms
    //    deterministic non-null condition metadata (conditionsMatch: true).
    let cmp = call_ok(
        &tmp.0,
        &player,
        Some(&session),
        "view.compare",
        json!({
            "left": ctx_color_id,
            "right": iso_color_id
        }),
    );
    assert_eq!(
        cmp["conditionsMatch"], true,
        "paired context/isolated native captures must match all conditions: {cmp}"
    );
    assert_eq!(cmp["scopes"]["paired"], true);

    // 5. view.sheet assembles a valid review PNG from native diagnostic captures.
    let sheet = call_ok(
        &tmp.0,
        &player,
        Some(&session),
        "view.sheet",
        json!({
            "requestKey": "diag-sheet-1",
            "columns": 3,
            "tileWidth": 256,
            "tiles": [
                {"artifact": presented_id, "label": "Presented"},
                {"artifact": ctx_color_id, "label": "Context"},
                {"artifact": iso_color_id, "label": "Isolated"}
            ]
        }),
    );
    assert!(sheet["image"].as_str().is_some_and(|id| id.starts_with("ev_")));
    assert!(sheet["width"].as_u64().unwrap() > 256);

    // 6. Warm second view.diagnose on the exact same session & revision reuses
    //    the hot Renderer (reloaded: "none", warm: true — zero GPU pipeline rebuilds!).
    let d2 = call_ok(
        &tmp.0,
        &player,
        Some(&session),
        "view.diagnose",
        json!({
            "requestKey": "diag-warm-2",
            "backend": "native",
            "width": 320,
            "height": 180,
            "warmup": 2,
            "entity": "marker",
            "isolate": true,
            "passes": ["color", "ids", "depth"],
            "overlays": ["bounds"]
        }),
    );
    assert_eq!(d2["verdict"], "pass", "warm view.diagnose failed: {d2}");
    assert_eq!(d2["runner"], "native");
    assert_eq!(d2["warm"], true, "expected warm worker reuse: {d2}");
    assert_eq!(
        d2["reloaded"], "none",
        "identical scene on warm worker must report reloaded=none: {d2}"
    );
    assert_eq!(d2["subject"]["entity"], "marker");
    assert_eq!(d2["visibility"]["available"], true);

    // 7. Dynamic environment-only edit reloads only Game (reloaded: "game"),
    //    still keeping GPU device & compiled WGSL pipelines hot!
    let exposure_edit = call_ok(
        &tmp.0,
        &player,
        Some(&session),
        "scene.patch",
        json!({
            "base": rev,
            "requestKey": "tweak-exposure",
            "ops": [
                {"op": "game.set", "field": "environment.exposure", "value": 1.35}
            ]
        }),
    );
    let rev2 = exposure_edit["revision"].as_str().unwrap().to_string();

    let d3 = call_ok(
        &tmp.0,
        &player,
        Some(&session),
        "view.diagnose",
        json!({
            "requestKey": "diag-warm-game-3",
            "revision": rev2,
            "backend": "native",
            "width": 320,
            "height": 180,
            "warmup": 2,
            "passes": ["color", "ids"]
        }),
    );
    assert_eq!(d3["verdict"], "pass", "warm game-reload view.diagnose failed: {d3}");
    assert_eq!(d3["warm"], true);
    assert_eq!(
        d3["reloaded"], "game",
        "exposure-only edit must classify as ReloadTier::Game on warm worker: {d3}"
    );

    // 7b. Multi-tick replay (tick: 5 -> previous: 4 -> advance 1) + preset shot ("overview")
    //     on the warm worker keeps reloaded: "none" and preserves all probe invariants.
    let d4 = call_ok(
        &tmp.0,
        &player,
        Some(&session),
        "view.diagnose",
        json!({
            "requestKey": "diag-warm-tick5-4",
            "revision": rev2,
            "backend": "native",
            "width": 320,
            "height": 180,
            "warmup": 2,
            "tick": 5,
            "shot": "overview",
            "passes": ["color", "ids"]
        }),
    );
    assert_eq!(d4["verdict"], "pass", "tick=5 overview view.diagnose failed: {d4}");
    assert_eq!(d4["tick"], 5);
    assert_eq!(d4["warm"], true);
    assert_eq!(d4["reloaded"], "none");
    assert_eq!(d4["unchanged"]["sameTick"], true);
    assert_eq!(d4["unchanged"]["presentation"], true);

    // 7c. Unknown delayed page reports verdict: "error" with exact parity message
    //     matching tests/runtime/diagnostics-view.mjs:88.
    let d_bad_page = call_ok(
        &tmp.0,
        &player,
        Some(&session),
        "view.diagnose",
        json!({
            "requestKey": "diag-bad-delay-page",
            "revision": rev2,
            "backend": "native",
            "width": 320,
            "height": 180,
            "warmup": 1,
            "delayPages": [999],
            "passes": ["ids"]
        }),
    );
    assert_eq!(d_bad_page["verdict"], "error", "expected error verdict: {d_bad_page}");
    assert!(
        d_bad_page["reason"]
            .as_str()
            .is_some_and(|r| r.contains("Unknown delayed page 999")),
        "unexpected delayPages error: {d_bad_page}"
    );

    // 8. Verify render.sweep cleanly rejects removed measureDraw & extensionQueries.
    let err_draw = call_err(
        &tmp.0,
        &player,
        Some(&session),
        "render.sweep",
        json!({
            "requestKey": "sweep-measuredraw",
            "resolution": [160, 90],
            "series": [{"samples": [{"tick": 0, "label": "t0"}]}],
            "measureDraw": {"plugin": "vfx", "pass": "smoke"}
        }),
    );
    assert!(
        err_draw.contains("measureDraw requires legacy plugin GPU graphs, which have been removed"),
        "unexpected measureDraw error: {err_draw}"
    );

    let err_ext = call_err(
        &tmp.0,
        &player,
        Some(&session),
        "render.sweep",
        json!({
            "requestKey": "sweep-extq",
            "resolution": [160, 90],
            "series": [{"samples": [{"tick": 0, "label": "t0"}]}],
            "extensionQueries": [{"plugin": "vfx", "method": "stats", "args": {}}]
        }),
    );
    assert!(
        err_ext.contains("extensionQueries requires legacy plugin GPU graphs, which have been removed"),
        "unexpected extensionQueries error: {err_ext}"
    );

    let closed = call_ok(&tmp.0, &player, Some(&session), "render.close", json!({}));
    assert_eq!(closed["closed"], true);
}
