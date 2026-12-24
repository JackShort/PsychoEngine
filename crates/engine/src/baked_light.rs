//! Baked light as part of a project: an asset of the format `light` for each
//! level, which a build lays into that level's atlas. It holds for the scene
//! that it was traced in and for no other, so it brings a digest of all that
//! gave or met light. Where that has changed the level is built without it
//! and keeps the live light. See docs/baked-light.md.
use anyhow::{Context, Result, ensure};
use art::visual::{kept::Kept, room::Ask};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};
use world::{Asset, Project};

pub const FORMAT: &str = "light";
/// What a cook that only makes room says about it, beside its other files.
pub const ROOM: &str = "baked-room.json";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// The level whose light this is. Absent in a project without levels.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
    pub ask: Ask,
    /// How it was traced.
    pub trace: Value,
    /// Digest of `around` for the scene that it was traced in.
    pub around: String,
    /// Make room for light that is still to come. No revision has this.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub room: bool,
    pub report: Value,
}
pub fn settings(asset: &Asset) -> Result<Settings> {
    let out: Settings = serde_json::from_value(asset.settings.clone()).context("invalid settings of baked light")?;
    out.ask.check().map_err(anyhow::Error::msg)?;
    Ok(out)
}
fn all(p: &Project) -> impl Iterator<Item = (&String, &Asset)> {
    p.assets.iter().filter(|(_, a)| a.format == FORMAT)
}
/// The bake of a level, by its asset.
pub fn of<'a>(p: &'a Project, level: Option<&str>) -> Option<(&'a str, &'a Asset)> {
    all(p).find(|(_, a)| a.settings["level"].as_str() == level).map(|(k, a)| (k.as_str(), a))
}
pub(crate) fn users(p: &Project, asset: &Asset) -> Option<String> {
    let level = asset.settings["level"].as_str();
    match (world::levels::config(p), level) {
        // One level of many, cut out to be built, keeps the bakes of all.
        (None, _) => Some("baked light".into()),
        (Some(c), Some(name)) if c.scenes.contains_key(name) => Some(format!("level:{name}:baked light")),
        _ => None,
    }
}
pub(crate) fn validate(p: &Project) -> Result<()> {
    let mut seen = std::collections::BTreeSet::new();
    for (k, a) in all(p) {
        let s = settings(a).with_context(|| format!("asset {k}"))?;
        ensure!(seen.insert(s.level), "{k} is a second bake of the same level. Remove one of them");
    }
    Ok(())
}

/// A digest of each thing that gives light to the scene or stands in its way,
/// by name. What moves by itself is left out, as no bake sees it, but not the
/// lamps on it. When in doubt a thing counts.
pub fn around(p: &Project) -> Result<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    let mut put = |name: String, value: &Value| {
        out.insert(name, world::fingerprint(value)[..16].to_owned());
    };
    let mut moving = std::collections::BTreeSet::new();
    for e in &p.scene.entities {
        let c = &e.components;
        let moves = art::visual::room::moves(p, e);
        if moves {
            moving.insert(e.id.as_str());
        }
        let shape = if moves { json!(null) } else { json!([c.visual, c.prop, c.decal, c.render_target, c.plugin_data]) };
        if c.light.is_none() && (moves || c.visual.is_none() && c.prop.is_none() && c.decal.is_none() && c.plugin_data.is_empty()) {
            continue;
        }
        let at = world::visual::placement::Anchor::new(p, e).map_err(anyhow::Error::msg)?.fallback;
        put(format!("entity {}", e.id), &json!([at.to_cols_array(), shape, c.light]));
    }
    // Only where they stand counts: the box around each bends the picture later.
    let captures: Vec<_> = p.game.environment.reflection_probes.iter().map(|r| r.origin().to_array()).collect();
    if !captures.is_empty() {
        put("reflection volumes".into(), &json!(captures));
    }
    let mut environment = serde_json::to_value(&p.game.environment)?;
    if let Some(e) = environment.as_object_mut() {
        // How the picture is shown, and what stirs leaves.
        for key in ["exposure", "grade", "reflectionProbes", "wind"] {
            e.remove(key);
        }
    }
    put("environment".into(), &environment);
    put("terrain".into(), &serde_json::to_value(p.game.terrain())?);
    put("geometry budgets".into(), &serde_json::to_value(p.budgets().geometry)?);
    for (k, config) in &p.game.plugin_configs {
        put(format!("plugin {k}"), config);
    }
    for (k, v) in &p.materials {
        put(format!("material {k}"), &serde_json::to_value(v)?);
    }
    for (k, v) in &p.material_instances {
        put(format!("material {k}"), &serde_json::to_value(v)?);
    }
    for (k, v) in &p.material_functions {
        put(format!("material function {k}"), &serde_json::to_value(v)?);
    }
    for (k, a) in &p.assets {
        if matches!(a.format.as_str(), FORMAT | "wav" | "ttf" | "otf" | "glyphs" | "svg") {
            continue;
        }
        let used = crate::assets::users(p, k);
        if used.iter().any(|u| !u.starts_with("ui:") && !moving.contains(u.as_str())) {
            put(format!("asset {k}"), &json!([a.format, a.digest, a.settings]));
        }
    }
    Ok(out)
}
pub fn fingerprint(around: &BTreeMap<String, String>) -> String {
    world::fingerprint(around)
}
/// Names of what is new, gone or different.
pub fn changes(old: &BTreeMap<String, String>, new: &BTreeMap<String, String>) -> Vec<String> {
    let mut out: Vec<String> = new.iter().filter(|(k, v)| old.get(*k) != Some(v)).map(|(k, _)| k.clone()).collect();
    out.extend(old.keys().filter(|k| !new.contains_key(*k)).map(|k| format!("{k} (gone)")));
    out
}

