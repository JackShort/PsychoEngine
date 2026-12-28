//! Asynchronous relative input. A request has a unique, monotonically
//! increasing number. Only a matching grant can turn a request into a drag.
//! The adapter supplies the document's ownership and performs the OS calls.
use super::{actions, flag, number, text};
use crate::input::pointer::Drag;
use serde_json::{Value, json};

type Point = Drag<()>;
#[derive(Clone, Copy)]
struct Restore {
    mode: &'static str,
    cancel: bool,
}
pub(super) struct PointerLock {
    mode: &'static str,
    active: bool,
    armed: bool,
    acquired: bool,
    attempts: u64,
    pending: Option<u64>,
    error: Option<String>,
    held: Option<Point>,
    restore: Option<Restore>,
}
impl Default for PointerLock {
    fn default() -> Self {
        Self {
            mode: "visible",
            active: false,
            armed: false,
            acquired: false,
            attempts: 0,
            pending: None,
            error: None,
            held: None,
            restore: None,
        }
    }
}
fn point(d: Point) -> Value {
    json!({"id":d.id,"button":d.button,"x":d.at[0],"y":d.at[1]})
}
impl PointerLock {
    fn loss(&self) -> Value {
        json!({"temporary":self.restore.is_some(),"cancelOnLoss":self.restore.is_some_and(|r|r.cancel)})
    }
    fn view(&self, q: &Value, out: &Value) -> Value {
        let locked =
            self.active && self.mode == "captured" && flag(&q["owns"]) && !flag(&out["exit"]);
        let actual = if locked {
            "captured"
        } else if self.active && self.mode != "visible" {
            "hidden"
        } else {
            "visible"
        };
        json!({"mode":self.mode,"actual":actual,"supported":flag(&q["supported"]),"locked":locked,
            "pending":self.pending.is_some(),"error":self.error,"attempts":self.attempts})
    }
    fn unlock(&mut self, q: &Value, out: &mut Value) {
        self.pending = None;
        self.acquired = false;
        if flag(&q["owns"]) {
            out["exit"] = json!(true);
        }
    }
    fn restore(&mut self, q: &Value, out: &mut Value) {
        if let Some(saved) = self.restore.take() {
            self.unlock(q, out);
            self.mode = saved.mode;
            self.error = None;
        }
    }
    fn release(&mut self, q: &Value, out: &mut Value) {
        self.restore(q, out);
        self.active = false;
        self.held = None;
        self.armed = false;
        self.error = None;
        self.unlock(q, out);
    }
    fn fail(&mut self, q: &Value, out: &mut Value, error: &str) {
        self.pending = None;
        self.error = Some(error.to_owned());
        out["report"] = self.view(q, out);
        self.restore(q, out);
    }
    fn sync(&mut self, q: &Value, out: &mut Value) {
        if !self.active
            || self.mode != "captured"
            || flag(&q["owns"])
            || self.pending.is_some()
            || self.error.is_some()
        {
            return;
        }
        if !flag(&q["supported"]) {
            self.fail(q, out, "unsupported");
            return;
        }
        if !self.armed {
            return;
        }
        self.armed = false;
        if flag(&q["occupied"]) || q["activation"] == false {
            return;
        }
        self.attempts += 1;
        self.pending = Some(self.attempts);
        out["ask"] = json!(self.attempts);
    }
    pub(super) fn request(&mut self, q: &Value) -> Value {
        let mut out = json!({});
        let button = q["button"].as_i64().unwrap_or(-1);
        let owns = flag(&q["owns"]);
        match text(&q["mode"]) {
            "arm" => {
                if let Some(armed) = actions::arm(q).as_bool() {
                    self.armed = armed;
                }
                return Value::Null;
            }
            "set" => {
                let mode = match text(&q["cursor"]) {
                    "visible" => "visible",
                    "hidden" => "hidden",
                    "captured" => "captured",
                    _ => return Value::Null,
                };
                self.restore = None;
                if self.mode != mode {
                    if self.mode == "captured" {
                        self.unlock(q, &mut out);
                    }
                    self.mode = mode;
                    self.error = None;
                    self.sync(q, &mut out);
                }
            }
            "sync" => {
                if flag(&q["active"]) {
                    self.active = true;
                    self.sync(q, &mut out);
                } else if self.active {
                    self.release(q, &mut out);
                }
            }
            "press" => {
                if q["device"] != "mouse" || owns {
                    return Value::Null;
                }
                let kind = text(&q["type"]);
                let d = Point {
                    id: q["id"].as_i64().unwrap_or(0),
                    button,
                    at: [number(&q["x"]), number(&q["y"])],
                    mods: (),
                };
                let prior = self.held.is_some();
                let buttons = q["buttons"].as_u64().and_then(|b| u32::try_from(b).ok());
                if let Some(up) = Point::observe(&mut self.held, kind, d, buttons) {
                    out["up"] = point(up);
                }
                if prior && self.held.is_none() {
                    self.restore(q, &mut out);
                } else if kind != "pointerdown" {
                    return Value::Null;
                }
            }
            "drag" => {
                if !Point::eligible(self.held, self.active, self.mode == "captured", button) {
                    return Value::Null;
                }
                self.restore = Some(Restore {
                    mode: self.mode,
                    cancel: flag(&q["cancelOnLoss"]),
                });
                self.mode = "captured";
                self.error = None;
                self.sync(q, &mut out);
                if self.pending.is_none() && !self.acquired {
                    self.restore(q, &mut out);
                }
            }
            "motion" => {
                if owns && self.restore.is_some() {
                    if let Some(d) = self.held.as_mut() {
                        return point(d.motion(number(&q["dx"]), number(&q["dy"])));
                    }
                }
                return Value::Null;
            }
            "end" => {
                let Some(d) = self.held.filter(|d| d.button == button) else {
                    return Value::Null;
                };
                if owns && self.restore.is_some() {
                    out["up"] = point(d);
                }
                self.held = None;
                self.restore(q, &mut out);
            }
            "reject" => {
                if self.pending.is_none() || q["attempt"].as_u64() != self.pending {
                    return Value::Null;
                }
                self.fail(q, &mut out, text(&q["error"]));
            }
            "changed" | "granted" => {
                if q["mode"] == "granted" && q["attempt"].as_u64() != self.pending {
                    if owns && (!self.active || self.mode != "captured") {
                        out["exit"] = json!(true);
                    } else {
                        return Value::Null;
                    }
                } else if owns {
                    if self.acquired {
                        return Value::Null;
                    }
                    if self.active && self.mode == "captured" && self.pending.take().is_some() {
                        self.acquired = true;
                        self.error = None;
                        out["report"] = self.view(q, &out);
                    } else {
                        self.unlock(q, &mut out);
                    }
                } else if self.acquired {
                    out["lost"] = self.loss();
                    self.acquired = false;
                    self.armed = false;
                    self.held = None;
                    self.restore(q, &mut out);
                } else {
                    return Value::Null;
                }
            }
            "release" => self.release(q, &mut out),
            _ => return Value::Null,
        }
        out["view"] = self.view(q, &out);
        out["pending"] = json!(self.pending);
        out["active"] = json!(self.active);
        out["acquired"] = json!(self.acquired);
        out["held"] = self.held.map_or(Value::Null, point);
        out["restore"] = self.restore.map_or(
            Value::Null,
            |r| json!({"mode":r.mode,"cancelOnLoss":r.cancel}),
        );
        out["policy"] = self.loss();
        out
    }
}

