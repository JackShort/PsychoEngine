//! Lockstep clients keep one verified simulation and one speculative view.
//! This state machine requests individual game operations from the adapter,
//! retaining all replay checkpoints, choices and validation in the engine.
use super::session::{list, number, or, text};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

#[derive(Default, PartialEq)]
enum Stage {
    #[default]
    Idle,
    Load,
    Verify,
    Forward,
    Seek,
    Trim,
    Replay,
    Copy,
    Prepare,
    Predict,
}
#[derive(Default)]
struct Plan {
    phase: Stage,
    updates: Vec<Value>,
    index: usize,
    from: u64,
    end: u64,
    head: u64,
    tick: u64,
    baseline: String,
    target: String,
    digest: String,
    branch: bool,
    recording: bool,
    mismatch: Option<u64>,
    event_ids: Option<Value>,
    gap: u64,
    forward: usize,
    levels: bool,
    slot: Value,
    orders: BTreeMap<u64, Value>,
}
#[derive(Default)]
pub(super) struct Replay {
    forecast: BTreeMap<u64, String>,
    run: Plan,
}
fn as_command(v: &Value) -> String {
    v.as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| v.to_string())
}
fn controls(held: &Value, axes: &Value) -> Map<String, Value> {
    let mut input = Map::new();
    if let Some(items) = held.as_object() {
        for (name, value) in items {
            if !list(axes).iter().any(|n| n == name) {
                input.insert(
                    name.clone(),
                    json!(value.as_f64().unwrap_or_default() / 1000.),
                );
            }
        }
    }
    input
}
fn command(order: &Value, tick: u64, slot: &Value, held: &Value, controllers: bool) -> String {
    let seat = &slot["seat"];
    if !controllers {
        let seq = order["sequence"].as_u64().unwrap_or(tick);
        let mut row = or(&order["command"], json!({}));
        row["tick"] = json!(tick);
        row["id"] = json!(format!("local-{seq}"));
        row["seat"] = seat.clone();
        return row.to_string();
    }
    let mut input = controls(held, &slot["axes"]);
    if let Some(items) = order["input"].as_object() {
        for (name, v) in items {
            if name == "uiEvents" {
                let mut rows = list(v).to_vec();
                if rows.is_empty() {
                    continue;
                }
                for event in &mut rows {
                    if event.is_object() {
                        event["seat"] = seat.clone();
                    }
                }
                input.insert(name.clone(), Value::Array(rows));
            } else {
                input.insert(name.clone(), v.clone());
            }
        }
    }
    json!({"tick":tick,"id":format!("net-{tick}"),"action":"input","seat":0,"input":input})
        .to_string()
}
fn done() -> Value {
    json!({"done":true})
}

