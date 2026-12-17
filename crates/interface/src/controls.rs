//! Portable control bindings. Physical device names stop at this boundary.
//! Authoring queries and the player compile the same map and remap proposal.
use crate::{Map, Result, Value, json};

fn codes(v: &Value) -> Result<Vec<String>> {
    let list = match v {
        Value::Null => return Ok(vec![]),
        Value::String(_) => std::slice::from_ref(v),
        Value::Array(a) if a.len() <= 8 => a.as_slice(),
        _ => return Err("expected a key code or up to eight aliases".into()),
    };
    let mut keys = Vec::new();
    for item in list {
        let code = item.as_str().ok_or("expected a key code")?;
        if !world::valid_id(code)
            || matches!(
                code,
                "Escape" | "Tab" | "CapsLock" | "NumLock" | "ContextMenu" | "Unidentified"
            )
            || ["Control", "Alt", "Meta"]
                .iter()
                .any(|prefix| code.starts_with(prefix))
            || code
                .strip_prefix('F')
                .is_some_and(|n| n.parse::<u8>().is_ok())
        {
            return Err(format!("unavailable binding {code}"));
        }
        if !keys.iter().any(|x| x == code) {
            keys.push(code.to_owned());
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
pub fn source(p: &world::Project) -> &Value {
    p.ui["presentation"]
        .get("controls")
        .or_else(|| p.game.play.as_ref().map(|p| &p.controls))
        .unwrap_or(&Value::Null)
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
        if !world::valid_id(id) || label.len() > 128 {
            return Err(format!("invalid action ID or label {id}"));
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
        let mut slots = keys.iter().map(|s| format!("key {s}")).collect::<Vec<_>>();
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
        for slot in slots {
            if let Some(old) = claimed.insert(slot.clone(), label.to_owned()) {
                return Err(format!("{slot} cannot be assigned to both {old} and {label}"));
            }
        }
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
    for axis in items(source, "axes", 12)? {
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
    for (i, action) in items(source, "actions", 24)?.iter().enumerate() {
        let id = action["id"].as_str().ok_or("missing action ID")?;
        let key = json!(["Space", "KeyE", "ShiftLeft", "KeyR", "KeyF", "KeyQ"].get(i));
        let pad = json!([0, 2, 1, 3, 4, 5].get(i));
        add(
            id,
            1,
            action["label"].as_str().unwrap_or(id),
            action.get("key").unwrap_or(&key),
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
    Ok(
        json!({"bindings":rows,"move":movement,"look":look,"cursor":cursor,"invertY":source["invertY"]==true,
        "moveDeadzone":number(source,"moveDeadzone",0.,0.95,dead)?,
        "lookDeadzone":number(source,"lookDeadzone",0.,0.95,dead)?,
        "sensitivity":number(source,"sensitivity",0.05,8.,1.)?,
        "trigger":number(source,"trigger",0.05,1.,0.45)?}),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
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
}
