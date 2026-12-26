//! `model.build`: recipe in, model asset and pictures out.
use super::{
    Made, cache, changes, both, dress, explain, game, graft, images::Images, levels, make, millis, open, own_piece, pictures, place, progress::Progress,
    record::{FIELD, Kept, MAX_RECORD, MAX_SOURCE, Record},
    reference, shared, shelf, stash::Stash, stored, stored_at,
};
use engine::{
    assets, author,
    error::{self, Args, fault},
    project,
    store::{self, Db, Session},
};
use pe_importers::model::pipeline;
use anyhow::{Context, Result, ensure};
use crate::kernel::{
    check::{self, Level, Report},
    coat::Reader,
    eval::Painted,
    finish::Quality as Fine,
    glb,
    levels::Want,
};
use serde_json::{Map, Value, json};
use std::{collections::{BTreeMap, BTreeSet}, path::Path, time::Instant};
use world::{Asset, Project};

/// Triangles above which a full build is worth a warning.
const LONG: usize = 30_000;
/// Findings sent back in full. The rest are counted.
const FINDINGS: usize = 12;

pub struct Quality {
    pub texture: u32,
    /// Share of triangles in the distant level.
    coarse: usize,
}
pub fn quality(name: &str) -> Result<Quality> {
    Ok(match name {
        "draft" => Quality { texture: 512, coarse: 16 },
        "standard" => Quality { texture: 1024, coarse: 10 },
        "high" => Quality { texture: 2048, coarse: 6 },
        "ultra" => Quality { texture: 4096, coarse: 4 },
        _ => return fault("bad_quality", "quality must be draft, standard, high or ultra", json!({"fix":"quality: \"standard\""})),
    })
}

/// The texture size that was used, why, and how to get another.
fn texture(made: &Made, grade: &str, cap: u32) -> Option<Value> {
    let f = made.model.finish.as_ref()?;
    let asked = made.doc.finish.contains_key("atlas");
    let why = if f.wanted > cap {
        let more = if f.wanted > 2048 { "ultra" } else if f.wanted > 1024 { "high" } else { "standard" };
        format!("{} {}. Quality `{grade}` stops at {cap}, `{more}` does not.", if asked { "The recipe asks for" } else { "This model has detail for" }, f.wanted)
    } else if f.size() < f.wanted {
        "A quick look at some parts. A full build is sharper.".into()
    } else if asked {
        "The recipe asks for it.".into()
    } else if f.wanted < 512 {
        "Every face repeats an image of its own.".into()
    } else {
        format!("Enough for the area and the finest decal, at {:.2} mm a texel. finish({{ atlas: {} }}) asks for another size.", f.texel * 1000., if f.wanted < cap { f.wanted * 2 } else { f.wanted / 2 })
    };
    let mut out = json!({"size":f.size(),"why":why});
    if let Some(a) = f.advice() {
        out["advice"] = a.into();
    }
    Some(out)
}

