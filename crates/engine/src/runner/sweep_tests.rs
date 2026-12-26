//! Sweep reports must not depend on the worker count and must match the
//! single-run commands applied to the same variant.
use super::*;
use crate::service::{GRANTS, Service};
use std::cell::Cell;
use std::path::{Path, PathBuf};

/// A variant with this name panics inside its worker.
pub(super) const PANIC: &str = "__panic__";
/// Variants whose names start with this count their ticks after a stop.
pub(super) const STOPPED: &str = "__stopped__";
pub(super) static LATE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// A seeded walk, a held input, a sensor and two falling bodies.
const LOGIC: &str = r#"
function step(f) {
  const s=f.state
  s.sum=(s.sum||0)+f.noise
  s.held=(s.held||0)+(f.input.moveX||0)
  const events=[]
  for (const pair of f.contacts) {
    if (!pair.sensor || ![pair.a,pair.b].includes("threshold")) continue
    if (![pair.a,pair.b].includes("traveler") || pair.phase!=="begin") continue
    s.open=true
    events.push({kind:"opened", detail:{entity:"door", room:1}})
  }
  if (s.fail && f.tick>=s.fail) throw new Error("fixture stop")
  const x=f.actors.traveler.translation[0]+(f.input.moveX||0)*6*f.dt+(f.noise-.5)*.01
  return {state:s,events,actors:{traveler:{translation:[x,0,0]}}}
}
return {step}"#;

