//! The scripts that move what physics does not: parts between their two ends,
//! and joints that follow others. Each has a binding that tells it about this
//! model.
use super::draft::Draft;
use crate::drive::garage::{lay, marked, pristine};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use world::{Driver, Project};

/// The script, the behavior and the binding share one name.
struct Mover {
    name: &'static str,
    script: &'static str,
    /// What a model has that needs it.
    what: &'static str,
    behavior: fn(u32) -> Value,
    /// The numbers of one model, or none for a model that needs none.
    params: fn(&Draft) -> Option<Value>,
    /// The bodies that wake it and those that it moves itself.
    ends: fn(&Draft, &Value) -> [Vec<Value>; 2],
}
const MOVERS: [Mover; 2] = [
    // First, so that a part that reaches sees where its ends go.
    Mover { name: "linkage", script: include_str!("linkage.psy"), what: "joints that follow others", behavior: follows, params: rows, ends: jointed },
    Mover { name: "reach", script: include_str!("reach.psy"), what: "parts that reach between two others", behavior, params, ends: reached },
];

/// Steps for one call, which is for up to 128 models. Three such calls fit in a
/// tick next to the game's own scripts, whatever limits the game has.
const STEPS: u32 = 1_000_000;

fn behavior(steps: u32) -> Value {
    let (text, number, place) = (json!({"type":"string"}), json!({"type":"number"}), json!({"type":"vec3"}));
    let list = |of: &Value| json!({"type":"array","items":of});
    let link = json!({"type":"object","properties":{"near":text,"from":place,"far":text,"at":place,"way":place,"length":number,"pitch":number,"holds":{"type":"boolean"},"pieces":list(&text)}});
    let body = json!({"type":"object","properties":{"id":text,"on":text}});
    json!({"script":"reach","batch":true,"budget":steps,"hooks":["onBatch","onTimer"],"read":["Transform","Body"],"write":["Transform"],
        "params":{"type":"object","properties":{"links":list(&link),"bodies":list(&body)},"required":["links","bodies"]},
        "state":{"type":"object","properties":{"ways":list(&place),"rest":list(&list(&number)),"tick":number}}})
}

fn follows(steps: u32) -> Value {
    let (text, number, flag) = (json!({"type":"string"}), json!({"type":"number"}), json!({"type":"boolean"}));
    let list = |of: &Value| json!({"type":"array","items":of});
    let joint = json!({"joint":text,"travel":flag,"climb":number,"middle":number});
    let with = |more: Value| {
        let mut all = joint.clone();
        lay(&mut all, &more);
        json!({"type":"object","properties":all})
    };
    let head = with(json!({"stops":list(&number)}));
    let row = with(json!({"head":number,"after":number,"times":number,"points":list(&list(&number)),"round":flag,"free":flag}));
    json!({"script":"linkage","batch":true,"budget":steps,"hooks":["onBatch","onTimer"],"read":["Body"],"write":["Body"],
        "params":{"type":"object","properties":{"heads":list(&head),"rows":list(&row)},"required":["heads","rows"]},
        "state":{"type":"object","properties":{"heads":list(&number),"own":list(&number),"rates":list(&number),"tick":number}}})
}
fn rows(new: &Draft) -> Option<Value> {
    (!new.follows.is_empty()).then(|| json!({"heads":new.heads,"rows":new.follows}))
}
fn jointed(_: &Draft, params: &Value) -> [Vec<Value>; 2] {
    // A joint has the name of the body that it moves.
    let all = ["heads", "rows"].map(|k| params[k].as_array().into_iter().flatten().map(|j| j["joint"].clone()).collect::<Vec<_>>());
    [all.concat(), all[1].clone()]
}
fn reached(new: &Draft, params: &Value) -> [Vec<Value>; 2] {
    let moved = new.made.iter().filter(|m| m.link.is_some()).map(|m| json!(m.key)).collect();
    [params["bodies"].as_array().into_iter().flatten().map(|b| b["id"].clone()).collect(), moved]
}

/// The numbers of one model.
fn params(new: &Draft) -> Option<Value> {
    if new.links.is_empty() {
        return None;
    }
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
    Some(json!({"links":links,"bodies":bodies}))
}

pub(super) fn link(p: &Project, name: &str, new: &Draft, play: &mut Value, ops: &mut Vec<Value>, notices: &mut Vec<String>) -> Result<()> {
    MOVERS.iter().try_for_each(|m| bind(m, p, name, new, play, ops, notices))
}
/// Bind the script to the body that stands for the model, or take it away from
/// a model that has nothing left to move.
fn bind(mover: &Mover, p: &Project, name: &str, new: &Draft, play: &mut Value, ops: &mut Vec<Value>, notices: &mut Vec<String>) -> Result<()> {
    let (id, params) = (mover.name, (mover.params)(new));
    let bodies = || new.made.iter().filter(|m| m.rides.is_none());
    let root = bodies().find(|m| m.key == name).or_else(|| bodies().next()).map(|m| m.key.as_str());
    let root = root.filter(|_| params.is_some());
    for m in &new.made {
        let had = p.by_id(&m.key).and_then(|e| e.components.driver.as_ref());
        if root != Some(m.key.as_str()) && had.is_none_or(|d| !d.bindings.contains_key(id)) {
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
            let was = driver["bindings"][id].take();
            let mut binding = if was.is_object() { was } else { json!({"module":id}) };
            binding["params"] = json!(params);
            binding["state"] = json!({});
            let [watch, controls] = (mover.ends)(new, &binding["params"]);
            (binding["watch"], binding["controls"]) = (json!(watch), json!(controls));
            driver["bindings"][id] = binding;
        } else if let Some(b) = driver["bindings"].as_object_mut() {
            b.remove(id);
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
    match p.scripts.get(id) {
        Some(text) if pristine(text) => {
            if *text != marked(mover.script) {
                ops.push(json!({"op":"script.set","id":id,"source":marked(mover.script)}));
            }
        }
        Some(_) => {
            ensure!(play["sdk"]["behaviors"][id]["script"] == id, "the project has its own script `{id}`, and a model with {} needs that name. Rename the script", mover.what);
            notices.push(format!("`{id}` was edited, so it stays as it is."));
        }
        None => ops.push(json!({"op":"script.set","id":id,"source":marked(mover.script)})),
    }
    if !play["sdk"].is_object() {
        play["sdk"] = json!({"version":1});
    }
    lay(&mut play["sdk"], &json!({"sceneGraph":true,"behaviors":{id:(mover.behavior)(STEPS.saturating_mul(p.budgets().simulation.vm_scale()))}}));
    Ok(())
}
/// Before a merge: what a build wrote and the script's memory say nothing.
pub fn level(side: &mut Driver, base: &Driver) {
    for m in &MOVERS {
        if let (Some(a), Some(b)) = (side.bindings.get_mut(m.name), base.bindings.get(m.name)) {
            (a.state, a.params, a.controls, a.watch) = (b.state.clone(), b.params.clone(), b.controls.clone(), b.watch.clone());
        }
    }
}
