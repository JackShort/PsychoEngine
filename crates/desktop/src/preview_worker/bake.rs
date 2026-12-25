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

/// Leave out what an earlier try of the same job finished. False if there was none:
/// then the engine has said already what is missing.
fn carry_on(options: &mut Value, finished: &[u32], state: impl FnOnce() -> Option<Vec<u8>>) -> bool {
    let Some(last) = finished.last() else { return false };
    let all: Vec<u32> = if let Some(only) = options["only"].as_array() {
        only.iter().filter_map(|v| v.as_u64()).map(|v| v as u32).collect()
    } else {
        let Some(state) = state().and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok()) else { return false };
        // The probes have place 0, and the captures of reflections the next ones.
        let captures = state["mirror"]["captures"].as_array().map_or(0, |c| c.len() as u32);
        let parts = state["bounds"].as_object().into_iter().flat_map(|b| b.keys()).filter_map(|place| place.parse().ok());
        (state["air"].is_null() as u32..=captures).chain(parts).collect()
    };
    let mut left: Vec<u32> = all.iter().copied().filter(|place| !finished.contains(place)).collect();
    let again = left.len() < all.len();
    if left.is_empty() {
        // A bake of nothing is an error.
        left.push(*last);
    }
    options["only"] = json!(left);
    again
}

pub fn handle(session: &mut PreviewSession, req: &Value, cancelled: &AtomicBool, progress: &ProgressTracker) -> Res<Value> {
    let before = render::broken_off::total();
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
    let mut options = req["options"].clone();
    let finished: Vec<u32> = read(&fs::read(folder.join("parts.bin")).map_err(|e| told("parts.bin", e))?).iter().map(|part| part.0).collect();
    let again = carry_on(&mut options, &finished, || fs::read(folder.join("state.json")).ok());
    let known = match fs::read(folder.join("known.bin")) {
        // Parts that kept their light are the first to be finished.
        _ if again => vec![],
        Ok(bytes) => read(&bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => vec![],
        Err(e) => return Err(format!("Failed to read known.bin in {}: {e}", folder.display())),
    };
    let done = (|| {
        let mut report = parse(&wait_on(r, r.bake_start(&active.game, &options.to_string(), known))?);
        let known = json!({"bounds": report["bounds"], "sun": report["sun"], "layers": report["layers"], "air": report["air"], "mirror": report["mirror"]});
        fs::write(folder.join("state.json"), known.to_string()).map_err(|e| told("state.json", e))?;
        loop {
            if cancelled.load(Ordering::Acquire) {
                return Err("Bake cancelled".to_owned());
            }
            report = parse(&wait_on(r, r.bake_step(400.))?);
            let parts = r.bake_take()?;
            // What lies in the file is never traced again.
            if render::broken_off::total() != before {
                return Err(render::broken_off::WHY.to_owned());
            }
            for part in parts {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_that_runs_again_leaves_out_what_it_finished() {
        let state = |air: Value| move || Some(json!({"bounds": {"3": [], "4": [], "9": []}, "air": air, "mirror": {"captures": [0, 0]}}).to_string().into_bytes());
        let mut options = json!({"samples": 4});
        assert!(!carry_on(&mut options, &[], || None));
        assert!(carry_on(&mut options, &[1, 4], state(json!({}))));
        assert_eq!(options, json!({"samples": 4, "only": [0, 2, 3, 9]}));
        assert!(carry_on(&mut options, &[1, 4, 9], || None));
        assert_eq!(options["only"], json!([0, 2, 3]));
        // The engine's own list never holds what lay there before.
        assert!(!carry_on(&mut options, &[1, 4, 9], || None));
        assert_eq!(options["only"], json!([0, 2, 3]));
        // Something has to be left.
        assert!(carry_on(&mut options, &[0, 3, 2], || None));
        assert_eq!(options["only"], json!([2]));
        let mut options = json!({});
        assert!(carry_on(&mut options, &[1, 4], state(Value::Null)));
        assert_eq!(options["only"], json!([2, 3, 9]));
    }
}
