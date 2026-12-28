//! Tracked controls. Reference spaces, poses, gamepads and hand joints arrive
//! as device records. Only the quantized frame enters the simulation tape.
mod sensors;
use super::radial;
use serde_json::{Value, json};

fn number(v: &Value) -> f64 {
    v.as_f64().unwrap_or_default()
}
fn rounded(v: f64, scale: f64) -> f64 {
    (v * scale + 0.5).floor() / scale
}
fn pos(v: f64) -> f64 {
    rounded(v, 10000.)
}
fn axis(v: &Value) -> f64 {
    rounded(number(v).clamp(-1., 1.), 1000.)
}
fn unit(v: &Value) -> f64 {
    rounded(number(v).clamp(0., 1.), 1000.)
}
fn button_mask(v: &Value) -> u32 {
    v["buttons"].as_u64().unwrap_or_default() as u32
}
fn pose(v: &Value) -> Option<Value> {
    let p = v["position"].as_array()?;
    let o = v["orientation"].as_array()?;
    if p.len() != 3 || o.len() != 4 {
        return None;
    }
    let position: Vec<_> = p
        .iter()
        .map(|n| pos(number(n).clamp(-1000., 1000.)))
        .collect();
    let norm = o.iter().map(|n| number(n).powi(2)).sum::<f64>().sqrt();
    let orientation = if norm > 1e-8 {
        o.iter().map(|n| pos(number(n) / norm)).collect::<Vec<_>>()
    } else {
        vec![0., 0., 0., 1.]
    };
    Some(json!({"position":position,"orientation":orientation}))
}
fn quantized_controller(v: &Value) -> Value {
    let mut out = json!({
        "trigger":unit(&v["trigger"]),"squeeze":unit(&v["squeeze"]),
        "thumbstick":[axis(&v["thumbstick"][0]),axis(&v["thumbstick"][1])],
        "buttons":button_mask(v),"select":v["select"]==true,"squeezePressed":v["squeezePressed"]==true
    });
    for key in ["aim", "grip"] {
        if let Some(p) = pose(&v[key]) {
            out[key] = p
        }
    }
    let hand = &v["hand"];
    if let (Some(wrist), Some(thumb), Some(index)) = (
        pose(&hand["wrist"]),
        pose(&hand["thumbTip"]),
        pose(&hand["indexTip"]),
    ) {
        out["hand"] = json!({"wrist":wrist,"thumbTip":thumb,"indexTip":index,"pinch":unit(&hand["pinch"]),"pinching":hand["pinching"]==true})
    }
    out
}
fn quantized(meta: &Value) -> Value {
    if !meta.is_object() {
        return Value::Null;
    }
    let mut out = json!({"space":if meta["space"]=="local-floor" {"local-floor"}else{"local"},"yawOffset":pos(number(&meta["yawOffset"]).clamp(-100.,100.))});
    if let Some(head) = pose(&meta["head"]) {
        out["head"] = head
    }
    for hand in ["left", "right"] {
        let ctrl = &meta["inputs"][hand];
        if ctrl.is_object() {
            out[hand] = quantized_controller(ctrl)
        }
    }
    out
}
fn ray(v: &Value) -> Option<Value> {
    let p = v["position"].as_array()?;
    if p.len() != 3 {
        return None;
    }
    let q = &v["orientation"];
    let (x, y, z, w) = (
        number(&q[0]),
        number(&q[1]),
        number(&q[2]),
        q[3].as_f64().unwrap_or(1.),
    );
    let mut d = [
        -2. * (x * z + w * y),
        -2. * (y * z - w * x),
        -(1. - 2. * (x * x + y * y)),
    ];
    let n = d.iter().map(|x| x * x).sum::<f64>().sqrt();
    if n > 1e-8 {
        for c in &mut d {
            *c = pos(*c / n)
        }
    } else {
        d = [0., 0., -1.]
    }
    Some(
        json!({"space":"xr","origin":[pos(number(&p[0])),pos(number(&p[1])),pos(number(&p[2]))],"direction":d}),
    )
}
fn bits(v: &Value) -> u32 {
    button_mask(v)
        | ((v["select"] == true) as u32) << 6
        | ((v["squeezePressed"] == true) as u32) << 7
}

#[derive(Default)]
struct Side {
    held: u32,
    blocked: u32,
}
#[derive(Default)]
struct Edge {
    down: bool,
    pressed: bool,
    released: bool,
}
#[derive(Default)]
struct Output {
    actions: Vec<Value>,
    events: Vec<Value>,
    analog: Value,
    pointer: Value,
    snap: Value,
    pulse: Value,
}
impl Output {
    fn packet(self, xr: Value) -> Value {
        json!({"sample":{"analog":self.analog,"xr":xr,"pointer":self.pointer,"pulse":self.pulse},"actions":self.actions,"events":self.events,"snap":self.snap})
    }
}

