//! Presentation follows the committed log only. Replaying predicted motion,
//! catching up from a baseline or repainting does not replay an event.
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use wasm_bindgen::prelude::*;

const KEEP: usize = 8192;
const HISTORY: usize = 96;
const SUMMARY: usize = 32;
const MAX_LABEL_AGE: i64 = 12;
const LABEL_MS: f64 = 1800.;

#[derive(Default)]
struct EventLog {
    bindings: Value,
    cursor: usize,
    seen: BTreeSet<String>,
    order: VecDeque<String>,
    history: VecDeque<Value>,
    recent: Vec<Value>,
    kinds: BTreeMap<String, usize>,
    delivered: usize,
    duplicates: usize,
    dropped: usize,
    labels: usize,
    late: usize,
    caption: String,
    until: f64,
}

impl EventLog {
    fn accept(&mut self, id: &str) -> bool {
        if !self.seen.insert(id.to_owned()) {
            self.duplicates += 1;
            return false;
        }
        self.order.push_back(id.to_owned());
        if self.order.len() > KEEP
            && let Some(first) = self.order.pop_front()
        {
            self.seen.remove(&first);
        }
        self.delivered += 1;
        true
    }

    fn consume(&mut self, tick: i64, rows: &[Value]) -> Value {
        let mut batch = Vec::with_capacity(rows.len());
        let mut plan = Vec::with_capacity(rows.len());
        for row in rows {
            self.cursor += 1;
            let id = row["id"].as_str().unwrap_or_default();
            if !self.accept(id) {
                continue;
            }
            let mut event = row["event"].clone();
            if !event.is_object() {
                event = json!({})
            }
            event["id"] = json!(id);
            let kind = event["kind"].as_str().unwrap_or_default();
            let at = event["tick"].as_i64().unwrap_or(0);
            let recovered = row["recovered"] == true;
            *self.kinds.entry(kind.to_owned()).or_default() += 1;
            let summary = json!({"id":id,"kind":kind,"tick":at,"recovered":recovered});
            self.history.push_back(summary.clone());
            if self.history.len() > HISTORY {
                self.history.pop_front();
            }
            if self.recent.len() < SUMMARY {
                self.recent.push(summary);
            } else {
                self.dropped += 1;
            }
            let mut item = json!({"recovered":recovered});
            let binding = &self.bindings[kind];
            let label = &binding["label"];
            if label.is_object() || label.as_str().is_some_and(|s| !s.is_empty()) {
                if tick.saturating_sub(at) <= MAX_LABEL_AGE {
                    self.labels += 1;
                    item["label"] = label.clone();
                    item["duration"] = json!(binding["durationMs"].as_f64().unwrap_or(LABEL_MS));
                } else {
                    self.late += 1;
                }
            }
            plan.push(item);
            batch.push(event);
        }
        json!({"batch":batch,"plan":plan})
    }

    fn report(&self) -> Value {
        json!({"cursor":self.cursor,"delivered":self.delivered,"duplicates":self.duplicates,
            "labels":self.labels,"lateLabels":self.late,"summaryOverflow":self.dropped,
            "byKind":self.kinds,"recent":self.history})
    }

    fn call(&mut self, op: &str, v: &Value) -> Result<Value, &'static str> {
        match op {
            "begin" => {
                if self.cursor > v.as_u64().unwrap_or(0) as usize {
                    return Err("The host replaced the committed event log.");
                }
                self.recent.clear();
                Ok(json!(self.cursor))
            }
            "consume" => {
                Ok(self.consume(v["tick"].as_i64().unwrap_or(0), v["rows"].as_array().map(Vec::as_slice).unwrap_or_default()))
            }
            "caption" => {
                let raw = v["text"].as_str().unwrap_or_default();
                self.caption = String::from_utf16_lossy(&raw.encode_utf16().take(240).collect::<Vec<_>>());
                self.until = v["now"].as_f64().unwrap_or_default() + v["ms"].as_f64().unwrap_or(LABEL_MS);
                Ok(Value::Null)
            }
            "text" => Ok(json!(if v.as_f64().unwrap_or_default() < self.until { self.caption.as_str() } else { "" })),
            "recent" => Ok(json!(self.recent)),
            "report" => Ok(self.report()),
            _ => Err("Unknown network effects operation"),
        }
    }
}

#[wasm_bindgen]
pub struct NetEvents(EventLog);
#[wasm_bindgen]
impl NetEvents {
    #[wasm_bindgen(constructor)]
    pub fn new(bindings: &str) -> Result<Self, JsError> {
        Ok(Self(EventLog {
            bindings: serde_json::from_str(bindings).map_err(|e| JsError::new(&e.to_string()))?,
            ..EventLog::default()
        }))
    }
    pub fn command(&mut self, op: &str, text: &str) -> Result<String, JsError> {
        let v = serde_json::from_str(text).map_err(|e| JsError::new(&e.to_string()))?;
        self.0.call(op, &v).map(|r| r.to_string()).map_err(JsError::new)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn committed_only_bounded_history_and_recovery() {
        let mut log = EventLog { bindings: json!({"ping":{"label":"Ping"}}), ..EventLog::default() };
        let e = |id: usize| json!({"id":format!("ev{id}"),"event":{"kind":"ping","tick":id},"recovered":true});
        let rows: Vec<_> = (0..100).map(e).collect();
        let out = log.consume(100, &rows);
        assert_eq!(out["batch"].as_array().unwrap().len(), 100);
        assert_eq!((log.history.len(), log.recent.len(), log.dropped, log.labels, log.late), (96, 32, 68, 12, 88));
        assert!(log.call("begin", &json!(0)).is_err());
        assert_eq!(log.call("begin", &json!(101)).unwrap(), 100);
        assert!(log.recent.is_empty());
        assert_eq!(log.consume(100, &[e(2)])["batch"], json!([]));
        assert_eq!(log.duplicates, 1);
    }
}
