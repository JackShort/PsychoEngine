//! `model.export`: a finished model as a GLB that other programs open, with a
//! list of what is in it. A recipe's model is written from its recipe and
//! any other from the asset. All that follows is the same for both.
mod budget;
mod imported;
mod squeeze;
#[cfg(test)]
mod tests;

use super::{Made, build::quality, cache, dress, explain, levels, rebuild, record::{self, Record}, shared, stored_at};
use engine::{
    error::{Args, fault},
    project,
    store::{self, Db, Session},
};
use anyhow::{Context, Result, ensure};
use crate::kernel::{
    finish::Quality,
    glb::{self, Severity},
    levels::{Want, reduce},
    mesh::Set,
    model::{Target, Track},
    parcel::{Parcel, Receipt, Shrunk},
};
use pe_importers::model::pipeline::prep;
use serde_json::{Map, Value, json};
use std::path::Path;

/// A file before it is checked and packed, and what there is to say of it.
struct Draft {
    file: Vec<u8>,
    nodes: Value,
    notices: Vec<String>,
    /// More fields of the answer.
    more: Map<String, Value>,
}

pub fn export(db: &Db, s: &Session, a: &Value) -> Result<Value> {
    const OP: &str = "model.export";
    if let Some(old) = store::receipt(&db.sql, &s.actor, OP, store::request(a)?, a)? {
        return Ok(old);
    }
    let id = a.text("id")?;
    let budget = budget::Budget::read(&a["budget"])?;
    let revision = engine::runner::resolve(db, s, a)?;
    let p = store::read(&db.sql, &revision)?;
    let to = target(db, a.text("path")?)?;
    let made = p.assets.get(id).is_none_or(|x| x.settings.get(record::FIELD).is_some());
    let mut draft = if made { recipe(db, s, a, &p, &revision)? } else { asset(db, a, &p)? };
    let done = finish(&draft.file, &budget, a)?;
    let digest = world::digest(&done.file);
    let same = std::fs::read(&to).ok().map(|old| world::digest(&old) == digest);
    if same == Some(false) && !a.flag("replace") {
        return fault("export_exists", &format!("{} holds another file.", a.text("path")?), json!({"fix":"Choose another path, or add replace: true."}));
    }
    store::once(&db.sql, &s.actor, OP, a, |sql| {
        store::check_active(sql, s)?;
        if same != Some(true) {
            std::fs::create_dir_all(to.parent().context("missing parent")?)?;
            project::atomic(&to, &done.file)?;
        }
        store::event(sql, OP, &s.actor, &json!({"model":id,"revision":revision}))?;
        let mut out = json!({"path":to,"bytes":done.file.len(),"digest":digest,"revision":revision,"triangles":done.receipt.triangles,
            "nodes":draft.nodes,"contents":done.receipt,"issues":done.issues});
        if let Some(list) = out["contents"]["bytes"]["images"].as_array_mut()
            && list.len() > IMAGES
        {
            let rest = list.len() - IMAGES;
            list.truncate(IMAGES);
            out["contents"]["bytes"]["moreImages"] = json!(rest);
        }
        if let Some(o) = out.as_object_mut() {
            o.append(&mut draft.more);
        }
        if !done.shrunk.is_empty() {
            out["smaller"] = json!(done.shrunk);
        }
        if let Some(c) = done.compressed {
            out["compressed"] = c;
        }
        if !draft.notices.is_empty() {
            out["notices"] = json!(draft.notices);
        }
        Ok(out)
    })
}
/// Most images that an answer lists, the largest first.
const IMAGES: usize = 12;

