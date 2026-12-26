//! `look: "game"`: the views of a model as the game's own renderer shows them.
//! A new project's light, plain grey ground, the stored asset on it and, for metal, the
//! reflection probe that `place` brings, all drawn by the preview worker of the
//! native player. Nothing of it enters the author's project.
//! `look: "traced"` follows light through the same stage instead.
use super::{Made, build, cache, dress, explain, graft::unknown, millis, pictures, place, record::Record, shared};
use engine::{
    assets, author, desktop,
    error::{Args, Fault},
    evidence::layers,
    path_trace::Options,
    preview, project,
    store::{Db, Session, check_active, token},
};
use pe_importers::model::pipeline;
use anyhow::{Context, Result};
use glam::{DAffine3, DVec3};
use crate::kernel::{
    coat::Reader,
    fault,
    finish::{self, Quality},
    glb,
    model::Model,
    preview::{Eye, Picture, Plan, Shot, Stand, plan},
};
use serde_json::{Value, json};
use std::{collections::{BTreeMap, BTreeSet}, fs, path::PathBuf, time::Instant};
use world::{
    Asset, Project,
    materials::{self, ParamKind, ParamValue, ResolvedMaterial},
};

pub const LOOKS: &[&str] = &["quick", "game", "traced"];
/// Seconds that a traced picture may take in a command that waits for it.
pub const PATIENCE: f64 = 30.;

/// Who draws the pictures of a stored model.
pub struct Look {
    /// Follow the light with these settings instead of the game's renderer.
    pub trace: Option<Options>,
    /// What to draw of each view. Nothing stands for the picture itself.
    pub passes: Vec<String>,
}
impl Look {
    pub fn name(&self) -> &'static str {
        if self.trace.is_none() { "game" } else { "traced" }
    }
}
/// Hears how far the pictures are. An error stops them.
pub type Watch<'a> = &'a mut dyn FnMut(&Value) -> Result<()>;

/// The renderer that a request asks for. None for the quick pictures.
pub fn wanted(a: &Value) -> Result<Option<Look>> {
    let name = a.get("look").map_or("quick", |l| l.as_str().unwrap_or_default());
    if !LOOKS.contains(&name) {
        return Err(explain(unknown("look", name, LOOKS)));
    }
    let wrong = |why: String| explain(fault::Fault::new("bad_pass", why).fix("Such as `passes: [\"beauty\", \"geomNormals\", \"uvChecker\"]`. The guide `model passes` says which shows what."));
    let passes = layers::asked(a, name == "traced").map_err(|e| wrong(format!("{e:#}")))?;
    if name == "traced" {
        let mut options = settings(a)?;
        // Without light there is nothing to average.
        if !passes.is_empty() && passes.iter().all(|p| layers::surface(p)) {
            (options.samples, options.denoise) = (1, false);
        }
        return Ok(Some(Look { trace: Some(options), passes }));
    }
    if name == "quick" && a.opt("passes") != Some("all") && let Some(pass) = passes.iter().find(|p| !pictures::quick(p)) {
        return Err(explain(fault::Fault::new("real_only", format!("The quick preview has no `{pass}`. It draws what a surface holds: beauty, {}.", layers::SURFACE.join(", ")))
            .fix("Add `look: \"game\"` or `look: \"traced\"`.")));
    }
    for key in ["trace", "background"] {
        if a.get(key).is_some_and(|v| *v != json!(false)) {
            return Err(explain(fault::Fault::new("traced_only", format!("`{key}` belongs to the traced pictures.")).fix("Add `look: \"traced\"`, or leave it out.")));
        }
    }
    Ok((name == "game").then_some(Look { trace: None, passes }))
}
/// Those of the passes asked for that the quick preview can draw.
pub fn quick(a: &Value) -> Result<Vec<String>> {
    let traced = a.opt("look") == Some("traced");
    Ok(layers::asked(a, traced)?.into_iter().filter(|p| pictures::quick(p)).collect())
}
/// `trace`, over what suits a model on a stage.
fn settings(a: &Value) -> Result<Options> {
    let mut all = json!({"samples":256,"denoise":true});
    // A job can be watched and stopped, so it takes the time that it needs.
    if !a.flag("background") {
        all["timeLimit"] = json!(PATIENCE);
    }
    let own = a.get("trace").cloned().unwrap_or_else(|| json!({}));
    let wrong = |why: String| explain(fault::Fault::new("bad_trace", why).fix("Such as `trace: {samples: 1024, timeLimit: 120}`."));
    let Some(own) = own.as_object() else { return Err(wrong("`trace` is an object of settings.".into())) };
    if own.contains_key("points") {
        return Err(wrong("A model's pictures give no `points`.".into()));
    }
    if own.get("samples").and_then(Value::as_u64).is_some_and(|n| n < 8) {
        all["denoise"] = json!(false);
    }
    for (k, v) in own {
        all[k] = v.clone();
    }
    let read = Options::parse(&json!({"pathTrace":all})).map_err(|e| wrong(format!("{e:#}").replace("pathTrace", "`trace`")))?;
    read.context("no settings")
}

