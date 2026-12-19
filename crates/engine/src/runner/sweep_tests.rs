//! Sweep reports must not depend on the worker count and must match the
//! single-run commands applied to the same variant.
use super::*;
use crate::service::{GRANTS, Service};
use std::cell::Cell;
use std::path::PathBuf;

/// A variant with this name panics inside its worker.
pub(super) const PANIC: &str = "__panic__";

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
        let root = root.canonicalize()?;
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
        let lab = Self { root, service, session: opened.text("session")?.to_string(), keys: Cell::new(0) };
        let body = json!({"kind":"kinematic","terrain":false,"shape":{"type":"sphere","radius":0.2}});
        let ball = |id: &str, x: f32| json!({"op":"create","id":id,"at":[x,10,0],"components":{"Body":{"terrain":false,"shape":{"type":"sphere","radius":0.2}}}});
        lab.put(
            "scene.patch",
            json!({"base":opened["revision"],"ops":[
                {"op":"game.set","field":"play","value":{"state":{"open":false},"controls":{"move":true}}},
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
    let at = v["tick"].as_u64().map_or(default_tick, |t| t as u32);
    let end = at + v["ticks"].as_u64().map_or(default_ticks, |t| t as u32);
    let recording = lab.call("run.recording", json!({"run":base}))?["recording"].clone();
    let ledger = recording["inputs"].as_array().unwrap();
    let (run, from) = if let Some(seed) = v.get("seed") {
        let run = lab.put("run.start", json!({"seat":0,"seed":seed}))?.text("run")?.to_string();
        for cmd in ledger.iter().filter(|c| c["tick"].as_u64().unwrap() <= at as u64) {
            lab.put("run.input", json!({"run":run,"expectedTick":0,"command":cmd}))?;
        }
        if at > 0 {
            lab.put("run.step", json!({"run":run,"expectedTick":0,"ticks":at}))?;
        }
        let fork = lab.put("run.fork", json!({"run":run,"expectedTick":at,"tick":at,"experiment":true}))?;
        (fork.text("run")?.to_string(), at)
    } else {
        let now = lab.tick(base)?;
        let fork = lab.put("run.fork", json!({"run":base,"expectedTick":now,"tick":at,"experiment":true}))?;
        (fork.text("run")?.to_string(), at)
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
    let measured = lab.call("run.measure", json!({"run":run,"from":from,"probes":probes()}))?;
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
    let rejected = |change: Value, why: &str| {
        let mut a = json!({"run":base,"ticks":8,"probes":probes(),"variants":[{}]});
        a.as_object_mut().unwrap().extend(change.as_object().unwrap().clone());
        let error = format!("{:#}", lab.put("run.sweep", a).unwrap_err());
        assert!(error.contains(why), "{error}");
    };
    rejected(json!({"variants":[]}), "1–256 variants");
    rejected(json!({"variants":(0..257).map(|_|json!({})).collect::<Vec<_>>()}), "1–256 variants");
    rejected(json!({"workers":0}), "workers must be 1–16");
    rejected(json!({"workers":17}), "workers must be 1–16");
    rejected(json!({"probes":[]}), "1–32 probes");
    rejected(json!({"every":0}), "positive cadence");
    rejected(json!({"variants":[{"name":"a"},{"name":"a"}]}), "duplicate variant name");
    rejected(json!({"variants":[{"tick":7}]}), "past the recorded tick");
    rejected(json!({"variants":[{"ticks":36001}]}), "ticks outside");
    rejected(json!({"from":5}), "fork tick");
    rejected(json!({"variants":[{"interventions":[{"tick":5,"changes":{"gravity":[0,1,0]}}]}]}), "order interventions");
    rejected(json!({"variants":[{"interventions":[{"tick":9,"changes":{"gravity":[0,1,0]}},{"tick":8,"changes":{"gravity":[0,2,0]}}]}]}), "order interventions");
    rejected(json!({"variants":[{"inputs":(0..2049).map(|i|json!({"id":format!("i{i}"),"action":"input","input":{}})).collect::<Vec<_>>()}]}), "at most 2048 inputs");
    rejected(json!({"variants":[{"interventions":(0..33).map(|_|json!({"changes":{"gravity":[0,1,0]}})).collect::<Vec<_>>()}]}), "at most 32 interventions");
    rejected(json!({"variants":[{"surprise":1}]}), "unknown field");
    rejected(json!({"ticks":36000,"variants":(0..5).map(|_|json!({})).collect::<Vec<_>>()}), "simulated ticks in one call");
    rejected(json!({"run":"run_missing"}), "run is unknown");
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
fn a_large_report_fails_only_its_variant() -> Result<()> {
    let lab = Lab::new()?;
    let base = lab.base(2)?;
    let wide: Vec<_> = (0..32).map(|i| json!({"name":format!("p{i}"),"field":"/state"})).collect();
    let pad = json!({"changes":{"state":{"open":false,"pad":"x".repeat(600)}}});
    let report = lab.put("run.sweep", json!({"run":base,"ticks":2,"probes":wide,"variants":[{"name":"small"},{"name":"big","interventions":[pad]}]}))?;
    assert_eq!(report["variants"][0]["status"], "completed");
    assert_eq!(report["variants"][1]["status"], "failed");
    assert!(report["variants"][1]["error"].as_str().unwrap().contains("report exceeds"));
    Ok(())
}