struct Done {
    file: Vec<u8>,
    receipt: Receipt,
    issues: Vec<glb::Issue>,
    shrunk: Vec<Shrunk>,
    compressed: Option<Value>,
}
/// What every file goes through, wherever it is from.
fn finish(file: &[u8], budget: &budget::Budget, a: &Value) -> Result<Done> {
    let mut parcel = Parcel::open(file).map_err(explain)?;
    if a["tangents"] != false {
        parcel.add_tangents(a.flag("tangents")).map_err(explain)?;
    }
    let shrunk = budget.max_texture.map(|n| parcel.shrink_images(n)).transpose().map_err(explain)?.unwrap_or_default();
    let mut file = parcel.close().map_err(explain)?;
    // Before it is packed, because the rules are about the numbers in it.
    let issues = glb::validate(&file);
    if let Some(bad) = issues.iter().find(|i| i.severity == Severity::Error) {
        return fault("export_invalid", &format!("The file would break a glTF rule: {} {} {}", bad.code, bad.at, bad.message),
            json!({"issues":issues,"fix":"This is a fault in the engine. Report it with the recipe."}));
    }
    let sizes = |p: &Parcel| p.views.iter().map(Vec::len).collect::<Vec<_>>();
    let (before, plain) = (file.len(), sizes(&parcel));
    let mut packed = None;
    let mut compressed = None;
    if a.flag("compress") {
        let mut small = Parcel { doc: parcel.doc.clone(), views: parcel.views.clone(), packed: Default::default() };
        small.repack_images();
        let moved = squeeze::squeeze(&mut small)?;
        file = small.close().map_err(explain)?;
        packed = Some(sizes(&small));
        compressed = Some(json!({"from":before,"to":file.len(),"moved":(moved * 1e7).ceil() / 1e7,"needs":small.doc["extensionsRequired"]}));
    }
    let receipt = parcel.receipt(packed.as_ref().unwrap_or(&plain), file.len());
    budget.hold(&receipt, a)?;
    Ok(Done { file, receipt, issues, shrunk, compressed })
}

/// A model from a recipe, made again and at its best.
fn recipe(db: &Db, s: &Session, a: &Value, p: &world::Project, revision: &str) -> Result<Draft> {
    let id = a.text("id")?;
    let record = stored_at(db, id, revision)?;
    let mut made = rebuild(db, s, &record)?;
    ensure!(
        Record::describe(&made.model)?.digest == record.digest,
        "this version of the engine builds {id} differently from the stored one. Build it again with model.build, then export"
    );
    let gone = shared::settle(p, &mut made.model);
    dress(&cache(db, s), &mut made, Quality::Final, quality(&record.quality)?.texture)?;
    let dressing = glb::Dressing { portable: true, ..glb::dressing(&made.model, id) };
    let (file, levels) = write(&made, &dressing, a)?;
    let model = &made.model;
    let clips = clips(&file)?;
    let follows = |t: &Track| matches!(t.target, Target::Part(i) if model.parts[i].reach.is_some());
    let clips_carry = model.clips.iter().any(|c| c.tracks.iter().any(follows));
    let missing: Vec<&str> = model.clips.iter().map(|c| c.name.as_str()).filter(|n| !clips.iter().any(|c| c == n)).collect();
    let nodes = json!({"parts":model.parts.len(),"sockets":model.parts.iter().map(|p| p.sockets.len()).sum::<usize>(),
        "joints":model.parts.iter().filter(|p| p.joint.is_some()).count(),
        "bones":model.skeleton.as_ref().map_or(0, |s| s.bones.len()),"clips":clips});
    let mut more = Map::new();
    if !levels.is_empty() {
        more.insert("levels".into(), json!(levels));
    }
    if record.quality == "draft" {
        more.insert("notice".into(), json!("The model was built as a draft. Build it with quality: \"standard\" and export again for the finished one."));
    }
    let mut notices = vec![];
    if !missing.is_empty() {
        notices.push(format!("These clips move nothing, so the file does not have them: {}.", missing.join(", ")));
    }
    let reach: Vec<&str> = model.parts.iter().filter(|p| p.reach.as_ref().is_some_and(|r| r.run.is_none_or(|r| r.piece == 0))).map(|p| p.name.as_str()).collect();
    if !reach.is_empty() {
        let how = if clips_carry { "The clips have their motion, sampled. Other motion leaves them behind." } else { "The model has no clip that moves them, so they stand as they do at rest." };
        notices.push(format!("A GLB file has no links between parts, and {} reach between two others. {how}", reach.join(", ")));
    }
    if let Some(text) = shared::plain(model) {
        more.insert("shared".into(), json!(record.shared));
        notices.push(text.to_string());
    }
    let baked = made.doc.finish.get(levels::LEVELS).is_some_and(|v| levels::wants(v).is_ok_and(|l| l.iter().any(Want::baked)));
    if baked && !levels.is_empty() {
        notices.push("In the file all levels wear the textures of the model. The maps of their own are only in the asset.".into());
    }
    if !gone.is_empty() {
        more.insert("findings".into(), json!(shared::findings(p, &gone)));
    }
    Ok(Draft { file, nodes, notices, more })
}

