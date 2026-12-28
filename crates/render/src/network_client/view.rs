//! The presentation replica retains the last two pose samples, not the
//! authoritative world. Identity, generation and timing gates are shared
//! by pushed frames and explicitly requested synchronization.
use super::session::{list, number, or, text};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
struct OrderedRows {
    keys: Vec<String>,
    data: BTreeMap<String, Value>,
}
impl OrderedRows {
    fn set(&mut self, id: &str, row: Value) {
        if self.data.insert(id.to_string(), row).is_none() {
            self.keys.push(id.to_string());
        }
    }
    fn remove(&mut self, ids: &[Value]) {
        if ids.is_empty() {
            return;
        }
        for id in ids.iter().filter_map(Value::as_str) {
            self.data.remove(id);
        }
        self.keys.retain(|id| self.data.contains_key(id));
    }
    fn all(&self) -> Value {
        Value::Array(
            self.keys
                .iter()
                .filter_map(|id| self.data.get(id).cloned())
                .collect(),
        )
    }
}
#[derive(Default)]
pub(super) struct ReplicaView {
    poses: OrderedRows,
    previous: BTreeMap<String, Value>,
    entities: OrderedRows,
    state: Value,
    ended: bool,
    seen: BTreeSet<String>,
}

fn copy_fields(target: &mut Value, source: &Value, fields: &[&str]) {
    for &k in fields {
        if let Some(v) = source.get(k) {
            target[k] = v.clone();
        }
    }
}
fn merge(target: &mut Value, source: &Value) {
    if let Some(row) = source.as_object() {
        if !target.is_object() {
            *target = json!({});
        }
        target.as_object_mut().unwrap().extend(row.clone());
    }
}
fn matches(c: &Value, s: &Value, optional: bool) -> bool {
    s["seat"] == c["seat"]
        && s["generation"] == c["generation"]
        && ["network", "client"]
            .iter()
            .all(|k| s[*k] == c[*k] || (optional && s[*k].is_null()))
}
fn projected(c: &Value, s: &Value) -> bool {
    c["mode"] == "projected" || s["mode"] == "projected" || s["projected"] == true
}
fn stamp(c: &Value, s: &Value) -> Value {
    let rebased = c["rebase"] == true;
    let seq = if !s["ackSeq"].is_null() {
        number(s, "ackSeq")
    } else if !s["lastAckSeq"].is_null() {
        number(s, "lastAckSeq")
    } else {
        number(s, "ack")
    };
    let ack = if rebased {
        seq
    } else {
        seq.max(number(c, "ack"))
    };
    let sequence = if rebased {
        s["next"].as_u64().unwrap_or(1)
    } else {
        number(c, "sequence").max(number(s, "next"))
    };
    let mut fields =
        json!({"ack":ack,"sequence":sequence,"serverTick":or(&s["serverTick"],s["to"].clone())});
    copy_fields(&mut fields, s, &["status", "clock", "ownership"]);
    if !text(s, "name").is_empty() {
        fields["name"] = s["name"].clone();
    }
    let pending = list(&c["pending"])
        .iter()
        .enumerate()
        .filter(|(_, seq)| seq.as_u64().is_none_or(|v| v > ack))
        .map(|(i, _)| i)
        .collect::<Vec<_>>();
    json!({"fields":fields,"ack":seq,"local":number(c,"local").max(sequence),"requested":number(c,"requested").max(number(s,"lastRequested")),"pending":pending})
}
fn vec(v: &Value, i: usize, default: f64) -> f64 {
    v[i].as_f64().unwrap_or(default)
}
fn actor_pose(a: &Value, b: &Value, t: f64) -> Value {
    let t = t.clamp(0., 1.);
    let lerp = |x: f64, y: f64| x + (y - x) * t;
    let at: [f64; 3] = std::array::from_fn(|i| lerp(vec(&a["at"], i, 0.), vec(&b["at"], i, 0.)));
    let rot = |v: &Value, i| vec(&v["rotation"], i, if i == 3 { 1. } else { 0. });
    let sign = if (0..4).map(|i| rot(a, i) * rot(b, i)).sum::<f64>() < 0. {
        -1.
    } else {
        1.
    };
    let mut rotation: [f64; 4] = std::array::from_fn(|i| lerp(rot(a, i), sign * rot(b, i)));
    let length = rotation.iter().map(|v| v * v).sum::<f64>().sqrt();
    if length > 0. {
        for x in &mut rotation {
            *x /= length;
        }
    }
    json!({"translation":at,"rotation":rotation})
}

