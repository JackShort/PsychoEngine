//! Two agents change different parts of one model on two branches, and
//! `branch.merge` has to give a model with both changes.
//!
//! What counts is the finished model: each part, material, clip and parameter
//! is compared by what it became, not by the text that made it. The recipes
//! are joined as text, and a joined recipe is only used when running it gives
//! every part that either side changed. When no joined text can do that, the
//! better recipe stays and the missing parts are kept beside it, as a restored
//! part is. Where both sides changed the same thing, the caller chooses.
mod rights;
mod scene;
mod solve;
#[cfg(test)]
mod random_tests;

use super::{
    Made, build, changes, images::Images, item, make,
    place::Old,
    read_recipe,
    record::{FIELD, Record},
    shared, shelf,
};
use engine::{
    error::{Args, Fault},
    plugin::Point,
    store::{Db, Session},
};
use solve::{Answer, Plan, solve};
use anyhow::{Context, Result};
use crate::kernel::doc::Doc;
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use world::{Asset, Project};

const WORDS: [&str; 2] = ["ours", "theirs"];
/// Index of a side in `Case::sides` and `WORDS`.
type Side = usize;

struct View<'a> {
    /// The pictures its decals show.
    images: Images<'a>,
    record: Record,
    doc: Doc,
    marks: BTreeMap<String, String>,
    revision: String,
    /// Read again with a parameter the caller chose, so the part table in
    /// `record` tells of other sizes.
    again: bool,
}
fn marks(doc: &Doc) -> Result<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    for key in item::keys(doc) {
        if let Some(mark) = item::mark(doc, &key).map_err(super::explain)? {
            out.insert(key, mark);
        }
    }
    Ok(out)
}
fn view<'a>(root: &'a Path, record: Record, revision: &str) -> Result<View<'a>> {
    let mut images = Images::new(root, Some(&record), false);
    let doc = match record.source.is_empty() {
        true => Doc::default(),
        false => read_recipe(&record.source, &record.params, &record.kept, &shelf::kept(&record.libraries), &mut images)?.doc,
    };
    Ok(View { images, marks: marks(&doc)?, doc, record, revision: revision.to_owned(), again: false })
}

