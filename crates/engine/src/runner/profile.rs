//! Native fixed-step replay windows. No clocks, samples or recording edits are
//! exposed to gameplay. The existing summary remains available without a selector.
use super::*;
use std::collections::{BTreeMap, BTreeSet};
use world::sdk::Profiler;

type Stage<'a> = (&'a str, f64, f64);
type Tick<'a> = (u32, &'a [Stage<'a>]);

fn tick(row: &Value) -> u32 {
    row["tick"].as_u64().unwrap_or_default() as u32
}
fn key(row: &Value) -> String {
    let kind = row["kind"].as_str().unwrap();
    let name = row["name"].as_str().unwrap();
    if kind == "module" {
        return format!("module.{name}");
    }
    // Valid IDs may contain a dot. Keep module and mark namespaces distinct.
    let module = row["module"].as_str().unwrap().replace('.', "%2E");
    format!("{kind}.{module}.{name}")
}
fn values(row: &Value, mut push: impl FnMut(&str, &str, f64)) {
    let name = key(row);
    if let Some(x) = row["value"].as_f64() {
        push(&name, row["unit"].as_str().unwrap(), x)
    }
    if let Some(x) = row["selfMs"].as_f64() {
        let name = if row["kind"] == "module" {
            format!("selfModule.{}", row["name"].as_str().unwrap())
        } else {
            format!("self.{}", name.strip_prefix("span.").unwrap())
        };
        push(&name, "ms", x)
    }
    if row["kind"] == "extension" {
        if let Some(times)=row["costs"]["time"].as_object(){
            for (phase,ms) in times{
                if let Some(v)=ms.as_f64(){push(&format!("{name}.{phase}"),"ms",v)}
            }
        }
        return;
    }
    if row["kind"] == "module" {
        let module = row["name"].as_str().unwrap();
        if let Some(times)=row["costs"]["vm"].as_object(){
            for (phase,ms) in times{
                if let Some(v)=ms.as_f64(){push(&format!("vm.{module}.{phase}"),"ms",v)}
            }
        }
        if let Some(x) = row["hostCallbackMs"].as_f64() {
            push(&format!("observer.telemetry.{module}"), "ms", x)
        }
        for (field, label, unit) in [
            ("hostPrepareMs", "host", "ms"),
            ("heapGrowthBytes", "heapGrowth", "bytes"),
            ("inputBytes", "input", "bytes"),
            ("outputBytes", "output", "bytes"),
            ("queryVisits", "visits", "entities"),
            ("queryMatches", "matches", "entities"),
            ("commands", "commands", "commands"),
        ] {
            if let Some(x) = row["costs"][field].as_f64() {
                push(&format!("{label}.{module}"), unit, x)
            }
        }
    }
}

struct Window<'a> {
    info: Value,
    ticks: Vec<Tick<'a>>,
    marks: Vec<&'a Value>,
    owner: Option<&'a str>,
    first: u32,
    last: u32,
}
impl<'a> Window<'a> {
    fn select(profile: &'a Profiler, a: &'a Value) -> Result<Self> {
        ensure!(
            !(a.get("spike").is_some() && a.get("center").is_some()),
            "Select center or spike"
        );
        let radius = a.int("radius", 12)?;
        ensure!(radius <= 120, "Use a radius of 0..120 ticks");
        let owner = a.opt("owner");
        let matches = |r: &Value| owner.is_none_or(|v| r["owner"] == v);
        let oldest = profile
            .ticks()
            .next()
            .context("Step the run before selecting a profile window")?
            .0;
        let newest = profile.ticks().last().unwrap().0;
        let mut spike = None::<Value>;
        let center = if let Some(name) = a.opt("spike") {
            let mut best = f64::NEG_INFINITY;
            let mut select =
                |label: &str, unit: &str, value: f64, step: u32, row: Option<&Value>| {
                    if label == name
                        && (value > best || (value == best && step < tick(spike.as_ref().unwrap())))
                    {
                        best = value;
                        spike = Some(json!({"name":name,"tick":step,"value":value,"unit":unit,
                        "call":row.map(|r|&r["call"]),"owner":row.map(|r|&r["owner"])}));
                    }
                };
            for (step, phases) in profile.ticks() {
                for &(label, start, end) in phases {
                    select(label, "ms", end - start, step, None)
                }
            }
            for r in profile
                .markers()
                .filter(|r| matches(r) && (oldest..=newest).contains(&tick(r)))
            {
                values(r, |label, unit, x| select(label, unit, x, tick(r), Some(r)))
            }
            tick(spike.as_ref().with_context(||format!("No retained numeric samples for {name}. Use center and radius to inspect available metrics"))?)
        } else {
            a.int("center", newest)?
        };
        ensure!(
            (oldest..=newest).contains(&center),
            "Use a retained center tick {oldest}..{newest}"
        );
        let first = center.saturating_sub(radius).max(oldest);
        let last = center.saturating_add(radius).min(newest);
        let ticks = profile
            .ticks()
            .filter(|(step, _)| (first..=last).contains(step))
            .collect::<Vec<_>>();
        let mut marks = profile
            .markers()
            .filter(|r| (first..=last).contains(&tick(r)))
            .collect::<Vec<_>>();
        ensure!(
            owner.is_none() || marks.iter().any(|r| matches(r)),
            "No retained marks for this owner in the selected ticks. Batched rows require explicit per-row markers"
        );
        // Markers arrive at span completion. Sort by start and invocation so
        // coarse or equal clock readings still produce properly nested traces.
        marks.sort_by(|a, b| {
            a["at"]
                .as_f64()
                .unwrap()
                .total_cmp(&b["at"].as_f64().unwrap())
                .then_with(|| identity(a).cmp(&identity(b)))
        });
        let info = json!({"oldest":oldest,"newest":newest,"center":center,"radius":radius,"first":first,"last":last,
            "ticks":ticks.len(),"clipped":center-first<radius||last-center<radius,
            "spike":spike,"owner":owner,"oldestMarkerTick":profile.markers().next().map(tick)});
        Ok(Self {
            info,
            ticks,
            marks,
            owner,
            first,
            last,
        })
    }

