#![deny(clippy::all)]
//! End-to-end integration tests for `pe build --custom` / `pe build.custom`.

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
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
            "pe custom build {label}-{}-{}",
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

/// Spelled as a plugin's author would.
fn engine_root() -> PathBuf {
    engine::project::canonical(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

fn pe_cmd(state_root: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_engine"));
    cmd.env("ENGINE_HOME", engine_root())
        .env("ENGINE_STATE", state_root.join("state"))
        .env_remove("ENGINE_SOCKET")
        .env_remove("ENGINE_SESSION");
    cmd
}

fn run_pe_raw(state_root: &Path, args: &[&str]) -> Output {
    pe_cmd(state_root).args(args).output().unwrap()
}

fn run_pe_ok(state_root: &Path, args: &[&str]) -> Value {
    let out = run_pe_raw(state_root, args);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "pe {args:?} failed (status {:?})\nstdout: {stdout}\nstderr: {stderr}",
        out.status.code()
    );
    serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("pe {args:?} returned non-JSON: {e}\nstdout: {stdout}"))
}

fn run_pe_err(state_root: &Path, args: &[&str]) -> Value {
    let out = run_pe_raw(state_root, args);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success(),
        "expected pe {args:?} to fail, but succeeded\nstdout: {stdout}\nstderr: {stderr}"
    );
    serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("pe {args:?} failure returned non-JSON: {e}\nstdout: {stdout}"))
}

fn sha256_file(path: &Path) -> String {
    let bytes = fs::read(path).unwrap();
    format!("{:x}", Sha256::digest(&bytes))
}

fn create_synthetic_sim_plugin(dir: &Path, crate_name: &str, plugin_id: &str) {
    let world_path = engine_root().join("crates/world");
    let world_toml = serde_json::to_string(&world_path.to_string_lossy()).unwrap();
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("Cargo.toml"),
        format!(
            r#"[package]
name = "{crate_name}"
version = "0.1.0"
edition = "2024"

[dependencies]
world = {{ path = {world_toml} }}
"#
        ),
    )
    .unwrap();
    fs::write(
        dir.join("src/lib.rs"),
        format!(
            r#"use std::any::Any;
use world::plugin::{{InitCtx, PluginId, PluginState, SimPlugin, register_global_sim_plugin}};

#[derive(Clone, Default)]
struct CustomState {{
    ticks: u32,
}}

impl PluginState for CustomState {{
    fn as_any(&self) -> &dyn Any {{
        self
    }}
    fn as_any_mut(&mut self) -> &mut dyn Any {{
        self
    }}
    fn clone_box(&self) -> Box<dyn PluginState> {{
        Box::new(self.clone())
    }}
    fn snapshot(&self) -> Vec<u8> {{
        self.ticks.to_le_bytes().to_vec()
    }}
    fn restore(&mut self, bytes: &[u8]) -> world::Result<()> {{
        if bytes.len() != 4 {{
            return Err("invalid snapshot length".into());
        }}
        self.ticks = u32::from_le_bytes(bytes.try_into().unwrap());
        Ok(())
    }}
}}

pub struct CustomSimPlugin;

impl SimPlugin for CustomSimPlugin {{
    fn id(&self) -> PluginId {{
        "{plugin_id}"
    }}
    fn init(&self, _ctx: &InitCtx<'_>) -> world::Result<Box<dyn PluginState>> {{
        Ok(Box::new(CustomState::default()))
    }}
}}

pub fn register_all() {{
    register_global_sim_plugin(CustomSimPlugin);
}}
"#
        ),
    )
    .unwrap();
}

