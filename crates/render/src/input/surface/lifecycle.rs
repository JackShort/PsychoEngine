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

// The host supplies metadata and opaque file handles stay outside these
// requests. Recompute the menu only when a save changes or gets refused.
fn local_slot(q: &Value) -> &str {
    q["slot"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or("local")
}
fn available(others: &Value, previous: &Value) -> Value {
    let foreign = others.as_array().and_then(|rows| {
        rows.iter()
            .find(|row| row["slot"] == "local" && row["refused"] == false)
    });
    let mut view = json!({"hasSave":foreign.is_some()});
    let tick = foreign
        .map(|r| &r["tick"])
        .filter(|v| !v.is_null())
        .unwrap_or(previous);
    if !tick.is_null() {
        view["lastSaved"] = tick.clone();
    }
    view
}
fn initial_saves(q: &Value) -> Value {
    let item = &q["entry"];
    if item.is_object() && item["from"].as_str().is_none_or(str::is_empty) {
        json!({"view":{"hasSave":true,"lastSaved":item["tick"]},
            "persistence":{"mode":"persistent","slot":"local","tick":item["tick"],"generation":item["generation"],
                "recovered":item["recovered"]==true,"legacy":item["legacy"]==true}})
    } else {
        let view = if item.is_object() {
            // The journal's openable slot wins even when the diagnostics
            // list is full of unrelated, damaged or refused generations.
            json!({"hasSave":true,"lastSaved":item["tick"]})
        } else {
            available(&q["others"], &Value::Null)
        };
        json!({"view":view,"persistence":{"mode":"none"}})
    }
}
fn save_action(q: &Value) -> Value {
    let slot = local_slot(q);
    match text(&q["action"]) {
        "key" => json!(format!("game.{}.{slot}", text(&q["game"]))),
        "slot" => json!(slot),
        "initial" => initial_saves(q),
        "snapshot" if slot == "local" => json!({"hasSave":true,"lastSaved":q["tick"]}),
        "refused" if slot == "local" => available(&q["others"], &q["view"]["lastSaved"]),
        "snapshot" | "refused" => q["view"].clone(),
        "failure" if !matches!(text(&q["id"]), "load" | "replay") => json!({"report":true}),
        "failure" if !text(&q["reason"]).contains("other_version") => json!({"error":q["reason"]}),
        "failure" if q["external"] == true => {
            json!({"error":"This recording is from another version of the game and does not fit this one."})
        }
        "failure" => json!({"refuse":true}),
        "import" if !recording(q) => json!({"error":"Recording must be under 128 MiB."}),
        "import" => json!({"operation":if q["replay"]==true {"replay"}else{"load"}}),
        "filename" => json!(format!(
            "{}-{}.recording.json",
            text(&q["game"]),
            q["ticks"].as_u64().unwrap_or_default()
        )),
        _ => Value::Null,
    }
}
fn recording(q: &Value) -> bool {
    q["size"].as_u64().is_some_and(|n| n <= 128 * 1024 * 1024)
}

pub(super) fn request(q: &Value) -> Value {
    match text(&q["mode"]) {
        "saves" => save_action(q),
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
            let local = if q["build"].is_string() {
                q["build"] == q["sourceBuild"]
            } else {
                q["local"] == true
            };
            json!({"release":!load||q["captured"]==true,"camera":load,
                  "replay":q["operation"]=="replay","interface":load&&local})
        }
        "transition" => {
            let next = &q["next"];
            json!({"apply":q["phase"]!=*next,"release":next!="playing","remember":next=="paused"})
        }
        "recording" => json!(recording(q)),
        _ => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_a_local_file_changes_the_visible_slot() {
        let older = json!([{"slot":"camp","tick":21,"refused":false},{"slot":"local","tick":18,"refused":true},{"slot":"local","tick":6,"refused":false}]);
        let view = save_action(&json!({"action":"initial","others":older}))["view"].clone();
        assert_eq!(view, json!({"hasSave":true,"lastSaved":6}));
        assert_eq!(
            view,
            save_action(&json!({"action":"snapshot","slot":"camp","tick":45,"view":view}))
        );
        assert_eq!(
            save_action(&json!({"action":"failure","id":"load","reason":"other_version"})),
            json!({"refuse":true})
        );
        assert_eq!(
            save_action(&json!({"action":"failure","id":"menu"})),
            json!({"report":true})
        );
    }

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