/// Who changed a thing.
#[derive(Clone, Copy, Debug, PartialEq)]
enum By {
    Nobody,
    One(Side),
    /// Both, in the same way.
    Both,
    /// Both, differently.
    Clash,
    /// The caller decided.
    Chosen(Side),
}
struct Case<'a> {
    root: &'a Path,
    base: View<'a>,
    sides: [View<'a>; 2],
    by: BTreeMap<String, By>,
    /// Parts that go because what they hang on went.
    dropped: Vec<String>,
}
/// How a recipe does against what both sides want.
#[derive(Default)]
struct Verdict {
    clash: Vec<String>,
    lost: Vec<String>,
    combined: Vec<String>,
}
impl<'a> Case<'a> {
    fn new(root: &'a Path, base: View<'a>, sides: [View<'a>; 2], choose: &BTreeMap<String, Side>, all: Option<Side>) -> Result<Self> {
        let mut out = Self { root, base, sides, by: BTreeMap::new(), dropped: vec![] };
        out.agree(choose)?;
        let keys: BTreeSet<String> = [&out.base, &out.sides[0], &out.sides[1]].into_iter().flat_map(|v| v.marks.keys().cloned()).collect();
        for key in keys {
            let changed = [0, 1].map(|i| out.changed(&key, i));
            let by = match changed {
                [false, false] => By::Nobody,
                [true, false] => By::One(0),
                [false, true] => By::One(1),
                _ if out.sides[0].marks.get(&key) == out.sides[1].marks.get(&key) => By::Both,
                _ => By::Clash,
            };
            let by = match (by, choose.get(&key).copied()) {
                (_, Some(side)) if key.starts_with("param:") => By::Chosen(side),
                (By::Both | By::Nobody, _) => by,
                (_, Some(side)) => By::Chosen(side),
                (By::Clash, None) => all.map_or(By::Clash, By::Chosen),
                _ => by,
            };
            out.by.insert(key, by);
        }
        out.orphans(choose, all);
        Ok(out)
    }
    /// A parameter decides many parts. Once its value is chosen, look at what
    /// the others would have made with the same value. What still differs is
    /// a change of its own.
    fn agree(&mut self, choose: &BTreeMap<String, Side>) -> Result<()> {
        for (name, &side) in choose.iter().filter_map(|(k, s)| Some((k.strip_prefix("param:")?, s))) {
            let Some(value) = self.sides[side].doc.params.get(name).map(|p| p.value.clone()) else { continue };
            let [ours, theirs] = &mut self.sides;
            for view in [&mut self.base, if side == 0 { theirs } else { ours }] {
                if view.doc.params.get(name).is_none_or(|p| p.value == value) {
                    continue;
                }
                let mut record = view.record.clone();
                record.params = view.doc.params.iter().map(|(k, p)| (k.clone(), p.value.clone())).collect();
                record.params.insert(name.to_owned(), value.clone());
                // The value may be outside this one's range. Then its parts
                // stay in conflict and the caller sees them.
                if let Ok(made) = self::view(self.root, record, &view.revision) {
                    (view.doc, view.marks, view.again) = (made.doc, made.marks, true);
                }
            }
        }
        Ok(())
    }
    fn changed(&self, key: &str, side: Side) -> bool {
        let (a, b) = (self.base.marks.get(key), self.sides[side].marks.get(key));
        // A material that nothing wears is not in the model. Its parts tell.
        if a == b || b.is_none() && key.starts_with("material:") {
            return false;
        }
        if self.base.again || self.sides[side].again {
            return true;
        }
        // Rewritten code that makes the same thing is no change.
        match (self.base.record.find(key), self.sides[side].record.find(key)) {
            (Some(x), Some(y)) if a.is_some() && b.is_some() => x.digest != y.digest || !changes::reasons(x, y).is_empty(),
            _ => true,
        }
    }
    /// The version of a thing that has to come out, or None when it is gone.
    fn wanted(&self, key: &str) -> Option<Side> {
        let side = match self.by.get(key) {
            Some(By::One(side) | By::Chosen(side)) => *side,
            _ => 0,
        };
        self.sides[side].marks.contains_key(key).then_some(side)
    }
    /// One side deleted a part and the other hung something new on it.
    fn orphans(&mut self, choose: &BTreeMap<String, Side>, all: Option<Side>) {
        loop {
            let found = self.by.iter().find_map(|(key, by)| {
                if key.contains(':') || *by == By::Clash {
                    return None;
                }
                let side = self.wanted(key)?;
                let part = self.sides[side].doc.parts.iter().find(|p| p.name == *key)?;
                let up = part.parent.clone()?;
                (self.by.get(&up) != Some(&By::Clash) && self.wanted(&up).is_none()).then(|| (key.clone(), side, up))
            });
            let Some((key, side, up)) = found else { return };
            match choose.get(&up).copied().or(all) {
                Some(s) if s == side => {
                    self.by.insert(up, By::Chosen(side));
                }
                Some(_) => {
                    self.by.insert(key.clone(), By::Chosen(1 - side));
                    self.dropped.push(key);
                }
                None => {
                    self.by.insert(up, By::Clash);
                }
            }
        }
    }

    fn judge(&self, doc: &Doc, dropping: bool) -> Result<Verdict> {
        let got = marks(doc)?;
        let mut out = Verdict::default();
        let extra = got.keys().filter(|k| !self.by.contains_key(*k)).map(|k| (k, &By::Nobody));
        for (key, by) in self.by.iter().chain(extra) {
            let now = got.get(key);
            let of = |side: Side| self.sides[side].marks.get(key);
            let base = self.base.marks.get(key);
            if now.is_none() && key.starts_with("material:") {
                continue;
            }
            match *by {
                By::Nobody | By::Both => {
                    if now != of(0) && now != of(1) && (*by == By::Both || now != base) {
                        out.lost.push(key.clone());
                    }
                }
                By::Chosen(side) => {
                    if now != of(side) {
                        out.lost.push(key.clone());
                    }
                }
                By::One(side) if now == of(side) => {}
                // It also depends on something that the other side changed.
                By::One(side) if now.is_some() && of(side).is_some() && now != base && !key.contains(':') && shows(doc, key) == shows(&self.sides[side].doc, key) => out.combined.push(key.clone()),
                By::One(_) => out.lost.push(key.clone()),
                By::Clash if dropping || now.is_none() || now == base || now == of(0) || now == of(1) => out.clash.push(key.clone()),
                By::Clash => out.combined.push(key.clone()),
            }
        }
        Ok(out)
    }
    fn tell(&self, key: &str, side: Side) -> String {
        let (old, new) = (&self.base, &self.sides[side]);
        if key.contains(':') {
            return item::describe(&old.doc, &new.doc, key);
        }
        match (old.record.find(key), new.record.find(key)) {
            (None, Some(_)) => "added".into(),
            (Some(_), None) => "deleted".into(),
            (Some(a), Some(b)) => {
                let mut why = changes::reasons(a, b);
                if why.is_empty() {
                    let hung = |v: &View| v.doc.parts.iter().filter(|p| p.parent.as_deref() == Some(key)).map(|p| format!("`{}`", p.name)).collect::<BTreeSet<_>>();
                    let more: Vec<String> = hung(new).difference(&hung(old)).cloned().collect();
                    why.push(if more.is_empty() { "changed".into() } else { format!("hung {} on it", more.join(", ")) });
                }
                why.join("; ")
            }
            _ => "changed".into(),
        }
    }
}

/// The pictures a part shows. Two sides may mean different files by one path.
fn shows<'d>(doc: &'d Doc, part: &str) -> BTreeSet<&'d String> {
    doc.parts.iter().filter(|p| p.name == part).flat_map(|p| &p.decals).filter_map(|d| d.image.as_ref()).collect()
}
/// `choose: {"cupboard": {"knob": "theirs"}}`, or `{"cupboard": "ours"}` for
/// everything in conflict.
type Choices = BTreeMap<String, (BTreeMap<String, Side>, Option<Side>)>;
fn choices(a: &Value) -> Result<Choices> {
    let Some(given) = a.get("choose") else { return Ok(Choices::new()) };
    let bad = || Fault(json!({"code":"bad_choice","message":"choose names a model, then a side for each item.","fix":"choose: {\"cupboard\": {\"knob\": \"theirs\"}}"}));
    let side = |v: &Value| v.as_str().and_then(|s| WORDS.iter().position(|w| *w == s));
    let mut out = Choices::new();
    for (model, v) in given.as_object().ok_or_else(bad)? {
        let entry = match v {
            Value::Object(items) => {
                let mut map = BTreeMap::new();
                for (k, v) in items {
                    map.insert(k.clone(), side(v).ok_or_else(bad)?);
                }
                (map, None)
            }
            _ => (BTreeMap::new(), Some(side(v).ok_or_else(bad)?)),
        };
        out.insert(model.clone(), entry);
    }
    Ok(out)
}

