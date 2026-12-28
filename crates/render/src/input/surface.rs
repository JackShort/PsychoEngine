//! Decisions made between a browser device event and the portable input and UI queues.
//! The caller owns DOM handles, pointer capture, trusted user activation and the clock.
mod actions;
mod lifecycle;
mod lock;
use super::{Modifiers, PlayerInput, interaction};
use serde_json::{Value, json};

#[derive(Default)]
pub(super) struct Surface {
    presses: interaction::Presses,
    cursor: lock::PointerLock,
    tracked: super::tracked::Tracked,
    arcade: super::arcade::ArcadeControls,
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}
fn flag(v: &Value) -> bool {
    v.as_bool().unwrap_or(false)
}
fn number(v: &Value) -> f64 {
    v.as_f64().unwrap_or_default()
}
fn modifiers(input: &PlayerInput, v: &Value) -> Modifiers {
    input.modifiers(Modifiers::flags(
        flag(&v["shift"]),
        flag(&v["ctrl"]),
        flag(&v["alt"]),
        flag(&v["meta"]),
    ))
}

fn subtick(v: &Value) -> Option<f64> {
    let elapsed = v["time"].as_f64()? - v["lastTick"].as_f64()?;
    Some((elapsed / (1000. / 60.)).clamp(0., 0.999))
}

fn capture(input: &mut PlayerInput, v: &Value, down: bool) -> Value {
    let key = input.capture_key(text(&v["code"]), down, modifiers(input, v));
    match key.as_deref() {
        None => json!({}),
        Some("Escape") => json!({"cancel":true}),
        Some("Backspace") => json!({"bind":null}),
        Some(code) => json!({"bind":code}),
    }
}

fn key_down(input: &mut PlayerInput, v: &Value) -> Value {
    let key = text(&v["code"]);
    let repeat = flag(&v["repeat"]);
    let ctrl = flag(&v["ctrl"]);
    let meta = flag(&v["meta"]);
    let alt = flag(&v["alt"]);
    let chord = ctrl || meta;
    let system = chord || alt;
    if flag(&v["listening"]) {
        let mut out = if repeat {
            json!({})
        } else {
            capture(input, v, true)
        };
        out["prevent"] = json!(!system);
        return out;
    }
    let editing = flag(&v["editing"]);
    if editing && flag(&v["editor"]) {
        if let Some((code, control)) = interaction::editor_key(key, ctrl, alt, meta) {
            return json!({"prevent":true,"editor":code,"control":control});
        }
    }
    let held = modifiers(input, v);
    let bound = flag(&v["playing"]) && input.bound_with(key, held);
    let mut out = json!({});
    if bound && !repeat {
        input.set_subtick(subtick(v));
        input.key_with(key, true, held);
        input.set_subtick(None);
        out["report"] = json!(true);
    }
    // Modified bindings may observe a press even when the OS owns its shortcut.
    let popup = interaction::popup(key, ctrl, alt, meta, editing);
    if system && !popup && Modifiers::code(key).is_none() {
        return out;
    }
    if key == "Escape" {
        if flag(&v["locked"]) {
            out["prevent"] = json!(true);
            out["pause"] = json!(true);
            return out;
        }
        if v["sinceRelease"].as_f64().is_some_and(|t| t < 150.) {
            return out;
        }
    }
    if !editing {
        out["arm"] = json!(true);
    }
    let character = text(&v["character"]);
    let printable = character.encode_utf16().count() == 1;
    if editing && printable {
        return out;
    }
    if matches!(key, "Tab" | "Space" | "Enter" | "Backspace") || key.starts_with("Arrow") {
        out["prevent"] = json!(true);
    }
    if repeat || bound {
        return out;
    }
    out["key"] = json!(key);
    if key != "Escape" {
        out["gesture"] = json!(true);
    }
    if printable && character != " " {
        out["text"] = json!(character);
    }
    out
}

fn camera(v: &Value) -> Option<Value> {
    let id = text(&v["id"]);
    let lens = if id.is_empty() {
        &v["lens"]
    } else {
        &v["cameras"][id]
    };
    let cut = flag(&v["cut"]);
    if !lens.is_object() {
        return Some(json!({"cut":cut, "default":true}));
    }
    let selected = interaction::presentation_lens(lens)?;
    Some(json!({"cut":cut,"camera":selected}))
}