#[test]
fn auto_detects_enabled_project_plugins_and_excludes_disabled() {
    let tmp = TempDir::new("autodetect");
    let project_dir = tmp.0.join("game");
    let out_dir = tmp.0.join("custom-web");

    // Create a real project using `pe project.create`.
    let create_args = json!({
        "path": project_dir,
        "template": "blank",
        "id": "harbour_custom",
        "requestKey": "create-1"
    })
    .to_string();
    let created = run_pe_ok(&tmp.0, &["project.create", &create_args]);
    assert!(
        created["revision"].is_string() && project_dir.join("game.json").is_file(),
        "unexpected project.create response: {created}"
    );

    // Configure ocean + atmosphere enabled, and vfx + cloth explicitly disabled.
    let game_json_path = project_dir.join("game.json");
    let mut game_doc: Value =
        serde_json::from_str(&fs::read_to_string(&game_json_path).unwrap()).unwrap();
    game_doc["pluginConfigs"] = json!({
        "ocean": {},
        "atmosphere": { "enabled": true },
        "vfx": false,
        "cloth": { "enabled": false }
    });
    fs::write(
        &game_json_path,
        serde_json::to_string_pretty(&game_doc).unwrap(),
    )
    .unwrap();

    // Generate custom web target using auto-detection from project directory.
    let res = run_pe_ok(
        &tmp.0,
        &[
            "build",
            "--custom",
            project_dir.to_str().unwrap(),
            "--target",
            "web",
            "--output",
            out_dir.to_str().unwrap(),
        ],
    );
    assert_eq!(res["ok"], json!(true));
    assert_eq!(res["schema"], json!(1));
    assert_eq!(res["target"], json!("web"));
    assert_eq!(res["projectId"], json!("harbour_custom"));
    assert_eq!(res["selectionMode"], json!("project"));
    // Deterministic topological order: atmosphere before ocean; vfx and cloth excluded.
    // The template has an interface, so its plugin comes along unasked.
    assert_eq!(res["firstPartyPlugins"], json!(["atmosphere", "ocean", "ui"]));
    assert_eq!(res["thirdPartyPlugins"], json!([]));
    assert_eq!(res["lockfileCopied"], json!(true));
    assert_eq!(res["compiled"], json!(false));

    assert!(out_dir.join("Cargo.lock").is_file());

    let cargo_toml = fs::read_to_string(out_dir.join("Cargo.toml")).unwrap();
    assert!(cargo_toml.contains("[workspace]"));
    assert!(cargo_toml.contains("crate-type = [\"cdylib\", \"rlib\"]"));
    assert!(cargo_toml.contains("pe-atmosphere = {"));
    assert!(cargo_toml.contains("pe-ocean = {"));
    assert!(cargo_toml.contains("features = [\"render\"]"));
    assert!(cargo_toml.contains("[profile.web]"));
    assert!(cargo_toml.contains("opt-level = \"z\""));
    assert!(cargo_toml.contains("[profile.web.package.render]\nopt-level = 2\n"));
    assert!(cargo_toml.contains("lto = true"));
    assert!(cargo_toml.contains("codegen-units = 1"));
    assert!(!cargo_toml.contains("pe-vfx"));
    assert!(!cargo_toml.contains("pe-cloth"));
    assert!(!cargo_toml.contains("pe-crowds"));
    assert!(!cargo_toml.contains("crates/engine"));

    let lib_rs = fs::read_to_string(out_dir.join("src/lib.rs")).unwrap();
    let atmo_pos = lib_rs
        .find("pe_atmosphere::register_all();")
        .expect("atmosphere registration missing");
    let ocean_pos = lib_rs
        .find("pe_ocean::register_all();")
        .expect("ocean registration missing");
    assert!(
        atmo_pos < ocean_pos,
        "atmosphere must be registered before ocean:\n{lib_rs}"
    );
    assert!(!lib_rs.contains("pe_vfx"));
    assert!(!lib_rs.contains("pe_cloth"));

    let manifest_raw = fs::read_to_string(out_dir.join("custom-build.json")).unwrap();
    let manifest: Value = serde_json::from_str(&manifest_raw).unwrap();
    assert_eq!(manifest["schema"], json!(1));
    assert_eq!(manifest["target"], json!("web"));
    assert_eq!(manifest["projectId"], json!("harbour_custom"));
    assert_eq!(
        manifest["files"]["Cargo.toml"],
        json!(sha256_file(&out_dir.join("Cargo.toml")))
    );
    assert_eq!(
        manifest["files"]["src/lib.rs"],
        json!(sha256_file(&out_dir.join("src/lib.rs")))
    );

    // Determinism check: regenerating with --force produces byte-identical outputs.
    let before_cargo = cargo_toml;
    let before_lib = lib_rs;
    let before_manifest = manifest_raw;
    run_pe_ok(
        &tmp.0,
        &[
            "build",
            "--custom",
            project_dir.to_str().unwrap(),
            "--target",
            "web",
            "--output",
            out_dir.to_str().unwrap(),
            "--force",
        ],
    );
    assert_eq!(fs::read_to_string(out_dir.join("Cargo.toml")).unwrap(), before_cargo);
    assert_eq!(fs::read_to_string(out_dir.join("src/lib.rs")).unwrap(), before_lib);
    assert_eq!(
        fs::read_to_string(out_dir.join("custom-build.json")).unwrap(),
        before_manifest
    );

    // Implicit "." project detection when PROJECT_DIR is omitted and cwd has game.json.
    let cwd_out = tmp.0.join("cwd-web");
    let cwd_cmd = pe_cmd(&tmp.0)
        .current_dir(&project_dir)
        .args([
            "build",
            "--custom",
            "--target",
            "web",
            "--output",
            cwd_out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        cwd_cmd.status.success(),
        "implicit cwd build failed: {}",
        String::from_utf8_lossy(&cwd_cmd.stderr)
    );
    let cwd_res: Value = serde_json::from_slice(&cwd_cmd.stdout).unwrap();
    assert_eq!(cwd_res["projectId"], json!("harbour_custom"));
    assert_eq!(cwd_res["firstPartyPlugins"], json!(["atmosphere", "ocean", "ui"]));

    // Without `pluginConfigs`, what the game shows decides: clouds of the sky and particles.
    let scene_path = project_dir.join("scenes/main.scene.json");
    let mut scene: Value =
        serde_json::from_str(&fs::read_to_string(&scene_path).unwrap()).unwrap();
    scene["entities"].as_array_mut().unwrap().push(json!({
        "id": "chimney", "name": "Chimney", "components": {
            "Transform": { "translation": [0, 2, 0] },
            "Emitter": { "kind": "smoke", "rate": 8, "color": "#808080" }
        }
    }));
    fs::write(&scene_path, serde_json::to_string_pretty(&scene).unwrap()).unwrap();
    game_doc.as_object_mut().unwrap().remove("pluginConfigs");
    for (enabled, expected) in [(true, json!(["atmosphere", "ui", "vfx"])), (false, json!(["ui", "vfx"]))] {
        game_doc["environment"]["atmosphere"] = json!({ "clouds": { "enabled": enabled } });
        fs::write(&game_json_path, serde_json::to_string_pretty(&game_doc).unwrap()).unwrap();
        let args = ["build", "--custom", project_dir.to_str().unwrap(), "--target", "desktop", "--output"];
        let res = run_pe_ok(&tmp.0, &[&args[..], &[out_dir.to_str().unwrap(), "--force"]].concat());
        assert_eq!(res["firstPartyPlugins"], expected);
    }

    // The sky and the water of a level count as well.
    let mut sky = game_doc["environment"].clone();
    sky["atmosphere"]["clouds"]["enabled"] = json!(true);
    game_doc["play"]["levels"] = json!({ "version": 1, "initial": "yard", "scenes": {
        "yard": { "roots": ["chimney"] },
        "shore": { "environment": sky, "terrain": { "water": "sea" } }
    } });
    fs::write(&game_json_path, serde_json::to_string_pretty(&game_doc).unwrap()).unwrap();
    let args = ["build", "--custom", project_dir.to_str().unwrap(), "--target", "desktop", "--output"];
    let res = run_pe_ok(&tmp.0, &[&args[..], &[out_dir.to_str().unwrap(), "--force"]].concat());
    assert_eq!(res["firstPartyPlugins"], json!(["atmosphere", "ocean", "ui", "vfx"]));
    // The program links as the player does.
    for file in ["build.rs", "player.manifest"] {
        assert_eq!(fs::read(out_dir.join(file)).unwrap(), fs::read(engine_root().join("crates/desktop").join(file)).unwrap());
    }
}

#[test]
fn no_plugins_minimal_web_and_dotted_json_targets() {
    let tmp = TempDir::new("minimal");
    let web_out = tmp.0.join("minimal-web");
    let pe_out = tmp.0.join("minimal-pe");

    // Standalone zero-plugin web target (no project directory).
    let res = run_pe_ok(
        &tmp.0,
        &[
            "build",
            "--custom",
            "--target",
            "web",
            "--output",
            web_out.to_str().unwrap(),
            "--no-plugins",
        ],
    );
    assert_eq!(res["ok"], json!(true));
    assert_eq!(res["selectionMode"], json!("none"));
    assert_eq!(res["firstPartyPlugins"], json!([]));
    assert_eq!(res["thirdPartyPlugins"], json!([]));
    assert!(res["projectId"].is_null());

    let web_toml = fs::read_to_string(web_out.join("Cargo.toml")).unwrap();
    // Verify ZERO first-party `pe-*` dependencies and ZERO `engine` dependency!
    for line in web_toml.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("pe-") && trimmed.contains('=') {
            panic!("minimal --no-plugins web target must not depend on first-party plugins: {line}");
        }
    }
    assert!(!web_toml.contains("crates/engine"));
    assert!(web_toml.contains("crates/render"));
    assert!(web_toml.contains("crates/world"));
    assert!(web_toml.contains("crates/art"));
    assert!(!web_toml.contains("crates/interface"));
    assert!(web_toml.contains("wasm-bindgen = \"0.2\""));

    let web_lib = fs::read_to_string(web_out.join("src/lib.rs")).unwrap();
    assert!(!web_lib.contains("::register_all()"));
    assert!(web_lib.contains("pub fn register_plugins()"));

    // Dotted `pe build.custom` with JSON arguments for `pe` target.
    let pe_args = json!({
        "target": "pe",
        "output": pe_out,
        "plugins": ["animation", "ocean"]
    })
    .to_string();
    let pe_res = run_pe_ok(&tmp.0, &["build.custom", &pe_args]);
    assert_eq!(pe_res["ok"], json!(true));
    assert_eq!(pe_res["target"], json!("pe"));
    assert_eq!(
        pe_res["firstPartyPlugins"],
        json!(["character-animation", "ocean"])
    );
    let pe_toml = fs::read_to_string(pe_out.join("Cargo.toml")).unwrap();
    assert!(pe_toml.contains("crates/pe\", default-features = false, features = [] }"));
    assert!(pe_toml.contains("pe-animation = {"));
    assert!(pe_toml.contains("pe-ocean = {"));
    assert!(pe_toml.contains("features = [\"author\"]"));
    assert!(!pe_toml.contains("crates/render"));
    assert!(!pe_toml.contains("wgpu"));

    // `--all-plugins` includes every target-supported first-party plugin with zero duplicates.
    let all_out = tmp.0.join("all-web");
    let all_res = run_pe_ok(
        &tmp.0,
        &[
            "build",
            "--custom",
            "--target",
            "web",
            "--output",
            all_out.to_str().unwrap(),
            "--all-plugins",
        ],
    );
    assert_eq!(all_res["selectionMode"], json!("all"));
    let all_plugins: Vec<&str> = all_res["firstPartyPlugins"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(all_plugins.len(), 14);
    let atmo_idx = all_plugins.iter().position(|&p| p == "atmosphere").unwrap();
    let ocean_idx = all_plugins.iter().position(|&p| p == "ocean").unwrap();
    let vfx_idx = all_plugins.iter().position(|&p| p == "vfx").unwrap();
    let anim_idx = all_plugins
        .iter()
        .position(|&p| p == "character-animation")
        .unwrap();
    let cloth_idx = all_plugins.iter().position(|&p| p == "cloth").unwrap();
    let crowds_idx = all_plugins.iter().position(|&p| p == "crowds").unwrap();
    let nav_idx = all_plugins.iter().position(|&p| p == "navigation").unwrap();
    let npc_idx = all_plugins.iter().position(|&p| p == "npc").unwrap();
    assert!(all_plugins.contains(&"ui"));
    assert!(atmo_idx < ocean_idx && ocean_idx < vfx_idx);
    assert!(anim_idx < cloth_idx && anim_idx < crowds_idx && ocean_idx < crowds_idx);
    assert!(ocean_idx < nav_idx && nav_idx < npc_idx);
}

#[test]
fn third_party_sim_plugin_generates_and_compiles_offline_end_to_end() {
    let tmp = TempDir::new("third-party-compile");
    let ext_crate = tmp.0.join("my_custom_plugin");
    create_synthetic_sim_plugin(&ext_crate, "my_custom_plugin", "my_custom_plugin");

    let add_spec = format!("my_custom_plugin={}", ext_crate.display());

    // 1. Generate AND offline-compile a custom `desktop` binary with `atmosphere` + third-party `my_custom_plugin`.
    let desktop_out = tmp.0.join("custom-desktop");
    let compiled = run_pe_ok(
        &tmp.0,
        &[
            "build",
            "--custom",
            "--target",
            "desktop",
            "--output",
            desktop_out.to_str().unwrap(),
            "--plugins",
            "atmosphere",
            "--add-plugin",
            &add_spec,
            "--compile",
            "--offline",
        ],
    );
    assert_eq!(compiled["ok"], json!(true));
    assert_eq!(compiled["compiled"], json!(true));
    assert_eq!(compiled["firstPartyPlugins"], json!(["atmosphere"]));
    assert_eq!(compiled["thirdPartyPlugins"], json!(["my_custom_plugin"]));
    assert_eq!(compiled["build"]["offline"], json!(true));
    assert_eq!(compiled["build"]["profile"], json!("dev"));

    let artifact_path = PathBuf::from(compiled["build"]["artifact"].as_str().unwrap());
    let artifact_bytes = compiled["build"]["artifactBytes"].as_u64().unwrap();
    assert!(
        artifact_path.is_file(),
        "compiled desktop binary missing at {}",
        artifact_path.display()
    );
    assert!(artifact_bytes > 0, "compiled binary must be non-empty");
    assert!(
        engine::desktop::Authoring::of(&fs::read(&artifact_path).unwrap()).is_empty(),
        "a built game holds an authoring tool"
    );

    // Execute the freshly compiled custom desktop binary and verify it registers
    // ONLY `atmosphere` + `my_custom_plugin` (and zero unused first-party plugins!).
    let bin_out = Command::new(&artifact_path).arg("--plugins").output().unwrap();
    assert!(
        bin_out.status.success(),
        "compiled custom desktop binary failed: {}",
        String::from_utf8_lossy(&bin_out.stderr)
    );
    let runtime_info: Value = serde_json::from_slice(&bin_out.stdout).unwrap();
    assert_eq!(runtime_info["target"], json!("desktop"));
    assert_eq!(runtime_info["ready"], json!(true));
    let sim_ids: Vec<&str> = runtime_info["simPlugins"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        sim_ids.contains(&"atmosphere") && sim_ids.contains(&"my_custom_plugin"),
        "expected atmosphere + my_custom_plugin in simPlugins, got {sim_ids:?}"
    );
    assert!(
        !sim_ids.contains(&"ocean") && !sim_ids.contains(&"vfx"),
        "unused plugins leaked into custom target: {sim_ids:?}"
    );
    let render_ids: Vec<&str> = runtime_info["renderPlugins"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(render_ids, vec!["atmosphere"]);

    // It is the whole player, which takes the player's arguments.
    let help = Command::new(&artifact_path).arg("--help").output().unwrap();
    assert!(String::from_utf8_lossy(&help.stdout).contains("--preview-worker"), "{help:?}");

    // A route without a seed plays with the game's, as in the engine's own runner.
    let game = engine_root().join("tests/fixtures/bell-yard");
    let (route_path, content) = (game.join("routes/ring.json"), tmp.0.join("content"));
    fs::create_dir_all(&content).unwrap();
    let project = engine::project::read(&game).unwrap();
    engine::project::cook_for(&project, &game, &content).unwrap();
    let route: Value = serde_json::from_slice(&fs::read(&route_path).unwrap()).unwrap();
    assert!(route.get("seed").is_none() && project.game.seed != 0);
    let code = engine::project::compile(&project).unwrap();
    let expected = engine::project::play(&project, &code, &route).unwrap();
    let played = Command::new(&artifact_path)
        .arg("--route")
        .args([&content, &route_path])
        .output()
        .unwrap();
    assert!(
        played.status.success(),
        "custom desktop route failed: {}",
        String::from_utf8_lossy(&played.stderr)
    );
    let played: Value = serde_json::from_slice(&played.stdout).unwrap();
    assert_eq!(played["tick"], json!(130));
    assert_eq!(played["digest"], expected["status"]["digest"], "{expected}");

    // 2. Generate a custom `web` crate with `--no-plugins` + `my_custom_plugin` and verify
    //    it passes `cargo check --offline --target wasm32-unknown-unknown` cleanly!
    let web_out = tmp.0.join("custom-web-ext");
    let web_res = run_pe_ok(
        &tmp.0,
        &[
            "build",
            "--custom",
            "--target",
            "web",
            "--output",
            web_out.to_str().unwrap(),
            "--no-plugins",
            "--add-plugin",
            &add_spec,
        ],
    );
    assert_eq!(web_res["ok"], json!(true));
    assert_eq!(web_res["firstPartyPlugins"], json!([]));
    assert_eq!(web_res["thirdPartyPlugins"], json!(["my_custom_plugin"]));
    // Built for speed, like the engine's own code that runs in every frame.
    let web_toml = fs::read_to_string(web_out.join("Cargo.toml")).unwrap();
    let plugin_table = "[profile.web.package.\"my_custom_plugin\"]\nopt-level = 2\n";
    assert!(web_toml.contains(plugin_table), "{web_toml}");

    let mut check_web = Command::new("cargo");
    check_web
        .current_dir(&web_out)
        .env("CARGO_NET_OFFLINE", "true")
        .args(["check", "--offline", "--target", "wasm32-unknown-unknown"]);
    let web_check_out = check_web.output().unwrap();
    assert!(
        web_check_out.status.success(),
        "offline wasm32 cargo check failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&web_check_out.stdout),
        String::from_utf8_lossy(&web_check_out.stderr)
    );

    // 3. The same for `pe` with `ocean` + `my_custom_plugin`, and none of the renderer.
    let pe_out = tmp.0.join("custom-pe-ext");
    let built = run_pe_ok(
        &tmp.0,
        &[
            "build",
            "--custom",
            "--target",
            "pe",
            "--output",
            pe_out.to_str().unwrap(),
            "--plugins",
            "ocean",
            "--add-plugin",
            &add_spec,
            "--compile",
            "--offline",
        ],
    );
    let program = PathBuf::from(built["build"]["artifact"].as_str().unwrap());
    let tree = Command::new("cargo")
        .current_dir(&pe_out)
        .args(["tree", "--offline", "--prefix", "none"])
        .output()
        .unwrap();
    let tree = String::from_utf8_lossy(&tree.stdout);
    assert!(tree.contains("pe-ocean v") && !tree.contains("wgpu v") && !tree.contains("pe-network v"), "{tree}");

    // It is the engine's own command line: what it links, what it lacks, and every other command.
    let state = tmp.0.join("custom-state");
    let run = |args: &[&str]| {
        let out = Command::new(&program)
            .current_dir(&tmp.0)
            .env("ENGINE_STATE", &state)
            .env_remove("ENGINE_SOCKET")
            .args(args)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        serde_json::from_str::<Value>(&said).unwrap_or_else(|_| panic!("{args:?}: {said}{out:?}"))
    };
    for args in [&["--plugins"][..], &["--version"], &[]] {
        let linked = run(args);
        assert_eq!(linked["target"], json!("pe"), "{args:?}: {linked}");
        assert!(linked["simPlugins"].as_array().unwrap().contains(&json!("my_custom_plugin")), "{linked}");
    }
    let relay = run(&["relay"]);
    assert!(relay["message"].as_str().unwrap().contains("without the network plugin"), "{relay}");
    assert!(run(&["doctor"]).get("browser").is_some());
    // A recording is decoded by a second process of the same program.
    let game = tmp.0.join("recording");
    run(&["project.create", "--path", game.to_str().unwrap(), "--template", "blank", "--key", "create"]);
    fs::create_dir_all(game.join("assets")).unwrap();
    fs::write(game.join("assets/tone.wav"), wav(4800)).unwrap();
    let opened = run(&["session.open", "--project", game.to_str().unwrap(), "--key", "open"]);
    let session = opened["session"].as_str().unwrap();
    let import = json!({"session":session,"base":opened["revision"],"requestKey":"import","id":"tone","path":"assets/tone.wav",
        "settings":{"cue":"tone"},"distribute":true,"author":"Test","license":"CC0"});
    let imported = run(&["asset.import", &import.to_string()]);
    assert!(imported.get("code").is_none(), "{imported}");
}

/// A quiet tone in 48 kHz mono PCM16.
fn wav(samples: u32) -> Vec<u8> {
    let bytes = samples * 2;
    let mut out = Vec::new();
    out.extend(b"RIFF");
    out.extend((36 + bytes).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    for half in [1u16, 1] {
        out.extend(half.to_le_bytes());
    }
    out.extend(48_000u32.to_le_bytes());
    out.extend(96_000u32.to_le_bytes());
    for half in [2u16, 16] {
        out.extend(half.to_le_bytes());
    }
    out.extend(b"data");
    out.extend(bytes.to_le_bytes());
    out.extend((0..samples).flat_map(|i| (((i as f32 * 0.06).sin() * 6000.0) as i16).to_le_bytes()));
    out
}

#[test]
fn validation_errors_and_force_overwrite_behavior() {
    let tmp = TempDir::new("errors");
    let valid_ext = tmp.0.join("valid_ext");
    create_synthetic_sim_plugin(&valid_ext, "valid_ext", "valid_ext");

    // 1. Invalid plugin ID rejected.
    let out1 = tmp.0.join("err-invalid-id");
    let err = run_pe_err(
        &tmp.0,
        &[
            "build",
            "--custom",
            "--target",
            "web",
            "--output",
            out1.to_str().unwrap(),
            "--plugins",
            "ocean,does-not-exist",
        ],
    );
    assert!(
        err.to_string().contains("unknown plugin ID"),
        "expected unknown plugin ID error, got {err}"
    );

    // 2. Duplicate third-party crate rejected.
    let out2 = tmp.0.join("err-dup");
    let spec = format!("valid_ext={}", valid_ext.display());
    let err = run_pe_err(
        &tmp.0,
        &[
            "build",
            "--custom",
            "--target",
            "web",
            "--output",
            out2.to_str().unwrap(),
            "--no-plugins",
            "--add-plugin",
            &spec,
            "--add-plugin",
            &spec,
        ],
    );
    assert!(
        err.to_string().contains("duplicate"),
        "expected duplicate crate error, got {err}"
    );

    // 3. Missing Cargo.toml in external plugin directory rejected.
    let missing_manifest_dir = tmp.0.join("no_cargo_toml");
    fs::create_dir_all(&missing_manifest_dir).unwrap();
    let bad_spec = format!("missing_ext={}", missing_manifest_dir.display());
    let out3 = tmp.0.join("err-missing-toml");
    let err = run_pe_err(
        &tmp.0,
        &[
            "build",
            "--custom",
            "--target",
            "web",
            "--output",
            out3.to_str().unwrap(),
            "--no-plugins",
            "--add-plugin",
            &bad_spec,
        ],
    );
    assert!(
        err.to_string().contains("Cargo.toml"),
        "expected missing Cargo.toml error, got {err}"
    );

    // 4. Path traversal in --add-plugin rejected.
    let traversal_spec = format!("bad_ext={}/../valid_ext", missing_manifest_dir.display());
    let out4 = tmp.0.join("err-traversal");
    let err = run_pe_err(
        &tmp.0,
        &[
            "build",
            "--custom",
            "--target",
            "web",
            "--output",
            out4.to_str().unwrap(),
            "--no-plugins",
            "--add-plugin",
            &traversal_spec,
        ],
    );
    assert!(
        err.to_string().contains("path traversal"),
        "expected path traversal error, got {err}"
    );

    // 5. Non-empty output directory refused without --force, succeeds with --force,
    //    and cleans stale entry point when switching targets.
    let occupied = tmp.0.join("occupied");
    fs::create_dir_all(&occupied).unwrap();
    fs::write(occupied.join("sentinel.txt"), "keep").unwrap();

    let err = run_pe_err(
        &tmp.0,
        &[
            "build",
            "--custom",
            "--target",
            "web",
            "--output",
            occupied.to_str().unwrap(),
            "--no-plugins",
        ],
    );
    assert!(
        err.to_string().contains("--force"),
        "expected --force guidance, got {err}"
    );
    assert!(!occupied.join("Cargo.toml").exists());

    // Now pass --force: succeeds and writes src/lib.rs.
    let forced_web = run_pe_ok(
        &tmp.0,
        &[
            "build",
            "--custom",
            "--target",
            "web",
            "--output",
            occupied.to_str().unwrap(),
            "--no-plugins",
            "--force",
        ],
    );
    assert_eq!(forced_web["ok"], json!(true));
    assert!(occupied.join("src/lib.rs").is_file());
    assert!(!occupied.join("src/main.rs").exists());

    // Switch target to desktop with --force: replaces src/lib.rs with src/main.rs cleanly.
    let forced_desktop = run_pe_ok(
        &tmp.0,
        &[
            "build",
            "--custom",
            "--target",
            "desktop",
            "--output",
            occupied.to_str().unwrap(),
            "--no-plugins",
            "--force",
        ],
    );
    assert_eq!(forced_desktop["ok"], json!(true));
    assert!(occupied.join("src/main.rs").is_file());
    assert!(!occupied.join("src/lib.rs").exists());
}

#[test]
fn web_custom_build_isolates_optional_portable_ui() {
    let tmp = TempDir::new("web-optional-ui");
    let target_dir = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| tmp.0.join("target"));

    // 1. Minimal `--target web --no-plugins` excludes `pe-ui`, `interface`, and all UI layout/text deps.
    let minimal_out = tmp.0.join("minimal-web");
    let min_res = run_pe_ok(
        &tmp.0,
        &[
            "build",
            "--custom",
            "--target",
            "web",
            "--output",
            minimal_out.to_str().unwrap(),
            "--no-plugins",
        ],
    );
    assert_eq!(min_res["ok"], json!(true));
    assert_eq!(min_res["firstPartyPlugins"], json!([]));
    let min_toml = fs::read_to_string(minimal_out.join("Cargo.toml")).unwrap();
    assert!(!min_toml.contains("crates/interface"));
    assert!(!min_toml.contains("pe-ui"));

    let min_check = Command::new("cargo")
        .current_dir(&minimal_out)
        .env("CARGO_NET_OFFLINE", "true")
        .env("CARGO_TARGET_DIR", &target_dir)
        .args(["check", "--offline", "--target", "wasm32-unknown-unknown"])
        .output()
        .unwrap();
    assert!(
        min_check.status.success(),
        "minimal web wasm32 cargo check failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&min_check.stdout),
        String::from_utf8_lossy(&min_check.stderr)
    );

    let min_tree = Command::new("cargo")
        .current_dir(&minimal_out)
        .env("CARGO_NET_OFFLINE", "true")
        .env("CARGO_TARGET_DIR", &target_dir)
        .args([
            "tree",
            "--offline",
            "--target",
            "wasm32-unknown-unknown",
            "-e",
            "normal",
            "--prefix",
            "none",
        ])
        .output()
        .unwrap();
    assert!(
        min_tree.status.success(),
        "minimal web cargo tree failed:\nstderr: {}",
        String::from_utf8_lossy(&min_tree.stderr)
    );
    let min_tree_out = String::from_utf8_lossy(&min_tree.stdout);
    let min_crates: Vec<&str> = min_tree_out
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .collect();
    for forbidden in [
        "interface",
        "taffy",
        "rustybuzz",
        "fontdue",
        "unicode-bidi",
        "unicode-linebreak",
        "unicode-segmentation",
    ] {
        assert!(
            !min_crates.contains(&forbidden),
            "minimal --no-plugins web build unexpectedly links {forbidden}:\n{min_tree_out}"
        );
    }

    // No feature of any crate brings the path tracer, whatever is chosen.
    let every_out = tmp.0.join("every-web");
    run_pe_ok(
        &tmp.0,
        &["build", "--custom", "--target", "web", "--output", every_out.to_str().unwrap(), "--all-plugins"],
    );
    for (folder, target) in [(&minimal_out, "wasm32-unknown-unknown"), (&every_out, "wasm32-unknown-unknown"), (&every_out, "all")] {
        let features = Command::new("cargo")
            .current_dir(folder)
            .env("CARGO_NET_OFFLINE", "true")
            .env("CARGO_TARGET_DIR", &target_dir)
            .args(["tree", "--offline", "--target", target, "-e", "normal,features", "-i", "render"])
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&features.stdout);
        assert!(features.status.success() && text.contains("render"), "{}", String::from_utf8_lossy(&features.stderr));
        assert!(!text.contains("feature \"path-tracer\""), "a custom web build turns on the path tracer:\n{text}");
    }

    // 2. `--target web --plugins ui` pulls in `pe-ui` with `render` feature and links `interface`.
    let ui_out = tmp.0.join("ui-web");
    let ui_res = run_pe_ok(
        &tmp.0,
        &[
            "build",
            "--custom",
            "--target",
            "web",
            "--output",
            ui_out.to_str().unwrap(),
            "--plugins",
            "ui",
        ],
    );
    assert_eq!(ui_res["ok"], json!(true));
    assert_eq!(ui_res["firstPartyPlugins"], json!(["ui"]));
    let ui_toml = fs::read_to_string(ui_out.join("Cargo.toml")).unwrap();
    assert!(ui_toml.contains("pe-ui = {"));
    assert!(ui_toml.contains("features = [\"render\"]"));

    let ui_check = Command::new("cargo")
        .current_dir(&ui_out)
        .env("CARGO_NET_OFFLINE", "true")
        .env("CARGO_TARGET_DIR", &target_dir)
        .args(["check", "--offline", "--target", "wasm32-unknown-unknown"])
        .output()
        .unwrap();
    assert!(
        ui_check.status.success(),
        "ui web wasm32 cargo check failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&ui_check.stdout),
        String::from_utf8_lossy(&ui_check.stderr)
    );

    let ui_tree = Command::new("cargo")
        .current_dir(&ui_out)
        .env("CARGO_NET_OFFLINE", "true")
        .env("CARGO_TARGET_DIR", &target_dir)
        .args([
            "tree",
            "--offline",
            "--target",
            "wasm32-unknown-unknown",
            "-e",
            "normal",
            "--prefix",
            "none",
        ])
        .output()
        .unwrap();
    assert!(
        ui_tree.status.success(),
        "ui web cargo tree failed:\nstderr: {}",
        String::from_utf8_lossy(&ui_tree.stderr)
    );
    let ui_tree_out = String::from_utf8_lossy(&ui_tree.stdout);
    let ui_crates: Vec<&str> = ui_tree_out
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .collect();
    assert!(
        ui_crates.contains(&"pe-ui") && ui_crates.contains(&"interface"),
        "expected pe-ui and interface in `--plugins ui` web build:\n{ui_tree_out}"
    );
}
