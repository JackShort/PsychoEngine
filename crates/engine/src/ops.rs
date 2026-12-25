//! What each `scene.patch` operation takes. `describe` shows this table, and
//! an operation is checked against it before it runs, so one answer names
//! everything that is missing.
use crate::registry::{COMMANDS, Command, OPS, all_ops};
use anyhow::{Result, ensure};
use serde_json::{Map, Value, json};
use std::borrow::Cow;

/// Operations that are not commands of their own: name, fields and an example.
/// A `?` marks an optional field.
const PLAIN: &[(&str, &str, &str)] = &[
    ("create", "id components?:object name? at?:[x,y,z] tags?:array parent?",
     r##"{"id":"lamp","at":[0,2,0],"components":{"Light":{"color":"#fff5e0","radius":8,"lumens":200}}}"##),
    ("remove", "entity recursive?:boolean", r#"{"entity":"lamp"}"#),
    ("duplicate", "entity id name? at?:[x,y,z] recursive?:boolean", r#"{"entity":"lamp","id":"lamp-2","at":[2,2,0]}"#),
    ("rename", "entity name", r#"{"entity":"lamp","name":"Desk lamp"}"#),
    ("tags", "entity tags:array", r#"{"entity":"lamp","tags":["light"]}"#),
    ("reparent", "entity parent? preserveWorld?:boolean", r#"{"entity":"lamp","parent":"desk","preserveWorld":true}"#),
    ("set", "entity component field value:any", r#"{"entity":"lamp","component":"Light","field":"lumens","value":400}"#),
    ("component.set", "entity component value:any",
     r##"{"entity":"lamp","component":"Light","value":{"color":"#ffd48a","radius":6,"lumens":300}}"##),
    ("component.remove", "entity component", r#"{"entity":"lamp","component":"Light"}"#),
    ("game.set", "field value:any", r#"{"field":"environment.sunStrength","value":3.2}"#),
    ("script.set", "id source", r#"{"id":"game","source":"return {step(f){return {state:f.state}}}"}"#),
    ("script.remove", "id", r#"{"id":"rules"}"#),
    ("route.set", "id route:object", r#"{"id":"own-order","route":{"steps":[]}}"#),
    ("route.remove", "id", r#"{"id":"own-order"}"#),
    ("prefab.remove", "prefab", r#"{"prefab":"post"}"#),
    ("prefab.detach", "entity", r#"{"entity":"post-1"}"#),
    ("asset.remove", "id", r#"{"id":"crate"}"#),
    ("scatter", "recipe kind? prefab? bounds?:[minX,minZ,maxX,maxZ] seed?:integer count?:integer tint? scale?:[min,max] tags?:array clearRoads?:boolean restoreRemoved?:boolean",
     r#"{"recipe":"posts","prefab":"post","bounds":[-20,-20,20,20],"count":12,"seed":7}"#),
];

enum Example {
    Text(&'static str),
    Command(Command),
}
pub struct Op {
    pub name: &'static str,
    fields: Vec<(&'static str, &'static str, bool)>,
    example: Example,
}
impl Op {
    fn new(command: Command) -> Self {
        Op { name: command.name, fields: fields(command.signature), example: Example::Command(command) }
    }
    fn required(&self) -> impl Iterator<Item = &(&'static str, &'static str, bool)> {
        self.fields.iter().filter(|f| f.2)
    }
    fn has(&self, name: &str) -> bool {
        self.fields.iter().any(|f| f.0 == name)
    }
    fn shape(&self) -> Value {
        let mut out = Map::new();
        for (name, kind, required) in &self.fields {
            out.insert(format!("{name}{}", if *required { "" } else { "?" }), json!(kind));
        }
        Value::Object(out)
    }
    pub fn example(&self) -> Value {
        let body = match &self.example {
            Example::Text(text) => serde_json::from_str(text).expect("an operation example is JSON"),
            Example::Command(c) => c.example(),
        };
        let mut out = json!({"op":self.name});
        for (k, v) in body.as_object().into_iter().flatten() {
            if !matches!(k.as_str(), "base" | "session" | "requestKey" | "dryRun") {
                out[k] = v.clone();
            }
        }
        out
    }
    pub fn describe(&self) -> Value {
        json!({"op":self.name,"fields":self.shape(),"example":self.example()})
    }
}
fn fields(signature: &'static str) -> Vec<(&'static str, &'static str, bool)> {
    signature
        .split_whitespace()
        .map(|f| {
            let (name, kind) = f.split_once(':').unwrap_or((f, "string"));
            (name.trim_end_matches('?'), kind, !name.ends_with('?'))
        })
        .filter(|f| f.0 != "base")
        .collect()
}
/// An operation of the engine or of a plugin.
pub fn get(name: &str) -> Option<Op> {
    if let Some(&name) = OPS.iter().find(|o| **o == name) {
        if let Some((_, signature, example)) = PLAIN.iter().find(|p| p.0 == name) {
            return Some(Op { name, fields: fields(signature), example: Example::Text(example) });
        }
        return COMMANDS.iter().find(|c| c.name == name).cloned().map(Op::new);
    }
    let plugins = crate::plugin::global_author_registry();
    plugins.command(name).filter(|_| plugins.commands().patches(name)).map(|c| Op::new(c.as_command()))
}
pub fn describe() -> Value {
    all_ops().into_iter().filter_map(get).map(|o| o.describe()).collect()
}
/// `id` and `entity` name the same thing wherever an operation takes only one
/// of them, so either word is accepted there.
pub fn check(op: &Value) -> Result<Cow<'_, Value>> {
    let Some(known) = op["op"].as_str().and_then(get) else { return Ok(Cow::Borrowed(op)) };
    let mut op = Cow::Borrowed(op);
    for (word, other) in [("entity", "id"), ("id", "entity")] {
        if !known.has(word) || known.has(other) || op.get(other).is_none() {
            continue;
        }
        let map = op.to_mut().as_object_mut().unwrap();
        let value = map.remove(other).unwrap();
        let old = map.insert(word.into(), value.clone());
        ensure!(old.is_none_or(|v| v == value), "{word} and {other} name different things, give only {word}");
    }
    // Only a value may be null on purpose.
    let missing = known
        .required()
        .filter(|(name, kind, _)| op.get(name).is_none_or(|v| v.is_null() && *kind != "any"))
        .map(|(name, kind, _)| format!("{name} ({kind})"))
        .collect::<Vec<_>>();
    if !missing.is_empty() {
        let extra = op
            .as_object()
            .into_iter()
            .flat_map(Map::keys)
            .filter(|k| *k != "op" && !known.has(k))
            .cloned()
            .collect::<Vec<_>>();
        let extra = match extra.is_empty() {
            true => String::new(),
            false => format!(". It does not take {}", extra.join(", ")),
        };
        anyhow::bail!("{} needs {}{extra}", known.name, missing.join(", "));
    }
    Ok(op)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{error::message, project, service::Service};
    use std::collections::BTreeMap;

    fn blank(name: &str) -> (std::path::PathBuf, Service, String, String) {
        let root = std::env::temp_dir().join(format!("pe-ops-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let root = project::canonical(root).unwrap();
        let mut service = Service::local();
        service.state = root.join("state");
        let path = root.join("game");
        service.call("project.create", json!({"path":path,"template":"blank","id":"ops","key":"new"})).unwrap();
        let opened = service.call("session.open", json!({"project":path,"key":"open"})).unwrap();
        let text = |k: &str| opened[k].as_str().unwrap().to_owned();
        let (session, head) = (text("session"), text("revision"));
        (root, service, session, head)
    }
    #[test]
    fn every_operation_is_described_and_its_example_runs() {
        assert!(OPS.iter().all(|o| get(o).is_some()), "every operation needs its fields listed");
        // What an example edits has to be there first.
        let before: BTreeMap<&str, &[&str]> = BTreeMap::from([
            ("remove", &["create"][..]),
            ("duplicate", &["create"]),
            ("rename", &["create"]),
            ("tags", &["create"]),
            ("set", &["create"]),
            ("component.set", &["create"]),
            ("component.remove", &["create"]),
            ("route.remove", &["route.set"]),
            ("prefab.instantiate", &["prefab.define"]),
            ("prefab.pool", &["prefab.define"]),
            ("prefab.remove", &["prefab.define"]),
            ("prefab.detach", &["prefab.define", "prefab.instantiate"]),
            ("scatter", &["prefab.define"]),
            ("level.set", &["level.configure"]),
            ("level.remove", &["level.configure", "level.set"]),
            ("level.clear", &["level.configure"]),
            ("audio.remove", &["audio.set"]),
            ("animation.remove", &["animation.set"]),
            ("material.instance", &["material.set"]),
            ("material.remove", &["material.set", "material.instance"]),
        ]);
        let (root, service, session, head) = blank("examples");
        let described = service.call("describe", json!({"name":"scene.patch"})).unwrap();
        let rows = described["operations"].as_array().unwrap();
        let mut failed = vec![];
        for row in rows {
            let name = row["op"].as_str().unwrap();
            assert!(row["fields"].is_object() && row["example"]["op"] == name, "{row}");
            let mut ops = before
                .get(name)
                .into_iter()
                .flat_map(|names| names.iter())
                .map(|n| get(n).unwrap().example())
                .collect::<Vec<_>>();
            // What only a larger project has. The example has to get as far as
            // looking for it.
            let absent = match name {
                "asset.remove" => "unknown asset",
                _ => "",
            };
            if name == "script.remove" {
                ops.push(json!({"op":"script.set","id":"rules","source":"return {}"}));
            }
            if name == "reparent" {
                ops.push(get("create").unwrap().example());
                ops.push(json!({"op":"create","entity":"desk"}));
            }
            ops.push(row["example"].clone());
            let out = service.call("scene.plan", json!({"session":session,"base":head,"ops":ops}));
            match out.map_err(|e| message("scene.plan", &e).to_string()) {
                Ok(_) if absent.is_empty() => {}
                Err(e) if !absent.is_empty() && e.contains(absent) => {}
                out => failed.push(format!("{name}: {out:?}")),
            }
        }
        std::fs::remove_dir_all(root).unwrap();
        assert!(failed.is_empty(), "{}", failed.join("\n"));
    }
    #[test]
    fn either_word_names_the_entity_and_all_that_is_missing_is_named_at_once() {
        let (root, service, session, head) = blank("words");
        let plan = |ops: Value| {
            service
                .call("scene.plan", json!({"session":session,"base":head,"ops":ops}))
                .map_err(|e| message("scene.plan", &e))
        };
        plan(json!([
            {"op":"create","entity":"lamp"},
            {"op":"component.set","id":"lamp","component":"Light","value":{"color":"#ffffff","radius":4,"lumens":80}},
            {"op":"script.set","entity":"rules","source":"return {step(){return {}}}"},
            {"op":"duplicate","entity":"lamp","id":"lamp-2"},
            {"op":"remove","id":"lamp"}
        ]))
        .unwrap();
        let bad = plan(json!([{"op":"component.set","name":"lamp"}])).unwrap_err();
        let text = bad.to_string();
        for part in ["entity (string)", "component (string)", "value (any)", "does not take name"] {
            assert!(text.contains(part), "{text}");
        }
        assert_eq!(bad["example"]["op"], "component.set");
        let bad = plan(json!([{"op":"create","id":"a","entity":"b"}])).unwrap_err();
        assert!(bad.to_string().contains("name different things"), "{bad}");
        let bad = service.call("terrain.configure", json!({"key":"k"})).unwrap_err();
        let bad = message("terrain.configure", &bad);
        assert_eq!(bad["missing"], json!({"base":"string","value":"object","session":"string"}));
        // Commands without a session or a key accept both all the same.
        service.call("schema.describe", json!({"name":"Light","session":session,"key":"k"})).unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }
    /// What `schema.describe` tells of the ground is what an edit takes.
    #[test]
    fn the_ground_is_described_field_by_field_and_takes_what_the_description_says() {
        let ground = crate::reference::component("terrain").unwrap();
        let known: std::collections::BTreeSet<&String> = ground["schema"]["properties"].as_object().unwrap().keys().collect();
        let all = serde_json::to_value(world::Terrain::default()).unwrap();
        assert!(all.as_object().unwrap().keys().all(|k| known.contains(k)), "{known:?}");
        let t: world::Terrain = serde_json::from_value(json!({
            "form":"hills","paths":ground["example"]["value"],"brushes":[{"center":[1,2],"radius":3,"core":0.5,"add":1,"level":null}],
            "field":{"origin":[0,0],"spacing":1,"columns":2,"rows":2,"cm":[0,1,2,3]}
        })).unwrap();
        t.validate().unwrap();
        // Each limit that it names is the one that counts.
        for (name, field) in ground["schema"]["properties"].as_object().unwrap() {
            for (end, by) in [("minimum", -1.), ("maximum", 1.)] {
                let Some(x) = field[end].as_f64().filter(|_| name != "seed") else { continue };
                let with = |x: f64| -> world::Terrain {
                    let mut v = serde_json::to_value(&t).unwrap();
                    v[name] = json!(x);
                    serde_json::from_value(v).unwrap()
                };
                assert!(with(x).validate().is_ok() && with(x + by * 0.01 * x.abs().max(1.)).validate().is_err(), "{name} {end}");
            }
        }
        let one = crate::reference::component("terrain.paths").unwrap();
        assert_eq!(one["schema"]["items"]["required"], json!(["points", "width"]));
        assert!(crate::reference::component("terrain.path").unwrap_err().to_string().contains("terrain.paths"));
    }
}