    fn matches(&self, r: &Value) -> bool {
        self.owner.is_none_or(|v| r["owner"] == v)
    }

    fn report(&self, result: &mut Value, start: usize, limit: usize) {
        let mut data = BTreeMap::<String, (String, Vec<f64>)>::new();
        let mut put = |key: &str, unit: &str, value: f64| {
            data.entry(key.to_owned())
                .or_insert_with(|| (unit.to_owned(), vec![]))
                .1
                .push(value);
        };
        let mut raw = vec![];
        for &(step, phases) in &self.ticks {
            let mut cpu = json!({});
            for &(name, t0, t1) in phases {
                put(name, "ms", t1 - t0);
                cpu[name] = json!(t1 - t0);
            }
            raw.push(json!({"tick":step,"at":phases[0].1,"values":cpu}));
        }
        let mut tracked = json!({});
        let mut page = vec![];
        let mut count = 0;
        for &r in &self.marks {
            if !self.matches(r) {
                continue;
            }
            values(r, &mut put);
            if r["kind"] == "track" {
                tracked[key(r)] = json!({"owner":r["owner"],"tick":r["tick"],"unit":r["unit"],"value":r["value"]});
            }
            if count >= start && page.len() < limit {
                page.push(r)
            }
            count += 1;
        }
        let mut summary = json!({});
        for (key, (unit, v)) in data {
            let mut stats = Profiler::statistics(&v, &unit);
            if key.starts_with("counter.") {
                stats["delta"] = json!(v.iter().sum::<f64>());
            }
            summary[key] = stats;
        }
        let next = start + page.len();
        result["telemetry"]["selected"] = json!(count);
        result["telemetry"]["next"] = json!((next < count).then_some(next));
        result["telemetry"]["rows"] = json!(page);
        result["selection"] = self.info.clone();
        result["samples"] = Value::Array(raw);
        result["metrics"] = summary;
        result["tracked"] = tracked;
    }

