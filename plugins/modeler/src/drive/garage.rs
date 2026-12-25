//! Everything a scene needs so that a placed car can be driven: a behavior on
//! the body, its keys and a camera. Placing again refreshes what the model
//! decides and keeps what someone wrote.
use super::{BOUNCE, BOUNCES, Car};
use crate::graft::unknown;
use crate::place::{alike, keep, tell};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use world::{Driver, Entity, Project};

/// The script, the behavior, the library and the binding share one name.
const NAME: &str = "vehicle";
const SCRIPT: &str = include_str!("vehicle.psy");
const CAMERA: &str = include_str!("camera.psy");
/// The script of a game that has no rules yet.
const EMPTY: &str = include_str!("../../../../examples/programs/default.psy");
/// The plugin that has the springs, tires, brakes and motor.
const PLUGIN: &str = "vehicles";
const MARK: &str = "// Made by model.build, which updates this file until you change it. ";

/// A component of the plugin and its value.
type Part = (&'static str, Value);

pub struct Parked {
    pub ops: Vec<Value>,
    pub notices: Vec<String>,
    /// The game script is ours, with the rules it was given.
    pub rules: bool,
    /// The player drives this one.
    pub player: bool,
    /// For the answer: what drives it.
    pub told: Value,
}

pub fn drives(e: &Entity) -> bool {
    e.components.driver.as_ref().is_some_and(|d| d.bindings.get(NAME).is_some_and(|b| b.module == NAME))
}

/// How often the car bounces in a second: in its `tune`, as somebody wants it,
/// or in `car`, as it was made.
pub fn bounce(e: &Entity, whose: &str) -> Option<f64> {
    e.components.driver.as_ref()?.bindings.get(NAME)?.params[whose]["bounce"].as_f64()
}
/// What `place.drive` says beyond true.
pub fn tune(drive: Option<&Value>) -> Result<serde_json::Map<String, Value>> {
    const FIELDS: &[&str] = &["power", "brakes", "steering", "top", "bounce", "player"];
    let Some(all) = drive.and_then(Value::as_object) else { return Ok(Default::default()) };
    if let Some(k) = all.keys().find(|k| !FIELDS.contains(&k.as_str())) {
        return Err(crate::explain(unknown("drive_field", k, FIELDS)));
    }
    Ok(all.clone())
}

fn seal(text: &str) -> String {
    world::fingerprint(&text.trim())[..12].to_owned()
}
/// A script that says whether anyone has changed it since.
pub fn marked(text: &str) -> String {
    format!("{MARK}[{}]\n{text}", seal(text))
}
/// Made here, and nobody has touched it.
pub fn pristine(text: &str) -> bool {
    text.trim_start().strip_prefix(MARK).and_then(|t| t.split_once('\n')).is_some_and(|(seal_, rest)| seal_.trim() == format!("[{}]", seal(rest)))
}

/// Set the parts of `to` that `from` has and leave the others.
pub fn lay(to: &mut Value, from: &Value) {
    match (to, from) {
        (Value::Object(to), Value::Object(from)) => {
            for (k, v) in from {
                lay(to.entry(k.clone()).or_insert(Value::Null), v);
            }
        }
        (Value::Array(to), Value::Array(from)) => {
            for v in from {
                if !to.contains(v) {
                    to.push(v.clone());
                }
            }
        }
        (to, from) => *to = from.clone(),
    }
}
fn list(of: Value) -> Value {
    json!({"type":"array","items":of})
}
fn object(fields: Value) -> Value {
    json!({"type":"object","properties":fields})
}
fn behavior() -> Value {
    let (text, number, place) = (json!({"type":"string"}), json!({"type":"number"}), json!({"type":"vec3"}));
    let wheel = object(json!({"id":text,"hub":text,"at":place,"pivot":place,"axle":place,"stand":number}));
    let car = object(json!({"size":place,"lock":number,"base":number,"bend":number,"bounce":number,"wheels":list(wheel),
        "doors":list(object(json!({"id":text,"way":number,"torque":number}))),
        "helm":object(json!({"id":text,"at":place,"axis":place,"turn":number}))}));
    let share = |most: f64| json!({"type":"number","minimum":0,"maximum":most,"default":1});
    // The highest speed is in metres per second.
    let tune = json!({"type":"object","default":{},"properties":{"power":share(2.),"brakes":share(2.),"steering":share(1.),"top":{"type":"number","minimum":1,"default":40},
        "bounce":{"type":"number","minimum":BOUNCES[0],"maximum":BOUNCES[1],"default":BOUNCE},
        "player":{"type":"boolean","default":true}}});
    json!({"script":NAME,"read":["Transform","Body"],"write":["Transform","Body"],"plugins":[PLUGIN],
        "params":{"type":"object","properties":{"car":car,"tune":tune},"required":["car"]},
        "state":object(json!({"open":{"type":"boolean"},"spot":list(number)}))})
}
/// The plugin's part of the entity `e`, as `keep` has it: what the model
/// decides, unless somebody set another value. `before` are earlier drafts.
fn fit(e: Option<&Entity>, car: &Car, before: &[&[Part]], notices: &mut Vec<String>) -> Value {
    let mut data = e.map_or_else(|| json!({}), |e| json!(e.components.plugin_data));
    for (key, value) in &car.parts {
        if !data[key].is_object() {
            data[key] = value.clone();
            if key.ends_with(".Vehicle") {
                // Nothing holds a car that no script drives but its handbrake.
                data[key]["controls"] = json!([0, 0, 0, 1]);
            }
            continue;
        }
        let mut wanted = data[key].clone();
        for (field, v) in value.as_object().into_iter().flatten() {
            wanted[field] = v.clone();
        }
        // What the model has no say in is the same in every draft.
        let olds: Vec<Value> = drafts(before, key).map(|old| {
            let mut all = data[key].clone();
            for (field, v) in old.as_object().into_iter().flatten() {
                all[field] = v.clone();
            }
            all
        }).collect();
        if olds.is_empty() {
            data[key] = wanted;
            continue;
        }
        let mut kept = vec![];
        data[key] = keep(&data[key], &olds.iter().collect::<Vec<_>>(), &wanted, &mut kept);
        notices.extend(tell(&e.map_or_else(String::new, |e| format!("{}` in `{key}", e.id)), &kept, value));
    }
    data
}
fn drafts<'a>(before: &'a [&'a [Part]], key: &'a str) -> impl Iterator<Item = &'a Value> {
    before.iter().flat_map(|c| c.iter()).filter(move |(k, _)| *k == key).map(|(_, v)| v)
}

