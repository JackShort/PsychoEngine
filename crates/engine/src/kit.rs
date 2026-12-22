//! Local, declarative packages. Rule filters can restrict orders but never grant authority.
mod content;
#[cfg(test)]
mod gameplay;
mod generator;
mod resolve;
use crate::{
    error::{Args, id},
    project,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use world::{Components, Project};
fn version(s: &str) -> Result<[u32; 3]> {
    let parts = s
        .split('.')
        .map(|p| p.parse::<u32>())
        .collect::<Result<Vec<_>, _>>()?;
    parts
        .try_into()
        .map_err(|_| anyhow::anyhow!("expected a major.minor.patch version"))
}
fn strings<'a>(v: &'a Value, k: &str) -> Result<Vec<&'a str>> {
    match v.get(k) {
        None => Ok(vec![]),
        Some(array) => array
            .as_array()
            .context("expected array")?
            .iter()
            .map(|x| x.as_str().context("expected a string"))
            .collect(),
    }
}
fn manifest(v: &Value) -> Result<()> {
    let name = id(v.text("id")?)?;
    version(v.text("version")?)?;
    ensure!(
        v["engineApi"] == world::ENGINE_API,
        "kit {name} requires a different engine API"
    );
    ensure!(!v.text("license")?.trim().is_empty(), "kit license missing");
    let targets = strings(v, "targets")?;
    for k in ["headless", "web"] {
        ensure!(targets.contains(&k), "kit {name} does not support {k}")
    }
    for grant in strings(v, "permissions")? {
        ensure!(
            matches!(grant, "scene.read" | "scene.stage"),
            "unsupported kit grant {grant}"
        )
    }
    for k in strings(v, "components")? {
        id(k)?;
        ensure!(
            k.starts_with(&format!("{name}."))
                || k == "battle.Formation" && name == "battle.companies",
            "kit components must be namespaced"
        );
        if k != "battle.Formation" {
            ensure!(
                v["schemas"][k]["type"] == "object",
                "component needs an object schema"
            )
        }
    }
    for key in [
        "plugin",
        "native",
        "binary",
        "network",
        "postInstall",
        "install",
    ] {
        ensure!(v.get(key).is_none(), "unsupported kit extension {key}");
    }
    let required_plugins = strings(v, "requiresPlugins")?;
    ensure!(
        required_plugins.len() <= 32,
        "kit {name} requires too many plugins"
    );
    for plugin_id in required_plugins {
        id(plugin_id)
            .with_context(|| format!("invalid required plugin ID {plugin_id:?} in kit {name}"))?;
    }
    if let Some(src) = v.get("filter") {
        ensure!(
            src.is_string() && src.as_str().unwrap().len() < 16 * 1024,
            "rule filter must be a short function expression"
        );
    }
    generator::validate(v)?;
    ensure!(
        v.to_string().len() <= 1024 * 1024,
        "kit record exceeds 1 MiB"
    );
    Ok(())
}
fn verify(name: &str, spec: &Value, value: &Value) -> Result<()> {
    let right = match spec.text("type")? {
        "number" => value.is_number(),
        "integer" => value.is_i64() || value.is_u64(),
        "boolean" => value.is_boolean(),
        "string" => value.is_string(),
        "object" => value.is_object(),
        "array" => value.is_array(),
        _ => false,
    };
    ensure!(right, "{name} has the wrong type");
    if let Some(list) = spec["enum"].as_array() {
        ensure!(list.contains(value), "value outside enum at {name}")
    }
    if let Some(d) = value.as_f64() {
        ensure!(
            d >= spec["minimum"].as_f64().unwrap_or(f64::NEG_INFINITY)
                && d <= spec["maximum"].as_f64().unwrap_or(f64::INFINITY),
            "number out of bounds at {name}"
        );
    }
    if let Some(text) = value.as_str() {
        ensure!(
            text.len() <= spec.int("maxLength", 4096)? as usize,
            "string too long at {name}"
        )
    }
    if let Some(obj) = value.as_object() {
        for k in strings(spec, "required")? {
            ensure!(obj.contains_key(k), "missing field {name}.{k}")
        }
        for (k, v) in obj {
            if let Some(field) = spec["properties"].get(k) {
                verify(&format!("{name}.{k}"), field, v)?
            } else {
                ensure!(
                    spec["additionalProperties"] != false,
                    "unknown field {name}.{k}"
                )
            }
        }
    }
    if let Some(list) = value.as_array() {
        ensure!(
            list.len() <= spec.int("maxItems", 128)? as usize,
            "array too long at {name}"
        );
        for v in list {
            verify(name, &spec["items"], v)?
        }
    }
    Ok(())
}
fn visit<'a>(
    p: &'a Project,
    k: &'a str,
    visiting: &mut BTreeSet<&'a str>,
    done: &mut BTreeSet<&'a str>,
) -> Result<()> {
    if done.contains(k) {
        return Ok(());
    }
    ensure!(
        visiting.len() < 32 && visiting.insert(k),
        "cyclic or excessive kit dependencies at {k}"
    );
    for req in strings(&p.kits[k], "requires")? {
        let (name, pin) = req
            .split_once('@')
            .context("dependency must name id@major or id@exact")?;
        let target = p
            .kits
            .get(name)
            .with_context(|| format!("missing required kit {name}"))?;
        let ver = target.text("version")?;
        ensure!(
            ver == pin || ver.split('.').next() == Some(pin),
            "kit dependency mismatch for {req}"
        );
        visit(p, name, visiting, done)?;
    }
    visiting.remove(k);
    done.insert(k);
    Ok(())
}
fn check_required_plugins(p: &Project, v: &Value) -> Result<()> {
    let required = strings(v, "requiresPlugins")?;
    if required.is_empty() {
        return Ok(());
    }
    let name = v.text("id")?;
    let sim = world::plugin::global_sim_registry();
    let author = crate::plugin::global_author_registry();
    for plugin_id in required {
        id(plugin_id)
            .with_context(|| format!("invalid required plugin ID {plugin_id:?} in kit {name}"))?;
        let compiled = sim.get(plugin_id).is_some() || author.contains(plugin_id);
        ensure!(
            compiled,
            "kit {name} requires compiled plugin {plugin_id:?}, which is not linked into this engine build"
        );
        ensure!(
            crate::plugin::is_plugin_enabled(p, plugin_id),
            "kit {name} requires plugin {plugin_id:?} to be enabled in game.pluginConfigs before applying the kit"
        );
    }
    Ok(())
}
pub fn validate(p: &Project) -> Result<()> {
    ensure!(p.kits.len() <= 128, "kit budget exceeded");
    let mut picked = BTreeSet::new();
    let mut declared = BTreeMap::new();
    for (k, v) in &p.kits {
        manifest(v)?;
        check_required_plugins(p, v)?;
        content::verify(p, v)?;
        ensure!(k == v.text("id")?, "kit ID mismatch");
        visit(p, k, &mut BTreeSet::new(), &mut picked)?;
        for component in strings(v, "components")? {
            ensure!(
                declared
                    .insert(component, &v["schemas"][component])
                    .is_none(),
                "component {component} defined twice"
            )
        }
    }
    for (id, c) in p
        .scene
        .entities
        .iter()
        .map(|e| (&e.id, &e.components))
        .chain(p.scene.prefabs.iter())
    {
        for (k, v) in &c.custom {
            if let Some(schema) = declared.get(k.as_str()) {
                verify(&format!("{id}.{k}"), schema, v)?
            } else {
                ensure!(k.starts_with("optional."), "missing schema for {id}.{k}")
            }
        }
        ensure!(
            serde_json::to_vec(&c.custom)?.len() <= 4096,
            "extension data exceeds 4 KiB on {id}"
        );
    }
    Ok(())
}
pub fn program(p: &Project) -> Result<world::Program> {
    let src = p
        .scripts
        .get(&p.game.rules)
        .context("missing orders program")?;
    let filters: Vec<_> = p.kits.iter().filter_map(|(k, v)| Some((k, v.opt("filter")?))).collect();
    if filters.is_empty() {
        return world::sdk::link(p, src).map_err(anyhow::Error::msg);
    }
    ensure!(p.game.play.is_none(), "order filters require an army game");
    let mut out = world::Program::default();
    out.push_str("const game = (() => {\n");
    out.push_script(&world::sdk::script_file(&p.game.rules), src);
    out.push_str("\n})()\nconst filters = [");
    for (i, (id, filter)) in filters.into_iter().enumerate() {
        if i > 0 {
            out.push_str(",\n");
        }
        // Lines count within the filter's own text.
        out.push_script(&format!("kits/{id}.json filter"), filter);
    }
    out.push_str(
        r#"]
return { orders(batch) {
  const answers = game.orders(batch)
  return answers.map((response, i) => {
    if (response.result !== "accept") return response
    for (const filter of filters) {
      const result = filter(batch[i])
      if (result !== "accept") return { id: response.id, result }
    }
    return response
  })
} }"#,
    );
    Ok(out)
}
fn migrate(c: &mut Components, m: &Value) -> Result<bool> {
    let id = m.text("component")?;
    let mut changed = false;
    match m.opt("target").unwrap_or("component") {
        "component" => {
            if let Some(v) = c.custom.get_mut(id) {
                rewrite(v, m)?;
                changed = true
            }
            if let Some(v) = c.driver.as_mut().and_then(|d| d.components.get_mut(id)) {
                rewrite(v, m)?;
                changed = true
            }
        }
        target @ ("state" | "params") => {
            if let Some(driver) = &mut c.driver {
                for b in driver.bindings.values_mut().filter(|b| b.module == id) {
                    rewrite(
                        if target == "state" {
                            &mut b.state
                        } else {
                            &mut b.params
                        },
                        m,
                    )?;
                    changed = true;
                }
            }
        }
        _ => bail!("kit migration target must be component, state or params"),
    }
    Ok(changed)
}
fn rewrite(v: &mut Value, m: &Value) -> Result<()> {
    let obj = v
        .as_object_mut()
        .context("migration requires object data")?;
    if let Some(names) = m["rename"].as_object() {
        for (old, to) in names {
            let key = to.as_str().context("field name must be a string")?;
            if let Some(value) = obj.remove(old) {
                ensure!(!obj.contains_key(key), "migration conflict on {key}");
                obj.insert(key.into(), value);
            }
        }
    }
    if let Some(defaults) = m["defaults"].as_object() {
        for (k, v) in defaults {
            obj.entry(k).or_insert_with(|| v.clone());
        }
    }
    Ok(())
}
pub fn edit(root: &Path, p: &mut Project, op: &str, a: &Value) -> Result<Value> {
    if op == "kit.remove" {
        let name = a.text("id")?;
        let removed = p.kits.remove(name).context("unknown kit")?;
        content::remove(p, &removed)?;
        p.game.requirements.retain(|r| r != name);
        validate(p)?;
        return Ok(json!({"removed":name}));
    }
    let v: Value = match (a.get("manifest"), a.opt("path")) {
        (Some(data), None) => data.clone(),
        (None, Some(path)) => project::json_file(project::local(root, path)?)?,
        _ => bail!("choose manifest or path"),
    };
    manifest(&v)?;
    let digest = world::fingerprint(&v);
    if let Some(pin) = a.opt("digest") {
        ensure!(digest == pin, "kit digest mismatch")
    }
    resolve::install(p, v, a.get("dependencies"))
}
fn install(p: &mut Project, v: Value) -> Result<Value> {
    check_required_plugins(p, &v)?;
    let digest = world::fingerprint(&v);
    let key = v.text("id")?.to_string();
    let ver = v.text("version")?.to_string();
    let mut migrated = 0;
    if let Some(old) = p.kits.get(&key).cloned() {
        if old == v {
            return Ok(json!({"id":key,"unchanged":true,"version":ver,"digest":digest}));
        }
        let mut before = old.text("version")?;
        ensure!(
            version(before)? < version(&ver)?,
            "kit updates require a new version, use revision.revert to roll back"
        );
        content::remove(p, &old)?;
        if content::schema_change(&old, &v) {
            let migrations = v["migrations"]
                .as_array()
                .context("schema change requires explicit migrations")?;
            while before != ver {
                let steps = migrations
                    .iter()
                    .filter(|m| m["from"] == before)
                    .collect::<Vec<_>>();
                let to = steps
                    .first()
                    .context("missing kit migration step")?
                    .text("to")?;
                ensure!(
                    version(to)? > version(before)? && version(to)? <= version(&ver)?,
                    "invalid migration order"
                );
                for m in steps {
                    ensure!(
                        m.text("to")? == to && m.text("component")?.starts_with(&format!("{key}.")),
                        "inconsistent migration target"
                    );
                    for c in p
                        .scene
                        .entities
                        .iter_mut()
                        .map(|e| &mut e.components)
                        .chain(p.scene.prefabs.values_mut())
                        .chain(p.scene.instances.values_mut().map(|b| &mut b.original))
                    {
                        if migrate(c, m)? {
                            migrated += 1
                        }
                    }
                }
                before = to;
            }
        }
    }
    if !p.game.requirements.contains(&key) {
        p.game.requirements.push(key.clone())
    }
    content::add(p, &v)?;
    p.kits.insert(key.clone(), v);
    Ok(json!({"id":key,"version":ver,"digest":digest,"migrated":migrated}))
}
pub fn inspect(p: &Project, op: &str, a: &Value) -> Result<Value> {
    if op == "kit.list" {
        let list=p.kits.iter().map(|(k,v)|json!({"id":k,"version":v["version"],"targets":v["targets"],"components":v["components"],"permissions":v["permissions"],"requires":v["requires"],"requiresPlugins":v["requiresPlugins"],
            "generators":v["generators"].as_object().map(|m|m.keys().collect::<Vec<_>>()),
            "libraries":v["sdk"]["libraries"].as_object().map(|m|m.keys().collect::<Vec<_>>()),
            "behaviors":v["sdk"]["behaviors"].as_object().map(|m|m.keys().collect::<Vec<_>>()),"digest":world::fingerprint(v)})).collect::<Vec<_>>();
        Ok(json!({"kits":list}))
    } else {
        let v = p.kits.get(a.text("id")?).context("unknown kit")?;
        if op == "kit.generate" {
            return generator::propose(p, v, a);
        }
        if op == "kit.bundle" {
            return resolve::bundle(p, a.text("id")?);
        }
        Ok(json!({"kit":v,"digest":world::fingerprint(v)}))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn kit_upgrade_preserves_behavior() -> Result<()> {
        let root = Path::new(".");
        let mut p = project::template("duel")?;
        let first: Value = serde_json::from_str(include_str!("../../../kits/watch/1.0.0.json"))?;
        let second: Value = serde_json::from_str(include_str!("../../../kits/watch/2.0.0.json"))?;
        let route = json!({"seat":0,"ticks":4,"commands":[{"id":"early","seat":0,"action":"advance","tick":1,"groups":[0]}],"expect":{"reason":"on_watch","accepted":false}});
        edit(root, &mut p, "kit.apply", &json!({"manifest":first}))?;
        p.scene
            .entities
            .iter_mut()
            .find(|e| e.id == "oak_watch")
            .unwrap()
            .components
            .custom
            .insert("watch.Pledge".into(), json!({"until":20,"color":"green"}));
        for c in 0..2 {
            if c == 1 {
                let result = edit(root, &mut p, "kit.apply", &json!({"manifest":second}))?;
                assert_eq!(result["migrated"], 1);
                let v = &p.by_id("oak_watch").unwrap().components.custom["watch.Pledge"];
                assert_eq!(
                    *v,
                    json!({"endTick":20,"caption":"On watch","color":"green"})
                );
                let again = edit(root, &mut p, "kit.apply", &json!({"manifest":second}))?;
                assert_eq!(again["unchanged"], true);
            }
            let code = project::compile(&p)?;
            let result = project::play(&p, &code, &route)?;
            assert_eq!(result["verdict"], "pass", "{result}");
            let mut later = route.clone();
            later["ticks"] = json!(22);
            later["commands"][0]["tick"] = json!(20);
            let result = project::play(&p, &code, &later)?;
            assert_eq!(result["receipts"][0]["accepted"], true);
        }
        Ok(())
    }

    #[test]
    fn kit_requires_plugins_rejects_legacy_plugin_key_and_missing_plugins() -> Result<()> {
        let root = Path::new(".");
        let mut p = project::template("blank")?;

        let legacy = json!({
            "id": "legacy.bad",
            "version": "1.0.0",
            "engineApi": world::ENGINE_API,
            "license": "MIT",
            "targets": ["headless", "web"],
            "permissions": ["scene.read"],
            "plugin": {}
        });
        assert!(
            edit(root, &mut p, "kit.apply", &json!({"manifest": legacy}))
                .unwrap_err()
                .to_string()
                .contains("unsupported kit extension plugin")
        );

        let missing = json!({
            "id": "needs.ocean",
            "version": "1.0.0",
            "engineApi": world::ENGINE_API,
            "license": "MIT",
            "targets": ["headless", "web"],
            "permissions": ["scene.read"],
            "requiresPlugins": ["not_compiled_ocean"]
        });
        let err = edit(root, &mut p, "kit.apply", &json!({"manifest": missing}))
            .unwrap_err()
            .to_string();
        assert!(err.contains("not_compiled_ocean") && err.contains("not linked"), "{err}");

        struct KitSeamPlugin;
        impl crate::plugin::AuthorPlugin for KitSeamPlugin {
            fn id(&self) -> world::plugin::PluginId {
                "kitseamtest"
            }
        }
        crate::plugin::register_global_author_plugin(KitSeamPlugin);

        let compiled = json!({
            "id": "needs.seam",
            "version": "1.0.0",
            "engineApi": world::ENGINE_API,
            "license": "MIT",
            "targets": ["headless", "web"],
            "permissions": ["scene.read"],
            "requiresPlugins": ["kitseamtest"]
        });
        let err = edit(root, &mut p, "kit.apply", &json!({"manifest": compiled}))
            .unwrap_err()
            .to_string();
        assert!(err.contains("kitseamtest") && err.contains("pluginConfigs"), "{err}");

        p.game
            .plugin_configs
            .insert("kitseamtest".into(), json!({}));
        let receipt = edit(root, &mut p, "kit.apply", &json!({"manifest": compiled}))?;
        assert_eq!(receipt["id"], "needs.seam");
        Ok(())
    }
}
