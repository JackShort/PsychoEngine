//! Input ownership, temporary drag capture and headset entry. The browser owns
//! device events, the pointer-lock API and transient user activation.
use super::{number, text};
use serde_json::{Value, json};

fn cursor(q: &Value) -> Value {
    let d = &q["request"];
    let reset = d["mode"] == "default";
    let mode = if reset {
        text(&q["normal"])
    } else {
        text(&d["mode"])
    };
    let cancel = d.get("onLoss").is_some();
    if cancel
        && (d["onLoss"] != "cancelDrag"
            || mode != "captured"
            || d["persist"] == true
            || !d["untilRelease"].as_u64().is_some_and(|n| n <= 4))
    {
        return json!({"error":"Expected onLoss cancelDrag with temporary mouse capture"});
    }
    if let Some(button) = d.get("untilRelease") {
        if mode != "captured" || d["persist"] == true || !button.as_u64().is_some_and(|n| n <= 4) {
            return json!({"error":"Expected temporary mouse capture with button 0 through 4"});
        }
        if cancel {
            return json!({"drag":button,"cancelOnLoss":true});
        }
        return json!({"drag":button});
    }
    if !matches!(mode, "visible" | "hidden" | "captured") {
        return json!({"error":"Expected visible, hidden, captured or default cursor"});
    }
    json!({"cursor":mode,"reset":q["locked"]==true&&mode!="captured","store":d["persist"]==true,
           "preference":(!reset).then_some(mode)})
}

pub(super) fn arm(q: &Value) -> Value {
    if q["trusted"] != true || q["repeat"] == true || q["composing"] == true {
        return Value::Null;
    }
    if q["type"] == "keydown" {
        if q["code"] == "Escape" || q["ctrl"] == true || q["meta"] == true || q["alt"] == true {
            return Value::Null;
        }
    } else if !matches!(text(&q["device"]), "" | "mouse") {
        return json!(false);
    }
    json!(true)
}

fn hit(q: &Value, xr: bool) -> bool {
    let focus = q["type"] == "keydown";
    let (x, y) = (number(&q["x"]), number(&q["y"]));
    q["nodes"].as_array().is_some_and(|nodes| {
        nodes.iter().any(|n| {
            if n["interactive"] != true || n["disabled"] == true {
                return false;
            }
            if xr
                && n["xr"] != "enter"
                && !q["triggers"]
                    .as_array()
                    .is_some_and(|ids| ids.contains(&n["id"]))
            {
                return false;
            }
            if focus {
                return n["id"] == q["focus"];
            }
            let b = &n["bounds"];
            let (left, top) = (number(&b["x"]), number(&b["y"]));
            x >= left
                && y >= top
                && x < left + number(&b["width"])
                && y < top + number(&b["height"])
        })
    })
}

fn headset(q: &Value) -> Value {
    if q["trusted"] != true || q["ready"] != true {
        return json!({});
    }
    let pending = q["age"].as_f64();
    if pending.is_some_and(|age| age < 5000.) {
        return json!({"clear":true,"pending":true});
    }
    let gate = q["stereo"] != true && q["starting"] != true && q["supported"] == true;
    let gesture = q["type"] == "pointerup"
        || (q["type"] == "keydown" && matches!(text(&q["code"]), "Enter" | "Space"));
    json!({"clear":pending.is_some(),"enter":gate&&gesture&&hit(q,true)})
}

fn xr_command(q: &Value) -> Value {
    let d = &q["request"];
    if d["exit"] == true {
        return json!({"action":"exit"});
    }
    if d["recenter"] == true {
        return json!({"action":"recenter"});
    }
    if number(&d["snapTurn"]) != 0. {
        let angle = d["angleDeg"]
            .as_f64()
            .unwrap_or_else(|| number(&q["angle"]));
        let angle = if angle == 0. { 30. } else { angle };
        return json!({"action":"turn","direction":d["snapTurn"],"radians":angle*std::f64::consts::PI/180.});
    }
    let panel = d["diegetic"].is_object();
    let comfort = d["comfort"].is_object();
    let hands = d["hands"].is_array();
    let select = !(panel || comfort || hands) || d["enter"] == true || q["stereo"] != true;
    json!({"action":"configure","panel":panel,"comfort":comfort,"hands":hands,"remember":select&&!text(&q["focus"]).is_empty(),
          "enter":select&&q["stereo"]!=true&&q["starting"]!=true})
}

fn session(q: &Value) -> Value {
    let phase = text(&q["phase"]);
    let playing = phase == "playing";
    let replay = phase == "replay";
    let active = (playing || replay) && q["opening"] != true;
    let live = playing && active;
    let menu = !live || q["modal"] == true || q["editing"] == true;
    let visible = q["focused"] == true && q["hidden"] != true;
    let game = !menu && visible && q["ready"] == true && q["listening"] != true;
    let panel = q["eyes"] == true
        && match text(&q["panel"]) {
            "always" => true,
            "off" => false,
            _ => !playing || q["modal"] == true || q["editing"] == true,
        };
    let cancel_drag = playing
        && q["hidden"] != true
        && q["temporary"] != false
        && q["cancelOnLoss"] == true
        && matches!(text(&q["loss"]), "pointer" | "blur");
    let pause = match text(&q["loss"]) {
        "hidden" => playing || replay,
        "blur" => playing && q["capturing"] == true && !cancel_drag,
        "pointer" => playing && !cancel_drag,
        "pad" => playing,
        _ => false,
    };
    let dt = if number(&q["previous"]) == 0. {
        0.
    } else {
        number(&q["time"]) - number(&q["previous"])
    };
    json!({"game":game,"live":live,"active":active,"menu":menu,"panel":panel,"pause":pause,"cancelDrag":cancel_drag,
        "showBindings":!playing,"loading":phase=="loading","openingCamera":matches!(phase,"menu"|"loading"),
        "haptic":playing&&visible&&q["modal"]!=true,
        "xrInput":q["eyes"]==true&&(panel||number(&q["count"])>0.),
        "look":live&&q["locked"]==true,"ms":dt,"elapsed":if active{(dt*0.001).min(0.2)}else{0.},
        "speed":if active{number(&q["speed"])}else{0.},
        "hz":if active{number(&q["hz"])}else{30.}})
}

