//! One-way Psychoscript telemetry. No clock, acknowledgement or buffer state is
//! returned to code. A scope ends before the next module or simulation enters.
use super::*;
use psychoscript::{HostFunction, HostValue};
use std::{cell::RefCell, collections::VecDeque};

const LIMIT: usize = 4096;
const NAMES: usize = 128;
const MARKS: usize = 256;
const DEPTH: usize = 12;

thread_local! { static ACTIVE:RefCell<Option<Scope>>=const { RefCell::new(None) }; }
struct Span {
    name: String,
    owner: String,
    started: f64,
    children_ms: f64,
    id: usize,
}
pub(super) struct Scope {
    now: fn() -> f64,
    stack: Vec<Span>,
    owners: Set<String>,
    ignored_depth: usize,
    children_ms: f64,
    samples: Vec<Value>,
    marks: usize,
    lost: usize,
    overhead: f64,
}
/// What `Metrics::watch` saw of a call.
pub(super) struct Seen {
    row: Value,
    scope: Scope,
    name: String,
}
struct Guard;
impl Drop for Guard {
    fn drop(&mut self) {
        ACTIVE.with(|state| {
            state.take();
        });
    }
}
impl Scope {
    fn mark(&mut self, args: &[HostValue]) -> bool {
        self.marks += 1;
        if self.marks > MARKS {
            return false;
        }
        let text = |i: usize| args.get(i).and_then(HostValue::as_str).unwrap_or("");
        let (kind, key, owner, unit) = (text(0), text(1), text(2), text(4));
        // An invalid or excessively deep begin must never close a matching
        // *outer* span. The SDK guarantees balanced calls with try/finally.
        if self.ignored_depth != 0 {
            match kind {
                "begin" => self.ignored_depth += 1,
                "end" => self.ignored_depth -= 1,
                _ => {}
            }
            return false;
        }
        if key.len() > 48
            || !valid_id(key)
            || !self.owners.contains(owner)
            || (kind == "begin" && self.stack.len() >= DEPTH)
            || unit.len() > 24
            || !unit
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "%./_^ -".contains(c))
        {
            if kind == "begin" {
                self.ignored_depth = 1;
            }
            return false;
        }
        let time = (self.now)();
        match kind {
            "begin" => {
                self.stack.push(Span {
                    name: key.into(),
                    owner: owner.into(),
                    started: time,
                    id: self.marks,
                    children_ms: 0.,
                });
            }
            "end" => {
                if !self
                    .stack
                    .last()
                    .is_some_and(|span| span.name == key && span.owner == owner)
                {
                    return false;
                }
                let span = self.stack.pop().unwrap();
                let duration = (time - span.started).max(0.);
                let parent = if let Some(enclosing) = self.stack.last_mut() {
                    enclosing.children_ms += duration;
                    enclosing.id
                } else {
                    self.children_ms += duration;
                    0
                };
                self.samples.push(
                    json!({"kind":"span","name":key,"owner":owner,"unit":"ms","value":duration,
                    "at":span.started,"depth":self.stack.len(),"parent":parent,"id":span.id,
                    "selfMs":(duration-span.children_ms).max(0.)}),
                );
            }
            "gauge" | "counter" | "track" => {
                let value = match args.get(3) {
                    Some(HostValue::Number(x)) if x.is_finite() && x.abs() <= 1.0e18 => json!(*x),
                    Some(HostValue::Bool(x)) if kind == "track" => json!(*x),
                    Some(v) if kind == "track" && v.as_str().is_some_and(|s| s.len() <= 96) => {
                        json!(v.as_str())
                    }
                    _ => return false,
                };
                self.samples.push(json!({"kind":kind,"name":key,"owner":owner,"unit":unit,"value":value,"at":time,
                    "depth":self.stack.len(),"id":self.marks,"parent":self.stack.last().map_or(0,|span|span.id)}));
            }
            _ => return false,
        }
        true
    }
    pub(crate) fn function() -> HostFunction {
        HostFunction::new(|args, _| {
            ACTIVE.with(|state| {
                let mut slot = state.borrow_mut();
                if let Some(s) = slot.as_mut() {
                    let start = (s.now)();
                    if !s.mark(&args) {
                        s.lost += 1;
                    }
                    s.overhead += ((s.now)() - start).max(0.);
                }
            });
            HostValue::Undefined
        })
    }
}
pub(crate) fn host() -> HostFunction {
    Scope::function()
}

