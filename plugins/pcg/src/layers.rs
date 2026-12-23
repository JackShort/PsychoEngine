//! A layer edit stages its compiled terrain and every affected generated
//! entity in the caller's revision transaction.
use super::*;
use world::geometry::{Changes, Footprint, LayerAction, LayerEdit, LayerInput, TerrainStack};

const KEY: &str = "geometry.terrain";

pub(super) fn stack(p: &Project) -> Result<TerrainStack> {
    if let Some(source) = p.scene.recipes.get(KEY) {
        ensure!(
            source["kind"] == "terrainStack" && source["version"] == 1,
            "Terrain recipe key is already in use"
        );
        decode(&source["stack"])
    } else {
        Ok(TerrainStack::default())
    }
}

fn save(p: &mut Project, stack: &TerrainStack) {
    if stack.layers.is_empty() && stack.orphans.is_empty() {
        p.scene.recipes.remove(KEY);
    } else {
        p.scene.recipes.insert(
            KEY.into(),
            json!({"kind":"terrainStack","version":1,"stack":stack}),
        );
    }
}

fn outputs(p: &Project) -> Result<Vec<(String, Footprint)>> {
    use std::collections::BTreeMap;
    // A fit on a generated entity also depends on the entire generator.
    // An edit at one end of a path can shift an arc station at the other end.
    let mut owners = BTreeMap::new();
    let mut ordered = vec![];
    for (k, source) in &p.scene.recipes {
        let Some(name) = k.strip_prefix(recipes::PREFIX) else {
            continue;
        };
        match source.opt("kind") {
            Some("geometry") => {
                let b: Footprint = decode(&source["bounds"])?;
                owners.insert(name, (0, b));
                ordered.push((0, name, b));
            }
            Some("instances") => {
                let b: Footprint = decode(&source["bounds"])?;
                for id in source["originals"]
                    .as_object()
                    .context("Missing instance baselines")?
                    .keys()
                {
                    owners.insert(id.as_str(), (2, b));
                }
                ordered.push((2, name, b));
            }
            _ => {}
        }
    }
    for (k, source) in &p.scene.recipes {
        let Some(name) = k.strip_prefix(recipes::PREFIX) else {
            continue;
        };
        if source["kind"] != "collision" {
            continue;
        }
        let mut b: Footprint = decode(&source["bounds"])?;
        let mut stage = 1;
        if let Some((rank, parent)) = source["spec"].opt("entity").and_then(|id| owners.get(id)) {
            stage = rank + 1;
            b = [
                b[0].min(parent[0]),
                b[1].min(parent[1]),
                b[2].max(parent[2]),
                b[3].max(parent[3]),
            ];
        }
        ordered.push((stage, name, b));
    }
    ordered.sort_by_key(|v| v.0);
    Ok(ordered
        .into_iter()
        .map(|(_, id, bounds)| (id.to_owned(), bounds))
        .collect())
}

pub(super) fn inspect(p: &Project, revision: &str, a: &Value) -> Result<Value> {
    let stack = stack(p)?;
    let outputs = outputs(p)?;
    let mut rows = vec![];
    let mut missing = vec![];
    for (index, l) in stack.layers.iter().enumerate() {
        let s = &l.spec;
        if a.opt("id").is_some_and(|id| id != s.id) {
            continue;
        }
        let mut affected = Changes::default();
        affected.add(l.bounds);
        let binds = outputs
            .iter()
            .filter_map(|(name, bounds)| affected.affects(*bounds).then_some(name))
            .collect::<Vec<_>>();
        let prior = stack.layers[..index]
            .iter()
            .filter(|v| v.active && affected.affects(v.bounds))
            .map(|v| &v.spec.id)
            .collect::<Vec<_>>();
        let depends = stack.layers[index + 1..]
            .iter()
            .filter(|v| v.spec.depends_on.contains(&s.id))
            .map(|v| &v.spec.id)
            .collect::<Vec<_>>();
        for d in &l.blocked_by {
            if !stack.layers.iter().any(|v| &v.spec.id == d) {
                missing.push(json!({"layer":s.id,"dependency":d}))
            }
        }
        let mut row = json!({"id":s.id,"index":index,"enabled":s.enabled,"active":l.active,"blockedBy":l.blocked_by,
            "bounds":l.bounds,"cost":l.cost,"overridden":s.manual.is_some(),"dependsOn":s.depends_on,
            "overlappingInputs":prior,"dependents":depends,"outputs":binds,
            "inputDigest":world::fingerprint(s.effective())});
        if a.flag("source") {
            row["input"] = json!(s.input);
            if let Some(v) = &s.manual {
                row["manual"] = json!(v)
            }
        }
        rows.push(row);
    }
    let bind = world::fingerprint(&(revision, a.get("id"), a.flag("source")));
    let mut report = engine::error::page(rows, &bind, a)?;
    report["revision"] = json!(revision);
    report["orphans"] = json!(stack.orphans.keys().collect::<Vec<_>>());
    report["missingDependencies"] = json!(missing);
    Ok(report)
}

fn rebuild(p: &mut Project, changes: &Changes) -> Result<Value> {
    let mut rebuilt = vec![];
    let mut retained = 0;
    for (name, bounds) in outputs(p)? {
        if !changes.affects(bounds) {
            retained += 1;
            continue;
        }
        let data = if p.scene.recipes[&recipes::key(&name)]["kind"] == "instances" {
            instances::generate(p, &json!({"id":name}))?
        } else if p.scene.recipes[&recipes::key(&name)]["kind"] == "collision" {
            collision::refresh(p, &name)?
        } else {
            recipes::generate(p, &json!({"id":name}))?
        };
        rebuilt.push(json!({
            "id": name,
            "changed": data["changed"],
            "overrides": data["overrides"],
            "suppressed": data["suppressed"],
            "bounds": data["bounds"]
        }));
    }
    let n = rebuilt.len();
    rebuilt.truncate(128);
    Ok(json!({
        "outputs": rebuilt,
        "affectedOutputs": n,
        "retainedOutputs": retained,
        "truncated": n > 128,
        "changes": changes
    }))
}