impl ReplicaView {
    fn actor(&self, args: &Value) -> Value {
        let id = text(args, "id");
        if !id.is_empty() && id == text(args, "owned") && args["initialized"] == true {
            return json!({"predict":true});
        }
        let Some(b) = self.poses.data.get(id) else {
            return Value::Null;
        };
        let a = self.previous.get(id).unwrap_or(b);
        actor_pose(a, b, args["alpha"].as_f64().unwrap_or(1.))
    }
    fn hud(&self, args: &Value) -> Value {
        let mut base = args["hud"].clone();
        if args["mode"] != "projected" || !self.state.is_object() {
            return base;
        }
        let play = if self.state["play"].is_object() {
            &self.state["play"]
        } else {
            &self.state
        };
        let camera = self
            .state
            .get("camera")
            .filter(|v| !v.is_null())
            .or_else(|| play.get("camera").filter(|v| !v.is_null()))
            .or_else(|| base["play"].get("camera"))
            .cloned();
        merge(&mut base["play"], play);
        if let Some(c) = camera {
            base["play"]["camera"] = c;
        }
        base
    }
    fn push(&self, args: &Value) -> Value {
        let c = &args["context"];
        let s = &args["snapshot"];
        if !matches(c, s, true) {
            return json!({"action":"ignore"});
        }
        let tick = number(c, "tick");
        let to = number(s, "to");
        let is_projected = projected(c, s);
        if is_projected && s["baseline"] != true && to < tick {
            return json!({"action":"ignore"});
        }
        if (is_projected && s["baseline"] != true && to == tick)
            || (!is_projected && s["recording"].is_null() && to <= tick)
        {
            let mut fields =
                json!({"serverTick":number(c,"serverTick").max(number(s,"serverTick"))});
            for name in ["clock", "status"] {
                if let Some(value) = s.get(name).filter(|v| is_projected || !v.is_null()) {
                    fields[name] = value.clone();
                }
            }
            return json!({"action":"refresh","fields":fields});
        }
        if !is_projected && s["recording"].is_null() && number(s, "from") > tick {
            return json!({"action":"sync"});
        }
        json!({"action":"apply"})
    }
    fn binary(&self, args: &Value) -> Value {
        let f = &args["frame"];
        let c = &args["context"];
        let mut out = if f["projected"] == true {
            f.clone()
        } else {
            let mut changed = Map::new();
            for ent in list(&f["entities"]) {
                changed.insert(
                    text(ent, "id").to_owned(),
                    json!({"at":ent["at"],"rotation":ent["rotation"]}),
                );
            }
            let mut row = json!({"changed":changed,"commits":or(&f["commits"],json!([])),"removed":or(&f["removed"],json!([])),
                "clock":or(&f["clock"],c["clock"].clone())});
            copy_fields(
                &mut row,
                f,
                &[
                    "seat",
                    "generation",
                    "from",
                    "to",
                    "serverTick",
                    "ack",
                    "next",
                    "digest",
                ],
            );
            row
        };
        copy_fields(&mut out, c, &["client", "network", "status", "ownership"]);
        out
    }
    fn project(&mut self, args: &Value) -> Result<Value, String> {
        let c = &args["context"];
        let s = &args["snapshot"];
        if !matches(c, s, true) {
            return Err("The host returned a different seat or room.".into());
        }
        let baseline = s["baseline"] == true;
        let rewound = s["rewound"] == true;
        if !baseline && !rewound && number(s, "to") < number(c, "tick") {
            return Ok(Value::Null);
        }
        let mut out = stamp(c, s);
        self.previous = self.poses.data.clone();
        if baseline {
            self.entities = OrderedRows::default();
            self.poses = OrderedRows::default();
        }
        for e in list(&s["entities"]) {
            let id = text(e, "id");
            let mut row = self.entities.data.get(id).cloned().unwrap_or(Value::Null);
            let keep = if e["components"].is_null() {
                row.get("components").cloned()
            } else {
                None
            };
            merge(&mut row, e);
            if let Some(components) = keep {
                row["components"] = components;
            }
            if row["at"].is_array() && row["rotation"].is_array() {
                self.poses
                    .set(id, json!({"at":row["at"],"rotation":row["rotation"]}));
            }
            self.entities.set(id, row);
        }
        self.poses.remove(list(&s["removed"]));
        self.entities.remove(list(&s["removed"]));
        if !s["state"].is_null() {
            self.state = s["state"].clone();
            self.ended |= self.state["ended"] == true || !self.state["result"].is_null();
        }
        let mut rows = Vec::new();
        for e in list(&s["events"]) {
            let mut id = text(e, "id").to_owned();
            let name = text(e, "kind");
            if id.is_empty() {
                id = format!(
                    "{}:{}:{}",
                    number(e, "tick"),
                    name,
                    number(c, "events") + rows.len() as u64
                );
            }
            if self.seen.insert(id.clone()) {
                rows.push(json!({"id":id,"event":{"tick":e["tick"],"kind":name,"detail":or(&e["detail"],json!(""))},"recovered":false}));
            }
        }
        out["events"] = Value::Array(rows);
        out["tick"] = s["to"].clone();
        out["digest"] = json!(text(s, "digest"));
        out["ended"] = json!(self.ended);
        out["work"] = json!(if baseline { "baselines" } else { "commits" });
        let p = &args["predictor"];
        if !p.is_null() {
            let id = text(p, "id");
            out["owned"] = json!(id);
            if let Some(actor) = self.entities.data.get(id).filter(|e| e["at"].is_array()) {
                let ready = p["ready"] == true;
                let preserve = ready && p["preserve"] == true;
                out["motion"] = json!({"actor":actor,"reset":baseline&&(!ready||preserve),"preserve":preserve,"force":c["rebase"]==true||rewound});
            }
        }
        Ok(out)
    }
    fn commit(&mut self, args: &Value) -> Value {
        let s = &args["snapshot"];
        if s["actors"].is_object() || s["to"] != s["from"] {
            self.previous = self.poses.data.clone();
            let rows = if s["actors"].is_object() {
                self.poses = OrderedRows::default();
                &s["actors"]
            } else {
                &s["changed"]
            };
            if let Some(items) = rows.as_object() {
                for (id, row) in items {
                    self.poses.set(id, row.clone());
                }
            }
            self.poses.remove(list(&s["removed"]));
        }
        stamp(&args["context"], s)
    }
    fn events(&mut self, args: &Value) -> Result<Value, String> {
        let ids = list(&args["ids"]);
        let emitted = list(&args["events"]);
        if ids.len() != emitted.len() {
            return Err("Committed event count mismatch".into());
        }
        let mut rows = Vec::new();
        for (id, event) in ids.iter().zip(emitted) {
            if self.seen.insert(id.as_str().unwrap_or_default().to_owned()) {
                rows.push(json!({"id":id,"event":event,"recovered":args["recovered"]==true}));
            }
        }
        Ok(json!({"next":number(args,"start")+emitted.len() as u64,"rows":rows}))
    }
    pub fn call(&mut self, op: &str, v: &Value) -> Result<Value, String> {
        Ok(match op {
            "project" => return self.project(v),
            "commit" => self.commit(v),
            "push" => self.push(v),
            "binary" => self.binary(v),
            "events" => return self.events(v),
            "hold" => {
                self.previous = self.poses.data.clone();
                Value::Null
            }
            "actor" => self.actor(v),
            "replicated" => json!(self.poses.keys),
            "entities" => self.entities.all(),
            "state" => self.state.clone(),
            "hud" => self.hud(v),
            "gate" => {
                let c = &v["context"];
                let s = &v["snapshot"];
                if projected(c, s) {
                    json!("project")
                } else if !matches(c, s, false) {
                    return Err("The host returned a different seat or room.".into());
                } else {
                    json!("lockstep")
                }
            }
            _ => return Err(format!("Unknown network view operation {op}")),
        })
    }
}
