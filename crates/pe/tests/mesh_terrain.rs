#![deny(clippy::all)]
//! End-to-end integration tests for Phase 1 Partitioned 3D Mesh
//! Terrain (`pe-terrain`): VMD1 chunk cooking, deduplicated programmable
//! triplanar materials, static `Shape::Mesh` collision + `pe-navigation`
//! walk-mesh routing across partition seams, and headless native GPU
//! `render.capture` verification on both Standard and Compact profiles.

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
            "pe-mesh-terrain-{label}-{}-{}",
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

/// The player draws in a process of its own, so a test that starts it has the card for itself.
fn player_bin() -> PathBuf {
    card_turn::take_all();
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

fn image_stats(png_path: &Path) -> (u32, u32, f64, f64) {
    let bytes = fs::read(png_path).unwrap_or_else(|e| panic!("read {}: {e}", png_path.display()));
    let img = engine::image::Image::decode(&bytes).expect("decode PNG");
    let mut sum = 0.0f64;
    let mut sum_sq = 0.0f64;
    for px in &img.pixels {
        let luma = (0.2126 * px[0] as f64 + 0.7152 * px[1] as f64 + 0.0722 * px[2] as f64) / 255.0;
        sum += luma;
        sum_sq += luma * luma;
    }
    let n = img.pixels.len().max(1) as f64;
    let mean = sum / n;
    let stddev = (sum_sq / n - mean * mean).max(0.0).sqrt();
    (img.w, img.h, mean, stddev)
}

#[test]
fn mesh_terrain_cooks_navigates_and_renders_natively_on_standard_and_compact() {
    let tmp = TempDir::new("phase1");
    let project_dir = tmp.0.join("terrain_world");
    let player = player_bin();

    let created = call_ok(
        &tmp.0,
        &player,
        None,
        "project.create",
        json!({ "path": project_dir, "template": "blank", "requestKey": "create-1" }),
    );
    let rev0 = created["revision"].as_str().unwrap().to_string();
    let opened = call_ok(
        &tmp.0,
        &player,
        None,
        "session.open",
        json!({ "project": project_dir, "requestKey": "open-1" }),
    );
    let sid = opened["session"].as_str().unwrap().to_string();
    let _guard = SessionGuard {
        state_root: tmp.0.clone(),
        player_bin: player.clone(),
        session: sid.clone(),
    };

    // Disable legacy heightfield completely (`form: "void"`), configure lighting,
    // navigation, and a scenic overview camera looking across chunk borders.
    let patched = call_ok(
        &tmp.0,
        &player,
        Some(&sid),
        "scene.patch",
        json!({
            "base": rev0,
            "requestKey": "setup-1",
            "ops": [
                { "op": "terrain.configure", "value": { "form": "void", "water": "dry" } },
                { "op": "game.set", "field": "environment.sun", "value": [0.55, 0.72, 0.42] },
                { "op": "game.set", "field": "environment.sunStrength", "value": 3.5 },
                { "op": "game.set", "field": "play", "value": {
                    "physics": { "gravity": [0, -9.81, 0] },
                    "navigation": { "bounds": [-56, -56, 56, 56], "cell": 1.0 }
                }},
                { "op": "create", "id": "cam_overview", "components": {
                    "Transform": { "translation": [0, 42, 86] },
                    "Camera": { "fov": 52, "nearMeters": 0.2, "farMeters": 400, "target": [0, 10, 0] }
                }}
            ]
        }),
    );
    let rev1 = patched["revision"].as_str().unwrap().to_string();

    // Build a 2x2 spatial partition (128x128 m) 3D Mesh Terrain with steep rocky
    // ridges, soft meadow slopes, and scree/soil layering.
    let built = call_ok(
        &tmp.0,
        &player,
        Some(&sid),
        "terrain.build",
        json!({
            "base": rev1,
            "requestKey": "terrain-1",
            "spec": {
                "id": "alpine_basin",
                "seed": 17,
                "bounds": { "min": [-64, -64], "max": [64, 64], "minY": -20, "maxY": 80 },
                "partitionSize": 64,
                "resolution": "draft",
                "materials": [
                    { "id": "meadow", "color": "#4f7a3d", "roughness": 0.90, "triplanarMeters": 4.0, "walkable": true },
                    { "id": "cliff_rock", "color": "#6d6860", "roughness": 0.84, "triplanarMeters": 6.0, "walkable": false },
                    { "id": "scree", "color": "#8b8375", "roughness": 0.92, "triplanarMeters": 3.5, "walkable": true },
                    { "id": "snow", "color": "#dde4ec", "roughness": 0.65, "triplanarMeters": 5.0, "walkable": true }
                ],
                "modifiers": [
                    { "kind": "landform", "primitive": "fbm", "amplitude": 16, "wavelength": 72, "octaves": 4, "offsetY": 6 },
                    { "kind": "landform", "primitive": "ridged", "blend": "add", "amplitude": 18, "wavelength": 56, "octaves": 4 },
                    {
                        "kind": "weights",
                        "rules": [
                            { "material": "meadow", "strength": 1.0, "maxSlopeDeg": 28 },
                            { "material": "scree", "strength": 0.9, "minSlopeDeg": 24, "maxSlopeDeg": 42 },
                            { "material": "cliff_rock", "strength": 1.0, "minSlopeDeg": 36 },
                            { "material": "snow", "strength": 0.95, "minElevation": 20, "maxSlopeDeg": 48 }
                        ]
                    }
                ]
            }
        }),
    );
    let rev2 = built["revision"].as_str().unwrap().to_string();
    let details = &built["details"];
    assert_eq!(details["cooked"], json!(true));
    assert_eq!(details["partitionCount"], json!(4));
    assert!(details["totalTriangles"].as_u64().unwrap() > 100);
    assert!(details["totalCollisionTriangles"].as_u64().unwrap() > 100);
    assert!(
        details["materialInstances"].as_array().unwrap().len() <= 4,
        "expected deduplicated material instances: {details}"
    );

    // Inspect the baked 3D walk-mesh and sample exact surface heights across
    // the X=0 / Z=0 chunk seam using `terrain.sample3d` (legacy heightfield is `void`!).
    let nav_info = call_ok(
        &tmp.0,
        &player,
        Some(&sid),
        "navigation.inspect",
        json!({ "revision": rev2 }),
    );
    assert!(
        nav_info["stats"]["accepted"].as_u64().unwrap() > 1000,
        "expected >1000 walkable cells baked on 3D mesh terrain: {nav_info}"
    );
    assert_eq!(nav_info["staticBodies"], json!(4));

    let sampled = call_ok(
        &tmp.0,
        &player,
        Some(&sid),
        "terrain.sample3d",
        json!({
            "revision": rev2,
            "id": "alpine_basin",
            "points": [
                [-24, -24], [-18, -18], [-30, -16], [-12, -28],
                [24, 24], [18, 18], [30, 16], [12, 28]
            ]
        }),
    );
    let rows = sampled["samples"].as_array().unwrap();
    let pick_flat = |slice: &[Value]| -> Value {
        slice
            .iter()
            .min_by(|a, b| {
                a["slopeDeg"]
                    .as_f64()
                    .unwrap()
                    .total_cmp(&b["slopeDeg"].as_f64().unwrap())
            })
            .unwrap()["point"]
            .clone()
    };
    let from_pt = pick_flat(&rows[0..4]);
    let to_pt = pick_flat(&rows[4..8]);

    let nav_route = call_ok(
        &tmp.0,
        &player,
        Some(&sid),
        "navigation.route",
        json!({
            "revision": rev2,
            "from": from_pt,
            "to": to_pt
        }),
    );
    assert_eq!(
        nav_route["reachable"],
        json!(true),
        "3D mesh terrain partitions must be walkable across chunk borders: {nav_route}"
    );

    // Render natively on Standard (Visibility Buffer + Thin G-Buffer custom triplanar)
    // and Compact WebGPU profiles!
    for (profile, key) in [("standard", "cap-std"), ("compact", "cap-cmp")] {
        let cap = call_ok(
            &tmp.0,
            &player,
            Some(&sid),
            "render.capture",
            json!({
                "revision": rev2,
                "camera": "cam_overview",
                "resolution": [480, 270],
                "profile": profile,
                "backend": "native",
                "requestKey": key
            }),
        );
        assert_eq!(cap["backend"], json!("native"), "{profile} should run natively");
        assert!(cap["image"]["id"].is_string(), "missing image artifact id: {cap}");
        let img_path = PathBuf::from(
            cap["previews"][0]
                .as_str()
                .unwrap_or_else(|| panic!("missing preview path in {cap}")),
        );
        if let Ok(copy_to) = std::env::var("PE_TERRAIN_SAVE_PREVIEW")
            && profile == "standard"
        {
            let _ = fs::copy(&img_path, copy_to);
        }
        let (w, h, mean, stddev) = image_stats(&img_path);
        eprintln!(
            "Phase 1 {profile} native capture: {} ({w}x{h}, mean={mean:.3}, stddev={stddev:.3}, camera={})",
            img_path.display(),
            cap["camera"]
        );
        assert_eq!((w, h), (480, 270));
        assert!(
            mean > 0.05 && mean < 0.95 && stddev > 0.04,
            "{profile} terrain capture looks blank/flat (mean={mean:.4}, stddev={stddev:.4})"
        );
    }
}

#[test]
fn eroded_alpine_valley_uses_gpu_erosion_and_physical_masks() {
    let tmp = TempDir::new("phase2-erosion");
    let project_dir = tmp.0.join("eroded_valley");
    let player = player_bin();

    let created = call_ok(
        &tmp.0,
        &player,
        None,
        "project.create",
        json!({ "path": project_dir, "template": "blank", "requestKey": "create-e1" }),
    );
    let rev0 = created["revision"].as_str().unwrap().to_string();
    let opened = call_ok(
        &tmp.0,
        &player,
        None,
        "session.open",
        json!({ "project": project_dir, "requestKey": "open-e1" }),
    );
    let sid = opened["session"].as_str().unwrap().to_string();
    let _guard = SessionGuard {
        state_root: tmp.0.clone(),
        player_bin: player.clone(),
        session: sid.clone(),
    };

    let patched = call_ok(
        &tmp.0,
        &player,
        Some(&sid),
        "scene.patch",
        json!({
            "base": rev0,
            "requestKey": "setup-e1",
            "ops": [
                { "op": "terrain.configure", "value": { "form": "void", "water": "dry" } },
                { "op": "game.set", "field": "environment.sun", "value": [0.62, 0.58, 0.52] },
                { "op": "game.set", "field": "environment.sunStrength", "value": 3.8 },
                { "op": "create", "id": "cam_valley", "components": {
                    "Transform": { "translation": [0, 56, 108] },
                    "Camera": { "fov": 50, "nearMeters": 0.2, "farMeters": 500, "target": [0, 14, 0] }
                }}
            ]
        }),
    );
    let rev1 = patched["revision"].as_str().unwrap().to_string();

    let built = call_ok(
        &tmp.0,
        &player,
        Some(&sid),
        "terrain.build",
        json!({
            "base": rev1,
            "requestKey": "erode-1",
            "spec": {
                "id": "eroded_peaks",
                "seed": 31,
                "bounds": { "min": [-96, -96], "max": [96, 96], "minY": -24, "maxY": 120 },
                "partitionSize": 64,
                "resolution": "author",
                "materials": [
                    { "id": "alpine_grass", "color": "#4c743a", "roughness": 0.90, "triplanarMeters": 4.0, "walkable": true },
                    { "id": "bedrock", "color": "#615c56", "roughness": 0.82, "triplanarMeters": 6.0, "walkable": false },
                    { "id": "talus_scree", "color": "#877e71", "roughness": 0.92, "triplanarMeters": 3.5, "walkable": true },
                    { "id": "alluvium", "color": "#7b6549", "roughness": 0.88, "triplanarMeters": 4.0, "walkable": true }
                ],
                "modifiers": [
                    { "kind": "landform", "primitive": "ridged", "amplitude": 46, "wavelength": 110, "octaves": 5, "offsetY": 10 },
                    { "kind": "landform", "primitive": "valley", "blend": "add", "amplitude": 18, "wavelength": 96, "octaves": 4 },
                    {
                        "kind": "erosion",
                        "iterations": 80,
                        "hydraulic": {
                            "enabled": true,
                            "rainRate": 0.025,
                            "evaporation": 0.02,
                            "sedimentCapacity": 1.6,
                            "erosionRate": 0.35,
                            "depositionRate": 0.3,
                            "bedrockDepth": 10.0,
                            "strataStrength": 0.35
                        },
                        "thermal": {
                            "enabled": true,
                            "talusAngleDeg": 36.0,
                            "rate": 0.3,
                            "crumble": 0.15
                        }
                    },
                    {
                        "kind": "weights",
                        "rules": [
                            { "material": "alpine_grass", "strength": 1.0, "maxSlopeDeg": 30 },
                            { "material": "bedrock", "strength": 1.0, "minSlopeDeg": 34 },
                            { "material": "bedrock", "strength": 0.95, "minWear": 0.35 },
                            { "material": "talus_scree", "strength": 0.9, "minTalus": 0.25 },
                            { "material": "alluvium", "strength": 0.95, "minSediment": 0.25 },
                            { "material": "alluvium", "strength": 0.85, "minFlow": 0.45 }
                        ]
                    }
                ]
            }
        }),
    );
    let rev2 = built["revision"].as_str().unwrap().to_string();
    let details = &built["details"];
    assert_eq!(details["cooked"], json!(true));
    assert_eq!(details["partitionCount"], json!(9));
    assert_eq!(
        details["erosionBackend"],
        json!("gpu"),
        "expected GPU WGSL erosion on warm native preview worker: {details}"
    );
    let pass = &details["erosionPasses"][0];
    assert!(pass["maxWear"].as_f64().unwrap() > 0.01, "expected hydraulic wear: {pass}");
    assert!(pass["maxSediment"].as_f64().unwrap() > 0.001, "expected sediment deposition: {pass}");
    assert!(pass["maxTalus"].as_f64().unwrap() > 0.01, "expected thermal talus: {pass}");

    // Sample a grid of points via `terrain.sample3d` and verify derived physical masks
    // (`flow`, `wear`, `sediment`, `talus`, `wetness`, `skyOcclusion`) are populated!
    let mut query_pts = Vec::new();
    for iz in -3..=3 {
        for ix in -3..=3 {
            query_pts.push(json!([ix * 24, iz * 24]));
        }
    }
    let sampled = call_ok(
        &tmp.0,
        &player,
        Some(&sid),
        "terrain.sample3d",
        json!({
            "revision": rev2,
            "id": "eroded_peaks",
            "points": query_pts
        }),
    );
    let rows = sampled["samples"].as_array().unwrap();
    let max_mask = |key: &str| -> f64 {
        rows.iter()
            .map(|r| r["masks"][key].as_f64().unwrap_or(0.0))
            .fold(0.0, f64::max)
    };
    assert!(max_mask("flow") > 0.2, "expected non-trivial flow mask");
    assert!(max_mask("wear") > 0.1, "expected non-trivial wear mask");
    assert!(max_mask("sediment") > 0.1, "expected non-trivial sediment mask");
    assert!(max_mask("talus") > 0.1, "expected non-trivial talus mask");
    assert!(max_mask("wetness") > 0.2, "expected non-trivial wetness mask");
    assert!(max_mask("skyOcclusion") > 0.5, "expected open ridge sky visibility");

    // Capture the eroded valley natively on the same warm GPU worker!
    let cap = call_ok(
        &tmp.0,
        &player,
        Some(&sid),
        "render.capture",
        json!({
            "revision": rev2,
            "camera": "cam_valley",
            "resolution": [640, 360],
            "profile": "standard",
            "backend": "native",
            "requestKey": "erode-cap-1"
        }),
    );
    assert_eq!(cap["backend"], json!("native"));
    let img_path = PathBuf::from(cap["previews"][0].as_str().expect("preview path"));
    if let Ok(copy_to) = std::env::var("PE_TERRAIN_SAVE_ERODED_PREVIEW") {
        let _ = fs::copy(&img_path, copy_to);
    }
    let (w, h, mean, stddev) = image_stats(&img_path);
    eprintln!(
        "Phase 2 eroded native capture: {} ({w}x{h}, mean={mean:.3}, stddev={stddev:.3}, backend={}, wear={:.2}, sed={:.2}, talus={:.2})",
        img_path.display(),
        details["erosionBackend"],
        pass["maxWear"].as_f64().unwrap(),
        pass["maxSediment"].as_f64().unwrap(),
        pass["maxTalus"].as_f64().unwrap(),
    );
    assert_eq!((w, h), (640, 360));
    assert!(
        mean > 0.05 && mean < 0.95 && stddev > 0.04,
        "eroded terrain capture looks blank/flat (mean={mean:.4}, stddev={stddev:.4})"
    );
}

#[test]
fn volumetric_cave_arch_and_overhang_navigates_and_renders_natively() {
    let tmp = TempDir::new("phase3-volumetric");
    let project_dir = tmp.0.join("cave_arch_world");
    let player = player_bin();

    let created = call_ok(
        &tmp.0,
        &player,
        None,
        "project.create",
        json!({ "path": project_dir, "template": "blank", "requestKey": "create-v1" }),
    );
    let rev0 = created["revision"].as_str().unwrap().to_string();
    let opened = call_ok(
        &tmp.0,
        &player,
        None,
        "session.open",
        json!({ "project": project_dir, "requestKey": "open-v1" }),
    );
    let sid = opened["session"].as_str().unwrap().to_string();
    let _guard = SessionGuard {
        state_root: tmp.0.clone(),
        player_bin: player.clone(),
        session: sid.clone(),
    };

    let patched = call_ok(
        &tmp.0,
        &player,
        Some(&sid),
        "scene.patch",
        json!({
            "base": rev0,
            "requestKey": "setup-v1",
            "ops": [
                { "op": "terrain.configure", "value": { "form": "void", "water": "dry" } },
                { "op": "game.set", "field": "environment.sun", "value": [0.58, 0.65, 0.48] },
                { "op": "game.set", "field": "environment.sunStrength", "value": 3.6 },
                { "op": "game.set", "field": "play", "value": {
                    "physics": { "gravity": [0, -9.81, 0] },
                    "navigation": { "bounds": [-58, -58, 58, 58], "cell": 1.0 }
                }},
                { "op": "create", "id": "cam_vol", "components": {
                    "Transform": { "translation": [28, 22, 54] },
                    "Camera": { "fov": 52, "nearMeters": 0.2, "farMeters": 400, "target": [-2, 8, -4] }
                }}
            ]
        }),
    );
    let rev1 = patched["revision"].as_str().unwrap().to_string();

    // Build a 128x128 m terrain with:
    // 1. A raised ridge plateau along Z = -6..10 (height ~16 m)
    // 2. A walkable 3D cave tunnel bored straight through the ridge from (-28, 4.5, 0) to (28, 4.5, 0)
    // 3. A natural stone sea arch spanning over the front valley from (-18, 0, 22) to (18, 0, 22)
    // 4. An overhanging cliff ledge on the north-west flank
    let built = call_ok(
        &tmp.0,
        &player,
        Some(&sid),
        "terrain.build",
        json!({
            "base": rev1,
            "requestKey": "vol-1",
            "spec": {
                "id": "cavern_coast",
                "seed": 11,
                "bounds": { "min": [-64, -64], "max": [64, 64], "minY": -16, "maxY": 64 },
                "partitionSize": 64,
                "resolution": "author",
                "materials": [
                    { "id": "meadow", "color": "#4c7a3b", "roughness": 0.90, "triplanarMeters": 4.0, "walkable": true },
                    { "id": "cliff_rock", "color": "#6f6960", "roughness": 0.84, "triplanarMeters": 5.0, "walkable": false },
                    { "id": "cave_stone", "color": "#454240", "roughness": 0.88, "triplanarMeters": 3.5, "walkable": false },
                    { "id": "cave_floor", "color": "#7b6c58", "roughness": 0.92, "triplanarMeters": 3.0, "walkable": true }
                ],
                "regions": [
                    {
                        "id": "central_hill",
                        "shape": { "type": "rect", "min": [-20, -16], "max": [20, 12] },
                        "falloff": 10
                    }
                ],
                "modifiers": [
                    { "kind": "landform", "primitive": "flat", "amplitude": 0, "offsetY": 1.5 },
                    {
                        "kind": "landform",
                        "primitive": "flat",
                        "blend": "add",
                        "amplitude": 0,
                        "offsetY": 16,
                        "region": "central_hill"
                    },
                    {
                        "kind": "landform",
                        "primitive": "fbm",
                        "blend": "add",
                        "amplitude": 3.5,
                        "wavelength": 36,
                        "octaves": 3,
                        "region": "central_hill"
                    },
                    {
                        "kind": "cave",
                        "id": "smuggler_tunnel",
                        "points": [[-32, 4.5, -2], [0, 4.5, -2], [32, 4.5, -2]],
                        "radius": 4.2,
                        "floorFlatness": 0.9,
                        "roughnessAmplitude": 0.25,
                        "roughnessWavelength": 4.5,
                        "wallMaterial": "cave_stone",
                        "floorMaterial": "cave_floor"
                    },
                    {
                        "kind": "arch",
                        "id": "coastal_arch",
                        "start": [-16, 1.0, 22],
                        "end": [16, 1.0, 22],
                        "rise": 11.0,
                        "thickness": 3.0,
                        "width": 5.5,
                        "roughnessAmplitude": 0.25,
                        "material": "cliff_rock"
                    },
                    {
                        "kind": "overhang",
                        "id": "west_ledge",
                        "points": [[-38, -28], [-22, -28]],
                        "baseY": 2.0,
                        "crestY": 14.0,
                        "depth": 4.5,
                        "lipThickness": 2.8,
                        "direction": [0, 1],
                        "roughnessAmplitude": 0.2,
                        "material": "cliff_rock"
                    },
                    {
                        "kind": "weights",
                        "rules": [
                            { "material": "meadow", "strength": 1.0, "maxSlopeDeg": 32 },
                            { "material": "cliff_rock", "strength": 1.0, "minSlopeDeg": 36 },
                            { "material": "cave_stone", "strength": 1.0, "caveInterior": true },
                            { "material": "cave_stone", "strength": 1.0, "ceiling": true }
                        ]
                    }
                ]
            }
        }),
    );
    let rev2 = built["revision"].as_str().unwrap().to_string();
    let details = &built["details"];
    assert_eq!(details["cooked"], json!(true));
    assert_eq!(details["partitionCount"], json!(4));
    assert!(
        details["plan"]["volumetricPartitions"].as_u64().unwrap() >= 2,
        "expected volumetric SDF partitions for cave/arch/overhang: {details}"
    );

    // Verify multi-hit vertical columns at both the cave center (0, -2) and arch apex (0, 22)!
    let sampled = call_ok(
        &tmp.0,
        &player,
        Some(&sid),
        "terrain.sample3d",
        json!({
            "revision": rev2,
            "id": "cavern_coast",
            "points": [[0, -2], [0, 22]]
        }),
    );
    let cave_hits = sampled["samples"][0]["hits"].as_array().expect("cave hits");
    let arch_hits = sampled["samples"][1]["hits"].as_array().expect("arch hits");
    assert!(
        cave_hits.len() >= 3,
        "expected >=3 vertical hits at cave center (floor, ceiling, hilltop), got {cave_hits:?}"
    );
    assert!(
        arch_hits.len() >= 3,
        "expected >=3 vertical hits at arch apex (ground, underside, bridge top), got {arch_hits:?}"
    );
    let has_ceiling = cave_hits
        .iter()
        .any(|h| h["normal"][1].as_f64().unwrap_or(0.0) < -0.5);
    assert!(has_ceiling, "expected inverted ceiling normal in cave column: {cave_hits:?}");

    // Verify `pe-navigation` routes a walkable path straight through the 3D cave tunnel
    // from outside the west portal (-30, 1.5, -2) to outside the east portal (30, 1.5, -2)!
    let tunnel_route = call_ok(
        &tmp.0,
        &player,
        Some(&sid),
        "navigation.route",
        json!({
            "revision": rev2,
            "from": [-30, 1.8, -2],
            "to": [30, 1.8, -2]
        }),
    );
    assert_eq!(
        tunnel_route["reachable"],
        json!(true),
        "3D cave tunnel must be walkable end-to-end via pe-navigation: {tunnel_route}"
    );

    // Capture the 3D cave + arch + overhang scene natively on Metal GPU!
    let cap = call_ok(
        &tmp.0,
        &player,
        Some(&sid),
        "render.capture",
        json!({
            "revision": rev2,
            "camera": "cam_vol",
            "resolution": [640, 360],
            "profile": "standard",
            "backend": "native",
            "requestKey": "vol-cap-1"
        }),
    );
    assert_eq!(cap["backend"], json!("native"));
    let img_path = PathBuf::from(cap["previews"][0].as_str().expect("preview path"));
    if let Ok(copy_to) = std::env::var("PE_TERRAIN_SAVE_VOLUMETRIC_PREVIEW") {
        let _ = fs::copy(&img_path, copy_to);
    }
    let (w, h, mean, stddev) = image_stats(&img_path);
    eprintln!(
        "Phase 3 volumetric native capture: {} ({w}x{h}, mean={mean:.3}, stddev={stddev:.3}, caveHits={}, archHits={})",
        img_path.display(),
        cave_hits.len(),
        arch_hits.len()
    );
    assert_eq!((w, h), (640, 360));
    assert!(
        mean > 0.05 && mean < 0.95 && stddev > 0.04,
        "volumetric terrain capture looks blank/flat (mean={mean:.4}, stddev={stddev:.4})"
    );
}

#[test]
fn coastal_island_constraints_pcg_coupling_and_topo_inspect() {
    let tmp = TempDir::new("phase4-coastal-island");
    let project_dir = tmp.0.join("coastal_island");
    let player = player_bin();

    let created = call_ok(
        &tmp.0,
        &player,
        None,
        "project.create",
        json!({ "path": project_dir, "template": "blank", "requestKey": "create-p4" }),
    );
    let rev0 = created["revision"].as_str().unwrap().to_string();
    let opened = call_ok(
        &tmp.0,
        &player,
        None,
        "session.open",
        json!({ "project": project_dir, "requestKey": "open-p4" }),
    );
    let sid = opened["session"].as_str().unwrap().to_string();
    let _guard = SessionGuard {
        state_root: tmp.0.clone(),
        player_bin: player.clone(),
        session: sid.clone(),
    };

    let patched = call_ok(
        &tmp.0,
        &player,
        Some(&sid),
        "scene.patch",
        json!({
            "base": rev0,
            "requestKey": "setup-p4",
            "ops": [
                { "op": "terrain.configure", "value": { "form": "void", "water": "dry" } },
                { "op": "game.set", "field": "environment.sun", "value": [0.58, 0.66, 0.48] },
                { "op": "game.set", "field": "environment.sunStrength", "value": 3.6 },
                { "op": "create", "id": "cam_island", "components": {
                    "Transform": { "translation": [-96, 86, 132] },
                    "Camera": { "fov": 48, "nearMeters": 0.3, "farMeters": 600, "target": [0, 14, 0] }
                }}
            ]
        }),
    );
    let rev1 = patched["revision"].as_str().unwrap().to_string();

    let built = call_ok(
        &tmp.0,
        &player,
        Some(&sid),
        "terrain.build",
        json!({
            "base": rev1,
            "requestKey": "island-p4",
            "spec": {
                "id": "coastal_island",
                "seed": 42,
                "bounds": { "min": [-128, -128], "max": [128, 128], "minY": -24, "maxY": 120 },
                "partitionSize": 64,
                "resolution": "author",
                "materials": [
                    { "id": "meadow", "color": "#4f7c3c", "roughness": 0.90, "triplanarMeters": 4.0, "walkable": true },
                    { "id": "cliff_rock", "color": "#645f59", "roughness": 0.84, "triplanarMeters": 6.0, "walkable": false },
                    { "id": "gravel", "color": "#a8987e", "roughness": 0.90, "triplanarMeters": 3.0, "walkable": true },
                    { "id": "river_sand", "color": "#c9b385", "roughness": 0.88, "triplanarMeters": 3.5, "walkable": true },
                    { "id": "cave_floor", "color": "#58514a", "roughness": 0.86, "triplanarMeters": 3.0, "walkable": true }
                ],
                "regions": [
                    {
                        "id": "watchtower_ridge",
                        "shape": { "type": "circle", "center": [0, -28], "radius": 13 },
                        "falloff": 8
                    },
                    {
                        "id": "harbor_village",
                        "shape": { "type": "circle", "center": [-44, 46], "radius": 14 },
                        "falloff": 8
                    },
                    {
                        "id": "east_bluff",
                        "shape": { "type": "circle", "center": [48, 22], "radius": 24 },
                        "falloff": 10
                    }
                ],
                "modifiers": [
                    { "kind": "landform", "primitive": "island", "amplitude": 46, "wavelength": 150, "octaves": 4, "offsetY": 2 },
                    { "kind": "landform", "primitive": "ridged", "blend": "add", "amplitude": 12, "wavelength": 72, "octaves": 3 },
                    {
                        "kind": "erosion",
                        "iterations": 48,
                        "hydraulic": {
                            "enabled": true,
                            "rainRate": 0.02,
                            "evaporation": 0.02,
                            "sedimentCapacity": 1.4,
                            "erosionRate": 0.3,
                            "depositionRate": 0.25,
                            "bedrockDepth": 10.0,
                            "strataStrength": 0.25
                        },
                        "thermal": {
                            "enabled": true,
                            "talusAngleDeg": 37.0,
                            "rate": 0.25,
                            "crumble": 0.1
                        }
                    },
                    {
                        "kind": "pad",
                        "id": "harbor_pad",
                        "region": "harbor_village",
                        "skirtSlopeDeg": 28,
                        "material": "gravel"
                    },
                    {
                        "kind": "pad",
                        "id": "watchtower_pad",
                        "region": "watchtower_ridge",
                        "skirtSlopeDeg": 30,
                        "material": "gravel"
                    },
                    {
                        "kind": "road",
                        "id": "switchback_road",
                        "from": "harbor_pad",
                        "to": "watchtower_pad",
                        "width": 5.0,
                        "maxGrade": 0.09,
                        "autoSwitchback": true,
                        "bankSlopeDeg": 36,
                        "material": "gravel",
                        "clearanceMargin": 2.5
                    },
                    {
                        "kind": "river",
                        "id": "island_river",
                        "source": {
                            "mode": "spline",
                            "points": [[-10, -14], [-8, 14], [4, 42], [18, 76], [28, 108]]
                        },
                        "width": 6.0,
                        "depth": 2.2,
                        "bankSlopeDeg": 32,
                        "monotonic": true,
                        "bedMaterial": "river_sand",
                        "bankMaterial": "river_sand"
                    },
                    {
                        "kind": "cave",
                        "id": "smuggler_cave",
                        "points": [[24, 10, 12], [44, 10, 18], [66, 10, 24]],
                        "radius": 4.2,
                        "radii": [4.6, 3.6, 4.6],
                        "floorFlatness": 0.85,
                        "roughnessAmplitude": 0.12,
                        "wallMaterial": "cliff_rock",
                        "floorMaterial": "cave_floor"
                    },
                    {
                        "kind": "weights",
                        "rules": [
                            { "material": "meadow", "strength": 1.0, "maxSlopeDeg": 30 },
                            { "material": "cliff_rock", "strength": 1.0, "minSlopeDeg": 35 },
                            { "material": "cliff_rock", "strength": 0.9, "minWear": 0.4 },
                            { "material": "river_sand", "strength": 0.85, "minWetness": 0.75, "maxSlopeDeg": 22 },
                            { "material": "cliff_rock", "strength": 1.0, "caveInterior": true, "ceiling": true }
                        ]
                    }
                ]
            }
        }),
    );
    let rev2 = built["revision"].as_str().unwrap().to_string();
    let details = &built["details"];
    assert_eq!(details["cooked"], json!(true));
    assert_eq!(details["partitionCount"], json!(16));

    // Verify self-solving gameplay constraint reports returned on build.
    let constraints = &details["constraints"];
    let pads = constraints["pads"].as_array().expect("pad reports");
    assert_eq!(pads.len(), 2, "expected 2 pads: {constraints}");
    for pad in pads {
        assert!(
            pad["maxInteriorSlopeDeg"].as_f64().unwrap() <= 2.5,
            "pad should be flat inside: {pad}"
        );
    }
    let roads = constraints["roads"].as_array().expect("road reports");
    assert_eq!(roads.len(), 1);
    assert_eq!(
        roads[0]["compliant"],
        json!(true),
        "auto-switchback road must stay within maxGrade=0.09: {}",
        roads[0]
    );
    assert!(
        roads[0]["maxGradeObserved"].as_f64().unwrap() <= 0.095,
        "road maxGradeObserved exceeded limit: {}",
        roads[0]
    );
    let rivers = constraints["rivers"].as_array().expect("river reports");
    assert_eq!(rivers.len(), 1);
    assert_eq!(rivers[0]["monotonicVerified"], json!(true));
    assert!(
        rivers[0]["waterSurface"].as_array().unwrap().len() >= 10,
        "expected exported river waterSurface polyline"
    );

    // Inspect terrain with annotated 2x2 Composite topographic PNG, named sightline,
    // and cross-section elevation profile!
    let inspected = call_ok(
        &tmp.0,
        &player,
        Some(&sid),
        "terrain.inspect",
        json!({
            "revision": rev2,
            "id": "coastal_island",
            "topo": true,
            "topoMode": "composite",
            "topoSize": 512,
            "contourInterval": 4.0,
            "minCaveHeadroom": 2.2,
            "sightlines": [
                {
                    "name": "watchtower_to_harbor",
                    "from": "watchtower_pad",
                    "to": "harbor_pad",
                    "eyeHeight": 6.0
                }
            ],
            "profiles": [
                {
                    "name": "ridge_to_harbor",
                    "from": "watchtower_pad",
                    "to": "harbor_pad",
                    "steps": 48
                }
            ]
        }),
    );
    assert_eq!(
        inspected["audit"]["ok"],
        json!(true),
        "coastal island audit should pass cleanly: {}",
        inspected["audit"]
    );
    assert_eq!(inspected["profiles"].as_array().unwrap().len(), 1);
    let topo_path = PathBuf::from(
        inspected["topoPath"]
            .as_str()
            .expect("terrain.inspect topoPath"),
    );
    assert!(topo_path.is_file(), "topo PNG must exist at {}", topo_path.display());
    if let Ok(copy_to) = std::env::var("PE_TERRAIN_SAVE_PHASE4_TOPO") {
        let _ = fs::copy(&topo_path, copy_to);
    }
    let (tw, th, tmean, tstd) = image_stats(&topo_path);
    assert_eq!((tw, th), (512, 512));
    assert!(
        tmean > 0.05 && tmean < 0.95 && tstd > 0.05,
        "topo PNG looks blank/flat: mean={tmean:.3}, stddev={tstd:.3}"
    );

    // Verify `scene.audit` seamlessly runs the `pe-terrain` check via AuthorPlugin!
    let scene_audit = call_ok(
        &tmp.0,
        &player,
        Some(&sid),
        "scene.audit",
        json!({
            "revision": rev2,
            "checks": ["terrain"]
        }),
    );
    assert_eq!(
        scene_audit["ok"],
        json!(true),
        "scene.audit terrain check failed: {scene_audit}"
    );
    assert_eq!(scene_audit["summary"]["terrainIssues"], json!(0));
    assert_eq!(scene_audit["checks"]["terrain"]["count"], json!(1));

    // Verify 3D terrain <-> pe-pcg coupling via `geometry.scatter`:
    // 1) Outdoor meadow biome scatter avoiding the carved switchback road corridor
    // 2) Cave interior floor scatter (`surfaceMode: "caveFloor"`, `caveInterior: true`)
    // 3) Cave ceiling stalactite scatter (`surfaceMode: "ceiling"`, `caveInterior: true`)
    let scattered = call_ok(
        &tmp.0,
        &player,
        Some(&sid),
        "geometry.scatter",
        json!({
            "revision": rev2,
            "items": [
                {
                    "state": { "seed": 11 },
                    "bounds": [-90, -80, 70, 80],
                    "count": 80,
                    "spacing": 4.0,
                    "surfaceMode": "top",
                    "terrainMaterial": "meadow",
                    "maxSlopeDegrees": 32,
                    "avoidRoads": true
                },
                {
                    "state": { "seed": 22 },
                    "bounds": [28, 12, 60, 26],
                    "count": 24,
                    "spacing": 1.2,
                    "surfaceMode": "caveFloor",
                    "caveInterior": true,
                    "maxSlopeDegrees": 40
                },
                {
                    "state": { "seed": 33 },
                    "bounds": [28, 12, 60, 26],
                    "count": 24,
                    "spacing": 1.2,
                    "surfaceMode": "ceiling",
                    "caveInterior": true,
                    "alignNormal": true
                }
            ],
            "slice": { "offset": 0, "limit": 64 }
        }),
    );
    let scatter_rows = scattered["rows"].as_array().expect("scatter rows");
    assert_eq!(scatter_rows.len(), 3);
    let meadow_count = scatter_rows[0]["accepted"].as_u64().unwrap_or(0);
    let cave_floor_count = scatter_rows[1]["accepted"].as_u64().unwrap_or(0);
    let cave_ceil_count = scatter_rows[2]["accepted"].as_u64().unwrap_or(0);
    assert!(
        meadow_count >= 10,
        "expected >=10 meadow scatter placements on 3D mesh terrain, got: {}",
        scatter_rows[0]
    );
    assert!(
        cave_floor_count >= 3,
        "expected >=3 cave floor scatter placements inside 3D smuggler_cave, got: {}",
        scatter_rows[1]
    );
    assert!(
        cave_ceil_count >= 3,
        "expected >=3 cave ceiling scatter placements inside 3D smuggler_cave, got: {}",
        scatter_rows[2]
    );

    // Verify none of the meadow placements landed on the road corridor!
    let meadow_pts: Vec<Value> = scatter_rows[0]["placements"]
        .as_array()
        .unwrap()
        .iter()
        .take(32)
        .map(|p| json!([p["transform"]["translation"][0], p["transform"]["translation"][2]]))
        .collect();
    let road_check = call_ok(
        &tmp.0,
        &player,
        Some(&sid),
        "terrain.sample3d",
        json!({
            "revision": rev2,
            "id": "coastal_island",
            "points": meadow_pts
        }),
    );
    for sample in road_check["samples"].as_array().unwrap() {
        assert!(
            sample["roadMask"].as_f64().unwrap_or(0.0) <= 0.25,
            "meadow scatter with avoidRoads:true placed an instance on the road: {sample}"
        );
    }

    // Verify cave ceiling placements are inverted (oriented hanging downward).
    for p in scatter_rows[2]["placements"].as_array().unwrap().iter().take(8) {
        let r = p["transform"]["rotation"].as_array().unwrap();
        let qx = r[0].as_f64().unwrap();
        let qz = r[2].as_f64().unwrap();
        let up_y = 1.0 - 2.0 * (qx * qx + qz * qz);
        assert!(
            up_y < -0.25,
            "ceiling scatter placement should align local +Y downward, got up_y={up_y:.3} in {p}"
        );
    }

    // Native Metal GPU 3D overview render of the full coastal island!
    let cap = call_ok(
        &tmp.0,
        &player,
        Some(&sid),
        "render.capture",
        json!({
            "revision": rev2,
            "camera": "cam_island",
            "resolution": [640, 360],
            "profile": "standard",
            "backend": "native",
            "requestKey": "p4-cap-1"
        }),
    );
    assert_eq!(cap["backend"], json!("native"));
    let img_path = PathBuf::from(cap["previews"][0].as_str().expect("preview path"));
    if let Ok(copy_to) = std::env::var("PE_TERRAIN_SAVE_PHASE4_PREVIEW") {
        let _ = fs::copy(&img_path, copy_to);
    }
    let (w, h, mean, stddev) = image_stats(&img_path);
    eprintln!(
        "Phase 4 coastal island: render={} ({w}x{h}, mean={mean:.3}, std={stddev:.3}), topo={} ({tw}x{th}), switchbacks={}, maxGrade={:.4}, scatter=[meadow={meadow_count}, caveFloor={cave_floor_count}, caveCeil={cave_ceil_count}]",
        img_path.display(),
        topo_path.display(),
        roads[0]["switchbackCount"],
        roads[0]["maxGradeObserved"].as_f64().unwrap_or(0.0),
    );
    assert_eq!((w, h), (640, 360));
    assert!(
        mean > 0.05 && mean < 0.95 && stddev > 0.04,
        "Phase 4 island capture looks blank/flat (mean={mean:.4}, stddev={stddev:.4})"
    );
}

#[test]
fn bench_alpine_gpu_erosion_matches_canonical_cpu_and_sample3d() {
    let tmp = TempDir::new("bench-alpine-parity");
    let player = player_bin();

    let bench_alpine_spec = json!({
        "id": "bench_alpine",
        "seed": 17,
        "bounds": { "min": [-128, -128], "max": [128, 128], "minY": -20, "maxY": 80 },
        "partitionSize": 64,
        "resolution": "author",
        "materials": [
            { "id": "meadow", "color": "#4f7a3d", "roughness": 0.9, "triplanarMeters": 4.0, "walkable": true },
            { "id": "cliff_rock", "color": "#6d6860", "roughness": 0.84, "triplanarMeters": 6.0, "walkable": false },
            { "id": "scree", "color": "#8b8375", "roughness": 0.92, "triplanarMeters": 3.5, "walkable": true },
            { "id": "snow", "color": "#dde4ec", "roughness": 0.65, "triplanarMeters": 5.0, "walkable": true }
        ],
        "regions": [
            { "id": "camp_pad", "shape": { "type": "circle", "center": [-20, 18], "radius": 12 }, "falloff": 6 }
        ],
        "modifiers": [
            { "kind": "landform", "primitive": "fbm", "amplitude": 16, "wavelength": 72, "octaves": 4, "offsetY": 6 },
            { "kind": "landform", "primitive": "ridged", "blend": "add", "amplitude": 18, "wavelength": 56, "octaves": 4 },
            { "kind": "erosion", "iterations": 48 },
            { "kind": "pad", "id": "village_pad", "region": "camp_pad" },
            {
                "kind": "weights",
                "rules": [
                    { "material": "meadow", "strength": 1.0, "maxSlopeDeg": 28 },
                    { "material": "scree", "strength": 0.9, "minSlopeDeg": 24, "maxSlopeDeg": 42 },
                    { "material": "cliff_rock", "strength": 1.0, "minSlopeDeg": 36 },
                    { "material": "snow", "strength": 0.95, "minElevation": 20, "maxSlopeDeg": 48 }
                ]
            }
        ]
    });

    let run_build = |tag: &str, force_cpu: bool| -> Value {
        let state_root = tmp.0.join(format!("state_{tag}"));
        let project_dir = tmp.0.join(format!("proj_{tag}"));
        fs::create_dir_all(&state_root).unwrap();

        let created = call_ok(
            &state_root,
            &player,
            None,
            "project.create",
            json!({ "path": project_dir, "template": "blank", "requestKey": format!("create-{tag}") }),
        );
        let rev0 = created["revision"].as_str().unwrap().to_string();
        let opened = call_ok(
            &state_root,
            &player,
            None,
            "session.open",
            json!({ "project": project_dir, "requestKey": format!("open-{tag}") }),
        );
        let sid = opened["session"].as_str().unwrap().to_string();
        let _guard = SessionGuard {
            state_root: state_root.clone(),
            player_bin: player.clone(),
            session: sid.clone(),
        };

        let mut cmd = pe_cmd(&state_root, &player, Some(&sid));
        if force_cpu {
            cmd.env("PSYCHOENGINE_TERRAIN_CPU_EROSION", "1");
        } else {
            cmd.env_remove("PSYCHOENGINE_TERRAIN_CPU_EROSION");
        }
        let args = json!({
            "base": rev0,
            "requestKey": format!("build-{tag}"),
            "spec": bench_alpine_spec
        });
        let out = cmd.arg("terrain.build").arg(args.to_string()).output().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success(),
            "terrain.build ({tag}) failed: stdout={stdout}\nstderr={stderr}"
        );
        let built: Value = serde_json::from_str(&stdout).unwrap();
        let rev1 = built["revision"].as_str().unwrap().to_string();

        // Also confirm `terrain.sample3d` succeeds cleanly against the built terrain.
        let sampled = call_ok(
            &state_root,
            &player,
            Some(&sid),
            "terrain.sample3d",
            json!({
                "revision": rev1,
                "id": "bench_alpine",
                "points": [[-80, -80], [-20, 18], [0, 0], [48, -32], [80, 80]]
            }),
        );
        assert_eq!(sampled["samples"].as_array().unwrap().len(), 5);
        built
    };

    let gpu_built = run_build("gpu", false);
    let cpu_built = run_build("cpu", true);

    let gd = &gpu_built["details"];
    let cd = &cpu_built["details"];
    assert_eq!(gd["erosionBackend"], json!("gpu"), "expected GPU erosion: {gd}");
    assert_eq!(cd["erosionBackend"], json!("cpu"), "expected CPU erosion: {cd}");

    let gp = &gd["erosionPasses"][0];
    let cp = &cd["erosionPasses"][0];

    let g_eroded = gp["totalEroded"].as_f64().unwrap();
    let c_eroded = cp["totalEroded"].as_f64().unwrap();
    let g_dep = gp["totalDeposited"].as_f64().unwrap();
    let c_dep = cp["totalDeposited"].as_f64().unwrap();
    let g_talus = gp["totalTalusMoved"].as_f64().unwrap();
    let c_talus = cp["totalTalusMoved"].as_f64().unwrap();
    let g_tris = gd["totalTriangles"].as_u64().unwrap();
    let c_tris = cd["totalTriangles"].as_u64().unwrap();

    let rel = |g: f64, c: f64| -> f64 { (g - c).abs() / c.abs().max(1e-6) };
    let er_rel = rel(g_eroded, c_eroded);
    let dep_rel = rel(g_dep, c_dep);
    let tal_rel = rel(g_talus, c_talus);
    let tri_rel = (g_tris as f64 - c_tris as f64).abs() / (c_tris as f64).max(1.0);

    // Compare per-partition cooked anchor Y elevations (exact geometric height check!).
    let g_parts = gd["partitions"].as_array().unwrap();
    let c_parts = cd["partitions"].as_array().unwrap();
    assert_eq!(g_parts.len(), 16);
    assert_eq!(c_parts.len(), 16);
    let mut max_anchor_y_diff = 0.0_f64;
    for (gp_part, cp_part) in g_parts.iter().zip(c_parts.iter()) {
        let gy = gp_part["anchor"][1].as_f64().unwrap();
        let cy = cp_part["anchor"][1].as_f64().unwrap();
        max_anchor_y_diff = max_anchor_y_diff.max((gy - cy).abs());
    }

    eprintln!(
        "bench_alpine GPU vs CPU: eroded gpu={g_eroded:.6} cpu={c_eroded:.6} (rel={er_rel:.2e}) | dep gpu={g_dep:.6} cpu={c_dep:.6} (rel={dep_rel:.2e}) | talus gpu={g_talus:.6} cpu={c_talus:.6} (rel={tal_rel:.2e}) | tris gpu={g_tris} cpu={c_tris} (rel={tri_rel:.2e}) | max_anchor_y_diff={max_anchor_y_diff:.2e}"
    );

    assert!(er_rel < 1e-3, "bench_alpine eroded diverged: gpu={g_eroded} cpu={c_eroded}");
    assert!(dep_rel < 1e-3, "bench_alpine deposited diverged: gpu={g_dep} cpu={c_dep}");
    assert!(tal_rel < 1e-3, "bench_alpine talus diverged: gpu={g_talus} cpu={c_talus}");
    assert!(tri_rel < 0.01, "bench_alpine triangles diverged: gpu={g_tris} cpu={c_tris}");
    assert!(
        max_anchor_y_diff < 1e-3,
        "bench_alpine partition anchor Y diverged: max_anchor_y_diff={max_anchor_y_diff}"
    );
}
