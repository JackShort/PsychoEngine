//! Levels of detail for models of any origin, and how far two models differ.
//!
//! Levels are made from the asset, not from the recipe, so a built model and
//! an imported one go the same way and end up in the same place: the finest
//! and the middle ones on the page that loads near the camera, the coarsest in
//! the stream that is always there.
use super::{explain, game, mesh, own::{self, TORN}, record::FIELD, sides, sides::Side, skin::Skin, stash::Stash};
use anyhow::{Context, Result, ensure};
use engine::{
    assets,
    error::{self, Args, fault},
    jobs::{self, NewJob},
    runner,
    store::{self, Db, Session},
};
use crate::kernel::{
    compare::{Ask, Report, compare as measure, length},
    glb,
    levels::{Want, reduce},
    mesh::{Raw, Set},
    model::Model,
};
use pe_importers::model::pipeline::prep;
use pe_pcg::geometry::{FitKind, FitSettings};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use world::{Asset, Project};

/// Where the settings of an asset say which levels it has.
pub const LEVELS: &str = "levels";
/// More than this in the stream that never leaves memory is worth a word.
const ALWAYS: usize = 24_000;

/// `[2000, {triangles: 300, error: 0.005}]`, or one of them alone.
pub fn wants(v: &Value) -> Result<Vec<Want>> {
    let list = v.as_array().cloned().unwrap_or_else(|| vec![v.clone()]);
    let one = |(i, v): (usize, &Value)| match v.as_u64() {
        Some(n) => Ok(Want { triangles: Some(n as usize), error: None, maps: None, shell: None }),
        None => serde_json::from_value(v.clone()).or_else(|e| {
            fault("levels_open", &format!("Level {} is {v}, which cannot be read: {e}.", i + 1), json!({"fix":"levels: [2000, {triangles: 300, error: 0.005, maps: true, shell: true}]"}))
        }),
    };
    list.iter().enumerate().map(one).collect()
}

/// Levels for a model that asks for none.
pub fn usual(model: &Model) -> Option<Vec<Want>> {
    let all = model.triangles();
    let firm: usize = model.parts.iter().map(|p| p.solid.triangles.len()).sum();
    if all > firm + 500 {
        // The last one has no coat left. One between them would have a coat of
        // few wide pieces, which is further off than none.
        let want = |n: usize| Want { triangles: Some(n), ..Want::default() };
        return Some(vec![want(all * 2 / 5), want((all / 40).clamp(200, 2000))]);
    }
    plain(all, model.bounds()?.size().length())
}
/// The same for any mesh. One of a few hundred triangles needs none: it is
/// always there as it is.
pub fn plain(all: usize, size: f64) -> Option<Vec<Want>> {
    // Whichever comes first ends a level, so none is torn to meet a number.
    let want = |n: usize, off: f64| Want { triangles: Some(n), error: Some(size / off), maps: None, shell: None };
    match all {
        0..=LITTLE => None,
        _ if size <= 0. => None,
        0..=8000 => Some(vec![want((all / 10).max(100), FAR)]),
        _ => Some(vec![want(all / 4, NEAR), want((all / 20).min(4000), FAR)]),
    }
}
/// Triangles that are not worth a level.
pub const LITTLE: usize = 300;
/// Errors as parts of the length of the bounds. The worst place may be three
/// pixels off, so the first is good to about 1000 pixels and the other to 200.
const NEAR: f64 = 330.;
const FAR: f64 = 70.;

