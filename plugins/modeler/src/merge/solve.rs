//! Joining two recipes so that the result has what both sides changed.
use super::{
    super::{Read, diff, diff::Hunk, images::Images, item, read_recipe, record::{Kept, Record}, shelf},
    By, Case, Side, Verdict, View, WORDS, marks,
};
use engine::error::Fault;
use anyhow::{Context, Result};
use crate::kernel::{doc::Doc, recipe::library};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use world::Project;

/// Recipes tried for one model.
const TRIES: usize = 64;

struct Try {
    source: String,
    params: Map<String, Value>,
    own: Doc,
    verdict: Verdict,
    /// One side's text was left out somewhere.
    dropping: bool,
    /// The way taken at each place. None for one side's recipe as it is.
    at: Option<Vec<usize>>,
}
impl Try {
    /// Nothing is missing, and nothing has to be looked at again.
    fn done(&self) -> bool {
        self.verdict.clash.is_empty() && self.verdict.lost.is_empty() && !(self.dropping && !self.verdict.combined.is_empty())
    }
    fn rank(&self) -> (usize, usize, bool, usize) {
        (self.verdict.clash.len(), self.verdict.lost.len(), self.dropping, self.verdict.combined.len())
    }
}

/// Take the side that changed something. Ours, when both did.
fn pick<T: PartialEq + Clone>(base: Option<&T>, ours: Option<&T>, theirs: Option<&T>, prefer: Side) -> Option<T> {
    let out = if ours == base {
        theirs
    } else if theirs == base || prefer == 0 {
        ours
    } else {
        theirs
    };
    out.cloned()
}
fn pins(case: &Case) -> shelf::Pins {
    let of = |v: &View| v.record.libraries.clone();
    let (base, ours, theirs) = (of(&case.base), of(&case.sides[0]), of(&case.sides[1]));
    let mut out = shelf::Pins::new();
    for id in ours.keys().chain(theirs.keys()).collect::<BTreeSet<_>>() {
        let pin = match (ours.get(id), theirs.get(id)) {
            // The same library, each with the entries that side used.
            (Some(a), Some(b)) if a.digest == b.digest => shelf::Pin { source: library::join(&a.source, &b.source), ..a.clone() },
            (Some(a), Some(b)) => {
                let still = |p: &shelf::Pin| base.get(id).is_some_and(|x| x.digest == p.digest);
                let newer = if shelf::order(&b.version) > shelf::order(&a.version) { b } else { a };
                if still(a) { b.clone() } else if still(b) { a.clone() } else { newer.clone() }
            }
            (a, b) => a.or(b).unwrap().clone(),
        };
        out.insert(id.clone(), pin);
    }
    out
}

/// Ways to fill the places where both sides changed the text. The flag says
/// that one side's words are left out.
fn options(base: &str, ours: &str, theirs: &str) -> Vec<(String, bool)> {
    let whole = |s: &str| if s.is_empty() || s.ends_with('\n') { s.to_owned() } else { format!("{s}\n") };
    let mut out = vec![];
    if base.trim().is_empty() {
        out.push((whole(ours) + theirs, false));
        out.push((whole(theirs) + ours, false));
    } else if let Some(both) = diff::words(base, ours, theirs) {
        out.push((both, false));
    }
    out.push((ours.to_owned(), true));
    out.push((theirs.to_owned(), true));
    out
}

pub(super) struct Plan {
    pub(super) source: String,
    pub(super) params: Map<String, Value>,
    pub(super) kept: BTreeMap<String, Kept>,
    pub(super) libraries: shelf::Pins,
    pub(super) images: BTreeMap<String, String>,
    pub(super) quality: String,
    pub(super) report: Value,
}
pub(super) enum Answer {
    Merged(Box<Plan>),
    Clash(Vec<Value>),
}

