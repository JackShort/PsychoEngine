//! `mode: "bake"`: follow the light of a level to its atlas (scene.bake).
//!
//! Parts go to a file in the folder that the engine names as soon as they are
//! finished, so that a bake that was stopped carries on where it was. Light of
//! the level's last bake may lie there too: see `Renderer::bake_start`.
use super::{
    ProgressTracker,
    diagnose::wait_on,
    session::{PreviewSession, draw_view, pose},
};
use crate::{bundle::Res, runtime::parse};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

/// Draws before the scene counts as loaded.
const SETTLE: u32 = 8;

/// Parts as they lie in parts.bin: place, width, height, layers and texels.
fn read(bytes: &[u8]) -> Vec<(u32, [u32; 2], Vec<u32>)> {
    let words: Vec<u32> = bytes.chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
    let mut rest = &words[..];
    let mut out = vec![];
    while let Some((&[place, w, h, layers], more)) = rest.split_first_chunk::<4>() {
        let Some((texels, more)) = (w as usize).checked_mul(h as usize).and_then(|n| n.checked_mul(layers as usize)).and_then(|n| more.split_at_checked(n)) else { break };
        out.push((place, [w, h], texels.to_vec()));
        rest = more;
    }
    out
}

pub fn handle(session: &mut PreviewSession, req: &Value, cancelled: &AtomicBool, progress: &ProgressTracker) -> Res<Value> {
    let size = |key: &str| req[key].as_u64().map(|v| v as u32).ok_or_else(|| format!("Missing {key}"));
    let status = session.load_scene(req, false, size("width")?, size("height")?, cancelled, progress)?;
    let active = session.active_mut().ok_or("Renderer not initialized")?;
    pose(&mut active.game, &active.opening, None, 0, cancelled, progress)?;
    draw_view(active, &mut None, &Value::Null, 0, SETTLE, true, false, false, false, 0, None, cancelled, progress)?;
    let r = active.view.spatial_mut().ok_or("only a scene with a perspective camera has light to bake")?;
    r.path_arm();
    if !r.draw(&active.game, r#"{"alpha":1.0,"scale":1.0,"cut":false}"#)? {
        return Err("No frame presented".into());
    }
    r.pump();
    let folder = Path::new(req["folder"].as_str().ok_or("Missing folder")?);
    let told = |what: &str, e: std::io::Error| format!("Failed to write {what} in {}: {e}", folder.display());
    let mut file = fs::OpenOptions::new().create(true).append(true).open(folder.join("parts.bin")).map_err(|e| told("parts.bin", e))?;
    let known = match fs::read(folder.join("known.bin")) {
        Ok(bytes) => read(&bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => vec![],
        Err(e) => return Err(format!("Failed to read known.bin in {}: {e}", folder.display())),
    };
    let done = (|| {
        let mut report = parse(&wait_on(r, r.bake_start(&active.game, &req["options"].to_string(), known))?);
        let known = json!({"bounds": report["bounds"], "sun": report["sun"], "layers": report["layers"], "air": report["air"], "mirror": report["mirror"]});
        fs::write(folder.join("state.json"), known.to_string()).map_err(|e| told("state.json", e))?;
        loop {
            if cancelled.load(Ordering::Acquire) {
                return Err("Bake cancelled".to_owned());
            }
            report = parse(&wait_on(r, r.bake_step(400.))?);
            for part in r.bake_take()? {
                let layers = part.texels.len() as u32 / (part.size[0] * part.size[1]).max(1);
                let words = [part.place, part.size[0], part.size[1], layers];
                let bytes: Vec<u8> = words.iter().chain(&part.texels).flat_map(|w| w.to_le_bytes()).collect();
                file.write_all(&bytes).map_err(|e| told("parts.bin", e))?;
            }
            let share = report["progress"].as_f64().unwrap_or(0.);
            progress.step_phase("bake", Some((share * 10_000.) as u64), Some(10_000));
            if report["done"] == true {
                return Ok(report);
            }
        }
    })();
    r.bake_stop();
    r.path_stop();
    let mut out = status;
    out["baked"] = done?;
    Ok(out)
}