pub fn build(db: &Db, s: &Session, a: &Value) -> Result<Value> {
    let real = game::wanted(a)?;
    let mut out = db.edit(s, "model.build", a, |p| apply(db, s, p, a))?;
    // The asset record is long and the caller just wrote most of it.
    let mut lean = out["details"].take();
    for key in ["revision", "stageId", "unchanged", "dryRun"] {
        if let Some(v) = out.get(key) {
            lean[key] = v.clone();
        }
    }
    if let Some(look) = real.filter(|_| saves(a)) {
        // Drawn from what was saved, once the project is free again.
        let mut ask = json!({"id":a["id"],"look":look.name(),"what":"pictures"});
        if let Some(v) = out.opt("revision") {
            ask["revision"] = json!(v);
        }
        for key in ["views", "poses", "pass", "passes", "trace", "background"] {
            if let Some(v) = a.get(key) {
                ask[key] = v.clone();
            }
        }
        if let Some(key) = a.opt("requestKey") {
            ask["requestKey"] = json!(format!("{key}/look"));
        }
        if a["views"].as_array().is_none_or(|v| !v.is_empty()) || a.get("poses").is_some() {
            // The model is saved by now, so a picture that fails is no error.
            let shown = super::inspect(db, s, &ask).unwrap_or_else(|e| json!({(look.name()):game::missing(&e, "The model is saved. Its pictures could not be drawn.")}));
            for key in ["look", look.name(), "views"] {
                lean[key] = shown[key].clone();
            }
            if !shown["passes"].is_null() {
                lean["passes"] = shown["passes"].clone();
            }
            if a.flag("background") {
                lean["job"] = shown["job"].clone();
            }
            for key in ["previews", "thumbnails"] {
                let mut all = lean[key].as_array().cloned().unwrap_or_default();
                all.extend(shown[key].as_array().into_iter().flatten().cloned());
                lean[key] = json!(all);
            }
            let mut told = lean["notices"].as_array().cloned().unwrap_or_default();
            told.extend(shown["notices"].as_array().into_iter().flatten().filter(|n| !told.contains(n)).cloned().collect::<Vec<_>>());
            if !told.is_empty() {
                lean["notices"] = json!(told);
            }
        }
    }
    Ok(lean)
}

/// Whether the request stores a model, which the game's renderer can then draw.
fn saves(a: &Value) -> bool {
    !a.flag("dryRun") && !a.flag("stage") && a["only"].as_array().is_none_or(Vec::is_empty)
}
/// The recipe text: given, read from a project file, or the stored one.
fn source(root: &Path, a: &Value, before: Option<&Record>) -> Result<String> {
    let text = match (a.opt("source"), a.opt("path")) {
        (Some(_), Some(_)) => return fault("two_recipes", "Give either source or path, not both.", json!({})),
        (Some(text), None) => text.to_owned(),
        (None, Some(path)) => {
            let given = Path::new(path);
            let relative = if given.is_absolute() {
                given.strip_prefix(root).ok().and_then(Path::to_str).context("the recipe file must be inside the project")?
            } else {
                path
            };
            let file = project::local(root, relative)?;
            let size = std::fs::metadata(&file).with_context(|| format!("no recipe file at {relative}"))?.len();
            ensure!(size <= MAX_SOURCE as u64, "a recipe may be at most {} KiB", MAX_SOURCE / 1024);
            std::fs::read_to_string(&file).with_context(|| format!("cannot read {relative}"))?
        }
        (None, None) => match before {
            Some(r) => r.source.clone(),
            None => {
                return fault("recipe_required", "A new model needs a recipe.", json!({"fix":"Pass source or path. Read guide model first."}));
            }
        },
    };
    ensure!(!text.trim().is_empty(), "the recipe is empty");
    ensure!(text.len() <= MAX_SOURCE, "a recipe may be at most {} KiB", MAX_SOURCE / 1024);
    Ok(text)
}

/// What a new recipe drops: values that were chosen for the old one.
fn forgotten(old: &Map<String, Value>, now: &Map<String, Value>, declared: &BTreeMap<String, crate::kernel::doc::Param>) -> Option<String> {
    let lost: Vec<(&String, &Value)> = old.iter().filter(|(k, _)| !now.contains_key(*k)).collect();
    let back: Map<String, Value> =
        lost.iter().filter(|(k, v)| declared.get(*k).is_some_and(|p| p.value != **v)).map(|(k, v)| ((*k).clone(), (*v).clone())).collect();
    let gone: Vec<String> = lost.iter().filter(|(k, _)| !declared.contains_key(*k)).map(|(k, v)| format!("`{k}` ({v}) is gone")).collect();
    let moved = back.iter().map(|(k, v)| format!("`{k}` is {} again, not {v}", declared[k].value));
    let list: Vec<String> = moved.chain(gone).collect();
    if list.is_empty() {
        return None;
    }
    let keep = if back.is_empty() { String::new() } else { format!(" To keep them, send params: {}.", Value::from(back)) };
    Some(format!("A new recipe starts from its own params: {}.{keep}", list.join(", ")))
}