impl Plan {
    fn update(&mut self, args: &Value) -> Result<Value, String> {
        let c = &args["context"];
        let s = &args["snapshot"];
        let tick = number(c, "tick");
        let end = number(s, "to");
        let from = number(s, "from");
        *self = Self {
            from: tick,
            end,
            head: number(args, "head"),
            tick: number(args, "head"),
            baseline: text(args, "baseline").to_owned(),
            target: text(s, "digest").to_owned(),
            digest: text(args, "digest").to_owned(),
            branch: args["controller"] == true,
            ..Self::default()
        };
        if !s["recording"].is_null() {
            self.phase = Stage::Load;
            self.recording = true;
            self.event_ids = s.get("eventIds").filter(|v| v.is_array()).cloned();
            self.gap = number(s, "eventGap");
            return Ok(json!({"io":"load","text":as_command(&s["recording"])}));
        }
        if end < tick {
            return Ok(json!({"action":"ignore"}));
        }
        if end == tick && from <= tick {
            let mut fields =
                json!({"serverTick":number(c,"serverTick").max(number(s,"serverTick"))});
            for k in ["clock", "status", "ownership"] {
                if !s[k].is_null() {
                    fields[k] = s[k].clone();
                }
            }
            return Ok(json!({"action":"refresh","fields":fields}));
        }
        if from > tick {
            return Err("Missing snapshot interval".into());
        }
        self.updates = list(&s["commits"])
            .iter()
            .filter(|x| from == tick || number(x, "tick") > tick)
            .cloned()
            .collect();
        if self.head == tick && self.digest != self.baseline {
            self.mismatch = Some(tick);
        }
        self.verify(tick, &self.baseline.clone())
    }
    fn advance(&mut self, stage: Stage) -> Value {
        let io = match stage {
            Stage::Verify => "verify",
            Stage::Forward => "forward",
            _ => "replay",
        };
        self.phase = stage;
        let commands = list(&self.updates[self.index]["commands"])
            .iter()
            .map(as_command)
            .collect::<Vec<_>>();
        json!({"io":io,"commands":commands})
    }
    fn verify(&mut self, tick: u64, digest: &str) -> Result<Value, String> {
        if self.index == self.updates.len() {
            return self.finish(tick, digest);
        }
        if number(&self.updates[self.index], "tick") != tick + 1 {
            return Err("Commit sequence gap".into());
        }
        Ok(self.advance(Stage::Verify))
    }
    fn finish(&mut self, tick: u64, digest: &str) -> Result<Value, String> {
        self.phase = Stage::Idle;
        if tick != self.end || digest != self.target {
            return Err("Invalid simulation baseline".into());
        }
        let repair = self.recording || self.mismatch.is_some() || self.tick < self.end;
        let mut plan = json!({"action":"commit","repair":repair,"head":self.head,"work":{
            "baselines":usize::from(self.recording),"commits":self.updates.len(),"forwardTicks":self.forward}});
        if let Some(first) = self.mismatch {
            plan["correction"] = json!({"firstTick":first,"restoreTick":tick,"from":self.head});
        }
        Ok(plan)
    }
    fn next(&mut self) -> Result<Value, String> {
        let tick = number(&self.updates[self.index], "tick");
        let digest = text(&self.updates[self.index], "digest").to_owned();
        self.index += 1;
        self.verify(tick, &digest)
    }
    fn copy(&mut self, failed: bool) -> Value {
        self.phase = Stage::Copy;
        json!({"io":"copy","fallbacks":usize::from(failed)})
    }
    fn repair(&mut self, v: &Value) -> Value {
        if v["mode"] == "projected" {
            return done();
        }
        if v["previous"] != true {
            let tick = number(v, "tick");
            let digest = text(v, "digest").to_owned();
            *self = Self {
                from: tick,
                end: tick,
                baseline: digest.clone(),
                target: digest,
                branch: v["controller"] == true,
                ..Self::default()
            };
        }
        self.head = number(v, "head");
        self.index = 0;
        if !self.branch || self.recording {
            return self.copy(false);
        }
        if self.from > self.head {
            return self.copy(true);
        }
        self.phase = Stage::Seek;
        json!({"io":"seek","at":self.from,"seek":self.head!=self.from,"optional":true})
    }
    fn replay(&mut self, v: &Value) -> Value {
        if self.index == self.updates.len() {
            self.phase = Stage::Idle;
            if number(v, "tick") != self.end || text(v, "digest") != self.target {
                return self.copy(true);
            }
            return json!({"work":{"branches":1,"rewindTicks":self.head-self.from,"correctionTicks":self.updates.len()}});
        }
        let mut task = self.advance(Stage::Replay);
        task["optional"] = json!(true);
        task
    }
    fn predict(&mut self, v: &Value) -> Result<Value, String> {
        if v["closed"] == true {
            return Err("Network peer closed".into());
        }
        let Some(to) = v["to"].as_u64().filter(|n| *n <= 9007199254740991) else {
            return Err("Invalid prediction tick".into());
        };
        if v["spectator"] == true || v["disconnected"] == true {
            return Ok(json!({"value":v["head"]}));
        }
        if v["mode"] == "projected" {
            return Ok(json!({"smooth":true,"value":v["tick"]}));
        }
        let tick = number(v, "tick");
        *self = Self {
            end: to.min(tick.saturating_add(number(v, "max"))),
            tick: number(v, "head"),
            branch: v["controller"] == true,
            levels: v["levels"] == true,
            slot: json!({"seat":v["seat"],"axes":v["axes"]}),
            ..Self::default()
        };
        let mut last = tick;
        for order in list(&v["pending"]) {
            last = order["tick"]
                .as_u64()
                .unwrap_or_else(|| number(v, "serverTick") + 1)
                .max(last + 1);
            self.orders.insert(last, order.clone());
        }
        Ok(self.forecast(v))
    }
    fn forecast(&mut self, v: &Value) -> Value {
        if self.tick >= self.end || v["ended"] == true {
            self.phase = Stage::Idle;
            return json!({"value":self.tick});
        }
        let read = self.branch && self.orders.contains_key(&(self.tick + 1));
        if self.levels || read {
            self.phase = Stage::Prepare;
            return json!({"io":"prepare","level":self.levels,"controls":read});
        }
        self.schedule(&Value::Null)
    }
    fn schedule(&mut self, v: &Value) -> Value {
        let next = self.tick + 1;
        if v["pending"] == next {
            self.phase = Stage::Idle;
            return json!({"value":self.tick});
        }
        self.phase = Stage::Predict;
        let commands = self
            .orders
            .get(&next)
            .map(|order| command(order, next, &self.slot, &v["controls"], self.branch))
            .into_iter()
            .collect::<Vec<_>>();
        json!({"io":"predict","commands":commands})
    }
}
impl Replay {
    pub(super) fn apply(&mut self, v: &Value) -> Result<Value, String> {
        self.run.update(v)
    }
    pub(super) fn repair(&mut self, v: &Value) -> Value {
        self.forecast.clear();
        self.run.repair(v)
    }
    pub(super) fn predict(&mut self, v: &Value) -> Result<Value, String> {
        self.run.predict(v)
    }
    pub(super) fn resume(&mut self, v: &Value) -> Result<Value, String> {
        let run = &mut self.run;
        if v["failed"] == true {
            return Ok(run.copy(true));
        }
        let tick = number(v, "tick");
        let digest = text(v, "digest");
        Ok(match run.phase {
            Stage::Load => {
                let mut plan = run.finish(tick, digest)?;
                let n = number(v, "events");
                if let Some(ids) = &run.event_ids {
                    let start = n
                        .checked_sub(list(ids).len() as u64)
                        .ok_or("Committed event count mismatch")?;
                    plan["emit"] = json!({"ids":ids,"start":start,"recovered":true});
                    plan["gap"] = json!(run.gap);
                } else {
                    plan["origin"] = json!(n);
                }
                plan
            }
            Stage::Verify => {
                let update = &run.updates[run.index];
                let expected = number(update, "tick");
                if digest != text(update, "digest") || expected != tick {
                    return Err(format!("Committed mismatch at tick {expected}"));
                }
                let events = or(&update["events"], json!([]));
                let missed = self
                    .forecast
                    .remove(&tick)
                    .is_some_and(|h| h != digest && !h.is_empty());
                if run.mismatch.is_none() && (missed || (tick == run.head && run.digest != digest))
                {
                    run.mismatch = Some(tick);
                }
                let mut task = if run.mismatch.is_none() && tick > run.head && run.tick + 1 == tick
                {
                    run.advance(Stage::Forward)
                } else {
                    run.next()?
                };
                task["emit"] = json!({"ids":events});
                task
            }
            Stage::Forward => {
                run.forward += 1;
                run.tick = tick;
                let update = &run.updates[run.index];
                if digest != text(update, "digest") {
                    run.mismatch = Some(number(update, "tick"));
                }
                run.next()?
            }
            Stage::Seek => {
                if tick != run.from || digest != run.baseline || v["ended"] == true {
                    run.copy(true)
                } else if number(v, "horizon") > run.from {
                    run.phase = Stage::Trim;
                    json!({"io":"trim","held":controls(&v["controls"],&Value::Null),"optional":true})
                } else {
                    run.replay(v)
                }
            }
            Stage::Trim => {
                if tick != run.from || number(v, "horizon") != run.from {
                    run.copy(true)
                } else {
                    run.replay(v)
                }
            }
            Stage::Replay => {
                let update = &run.updates[run.index];
                if tick != number(update, "tick") || digest != text(update, "digest") {
                    run.copy(true)
                } else {
                    run.index += 1;
                    run.replay(v)
                }
            }
            Stage::Copy => {
                run.phase = Stage::Idle;
                json!({"work":{"restores":1,"restoreTicks":run.end,"branchFallbacks":number(v,"fallbacks")}})
            }
            Stage::Prepare => run.schedule(v),
            Stage::Predict => {
                if tick != run.tick + 1 {
                    run.phase = Stage::Idle;
                    json!({"value":tick})
                } else {
                    self.forecast.insert(tick, digest.to_owned());
                    run.tick = tick;
                    run.forecast(v)
                }
            }
            Stage::Idle => return Err("No network playback is pending".into()),
        })
    }
}

