//! `model.parts`: find something ready-made, see it, and get the line that
//! uses it.
use super::{explain, graft::unknown, pictures, record::tidy, shelf};
use engine::{
    error::{Args, page, page_query},
    project,
    store::{self, Db, Session},
};
use anyhow::{Context, Result, ensure};
use crate::kernel::{
    eval,
    finish::{self, Quality},
    model::Model,
    preview::{Lens, Picture, Shot},
    recipe::library::{self, Entry, Library, MAX_LIBRARY},
};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// Pixels of a picture in a list.
const CELL: u32 = 168;

pub fn parts(db: &Db, s: &Session, a: &Value) -> Result<Value> {
    let rev = a.opt("revision").unwrap_or(&s.head);
    let p = store::read(&db.sql, rev)?;
    let mut there = shelf::available(&p);
    // A file that is still being written, before it becomes a kit.
    let mut only = a.opt("library").map(str::to_owned);
    if let Some(path) = a.opt("path") {
        let file = project::local(&db.root, path)?;
        let size = std::fs::metadata(&file).with_context(|| format!("no library file at {path}"))?.len();
        ensure!(size <= MAX_LIBRARY as u64, "a library may be at most {} KiB", MAX_LIBRARY / 1024);
        let mut own = Library { source: std::fs::read_to_string(&file)?, ..Library::default() };
        let header = shelf::catalog(&own, &shelf::under(&p, &own)?)?.header;
        (own.id, own.version) = (header.id.clone(), header.version);
        only = Some(header.id.clone());
        there.insert(header.id, (own, header.license));
    }
    if let Some(name) = a.opt("entry") {
        let (id, name) = name.split_once('.').map_or((only.as_deref(), name), |(id, name)| (Some(id), name));
        let id = match id {
            Some(id) => id.to_owned(),
            None => there.iter().find(|(_, (l, _))| entries(&p, l).is_ok_and(|e| e.contains_key(name))).map_or_else(|| library::stock().id.clone(), |(id, _)| id.clone()),
        };
        return one(db, s, &p, shelf::find(&there, &id)?, name, a);
    }
    if let Some(id) = &only {
        shelf::find(&there, id)?;
    }
    let words: Vec<String> = a.opt("query").unwrap_or_default().to_lowercase().split_whitespace().map(|w| w.trim_end_matches('s').to_owned()).collect();
    let mut rows = vec![];
    let mut books = vec![];
    for (l, license) in there.values().filter(|(l, _)| only.as_ref().is_none_or(|id| *id == l.id)) {
        let found = shelf::catalog(l, &shelf::under(&p, l)?)?;
        books.push(json!({"library":format!("{}@{}", l.id, l.version),"license":license,"about":found.header.about,"entries":found.entries.len()}));
        for (name, e) in &found.entries {
            if let Some(rank) = rank(name, e, &words) {
                rows.push((rank, format!("{}.{name}", l.id), e.clone()));
            }
        }
    }
    rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let list = rows.iter().map(|(_, name, e)| json!({"entry":name,"about":e.about,"params":brief(e)})).collect();
    let bind = world::fingerprint(&(rev, &books, page_query(a, &["limit", "session", "revision"])));
    let mut out = page(list, &bind, a)?;
    out["libraries"] = json!(books);
    if rows.is_empty() {
        out["next"] = json!("Nothing matches. Call model.parts without query to see everything.");
    } else if a["views"].as_array().is_none_or(|v| !v.is_empty()) {
        let names: Vec<String> = out["rows"].as_array().into_iter().flatten().filter_map(|r| r["entry"].as_str().map(str::to_owned)).collect();
        let sheet = pictures::grid(&small(db, &p, &there, &names)?, 6)?;
        pictures::keep(db, s, &sheet, json!({"parts":names.len()}), &mut out)?;
    }
    Ok(out)
}
fn entries(p: &world::Project, l: &Library) -> Result<BTreeMap<String, Entry>> {
    Ok(shelf::catalog(l, &shelf::under(p, l)?)?.entries)
}
/// Every word must be somewhere. A name counts more than a tag, and a tag more
/// than the description.
fn rank(name: &str, e: &Entry, words: &[String]) -> Option<u32> {
    let (name, about) = (name.to_lowercase(), e.about.to_lowercase());
    words.iter().try_fold(0, |sum, w| {
        Some(sum + if name == *w { 9 } else if name.contains(w.as_str()) { 6 } else if e.tags.iter().any(|t| t.to_lowercase().contains(w.as_str())) { 3 } else if about.contains(w.as_str()) { 1 } else { return None })
    })
}
fn plain(v: &Value) -> String {
    v.as_str().map_or_else(|| v.to_string(), str::to_owned)
}
/// `size=0.008 (0.002..0.1), head=hex|round`.
fn brief(e: &Entry) -> String {
    let one = |(k, p): (&String, &Map<String, Value>)| {
        let mut out = format!("{k}={}", plain(&p["value"]));
        if let Some(list) = p.get("options").and_then(Value::as_array) {
            list.iter().filter(|o| **o != p["value"]).for_each(|o| out += &format!("|{}", plain(o)));
        } else if let (Some(lo), Some(hi)) = (p.get("min"), p.get("max")) {
            out += &format!(" ({lo}..{hi})");
        }
        out
    };
    e.params.iter().map(one).collect::<Vec<_>>().join(", ")
}