pub struct Made {
    pub bytes: Vec<u8>,
    /// What each level has and how far it is off.
    pub rows: Vec<Value>,
    pub notices: Vec<String>,
    /// The coarsest, for whatever is fitted around the model.
    pub last: Set,
    /// They were known from an earlier build.
    pub kept: bool,
}
/// The asset with these levels. None if it is cheaper than all of them.
/// `moves` names the nodes of it that turn or slide on their own.
pub fn apply(asset: &Asset, bytes: &[u8], wants: &[Want], moves: &BTreeSet<String>, stash: &Stash) -> Result<Option<Made>> {
    let model = prep::imported(asset, bytes)?;
    let read = mesh::read(&model, 0)?;
    let own = read.set.triangles();
    let mut notices = vec![];
    // A model that a parameter made simpler needs fewer levels.
    let over = |w: &&Want| w.triangles.is_some_and(|n| n >= own);
    let skipped = wants.iter().take_while(over).count();
    if skipped > 0 {
        let most = wants[skipped - 1].triangles.unwrap_or(own);
        notices.push(format!("The model has {own} triangles, so the level{} of {most} or more {} left out.", if skipped > 1 { "s" } else { "" }, if skipped > 1 { "were" } else { "was" }));
    }
    let wants = &wants[skipped..];
    if wants.is_empty() {
        return Ok((skipped == 0).then(Vec::new).map(|rows| Made { bytes: bytes.to_vec(), rows, notices, last: read.set, kept: false }));
    }
    let size = read.set.whole().bounds().map_or(1., |b| b.size().length());
    let covers = [false, true].map(|middle| own::cover(&model, &read.set, moves, middle));
    let (made, kept) = own::levels(&model, &read.set, wants, &covers, stash)?;
    let theme = if wants.iter().any(Want::baked) || made.iter().any(|l| l.shell) { Skin::read(asset, bytes, &model, 0)? } else { Skin::plain() };
    let mut rows = vec![];
    let mut levels = vec![];
    let mut last = Set::default();
    let count = made.len();
    for (i, mut l) in made.into_iter().enumerate() {
        let cover = &covers[usize::from(i + 1 < count)];
        let worn = if wants[i].baked() || l.shell { own::wear(&model, &read, &theme, &mut l, &wants[i], cover, i + 1 < count)? } else { None };
        let r = &l.report;
        rows.push(json!({"level":i + 1,"triangles":r.low.triangles,"vertices":r.low.vertices,"bytes":r.low.bytes,
            "error":metres(r.surface.hausdorff),"goodTo":r.good_to,"verdict":r.verdict}));
        rows[i]["way"] = json!(if l.shell { "shell" } else { "reduced" });
        if let Some(n) = l.other {
            rows[i]["otherGoodTo"] = json!(n);
        }
        if l.shell {
            // Honest about what no surface can stand for.
            let own = l.set.whole();
            let apart: BTreeSet<u32> = (0..own.triangles.len()).map(|t| own.material(t)).filter(|&m| cover.body[m as usize].is_none()).collect();
            if !apart.is_empty() {
                rows[i]["keeps"] = json!(apart.iter().map(|&m| glb::plain_name(&l.set.materials[m as usize])).collect::<BTreeSet<_>>());
            }
            if r.outline.lost > 0. {
                rows[i]["lost"] = json!(metres(r.outline.lost));
            }
        }
        if wants[i].shell == Some(true) && !l.shell {
            notices.push(format!("Level {} is no shell, since everything in this model keeps a mesh of its own: glass, leaves, hair, cloth in the wind or materials of the project. It was made from the parts.", i + 1));
        }
        if let Some(w) = &worn {
            rows[i]["maps"] = w.about.clone();
        }
        if l.least && wants[i].triangles.is_some_and(|n| r.low.triangles > n) {
            notices.push(format!("Level {} stopped at {} triangles. Fewer would lose a whole piece or a material, which each keep at least one shell. Join parts or share materials for a cheaper one.", i + 1, r.low.triangles));
        }
        // A gap two pixels wide ends goodTo, so nobody sees it. But the level is
        // then of little use, and only its maker can say what it may cost.
        if r.good_to < TORN && r.outline.gap * f64::from(r.good_to + 1) >= 1.9 * size {
            let before = if i == 0 { "the model itself".into() } else { format!("level {i}") };
            notices.push(format!("Level {} is torn: one can look through a gap of {} in it. It only shows below {} pixels, and {before} until then. Allow it more triangles, or give it an error such as {}.",
                i + 1, length(r.outline.gap), r.good_to, length(size / FAR)));
        } else if r.good_to < TORN {
            let before = if i == 0 { own } else { rows[i - 1]["triangles"].as_u64().unwrap_or(0) as usize };
            notices.push(format!("Level {} is good to only {} pixels, so it hardly ever shows, and {before} triangles are drawn until then. Its verdict says why. Allow it more triangles, or give it maps of its own with maps: true.", i + 1, r.good_to));
        }
        if i > 0 && l.shell && rows[i - 1]["goodTo"].as_u64().is_some_and(|n| n < u64::from(r.good_to)) {
            notices.push(format!("Level {} never shows, since level {} is good to more pixels with fewer triangles. Leave level {} out, or give it many more triangles.", i, i + 1, i));
        }
        let (sheets, wearing) = worn.map_or_else(Default::default, |w| (vec![w.sheet], w.pieces.into_iter().map(|k| (k, Some(0))).collect()));
        let gone: Vec<bool> = cover.body.iter().map(|b| l.shell && b.is_some()).collect();
        levels.push(prep::levels::Level { below: l.report.good_to as f32, pieces: mesh::write(&model, &read, &l.set, &l.from, &wearing, &gone), sheets });
        last = l.set;
    }
    if last.triangles() > ALWAYS {
        notices.push(format!("The last level is always in memory, near or far, and has {} triangles. A level of 2000 or less after it saves most of that.", last.triangles()));
    }
    if model.model.pieces.iter().any(|p| p.detail_morph.is_some() || p.morph.is_some()) {
        notices.push("Blend shapes stay with the original vertices, so the middle levels of the parts that have them are a little less exact than measured.".into());
    }
    if art::refinement::is_auto(&asset.settings) || art::refinement::is_explicitly_requested(&asset.settings) {
        notices.push("This model asks for clusters, which choose their own detail and ignore these levels in a scene that uses them. Set clustered to false to see the levels.".into());
    }
    let bytes = prep::levels::with_levels(asset, bytes, &levels)?;
    Ok(Some(Made { bytes, rows, notices, last, kept }))
}
pub fn metres(x: f64) -> f64 {
    (x * 1e5).round() / 1e5
}

