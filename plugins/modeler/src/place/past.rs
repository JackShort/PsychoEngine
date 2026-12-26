//! What earlier builds wrote for a placement. Nothing of it is stored: the
//! history has the recipe of that time, and a recipe always gives the same.
use super::{
    draft::{Draft, Made, Source, Way, draft},
    figure::capsule,
    groups,
    keep::alike,
    owners,
    stand::{shows, stand, within},
};
use crate::{
    drive::{BOUNCE, garage},
    rebuild,
    record::{FIELD, Record},
};
use engine::{
    assets,
    store::{self, Db, Session},
};
use anyhow::{Context, Result};
use glam::DVec3;
use crate::kernel::model::Model;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use world::{Body, BodyKind, Entity, Project, Shape, Visual, physics::Joint};

/// How far back to look, in revisions and in versions of the recipe.
const REVISIONS: usize = 64;
const VERSIONS: usize = 4;

/// A draft with every field spelled out as the scene stores it.
pub struct Old {
    pub made: Vec<Made>,
    pub joints: Vec<Value>,
    pub car: Vec<(&'static str, Value)>,
    pub clearing: Option<Value>,
    /// Whether it had clips to play, and bones.
    pub clips: bool,
    pub bones: bool,
}
/// The same value with the fields that a draft leaves to their defaults.
fn full<T: Serialize + DeserializeOwned>(v: &Value) -> Result<Value> {
    Ok(serde_json::to_value(serde_json::from_value::<T>(v.clone())?)?)
}
pub fn body(v: &Value) -> Result<Value> {
    full::<Body>(v)
}
pub fn visual(v: &Value) -> Result<Value> {
    full::<Visual>(v)
}
pub fn joint(v: &Value) -> Result<Value> {
    full::<Joint>(v)
}
impl Old {
    pub fn of(d: &Draft, model: &Model) -> Result<Self> {
        let spell = |m: &Made| -> Result<Made> {
            Ok(Made { body: m.body.as_ref().map(body).transpose()?, visual: m.visual.as_ref().map(visual).transpose()?, ..m.clone() })
        };
        Ok(Self {
            made: d.made.iter().map(spell).collect::<Result<_>>()?,
            joints: d.joints.iter().map(joint).collect::<Result<_>>()?,
            car: d.car.iter().flat_map(|c| c.parts.clone()).collect(),
            clearing: d.clearing.clone(),
            clips: !model.clips.is_empty(),
            bones: capsule(model).is_some(),
        })
    }
    pub fn find(&self, key: &str) -> Option<&Made> {
        self.made.iter().find(|m| m.key == key)
    }
    pub fn joint(&self, id: &str) -> Option<&Value> {
        self.joints.iter().find(|j| j["id"] == id)
    }
    /// Where history does not tell, all that the recipe writes counts as
    /// written by it, and only the other fields as somebody's.
    pub fn guess(d: &Draft, model: &Model, p: &Project) -> Result<Self> {
        fn lay(to: &mut Value, written: &Value, scene: &Value) {
            for (k, v) in written.as_object().into_iter().flatten() {
                match scene.get(k) {
                    Some(s) if k == "kind" && v.is_object() => lay(&mut to[k], v, s),
                    Some(s) => to[k] = s.clone(),
                    None => {
                        to.as_object_mut().map(|to| to.remove(k));
                    }
                }
            }
        }
        let mut out = Self::of(d, model)?;
        for (to, m) in out.made.iter_mut().zip(&d.made) {
            let Some(e) = p.by_id(&m.key) else { continue };
            for (to, written, scene) in [(&mut to.body, &m.body, json!(e.components.body)), (&mut to.visual, &m.visual, json!(e.components.visual))] {
                if let (Some(to), Some(written)) = (to, written) {
                    lay(to, written, &scene);
                }
            }
        }
        let all = joints(p);
        for (to, written) in out.joints.iter_mut().zip(&d.joints) {
            if let Some(scene) = all.iter().find(|j| j["id"] == written["id"] && j["a"] == written["a"]) {
                lay(to, written, scene);
            }
        }
        let base = d.names.iter().find_map(|n| p.by_id(n));
        for (key, to) in &mut out.car {
            if let Some(scene) = base.and_then(|e| e.components.plugin_data.get(*key)) {
                lay(to, &to.clone(), scene);
            }
        }
        Ok(out)
    }
}
pub fn joints(p: &Project) -> Vec<Value> {
    p.game.play.iter().flat_map(|v| &v.physics.joints).filter_map(|j| serde_json::to_value(j).ok()).collect()
}

/// How a placement stands in the scene. `e` is the entity that tells.
pub fn way(e: &Entity, model: &Model, scale: DVec3) -> Way {
    let body = e.components.body.as_ref();
    let kind = body.map(|b| b.kind.clone());
    let boned = groups(model).0.len() == 1 && capsule(model).is_some();
    let now = e.components.visual.as_ref().and_then(|v| v.clip.as_ref());
    Way {
        drives: garage::drives(e),
        fixed: match kind {
            Some(BodyKind::Dynamic) => false,
            // Moved by a script. It was made as one of the others.
            Some(BodyKind::Kinematic) => body.is_some_and(|b| matches!(b.shape, Shape::Mesh { .. }) || b.mass == Body::default().mass),
            _ => true,
        },
        figure: kind == Some(BodyKind::Kinematic) && boned,
        clip: now.filter(|c| model.clips.iter().any(|x| x.name == **c)).cloned(),
        scale,
        bounce: garage::bounce(e, "car").unwrap_or(BOUNCE),
    }
}
/// Kilograms that somebody gave to bodies.
pub fn masses(p: &Project, olds: &[Old]) -> BTreeMap<String, f64> {
    let mut out = BTreeMap::new();
    for m in olds.iter().flat_map(|o| &o.made) {
        let was: Vec<&Value> = olds.iter().filter_map(|o| o.find(&m.key)?.body.as_ref()).map(|b| &b["mass"]).collect();
        let Some(b) = p.by_id(&m.key).and_then(|e| e.components.body.as_ref()).filter(|b| b.kind == BodyKind::Dynamic) else { continue };
        if !was.is_empty() && !was.iter().any(|w| alike(w, &json!(b.mass))) {
            out.insert(m.key.clone(), f64::from(b.mass));
        }
    }
    out
}
/// The bodies of the scene that a draft explains, of all that it should.
fn explains(p: &Project, old: &Old) -> (usize, usize) {
    let fits = |m: &&Made| {
        let Some(c) = p.by_id(&m.key).map(|e| &e.components) else { return false };
        match (&m.body, &m.visual) {
            (Some(b), Some(v)) => {
                let (b2, v2) = (json!(c.body), json!(c.visual));
                alike(&b["shape"], &b2["shape"]) && alike(&v["translation"], &v2["translation"])
            }
            (None, Some(v)) => alike(&v["translation"], &json!(c.visual)["translation"]),
            _ => true,
        }
    };
    (old.made.iter().filter(fits).count(), old.made.len())
}
/// Drafts of the version that was placed last, with the weights of the recipe
/// and with those of the scene. `rev` is where to start, and `p` the scene
/// there. None when no version of the model explains the scene.
pub fn read(db: &Db, s: &Session, rev: &str, p: &Project, id: &str, name: &str) -> Result<Vec<Old>> {
    let Some(stand) = stand(p, id, name).filter(|s| shows(s.entity, id)) else { return Ok(vec![]) };
    let state = |p: &Project| -> Value { p.scene.entities.iter().filter(|e| e.id == name || within(&e.id, name)).map(|e| json!([e.id, e.components])).collect() };
    let mut best: Option<(usize, Vec<Old>)> = None;
    let mut tried: Vec<Record> = vec![];
    let mut at = Some((rev.to_owned(), store::read(&db.sql, rev)?));
    for step in 0..REVISIONS {
        let Some((rev, then)) = at.take() else { break };
        if tried.len() == VERSIONS || then.by_id(&stand.entity.id).is_none() {
            break;
        }
        // An old part of the history may be gone.
        let parent: Option<String> = db.sql.query_row("select parent from revisions where id=?", [&rev], |r| r.get(0)).unwrap_or_default();
        at = parent.and_then(|r| store::read(&db.sql, &r).ok().map(|p| (r, p)));
        // The scene was written where it differs from the one before.
        if step > 0 && at.as_ref().is_some_and(|(_, b)| state(b) == state(&then)) {
            continue;
        }
        let Some(asset) = then.assets.get(id) else { continue };
        let Some(record) = asset.settings.get(FIELD).and_then(|v| Record::read(id, v).ok()) else { continue };
        // Weights were guessed in another way before they were recorded.
        if record.parts.iter().any(|p| p.density.is_none()) || tried.iter().any(|t| t.same_bodies(&record) && t.clips == record.clips) {
            continue;
        }
        let drafts = || -> Result<Vec<Old>> {
            let made = rebuild(db, s, &record)?;
            let owners = owners(&made.model, asset, &assets::bytes(&db.root, asset)?)?;
            let source = Source { id, record: &record, model: &made.model, owners };
            let way = way(stand.entity, &made.model, stand.scale);
            let mut out = vec![Old::of(&draft(&source, name, &way, &BTreeMap::new())?, &made.model)?];
            let masses = masses(p, &out);
            if !masses.is_empty() {
                out.push(Old::of(&draft(&source, name, &way, &masses)?, &made.model)?);
            }
            Ok(out)
        };
        // One that cannot be made again tells nothing.
        let made = drafts();
        tried.push(record);
        let Ok(made) = made else { continue };
        let (fits, all) = explains(p, made.first().context("a draft")?);
        if fits == all {
            return Ok(made);
        }
        if best.as_ref().map_or(0, |b| b.0) < fits {
            best = Some((fits, made));
        }
    }
    Ok(best.map(|b| b.1).unwrap_or_default())
}