fn apply(db: &Db, s: &Session, p: &mut Project, a: &Value) -> Result<Value> {
    let id = error::id(a.text("id")?)?;
    let dry = a.flag("dryRun");
    let only: Vec<String> = a.get("only").map(|v| serde_json::from_value(v.clone())).transpose().context("only is a list of part names")?.unwrap_or_default();
    let before = match p.assets.get(id) {
        Some(_) => Some(stored(p, id, &s.head)?),
        None => None,
    };
    let given = a.get("source").is_some() || a.get("path").is_some();
    let text = source(&db.root, a, before.as_ref())?;
    // Values belong to a recipe. Without a new one, keep what was chosen.
    let mut params = match &before {
        Some(r) if !given => r.params.clone(),
        _ => Map::new(),
    };
    for (k, v) in a["params"].as_object().into_iter().flatten() {
        if v.is_null() {
            params.remove(k);
        } else {
            params.insert(k.clone(), v.clone());
        }
    }
    let grade = a.opt("quality").or(before.as_ref().map(|r| r.quality.as_str())).unwrap_or("standard").to_owned();
    let level = quality(&grade)?;

    let progress = Progress::start(id);
    let (kitchen, stash) = (cache(db, s), Stash::of(&db.root));
    let mut kept = before.as_ref().map(|r| r.kept.clone()).unwrap_or_default();
    let mut notices = vec![];
    let none = shelf::Pins::new();
    let library = shelf::gather(p, &text, before.as_ref().map_or(&none, |r| &r.libraries), &shelf::Update::read(a)?)?;
    notices.extend(library.notices());
    let mut images = Images::new(&db.root, before.as_ref(), given);
    if let Some(request) = a.get("restore") {
        restore(db, id, (&text, &params, &library.books), request, &mut kept, &mut images, &mut notices)?;
    }
    let mut made =
        progress.step("shapes", || make(&text, &params, &kept, &library.books, &only, grade == "draft", &kitchen, &mut images)).map_err(|e| library.explain(e))?;
    if let Some(old) = before.as_ref().filter(|_| given) {
        notices.extend(forgotten(&old.params, &params, &made.own.params));
    }
    notices.extend(images.notice());
    notices.extend(made.notices.iter().cloned());
    let gone = shared::settle(p, &mut made.model);
    made.notes.extend(shared::require(p, gone, before.as_ref())?);
    if grade == "draft" {
        notices.push("This is a draft: textures are small and `displace` has only its largest bumps. Build once more with quality: \"standard\" to finish.".into());
    }
    let count = made.model.triangles();
    if count > LONG && (grade == "draft" || !only.is_empty() || dry) {
        // Said before it happens, so that nobody takes the wait for a fault.
        notices.push(format!("The full build will take longer, mostly for textures and for levels made from {count} triangles. Both are kept while shapes and masks stay, so a new colour after that is quick."));
    }

    // What is saved is also what the pictures show. Checks and colliders only
    // need the shapes, so they run beside it.
    let real = game::wanted(a)?.is_some();
    let views = a["views"].as_array().is_none_or(|v| !v.is_empty()) && !(real && saves(a));
    let passes = if views { game::quick(a)? } else { vec![] };
    if real && !saves(a) {
        notices.push("The native player draws what is saved. These are the quick pictures.".into());
    }
    let full = only.is_empty();
    let fine = if full { Fine::Final } else { Fine::Preview };
    let (bare, doc) = (made.model.clone(), made.doc.clone());
    let (((facts, marks, kept_fits), collider_ms, mut report, check_ms), (dressed, texture_ms)) = both(
        || {
            let clock = Instant::now();
            let ((report, check_ms), facts) =
                both(
                    || (progress.step("checks", || check::check_with(&bare, &doc, &mut open(&kitchen.seen))), millis(clock)),
                    || full.then(|| {
                        let mut fits = open(&kitchen.fits);
                        // A new session, or a program that runs one command,
                        // knows only what the asset remembers.
                        fits.recall(before.iter().flat_map(Record::fitted));
                        let facts = progress.step("colliders", || glb::metadata_with(&bare, &mut fits));
                        ((facts, glb::marks(&bare), fits.reused()), millis(clock))
                    }),
                );
            let (facts, collider_ms): ((Value, Vec<String>, usize), f64) = facts.unwrap_or_default();
            (facts, collider_ms, report, check_ms)
        },
        || {
            let clock = Instant::now();
            let drawn = full || views || a.get("reference").is_some();
            (if drawn { progress.step("textures", || dress(&kitchen, &mut made, fine, level.texture)) } else { Ok(()) }, millis(clock))
        },
    );
    let extra: usize = made.painted.iter().map(added).sum();
    if let Some(f) = report.findings.iter_mut().find(|f| f.code == "too_many_triangles").filter(|_| extra * 10 > report.triangles) {
        f.message.push_str(&format!(" {extra} came with painted regions, see `painted`."));
    }
    if only.is_empty() {
        report.findings.extend(made.notes.iter().cloned());
        report.findings.sort_by_key(|f| f.level);
        report.ok &= !report.findings.iter().any(|f| f.level == Level::Problem);
    }
    if a.flag("strict") && report.findings.iter().any(|f| f.level == Level::Problem) {
        return fault(
            "model_has_problems",
            "The model was not saved because strict is set and the checks found problems.",
            json!({"report":brief(&report),"fix":"Repair the problems, or build without strict."}),
        );
    }

    dressed?;

    let mut record = Record {
        source: text,
        params,
        kept: made.kept.clone(),
        libraries: library.pins(&made.used),
        images: images.used(&made.own),
        quality: grade,
        ..Record::describe(&bare)?
    };
    let mut out = json!({"id":id,"digest":record.digest,"size":record.size,"triangles":record.triangles,
        "partCount":record.parts.len(),"report":brief(&report)});
    if !made.logs.is_empty() {
        out["logs"] = json!(made.logs.iter().take(20).map(|l| l.chars().take(200).collect::<String>()).collect::<Vec<_>>());
    }
    if !made.narrowed.is_empty() {
        out["narrowed"] = json!(made.narrowed.iter().take(20).collect::<Vec<_>>());
    }
    if !made.painted.is_empty() {
        out["painted"] = json!(painted(&made.painted));
    }
    if !record.clips.is_empty() {
        out["clips"] = json!(record.clips);
    }
    if before.is_none() && !made.own.params.is_empty() {
        out["params"] = made.own.params.iter().map(|(k, v)| (k.clone(), v.value.clone())).collect::<Map<_, _>>().into();
    }
    if !record.kept.is_empty() {
        out["restored"] = json!(record.kept.iter().map(|(k, v)| (k.clone(), json!(v.from()))).collect::<Map<_, _>>());
    }

    if !record.shared.is_empty() {
        out["shared"] = json!(record.shared);
    }
    if !record.libraries.is_empty() {
        out["libraries"] = json!(record.libraries.iter().map(|(k, v)| (k.clone(), json!(v.version))).collect::<Map<_, _>>());
    }

    if !passes.is_empty() {
        out["passes"] = pictures::legend(&passes);
    }
    if let Some(texture) = texture(&made, &record.quality, level.texture) {
        out["texture"] = texture;
    }

    if full {
        // Joints, sockets and colliders, worked out once for the asset, the
        // file and the scene.
        record.attach(&facts)?;
        record.remember(&made.model, marks, made.doc.finish.contains_key("atlas"));
    }
    let shots = if views { pictures::shots(&made.model, a, &["hero", "front", "right", "top"]).map_err(explain)? } else { vec![] };
    let (project, model) = (&*p, &made.model);
    let ((sheet, picture_ms), (raw, import_ms)) = both(
        || {
            let clock = Instant::now();
            ((!shots.is_empty()).then(|| progress.step("pictures", || pictures::draw(model, &shots, &report.findings, &passes))), millis(clock))
        },
        || {
            let clock = Instant::now();
            (full.then(|| progress.step("the engine's copy and its levels", || cook(project, id, &made, &record, facts, &level, &stash))), millis(clock))
        },
    );

    let clock = Instant::now();
    let mut probe = None;
    let (mut levels_ms, mut levels_kept) = (0., false);
    if let Some(raw) = raw {
        let raw = raw?;
        (levels_ms, levels_kept) = raw.levels;
        let old = p.assets.get(id);
        let inherit = |key: &str, old: Option<&str>, other: &str| a.opt(key).or(old).unwrap_or(other).to_owned();
        let asset = Asset {
            source: assets::source_name(&raw.digest, "model"),
            license: inherit("license", old.map(|v| v.license.as_str()), "Original work made for this project"),
            author: inherit("author", old.map(|v| v.author.as_str()), &s.actor),
            distribute: a.get("distribute").and_then(Value::as_bool).or(old.map(|v| v.distribute)).unwrap_or(true),
            digest: raw.digest.clone(),
            format: "model".into(),
            bytes: raw.bytes.len(),
            settings: raw.settings,
        };
        out["bytes"] = json!(asset.bytes);
        p.assets.insert(id.to_owned(), asset);
        assets::validate(p)?;
        if !dry {
            assets::persist(&db.root, &raw.digest, &raw.bytes)?;
            images.persist()?;
        }
        if let Some(want) = a.get("place") {
            let asset = p.assets[id].clone();
            let placed = place::place(db, s, &store::head(&db.sql, &s.branch)?, p, id, &record, &made.model, &asset, &raw.bytes, want)?;
            author::patch(p, "scene.patch", &json!({"ops":placed.ops})).context("the model could not be placed in the scene")?;
            out["placed"] = json!({"bodies":placed.bodies,"joints":placed.joints.len()});
            if let Some(drives) = placed.drives {
                out["placed"]["drives"] = drives;
            }
            if let Some(script) = placed.script {
                out["placed"]["script"] = json!(script);
            }
            notices.extend(placed.notices);
            probe = placed.probe;
        } else if before.as_ref().is_some_and(|old| !old.same_bodies(&record))
            && let Some(e) = p.scene.entities.iter().find(|e| {
                e.components.body.is_some() && e.components.visual.as_ref().is_some_and(|v| v.asset.as_deref() == Some(id))
            })
        {
            let name = e.id.split('.').next().unwrap_or(&e.id);
            notices.push(format!("`{name}` in the scene uses this model with its old colliders and joints. Add place: {{\"as\": \"{name}\"}} to refresh them."));
        }
        if let Some(old) = &before {
            out["changes"] = changes::compare(old, &record);
        }
        if let Some(id) = probe {
            // The one thing a build adds beside the model itself.
            out["changes"]["reflectionProbe"] = json!(id);
        }
        notices.extend(raw.notices);
        if let Some(rows) = p.assets[id].settings.get(levels::LEVELS) {
            out["levels"] = rows["rows"].clone();
        }
        if raw.reduced {
            notices.push("The model is over 500,000 triangles, so the engine copy was simplified to fit.".into());
        }
    } else if let Some(old) = &before {
        // A look at a few parts says nothing about the others.
        let mut old = old.clone();
        old.parts.retain(|p| only.contains(&p.name));
        old.materials = record.materials.clone();
        old.clips = record.clips.clone();
        out["changes"] = changes::compare(&old, &record);
        out["only"] = json!(only);
    } else {
        out["only"] = json!(only);
    }
    if let Some(sheet) = sheet {
        out["views"] = json!(shots.iter().map(|s| &s.label).collect::<Vec<_>>());
        pictures::keep(db, s, &sheet.map_err(explain)?, json!({"model":id,"digest":record.digest}), &mut out)?;
    }
    if let Some(want) = a.get("reference") {
        out["reference"] = reference::compare(db, s, &made.model, want, None, &mut out)?;
    }
    notices.extend(pictures::past(&made.model, a));
    if views {
        notices.extend(shared::notice(&made.model));
    }
    if !notices.is_empty() {
        out["notices"] = json!(notices);
    }
    out["ms"] = json!({"recipe":made.recipe_ms,"shapes":made.shapes_ms,"check":check_ms,"colliders":collider_ms,"textures":texture_ms,"import":((import_ms - levels_ms) * 10.).round() / 10.,"levels":levels_ms,"pictures":picture_ms,"save":millis(clock),
        "reused":format!("{} of {} shapes, {kept_fits} of {} colliders{}", made.stats.reused, made.stats.nodes, if full { record.parts.len() } else { 0 }, if levels_kept { ", levels" } else { "" })});
    Ok(out)
}