/// Give the game an action, on the first of `keys` that is free.
fn action(controls: &mut Value, id: &str, label: &str, keys: &[&str], button: usize) -> Option<String> {
    if !controls["actions"].is_array() {
        controls["actions"] = json!([]);
    }
    let used = controls.to_string();
    let actions = controls["actions"].as_array_mut()?;
    if let Some(a) = actions.iter().find(|a| a["id"] == id) {
        return a["key"].as_str().map(str::to_owned);
    }
    let key = keys.iter().find(|k| !used.contains(&format!("\"{k}\"")))?;
    actions.push(json!({"id":id,"label":label,"key":key}));
    if !used.contains(&format!("\"button\":{button}")) {
        actions.last_mut()?["button"] = json!(button);
    }
    Some((*key).to_owned())
}

/// Rules for a game that has none yet: a camera that follows this car.
pub fn camera(name: &str, car: &Value) -> String {
    CAMERA.replace("CAR_ID", name).replace("CAR_SIZE", &car["size"].to_string())
}
/// `car` is what `drive::table` made, and `wanted` goes into the game script if
/// nobody wrote one. `play` becomes the game's new settings.
pub fn park(p: &Project, name: &str, car: Car, tune: &serde_json::Map<String, Value>, before: &[&[Part]], wanted: &str, play: &mut Value) -> Result<Parked> {
    let (mut ops, mut notices) = (vec![], vec![]);
    let mut plugins = json!(p.game.plugin_configs);
    let off = plugins[PLUGIN] == json!(false) || plugins[PLUGIN]["enabled"] == json!(false);
    ensure!(!off, "the plugin `{PLUGIN}` is turned off in `game.pluginConfigs`, and a model that drives needs it. Turn it on");
    if plugins[PLUGIN].is_null() {
        plugins[PLUGIN] = json!({});
        ops.push(json!({"op":"game.set","field":"pluginConfigs","value":plugins}));
    }
    let known = play["sdk"]["behaviors"][NAME]["script"] == NAME;
    match p.scripts.get(NAME) {
        Some(text) if pristine(text) => {
            if *text != marked(SCRIPT) {
                ops.push(json!({"op":"script.set","id":NAME,"source":marked(SCRIPT)}));
            }
        }
        Some(_) => {
            ensure!(known, "the project has its own script `{NAME}`, and a model that drives needs that name. Rename the script");
            notices.push(format!("`{NAME}` was edited, so it stays as it is."));
        }
        None => ops.push(json!({"op":"script.set","id":NAME,"source":marked(SCRIPT)})),
    }
    if !play["sdk"].is_object() {
        play["sdk"] = json!({"version":1});
    }
    lay(&mut play["sdk"], &json!({"sceneGraph":true,"libraries":{NAME:NAME},"behaviors":{NAME:behavior()}}));

    // The first car is the player's. The others stand until a script or an
    // edit of `tune` changes that.
    let own = p.by_id(name).and_then(|e| e.components.driver.as_ref());
    let taken = p.scene.entities.iter().find(|e| e.id != name && drives(e) && e.components.driver.as_ref().is_some_and(|d| d.bindings[NAME].params["tune"]["player"] != json!(false)));
    let mut driver = own.map(serde_json::to_value).transpose()?.unwrap_or_else(|| json!({}));
    let mut binding = driver["bindings"][NAME].take();
    if !binding.is_object() {
        binding = json!({"module":NAME,"params":{"tune":{"player":taken.is_none()}}});
        if let Some(other) = taken {
            notices.push(format!("The player drives `{}`, so `{name}` is parked. To swap, set `player` in `tune` of their `{NAME}` bindings.", other.id));
        }
    }
    for (k, v) in tune {
        binding["params"]["tune"][k] = v.clone();
    }
    let size = car.script["size"].to_string();
    let opens = car.script["doors"].as_array().is_some_and(|d| !d.is_empty());
    let data = fit(p.by_id(name), &car, before, &mut notices);
    ops.push(json!({"op":"component.set","entity":name,"component":"PluginData","value":data}));
    let player = binding["params"]["tune"]["player"] != json!(false);
    binding["params"]["car"] = car.script;
    // Half a tick of an older car would not fit the new one.
    binding["state"] = json!({});
    driver["bindings"][NAME] = binding;
    ops.push(json!({"op":"component.set","entity":name,"component":"Driver","value":driver}));

    let mut controls = play["controls"].take();
    if !controls.is_object() {
        controls = json!({});
    }
    if controls["move"] == json!(false) {
        controls["move"] = json!(true);
    }
    let brake = action(&mut controls, "brake", "Brake", &["Space", "KeyB", "KeyX"], 0);
    let doors = opens.then(|| action(&mut controls, "doors", "Doors", &["KeyF", "KeyG", "KeyO"], 3));
    play["controls"] = controls;

    let rules = p.scripts.get(&p.game.rules).map_or("", String::as_str);
    let camera = format!("camera: useLibrary(\"{NAME}\").follow(f, \"{name}\", f.state.chase ??= {{}}, {{ size: {size} }})");
    let ours = pristine(rules);
    let mut written = false;
    let follows = if ours || rules.trim().is_empty() || rules.trim() == EMPTY.trim() {
        // One that follows another car goes on.
        if !(ours && taken.is_some()) {
            written = true;
            let text = marked(wanted);
            if text != rules {
                ops.push(json!({"op":"script.set","id":p.game.rules,"source":text}));
            }
        }
        true
    } else {
        rules.contains(".follow(")
    };
    if !follows {
        notices.push(format!("The script `{}` has its own rules, so the camera is yours to set. For one that follows, return `{camera}` from its step.", p.game.rules));
    }
    let mut keys = json!({"drive":"moveY","steer":"moveX","brake":brake});
    if let Some(doors) = doors {
        keys["doors"] = json!(doors);
    }
    let told = json!({"keys":keys,"script":NAME,"camera":follows,
        "tune":format!("`tune` in the params of the `{NAME}` binding of `{name}`: power, brakes, steering, top, bounce, player")});
    Ok(Parked { ops, notices, rules: written, player, told })
}
/// Before a merge: the numbers of a build and the script's memory say nothing.
pub fn level(side: &mut Driver, base: &Driver) {
    if let (Some(a), Some(b)) = (side.bindings.get_mut(NAME), base.bindings.get(NAME)) {
        a.state = b.state.clone();
        if let Some(car) = a.params.get_mut("car") {
            *car = b.params["car"].clone();
        }
    }
}
/// The settings that somebody gave a car, which go when it stops being one.
fn tuning(e: &Entity, before: &[&[Part]]) -> Vec<String> {
    let mut out = vec![];
    let binding = e.components.driver.as_ref().and_then(|d| d.bindings.get(NAME)).map(|b| json!(b.params["tune"]));
    for (k, v) in binding.as_ref().and_then(Value::as_object).into_iter().flatten().filter(|(k, _)| *k != "player") {
        out.push(format!("tune.{k} {v}"));
    }
    for (key, data) in &e.components.plugin_data {
        let ours = |field: &str, v: &Value| field == "controls" || drafts(before, key).any(|d| d.get(field).is_some_and(|d| alike(d, v)));
        for (field, v) in data.as_object().into_iter().flatten().filter(|(k, v)| key.starts_with(&format!("{PLUGIN}.")) && !ours(k, v)) {
            let text = v.to_string();
            out.push(if text.len() <= 48 { format!("{field} {text}") } else { field.clone() });
        }
    }
    out
}
/// Take the driving off a model that is placed as a plain thing again. Tells
/// what was tuned and is lost with it.
pub fn leave(e: &Entity, before: &[&[Part]]) -> (Vec<Value>, Option<String>) {
    let Some(driver) = e.components.driver.as_ref().filter(|_| drives(e)) else { return (vec![], None) };
    let lost = tuning(e, before);
    let lost = (!lost.is_empty()).then(|| format!("`{}` no longer drives, so its settings went: {}. Set them again if it should drive later.", e.id, lost.join(", ")));
    let mut ops = vec![];
    let mut data = json!(e.components.plugin_data);
    if let Some(data) = data.as_object_mut() {
        data.retain(|k, _| !k.starts_with(&format!("{PLUGIN}.")));
        if data.len() < e.components.plugin_data.len() {
            ops.push(if data.is_empty() {
                json!({"op":"component.remove","entity":e.id,"component":"PluginData"})
            } else {
                json!({"op":"component.set","entity":e.id,"component":"PluginData","value":data})
            });
        }
    }
    let mut driver = json!(driver);
    if let Some(bindings) = driver["bindings"].as_object_mut() {
        bindings.remove(NAME);
    }
    let rest = driver["bindings"].as_object().is_some_and(|b| !b.is_empty()) || driver["components"].as_object().is_some_and(|c| !c.is_empty()) || !driver["data"].is_null();
    ops.push(if rest {
        json!({"op":"component.set","entity":e.id,"component":"Driver","value":driver})
    } else {
        json!({"op":"component.remove","entity":e.id,"component":"Driver"})
    });
    (ops, lost)
}