fn draft(p: &world::Project, l: &Library, name: &str, values: &Map<String, Value>) -> Result<(crate::kernel::doc::Doc, Model)> {
    let doc = library::sample(l, &shelf::under(p, l)?, name, values).map_err(explain)?;
    let model = eval::evaluate(&doc, &mut Default::default()).map_err(explain)?.0;
    Ok((doc, model))
}
/// A quick picture of each entry, without textures. They are kept with the
/// project, because a library changes far less often than somebody looks.
fn small(db: &Db, p: &world::Project, there: &BTreeMap<String, (Library, String)>, names: &[String]) -> Result<Vec<Picture>> {
    let folder = project::local(&db.root, ".engine/previews/parts")?;
    std::fs::create_dir_all(&folder)?;
    let draw = |full: &String| -> Result<Picture> {
        let (id, name) = full.split_once('.').context("an entry has a library")?;
        let l = &there[id].0;
        // An entry may use other libraries, and changes when they do.
        let under: Vec<_> = shelf::under(p, l)?.into_iter().map(|b| (b.id, b.version, b.source)).collect();
        let file = folder.join(format!("{}.png", &world::fingerprint(&(engine::VERSION, &l.source, under, name))[..24]));
        if let Ok(old) = image::open(&file) {
            let old = old.to_rgba8();
            return Ok(Picture { width: old.width(), height: old.height(), rgba: old.into_raw() });
        }
        let model = draft(p, l, name, &Map::new())?.1;
        let shot = Shot { lens: Lens::Hero, label: name.into(), ..Shot::default() };
        let made = crate::kernel::preview::sheet(&model, &[shot], [CELL, CELL], &[]).map_err(explain)?;
        project::atomic(&file, &made.png().map_err(explain)?)?;
        Ok(made)
    };
    let threads = std::thread::available_parallelism().map_or(2, usize::from).min(8);
    let share = names.len().div_ceil(threads).max(1);
    let draw = &draw;
    std::thread::scope(|scope| {
        let work: Vec<_> = names.chunks(share).map(|part| scope.spawn(move || part.iter().map(draw).collect::<Result<Vec<_>>>())).collect();
        let mut out = vec![];
        for w in work {
            out.extend(w.join().map_err(|_| anyhow::anyhow!("a picture could not be drawn"))??);
        }
        Ok(out)
    })
}

/// One entry in full.
fn one(db: &Db, s: &Session, p: &world::Project, l: &Library, name: &str, a: &Value) -> Result<Value> {
    let all = entries(p, l)?;
    let known: Vec<&str> = all.keys().map(String::as_str).collect();
    let Some(e) = all.get(name) else { return Err(explain(unknown("entry", name, &known))) };
    let empty = Map::new();
    let values = a["params"].as_object().unwrap_or(&empty);
    let (doc, mut model) = draft(p, l, name, values)?;
    let size = model.bounds().map(|b| b.size().to_array().map(tidy));
    // The part is called after the entry here, so a piece is `door_leaf`.
    let joined: Vec<Value> = model
        .parts
        .iter()
        .skip(1)
        .map(|q| json!({"piece":q.name.strip_prefix(&format!("{name}_")).unwrap_or(&q.name),"joint":q.joint.as_ref().map(|j| j.kind)}))
        .collect();
    let options = if values.is_empty() { String::new() } else { format!("{{ {} }}", values.iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>().join(", ")) };
    let major = l.version.split('.').next().unwrap_or_default();
    let mut out = json!({"entry":format!("{}.{name}", l.id),"version":l.version,"about":e.about,"params":e.params,"size":size,"triangles":model.triangles(),
        "use":format!("const {0} = use(\"{0}@{major}\")\npart(\"{name}\", {0}.{name}({options}))", l.id)});
    if !joined.is_empty() {
        out["pieces"] = json!(joined);
    }
    if a.flag("source") {
        out["source"] = json!(library::trim(&l.source, &[name.to_owned()].into()));
    }
    if a["views"].as_array().is_none_or(|v| !v.is_empty()) {
        finish::finish(&mut model, &doc.finish, &finish::Options { quality: Quality::Preview, limit: Some(1024), ..Default::default() }, &mut Default::default()).map_err(explain)?;
        let shots = pictures::shots(&model, a, &["hero", "front", "right", "top"]).map_err(explain)?;
        let sheet = pictures::draw(&model, &shots, &[], &[]).map_err(explain)?;
        pictures::keep(db, s, &sheet, json!({"part":name}), &mut out)?;
    }
    Ok(out)
}
