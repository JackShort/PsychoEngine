//! 2D blueprint to 1:1 walkable 3D multi-storey interior generator packaged as
//! a reusable nested Scene Graph prefab.
use super::*;
use crate::geometry::InteriorBlueprint;

pub(super) fn generate(p: &mut Project, a: &Value) -> Result<Value> {
    let name = id(a.text("id")?)?;
    ensure!(name.len() <= 64, "Interior recipe IDs may use 64 characters");
    let key = recipes::key(name);
    let old = p.scene.recipes.get(&key).cloned().unwrap_or(Value::Null);
    ensure!(
        old.is_null() || (old["kind"] == "interior" && old["version"] == 1),
        "Geometry ID already used by a different recipe"
    );

    let spec = a
        .get("blueprint")
        .or_else(|| a.get("recipe"))
        .unwrap_or(&old["spec"])
        .clone();
    ensure!(!spec.is_null(), "Provide an interior floorplan blueprint");
    let blueprint: InteriorBlueprint = decode(&spec)?;
    let prefab_name = id(a
        .opt("prefab")
        .or_else(|| old.get("info").and_then(|v| v.opt("prefab")))
        .unwrap_or(name))?
    .to_string();

    let built = checked(blueprint.build(&prefab_name))?;
    let refresh_report = engine::author::define_prefab_tree(p, &prefab_name, built.tree)?;

    let mut instantiated = Value::Null;
    if let Some(inst_args) = a.get("instantiate").filter(|v| !v.is_null()) {
        ensure!(
            inst_args.is_object(),
            "instantiate must be an object with at least id"
        );
        let mut req = inst_args.clone();
        req["op"] = json!("prefab.instantiate");
        req["prefab"] = json!(&prefab_name);
        instantiated = engine::author::instantiate_prefab(p, &prefab_name, &req)?;
    }

    let b = built.stats.bounds;
    let footprint = [b[0], b[2], b[3], b[5]];
    let info = json!({
        "prefab": prefab_name,
        "stats": built.stats,
        "refresh": refresh_report,
    });
    let record = json!({
        "kind": "interior",
        "version": 1,
        "spec": spec,
        "info": info,
        "bounds": footprint,
    });
    p.scene.recipes.insert(key, record);

    let mut out = json!({
        "id": name,
        "prefab": prefab_name,
        "stats": built.stats,
        "bounds": built.stats.bounds,
        "refresh": refresh_report,
    });
    if !instantiated.is_null() {
        out["instantiated"] = instantiated;
    }
    Ok(out)
}

pub(super) fn inspect(p: &Project, revision: &str, name: &str, a: &Value) -> Result<Value> {
    let source = p
        .scene
        .recipes
        .get(&recipes::key(name))
        .context("Missing interior recipe")?;
    let prefab_name = source["info"]["prefab"].as_str().unwrap_or(name);
    let instances: Vec<&String> = p
        .scene
        .instances
        .iter()
        .filter(|(_, inst)| inst.prefab == prefab_name)
        .map(|(id, _)| id)
        .collect();
    let mut report = json!({
        "id": name,
        "revision": revision,
        "kind": "interior",
        "version": 1,
        "prefab": prefab_name,
        "prefabExists": p.scene.prefab_trees.contains_key(prefab_name),
        "instances": instances,
        "bounds": source["bounds"],
        "info": source["info"],
    });
    if a.flag("source") {
        report["blueprint"] = source["spec"].clone();
    }
    Ok(report)
}

pub(super) fn remove(p: &mut Project, name: &str) -> Result<Value> {
    let key = recipes::key(name);
    let source = p
        .scene
        .recipes
        .remove(&key)
        .context("Unknown interior recipe")?;
    let prefab_name = source["info"]["prefab"]
        .as_str()
        .unwrap_or(name)
        .to_string();
    let has_instances = p
        .scene
        .instances
        .values()
        .any(|inst| inst.prefab == prefab_name);
    let removed_prefab = if !has_instances {
        p.scene.prefab_trees.remove(&prefab_name);
        p.scene.prefabs.remove(&prefab_name).is_some()
    } else {
        false
    };
    Ok(json!({
        "id": name,
        "prefab": prefab_name,
        "removedPrefab": removed_prefab,
        "retainedForInstances": has_instances,
    }))
}