/// The two sides with each model that both changed already merged, so that
/// nothing about it is left to compare field by field.
pub struct Joined {
    pub ours: Project,
    pub theirs: Project,
    pub rest: Rest,
}
/// What is left to do once everything else is merged.
#[derive(Default)]
pub struct Rest {
    /// What happened to each model, by ID.
    pub report: Map<String, Value>,
    /// Placements that both sides rewrote: the model, the name in the scene and
    /// what builds had written there.
    again: Vec<(String, String, Vec<Old>)>,
    /// The merged models themselves. A dry run writes no file to read them from.
    bytes: BTreeMap<String, Vec<u8>>,
}
fn stored(p: &Project, id: &str) -> Result<Option<Record>> {
    let Some(v) = p.assets.get(id).and_then(|a| a.settings.get(FIELD)) else { return Ok(None) };
    Record::read(id, v).map(Some)
}
pub fn models(db: &Db, s: &Session, a: &Value, base: &Point, ours: &Point, theirs: &Point) -> Result<Joined> {
    let mut out = Joined { ours: ours.project.clone(), theirs: theirs.project.clone(), rest: Rest::default() };
    let choices = choices(a)?;
    let mut conflicts = Map::new();
    let mut plans = vec![];
    let mut known = vec![];
    for id in ours.project.assets.keys() {
        let (Some(o), Some(t)) = (stored(ours.project, id)?, stored(theirs.project, id)?) else { continue };
        let b = stored(base.project, id)?.unwrap_or_default();
        if o == t || o == b || t == b {
            continue;
        }
        known.push(id.clone());
        let (choose, all) = choices.get(id).cloned().unwrap_or_default();
        let case = Case::new(&db.root, view(&db.root, b, base.revision)?, [view(&db.root, o, ours.revision)?, view(&db.root, t, theirs.revision)?], &choose, all)?;
        if let Some(k) = choose.keys().find(|k| !case.by.contains_key(*k) && !rights::ITEMS.contains(&k.as_str())) {
            let names: Vec<&str> = case.by.keys().map(String::as_str).chain(rights::ITEMS).collect();
            return Err(super::explain(super::graft::unknown("item", k, &names)));
        }
        let rights = rights::merge(base.project.assets.get(id), [&ours.project.assets[id], &theirs.project.assets[id]], &choose, all);
        match (solve(ours.project, &case, &choose, all).with_context(|| format!("model {id}"))?, rights) {
            (Answer::Merged(plan), Ok(rights)) => plans.push((id.clone(), *plan, rights)),
            (answer, rights) => {
                let mut list = if let Answer::Clash(list) = answer { list } else { vec![] };
                list.extend(rights.err().into_iter().flatten());
                conflicts.insert(id.clone(), list.into());
            }
        }
    }
    if let Some(id) = choices.keys().find(|id| !known.contains(id)) {
        let names: Vec<&str> = known.iter().map(String::as_str).collect();
        return Err(super::explain(super::graft::unknown("merged model", id, &names)));
    }
    if let Some((id, list)) = conflicts.iter().next() {
        let item = list[0]["item"].as_str().unwrap_or_default();
        if let Some(before) = a.opt("undo") {
            return Err(Fault(json!({"code":"model_conflict","message":"Later edits changed the same parts of a model, so this one cannot be undone by itself. `ours` is the model now, `theirs` before the edit.",
                "fix":format!("Bring back single parts: model.build {{\"id\": \"{id}\", \"restore\": {{\"part\": \"{item}\", \"revision\": \"{before}\"}}}}."),
                "conflicts":conflicts})).into());
        }
        return Err(Fault(json!({"code":"model_conflict","message":"Both sides changed the same parts of a model. Choose a side for each item listed. Everything else merges by itself.",
            "fix":format!("choose: {{\"{id}\": {{\"{item}\": \"theirs\"}}}}, or {{\"{id}\": \"ours\"}} for all of them. A side chosen for a param: also settles the parts that differ only by it."),
            "conflicts":conflicts})).into());
    }
    for (id, plan, rights) in plans {
        let (mut asset, bytes, mut report) = cook(db, s, ours.project, &id, plan, a.flag("dryRun")).with_context(|| format!("model {id}"))?;
        rights.give(&mut asset);
        rights.tell(&mut report);
        out.rest.bytes.insert(id.clone(), bytes);
        out.placements(db, s, &id, base, [ours.revision, theirs.revision])?;
        out.ours.assets.insert(id.clone(), asset.clone());
        out.theirs.assets.insert(id.clone(), asset);
        out.rest.report.insert(id, report);
    }
    out.tie(base.project);
    Ok(out)
}
fn cook(db: &Db, s: &Session, p: &Project, id: &str, plan: Plan, dry: bool) -> Result<(Asset, Vec<u8>, Value)> {
    let Plan { source, params, kept, libraries, images, quality, mut report } = plan;
    let books = shelf::gather(p, &source, &libraries, &shelf::Update::Named(vec![]))?;
    let known = Record { images, kept: kept.clone(), ..Record::default() };
    let mut images = Images::new(&db.root, Some(&known), false);
    let mut made: Made = make(&source, &params, &kept, &books.books, &[], quality == "draft", &super::cache(db, s), &mut images)?;
    let gone = shared::settle(p, &mut made.model);
    let mut checks = crate::kernel::check::check(&made.model, &made.doc);
    if !gone.is_empty() {
        checks.ok = false;
        checks.findings.splice(0..0, shared::findings(p, &gone));
    }
    let mut record =
        Record { source, params, kept: made.kept.clone(), libraries: books.pins(&made.used), images: images.used(&made.own), quality, ..Record::describe(&made.model)? };
    let (asset, bytes) = build::bake(db, s, p, id, &mut made, &mut record, &p.assets[id], dry)?;
    if !dry {
        images.persist()?;
    }
    report["digest"] = json!(record.digest);
    report["report"] = build::brief(&checks);
    Ok((asset, bytes, report))
}