    fn trace(&self, result: &Value) -> Result<Value> {
        const EVENT_LIMIT: usize = 4096;
        let origin = self.ticks[0].1[0].1;
        let micros = |x: f64| ((x - origin) * 1000.).round() as i64;
        let mut events = vec![];
        for (tid, label) in [
            (1, "Simulation"),
            (2, "Psychoscript"),
            (3, "Counters and gauges"),
            (4, "Portable extensions"),
        ] {
            events.push(json!({"ph":"M","pid":1,"tid":tid,"ts":0,"name":"thread_name","args":{"name":label}}))
        }
        for &(step, phases) in &self.ticks {
            for &(name, start, end) in phases {
                let ts = micros(start);
                events.push(json!({"ph":"X","pid":1,"tid":1,"name":name,"ts":ts,
                    "dur":micros(end)-ts,"cat":"cpu","args":{"tick":step,"shared":true}}))
            }
        }
        // Keep ancestors of selected spans for the flame view. Their time is
        // never charged to the selected actor in the numerical report.
        let mut included = BTreeSet::new();
        for &r in self.marks.iter().rev() {
            let (call, id) = identity(r);
            if self.matches(r) || included.contains(&(call, id)) {
                included.insert((call, id));
                if let Some(parent) = r["parent"].as_u64() {
                    included.insert((call, parent));
                }
            }
        }
        let mut totals = BTreeMap::<String, f64>::new();
        for &r in &self.marks {
            if !included.contains(&identity(r)) {
                continue;
            }
            ensure!(
                events.len() < EVENT_LIMIT,
                "Trace exceeds {EVENT_LIMIT} events. Narrow the tick window or select an owner"
            );
            let name = key(r);
            let start = r["at"].as_f64().unwrap();
            let ts = micros(start);
            let mut args = json!({"tick":r["tick"],"owner":r["owner"],"module":r["module"],
                "call":r["call"],"id":r["id"],"parent":r["parent"],"unit":r["unit"],"depth":r["depth"],
                "shared":r["shared"],"contextOnly":!self.matches(r)});
            match r["kind"].as_str().unwrap() {
                "extension" => {
                    args["costs"]=r["costs"].clone();
                    let end=start+r["value"].as_f64().unwrap();
                    events.push(json!({"ph":"X","pid":1,"tid":4,"name":name,"ts":ts,
                        "dur":micros(end)-ts,"cat":"extension","args":args}));
                }
                "module" | "span" => {
                    args["selfMs"] = r["selfMs"].clone();
                    if r["kind"] == "module" {
                        args["phase"] = r["phase"].clone();
                        args["rows"] = r["rows"].clone();
                        args["costs"] = r["costs"].clone();
                    }
                    let end = start + r["value"].as_f64().unwrap();
                    events.push(json!({"ph":"X","pid":1,"tid":2,"name":name,"ts":ts,
                        "dur":micros(end)-ts,"cat":"script","args":args}));
                }
                "track" => {
                    args["value"] = r["value"].clone();
                    events.push(
                        json!({"ph":"i","s":"t","pid":1,"tid":2,"name":name,"ts":ts,"args":args}),
                    );
                }
                _ => {
                    let name = format!(
                        "{} [{}] ({})",
                        name,
                        r["owner"].as_str().unwrap(),
                        r["unit"].as_str().unwrap()
                    );
                    let mut value = r["value"].as_f64().unwrap();
                    if r["kind"] == "counter" {
                        let total = totals.entry(name.clone()).or_default();
                        *total += value;
                        value = *total;
                    }
                    events.push(json!({"ph":"C","pid":1,"tid":3,"name":name,"ts":ts,"args":{"value":value}}));
                }
            }
        }
        let trace = json!({"traceEvents":events,"displayTimeUnit":"ms",
            "metadata":{"selection":self.info,"cpuOrigin":origin,"timeUnit":"us","recording":result["recording"],
                "build":result["build"],"revision":result["revision"],"device":result["device"],
                "digest":result["digest"],"inputDigest":result["inputDigest"],"profile":result["profile"],
                "dropped":result["telemetry"]["dropped"],"expired":result["telemetry"]["expired"]}});
        ensure!(
            serde_json::to_vec(&trace)?.len() <= 4 * 1024 * 1024,
            "Trace exceeds 4 MiB. Narrow the tick window or select an owner"
        );
        Ok(trace)
    }
}

fn identity(r: &Value) -> (u64, u64) {
    (r["call"].as_u64().unwrap(), r["id"].as_u64().unwrap())
}

// The run is the private replay reconstructed by the read command. Seek,
// profiler setup, hashes, event comparisons and report generation are never
// timed. Alternating AB/BA reduces systematic first/second-arm bias.
fn overhead(run: &mut Run, first: u32, last: u32, pairs: u32) -> Result<Value> {
    let ticks = last - first + 1;
    ensure!(
        (2..=12).contains(&pairs) && pairs % 2 == 0,
        "Use an even number of pairs from 2 to 12"
    );
    ensure!(
        2 * pairs * ticks <= 2048,
        "Matched trials allow up to 2048 timed ticks. Reduce pairs or radius"
    );
    let mut rows = vec![];
    let mut plain = vec![];
    let mut measured = vec![];
    let mut changes = vec![];
    let mut evidence = None;
    for i in 0..pairs {
        let mut timings = [0.; 2];
        for index in if i % 2 == 0 { [0, 1] } else { [1, 0] } {
            run.clear_profiles();
            let step = run.seek(first - 1).map_err(anyhow::Error::msg)?;
            ensure!(step == first - 1, "Could not reconstruct profiling prefix");
            let prefix = run.state.digest();
            let events = run.events.len();
            let receipts = run.receipts.len();
            if index == 1 {
                run.capture_profiles(timestamp);
            }
            let t0 = timestamp();
            let end = run.advance(ticks).map_err(anyhow::Error::msg)?;
            timings[index] = timestamp() - t0;
            ensure!(end == last, "Matched trial ended before the selected tick");
            let current = json!({"prefixDigest":prefix,"digest":run.state.digest(),
                "events":world::fingerprint(&&run.events[events..]),
                "receipts":world::fingerprint(&&run.receipts[receipts..])});
            if let Some(previous) = &evidence {
                ensure!(
                    *previous == current,
                    "Profiling altered state, events or input receipts"
                )
            } else {
                evidence = Some(current)
            }
        }
        let [a, b] = timings;
        let delta = (b - a) / ticks as f64;
        plain.push(a / ticks as f64);
        measured.push(b / ticks as f64);
        changes.push(delta);
        rows.push(json!({"pair":i+1,"order":if i%2==0{"AB"}else{"BA"},
            "plainMs":a,"instrumentedMs":b,"deltaMs":b-a,"deltaPerTick":delta}));
    }
    Ok(
        json!({"first":first,"last":last,"pairs":pairs,"ticksPerArm":ticks,"timedTicks":2*ticks*pairs,
        "method":"A disables profiling. B records full native observations. Timed Run.advance excludes seek, setup, digest validation and export.",
        "scope":"Complete selected ticks across all owners. Negative differences are possible. Machine load and scheduler noise are uncontrolled.",
        "parity":evidence,"rows":rows,"plain":Profiler::statistics(&plain,"ms/tick"),
        "instrumented":Profiler::statistics(&measured,"ms/tick"),
        "delta":Profiler::statistics(&changes,"ms/tick")}),
    )
}