pub(super) fn edit(p: &mut Project, a: &Value) -> Result<Value> {
    let mut input = json!({});
    for k in ["id", "action", "input", "enabled", "index", "dependsOn"] {
        if let Some(v) = a.get(k) {
            input[k] = v.clone()
        }
    }
    let edit: LayerEdit = decode(&input)?;
    let stack = stack(p)?;
    let (next, t, changes) = checked(stack.apply(p.game.terrain(), edit))?;
    p.game.terrain = Some(t);
    save(p, &next);
    let mut out = rebuild(p, &changes)?;
    out["id"] = a["id"].clone();
    out["orphans"] = json!(next.orphans.keys().collect::<Vec<_>>());
    out["blocked"] = json!(
        next.layers
            .iter()
            .filter(|l| !l.blocked_by.is_empty())
            .map(|l| json!({"id":l.spec.id,"blockedBy":l.blocked_by}))
            .collect::<Vec<_>>()
    );
    Ok(out)
}

/// Capture only terrain edits in a project with dependent sources. This hook
/// keeps terrain.configure, terrain.brush, terrain.path and game.set composable
/// with geometry.generate in one ordinary scene.patch batch.
pub fn before(p: &Project, op: &str, a: &Value) -> Option<Value> {
    let field = a.opt("field").unwrap_or("");
    let affects = op.starts_with("terrain.")
        || ((op.starts_with("water.") || op.starts_with("ocean.")) && a.opt("level").is_none())
        || (op == "game.set"
            && (field == "terrain"
                || field.starts_with("terrain.")
                || field == "environment.waterY"
                || field == "environment"
                || field == "pluginConfigs"
                || field.starts_with("pluginConfigs.ocean")));
    (affects
        && p.scene
            .recipes
            .keys()
            .any(|k| k == KEY || k.starts_with(recipes::PREFIX)))
    .then(|| serde_json::to_value(p.game.terrain()).ok())
    .flatten()
}

pub fn after(p: &mut Project, op: &str, a: &Value, old: Value) -> Result<Value> {
    let old: Terrain = decode(&old).context("Invalid terrain snapshot before edit")?;
    let t = p.game.terrain();
    checked(t.validate())?;
    let stack = stack(p)?;
    let field = a.opt("field").unwrap_or("");
    let mut changes = Changes::between(&old, t);
    if field == "environment"
        || field == "environment.waterY"
        || field == "pluginConfigs"
        || field.starts_with("pluginConfigs.ocean")
        || op.starts_with("water.")
        || op.starts_with("ocean.")
    {
        changes.all = true
    }
    if !stack.layers.is_empty()
        && (matches!(op, "terrain.configure" | "game.set")
            || op.starts_with("water.")
            || op.starts_with("ocean."))
    {
        if op == "terrain.configure" || field == "terrain" {
            let (next, terrain, computed) = checked(stack.rebase(t))?;
            changes = Changes::between(&old, &terrain);
            changes.recomputed = computed.recomputed;
            p.game.terrain = Some(terrain);
            save(p, &next);
        } else if field.starts_with("terrain.brushes") || field.starts_with("terrain.paths") {
            // A direct edit to a materialized operator becomes a named local
            // override. The source remains available through clearOverride.
            let mut work = old;
            let mut updated = stack.clone();
            let (mut bi, mut pi) = (0usize, 0usize);
            for layer in stack.layers.iter().filter(|l| l.active) {
                let altered = match layer.spec.effective() {
                    LayerInput::Brush(_) => {
                        let i = bi;
                        bi += 1;
                        let b = t
                            .brushes
                            .get(i)
                            .context("Remove a named brush through geometry.layer")?;
                        (field.starts_with("terrain.brushes") && work.brushes.get(i) != Some(b))
                            .then(|| LayerInput::Brush(b.clone()))
                    }
                    _ => {
                        let i = pi;
                        pi += 1;
                        let path = t
                            .paths
                            .get(i)
                            .context("Remove a named path through geometry.layer")?;
                        (field.starts_with("terrain.paths") && work.paths.get(i) != Some(path))
                            .then(|| LayerInput::Path(path.clone()))
                    }
                };
                if let Some(value) = altered {
                    let action = LayerEdit {
                        id: layer.spec.id.clone(),
                        action: LayerAction::Override,
                        input: Some(value),
                        enabled: None,
                        index: None,
                        depends_on: None,
                    };
                    let (next, staged, result) = checked(updated.apply(&work, action))?;
                    updated = next;
                    work = staged;
                    changes.recomputed.extend(result.recomputed);
                    for r in result.regions {
                        changes.add(r)
                    }
                }
            }
            if !changes.recomputed.is_empty() {
                work.brushes.truncate(bi);
                work.paths.truncate(pi);
                work.brushes.extend_from_slice(&t.brushes[bi..]);
                work.paths.extend_from_slice(&t.paths[pi..]);
                work.changed();
                checked(work.validate())?;
                p.game.terrain = Some(work);
                save(p, &updated);
            }
        } else if changes.all {
            let (next, terrain, computed) = checked(stack.rebase(t))?;
            changes.recomputed = computed.recomputed;
            p.game.terrain = Some(terrain);
            save(p, &next);
        }
    }
    let mut out = rebuild(p, &changes)?;
    out["op"] = json!(op);
    Ok(out)
}