/// How many triangles a painted region added along its border.
fn added(p: &Painted) -> usize {
    p.triangles[1].saturating_sub(p.triangles[0])
}
/// The painted regions, those with the most triangles first.
fn painted(all: &[Painted]) -> Vec<String> {
    const MOST: usize = 8;
    let mut out: Vec<String> = all.iter().take(MOST).map(|p| format!("{}`{}` {} triangles more, {} in all", p.line, p.part, added(p), p.triangles[1])).collect();
    if all.len() > MOST {
        let rest = &all[MOST..];
        out.push(format!("{} more regions with {} triangles together", rest.len(), rest.iter().map(added).sum::<usize>()));
    }
    out
}

/// The asset for a model that did not come from a request, with the rights of
/// the one it takes the place of, and its content.
#[allow(clippy::too_many_arguments)]
pub fn bake(db: &Db, s: &Session, p: &Project, id: &str, made: &mut Made, record: &mut Record, old: &Asset, dry: bool) -> Result<(Asset, Vec<u8>)> {
    let level = quality(&record.quality)?;
    let before: Option<Record> = old.settings.get(FIELD).and_then(|v| serde_json::from_value(v.clone()).ok());
    let mut fits = glb::Fits::default();
    fits.recall(before.iter().flat_map(Record::fitted));
    let facts = glb::metadata_with(&made.model, &mut fits);
    record.attach(&facts)?;
    dress(&cache(db, s), made, Fine::Final, level.texture)?;
    record.remember(&made.model, glb::marks(&made.model), made.doc.finish.contains_key("atlas"));
    let raw = cook(p, id, made, record, facts, &level, &Stash::of(&db.root))?;
    if !dry {
        assets::persist(&db.root, &raw.digest, &raw.bytes)?;
    }
    let source = assets::source_name(&raw.digest, "model");
    Ok((Asset { source, digest: raw.digest, bytes: raw.bytes.len(), settings: raw.settings, ..old.clone() }, raw.bytes))
}

