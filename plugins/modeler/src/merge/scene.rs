//! The bodies of a merged model that already stands in the scene.
use super::super::{
    drive::garage,
    place::{self, Old},
    rebuild,
};
use super::{Joined, Rest, stored};
use engine::{
    assets, author,
    plugin::Point,
    store::{Db, Session},
};
use anyhow::{Context, Result};
use glam::{Quat, Vec3};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use world::Project;

fn root(id: &str) -> &str {
    id.split('.').next().unwrap_or(id)
}
/// The point a placed model was put at, in millimetres, and how it is turned.
/// The body of a character is the middle of its capsule, which moves when the
/// model grows.
fn stands(s: place::Stand) -> ([i64; 3], [i64; 4]) {
    (s.at.to_array().map(|x| (x * 1e3).round() as i64), s.turn.to_array().map(|x| (x * 1e5).round() as i64))
}
/// The drafts of one part of a placement: a body, a picture or a joint.
type Part<'a> = &'a dyn for<'o> Fn(&'o Old) -> Option<&'o Value>;

/// What a build wrote into `side` becomes what `base` has, if a build wrote
/// that too. Then only what people set is left to compare.
fn settle_on<T: Serialize + DeserializeOwned>(side: &mut T, drafts: &[Old], base: &T, before: &[Old], part: Part) -> Result<()> {
    let of = |all: &[Old]| -> Vec<Value> { all.iter().filter_map(|o| part(o).cloned()).collect() };
    let (drafts, before) = (of(drafts), of(before));
    let now = place::forget(&serde_json::to_value(&*side)?, &drafts.iter().collect::<Vec<_>>(), &serde_json::to_value(base)?, &before.iter().collect::<Vec<_>>());
    *side = serde_json::from_value(now)?;
    Ok(())
}
/// The same for every entity and joint of the placement `name`.
fn level(side: &mut Project, drafts: &[Old], base: &Project, before: &[Old], name: &str) -> Result<()> {
    for e in side.scene.entities.iter_mut().filter(|e| root(&e.id) == name) {
        let Some(was) = base.by_id(&e.id) else { continue };
        let key = e.id.clone();
        let (c, b) = (&mut e.components, &was.components);
        if let (Some(c), Some(b)) = (&mut c.body, &b.body) {
            settle_on(c, drafts, b, before, &|o| o.find(&key)?.body.as_ref())?;
        }
        if let (Some(v), Some(b)) = (&mut c.visual, &b.visual) {
            let from = v.translation;
            settle_on(v, drafts, b, before, &|o| o.find(&key)?.visual.as_ref())?;
            // The body is where its picture is drawn from, so both move.
            let t = &mut c.transform;
            let back = Quat::from_array(t.rotation) * (Vec3::from(t.scale) * (Vec3::from(from) - Vec3::from(v.translation)));
            t.translation = (Vec3::from(t.translation) + back).into();
        }
        if let (Some(c), Some(b)) = (&mut c.driver, &b.driver) {
            place::unlink(c, b);
        }
        if key != name {
            continue;
        }
        for (k, data) in &mut c.plugin_data {
            if let Some(b) = b.plugin_data.get(k) {
                settle_on(data, drafts, b, before, &|o| o.car.iter().find(|p| p.0 == k).map(|p| &p.1))?;
            }
        }
        if let (Some(c), Some(b)) = (&mut c.driver, &b.driver) {
            garage::level(c, b);
        }
    }
    let Some(play) = &mut side.game.play else { return Ok(()) };
    for j in &mut play.physics.joints {
        let Some(id) = j.id.clone().filter(|id| root(id) == name) else { continue };
        if let Some(b) = base.game.play.iter().flat_map(|p| &p.physics.joints).find(|b| b.id.as_ref() == Some(&id)) {
            settle_on(j, drafts, b, before, &|o| o.joint(&id))?;
        }
    }
    Ok(())
}