/// `model.levels`: cheaper versions of an imported model, in place.
pub fn levels(db: &Db, s: &Session, a: &Value) -> Result<Value> {
    let mut out = db.edit(s, "model.levels", a, |p| {
        let id = error::id(a.text("id")?)?;
        let old = asset(p, id)?.clone();
        if old.settings.get(FIELD).is_some() {
            return fault("levels_in_recipe", &format!("`{id}` is built from a recipe, which would lose the levels at its next build."),
                json!({"fix":format!("finish({{ levels: {} }})", a["levels"])}));
        }
        let bytes = assets::bytes(&db.root, &old)?;
        let hull = a.get("hull").map(fitting).transpose()?;
        let wants = wants(a.get("levels").context("levels is a list such as [2000, 300]")?)?;
        let Some(made) = apply(&old, &bytes, &wants, &BTreeSet::new(), &Stash::of(&db.root))? else {
            return fault("levels_order", &format!("`{id}` already has no more triangles than any of these levels."), json!({"fix":"Ask for fewer triangles. model.compare {high, low} tells how many it has."}));
        };
        let limit = p.budgets().assets.max_file_bytes;
        ensure!(made.bytes.len() as u64 <= limit, "with these levels the model takes {} bytes. This project allows {limit} for one", made.bytes.len());
        let digest = world::digest(&made.bytes);
        let mut new = Asset { digest: digest.clone(), format: "model".into(), source: assets::source_name(&digest, "model"), bytes: made.bytes.len(), ..old.clone() };
        new.settings[LEVELS] = json!({"wants":wants,"rows":made.rows});
        let mut out = json!({"id":id,"digest":digest,"bytes":new.bytes,"levels":made.rows});
        if let Some(fit) = hull {
            let hull = hulls(&made.last, &fit)?;
            new.settings[LEVELS]["hull"] = hull.clone();
            out["hull"] = hull;
        }
        if !made.notices.is_empty() {
            out["notices"] = json!(made.notices);
        }
        p.assets.insert(id.to_owned(), new);
        assets::validate(p)?;
        if !a.flag("dryRun") {
            assets::persist(&db.root, &digest, &made.bytes)?;
        }
        Ok(out)
    })?;
    Ok(lean(&mut out))
}
/// The answer to an edit without the asset record around it.
pub fn lean(out: &mut Value) -> Value {
    let mut lean = out["details"].take();
    for key in ["revision", "stageId", "unchanged", "dryRun"] {
        if let Some(v) = out.get(key) {
            lean[key] = v.clone();
        }
    }
    lean
}

/// `"convex"`, `"compound"`, or either with the settings of `geometry.fit`.
fn fitting(v: &Value) -> Result<FitSettings> {
    let full = if v.is_string() { json!({"kind":v}) } else { v.clone() };
    let fit: FitSettings = serde_json::from_value(full).context("hull is \"convex\", \"compound\" or the settings of geometry.fit")?;
    ensure!(fit.kind != FitKind::Mesh, "a hull is a simple shape. A mesh collider comes from the model itself");
    Ok(fit)
}
/// Simple shapes around a model, each ready for a body. A body takes hulls of
/// a few dozen corners, so the model is made simpler until they fit.
fn hulls(set: &Set, fit: &FitSettings) -> Result<Value> {
    let one = |set: &Set| {
        let whole = set.whole();
        fit.fit(&pe_pcg::geometry::Mesh {
            positions: whole.positions.iter().map(|p| p.to_array()).collect(),
            indices: whole.triangles.iter().flatten().copied().collect(),
            ..Default::default()
        })
    };
    let mut why = match one(set) {
        Ok(done) => return Ok(json!({"kind":fit.kind,"shapes":done.shapes})),
        Err(e) => e,
    };
    for most in [2000, 500, 120, 60].into_iter().filter(|&n| n < set.triangles()) {
        let low = reduce(set, &[Want { triangles: Some(most), error: None, maps: None, shell: None }]).map_err(explain)?.remove(0);
        match one(&low.set) {
            Ok(done) => return Ok(json!({"kind":fit.kind,"shapes":done.shapes,"error":metres(low.report.surface.hausdorff)})),
            Err(e) => why = e,
        }
    }
    fault("no_hull", &format!("No shape of this kind could be fitted: {why}"), json!({"fix":"hull: \"convex\", or {kind: \"compound\", maxShapes: 8} for a hollow or a long shape"}))
}