/// Findings, worst first and no more than an agent can act on.
pub fn brief(report: &Report) -> Value {
    let mut out = json!({"ok":report.ok,"findings":report.findings.iter().take(FINDINGS).collect::<Vec<_>>()});
    let more = report.findings.len().saturating_sub(FINDINGS);
    if more > 0 {
        out["more"] = json!(more);
    }
    out
}

/// Readers of project files stop at 128, and a record lies a few levels in.
const MAX_DEPTH: usize = 100;
fn deep(v: &Value) -> usize {
    match v {
        Value::Array(list) => 1 + list.iter().map(deep).max().unwrap_or(0),
        Value::Object(map) => 1 + map.values().map(deep).max().unwrap_or(0),
        _ => 0,
    }
}

struct Cooked {
    bytes: Vec<u8>,
    digest: String,
    settings: Value,
    reduced: bool,
    notices: Vec<String>,
    /// Milliseconds for the levels, and whether an earlier build had them.
    levels: (f64, bool),
}
/// The ordinary import path, so a built model has everything an imported one
/// has: quality levels, textures, clips and live replacement.
fn cook(p: &Project, id: &str, made: &Made, record: &Record, mut facts: Value, level: &Quality, stash: &Stash) -> Result<Cooked> {
    // A scene shows a jointed model body by body and can tell 32 pieces apart.
    let fewer = (place::pieces(&made.model) > place::SECTIONS).then(|| place::condense(&made.model)).flatten();
    if fewer.is_some() {
        // The table still lists every part, but some have no node of their own.
        for row in facts["parts"].as_array_mut().into_iter().flatten() {
            row.as_object_mut().map(|r| r.remove("node"));
        }
    }
    let kept = serde_json::to_value(record)?;
    if deep(&kept) > MAX_DEPTH {
        return fault(
            "too_deep",
            &format!("`{id}` has values inside values more than {MAX_DEPTH} deep, which a project file cannot hold."),
            json!({"fix":"Look at the physics settings of its joints and at its parameters. They are usually plain numbers."}),
        );
    }
    let model = fewer.as_ref().unwrap_or(&made.model);
    let dressing = glb::dressing_for(model, id, Reader::Squares);
    let glb = glb::write_described(model, &dressing, Some(facts)).map_err(explain)?;
    // Wide faces are split for their dirt, so there are more than in the record.
    let triangles = model.triangles();
    let budget = triangles.clamp(1, 500_000);
    let asked = made.doc.finish.get(levels::LEVELS).map(levels::wants).transpose()?;
    // Levels that are no cheaper than the model are none.
    let cheaper = |w: &Vec<Want>| w.iter().any(|w| w.triangles.is_none_or(|n| n < triangles));
    // A large draft goes without levels that nobody asked for. It is for quick
    // looks, and the importer's own coarse mesh does until the full build. That
    // one cannot thin out a coat.
    let quick = record.quality == "draft" && triangles > LONG && model.parts.iter().all(|p| p.pelts.is_empty());
    let wants = asked.filter(cheaper).or_else(|| levels::usual(model).filter(|_| !quick));
    // Levels of our own take the place of the coarse mesh. Only hair keeps it,
    // and a model without any levels is always there as it is.
    let whole = budget <= levels::LITTLE || wants.is_some() && model.parts.iter().all(|p| p.pelts.is_empty());
    let coarse = if whole { budget } else { (budget / level.coarse).clamp(64.min(budget), 24_000) };
    // Joints need their own nodes, so nothing is merged.
    let mut settings = json!({"mergeStatic":false,"triangles":budget,"coarseTriangles":coarse,
        "textureEdge":level.texture});
    // Repeating images are large, and only the few tiles near the eye are ever
    // needed at once.
    for (k, r) in dressing.repeats.iter().enumerate().filter(|(_, r)| r.edge >= 1024) {
        settings["materials"][dressing.repeat_name(model, k)] = json!({"textureEdge":r.edge,"virtual":true});
    }
    shared::bind(model, &mut settings);
    let limit = p.budgets().assets.max_file_bytes;
    let (mut bytes, mut report) = pipeline::import_local_with_limit("model.glb", &glb, &settings, limit)?;
    let mut notices = vec![];
    if let Some(m) = &fewer
        && let Some(c) = made.model.clips.iter().zip(&m.clips).find(|(a, b)| a.tracks.len() > b.tracks.len())
    {
        notices.push(format!(
            "The model has more than {} pieces, so in the asset the further pieces of what stretches are one, and clip `{}` does not draw them out. A placed model moves its joints and is not affected, nor is an export.",
            place::SECTIONS, c.0.name
        ));
    }
    let clock = Instant::now();
    let mut reused = false;
    if let Some(wants) = wants {
        // What reaches is a body of its own as soon as there are several.
        let several = model.parts.iter().any(|p| p.joint.is_some());
        let moves = model.parts.iter().filter(|p| p.joint.is_some() || several && p.reach.is_some()).map(|p| p.name.clone()).collect();
        let asset = Asset {
            source: "model.glb".into(),
            license: String::new(),
            author: String::new(),
            distribute: true,
            digest: String::new(),
            format: "model".into(),
            bytes: bytes.len(),
            settings: json!({}),
        };
        if let Some(done) = levels::apply(&asset, &bytes, &wants, &moves, stash)? {
            (bytes, notices, reused) = (done.bytes, done.notices, done.kept);
            settings[levels::LEVELS] = json!({"wants":wants,"rows":done.rows});
        }
    }
    let took = millis(clock);
    if bytes.len() as u64 > limit {
        let mib = |n: u64| n as f64 / (1024. * 1024.);
        return fault(
            "model_too_large",
            &format!("`{id}` takes {:.1} MiB as an asset. This project allows {:.1} MiB for one.", mib(bytes.len() as u64), mib(limit)),
            json!({"fix":"Lower quality, which sets the texture size, or raise game.budgets.assets.maxFileBytes."}),
        );
    }
    pipeline::separate_motion(&mut settings, &mut report);
    settings["sourceDigest"] = json!(world::digest(&glb));
    settings["report"] = report;
    settings["importer"] = json!(2);
    let size = serde_json::to_vec(&kept)?.len();
    ensure!(size <= MAX_RECORD, "the recipe and its part table take {} KiB. The limit is {} KiB. Use fewer parts, or restore fewer", size / 1024, MAX_RECORD / 1024);
    settings[FIELD] = kept;
    // The engine keeps these with the project, with or without the modeler.
    settings["files"] = json!(record.pictures().map(|d| format!("{d}.png")).collect::<BTreeSet<_>>());
    Ok(Cooked { digest: world::digest(&bytes), bytes, settings, reduced: triangles > 500_000, notices, levels: (took, reused) })
}