pub(super) fn request(q: &Value) -> Value {
    match text(&q["mode"]) {
        "cursor" => cursor(q),
        "valid" => json!(matches!(
            text(&q["cursor"]),
            "visible" | "captured" | "hidden"
        )),
        "arm" => arm(q),
        "drag" => json!(
            q["active"] == true
                && q["cursor"] != "captured"
                && q["button"].is_number()
                && q["button"] == q["held"]
        ),
        "motor" => json!(matches!(text(&q["hand"]), "" | "both") || number(&q["reached"]) == 0.),
        "hit" => json!(hit(q, false)),
        "gesture" => headset(q),
        "xr" => xr_command(q),
        "session" => session(q),
        "paint" => {
            json!({"playable":q["pending"]!=true||q["phase"]!="menu"||number(&q["waited"])>=1500.,
              "lastTick":if q["phase"]=="playing"{Some(number(&q["time"])-number(&q["alpha"])*(1000./60.))}else{None},
              "again":q["busy"]==true&&q["stereo"]!=true&&q["phase"]=="playing"&&q["current"]=="playing",
              "pause":q["current"]=="replay"&&number(&q["tick"])>=number(&q["until"])})
        }
        "click" => json!(
            q["phase"] == "playing"
                && q["modal"] != true
                && !text(&q["device"]).starts_with("xr-")
                && (q["type"] == "pointerup"
                    || (q["type"] == "pointerdown" && q["game"] == true && q["consumed"] != true))
        ),
        _ => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn held_drag_is_distinct_from_a_persistent_capture() {
        assert_eq!(
            cursor(&json!({"request":{"mode":"captured","untilRelease":4}})),
            json!({"drag":4})
        );
        assert!(cursor(&json!({"request":{"mode":"captured","untilRelease":0,"persist":true}}))["error"].is_string());
        assert_eq!(
            arm(&json!({"trusted":true,"type":"keydown","code":"Escape"})),
            Value::Null
        );
        assert_eq!(
            arm(&json!({"trusted":true,"type":"pointerdown","device":"touch"})),
            json!(false)
        );
    }
    #[test]
    fn interrupted_temporary_capture_is_opt_in_and_never_hides_a_real_pause() {
        for loss in ["pointer", "blur"] {
            for (temporary, hidden) in [(false, false), (true, true)] {
                let state = session(&json!({
                    "phase":"playing","capturing":true,"cancelOnLoss":true,"loss":loss,
                    "temporary":temporary,"hidden":hidden
                }));
                assert_eq!(state["pause"], true);
                assert_eq!(state["cancelDrag"], false);
            }
        }
        let cmd = cursor(
            &json!({"request":{"mode":"captured","untilRelease":2,"onLoss":"cancelDrag"}}),
        );
        assert_eq!(cmd, json!({"drag":2,"cancelOnLoss":true}));
        for invalid in [
            json!({"mode":"captured","onLoss":"cancelDrag"}),
            json!({"mode":"captured","onLoss":"release","untilRelease":2}),
            json!({"mode":"visible","onLoss":"cancelDrag","untilRelease":2}),
            json!({"mode":"captured","onLoss":"cancelDrag","untilRelease":2,"persist":true}),
        ] {
            assert!(cursor(&json!({"request":invalid}))["error"].is_string());
        }
        for loss in ["pointer", "blur", "hidden", "pad"] {
            for opt in [false, true] {
                let state = session(&json!({
                    "phase":"playing","capturing":true,"cancelOnLoss":opt,"loss":loss
                }));
                let cancel = opt && matches!(loss, "pointer" | "blur");
                assert_eq!(state["pause"], !cancel);
                assert_eq!(state["cancelDrag"], cancel);
            }
        }
    }
    #[test]
    fn modal_routes_ui_while_simulation_continues() {
        let p = session(
            &json!({"phase":"playing","ready":true,"focused":true,"modal":true,"time":301,"previous":1,"eyes":true}),
        );
        assert!(
            p["active"] == true
                && p["panel"] == true
                && p["game"] == false
                && p["elapsed"] == 0.2
                && p["menu"] == true
        );
        assert!(session(&json!({"phase":"replay","loss":"hidden"}))["pause"] == true);
        assert_eq!(
            request(&json!({"mode":"click","phase":"playing","type":"pointerup","consumed":true})),
            json!(true)
        );
    }
    #[test]
    fn xr_gestures_have_one_deadline_and_half_open_bounds() {
        let mut q = json!({"ready":true,"trusted":true,"supported":true,"type":"pointerup","x":4,"y":1,"nodes":[{"interactive":true,"xr":"enter","bounds":{"x":0,"y":0,"width":4,"height":4}}]});
        assert!(headset(&q)["enter"] == false);
        q["x"] = json!(3.5);
        assert!(headset(&q)["enter"] == true);
        q["age"] = json!(4999);
        assert!(headset(&q)["pending"] == true);
        q["age"] = json!(5000);
        assert!(headset(&q)["enter"] == true && headset(&q)["clear"] == true);
    }
}