pub fn asset<'a>(p: &'a Project, id: &str) -> Result<&'a Asset> {
    match p.assets.get(id) {
        Some(a) if matches!(a.format.as_str(), "model" | "glb" | "gltf") => Ok(a),
        Some(a) => fault("not_a_model", &format!("`{id}` is a {}, not a model.", a.format), json!({"fix":"Name a model."})),
        None => {
            let known: Vec<&String> = p.assets.iter().filter(|(_, a)| matches!(a.format.as_str(), "model" | "glb" | "gltf")).map(|(k, _)| k).collect();
            fault("unknown_model", &format!("There is no model `{id}`."), json!({"known":known,"fix":"Name one of the known models, or another revision."}))
        }
    }
}

/// What `high` and `low` may be: an ID, `{id, level, revision}` or `{mesh}`.
pub fn side(db: &Db, s: &Session, a: &Value, key: &str, v: &Value) -> Result<Side> {
    if let Some(raw) = v.get("mesh") {
        let raw = Raw::read(raw).map_err(explain)?;
        return Ok(Side::numbers(key, raw.mesh));
    }
    let given = if v.is_string() { json!({"id":v}) } else { v.clone() };
    let odd = given.as_object().and_then(|o| o.keys().find(|k| !["id", "level", "revision"].contains(&k.as_str())).cloned());
    if let Some(k) = odd.or_else(|| (!given.is_object()).then(|| v.to_string())) {
        return fault("bad_side", &format!("{key} does not take {k}."), json!({"fix":format!("{key}: \"crate\", {key}: {{id: \"crate\", level: 1}} or {key}: {{mesh: {{positions, triangles}}}}")}));
    }
    // The other side of the same model needs only its level.
    let id = given.opt("id").or_else(|| a["high"].as_str()).or_else(|| a["high"].opt("id")).with_context(|| format!("{key} needs the id of a model"))?;
    let mut ask = a.clone();
    if let Some(r) = given.get("revision") {
        ask["revision"] = r.clone();
    }
    let revision = runner::resolve(db, s, &ask)?;
    let p = store::read(&db.sql, &revision)?;
    let asset = asset(&p, id)?.clone();
    let bytes = assets::bytes(&db.root, &asset)?;
    let model = prep::imported(&asset, &bytes)?;
    let level = given.int("level", 0)? as usize;
    if level >= mesh::count(&model) {
        return fault("no_such_level", &format!("`{id}` has {} levels, numbered from 0, which is the finest.", mesh::count(&model)), json!({"fix":format!("level: {}", mesh::count(&model) - 1)}));
    }
    Side::stored(p, id, level, asset, bytes, &model)
}

/// `model.compare`: how true a cheap model is to a detailed one.
pub fn compare(db: &Db, s: &Session, a: &Value) -> Result<Value> {
    s.require("read")?;
    sides::still(a)?;
    if a.flag("background") {
        // The job reads what is there now, even if the project moves on.
        let mut request = a.clone();
        let revision = runner::resolve(db, s, a)?;
        request["revision"] = json!(revision);
        let mut out = jobs::submit(db, s, a, NewJob { operation: "model.compare", revision: &revision, args: json!({"request":request}), answer: json!({}), check: &|_| Ok(()) })?;
        out["job"] = out["id"].take();
        return Ok(out);
    }
    look(db, s, a, &mut |_| Ok(()))
}
/// The answer itself. `watch` hears how far slow pictures are.
pub fn look(db: &Db, s: &Session, a: &Value, watch: game::Watch) -> Result<Value> {
    let high = side(db, s, a, "high", a.get("high").context("high is the detailed model")?)?;
    let low = side(db, s, a, "low", a.get("low").context("low is the cheap model")?)?;
    let mut ask = Ask { pixels: a.get("pixels").and_then(Value::as_f64), baked: low.baked, ..Ask::default() };
    if let Some(n) = a.get("samples") {
        ask.samples = n.as_u64().filter(|n| (1000..=1_000_000).contains(n)).context("samples is a number from 1000 to 1000000")? as usize;
    }
    if let Some(n) = a.get("seed") {
        ask.seed = n.as_u64().context("seed is a whole number")?;
    }
    let report: Report = measure(&high.set, &low.set, &ask).map_err(explain)?;
    let mut out = serde_json::to_value(&report)?;
    (out["high"]["model"], out["low"]["model"]) = (json!(high.name), json!(low.name));
    sides::draw(db, s, [&high, &low], &report, a, watch, &mut out)?;
    Ok(out)
}
