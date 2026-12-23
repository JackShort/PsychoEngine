//! Headless route playback for parity checks. This is the trial that
//! `tests/runtime/measure.mjs` runs in a browser, on the sealed files of the same
//! build, through the same `render::Game` the window uses.
use crate::{bundle::{self, Bundle, Res}, crash, storage};
use serde_json::{Value, json};
use std::{path::Path, time::Instant};

pub fn play(content: Option<&Path>, route: &Path, report: &Path, data: Option<&Path>, trial: Option<crash::Trial>) -> Res<()> {
    let folder = bundle::locate(content)?;
    let bundle = Bundle::open(&folder)?;
    crash::game(&folder, &storage::data_dir(bundle.manifest["project"].as_str().unwrap_or("game"), data), &bundle.manifest);
    let world = bundle.text("world.json")?;
    let code = bundle.read("orders.psbc")?;
    let text = std::fs::read_to_string(route).map_err(|e| format!("{}: {e}", route.display()))?;
    let route: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let parse = |text: String| serde_json::from_str::<Value>(&text).map_err(|e| e.to_string());
    let config = parse(world.clone())?["game"].take();
    crash::name(config["name"].as_str().unwrap_or_default());
    let number = |key: &str, other: &str| route[key].as_u64().or(config[other].as_u64());
    let tiles = world::levels::stream::cooked::FILE;
    let cache = if bundle.has(tiles) { bundle.read(tiles)? } else { Vec::new() };
    let mut game = render::Game::with_navigation(&world, &code, &cache)?;
    drop(cache);
    if let Some(trial) = trial {
        trial.run();
    }
    let start = Instant::now();
    game.reset(number("seed", "seed").unwrap_or(0) as u32, route["seat"].as_u64().unwrap_or(255) as u8)?;
    for item in route["commands"].as_array().into_iter().flatten() {
        game.command(&item.to_string())?;
    }
    if route["recording"].is_object() {
        game.restore(&route["recording"].to_string())?;
    } else {
        game.advance(number("ticks", "tickLimit").ok_or("the route has no length")? as u32)?;
    }
    let ms = start.elapsed().as_secs_f64() * 1000.;
    let status = parse(game.status())?;
    let saved = game.save();
    let receipts = parse(game.receipts())?;
    let (length, digest) = (game.tick(), game.digest());
    let mut checkpoints = vec![];
    for fraction in [0.73, 0.31, 0.06] {
        let tick = (length as f64 * fraction).floor() as u32;
        game.seek(tick)?;
        let at = game.digest();
        game.seek(length)?;
        checkpoints.push(json!({"tick":tick,"at":at,"match":game.digest()==digest}));
    }
    game.restore(&saved)?;
    let restored = game.digest() == digest;
    let pass = restored && checkpoints.iter().all(|c| c["match"] == true);
    let out = json!({"status":status,"recording":parse(saved)?,"receipts":receipts,"ms":ms,"checkpoints":checkpoints,"restored":restored,
        "verdict":if pass{"pass"}else{"fail"},"route":route.get("id").cloned().unwrap_or(json!("inline")),"tick":length,"digest":digest,
        "runner":"desktop","build":bundle.build(),"layer":"native player simulation",
        "platform":{"os":std::env::consts::OS,"arch":std::env::consts::ARCH,"player":env!("CARGO_PKG_VERSION")}});
    std::fs::write(report, serde_json::to_vec(&out).map_err(|e| e.to_string())?).map_err(|e| format!("{}: {e}", report.display()))
}
