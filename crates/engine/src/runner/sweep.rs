//! Batch counterfactuals. One request runs many variants of a stored run
//! (seed, interventions, extra inputs) on a bounded set of worker threads.
//!
//! `world::Run` holds a script session and cannot cross threads. Everything a
//! worker needs is read from the journal on the calling thread: the run ledger
//! and the programs it names. A worker builds each variant as a new run from
//! that data and steps it from tick 0. A variant never observes another
//! variant, the worker that ran it, or the clock, so reports depend only on
//! the request.
use super::*;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

pub(super) const OP: &str = "run.sweep";
/// Variants in one request.
pub(super) const MAX_VARIANTS: usize = 256;
/// Worker threads, whatever the machine offers or the caller asks for.
pub(super) const MAX_WORKERS: usize = 16;
/// Simulated ticks a single call may run before answering. Larger sweeps are
/// queued as jobs. Each variant counts every tick from 0 to its last tick,
/// because a fork replays its prefix.
pub(super) const INLINE_WORK: u64 = 4 * world::MAX_TICKS as u64;
/// Simulated ticks in any sweep: every variant at the engine's tick limit.
pub(super) const MAX_WORK: u64 = MAX_VARIANTS as u64 * world::MAX_TICKS as u64;
const MAX_REQUEST: usize = 1024 * 1024;
const MAX_INPUTS: usize = 2048;
const MAX_EDITS: usize = 32;
const MAX_SAMPLES: u64 = 300_000;
/// Events and receipts one variant may accumulate before it is stopped.
const MAX_JOURNAL: usize = 250_000;
/// Serialized report of one variant, and of all of them. The whole response
/// has to fit a 4 MiB receipt.
const MAX_REPORT: usize = 16 * 1024;
const MAX_REPORTS: usize = 3 * 1024 * 1024;
/// A stored run ledger, the limit every run.* mutation applies.
const MAX_LEDGER: usize = 4 * 1024 * 1024;
/// Active runs in one session, the limit run.start and run.fork apply.
const MAX_RUNS: usize = 32;
/// Estimated bytes of live runs across all workers.
const MEMORY: usize = 2 << 30;
/// Retained state copies in one run: its checkpoint cache, current and initial state.
/// A worker holds one run at a time.
const STATE_COPIES: usize = 52;
/// The main thread's stack size, so a script that fits there fits in a worker.
const STACK: usize = 8 << 20;

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
struct Change {
    tick: Option<u32>,
    changes: Value,
}
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
struct Spec {
    name: String,
    seed: Option<u32>,
    tick: Option<u32>,
    ticks: Option<u32>,
    keep_inputs: Option<bool>,
    inputs: Vec<Command>,
    interventions: Vec<Change>,
}
/// A variant with every default resolved against the base run.
struct Variant {
    name: String,
    seed: Option<u32>,
    tick: u32,
    end: u32,
    from: u32,
    keep: bool,
    inputs: Vec<Command>,
    edits: Vec<(u32, Value)>,
}
struct Plan {
    probes: Vec<observe::Probe>,
    every: u32,
    /// Byte limit of one variant report: 16 KiB, less when 3 MiB shared by all variants gives less.
    report: usize,
    variants: Vec<Variant>,
    workers: Option<usize>,
    persist: bool,
    work: u64,
}
/// What the calling thread learned about the stored run.
struct Base {
    tick: u32,
    horizon: u32,
    limit: u32,
    epochs: bool,
    edits: Vec<u32>,
    /// Active runs in the session, counted before any work.
    runs: usize,
}
impl Plan {
    fn parse(a: &Value, base: &Base) -> Result<Self> {
        ensure!(a.to_string().len() <= MAX_REQUEST, "sweep request exceeds 1 MiB");
        let probes = observe::probes(&a["probes"])?;
        let every = a.int("every", 1)?;
        ensure!(every > 0, "expected a positive cadence");
        let specs: Vec<Spec> = serde_json::from_value(a["variants"].clone())?;
        ensure!((1..=MAX_VARIANTS).contains(&specs.len()), "sweep 1–{MAX_VARIANTS} variants per request");
        let workers = a.get("workers").map(|_| a.int("workers", 1)).transpose()?.map(|n| n as usize);
        ensure!(workers.is_none_or(|n| (1..=MAX_WORKERS).contains(&n)), "workers must be 1–{MAX_WORKERS}");
        let persist = a.flag("persist");
        ensure!(
            !persist || base.runs + specs.len() <= MAX_RUNS,
            "persist keeps every variant as a run and a session holds {MAX_RUNS}. Stop old runs or sweep at most {} variants",
            MAX_RUNS.saturating_sub(base.runs)
        );
        let mut names = BTreeSet::new();
        let mut variants = Vec::with_capacity(specs.len());
        let mut work = 0;
        for (i, spec) in specs.into_iter().enumerate() {
            let name = if spec.name.is_empty() { format!("v{i}") } else { spec.name };
            ensure!(name.len() <= 96 && !name.chars().any(char::is_control), "variant {i}: invalid name");
            ensure!(names.insert(name.clone()), "duplicate variant name {name}");
            let tick = match spec.tick {
                Some(t) => t,
                None => a.int("tick", base.tick)?,
            };
            ensure!(tick <= base.horizon, "variant {name}: fork tick {tick} is past the recorded tick {}", base.horizon);
            let ticks = match spec.ticks {
                Some(n) => n,
                None => a.int("ticks", 0)?,
            };
            ensure!(ticks <= world::MAX_TICKS, "variant {name}: ticks outside 0..{}", world::MAX_TICKS);
            let end = tick.saturating_add(ticks).min(base.limit);
            let from = a.int("from", tick)?;
            ensure!(from <= end, "variant {name}: measure from a tick up to its last tick {end}");
            ensure!(
                ((end - from) / every + 1) as u64 * probes.len() as u64 <= MAX_SAMPLES,
                "variant {name}: narrow the interval or reduce the cadence"
            );
            if spec.seed.is_some() {
                ensure!(!base.epochs, "variant {name}: a seed variant needs a base run without module changes");
                ensure!(
                    base.edits.iter().all(|t| *t > tick),
                    "variant {name}: interventions in the base run are bound to its seed. Fork before them or use tick 0"
                );
            }
            ensure!(spec.inputs.len() <= MAX_INPUTS, "variant {name}: at most {MAX_INPUTS} inputs");
            ensure!(spec.interventions.len() <= MAX_EDITS, "variant {name}: at most {MAX_EDITS} interventions");
            let mut edits = Vec::with_capacity(spec.interventions.len());
            for change in spec.interventions {
                let at = change.tick.unwrap_or(tick);
                ensure!(
                    (tick..=end).contains(&at) && edits.last().is_none_or(|(t, _)| *t <= at),
                    "variant {name}: order interventions by tick within {tick}..{end}"
                );
                edits.push((at, change.changes));
            }
            work += end as u64;
            let keep = spec.keep_inputs.unwrap_or_else(|| a.flag("keepInputs"));
            variants.push(Variant { name, seed: spec.seed, tick, end, from, keep, inputs: spec.inputs, edits });
        }
        ensure!(work <= MAX_WORK, "sweep exceeds {MAX_WORK} simulated ticks");
        let report = MAX_REPORT.min(MAX_REPORTS / variants.len());
        Ok(Self { probes, every, report, variants, workers, persist, work })
    }
}