/// Any other model, as the game has it.
fn asset(db: &Db, a: &Value, p: &world::Project) -> Result<Draft> {
    let id = a.text("id")?;
    let asset = levels::asset(p, id)?;
    let bytes = engine::assets::bytes(&db.root, asset)?;
    let model = prep::imported(asset, &bytes)?;
    let (level, count) = (a.int("level", 0)? as usize, crate::mesh::count(&model));
    if level >= count {
        return fault("no_such_level", &format!("`{id}` has {count} levels, numbered from 0, which is the finest."), json!({"fix":format!("level: {}", count - 1)}));
    }
    let textures = prep::Textures::read(asset, &bytes)?;
    let mut out = imported::write(id, &model, textures.as_ref(), level, a.get("tangents").and_then(Value::as_bool))?;
    if count > 1 && a.get("level").is_none() {
        out.notices.push(format!("The file has the finest of {count} levels. `level: {}` writes the coarsest.", count - 1));
    }
    let rig = &model.model.rig;
    let nodes = json!({"parts":rig.nodes.len(),"bones":rig.joint_count(),"shapes":rig.morphs.values().map(Vec::len).sum::<usize>(),"clips":clips(&out.file)?});
    let mut more = Map::new();
    more.insert("rights".into(), json!({"license":asset.license,"author":asset.author,"distribute":asset.distribute}));
    if !asset.distribute {
        out.notices.push(format!("`{id}` was imported without permission to distribute it ({}). Do not pass the file on.", asset.license));
    }
    Ok(Draft { file: out.file, nodes, notices: out.notices, more })
}

/// The file, and the triangles of each cheaper version in it. `level` writes one
/// of them alone, and `levels: false` none.
fn write(made: &Made, dressing: &glb::Dressing, a: &Value) -> Result<(Vec<u8>, Vec<usize>)> {
    let plain = || glb::write_with(&made.model, dressing).map_err(explain);
    let one = a.get("level").map(|v| v.as_u64().context("level is a whole number. 0 is the model itself")).transpose()?;
    if one == Some(0) || one.is_none() && a["levels"] == false {
        return Ok((plain()?, vec![]));
    }
    let mut wants = made.doc.finish.get(levels::LEVELS).map(levels::wants).transpose()?.unwrap_or_default();
    // In the file all levels wear the textures of the first.
    wants.iter_mut().for_each(|w| w.maps = None);
    let set = Set::of(&made.model, dressing).map_err(explain)?;
    let own = set.triangles();
    wants.retain(|w| w.triangles.is_none_or(|n| n < own));
    if one.is_some_and(|n| n as usize > wants.len()) {
        return fault("no_such_level", &format!("The recipe gives this model {} cheaper levels.", wants.len()), json!({"fix":"finish({ levels: [2000, 300] })"}));
    }
    if wants.is_empty() {
        return Ok((plain()?, vec![]));
    }
    let made_of = reduce(&set, &wants[..one.map_or(wants.len(), |n| n as usize)]).map_err(explain)?;
    Ok(match one {
        Some(n) => {
            let level = &made_of[n as usize - 1];
            (glb::write_level(&made.model, dressing, None, level).map_err(explain)?, vec![level.set.triangles()])
        }
        None => (glb::write_levels(&made.model, dressing, None, &made_of).map_err(explain)?, made_of.iter().map(|l| l.set.triangles()).collect()),
    })
}

/// The clips that are in the file, whatever the model has.
fn clips(file: &[u8]) -> Result<Vec<String>> {
    let long = file.get(12..16).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes).context("no header")? as usize;
    let text: Value = serde_json::from_slice(file.get(20..20 + long).context("no header")?)?;
    Ok(text["animations"].as_array().into_iter().flatten().filter_map(|a| a["name"].as_str().map(str::to_owned)).collect())
}

/// A .glb beneath the project's dist folder.
fn target(db: &Db, path: &str) -> Result<std::path::PathBuf> {
    let given = Path::new(path);
    let relative = if given.is_absolute() { given.strip_prefix(&db.root).context("path must be beneath the project's dist folder")? } else { given };
    let right = relative.strip_prefix("dist").is_ok_and(|p| p.components().count() > 0) && relative.extension().is_some_and(|e| e.eq_ignore_ascii_case("glb"));
    if !right {
        return fault("bad_export_path", &format!("`{path}` is not a .glb beneath dist."), json!({"fix":"path: \"dist/models/lamp.glb\""}));
    }
    project::local(&db.root, relative.to_str().context("invalid path")?)
}
