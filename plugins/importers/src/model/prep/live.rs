//! Development-only model publication. Both builds and the candidate's
//! complete asset stream must be sealed. Resolve paths inside the broker,
//! and pass only that validated descriptor to the browser host.
use super::*;
use engine::{
    live::Snapshot,
    store::{self, Db, Session},
};
use replace::{Review, model};
fn compare_entities(review: &mut Review, old: &Project, next: &Project) {
    if old.scene.entities == next.scene.entities {
        return;
    }
    let mut checked = BTreeSet::new();
    for e in old.scene.entities.iter().chain(&next.scene.entities) {
        if !checked.insert(e.id.as_str()) {
            continue;
        }
        let a = old.by_id(&e.id);
        let b = next.by_id(&e.id);
        let shape = |p: &world::Entity| {
            world::fingerprint(&(
                &p.components.collider,
                p.components.body.as_ref().map(|x| &x.shape),
            ))
        };
        let collides =
            |p: &world::Entity| p.components.body.is_some() || p.components.collider.is_some();
        if (a.is_some_and(collides) || b.is_some_and(collides)) && a.map(shape) != b.map(shape) {
            review.issue(&e.id,"collider_changed","Physical collision geometry changed. A model swap cannot change the running physics world");
        }
    }
    review.issue(
        "scene",
        "scene_changed",
        "Keep the same entities, references and components for a live model swap",
    );
}
pub(crate) fn compare(root: &DiskPath, old: &Project, next: &Project, keep: bool) -> Result<Value> {
    let mut review = Review::default();
    compare_entities(&mut review, old, next);
    review.fits(old, next, keep);
    if old.game != next.game || old.simulation_id() != next.simulation_id() {
        review.issue(
            "game",
            "simulation_changed",
            "Game settings, rules, replay inputs or motion timing changed",
        );
    }
    if old.ui != next.ui {
        review.warnings.push(json!({"code":"ui_unchanged","message":"The active interface stays in place. Use ui.reload for interface changes."}));
    }
    let mut changed = vec![];
    for key in old
        .assets
        .keys()
        .chain(next.assets.keys())
        .collect::<BTreeSet<_>>()
    {
        let from = old.assets.get(key);
        let to = next.assets.get(key);
        if from == to {
            continue;
        }
        if assets::users(old, key).is_empty() && assets::users(next, key).is_empty() {
            continue;
        }
        if from.zip(to).is_some_and(|(a, b)| model(a) && model(b)) {
            review.legacy(old, key);
            let a = load(root, from.unwrap())?.imported;
            let b = load(root, to.unwrap())?.imported;
            review.rig(key, &a.model.rig, &b.model.rig, true);
            review.bounds(old, key, &a, &b, keep);
        } else if from.into_iter().chain(to).all(|v| v.format == "surface") {
            if let Some((a, b)) = from.zip(to) {
                if a.settings["slot"] != b.settings["slot"] {
                    review.issue(
                        key,
                        "slot_changed",
                        "A named PBR surface must keep its original slot",
                    );
                }
            }
        } else {
            review.issue(
                key,
                "incompatible_asset",
                "Only Visual models and PBR surface data can change in this operation",
            );
        }
        changed.push(json!({"id":key,"from":from.map(|v|&v.digest),"to":to.map(|v|&v.digest)}));
    }
    let mut result = review.summary();
    result["changed"] = Value::Array(changed);
    Ok(result)
}

pub fn dispatch(db: &Db, s: &Session, op: &str, a: &Value) -> Result<Value> {
    let applying = op == "models.swap";
    if applying {
        if let Some(result) = store::receipt(
            &db.sql,
            &s.actor,
            "runtime.modelSwap",
            store::request(a)?,
            a,
        )? {
            return Ok(result);
        }
    }
    let current = a.text("fromBuild")?;
    let build = a.text("build")?;
    let old = Snapshot::read(db, current, false)?;
    let next = Snapshot::read(db, build, true)?;
    let mut report = compare(
        &db.root,
        &old.project,
        &next.project,
        a.flag("keepCollider"),
    )?;
    for file in ["player_bg.wasm", "player.js", "runtime.mjs", "orders.psbc"] {
        if old.manifest["files"][file]["sha256"] != next.manifest["files"][file]["sha256"] {
            report["compatible"] = json!(false);
            report["issues"].as_array_mut().unwrap().push(json!({"code":"program_changed","id":file,"message":"Use builds from the same player and gameplay program"}));
        }
    }
    report["fromBuild"] = json!(current);
    report["modelBuild"] = json!(build);
    report["fromRevision"] = json!(old.revision);
    report["modelRevision"] = json!(next.revision);
    if !applying {
        return Ok(report);
    }
    if !report.flag("compatible") {
        return fault(
            "incompatible_replacement",
            "The development game was left unchanged. Review preflight issues before trying again",
            report,
        );
    }
    let expected = a
        .get("expectedTick")
        .map(|_| a.int("expectedTick", 0))
        .transpose()?;
    let payload = json!({"fromBuild":current,"modelBuild":build,"modelRevision":next.revision,
        "expectedTick":expected,"keepCollider":a.flag("keepCollider"),"root":next.path,"manifestSha256":next.seal});
    engine::live::intervene(db, s, "modelSwap", a, &payload)
}
