//! A multiplayer seat owns only a subset of the game's bindings. The common
//! InputRules queue tracks hardware edges. Here we filter out other seats,
//! coalesce UI events and only send changed levels or one-shot pulses.
use super::session::{list, number, or, text};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct Seat {
    axes: BTreeSet<String>,
    cursor: String,
    look: bool,
    sensitivity: f64,
    invert: bool,
    aim: [f64; 2],
    pulse: Map<String, Value>,
    queue: Vec<Value>,
    last: Option<BTreeMap<String, Value>>,
    ui: bool,
    modal: bool,
    editing: bool,
}
impl Default for Seat {
    fn default() -> Self {
        Self {
            axes: BTreeSet::new(),
            cursor: "visible".into(),
            look: false,
            sensitivity: 1.,
            invert: false,
            aim: [0.; 2],
            pulse: Map::new(),
            queue: Vec::new(),
            last: Some(BTreeMap::new()),
            ui: false,
            modal: false,
            editing: false,
        }
    }
}
fn active(v: &Value) -> bool {
    v["active"] == true && v["focused"] == true && v["hidden"] != true
}
fn player(v: &Value) -> bool {
    v["spectator"] != true
        && v["controller"] == true
        && v["ended"] != true
        && v["disconnected"] != true
}
fn delta(v: &Value, key: &str) -> f64 {
    v[key].as_f64().unwrap_or_default()
}