type Key = (String, Option<String>);
/// Projects and bytecode for every revision or build a run names, by the
/// keys the journal loader was asked for while rebuilding it once.
struct Programs {
    root: Key,
    table: BTreeMap<Key, (Project, Vec<u8>)>,
}
impl Programs {
    fn capture(db: &Db, rev: &str, old: Saved) -> Result<(Self, Live)> {
        let seen = RefCell::new((None, BTreeMap::new()));
        let live = from_saved(
            &|rev, build, seed, seat| {
                let (p, code) = source(db, rev, build)?;
                let run = project::run(&p, &code, seed, seat)?;
                let key: Key = (rev.to_string(), build.map(str::to_owned));
                let mut seen = seen.borrow_mut();
                seen.0.get_or_insert_with(|| key.clone());
                seen.1.insert(key, (p, code));
                Ok(run)
            },
            rev.to_string(),
            old,
            false,
        )?;
        let (root, table) = seen.into_inner();
        Ok((Self { root: root.context("run names no program")?, table }, live))
    }
    fn load(&self, rev: &str, build: Option<&str>, seed: u32, seat: u8) -> Result<Run> {
        let key: Key = (rev.to_string(), build.map(str::to_owned));
        let (p, code) = self.table.get(&key).context("program was not captured for this run")?;
        project::run(p, code, seed, seat)
    }
    /// The program the run started with, at a new seed.
    fn root(&self, seed: u32, seat: u8) -> Result<Run> {
        let (p, code) = &self.table[&self.root];
        project::run(p, code, seed, seat)
    }
}

