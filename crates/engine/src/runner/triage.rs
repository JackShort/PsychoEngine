//! Automated performance triage & spike root-cause analysis (`profile.triage`).
//!
//! Accepts:
//! - A committed headless `run` (via `runner::profile` native replay profiler),
//! - A retained `profile.measure` JSON evidence artifact,
//! - A retained `runtime.trace` gzipped (or JSON) Perfetto/Chrome trace artifact,
//! - Or a `baseline` + `target` pair of any of the above for structured regression diffing.
//!
//! Produces:
//! 1. Hierarchical call-tree / flamegraph JSON across CPU stages, Psychoscript module VM vs
//!    host marshaling, Wasm extension phases, and GPU pass timings.
//! 2. Ranked bottleneck list with exclusive `selfMs`, `% of frame/tick budget`,
//!    `spikeCorrelation`, `estimatedSavingsMs`, and engine-specific remediation advice.
//! 3. Structured regression deltas when `baseline` is supplied.
use super::*;
use flate2::read::GzDecoder;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use world::Project;

const DEFAULT_BUDGET_MS: f64 = 1000.0 / 60.0;

#[derive(Clone, Debug, Default)]
pub(super) struct ModuleMetrics {
    pub invocations: u64,
    pub rows: u64,
    pub total_ms: f64,
    pub self_ms: f64,
    pub host_prepare_ms: f64,
    pub vm_phases: BTreeMap<String, f64>,
    pub input_bytes: u64,
    pub output_bytes: u64,
    pub query_visits: u64,
    pub query_matches: u64,
    pub heap_growth_bytes: u64,
    pub instructions: u64,
    pub commands: u64,
    pub rejected: u64,
    pub samples: Vec<f64>,
    /// Per-tick/frame time contribution keyed by tick/frame index for spike correlation.
    pub by_step: BTreeMap<u64, f64>,
    /// Nested user spans inside this module: span name -> (total_ms, self_ms, samples, by_step).
    pub spans: BTreeMap<String, SpanMetrics>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct SpanMetrics {
    pub total_ms: f64,
    pub self_ms: f64,
    pub samples: Vec<f64>,
    pub by_step: BTreeMap<u64, f64>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct ExtensionMetrics {
    pub total_ms: f64,
    pub phases: BTreeMap<String, Vec<f64>>,
    pub samples: Vec<f64>,
    pub by_step: BTreeMap<u64, f64>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct ProjectHints {
    pub has_actor_view: bool,
    /// The world script runs without the SDK, so its view is `game.play.actorView`.
    pub plain_script: bool,
    pub unbatched_behaviors: BTreeSet<String>,
    pub npc_unstaggered_profiles: Vec<String>,
    pub nav_cell: Option<f32>,
}

impl ProjectHints {
    fn from_project(p: &Project) -> Self {
        let mut hints = Self::default();
        if let Some(play) = &p.game.play {
            hints.plain_script = play.sdk.is_none();
            hints.has_actor_view = play.actor_view.is_some();
            if let Some(sdk) = &play.sdk {
                hints.has_actor_view = sdk.actor_view.is_some();
                let mut counts = BTreeMap::<String, usize>::new();
                for e in &p.scene.entities {
                    if let Some(d) = &e.components.driver {
                        for b in d.bindings.values() {
                            *counts.entry(b.module.clone()).or_default() += 1;
                        }
                    }
                }
                for (name, beh) in &sdk.behaviors {
                    if !beh.batch && counts.get(name).copied().unwrap_or(0) >= 2 {
                        hints.unbatched_behaviors.insert(name.clone());
                    }
                }
            }
            if let Some(npc) = &play.npc {
                for (name, prof) in &npc.profiles {
                    if !prof.stagger || prof.sense_every <= 1 || prof.decide_every <= 1 {
                        hints.npc_unstaggered_profiles.push(name.clone());
                    }
                }
            }
            if let Some(nav) = &play.navigation {
                hints.nav_cell = Some(nav.cell);
            }
        }
        hints
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct ProfileSnapshot {
    pub id: String,
    pub source_kind: &'static str,
    pub revision: Option<String>,
    pub build: Option<String>,
    pub default_budget_ms: f64,
    pub step_unit: &'static str,
    /// Overall tick or frame totals indexed by step/frame ID.
    pub overall_by_step: BTreeMap<u64, f64>,
    /// Fallback aggregate stats when per-step arrays aren't present: metric -> (p50, p95, max, mean, count).
    pub aggregate_stats: BTreeMap<String, AggStats>,
    /// CPU stage series: stage name -> per-step ms.
    pub cpu_stages: BTreeMap<String, BTreeMap<u64, f64>>,
    /// GPU pass series: pass name (e.g. "gpu.forward") -> per-step ms.
    pub gpu_passes: BTreeMap<String, BTreeMap<u64, f64>>,
    /// Total GPU frame series indexed by frame ID.
    pub gpu_total_by_step: BTreeMap<u64, f64>,
    /// Psychoscript modules keyed by module name.
    pub modules: BTreeMap<String, ModuleMetrics>,
    /// Wasm extensions keyed by extension name.
    pub extensions: BTreeMap<String, ExtensionMetrics>,
    pub hints: ProjectHints,
    pub shadow_attribution: Option<Value>,
    pub fault: Option<Value>,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct AggStats {
    pub count: usize,
    pub mean: f64,
    pub p50: f64,
    pub p95: f64,
    pub max: f64,
}

impl AggStats {
    fn from_samples(samples: &[f64]) -> Self {
        let mut vals: Vec<f64> = samples.iter().copied().filter(|v| v.is_finite()).collect();
        if vals.is_empty() {
            return Self::default();
        }
        let n = vals.len();
        let mean = vals.iter().sum::<f64>() / n as f64;
        vals.sort_by(f64::total_cmp);
        let q = |p: f64| vals[((p * n as f64).ceil() as usize).saturating_sub(1).min(n - 1)];
        Self {
            count: n,
            mean,
            p50: q(0.50),
            p95: q(0.95),
            max: vals[n - 1],
        }
    }
    fn from_quantile_json(v: &Value) -> Option<Self> {
        let count = v["n"].as_u64().or_else(|| v["count"].as_u64())? as usize;
        if count == 0 {
            return None;
        }
        let p50 = v["p50"].as_f64()?;
        let p95 = v["p95"].as_f64().unwrap_or(p50);
        let max = v["max"].as_f64().unwrap_or(p95);
        let mean = v["mean"].as_f64().unwrap_or(p50 * 0.7 + p95 * 0.3);
        Some(Self { count, mean, p50, p95, max })
    }
}

fn round3(v: f64) -> f64 {
    if !v.is_finite() {
        0.0
    } else {
        (v * 1000.0).round() / 1000.0
    }
}

fn round4(v: f64) -> f64 {
    if !v.is_finite() {
        0.0
    } else {
        (v * 10000.0).round() / 10000.0
    }
}

fn pearson_correlation(x: &[f64], y: &[f64]) -> f64 {
    let n = x.len().min(y.len());
    if n < 2 {
        return 0.0;
    }
    let mx = x[..n].iter().sum::<f64>() / n as f64;
    let my = y[..n].iter().sum::<f64>() / n as f64;
    let (mut num, mut dx2, mut dy2) = (0.0, 0.0, 0.0);
    for i in 0..n {
        let dx = x[i] - mx;
        let dy = y[i] - my;
        num += dx * dy;
        dx2 += dx * dx;
        dy2 += dy * dy;
    }
    let denom = (dx2 * dy2).sqrt();
    if denom <= 1e-12 {
        0.0
    } else {
        (num / denom).clamp(-1.0, 1.0)
    }
}

fn load_from_run(db: &Db, s: &Session, id: &str, a: &Value) -> Result<ProfileSnapshot> {
    s.require("execute")?;
    let mut live = recover(db, s, id, true)?;
    let revision = live.revision.clone();
    let build = live.build.clone();
    let project = store::read(&db.sql, &revision)?;
    let hints = ProjectHints::from_project(&project);

    let owner = a.opt("owner");
    let center = a.get("center").and_then(Value::as_u64).map(|v| v as u32);
    let radius = a.int("radius", 120)?;

    let mut snap = ProfileSnapshot {
        id: id.to_string(),
        source_kind: "run",
        revision: Some(revision),
        build,
        default_budget_ms: DEFAULT_BUDGET_MS,
        step_unit: "tick",
        hints,
        ..Default::default()
    };

    let prof = live.run.profiles();
    let mut tick_range = None::<(u32, u32)>;
    if let Some(c) = center {
        tick_range = Some((c.saturating_sub(radius), c.saturating_add(radius)));
    } else if let Some(spike_name) = a.opt("spike") {
        let mut best = (f64::NEG_INFINITY, 0u32);
        for (step, phases) in prof.ticks() {
            for &(name, t0, t1) in phases {
                if name == spike_name && (t1 - t0) > best.0 {
                    best = (t1 - t0, step);
                }
            }
        }
        if best.0.is_finite() {
            tick_range = Some((best.1.saturating_sub(radius), best.1.saturating_add(radius)));
        }
    }

    let in_range = |t: u32| tick_range.is_none_or(|(lo, hi)| (lo..=hi).contains(&t));

    // 1. CPU tick & stage intervals.
    for (step, phases) in prof.ticks() {
        if !in_range(step) {
            continue;
        }
        let step_u64 = u64::from(step);
        for &(name, t0, t1) in phases {
            let dur = (t1 - t0).max(0.0);
            if name == "cpu.tick" {
                snap.overall_by_step.insert(step_u64, dur);
            } else {
                *snap
                    .cpu_stages
                    .entry(name.to_string())
                    .or_default()
                    .entry(step_u64)
                    .or_default() += dur;
            }
        }
    }

    // 2. Module snapshot totals (whole replay baseline).
    let raw_snap = prof.snapshot();
    for row in raw_snap["rows"].as_array().into_iter().flatten() {
        let Some(name) = row["module"].as_str() else { continue };
        let m = snap.modules.entry(name.to_string()).or_default();
        m.invocations = row["invocations"].as_u64().unwrap_or(0);
        m.rows = row["rows"].as_u64().unwrap_or(0);
        m.host_prepare_ms = row["hostMs"].as_f64().unwrap_or(0.0);
        m.total_ms = row["scriptMs"]["total"].as_f64().unwrap_or(0.0);
        m.input_bytes = row["inputBytes"].as_u64().unwrap_or(0);
        m.output_bytes = row["outputBytes"].as_u64().unwrap_or(0);
        m.query_visits = row["queryVisits"].as_u64().unwrap_or(0);
        m.query_matches = row["queryMatches"].as_u64().unwrap_or(0);
        m.heap_growth_bytes = row["heapGrowthBytes"].as_u64().unwrap_or(0);
        m.instructions = row["instructions"].as_u64().unwrap_or(0);
        m.commands = row["commands"].as_u64().unwrap_or(0);
        m.rejected = row["rejected"].as_u64().unwrap_or(0);
        if let Some(vm) = row["vmTotals"].as_object() {
            for (phase, val) in vm {
                if let Some(ms) = val.as_f64() {
                    *m.vm_phases.entry(phase.clone()).or_default() += ms;
                }
            }
        }
    }

    // 3. Detailed markers (per-tick module invocations, nested spans, Wasm extension phases).
    let mut mod_marker_seen = BTreeSet::new();
    for row in prof.markers() {
        let step = row["tick"].as_u64().unwrap_or(0) as u32;
        if !in_range(step) {
            continue;
        }
        if owner.is_some_and(|want| row["owner"] != want) {
            continue;
        }
        let step_u64 = u64::from(step);
        match row["kind"].as_str().unwrap_or_default() {
            "module" => {
                let name = row["name"].as_str().unwrap_or("world").to_string();
                let dur = row["value"].as_f64().unwrap_or(0.0).max(0.0);
                let self_ms = row["selfMs"].as_f64().unwrap_or(dur).max(0.0);
                let m = snap.modules.entry(name.clone()).or_default();
                if mod_marker_seen.insert(name) && tick_range.is_some() {
                    // Windowed triage: recount totals strictly within selected window.
                    m.invocations = 0;
                    m.rows = 0;
                    m.total_ms = 0.0;
                    m.self_ms = 0.0;
                    m.host_prepare_ms = 0.0;
                    m.input_bytes = 0;
                    m.output_bytes = 0;
                    m.query_visits = 0;
                    m.query_matches = 0;
                    m.heap_growth_bytes = 0;
                    m.instructions = 0;
                    m.commands = 0;
                    m.vm_phases.clear();
                }
                if tick_range.is_some() {
                    m.invocations += 1;
                    m.rows += row["rows"].as_u64().unwrap_or(0);
                    m.total_ms += dur;
                    m.host_prepare_ms += row["costs"]["hostPrepareMs"].as_f64().unwrap_or(0.0);
                    m.input_bytes += row["costs"]["inputBytes"].as_u64().unwrap_or(0);
                    m.output_bytes += row["costs"]["outputBytes"].as_u64().unwrap_or(0);
                    m.query_visits += row["costs"]["queryVisits"].as_u64().unwrap_or(0);
                    m.query_matches += row["costs"]["queryMatches"].as_u64().unwrap_or(0);
                    m.heap_growth_bytes += row["costs"]["heapGrowthBytes"].as_u64().unwrap_or(0);
                    m.instructions += row["costs"]["instructions"].as_u64().unwrap_or(0);
                    m.commands += row["costs"]["commands"].as_u64().unwrap_or(0);
                    if let Some(vm) = row["costs"]["vm"].as_object() {
                        for (phase, val) in vm {
                            if let Some(ms) = val.as_f64() {
                                *m.vm_phases.entry(phase.clone()).or_default() += ms;
                            }
                        }
                    }
                }
                m.self_ms += self_ms;
                m.samples.push(dur);
                *m.by_step.entry(step_u64).or_default() += dur;
            }
            "span" => {
                let module = row["module"].as_str().unwrap_or("world").to_string();
                let span_name = row["name"].as_str().unwrap_or("span").to_string();
                let dur = row["value"].as_f64().unwrap_or(0.0).max(0.0);
                let self_ms = row["selfMs"].as_f64().unwrap_or(dur).max(0.0);
                let m = snap.modules.entry(module).or_default();
                let sp = m.spans.entry(span_name).or_default();
                sp.total_ms += dur;
                sp.self_ms += self_ms;
                sp.samples.push(dur);
                *sp.by_step.entry(step_u64).or_default() += dur;
            }
            "extension" => {
                let name = row["name"].as_str().unwrap_or("extension").to_string();
                let dur = row["value"].as_f64().unwrap_or(0.0).max(0.0);
                let ext = snap.extensions.entry(name).or_default();
                ext.total_ms += dur;
                ext.samples.push(dur);
                *ext.by_step.entry(step_u64).or_default() += dur;
                if let Some(times) = row["costs"]["time"].as_object() {
                    for (phase, val) in times {
                        if let Some(ms) = val.as_f64() {
                            ext.phases.entry(phase.clone()).or_default().push(ms.max(0.0));
                        }
                    }
                }
            }
            _ => {}
        }
    }

    if let Some(err) = live.run.paused_error.take() {
        snap.fault = Some(json!({"tick": live.run.state.tick + 1, "message": err}));
    }

    Ok(snap)
}

pub(super) fn load_from_profile_measure(id: &str, doc: &Value) -> Result<ProfileSnapshot> {
    let profile_mode = doc["profile"].as_str().unwrap_or("standard");
    let target_hz = doc
        .pointer("/pacing/groups/0/targetHz")
        .and_then(Value::as_f64)
        .or_else(|| doc.pointer("/settings/frameLimit").and_then(Value::as_f64))
        .unwrap_or(if profile_mode == "compact" { 30.0 } else { 60.0 });
    let default_budget_ms = if target_hz > 0.0 {
        1000.0 / target_hz
    } else {
        DEFAULT_BUDGET_MS
    };

    let mut snap = ProfileSnapshot {
        id: id.to_string(),
        source_kind: "profile.measure",
        revision: doc["revision"].as_str().map(str::to_owned),
        build: doc["build"].as_str().map(str::to_owned),
        default_budget_ms,
        step_unit: "frame",
        ..Default::default()
    };

    // 1. Parse raw per-frame / per-tick / per-GPU sample rows when present.
    let frame_cols: Vec<&str> = doc
        .pointer("/columns/frames")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_else(|| {
            vec![
                "frame", "stamp", "tick", "interval", "simulation", "encode", "streaming",
                "pose", "instances", "lightingCpu", "worker",
            ]
        });
    let col_idx = |cols: &[&str], name: &str| cols.iter().position(|&c| c == name);

    if let Some(frames) = doc.pointer("/samples/frames").and_then(Value::as_array) {
        let i_frame = col_idx(&frame_cols, "frame").unwrap_or(0);
        let i_interval = col_idx(&frame_cols, "interval");
        let i_worker = col_idx(&frame_cols, "worker");
        let i_sim = col_idx(&frame_cols, "simulation");
        let i_encode = col_idx(&frame_cols, "encode");
        let i_stream = col_idx(&frame_cols, "streaming");
        let i_pose = col_idx(&frame_cols, "pose");
        let i_inst = col_idx(&frame_cols, "instances");
        let i_light = col_idx(&frame_cols, "lightingCpu");

        for (idx, row) in frames.iter().enumerate() {
            let Some(arr) = row.as_array() else { continue };
            let f_id = arr.get(i_frame).and_then(Value::as_u64).unwrap_or(idx as u64);
            let get = |opt: Option<usize>| opt.and_then(|k| arr.get(k)).and_then(Value::as_f64);
            if let Some(v) = get(i_interval).or_else(|| get(i_worker)) {
                snap.overall_by_step.insert(f_id, v.max(0.0));
            }
            for (stage, opt) in [
                ("cpu.worker", i_worker),
                ("cpu.advance", i_sim),
                ("cpu.encode", i_encode),
                ("cpu.stream", i_stream),
                ("cpu.poses", i_pose),
                ("cpu.instances", i_inst),
                ("cpu.lighting", i_light),
            ] {
                if let Some(v) = get(opt) {
                    snap.cpu_stages.entry(stage.to_string()).or_default().insert(f_id, v.max(0.0));
                }
            }
        }
    }

    let cpu_cols: Vec<&str> = doc
        .pointer("/columns/cpu")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_else(|| vec!["tick", "simulationTick", "vm", "orders", "steering", "crowd", "resolution"]);
    if let Some(cpu_rows) = doc.pointer("/samples/cpu").and_then(Value::as_array) {
        let i_tick = col_idx(&cpu_cols, "tick").unwrap_or(0);
        for (idx, row) in cpu_rows.iter().enumerate() {
            let Some(arr) = row.as_array() else { continue };
            let t_id = arr.get(i_tick).and_then(Value::as_u64).unwrap_or(idx as u64);
            for (k, &col_name) in cpu_cols.iter().enumerate() {
                if k == i_tick {
                    continue;
                }
                if let Some(v) = arr.get(k).and_then(Value::as_f64) {
                    let mapped = match col_name {
                        "simulationTick" => "cpu.tick",
                        "vm" => "cpu.script",
                        "orders" => "cpu.applyOrders",
                        "steering" => "cpu.navigation",
                        "crowd" => "cpu.physics",
                        "resolution" => "cpu.commit",
                        other => other,
                    };
                    if mapped == "cpu.tick" && snap.overall_by_step.is_empty() {
                        snap.overall_by_step.insert(t_id, v.max(0.0));
                    } else if mapped != "cpu.tick" {
                        snap.cpu_stages.entry(mapped.to_string()).or_default().insert(t_id, v.max(0.0));
                    }
                }
            }
        }
    }

    let gpu_cols: Vec<&str> = doc
        .pointer("/columns/gpu")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_else(|| {
            vec![
                "frame", "gpu", "culling", "shadowNear", "shadowFar", "giUpdate", "forward",
                "pyramid", "atmosphere", "reconstruct", "bloom", "transfer",
            ]
        });
    if let Some(gpu_rows) = doc.pointer("/samples/gpu").and_then(Value::as_array) {
        let i_frame = col_idx(&gpu_cols, "frame").unwrap_or(0);
        for (idx, row) in gpu_rows.iter().enumerate() {
            let Some(arr) = row.as_array() else { continue };
            let f_id = arr.get(i_frame).and_then(Value::as_u64).unwrap_or(idx as u64);
            for (k, &col_name) in gpu_cols.iter().enumerate() {
                if k == i_frame {
                    continue;
                }
                if let Some(v) = arr.get(k).and_then(Value::as_f64) {
                    if col_name == "gpu" {
                        snap.gpu_total_by_step.insert(f_id, v.max(0.0));
                    } else {
                        snap.gpu_passes
                            .entry(format!("gpu.{col_name}"))
                            .or_default()
                            .insert(f_id, v.max(0.0));
                    }
                }
            }
        }
    }

    // 2. Fallback to pre-aggregated `quantiles` when raw sample rows are absent.
    if let Some(q) = doc.get("quantiles").and_then(Value::as_object) {
        for (k, v) in q {
            if let Some(agg) = AggStats::from_quantile_json(v) {
                let mapped = match k.as_str() {
                    "interval" => "frame.interval".to_string(),
                    "simulation" => "cpu.advance".to_string(),
                    "simulationTick" => "cpu.tick".to_string(),
                    "vm" | "vmActive" => "cpu.script".to_string(),
                    "encode" => "cpu.encode".to_string(),
                    "streaming" => "cpu.stream".to_string(),
                    "pose" => "cpu.poses".to_string(),
                    "instances" => "cpu.instances".to_string(),
                    "lightingCpu" => "cpu.lighting".to_string(),
                    "worker" => "cpu.worker".to_string(),
                    "steering" => "cpu.navigation".to_string(),
                    "crowd" => "cpu.physics".to_string(),
                    "gpu" => "gpu.total".to_string(),
                    "culling" | "shadowNear" | "shadowFar" | "giUpdate" | "forward" | "pyramid"
                    | "atmosphere" | "reconstruct" | "bloom" | "transfer" | "indirect"
                    | "visibility" | "depthHistory" | "temporal" | "interface" | "particles"
                    | "volumeLighting" => format!("gpu.{k}"),
                    other => other.to_string(),
                };
                snap.aggregate_stats.insert(mapped, agg);
            }
        }
    }

    // 3. Optional enriched module / extension summaries inside JSON evidence.
    if let Some(mods) = doc.get("modules").and_then(Value::as_array) {
        for row in mods {
            let Some(name) = row["module"].as_str().or_else(|| row["name"].as_str()) else {
                continue;
            };
            let m = snap.modules.entry(name.to_string()).or_default();
            m.invocations = row["invocations"].as_u64().unwrap_or(1);
            m.rows = row["rows"].as_u64().unwrap_or(m.invocations);
            m.total_ms = row["totalMs"]
                .as_f64()
                .or_else(|| row["scriptMs"]["total"].as_f64())
                .unwrap_or(0.0);
            m.self_ms = row["selfMs"].as_f64().unwrap_or(m.total_ms);
            m.host_prepare_ms = row["hostPrepareMs"]
                .as_f64()
                .or_else(|| row["hostMs"].as_f64())
                .unwrap_or(0.0);
            m.input_bytes = row["inputBytes"].as_u64().unwrap_or(0);
            m.output_bytes = row["outputBytes"].as_u64().unwrap_or(0);
            m.query_visits = row["queryVisits"].as_u64().unwrap_or(0);
            m.query_matches = row["queryMatches"].as_u64().unwrap_or(0);
            m.heap_growth_bytes = row["heapGrowthBytes"].as_u64().unwrap_or(0);
            m.instructions = row["instructions"].as_u64().unwrap_or(0);
            m.commands = row["commands"].as_u64().unwrap_or(0);
            if let Some(arr) = row["samples"].as_array() {
                for (i, v) in arr.iter().enumerate() {
                    if let Some(ms) = v.as_f64() {
                        m.samples.push(ms);
                        m.by_step.insert(i as u64, ms);
                    }
                }
            }
        }
    }

        if let Some(attr) = doc
            .get("sunShadowAttribution")
            .or_else(|| doc.pointer("/frame/sunShadowAttribution"))
            .or_else(|| doc.pointer("/shadows"))
            .filter(|v| v.is_object() && v["cascades"].is_array())
        {
            snap.shadow_attribution = Some(attr.clone());
        }

        Ok(snap)
}

pub(super) fn load_from_chrome_trace(id: &str, doc: &Value) -> Result<ProfileSnapshot> {
    let events = doc["traceEvents"]
        .as_array()
        .context("expected Chrome trace JSON with traceEvents array")?;
    let mut snap = ProfileSnapshot {
        id: id.to_string(),
        source_kind: "runtime.trace",
        revision: doc.pointer("/metadata/revision").and_then(Value::as_str).map(str::to_owned),
        build: doc.pointer("/metadata/build").and_then(Value::as_str).map(str::to_owned),
        default_budget_ms: DEFAULT_BUDGET_MS,
        step_unit: "frame",
        ..Default::default()
    };

    for ev in events {
        if ev["ph"] != "X" {
            continue;
        }
        let dur_ms = ev["dur"].as_f64().unwrap_or(0.0) / 1000.0;
        if !dur_ms.is_finite() || dur_ms < 0.0 {
            continue;
        }
        let name = ev["name"].as_str().unwrap_or_default();
        let cat = ev["cat"].as_str().unwrap_or_default();
        let args = &ev["args"];
        let step_id = args["frame"]
            .as_u64()
            .or_else(|| args["tick"].as_u64())
            .unwrap_or(0);

        match cat {
            "gpu" => {
                if name == "Device frame" || name == "gpu.total" {
                    snap.gpu_total_by_step.insert(step_id, dur_ms);
                    snap.overall_by_step.entry(step_id).or_insert(dur_ms);
                } else {
                    let key = if name.starts_with("gpu.") {
                        name.to_string()
                    } else {
                        format!("gpu.{name}")
                    };
                    *snap.gpu_passes.entry(key).or_default().entry(step_id).or_default() += dur_ms;
                }
            }
            "extension" => {
                let ext_name = name
                    .strip_prefix("extension.")
                    .unwrap_or(name)
                    .to_string();
                let ext = snap.extensions.entry(ext_name).or_default();
                ext.total_ms += dur_ms;
                ext.samples.push(dur_ms);
                *ext.by_step.entry(step_id).or_default() += dur_ms;
                if let Some(times) = args.pointer("/costs/time").and_then(Value::as_object) {
                    for (phase, v) in times {
                        if let Some(ms) = v.as_f64() {
                            ext.phases.entry(phase.clone()).or_default().push(ms.max(0.0));
                        }
                    }
                }
            }
            "script" => {
                let module_name = args["module"]
                    .as_str()
                    .or_else(|| name.strip_prefix("module."))
                    .unwrap_or(name)
                    .to_string();
                let is_span = args["parent"].as_u64().is_some() && args["id"].as_u64().unwrap_or(0) != 0;
                let self_ms = args["selfMs"].as_f64().unwrap_or(dur_ms).max(0.0);
                let m = snap.modules.entry(module_name).or_default();
                if is_span {
                    let sp = m.spans.entry(name.to_string()).or_default();
                    sp.total_ms += dur_ms;
                    sp.self_ms += self_ms;
                    sp.samples.push(dur_ms);
                    *sp.by_step.entry(step_id).or_default() += dur_ms;
                } else {
                    m.invocations += 1;
                    m.rows += args["rows"].as_u64().unwrap_or(1);
                    m.total_ms += dur_ms;
                    m.self_ms += self_ms;
                    m.samples.push(dur_ms);
                    *m.by_step.entry(step_id).or_default() += dur_ms;
                    if let Some(costs) = args.get("costs").and_then(Value::as_object) {
                        m.host_prepare_ms += costs.get("hostPrepareMs").and_then(Value::as_f64).unwrap_or(0.0);
                        m.input_bytes += costs.get("inputBytes").and_then(Value::as_u64).unwrap_or(0);
                        m.output_bytes += costs.get("outputBytes").and_then(Value::as_u64).unwrap_or(0);
                        m.query_visits += costs.get("queryVisits").and_then(Value::as_u64).unwrap_or(0);
                        m.query_matches += costs.get("queryMatches").and_then(Value::as_u64).unwrap_or(0);
                        m.heap_growth_bytes += costs.get("heapGrowthBytes").and_then(Value::as_u64).unwrap_or(0);
                        m.instructions += costs.get("instructions").and_then(Value::as_u64).unwrap_or(0);
                        m.commands += costs.get("commands").and_then(Value::as_u64).unwrap_or(0);
                        if let Some(vm) = costs.get("vm").and_then(Value::as_object) {
                            for (phase, v) in vm {
                                if let Some(ms) = v.as_f64() {
                                    *m.vm_phases.entry(phase.clone()).or_default() += ms;
                                }
                            }
                        }
                    }
                }
            }
            _ => {
                // CPU stages (both native `cpu.*` and live browser `Worker frame` / `Fixed step` / `physics` etc.).
                let canonical = match name {
                    // The second is the main thread of the desktop player.
                    "Worker frame" | "Frame" => {
                        snap.overall_by_step.insert(step_id, dur_ms);
                        "cpu.worker"
                    }
                    "Fixed step" | "cpu.tick" => {
                        snap.overall_by_step.entry(step_id).or_insert(dur_ms);
                        "cpu.tick"
                    }
                    "Advance" => "cpu.advance",
                    "Prepare and submit" => "cpu.encode",
                    "Streaming" => "cpu.stream",
                    "prepareInputs" => "cpu.prepareInputs",
                    "script" => "cpu.script",
                    "prepareAfterScript" => "cpu.applyChanges",
                    "physics" => "cpu.physics",
                    "commit" => "cpu.commit",
                    "trail" => "cpu.trail",
                    other => other,
                };
                if canonical != "cpu.tick" && canonical != "cpu.worker" {
                    *snap
                        .cpu_stages
                        .entry(canonical.to_string())
                        .or_default()
                        .entry(step_id)
                        .or_default() += dur_ms;
                } else {
                    *snap
                        .cpu_stages
                        .entry(canonical.to_string())
                        .or_default()
                        .entry(step_id)
                        .or_default() += dur_ms;
                }
            }
        }
    }

    // If overall wasn't explicitly recorded as Worker frame / Fixed step, derive from GPU or CPU sum.
    if snap.overall_by_step.is_empty() {
        if !snap.gpu_total_by_step.is_empty() {
            snap.overall_by_step = snap.gpu_total_by_step.clone();
        } else {
            for stage_map in snap.cpu_stages.values() {
                for (&step, &ms) in stage_map {
                    *snap.overall_by_step.entry(step).or_default() += ms;
                }
            }
        }
    }

        if let Some(attr) = doc
            .get("sunShadowAttribution")
            .or_else(|| doc.pointer("/frame/sunShadowAttribution"))
            .or_else(|| doc.pointer("/shadows"))
            .filter(|v| v.is_object() && v["cascades"].is_array())
        {
            snap.shadow_attribution = Some(attr.clone());
        }

        Ok(snap)
}

fn load_from_evidence(db: &Db, id: &str) -> Result<ProfileSnapshot> {
    let item = crate::evidence::descriptor(db, id)?;
    let raw = crate::evidence::bytes(db, &item)?;
    let kind = item["kind"].as_str().unwrap_or_default();
    let doc: Value = if kind == "application/gzip" || raw.starts_with(&[0x1f, 0x8b]) {
        let mut decoder = GzDecoder::new(&raw[..]);
        let mut out = Vec::new();
        decoder
            .read_to_end(&mut out)
            .context("failed to decompress gzip trace artifact")?;
        serde_json::from_slice(&out).context("invalid JSON inside gzip trace artifact")?
    } else if kind == "application/json" {
        serde_json::from_slice(&raw).context("invalid JSON evidence artifact")?
    } else {
        anyhow::bail!("profile.triage expects a run, profile.measure JSON, or runtime.trace gzip artifact (got {kind})");
    };

    if doc.get("traceEvents").is_some() {
        load_from_chrome_trace(id, &doc)
    } else {
        load_from_profile_measure(id, &doc)
    }
}

fn load_target(db: &Db, s: &Session, id: &str, a: &Value) -> Result<ProfileSnapshot> {
    // Auto-detect run vs evidence artifact.
    let is_run: bool = db.sql.query_row(
        "select exists(select 1 from runs where id=? and session=? and stopped is null)",
        params![id, s.id],
        |r| r.get(0),
    )?;
    if is_run {
        return load_from_run(db, s, id, a);
    }
    let is_artifact: bool = db.sql.query_row(
        "select exists(select 1 from artifacts where id=?)",
        [id],
        |r| r.get(0),
    )?;
    if is_artifact {
        return load_from_evidence(db, id);
    }
    anyhow::bail!("unknown run or evidence artifact '{id}'")
}

#[derive(Clone, Debug)]
pub(super) struct Candidate {
    id: String,
    category: &'static str,
    self_ms: f64,
    total_ms: f64,
    p50_ms: f64,
    p95_ms: f64,
    max_ms: f64,
    samples: usize,
    spike_correlation: f64,
    spike_share_pct: f64,
    estimated_savings_ms: f64,
    evidence: Value,
    remediation: Vec<Value>,
}

fn build_remediation(
    id: &str,
    category: &str,
    self_ms: f64,
    spike_corr: f64,
    mod_opt: Option<&ModuleMetrics>,
    hints: &ProjectHints,
) -> (f64, Vec<Value>) {
    let mut advice = Vec::new();
    let mut savings_ratio = 0.25f64;

    if category == "marshaling" || id.starts_with("host.") {
        let bytes_per_call = mod_opt
            .filter(|m| m.invocations > 0)
            .map(|m| m.input_bytes as f64 / m.invocations as f64)
            .unwrap_or(0.0);
        savings_ratio = if bytes_per_call > 4096.0 || !hints.has_actor_view {
            0.55
        } else {
            0.35
        };
        let (view, components) = if hints.plain_script {
            ("game.play.actorView", "")
        } else {
            ("game.play.sdk.actorView", " and minimal read components")
        };
        advice.push(json!({
            "action": "narrow_actor_view",
            "summary": format!("Narrow {view} to required fields"),
            "detail": format!(
                "Host marshaling ({id}) accounts for {:.2} ms/step (avg {:.1} KiB input/call). Declare {view} with compact/projected fields{components}.",
                self_ms,
                bytes_per_call / 1024.0
            ),
        }));
    } else if category == "module" || category == "vm" {
        if let Some(m) = mod_opt {
            let avg_in = if m.invocations > 0 {
                m.input_bytes as f64 / m.invocations as f64
            } else {
                0.0
            };
            let avg_rows = if m.invocations > 0 {
                m.rows as f64 / m.invocations as f64
            } else {
                0.0
            };
            let mod_name = id.strip_prefix("module.").unwrap_or(id);

            if m.host_prepare_ms > m.total_ms * 0.25 || avg_in > 2048.0 || !hints.has_actor_view {
                savings_ratio = savings_ratio.max(0.40);
                advice.push(json!({
                    "action": "narrow_actor_view",
                    "summary": "Narrow sdk.actorView and read component sets",
                    "detail": format!(
                        "Module '{mod_name}' spent {:.2} ms total in hostPrepareMs with {:.1} KiB/call inputBytes. Restrict sdk.actorView to only components the behavior consumes.",
                        m.host_prepare_ms,
                        avg_in / 1024.0
                    ),
                }));
            }
            if hints.unbatched_behaviors.contains(mod_name)
                || (m.invocations >= 16 && avg_rows <= 1.5)
            {
                savings_ratio = savings_ratio.max(0.38);
                advice.push(json!({
                    "action": "switch_to_on_batch",
                    "summary": "Switch behavior to batch: true and implement onBatch",
                    "detail": format!(
                        "Module '{mod_name}' executed {} calls averaging {:.1} rows/call. Batching actors into onBatch amortizes VM entry and marshaling overhead.",
                        m.invocations, avg_rows
                    ),
                }));
            }
            if m.query_visits >= 64 {
                let match_ratio = m.query_matches as f64 / m.query_visits.max(1) as f64;
                savings_ratio = savings_ratio.max((1.0 - match_ratio).clamp(0.30, 0.65));
                advice.push(json!({
                    "action": "trim_query_visits",
                    "summary": "Trim scene/physics query visits with tighter masks, tags, or cadence",
                    "detail": format!(
                        "Module '{mod_name}' scanned {} queryVisits for {} matches ({:.1}% hit rate). Add collision masks, radius/distance bounds, or cache results across ticks.",
                        m.query_visits,
                        m.query_matches,
                        match_ratio * 100.0
                    ),
                }));
            }
            if m.heap_growth_bytes >= 32 * 1024 || m.output_bytes >= 64 * 1024 {
                savings_ratio = savings_ratio.max(0.30);
                advice.push(json!({
                    "action": "reduce_script_allocations",
                    "summary": "Reduce per-tick object allocations and output payload size",
                    "detail": format!(
                        "Module '{mod_name}' grew VM heap by {:.1} KiB and returned {:.1} KiB outputBytes. Return sparse deltas and reuse temporary scratch variables.",
                        m.heap_growth_bytes as f64 / 1024.0,
                        m.output_bytes as f64 / 1024.0
                    ),
                }));
            }
        }
        if advice.is_empty() {
            advice.push(json!({
                "action": "profile_script_hot_loop",
                "summary": "Split hot Psychoscript work with spans or coarser behavior interval",
                "detail": format!(
                    "'{id}' uses {:.2} ms/step exclusively. Wrap hot loops in telemetry spans, raise behavior.interval, or move heavy numeric loops into a plugin.",
                    self_ms
                ),
            }));
        }
    } else if category == "extension" || category == "extension_phase" {
        savings_ratio = 0.32;
        advice.push(json!({
            "action": "optimize_plugin",
            "summary": "Trim the cost of a plugin phase",
            "detail": format!(
                "Plugin stage '{id}' uses {:.2} ms/step. Give the plugin fewer entities, or lower its rate or resolution in its config.",
                self_ms
            ),
        }));
    } else if category == "gpu_pass" {
        match id {
            "gpu.shadowNear" | "gpu.shadowFar" => {
                savings_ratio = 0.40;
                advice.push(json!({
                    "action": "trim_shadow_casters",
                    "summary": "Reduce shadow-mapped lights and shadow caster triangle count",
                    "detail": "Switch secondary lights from shadow:'map' to 'proxy' or 'none', tighten shadow radii, and use coarser shadow LODs.",
                }));
            }
            "gpu.giUpdate" | "gpu.indirect" => {
                savings_ratio = 0.35;
                advice.push(json!({
                    "action": "tune_gi_probes",
                    "summary": "Audit GI cost with gi.cost and lower probe update cadence/scale",
                    "detail": "Run gi.cost to isolate probe update vs integration overhead, verify static proxy geometry, and consider compact profile or lower adaptive resolution scale.",
                }));
            }
            "gpu.forward" => {
                savings_ratio = 0.35;
                advice.push(json!({
                    "action": "reduce_forward_overdraw",
                    "summary": "Attribute forward cost with profile.forward and inspect overdraw/lights",
                    "detail": "Run profile.forward to isolate meshTracing, softShadows, localSoftShadows, sunDetail, ambientOcclusion and lightClusters deltas; check localLightShadowModes and view.diagnose cost buffer for overdraw.",
                }));
            }
            "gpu.atmosphere" | "gpu.volumeLighting" => {
                savings_ratio = 0.38;
                advice.push(json!({
                    "action": "trim_volumetric_atmosphere",
                    "summary": "Reduce volumetric scattering lights and overlapping fog volumes",
                    "detail": "Limit lights with non-zero scattering and simplify intersecting atmosphere volumes.",
                }));
            }
            "gpu.particles" => {
                savings_ratio = 0.40;
                advice.push(json!({
                    "action": "cap_particle_overdraw",
                    "summary": "Audit particle capacity and screen-space overdraw",
                    "detail": "Inspect emitter budgets with particles.inspect and trim capacity, rate, or oversized overlapping billboards.",
                }));
            }
            _ => {
                savings_ratio = 0.30;
                advice.push(json!({
                    "action": "isolate_gpu_pass",
                    "summary": format!("Isolate offending GPU pass '{id}'"),
                    "detail": format!(
                        "Pass '{id}' consumes {:.2} ms/frame (spikeCorrelation {:.2}). Capture pass diagnostics via view.diagnose or test adaptive resolution scale.",
                        self_ms, spike_corr
                    ),
                }));
            }
        }
    } else {
        // CPU simulation stages.
        match id {
            "cpu.perception" => {
                savings_ratio = 0.50;
                let profs = if hints.npc_unstaggered_profiles.is_empty() {
                    "NPC profiles".to_string()
                } else {
                    format!("profiles [{}]", hints.npc_unstaggered_profiles.join(", "))
                };
                advice.push(json!({
                    "action": "stagger_npc_cadence",
                    "summary": "Stagger senseEvery and decideEvery intervals on NPC profiles",
                    "detail": format!(
                        "cpu.perception consumes {:.2} ms/tick (spikeCorrelation {:.2}). Set stagger: true and increase senseEvery/decideEvery on {profs} to spread sight/hearing raycasts across ticks.",
                        self_ms, spike_corr
                    ),
                }));
            }
            "cpu.queries" => {
                savings_ratio = 0.45;
                advice.push(json!({
                    "action": "trim_query_visits",
                    "summary": "Trim physics and scene query visits per tick",
                    "detail": format!(
                        "cpu.queries consumes {:.2} ms/tick. Tighten query distance, add layer/mask filters, disable sensor hits when unused, and cap result limit.",
                        self_ms
                    ),
                }));
            }
            "cpu.physics" => {
                savings_ratio = 0.35;
                advice.push(json!({
                    "action": "simplify_physics_colliders",
                    "summary": "Simplify Body collision shapes and tighten collision masks",
                    "detail": format!(
                        "cpu.physics consumes {:.2} ms/tick. Prefer primitive/convex shapes over dense triangle meshes, separate non-interacting layers via mask, and sleep/disable distant bodies.",
                        self_ms
                    ),
                }));
            }
            "cpu.navigation" => {
                savings_ratio = 0.42;
                advice.push(json!({
                    "action": "tune_navigation_budget",
                    "summary": "Cache route tickets and reduce per-tick navigation expansions/rebakes",
                    "detail": format!(
                        "cpu.navigation consumes {:.2} ms/tick (cell={}m). Reuse route tickets via navigation.check, lower expansionsPerTick/rebakePerTick, and limit avoidance neighbor count.",
                        self_ms,
                        hints.nav_cell.map_or("default".into(), |c| format!("{c:.2}"))
                    ),
                }));
            }
            "cpu.locomotion" => {
                savings_ratio = 0.30;
                advice.push(json!({
                    "action": "simplify_locomotion_ik",
                    "summary": "Reduce animation graph transitions and off-screen IK/foot-planting",
                    "detail": "Simplify active blend trees or disable locomotion IK on distant actors.",
                }));
            }
            "cpu.script" => {
                savings_ratio = 0.35;
                advice.push(json!({
                    "action": "optimize_gameplay_script",
                    "summary": "Narrow sdk.actorView, batch behaviors with onBatch, or split hot spans",
                    "detail": format!(
                        "cpu.script consumes {:.2} ms/tick. Inspect child module breakdowns for hostPrepareMs, VM execution, queryVisits, and heapGrowthBytes.",
                        self_ms
                    ),
                }));
            }
            _ => {
                savings_ratio = 0.25;
                advice.push(json!({
                    "action": "inspect_stage",
                    "summary": format!("Inspect '{id}' spike ticks with run.profile or runtime.window"),
                    "detail": format!(
                        "Stage '{id}' uses {:.2} ms/step (spikeCorrelation {:.2}). Capture a centered window around the peak tick/frame to isolate contributing actors.",
                        self_ms, spike_corr
                    ),
                }));
            }
        }
    }

    let est = (self_ms * savings_ratio).min(self_ms).max(0.0);
    (est, advice)
}

pub(super) struct TriageAnalysis {
    pub report: Value,
    pub overall_mean_ms: f64,
    pub overall_p95_ms: f64,
    pub items: BTreeMap<String, Candidate>,
}

pub(super) fn analyze(snap: &ProfileSnapshot, budget_override: Option<f64>, top: usize) -> TriageAnalysis {
    let budget_ms = budget_override
        .filter(|b| b.is_finite() && *b > 0.0)
        .unwrap_or(snap.default_budget_ms.max(0.001));

    // Overall distribution across steps/frames.
    let overall_vals: Vec<f64> = snap.overall_by_step.values().copied().collect();
    let overall_stats = if !overall_vals.is_empty() {
        AggStats::from_samples(&overall_vals)
    } else if let Some(agg) = snap
        .aggregate_stats
        .get("frame.interval")
        .or_else(|| snap.aggregate_stats.get("cpu.tick"))
        .or_else(|| snap.aggregate_stats.get("gpu.total"))
    {
        *agg
    } else {
        // Derive from sum of CPU stages / GPU passes if no root series exists.
        let sum_mean: f64 = snap
            .cpu_stages
            .values()
            .map(|m| AggStats::from_samples(&m.values().copied().collect::<Vec<_>>()).mean)
            .sum::<f64>()
            .max(
                snap.gpu_passes
                    .values()
                    .map(|m| AggStats::from_samples(&m.values().copied().collect::<Vec<_>>()).mean)
                    .sum::<f64>(),
            );
        AggStats {
            count: 1,
            mean: sum_mean,
            p50: sum_mean,
            p95: sum_mean,
            max: sum_mean,
        }
    };

    // Identify spike steps: steps above max(p95, mean + 1.5*stddev) or above budget_ms.
    let variance = if overall_vals.len() >= 2 {
        overall_vals
            .iter()
            .map(|v| (v - overall_stats.mean).powi(2))
            .sum::<f64>()
            / overall_vals.len() as f64
    } else {
        0.0
    };
    let spike_threshold = overall_stats
        .p95
        .max(overall_stats.mean + 1.5 * variance.sqrt())
        .min(overall_stats.max);
    let spike_steps: Vec<(u64, f64)> = snap
        .overall_by_step
        .iter()
        .filter(|&(_, &ms)| ms >= spike_threshold && ms > overall_stats.p50 * 1.05)
        .map(|(&step, &ms)| (step, ms))
        .collect();

    let correlate = |series: &BTreeMap<u64, f64>, stats: AggStats| -> (f64, f64) {
        if !snap.overall_by_step.is_empty() && series.len() >= 2 {
            let mut xs = Vec::with_capacity(snap.overall_by_step.len());
            let mut ys = Vec::with_capacity(snap.overall_by_step.len());
            for (&step, &y) in &snap.overall_by_step {
                xs.push(series.get(&step).copied().unwrap_or(0.0));
                ys.push(y);
            }
            let r = pearson_correlation(&xs, &ys);
            let mut excess_y = 0.0;
            let mut excess_x = 0.0;
            for &(step, y) in &spike_steps {
                let dy = (y - overall_stats.p50).max(0.0);
                let dx = (series.get(&step).copied().unwrap_or(0.0) - stats.p50).max(0.0);
                excess_y += dy;
                excess_x += dx;
            }
            let share = if excess_y > 1e-9 {
                ((excess_x / excess_y) * 100.0).clamp(0.0, 100.0)
            } else {
                0.0
            };
            (r, share)
        } else {
            let tail_y = (overall_stats.p95 - overall_stats.p50).max(1e-6);
            let tail_x = (stats.p95 - stats.p50).max(0.0);
            let ratio = (tail_x / tail_y).clamp(0.0, 1.0);
            (ratio, ratio * 100.0)
        }
    };

    let mut candidates: BTreeMap<String, Candidate> = BTreeMap::new();
    let mut flamegraph: Vec<Value> = Vec::new();
    let step_count = snap.overall_by_step.len().max(1) as f64;

    // 1. Build Psychoscript module nodes (children of `cpu.script`).
    let mut script_children = Vec::new();
    let mut modules_mean_sum = 0.0f64;

    for (mod_name, m) in &snap.modules {
        let inv = m.invocations.max(1) as f64;
        let mod_stats = if !m.by_step.is_empty() {
            AggStats::from_samples(&m.by_step.values().copied().collect::<Vec<_>>())
        } else if !m.samples.is_empty() {
            AggStats::from_samples(&m.samples)
        } else {
            let per_step = m.total_ms / step_count;
            AggStats {
                count: m.invocations as usize,
                mean: per_step,
                p50: per_step,
                p95: per_step,
                max: per_step,
            }
        };
        let host_per_step = m.host_prepare_ms / step_count;
        let vm_total_per_step: f64 = m.vm_phases.values().sum::<f64>() / step_count;
        let mut span_nodes = Vec::new();
        let mut span_mean_sum = 0.0;
        for (sp_name, sp) in &m.spans {
            let sp_stats = if !sp.by_step.is_empty() {
                AggStats::from_samples(&sp.by_step.values().copied().collect::<Vec<_>>())
            } else {
                AggStats::from_samples(&sp.samples)
            };
            let sp_self = if sp.total_ms > 0.0 {
                sp_stats.mean * (sp.self_ms / sp.total_ms).clamp(0.0, 1.0)
            } else {
                sp_stats.mean
            };
            span_mean_sum += sp_stats.mean;
            let (corr, share) = correlate(&sp.by_step, sp_stats);
            let span_id = format!("span.{mod_name}.{sp_name}");
            let (est, rem) = build_remediation(&span_id, "vm", sp_self, corr, Some(m), &snap.hints);
            candidates.insert(
                span_id.clone(),
                Candidate {
                    id: span_id.clone(),
                    category: "span",
                    self_ms: sp_self,
                    total_ms: sp_stats.mean,
                    p50_ms: sp_stats.p50,
                    p95_ms: sp_stats.p95,
                    max_ms: sp_stats.max,
                    samples: sp_stats.count,
                    spike_correlation: corr,
                    spike_share_pct: share,
                    estimated_savings_ms: est,
                    evidence: json!({"module": mod_name, "samples": sp_stats.count}),
                    remediation: rem,
                },
            );
            flamegraph.push(json!({
                "stack": format!("frame;cpu.tick;cpu.script;module.{mod_name};{span_id}"),
                "category": "span",
                "selfMs": round3(sp_self),
                "totalMs": round3(sp_stats.mean),
                "p95Ms": round3(sp_stats.p95),
                "samples": sp_stats.count,
            }));
            span_nodes.push(json!({
                "name": span_id,
                "category": "span",
                "totalMs": round3(sp_stats.mean),
                "selfMs": round3(sp_self),
                "p50Ms": round3(sp_stats.p50),
                "p95Ms": round3(sp_stats.p95),
                "maxMs": round3(sp_stats.max),
                "shareOfBudget": round3(sp_stats.mean / budget_ms * 100.0),
                "samples": sp_stats.count,
                "children": [],
            }));
        }

        let mut mod_children = Vec::new();
        if host_per_step > 1e-6 {
            let host_id = format!("host.{mod_name}");
            let (corr, share) = correlate(&m.by_step, mod_stats);
            let (est, rem) = build_remediation(&host_id, "marshaling", host_per_step, corr, Some(m), &snap.hints);
            candidates.insert(
                host_id.clone(),
                Candidate {
                    id: host_id.clone(),
                    category: "marshaling",
                    self_ms: host_per_step,
                    total_ms: host_per_step,
                    p50_ms: host_per_step,
                    p95_ms: host_per_step,
                    max_ms: host_per_step,
                    samples: m.invocations as usize,
                    spike_correlation: corr,
                    spike_share_pct: share,
                    estimated_savings_ms: est,
                    evidence: json!({
                        "module": mod_name,
                        "hostPrepareMs": round3(m.host_prepare_ms),
                        "inputBytes": m.input_bytes,
                        "outputBytes": m.output_bytes,
                        "avgInputBytes": (m.input_bytes as f64 / inv).round() as u64,
                    }),
                    remediation: rem,
                },
            );
            flamegraph.push(json!({
                "stack": format!("frame;cpu.tick;cpu.script;module.{mod_name};host.prepare"),
                "category": "marshaling",
                "selfMs": round3(host_per_step),
                "totalMs": round3(host_per_step),
                "p95Ms": round3(host_per_step),
                "samples": m.invocations,
            }));
            mod_children.push(json!({
                "name": "host.prepare",
                "category": "marshaling",
                "totalMs": round3(host_per_step),
                "selfMs": round3(host_per_step),
                "shareOfBudget": round3(host_per_step / budget_ms * 100.0),
                "samples": m.invocations,
                "children": [],
            }));
        }
        for (phase, total_phase_ms) in &m.vm_phases {
            let phase_per_step = *total_phase_ms / step_count;
            if phase_per_step > 1e-6 {
                mod_children.push(json!({
                    "name": format!("vm.{phase}"),
                    "category": "vm",
                    "totalMs": round3(phase_per_step),
                    "selfMs": round3(phase_per_step),
                    "shareOfBudget": round3(phase_per_step / budget_ms * 100.0),
                    "samples": m.invocations,
                    "children": [],
                }));
            }
        }
        mod_children.extend(span_nodes);

        // Module total includes host marshaling + script execution.
        let mod_total_per_step = (mod_stats.mean + host_per_step).max(mod_stats.mean);
        let mod_self_per_step = (mod_stats.mean - span_mean_sum).max(0.0);
        modules_mean_sum += mod_total_per_step;

        let mod_id = format!("module.{mod_name}");
        let (corr, share) = correlate(&m.by_step, mod_stats);
        let (est, rem) = build_remediation(&mod_id, "module", mod_self_per_step, corr, Some(m), &snap.hints);
        let mod_evidence = json!({
            "invocations": m.invocations,
            "rows": m.rows,
            "hostPrepareMs": round3(m.host_prepare_ms),
            "vmMs": round3(vm_total_per_step * step_count),
            "inputBytes": m.input_bytes,
            "outputBytes": m.output_bytes,
            "queryVisits": m.query_visits,
            "queryMatches": m.query_matches,
            "heapGrowthBytes": m.heap_growth_bytes,
            // Profiles from before the count have none, which is not the same as zero.
            "instructions": (m.instructions > 0).then_some(m.instructions),
            "commands": m.commands,
            "rejected": m.rejected,
        });
        candidates.insert(
            mod_id.clone(),
            Candidate {
                id: mod_id.clone(),
                category: "module",
                self_ms: mod_self_per_step,
                total_ms: mod_total_per_step,
                p50_ms: mod_stats.p50,
                p95_ms: mod_stats.p95,
                max_ms: mod_stats.max,
                samples: mod_stats.count.max(m.invocations as usize),
                spike_correlation: corr,
                spike_share_pct: share,
                estimated_savings_ms: est,
                evidence: mod_evidence.clone(),
                remediation: rem,
            },
        );
        flamegraph.push(json!({
            "stack": format!("frame;cpu.tick;cpu.script;{mod_id}"),
            "category": "module",
            "selfMs": round3(mod_self_per_step),
            "totalMs": round3(mod_total_per_step),
            "p95Ms": round3(mod_stats.p95),
            "samples": mod_stats.count.max(m.invocations as usize),
        }));
        script_children.push(json!({
            "name": mod_id,
            "category": "module",
            "totalMs": round3(mod_total_per_step),
            "selfMs": round3(mod_self_per_step),
            "p50Ms": round3(mod_stats.p50),
            "p95Ms": round3(mod_stats.p95),
            "maxMs": round3(mod_stats.max),
            "shareOfBudget": round3(mod_total_per_step / budget_ms * 100.0),
            "samples": mod_stats.count.max(m.invocations as usize),
            "costs": mod_evidence,
            "children": mod_children,
        }));
    }

    // 2. Build CPU stage call-tree nodes.
    let mut cpu_stage_names: BTreeSet<String> = snap.cpu_stages.keys().cloned().collect();
    for k in snap.aggregate_stats.keys() {
        if k.starts_with("cpu.") && k != "cpu.tick" && k != "cpu.worker" {
            cpu_stage_names.insert(k.clone());
        }
    }
    if !script_children.is_empty() {
        cpu_stage_names.insert("cpu.script".to_string());
    }

    let mut cpu_children = Vec::new();
    let mut cpu_child_sum = 0.0f64;
    for stage in &cpu_stage_names {
        if stage == "cpu.tick" || stage == "cpu.worker" {
            continue;
        }
        let series = snap.cpu_stages.get(stage);
        let stats = if let Some(map) = series {
            if !map.is_empty() {
                AggStats::from_samples(&map.values().copied().collect::<Vec<_>>())
            } else {
                snap.aggregate_stats.get(stage).copied().unwrap_or_default()
            }
        } else {
            snap.aggregate_stats.get(stage).copied().unwrap_or_default()
        };
        let total = if stage == "cpu.script" {
            stats.mean.max(modules_mean_sum)
        } else {
            stats.mean
        };
        let children = if stage == "cpu.script" {
            script_children.clone()
        } else {
            vec![]
        };
        let self_ms = if stage == "cpu.script" && !script_children.is_empty() {
            (total - modules_mean_sum).max(0.0)
        } else {
            total
        };
        cpu_child_sum += total;
        let empty = BTreeMap::new();
        let (corr, share) = correlate(series.unwrap_or(&empty), stats);
        let (est, rem) = build_remediation(stage, "cpu", self_ms, corr, None, &snap.hints);

        // Include cpu.script as a bottleneck if it has unattributed self time or no module children.
        if self_ms > 1e-6 || (stage != "cpu.script" && total > 1e-6) {
            candidates.insert(
                stage.clone(),
                Candidate {
                    id: stage.clone(),
                    category: "cpu",
                    self_ms,
                    total_ms: total,
                    p50_ms: stats.p50,
                    p95_ms: stats.p95,
                    max_ms: stats.max,
                    samples: stats.count,
                    spike_correlation: corr,
                    spike_share_pct: share,
                    estimated_savings_ms: est,
                    evidence: json!({"samples": stats.count, "meanMs": round3(total)}),
                    remediation: rem,
                },
            );
            flamegraph.push(json!({
                "stack": format!("frame;cpu.tick;{stage}"),
                "category": "cpu",
                "selfMs": round3(self_ms),
                "totalMs": round3(total),
                "p95Ms": round3(stats.p95),
                "samples": stats.count,
            }));
        }

        cpu_children.push(json!({
            "name": stage,
            "category": if stage == "cpu.script" { "script" } else { "cpu" },
            "totalMs": round3(total),
            "selfMs": round3(self_ms),
            "p50Ms": round3(stats.p50),
            "p95Ms": round3(stats.p95),
            "maxMs": round3(stats.max),
            "shareOfBudget": round3(total / budget_ms * 100.0),
            "samples": stats.count,
            "children": children,
        }));
    }

    // 3. Build Wasm extension nodes.
    let mut ext_nodes = Vec::new();
    let mut ext_total_mean = 0.0f64;
    for (ext_name, ext) in &snap.extensions {
        let ext_stats = if !ext.by_step.is_empty() {
            AggStats::from_samples(&ext.by_step.values().copied().collect::<Vec<_>>())
        } else {
            AggStats::from_samples(&ext.samples)
        };
        let mut phase_nodes = Vec::new();
        let mut phase_sum = 0.0;
        for (phase, vals) in &ext.phases {
            let ps = AggStats::from_samples(vals);
            phase_sum += ps.mean;
            let pid = format!("extension.{ext_name}.{phase}");
            let (corr, share) = correlate(&ext.by_step, ps);
            let (est, rem) = build_remediation(&pid, "extension_phase", ps.mean, corr, None, &snap.hints);
            candidates.insert(
                pid.clone(),
                Candidate {
                    id: pid.clone(),
                    category: "extension_phase",
                    self_ms: ps.mean,
                    total_ms: ps.mean,
                    p50_ms: ps.p50,
                    p95_ms: ps.p95,
                    max_ms: ps.max,
                    samples: ps.count,
                    spike_correlation: corr,
                    spike_share_pct: share,
                    estimated_savings_ms: est,
                    evidence: json!({"extension": ext_name, "phase": phase, "samples": ps.count}),
                    remediation: rem,
                },
            );
            flamegraph.push(json!({
                "stack": format!("frame;extensions;extension.{ext_name};{pid}"),
                "category": "extension_phase",
                "selfMs": round3(ps.mean),
                "totalMs": round3(ps.mean),
                "p95Ms": round3(ps.p95),
                "samples": ps.count,
            }));
            phase_nodes.push(json!({
                "name": pid,
                "category": "extension_phase",
                "totalMs": round3(ps.mean),
                "selfMs": round3(ps.mean),
                "p50Ms": round3(ps.p50),
                "p95Ms": round3(ps.p95),
                "maxMs": round3(ps.max),
                "shareOfBudget": round3(ps.mean / budget_ms * 100.0),
                "samples": ps.count,
                "children": [],
            }));
        }
        let ext_self = if phase_nodes.is_empty() {
            ext_stats.mean
        } else {
            (ext_stats.mean - phase_sum).max(0.0)
        };
        ext_total_mean += ext_stats.mean;
        let eid = format!("extension.{ext_name}");
        if phase_nodes.is_empty() || ext_self > 1e-6 {
            let (corr, share) = correlate(&ext.by_step, ext_stats);
            let (est, rem) = build_remediation(&eid, "extension", ext_self, corr, None, &snap.hints);
            candidates.insert(
                eid.clone(),
                Candidate {
                    id: eid.clone(),
                    category: "extension",
                    self_ms: ext_self,
                    total_ms: ext_stats.mean,
                    p50_ms: ext_stats.p50,
                    p95_ms: ext_stats.p95,
                    max_ms: ext_stats.max,
                    samples: ext_stats.count,
                    spike_correlation: corr,
                    spike_share_pct: share,
                    estimated_savings_ms: est,
                    evidence: json!({"extension": ext_name, "samples": ext_stats.count}),
                    remediation: rem,
                },
            );
        }
        ext_nodes.push(json!({
            "name": eid,
            "category": "extension",
            "totalMs": round3(ext_stats.mean),
            "selfMs": round3(ext_self),
            "p50Ms": round3(ext_stats.p50),
            "p95Ms": round3(ext_stats.p95),
            "maxMs": round3(ext_stats.max),
            "shareOfBudget": round3(ext_stats.mean / budget_ms * 100.0),
            "samples": ext_stats.count,
            "children": phase_nodes,
        }));
    }

    // 4. Build GPU pass nodes (when browser evidence provides GPU timings).
    let mut gpu_pass_names: BTreeSet<String> = snap.gpu_passes.keys().cloned().collect();
    for k in snap.aggregate_stats.keys() {
        if k.starts_with("gpu.") && k != "gpu.total" {
            gpu_pass_names.insert(k.clone());
        }
    }
    let gpu_total_stats = if !snap.gpu_total_by_step.is_empty() {
        Some(AggStats::from_samples(&snap.gpu_total_by_step.values().copied().collect::<Vec<_>>()))
    } else {
        snap.aggregate_stats.get("gpu.total").copied()
    };
    let mut gpu_pass_rows = Vec::new();
    let mut gpu_pass_sum = 0.0f64;
    for pass in &gpu_pass_names {
        let series = snap.gpu_passes.get(pass);
        let stats = if let Some(map) = series {
            if !map.is_empty() {
                AggStats::from_samples(&map.values().copied().collect::<Vec<_>>())
            } else {
                snap.aggregate_stats.get(pass).copied().unwrap_or_default()
            }
        } else {
            snap.aggregate_stats.get(pass).copied().unwrap_or_default()
        };
        if stats.mean <= 0.0 && stats.max <= 0.0 {
            continue;
        }
        gpu_pass_sum += stats.mean;
        gpu_pass_rows.push((pass.clone(), series, stats));
    }
    let gpu_frame_mean = gpu_total_stats.map(|s| s.mean).unwrap_or(gpu_pass_sum);
    let gpu_overlap_ratio = if gpu_frame_mean > 0.0 {
        gpu_pass_sum / gpu_frame_mean
    } else {
        0.0
    };
    let gpu_overlapped = gpu_overlap_ratio > 1.15;
    let mut gpu_children = Vec::new();
    for (pass, series, stats) in gpu_pass_rows {
        let empty = BTreeMap::new();
        let (corr, share) = correlate(series.unwrap_or(&empty), stats);
        let (est, rem) = build_remediation(&pass, "gpu_pass", stats.mean, corr, None, &snap.hints);
        let norm_share = if gpu_pass_sum > 0.0 {
            stats.mean / gpu_pass_sum
        } else {
            0.0
        };
        let norm_ms = gpu_frame_mean * norm_share;
        let mut evidence = if gpu_overlapped {
            json!({
                "samples": stats.count,
                "overlapped": true,
                "overlapRatio": round3(gpu_overlap_ratio),
                "normalizedShare": round4(norm_share),
                "nonOverlappingMs": round3(norm_ms),
                "overlapNote": "Pass sums exceed total GPU frame time (device overlap). Use nonOverlappingMs or profile.forward for attribution."
            })
        } else {
            json!({
                "samples": stats.count,
                "overlapped": false,
                "normalizedShare": round4(norm_share),
                "nonOverlappingMs": round3(norm_ms),
                "overlapNote": "GPU passes may overlap on device"
            })
        };
        let mut rem = rem;
        if let Some(cascade_name) = match pass.as_str() {
            "gpu.shadowNear" => Some("near"),
            "gpu.shadowFar" => Some("far"),
            _ => None,
        } && let Some(attr) = &snap.shadow_attribution
            && let Some(cascade) = attr["cascades"]
                .as_array()
                .and_then(|list| list.iter().find(|c| c["name"] == cascade_name))
        {
            let top_rows: Vec<Value> = cascade["rows"]
                .as_array()
                .into_iter()
                .flatten()
                .take(3)
                .map(|r| {
                    json!({
                        "rowId": r["rowId"],
                        "source": r["source"],
                        "asset": r["asset"],
                        "lod": r["lod"],
                        "bucket": r["bucket"],
                        "instanceCount": r["instanceCount"],
                        "submittedTriangles": r["submittedTriangles"],
                        "cascadeShare": r["cascadeShare"],
                        "reasons": r["reasons"],
                    })
                })
                .collect();
            evidence["shadowAttribution"] = json!({
                "cascade": cascade_name,
                "action": cascade["action"],
                "refreshReasons": cascade["refreshReasons"],
                "submittedTriangles": cascade["submittedTriangles"],
                "staticTriangles": cascade["staticTriangles"],
                "dynamicTriangles": cascade["dynamicTriangles"],
                "reconciles": attr["reconciliation"]["reconciles"],
                "metricNote": "Submitted shadow geometry counts only; whole-pass gpuMs does not attribute GPU time per object.",
                "topCasters": top_rows,
            });
            if let Some(first) = top_rows.first() {
                let asset = first["asset"].as_str().unwrap_or("unknown");
                let lod = first["lod"].as_str().unwrap_or("unknown");
                let bucket = first["bucket"].as_str().unwrap_or("unknown");
                let tris = first["submittedTriangles"].as_u64().unwrap_or(0);
                let reasons_str = cascade["refreshReasons"]
                    .as_array()
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_else(|| "unknown".into());
                if let Some(item) = rem.first_mut() {
                    item["detail"] = json!(format!(
                        "Top submitted caster in '{cascade_name}' cascade ({reasons_str}): '{asset}' ({lod}, {bucket}, {tris} submitted triangles; geometry count, not per-object GPU time). Inspect with view.diagnose overlays:['shadowCasters'] or Studio Sun cache."
                    ));
                }
            }
        }
        candidates.insert(
            pass.clone(),
            Candidate {
                id: pass.clone(),
                category: "gpu_pass",
                self_ms: stats.mean,
                total_ms: stats.mean,
                p50_ms: stats.p50,
                p95_ms: stats.p95,
                max_ms: stats.max,
                samples: stats.count,
                spike_correlation: corr,
                spike_share_pct: share,
                estimated_savings_ms: est,
                evidence,
                remediation: rem,
            },
        );
        flamegraph.push(json!({
            "stack": format!("frame;gpu.frame;{pass}"),
            "category": "gpu_pass",
            "selfMs": round3(stats.mean),
            "totalMs": round3(stats.mean),
            "p95Ms": round3(stats.p95),
            "samples": stats.count,
        }));
        gpu_children.push(json!({
            "name": pass,
            "category": "gpu_pass",
            "totalMs": round3(stats.mean),
            "selfMs": round3(stats.mean),
            "p50Ms": round3(stats.p50),
            "p95Ms": round3(stats.p95),
            "maxMs": round3(stats.max),
            "normalizedShare": round4(norm_share),
            "nonOverlappingMs": round3(norm_ms),
            "shareOfBudget": round3(stats.mean / budget_ms * 100.0),
            "samples": stats.count,
            "children": [],
        }));
    }

    // Assemble top-level call tree.
    let mut root_children = Vec::new();
    let cpu_total = snap
        .cpu_stages
        .get("cpu.tick")
        .map(|m| AggStats::from_samples(&m.values().copied().collect::<Vec<_>>()).mean)
        .or_else(|| snap.aggregate_stats.get("cpu.tick").map(|s| s.mean))
        .unwrap_or(if snap.source_kind == "run" {
            overall_stats.mean.max(cpu_child_sum)
        } else {
            cpu_child_sum
        });
    let cpu_self = (cpu_total - cpu_child_sum).max(0.0);
    if !cpu_children.is_empty() || cpu_total > 0.0 {
        root_children.push(json!({
            "name": "cpu.tick",
            "category": "cpu",
            "totalMs": round3(cpu_total),
            "selfMs": round3(cpu_self),
            "shareOfBudget": round3(cpu_total / budget_ms * 100.0),
            "samples": overall_stats.count,
            "children": cpu_children,
        }));
    }
    if !ext_nodes.is_empty() {
        root_children.push(json!({
            "name": "extensions",
            "category": "extension",
            "totalMs": round3(ext_total_mean),
            "selfMs": 0.0,
            "shareOfBudget": round3(ext_total_mean / budget_ms * 100.0),
            "children": ext_nodes,
        }));
    }
    let mut gpu_overlap_summary = None;
    if !gpu_children.is_empty() || gpu_total_stats.is_some() {
        let gpu_stats = gpu_total_stats.unwrap_or(AggStats {
            count: 1,
            mean: gpu_pass_sum,
            p50: gpu_pass_sum,
            p95: gpu_pass_sum,
            max: gpu_pass_sum,
        });
        let gpu_self = (gpu_stats.mean - gpu_pass_sum).max(0.0);
        if !gpu_children.is_empty() {
            gpu_overlap_summary = Some(json!({
                "totalMs": round3(gpu_stats.mean),
                "passSumMs": round3(gpu_pass_sum),
                "overlapRatio": round3(gpu_overlap_ratio),
                "overlapped": gpu_overlapped,
            }));
        }
        root_children.push(json!({
            "name": "gpu.frame",
            "category": "gpu",
            "totalMs": round3(gpu_stats.mean),
            "selfMs": round3(gpu_self),
            "passSumMs": round3(gpu_pass_sum),
            "overlapRatio": round3(gpu_overlap_ratio),
            "overlapped": gpu_overlapped,
            "p50Ms": round3(gpu_stats.p50),
            "p95Ms": round3(gpu_stats.p95),
            "maxMs": round3(gpu_stats.max),
            "shareOfBudget": round3(gpu_stats.mean / budget_ms * 100.0),
            "samples": gpu_stats.count,
            "children": gpu_children,
        }));
    }

    let root_name = if snap.source_kind == "run" { "tick" } else { "frame" };
    let call_tree = json!({
        "name": root_name,
        "category": "root",
        "totalMs": round3(overall_stats.mean),
        "selfMs": round3((overall_stats.mean - cpu_total).max(0.0)),
        "p50Ms": round3(overall_stats.p50),
        "p95Ms": round3(overall_stats.p95),
        "maxMs": round3(overall_stats.max),
        "budgetMs": round3(budget_ms),
        "shareOfBudget": round3(overall_stats.mean / budget_ms * 100.0),
        "samples": overall_stats.count,
        "children": root_children,
    });

    // Rank bottlenecks deterministically by weighted impact score.
    let mut ranked: Vec<&Candidate> = candidates.values().filter(|c| c.self_ms > 1e-6).collect();
    let score = |c: &Candidate| {
        let tail_boost = if c.p95_ms > c.self_ms {
            0.25 * (c.p95_ms - c.self_ms)
        } else {
            0.0
        };
        (c.self_ms + tail_boost) * (1.0 + 0.5 * c.spike_correlation.max(0.0))
    };
    ranked.sort_by(|a, b| {
        score(b)
            .total_cmp(&score(a))
            .then_with(|| b.self_ms.total_cmp(&a.self_ms))
            .then_with(|| a.id.cmp(&b.id))
    });
    ranked.truncate(top);

    let bottlenecks: Vec<Value> = ranked
        .iter()
        .enumerate()
        .map(|(i, c)| {
            json!({
                "rank": i + 1,
                "id": c.id,
                "category": c.category,
                "selfMs": round3(c.self_ms),
                "totalMs": round3(c.total_ms),
                "p50Ms": round3(c.p50_ms),
                "p95Ms": round3(c.p95_ms),
                "maxMs": round3(c.max_ms),
                "budgetPct": round3(c.self_ms / budget_ms * 100.0),
                "spikeCorrelation": round4(c.spike_correlation),
                "spikeSharePct": round3(c.spike_share_pct),
                "estimatedSavingsMs": round3(c.estimated_savings_ms),
                "samples": c.samples,
                "evidence": c.evidence,
                "remediation": c.remediation,
            })
        })
        .collect();

    // Top spike events with root-cause attribution.
    let mut top_spikes = spike_steps.clone();
    top_spikes.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    top_spikes.truncate(8);
    let spikes_json: Vec<Value> = top_spikes
        .into_iter()
        .map(|(step, total_ms)| {
            let mut top_name = "unknown".to_string();
            let mut top_val = 0.0f64;
            for (k, m) in &snap.cpu_stages {
                if k == "cpu.tick" || k == "cpu.worker" {
                    continue;
                }
                let v = m.get(&step).copied().unwrap_or(0.0);
                if v > top_val {
                    top_val = v;
                    top_name = k.clone();
                }
            }
            for (k, m) in &snap.modules {
                let v = m.by_step.get(&step).copied().unwrap_or(0.0);
                if v > top_val {
                    top_val = v;
                    top_name = format!("module.{k}");
                }
            }
            for (k, m) in &snap.gpu_passes {
                let v = m.get(&step).copied().unwrap_or(0.0);
                if v > top_val {
                    top_val = v;
                    top_name = k.clone();
                }
            }
            json!({
                "unit": snap.step_unit,
                "index": step,
                "totalMs": round3(total_ms),
                "excessMs": round3((total_ms - overall_stats.p50).max(0.0)),
                "topContributor": top_name,
                "contributorMs": round3(top_val),
            })
        })
        .collect();

    let total_est_savings: f64 = ranked
        .iter()
        .take(3)
        .map(|c| c.estimated_savings_ms)
        .sum::<f64>()
        .min(overall_stats.mean);

    let budget_status = if overall_stats.p95 > budget_ms {
        "over_budget"
    } else if overall_stats.mean > budget_ms * 0.8 {
        "near_budget"
    } else {
        "within_budget"
    };

    let report = json!({
        "target": {
            "id": snap.id,
            "kind": snap.source_kind,
            "revision": snap.revision,
            "build": snap.build,
        },
        "budgetMs": round3(budget_ms),
        "status": budget_status,
        "summary": {
            "samples": overall_stats.count,
            "meanMs": round3(overall_stats.mean),
            "p50Ms": round3(overall_stats.p50),
            "p95Ms": round3(overall_stats.p95),
            "maxMs": round3(overall_stats.max),
            "budgetPct": round3(overall_stats.mean / budget_ms * 100.0),
            "p95BudgetPct": round3(overall_stats.p95 / budget_ms * 100.0),
            "spikeCount": spike_steps.len(),
            "estimatedTop3SavingsMs": round3(total_est_savings),
            "gpuOverlap": gpu_overlap_summary,
        },
        "callTree": call_tree,
        "flamegraph": flamegraph,
        "bottlenecks": bottlenecks,
        "spikes": spikes_json,
        "fault": snap.fault,
    });

    TriageAnalysis {
        report,
        overall_mean_ms: overall_stats.mean,
        overall_p95_ms: overall_stats.p95,
        items: candidates,
    }
}

pub(super) fn diff_analyses(
    base_snap: &ProfileSnapshot,
    base: &TriageAnalysis,
    target_snap: &ProfileSnapshot,
    target: &TriageAnalysis,
) -> Value {
    let overall_delta_ms = target.overall_mean_ms - base.overall_mean_ms;
    let overall_delta_pct = if base.overall_mean_ms > 1e-6 {
        (overall_delta_ms / base.overall_mean_ms) * 100.0
    } else if target.overall_mean_ms > 1e-6 {
        100.0
    } else {
        0.0
    };
    let p95_delta_ms = target.overall_p95_ms - base.overall_p95_ms;

    let keys: BTreeSet<&String> = base.items.keys().chain(target.items.keys()).collect();
    let mut regressions = Vec::new();
    let mut improvements = Vec::new();
    let mut unchanged = 0usize;

    for key in keys {
        let b = base.items.get(key);
        let t = target.items.get(key);
        let b_ms = b.map_or(0.0, |c| c.self_ms);
        let t_ms = t.map_or(0.0, |c| c.self_ms);
        let delta_ms = t_ms - b_ms;
        let delta_pct = if b_ms > 1e-6 {
            (delta_ms / b_ms) * 100.0
        } else if t_ms > 1e-6 {
            100.0
        } else {
            0.0
        };
        let b_p95 = b.map_or(0.0, |c| c.p95_ms);
        let t_p95 = t.map_or(0.0, |c| c.p95_ms);
        let category = t.or(b).map_or("unknown", |c| c.category);

        // Compute numeric evidence deltas (inputBytes, queryVisits, heapGrowthBytes, etc.).
        let mut metric_deltas = serde_json::Map::new();
        for field in ["inputBytes", "outputBytes", "queryVisits", "heapGrowthBytes", "instructions", "hostPrepareMs"] {
            let bv = b.and_then(|c| c.evidence[field].as_f64());
            let tv = t.and_then(|c| c.evidence[field].as_f64());
            if let (Some(x), Some(y)) = (bv, tv) {
                if (y - x).abs() > 1e-6 {
                    metric_deltas.insert(field.into(), json!(round3(y - x)));
                }
            }
        }

        let row = json!({
            "id": key,
            "category": category,
            "baselineMs": round3(b_ms),
            "targetMs": round3(t_ms),
            "deltaMs": round3(delta_ms),
            "deltaPct": round3(delta_pct),
            "p95DeltaMs": round3(t_p95 - b_p95),
            "metricDeltas": metric_deltas,
            "remediation": t.map(|c| &c.remediation),
        });

        let significant = delta_ms.abs() >= 0.05 || (b_ms > 1e-6 && delta_pct.abs() >= 5.0);
        if !significant {
            unchanged += 1;
        } else if delta_ms > 0.0 {
            regressions.push((delta_ms, row));
        } else {
            improvements.push((delta_ms, row));
        }
    }

    regressions.sort_by(|a, b| b.0.total_cmp(&a.0));
    improvements.sort_by(|a, b| a.0.total_cmp(&b.0));

    let verdict = if overall_delta_ms > 0.05 || (!regressions.is_empty() && overall_delta_pct >= 5.0) {
        "regressed"
    } else if overall_delta_ms < -0.05 || (!improvements.is_empty() && overall_delta_pct <= -5.0) {
        "improved"
    } else {
        "unchanged"
    };

    json!({
        "verdict": verdict,
        "baseline": {
            "id": base_snap.id,
            "kind": base_snap.source_kind,
            "revision": base_snap.revision,
            "build": base_snap.build,
            "meanMs": round3(base.overall_mean_ms),
            "p95Ms": round3(base.overall_p95_ms),
        },
        "target": {
            "id": target_snap.id,
            "kind": target_snap.source_kind,
            "revision": target_snap.revision,
            "build": target_snap.build,
            "meanMs": round3(target.overall_mean_ms),
            "p95Ms": round3(target.overall_p95_ms),
        },
        "overallDeltaMs": round3(overall_delta_ms),
        "overallDeltaPct": round3(overall_delta_pct),
        "p95DeltaMs": round3(p95_delta_ms),
        "regressions": regressions.into_iter().map(|(_, v)| v).collect::<Vec<_>>(),
        "improvements": improvements.into_iter().map(|(_, v)| v).collect::<Vec<_>>(),
        "unchangedCount": unchanged,
    })
}

pub(crate) fn dispatch(db: &Db, s: &Session, a: &Value) -> Result<Value> {
    let budget_ms = a.get("budgetMs").and_then(Value::as_f64);
    if let Some(b) = budget_ms {
        ensure!(b.is_finite() && (0.1..=1000.0).contains(&b), "budgetMs must be between 0.1 and 1000");
    }
    let top = a.int("top", 12)?.clamp(1, 64) as usize;

    let target_snap = if let Some(run_id) = a.opt("run") {
        ensure!(a.opt("evidence").is_none() && a.opt("target").is_none(), "supply one of run, evidence, or target");
        load_from_run(db, s, run_id, a)?
    } else if let Some(ev_id) = a.opt("evidence") {
        ensure!(a.opt("target").is_none(), "supply either evidence or target");
        load_from_evidence(db, ev_id)?
    } else if let Some(target_id) = a.opt("target") {
        load_target(db, s, target_id, a)?
    } else {
        anyhow::bail!("profile.triage requires run, evidence, or target (plus optional baseline)");
    };

    let target_analysis = analyze(&target_snap, budget_ms, top);
    let mut out = target_analysis.report.clone();

    if let Some(base_id) = a.opt("baseline") {
        let base_snap = load_target(db, s, base_id, a)?;
        let base_analysis = analyze(&base_snap, budget_ms, top);
        out["regression"] = diff_analyses(&base_snap, &base_analysis, &target_snap, &target_analysis);
    }

    Ok(out)
}

#[cfg(test)]
mod shadow_triage_tests {
    use super::*;

    #[test]
    fn shadow_attribution_enriches_gpu_shadow_bottleneck() {
        let doc = json!({
            "profile": "standard",
            "quantiles": {
                "gpu": {"n": 10, "p50": 8.0, "p95": 9.0, "max": 10.0, "mean": 8.2},
                "shadowNear": {"n": 10, "p50": 4.2, "p95": 4.8, "max": 5.1, "mean": 4.3},
                "forward": {"n": 10, "p50": 2.0, "p95": 2.2, "max": 2.4, "mean": 2.1}
            },
            "sunShadowAttribution": {
                "frame": 42,
                "tick": 120,
                "reconciliation": {"reconciles": true},
                "cascades": [{
                    "name": "near",
                    "action": "full",
                    "refreshReasons": ["cameraMoved"],
                    "submittedTriangles": 44000000,
                    "staticTriangles": 43500000,
                    "dynamicTriangles": 500000,
                    "rows": [{
                        "rowId": "near:visual:pine_cluster:fine:static",
                        "source": "visual",
                        "asset": "pine_cluster",
                        "lod": "fine",
                        "bucket": "static",
                        "instanceCount": 240,
                        "submittedTriangles": 38000000,
                        "cascadeShare": 0.8636,
                        "reasons": ["staticFullRedraw"]
                    }]
                }]
            }
        });
        let snap = load_from_profile_measure("ev_shadow", &doc).unwrap();
        let analysis = analyze(&snap, Some(16.66), 8);
        let bn = analysis.report["bottlenecks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["id"] == "gpu.shadowNear")
            .expect("gpu.shadowNear bottleneck");
        let sa = &bn["evidence"]["shadowAttribution"];
        assert_eq!(sa["cascade"], "near");
        assert_eq!(sa["reconciles"], true);
        assert_eq!(sa["topCasters"][0]["asset"], "pine_cluster");
        assert_eq!(sa["topCasters"][0]["submittedTriangles"], 38000000);
        let detail = bn["remediation"][0]["detail"].as_str().unwrap();
        assert!(detail.contains("pine_cluster"));
        assert!(detail.contains("cameraMoved"));
        assert!(detail.contains("not per-object GPU time"));
    }
}