#[allow(clippy::too_many_arguments)]
/// Pin one part to the way an earlier revision had it, or let it go again.
fn restore(
    db: &Db,
    id: &str,
    (text, params, books): (&str, &Map<String, Value>, &[crate::kernel::recipe::library::Library]),
    request: &Value,
    kept: &mut std::collections::BTreeMap<String, Kept>,
    images: &mut Images,
    notices: &mut Vec<String>,
) -> Result<()> {
    let list = if request.is_array() { request.as_array().unwrap().clone() } else { vec![request.clone()] };
    for item in list {
        let name = item.text("part")?;
        let Some(revision) = item.opt("revision") else {
            if kept.remove(name).is_none() {
                return fault("nothing_restored", &format!("`{name}` already follows the recipe."), json!({"fix":"Add the revision to bring it back from."}));
            }
            notices.push(format!("`{name}` follows the recipe again."));
            continue;
        };
        let old = stored_at(db, id, revision)?;
        let mut theirs = Images::new(&db.root, Some(&old), false);
        let then = super::read_recipe(&old.source, &old.params, &old.kept, &shelf::kept(&old.libraries), &mut theirs)?.doc;
        let mut piece = graft::extract(&then, &[name.to_owned()]).map_err(explain)?;
        let mut own = crate::kernel::recipe::library::program_with(text, params, books).map_err(explain)?.doc;
        images.resolve(&mut own)?;
        let instead = own_piece(&own, name)?;
        if own_piece(&then, name)? == instead {
            // The recipe already makes it that way.
            kept.remove(name);
            notices.push(format!("The recipe already makes `{name}` as it was in {revision}."));
            continue;
        }
        let art = theirs.digests(&piece);
        images.adopt(&art);
        piece.clips.clear();
        piece.nodes.iter_mut().for_each(|n| n.line = None);
        kept.insert(name.to_owned(), Kept { revision: revision.to_owned(), instead, piece, images: art, ..Kept::default() });
    }
    Ok(())
}