/// A variant kept as an experimental run: the ledger run.fork would store.
#[derive(Clone)]
pub(super) struct Ledger {
    pub(super) revision: String,
    pub(super) data: Vec<u8>,
}
struct Outcome {
    report: Value,
    ledger: Option<Ledger>,
}
struct Shared<'a> {
    plan: &'a Plan,
    programs: &'a Programs,
    parent: &'a str,
    revision: &'a str,
    old: &'a Saved,
    next: AtomicUsize,
    stop: AtomicBool,
}
impl Shared<'_> {
    /// A new run at tick 0 holding what a fork at the variant's tick keeps of
    /// the stored run: its module epochs, interventions and inputs up to that
    /// tick. Stepping it there is the replay `Run::branch` does for run.fork,
    /// built from the ledger so no worker needs a copy of the base run.
    fn start(&self, v: &Variant) -> Result<Live> {
        let (old, r) = (self.old, &self.old.recording);
        let seed = v.seed.unwrap_or(r.seed);
        let mut run = self.programs.root(seed, r.seat)?;
        let mut place = (self.revision.to_string(), old.build.clone(), vec![]);
        // A new seed starts the first program again with the stored commands
        // only. Plan::parse refused a base whose module epochs or interventions
        // up to the fork are bound to the stored seed.
        if v.seed.is_none() {
            let kept = r.epochs.iter().take_while(|e| e.tick <= v.tick).count();
            for (k, epoch) in r.epochs[..kept].iter().enumerate() {
                // As in `restore`: the last epoch of the run targets its pinned revision.
                let next = if k + 1 == r.epochs.len() {
                    self.programs.load(self.revision, old.build.as_deref(), seed, r.seat)?
                } else {
                    self.programs.load(&epoch.to, None, seed, r.seat)?
                };
                run.trust_epoch(epoch.clone(), &next).map_err(anyhow::Error::msg)?;
            }
            run.trust_edits(old.edits.iter().filter(|e| e.tick <= v.tick).cloned().collect()).map_err(anyhow::Error::msg)?;
            // Applies epochs and interventions at tick 0, as `Run::restore` does.
            run.reset(seed, r.seat).map_err(anyhow::Error::msg)?;
            place = fork_point(&r.epochs, self.revision, &old.build, &old.patches, v.tick);
        }
        self.inputs(&mut run, |tick| tick <= v.tick)?;
        let (revision, build, patches) = place;
        Ok(Live { origin: Some(self.parent.to_string()), build, base_build: old.base(), stream: 0, revision, run, version: 0, patches })
    }
    /// Enqueue the stored run's commands for the selected ticks, in ledger order.
    fn inputs(&self, run: &mut Run, select: impl Fn(u32) -> bool) -> Result<()> {
        for cmd in self.old.recording.inputs.iter().filter(|c| select(c.tick)) {
            run.enqueue(cmd.clone()).map_err(anyhow::Error::msg)?;
        }
        Ok(())
    }
    fn failed(&self, i: usize, error: &str) -> Outcome {
        let v = &self.plan.variants[i];
        let report = json!({"index":i,"name":v.name,"status":"failed","forkTick":v.tick,"error":error});
        Outcome { report, ledger: None }
    }
}
fn panic_text(panic: Box<dyn std::any::Any + Send>) -> String {
    let text = panic.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| panic.downcast_ref::<String>().cloned());
    format!("variant panicked: {}", text.unwrap_or_else(|| "unknown payload".into()))
}
fn work(shared: &Shared, results: mpsc::SyncSender<(usize, Outcome)>) {
    loop {
        let i = shared.next.fetch_add(1, Ordering::Relaxed);
        if i >= shared.plan.variants.len() || shared.stop.load(Ordering::Relaxed) {
            break;
        }
        // Unwinding builds confine a panic to its variant. Release builds abort
        // the process instead, see docs/parallel-simulation.md.
        let outcome = match catch_unwind(AssertUnwindSafe(|| variant(shared, i))) {
            Ok(Ok(Some(outcome))) => outcome,
            Ok(Ok(None)) => break,
            Ok(Err(e)) => shared.failed(i, &format!("{e:#}")),
            Err(panic) => shared.failed(i, &panic_text(panic)),
        };
        if results.send((i, outcome)).is_err() {
            break;
        }
    }
}
/// Run one variant from tick 0 to its last tick. `None` means the sweep was stopped.
fn variant(shared: &Shared, i: usize) -> Result<Option<Outcome>> {
    let plan = shared.plan;
    let v = &plan.variants[i];
    #[cfg(test)]
    if v.name == super::sweep_tests::PANIC {
        panic!("injected");
    }
    let mut sampler = observe::Sampler::new(&plan.probes, v.from, plan.every, None);
    let mut live = shared.start(v)?;
    let run = &mut live.run;
    let first = run.interventions().len();
    let mut next = 0;
    let mut status = "completed";
    loop {
        let t = run.state.tick;
        // The fork: later commands of the stored run are dropped unless kept.
        if t == v.tick {
            if v.keep {
                shared.inputs(run, |tick| tick > v.tick)?;
            }
            for cmd in &v.inputs {
                run.enqueue(cmd.clone()).map_err(anyhow::Error::msg)?;
            }
        }
        while next < v.edits.len() && v.edits[next].0 == t {
            run.intervene(v.edits[next].1.clone()).map_err(anyhow::Error::msg)?;
            next += 1;
        }
        sampler.see(run)?;
        if t >= v.end {
            break;
        }
        if run.state.result.is_some() {
            status = "ended";
            break;
        }
        if shared.stop.load(Ordering::Relaxed) {
            return Ok(None);
        }
        if run.step().is_err() {
            ensure!(run.paused_error.is_some(), "tick {} failed outside the script", t + 1);
            status = "paused";
            break;
        }
        ensure!(
            run.events.len() + run.receipts.len() <= MAX_JOURNAL,
            "variant exceeded {MAX_JOURNAL} events and receipts at tick {}",
            run.state.tick
        );
    }
    run.state.invariant().map_err(anyhow::Error::msg)?;
    let tick = run.state.tick;
    let applied: Vec<_> = run.interventions()[first..].iter().map(|e| json!({"tick":e.tick,"before":e.before,"after":e.after})).collect();
    let mut report = json!({"index":i,"name":v.name,"status":status,"seed":run.initial.seed,"forkTick":v.tick,
        "tick":tick,"digest":run.state.digest(),"outcome":run.state.result,"from":v.from,"to":tick,"every":plan.every,
        "samples":sampler.count(),"lastSample":sampler.last(),"summary":sampler.summary(),
        "interventions":applied,"skipped":v.edits.len()-next,"events":run.events.len()});
    if let Some(error) = &run.paused_error {
        report["failure"] = json!({"message":error,"lastValidTick":tick});
    }
    ensure!(
        serde_json::to_vec(&report)?.len() <= plan.report,
        "variant report exceeds {} bytes. Use fewer probes, a narrower field or a reduction",
        plan.report
    );
    let ledger = if plan.persist {
        let data = serde_json::to_vec(&live.saved())?;
        ensure!(data.len() < MAX_LEDGER, "run ledger too large");
        Some(Ledger { revision: live.revision, data })
    } else {
        None
    };
    Ok(Some(Outcome { report, ledger }))
}
/// Fan the variants out and gather reports in request order. The result
/// channel holds at most one finished variant per worker.
fn execute(shared: &Shared, workers: usize, progress: &mut dyn FnMut(usize, usize) -> Result<()>) -> Result<Vec<Outcome>> {
    let total = shared.plan.variants.len();
    let mut slots: Vec<Option<Outcome>> = (0..total).map(|_| None).collect();
    let (results, finished) = mpsc::sync_channel(workers);
    let mut status = Ok(());
    thread::scope(|scope| {
        let mut started = 0;
        for k in 0..workers {
            let results = results.clone();
            let spawned = thread::Builder::new().name(format!("sweep-{k}")).stack_size(STACK).spawn_scoped(scope, move || work(shared, results));
            match spawned {
                Ok(_) => started += 1,
                // Fewer threads give the same reports. None at all is an error.
                Err(e) if started == 0 => {
                    status = Err(anyhow::Error::from(e).context("could not start a sweep worker"));
                    break;
                }
                Err(_) => break,
            }
        }
        drop(results);
        let mut done = 0;
        loop {
            // Wake without a result too, so a cancelled job stops mid-variant.
            match finished.recv_timeout(Duration::from_millis(250)) {
                Ok((i, outcome)) => {
                    slots[i] = Some(outcome);
                    done += 1;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
            if status.is_ok() {
                if let Err(e) = progress(done, total) {
                    shared.stop.store(true, Ordering::Relaxed);
                    status = Err(e);
                }
            }
        }
    });
    status?;
    slots.into_iter().map(|slot| slot.context("a sweep worker stopped before reporting")).collect()
}

/// A finished sweep or playtest, not yet visible to the session.
pub(crate) struct Output {
    report: Value,
    parent: String,
    playtest: bool,
    /// Ledgers by variant or finding index, present when the request asked to persist.
    ledgers: Option<Vec<(usize, Ledger)>>,
}
impl Output {
    pub(super) fn from_playtest(report: Value, ledgers: Option<Vec<(usize, Ledger)>>) -> Self {
        Self { report, parent: String::new(), playtest: true, ledgers }
    }
    /// Record the result inside the caller's transaction. Persisted variants
    /// become experimental runs of the session, all of them or none.
    pub(crate) fn publish(mut self, sql: &rusqlite::Connection, s: &Session) -> Result<Value> {
        let Some(ledgers) = self.ledgers else { return Ok(self.report) };
        let count: i64 = sql.query_row("select count(*) from runs where session=? and stopped is null", [&s.id], |r| r.get(0))?;
        ensure!(count as usize + ledgers.len() <= MAX_RUNS, "stop an old run before persisting {} more", ledgers.len());
        let mut ids = Vec::with_capacity(ledgers.len());
        for (i, ledger) in ledgers {
            let id = store::token(sql, "run")?;
            sql.execute("insert into runs(id,session,revision,data) values(?,?,?,?)", params![id, s.id, ledger.revision, ledger.data])?;
            if self.playtest {
                self.report["findings"][i]["reproducer"]["run"] = json!(id);
            } else {
                self.report["variants"][i]["run"] = json!(id);
            }
            ids.push(id);
        }
        if self.playtest {
            store::event(sql, super::qa_playtest::OP, &s.actor, &json!({"runs":ids,"experiment":true}))?;
        } else {
            store::event(sql, OP, &s.actor, &json!({"run":self.parent,"runs":ids,"experiment":true}))?;
        }
        self.report["persisted"] = json!(ids);
        Ok(self.report)
    }
}
/// The stored run, its programs and a checked plan, all read on this thread.
struct Prepared {
    plan: Plan,
    programs: Programs,
    parent: String,
    revision: String,
    old: Saved,
    base: Value,
    bytes: usize,
}
impl Prepared {
    fn load(db: &Db, s: &Session, a: &Value) -> Result<Self> {
        let parent = a.text("run")?.to_string();
        let (revision, ledger) = super::ledger(db, s, &parent)?;
        let (programs, live) = Programs::capture(db, &revision, serde_json::from_slice(&ledger)?)?;
        let run = &live.run;
        let base = Base {
            tick: run.state.tick,
            horizon: run.horizon,
            limit: run.state.limit,
            epochs: !run.epochs().is_empty(),
            edits: run.interventions().iter().map(|e| e.tick).collect(),
            runs: db.sql.query_row("select count(*) from runs where session=? and stopped is null", [&s.id], |r| r.get::<_, i64>(0))? as usize,
        };
        let plan = Plan::parse(a, &base)?;
        let state = serde_json::to_vec(&run.state)?.len();
        let bytes = state * STATE_COPIES + ledger.len();
        let base = json!({"run":parent,"tick":base.tick,"digest":run.state.digest(),"version":live.version,
            "revision":live.revision,"build":live.build,"simulation":run.simulation,"experiment":live.origin.is_some()});
        Ok(Self { plan, programs, parent, revision, old: serde_json::from_slice(&ledger)?, base, bytes })
    }
    fn workers(&self) -> usize {
        let cores = thread::available_parallelism().map_or(1, |n| n.get());
        let fit = (MEMORY / self.bytes.max(1)).max(1);
        self.plan.workers.unwrap_or(cores).min(MAX_WORKERS).min(fit).min(self.plan.variants.len())
    }
    /// What a queued sweep must find unchanged when it starts.
    fn pin(&self) -> Value {
        json!({"run":self.base["run"],"version":self.base["version"],"tick":self.base["tick"],"digest":self.base["digest"]})
    }
    fn run(self, mode: &str, progress: &mut dyn FnMut(usize, usize) -> Result<()>) -> Result<Output> {
        let workers = self.workers();
        let shared = Shared {
            plan: &self.plan,
            programs: &self.programs,
            parent: &self.parent,
            revision: &self.revision,
            old: &self.old,
            next: AtomicUsize::new(0),
            stop: AtomicBool::new(false),
        };
        let start = Instant::now();
        let mut outcomes = execute(&shared, workers, progress)?;
        let wall = start.elapsed().as_secs_f64() * 1000.;
        let ledgers = self.plan.persist.then(|| outcomes.iter_mut().enumerate().filter_map(|(i, o)| Some((i, o.ledger.take()?))).collect());
        let rows: Vec<&Value> = outcomes.iter().map(|o| &o.report).collect();
        let failed = rows.iter().filter(|r| r["status"] == "failed").count();
        // Only `execution` may differ between two runs of the same request.
        let report = json!({"mode":mode,"run":self.parent,"base":self.base,"probes":self.plan.probes.len(),"every":self.plan.every,
            "count":rows.len(),"failed":failed,"work":self.plan.work,"variants":rows,
            "execution":{"workers":workers,"wallMs":wall,"workerBytes":self.bytes}});
        Ok(Output { report, parent: self.parent, playtest: false, ledgers })
    }
}
pub(super) fn dispatch(db: &Db, s: &Session, a: &Value) -> Result<Value> {
    let key = store::request(a)?;
    if let Some(value) = store::receipt(&db.sql, &s.actor, OP, key, a)? {
        return Ok(value);
    }
    let prepared = Prepared::load(db, s, a)?;
    if a.flag("background") || prepared.plan.work > INLINE_WORK {
        let summary = json!({"run":prepared.parent,"base":prepared.pin(),"count":prepared.plan.variants.len(),"work":prepared.plan.work});
        return crate::jobs::submit_sweep(db, s, a, &prepared.revision, summary);
    }
    let output = prepared.run("inline", &mut |_, _| Ok(()))?;
    store::once(&db.sql, &s.actor, OP, a, |sql| {
        store::check_active(sql, s)?;
        output.publish(sql, s)
    })
}
/// Job entry point. `args` are the job's stored arguments: the request and
/// the base run it was checked against. `progress(done, total)` is called
/// after each variant and at least every 250 ms. An error from it stops the sweep.
pub(crate) fn background(db: &Db, s: &Session, args: &Value, progress: &mut dyn FnMut(usize, usize) -> Result<()>) -> Result<Output> {
    let prepared = Prepared::load(db, s, &args["request"])?;
    ensure!(prepared.pin() == args["base"], "base run changed since scheduling. Queue a fresh sweep");
    prepared.run("job", progress)
}
