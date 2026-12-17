//! Batch typed component attachment. A plugin can see exactly which live
//! subject each key identifies, without having to infer renderer instance IDs.
use super::*;
use std::collections::{BTreeMap, BTreeSet};
use world::visual::ensemble::placements;

pub fn inspect(p: &Project, rev: &str, a: &Value) -> Result<Value> {
    let p = crate::levels::scope(p, a)?;
    let mut rows = Vec::new();
    let subjects = placements(&p).map_err(anyhow::Error::msg)?;
    let mut seen = BTreeSet::new();
    let host = p.game.host();
    for s in &subjects {
        seen.insert(&s.entity);
        let user = host.and_then(|g| g.bindings.get(&s.entity));
        let mut row = json!(s);
        row["type"] = json!("controller");
        row["entityKey"] = json!(simulation::key(&s.entity));
        row["plugins"] = json!(user.into_iter().flat_map(|r| r.keys()).collect::<Vec<_>>());
        rows.push(row);
    }
    for e in &p.scene.entities {
        if e.parent.is_some() || seen.contains(&e.id) {
            continue;
        }
        rows.push(json!({"entity":e.id,"entityKey":simulation::key(&e.id),"kind":"entity","type":"authored",
            "plugins":e.components.extensions.keys().collect::<Vec<_>>()}));
    }
    rows.retain(|r| {
        ["type", "kind", "entity", "source"]
            .iter()
            .all(|key| a.opt(key).is_none_or(|v| r[key] == v))
            && a.opt("plugin")
                .is_none_or(|v| r["plugins"].as_array().unwrap().iter().any(|id| id == v))
    });
    let token = world::fingerprint(&(
        "subjects",
        rev,
        &a["level"],
        &a["entity"],
        &a["source"],
        &a["kind"],
        &a["type"],
        &a["plugin"],
    ));
    let mut output = crate::error::page(rows, &token, a)?;
    output["revision"] = json!(rev);
    Ok(output)
}

pub fn bind(p: &mut Project, a: &Value) -> Result<Value> {
    let name = id(a.text("id")?)?;
    let installed = p
        .game
        .host()
        .and_then(|g| g.plugins.get(name))
        .context("install the plugin first")?;
    ensure!(
        installed.manifest.abi == simulation::ABI,
        "component bindings require simulation-v2"
    );
    let batch = a["bindings"]
        .as_object()
        .context("expected bindings keyed by entity")?;
    ensure!(
        (1..=4096).contains(&batch.len()),
        "expected 1..4096 entity bindings"
    );
    let subjects = placements(p)
        .map_err(anyhow::Error::msg)?
        .into_iter()
        .map(|r| r.entity)
        .collect::<BTreeSet<_>>();
    let roots = p
        .scene
        .entities
        .iter()
        .enumerate()
        .map(|(i, e)| (e.id.as_str(), i))
        .collect::<BTreeMap<_, _>>();
    let mut plan = Vec::with_capacity(batch.len());
    for entity in batch.keys() {
        let index = if subjects.contains(entity) {
            ensure!(
                p.game.passive.is_some(),
                "controller actor requires passive host"
            );
            None
        } else {
            let i = *roots
                .get(entity.as_str())
                .with_context(|| format!("unknown subject {entity}"))?;
            ensure!(
                p.scene.entities[i].parent.is_none(),
                "plugins may attach to roots only"
            );
            Some(i)
        };
        plan.push((entity, index));
    }
    let (mut attached, mut cleared) = (0usize, 0usize);
    for (entity, index) in plan {
        let dest = if let Some(i) = index {
            &mut p.scene.entities[i].components.extensions
        } else {
            p.game
                .passive
                .as_mut()
                .unwrap()
                .bindings
                .entry(entity.clone())
                .or_default()
        };
        if batch[entity].is_null() {
            cleared += usize::from(dest.remove(name).is_some());
        } else {
            let value = serde_json::from_value(batch[entity].clone())
                .with_context(|| format!("{entity}: use a map of component names to records"))?;
            dest.insert(name.to_owned(), value);
            attached += 1;
        }
    }
    if let Some(host) = &mut p.game.passive {
        host.bindings.retain(|_, r| !r.is_empty());
    }
    Ok(json!({"id":name,"attached":attached,"cleared":cleared}))
}
