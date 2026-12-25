//! What the commands share: a recipe read and built with everything that was
//! kept beside it, and the caches that make the next build quick.
pub(crate) use engine::{
    error::Fault,
    store::{self, Db, Session},
};
pub(crate) use anyhow::Result;
pub(crate) use crate::kernel::{
    doc::Doc,
    eval::{Cache, Stats},
    finish::{self, Quality},
    model::Model,
    recipe::library::Library,
};
pub(crate) use crate::{graft, images::Images, item, record::{FIELD, Kept, Record}, shelf};
pub(crate) use serde_json::{Map, Value, json};
pub(crate) use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, OnceLock},
};

/// Hand a modeler fault to the caller with its fix, part and line intact.
pub(crate) fn explain(fault: Box<crate::kernel::Fault>) -> anyhow::Error {
    let fault = fault.short();
    Fault(serde_json::to_value(&*fault).unwrap_or_else(|_| json!({"code":fault.code,"message":fault.message}))).into()
}

/// What a session keeps between builds. Each has its own lock, because the
/// steps that use them run side by side.
#[derive(Default)]
pub(crate) struct Kitchen {
    pub(crate) shapes: Mutex<Cache>,
    pub(crate) looks: Mutex<finish::Cache>,
    pub(crate) fits: Mutex<crate::kernel::glb::Fits>,
    pub(crate) seen: Mutex<crate::kernel::check::Cache>,
}
pub(crate) fn open<T>(shelf: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    shelf.lock().unwrap_or_else(|e| e.into_inner())
}
/// Shapes built by recent sessions, newest last. An edit to one part then
/// only rebuilds that part.
pub(crate) fn cache(db: &Db, s: &Session) -> Arc<Kitchen> {
    // Tests run many sessions side by side.
    const SESSIONS: usize = if cfg!(test) { 64 } else { 4 };
    type Recent = Vec<(String, Arc<Kitchen>)>;
    static RECENT: OnceLock<Mutex<Recent>> = OnceLock::new();
    let key = format!("{}\n{}", db.root.display(), s.id);
    let mut list = RECENT.get_or_init(Mutex::default).lock().unwrap_or_else(|e| e.into_inner());
    let entry = match list.iter().position(|(k, _)| *k == key) {
        Some(i) => list.remove(i),
        None => {
            let new = Kitchen::default();
            open(&new.looks).store = Some(Arc::new(crate::stash::Stash::of(&db.root)));
            (key, Arc::new(new))
        }
    };
    let out = entry.1.clone();
    list.push(entry);
    if list.len() > SESSIONS {
        list.remove(0);
    }
    out
}