pub(super) fn solve(project: &Project, case: &Case, choose: &BTreeMap<String, Side>, all: Option<Side>) -> Result<Answer> {
    let [ours, theirs] = &case.sides;
    let base = &case.base;
    let libraries = pins(case);
    let names = |f: fn(&Record) -> Vec<String>| -> BTreeSet<String> { [base, ours, theirs].into_iter().flat_map(|v| f(&v.record)).collect() };
    let mut params = Map::new();
    for k in names(|r| r.params.keys().cloned().collect()) {
        let side = choose.get(&format!("param:{k}")).copied().or(all).unwrap_or(0);
        if let Some(v) = pick(base.record.params.get(&k), ours.record.params.get(&k), theirs.record.params.get(&k), side) {
            params.insert(k, v);
        }
    }
    let mut kept = BTreeMap::new();
    for k in names(|r| r.kept.keys().cloned().collect()) {
        let side = choose.get(&k).copied().or(all).unwrap_or(0);
        if let Some(v) = pick(base.record.kept.get(&k), ours.record.kept.get(&k), theirs.record.kept.get(&k), side) {
            kept.insert(k, v);
        }
    }

    let mut images = BTreeMap::new();
    for k in names(|r| r.images.keys().cloned().collect()) {
        if let Some(v) = pick(base.record.images.get(&k), ours.record.images.get(&k), theirs.record.images.get(&k), all.unwrap_or(0)) {
            images.insert(k, v);
        }
    }
    // What a build of the merged model may find its pictures by.
    let known = |kept: &BTreeMap<String, Kept>| {
        let record = Record { images: images.clone(), kept: kept.clone(), ..Record::default() };
        Images::new(case.root, Some(&record), false)
    };

    let attempt = |source: String, params: &Map<String, Value>, dropping: bool, at: Option<&[usize]>| -> Option<Try> {
        let none = shelf::Update::Named(vec![]);
        let books = shelf::gather(project, &source, &libraries, &none).ok()?.books;
        let Read { run, doc, .. } = read_recipe(&source, params, &kept, &books, &mut known(&kept)).ok()?;
        Some(Try { verdict: case.judge(&doc, dropping).ok()?, source, params: params.clone(), own: run.doc, dropping, at: at.map(<[usize]>::to_vec) })
    };
    let attempt_doc = |source: &str, params: &Map<String, Value>| -> Option<Doc> {
        let books = shelf::gather(project, source, &libraries, &shelf::Update::Named(vec![])).ok()?.books;
        read_recipe(source, params, &kept, &books, &mut known(&kept)).ok().map(|r| r.doc)
    };
    let hunks = diff::lines(&base.record.source, &ours.record.source, &theirs.record.source);
    let ways: Vec<Vec<(String, bool)>> = hunks
        .iter()
        .map(|h| match h {
            Hunk::Same(text) => vec![(text.clone(), false)],
            Hunk::Clash { base, ours, theirs } => options(base, ours, theirs),
        })
        .collect();
    let compose = |pick: &[usize]| -> (String, bool) {
        let chosen = ways.iter().zip(pick).map(|(w, &i)| &w[i]);
        chosen.fold((String::new(), false), |(text, drop), (t, d)| (text + t, drop | d))
    };
    let mut best: Option<Try> = None;
    let done = |t: &Option<Try>| t.as_ref().is_some_and(Try::done);
    let consider = |best: &mut Option<Try>, source: String, dropping: bool, at: Option<&[usize]>| {
        if let Some(t) = attempt(source, &params, dropping, at)
            && best.as_ref().is_none_or(|b| t.rank() < b.rank())
        {
            *best = Some(t);
            return true;
        }
        false
    };
    let count = ways.iter().try_fold(1usize, |n, w| n.checked_mul(w.len()).filter(|n| *n <= TRIES));
    let mut at = vec![0; ways.len()];
    if let Some(count) = count {
        for mut n in 0..count {
            for (slot, w) in at.iter_mut().zip(&ways) {
                *slot = n % w.len();
                n /= w.len();
            }
            let (source, dropping) = compose(&at);
            consider(&mut best, source, dropping, Some(&at));
            if done(&best) {
                break;
            }
        }
    } else {
        // Too many to try them all. Improve one place at a time.
        let (source, dropping) = compose(&at);
        consider(&mut best, source, dropping, Some(&at));
        for i in 0..ways.len() {
            for way in 1..ways[i].len() {
                let mut next = at.clone();
                next[i] = way;
                let (source, dropping) = compose(&next);
                if consider(&mut best, source, dropping, Some(&next)) {
                    at = next;
                }
            }
        }
    }
    if !done(&best) {
        for v in [ours, theirs] {
            consider(&mut best, v.record.source.clone(), true, None);
        }
    }
    let Some(mut best) = best else {
        return Err(Fault(json!({"code":"merge_failed","message":"Neither recipe runs with the merged parameters and libraries.",
            "fix":"Rebuild both sides with the same library versions, then merge."}))
        .into());
    };
    if !best.verdict.clash.is_empty() {
        return Ok(Answer::Clash(clashes(case, &best.verdict.clash)));
    }

    // A parameter's value may bring other things along, so it goes first.
    let mut set = false;
    let mut values = best.params.clone();
    for key in best.verdict.lost.clone() {
        if let (Some(name), Some(side)) = (key.strip_prefix("param:"), case.wanted(&key))
            && best.own.params.contains_key(name)
        {
            values.insert(name.to_owned(), case.sides[side].doc.params[name].value.clone());
            set = true;
        }
    }
    if set && let Some(again) = attempt(best.source.clone(), &values, best.dropping, best.at.as_deref()) {
        best = again;
        if !best.verdict.clash.is_empty() {
            return Ok(Answer::Clash(clashes(case, &best.verdict.clash)));
        }
    }
    // Words of one side are missing from this recipe. A part that differs from
    // both sides may be both changes together, or miss one of them. It misses
    // nothing if the other words at each such place make no difference to it.
    if best.dropping && !best.verdict.combined.is_empty() {
        let mut sure: BTreeSet<String> = best.verdict.combined.iter().cloned().collect();
        let now = marks(&attempt_doc(&best.source, &best.params).context("the merged recipe no longer runs")?)?;
        let places = best.at.as_ref().map(|at| (0..ways.len()).filter(|&i| ways[i][at[i]].1).map(|i| (i, at)).collect::<Vec<_>>());
        for (i, at) in places.iter().flatten() {
            for way in (0..ways[*i].len()).filter(|w| *w != at[*i]) {
                let mut other = (*at).clone();
                other[*i] = way;
                let made = attempt_doc(&compose(&other).0, &best.params).map(|d| marks(&d)).transpose()?;
                sure.retain(|k| made.as_ref().is_some_and(|m| m.get(k) == now.get(k)));
            }
        }
        if places.is_none() {
            sure.clear();
        }
        let doubt = |k: &String| !sure.contains(k) && !matches!(case.by.get(k), Some(By::Clash));
        let lost: Vec<String> = best.verdict.combined.iter().filter(|k| doubt(k)).cloned().collect();
        best.verdict.combined.retain(|k| !lost.contains(k));
        best.verdict.lost.extend(lost);
    }
    let mut pieces = BTreeMap::new();
    for key in best.verdict.lost.iter().filter(|k| !k.starts_with("param:")) {
        let side = match case.by.get(key) {
            Some(By::One(side) | By::Chosen(side)) => *side,
            _ => 0,
        };
        let from = &case.sides[side];
        let mut piece = item::keep(&best.own, &from.doc, key, &from.revision)?;
        piece.images = from.images.digests(&piece.piece);
        kept.insert(key.clone(), piece);
        pieces.insert(key.clone(), WORDS[side]);
    }
    if !pieces.is_empty() {
        // Nothing may get lost silently.
        let none = shelf::Update::Named(vec![]);
        let books = shelf::gather(project, &best.source, &libraries, &none)?.books;
        let doc = read_recipe(&best.source, &best.params, &kept, &books, &mut known(&kept))?.doc;
        let Verdict { clash, lost, combined } = case.judge(&doc, false)?;
        let new = combined.into_iter().filter(|k| !best.verdict.combined.contains(k));
        let left: Vec<String> = clash.into_iter().chain(lost).chain(new).filter(|k| !k.starts_with("param:")).collect();
        if !left.is_empty() {
            return Ok(Answer::Clash(clashes(case, &left)));
        }
    }

    let from = |side: Side| -> Vec<&String> {
        case.by.iter().filter(|(k, by)| matches!(by, By::One(s) | By::Chosen(s) if *s == side) && !best.verdict.combined.contains(k) && !(k.starts_with("param:") && best.verdict.lost.contains(k))).map(|(k, _)| k).collect()
    };
    let mut report = json!({"ours":from(0),"theirs":from(1)});
    if !best.verdict.combined.is_empty() {
        report["combined"] = json!(best.verdict.combined);
    }
    // A parameter lives in the recipe and cannot be stored beside it.
    let params: Vec<&String> = best.verdict.lost.iter().filter(|k| k.starts_with("param:")).collect();
    let dropped: Vec<&String> = case.dropped.iter().chain(params.iter().copied()).collect();
    if !dropped.is_empty() {
        report["dropped"] = json!(dropped);
    }
    let told = [
        (pieces.is_empty() && params.is_empty()).then_some("The merged recipe makes the merged model."),
        (!pieces.is_empty()).then_some("No joined recipe makes both changes, so the things in `kept` are stored beside it. Write them into the recipe to edit them there."),
        (!params.is_empty()).then_some("The merged recipe has no such parameters, or not as one side declares them. Declare the ones in `dropped` again if you need them."),
    ];
    report["recipe"] = json!(told.into_iter().flatten().collect::<Vec<_>>().join(" "));
    if !pieces.is_empty() {
        report["kept"] = json!(pieces);
    }
    let level = |q: &str| ["draft", "standard", "high", "ultra"].iter().position(|x| *x == q);
    let (a, b) = (&ours.record.quality, &theirs.record.quality);
    let quality = if *a == base.record.quality || *b != base.record.quality && level(b) > level(a) { b } else { a };
    Ok(Answer::Merged(Box::new(Plan { source: best.source, params: best.params, kept, libraries, images, quality: quality.clone(), report })))
}
fn clashes(case: &Case, keys: &[String]) -> Vec<Value> {
    keys.iter().map(|k| json!({"item":k,"ours":case.tell(k, 0),"theirs":case.tell(k, 1)})).collect()
}