fn valid_tick(v: &Value) -> Option<u64> {
    v.as_u64().filter(|n| *n <= 9007199254740991)
}
/// A provisional sequence is reserved as soon as a projected input arrives.
/// Lockstep inputs instead acquire their number when the queue drains.
pub(super) fn input(op: &str, v: &Value) -> Result<Value, String> {
    let c = &v["context"];
    let projected = text(c, "mode") == "projected";
    let head = number(c, "head");
    if op == "align" {
        return Ok(json!(number(c, "pending") == 0 && head > number(c, "tick")));
    }
    if op == "reject" {
        return Ok(if projected { Value::Null } else { json!(head) });
    }
    if op == "propose" && c["spectator"] == true {
        return Err("Spectators cannot submit gameplay input.".into());
    }
    if c["disconnected"] == true && op != "receipt" {
        return Err("Reconnect this seat first.".into());
    }
    if op == "propose" {
        let mut proposal = json!({"op":"input"});
        if let Some(tick) = v.get("tick") {
            let tick = valid_tick(tick)
                .filter(|n| *n > 0)
                .ok_or("Invalid input tick")?;
            proposal["tick"] = json!(tick);
        }
        if let Some(condition) = v.get("condition") {
            proposal["condition"] = condition.clone();
        }
        let key = if projected || c["controller"] == true {
            "input"
        } else {
            "command"
        };
        proposal[key] = v["action"].clone();
        let mut out = json!({});
        if projected && c["predictor"] == true {
            let local = number(c, "local");
            proposal["sequence"] = json!(local);
            let server = c["serverTick"]
                .as_u64()
                .unwrap_or_else(|| number(c, "tick"));
            out["local"] = json!(local + 1);
            out["at"] = json!(proposal["tick"].as_u64().unwrap_or(server + 1));
        }
        out["proposal"] = proposal;
        return Ok(out);
    }
    if op == "dispatch" {
        return Ok(if projected && !v["sequence"].is_null() {
            v["sequence"].clone()
        } else {
            c["sequence"].clone()
        });
    }
    let a = &v["accepted"];
    let error = "Invalid proposal receipt";
    let requested = valid_tick(&a["requestedTick"]).ok_or(error)?;
    let seq = valid_tick(&v["sequence"]).ok_or(error)?;
    if a["sequence"] != seq
        || a["recovered"] != true
            && (requested <= number(c, "requested")
                || v.get("tick").is_some_and(|t| *t != requested))
    {
        return Err(error.into());
    }
    let sequence = number(c, "sequence").max(seq + 1);
    let mut response = json!({"tick":requested,"sequence":sequence,"local":number(c,"local").max(sequence),
        "requested":number(c,"requested").max(requested),"serverTick":number(c,"serverTick").max(number(a,"tick"))});
    if !projected && requested <= head {
        response["repair"] = json!(head);
    }
    Ok(response)
}
