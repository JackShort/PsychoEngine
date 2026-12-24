//! Installed behavior kits have ordinary, versioned SDK declarations. A kit
//! cannot overwrite a project-owned name or silently replace a different kit.
use super::*;
use serde::Deserialize;
use world::sdk::{Behavior, Config, Schema};

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Content {
    components: BTreeMap<String, Schema>,
    events: BTreeMap<String, Schema>,
    behaviors: BTreeMap<String, Behavior>,
    scripts: BTreeMap<String, String>,
    libraries: BTreeMap<String, String>,
    queries: BTreeMap<String, Value>,
    routes: BTreeMap<String, Value>,
    prefabs: BTreeMap<String, Components>,
}
fn read(v: &Value) -> Result<Content> {
    let content: Content =
        serde_json::from_value(v["sdk"].clone()).context("invalid kit SDK package")?;
    let prefix = format!("{}.", v.text("id")?);
    for k in content
        .components
        .keys()
        .chain(content.events.keys())
        .chain(content.behaviors.keys())
        .chain(content.scripts.keys())
        .chain(content.libraries.keys())
        .chain(content.queries.keys())
        .chain(content.routes.keys())
        .chain(content.prefabs.keys())
    {
        id(k)?;
        ensure!(
            k.starts_with(&prefix) && k.len() > prefix.len(),
            "kit SDK names must start with {prefix}, got {k}"
        )
    }
    for (key, b) in &content.behaviors {
        ensure!(
            content.scripts.contains_key(&b.script),
            "kit behavior {key} needs bundled script {}",
            b.script
        )
    }
    for (id, source) in &content.libraries {
        ensure!(content.scripts.contains_key(source), "library {id} needs bundled script {source}");
    }
    for (id, src) in &content.scripts {
        ensure!(
            !src.trim().is_empty() && src.len() <= 1024 * 1024,
            "invalid script length for {id}"
        );
        ensure!(
            content.behaviors.values().any(|b| &b.script == id) || content.libraries.values().any(|key| key == id),
            "unbound kit script {id}"
        )
    }
    for (k, r) in &content.routes {
        ensure!(r["id"] == *k, "kit route {k} must include the same id")
    }
    Ok(content)
}
fn verify_items<T: PartialEq>(
    src: &BTreeMap<String, T>,
    installed: &BTreeMap<String, T>,
) -> Result<()> {
    for (k, v) in src {
        ensure!(
            installed.get(k) == Some(v),
            "owned declaration {k} differs from the pinned kit. Upgrade the package or detach its users and remove it first"
        );
    }
    Ok(())
}
fn insert<T>(installed: &mut BTreeMap<String, T>, source: BTreeMap<String, T>) -> Result<()> {
    for (k, v) in source {
        ensure!(!installed.contains_key(&k), "kit would overwrite {k}");
        installed.insert(k, v);
    }
    Ok(())
}
fn erase<T>(installed: &mut BTreeMap<String, T>, source: BTreeMap<String, T>) {
    for k in source.keys() {
        installed.remove(k);
    }
}
pub(super) fn verify(p: &Project, v: &Value) -> Result<()> {
    if v.get("sdk").is_none() {
        return Ok(());
    }
    let src = read(v)?;
    let sdk = p
        .game
        .play
        .as_ref()
        .and_then(|p| p.sdk.as_ref())
        .context("kit SDK needs scripted gameplay")?;
    verify_items(&src.components, &sdk.components)?;
    verify_items(&src.events, &sdk.events)?;
    verify_items(&src.queries, &sdk.queries)?;
    verify_items(&src.behaviors, &sdk.behaviors)?;
    verify_items(&src.libraries, &sdk.libraries)?;
    verify_items(&src.scripts, &p.scripts)?;
    verify_items(&src.routes, &p.routes)?;
    verify_items(&src.prefabs, &p.scene.prefabs)?;
    Ok(())
}
pub(super) fn add(p: &mut Project, v: &Value) -> Result<()> {
    if v.get("sdk").is_none() {
        return Ok(());
    }
    let src = read(v)?;
    let sdk = p
        .game
        .play
        .as_mut()
        .context("kit SDK needs scripted gameplay")?
        .sdk
        .get_or_insert_with(|| Config {
            version: 1,
            ..Default::default()
        });
    insert(&mut sdk.components, src.components)?;
    insert(&mut sdk.events, src.events)?;
    insert(&mut sdk.behaviors, src.behaviors)?;
    insert(&mut sdk.queries, src.queries)?;
    insert(&mut sdk.libraries, src.libraries)?;
    insert(&mut p.scripts, src.scripts)?;
    insert(&mut p.routes, src.routes)?;
    for (id, def) in src.prefabs {
        ensure!(
            !p.scene.prefabs.contains_key(&id),
            "kit would overwrite prefab {id}"
        );
        crate::author::patch(p, "prefab.define", &json!({"prefab":id,"components":def}))?;
    }
    Ok(())
}
pub(super) fn remove(p: &mut Project, v: &Value) -> Result<()> {
    if v.get("sdk").is_none() {
        return Ok(());
    }
    verify(p, v)?;
    let src = read(v)?;
    let sdk = p
        .game
        .play
        .as_mut()
        .and_then(|p| p.sdk.as_mut())
        .context("missing SDK")?;
    erase(&mut sdk.components, src.components);
    erase(&mut sdk.events, src.events);
    erase(&mut sdk.behaviors, src.behaviors);
    erase(&mut sdk.queries, src.queries);
    erase(&mut sdk.libraries, src.libraries);
    erase(&mut p.scripts, src.scripts);
    erase(&mut p.routes, src.routes);
    erase(&mut p.scene.prefabs, src.prefabs);
    Ok(())
}
pub(super) fn schema_change(old: &Value, v: &Value) -> bool {
    if old.get("schemas") != v.get("schemas") {
        return true;
    }
    // Changes to used schema shapes must explicitly define their upgrade.
    // Entirely new components, behaviors and scripts require no conversion.
    let before = &old["sdk"];
    let next = &v["sdk"];
    for category in ["components", "behaviors"] {
        if let Some(items) = before[category].as_object() {
            for (k, item) in items {
                let updated = &next[category][k];
                if (category == "components" && updated != item)
                    || (category == "behaviors"
                        && (item["params"] != updated["params"]
                            || item["state"] != updated["state"]))
                {
                    return true;
                }
            }
        }
    }
    false
}