#[test]
fn delayed_capture_cannot_revive_a_chord_or_release_a_new_press() {
    let mut c = PointerLock::default();
    c.request(&json!({"mode":"sync","active":true}));
    let down =
        json!({"mode":"press","device":"mouse","type":"pointerdown","id":1,"button":2,"buttons":2});
    let arm = json!({"mode":"arm","trusted":true,"type":"pointerdown","device":"mouse"});
    let drag = json!({"mode":"drag","button":2,"supported":true,"cancelOnLoss":true});
    c.request(&down);
    c.request(&arm);
    let up=c.request(&json!({"mode":"press","device":"mouse","type":"pointermove","id":1,"button":2,"buttons":1}));
    assert_eq!(up["up"]["button"], 2);
    assert!(c.request(&drag).is_null());
    c.request(&down);
    c.request(&arm);
    assert_eq!(c.request(&drag)["ask"], 1);
    c.request(&json!({"mode":"end","button":2}));
    c.request(&down);
    c.request(&arm);
    assert_eq!(c.request(&drag)["ask"], 2);
    assert!(
        c.request(&json!({"mode":"reject","attempt":1,"error":"old"}))
            .is_null()
    );
    assert_eq!(
        c.request(&json!({"mode":"granted","attempt":2,"owns":true}))["view"]["locked"],
        true
    );
    assert_eq!(
        c.request(&json!({"mode":"changed"}))["lost"]["cancelOnLoss"],
        true
    );
}
