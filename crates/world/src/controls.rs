//! Portable control bindings. Physical device names stop at this boundary.
//! Authoring queries and the player compile the same map and remap proposal.
use crate::Result;
use serde_json::{Value, json};
use std::collections::BTreeMap as Map;
mod chord;
pub use chord::{Chord, Modifiers};

fn codes(v: &Value) -> Result<Vec<Chord>> {
    let list = match v {
        Value::Null => return Ok(vec![]),
        Value::String(_) => std::slice::from_ref(v),
        Value::Array(a) if a.len() <= 8 => a.as_slice(),
        _ => return Err("expected a key code or up to eight aliases".into()),
    };
    let mut keys = Vec::new();
    for item in list {
        let code = Chord::parse(item.as_str().ok_or("expected a key code")?)?;
        if !keys.contains(&code) {
            keys.push(code);
        }
    }
    Ok(keys)
}
fn number(source: &Value, name: &str, min: f64, max: f64, default: f64) -> Result<f64> {
    match source.get(name) {
        Some(v) => v
            .as_f64()
            .filter(|n| (min..=max).contains(n))
            .ok_or_else(|| format!("{name} must be in {min}..{max}")),
        None => Ok(default),
    }
}
fn items<'a>(source: &'a Value, name: &str, limit: usize) -> Result<&'a [Value]> {
    match source.get(name) {
        Some(Value::Array(a)) if a.len() <= limit => Ok(a.as_slice()),
        None => Ok(&[]),
        _ => Err(format!("controls.{name} expects up to {limit} entries")),
    }
}
pub fn source(p: &crate::Project) -> &Value {
    p.ui["presentation"]
        .get("controls")
        .or_else(|| p.game.play.as_ref().map(|p| &p.controls))
        .unwrap_or(&Value::Null)
}
/// Every field that `controls`, one of its `actions` and one of its `axes`
/// may have. `keys` is another word for `key`.
pub const FIELDS: &[&str] = &[
    "move", "look", "lookDelta", "cursor", "actions", "axes", "invertY", "deadzone", "moveDeadzone", "lookDeadzone",
    "sensitivity", "trigger", "players",
];
pub const ACTION: &[&str] = &["id", "label", "key", "keys", "button", "mouse", "touch"];
pub const AXIS: &[&str] = &["id", "label", "labels", "negative", "positive", "buttons", "touch"];
/// Check controls that somebody just wrote. A field nothing reads is named,
/// where `resolve` passes over it so that older games keep working.
pub fn check(source: &Value) -> Result<()> {
    let mut bad = vec![];
    let mut look = |v: &Value, place: String, known: &[&str]| {
        for k in v.as_object().into_iter().flat_map(|m| m.keys()).filter(|k| !known.contains(&k.as_str())) {
            bad.push(format!("{place}{k} is not read. {} are", known.join(", ")));
        }
    };
    look(source, "controls.".into(), FIELDS);
    for (list, known) in [("actions", ACTION), ("axes", AXIS)] {
        for (i, v) in source[list].as_array().into_iter().flatten().enumerate() {
            look(v, format!("controls.{list}[{i}]."), known);
        }
    }
    if bad.is_empty() { resolve(source, &Value::Null).map(|_| ()) } else { Err(bad.join(". ")) }
}
/// Each override replaces one direction. A string changes only the primary
/// key. A complete object can also clear a device or replace its aliases.
pub fn resolve(source: &Value, overrides: &Value) -> Result<Value> {
    if !source.is_null() && !source.is_object() {
        return Err("controls must be an object".into());
    }
    if !overrides.is_null() && !overrides.is_object() {
        return Err("remap must be an object indexed by binding reference".into());
    }
    let movement = source.is_object() && source["move"] != false;
    let look = source["look"] == true;
    let look_delta = match source.get("lookDelta") {
        None | Some(Value::Bool(false)) => false,
        Some(Value::Bool(true)) if look => true,
        Some(Value::Bool(true)) => return Err("controls.lookDelta requires look:true".into()),
        _ => return Err("controls.lookDelta expects a boolean".into()),
    };
    let look_preview = match source.get("lookPreview") {
        None | Some(Value::Bool(false)) => None,
        Some(Value::Bool(true)) if look_delta => Some(json!({
            "yawRad": 1.0,
            "pitchRad": 1.0,
            "maxPitchDeg": 89.0,
            "viewmodel": true,
        })),
        Some(Value::Object(map)) if look_delta => {
            for k in map.keys() {
                if !matches!(k.as_str(), "yawRad" | "pitchRad" | "maxPitchDeg" | "viewmodel") {
                    return Err(format!("unknown controls.lookPreview field {k}"));
                }
            }
            let yaw_rad = number(source.get("lookPreview").unwrap(), "yawRad", 0., 10., 1.)?;
            let pitch_rad = number(source.get("lookPreview").unwrap(), "pitchRad", 0., 10., 1.)?;
            let max_pitch_deg = number(source.get("lookPreview").unwrap(), "maxPitchDeg", 1., 89.9, 89.)?;
            let viewmodel = match map.get("viewmodel") {
                None => true,
                Some(Value::Bool(b)) => *b,
                Some(_) => return Err("controls.lookPreview.viewmodel expects a boolean".into()),
            };
            Some(json!({
                "yawRad": yaw_rad,
                "pitchRad": pitch_rad,
                "maxPitchDeg": max_pitch_deg,
                "viewmodel": viewmodel,
            }))
        }
        Some(Value::Bool(true) | Value::Object(_)) => {
            return Err("controls.lookPreview requires lookDelta:true".into());
        }
        Some(_) => return Err("controls.lookPreview expects a boolean or config object".into()),
    };
    let cursor = match source.get("cursor") {
        None => "visible",
        Some(Value::String(s)) if matches!(s.as_str(), "visible" | "hidden" | "captured") => {
            s.as_str()
        }
        _ => return Err("controls.cursor expects visible, hidden or captured".into()),
    };
    let mut claimed = Map::<String, String>::new();
    let mut rows = Vec::new();
    let mut add = |id: &str,
                   sign: i32,
                   label: &str,
                   keys: &Value,
                   button: &Value,
                   mouse: &Value,
                   axis: Option<u32>,
                   action: bool,
                   touch: bool|
     -> Result<()> {
        if !crate::valid_id(id) || label.len() > 128 {
            return Err(format!("invalid action ID or label {id}"));
        }
        if look_delta && matches!(id, "lookDX" | "lookDY") {
            return Err(format!("binding {id} is reserved by controls.lookDelta"));
        }
        let name = format!("{id}{}", if sign < 0 { "-" } else { "+" });
        if claimed.insert(format!("id:{name}"), name.clone()).is_some() {
            return Err(format!("duplicate binding {name}"));
        }
        let mut keys = codes(keys)?;
        let remap = &overrides[&name];
        let mut button = button;
        let mut mouse = mouse;
        if remap.is_string() {
            let key = codes(remap)?.remove(0);
            if !keys.is_empty() {
                keys.remove(0);
            }
            keys.retain(|k| k != &key);
            keys.insert(0, key);
        } else if let Some(obj) = remap.as_object() {
            if !obj
                .keys()
                .all(|k| matches!(k.as_str(), "keys" | "mouse" | "button"))
            {
                return Err(format!("unknown override on {name}"));
            }
            if let Some(v) = obj.get("keys") {
                keys = codes(v)?
            }
            button = obj.get("button").unwrap_or(button);
            mouse = obj.get("mouse").unwrap_or(mouse);
        } else if !remap.is_null() {
            return Err(format!("invalid remap for {name}"));
        }
        let mut slots = keys.iter().flat_map(Chord::slots).collect::<Vec<_>>();
        for (key, value, limit) in [("button", button, 31), ("mouse", mouse, 4)] {
            if value.is_null() {
                continue;
            }
            let n = value
                .as_u64()
                .filter(|v| *v <= limit)
                .ok_or_else(|| format!("invalid {key} for {name}"))?;
            slots.push(format!("{key} {n}"));
        }
        slots.sort();
        slots.dedup();
        for slot in slots {
            if let Some(old) = claimed.insert(slot.clone(), label.to_owned()) {
                return Err(format!("{slot} cannot be assigned to both {old} and {label}"));
            }
        }
        let keys = keys.iter().map(Chord::name).collect::<Vec<_>>();
        let mut row =
            json!({"id":id,"sign":sign,"ref":name,"label":label,"keys":keys,"touch":touch});
        if action {
            row["action"] = json!(true);
        }
        if let Some(axis) = axis {
            row["axis"] = json!(axis);
        }
        if !button.is_null() {
            row["button"] = button.clone();
        }
        if !mouse.is_null() {
            row["mouse"] = mouse.clone();
        }
        rows.push(row);
        Ok(())
    };
    if movement {
        for (id, sign, label, key, arrow, axis) in [
            ("moveY", -1, "Back", "KeyS", "ArrowDown", 1),
            ("moveY", 1, "Forward", "KeyW", "ArrowUp", 1),
            ("moveX", -1, "Left", "KeyA", "ArrowLeft", 0),
            ("moveX", 1, "Right", "KeyD", "ArrowRight", 0),
        ] {
            let keys = if look {
                json!([key])
            } else {
                json!([key, arrow])
            };
            add(
                id,
                sign,
                label,
                &keys,
                &Value::Null,
                &Value::Null,
                Some(axis),
                false,
                true,
            )?;
        }
    }
    if look {
        for (id, sign, label, key, axis) in [
            ("lookX", -1, "Look left", "ArrowLeft", 2),
            ("lookX", 1, "Look right", "ArrowRight", 2),
            ("lookY", -1, "Look down", "ArrowDown", 3),
            ("lookY", 1, "Look up", "ArrowUp", 3),
        ] {
            add(
                id,
                sign,
                label,
                &json!(key),
                &Value::Null,
                &Value::Null,
                Some(axis),
                false,
                true,
            )?;
        }
    }
    for axis in items(source, "axes", 64)? {
        let id = axis["id"].as_str().ok_or("missing axis ID")?;
        for (i, dir) in ["negative", "positive"].iter().enumerate() {
            let sign = if i == 0 { -1 } else { 1 };
            let text = format!(
                "{} {}",
                axis["label"].as_str().unwrap_or(id),
                if i == 0 { "−" } else { "+" }
            );
            add(
                id,
                sign,
                axis["labels"][i].as_str().unwrap_or(&text),
                &axis[*dir],
                &axis["buttons"][i],
                &Value::Null,
                None,
                false,
                axis["touch"] != false,
            )?;
        }
    }
    for (i, action) in items(source, "actions", 256)?.iter().enumerate() {
        let id = action["id"].as_str().ok_or("missing action ID")?;
        let key = json!(["Space", "KeyE", "ShiftLeft", "KeyR", "KeyF", "KeyQ"].get(i));
        let pad = json!([0, 2, 1, 3, 4, 5].get(i));
        add(
            id,
            1,
            action["label"].as_str().unwrap_or(id),
            action.get("key").or(action.get("keys")).unwrap_or(&key),
            action.get("button").unwrap_or(&pad),
            &action["mouse"],
            None,
            true,
            action["touch"] != false,
        )?;
    }
    if let Some(entries) = overrides.as_object() {
        for name in entries.keys() {
            if !claimed.contains_key(&format!("id:{name}")) {
                return Err(format!("no binding {name}"));
            }
        }
    }
    let dead = number(source, "deadzone", 0., 0.95, 0.17)?;
    let mut plan = json!({"bindings":rows,"move":movement,"look":look,"cursor":cursor,"invertY":source["invertY"]==true,
        "moveDeadzone":number(source,"moveDeadzone",0.,0.95,dead)?,
        "lookDeadzone":number(source,"lookDeadzone",0.,0.95,dead)?,
        "sensitivity":number(source,"sensitivity",0.05,8.,1.)?,
        "trigger":number(source,"trigger",0.05,1.,0.45)?});
    if look_delta {
        plan["lookDelta"] = json!(true);
    }
    if let Some(preview) = look_preview {
        plan["lookPreview"] = preview;
    }
    if let Some(suffixes) = players(source, &rows)? {
        plan["players"] = json!(suffixes);
    }
    Ok(plan)
}
/// Local players sharing one screen. Seat 0 keeps the declared names and the
/// keyboard. Every further seat is a controller whose actions and sticks carry
/// its suffix, so all seats travel in the one input record of a tick, as the
/// axes of network seats do. A single player adds nothing to the plan.
pub const MAX_PLAYERS: u64 = 16;
/// The seat whose name for the control `key` is `name`: `fireP2` is `fire` of seat 1.
pub fn seat_of(key: &str, name: &str) -> Option<u8> {
    let suffix = name.strip_prefix(key)?;
    (0..MAX_PLAYERS as usize).find(|seat| suffix == seat_suffix(*seat)).map(|seat| seat as u8)
}
pub fn seat_suffix(seat: usize) -> String {
    if seat == 0 {
        String::new()
    } else {
        format!("P{}", seat + 1)
    }
}
fn players(source: &Value, rows: &[Value]) -> Result<Option<Vec<String>>> {
    let count = match source.get("players") {
        None => return Ok(None),
        Some(v) => v
            .as_u64()
            .filter(|n| (1..=MAX_PLAYERS).contains(n))
            .ok_or_else(|| format!("controls.players expects 1 to {MAX_PLAYERS}"))?,
    };
    if count == 1 {
        return Ok(None);
    }
    let suffixes = (0..count as usize).map(seat_suffix).collect::<Vec<_>>();
    // Sticks are rows too, so this lists every name a seat can send.
    let mut names = rows
        .iter()
        .filter_map(|r| r["id"].as_str())
        .collect::<Vec<_>>();
    names.sort();
    names.dedup();
    for suffix in &suffixes[1..] {
        for name in &names {
            let seat = format!("{name}{suffix}");
            if names.contains(&seat.as_str()) {
                return Err(format!("binding {seat} collides with player {suffix}'s {name}"));
            }
            if !crate::valid_id(&seat) {
                return Err(format!("invalid action ID {seat}"));
            }
        }
    }
    // The captured mouse contributes only to the first seat.
    let pointer_axes = if source["lookDelta"] == true { 2 } else { 0 };
    if names.len() * suffixes.len() + pointer_axes > 512 {
        return Err("controls with these players exceed 512 input axes".into());
    }
    Ok(Some(suffixes))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn modifier_names_sides_and_chords_survive_rebinding() {
        let src = json!({"move":false,
            "axes":[{"id":"pitch","positive":"ShiftRight+KeyP","negative":"OptionLeft"}],
            "actions":[{"id":"clear","key":["Alt+Mouse0","Option+Mouse0","Right"]},
                       {"id":"copy","key":"Shift+Ctrl+KeyK"}]});
        let map = resolve(&src, &Value::Null).unwrap();
        let rows = &map["bindings"];
        assert_eq!(rows[0]["keys"], json!(["AltLeft"]));
        assert_eq!(rows[1]["keys"], json!(["ShiftRight+KeyP"]));
        assert_eq!(rows[2]["keys"], json!(["Alt+Mouse0","Right"]));
        assert_eq!(rows[3]["keys"], json!(["Control+Shift+KeyK"]));
        let remap = json!({"clear+":"CommandRight","pitch-":{"keys":["CtrlLeft","CtrlRight"]},
                           "copy+":{"keys":["Cmd+Mouse2","Option+Shift+KeyM"]}});
        let remapped = resolve(&src, &remap).unwrap();
        let rows = &remapped["bindings"];
        assert_eq!(rows[0]["keys"], json!(["ControlLeft","ControlRight"]));
        assert_eq!(rows[2]["keys"], json!(["MetaRight","Right"]));
        assert_eq!(rows[3]["keys"], json!(["Meta+Mouse2","Shift+Alt+KeyM"]));
        for family in ["Control","Shift","Alt","Meta"] {
            for side in ["", "Left", "Right"] {
                let key = format!("{family}{side}");
                assert_eq!(codes(&json!(key)).unwrap()[0].name(), key);
            }
        }
    }
    #[test]
    fn modifier_conflicts_include_aliases_both_sides_and_pointer_slots() {
        let src = json!({"move":false,"actions":[
            {"id":"click","key":"KeyK","mouse":0},
            {"id":"other","key":["Ctrl+Shift+KeyK","Alt","Option+Mouse0","CmdRight"]}]});
        assert!(resolve(&src, &Value::Null).is_ok());
        for code in ["Shift+Control+KeyK","CtrlLeft+Shift+KeyK","AltLeft","OptionRight","AltRight+Mouse0","Meta"] {
            let err = resolve(&src, &json!({"click+":code,"other+":null})).unwrap_err();
            assert!(err.contains("both"), "{code} {err}");
        }
        assert!(resolve(&src, &json!({"other+":"Mouse0"})).unwrap_err().contains("both"));
        for code in ["Shift+","Ctrl+Control+KeyC","ControlMiddle","AltGraph","Meta+F11","Alt+Tab",
                     "Mouse5","Alt+Mouse01","KeyD+KeyK","Command+Escape","+KeyW","Shift+Ctrl","Alt++KeyD"] {
            assert!(codes(&json!(code)).is_err(), "{code}");
        }
    }
    #[test]
    fn cursor_policy_survives_rebinding() {
        assert_eq!(resolve(&Value::Null, &Value::Null).unwrap()["cursor"], "visible");
        for mode in ["visible", "hidden", "captured"] {
            let plan = resolve(&json!({"cursor":mode,"look":true}), &json!({"lookX+":"KeyL"})).unwrap();
            assert_eq!(plan["cursor"], mode);
        }
        for bad in [json!("capture"), json!(false), json!(null)] {
            assert!(resolve(&json!({"cursor":bad}), &Value::Null).is_err());
        }
    }
    #[test]
    fn a_field_nothing_reads_is_named_when_controls_are_written() {
        let written = json!({"move":false,"actions":[{"id":"crank","label":"Turn","keys":["KeyC","Space"]}]});
        check(&written).unwrap();
        assert_eq!(resolve(&written, &Value::Null).unwrap()["bindings"][0]["keys"], json!(["KeyC", "Space"]));
        let bad = check(&json!({"mouse":true,"actions":[{"id":"a","binding":"KeyC"}],"axes":[{"id":"b","min":"KeyD"}]})).unwrap_err();
        for part in ["controls.mouse", "controls.actions[0].binding", "controls.axes[0].min", "id, label, key"] {
            assert!(bad.contains(part), "{bad}");
        }
        assert!(check(&json!({"actions":[{"id":"a","key":"KeyC"},{"id":"b","key":"KeyC"}]})).is_err());
    }
    #[test]
    fn look_delta_reserves_only_the_first_seats_pointer_axes() {
        let legacy = json!({"look":true,"cursor":"captured"});
        let original = resolve(&legacy, &Value::Null).unwrap();
        assert!(original.get("lookDelta").is_none());
        let mut src = legacy.clone();
        src["lookDelta"] = json!(false);
        assert_eq!(resolve(&src, &Value::Null).unwrap(), original);
        src["lookDelta"] = json!(true);
        let plan = resolve(&src, &json!({"lookX+":"KeyL"})).unwrap();
        assert_eq!(plan["lookDelta"], true);
        assert_eq!(plan["bindings"][5]["keys"][0], "KeyL");
        for bad in [
            json!({"lookDelta":true}),
            json!({"look":true,"lookDelta":1}),
            json!({"look":true,"lookDelta":true,"actions":[{"id":"lookDX"}]}),
            json!({"look":true,"lookDelta":true,"axes":[{"id":"lookDY"}]}),
        ] {
            assert!(resolve(&bad, &Value::Null).is_err());
        }
    }
    #[test]
    fn look_preview_requires_look_delta_and_validates_config() {
        let base = json!({"look":true,"lookDelta":true,"cursor":"captured"});
        assert!(resolve(&base, &Value::Null).unwrap().get("lookPreview").is_none());
        let mut enabled = base.clone();
        enabled["lookPreview"] = json!(true);
        assert_eq!(
            resolve(&enabled, &Value::Null).unwrap()["lookPreview"],
            json!({"yawRad":1.0,"pitchRad":1.0,"maxPitchDeg":89.0,"viewmodel":true})
        );
        let mut custom = base.clone();
        custom["lookPreview"] = json!({"yawRad":2.4,"pitchRad":1.8,"maxPitchDeg":82.0,"viewmodel":false});
        assert_eq!(
            resolve(&custom, &Value::Null).unwrap()["lookPreview"],
            json!({"yawRad":2.4,"pitchRad":1.8,"maxPitchDeg":82.0,"viewmodel":false})
        );
        for bad in [
            json!({"look":true,"lookPreview":true}),
            json!({"look":true,"lookDelta":true,"lookPreview":"fast"}),
            json!({"look":true,"lookDelta":true,"lookPreview":{"yawRad":-1}}),
            json!({"look":true,"lookDelta":true,"lookPreview":{"maxPitchDeg":90}}),
            json!({"look":true,"lookDelta":true,"lookPreview":{"viewmodel":"yes"}}),
            json!({"look":true,"lookDelta":true,"lookPreview":{"extra":1}}),
        ] {
            assert!(resolve(&bad, &Value::Null).is_err(), "{bad}");
        }
    }
    #[test]
    fn look_delta_reserves_only_the_first_seats_pointer_axes_extra() {
        let legacy = json!({"look":true,"cursor":"captured"});
        let mut src = legacy.clone();
        src["lookDelta"] = json!(true);
        src["players"] = json!(16);
        let actions = |n| json!((0..n).map(|i| json!({"id":format!("a{i}")})).collect::<Vec<_>>());
        src["actions"] = actions(27);
        assert!(resolve(&src, &Value::Null).is_ok());
        src["actions"] = actions(28);
        assert!(resolve(&src, &Value::Null).unwrap_err().contains("512"));
        src["lookDelta"] = json!(false);
        assert!(resolve(&src, &Value::Null).is_ok());
    }
    #[test]
    fn aliases_and_cross_device_overrides() {
        let src = json!({"actions":[{"id":"climb","key":"Space","mouse":0}],"deadzone":0.3});
        let plan = resolve(
            &src,
            &json!({"moveY+":"KeyI","climb+":{"keys":["KeyP","Space"],"button":7,"mouse":null}}),
        )
        .unwrap();
        assert_eq!(plan["bindings"][1]["keys"], json!(["KeyI", "ArrowUp"]));
        assert_eq!(plan["bindings"][4]["button"], 7);
        assert!(plan["bindings"][4].get("mouse").is_none());
        assert_eq!(plan["lookDeadzone"], 0.3);
        for bad in [
            json!({"moveY+":"Space"}),
            json!({"missing+":"KeyW"}),
            json!({"climb+":{"button":56}}),
            json!({"climb+":"Escape"}),
        ] {
            assert!(resolve(&src, &bad).is_err())
        }
        assert!(resolve(&json!({"deadzone":1}), &Value::Null).is_err());
        assert_eq!(
            resolve(&Value::Null, &Value::Null).unwrap()["bindings"],
            json!([])
        );
    }
    #[test]
    fn local_players_get_suffixed_seats() {
        let src = json!({"actions":[{"id":"fire"}],"look":true});
        // One player, or none declared, leaves the plan exactly as before.
        let single = resolve(&src, &Value::Null).unwrap();
        assert!(single.get("players").is_none());
        let mut one = src.clone();
        one["players"] = json!(1);
        assert_eq!(resolve(&one, &Value::Null).unwrap(), single);
        let mut four = src.clone();
        four["players"] = json!(4);
        let plan = resolve(&four, &Value::Null).unwrap();
        assert_eq!(plan["players"], json!(["", "P2", "P3", "P4"]));
        assert_eq!(plan["bindings"], single["bindings"]);
        for bad in [json!(0), json!(17), json!("2"), json!(2.5)] {
            let mut s = src.clone();
            s["players"] = bad;
            assert!(resolve(&s, &Value::Null).is_err());
        }
        // A declared action may not take a later seat's name.
        let clash = json!({"actions":[{"id":"fire"},{"id":"fireP2"}],"players":2});
        assert!(resolve(&clash, &Value::Null).unwrap_err().contains("fireP2"));
        let stick = json!({"actions":[{"id":"moveXP3"}],"players":3});
        assert!(resolve(&stick, &Value::Null).is_err());
        // Every seat's axes still fit one input record.
        let many = json!({"actions":(0..30).map(|i|json!({"id":format!("a{i}")})).collect::<Vec<_>>(),"look":true,"players":16});
        assert!(resolve(&many, &Value::Null).unwrap_err().contains("512"));
    }
}