/// A recipe with everything that decides its result.
pub(crate) struct Made {
    /// What the recipe alone describes.
    pub(crate) own: Doc,
    /// The same with restored parts in place.
    pub(crate) doc: Doc,
    pub(crate) model: Model,
    /// Pictures the decals show.
    pub(crate) images: BTreeMap<String, Vec<u8>>,
    pub(crate) stats: Stats,
    /// Probable mistakes the recipe itself showed, and what it printed.
    pub(crate) notes: Vec<crate::kernel::check::Finding>,
    pub(crate) logs: Vec<String>,
    /// Bevels that `fit` made narrower.
    pub(crate) narrowed: Vec<String>,
    pub(crate) painted: Vec<crate::kernel::eval::Painted>,
    /// Library entries the recipe called.
    pub(crate) used: BTreeMap<String, BTreeSet<String>>,
    /// Restored parts that are still in use.
    pub(crate) kept: BTreeMap<String, Kept>,
    pub(crate) notices: Vec<String>,
    pub(crate) recipe_ms: f64,
    pub(crate) shapes_ms: f64,
}
pub(crate) struct Read {
    pub(crate) run: crate::kernel::recipe::Run,
    pub(crate) doc: Doc,
    pub(crate) kept: BTreeMap<String, Kept>,
    pub(crate) notices: Vec<String>,
}
pub(crate) fn read_recipe(source: &str, params: &Map<String, Value>, kept: &BTreeMap<String, Kept>, books: &[Library], images: &mut Images) -> Result<Read> {
    let mut run = crate::kernel::recipe::library::program_with(source, params, books).map_err(explain)?;
    images.resolve(&mut run.doc)?;
    let own = &run.doc;
    let mut doc = own.clone();
    let mut still = BTreeMap::new();
    let mut notices = vec![];
    for (name, k) in kept {
        if item::holds(own, name, k)? {
            images.include(&k.piece)?;
            still.insert(name.clone(), k.clone());
        } else {
            notices.push(format!(
                "The recipe now makes a different `{name}`, so the one kept from {} was let go. Restore it again to bring it back.",
                k.revision
            ));
        }
    }
    item::put(&mut doc, &still).map_err(explain)?;
    Ok(Read { run, doc, kept: still, notices })
}
/// Digest of the recipe's own version of a part. Empty when it has none.
pub(crate) fn own_piece(own: &Doc, name: &str) -> Result<String> {
    if own.parts.iter().any(|p| p.name == name) {
        graft::fingerprint(own, name).map_err(explain)
    } else {
        Ok(String::new())
    }
}
pub(crate) fn make(
    source: &str,
    params: &Map<String, Value>,
    kept: &BTreeMap<String, Kept>,
    books: &[Library],
    only: &[String],
    draft: bool,
    kitchen: &Kitchen,
    images: &mut Images,
) -> Result<Made> {
    let clock = std::time::Instant::now();
    let Read { mut run, mut doc, kept, notices } = read_recipe(source, params, kept, books, images)?;
    if !only.is_empty() {
        doc = graft::extract(&doc, only).map_err(explain)?;
    }
    if draft {
        doc.draft();
    }
    let recipe_ms = millis(clock);
    let clock = std::time::Instant::now();
    let mut shapes = open(&kitchen.shapes);
    let (model, stats) = crate::kernel::eval::evaluate(&doc, &mut shapes).map_err(explain)?;
    run.notes.extend(crate::kernel::eval::notes(&doc, &shapes));
    let narrowed = crate::kernel::eval::narrowed(&doc, &shapes);
    let painted = crate::kernel::eval::painted(&doc, &shapes);
    let images = images.of(&doc);
    Ok(Made { images, own: run.doc, notes: run.notes, narrowed, painted, logs: run.logs, used: run.used, doc, model, stats, kept, notices, recipe_ms, shapes_ms: millis(clock) })
}
/// Give a model its textures.
pub(crate) fn dress(kitchen: &Kitchen, made: &mut Made, quality: Quality, limit: u32) -> Result<()> {
    dress_only(kitchen, made, quality, limit, None)
}
/// The same, or one layer or mask alone.
pub(crate) fn dress_only(kitchen: &Kitchen, made: &mut Made, quality: Quality, limit: u32, only: Option<finish::Only>) -> Result<()> {
    let options = finish::Options { quality, limit: Some(limit), images: made.images.clone(), only };
    finish::finish(&mut made.model, &made.doc.finish, &options, &mut open(&kitchen.looks)).map_err(explain)
}
/// Do two things at once. Not on the shared pool: a pool thread that waits may
/// pick up another request's work and then wait for a lock it holds itself.
pub(crate) fn both<A: Send, B>(a: impl FnOnce() -> A + Send, b: impl FnOnce() -> B) -> (A, B) {
    std::thread::scope(|s| {
        let a = s.spawn(a);
        let b = b();
        (a.join().unwrap_or_else(|e| std::panic::resume_unwind(e)), b)
    })
}
pub(crate) fn millis(since: std::time::Instant) -> f64 {
    (since.elapsed().as_secs_f64() * 1e4).round() / 10.
}

/// The stored recipe of a model, or a clear reason why there is none.
pub(crate) fn stored(p: &world::Project, id: &str, rev: &str) -> Result<Record> {
    let Some(asset) = p.assets.get(id) else {
        let known: Vec<&str> = p.assets.iter().filter(|(_, a)| a.settings.get(FIELD).is_some()).map(|(k, _)| k.as_str()).collect();
        return Err(Fault(json!({"code":"unknown_model","message":format!("There is no model `{id}` at {rev}."),"known":known,
            "fix":"Build it with model.build, or name another revision."}))
        .into());
    };
    let Some(value) = asset.settings.get(FIELD) else {
        return Err(Fault(json!({"code":"not_a_recipe_model","message":format!("`{id}` was imported, not built from a recipe."),
            "fix":"Use models.inspect for imported models."}))
        .into());
    };
    Record::read(id, value)
}
pub(crate) fn stored_at(db: &Db, id: &str, rev: &str) -> Result<Record> {
    stored(&store::read(&db.sql, rev)?, id, rev)
}
pub(crate) fn rebuild(db: &Db, s: &Session, record: &Record) -> Result<Made> {
    let mut images = Images::new(&db.root, Some(record), false);
    let books = shelf::kept(&record.libraries);
    make(&record.source, &record.params, &record.kept, &books, &[], record.quality == "draft", &cache(db, s), &mut images)
}