pub(super) struct Lab {
    root: PathBuf,
    service: Service,
    session: String,
    keys: Cell<u32>,
    /// Close the open worlds before each call, as if each came from a process of its own.
    alone: Cell<bool>,
}
impl Drop for Lab {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
impl Lab {
    pub(super) fn new() -> Result<Self> {
        let root = std::env::temp_dir().join(store::token(&rusqlite::Connection::open_in_memory()?, "engine_sweep")?);
        std::fs::create_dir(&root)?;
        let root = crate::project::canonical(&root)?;
        let service = Service {
            actor: "ada".into(),
            allowed: GRANTS.iter().filter(|g| !matches!(**g, "acquire" | "native")).map(|g| g.to_string()).collect(),
            scope: Some(root.clone()),
            state: root.join("state"),
            submitted_namespace: None,
        };
        let path = root.join("game");
        service.call("project.create", json!({"path":path,"template":"blank","id":"lab","requestKey":"create"}))?;
        let opened = service.call("session.open", json!({"project":path,"requestKey":"open"}))?;
        let lab = Self { root, service, session: opened.text("session")?.to_string(), keys: Cell::new(0), alone: Cell::new(false) };
        let body = json!({"kind":"kinematic","terrain":false,"shape":{"type":"sphere","radius":0.2}});
        let ball = |id: &str, x: f32| json!({"op":"create","id":id,"at":[x,10,0],"components":{"Body":{"terrain":false,"shape":{"type":"sphere","radius":0.2}}}});
        lab.put(
            "scene.patch",
            json!({"base":opened["revision"],"ops":[
                {"op":"game.set","field":"play","value":{"sdk":{"version":1},"state":{"open":false},"controls":{"move":true}}},
                {"op":"game.set","field":"rules","value":"walk"},
                {"op":"script.set","id":"walk","source":LOGIC},
                {"op":"terrain.configure","value":{"form":"void","water":"dry"}},
                {"op":"create","id":"traveler","at":[0,0,0],"components":{"Driver":{},"Body":body}},
                {"op":"create","id":"threshold","at":[1.5,0,0],"components":{"Driver":{},"Body":{"kind":"static","terrain":false,"sensor":true,"shape":{"type":"box","halfExtents":[0.45,1,1]}}}},
                ball("one",-2.),ball("two",-4.)
            ]}),
        )?;
        Ok(lab)
    }
    pub(super) fn call(&self, op: &str, mut a: Value) -> Result<Value> {
        a["session"] = json!(self.session);
        if self.alone.get() {
            drop(warm::swap(&self.root.join("game"), vec![]));
        }
        self.service.call(op, a)
    }
    /// A mutation with a fresh request key.
    pub(super) fn put(&self, op: &str, mut a: Value) -> Result<Value> {
        self.keys.set(self.keys.get() + 1);
        a["requestKey"] = json!(format!("k{}", self.keys.get()));
        self.call(op, a)
    }
    /// A stored run: hold right from tick 1 and step.
    pub(super) fn base(&self, ticks: u32) -> Result<String> {
        let run = self.put("run.start", json!({"seat":0}))?.text("run")?.to_string();
        self.put("run.input", json!({"run":run,"expectedTick":0,"command":{"id":"press","action":"input","input":{"moveX":1}}}))?;
        self.put("run.step", json!({"run":run,"expectedTick":0,"ticks":ticks}))?;
        Ok(run)
    }
    fn tick(&self, run: &str) -> Result<u32> {
        Ok(self.call("run.inspect", json!({"run":run}))?["tick"].as_u64().unwrap() as u32)
    }
}
pub(super) fn probes() -> Value {
    json!([
        {"name":"sum","field":"/state/sum"},
        {"name":"x","entity":"traveler","field":"/translation/0","test":"ge","value":0.78},
        {"name":"fall","entity":"two","field":"/translation/1","test":"lt","value":9.0},
        {"name":"speed","entity":"one","field":"/velocity","reduce":"magnitude"},
        {"name":"open","field":"/state/open","test":"eq","value":true},
        {"name":"gone","entity":"nobody","field":"/translation"},
        {"name":"none","field":"/state/missing"}
    ])
}
/// Forks, a later fork, extra inputs, kept inputs, staged interventions, seeds,
/// a rejected edit and a script failure.
pub(super) fn variants() -> Value {
    json!([
        {"name":"plain"},
        {"name":"lift","interventions":[{"changes":{"gravity":[0,18,0]}}]},
        {"name":"late","interventions":[{"tick":20,"changes":{"gravity":[0,-30,0]}},{"tick":35,"changes":{"state":{"open":true,"sum":0,"held":0}}}]},
        {"name":"stop","inputs":[{"id":"release","action":"input","input":{}}]},
        {"name":"back","tick":4,"ticks":50,"inputs":[{"id":"left","action":"input","tick":9,"input":{"moveX":-1}}]},
        {"name":"kept","tick":4,"ticks":20,"keepInputs":true,"interventions":[{"tick":6,"changes":{"freeze":{"actors":["one"]}}}]},
        {"name":"seed7","seed":7,"tick":0,"ticks":50},
        {"name":"seed9","seed":9,"ticks":30,"interventions":[{"tick":16,"changes":{"gravity":[0,3,0]}}]},
        {"name":"bad","interventions":[{"changes":{"gravity":[0,2000,0]}}]},
        {"name":"crash","interventions":[{"tick":14,"changes":{"state":{"open":false,"fail":22}}}]}
    ])
}
fn sweep(lab: &Lab, run: &str, workers: u32, variants: Value) -> Result<Value> {
    lab.put("run.sweep", json!({"run":run,"ticks":40,"probes":probes(),"variants":variants,"workers":workers}))
}
/// The single-run commands a variant stands for, ending in run.measure.
fn reference(lab: &Lab, base: &str, v: &Value, default_tick: u32, default_ticks: u32) -> Result<(Value, Value)> {
    reference_from(lab, base, v, default_tick, default_ticks, None)
}
fn reference_from(lab: &Lab, base: &str, v: &Value, default_tick: u32, default_ticks: u32, from: Option<u32>) -> Result<(Value, Value)> {
    let at = v["tick"].as_u64().map_or(default_tick, |t| t as u32);
    let end = at + v["ticks"].as_u64().map_or(default_ticks, |t| t as u32);
    // An experimental base refuses run.recording. Only seeds and kept inputs need its commands.
    let recording = if v.get("seed").is_some() || v["keepInputs"] == true { lab.call("run.recording", json!({"run":base}))?["recording"].clone() } else { json!({"inputs":[]}) };
    let ledger = recording["inputs"].as_array().unwrap();
    let (from, every) = (from, if from.is_some() { 3 } else { 1 });
    let run = if let Some(seed) = v.get("seed") {
        let run = lab.put("run.start", json!({"seat":0,"seed":seed}))?.text("run")?.to_string();
        for cmd in ledger.iter().filter(|c| c["tick"].as_u64().unwrap() <= at as u64) {
            lab.put("run.input", json!({"run":run,"expectedTick":0,"command":cmd}))?;
        }
        if at > 0 {
            lab.put("run.step", json!({"run":run,"expectedTick":0,"ticks":at}))?;
        }
        let fork = lab.put("run.fork", json!({"run":run,"expectedTick":at,"tick":at,"experiment":true}))?;
        fork.text("run")?.to_string()
    } else {
        let now = lab.tick(base)?;
        let fork = lab.put("run.fork", json!({"run":base,"expectedTick":now,"tick":at,"experiment":true}))?;
        fork.text("run")?.to_string()
    };
    if v["keepInputs"] == true {
        for cmd in ledger.iter().filter(|c| c["tick"].as_u64().unwrap() > at as u64) {
            lab.put("run.input", json!({"run":run,"expectedTick":at,"command":cmd}))?;
        }
    }
    for cmd in v["inputs"].as_array().into_iter().flatten() {
        lab.put("run.input", json!({"run":run,"expectedTick":at,"command":cmd}))?;
    }
    let mut now = at;
    let step = |now: &mut u32, to: u32| -> Result<()> {
        if to > *now {
            *now = lab.put("run.step", json!({"run":run,"expectedTick":*now,"ticks":to-*now}))?["tick"].as_u64().unwrap() as u32;
        }
        Ok(())
    };
    for edit in v["interventions"].as_array().into_iter().flatten() {
        step(&mut now, edit["tick"].as_u64().map_or(at, |t| t as u32))?;
        lab.put("run.intervene", json!({"run":run,"expectedTick":now,"changes":edit["changes"]}))?;
    }
    step(&mut now, end)?;
    let state = lab.call("run.inspect", json!({"run":run}))?;
    let measured = lab.call("run.measure", json!({"run":run,"from":from.unwrap_or(at),"every":every,"probes":probes()}))?;
    Ok((state, measured))
}
fn comparable(report: &Value) -> Value {
    let mut v = report.clone();
    v.as_object_mut().unwrap().retain(|k, _| !matches!(k.as_str(), "execution" | "receipt"));
    v
}
#[test]
fn reports_do_not_depend_on_the_worker_count() -> Result<()> {
    let lab = Lab::new()?;
    let base = lab.base(12)?;
    let one = sweep(&lab, &base, 1, variants())?;
    assert_eq!(one["execution"]["workers"], 1);
    for workers in [2, 5, 16] {
        let many = sweep(&lab, &base, workers, variants())?;
        assert_eq!(many["execution"]["workers"], workers.min(10));
        assert_eq!(comparable(&one), comparable(&many), "{workers} workers");
    }
    // The stored run is only read.
    assert_eq!(one["base"]["digest"], lab.call("run.inspect", json!({"run":base}))?["digest"]);
    assert_eq!(lab.tick(&base)?, 12);
    Ok(())
}
#[test]
fn each_variant_matches_the_single_run_commands() -> Result<()> {
    let lab = Lab::new()?;
    let base = lab.base(12)?;
    let report = sweep(&lab, &base, 4, variants())?;
    let rows = report["variants"].as_array().unwrap();
    let specs = variants();
    let by_name = |name: &str| rows.iter().find(|r| r["name"] == name).unwrap();
    for (spec, row) in specs.as_array().unwrap().iter().zip(rows) {
        let name = spec["name"].as_str().unwrap();
        assert_eq!(row["name"], name);
        if matches!(name, "bad" | "crash") {
            continue;
        }
        assert_eq!(row["status"], "completed", "{row}");
        let (state, measured) = reference(&lab, &base, spec, 12, 40)?;
        assert_eq!(row["digest"], state["digest"], "{name}");
        assert_eq!(row["tick"], state["tick"], "{name}");
        assert_eq!(row["summary"], measured["summary"], "{name}");
        assert_eq!(row["to"], measured["to"], "{name}");
        assert_eq!(row["lastSample"], measured["lastSample"], "{name}");
        assert_eq!(row["interventions"].as_array().unwrap().len(), spec["interventions"].as_array().map_or(0, Vec::len));
    }
    // The window may start before the fork, as run.measure allows on the fork itself.
    let early = lab.put("run.sweep", json!({"run":base,"ticks":40,"from":2,"every":3,"probes":probes(),"variants":specs}))?;
    for (spec, row) in specs.as_array().unwrap().iter().zip(early["variants"].as_array().unwrap()) {
        if row["status"] == "completed" {
            let (state, measured) = reference_from(&lab, &base, spec, 12, 40, Some(2))?;
            assert_eq!(row["digest"], state["digest"]);
            assert_eq!(row["summary"], measured["summary"], "{}", spec["name"]);
            assert_eq!(row["lastSample"], measured["lastSample"]);
            assert_eq!(row["from"], 2);
        }
    }
    // The variants differ from each other for the reasons they were given.
    let (plain, lift) = (by_name("plain"), by_name("lift"));
    assert_ne!(plain["digest"], lift["digest"]);
    assert!(lift["summary"]["fall"]["last"]["value"].as_f64() > plain["summary"]["fall"]["last"]["value"].as_f64());
    assert_eq!(plain["summary"]["open"]["firstMatchTick"], by_name("late")["summary"]["open"]["firstMatchTick"]);
    assert!(by_name("stop")["summary"]["x"]["last"]["value"].as_f64() < plain["summary"]["x"]["last"]["value"].as_f64());
    assert_ne!(by_name("seed7")["summary"]["sum"]["last"], by_name("seed9")["summary"]["sum"]["last"]);
    assert_eq!(by_name("seed7")["seed"], 7);
    // A rejected edit fails only its own variant, as run.intervene would.
    let bad = by_name("bad");
    assert_eq!(bad["status"], "failed");
    assert!(bad["error"].as_str().unwrap().contains("gravity"), "{bad}");
    // A script failure pauses the variant at its last valid tick, as run.step would.
    let crash = by_name("crash");
    assert_eq!(crash["status"], "paused", "{crash}");
    assert_eq!(crash["tick"], 21);
    assert_eq!(crash["failure"]["lastValidTick"], 21);
    assert!(crash["failure"]["message"].as_str().unwrap().contains("fixture stop"));
    assert_eq!(crash["summary"]["sum"]["samples"], 10);
    assert_eq!(report["failed"], 1);
    Ok(())
}
#[test]
fn a_panic_is_confined_to_its_variant() -> Result<()> {
    let lab = Lab::new()?;
    let base = lab.base(6)?;
    let mut list = vec![json!({"name":"first"}), json!({"name":PANIC})];
    list.extend((0..6).map(|i| json!({"name":format!("after{i}"),"seed":i})));
    let one = sweep(&lab, &base, 1, json!(list))?;
    let many = sweep(&lab, &base, 3, json!(list))?;
    assert_eq!(comparable(&one), comparable(&many));
    let rows = one["variants"].as_array().unwrap();
    assert_eq!(rows[1]["status"], "failed");
    assert_eq!(rows[1]["error"], "variant panicked: injected");
    assert!(rows.iter().enumerate().all(|(i, r)| i == 1 || r["status"] == "completed"), "{rows:?}");
    Ok(())
}
#[inline(never)]
fn invalid_sweep_cases() -> Vec<(Value, &'static str)> {
    vec![
        (json!({"variants":[]}), "at least 1 variant"),
        (json!({"workers":0}), "workers must be 1–1024"),
        (json!({"workers":1025}), "workers must be 1–1024"),
        (json!({"probes":[]}), "at least 1 probe"),
        (json!({"every":0}), "positive cadence"),
        (json!({"variants":[{"name":"a"},{"name":"a"}]}), "duplicate variant name"),
        (json!({"variants":[{"tick":7}]}), "past the recorded tick"),
        (json!({"variants":[{"ticks":world::MAX_PLAY_TICKS + 1}]}), "ticks outside"),
        (json!({"from":15}), "up to its last tick"),
        (json!({"variants":[{"interventions":[{"tick":5,"changes":{"gravity":[0,1,0]}}]}]}), "order interventions"),
        (json!({"variants":[{"interventions":[{"tick":9,"changes":{"gravity":[0,1,0]}},{"tick":8,"changes":{"gravity":[0,2,0]}}]}]}), "order interventions"),
        (json!({"variants":[{"surprise":1}]}), "unknown field"),
        (json!({"run":"run_missing"}), "run is unknown"),
    ]
}
#[inline(never)]
fn assert_sweep_rejected(lab: &Lab, base: &str, change: Value, why: &str) {
    let mut a = json!({"run":base,"ticks":8,"probes":probes(),"variants":[{}]});
    a.as_object_mut().unwrap().extend(change.as_object().unwrap().clone());
    let error = format!("{:#}", lab.put("run.sweep", a).unwrap_err());
    assert!(error.contains(why), "{error}");
}
#[test]
fn requests_are_bounded_and_idempotent() -> Result<()> {
    let lab = Lab::new()?;
    let base = lab.base(6)?;
    let request = json!({"run":base,"ticks":8,"probes":probes(),"variants":[{"seed":3},{"name":"b"}],"requestKey":"same"});
    let first = lab.call("run.sweep", request.clone())?;
    assert_eq!(first, lab.call("run.sweep", request.clone())?);
    assert_eq!(first["variants"][0]["name"], "v0");
    assert_eq!(first["work"], 28);
    let mut other = request.clone();
    other["ticks"] = json!(9);
    assert_eq!(crate::error::message("run.sweep", &lab.call("run.sweep", other).unwrap_err())["code"], "request_key_mismatch");
    for (change, why) in invalid_sweep_cases() {
        assert_sweep_rejected(&lab, &base, change, why);
    }
    // Seed variants cannot replay edits that are bound to the base seed.
    let fork = lab.put("run.fork", json!({"run":base,"expectedTick":6,"tick":6,"experiment":true}))?.text("run")?.to_string();
    lab.put("run.intervene", json!({"run":fork,"expectedTick":6,"changes":{"gravity":[0,4,0]}}))?;
    let error = format!("{:#}", lab.put("run.sweep", json!({"run":fork,"probes":probes(),"variants":[{"seed":2}]})).unwrap_err());
    assert!(error.contains("bound to its seed"), "{error}");
    let earlier = lab.put("run.sweep", json!({"run":fork,"ticks":4,"probes":probes(),"variants":[{"seed":2,"tick":5},{"name":"edited"}]}))?;
    assert_eq!(earlier["variants"][0]["status"], "completed");
    assert_eq!(earlier["variants"][1]["status"], "completed");
    assert_eq!(earlier["base"]["experiment"], true);
    Ok(())
}
#[test]
fn high_intervention_counts_are_not_artificially_capped() -> Result<()> {
    let lab = Lab::new()?;
    let base = lab.base(6)?;
    let edits: Vec<_> = (0..40).map(|i| json!({"changes":{"gravity":[0,i + 1,0]}})).collect();
    let report = lab.put("run.sweep", json!({"run":base,"ticks":8,"probes":probes(),"variants":[{"interventions":edits}]}))?;
    assert_eq!(report["variants"][0]["status"], "completed");
    Ok(())
}
#[test]
fn large_variant_reports_complete_without_artificial_truncation() -> Result<()> {
    let lab = Lab::new()?;
    let base = lab.base(2)?;
    let wide: Vec<_> = (0..32).map(|i| json!({"name":format!("p{i}"),"field":"/state"})).collect();
    let pad = json!({"changes":{"state":{"open":false,"pad":"x".repeat(600)}}});
    let report = lab.put("run.sweep", json!({"run":base,"ticks":2,"probes":wide,"variants":[{"name":"small"},{"name":"big","interventions":[pad]}]}))?;
    assert_eq!(report["variants"][0]["status"], "completed");
    assert_eq!(report["variants"][1]["status"], "completed");
    Ok(())
}
fn stored_ledger(lab: &Lab, run: &str) -> Result<Value> {
    let db = Db::open(&lab.root.join("game"), "ada")?;
    let bytes: Vec<u8> = db.sql.query_row("select data from runs where id=?", [run], |r| r.get(0))?;
    Ok(serde_json::from_slice(&bytes)?)
}
fn active_runs(lab: &Lab) -> Result<i64> {
    let db = Db::open(&lab.root.join("game"), "ada")?;
    Ok(db.sql.query_row("select count(*) from runs where stopped is null", [], |r| r.get(0))?)
}
#[test]
fn persisted_variants_are_the_experimental_runs_the_single_run_commands_store() -> Result<()> {
    let lab = Lab::new()?;
    let base = lab.base(12)?;
    let request = json!({"run":base,"ticks":40,"probes":probes(),"variants":variants(),"workers":4,"persist":true,"requestKey":"keep"});
    let before = active_runs(&lab)?;
    let report = lab.call("run.sweep", request.clone())?;
    let rows = report["variants"].as_array().unwrap();
    let kept: Vec<&Value> = rows.iter().filter_map(|r| r.get("run")).collect();
    assert_eq!(json!(kept), report["persisted"]);
    assert_eq!(kept.len(), 9);
    assert_eq!(active_runs(&lab)?, before + 9);
    // A retry returns the same runs and stores nothing new.
    assert_eq!(report, lab.call("run.sweep", request)?);
    assert_eq!(active_runs(&lab)?, before + 9);
    // Persisting does not change what a variant reports.
    let plain = sweep(&lab, &base, 1, variants())?;
    let mut stripped = comparable(&report);
    stripped.as_object_mut().unwrap().remove("persisted");
    for row in stripped["variants"].as_array_mut().unwrap() {
        row.as_object_mut().unwrap().remove("run");
    }
    assert_eq!(stripped, comparable(&plain));
    let specs = variants();
    for (spec, row) in specs.as_array().unwrap().iter().zip(rows) {
        let name = spec["name"].as_str().unwrap();
        let Some(run) = row["run"].as_str() else {
            assert_eq!(row["status"], "failed", "{name}");
            continue;
        };
        let state = lab.call("run.inspect", json!({"run":run}))?;
        assert_eq!(state["digest"], row["digest"], "{name}");
        assert_eq!(state["tick"], row["tick"], "{name}");
        assert_eq!(state["experiment"], true);
        assert_eq!(state["origin"], base);
        assert_eq!(state["version"], 0);
        assert_eq!(state["interventions"], row["interventions"].as_array().unwrap().len());
        let measured = lab.call("run.measure", json!({"run":run,"from":row["from"],"probes":probes()}))?;
        assert_eq!(measured["summary"], row["summary"], "{name}");
        let refused = lab.call("run.recording", json!({"run":run})).unwrap_err();
        assert_eq!(crate::error::message("run.recording", &refused)["code"], "experimental_run");
        if name == "crash" {
            assert!(state["error"].as_str().unwrap().contains("fixture stop"));
            continue;
        }
        // The ledger equals the one built step by step, apart from its edit counter
        // and, for a seed variant, the run it was forked from.
        let (twin, _) = reference(&lab, &base, spec, 12, 40)?;
        let mut ours = stored_ledger(&lab, run)?;
        let mut theirs = stored_ledger(&lab, twin.text("run")?)?;
        for ledger in [&mut ours, &mut theirs] {
            ledger.as_object_mut().unwrap().remove("version");
            if spec.get("seed").is_some() {
                ledger.as_object_mut().unwrap().remove("origin");
            }
        }
        assert_eq!(ours, theirs, "{name}");
        // Both continue identically.
        let tick = row["tick"].as_u64().unwrap();
        let ahead = lab.put("run.step", json!({"run":run,"expectedTick":tick,"ticks":25}))?;
        let other = lab.put("run.step", json!({"run":twin["run"],"expectedTick":tick,"ticks":25}))?;
        assert_eq!(ahead["digest"], other["digest"], "{name}");
        lab.put("run.stop", json!({"run":twin["run"],"expectedTick":tick+25}))?;
    }
    Ok(())
}
#[test]
fn persisted_variants_allow_more_than_thirty_two_active_runs() -> Result<()> {
    let lab = Lab::new()?;
    let base = lab.base(3)?;
    let many = |n: usize| json!({"run":base,"ticks":2,"probes":probes(),"persist":true,"variants":(0..n).map(|i|json!({"seed":i})).collect::<Vec<_>>()});
    let report = lab.put("run.sweep", many(35))?;
    assert_eq!(report["persisted"].as_array().unwrap().len(), 35);
    assert_eq!(active_runs(&lab)?, 36);
    // Without persist no new active runs are created.
    let mut free = many(40);
    free.as_object_mut().unwrap().remove("persist");
    assert_eq!(lab.put("run.sweep", free)?["count"], 40);
    assert_eq!(active_runs(&lab)?, 36);
    Ok(())
}
fn finish(lab: &Lab, receipt: &Value) -> Result<Value> {
    assert_eq!(receipt["mode"], "job", "{receipt}");
    assert_eq!(receipt["state"], "queued");
    let done = lab.call("job.wait", json!({"job":receipt["id"],"timeoutMs":120000}))?;
    assert_eq!(done["state"], "succeeded", "{done}");
    assert_eq!(done["operation"], "run.sweep");
    Ok(done["result"].clone())
}
fn simulation(report: &Value) -> Value {
    let mut v = comparable(report);
    v.as_object_mut().unwrap().retain(|k, _| !matches!(k.as_str(), "mode" | "persisted"));
    for row in v["variants"].as_array_mut().unwrap() {
        row.as_object_mut().unwrap().remove("run");
    }
    v
}
#[test]
fn a_background_sweep_is_a_job_with_the_inline_report() -> Result<()> {
    let lab = Lab::new()?;
    let base = lab.base(12)?;
    let inline = sweep(&lab, &base, 1, variants())?;
    assert_eq!(inline["mode"], "inline");
    let request = json!({"run":base,"ticks":40,"probes":probes(),"variants":variants(),"workers":3,"background":true,"persist":true,"requestKey":"queued"});
    let before = active_runs(&lab)?;
    let receipt = lab.call("run.sweep", request.clone())?;
    assert_eq!(receipt["count"], 10);
    assert_eq!(receipt["work"], inline["work"]);
    assert_eq!(receipt["base"]["digest"], inline["base"]["digest"]);
    let report = finish(&lab, &receipt)?;
    assert_eq!(report["mode"], "job");
    assert_eq!(simulation(&report), simulation(&inline));
    // The identical request finds its receipt, not a second job.
    assert_eq!(receipt, lab.call("run.sweep", request)?);
    assert_eq!(lab.call("job.list", json!({}))?["jobs"].as_array().unwrap().len(), 1);
    // Variants were stored with the job result.
    let kept = report["persisted"].as_array().unwrap();
    assert_eq!(kept.len(), 9);
    assert_eq!(active_runs(&lab)?, before + 9);
    for row in report["variants"].as_array().unwrap().iter().filter(|r| r.get("run").is_some()) {
        let state = lab.call("run.inspect", json!({"run":row["run"]}))?;
        assert_eq!(state["digest"], row["digest"]);
        assert_eq!(state["origin"], base);
    }
    Ok(())
}
#[test]
fn a_long_sweep_is_queued_and_can_be_cancelled() -> Result<()> {
    let lab = Lab::new()?;
    let base = lab.base(3)?;
    let long = |n: usize| json!({"run":base,"tick":0,"ticks":36000,"probes":probes(),"persist":true,"variants":(0..n).map(|i|json!({"seed":i})).collect::<Vec<_>>()});
    // Four full-length variants fit one call. A tick more does not.
    let mut edge = long(4);
    edge["variants"][0]["ticks"] = json!(1);
    edge["variants"][1]["ticks"] = json!(2);
    edge["variants"][2]["ticks"] = json!(3);
    edge["variants"][3]["ticks"] = json!(1);
    assert_eq!(lab.put("run.sweep", edge)?["mode"], "inline");
    let first = lab.put("run.sweep", long(5))?;
    assert_eq!(first["mode"], "job");
    assert_eq!(first["work"], 180000);
    let second = lab.put("run.sweep", long(6))?;
    assert_eq!(second["mode"], "job");
    // The job queue admits two jobs per actor.
    let error = format!("{:#}", lab.put("run.sweep", long(7)).unwrap_err());
    assert!(error.contains("wait for an existing job"), "{error}");
    let runs = active_runs(&lab)?;
    for receipt in [&first, &second] {
        let status = lab.put("job.cancel", json!({"job":receipt["id"]}))?;
        assert_eq!(status["state"], "cancelled");
    }
    // A cancelled sweep publishes nothing, also after its workers notice.
    std::thread::sleep(std::time::Duration::from_millis(900));
    for receipt in [&first, &second] {
        assert_eq!(lab.call("job.status", json!({"job":receipt["id"]}))?["state"], "cancelled");
    }
    assert_eq!(active_runs(&lab)?, runs);
    assert_eq!(lab.put("run.sweep", long(5))?["mode"], "job");
    lab.put("session.close", json!({}))?;
    Ok(())
}
#[test]
fn a_stopped_sweep_joins_its_workers_and_a_moved_base_is_refused() -> Result<()> {
    let lab = Lab::new()?;
    let base = lab.base(3)?;
    let db = Db::open(&lab.root.join("game"), "ada")?;
    let s = db.session("ada", &lab.session)?;
    let request = json!({"run":base,"tick":0,"ticks":36000,"probes":probes(),"workers":4,"requestKey":"direct",
        "variants":(0..16).map(|i|json!({"name":format!("{STOPPED}{i}"),"seed":i})).collect::<Vec<_>>()});
    let pin = lab.call("run.inspect", json!({"run":base}))?;
    let args = json!({"request":request,"base":{"run":base,"version":pin["version"],"tick":pin["tick"],"digest":pin["digest"]}});
    let mut calls = 0;
    let stopped = sweep::background(&db, &s, &args, &mut |done, total| {
        calls += 1;
        assert!(done <= total && total == 16);
        anyhow::bail!("stop now")
    });
    assert_eq!(format!("{:#}", stopped.err().unwrap()), "stop now");
    assert_eq!(calls, 1);
    // Returning means every worker was joined. Each may finish the tick it was
    // on, out of 36000 a variant.
    let late = LATE.load(std::sync::atomic::Ordering::Relaxed);
    assert!(late <= 4, "{late} ticks after the stop");
    lab.put("run.step", json!({"run":base,"expectedTick":3,"ticks":1}))?;
    let moved = sweep::background(&db, &s, &args, &mut |_, _| Ok(()));
    assert!(format!("{:#}", moved.err().unwrap()).contains("base run changed since scheduling"));
    Ok(())
}
/// A run that changed its script at tick 30 and went on to tick 60.
fn reloaded(lab: &Lab) -> Result<String> {
    let base = lab.base(30)?;
    let head = lab.call("session.attach", json!({}))?;
    let next = lab.put("scene.patch", json!({"base":head["revision"],"ops":[{"op":"script.set","id":"walk","source":LOGIC.replace("*6*f.dt", "*3*f.dt")}]}))?;
    let swapped = lab.put("run.reload", json!({"run":base,"expectedTick":30,"revision":next["revision"]}))?;
    assert_eq!(swapped["epochs"].as_array().unwrap().len(), 1);
    lab.put("run.step", json!({"run":base,"expectedTick":30,"ticks":30}))?;
    Ok(base)
}
#[test]
fn variants_fork_on_either_side_of_a_code_reload() -> Result<()> {
    let lab = Lab::new()?;
    let base = reloaded(&lab)?;
    let specs = json!([
        {"name":"tip","inputs":[{"id":"release","action":"input","input":{}}]},
        {"name":"after","tick":45,"interventions":[{"changes":{"gravity":[0,18,0]}}]},
        {"name":"at","tick":30},
        {"name":"before","tick":20,"interventions":[{"tick":25,"changes":{"gravity":[0,-20,0]}}]}
    ]);
    let request = |workers: u32| json!({"run":base,"ticks":20,"probes":probes(),"variants":specs,"workers":workers,"persist":true});
    let one = lab.put("run.sweep", request(1))?;
    let many = lab.put("run.sweep", request(4))?;
    assert_eq!(simulation(&one), simulation(&many));
    let old_revision = lab.call("run.recording", json!({"run":base}))?["recording"]["epochs"][0]["from"].clone();
    for (spec, row) in specs.as_array().unwrap().iter().zip(many["variants"].as_array().unwrap()) {
        let name = spec["name"].as_str().unwrap();
        assert_eq!(row["status"], "completed", "{row}");
        let (state, measured) = reference(&lab, &base, spec, 60, 20)?;
        assert_eq!(row["digest"], state["digest"], "{name}");
        assert_eq!(row["summary"], measured["summary"], "{name}");
        let mut ours = stored_ledger(&lab, row.text("run")?)?;
        let mut theirs = stored_ledger(&lab, state.text("run")?)?;
        ours.as_object_mut().unwrap().remove("version");
        theirs.as_object_mut().unwrap().remove("version");
        assert_eq!(ours, theirs, "{name}");
        let kept = lab.call("run.inspect", json!({"run":row["run"]}))?;
        assert_eq!(kept["revision"], state["revision"], "{name}");
        // A fork before the reload runs the old script only.
        assert_eq!(kept["revision"] == old_revision, name == "before", "{name}");
        lab.put("run.stop", json!({"run":state["run"],"expectedTick":state["tick"]}))?;
    }
    let error = format!("{:#}", lab.put("run.sweep", json!({"run":base,"probes":probes(),"variants":[{"seed":4,"tick":0}]})).unwrap_err());
    assert!(error.contains("without module changes"), "{error}");
    Ok(())
}
/// A sealed build of the current revision with what a run reads, and where its world lies.
fn seal(lab: &Lab) -> Result<(PathBuf, String)> {
    let db = Db::open(&lab.root.join("game"), "ada")?;
    let s = db.session("ada", &lab.session)?;
    let p = store::read(&db.sql, &s.head)?;
    let files = [("world.json", serde_json::to_vec(&p)?), ("orders.psbc", crate::project::check(&p)?.0)];
    let id = world::digest(&files[0].1)[..20].to_owned();
    let base = db.root.join(format!(".engine/builds/{id}"));
    let app = base.join(format!("app-{id}"));
    std::fs::create_dir_all(&app)?;
    let mut list = json!({});
    for (name, bytes) in &files {
        std::fs::write(app.join(name), bytes)?;
        list[*name] = json!({"sha256":crate::pack::sha(bytes)});
    }
    let manifest = serde_json::to_vec(&json!({"build":id,"files":list}))?;
    std::fs::write(base.join("manifest.json"), &manifest)?;
    db.sql.execute("insert into build_seals values(?,?,'{}','{}')", params![id, crate::pack::sha(&manifest)])?;
    db.sql.execute("insert into builds values(?,?,?,?)", params![id, s.head, format!(".engine/builds/{id}"), store::now()])?;
    Ok((app.join("world.json"), id))
}
/// Each call of one project finds the world open, each of the other opens it from the journal.
#[test]
fn a_world_that_stays_open_gives_what_the_journal_gives() -> Result<()> {
    let root = |lab: &Lab| lab.root.join("game");
    let (open, shut) = (Lab::new()?, Lab::new()?);
    shut.alone.set(true);
    // The two projects differ in their folders, in their handles, which get names below, and
    // in what is made of these. `script` counts the work of a replay too.
    fn plain(v: &mut Value) {
        match v {
            Value::Object(m) => {
                // It covers the names of the revisions that a live patch went between.
                if m.get("epochs").and_then(Value::as_array).is_some_and(|e| !e.is_empty()) {
                    m.remove("integrity");
                }
                for k in ["project", "branch", "session", "receipt", "source", "script"] {
                    m.remove(k);
                }
                m.values_mut().for_each(plain);
            }
            Value::Array(a) => a.iter_mut().for_each(plain),
            _ => {}
        }
    }
    let ledger = |lab: &Lab, run: &Value| -> Result<Value> {
        let db = Db::open(&root(lab), "ada")?;
        let data = db.sql.query_row("select data from runs where id=?", [run.as_str()], |r| r.get::<_, Vec<u8>>(0))?;
        let mut data = serde_json::from_slice(&data)?;
        plain(&mut data);
        Ok(data)
    };
    // Two equal errors prove nothing, so the calls that are refused are listed at the end.
    let refused = std::cell::RefCell::new(vec![]);
    // Every call goes to both projects, with the handles that each of them gave.
    let names = std::cell::RefCell::new(std::collections::BTreeMap::<String, [Value; 2]>::new());
    let both = |op: &str, a: Value, name: &str| -> Result<Value> {
        let mut out = vec![];
        for (i, lab) in [&open, &shut].into_iter().enumerate() {
            let mut a = a.clone();
            for v in a.as_object_mut().unwrap().values_mut() {
                if let Some(known) = v.as_str().and_then(|k| names.borrow().get(k).cloned()) {
                    *v = known[i].clone();
                }
            }
            let read = matches!(op, "session.attach" | "run.inspect" | "run.events" | "run.query" | "play.inspect" | "play.actors" | "run.recording");
            let mut answer = if read { lab.call(op, a.clone()) } else { lab.put(op, a.clone()) }
                .unwrap_or_else(|e| json!({"error":format!("{e:#}")}));
            for k in ["run", "snapshot", "revision"] {
                if !name.is_empty() && let Some(v) = answer.get(k) {
                    names.borrow_mut().entry(format!("{name}.{k}")).or_default()[i] = v.clone();
                }
            }
            let run = answer.get("run").or(a.get("run")).cloned().unwrap_or_default();
            plain(&mut answer);
            let mut text = json!([answer, if run.is_null() { json!(null) } else { ledger(lab, &run)? }]).to_string();
            for (name, known) in names.borrow().iter() {
                if let Some(known) = known[i].as_str() {
                    text = text.replace(known, name);
                }
            }
            out.push((answer, text));
        }
        assert_eq!(out[0].1, out[1].1, "{op} {a}");
        if let Some(error) = out[0].0["error"].as_str() {
            refused.borrow_mut().push(format!("{op} {a}: {error}"));
        }
        Ok(out.swap_remove(0).0)
    };
    let step = |run: &str, at: u32, n: u32| both("run.step", json!({"run":run,"expectedTick":at,"ticks":n}), "");
    let press = |run: &str, at: u32, id: &str, x: f32| {
        both("run.input", json!({"run":run,"expectedTick":at,"command":{"id":id,"action":"input","input":{"moveX":x}}}), "")
    };
    // Every run looked at has its world open, whatever was done to it.
    let look = |run: &str| -> Result<()> {
        let id = names.borrow()[run][0].as_str().unwrap().to_owned();
        assert!(warm::holds(&root(&open), &id), "{run}");
        for op in ["run.inspect", "run.events", "play.inspect", "play.actors", "run.recording"] {
            both(op, json!({"run":run}), "")?;
        }
        both("run.query", json!({"run":run,"table":"receipts"}), "")?;
        Ok(())
    };
    both("session.attach", json!({}), "old")?;
    both("run.start", json!({"seat":0,"seed":5}), "a")?;
    press("a.run", 0, "go", 1.)?;
    for tick in (0..60).step_by(4) {
        step("a.run", tick, 4)?;
    }
    look("a.run")?;
    let error = step("a.run", 3, 1)?["error"].to_string();
    assert!(error.contains("tick_conflict"), "{error}");
    both("run.snapshot", json!({"run":"a.run","expectedTick":60}), "saved")?;
    // Back, with the recorded future and then without it.
    both("run.seek", json!({"run":"a.run","expectedTick":60,"tick":33}), "")?;
    look("a.run")?;
    step("a.run", 33, 5)?;
    press("a.run", 38, "back", -0.5)?;
    step("a.run", 38, 30)?;
    look("a.run")?;
    // A fork goes its own way, and its parent goes on.
    both("run.fork", json!({"run":"a.run","expectedTick":68,"tick":41}), "b")?;
    step("b.run", 41, 10)?;
    step("a.run", 68, 1)?;
    both("run.fork", json!({"run":"a.run","expectedTick":69,"tick":69,"experiment":true}), "c")?;
    both("run.intervene", json!({"run":"c.run","expectedTick":69,"changes":{"gravity":[0,9,0]}}), "")?;
    step("c.run", 69, 6)?;
    look("c.run")?;
    both("run.intervene", json!({"run":"c.run","expectedTick":75,"changes":{"state":{"open":false,"sum":0,"held":0,"fail":80}}}), "")?;
    let failed = step("c.run", 75, 20)?;
    assert_eq!(failed["failure"]["lastValidTick"], 79);
    look("c.run")?;
    both("run.restore", json!({"run":"a.run","expectedTick":69,"snapshot":"saved.snapshot"}), "")?;
    step("a.run", 60, 9)?;
    // The project changes between two calls. The run stays with its revision until it is told.
    let slower = json!({"op":"script.set","id":"walk","source":LOGIC.replace("*6*f.dt", "*3*f.dt")});
    both("scene.patch", json!({"base":"old.revision","ops":[slower]}), "new")?;
    step("a.run", 69, 4)?;
    both("run.start", json!({"seat":0,"seed":5}), "d")?;
    press("d.run", 0, "go", 1.)?;
    let opened = both("run.until", json!({"run":"d.run","expectedTick":0,"filter":{"kind":"game.opened"},"maxTicks":39}), "")?;
    let tick = opened["tick"].as_u64().unwrap() as u32;
    assert!((1..39).contains(&tick), "{opened}");
    step("d.run", tick, 40 - tick)?;
    look("d.run")?;
    both("run.start", json!({"seat":0,"revision":"old.revision"}), "e")?;
    step("e.run", 0, 40)?;
    both("run.reload", json!({"run":"a.run","expectedTick":73,"revision":"new.revision"}), "")?;
    look("a.run")?;
    step("a.run", 73, 4)?;
    step("a.run", 77, 4)?;
    look("a.run")?;
    // Back to before the patch and over it again. Then a fork on either side of it.
    both("run.seek", json!({"run":"a.run","expectedTick":81,"tick":70}), "")?;
    look("a.run")?;
    step("a.run", 70, 11)?;
    both("run.fork", json!({"run":"a.run","expectedTick":81,"tick":76,"experiment":true}), "f")?;
    both("run.intervene", json!({"run":"f.run","expectedTick":76,"changes":{"gravity":[0,4,0]}}), "")?;
    step("f.run", 76, 5)?;
    look("f.run")?;
    both("run.seek", json!({"run":"f.run","expectedTick":81,"tick":76}), "")?;
    step("f.run", 76, 3)?;
    look("f.run")?;
    both("run.fork", json!({"run":"a.run","expectedTick":81,"tick":71}), "g")?;
    step("g.run", 71, 9)?;
    look("g.run")?;
    // An input before the patch drops it.
    both("run.seek", json!({"run":"a.run","expectedTick":81,"tick":72}), "")?;
    press("a.run", 72, "earlier", 0.25)?;
    step("a.run", 72, 9)?;
    look("a.run")?;
    // A patch that leaves the simulation as it is, and a new run of each revision.
    let named = json!({"op":"rename","entity":"one","name":"First"});
    let looks = both("scene.patch", json!({"base":"new.revision","ops":[named]}), "named")?;
    assert!(looks["error"].is_null(), "{looks}");
    both("run.start", json!({"seat":0,"revision":"new.revision"}), "h")?;
    both("run.reload", json!({"run":"h.run","expectedTick":0,"revision":"named.revision"}), "")?;
    step("h.run", 0, 20)?;
    look("h.run")?;
    for (revision, name) in [("new.revision", "i"), ("named.revision", "j"), ("old.revision", "k")] {
        both("run.start", json!({"seat":0,"revision":revision}), name)?;
        step(&format!("{name}.run"), 0, 20)?;
        look(&format!("{name}.run"))?;
    }
    // Runs of a sealed build, one of them with a patch, and then the build is no longer whole.
    let build = [&open, &shut].map(|lab| seal(lab).unwrap());
    assert_eq!(build[0].1, build[1].1);
    both("run.start", json!({"seat":0,"build":build[0].1,"seed":5}), "s")?;
    press("s.run", 0, "go", 1.)?;
    step("s.run", 0, 12)?;
    look("s.run")?;
    both("run.start", json!({"seat":0,"build":build[0].1}), "t")?;
    step("t.run", 0, 12)?;
    both("run.reload", json!({"run":"t.run","expectedTick":12,"revision":"old.revision"}), "")?;
    step("t.run", 12, 12)?;
    look("t.run")?;
    both("run.seek", json!({"run":"t.run","expectedTick":24,"tick":5}), "")?;
    look("t.run")?;
    for (path, _) in &build {
        std::fs::write(path, b"{}")?;
    }
    for (run, tick) in [("s.run", 12), ("t.run", 5)] {
        step(run, tick, 1)?;
    }
    both("run.start", json!({"seat":0,"build":build[0].1}), "")?;
    // Another process moved the run on: the world that is open here is an old one.
    let old = warm::swap(&root(&open), vec![]);
    assert!(!old.is_empty());
    step("d.run", 40, 7)?;
    drop(warm::swap(&root(&open), old));
    step("d.run", 47, 7)?;
    look("d.run")?;
    both("run.stop", json!({"run":"d.run","expectedTick":54}), "")?;
    step("d.run", 54, 1)?;
    let broken = "sealed world.json differs";
    let expected = ["tick_conflict", "experimental_run", "fixture stop", "fixture stop", "experimental_run", "experimental_run", "experimental_run", broken, broken, broken, "unknown, stopped"];
    let refused = refused.into_inner();
    assert!(refused.len() == expected.len() && refused.iter().zip(expected).all(|(r, e)| r.contains(e)), "{refused:#?}");
    Ok(())
}
/// run.measure reads its samples during the verifying replay. It must report
/// exactly what the earlier rebuild, seek and second replay reported.
#[test]
fn one_pass_measurement_equals_the_two_pass_reference() -> Result<()> {
    let lab = Lab::new()?;
    let db = Db::open(&lab.root.join("game"), "ada")?;
    let s = db.session("ada", &lab.session)?;
    let mut checked = 0;
    let mut same = |run: &str, extra: Value| -> Result<()> {
        let mut a = json!({"run":run,"probes":probes()});
        a.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        let old = recover(&db, &s, run, false).and_then(|live| observe::measure_two_pass(live, run, &a));
        let new = lab.call("run.measure", a.clone());
        match (old, new) {
            (Ok(old), Ok(new)) => assert_eq!(old, new, "{a}"),
            (Err(old), Err(new)) => assert_eq!(format!("{old:#}"), format!("{new:#}"), "{a}"),
            (old, new) => panic!("{a}: {old:?} vs {new:?}"),
        }
        checked += 1;
        Ok(())
    };
    let windows = |tick: u32, horizon: u32| {
        vec![
            json!({}),
            json!({"raw":true}),
            json!({"raw":true,"start":3,"limit":5}),
            json!({"every":7}),
            json!({"from":tick/2}),
            json!({"from":tick/3,"to":tick/2,"every":3,"raw":true,"limit":1000}),
            json!({"from":tick,"to":tick}),
            json!({"from":0,"to":horizon,"every":11,"raw":true}),
            json!({"from":horizon.saturating_sub(5),"to":horizon}),
            json!({"from":horizon+1,"to":horizon+2}),
            json!({"from":4,"to":3}),
            json!({"every":0}),
            json!({"raw":true,"limit":0}),
            json!({"probes":[]}),
            json!({"probes":[{"field":"/state"},{"field":"/state/open","reduce":"length"}]}),
        ]
    };
    // A plain run past two checkpoint intervals.
    let plain = lab.base(250)?;
    for w in windows(250, 250) {
        same(&plain, w)?;
    }
    // Sought back: the recorded future stays measurable.
    lab.put("run.seek", json!({"run":plain,"expectedTick":250,"tick":130}))?;
    for w in windows(130, 250) {
        same(&plain, w)?;
    }
    // An experiment with edits at its fork tick, at tick 0 and later.
    let lab_run = lab.put("run.fork", json!({"run":plain,"expectedTick":130,"tick":0,"experiment":true}))?.text("run")?.to_string();
    lab.put("run.intervene", json!({"run":lab_run,"expectedTick":0,"changes":{"gravity":[0,3,0]}}))?;
    lab.put("run.step", json!({"run":lab_run,"expectedTick":0,"ticks":40}))?;
    lab.put("run.intervene", json!({"run":lab_run,"expectedTick":40,"changes":{"freeze":{"actors":["two"]},"state":{"open":false}}}))?;
    lab.put("run.step", json!({"run":lab_run,"expectedTick":40,"ticks":90}))?;
    for w in windows(130, 130) {
        same(&lab_run, w)?;
    }
    // Paused by a script failure at its last valid tick.
    lab.put("run.intervene", json!({"run":lab_run,"expectedTick":130,"changes":{"state":{"open":true,"fail":140}}}))?;
    let stopped = lab.put("run.step", json!({"run":lab_run,"expectedTick":130,"ticks":30}))?;
    assert_eq!(stopped["tick"], 139);
    assert!(stopped["failure"]["message"].as_str().unwrap().contains("fixture stop"));
    for w in windows(139, 139) {
        same(&lab_run, w)?;
    }
    // Across a code reload, measured to either side of it.
    let swapped = reloaded(&lab)?;
    for w in windows(60, 60) {
        same(&swapped, w)?;
    }
    let before = lab.call("run.measure", json!({"run":swapped,"to":29,"probes":probes()}))?;
    let after = lab.call("run.measure", json!({"run":swapped,"to":30,"probes":probes()}))?;
    assert_ne!(before["simulation"], after["simulation"]);
    assert_eq!(checked, 75);
    Ok(())
}
/// Throughput by worker count and the cost of one measurement, as JSON.
/// Run it optimized, see docs/parallel-simulation.md. Set SWEEP_BENCH_BODIES
/// to add falling bodies and SWEEP_BENCH_TICKS to change the variant length.
#[test]
#[ignore = "benchmark"]
fn benchmark() -> Result<()> {
    let env = |name: &str, default: u32| std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default);
    let (bodies, ticks) = (env("SWEEP_BENCH_BODIES", 0), env("SWEEP_BENCH_TICKS", 3000));
    let lab = Lab::new()?;
    if bodies > 0 {
        let head = lab.call("session.attach", json!({}))?;
        let ops: Vec<_> = (0..bodies)
            .map(|i| json!({"op":"create","id":format!("extra{i}"),"at":[(i%16) as f32*1.5-12.,12.+(i/16) as f32*1.5,-6.],"components":{"Body":{"shape":{"type":"sphere","radius":0.3}}}}))
            .collect();
        lab.put("scene.patch", json!({"base":head["revision"],"ops":ops}))?;
    }
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as u32;
    let counts: Vec<u32> = [1, 2, 4, 8, 12, 16].into_iter().filter(|n| *n <= cores.max(2)).collect();
    let base = lab.base(600)?;
    let seeds: Vec<_> = (0..24).map(|i| json!({"seed":i+1,"tick":0,"ticks":ticks})).collect();
    let forks: Vec<_> = (0..24).map(|i| json!({"ticks":ticks/5,"interventions":[{"changes":{"gravity":[0,-2.-i as f32,0]}}]})).collect();
    let mut tables = serde_json::Map::new();
    for (label, variants) in [("seeds", seeds), ("forks", forks)] {
        let mut rows = vec![];
        let mut first: Option<(Value, f64)> = None;
        for &workers in &counts {
            let report = lab.put("run.sweep", json!({"run":base,"probes":probes(),"variants":variants,"workers":workers,"background":true}))?;
            let report = finish(&lab, &report)?;
            let ms = report["execution"]["wallMs"].as_f64().unwrap();
            let (reference, single) = first.get_or_insert_with(|| (simulation(&report), ms));
            assert_eq!(*reference, simulation(&report), "{label} with {workers} workers");
            assert_eq!(report["failed"], 0);
            let work = report["work"].as_f64().unwrap();
            rows.push(json!({"workers":report["execution"]["workers"],"wallMs":ms.round(),"ticksPerSecond":(work/ms*1000.).round(),"speedup":(*single/ms*100.).round()/100.}));
        }
        tables.insert(label.into(), json!({"variants":24,"work":first.unwrap().0["work"],"rows":rows}));
    }
    // One run, measured over its whole length: two replays before, one now.
    let long = lab.base(ticks * 2)?;
    let db = Db::open(&lab.root.join("game"), "ada")?;
    let s = db.session("ada", &lab.session)?;
    let a = json!({"run":long,"probes":probes()});
    let median = |f: &mut dyn FnMut() -> Result<Value>| -> Result<(f64, Value)> {
        let mut times = vec![];
        let mut out = Value::Null;
        for _ in 0..3 {
            let t = std::time::Instant::now();
            out = f()?;
            times.push(t.elapsed().as_secs_f64() * 1000.);
        }
        times.sort_by(f64::total_cmp);
        Ok((times[1], out))
    };
    let (two, old) = median(&mut || observe::measure_two_pass(recover(&db, &s, &long, false)?, &long, &a))?;
    let (one, new) = median(&mut || lab.call("run.measure", a.clone()))?;
    assert_eq!(old, new);
    tables.insert("measure".into(), json!({"ticks":ticks*2,"twoPassMs":two.round(),"onePassMs":one.round(),"speedup":(two/one*100.).round()/100.}));
    println!("{}", serde_json::to_string_pretty(&json!({"cores":cores,"bodies":bodies,"optimized":!cfg!(debug_assertions),"tables":tables}))?);
    Ok(())
}
#[test]
fn variants_of_an_experiment_keep_its_interventions_up_to_the_fork() -> Result<()> {
    let lab = Lab::new()?;
    let plain = lab.base(6)?;
    let base = lab.put("run.fork", json!({"run":plain,"expectedTick":6,"tick":6,"experiment":true}))?.text("run")?.to_string();
    lab.put("run.intervene", json!({"run":base,"expectedTick":6,"changes":{"gravity":[0,4,0]}}))?;
    lab.put("run.step", json!({"run":base,"expectedTick":6,"ticks":14}))?;
    lab.put("run.intervene", json!({"run":base,"expectedTick":20,"changes":{"freeze":{"actors":["one"]}}}))?;
    let specs = json!([
        {"name":"tip","interventions":[{"tick":24,"changes":{"gravity":[0,-9,0]}}]},
        {"name":"between","tick":10},
        {"name":"on","tick":6,"inputs":[{"id":"release","action":"input","input":{}}]},
        {"name":"under","tick":3,"interventions":[{"changes":{"gravity":[0,1,0]}}]}
    ]);
    let report = lab.put("run.sweep", json!({"run":base,"ticks":15,"probes":probes(),"variants":specs,"workers":3,"persist":true}))?;
    for ((spec, row), edits) in specs.as_array().unwrap().iter().zip(report["variants"].as_array().unwrap()).zip([3, 1, 1, 1]) {
        let name = spec["name"].as_str().unwrap();
        assert_eq!(row["status"], "completed", "{row}");
        let (state, measured) = reference(&lab, &base, spec, 20, 15)?;
        assert_eq!(row["digest"], state["digest"], "{name}");
        assert_eq!(row["summary"], measured["summary"], "{name}");
        assert_eq!(state["interventions"], edits, "{name}");
        let mut ours = stored_ledger(&lab, row.text("run")?)?;
        let mut theirs = stored_ledger(&lab, state.text("run")?)?;
        ours.as_object_mut().unwrap().remove("version");
        theirs.as_object_mut().unwrap().remove("version");
        assert_eq!(ours, theirs, "{name}");
        lab.put("run.stop", json!({"run":state["run"],"expectedTick":state["tick"]}))?;
    }
    Ok(())
}
/// A long run goes on from where the last call left it, and nobody can tell from its results.
#[test]
fn a_long_run_goes_on_without_a_replay() -> Result<()> {
    let lab = Lab::new()?;
    lab.alone.set(true);
    let runs = lab.root.join("game/.engine/runs");
    let files = || std::fs::read_dir(&runs).map_or(vec![], |d| d.map(|f| f.unwrap().path()).collect::<Vec<_>>());
    // Everything a call reports, and how often its process ran the script.
    let look = |run: &str| -> Result<(Value, u64)> {
        let mut info = lab.call("run.inspect", json!({"run":run}))?;
        let calls = info.as_object_mut().unwrap().remove("script").unwrap()["calls"].as_u64().unwrap();
        let rows = |op: &str, a: Value| lab.call(op, a);
        Ok((json!([info, rows("run.events", json!({"run":run}))?, rows("run.query", json!({"run":run,"table":"receipts"}))?,
            rows("play.inspect", json!({"run":run}))?, rows("play.actors", json!({"run":run}))?]), calls))
    };
    let base = lab.base(20)?;
    assert!(files().is_empty(), "a short run is not kept");
    lab.put("run.step", json!({"run":base,"expectedTick":20,"ticks":180}))?;
    lab.put("run.input", json!({"run":base,"expectedTick":200,"command":{"id":"back","action":"input","tick":350,"input":{"moveX":-1}}}))?;
    lab.put("run.step", json!({"run":base,"expectedTick":200,"ticks":100}))?;
    let (known, calls) = look(&base)?;
    assert!(calls < 10, "replayed {calls} calls");
    let kept = files();
    for file in &kept {
        std::fs::remove_file(file)?;
    }
    let (replayed, calls) = look(&base)?;
    assert!(known == replayed, "{known}\n{replayed}");
    assert!(calls >= 300 && files().len() == 1 && kept.contains(&files()[0]), "a replay is kept as well");

    // In steps of any size, past a waiting input, from a damaged file and after a seek.
    let whole = lab.base(200)?;
    lab.put("run.input", json!({"run":whole,"expectedTick":200,"command":{"id":"back","action":"input","tick":350,"input":{"moveX":-1}}}))?;
    let whole = lab.put("run.step", json!({"run":whole,"expectedTick":200,"ticks":300}))?;
    lab.put("run.step", json!({"run":base,"expectedTick":300,"ticks":80}))?;
    for file in files() {
        let mut data = std::fs::read(&file)?;
        let middle = data.len() / 2;
        data[middle] ^= 1;
        std::fs::write(&file, data)?;
    }
    lab.put("run.step", json!({"run":base,"expectedTick":380,"ticks":70}))?;
    lab.put("run.seek", json!({"run":base,"expectedTick":450,"tick":260}))?;
    let end = lab.put("run.step", json!({"run":base,"expectedTick":260,"ticks":240}))?;
    assert_eq!((&end["digest"], &end["events"], &end["tick"]), (&whole["digest"], &whole["events"], &json!(500)));

    // An experiment never leaves its state to the run without the change.
    let trial = lab.put("run.fork", json!({"run":base,"expectedTick":500,"tick":500,"experiment":true}))?.text("run")?.to_string();
    lab.put("run.intervene", json!({"run":trial,"expectedTick":500,"changes":{"gravity":[0,4,0]}}))?;
    let trial = lab.put("run.step", json!({"run":trial,"expectedTick":500,"ticks":20}))?;
    let plain = lab.put("run.step", json!({"run":base,"expectedTick":500,"ticks":20}))?;
    assert_ne!(trial["digest"], plain["digest"]);
    assert_eq!(look(&base)?.0[0]["digest"], plain["digest"]);
    Ok(())
}
/// The identity of a run covers its compiled scripts, and each version of the engine compiles them
/// in its own form. A run goes on all the same, if the game does.
#[test]
fn a_run_goes_on_in_another_version_of_the_engine() -> Result<()> {
    let lab = Lab::new()?;
    let db = Db::open(&lab.root.join("game"), "ada")?;
    // As another version of the engine would have left it.
    let hand_over = |run: &str, digest: Option<&str>| -> Result<world::Recording> {
        let data: Vec<u8> = db.sql.query_row("select data from runs where id=?", [run], |r| r.get(0))?;
        let mut saved: Saved = serde_json::from_slice(&data)?;
        let r = &mut saved.recording;
        r.simulation = "0".repeat(64);
        if let Some(digest) = digest {
            (r.digest, r.seen) = (digest.into(), digest.into());
        }
        r.integrity.clear();
        r.integrity = world::fingerprint(r);
        let r = r.clone();
        db.sql.execute("update runs set data=? where id=?", params![serde_json::to_vec(&saved)?, run])?;
        Ok(r)
    };
    let (whole, run) = (lab.base(90)?, lab.base(60)?);
    let trial = lab.put("run.fork", json!({"run":run,"expectedTick":60,"tick":30,"experiment":true}))?.text("run")?.to_string();
    lab.put("run.intervene", json!({"run":trial,"expectedTick":30,"changes":{"gravity":[0,4,0]}}))?;
    let ahead = lab.put("run.step", json!({"run":trial,"expectedTick":30,"ticks":20}))?;

    hand_over(&trial, None)?;
    assert_eq!(lab.call("run.inspect", json!({"run":trial}))?["digest"], ahead["digest"]);
    let recording = hand_over(&run, None)?;
    assert_eq!(lab.tick(&run)?, 60);
    let measured = lab.call("run.measure", json!({"run":run,"probes":probes(),"raw":true}))?;
    assert_eq!(measured["rows"].as_array().map(Vec::len), Some(61));
    let end = lab.put("run.step", json!({"run":run,"expectedTick":60,"ticks":30}))?;
    assert_eq!(end["digest"], lab.call("run.inspect", json!({"run":whole}))?["digest"]);
    // From here on it is a run of this version, and a recording is taken in the same way.
    assert_eq!(lab.tick(&run)?, 90);
    let played = lab.put("run.start", json!({"recording":recording,"seat":0}))?;
    assert_eq!((&played["tick"], &played["digest"]), (&json!(60), &json!(recording.digest)));

    // A player takes only recordings of the build that it plays.
    let (world, build) = seal(&lab)?;
    let dir = world.parent().and_then(Path::parent).context("no build")?;
    assert!(dir.ends_with(&build));
    let head = db.session("ada", &lab.session)?.head;
    let fits = fitting(&db, &head, dir, &recording)?.context("it was taken as it is")?;
    assert_eq!((&fits.digest, &fits.inputs), (&recording.digest, &recording.inputs));
    assert!(fitting(&db, &head, dir, &fits)?.is_none());

    // Where the same inputs lead elsewhere, it says what to do.
    let other = hand_over(&run, Some(&"1".repeat(64)))?;
    for told in [lab.put("run.step", json!({"run":run,"expectedTick":90})), lab.put("run.start", json!({"recording":other,"seat":0}))] {
        let told = format!("{:#}", told.unwrap_err());
        assert!(told.contains("another version of the engine") && told.contains("Start a new run"), "{told}");
    }
    assert!(fitting(&db, &head, dir, &other).is_err());
    Ok(())
}
#[test]
fn a_build_of_another_version_of_the_engine_is_refused_in_plain_words() -> Result<()> {
    let lab = Lab::new()?;
    lab.alone.set(true);
    let (world, build) = seal(&lab)?;
    let run = lab.put("run.start", json!({"build":build}))?.text("run")?.to_string();
    let db = Db::open(&lab.root.join("game"), "ada")?;
    crate::jobs::plays_here(&db, &build)?;
    let head = db.session("ada", &lab.session)?.head;
    assert_eq!(crate::jobs::newest(&db, &head, || anyhow::bail!("it plays"))?, (build.clone(), None));
    let orders = world.with_file_name("orders.psbc");
    let theirs = crate::jobs::by_another_engine(&std::fs::read(&orders)?);
    std::fs::write(&orders, &theirs)?;
    let place = world.parent().and_then(Path::parent).context("no build")?.join("manifest.json");
    let mut manifest: Value = serde_json::from_slice(&std::fs::read(&place)?)?;
    manifest["files"]["orders.psbc"]["sha256"] = json!(crate::pack::sha(&theirs));
    let manifest = serde_json::to_vec(&manifest)?;
    std::fs::write(&place, &manifest)?;
    db.sql.execute("update build_seals set manifest_sha256=? where id=?", params![crate::pack::sha(&manifest), build])?;
    for told in [
        lab.put("run.start", json!({"build":build})),
        lab.call("run.inspect", json!({"run":run})),
        lab.put("qa.playtest", json!({"build":build,"seeds":[1],"ticks":10})),
        lab.put("export.native", json!({"build":build,"path":"dist/old"})),
        crate::jobs::plays_here(&db, &build).map(|()| Value::Null),
    ] {
        let told = format!("{:#}", told.unwrap_err());
        assert!(told.contains("another version of the engine") && told.contains("build.create"), "{told}");
    }
    // An export that names no build gets a new one, and says so.
    let (made, told) = crate::jobs::newest(&db, &head, || Ok("made_anew".into()))?;
    let told = told.context("it says nothing")?;
    assert!(made == "made_anew" && told.contains(&made) && told.contains(&build), "{told}");
    // The revision that it was made of plays.
    lab.put("run.start", json!({}))?;
    Ok(())
}