impl Joined {
    /// A model placed in the scene has bodies made from its shapes. If both
    /// sides made them again, neither is right for the merged model. What
    /// people set on either side is.
    pub(super) fn placements(&mut self, db: &Db, s: &Session, id: &str, base: &Point, revisions: [&str; 2]) -> Result<()> {
        let shown = |p: &Project| -> BTreeSet<String> {
            let ours = |e: &&world::Entity| e.components.body.is_some() && e.components.visual.as_ref().is_some_and(|v| v.asset.as_deref() == Some(id));
            p.scene.entities.iter().filter(ours).map(|e| root(&e.id).to_owned()).collect()
        };
        let state = |p: &Project, name: &str| -> Value {
            let bodies: Vec<Value> = p.scene.entities.iter().filter(|e| root(&e.id) == name).map(|e| json!([e.id, e.components.body, e.components.visual, e.components.plugin_data])).collect();
            let joints: Vec<Value> = place::joints(p).into_iter().filter(|j| j["id"].as_str().is_some_and(|j| root(j) == name)).collect();
            json!([bodies, joints])
        };
        for name in shown(&self.ours).intersection(&shown(&self.theirs)) {
            let (b, o, t) = (state(base.project, name), state(&self.ours, name), state(&self.theirs, name));
            if o == t || o == b || t == b {
                continue;
            }
            let before = place::read(db, s, base.revision, base.project, id, name)?;
            let ours = place::read(db, s, revisions[0], &self.ours, id, name)?;
            let theirs = place::read(db, s, revisions[1], &self.theirs, id, name)?;
            let places = [base.project, &self.ours, &self.theirs].map(|p| place::stand(p, id, name).map(stands));
            let known = !ours.is_empty() && !theirs.is_empty();
            if known {
                level(&mut self.ours, &ours, base.project, &before, name)?;
                level(&mut self.theirs, &theirs, base.project, &before, name)?;
                // Bodies that both added.
                level(&mut self.theirs, &theirs, &self.ours, &ours, name)?;
            }
            // The side that moved the model says where it stands.
            let (from, to) = if places[1] == places[0] && places[2] != places[0] {
                (&self.theirs, &mut self.ours)
            } else {
                (&self.ours, &mut self.theirs)
            };
            // Both moved it, each to another place. The merge asks about that.
            let apart = places[1] != places[2] && places[1] != places[0] && places[2] != places[0];
            for e in &mut to.scene.entities {
                if root(&e.id) == name
                    && let Some(own) = from.scene.entities.iter().find(|x| x.id == e.id)
                {
                    if !known {
                        // Nothing tells what people set.
                        e.components.body = own.components.body.clone();
                        e.components.visual = own.components.visual.clone();
                    }
                    if !apart {
                        e.components.transform = own.components.transform.clone();
                    }
                }
            }
            let rules = &base.project.game.rules;
            if let (Some(o), Some(t)) = (self.ours.scripts.get(rules), self.theirs.scripts.get_mut(rules))
                && garage::pristine(o)
                && garage::pristine(t)
            {
                *t = o.clone();
            }
            self.rest.again.push((id.to_owned(), name.clone(), before.into_iter().chain(ours).chain(theirs).collect()));
        }
        Ok(())
    }
    /// The joint list is one field. Join it by joint, and leave only those in
    /// dispute that both sides changed in different ways.
    pub(super) fn tie(&mut self, base: &Project) {
        let (b, o, t) = (place::joints(base), place::joints(&self.ours), place::joints(&self.theirs));
        if o == t || b == o || b == t {
            return;
        }
        let same = |a: &Value, b: &Value| if a["id"].is_null() { a == b } else { a["id"] == b["id"] };
        let of = |all: &[Value], j: &Value| all.iter().find(|x| same(x, j)).cloned();
        let (mut left, mut right) = (vec![], vec![]);
        for j in o.iter().chain(t.iter().filter(|j| of(&o, j).is_none())) {
            let [x, y] = match three(of(&b, j), of(&o, j), of(&t, j)) {
                Ok(one) => [one.clone(), one],
                Err(two) => two,
            };
            left.extend(x);
            right.extend(y);
        }
        for (p, all) in [(&mut self.ours, left), (&mut self.theirs, right)] {
            if let Some(play) = &mut p.game.play {
                play.physics.joints = all.into_iter().filter_map(|j| serde_json::from_value(j).ok()).collect();
            }
        }
    }
}
impl Rest {
    /// Make those bodies from the new shapes.
    pub fn settle(&mut self, db: &Db, s: &Session, p: &mut Project) -> Result<()> {
        for (id, name, olds) in &self.again {
            let record = stored(p, id)?.context("the merged model is missing")?;
            let made = rebuild(db, s, &record)?;
            let asset = p.assets[id].clone();
            let read;
            let bytes = match self.bytes.get(id) {
                Some(b) => b,
                None => {
                    read = assets::bytes(&db.root, &asset)?;
                    &read
                }
            };
            let source = place::Source { id, record: &record, model: &made.model, owners: place::owners(&made.model, &asset, bytes)? };
            let placed = place::over(olds, p, &source, &json!({"as":name}))?;
            author::patch(p, "scene.patch", &json!({"ops":placed.ops})).with_context(|| format!("{name} could not be placed again"))?;
            if let Some(report) = self.report.get_mut(id) {
                report["placed"] = json!(name);
                if !placed.notices.is_empty() {
                    report["notices"] = json!(placed.notices);
                }
            }
        }
        for (id, report) in &mut self.report {
            let placed = |e: &&world::Entity| e.components.body.is_some() && e.components.visual.as_ref().is_some_and(|v| v.asset.as_deref() == Some(id));
            let old: BTreeSet<&str> = p.scene.entities.iter().filter(placed).map(|e| root(&e.id)).filter(|n| !self.again.iter().any(|(_, a, _)| a == n)).collect();
            if !old.is_empty() {
                report["notice"] = json!(format!("{} in the scene still has colliders and joints from before the merge. Refresh with model.build {{\"id\": \"{id}\", \"place\": {{\"as\": \"{}\"}}}}.",
                    old.iter().map(|n| format!("`{n}`")).collect::<Vec<_>>().join(", "), old.iter().next().unwrap()));
            }
        }
        Ok(())
    }
}
/// Join three versions of a joint, or give both that clash.
fn three(b: Option<Value>, o: Option<Value>, t: Option<Value>) -> std::result::Result<Option<Value>, [Option<Value>; 2]> {
    if o == t || b == t {
        return Ok(o);
    }
    if b == o {
        return Ok(t);
    }
    let kinds = |v: &Option<Value>| v.as_ref().map(|v| v["type"].clone());
    let (Some(Value::Object(x)), Some(Value::Object(y)), Some(Value::Object(z))) = (&b, &o, &t) else { return Err([o, t]) };
    if kinds(&o) != kinds(&t) || kinds(&b) != kinds(&o) {
        return Err([o, t]);
    }
    let field = |key: &String| Some((key.clone(), three(x.get(key).cloned(), y.get(key).cloned(), z.get(key).cloned()).transpose()?));
    let all: BTreeSet<&String> = x.keys().chain(y.keys()).chain(z.keys()).collect();
    let out: std::result::Result<serde_json::Map<String, Value>, _> = all.into_iter().filter_map(field).map(|(k, v)| v.map(|v| (k, v))).collect();
    out.map(|m| Some(Value::Object(m))).map_err(|_| [o.clone(), t.clone()])
}