/// A model as one revision has it.
pub struct Subject<'a> {
    pub project: &'a Project,
    pub id: &'a str,
    pub record: &'a Record,
    pub made: &'a mut Made,
}

/// The shots from the native player. Without one, the quick pictures, and
/// `game` or `traced` in `out` says why and what helps.
pub fn draw(db: &Db, s: &Session, of: &mut Subject, shots: &[Shot], look: &Look, watch: Watch, out: &mut Value) -> Result<Picture> {
    let clock = Instant::now();
    let count = pictures::count(shots, &look.passes).map_err(explain)?;
    let tile = pictures::tile(shots, count).map_err(explain)?;
    let plan = plan(&of.made.model, shots, tile).map_err(explain)?;
    let mut stopped = false;
    let mut heard = |progress: &Value| watch(progress).inspect_err(|_| stopped = true);
    let found = photograph(db, s, of, &plan, look, &mut heard);
    match found {
        Ok((tiles, mut about)) => {
            about["ms"] = json!(millis(clock));
            out["look"] = json!(look.name());
            out[look.name()] = about;
            if !look.passes.is_empty() {
                out["passes"] = pictures::legend(&look.passes);
            }
            plan.sheet(tiles, look.name(), &look.passes).map_err(explain)
        }
        // Whoever stopped it wants no other pictures.
        Err(e) if stopped || check_active(&db.sql, s).is_err() => Err(e),
        Err(e) => {
            out["look"] = json!("quick");
            let (own, gone): (Vec<String>, Vec<String>) = look.passes.iter().cloned().partition(|p| pictures::quick(p));
            let what = if gone.is_empty() { String::new() } else { format!(" without {}", gone.join(", ")) };
            out[look.name()] = missing(&e, &format!("These are the quick pictures{what}. The native player drew nothing."));
            pictures::made(db, s, of, shots, &own, out)
        }
    }
}
pub fn missing(why: &anyhow::Error, what: &str) -> Value {
    let fault = why.downcast_ref::<Fault>().map(|f| &f.0);
    let own = fault.and_then(|f| f["fix"].as_str());
    let fix = if let Some(fix) = own {
        fix
    } else if format!("{why:#}").contains("has no path tracer") {
        "Build the authoring player with ./scripts/native.sh, or name one in PSYCHOENGINE_PLAYER_BIN. The player that ships with games cannot trace."
    } else if desktop::local().is_err() {
        "Build the native player once with ./scripts/native.sh, or name one in PSYCHOENGINE_PLAYER_BIN."
    } else {
        "Ask again. If it stays, start the player with --preview-worker in a terminal to see what it needs: a graphics device and a player as new as the engine."
    };
    let told = fault.and_then(|f| f["message"].as_str().map(str::to_owned));
    json!({"missing":what,"why":told.unwrap_or_else(|| format!("{why:#}")),"fix":fix})
}

/// High enough that the ground hides nothing from a camera below the model.
pub const ALOFT: f64 = 60.;

