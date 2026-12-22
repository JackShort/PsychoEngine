#![deny(clippy::all)]
//! End-to-end integration tests for the compiled `pe-ocean` plugin linked into `pe`.
use serde_json::{Value, json};
use std::{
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
            "pe-ocean-int-{label}-{}-{}",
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

fn call(root: &Path, session: Option<&str>, op: &str, args: Value) -> Value {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_engine"));
    cmd.env("ENGINE_STATE", root.join("state"))
        .env_remove("ENGINE_SOCKET")
        .env_remove("ENGINE_SESSION");
    if let Some(sid) = session {
        cmd.args(["--session", sid]);
    }
    let out = cmd.arg(op).arg(args.to_string()).output().unwrap();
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
fn pe_binary_registers_ocean_and_water_commands_and_schemas() {
    let tmp = TempDir::new("discover");

    let expected_ops = [
        "ocean.describe",
        "ocean.create",
        "ocean.edit",
        "ocean.validate",
        "ocean.spectrum",
        "ocean.trim",
        "ocean.compile",
        "water.configure",
        "water.clear",
        "water.inspect",
        "water.sample",
        "water.query",
    ];

    for op in expected_ops {
        let found = call(
            &tmp.0,
            None,
            "search",
            json!({"query": op, "kind": "operation", "limit": 20}),
        );
        let hits: Vec<&str> = found["matches"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|m| m["name"].as_str())
            .collect();
        assert!(
            hits.contains(&op),
            "search({op}) missing exact command; got {hits:?}"
        );

        let desc = call(&tmp.0, None, "describe", json!({"name": op}));
        assert_eq!(desc["name"], json!(op), "describe mismatch for {op}");
        assert!(desc["inputSchema"]["properties"].is_object());
    }

    // All 4 compiled ocean.* component schemas are discoverable.
    let schemas = call(&tmp.0, None, "schema.list", json!({}));
    let comps: Vec<&str> = schemas["components"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    for comp in ["ocean.Hull", "ocean.Piece", "ocean.PieceParts", "ocean.Rock"] {
        assert!(
            comps.contains(&comp),
            "schema.list missing {comp}; got {comps:?}"
        );
        let described = call(&tmp.0, None, "schema.describe", json!({"name": comp}));
        assert_eq!(described["name"], json!(comp));
        assert_eq!(described["plugin"], json!("ocean"));
        assert!(described["schema"]["properties"].is_object());
    }

    // Sessionless ocean cooker commands execute natively without Wasm.
    let desc = call(&tmp.0, None, "ocean.describe", json!({}));
    assert_eq!(desc["id"], json!("ocean"));
    assert!(desc["presets"].is_object());
    assert!(desc["presets"]["passage"].is_object());
    assert_eq!(desc["switchesByBitIndex"].as_array().unwrap().len(), 9);

    let spec = call(&tmp.0, None, "ocean.spectrum", json!({"preset": "passage"}));
    assert_eq!(spec["ok"], json!(true));
    assert!(
        spec["spectrum"]["estimatedSignificantHeightM"]
            .as_f64()
            .is_some_and(|h| h > 0.0),
        "expected positive Hs from ocean.spectrum, got {spec}"
    );

    let created = call(&tmp.0, None, "ocean.create", json!({"preset": "lagoon"}));
    assert_eq!(created["ok"], json!(true));
    assert!(created["source"]["sea"].is_object());
    assert!(created["plan"]["patchOps"].is_array());

    let trimmed = call(&tmp.0, None, "ocean.trim", json!({"preset": "passage"}));
    assert_eq!(trimmed["ok"], json!(true));
    assert!(
        trimmed["hulls"]
            .as_array()
            .is_some_and(|rows| !rows.is_empty() && rows[0]["canFloat"] == json!(true)),
        "expected floating hull trim report, got {trimmed}"
    );
}

#[test]
fn pe_binary_handles_dormant_dry_project_and_configured_water_end_to_end() {
    let tmp = TempDir::new("lifecycle");
    let project_dir = tmp.0.join("game");

    let created = call(
        &tmp.0,
        None,
        "project.create",
        json!({
            "path": project_dir,
            "template": "blank",
            "id": "ocean_cli_test",
            "requestKey": "create-1"
        }),
    );
    let rev0 = created["revision"].as_str().unwrap().to_string();

    let opened = call(
        &tmp.0,
        None,
        "session.open",
        json!({
            "project": project_dir,
            "branch": "main",
            "requestKey": "open-1"
        }),
    );
    let sid = opened["session"].as_str().unwrap().to_string();

    // 1. Dry project: ocean stays completely dormant.
    let dry_inspect = call(&tmp.0, Some(&sid), "water.inspect", json!({}));
    assert_eq!(dry_inspect["configured"], json!(false));
    assert_eq!(dry_inspect["spectral"], json!(false));

    let dry_sample = call(
        &tmp.0,
        Some(&sid),
        "water.sample",
        json!({"points": [[0.0, 0.5, 0.0]]}),
    );
    assert_eq!(dry_sample["configured"], json!(false));
    assert_eq!(dry_sample["samples"], json!([null]));

    let dry_run = call(
        &tmp.0,
        Some(&sid),
        "run.start",
        json!({"revision": rev0, "requestKey": "run-dry"}),
    );
    let dry_run_id = dry_run["run"].as_str().unwrap().to_string();
    call(
        &tmp.0,
        Some(&sid),
        "run.step",
        json!({"run": dry_run_id, "expectedTick": 0, "ticks": 3, "requestKey": "step-dry"}),
    );
    let dry_query = call(
        &tmp.0,
        Some(&sid),
        "water.query",
        json!({"run": dry_run_id, "points": [[0.0, 0.5, 0.0]]}),
    );
    assert_eq!(dry_query["configured"], json!(false));
    assert_eq!(dry_query["samples"], json!([null]));

    // 2. Configure bounded water via `water.configure`, then inspect, validate, sample, and query.
    let configured = call(
        &tmp.0,
        Some(&sid),
        "water.configure",
        json!({
            "base": rev0,
            "value": {
                "bodies": [{
                    "id": "bay",
                    "kind": "lake",
                    "center": [0.0, 0.0],
                    "radius": [12.0, 10.0],
                    "height": 2.0,
                    "flow": [0.5, 0.0],
                    "waves": [{
                        "direction": [1.0, 0.0],
                        "amplitude": 0.15,
                        "wavelength": 8.0
                    }]
                }]
            },
            "requestKey": "water-cfg-1"
        }),
    );
    let rev1 = configured["revision"].as_str().unwrap().to_string();
    assert_ne!(rev1, rev0);

    let valid = call(&tmp.0, Some(&sid), "project.validate", json!({}));
    assert_eq!(valid["verdict"], json!("pass"), "validation failed: {valid}");

    let wet_inspect = call(&tmp.0, Some(&sid), "water.inspect", json!({}));
    assert_eq!(wet_inspect["configured"], json!(true));
    assert_eq!(wet_inspect["spectral"], json!(false));
    assert_eq!(wet_inspect["config"]["bodies"][0]["id"], json!("bay"));

    let wet_sample = call(
        &tmp.0,
        Some(&sid),
        "water.sample",
        json!({"tick": 15, "points": [[0.0, 1.0, 0.0], [50.0, 1.0, 50.0]]}),
    );
    assert_eq!(wet_sample["configured"], json!(true));
    assert_eq!(wet_sample["tick"], json!(15));
    let samples = wet_sample["samples"].as_array().unwrap();
    assert_eq!(samples.len(), 2);
    assert_eq!(samples[0]["id"], json!("bay"));
    assert_eq!(samples[0]["kind"], json!("lake"));
    assert_eq!(samples[0]["submerged"], json!(true));
    assert!(
        samples[0]["height"]
            .as_f64()
            .is_some_and(|h| (h - 2.0).abs() <= 0.2),
        "expected lake height near 2.0 m, got {}",
        samples[0]
    );
    assert!(samples[1].is_null(), "point outside lake should be null");

    let wet_run = call(
        &tmp.0,
        Some(&sid),
        "run.start",
        json!({"revision": rev1, "requestKey": "run-wet"}),
    );
    let wet_run_id = wet_run["run"].as_str().unwrap().to_string();
    call(
        &tmp.0,
        Some(&sid),
        "run.step",
        json!({"run": wet_run_id, "expectedTick": 0, "ticks": 10, "requestKey": "step-wet"}),
    );
    let wet_query = call(
        &tmp.0,
        Some(&sid),
        "water.query",
        json!({"run": wet_run_id, "points": [[0.0, 1.0, 0.0]]}),
    );
    assert_eq!(wet_query["configured"], json!(true));
    assert_eq!(wet_query["tick"], json!(10));
    assert_eq!(wet_query["samples"][0]["id"], json!("bay"));

    // 3. Configure spectral ocean via `scene.patch` (`AuthorPlugin::patch_op`) and verify.
    let patched = call(
        &tmp.0,
        Some(&sid),
        "scene.patch",
        json!({
            "base": rev1,
            "ops": [{
                "op": "water.configure",
                "value": {
                    "spectral": {
                        "level": 1.5,
                        "wind": [-8.0, 0.0],
                        "fetch": 60000.0
                    }
                }
            }],
            "requestKey": "patch-spectral"
        }),
    );
    let rev2 = patched["revision"].as_str().unwrap().to_string();
    let spec_inspect = call(&tmp.0, Some(&sid), "water.inspect", json!({}));
    assert_eq!(spec_inspect["configured"], json!(true));
    assert_eq!(spec_inspect["spectral"], json!(true));

    // 4. Clear configured water and verify return to dormant state.
    let cleared = call(
        &tmp.0,
        Some(&sid),
        "water.clear",
        json!({"base": rev2, "requestKey": "water-clear-1"}),
    );
    assert_ne!(cleared["revision"].as_str().unwrap(), rev2);
    let after_clear = call(&tmp.0, Some(&sid), "water.inspect", json!({}));
    assert_eq!(after_clear["configured"], json!(false));
    assert_eq!(after_clear["spectral"], json!(false));
}

#[test]
fn dormant_dry_project_allocates_zero_ocean_plugin_state() {
    pe_ocean::register_all();
    let dry = engine::project::template("blank").unwrap();
    let module = engine::project::compile(&dry).unwrap();
    let mut run = engine::project::run(&dry, &module, 1, world::PLAYER_NONE).unwrap();
    run.advance(4).unwrap();
    assert!(
        run.plugin_state("ocean").is_none(),
        "ocean SimPlugin must remain dormant with zero state on dry projects"
    );
}