// Inspect a failed next tick on the freshly reconstructed committed prefix.
// No attempted effect or duration is added to committed sample counts.
fn failure(run: &mut Run, expected: String) -> Result<Value> {
    let digest = run.state.digest();
    let tick = run.state.tick + 1;
    let events = run.events.len();
    let receipts = run.receipts.len();
    run.clear_profiles();
    run.capture_profiles(timestamp);
    let start = timestamp();
    let actual = run.step().err();
    let elapsed = timestamp() - start;
    let unchanged = run.state.tick + 1 == tick
        && digest == run.state.digest()
        && events == run.events.len()
        && receipts == run.receipts.len();
    ensure!(
        unchanged && actual.as_ref() == Some(&expected),
        "The paused failure could not be reproduced from its committed prefix"
    );
    let profile = run.profiles();
    Ok(
        json!({"tick":tick,"message":expected,"committed":false,"reproduced":true,
        "prefixDigest":digest,"elapsedMs":elapsed,"rejection":profile.rejection(),
        "rows":profile.snapshot()["rows"]}),
    )
}

pub(super) fn inspect(mut live: Live, a: &Value) -> Result<Value> {
    let profile = live.run.profiles();
    let mut result = profile.snapshot();
    let start = a.int("start", 0)? as usize;
    let limit = a.int("limit", 128)?.clamp(1, 512) as usize;
    let selected = ["center", "spike", "radius", "trace", "owner", "pairs"]
        .iter()
        .any(|k| a.get(k).is_some());
    let recording = live.run.recording();
    result["telemetry"] = profile.metrics(
        if selected { 0 } else { start },
        if selected { 0 } else { limit },
    );
    result["build"] = json!(live.build);
    result["tick"] = json!(recording.ticks);
    result["digest"] = json!(recording.digest);
    result["recording"] = json!(recording.integrity);
    result["revision"] = json!(live.revision);
    result["inputDigest"] = json!(world::fingerprint(&recording.inputs));
    result["simulation"] = json!(recording.simulation);
    result["seed"] = json!(recording.seed);
    result["vmMemory"] = json!(live.run.rules.memory_estimate());
    result["device"] = json!(format!(
        "{} {}",
        std::env::consts::OS,
        std::env::consts::ARCH
    ));
    result["source"] = json!("instrumented native replay");
    result["profile"] = json!({
        "mode":"native instrumented replay","clock":"monotonic Instant, ms","debug":cfg!(debug_assertions),
        "distribution":"nearest rank, population variance, median absolute deviation and p95 absolute successive difference",
        "attribution":"CPU intervals and multi-row batches are shared. owner selects script markers only. Module time includes VM marshalling. selfMs subtracts directly nested spans.",
        "scope":"rows are whole replay. Selected metrics count invocations or marks separately. Telemetry coverage and callback costs describe the retained replay recorder.",
        "overhead":"hostCallbackMs excludes VM conversions, buffering and export. Request pairs for a matched timing trial.",
        "unavailable":["GPU and browser presentation in headless mode","Exact retired VM instructions and allocation counts"]
    });
    let mut trial = None;
    if selected {
        let window = Window::select(profile, a)?;
        window.report(&mut result, start, limit);
        if a.flag("trace") {
            result["trace"] = window.trace(&result)?;
        }
        if a.get("pairs").is_some() {
            trial = Some((window.first, window.last, a.int("pairs", 0)?));
        }
    }
    if let Some(paused) = live.run.paused_error.take() {
        result["fault"] = failure(&mut live.run, paused)?;
    }
    if let Some((first, last, pairs)) = trial {
        result["overhead"] = overhead(&mut live.run, first, last, pairs)?;
    }
    Ok(result)
}