#[cfg(test)]
thread_local! {
    /// Stands for a machine without a player.
    pub static NO_PLAYER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether there is a player that can draw this, said before any work is done
/// for it. Returns how to trace.
pub fn ready(look: &Look) -> Result<Option<&Options>> {
    #[cfg(test)]
    anyhow::ensure!(!NO_PLAYER.get(), "missing native player");
    let trace = look.trace.as_ref();
    if trace.is_some() { desktop::tracer().map(drop) } else { desktop::local().map(drop) }?;
    Ok(trace)
}

fn photograph(db: &Db, s: &Session, of: &mut Subject, plan: &Plan, look: &Look, watch: Watch) -> Result<(Vec<Picture>, Value)> {
    let trace = ready(look)?;
    let asset = of.project.assets.get(of.id).context("the model has no asset")?.clone();
    let owners = place::owners(&of.made.model, &asset, &assets::bytes(&db.root, &asset)?)?;
    let mut tiles: Vec<Vec<Picture>> = plan.eyes.iter().map(|_| vec![]).collect();
    let (mut about, mut again, mut traces, mut done) = (Value::Null, false, vec![], 0);
    for (k, stand) in plan.stands.iter().enumerate() {
        let ready = bodies(&of.made.model, stand, &owners);
        let scratch;
        // Moving the pieces of the stored asset shows what the game has. A
        // bent skin or a part taken from the middle of a piece needs its own.
        let (home, asset, list) = match ready {
            Some(list) => (db.root.clone(), asset.clone(), list),
            None => {
                again = true;
                let level = build::quality(&of.record.quality)?;
                dress(&cache(db, s), of.made, Quality::Final, level.texture)?;
                scratch = Scratch::new(project::local(&db.root, &format!(".engine/work/{}", token(&db.sql, "look")?))?)?;
                let made = import(&stand.still(&of.made.model), of.id, level.texture, &asset)?;
                assets::persist(&scratch.0, &made.0.digest, &made.1)?;
                for (_, surface) in surfaces(of.project, &worn(&of.made.model)) {
                    assets::persist(&scratch.0, &surface.digest, &assets::bytes(&db.root, surface)?)?;
                }
                (scratch.0.clone(), made.0, vec![(DAffine3::IDENTITY, u32::MAX)])
            }
        };
        for under in [false, true] {
            let seen: Vec<usize> = (0..plan.eyes.len()).filter(|&i| plan.eyes[i].stand == k && plan.eyes[i].under() == under).collect();
            if seen.is_empty() {
                continue;
            }
            let (low, middle) = (stand.bounds.min, stand.bounds.center());
            let at = DVec3::new(-middle.x, if under { ALOFT } else { 0. } - low.y, -middle.z);
            let stage = stage(of, &asset, &list, at)?;
            let cameras: Vec<Value> = seen.iter().map(|&i| camera(&plan.eyes[i], at)).collect();
            let mut heard = |progress: &Value| {
                let mut told = progress.clone();
                told["pictures"] = json!({"done":done,"of":plan.eyes.len()});
                watch(&told)
            };
            let stills = preview::stills(db, s, &stage, &home, plan.tile, &cameras, trace, &look.passes, &mut heard)?;
            done += cameras.len();
            traces.extend(stills.about["pathTrace"].as_array().into_iter().flatten().cloned());
            let picture = |p: image::RgbaImage| Picture { width: p.width(), height: p.height(), rgba: p.into_raw() };
            for (k, (i, shown)) in seen.into_iter().zip(stills.images).enumerate() {
                tiles[i] = look.passes.iter().map(|pass| if pass == "beauty" { Ok(picture(shown.clone())) } else { stills.views[k].picture(pass, true).map(picture) }).collect::<Result<_>>()?;
                if look.passes.is_empty() {
                    tiles[i].push(picture(shown));
                }
            }
            if about.is_null() {
                about = json!({"renderer":if trace.is_some() { "path tracer of the native player" } else { "native player" },"warm":stills.about["warm"]});
            }
        }
    }
    if let Some(options) = trace {
        anyhow::ensure!(traces.len() == plan.eyes.len(), "this player cannot trace pictures. Build one as new as the engine");
        report(&mut about, &traces, options);
    }
    if again {
        about["note"] = json!("This pose or focus needed an asset of its own, made like the stored one. A placed model gets there with a clip or a script.");
    }
    Ok((tiles.into_iter().flatten().collect(), about))
}
/// What all the pictures have in common, or the worst of them.
pub fn report(about: &mut Value, traces: &[Value], options: &Options) {
    let all = |key: &str| traces.iter().filter_map(|t| t[key].as_f64()).collect::<Vec<_>>();
    let most = |key: &str| all(key).into_iter().fold(0., f64::max);
    about["samples"] = json!(all("samples").into_iter().fold(f64::MAX, f64::min) as u64);
    about["noise"] = json!((most("noise") * 1e4).round() / 1e4);
    about["bounces"] = json!(options.bounces);
    about["denoised"] = json!(traces.iter().all(|t| t["denoised"] == true));
    about["traceMs"] = json!(all("traceMs").iter().sum::<f64>().round());
    about["setupMs"] = json!(most("setupMs").round());
    let mut gaps: Vec<&Value> = vec![];
    for gap in traces.iter().filter_map(|t| t["notTraced"].as_array()).flatten() {
        if !gaps.contains(&gap) {
            gaps.push(gap);
        }
    }
    about["notTraced"] = json!(gaps);
    let late = traces.iter().filter(|t| t["done"] == "time").count();
    if late > 0 {
        about["stopped"] = json!(format!("{late} of {} pictures ended at the time limit, before {} samples. Give `trace: {{timeLimit}}` more seconds, or ask with `background: true`.", traces.len(), options.samples));
    }
}
/// A folder that goes when it is dropped.
pub struct Scratch(pub PathBuf);
impl Scratch {
    pub fn new(path: PathBuf) -> Result<Self> {
        let made = Self(path);
        fs::create_dir_all(&made.0)?;
        Ok(made)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Which pieces of the stored asset stand where. None when moving them does
/// not give what the shot shows.
pub fn bodies(model: &Model, stand: &Stand, owners: &[Option<usize>]) -> Option<Vec<(DAffine3, u32)>> {
    let of = model.bodies();
    let count = of.iter().max().map_or(0, |m| m + 1);
    let shown = |i: usize| stand.parts[i].is_some();
    let full = |i: &usize| !model.parts[*i].solid.is_empty();
    let all = (0..of.len()).filter(full).all(shown);
    if !stand.rigid() {
        return None;
    }
    if all && count == 1 {
        return Some(vec![(DAffine3::IDENTITY, u32::MAX)]);
    }
    if owners.len() > place::SECTIONS {
        return None;
    }
    let rest = model.world(&BTreeMap::new());
    let mut masks = vec![0u32; count];
    let mut told = vec![false; of.len()];
    for (k, owner) in owners.iter().enumerate() {
        let part = (*owner)?;
        told[part] = true;
        if shown(part) {
            masks[of[part]] |= 1 << k;
        }
    }
    // Fixed parts may have been melted into the one that carries them.
    let lead = |i: usize| of.iter().position(|b| *b == of[i]).unwrap_or(i);
    if (0..of.len()).filter(full).any(|i| !told[i] && shown(i) != shown(lead(i))) {
        return None;
    }
    // All pieces of one that stretches look like the first, also when the asset
    // has the others in one.
    for (i, p) in model.parts.iter().enumerate() {
        if let Some(r) = p.reach.as_ref().and_then(|r| r.run).filter(|r| r.piece > 0 && count > 1) {
            masks[of[i]] = if shown(i) { masks[of[r.first]] } else { 0 };
        }
    }
    let first = |i: usize| model.parts[i].reach.as_ref().and_then(|r| r.run).map_or(i, |r| r.first);
    let at = |b: usize| (0..of.len()).filter(|&i| of[i] == b).find_map(|i| Some(stand.parts[i]? * rest[first(i)].inverse()));
    Some(masks.into_iter().enumerate().filter(|(_, m)| *m != 0).filter_map(|(b, m)| Some((at(b)?, m))).collect())
}

/// The IDs of the project's materials that the model wears.
fn worn(model: &Model) -> BTreeSet<String> {
    finish::shared::worn(model).into_values().collect()
}
fn theirs<'a>(p: &'a Project, worn: &BTreeSet<String>) -> Vec<ResolvedMaterial<'a>> {
    worn.iter().filter_map(|id| materials::resolve(p, id)).collect()
}
/// The images that these use.
pub fn surfaces<'a>(p: &'a Project, worn: &BTreeSet<String>) -> impl Iterator<Item = (&'a String, &'a Asset)> {
    let mut ids = BTreeSet::new();
    for found in theirs(p, worn) {
        ids.extend(found.master.referenced_surfaces());
        ids.extend(found.base_surface.map(str::to_owned));
        let image = |(k, v): (&String, &ParamValue)| match v {
            ParamValue::Text(id) if found.master.params.get(k).is_some_and(|s| s.kind == ParamKind::Surface) => Some(id.clone()),
            _ => None,
        };
        ids.extend(found.params.iter().filter_map(image));
    }
    ids.into_iter().filter_map(|id| p.assets.get_key_value(&id))
}
/// Grey for turf, path and shore alike. Grass would show in every metal and
/// colour the shaded sides.
pub const GROUND: &str = "#8f8f8c";
/// The light and sky of a new project over plain ground, with the model in it,
/// moved by `at`.
fn stage(of: &Subject, asset: &Asset, list: &[(DAffine3, u32)], at: DVec3) -> Result<Project> {
    let model = &of.made.model;
    bare(of.project, of.id, asset, &worn(model), list, place::mirrored(of.id, model, at), at)
}
/// The same for an asset of any origin.
pub fn bare(from: &Project, id: &str, asset: &Asset, worn: &BTreeSet<String>, list: &[(DAffine3, u32)], probe: Option<Value>, at: DVec3) -> Result<Project> {
    let mut p = project::template("blank")?;
    p.game.budgets.clone_from(&from.game.budgets);
    if let Some(t) = &mut p.game.terrain {
        (t.turf, t.trail, t.beach) = (GROUND.into(), GROUND.into(), GROUND.into());
    }
    p.assets.insert(id.into(), asset.clone());
    p.assets.extend(surfaces(from, worn).map(|(k, a)| (k.clone(), a.clone())));
    p.material_functions.clone_from(&from.material_functions);
    for found in theirs(from, worn) {
        p.materials.insert(found.master_id.into(), found.master.clone());
        if let Some(own) = found.instance {
            p.material_instances.insert(found.id.into(), own.clone());
        }
    }
    let mut ops: Vec<Value> = list
        .iter()
        .enumerate()
        .map(|(i, (m, mask))| {
            let (_, turn, move_) = m.to_scale_rotation_translation();
            let mut visual = json!({"kind":"model","asset":id});
            if *mask != u32::MAX {
                visual["sectionMask"] = json!(mask);
            }
            json!({"op":"create","id":format!("body{i}"),"components":{"Transform":{"translation":(at + move_).to_array(),"rotation":turn.to_array()},"Visual":visual}})
        })
        .collect();
    if let Some(probe) = probe {
        ops.push(json!({"op":"game.set","field":"environment.reflectionProbes","value":[probe]}));
    }
    author::patch(&mut p, "scene.patch", &json!({"ops":ops})).context("the stage could not be set up")?;
    Ok(p)
}
pub fn camera(eye: &Eye, at: DVec3) -> Value {
    let far = eye.eye.distance(eye.target);
    json!({"eye":(eye.eye + at).to_array(),"target":(eye.target + at).to_array(),"fov":eye.fov,"roll":eye.roll,
        "nearMeters":(far * 0.05).clamp(0.01, 1.),"farMeters":(far * 40.).clamp(490., 9000.)})
}

/// The ordinary import, so textures and materials are those of a real build.
fn import(model: &Model, id: &str, edge: u32, like: &Asset) -> Result<(Asset, Vec<u8>)> {
    let dressing = glb::dressing_for(model, id, Reader::Squares);
    let glb = glb::write_with(model, &dressing).map_err(explain)?;
    let mut settings = json!({"triangles":model.triangles().clamp(1, 500_000),"textureEdge":edge});
    for (k, r) in dressing.repeats.iter().enumerate().filter(|(_, r)| r.edge >= 1024) {
        settings["materials"][dressing.repeat_name(model, k)] = json!({"textureEdge":r.edge,"virtual":true});
    }
    shared::bind(model, &mut settings);
    let (bytes, report) = pipeline::import_local_with_limit("model.glb", &glb, &settings, 1 << 30)?;
    settings["report"] = report;
    settings["importer"] = json!(2);
    let digest = world::digest(&bytes);
    Ok((Asset { source: assets::source_name(&digest, "model"), digest, bytes: bytes.len(), settings, ..like.clone() }, bytes))
}