#[derive(Default)]
pub(super) struct Tracked {
    sides: [Side; 2],
    menu: Option<bool>,
    bindings: Vec<(String, Value)>,
    left_preferred: bool,
    pointer_hand: Option<&'static str>,
    snap_held: bool,
    snap_time: Option<f64>,
}
impl Tracked {
    fn release(&mut self, prefix: &str, out: &mut Output) {
        self.bindings.retain(|(name, binding)| {
            if !name.starts_with(prefix) {
                return true;
            }
            out.actions.push(json!([name, binding, false]));
            false
        })
    }
    fn cancel(&mut self, device: &str, out: &mut Output) {
        if let Some(hand) = self.pointer_hand.take() {
            out.events.push(json!({"type":"pointercancel","id":format!("xr-{hand}"),"device":device,"hand":hand}));
        }
    }
    fn buttons(&mut self, q: &Value, side: usize, ctrl: &Value, out: &mut Output) -> Edge {
        let name = if side == 0 { "left" } else { "right" };
        if !ctrl.is_object() {
            self.sides[side] = Side::default();
            self.release(&format!("xr.{name}."), out);
            return Edge::default();
        }
        let state = &mut self.sides[side];
        let raw = bits(ctrl);
        state.blocked &= raw;
        let held = raw & !state.blocked;
        let before = std::mem::replace(&mut state.held, held);
        let pressed = held & !before;
        let released = before & !held;
        if pressed & 32 != 0 && q["route"] == true {
            out.events.push(json!({"type":"gamepad","key":"Back"}))
        }
        if q["menu"] != true && q["queue"] == true {
            let buttons = q["map"]["bindings"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            for (bit, key) in [(0, 0), (1, 1), (4, 0)] {
                if (pressed | released) & (1 << bit) == 0 {
                    continue;
                }
                let button = if side == 0 { key + 2 } else { key };
                let Some(binding) = buttons.iter().find(|b| b["button"] == button) else {
                    continue;
                };
                let source = format!("xr.{name}.{bit}");
                let down = held & (1 << bit) != 0;
                out.actions.push(json!([source, binding, down]));
                self.bindings.retain(|(n, _)| n != &source);
                if down {
                    self.bindings.push((source, binding.clone()))
                }
            }
        }
        let down = held & 65 != 0;
        let previous = before & 65 != 0;
        Edge {
            down,
            pressed: down && !previous,
            released: !down && previous,
        }
    }
    fn sticks(&mut self, q: &Value, left: &Value, right: &Value, out: &mut Output) {
        let map = &q["map"];
        let comfort = &q["comfort"];
        if let Some(xy) = left["thumbstick"]
            .as_array()
            .filter(|a| a.len() >= 2 && map["move"] != false)
        {
            let (x, y) = radial(
                number(&xy[0]),
                number(&xy[1]),
                map["moveDeadzone"].as_f64().unwrap_or(0.17),
            );
            if x != 0. {
                out.analog["moveX"] = json!(x)
            }
            if y != 0. {
                out.analog["moveY"] = json!(-y)
            }
        }
        let Some(xy) = right["thumbstick"].as_array().filter(|a| a.len() >= 2) else {
            return;
        };
        let x = number(&xy[0]);
        if comfort["snapTurn"] == true {
            let deadzone = comfort["snapDeadzone"]
                .as_f64()
                .unwrap_or(0.65)
                .clamp(0.2, 0.95);
            let time = number(&q["time"]);
            let cooldown = comfort["snapCooldownMs"].as_f64().unwrap_or(250.).max(0.);
            if x.abs() < deadzone * 0.6 {
                self.snap_held = false
            } else if !self.snap_held
                && x.abs() >= deadzone
                && self.snap_time.is_none_or(|last| time - last >= cooldown)
            {
                let direction = if x < 0. { -1 } else { 1 };
                let angle = comfort["snapAngleDeg"]
                    .as_f64()
                    .filter(|v| *v != 0.)
                    .unwrap_or(30.);
                self.snap_held = true;
                self.snap_time = Some(time);
                out.snap = json!([direction, angle * std::f64::consts::PI / 180.]);
                out.pulse = json!({"xrSnapTurn":direction});
            }
        } else if map["look"] == true {
            let (x, y) = radial(
                x,
                number(&xy[1]),
                map["lookDeadzone"].as_f64().unwrap_or(0.17),
            );
            if x != 0. {
                out.analog["lookX"] = json!(x)
            }
            if y != 0. {
                out.analog["lookY"] = json!(if map["invertY"] == true { y } else { -y })
            }
        }
    }
    fn pointer(&mut self, meta: &Value, hand: &'static str, edge: &Edge, out: &mut Output) {
        let ctrl = &meta["inputs"][hand];
        let device = if !ctrl.is_object() {
            "xr-gaze"
        } else if ctrl["hand"].is_object() && !ctrl["grip"].is_object() {
            "xr-hand"
        } else {
            "xr-controller"
        };
        if self.pointer_hand != Some(hand) {
            self.cancel(device, out)
        }
        let pose = if ctrl["aim"].is_object() {
            &ctrl["aim"]
        } else {
            &meta["head"]
        };
        let Some(ray) = ray(pose) else {
            self.cancel(device, out);
            return;
        };
        let id = format!("xr-{hand}");
        out.pointer =
            json!({"active":true,"hand":hand,"device":device,"pressed":edge.down,"ray":ray});
        let event = |kind| json!({"type":kind,"id":id,"hand":hand,"device":device,"xrRay":ray});
        out.events.push(event("pointermove"));
        if edge.pressed || (edge.released && self.pointer_hand.is_some()) {
            self.pointer_hand = edge.pressed.then_some(hand);
            let mut e = event(if edge.pressed {
                "pointerdown"
            } else {
                "pointerup"
            });
            e["button"] = json!(0);
            out.events.push(e);
        }
        let scroll = number(&ctrl["thumbstick"][1]);
        if scroll.abs() >= 0.25 {
            let mut e = event("wheel");
            e["delta"] = json!((scroll * 48. + 0.5).floor());
            out.events.push(e);
        }
    }
    pub(super) fn request(&mut self, q: &Value) -> Value {
        let meta = &q["meta"];
        if q["mode"] == "quantize" {
            return quantized(meta);
        }
        if let Some(mode) = q["mode"].as_str().filter(|mode| *mode != "poll") {
            return sensors::request(mode, q);
        }
        let mut out = Output {
            analog: json!({}),
            ..Default::default()
        };
        if !meta.is_object() {
            if q["route"] == true {
                self.cancel("xr-controller", &mut out)
            }
            self.release("", &mut out);
            *self = Self {
                left_preferred: self.left_preferred,
                ..Default::default()
            };
            return out.packet(Value::Null);
        }
        let (left, right) = (&meta["inputs"]["left"], &meta["inputs"]["right"]);
        let menu = q["menu"] == true;
        if self.menu != Some(menu) {
            self.release("", &mut out);
            if self.menu.is_some() {
                for (s, ctrl) in self.sides.iter_mut().zip([left, right]) {
                    let raw = bits(ctrl);
                    s.held = raw;
                    s.blocked = raw;
                }
            }
            self.menu = Some(menu);
        }
        let a = self.buttons(q, 0, left, &mut out);
        let b = self.buttons(q, 1, right, &mut out);
        if a.pressed {
            self.left_preferred = true
        } else if b.pressed {
            self.left_preferred = false
        } else if left.is_object() != right.is_object() {
            self.left_preferred = left.is_object()
        }
        if !menu {
            self.sticks(q, left, right, &mut out)
        }
        if q["uiActive"] == true && q["route"] == true {
            if self.left_preferred && left.is_object() {
                self.pointer(meta, "left", &a, &mut out)
            } else if right.is_object() {
                self.pointer(meta, "right", &b, &mut out)
            } else if left.is_object() {
                self.pointer(meta, "left", &a, &mut out)
            } else {
                self.pointer(meta, "head", &Edge::default(), &mut out)
            }
        } else if q["route"] == true {
            self.cancel("xr-controller", &mut out)
        }
        out.packet(quantized(meta))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tracked_hands_release_on_menu_and_detach() {
        let mut s = Tracked::default();
        let mut q = json!({"route":true,"queue":true,"uiActive":true,"meta":{"inputs":{"right":{"buttons":1,"aim":{"position":[0,2,0],"orientation":[0,0,0,1]}}}},"map":{"bindings":[{"id":"fire","button":0}]}});
        let first = s.request(&q);
        assert_eq!(first["actions"][0][2], true);
        assert_eq!(first["events"][1]["type"], "pointerdown");
        q["menu"] = json!(true);
        let menu = s.request(&q);
        assert_eq!(menu["actions"][0][2], false);
        assert_eq!(menu["events"][1]["type"], "pointerup");
        assert_eq!(s.request(&q)["events"].as_array().unwrap().len(), 1);
    }
}
