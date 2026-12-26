//! Tests for `profile.triage`: call-tree aggregation, bottleneck ranking,
//! spike correlation, engine-specific remediation, and regression diffing.
use super::*;
use crate::runner::triage::{
    ExtensionMetrics, ModuleMetrics, ProfileSnapshot, ProjectHints, SpanMetrics, analyze,
    diff_analyses, load_from_chrome_trace, load_from_profile_measure,
};
use crate::service::{GRANTS, Service};
use flate2::{Compression, write::GzEncoder};
use std::cell::Cell;
use std::collections::BTreeSet;
use std::io::Write;
use std::path::PathBuf;

struct TriageLab {
    root: PathBuf,
    service: Service,
    session: String,
    keys: Cell<u32>,
}

impl Drop for TriageLab {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl TriageLab {
    fn new() -> Result<Self> {
        let root = std::env::temp_dir().join(store::token(
            &rusqlite::Connection::open_in_memory()?,
            "engine_triage",
        )?);
        std::fs::create_dir(&root)?;
        let root = root.canonicalize()?;
        let service = Service {
            actor: "perf_eng".into(),
            allowed: GRANTS
                .iter()
                .filter(|g| !matches!(**g, "acquire" | "native"))
                .map(|g| g.to_string())
                .collect(),
            scope: Some(root.clone()),
            state: root.join("state"),
            submitted_namespace: None,
        };
        let path = root.join("game");
        service.call(
            "project.create",
            json!({"path": path, "template": "blank", "id": "perf", "requestKey": "create"}),
        )?;
        let opened = service.call(
            "session.open",
            json!({"project": path, "requestKey": "open"}),
        )?;
        Ok(Self {
            root,
            service,
            session: opened.text("session")?.to_string(),
            keys: Cell::new(0),
        })
    }

    fn call(&self, op: &str, mut a: Value) -> Result<Value> {
        a["session"] = json!(self.session);
        self.service.call(op, a)
    }

    fn put(&self, op: &str, mut a: Value) -> Result<Value> {
        self.keys.set(self.keys.get() + 1);
        a["requestKey"] = json!(format!("tk{}", self.keys.get()));
        self.call(op, a)
    }

