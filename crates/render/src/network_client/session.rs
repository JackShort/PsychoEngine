//! Session lifecycle and committed patch chronology. Socket callbacks only
//! execute requested IO and notify observers after this state has changed.
use super::{row, verify};
use serde_json::{Map, Value, json};
use wasm_bindgen::prelude::*;

#[derive(Default)]
struct PatchJournal {
    applied: Vec<Value>,
    pending: Vec<Value>,
    rejected: Vec<Value>,
    rollbacks: usize,
    tuning: Map<String, Value>,
    tables: Map<String, Value>,
}
pub(super) fn number(v: &Value, k: &str) -> u64 {
    v[k].as_u64().unwrap_or_default()
}
pub(super) fn or(v: &Value, fallback: Value) -> Value {
    if v.is_null() { fallback } else { v.clone() }
}
pub(super) fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}
pub(super) fn list(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

impl PatchJournal {
    fn summary(&self) -> Value {
        json!({"applied":self.applied,"pending":self.pending,"rejected":self.rejected.len(),
            "rejections":self.rejected,"rollbacks":self.rollbacks,
            "activeTuning":self.tuning,"activeTables":self.tables})
    }

    fn apply(&mut self, p: &mut Value) {
        p["status"] = json!("applied");
        if let Some(tuning) = p["tuning"].as_object() {
            self.tuning.extend(tuning.clone());
        }
        if let Some(tables) = p["tables"].as_object() {
            for (k, v) in tables {
                if let (Some(next), Some(old)) = (
                    v.as_object(),
                    self.tables.get_mut(k).and_then(Value::as_object_mut),
                ) {
                    old.extend(next.clone());
                } else {
                    self.tables.insert(k.clone(), v.clone());
                }
            }
        }
        self.applied.push(p.clone());
    }

    fn accept(&mut self, args: &Value) -> Value {
        let patch = &args["patch"];
        let tick = number(args, "tick");
        let ack = args["ack"] == true;
        let check = verify(patch);
        if check["ok"] != true {
            let rejection = json!({"patchId":or(&patch["patchId"],json!("")),"version":or(&patch["version"],json!(0)),
              "digest":check["actual"],"expected":check["expected"],"reason":check["reason"],"tick":tick});
            self.rejected.push(rejection.clone());
            let mut response = json!({"accepted":false,"rejection":rejection});
            if ack {
                response["send"] = json!({"op":"hotpatch_ack","patchId":rejection["patchId"],"version":rejection["version"],
                "digest":rejection["digest"],"ok":false,"reason":rejection["reason"]});
            }
            return response;
        }
        if self
            .applied
            .iter()
            .any(|e| e["patchId"] == patch["patchId"] && e["version"] == patch["version"])
        {
            return json!({"accepted":true});
        }
        let mut clean = json!({"patchId":patch["patchId"],"version":patch["version"],"applyTick":patch["applyTick"],
            "digest":patch["digest"],"status":or(&patch["status"],json!("scheduled")),
            "hasScript":patch["hasScript"]==true,"scriptSha256":patch["scriptSha256"],
            "tuning":or(&patch["tuning"],json!({})),"tables":or(&patch["tables"],json!({}))});
        if !text(patch, "description").is_empty() {
            clean["description"] = patch["description"].clone();
        }
        if clean["status"] == "applied" || tick >= number(&clean, "applyTick") {
            self.pending.retain(|e| e["patchId"] != clean["patchId"]);
            self.apply(&mut clean);
        } else if !self
            .pending
            .iter()
            .any(|e| e["patchId"] == clean["patchId"])
        {
            self.pending.push(clean.clone());
            self.pending
                .sort_by_key(|p| (number(p, "applyTick"), number(p, "version")));
        }
        let mut response = json!({"accepted":true,"notify":clean});
        if ack {
            response["send"] = json!({"op":"hotpatch_ack","patchId":clean["patchId"],"version":clean["version"],
            "digest":clean["digest"],"ok":true});
        }
        response
    }
    fn rollback(&mut self, msg: &Value) -> Value {
        let id = text(msg, "patchId");
        if id.is_empty() {
            return Value::Null;
        }
        let previous = self.pending.len();
        self.pending.retain(|e| e["patchId"] != id);
        if previous == self.pending.len() && msg["kind"] != "hotpatch_rollback" {
            return Value::Null;
        }
        self.rollbacks += 1;
        let mut notice = msg.clone();
        notice["status"] = json!("rolled_back");
        notice
    }
    fn advance(&mut self, tick: u64) -> Value {
        let due = self
            .pending
            .partition_point(|p| number(p, "applyTick") <= tick);
        let mut rows = self.pending.drain(..due).collect::<Vec<_>>();
        for p in &mut rows {
            self.apply(p);
        }
        Value::Array(rows)
    }
}

#[derive(Default)]
#[wasm_bindgen]
pub struct NetSession {
    patches: PatchJournal,
    view: super::view::ReplicaView,
    replay: super::replay::Replay,
    seat: super::seat::Seat,
}
impl NetSession {
    fn call(&mut self, op: &str, v: &Value) -> Result<Value, String> {
        Ok(match op {
            "propose" | "dispatch" | "receipt" | "reject" | "align" => {
                return super::replay::input(op, v);
            }
            "apply" => return self.replay.apply(v),
            "repair" => self.replay.repair(v),
            "predict" => return self.replay.predict(v),
            "resume" => return self.replay.resume(v),
            "patches" => self.patches.summary(),
            "patch" => self.patches.accept(v),
            "rollback" => self.patches.rollback(v),
            "due" => self.patches.advance(v.as_u64().unwrap_or_default()),
            _ if op.starts_with("seat_") => return self.seat.call(op, v),
            _ => return self.view.call(op, v),
        })
    }
}
#[wasm_bindgen]
impl NetSession {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self::default()
    }
    pub fn command(&mut self, op: &str, raw: &str) -> Result<String, JsError> {
        self.call(op, &row(raw)?)
            .map(|v| v.to_string())
            .map_err(|e| JsError::new(&e))
    }
}
