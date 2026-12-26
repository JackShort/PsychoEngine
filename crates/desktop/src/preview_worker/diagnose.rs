//! Native headless `view.diagnose` runner inside the warm preview worker.
//!
//! Mirrors `tests/runtime/diagnostics-view.mjs` + `tests/runtime/measure.mjs`
//! with 100% report schema, readback file, invariant, and error parity while
//! keeping `wgpu::Device` and compiled WGSL `Programs` hot across calls.
use super::{
    ProgressTracker,
    history::{self, Lens, Way},
    image_io::encode_png,
    session::{
        Active, CELL_SETTLE_LIMIT, DETAIL_SETTLE_CALM, DETAIL_SETTLE_LIMIT, LIGHT_SETTLE_LIMIT, LIGHT_SETTLE_WARMUP, PreviewSession, advance_to, read_optional, serve_tiles, sha256_hex,
        upload_mesh_pages, upload_scene_streams, virtual_status,
    },
};
use crate::{bundle::Res, runtime::parse};
use render::Renderer;
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeSet, HashSet},
    fs::{self, OpenOptions},
    future::Future,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll, Waker},
    time::Duration,
};

/// 1 GiB readback budget matching `tests/runtime/diagnostics-view.mjs` and
/// `crates/engine/src/diagnostics/mod.rs`.
const READBACK_BUDGET: usize = 1024 * 1024 * 1024;

/// Virtual tile settle period / limit / calm window matching `session.rs`.
const VIRTUAL_SETTLE_PERIOD: u32 = 64;
const VIRTUAL_SETTLE_LIMIT: u32 = 1024;
const VIRTUAL_SETTLE_CALM: u32 = 6;

fn native_module_digest() -> &'static str {
    static DIGEST: OnceLock<String> = OnceLock::new();
    DIGEST.get_or_init(|| {
        std::env::current_exe()
            .ok()
            .and_then(|p| fs::read(p).ok())
            .map(|bytes| sha256_hex(&bytes))
            .unwrap_or_else(|| {
                sha256_hex(format!("psychoengine-player/{}", env!("CARGO_PKG_VERSION")).as_bytes())
            })
    })
}

fn harness_digest() -> &'static str {
    static DIGEST: OnceLock<String> = OnceLock::new();
    DIGEST.get_or_init(|| sha256_hex(include_str!("session.rs").as_bytes()))
}

fn probe_module_digest() -> &'static str {
    static DIGEST: OnceLock<String> = OnceLock::new();
    DIGEST.get_or_init(|| sha256_hex(include_str!("diagnose.rs").as_bytes()))
}

fn platform_string() -> String {
    format!("{} {}", std::env::consts::OS, std::env::consts::ARCH)
}

/// Built-in harness preset shots mirroring `tests/runtime/shots.mjs`.
fn preset_shot(name: &str) -> Option<Value> {
    let v = match name {
        "loadA" => json!({"eye":[-9.35,2.72,27.78],"target":[-14.62,2.42,31.46],"fov":41,"focus":0.64}),
        "loadB" => json!({"eye":[-14.93,2.19,27.06],"target":[-8.58,2.24,31.86],"fov":36,"focus":0.63}),
        "loadC" => json!({"eye":[-16.51,1.86,27.55],"target":[-11.85,2.26,32.41],"fov":43,"focus":0.54}),
        "loadD" => json!({"eye":[-18.35,1.23,25.46],"target":[-11.83,2.22,32.41],"fov":33,"focus":0.57}),
        "loadE" => json!({"eye":[-16.51,1.42,22.05],"target":[-7.41,2.0,26.31],"fov":36,"focus":0.63}),
        "loadF" => json!({"eye":[0.02,1.66,18.29],"target":[5.18,2.0,25.8],"fov":35,"focus":0.67}),
        "loadG" => json!({"eye":[-15.8,1.36,23.51],"target":[-12.0,1.82,31.83],"fov":35,"focus":0.62}),
        "loadH" => json!({"eye":[-11.16,1.51,28.21],"target":[-9.72,2.18,32.1],"fov":42,"focus":0.62}),
        "overview" => json!({"eye":[0,54,54],"target":[0,0,6.8],"fov":52}),
        "hero" => json!({"eye":[-3.02,2.05,27.56],"target":[-10.968,2.02,32.4],"fov":37,"focus":0.6}),
        "captain" => json!({"eye":[7,1.56,18.9],"target":[-0.41,1.91,26.2],"fov":37,"focus":0.85}),
        "south" => json!({"eye":[19,4.3,11.52],"target":[-0.597,2.04,25.32],"fov":37,"focus":0.46}),
        "crest" => json!({"eye":[-2,3,21.2],"target":[-7.64,2.16,28.6],"fov":40,"focus":0.433}),
        "water" => json!({"eye":[34,3.06,8.41],"target":[42,0.42,-2.54],"fov":54}),
        "arch" => json!({"eye":[-15,4.7,-8.8],"target":[-22,3.3,-21],"fov":49}),
        "ranks" => json!({"eye":[-8,2.36,20.4],"target":[-8.5,1.63,27.8],"fov":41,"focus":0.7}),
        "rider" => json!({"eye":[-7.4,2.6,28.9],"target":[-11.2,1.92,32.1],"fov":44,"focus":0.6}),
        "field" => json!({"eye":[25,6.12,15],"target":[0,1.1,1],"fov":45}),
        "clash" => json!({"eye":[4,17,21],"target":[0,0.66,0],"fov":52,"tick":782}),
        "hill" => json!({"eye":[-46,8,7],"target":[1,2.7,-6],"fov":37}),
        "sun" => json!({"eye":[12,2.14,2],"target":[-7,6.1,-16],"fov":49}),
        "fall" => json!({"eye":[15,20,-36],"target":[16,0,3],"fov":62}),
        "camp" => json!({"eye":[31,5.7,29],"target":[19,2.31,23],"fov":49}),
        "front" => json!({"eye":[3.9,2.5,19.84],"target":[0,1.54,26.3],"fov":40,"focus":0.66}),
        _ => return None,
    };
    Some(v)
}