    fn retain_evidence(&self, kind: &str, data: &[u8], meta: Value) -> Result<String> {
        let (db, s) = self.service.connect(&self.session)?;
        let item = crate::evidence::retain(&db, &s.head, kind, data, meta)?;
        Ok(item.text("id")?.to_string())
    }
}

#[test]
fn synthetic_triage_ranks_cpu_vm_marshaling_queries_extensions_and_gpu_passes() {
    let mut snap = ProfileSnapshot {
        id: "synthetic-full".into(),
        source_kind: "runtime.trace",
        revision: Some("rev_test".into()),
        build: Some("b_test".into()),
        default_budget_ms: 16.667,
        step_unit: "frame",
        hints: ProjectHints {
            has_actor_view: false,
            plain_script: false,
            unbatched_behaviors: BTreeSet::from(["ai".to_string()]),
            npc_unstaggered_profiles: vec!["guard".to_string()],
            nav_cell: Some(0.25),
        },
        ..Default::default()
    };

    // 40 frames with clear spike ticks at 10, 20, 30 driven by `gpu.forward`, `cpu.perception`, and `module.ai`.
    let mut ai_mod = ModuleMetrics {
        invocations: 800,
        rows: 800,
        host_prepare_ms: 120.0, // 3.0 ms/frame marshaling
        input_bytes: 800 * 12 * 1024,
        output_bytes: 800 * 2 * 1024,
        query_visits: 120_000,
        query_matches: 1_200,
        heap_growth_bytes: 256 * 1024,
        commands: 1600,
        ..Default::default()
    };
    ai_mod.vm_phases.insert("execute".into(), 60.0);

    let mut flock_ext = ExtensionMetrics::default();
    let mut ai_span = SpanMetrics::default();

    for f in 1..=40u64 {
        let spike = matches!(f, 10 | 20 | 30);
        let forward = if spike { 11.5 } else { 5.2 };
        let shadow = 1.4;
        let gi = 0.8;
        let physics = 1.6;
        let queries = 1.1;
        let nav = 0.5;
        let loco = 0.3;
        let perception = if spike { 4.2 } else { 0.4 };
        let ai_ms = if spike { 5.8 } else { 2.0 };
        let ai_span_ms = if spike { 1.4 } else { 0.4 };
        let ext_ms = 0.9;

        let total = forward + shadow + gi + physics + queries + nav + loco + perception + ai_ms + ext_ms;
        snap.overall_by_step.insert(f, total);
        snap.gpu_total_by_step.insert(f, forward + shadow + gi);
        snap.gpu_passes.entry("gpu.forward".into()).or_default().insert(f, forward);
        snap.gpu_passes.entry("gpu.shadowNear".into()).or_default().insert(f, shadow);
        snap.gpu_passes.entry("gpu.giUpdate".into()).or_default().insert(f, gi);

        snap.cpu_stages.entry("cpu.physics".into()).or_default().insert(f, physics);
        snap.cpu_stages.entry("cpu.queries".into()).or_default().insert(f, queries);
        snap.cpu_stages.entry("cpu.navigation".into()).or_default().insert(f, nav);
        snap.cpu_stages.entry("cpu.locomotion".into()).or_default().insert(f, loco);
        snap.cpu_stages.entry("cpu.perception".into()).or_default().insert(f, perception);
        snap.cpu_stages.entry("cpu.script".into()).or_default().insert(f, ai_ms + 3.0);

        ai_mod.total_ms += ai_ms;
        ai_mod.self_ms += ai_ms - ai_span_ms;
        ai_mod.samples.push(ai_ms);
        ai_mod.by_step.insert(f, ai_ms);

        ai_span.total_ms += ai_span_ms;
        ai_span.self_ms += ai_span_ms;
        ai_span.samples.push(ai_span_ms);
        ai_span.by_step.insert(f, ai_span_ms);

        flock_ext.total_ms += ext_ms;
        flock_ext.samples.push(ext_ms);
        flock_ext.by_step.insert(f, ext_ms);
        flock_ext.phases.entry("wasm".into()).or_default().push(0.65);
        flock_ext.phases.entry("prepare".into()).or_default().push(0.25);
    }
    ai_mod.spans.insert("target_scan".into(), ai_span);
    snap.modules.insert("ai".into(), ai_mod);
    snap.extensions.insert("flock".into(), flock_ext);

    let out = analyze(&snap, Some(16.667), 16);
    assert_eq!(out.report["status"], "over_budget");

    // Verify hierarchical callTree has cpu.tick, extensions, and gpu.frame branches.
    let top_children = out.report["callTree"]["children"].as_array().unwrap();
    let child_names: Vec<&str> = top_children.iter().filter_map(|c| c["name"].as_str()).collect();
    assert!(child_names.contains(&"cpu.tick"), "{child_names:?}");
    assert!(child_names.contains(&"extensions"), "{child_names:?}");
    assert!(child_names.contains(&"gpu.frame"), "{child_names:?}");
    assert!(!out.report["flamegraph"].as_array().unwrap().is_empty());

    // Verify ranked bottlenecks put `gpu.forward` at #1 with strong positive spikeCorrelation.
    let bottlenecks = out.report["bottlenecks"].as_array().unwrap();
    assert_eq!(bottlenecks[0]["id"], "gpu.forward", "{bottlenecks:?}");
    assert!(bottlenecks[0]["spikeCorrelation"].as_f64().unwrap() > 0.9);
    assert!(bottlenecks[0]["estimatedSavingsMs"].as_f64().unwrap() > 0.5);
    assert!(bottlenecks[0]["estimatedSavingsMs"].as_f64().unwrap() <= bottlenecks[0]["selfMs"].as_f64().unwrap());

    // Verify module.ai & host.ai & cpu.perception remediation advice is engine-specific.
    let find = |id: &str| bottlenecks.iter().find(|b| b["id"] == id).unwrap_or_else(|| panic!("missing {id} in {bottlenecks:?}"));
    let mod_ai = find("module.ai");
    let actions: Vec<&str> = mod_ai["remediation"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["action"].as_str())
        .collect();
    assert!(actions.contains(&"narrow_actor_view"), "{actions:?}");
    assert!(actions.contains(&"switch_to_on_batch"), "{actions:?}");
    assert!(actions.contains(&"trim_query_visits"), "{actions:?}");

    let host_ai = find("host.ai");
    assert_eq!(host_ai["category"], "marshaling");
    assert!(host_ai["estimatedSavingsMs"].as_f64().unwrap() > 0.5);

    let perc = find("cpu.perception");
    assert!(perc["spikeCorrelation"].as_f64().unwrap() > 0.9);
    assert_eq!(perc["remediation"][0]["action"], "stagger_npc_cadence");

    let ext_wasm = find("extension.flock.wasm");
    assert_eq!(ext_wasm["category"], "extension_phase");

    // Verify spike root-cause entries exist for spike frames 10, 20, 30.
    let spikes = out.report["spikes"].as_array().unwrap();
    assert_eq!(spikes.len(), 3, "{spikes:?}");
    assert_eq!(spikes[0]["topContributor"], "gpu.forward");
}

#[test]
fn regression_diff_identifies_regressions_and_improvements_accurately() -> Result<()> {
    let base_doc = json!({
        "operation": "profile.measure",
        "profile": "standard",
        "revision": "rev_base",
        "build": "b1",
        "columns": {
            "frames": ["frame", "stamp", "tick", "interval", "simulation", "encode", "streaming", "pose", "instances", "lightingCpu", "worker"],
            "cpu": ["tick", "simulationTick", "vm", "orders", "steering", "crowd", "resolution"],
            "gpu": ["frame", "gpu", "culling", "shadowNear", "shadowFar", "giUpdate", "forward", "pyramid", "atmosphere", "reconstruct", "bloom", "transfer"]
        },
        "samples": {
            "frames": (1..=20).map(|i| json!([i, i*16, i, 12.0, 2.0, 1.5, 0.2, 0.3, 0.2, 0.4, 4.6])).collect::<Vec<_>>(),
            "cpu": (1..=20).map(|i| json!([i, 2.0, 0.6, 0.2, 0.3, 0.6, 0.3])).collect::<Vec<_>>(),
            "gpu": (1..=20).map(|i| json!([i, 8.0, 0.4, 1.2, 0.8, 0.9, 3.0, 0.3, 0.5, 0.4, 0.3, 0.2])).collect::<Vec<_>>()
        }
    });
    // Target regresses `gpu.forward` (+4.5ms) and `cpu.physics` (crowd +2.0ms), improves `gpu.shadowNear` (-0.6ms).
    let target_doc = json!({
        "operation": "profile.measure",
        "profile": "standard",
        "revision": "rev_target",
        "build": "b2",
        "columns": base_doc["columns"],
        "samples": {
            "frames": (1..=20).map(|i| json!([i, i*16, i, 18.0, 4.0, 1.5, 0.2, 0.3, 0.2, 0.4, 6.6])).collect::<Vec<_>>(),
            "cpu": (1..=20).map(|i| json!([i, 4.0, 0.6, 0.2, 0.3, 2.6, 0.3])).collect::<Vec<_>>(),
            "gpu": (1..=20).map(|i| json!([i, 11.9, 0.4, 0.6, 0.8, 0.9, 7.5, 0.3, 0.5, 0.4, 0.3, 0.2])).collect::<Vec<_>>()
        }
    });

    let base_snap = load_from_profile_measure("ev_base", &base_doc)?;
    let target_snap = load_from_profile_measure("ev_target", &target_doc)?;
    let base_res = analyze(&base_snap, None, 12);
    let target_res = analyze(&target_snap, None, 12);
    let diff = diff_analyses(&base_snap, &base_res, &target_snap, &target_res);

    assert_eq!(diff["verdict"], "regressed", "{diff}");
    assert!((diff["overallDeltaMs"].as_f64().unwrap() - 6.0).abs() < 0.05);
    let regs = diff["regressions"].as_array().unwrap();
    assert_eq!(regs[0]["id"], "gpu.forward", "{regs:?}");
    assert!((regs[0]["deltaMs"].as_f64().unwrap() - 4.5).abs() < 0.05);
    assert!(regs.iter().any(|r| r["id"] == "cpu.physics" && (r["deltaMs"].as_f64().unwrap() - 2.0).abs() < 0.05));
    let imps = diff["improvements"].as_array().unwrap();
    assert!(imps.iter().any(|r| r["id"] == "gpu.shadowNear" && (r["deltaMs"].as_f64().unwrap() + 0.6).abs() < 0.05));
    Ok(())
}

#[test]
fn service_profile_triage_supports_committed_run_evidence_and_gzipped_trace() -> Result<()> {
    let lab = TriageLab::new()?;
    let head = lab.call("session.attach", json!({}))?.text("revision")?.to_string();

    // 1. Committed run with non-trivial script work & physics bodies.
    let busy_script = r#"
function step(f) {
  let acc = 0
  for (let i = 0; i < 400; i++) acc += Math.sin(i + f.tick)
  const x = (f.state.x || 0) + 0.05
  return { state: { x, acc }, actors: { mover: { translation: [x, 1, 0] } } }
}
return { step }
"#;
    lab.put(
        "scene.patch",
        json!({
            "base": head,
            "ops": [
                {"op": "game.set", "field": "play", "value": {"sdk": {"version": 1}, "state": {"x": 0}, "controls": {"move": false}}},
                {"op": "create", "id": "mover", "at": [0, 1, 0], "components": {
                    "Driver": {},
                    "Body": {"kind": "kinematic", "terrain": false, "shape": {"type": "sphere", "radius": 0.4}}
                }},
                {"op": "script.set", "id": "game", "source": busy_script}
            ]
        }),
    )?;

    let run = lab.put("run.start", json!({"seat": 0}))?.text("run")?.to_string();
    lab.put("run.step", json!({"run": run, "expectedTick": 0, "ticks": 30}))?;

    let run_triage = lab.call("profile.triage", json!({"run": run, "budgetMs": 16.667}))?;
    assert_eq!(run_triage["target"]["kind"], "run");
    assert_eq!(run_triage["summary"]["samples"], 30);
    assert!(run_triage["callTree"]["children"].as_array().unwrap().iter().any(|c| c["name"] == "cpu.tick"));
    assert!(!run_triage["bottlenecks"].as_array().unwrap().is_empty());

    // 2. Retained profile.measure baseline + target evidence artifacts.
    let base_ev = lab.retain_evidence(
        "application/json",
        &serde_json::to_vec(&json!({
            "operation": "profile.measure",
            "profile": "standard",
            "quantiles": {
                "interval": {"n": 60, "p50": 10.0, "p95": 11.5, "max": 13.0},
                "gpu": {"n": 60, "p50": 6.0, "p95": 7.0, "max": 8.0},
                "forward": {"n": 60, "p50": 3.0, "p95": 3.5, "max": 4.0},
                "shadowFar": {"n": 60, "p50": 1.0, "p95": 1.2, "max": 1.5}
            }
        }))?,
        json!({"operation": "profile.measure"}),
    )?;
    let target_ev = lab.retain_evidence(
        "application/json",
        &serde_json::to_vec(&json!({
            "operation": "profile.measure",
            "profile": "standard",
            "quantiles": {
                "interval": {"n": 60, "p50": 18.0, "p95": 22.0, "max": 25.0},
                "gpu": {"n": 60, "p50": 13.0, "p95": 16.0, "max": 18.0},
                "forward": {"n": 60, "p50": 9.5, "p95": 12.0, "max": 14.0},
                "shadowFar": {"n": 60, "p50": 1.0, "p95": 1.2, "max": 1.5}
            }
        }))?,
        json!({"operation": "profile.measure"}),
    )?;

    let ev_triage = lab.call(
        "profile.triage",
        json!({"baseline": base_ev, "target": target_ev}),
    )?;
    assert_eq!(ev_triage["target"]["kind"], "profile.measure");
    assert_eq!(ev_triage["status"], "over_budget");
    assert_eq!(ev_triage["bottlenecks"][0]["id"], "gpu.forward");
    assert_eq!(ev_triage["regression"]["verdict"], "regressed");
    assert_eq!(ev_triage["regression"]["regressions"][0]["id"], "gpu.forward");

    // The desktop player's trace: the main thread's frame and the named parts of the graphics card.
    let event = |cat: &str, name: &str, dur: u32| json!({"ph": "X", "pid": 1, "tid": 1, "cat": cat, "name": name, "ts": 0, "dur": dur, "args": {"frame": 7}});
    let frames = json!({"traceEvents": [{"ph": "M", "pid": 1, "tid": 1, "name": "process_name", "args": {"name": "Main thread"}},
        event("cpu", "Frame", 21000), event("cpu", "encode", 18000), event("gpu", "Device frame", 9000), event("gpu", "plugin.ocean.water", 4000), event("gpu", "plugin.ocean.water", 1000)]});
    let snap = load_from_chrome_trace("desktop", &frames)?;
    assert_eq!((snap.overall_by_step[&7], snap.gpu_total_by_step[&7]), (21.0, 9.0));
    assert_eq!((snap.gpu_passes["gpu.plugin.ocean.water"][&7], snap.cpu_stages["encode"][&7]), (5.0, 18.0));

    // 3. Retained gzipped runtime.trace Perfetto/Chrome trace artifact.
    let trace_doc = json!({
        "traceEvents": [
            {"ph": "X", "pid": 1, "tid": 1, "cat": "cpu", "name": "Worker frame", "ts": 0, "dur": 12000, "args": {"frame": 1, "tick": 1}},
            {"ph": "X", "pid": 1, "tid": 1, "cat": "cpu", "name": "physics", "ts": 1000, "dur": 4500, "args": {"frame": 1, "tick": 1}},
            {"ph": "X", "pid": 1, "tid": 4, "cat": "script", "name": "module.ai", "ts": 6000, "dur": 5200, "args": {"frame": 1, "tick": 1, "module": "ai", "selfMs": 5.2, "rows": 1, "costs": {"hostPrepareMs": 1.8, "inputBytes": 16384, "queryVisits": 4000, "queryMatches": 20}}},
            {"ph": "X", "pid": 1, "tid": 7, "cat": "extension", "name": "flock", "ts": 11200, "dur": 800, "args": {"frame": 1, "tick": 1, "costs": {"time": {"wasm": 0.6, "prepare": 0.2}}}},
            {"ph": "X", "pid": 2, "tid": 1, "cat": "gpu", "name": "Device frame", "ts": 0, "dur": 9000, "args": {"frame": 1, "tick": 1}},
            {"ph": "X", "pid": 2, "tid": 1, "cat": "gpu", "name": "atmosphere", "ts": 2000, "dur": 6400, "args": {"frame": 1, "tick": 1}}
        ],
        "metadata": {"revision": head, "build": "b_trace"}
    });
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(&serde_json::to_vec(&trace_doc)?)?;
    let gz_bytes = gz.finish()?;
    let trace_ev = lab.retain_evidence(
        "application/gzip",
        &gz_bytes,
        json!({"source": "Perfetto Chrome trace events"}),
    )?;

    let trace_triage = lab.call("profile.triage", json!({"evidence": trace_ev}))?;
    assert_eq!(trace_triage["target"]["kind"], "runtime.trace");
    let b_ids: Vec<&str> = trace_triage["bottlenecks"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|b| b["id"].as_str())
        .collect();
    assert!(b_ids.contains(&"gpu.atmosphere"), "{b_ids:?}");
    assert!(b_ids.contains(&"module.ai"), "{b_ids:?}");
    assert!(b_ids.contains(&"cpu.physics"), "{b_ids:?}");
    assert!(b_ids.contains(&"extension.flock.wasm"), "{b_ids:?}");

    // Verify `load_from_chrome_trace` handles direct trace JSON identically.
    let direct = load_from_chrome_trace("direct", &trace_doc)?;
    assert!(direct.gpu_passes.contains_key("gpu.atmosphere"));

    // Verify MCP `profile` domain includes `profile.triage` and `profile.forward` (4 commands: measure, forward, compare, triage).
    let toolsets = lab.call("toolset.list", json!({}))?;
    let prof_domain = toolsets["domains"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["domain"] == "profile")
        .expect("profile domain missing");
    assert_eq!(prof_domain["count"], 4);
    Ok(())
}

#[test]
fn triage_flags_gpu_pass_overlap_and_reports_normalized_shares() {
    let mut snap = ProfileSnapshot {
        id: "metal_overlap".into(),
        source_kind: "profile.measure",
        default_budget_ms: 16.667,
        step_unit: "frame",
        ..Default::default()
    };
    for f in 0u64..8 {
        snap.overall_by_step.insert(f, 65.0);
        snap.gpu_total_by_step.insert(f, 65.0);
        snap.gpu_passes.entry("gpu.forward".into()).or_default().insert(f, 59.0);
        snap.gpu_passes.entry("gpu.atmosphere".into()).or_default().insert(f, 56.0);
        snap.gpu_passes.entry("gpu.reconstruct".into()).or_default().insert(f, 55.0);
        snap.gpu_passes.entry("gpu.transfer".into()).or_default().insert(f, 55.0);
    }
    let out = analyze(&snap, Some(16.667), 10).report;
    let overlap = &out["summary"]["gpuOverlap"];
    assert_eq!(overlap["overlapped"], true);
    assert!(overlap["overlapRatio"].as_f64().unwrap() > 3.4);
    let gpu_frame = out["callTree"]["children"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "gpu.frame")
        .unwrap();
    assert_eq!(gpu_frame["overlapped"], true);
    let share_sum: f64 = gpu_frame["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["normalizedShare"].as_f64().unwrap())
        .sum();
    assert!((share_sum - 1.0).abs() < 1e-3, "share_sum={share_sum}");
}