impl Seat {
    fn configure(&mut self, v: &Value) -> Value {
        *self = Self::default();
        let slot = &v["slot"];
        let mut map = v["map"].clone();
        self.axes = list(&slot["axes"])
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect();
        self.ui = slot["ui"] == true;
        self.look = map["look"] == true;
        self.sensitivity = map["sensitivity"].as_f64().unwrap_or(1.);
        self.invert = map["invertY"] == true;
        if (!self.look || self.axes.contains("lookX") || self.axes.contains("lookY"))
            && !text(&map, "cursor").is_empty()
        {
            self.cursor = text(&map, "cursor").to_owned();
        }
        if let Some(keys) = map["bindings"].as_array_mut() {
            keys.retain(|b| self.axes.contains(text(b, "id")));
        }
        json!({"map":map,"cursor":self.cursor})
    }
    fn in_game(&self, v: &Value) -> bool {
        active(v)
            && !self.modal
            && !self.editing
            && player(v)
            && !matches!(text(v, "clock"), "paused" | "expired")
    }
    fn reset(&mut self) {
        self.aim = [0., 0.];
        self.pulse.clear();
        self.queue.clear();
        self.queue.push(json!({"type":"cancel","source":"device"}));
    }
    fn queue(&mut self, v: &Value) -> Value {
        if v["active"] != true {
            return Value::Null;
        }
        let mut e = v["event"].clone();
        let movement = e["type"] == "pointermove";
        if movement
            && self
                .queue
                .last()
                .is_some_and(|old| old["type"] == "pointermove" && old["id"] == e["id"])
        {
            self.queue.pop();
        }
        let reset = self.queue.len() >= 96;
        if reset {
            if movement {
                return Value::Null;
            }
            self.reset();
        }
        if e.get("source").is_none() {
            e["source"] = json!("device");
        }
        self.queue.push(e);
        json!({"reset":reset})
    }
    fn key(&self, v: &Value, c: &Value) -> Value {
        if c["active"] != true
            || v["composing"] == true
            || v["prevented"] == true
            || v["eligible"] != true
            || self.editing && v["printable"] == true
        {
            return Value::Null;
        }
        let code = text(v, "code");
        let locked = v["locked"] == true && code == "Escape";
        let prevent = code.starts_with("Arrow")
            || matches!(code, "Tab" | "Space" | "Enter" | "Backspace" | "Escape");
        json!({"capture":!self.modal&&!self.editing&&player(c)&&c["hidden"]!=true&&!matches!(text(c,"clock"),"paused"|"expired"),
            "system":v["system"]==true,"pause":locked,"arm":!self.editing,"prevent":prevent,"route":v["repeat"]!=true})
    }
    // A seat sends one bounded sample, including when captured. There is
    // no local-only residual carried through a disconnected interval.
    fn motion(&mut self, v: &Value) {
        if !self.look {
            return;
        }
        let gain = if v["device"] == "touch" { 0.059 } else { 0.034 } * self.sensitivity;
        self.aim[0] = (self.aim[0] + delta(v, "dx") * gain).clamp(-1., 1.);
        self.aim[1] = (self.aim[1] + delta(v, "dy") * gain * if self.invert { 1. } else { -1. })
            .clamp(-1., 1.);
    }
    fn feedback(&mut self, v: &Value, c: &Value) -> Value {
        let packet = &v["packet"];
        let modal = packet["modal"] == true;
        let editing = packet["editing"] == true;
        let reset = modal && !self.modal || editing && !self.editing;
        if reset {
            self.reset();
        }
        self.modal = modal;
        self.editing = editing;
        let mut out = Vec::new();
        let mut withheld = 0;
        let mut count = 0;
        if c["active"] == true {
            if !modal && !editing {
                for (i, e) in list(&v["events"]).iter().enumerate() {
                    let used = packet["input"][i] == true;
                    let kind = text(e, "type");
                    if kind == "pointermove" && !used {
                        self.motion(e)
                    }
                    if kind == "pointerup" || kind == "pointerdown" && self.in_game(c) && !used {
                        out.push(json!({"action":"button","index":i,"down":kind=="pointerdown","pointer":e["device"]!="mouse"}));
                    }
                }
            }
            for command in list(&packet["commands"]) {
                count += 1;
                let name = text(command, "name");
                let data = &command["data"];
                match text(command,"kind"){
                    "input"=>{
                        if self.axes.contains(name){self.pulse.insert(name.to_string(),command["value"].clone());}
                        else{withheld+=1;}
                    }
                    "event"=>{
                        if self.ui&&self.pulse.get("uiEvents").is_none_or(|x|list(x).len()<16){
                            if let Some(events)=self.pulse.entry("uiEvents").or_insert_with(||json!([])).as_array_mut(){
                                events.push(command["event"].clone());
                            }
                        }else{withheld+=1;}
                    }
                    "platform"=>match name{
                        "cursor"=>out.push(json!({"action":"cursor","mode":if data["mode"]=="default"{self.cursor.as_str()}else{text(data,"mode")}})),
                        "axis"=>{
                            let axis=text(data,"name");
                            if self.axes.contains(axis){out.push(json!({"action":"axis","name":axis,"level":delta(data,"value").clamp(-1.,1.)}));}
                            else{withheld+=1;}
                        }
                        _=>out.push(json!({"action":"platform","name":name,"data":or(data,json!({}))}))
                    },
                    _=>{}
                }
            }
        }
        json!({"reset":reset,"actions":out,"commands":count,"withheld":withheld})
    }
    fn poll(&mut self, c: &Value) -> Value {
        let sample = player(c) && number(c, "pending") < 6;
        let mut out = json!({"live":self.in_game(c),"sample":sample,"active":active(c),"menu":!active(c)||self.modal||self.editing});
        if sample && self.aim != [0., 0.] {
            out["aim"] = json!({"lookX":self.aim[0],"lookY":self.aim[1]});
            self.aim = [0., 0.];
        }
        out
    }
    fn submit(&mut self, v: &Value) -> Value {
        let mut levels = BTreeMap::new();
        if let Some(fields) = v["levels"].as_object() {
            for (k, value) in fields {
                if self.axes.contains(k) {
                    levels.insert(k.clone(), value.clone());
                }
            }
        }
        let mut pulse = std::mem::take(&mut self.pulse);
        if v["active"] != true {
            pulse.clear();
        }
        if pulse.is_empty() && self.last.as_ref() == Some(&levels) {
            return Value::Null;
        }
        self.last = pulse.is_empty().then(|| levels.clone());
        let mut input = json!(levels);
        input.as_object_mut().unwrap().extend(pulse);
        json!({"levels":levels,"input":input})
    }
    pub(super) fn call(&mut self, op: &str, v: &Value) -> Result<Value, String> {
        let c = &v["context"];
        Ok(match op {
            "seat_configure" => self.configure(v),
            "seat_active" => json!(self.in_game(c)),
            "seat_reset" => {
                self.reset();
                if v["forget"] == true {
                    self.last = Some(BTreeMap::new());
                }
                Value::Null
            }
            "seat_queue" => self.queue(v),
            "seat_drain" => Value::Array(std::mem::take(&mut self.queue)),
            "seat_key" => self.key(v, c),
            "seat_motion" => {
                if v["locked"] == true && self.in_game(c) {
                    self.motion(v)
                }
                Value::Null
            }
            "seat_pointer" => {
                let kind = text(v, "kind");
                let route = c["active"] == true && !(v["device"] == "mouse" && v["locked"] == true);
                json!({"route":route,"capture":kind=="pointerdown","reset":kind=="pointercancel"})
            }
            "seat_haptic" => {
                let cue = &v["cue"];
                if cue.get("seat").is_some_and(|s| *s != c["seat"]) {
                    return Ok(Value::Null);
                }
                let mut data = cue.as_object().cloned().unwrap_or_default();
                data.remove("seat");
                json!({"cue":data,"live":v["recovered"]!=true&&self.in_game(c)})
            }
            "seat_feedback" => self.feedback(v, c),
            "seat_poll" => self.poll(c),
            "seat_submit" => self.submit(v),
            _ => return Err(format!("Unknown seat control {op}")),
        })
    }
}
