//! One bake from the request to the asset.
use crate::folder::Folder;
use anyhow::{Context, Result, bail, ensure};
use art::visual::{
    kept::{Kept, Part},
    light::{Light, PROBE},
    room::{Ask, Block, Left},
};
use engine::{
    assets,
    baked_light::{self, Settings},
    error::{Args, fault},
    jobs::{self, NewJob},
    levels,
    preview::Bench,
    store::{self, Db, Session},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path, time::Instant};
use world::{Asset, Project};

const OP: &str = "scene.bake";
/// As many as every device can hold (`MOST` in the player's bake/mirror.rs).
const MOST_VOLUMES: usize = 42;
type Watch<'a> = &'a mut dyn FnMut(&Value) -> Result<()>;

/// Lowest and highest of each number.
pub const LIMITS: [(&str, f64, f64); 10] = [
    ("texelsPerMeter", 0.05, 512.),
    ("margin", 1., 16.),
    ("maxTriangles", 1., 4_000_000.),
    ("pageEdge", 256., 8192.),
    ("samples", 4., 65536.),
    ("bounces", 0., 64.),
    ("smooth", 0., 32.),
    ("probeSpacing", 0., 64.),
    ("reflectionEdge", 0., 512.),
    ("seed", 0., u32::MAX as f64),
];

/// As the player takes it (`Options` in its path_tracer/bake.rs).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Trace {
    samples: u32,
    bounces: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    clamp: Option<f32>,
    seed: u32,
    smooth: u32,
    shared: bool,
    /// Metres between the probes for what moves, 0 for none.
    probe_spacing: f32,
    /// Texels along a face of each reflection volume's picture, 0 for none.
    reflection_edge: u32,
}
impl Default for Trace {
    fn default() -> Self {
        Self { samples: 256, bounces: 8, clamp: None, seed: 0, smooth: 4, shared: false, probe_spacing: 0.5, reflection_edge: 64 }
    }
}
/// What a request asks for, over what the last bake of the level had.
fn wishes(a: &Value, last: Option<&Settings>) -> Result<(Ask, Trace)> {
    let (mut ask, mut trace) = match last {
        Some(s) => (s.ask, serde_json::from_value(s.trace.clone()).unwrap_or_default()),
        None => (Ask::default(), Trace::default()),
    };
    let mut numbers = BTreeMap::new();
    for (key, low, high) in LIMITS {
        let Some(v) = a.get(key).filter(|v| !v.is_null()) else { continue };
        let n = v.as_f64().filter(|n| (low..=high).contains(n) && (["texelsPerMeter", "probeSpacing"].contains(&key) || n.fract() == 0.));
        numbers.insert(key, n.with_context(|| format!("{key} must be {low} to {high}"))?);
    }
    let whole = |key: &str, to: &mut u32| numbers.get(key).into_iter().for_each(|n| *to = *n as u32);
    whole("margin", &mut ask.margin);
    whole("maxTriangles", &mut ask.triangles);
    whole("pageEdge", &mut ask.edge);
    whole("samples", &mut trace.samples);
    whole("bounces", &mut trace.bounces);
    whole("smooth", &mut trace.smooth);
    whole("seed", &mut trace.seed);
    whole("reflectionEdge", &mut trace.reflection_edge);
    ensure!(trace.reflection_edge == 0 || trace.reflection_edge.is_power_of_two() && trace.reflection_edge >= 16, "reflectionEdge must be 16, 32, 64, 128, 256 or 512, or 0 for none");
    if let Some(n) = numbers.get("texelsPerMeter") {
        ask.texels_per_meter = *n as f32;
    }
    if let Some(n) = numbers.get("probeSpacing") {
        ensure!(*n == 0. || *n >= 0.1, "probeSpacing must be 0.1 to 64, or 0 for no probes");
        trace.probe_spacing = *n as f32;
    }
    if let Some(v) = a.get("clamp") {
        trace.clamp = match v.as_f64() {
            Some(c) if c > 0. && c.is_finite() => Some(c as f32),
            None if v.is_null() => None,
            _ => bail!("clamp must be above 0, or null for none"),
        };
    }
    if let Some(shared) = a["shared"].as_bool() {
        trace.shared = shared;
    }
    Ok((ask, trace))
}

