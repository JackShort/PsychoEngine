//! Batch typed component attachment. A plugin can see exactly which live
//! subject each key identifies, without having to infer renderer instance IDs.
use super::*;
use std::collections::BTreeMap;

pub fn inspect(p: &Project, rev: &str, a: &Value) -> Result<Value> {
    let p = crate::levels::scope(p, a)?;
    let mut rows = Vec::new();
    for e in &p.scene.entities {
        if e.parent.is_some() {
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
        .play
        .as_ref()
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
    let roots = p
        .scene
        .entities
        .iter()
        .enumerate()
        .map(|(i, e)| (e.id.as_str(), i))
        .collect::<BTreeMap<_, _>>();
    let mut plan = Vec::with_capacity(batch.len());
    for entity in batch.keys() {
        let i = *roots
            .get(entity.as_str())
            .with_context(|| format!("unknown subject {entity}"))?;
        ensure!(
            p.scene.entities[i].parent.is_none(),
            "plugins may attach to roots only"
        );
        plan.push((entity, i));
    }
    let (mut attached, mut cleared) = (0usize, 0usize);
    for (entity, i) in plan {
        let dest = &mut p.scene.entities[i].components.extensions;
        if batch[entity].is_null() {
            cleared += usize::from(dest.remove(name).is_some());
        } else {
            let value = serde_json::from_value(batch[entity].clone())
                .with_context(|| format!("{entity}: use a map of component names to records"))?;
            dest.insert(name.to_owned(), value);
            attached += 1;
        }
    }
    Ok(json!({"id":name,"attached":attached,"cleared":cleared}))
}
