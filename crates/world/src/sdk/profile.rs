//! Diagnostic counters are not part of any serializable simulation type.
use super::*;
use std::collections::VecDeque;
#[derive(Default)]
struct Sample {
    scene: scene::Meter,
    calls: u64,
    rows: u64,
    bytes_in: u64,
    bytes_out: u64,
    queries: u64,
    matched: u64,
    rejected: u64,
    commands: u64,
    growth: u64,
    vm: Option<crate::ScriptTiming>,
    max: f64,
    total: f64,
    host: f64,
    window: VecDeque<f64>,
    budget: u64,
}
#[derive(Default)]
pub struct Profiler {
    pub(super) history: super::instrumentation::History,
    pub(crate) metrics: super::metrics::Metrics,
    by_module: Map<String, Sample>,
    rejection: Option<Value>,
    last: Map<String, Value>,
    before: Map<String, Value>,
    pub(crate) capture: bool,
}
/// Host-side measurements of a single SDK boundary. Heap reads walk the
/// reachable VM graph, so this is only populated for explicit native profiles.
pub(super) struct Invocation<'a> {
    pub module: &'a str,
    pub budget: u32,
    pub elapsed: Option<f64>,
    pub timings: Option<crate::ScriptTiming>,
    pub host: f64,
    pub heap: [usize; 2],
    pub bytes: usize,
    pub frame: &'a Value,
    pub reply: &'a Result<Value>,
    pub scene: scene::Meter,
}
impl Profiler {
    pub(super) fn call(&mut self, observation: Invocation<'_>) {
        let Invocation {
            module: name,
            budget,
            elapsed,
            timings,
            host,
            heap,
            bytes,
            frame,
            reply,
            scene,
        } = observation;
        let rows = frame["rows"].as_array().map_or(0, Vec::len);
        let growth = heap[1].saturating_sub(heap[0]);
        let stats = self.by_module.entry(name.into()).or_default();
        stats.scene.merge(scene);
        if let Some(sample) = timings {
            stats.vm.get_or_insert_default().include(&sample)
        }
        stats.calls += 1;
        stats.rows += rows as u64;
        stats.growth += growth as u64;
        let input = bytes as u64;
        stats.bytes_in += input;
        stats.host += host;
        stats.budget += u64::from(budget);
        if let Some(ms) = elapsed {
            if stats.window.len() >= 4096 {
                stats.window.pop_front();
            }
            stats.window.push_back(ms);
            stats.total += ms;
            stats.max = stats.max.max(ms)
        }
        if let Ok(data) = reply {
            let output = crate::json_byte_len(data) as u64;
            let before = stats.commands;
            stats.bytes_out += output;
            stats.queries += data["visits"].as_u64().unwrap_or(0);
            stats.matched += data["matched"].as_u64().unwrap_or(0);
            if let Some(rows) = data["results"].as_array() {
                for (i, r) in rows.iter().enumerate() {
                    stats.commands += r["commands"].as_array().map_or(0, |a| a.len()) as u64;
                    if let Some(owner) = r["owner"].as_str() {
                        self.before
                            .insert(owner.into(), frame["rows"][i]["state"].clone());
                        self.last.insert(
                            owner.into(),
                            json!({"tick":frame["tick"],"commands":r["commands"]}),
                        );
                    }
                }
            }
            if self.metrics.enabled && elapsed.is_some() {
                self.metrics.costs(json!({"hostPrepareMs":host,"dispatchMs":elapsed,"vm":timings,"heapGrowthBytes":growth,
                    "inputBytes":input,"outputBytes":output,"instructionBudget":budget,"instructions":timings.map(|v|v.steps),"commands":stats.commands-before,
                    "heapBeforeBytes":heap[0],"heapAfterBytes":heap[1],
                    "queryVisits":data["visits"],"queryMatches":data["matched"],"scene":scene}));
            }
        } else {
            stats.rejected += 1
        }
    }
    /// Diagnostics for a discarded proposal live only in the private profiler.
    /// A validator stops on its first invalid operation, so each attempt has
    /// at most one rejection. Avoid retaining arbitrary script payloads.
    pub fn rejection(&self) -> Option<&Value> {
        self.rejection.as_ref()
    }
    pub(super) fn reject_call(
        &mut self,
        module: &str,
        script: &str,
        mode: &str,
        owners: &[String],
        budget: u32,
    ) {
        if !self.capture {
            return;
        }
        self.rejection = Some(json!({
            "stage":"handler","mode":mode,"module":module,"script":script,"instructionBudget":budget,
            "owner":if owners.len()==1{owners.first()}else{None},
            "shared":owners.len()>1,"scheduled":owners,
        }));
    }
    pub(super) fn reject_proposal(
        &mut self,
        module: &str,
        script: &str,
        owner: &str,
        command: Option<(usize, &Value)>,
    ) {
        if !self.capture {
            return;
        }
        if let Some(row) = self.by_module.get_mut(module) {
            row.rejected += 1;
        }
        let mut out =
            json!({"stage":"state","module":module,"script":script,"owner":owner,"shared":false});
        if let Some((index, cmd)) = command {
            let stable = |v: &Value| v.as_str().filter(|s| valid_id(s)).map(str::to_owned);
            out["stage"] = json!("command");
            out["command"] = json!({"index":index,"op":stable(&cmd["op"]),
                "target":stable(&cmd["target"]["id"]),"key":stable(&cmd["key"])});
        }
        self.rejection = Some(out)
    }
    pub fn metrics(&self, start: usize, limit: usize) -> Value {
        self.metrics.page(start, limit.min(512))
    }
    pub fn snapshot(&self) -> Value {
        let mut rows = vec![];
        for (name, s) in &self.by_module {
            let times = s.window.iter().copied().collect::<Vec<_>>();
            let mut distribution = Self::statistics(&times, "ms");
            distribution["windowMax"] = distribution["max"].clone();
            distribution["max"] = json!(s.max);
            distribution["total"] = json!(s.total);
            rows.push(json!({"module":name,"invocations":s.calls,"rows":s.rows,"inputBytes":s.bytes_in,"outputBytes":s.bytes_out,
                "heapGrowthBytes":s.growth,"commands":s.commands,"queryVisits":s.queries,"queryMatches":s.matched,"scene":s.scene,"rejected":s.rejected,
                "instructionBudget":s.budget,"instructions":s.vm.map(|v|v.steps),"allocations":null,"samples":times.len(),"hostMs":s.host,
                "vmTotals":s.vm,"scriptMs":distribution}))
        }
        json!({"rows":rows,"window":4096,"coverage":"Totals and max cover the replay. Distributions and windowMax cover the latest 4096 calls per module.","instrumentation":"VM limits are enforced. instructions counts what the finished calls took of instructionBudget. The VM exposes retained heap growth, not allocation counts."})
    }
    pub fn trace(&self, owner: &str) -> Value {
        json!({"prior":self.before.get(owner),"last":self.last.get(owner)})
    }
}