struct Made {
    /// The level by itself with its light, to look at.
    scene: Project,
    kept: Kept,
    id: String,
    asset: Asset,
    report: Value,
    folder: Folder,
}
/// The scene of one level and the level's name.
fn scene(p: &Project, a: &Value) -> Result<(Option<String>, Project)> {
    let Some(c) = world::levels::config(p) else {
        ensure!(a.opt("level").is_none(), "this project has no levels. Leave level out");
        return Ok((None, p.clone()));
    };
    ensure!(!world::levels::stream::enabled(p), "a world that is streamed in cells cannot be baked yet. Its places keep the live light");
    let name = a.opt("level").unwrap_or(&c.initial);
    ensure!(c.scenes.contains_key(name), "unknown level {name}. The project has {}", c.scenes.keys().cloned().collect::<Vec<_>>().join(", "));
    let mut found = None;
    levels::each_scope(p, |at, scene| {
        if at == Some(name) {
            found = Some(scene.clone());
        }
        Ok(())
    })?;
    Ok((Some(name.into()), found.context("the level has no scene")?))
}
fn asset(bytes: &[u8], settings: &Settings, distribute: bool) -> Result<Asset> {
    let digest = world::digest(bytes);
    Ok(Asset {
        source: assets::source_name(&digest, baked_light::FORMAT),
        digest,
        format: baked_light::FORMAT.into(),
        license: "Made from this project by scene.bake".into(),
        author: "scene.bake".into(),
        distribute,
        bytes: bytes.len(),
        settings: serde_json::to_value(settings)?,
    })
}
/// Why parts have no baked light, most frequent first.
fn reasons(left: &[(String, String)]) -> Vec<Value> {
    let mut by = BTreeMap::<&str, Vec<&str>>::new();
    left.iter().for_each(|(entity, why)| by.entry(why).or_default().push(entity));
    let mut rows: Vec<_> = by.into_iter().collect();
    rows.sort_by_key(|(why, v)| (std::cmp::Reverse(v.len()), *why));
    let row = |(why, mut names): (&str, Vec<&str>)| {
        let count = names.len();
        names.dedup();
        names.truncate(6);
        json!({"why":why,"parts":count,"entities":names})
    };
    rows.into_iter().map(row).collect()
}

