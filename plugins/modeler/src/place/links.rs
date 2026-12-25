//! The script that moves parts between their two ends, and the binding that
//! tells it about this model.
use super::draft::Draft;
use crate::drive::garage::{lay, marked, pristine};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use world::{Driver, Project};

/// The script, the behavior and the binding share one name.
const NAME: &str = "reach";
const SCRIPT: &str = include_str!("reach.psy");

/// Steps for one call, which is for up to 128 models. Three such calls fit in a
/// tick next to the game's own scripts, whatever limits the game has.
const STEPS: u32 = 1_000_000;

fn behavior(steps: u32) -> Value {
    let (text, number, place) = (json!({"type":"string"}), json!({"type":"number"}), json!({"type":"vec3"}));
    let list = |of: &Value| json!({"type":"array","items":of});
    let link = json!({"type":"object","properties":{"near":text,"from":place,"far":text,"at":place,"way":place,"length":number,"pitch":number,"holds":{"type":"boolean"},"pieces":list(&text)}});
    let body = json!({"type":"object","properties":{"id":text,"on":text}});
    json!({"script":NAME,"batch":true,"budget":steps,"hooks":["onBatch","onTimer"],"read":["Transform","Body"],"write":["Transform"],
        "params":{"type":"object","properties":{"links":list(&link),"bodies":list(&body)},"required":["links","bodies"]},
        "state":{"type":"object","properties":{"ways":list(&place),"rest":list(&list(&number)),"tick":number}}})
}

/// The numbers of one model.
fn params(new: &Draft) -> Value {
    let mut links = new.links.clone();
    let ends: Vec<String> = links.iter().flat_map(|l| [&l["near"], &l["far"]]).filter_map(|v| v.as_str().map(str::to_owned)).collect();
    let mut bodies: Vec<Value> = vec![];
    let mut add = |row: Value| {
        if !bodies.contains(&row) {
            bodies.push(row);
        }
    };
    for m in &new.made {
        match &m.rides {
            _ if !ends.contains(&m.key) || m.link.is_some() => {}
            Some(on) => {
                add(json!({"id":on}));
                add(json!({"id":m.key,"on":on}));
            }
            None => add(json!({"id":m.key})),
        }
    }
    for l in &mut links {
        if ends.iter().any(|e| l["pieces"][0] == e.as_str()) {
            l["holds"] = json!(true);
        }
    }
    json!({"links":links,"bodies":bodies})
}

/// Bind the script to the body that stands for the model, or take it away from
/// a model that has nothing left to move.
pub(super) fn link(p: &Project, name: &str, new: &Draft, play: &mut Value, ops: &mut Vec<Value>, notices: &mut Vec<String>) -> Result<()> {
    let bodies = || new.made.iter().filter(|m| m.rides.is_none());
    let root = bodies().find(|m| m.key == name).or_else(|| bodies().next()).map(|m| m.key.as_str());
    let root = root.filter(|_| !new.links.is_empty());
    for m in &new.made {
        let had = p.by_id(&m.key).and_then(|e| e.components.driver.as_ref());
        if root != Some(m.key.as_str()) && had.is_none_or(|d| !d.bindings.contains_key(NAME)) {
            continue;
        }
        // A car's own binding may have been written just before.
        let set = ops.iter().rposition(|o| o["entity"] == m.key && o["component"] == "Driver" && o["op"] != "create");
        let mut driver = match set.map(|k| ops.remove(k)) {
            Some(o) if o["op"] == "component.set" => o["value"].clone(),
            Some(_) => json!({}),
            None => had.map(serde_json::to_value).transpose()?.unwrap_or_else(|| json!({})),
        };
        if root == Some(m.key.as_str()) {
            let was = driver["bindings"][NAME].take();
            let mut binding = if was.is_object() { was } else { json!({"module":NAME}) };
            binding["params"] = params(new);
            binding["state"] = json!({});
            binding["controls"] = new.made.iter().filter(|m| m.link.is_some()).map(|m| json!(m.key)).collect();
            binding["watch"] = binding["params"]["bodies"].as_array().into_iter().flatten().map(|b| b["id"].clone()).collect();
            driver["bindings"][NAME] = binding;
        } else if let Some(b) = driver["bindings"].as_object_mut() {
            b.remove(NAME);
        }
        let empty = m.rides.is_none() && serde_json::from_value::<Driver>(driver.clone())? == Driver::default();
        ops.push(if !empty {
            json!({"op":"component.set","entity":m.key,"component":"Driver","value":driver})
        } else if had.is_some() {
            json!({"op":"component.remove","entity":m.key,"component":"Driver"})
        } else {
            continue;
        });
    }
    if root.is_none() {
        return Ok(());
    }
    match p.scripts.get(NAME) {
        Some(text) if pristine(text) => {
            if *text != marked(SCRIPT) {
                ops.push(json!({"op":"script.set","id":NAME,"source":marked(SCRIPT)}));
            }
        }
        Some(_) => {
            ensure!(play["sdk"]["behaviors"][NAME]["script"] == NAME, "the project has its own script `{NAME}`, and a model with parts that reach between two others needs that name. Rename the script");
            notices.push(format!("`{NAME}` was edited, so it stays as it is."));
        }
        None => ops.push(json!({"op":"script.set","id":NAME,"source":marked(SCRIPT)})),
    }
    if !play["sdk"].is_object() {
        play["sdk"] = json!({"version":1});
    }
    lay(&mut play["sdk"], &json!({"sceneGraph":true,"behaviors":{NAME:behavior(STEPS.saturating_mul(p.budgets().simulation.vm_scale()))}}));
    Ok(())
}
/// Before a merge: what a build wrote and the script's memory say nothing.
pub fn level(side: &mut Driver, base: &Driver) {
    if let (Some(a), Some(b)) = (side.bindings.get_mut(NAME), base.bindings.get(NAME)) {
        (a.state, a.params, a.controls, a.watch) = (b.state.clone(), b.params.clone(), b.controls.clone(), b.watch.clone());
    }
}
