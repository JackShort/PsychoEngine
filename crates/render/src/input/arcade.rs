//! Controls for projects with a single-seat presentation. They use the same
//! chords, per-source queue, stick dead zones and reserved keys as the full UI.
mod dashboard;
mod flow;
mod shell;
use super::radial;
use serde_json::{Value, json};
use world::controls::Chord;

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn number(v: &Value) -> f64 {
    v.as_f64().unwrap_or_default()
}
fn array(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}
fn key_name(code: &str) -> String {
    code.split('+')
        .map(|part| match part {
            "ArrowUp" => "↑",
            "ArrowDown" => "↓",
            "ArrowLeft" => "←",
            "ArrowRight" => "→",
            "ShiftLeft" => "Shift",
            "ShiftRight" => "R Shift",
            "Control" => "Ctrl",
            "ControlLeft" => "L Ctrl",
            "ControlRight" => "R Ctrl",
            "AltLeft" => "L Alt",
            "AltRight" => "R Alt",
            "MetaLeft" => "L Meta",
            "MetaRight" => "R Meta",
            "Mouse0" => "Left click",
            "Mouse1" => "Middle click",
            "Mouse2" => "Right click",
            "Mouse3" => "Mouse 4",
            "Mouse4" => "Mouse 5",
            "Equal" => "+",
            "Minus" => "−",
            "Period" => ".",
            "Comma" => ",",
            "Slash" => "/",
            "Backslash" => "\\",
            "BracketLeft" => "[",
            "BracketRight" => "]",
            s => s
                .strip_prefix("Key")
                .or_else(|| s.strip_prefix("Digit"))
                .unwrap_or(s),
        })
        .collect::<Vec<_>>()
        .join("+")
}
fn pointer_name(button: &Value) -> &'static str {
    match button.as_u64() {
        Some(0) => "Left click",
        Some(1) => "Middle click",
        Some(2) => "Right click",
        _ => "",
    }
}
fn chosen_keys(raw: &Value, override_key: &Value) -> Vec<String> {
    let mut base: Vec<_> = raw
        .as_array()
        .map_or_else(|| std::slice::from_ref(raw), Vec::as_slice)
        .iter()
        .filter_map(|s| Chord::parse(text(s)).ok().map(|c| c.name()))
        .collect();
    if let Ok(chord) = Chord::parse(text(override_key)) {
        if base.is_empty() {
            base.push(chord.name())
        } else {
            base[0] = chord.name()
        }
    }
    let mut unique = Vec::new();
    for key in base {
        if !unique.contains(&key) {
            unique.push(key)
        }
    }
    unique
}
fn bindings(q: &Value) -> Vec<Value> {
    let controls = &q["controls"];
    let remap = &q["remap"];
    let mut list: Vec<Value> = vec![];
    let mut add = |id: &str, sign: i32, label: &str, keys: &Value, mut extra: Value| {
        if !world::valid_id(id)
            || list
                .iter()
                .any(|b| b["id"] == id && (b["sign"] == sign || extra["action"] == true))
        {
            return;
        }
        let key = format!("{id}{}", if sign < 0 { "-" } else { "+" });
        extra["id"] = json!(id);
        extra["sign"] = json!(sign);
        extra["label"] = json!(if label.is_empty() { id } else { label });
        extra["keys"] = json!(chosen_keys(keys, &remap[&key]));
        extra["ref"] = json!(key);
        extra.as_object_mut().unwrap().retain(|_, v| !v.is_null());
        list.push(extra);
    };
    let look = controls["look"] == true;
    if controls["move"] != false {
        for (axis, id, sign, label, letter, arrow) in [
            (1, "moveY", -1, "Back", "KeyS", "ArrowDown"),
            (1, "moveY", 1, "Forward", "KeyW", "ArrowUp"),
            (0, "moveX", -1, "Left", "KeyA", "ArrowLeft"),
            (0, "moveX", 1, "Right", "KeyD", "ArrowRight"),
        ] {
            let keys = if look {
                json!([letter])
            } else {
                json!([letter, arrow])
            };
            add(id, sign, label, &keys, json!({"axis":axis}))
        }
    }
    if look {
        for (axis, id, sign, label, key) in [
            (2, "lookX", -1, "Look left", "ArrowLeft"),
            (2, "lookX", 1, "Look right", "ArrowRight"),
            (3, "lookY", -1, "Look down", "ArrowDown"),
            (3, "lookY", 1, "Look up", "ArrowUp"),
        ] {
            add(id, sign, label, &json!(key), json!({"axis":axis}))
        }
    }
    for a in array(&controls["axes"]).iter().take(6) {
        let id = text(&a["id"]);
        let label = a["label"].as_str().filter(|s| !s.is_empty()).unwrap_or(id);
        for (i, sign, axis, direction) in
            [(0usize, -1, "negative", "−"), (1usize, 1, "positive", "+")]
        {
            let name = a["labels"][i]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("{label} {direction}"));
            add(
                id,
                sign,
                &name,
                &a[axis],
                json!({"button":a["buttons"][i],"touch":a["touch"]!=false}),
            )
        }
    }
    let fallback = json!([{"id":"fire","label":"Fire","mouse":0}]);
    let actions = if controls["actions"].is_array() {
        &controls["actions"]
    } else {
        &fallback
    };
    for (i, a) in array(actions).iter().take(16).enumerate() {
        let id = text(&a["id"]);
        let key = if a["key"].is_null() {
            json!(["Space", "KeyE", "ShiftLeft", "KeyR", "KeyF", "KeyQ"].get(i))
        } else {
            a["key"].clone()
        };
        let button = if a["button"].is_null() {
            json!([0, 2, 1, 3, 4, 5].get(i))
        } else {
            a["button"].clone()
        };
        add(
            id,
            1,
            text(&a["label"]),
            &key,
            json!({"button":button,"mouse":a["mouse"],"touch":a["touch"]!=false,"action":true}),
        )
    }
    list
}
fn conflict(rows: &[Value], key: &str, code: &str) -> String {
    let Ok(chord) = Chord::parse(code) else {
        return "Choose a key, modifier or combination.".into();
    };
    for slot in chord.slots() {
        let mut found = None;
        for row in rows {
            if found.is_none()
                && array(&row["keys"])
                    .iter()
                    .any(|k| Chord::parse(text(k)).is_ok_and(|c| c.slots().contains(&slot)))
            {
                found = Some(row)
            }
            if row["mouse"]
                .as_u64()
                .is_some_and(|m| format!("mouse {m}") == slot)
            {
                found = Some(row)
            }
        }
        if let Some(row) = found.filter(|b| b["ref"] != key) {
            return format!("{} is assigned to {}.", key_name(code), text(&row["label"]));
        }
    }
    String::new()
}
fn prompt(b: &Value, device: &str, names: &Value) -> String {
    match device {
        "touch" => text(&b["label"]).into(),
        "gamepad" => b["button"]
            .as_u64()
            .map(|i| text(&names[i as usize]).to_string())
            .unwrap_or_default(),
        _ => {
            let key = key_name(text(&b["keys"][0]));
            if key.is_empty() {
                pointer_name(&b["mouse"]).into()
            } else {
                key
            }
        }
    }
}
#[derive(Default)]
pub struct ArcadeControls {
    flow: flow::ArcadeFlow,
    bindings: Vec<Value>,
    walks: bool,
    looks: bool,
    pad: Option<i64>,
    held: Vec<bool>,
    blocked: [bool; 2],
    axes: Value,
    joy: Option<[f64; 2]>,
    drag: [f64; 2],
    consumed: [f64; 2],
    buttons: u32,
}
impl ArcadeControls {
    fn release_pad(&mut self) {
        self.pad = None;
        self.axes = json!({});
        self.held.clear();
        self.blocked = [true, true]
    }
    fn poll(&mut self, q: &Value) -> Value {
        let pads = array(&q["pads"]);
        let buttons = |v: &Value| {
            array(&v["buttons"])
                .iter()
                .map(|x| *x == true)
                .collect::<Vec<_>>()
        };
        let current = pads.iter().find(|p| p["index"].as_i64() == self.pad);
        let mut out = json!({});
        if current.is_none() && self.pad.is_some() {
            self.release_pad();
            out["disconnect"] = json!(true);
            out["pause"] = json!(q["active"] == true && q["device"] == "gamepad");
        }
        let chosen = current
            .filter(|p| buttons(p).contains(&true))
            .or_else(|| pads.iter().find(|p| buttons(p).contains(&true)))
            .or(current)
            .or_else(|| pads.first());
        let Some(pad) = chosen else { return out };
        let active = q["active"] == true;
        let before = std::mem::replace(&mut self.held, buttons(pad));
        let index = pad["index"].as_i64();
        out["index"] = json!(index);
        if self.pad != index {
            self.pad = index;
            self.blocked = [true, true];
            self.axes = json!({});
            out["changed"] = json!(true);
            return out;
        }
        let down = |i: usize| self.held.get(i) == Some(&true);
        let edge = |i: usize| down(i) && before.get(i) != Some(&true);
        if (0..self.held.len()).any(edge) {
            out["device"] = json!("gamepad")
        }
        if !active {
            if edge(1) {
                out["menu"] = json!("back")
            } else if edge(9) {
                out["menu"] = json!("accept")
            } else if edge(0) {
                out["menu"] = json!("activate")
            } else if edge(12) || edge(13) {
                out["cycle"] = json!(if edge(12) { -1 } else { 1 })
            } else if edge(14) || edge(15) {
                out["adjust"] = json!(if edge(14) { -1 } else { 1 })
            }
            return out;
        }
        if edge(9) {
            out["menu"] = json!("pause");
            return out;
        }
        let mut actions = vec![];
        for b in &self.bindings {
            if let Some(index) = b["button"].as_u64() {
                let i = index as usize;
                if edge(i) || (!down(i) && before.get(i) == Some(&true)) {
                    actions.push(json!([format!("pad:{i}"), b, down(i)]))
                }
            }
        }
        out["actions"] = Value::Array(actions);
        self.axes = json!({});
        let deadzone = q["deadzone"].as_f64().unwrap_or(0.17);
        for (i, key, enabled) in [(0usize, "move", self.walks), (1usize, "look", self.looks)] {
            if !enabled {
                continue;
            }
            let (x, y) = radial(
                number(&pad["axes"][i * 2]),
                -number(&pad["axes"][i * 2 + 1]),
                deadzone,
            );
            if x == 0. && y == 0. {
                self.blocked[i] = false
            }
            if self.blocked[i] {
                continue;
            }
            self.axes[format!("{key}X")] = json!(x);
            self.axes[format!("{key}Y")] = json!(y);
            if x != 0. || y != 0. {
                out["device"] = json!("gamepad")
            }
        }
        out
    }
    fn sample(&mut self, q: &Value) -> Value {
        let mut analog = if self.axes.is_object() {
            self.axes.clone()
        } else {
            json!({})
        };
        if let Some([x, y]) = self.joy {
            analog["moveX"] = json!(x);
            analog["moveY"] = json!(y)
        }
        let dt = number(&q["elapsed"]).clamp(1. / 60., 0.2);
        self.consumed = self.drag.map(|v| (v / dt).clamp(-1., 1.) * dt);
        if self.looks {
            let gain = q["sensitivity"].as_f64().unwrap_or(1.);
            for (i, key) in ["lookX", "lookY"].into_iter().enumerate() {
                let axis = number(&analog[key]) * gain + self.consumed[i] / dt;
                analog[key] = json!(if i == 1 && q["invert"] == true {
                    -axis
                } else {
                    axis
                })
            }
        }
        analog
    }
    /// Consume a device batch. Pending motion is retired only by a committed frame.
    pub fn request(&mut self, q: &Value) -> Value {
        match text(&q["mode"]) {
            "dashboard" => return dashboard::request(q),
            "shell" => return shell::request(q),
            "flow" => return self.flow.request(q),
            "bindings" => return Value::Array(bindings(q)),
            "name" => return json!(key_name(text(&q["code"]))),
            "pointerName" => return json!(pointer_name(&q["button"])),
            "configure" => {
                self.bindings = bindings(q);
                self.walks = q["controls"]["move"] != false;
                self.looks = q["controls"]["look"] == true;
                let mut touch: Vec<_> = self
                    .bindings
                    .iter()
                    .filter(|b| b["touch"] == true)
                    .collect();
                touch.sort_by_key(|b| b["action"] != true);
                return json!({"bindings":self.bindings,"touch":touch,"walks":self.walks});
            }
            "remap" => return json!(conflict(&self.bindings, text(&q["ref"]), text(&q["code"]))),
            "prompt" => {
                let b = self
                    .bindings
                    .iter()
                    .find(|b| b["id"] == q["id"] && b["action"] == true);
                return json!({"binding":b,"label":b.map(|b|prompt(b,text(&q["device"]),&q["names"])).unwrap_or_default()});
            }
            "navigate" => {
                let limit = q["count"].as_i64().unwrap_or(0).clamp(0, i32::MAX as i64);
                if limit == 0 {
                    return Value::Null;
                }
                let current = q["index"].as_i64().unwrap_or(-1).clamp(-1, limit - 1);
                let direction = q["direction"].as_i64().unwrap_or_default().clamp(-1, 1);
                return json!(if q["cycle"] == true {
                    if current < 0 {
                        0
                    } else {
                        (current + direction).rem_euclid(limit)
                    }
                } else {
                    (current + direction).clamp(0, limit - 1)
                });
            }
            "rumble" => {
                return json!((q["seat"].is_null() || q["seat"] == 0) && q["device"] == "gamepad");
            }
            "lockChange" => {
                return json!(q["wasLocked"] == true && q["locked"] != true && q["active"] == true);
            }
            "initialDevice" => {
                return json!(if q["touch"] == true {
                    "touch"
                } else {
                    "keyboard"
                });
            }
            "keyboard" => return json!(q["active"] == true && q["editing"] != true),
            "lock" => {
                return json!(
                    self.looks
                        && q["request"] == true
                        && q["device"] != "touch"
                        && q["locked"] != true
                );
            }
            "reset" => {
                self.release_pad();
                self.joy = None;
                self.buttons = 0;
                self.drag = [0.; 2];
                self.consumed = [0.; 2]
            }
            "disconnect" => {
                self.release_pad();
                return json!(q["active"] == true && q["device"] == "gamepad");
            }
            "poll" => return self.poll(q),
            "mouse" => {
                let current = q["buttons"].as_u64().unwrap_or_default() as u32;
                let changes = current ^ self.buttons;
                self.buttons = current;
                return Value::Array(
                    [1, 4, 2, 8, 16]
                        .into_iter()
                        .enumerate()
                        .filter(|(_, m)| changes & m != 0)
                        .map(|(b, m)| json!([b, current & m != 0]))
                        .collect(),
                );
            }
            "drag" => {
                if !self.looks {
                    return json!(false);
                }
                let scale =
                    1.28 / number(&q["width"]).max(360.) * q["sensitivity"].as_f64().unwrap_or(1.);
                self.drag[0] = (self.drag[0] + number(&q["x"]) * scale).clamp(-0.22, 0.22);
                self.drag[1] = (self.drag[1] - number(&q["y"]) * scale).clamp(-0.22, 0.22);
                return json!(true);
            }
            "stick" => {
                let (w, h) = (number(&q["width"]), number(&q["height"]));
                let (x, y) = radial(
                    (number(&q["x"]) - w / 2.) / (0.36 * w),
                    -(number(&q["y"]) - h / 2.) / (0.36 * h),
                    0.08,
                );
                self.joy = Some([x, y]);
                return json!([x * 0.31 * w, -y * 0.31 * h]);
            }
            "center" => self.joy = None,
            "sample" => return self.sample(q),
            "commit" => {
                for i in 0..2 {
                    self.drag[i] -= self.consumed[i]
                }
            }
            _ => {}
        }
        Value::Null
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn arcade_bindings_have_one_trigger_and_chords_reserve_both_sides() {
        let mut c = ArcadeControls::default();
        let layout=c.request(&json!({"mode":"configure","controls":{"look":true,"actions":[{"id":"jump","key":"Ctrl+KeyX"},{"id":"jump"}]}}));
        assert_eq!(layout["bindings"].as_array().unwrap().len(), 9);
        assert_eq!(layout["bindings"][1]["keys"], json!(["KeyW"]));
        assert_eq!(
            c.request(&json!({"mode":"remap","ref":"lookX+","code":"ControlLeft+KeyX"})),
            "L Ctrl+X is assigned to jump."
        );
    }
    #[test]
    fn arcade_stick_waits_for_neutral_and_drag_waits_for_commit() {
        let mut c = ArcadeControls::default();
        c.request(&json!({"mode":"configure","controls":{"look":true}}));
        let mut pad =
            json!({"mode":"poll","active":true,"pads":[{"index":2,"axes":[1,0],"buttons":[]}]});
        assert_eq!(c.request(&pad)["changed"], true);
        c.request(&pad);
        let sample = json!({"mode":"sample","elapsed":0.1});
        assert_eq!(c.request(&sample)["moveX"], Value::Null);
        pad["pads"][0]["axes"][0] = json!(0);
        c.request(&pad);
        pad["pads"][0]["axes"][0] = json!(1);
        c.request(&pad);
        c.request(&json!({"mode":"drag","x":300,"width":980}));
        let once = c.request(&sample);
        assert_eq!(once["moveX"], 1.);
        assert_eq!(once["lookX"], 1.);
        assert_eq!(once, c.request(&sample));
        c.request(&json!({"mode":"commit"}));
        c.request(&json!({"mode":"commit"}));
        assert!(number(&c.request(&sample)["lookX"]) < 0.21);
    }
}
