//! A model as a list of things that can be compared and moved one by one:
//! its parts, and `material:oak`, `clip:open`, `param:width`, `model:rig`,
//! `model:finish` and `model:budget`.
use super::{
    graft::{self, extract, only, renumber, roots},
    own_piece,
    record::{Hold, Kept},
};
use crate::kernel::{Result, doc::{Doc, Op}};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

pub fn keys(doc: &Doc) -> BTreeSet<String> {
    let mut out: BTreeSet<String> = doc.parts.iter().map(|p| p.name.clone()).collect();
    // A material nobody wears changes nothing.
    let worn = doc.parts.iter().filter_map(|p| p.material).chain(doc.nodes.iter().filter_map(|n| match n.op {
        Op::Paint { material, .. } => Some(material),
        _ => None,
    }));
    out.extend(worn.filter_map(|i| doc.materials.get(i as usize)).map(|m| format!("material:{}", m.name)));
    out.extend(doc.clips.iter().map(|c| format!("clip:{}", c.name)));
    out.extend(doc.params.keys().map(|k| format!("param:{k}")));
    for (key, set) in [("rig", doc.rig.is_some()), ("finish", !doc.finish.is_empty()), ("budget", doc.budget != Default::default())] {
        if set {
            out.insert(format!("model:{key}"));
        }
    }
    out
}

/// Equal for equal things, however the recipe is written. None when the
/// document has no such thing. Materials count by name, so a new colour is a
/// change of the material and not of everything that wears it.
pub fn mark(doc: &Doc, key: &str) -> Result<Option<String>> {
    let Some((kind, name)) = key.split_once(':') else {
        let Some(part) = doc.parts.iter().find(|p| p.name == key) else { return Ok(None) };
        let piece = plain(extract(doc, &[key.to_owned()])?);
        let names: Vec<&str> = piece.materials.iter().map(|m| m.name.as_str()).collect();
        let touches: BTreeSet<&String> = part.touches.iter().collect();
        let own = world::fingerprint(&(&piece.nodes, &piece.parts, names, &part.parent, touches));
        // The piece alone has lost what its joint follows.
        let follows = part.joint.as_ref().and_then(|j| j.follows.as_ref());
        return Ok(Some(follows.map_or(own.clone(), |f| world::fingerprint(&(own, f)))));
    };
    Ok(match kind {
        "material" => doc.materials.iter().find(|m| m.name == name).map(|m| world::fingerprint(m)),
        "clip" => doc.clips.iter().find(|c| c.name == name).map(|c| world::fingerprint(c)),
        "param" => doc.params.get(name).map(|p| world::fingerprint(p)),
        "model" => match name {
            "rig" => doc.rig.as_ref().map(|r| world::fingerprint(r)),
            "finish" => (!doc.finish.is_empty()).then(|| world::fingerprint(&doc.finish)),
            _ => (doc.budget != Default::default()).then(|| world::fingerprint(&doc.budget)),
        },
        _ => None,
    })
}
/// The nodes and materials of a one-part document in the order the part
/// reads them, without recipe lines.
fn plain(mut piece: Doc) -> Doc {
    let mut order: Vec<u32> = vec![];
    let mut seen = BTreeSet::new();
    let mut open: Vec<(u32, bool)> = piece.parts.iter_mut().flat_map(roots).map(|i| (*i, false)).collect();
    open.reverse();
    while let Some((i, done)) = open.pop() {
        if done {
            order.push(i);
        } else if seen.insert(i) {
            open.push((i, true));
            open.extend(piece.nodes[i as usize].op.inputs().into_iter().rev().map(|n| (n, false)));
        }
    }
    let place: BTreeMap<u32, u32> = order.iter().enumerate().map(|(new, &old)| (old, new as u32)).collect();
    let mut shades: Vec<u32> = piece.parts.iter().filter_map(|p| p.material).collect();
    let mut nodes = vec![];
    for &i in &order {
        let mut n = piece.nodes[i as usize].clone();
        n.line = None;
        renumber(&mut n.op, |i| place[&i]);
        if let Op::Paint { material, .. } = &mut n.op {
            let at = shades.iter().position(|s| s == material).unwrap_or_else(|| {
                shades.push(*material);
                shades.len() - 1
            });
            *material = at as u32;
        }
        nodes.push(n);
    }
    for p in &mut piece.parts {
        roots(p).into_iter().for_each(|i| *i = place[i]);
        p.material = p.material.map(|_| 0);
    }
    shades.dedup();
    piece.nodes = nodes;
    piece.materials = shades.iter().filter_map(|&i| piece.materials.get(i as usize).cloned()).collect();
    piece
}

