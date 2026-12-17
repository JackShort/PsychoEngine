//! A diagnosis must lead back to the exact field an agent can inspect.
//! Keep the raw key segments until the last step. Script state and timer
//! slots may contain literal slashes, so splitting an assembled path is lossy.
use serde_json::{Value, json};

fn descend(left: &Value, right: &Value, parts: &mut Vec<String>) {
    match (left, right) {
        (Value::Object(a), Value::Object(b)) => {
            for key in a.keys().chain(b.keys()) {
                if a.get(key) != b.get(key) {
                    parts.push(key.clone());
                    if let (Some(x), Some(y)) = (a.get(key), b.get(key)) {
                        descend(x, y, parts)
                    }
                    break;
                }
            }
        }
        (Value::Array(a), Value::Array(b)) => {
            for i in 0..a.len().max(b.len()) {
                if a.get(i) != b.get(i) {
                    parts.push(i.to_string());
                    if let (Some(x), Some(y)) = (a.get(i), b.get(i)) {
                        descend(x, y, parts)
                    }
                    break;
                }
            }
        }
        _ => {}
    }
}
fn field(parts: &[&str], axes: bool) -> String {
    if parts.is_empty() {
        return "$".into();
    }
    let mut keys = parts.to_vec();
    if axes
        && let [.., name, axis] = keys.as_mut_slice()
        && matches!(
            *name,
            "translation"
                | "scale"
                | "rotation"
                | "velocity"
                | "angularVelocity"
                | "eye"
                | "target"
                | "force"
                | "torque"
        )
    {
        *axis = match *axis {
            "0" => "x",
            "1" => "y",
            "2" => "z",
            "3" => "w",
            _ => *axis,
        };
    }
    keys.join(".")
}
pub(super) fn first(left: &Value, right: &Value) -> Option<Value> {
    if left == right {
        return None;
    }
    let mut segments = Vec::new();
    descend(left, right, &mut segments);
    let path = segments
        .iter()
        .map(|s| format!("/{}", s.replace('~', "~0").replace('/', "~1")))
        .collect::<String>();
    let before = left.pointer(&path);
    let after = right.pointer(&path);
    let parts = segments.iter().map(String::as_str).collect::<Vec<_>>();
    let mut id = "world";
    let mut member = None;
    let mut binding = None;
    let mut timer = None;
    let from = if before.is_some() { left } else { right };
    let group = |i: &str| {
        i.parse::<usize>()
            .ok()
            .and_then(|index| from["groups"][index]["id"].as_str())
            .unwrap_or("world")
    };
    let (system, component, base) = match parts.as_slice() {
        ["play", "poses", actor, kind, ..]
            if matches!(*kind, "light" | "emitter" | "animation") =>
        {
            id = *actor;
            match *kind {
                "light" => ("lighting", "Light", 4),
                "emitter" => ("effects", "Emitter", 4),
                _ => ("animation", "Animation", 4),
            }
        }
        ["play", "poses", actor, ..] => {
            id = *actor;
            ("presentation", "Transform", 3)
        }
        ["play", "previous", actor, ..] => {
            id = *actor;
            ("presentation", "PreviousTransform", 3)
        }
        ["play", "physics", "bodies", actor, ..] => {
            id = *actor;
            ("physics", "Body", 4)
        }
        ["play", "physics", ..] => ("physics", "Physics", 2),
        ["play", "sdk", "members", actor, "components", name, ..] => {
            id = *actor;
            ("gameplay", *name, 6)
        }
        ["play", "sdk", "members", actor, "bindings", name, ..] => {
            id = *actor;
            binding = Some(*name);
            ("behavior", "Behavior", 6)
        }
        ["play", "sdk", "members", actor, ..] => {
            id = *actor;
            ("gameplay", "Member", 4)
        }
        ["play", "sdk", "generations", actor, ..] => {
            id = *actor;
            ("gameplay", "Generation", 4)
        }
        ["play", "sdk", "timers", slot, ..] => {
            let timer_data = &from["play"]["sdk"]["timers"][*slot];
            if let Some((actor, name)) = timer_data["owner"]
                .as_str()
                .and_then(|owner| owner.split_once('/'))
            {
                id = actor;
                binding = Some(name)
            }
            timer = timer_data["key"].as_str();
            ("behavior", "Timer", 4)
        }
        ["play", "sdk", "queue", n, ..] => {
            if let Some(address) = n
                .parse::<usize>()
                .ok()
                .and_then(|index| from["play"]["sdk"]["queue"][index]["target"].as_str())
                && let Some((actor, name)) = address.split_once('/')
            {
                id = actor;
                binding = Some(name)
            }
            ("behavior", "Message", 4)
        }
        ["play", "sdk", ..] => ("gameplay", "Storage", 2),
        ["play", "npc", "agents", actor, ..] => {
            id = *actor;
            ("npc", "Npc", 4)
        }
        ["play", "npc", ..] => ("npc", "World", 2),
        ["play", "level", ..] => ("levels", "Level", 2),
        ["play", "weather", ..] | ["play", "weatherBlend", ..] => ("environment", "Weather", 2),
        ["play", "plugins", name, ..] => ("plugin", *name, 3),
        ["play", "controls", ..] => ("input", "Controls", 2),
        ["play", "state", ..] => ("gameplay", "State", 2),
        ["play", "camera", ..] => ("camera", "Camera", 2),
        ["play", "previousCamera", ..] => ("camera", "PreviousCamera", 2),
        ["play", "ui", ..] => ("interface", "UI", 2),
        ["groups", n, "components", name, ..] => {
            id = group(n);
            ("formations", *name, 4)
        }
        ["groups", n, ..] => {
            id = group(n);
            ("formations", "Formation", 2)
        }
        ["units", n, ..] => {
            id = *n;
            if let Ok(i) = n.parse::<usize>()
                && let Some(g) = from["units"][i]["group"].as_u64()
            {
                let parent = &from["groups"][g as usize];
                if let Some(name) = parent["id"].as_str()
                    && let Some(first) = parent["first"].as_u64()
                    && let Some(offset) = i.checked_sub(first as usize)
                {
                    member = Some(format!("{name}-{offset:02}"));
                }
            }
            ("crowd", "Member", 2)
        }
        ["walker", ..] => {
            id = "player";
            ("journey", "Walker", 1)
        }
        _ => ("simulation", "World", 0),
    };
    let axes = matches!(system, "presentation" | "physics" | "camera");
    let entity = member.as_deref().unwrap_or(id);
    let mut result = json!({
        "entity":entity,"system":system,"component":component,"field":field(&parts[base..],axes),
        "path":path,"expectedPresent":before.is_some(),"actualPresent":after.is_some()
    });
    let actor = &from["play"]["sdk"]["members"][entity];
    if let Some(generation) = actor["handle"]["generation"]
        .as_u64()
        .or_else(|| from["play"]["npc"]["agents"][entity]["generation"].as_u64())
        .or_else(|| from["play"]["level"]["generations"][entity].as_u64())
    {
        result["generation"] = json!(generation);
    }
    if let Some(name) = binding {
        result["binding"] = json!(name);
        result["module"] = actor["bindings"][name]["module"].clone();
    }
    if let Some(key) = timer {
        result["timer"] = json!(key)
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn component_binding_and_timer() {
        let a = json!({"play":{"sdk":{"members":{"pilot":{
            "handle":{"generation":5},
            "bindings":{"echo":{"module":"record","state":{"a/b~":1}}},
            "components":{"Marker":{"radius":1}}
        }},"timers":{"pilot/echo/wait":{"owner":"pilot/echo","key":"wait","due":48}}}}});
        for (path, system, component, field) in [
            (
                "/play/sdk/members/pilot/bindings/echo/state/a~1b~0",
                "behavior",
                "Behavior",
                "state.a/b~",
            ),
            (
                "/play/sdk/members/pilot/components/Marker/radius",
                "gameplay",
                "Marker",
                "radius",
            ),
            (
                "/play/sdk/timers/pilot~1echo~1wait/due",
                "behavior",
                "Timer",
                "due",
            ),
        ] {
            let mut b = a.clone();
            *b.pointer_mut(path).unwrap() = json!(3);
            let out = first(&a, &b).unwrap();
            assert_eq!(out["path"], path);
            assert_eq!(out["entity"], "pilot");
            assert_eq!(out["generation"], 5);
            assert_eq!(out["system"], system);
            assert_eq!(out["component"], component);
            assert_eq!(out["field"], field);
            if system == "behavior" {
                assert_eq!(out["module"], "record");
                assert_eq!(out["binding"], "echo")
            }
        }
    }
    #[test]
    fn absent_is_distinct_from_null() {
        let a = json!({"play":{"state":{"history":[1]}}});
        let b = json!({"play":{"state":{"history":[1,null]}}});
        let out = first(&a, &b).unwrap();
        assert_eq!(out["path"], "/play/state/history/1");
        assert_eq!(out["expectedPresent"], false);
        assert_eq!(out["actualPresent"], true);
        assert!(first(&a, &a).is_none());
    }
    #[test]
    fn motion_axes_and_named_crowd_members() {
        let a = json!({"play":{"poses":{"flight":{"translation":[0,1,2]}}},
            "groups":[{"id":"team","first":0}],"units":[{"group":0,"p":{"x":2}}]});
        let mut b = a.clone();
        b["play"]["poses"]["flight"]["translation"][0] = json!(3);
        let out = first(&a, &b).unwrap();
        assert_eq!(out["field"], "translation.x");
        assert_eq!(out["path"], "/play/poses/flight/translation/0");
        let mut b = a.clone();
        b["units"][0]["p"]["x"] = json!(9);
        let out = first(&a, &b).unwrap();
        assert_eq!(out["entity"], "team-00");
        assert_eq!(out["field"], "p.x");
    }
}
