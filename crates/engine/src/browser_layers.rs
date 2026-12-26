//! Material layers that a game needs and a browser does not have.
//!
//! A build holds `art::material::MAX_LAYERS`. The player in a browser asks its
//! graphics card for the layers that every browser has, and a scene that needs
//! more does not start there.
use anyhow::Result;
use art::material::{BROWSER_LAYERS, Layer};
use serde_json::{Value, json};
use std::path::Path;

/// Models and surfaces that a warning names.
const NAMED: usize = 5;

/// Layers that a scene takes on the graphics card. A gap between slots counts.
fn needed(layers: &[Layer]) -> usize {
    layers.iter().map(|l| l.slot as usize + 1).max().unwrap_or(0)
}

/// Scenes with more layers than a browser has, the largest first. The files are
/// those of a build by name, and `initial` is the one that the game opens with.
fn over<'a>(files: impl Iterator<Item = (&'a str, impl AsRef<[u8]>)>) -> Result<Vec<(String, usize)>> {
    let mut found = vec![];
    for (name, bytes) in files {
        let Some(level) = scene(name) else { continue };
        let index: art::scene::Manifest = serde_json::from_slice(bytes.as_ref())?;
        let layers = needed(&index.materials);
        if layers > BROWSER_LAYERS {
            found.push((level.to_owned(), layers));
        }
    }
    found.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    Ok(found)
}
/// The scene whose index a file of a build is.
fn scene(file: &str) -> Option<&str> {
    let level = file.strip_suffix("scenery.json").filter(|l| l.is_empty() || l.ends_with('/'))?;
    Some(if level.is_empty() { "initial" } else { level.trim_end_matches('/') })
}

/// What `build.plan` says about the count in `usage.textures`.
pub(crate) fn sentence(textures: &Value) -> Option<String> {
    let needs = textures["browser"]["needs"].as_u64()?;
    (needs > BROWSER_LAYERS as u64).then(|| {
        let most = most(textures);
        let most = if most.is_empty() { String::new() } else { format!(" Most of them come from {most}.") };
        format!("a scene needs {needs} material layers, but a browser has {BROWSER_LAYERS}, so the game does not start there.{most} Combine small maps into one atlas, reuse maps between models, or make the game for the desktop.")
    })
}
/// The models and surfaces with the most layers, in words.
fn most(textures: &Value) -> String {
    let models = textures["models"].as_array().into_iter().flatten().filter_map(|m| Some((m["asset"].as_str()?.to_owned(), m["layers"].as_u64()?)));
    let surfaces = &textures["surfaces"];
    let named = surfaces["assets"].as_array().into_iter().flatten().filter_map(Value::as_str).take(3).collect::<Vec<_>>();
    let surfaces = surfaces["layers"].as_u64().filter(|&n| n > 0).map(|n| {
        let more = if n as usize > named.len() { ", …" } else { "" };
        (format!("surfaces such as {}{more}", named.join(", ")), n)
    });
    let mut rows = models.chain(surfaces).collect::<Vec<_>>();
    rows.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    rows.iter().take(NAMED).map(|(name, n)| format!("{name} ({n})")).collect::<Vec<_>>().join(", ")
}

