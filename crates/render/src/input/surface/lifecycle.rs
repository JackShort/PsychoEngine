//! Launch, restore and presentation transitions. Only the browser can supply
//! a session seed or redeem the trusted event selected by a window command.
use super::text;
use serde_json::{Value, json};

fn launch(q: &Value) -> Value {
    let d = &q["request"];
    let seed = if d["seed"] == "session" {
        let Some(n) = q["session"].as_u64() else {
            return json!({"draw":true});
        };
        json!(n.max(1))
    } else if d["seed"].is_null() {
        q["seed"].clone()
    } else {
        d["seed"].clone()
    };
    let seat = if !d["seat"].is_null() {
        d["seat"].clone()
    } else if q["restart"] == true {
        q["seat"].clone()
    } else {
        json!(0)
    };
    json!({"seed":seed,"seat":seat,"camera":d["camera"],"speed":1,"nextId":1})
}

fn window(q: &Value) -> Value {
    if q["pending"] == true {
        return json!({"ignore":true});
    }
    let target = text(&q["target"]);
    if !q["choices"]
        .as_array()
        .is_some_and(|list| list.contains(&q["target"]))
    {
        return json!({"error":"Window mode unavailable"});
    }
    if q["current"] == target {
        return json!({});
    }
    if q["trusted"] != true || q["active"] == false || q["hidden"] == true || q["focused"] != true {
        return json!({"error":"Use a click or key press","consume":q["trusted"]==true});
    }
    json!({"consume":true,"target":target})
}

fn bind(q: &Value) -> Value {
    let cursor = |key: &str| match text(&q[key]) {
        "visible" | "hidden" | "captured" => Some(text(&q[key])),
        _ => None,
    };
    json!({"normal":cursor("cursor").unwrap_or("visible"),"preference":cursor("stored")})
}

fn cameras(q: &Value) -> Value {
    let names = q["names"].as_array().map_or(&[][..], Vec::as_slice);
    let opening = if names.contains(&q["opening"]) {
        Some(&q["opening"])
    } else {
        names.first()
    };
    let main = names.contains(&q["camera"]).then_some(&q["camera"]);
    json!({"opening":opening,"camera":main})
}

fn restored(q: &Value) -> Value {
    let id = text(&q["id"]);
    let phase = match id {
        "menu" => "menu",
        "replay" => "replay",
        _ => "playing",
    };
    let mut next = json!({"phase":phase});
    if q["restored"] == true {
        let value = |key: &str| q[key].as_u64().filter(|n| *n > 0);
        next["nextId"] = json!(
            value("savedId")
                .or_else(|| value("workerId"))
                .or_else(|| value("priorId"))
        );
        next["speed"] = json!(1);
        next["view"] = json!(q["camera"] == true);
    }
    next
}

pub(super) fn request(q: &Value) -> Value {
    match text(&q["mode"]) {
        "launch" => launch(q),
        "window" => window(q),
        "bind" => bind(q),
        "cameras" => cameras(q),
        "restored" => restored(q),
        "headset" => json!({
            "panel":{"mode":"auto","distance":1.5,"width":1.5,"curvatureRadius":2.0,"segments":8,
                     "depth":"always","twoSided":true,"follow":"anchor"},
            "comfort":{"snapTurn":false,"snapAngleDeg":30,"snapDeadzone":0.65,"snapCooldownMs":250}
        }),
        "restore" => {
            let load = q["operation"] == "load";
            json!({"release":!load||q["captured"]==true,"camera":load,
                  "replay":q["operation"]=="replay","interface":load&&q["local"]==true})
        }
        "transition" => {
            let next = &q["next"];
            json!({"apply":q["phase"]!=*next,"release":next!="playing","remember":next=="paused"})
        }
        "recording" => json!(q["size"].as_u64().is_some_and(|n| n <= 128 * 1024 * 1024)),
        _ => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn requests_preserve_explicit_seats_seeds_and_saved_views() {
        let mut q = json!({"request":{"seed":"session"},"restart":true,"seed":97,"seat":2});
        assert!(launch(&q)["draw"] == true);
        q["session"] = json!(0);
        assert!(launch(&q)["seed"] == 1 && launch(&q)["seat"] == 2);
        q["request"] = json!({"seed":0,"seat":0});
        assert!(launch(&q)["seed"] == 0 && launch(&q)["seat"] == 0);
        let view = restored(
            &json!({"id":"replay","restored":true,"camera":true,"savedId":2,"workerId":6,"priorId":7}),
        );
        assert!(view["phase"] == "replay" && view["view"] == true && view["nextId"] == 2);
    }
    #[test]
    fn only_an_available_window_transition_spends_a_trusted_click() {
        let mut q = json!({"trusted":true,"current":"windowed","target":"fullscreen","choices":["windowed"],"focused":true});
        assert!(window(&q)["consume"].is_null());
        q["choices"] = json!(["windowed", "fullscreen"]);
        assert!(window(&q)["target"] == "fullscreen");
        q["active"] = json!(false);
        assert!(window(&q)["consume"] == true && window(&q)["target"].is_null());
    }
}
