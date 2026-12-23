#![deny(clippy::all)]
//! End-to-end integration tests for Phase 1 UE6-aligned Partitioned 3D Mesh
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