enum Out {
    /// The last bake holds and was made with the same settings.
    Same(String, Settings),
    Made(Box<Made>),
}
fn trace(db: &Db, s: &Session, p: &Project, a: &Value, watch: Watch) -> Result<Out> {
    let begun = Instant::now();
    let (level, mut scene) = scene(p, a)?;
    let last = baked_light::of(p, level.as_deref()).map(|(id, asset)| Ok::<_, anyhow::Error>((id.to_owned(), baked_light::settings(asset)?, asset.distribute))).transpose()?;
    let (ask, options) = wishes(a, last.as_ref().map(|l| &l.1))?;
    ask.check().map_err(anyhow::Error::msg)?;
    let old = last.as_ref().filter(|_| !a.flag("again")).and_then(|(id, settings, _)| {
        let same = serde_json::to_value(&options).is_ok_and(|now| settings.trace == now);
        same.then(|| Kept::read(&assets::bytes(&db.root, &p.assets[id]).ok()?).ok()).flatten()
    });
    let around = baked_light::around(&scene)?;
    let digest = baked_light::fingerprint(&around);
    // After the parts come the probes of the air, at place 0, and the pictures
    // of the reflection volumes, from place 1 on.
    let volumes = if options.reflection_edge > 0 && scene.game.environment.reflection_probes.len() <= MOST_VOLUMES { scene.game.environment.reflection_probes.len() } else { 0 };
    let others = (0..=volumes as u32).skip(usize::from(options.probe_spacing <= 0.));
    let options = serde_json::to_value(&options)?;
    let id = match (a.opt("id"), &last, &level) {
        (Some(id), ..) => engine::error::id(id)?.to_owned(),
        (None, Some(last), _) => last.0.clone(),
        (None, None, Some(level)) => format!("baked-light-{level}"),
        (None, None, None) => "baked-light".into(),
    };
    if p.assets.get(&id).is_some_and(|v| v.format != baked_light::FORMAT || v.settings["level"].as_str() != level.as_deref()) {
        bail!("{id} is another asset. Choose another id");
    }
    if let Some((old, settings, _)) = &last
        && !a.flag("again")
        && (settings.ask, &settings.trace, &settings.around, old) == (ask, &options, &digest, &id)
    {
        return Ok(Out::Same(id, settings.clone()));
    }
    let distribute = a.get("distribute").and_then(Value::as_bool).unwrap_or(last.is_none_or(|l| l.2));
    let mut settings = Settings { level: None, ask, trace: options.clone(), around: digest, room: true, report: Value::Null };
    scene.assets.retain(|_, v| v.format != baked_light::FORMAT);
    scene.assets.insert(id.clone(), asset(b"-", &settings, distribute)?);
    watch(&json!({"phase":"room"}))?;
    let bench = Bench::new(db, &scene)?;
    #[derive(Deserialize)]
    struct Room {
        blocks: Vec<Block>,
        left: Vec<Left>,
        light: Option<Light>,
    }
    let room: Room = serde_json::from_slice(&bench.read(baked_light::ROOM)?)?;
    let mut left: Vec<(String, String)> = room.left.iter().map(|l| (l.entity.clone(), l.why.clone())).collect();
    let nothing = |left: &[(String, String)]| fault("nothing_to_bake", "No part of this level can hold baked light. It takes opaque visuals that stand still. See guide baked light", json!({"left":reasons(left)}));
    let (false, Some(light)) = (room.blocks.is_empty(), room.light) else { return nothing(&left) };

    let key = world::fingerprint(&(engine::VERSION, &settings.around, &options, &room.blocks));
    let folder = Folder::open(&db.root, &key[..20])?;
    if a.flag("again") {
        // Whoever asks again wants no part of the last one.
        let _ = std::fs::remove_file(folder.0.join("parts.bin"));
    }
    let carried = folder.parts()?;
    let missing: Vec<u32> = room.blocks.iter().map(|b| b.place).chain(others).filter(|p| !carried.contains_key(p)).collect();
    let mut about = Value::Null;
    if !missing.is_empty() {
        // The player takes a sample of each part whose geometry and place are
        // the same, and traces it only if its light has changed. When a bake
        // carries on, the parts that kept their light are done already.
        let old = old.as_ref().filter(|_| carried.is_empty());
        let known: BTreeMap<&str, (&Part, &[u32])> = old.into_iter().flat_map(Kept::parts).map(|(b, texels)| (b.digest.as_str(), (b, texels))).collect();
        let parts = room.blocks.iter().filter_map(|b| known.get(b.digest.as_str()).map(|(part, texels)| (b.place, part.size, *texels)));
        let cubes = old.and_then(|o| o.mirror.as_ref().map(|m| (m, &o.cubes)));
        let cubes = cubes.into_iter().flat_map(|(mirror, cubes)| {
            let now = scene.game.environment.reflection_probes.iter().zip(1..);
            now.filter_map(move |(v, place)| {
                let k = mirror.captures.iter().position(|c| *c == v.origin().to_array())?;
                Some((place, [6, mirror.each() as u32 / 6], &cubes[k * mirror.each()..(k + 1) * mirror.each()]))
            })
        });
        folder.know(parts.chain(cubes))?;
        let mut order = options.clone();
        let gone: Vec<_> = known.iter().filter(|(digest, _)| !room.blocks.iter().any(|b| b.digest == **digest)).filter_map(|(_, (part, _))| part.bounds).collect();
        if !gone.is_empty() {
            order["gone"] = json!(gone);
        }
        if !carried.is_empty() {
            order["only"] = json!(missing);
        }
        about = bench.bake(db, s, &folder.0, &order, watch)?["baked"].take();
    }
    let (parts, state) = (folder.parts()?, folder.state()?);
    let mut kept = Kept { layers: state.layers, sun: state.sun, around, ..Default::default() };
    let mut texels = 0u64;
    for b in &room.blocks {
        let Some(part) = parts.get(&b.place) else {
            left.push((b.entity.clone(), "nothing of it is in the traced scene".into()));
            continue;
        };
        kept.push(b.digest.clone(), part.size, &part.texels).map_err(anyhow::Error::msg)?;
        kept.blocks.last_mut().unwrap().bounds = state.bounds.get(&b.place).copied();
        texels += u64::from(part.size[0]) * u64::from(part.size[1]);
    }
    if kept.blocks.is_empty() {
        return nothing(&left);
    }
    if let Some((air, part)) = state.air.zip(parts.get(&0)) {
        ensure!(part.texels.len() == air.count() * PROBE, "the probes of the bake do not fit their box");
        (kept.air, kept.probes) = (Some(air), part.texels.clone());
    }
    if let Some(mirror) = state.mirror
        && let Some(cubes) = (1..=mirror.captures.len() as u32).map(|k| parts.get(&k).filter(|p| p.texels.len() == mirror.each())).collect::<Option<Vec<_>>>()
    {
        (kept.mirror, kept.cubes) = (Some(mirror), cubes.into_iter().flat_map(|p| p.texels.iter().copied()).collect());
    }
    let bytes = kept.write();
    let limit = p.budgets().assets.max_file_bytes;
    if bytes.len() as u64 > limit {
        let mib = |n: f64| n / 1048576.;
        let fits = f64::from(ask.texels_per_meter) * (limit as f64 / bytes.len() as f64).sqrt() * 0.95;
        return fault("baked_light_too_large", &format!("The light takes {:.1} MiB, more than the {:.0} MiB that an asset may have", mib(bytes.len() as f64), mib(limit as f64)),
            json!({"fix":format!("Bake with texelsPerMeter {fits:.1}{}, or raise game.budgets.assets.maxFileBytes", if state.layers == 4 { ", or with shared" } else { "" })}));
    }
    let round = |x: f64| (x * 1e4).round() / 1e4;
    let least = room.blocks.iter().map(|b| b.texels_per_meter).fold(f32::MAX, f32::min);
    let shipped = u64::from(light.size[0]) * u64::from(light.size[1]) * u64::from(light.pages * state.layers) * 4 + u64::from(light.count) * 4 + (kept.probes.len() + kept.cubes.len()) as u64 * 4;
    let mut report = json!({
        "parts": kept.blocks.len(), "texels": texels,
        "atlas": {"size": light.size, "pages": light.pages, "layers": state.layers, "filled": round(texels as f64 / (f64::from(light.size[0]) * f64::from(light.size[1]) * f64::from(light.pages)))},
        "bytes": {"stored": bytes.len(), "shipped": shipped},
    });
    if let Some(air) = kept.air {
        report["probes"] = json!({"count": air.count(), "spacing": air.step.map(|s| round(f64::from(s))), "bytes": kept.probes.len() * 4});
        if let Some(inside) = about["probes"]["inside"].as_u64() {
            report["probes"]["inside"] = json!(inside);
        }
    }
    if let Some(mirror) = &kept.mirror {
        report["reflections"] = json!({"volumes": mirror.captures.len(), "edge": mirror.side, "bytes": kept.cubes.len() * 4});
        let boxes = &scene.game.environment.reflection_probes;
        let inside: Vec<_> = about["reflections"]["inside"].as_array().into_iter().flatten().filter_map(|i| boxes.get(i.as_u64()? as usize)).map(|b| &b.id).collect();
        if !inside.is_empty() {
            report["reflections"]["inside"] = json!(inside);
        }
    }
    if !about["withoutReflections"].is_null() {
        report["reflections"] = json!({"volumes": 0, "why": about["withoutReflections"]});
    }
    if let Some(noise) = about["noise"].as_f64() {
        report["noise"] = json!(round(noise));
        report["dropped"] = json!(round(about["dropped"].as_f64().unwrap_or(0.)));
    }
    settings = Settings { room: false, report: report.clone(), ..settings };
    scene.assets.insert(id.clone(), asset(&bytes, &settings, distribute)?);
    settings.level = level;
    let asset = asset(&bytes, &settings, distribute)?;
    assets::persist(&db.root, &asset.digest, &bytes)?;
    if least < ask.texels_per_meter * 0.8 {
        report["coarsest"] = json!({"texelsPerMeter":least,"why":"parts that would be wider than a page"});
    }
    if let Some(n) = about["kept"].as_u64() {
        (report["kept"], report["traced"]) = (json!(n), about["texels"].clone());
    }
    if !carried.is_empty() {
        report["carried"] = json!(carried.len());
    }
    report["left"] = json!(reasons(&left));
    // Neither gave light nor held it back.
    if about["notTraced"].as_array().is_some_and(|g| !g.is_empty()) {
        report["notTraced"] = about["notTraced"].take();
    }
    report["seconds"] = json!(round(begun.elapsed().as_secs_f64()));
    report["traceSeconds"] = json!(round(about["traceMs"].as_f64().unwrap_or(0.) / 1000.));
    Ok(Out::Made(Box::new(Made { scene, kept, id, asset, report, folder })))
}
fn put(p: &mut Project, made: &Made) -> Result<()> {
    let level = made.asset.settings["level"].as_str();
    if let Some(old) = baked_light::of(p, level).map(|(id, _)| id.to_owned()) {
        p.assets.remove(&old);
    }
    ensure!(!p.assets.contains_key(&made.id), "{} is another asset by now. Choose another id", made.id);
    p.assets.insert(made.id.clone(), made.asset.clone());
    Ok(())
}
/// The answer once the light is in the project.
fn answer(db: &Db, s: &Session, a: &Value, mut edit: Value, made: Made, watch: Watch) -> Value {
    let mut out = made.report;
    (out["state"], out["asset"], out["level"]) = (json!("baked"), json!(made.id), made.asset.settings["level"].clone());
    for key in ["revision", "sequence"] {
        if !edit[key].is_null() {
            out[key] = edit[key].take();
        }
    }
    made.folder.close();
    // The light is in the project by now, whatever becomes of this.
    if a.get("compare").and_then(Value::as_bool).unwrap_or(true)
        && let Err(e) = crate::worst::find(db, s, &made.scene, &made.kept, watch, &mut out)
    {
        out["worst"] = json!({"why":format!("the level could not be compared with the traced picture: {e:#}")});
    }
    out
}
fn same(id: &str, settings: &Settings, revision: &str) -> Value {
    let mut out = settings.report.clone();
    (out["state"], out["asset"], out["level"], out["revision"]) = (json!("unchanged"), json!(id), json!(settings.level), json!(revision));
    out["note"] = json!("The last bake still holds and had the same settings. Set again to repeat it.");
    out
}