/// What to keep so that `own`, the recipe's result, has `key` as `side` does.
/// Parameters are plain values and need none of this.
pub fn keep(own: &Doc, side: &Doc, key: &str, revision: &str) -> anyhow::Result<Kept> {
    let instead = match key.contains(':') {
        true => mark(own, key).map_err(super::explain)?.unwrap_or_default(),
        false => own_piece(own, key)?,
    };
    let mut out = Kept { revision: revision.to_owned(), instead, ..Kept::default() };
    let Some((kind, name)) = key.split_once(':') else {
        if let Some(part) = side.parts.iter().find(|p| p.name == key) {
            out.piece = extract(side, &[key.to_owned()]).map_err(super::explain)?;
            out.piece.clips.clear();
            out.piece.nodes.iter_mut().for_each(|n| n.line = None);
            out.hold = Some(Hold { parent: part.parent.clone(), touches: part.touches.clone(), follows: part.joint.as_ref().and_then(|j| j.follows.clone()) });
        } else {
            out.gone = true;
        }
        return Ok(out);
    };
    match kind {
        "material" => out.piece.materials = side.materials.iter().filter(|m| m.name == name).cloned().collect(),
        "clip" => out.piece.clips = side.clips.iter().filter(|c| c.name == name).cloned().collect(),
        _ => match name {
            "rig" => out.piece.rig = side.rig.clone(),
            "finish" => out.piece.finish = side.finish.clone(),
            _ => out.piece.budget = side.budget.clone(),
        },
    }
    out.gone = mark(side, key).map_err(super::explain)?.is_none();
    Ok(out)
}
/// Whether the recipe still makes `key` as it did when `kept` was set aside.
pub fn holds(own: &Doc, key: &str, kept: &Kept) -> anyhow::Result<bool> {
    Ok(match key.contains(':') {
        true => mark(own, key).map_err(super::explain)?.unwrap_or_default() == kept.instead,
        false => own_piece(own, key)? == kept.instead,
    })
}
/// Put kept things in place of the recipe's own.
pub fn put(doc: &mut Doc, kept: &BTreeMap<String, Kept>) -> Result<()> {
    for (key, k) in kept {
        let Some((kind, name)) = key.split_once(':') else {
            if k.gone {
                doc.parts.retain(|p| p.name != *key);
            } else {
                graft::graft(doc, &k.piece)?;
            }
            continue;
        };
        match kind {
            "material" => {
                for m in &k.piece.materials {
                    match doc.materials.iter_mut().find(|x| x.name == name) {
                        Some(x) => *x = m.clone(),
                        None => doc.materials.push(m.clone()),
                    }
                }
            }
            "clip" => {
                let at = doc.clips.iter().position(|c| c.name == name).unwrap_or(doc.clips.len());
                doc.clips.retain(|c| c.name != name);
                k.piece.clips.iter().for_each(|c| doc.clips.insert(at.min(doc.clips.len()), c.clone()));
            }
            _ => match name {
                "rig" => doc.rig = k.piece.rig.clone(),
                "finish" => doc.finish = k.piece.finish.clone(),
                _ => doc.budget = k.piece.budget.clone(),
            },
        }
    }
    // Only now is every part there that another may hang from.
    let known: BTreeSet<String> = doc.parts.iter().map(|p| p.name.clone()).collect();
    for (key, k) in kept {
        if let (Some(hold), Some(p)) = (&k.hold, doc.parts.iter_mut().find(|p| p.name == *key)) {
            p.parent = hold.parent.clone().filter(|n| known.contains(n));
            p.touches = hold.touches.clone();
            if let Some(j) = &mut p.joint {
                j.follows = hold.follows.clone();
            }
        }
    }
    let gone: BTreeSet<&String> = kept.iter().filter(|(k, v)| v.gone && !k.contains(':')).map(|(k, _)| k).collect();
    if !gone.is_empty() {
        for p in &mut doc.parts {
            p.parent = p.parent.take().filter(|n| known.contains(n));
        }
        for c in &mut doc.clips {
            c.tracks.retain(|t| !gone.contains(&t.part));
        }
        doc.clips.retain(|c| !c.tracks.is_empty());
    }
    for p in &mut doc.parts {
        p.touches.retain(|n| known.contains(n));
        only(p, |n| known.contains(n));
    }
    Ok(())
}
/// Short words for a person: how a side changed something that is not a part.
pub fn describe(before: &Doc, after: &Doc, key: &str) -> String {
    let Some((kind, name)) = key.split_once(':') else { return String::new() };
    let value = |doc: &Doc| match kind {
        "param" => doc.params.get(name).map(|p| p.value.clone()),
        "material" => doc.materials.iter().find(|m| m.name == name).map(|m| json!(m)),
        "clip" => doc.clips.iter().find(|c| c.name == name).map(|c| json!({"seconds":c.seconds,"loop":c.looping,"tracks":c.tracks.iter().map(|t| &t.part).collect::<Vec<_>>()})),
        _ => None,
    };
    match (value(before), value(after)) {
        (None, None) => "changed".into(),
        (None, Some(_)) => "added".into(),
        (Some(_), None) => "deleted".into(),
        (Some(a), Some(b)) if a == b => "changed its keys or range".into(),
        (Some(serde_json::Value::Object(a)), Some(serde_json::Value::Object(b))) => flat(&a, &b),
        (Some(a), Some(b)) => format!("{a} → {b}"),
    }
}
/// Fields that differ, one level into `settings`.
fn flat(a: &serde_json::Map<String, serde_json::Value>, b: &serde_json::Map<String, serde_json::Value>) -> String {
    let keys: BTreeSet<&String> = a.keys().chain(b.keys()).collect();
    let show = |v: Option<&serde_json::Value>| v.map_or("nothing".into(), |v| v.to_string());
    let rows: Vec<String> = keys
        .into_iter()
        .filter(|k| a.get(*k) != b.get(*k))
        .map(|k| match (a.get(k), b.get(k)) {
            (Some(serde_json::Value::Object(x)), Some(serde_json::Value::Object(y))) => flat(x, y),
            (x, y) => format!("{k} {} → {}", show(x), show(y)),
        })
        .collect();
    rows.join("; ")
}
