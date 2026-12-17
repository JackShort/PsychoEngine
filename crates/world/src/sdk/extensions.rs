//! Per-tick observer for portable extensions. Hooks never see a clock or
//! profiler state. Measurements live in the bounded telemetry ring only.
use super::metrics::Metrics;
use crate::plugins::simulation::contract::Op;
use serde_json::{Value, json};
use std::cell::RefCell;

type Clock = fn() -> f64;
struct Recorder {
    now: Clock,
    tick: u32,
    rows: Vec<Value>,
    dropped: u64,
}
thread_local! {static ACTIVE:RefCell<Option<Recorder>>=const{RefCell::new(None)}; }

pub(crate) struct Recording(Option<Recorder>);
impl Recording {
    pub fn begin(now: Clock, tick: u32) -> Self {
        Self(ACTIVE.with(|cell| {
            cell.replace(Some(Recorder {
                now,
                tick,
                rows: vec![],
                dropped: 0,
            }))
        }))
    }
    pub fn commit(self, metrics: &mut Metrics) {
        if let Some(r) = ACTIVE.with(|cell| cell.take()) {
            metrics.extension_rows(r.rows, r.dropped)
        }
    }
}
impl Drop for Recording {
    fn drop(&mut self) {
        ACTIVE.with(|cell| cell.replace(self.0.take()));
    }
}

fn clock() -> Option<Clock> {
    ACTIVE.with(|s| s.borrow().as_ref().map(|r| r.now))
}

fn record(module: &str, name: &str, start: f64, end: f64, costs: Value) {
    ACTIVE.with(|cell| {
        if let Some(r) = cell.borrow_mut().as_mut() {
            if r.rows.len() >= 128 {
                r.dropped += 1;
                return;
            }
            r.rows
                .push(json!({"kind":"extension","module":module,"name":name,
                "owner":"batch","tick":r.tick,"id":0,"parent":null,"depth":0,
                "shared":true,"unit":"ms","at":start,"value":(end-start).max(0.),
                "costs":costs}))
        }
    });
}

/// Work outside every guest. Attribute the fixed-tick pose capture
/// and application of outputs once, even with many owners.
pub(crate) fn shared<T>(name: &str, work: impl FnOnce() -> T) -> T {
    let Some(now) = clock() else { return work() };
    let start = now();
    let result = work();
    record("@engine", name, start, now(), Value::Null);
    result
}

pub(crate) struct Probe {
    pub now: Clock,
    start: f64,
    bound: f64,
    entered: f64,
    left: f64,
    finished: f64,
    state_in: usize,
    state_out: usize,
    groups: [f64; 4],
}
impl Probe {
    pub fn start() -> Option<Box<Self>> {
        let now = clock()?;
        Some(Box::new(Self {
            now,
            start: now(),
            bound: 0.,
            entered: 0.,
            left: 0.,
            finished: 0.,
            state_in: 0,
            state_out: 0,
            groups: [0.; 4],
        }))
    }
    pub fn bound(&mut self) {
        self.bound = (self.now)()
    }
    pub fn enter(&mut self, bytes: usize) {
        self.state_in = bytes;
        self.entered = (self.now)()
    }
    pub fn leave(&mut self) {
        self.left = (self.now)()
    }
    pub fn finish(&mut self, bytes: usize) {
        self.finished = (self.now)();
        self.state_out = bytes
    }
    pub fn import(&mut self, op: Op, started: f64) {
        let duration = ((self.now)() - started).max(0.);
        let group = match op {
            Op::Bone | Op::JointRead => 0,
            Op::JointWrite => 1,
            Op::Members
            | Op::Get
            | Op::GetRange
            | Op::GetBatch
            | Op::Set
            | Op::SetPrefix
            | Op::Param
            | Op::Result
            | Op::Config
            | Op::PreviousConfig
            | Op::Channel
            | Op::Publish => 2,
            _ => 3,
        };
        self.groups[group] += duration;
    }
    pub fn emit(&self, module: &str, name: &str, cost: &impl serde::Serialize) {
        let mut costs = json!(cost);
        let [read, write, exchange, other] = self.groups;
        let host = self.groups.iter().sum::<f64>();
        let step = (self.left - self.entered).max(0.);
        costs["time"] = json!({"bindMs":self.bound-self.start,
            "prepareMs":self.entered-self.bound,"stepMs":step,
            "guestMs":(step-host).max(0.),"hostMs":host,"poseReadMs":read,"poseWriteMs":write,
            "exchangeMs":exchange,"otherHostMs":other,"finishMs":self.finished-self.left});
        costs["stateInBytes"] = json!(self.state_in);
        costs["stateOutBytes"] = json!(self.state_out);
        record(module, name, self.start, self.finished, costs)
    }
}