#[derive(Default)]
pub(crate) struct Metrics {
    pub enabled: bool,
    names: Map<(String, String), (String, String)>,
    samples: VecDeque<Value>,
    dropped: u64,
    expired: u64,
    host_ms: f64,
    callbacks: u64,
    calls: u64,
}
impl Metrics {
    fn push(&mut self, row: Value) {
        if self.samples.len() >= LIMIT {
            self.samples.pop_front();
            self.expired += 1;
        }
        self.samples.push_back(row)
    }
    /// Watch a call on any thread. `add` takes what was seen.
    pub(super) fn watch<T>(module: &str, frame: &Value, now: fn() -> f64, invoke: impl FnOnce() -> T) -> (T, Seen) {
        let rows = frame["rows"].as_array().map_or(&[][..], Vec::as_slice);
        let mut owners: Set<String> = rows
            .iter()
            .filter_map(|row| row["owner"].as_str().map(str::to_owned))
            .collect();
        let shared = rows.len() > 1 || frame["batch"] == true;
        if shared {
            owners.insert("batch".into());
        }
        let owner = if shared {
            "batch"
        } else {
            rows.first()
                .and_then(|r| r["owner"].as_str())
                .unwrap_or("world")
        };
        let scope = Scope {
            now,
            stack: vec![],
            owners,
            ignored_depth: 0,
            children_ms: 0.,
            samples: vec![],
            marks: 0,
            lost: 0,
            overhead: 0.,
        };
        ACTIVE.with(|state| state.replace(Some(scope)));
        let _guard = Guard;
        let start = now();
        let output = invoke();
        let end = now();
        let s = ACTIVE.with(|state| state.take().unwrap());
        let name = if module.is_empty() { "world" } else { module };
        let duration = (end - start).max(0.);
        let row = json!({"kind":"module","name":name,"module":name,"tick":frame["tick"],"phase":frame["mode"],
            "rows":rows.len(),"at":start,"value":duration,"unit":"ms","call":0,"id":0,"parent":null,
            "owner":owner,"shared":shared,"selfMs":(duration-s.children_ms).max(0.),
            "hostCallbackMs":s.overhead,"callbacks":s.marks});
        (output, Seen { row, scope: s, name: name.to_owned() })
    }
    pub(super) fn add(&mut self, seen: Seen) {
        let Seen { mut row, scope: s, name } = seen;
        self.dropped += (s.lost + s.stack.len()) as u64;
        self.host_ms += s.overhead;
        self.callbacks += s.marks as u64;
        self.calls += 1;
        row["call"] = json!(self.calls);
        let tick = row["tick"].clone();
        self.push(row);
        for mut row in s.samples {
            let key = (name.clone(), row["name"].as_str().unwrap().to_owned());
            let desc = (
                row["kind"].as_str().unwrap().to_owned(),
                row["unit"].as_str().unwrap().to_owned(),
            );
            if self
                .names
                .get(&key)
                .map_or(self.names.len() >= NAMES, |d| d != &desc)
            {
                self.dropped += 1;
                continue;
            }
            self.names.insert(key, desc);
            row["module"] = json!(name);
            row["call"] = json!(self.calls);
            row["shared"] = json!(row["owner"] == "batch");
            row["tick"] = tick.clone();
            self.push(row)
        }
    }
    pub(super) fn costs(&mut self, costs: Value) {
        if let Some(row) = self
            .samples
            .iter_mut()
            .rev()
            .find(|r| r["kind"] == "module" && r["call"] == self.calls)
        {
            row["costs"] = costs;
        }
    }
    pub(crate) fn retained(&self) -> impl ExactSizeIterator<Item = &Value> {
        self.samples.iter()
    }
    pub fn config(&self) -> Value {
        json!({"enabled":self.enabled,"keys":self.names.len(),"capacity":LIMIT,"keyLimit":NAMES,"marksPerInvocation":MARKS,
            "maxDepth":DEPTH,"stored":self.samples.len(),"dropped":self.dropped,"expired":self.expired,"callbacks":self.callbacks,
            "hostCallbackMs":self.host_ms,"excludes":"VM argument conversion, buffering and serialization",
            "attribution":"Calls are shared or owned. selfMs subtracts direct nested spans. A missing parent may indicate a dropped or expired mark."})
    }
    pub fn page(&self, start: usize, limit: usize) -> Value {
        let mut out = self.config();
        let rows = self
            .samples
            .iter()
            .skip(start)
            .take(limit)
            .collect::<Vec<_>>();
        let next = start + rows.len();
        out["rows"] = json!(rows);
        out["next"] = json!((next < self.samples.len()).then_some(next));
        out
    }
    pub fn drain(&mut self) -> Value {
        let mut out = self.config();
        out["rows"] = Value::Array(self.samples.drain(..).collect());
        self.host_ms = 0.;
        self.callbacks = 0;
        self.dropped = 0;
        self.expired = 0;
        out
    }
}