impl Surface {
    pub(super) fn request(&mut self, input: &mut PlayerInput, v: &Value) -> Value {
        match text(&v["kind"]) {
            "actions" => actions::request(v),
            "pointerLock" => self.cursor.request(v),
            "wheel" => json!(super::pointer::wheel(number(&v["delta"]),v["units"].as_u64().unwrap_or(0),number(&v["page"]))),
            "mouseBinding" => {
                if !["shift","ctrl","alt","meta"].iter().any(|k|flag(&v[*k])) {return Value::Null;}
                let key = format!("Mouse{}",v["button"].as_i64().unwrap_or(-1));
                let mut event = v.clone();
                event["code"] = json!(key);
                capture(input,&event,true)
            }
            "lifecycle" => lifecycle::request(v),
            "tracked" => self.tracked.request(v),
            "arcade" => self.arcade.request(v),
            "key" => key_down(input, v),
            "capture" => capture(input, v, flag(&v["down"])),
            "entry" => match text(&v["inputType"]) {
                "deleteContentBackward" => json!({"key":"Backspace"}),
                "deleteContentForward" | "deleteByCut" => json!({"key":"Delete"}),
                "insertLineBreak" => json!({"key":"Enter"}),
                _ if !text(&v["text"]).is_empty() => json!({"text":v["text"]}),
                _ => json!({}),
            },
            "button" => {
                let down = flag(&v["down"]);
                if down {
                    input.set_subtick(subtick(v));
                }
                input.button_with(
                    v["button"].as_i64().unwrap_or(0),
                    None,
                    down,
                    modifiers(input, v),
                );
                if down {
                    input.set_subtick(None);
                }
                json!({})
            }
            "click" => {
                let (x, y, time) = (number(&v["x"]), number(&v["y"]), number(&v["time"]));
                let button = v["button"].as_i64().unwrap_or(0);
                let count = self.presses.next(time, x, y, button);
                json!({"clicks":count})
            }
            "camera" => camera(v).unwrap_or_else(|| json!({"error":"Invalid camera lens"})),
            "axis" => {
                let name = text(&v["name"]);
                if !world::valid_id(name) {
                    return json!({});
                }
                input.axis(name, number(&v["value"]).clamp(-1., 1.));
                json!({"report":true})
            }
            "rebind" => {
                input.clear_capture();
                let d = &v["request"];
                if flag(&d["listen"]) && v["refs"].as_array().is_some_and(|a| a.contains(&d["ref"]))
                {
                    json!({"listening":d["ref"]})
                } else if flag(&d["reset"])
                    || d["remap"].is_object()
                    || (!text(&d["ref"]).is_empty() && d.get("key").is_some())
                {
                    json!({"send":true})
                } else {
                    json!({"error":"Expected a binding reference and key"})
                }
            }
            "phase" => {
                if let Some(next) = interaction::transition(
                    text(&v["command"]),
                    text(&v["phase"]),
                    text(&v["previous"]),
                    number(&v["tick"]) < number(&v["until"]),
                ) {
                    json!({"phase":next})
                } else {
                    json!({})
                }
            }
            "speed" => json!({"speed":interaction::speed(number(&v["rate"]))}),
            _ => json!({}),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::Order;

    #[test]
    fn editor_and_shortcuts_keep_their_owners() {
        let mut input = PlayerInput::new(Order::Arrival);
        let mut surface = Surface::default();
        let mut ask = |q: Value| surface.request(&mut input, &q);
        assert_eq!(
            ask(json!({"kind":"key","editor":true,"editing":true,"meta":true,"code":"ArrowDown"})),
            json!({"prevent":true,"editor":"End","control":true})
        );
        assert_eq!(
            ask(json!({"kind":"key","code":"KeyS","ctrl":true})),
            json!({})
        );
        assert_eq!(
            ask(json!({"kind":"key","code":"Escape","sinceRelease":149})),
            json!({})
        );
        assert_eq!(
            ask(json!({"kind":"key","code":"Escape","locked":true})),
            json!({"prevent":true,"pause":true})
        );
    }

    #[test]
    fn clip_limits_and_click_sequences() {
        let mut input = PlayerInput::new(Order::Arrival);
        let mut surface = Surface::default();
        for (time, clicks) in [(1, 1), (2, 2), (3, 3), (4, 1), (454, 1)] {
            assert_eq!(
                surface.request(&mut input, &json!({"kind":"click","time":time})),
                json!({"clicks":clicks})
            );
        }
        let mut q = json!({"kind":"camera","lens":{"eye":[0,0,0],"target":[0,0,1],"fov":55,"nearMeters":1,"farMeters":1}});
        assert_eq!(camera(&q), None);
        q["lens"]["farMeters"] = json!(500.);
        assert_eq!(camera(&q).unwrap()["camera"]["roll"], 0);
        q["lens"]["target"] = json!([0, 0, 0]);
        assert_eq!(camera(&q), None);
    }
}