/// One warning for a build that no browser can start. A build for the desktop gets none.
pub(crate) fn warning<'a>(p: &world::Project, root: &Path, files: impl Iterator<Item = (&'a str, impl AsRef<[u8]>)>) -> Result<Option<Value>> {
    if p.budgets().is_native() {
        return Ok(None);
    }
    let over = over(files)?;
    if over.is_empty() {
        return Ok(None);
    }
    // Counting who holds which layer takes a while, so it waits until somebody has to know.
    let most = most(&crate::importers::texture_usage(root, p)?);
    Ok(Some(told(&over, &most)))
}
/// The same for a build that is there already, without the names of the models.
pub(crate) fn exported<'a>(files: impl Iterator<Item = (&'a str, impl AsRef<[u8]>)>) -> Result<Option<Value>> {
    let over = over(files)?;
    Ok((!over.is_empty()).then(|| told(&over, "")))
}
/// Whether [`warning`] and [`exported`] want this file.
pub(crate) fn wants(file: &str) -> bool {
    scene(file).is_some()
}
fn told(over: &[(String, usize)], most: &str) -> Value {
    let (scene, layers) = &over[0];
    let of = if scene == "initial" { "The scene".to_owned() } else { format!("The scene {scene}") };
    let more = match over.len() - 1 {
        0 => String::new(),
        1 => " One more scene has too many as well.".into(),
        n => format!(" {n} more scenes have too many as well."),
    };
    let most = if most.is_empty() { String::new() } else { format!(" Most of them come from {most}.") };
    json!({"severity":"warning","kind":"browser_material_layers","target":"assets",
        "message":format!("{of} needs {layers} material layers, but a browser has {BROWSER_LAYERS}. The game does not start in a browser. A desktop game can have {}.{more}{most}", art::material::MAX_LAYERS),
        "hint":"Combine small maps into one atlas or reuse maps between models. build.plan with usage:true lists who holds which layers. A game that is only for the desktop sets game.budgets.target to \"native\".",
        "limit":BROWSER_LAYERS,"count":over.len(),
        "scenes":over.iter().take(32).map(|(scene,layers)|json!({"scene":scene,"layers":layers})).collect::<Vec<_>>()})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index(slots: &[u32]) -> Vec<u8> {
        let layer = |slot: &u32| Layer { slot: *slot, ..Default::default() };
        let index = art::scene::Manifest { materials: slots.iter().map(layer).collect(), ..Default::default() };
        serde_json::to_vec(&index).unwrap()
    }

    #[test]
    fn a_scene_with_more_layers_than_a_browser_has_is_named() {
        let all = |count: u32| (0..count).collect::<Vec<_>>();
        let files = [
            ("levels/a/scenery.json", index(&all(300))),
            ("levels/b/scenery.json", index(&all(256))),
            ("levels/c/scenery.json", index(&[0, 1, 400])), // A slot of its own, far up.
            ("levels/c/notscenery.json", vec![]),
            ("scenery.json", index(&all(257))),
            ("scenery/foundation.mesh", vec![1]),
        ];
        let files = |from: usize| files[from..].iter().filter(|f| wants(f.0)).map(|(name, bytes)| (*name, bytes.clone()));
        let told = exported(files(0)).unwrap().unwrap();
        assert_eq!(told["scenes"], json!([{"scene":"levels/c","layers":401},{"scene":"levels/a","layers":300},{"scene":"initial","layers":257}]));
        let message = told["message"].as_str().unwrap();
        assert!(message.starts_with("The scene levels/c needs 401 material layers, but a browser has 256.") && message.contains("2 more scenes"), "{message}");
        let told = exported(files(3)).unwrap().unwrap();
        assert!(told["message"].as_str().unwrap().starts_with("The scene needs 257 "), "{told}");
        assert_eq!(exported([("scenery.json", index(&all(256)))].into_iter()).unwrap(), None);
        assert_eq!(exported([("scenery.json", index(&[]))].into_iter()).unwrap(), None);

        // A desktop has the room, so nobody counts there.
        let mut p = world::fixtures::example();
        p.game.budgets = serde_json::from_value(json!({"target":"native"})).unwrap();
        assert_eq!(warning(&p, Path::new("nowhere"), files(0)).unwrap(), None);
    }

    #[test]
    fn the_plan_names_who_holds_the_most_layers() {
        let mut textures = json!({"browser":{"limit":256,"needs":256},
            "models":[{"asset":"tower","layers":9},{"asset":"hut","layers":120}],
            "surfaces":{"layers":130,"assets":["moss","slate","sand","clay"]}});
        assert_eq!(sentence(&textures), None);
        textures["browser"]["needs"] = json!(259);
        let said = sentence(&textures).unwrap();
        assert!(said.contains("needs 259 material layers, but a browser has 256"), "{said}");
        assert!(said.contains("from surfaces such as moss, slate, sand, … (130), hut (120), tower (9)."), "{said}");
    }
}