pub fn bake(db: &Db, s: &Session, a: &Value) -> Result<Value> {
    s.require("stage")?;
    let key = store::request(a)?;
    let base = a.text("base")?;
    if a.flag("background") {
        if let Some(done) = jobs::queued(db, s, OP, a)? {
            return Ok(done);
        }
        // Say what is wrong with the request now, not in the job.
        let p = store::read(&db.sql, base)?;
        let (level, _) = scene(&p, a)?;
        let last = baked_light::of(&p, level.as_deref()).map(|(_, v)| baked_light::settings(v)).transpose()?;
        wishes(a, last.as_ref())?;
        engine::desktop::tracer()?;
        return jobs::submit(db, s, a, NewJob { operation: OP, revision: base, args: json!({"request":a}), answer: json!({}), check: &|_| Ok(()) });
    }
    if let Some(done) = store::receipt(&db.sql, &s.actor, OP, key, a)? {
        return Ok(done);
    }
    let head = store::head(&db.sql, &s.branch)?;
    if head != base {
        return fault("revision_conflict", "The target branch advanced", json!({"base":base,"head":head,"retry":"read_then_rebase"}));
    }
    match trace(db, s, &store::read(&db.sql, base)?, a, &mut |_| Ok(()))? {
        Out::Same(id, settings) => Ok(same(&id, &settings, base)),
        Out::Made(made) => {
            let edit = db.edit(s, OP, a, |p| put(p, &made).map(|()| json!({"asset":made.id})))?;
            Ok(answer(db, s, a, edit, *made, &mut |_| Ok(())))
        }
    }
}
pub fn job(db: &Db, s: &Session, a: &Value, watch: Watch) -> Result<Value> {
    let made = match trace(db, s, &store::read(&db.sql, a.text("base")?)?, a, watch)? {
        Out::Same(id, settings) => return Ok(same(&id, &settings, a.text("base")?)),
        Out::Made(made) => *made,
    };
    // Others may have worked on the branch meanwhile. The light goes on top of
    // that and says for itself which scene it holds for.
    for _ in 0..8 {
        let head = store::head(&db.sql, &s.branch)?;
        let request = json!({"base":head,"requestKey":format!("{}:{head}", world::fingerprint(a))});
        match db.edit(s, OP, &request, |p| put(p, &made).map(|()| json!({"asset":made.id}))) {
            Ok(edit) => {
                let mut out = answer(db, s, a, edit, made, watch);
                if head != a.text("base")? {
                    let p = store::read(&db.sql, &store::head(&db.sql, &s.branch)?)?;
                    let states = baked_light::states(&p)?;
                    if let Some(old) = states.iter().find(|v| json!(v.id) == out["asset"] && !v.fresh()) {
                        out["old"] = json!(baked_light::changed(&db.root, old)?);
                        out["note"] = json!("The scene changed while it was baked, so the game does not show this light. Bake once more");
                    }
                }
                return Ok(out);
            }
            Err(_) if store::head(&db.sql, &s.branch)? != head => {}
            Err(e) => return Err(e),
        }
    }
    bail!("the branch changes too fast to add the light. Send the same request again")
}

pub fn list(root: &Path, p: &Project, revision: &str) -> Result<Value> {
    let mut out = vec![];
    for state in baked_light::states(p)? {
        let mut row = json!({"asset":state.id,"level":state.settings.level,"holds":state.fresh(),
            "texelsPerMeter":state.settings.ask.texels_per_meter,"trace":state.settings.trace});
        for (k, v) in state.settings.report.as_object().into_iter().flatten() {
            row[k] = v.clone();
        }
        if !state.fresh() {
            let mut changed = baked_light::changed(root, &state)?;
            row["changes"] = json!(changed.len());
            changed.truncate(24);
            row["changed"] = json!(changed);
        }
        out.push(row);
    }
    Ok(json!({"revision":revision,"bakes":out}))
}