/// Drive a native `Renderer` GPU readback future (`cluster_snapshot`, `linear_pixels`)
/// to completion by pumping the wgpu device until its mapping callback fires.
pub(super) fn wait_on<F: Future>(renderer: &Renderer, future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    let mut task = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(value) = future.as_mut().poll(&mut task) {
            return value;
        }
        renderer.pump();
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn is_valid_level_prefix(prefix: &str) -> bool {
    if prefix.is_empty() {
        return true;
    }
    let Some(rest) = prefix.strip_prefix("levels/") else {
        return false;
    };
    let Some(hex) = rest.strip_suffix('/') else {
        return false;
    };
    hex.len() == 20 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn strip_timing(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut out = Map::with_capacity(map.len());
            for (k, v) in map {
                if k == "timing" || k == "timings" {
                    continue;
                }
                out.insert(k.clone(), strip_timing(v));
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(strip_timing).collect()),
        other => other.clone(),
    }
}

fn authored_cameras(world: &Value) -> Vec<Value> {
    world["scene"]["entities"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| e["components"]["Camera"].is_object())
        .cloned()
        .collect()
}

fn current_level_of(game: &render::Game) -> Option<String> {
    parse(&game.level_status())["id"].as_str().map(String::from)
}

#[derive(PartialEq, Eq)]
struct StateFingerprint {
    tick: u32,
    digest: String,
    save: String,
    game_camera: String,
    authored_cameras: String,
    level: Option<String>,
}

impl StateFingerprint {
    fn capture(game: &render::Game, world: &Value, alpha: f32) -> Self {
        Self {
            tick: game.tick(),
            digest: game.digest(),
            save: game.save(),
            game_camera: game.game_camera(alpha),
            authored_cameras: Value::Array(authored_cameras(world)).to_string(),
            level: current_level_of(game),
        }
    }
}

enum DiagnoseOutcome {
    Complete,
    EndedEarly { ended: u32, requested: u32 },
}

fn is_unavailable_error(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    lower.contains("no webgpu")
        || lower.contains("adapter")
        || lower.contains("not installed")
        || lower.contains("local test server unavailable")
}

fn base_report(
    build: &str,
    profile: &str,
    width: u32,
    height: u32,
    status: Option<&Value>,
    device: Option<&Value>,
) -> Value {
    let backend = device
        .and_then(|d| d["backend"].as_str())
        .unwrap_or("unknown");
    let adapter = match device {
        Some(d) if d.is_object() => json!({
            "name": d["name"],
            "backend": d["backend"],
            "vendor": d["vendor"],
            "model": d["model"],
        }),
        _ => json!({"backend": backend}),
    };
    let mut report = json!({
        "verdict": "unavailable",
        "runner": "native",
        "operation": "view.diagnose",
        "profile": profile,
        "build": build,
        "module": native_module_digest(),
        "browser": format!("native-wgpu/{backend}"),
        "adapter": adapter,
        "platform": platform_string(),
        "viewport": {"width": width, "height": height},
        "captures": [],
        "errors": [],
        "external": [],
        "harness": harness_digest(),
        "probeModule": probe_module_digest(),
        "layer": "read-only WebGPU observation of a sealed replay",
    });
    if let Some(st) = status.and_then(Value::as_object) {
        for key in ["warm", "loaded", "reloaded"] {
            if let Some(v) = st.get(key) {
                report[key] = v.clone();
            }
        }
    }
    report
}

fn write_report_and_reply(work: &Path, report: &Value, status: Option<&Value>) -> Res<Value> {
    let bytes = serde_json::to_vec(report)
        .map_err(|e| format!("Failed to serialize diagnose report: {e}"))?;
    fs::write(work.join("report.json"), &bytes)
        .map_err(|e| format!("Failed to write report.json: {e}"))?;
    let mut reply = status.cloned().unwrap_or_else(|| {
        json!({
            "warm": false,
            "loaded": false,
            "reloaded": "none",
        })
    });
    reply["ok"] = json!(true);
    reply["reportFile"] = json!("report.json");
    reply["verdict"] = report["verdict"].clone();
    Ok(reply)
}

/// Entry point for `req["mode"] == "diagnose"` from `PreviewSession::handle_request`.
pub(super) fn handle(
    session: &mut PreviewSession,
    req: &Value,
    cancelled: &AtomicBool,
    progress: &ProgressTracker,
) -> Res<Value> {
    let width = req["width"].as_u64().ok_or("Missing width")? as u32;
    let height = req["height"].as_u64().ok_or("Missing height")? as u32;
    let compact = req["compact"] == Value::Bool(true);
    let profile = req["profile"]
        .as_str()
        .unwrap_or(if compact { "compact" } else { "standard" });
    let build = req["build"].as_str().unwrap_or_default().to_string();
    let work = PathBuf::from(req["work"].as_str().ok_or("Missing work directory")?);

    let status = match session.load_scene(req, compact, width, height, cancelled, progress) {
        Ok(st) => st,
        Err(err) => {
            if cancelled.load(Ordering::Acquire) {
                return Err("Capture cancelled".into());
            }
            let mut report = base_report(&build, profile, width, height, None, None);
            report["verdict"] = json!(if is_unavailable_error(&err) {
                "unavailable"
            } else {
                "error"
            });
            report["reason"] = json!(err.chars().take(1200).collect::<String>());
            return write_report_and_reply(&work, &report, None);
        }
    };

    let active = session
        .active_mut()
        .ok_or("Renderer not initialized")?;

    // Reset per-request presentation toggles so nothing leaks across warm calls.
    if let Some(r) = active.view.spatial_mut() {
        r.set_debug_draw(false);
        r.set_anti_aliasing("tsr");
        r.interface_close();
    }

    let device_report = active.view.report()["device"].clone();
    let build_id = if build.is_empty() {
        active.store.bundle.build().to_string()
    } else {
        build
    };
    let mut report = base_report(
        &build_id,
        profile,
        width,
        height,
        Some(&status),
        Some(&device_report),
    );

    if active.view.spatial().is_none() {
        report["verdict"] = json!("unavailable");
        report["reason"] = json!("view.diagnose requires a spatial 3D scene");
        return write_report_and_reply(&work, &report, Some(&status));
    }

    match run_diagnose(active, req, &work, width, height, profile, &mut report, cancelled, progress) {
        Ok(DiagnoseOutcome::Complete) => write_report_and_reply(&work, &report, Some(&status)),
        Ok(DiagnoseOutcome::EndedEarly { ended, requested }) => {
            report["tick"] = json!(ended);
            report["verdict"] = json!("fail");
            report["reason"] = json!(format!("The run ended before the requested tick {requested}"));
            write_report_and_reply(&work, &report, Some(&status))
        }
        Err(err) => {
            if cancelled.load(Ordering::Acquire) {
                return Err("Capture cancelled".into());
            }
            let first_line = err.lines().next().unwrap_or(&err);
            report["verdict"] = json!(if is_unavailable_error(first_line) {
                "unavailable"
            } else {
                "error"
            });
            report["reason"] = json!(first_line.chars().take(1200).collect::<String>());
            write_report_and_reply(&work, &report, Some(&status))
        }
    }
}

fn install_level_for_diagnose(
    active: &mut Active,
    held: &HashSet<u32>,
    compact: bool,
    cancelled: &AtomicBool,
    progress: &ProgressTracker,
) -> Res<()> {
    let destination = current_level_of(&active.game);
    if destination == active.current_level {
        let r = active
            .view
            .spatial_mut()
            .ok_or("view.diagnose requires a spatial 3D scene")?;
        upload_mesh_pages(
            r,
            &active.store,
            &active.scenery,
            &active.level_prefix,
            &mut active.loaded_pages,
            held,
            cancelled,
            progress,
        )?;
        return Ok(());
    }
    let Some(dest) = destination else {
        return Ok(());
    };
    let index = match active.levels_index.clone() {
        Some(idx) => idx,
        None => parse(&active.store.text("levels.json")?),
    };
    if !index["stream"].is_null() {
        active.current_level = Some(dest);
        return Ok(());
    }
    let prefix = index["scenes"][&dest]
        .as_str()
        .ok_or("Unknown active scene")?
        .to_string();
    if !is_valid_level_prefix(&prefix) {
        return Err("Unknown active scene".into());
    }
    let raw = active.store.text(&format!("{prefix}scenery.json"))?;
    let scenery_val: Value =
        serde_json::from_str(&raw).map_err(|e| format!("Invalid level scenery: {e}"))?;
    let base = crate::bundle::foundation(&scenery_val, &prefix, |name| active.store.read(name))?;
    let coarse = read_optional(&active.store, &format!("{prefix}materials/coarse.mat"))?
        .unwrap_or_default();
    let sky = read_optional(&active.store, &format!("{prefix}world.sky"))?.unwrap_or_default();
    {
        let r = active
            .view
            .spatial_mut()
            .ok_or("view.diagnose requires a spatial 3D scene")?;
        let staged = r.prepare_level_now(&active.game, dest.clone(), raw, base, coarse, sky)?;
        r.commit_level(&active.game, staged)?;
        active.loaded_pages.clear();
        active.loaded_pages.insert(0);
        active.virtual_cache.clear();
        upload_scene_streams(
            r,
            &active.store,
            &active.world,
            &scenery_val,
            &prefix,
            compact,
            &mut active.loaded_pages,
            held,
            cancelled,
            progress,
            false,
        )?;
    }
    active.scenery = scenery_val;
    active.level_prefix = prefix;
    active.current_level = Some(dest);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn resolve_diagnose_lens(
    world: &Value,
    game: &render::Game,
    shot: Option<&str>,
    preset: Option<&Value>,
    custom: Option<&Map<String, Value>>,
    alpha: f64,
    isolate: bool,
    tick: u32,
    at: u32,
) -> Res<Value> {
    let header = parse(&game.level_header());
    let active_ids: HashSet<&str> = header["ids"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let cameras: Vec<Value> = authored_cameras(world)
        .into_iter()
        .filter(|c| c["id"].as_str().is_some_and(|id| active_ids.contains(id)))
        .collect();
    let found = match shot {
        Some(name) => cameras.iter().find(|e| e["id"].as_str() == Some(name)),
        None => cameras.first(),
    };
    let game_cam = parse(&game.game_camera(alpha as f32));
    let has_game_cam = game_cam.is_object();

    if let Some(name) = shot {
        if found.is_none() && preset.is_none() && name != "$game" {
            return Err(format!("Unknown camera {name}"));
        }
        if name == "$game" && !has_game_cam {
            return Err("The current scene has no game camera".into());
        }
    }

    let source: Map<String, Value> = if shot == Some("$game") || (shot.is_none() && has_game_cam) {
        game_cam.as_object().cloned().unwrap_or_default()
    } else if let Some(entity) = found {
        let mut obj = entity["components"]["Camera"]
            .as_object()
            .cloned()
            .unwrap_or_default();
        obj.insert(
            "eye".into(),
            entity["components"]["Transform"]["translation"].clone(),
        );
        obj
    } else if let Some(p) = preset.and_then(Value::as_object) {
        p.clone()
    } else {
        json!({"eye":[0,52,59],"target":[0,0,0],"fov":49})
            .as_object()
            .cloned()
            .unwrap()
    };

    let mut cam = source;
    if let Some(overrides) = custom {
        for (k, v) in overrides {
            cam.insert(k.clone(), v.clone());
        }
    }
    cam.insert("alpha".into(), json!(alpha));
    cam.insert("scale".into(), json!(1));
    cam.insert("audit".into(), json!(true));
    cam.insert("shadowAttribution".into(), json!(true));
    cam.insert("jitter".into(), json!(false));
    cam.insert("debug".into(), json!(0));
    cam.insert("cut".into(), json!(false));
    cam.insert("clearGi".into(), json!(false));
    if isolate && !cam.get("clusterDepth").is_some_and(|v| !v.is_null()) {
        cam.insert("clusterDepth".into(), json!(false));
    }
    cam.remove("tick");

    let base_seconds = custom
        .and_then(|c| c.get("seconds"))
        .and_then(Value::as_f64)
        .unwrap_or(f64::from(tick) / 60.0);
    let seconds = base_seconds - f64::from(tick.saturating_sub(at)) / 60.0;
    cam.insert("seconds".into(), json!(seconds));

    let vec3 = |v: Option<&Value>| -> Option<[f64; 3]> {
        let a = v?.as_array().filter(|a| a.len() == 3)?;
        Some([
            a[0].as_f64().filter(|n| n.is_finite())?,
            a[1].as_f64().filter(|n| n.is_finite())?,
            a[2].as_f64().filter(|n| n.is_finite())?,
        ])
    };
    let (Some(eye), Some(target)) = (vec3(cam.get("eye")), vec3(cam.get("target"))) else {
        return Err("Camera eye and target must be distinct".into());
    };
    let dist = ((eye[0] - target[0]).powi(2)
        + (eye[1] - target[1]).powi(2)
        + (eye[2] - target[2]).powi(2))
    .sqrt();
    if dist < 0.001 {
        return Err("Camera eye and target must be distinct".into());
    }
    Ok(Value::Object(cam))
}

/// The options of a draw that shows what plugins have come to. Reports name the camera without them.
fn with_history(camera: &Value, way: &Option<Way>) -> Map<String, Value> {
    let mut camera = camera.as_object().cloned().unwrap_or_default();
    history::attach(way, &mut camera);
    camera
}

fn draw_sequence(
    active: &mut Active,
    camera: &Value,
    way: &Option<Way>,
    count: u32,
    cancelled: &AtomicBool,
    progress: &ProgressTracker,
) -> Res<()> {
    let mut rest_cam = with_history(camera, way);
    let r = active
        .view
        .spatial_mut()
        .ok_or("view.diagnose requires a spatial 3D scene")?;
    if count >= LIGHT_SETTLE_WARMUP {
        // The bounce light comes to rest first, in frames without a picture.
        let mut light = rest_cam.clone();
        light.insert("settle".into(), json!(true));
        for _ in 0..LIGHT_SETTLE_LIMIT {
            if cancelled.load(Ordering::Acquire) {
                return Err("Capture cancelled".into());
            }
            r.draw(&active.game, &Value::Object(light.clone()).to_string())?;
            r.pump();
            progress.step_tick();
            if !r.light_settling() {
                break;
            }
            light.insert("cut".into(), json!(false));
            light.insert("clearGi".into(), json!(false));
        }
        rest_cam.insert("clearGi".into(), json!(false));
    }
    let first_text = Value::Object(rest_cam.clone()).to_string();
    rest_cam.insert("cut".into(), json!(false));
    rest_cam.insert("clearGi".into(), json!(false));
    let rest_text = Value::Object(rest_cam).to_string();
    let (mut i, mut calm) = (0, 0);
    // Go on until the level of detail and its shadows have settled.
    while i < count || calm < DETAIL_SETTLE_CALM.min(count) && i < count + DETAIL_SETTLE_LIMIT {
        if cancelled.load(Ordering::Acquire) {
            return Err("Capture cancelled".into());
        }
        let opts = if i == 0 { &first_text } else { &rest_text };
        if !r.draw(&active.game, opts)? {
            return Err("frame not presented".into());
        }
        if let Some(feed) = active.cells.as_mut() {
            feed.tick(&active.store.bundle, r, &active.game);
        }
        r.pump();
        progress.step_tick();
        calm = if r.settling() { 0 } else { calm + 1 };
        i += 1;
    }
    Ok(())
}

/// Bring plugins that simulate on the graphics card to the game's tick.
fn follow(active: &mut Active, way: &mut Option<Way>, start: Option<u32>, lens: Lens, cancelled: &AtomicBool, progress: &ProgressTracker) -> Res<()> {
    let r = active.view.spatial_mut().ok_or("view.diagnose requires a spatial 3D scene")?;
    history::follow(r, &mut active.game, way, &Value::Null, lens, start, false, cancelled, progress)
}

/// Load every page and cell of a streamed world that the camera can see, as an
/// ordinary picture does before it is drawn. Null for any other world.
fn settle_cells(active: &mut Active, camera: &Value, cancelled: &AtomicBool, progress: &ProgressTracker) -> Res<Value> {
    let Some(feed) = active.cells.as_mut() else { return Ok(Value::Null) };
    let r = active.view.spatial_mut().ok_or("view.diagnose requires a spatial 3D scene")?;
    let eye = std::array::from_fn(|i| camera["eye"][i].as_f64().unwrap_or(0.) as f32);
    let missing = feed.finish(&active.store.bundle, r, &active.game, eye, CELL_SETTLE_LIMIT, || {
        if cancelled.load(Ordering::Acquire) { Err("Capture cancelled".into()) } else { Ok(()) }
    })?;
    progress.step_tick();
    Ok(json!({"missing": missing, "settled": missing == 0}))
}

fn settle_tiles_diagnose(
    active: &mut Active,
    camera: &Value,
    way: &Option<Way>,
    cancelled: &AtomicBool,
    progress: &ProgressTracker,
) -> Res<Value> {
    let r = active
        .view
        .spatial_mut()
        .ok_or("view.diagnose requires a spatial 3D scene")?;
    if virtual_status(r).is_none() {
        return Ok(Value::Null);
    }

    let mut served = BTreeSet::new();
    let mut frames = 0u32;
    let mut quiet = 0u32;
    while !frames.is_multiple_of(VIRTUAL_SETTLE_PERIOD)
        || (frames < VIRTUAL_SETTLE_LIMIT && quiet < VIRTUAL_SETTLE_CALM)
    {
        if cancelled.load(Ordering::Acquire) {
            return Err("Capture cancelled".into());
        }
        let mut opts = with_history(camera, way);
        opts.insert("cut".into(), json!(frames == 0));
        if !r.draw(&active.game, &Value::Object(opts).to_string())? {
            return Err("frame not presented".into());
        }
        if let Some(feed) = active.cells.as_mut() {
            feed.tick(&active.store.bundle, r, &active.game);
        }
        frames += 1;
        progress.step_tick();
        let _ = wait_on(r, r.linear_pixels(0, 0, 1, 1))?;
        let names = serve_tiles(r, &active.store, &active.level_prefix, &mut active.virtual_cache)?
            .unwrap_or_default();
        let had_new = !names.is_empty();
        for name in names {
            served.insert(name);
        }
        let vt = virtual_status(r).unwrap_or(Value::Null);
        let missing = vt["missingTiles"].as_u64().unwrap_or(0);
        let staged = vt["staged"].as_u64().unwrap_or(0);
        if had_new || missing > 0 || staged > 0 {
            quiet = 0;
        } else {
            quiet += 1;
        }
    }
    let vt = virtual_status(r).unwrap_or(Value::Null);
    Ok(json!({
        "frames": frames,
        "pages": served.len(),
        "residentTiles": vt["residentTiles"],
        "missingTiles": vt["missingTiles"],
        "blurredLayers": vt["blurredLayers"],
        "settled": quiet >= VIRTUAL_SETTLE_CALM,
    }))
}

fn resolve_subject(
    labels: &Map<String, Value>,
    entity: Option<&str>,
    part: Option<&str>,
) -> Res<Value> {
    let Some(entity) = entity else {
        return Ok(Value::Null);
    };
    if part.is_some() {
        return Err("This object does not have selectable parts".into());
    }
    let low = labels
        .iter()
        .find_map(|(k, v)| (v.as_str() == Some(entity)).then(|| k.parse::<u64>().ok()).flatten())
        .or_else(|| {
            (!entity.is_empty() && entity.bytes().all(|b| b.is_ascii_digit()))
                .then(|| entity.parse::<u64>().ok())
                .flatten()
        })
        .unwrap_or(0);
    if low == 0 || low > 0x00ff_ffff {
        return Err(format!("No object tag for {entity}"));
    }
    Ok(json!({
        "entity": entity,
        "part": Value::Null,
        "low": low,
        "high": low,
        "cloth": false,
    }))
}

#[allow(clippy::too_many_arguments)]
fn collect_scope(
    renderer: &Renderer,
    game: &render::Game,
    work: &Path,
    args: &Value,
    report: &mut Value,
    isolate: bool,
    remaining: &mut usize,
    progress: &ProgressTracker,
) -> Res<()> {
    let subject = &report["subject"];
    let low = subject["low"].as_u64().unwrap_or(0) as u32;
    let high = subject["high"].as_u64().unwrap_or(0) as u32;
    let cloth = subject["cloth"] == Value::Bool(true);
    let scope = if isolate { "isolated" } else { "context" };
    let passes = args["passes"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let overlays = if isolate {
        Vec::new()
    } else {
        args["overlays"].as_array().cloned().unwrap_or_default()
    };

    let mut opts = Map::new();
    opts.insert("low".into(), json!(low));
    opts.insert("high".into(), json!(high));
    opts.insert("cloth".into(), json!(cloth));
    opts.insert("isolate".into(), json!(isolate));
    opts.insert("passes".into(), Value::Array(passes.clone()));
    opts.insert("overlays".into(), Value::Array(overlays.clone()));
    if let Some(nav) = args.get("navigation") {
        opts.insert("navigation".into(), nav.clone());
    }
    if let Some(gy) = args.get("groundY") {
        opts.insert("groundY".into(), gy.clone());
    }
    opts.insert(
        "xray".into(),
        json!(args.get("xray").and_then(Value::as_bool).unwrap_or(false)),
    );
    if !isolate
        && let Some(hl) = args.get("shadowHighlight").filter(|v| !v.is_null())
    {
        opts.insert("shadowHighlight".into(), hl.clone());
    }

    let output = renderer.diagnostic_frame_now(game, &Value::Object(opts).to_string())?;
    progress.step_tick();

    let mut allowed: HashSet<&str> = HashSet::new();
    allowed.insert("sight");
    for p in passes.iter().chain(overlays.iter()) {
        if let Some(s) = p.as_str() {
            allowed.insert(s);
        }
    }

    let mut files = Map::new();
    for (key, data) in output.buffers {
        if key.is_empty()
            || !key.bytes().all(|b| b.is_ascii_alphabetic())
            || !allowed.contains(key.as_str())
        {
            return Err("Unknown readback key".into());
        }
        let n = data.len();
        if n == 0 || n > *remaining {
            return Err("Readback budget exceeded".into());
        }
        *remaining -= n;
        let name = format!("{scope}-{key}.raw");
        let dest = work.join(&name);
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&dest)
            .map_err(|e| format!("Failed to create {}: {e}", dest.display()))?;
        f.write_all(&data)
            .map_err(|e| format!("Incomplete buffer extraction for {name}: {e}"))?;
        files.insert(key, json!({"file": name, "bytes": n}));
    }

    let result = output.report;
    let frame_num = &result["frame"];
    let diag_tick = &result["tick"];
    let w = &result["width"];
    let h = &result["height"];
    let matrix = &result["matrix"];
    let inverse = &result["inverse"];
    let draw_groups = &result["drawGroups"];
    let draw_digest = &result["drawDigest"];

    if *w != report["viewport"]["width"]
        || *h != report["viewport"]["height"]
        || *frame_num != report["frame"]["frame"]
        || *diag_tick != report["tick"]
        || *matrix != report["frame"]["matrix"]
    {
        return Err("Observation does not match the committed frame".into());
    }

    let signature = json!({
        "frame": frame_num,
        "tick": diag_tick,
        "width": w,
        "height": h,
        "matrix": matrix,
        "inverse": inverse,
        "drawGroups": draw_groups,
        "drawDigest": draw_digest,
    });

    if isolate {
        if signature != report["presentation"] {
            return Err("Isolated and context captures are not matched".into());
        }
    } else {
        report["presentation"] = signature;
        for field in ["pose", "physics", "navigation", "overlays", "submissions"] {
            report[field] = result[field].clone();
        }
    }
    report["readbacks"][scope] = Value::Object(files);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn run_diagnose(
    active: &mut Active,
    req: &Value,
    work: &Path,
    width: u32,
    height: u32,
    profile: &str,
    report: &mut Value,
    cancelled: &AtomicBool,
    progress: &ProgressTracker,
) -> Res<DiagnoseOutcome> {
    let args = &req["args"];
    let compact = profile == "compact";
    let custom = args.get("camera").and_then(Value::as_object);
    let alpha = custom
        .and_then(|c| c.get("alpha"))
        .and_then(Value::as_f64)
        .unwrap_or(1.0);
    let isolate = args.get("isolate").and_then(Value::as_bool).unwrap_or(false);
    let warmup = args["warmup"].as_u64().unwrap_or(8).max(1) as u32;

    let mut held_vec: Vec<u32> = Vec::new();
    let mut held: HashSet<u32> = HashSet::new();
    for v in args["delayPages"].as_array().into_iter().flatten() {
        if let Some(id) = v.as_u64().and_then(|n| u32::try_from(n).ok())
            && held.insert(id)
        {
            held_vec.push(id);
        }
    }

    let recording = req.get("recording").filter(|v| v.is_object());
    let recording_text = if let Some(rel) = req.get("recordingFile").and_then(Value::as_str) {
        if rel.contains('/') || rel.contains('\\') || rel.contains("..") {
            return Err("Invalid recordingFile".into());
        }
        Some(
            fs::read_to_string(work.join(rel))
                .map_err(|e| format!("Failed to read {rel}: {e}"))?,
        )
    } else {
        req.get("recordingText")
            .and_then(Value::as_str)
            .map(String::from)
    };

    let shot = args.get("shot").and_then(Value::as_str);
    let preset = shot.and_then(preset_shot);
    let tick = args["tick"]
        .as_u64()
        .or_else(|| recording.and_then(|r| r["ticks"].as_u64()))
        .or_else(|| preset.as_ref().and_then(|p| p["tick"].as_u64()))
        .unwrap_or(0) as u32;
    let previous = tick.saturating_sub(1);

    progress.step_phase("replay", Some(0), Some(u64::from(tick)));
    if let Some(rec) = recording {
        let text = recording_text.unwrap_or_else(|| rec.to_string());
        active.game.restore(&text)?;
        if rec["digest"].as_str() != Some(active.game.digest().as_str()) {
            return Err("Restore digest differs from the pinned recording".into());
        }
        let rec_ticks = rec["ticks"].as_u64().unwrap_or(0) as u32;
        if rec_ticks.saturating_sub(previous) > 5000 {
            active.game.seek(0)?;
            advance_to(&mut active.game, previous, "replay", tick, cancelled, progress)?;
        } else {
            active.game.seek(previous)?;
        }
    } else {
        active.game.restore(&active.opening)?;
        if previous > 0 {
            advance_to(&mut active.game, previous, "replay", tick, cancelled, progress)?;
        }
    }
    if active.game.tick() != previous {
        return Ok(DiagnoseOutcome::EndedEarly {
            ended: active.game.tick(),
            requested: tick,
        });
    }

    install_level_for_diagnose(active, &held, compact, cancelled, progress)?;

    let world = active.world.clone();
    let lens = |game: &render::Game| {
        resolve_diagnose_lens(&world, game, shot, preset.as_ref(), custom, alpha, isolate, tick, game.tick())
    };
    let before = lens(&active.game)?;
    let mut way = None;
    follow(active, &mut way, Some(history::start(tick)), &lens, cancelled, progress)?;

    progress.step_phase("warmup", Some(0), Some(u64::from(warmup)));
    settle_cells(active, &before, cancelled, progress)?;
    let mut tiles = settle_tiles_diagnose(active, &before, &way, cancelled, progress)?;
    let mut before_warmup = before.as_object().cloned().unwrap_or_default();
    before_warmup.insert("cut".into(), json!(true));
    before_warmup.insert("clearGi".into(), json!(true));
    draw_sequence(active, &Value::Object(before_warmup), &way, warmup, cancelled, progress)?;

    if tick > 0 {
        active.game.advance(1)?;
    }
    if active.game.tick() != tick {
        return Ok(DiagnoseOutcome::EndedEarly {
            ended: active.game.tick(),
            requested: tick,
        });
    }

    let cut = active.current_level != current_level_of(&active.game);
    if cut {
        install_level_for_diagnose(active, &held, compact, cancelled, progress)?;
    }
    if let Some(rec) = recording
        && rec["ticks"].as_u64() == Some(u64::from(tick))
        && rec["digest"].as_str() != Some(active.game.digest().as_str())
    {
        return Err("Replay digest differs at the requested tick".into());
    }

    let camera = lens(&active.game)?;
    follow(active, &mut way, None, &lens, cancelled, progress)?;

    for id in &held_vec {
        let exists = active.scenery["pages"]
            .as_array()
            .is_some_and(|pages| pages.iter().any(|p| p["id"].as_u64() == Some(u64::from(*id))));
        if !exists {
            return Err(format!("Unknown delayed page {id}"));
        }
    }

    // The last tick may have moved the camera or changed which cells are live.
    let cells = settle_cells(active, &camera, cancelled, progress)?;
    if cut {
        tiles = settle_tiles_diagnose(active, &camera, &way, cancelled, progress)?;
        let mut cam_warmup = camera.as_object().cloned().unwrap_or_default();
        cam_warmup.insert("cut".into(), json!(true));
        cam_warmup.insert("clearGi".into(), json!(true));
        draw_sequence(active, &Value::Object(cam_warmup), &way, warmup, cancelled, progress)?;
    }

    // Pre-draw fingerprint: read-only diagnostics must leave simulation & camera untouched.
    let before_state = StateFingerprint::capture(&active.game, &active.world, alpha as f32);

    progress.step_phase("diagnose", Some(0), Some(if isolate { 3 } else { 2 }));
    let (presented, refinement, frame) = {
        let r = active
            .view
            .spatial_mut()
            .ok_or("view.diagnose requires a spatial 3D scene")?;
        r.request_capture();
        if !r.draw(&active.game, &Value::Object(with_history(&camera, &way)).to_string())? {
            return Err("frame not presented".into());
        }
        let presented = r
            .take_capture()?
            .ok_or("No captured frame available after draw")?;
        let snap_text = wait_on(r, r.cluster_snapshot(Some(0), Some(8192)))?;
        let refinement: Value = serde_json::from_str(&snap_text)
            .map_err(|e| format!("Invalid cluster snapshot: {e}"))?;
        if refinement["valid"] != true {
            let errs = refinement["errors"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join("; ")
                })
                .unwrap_or_else(|| "invalid cluster snapshot".into());
            return Err(errs);
        }
        // Let any tile/counter feedback and pending timestamps land before taking the baseline report.
        let _ = wait_on(r, r.linear_pixels(0, 0, 1, 1))?;
        r.pump();
        let frame: Value = serde_json::from_str(&r.report())
            .map_err(|e| format!("Invalid renderer report: {e}"))?;
        if frame["debug"].as_u64() != Some(0) || frame["tick"].as_u64() != Some(u64::from(tick)) {
            return Err("No committed frame at the requested tick".into());
        }
        (presented, refinement, frame)
    };

    if presented.width != width || presented.height != height {
        return Err(format!(
            "Presented capture size {}x{} differs from viewport {}x{}",
            presented.width, presented.height, width, height
        ));
    }
    let png_bytes = encode_png(presented.width, presented.height, &presented.rgba)?;
    fs::write(work.join("presented.png"), &png_bytes)
        .map_err(|e| format!("Failed to write presented.png: {e}"))?;
    report["captures"] = json!([{"label": "presented", "file": "presented.png", "debug": 0}]);
    progress.step_phase("diagnose", Some(1), Some(if isolate { 3 } else { 2 }));

    let labels = active
        .scenery
        .get("labels")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let subject = resolve_subject(
        &labels,
        args.get("entity").and_then(Value::as_str),
        args.get("part").and_then(Value::as_str),
    )?;

    let saved = parse(&before_state.save);
    let header = parse(&active.game.level_header());
    report["camera"] = camera.clone();
    report["tick"] = json!(tick);
    report["shot"] = shot.map_or(Value::Null, |s| json!(s));
    report["subject"] = subject;
    report["labels"] = Value::Object(labels);
    report["frame"] = frame.clone();
    report["refinement"] = refinement;
    report["materialTable"] = active
        .scenery
        .get("materials")
        .cloned()
        .unwrap_or_else(|| json!([]));
    report["replay"] = json!({
        "simulation": saved["simulation"],
        "integrity": saved["integrity"],
        "seed": saved["seed"],
        "seat": saved["seat"],
        "digest": before_state.digest,
        "gameCamera": parse(&before_state.game_camera),
        "scene": header["scene"],
    });
    report["sampling"] = json!({
        "previousTick": if cut { tick } else { previous },
        "previousCamera": if cut { camera } else { before },
        "levelCut": cut,
        "warmup": warmup,
        "residency": if !held_vec.is_empty() {
            "selected detail pages withheld before presentation"
        } else {
            "all pages and profile material maps requested before presentation"
        },
        "delayPages": held_vec,
        "virtualTiles": tiles,
        "streamedCells": cells,
        "temporal": "one held camera warmup followed by a committed frame without jitter",
        "alpha": alpha,
    });
    report["readbacks"] = json!({});

    let mut remaining = READBACK_BUDGET;
    {
        let r = active
            .view
            .spatial()
            .ok_or("view.diagnose requires a spatial 3D scene")?;
        collect_scope(
            r,
            &active.game,
            work,
            args,
            report,
            false,
            &mut remaining,
            progress,
        )?;
        progress.step_phase("diagnose", Some(2), Some(if isolate { 3 } else { 2 }));
        if isolate {
            collect_scope(
                r,
                &active.game,
                work,
                args,
                report,
                true,
                &mut remaining,
                progress,
            )?;
            progress.step_phase("diagnose", Some(3), Some(3));
        }
    }

    // Verify read-only probe invariant: neither simulation state nor non-timing
    // renderer report changed during diagnostic buffer extraction.
    let after_state = StateFingerprint::capture(&active.game, &active.world, alpha as f32);
    let after_frame = active.view.report();
    let unchanged = json!({
        "sameTick": after_state.tick == before_state.tick,
        "digest": after_state.digest == before_state.digest,
        "recording": after_state.save == before_state.save,
        "gameCamera": after_state.game_camera == before_state.game_camera,
        "sceneCameras": after_state.authored_cameras == before_state.authored_cameras,
        "sameLevel": after_state.level == before_state.level,
        "presentation": strip_timing(&frame) == strip_timing(&after_frame),
    });
    let all_unchanged = unchanged
        .as_object()
        .is_some_and(|m| m.values().all(|v| v == &Value::Bool(true)));
    report["unchanged"] = unchanged;
    report["verdict"] = json!(if all_unchanged { "pass" } else { "fail" });
    if !all_unchanged {
        report["reason"] = json!("Observation changed the presentation or replay state");
    }
    let mut notices = vec![];
    crate::notices::gather(&mut notices, &after_frame);
    if !notices.is_empty() {
        report["notices"] = Value::Array(notices);
    }

    Ok(DiagnoseOutcome::Complete)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_timing_removes_nested_timing_keys_only() {
        let a = json!({
            "frame": 4,
            "tick": 0,
            "timing": {"gpu": 1.2},
            "timings": [1.0, 2.0],
            "effects": {"active": 0, "timing": {"gpu": 0.1}},
            "localShadows": {"faces": 2, "timings": {"map": 0.2}},
            "matrix": [1, 0, 0, 0],
        });
        let b = json!({
            "frame": 4,
            "tick": 0,
            "timing": {"gpu": 9.9},
            "effects": {"active": 0},
            "localShadows": {"faces": 2},
            "matrix": [1, 0, 0, 0],
        });
        assert_eq!(strip_timing(&a), strip_timing(&b));
        let mut c = b.clone();
        c["frame"] = json!(5);
        assert_ne!(strip_timing(&a), strip_timing(&c));
    }

    #[test]
    fn subject_resolution_matches_label_or_numeric_tag_and_rejects_part() {
        let labels = json!({"2001": "pillar", "2002": "hero"})
            .as_object()
            .cloned()
            .unwrap();
        assert_eq!(resolve_subject(&labels, None, None).unwrap(), Value::Null);
        assert_eq!(
            resolve_subject(&labels, Some("pillar"), None).unwrap(),
            json!({"entity": "pillar", "part": null, "low": 2001, "high": 2001, "cloth": false})
        );
        assert_eq!(
            resolve_subject(&labels, Some("42"), None).unwrap(),
            json!({"entity": "42", "part": null, "low": 42, "high": 42, "cloth": false})
        );
        assert!(
            resolve_subject(&labels, Some("pillar"), Some("body"))
                .unwrap_err()
                .contains("selectable parts")
        );
        assert!(
            resolve_subject(&labels, Some("missing"), None)
                .unwrap_err()
                .contains("No object tag for missing")
        );
        assert!(resolve_subject(&labels, Some("0"), None).is_err());
    }

    #[test]
    fn valid_level_prefix_matches_expected_pattern() {
        assert!(is_valid_level_prefix(""));
        assert!(is_valid_level_prefix("levels/0123456789abcdef0123/"));
        assert!(!is_valid_level_prefix("levels/short/"));
        assert!(!is_valid_level_prefix("levels/0123456789ABCDEF0123/"));
        assert!(!is_valid_level_prefix("../levels/0123456789abcdef0123/"));
    }
}