/// What the cook of a scene does about baked light.
pub(crate) struct Plan {
    pub ask: Ask,
    /// None makes room only.
    pub kept: Option<Kept>,
}
pub(crate) fn plan(p: &Project, level: Option<&str>, root: &Path) -> Result<Option<Plan>> {
    let Some((name, asset)) = of(p, level) else { return Ok(None) };
    let s = settings(asset)?;
    if s.room {
        return Ok(Some(Plan { ask: s.ask, kept: None }));
    }
    if world::levels::stream::enabled(p) || s.around != fingerprint(&around(p)?) {
        return Ok(None);
    }
    let kept = Kept::read(&crate::assets::bytes(root, asset)?).map_err(|e| anyhow::anyhow!("asset {name}: {e}. Bake it again with scene.bake"))?;
    Ok(Some(Plan { ask: s.ask, kept: Some(kept) }))
}

/// One bake of a project, and whether its level will show it.
#[derive(Clone, Debug)]
pub struct State<'a> {
    pub id: &'a str,
    pub asset: &'a Asset,
    pub settings: Settings,
    /// Digests of the level as it is now. None when the level is gone.
    pub around: Option<BTreeMap<String, String>>,
}
impl State<'_> {
    pub fn fresh(&self) -> bool {
        self.settings.room || self.around.as_ref().is_some_and(|a| fingerprint(a) == self.settings.around)
    }
}
pub fn states(p: &Project) -> Result<Vec<State<'_>>> {
    let mut out = vec![];
    if all(p).next().is_none() {
        return Ok(out);
    }
    for (id, asset) in all(p) {
        out.push(State { id, asset, settings: settings(asset)?, around: None });
    }
    if world::levels::stream::enabled(p) {
        return Ok(out);
    }
    crate::levels::each_scope(p, |name, scene| {
        for s in out.iter_mut().filter(|s| s.settings.level.as_deref() == name) {
            s.around = Some(around(scene)?);
        }
        Ok(())
    })?;
    Ok(out)
}
/// What decides over the baked light of a build. None without any.
pub(crate) fn key(p: &Project) -> Result<Option<String>> {
    let states = states(p)?;
    let rows: Vec<_> = states.iter().map(|s| (s.id, &s.asset.digest, &s.asset.settings, s.fresh())).collect();
    Ok((!rows.is_empty()).then(|| world::fingerprint(&rows)))
}
/// What changed since a bake, from the bake itself.
pub fn changed(root: &Path, state: &State) -> Result<Vec<String>> {
    let Some(now) = &state.around else { return Ok(vec!["the level (gone or streamed)".into()]) };
    let kept = Kept::describe(&crate::assets::bytes(root, state.asset)?).map_err(anyhow::Error::msg)?;
    Ok(changes(&kept.around, now))
}
pub(crate) fn warning(p: &Project, root: &Path) -> Result<Option<Value>> {
    let mut old = vec![];
    for state in states(p)?.iter().filter(|s| !s.fresh()) {
        let mut changed = changed(root, state)?;
        let count = changed.len();
        changed.truncate(8);
        old.push(json!({"asset": state.id, "level": state.settings.level, "changed": changed, "count": count}));
    }
    if old.is_empty() {
        return Ok(None);
    }
    let names = old.iter().filter_map(|o| o["asset"].as_str()).collect::<Vec<_>>().join(", ");
    Ok(Some(json!({"severity":"warning","kind":"baked_light_old","target":"assets",
        "message":format!("The scene has changed since {names} was baked. The build leaves that light out and uses the live light. Run scene.bake again, or remove the asset."),
        "count":old.len(),"bakes":old})))
}
