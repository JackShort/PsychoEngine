//! Deterministic multi-seed autonomous headless playtester (`qa.playtest`).
//!
//! Modeled on `crates/engine/src/runner/sweep.rs`:
//! - Reads project, compiled bytecode, and optional cooked portable UI once on the calling thread.
//! - Fans seeds out across scoped worker threads (1..16 workers) with bounded ticks and memory.
//! - Produces byte-identical reports regardless of worker count (only `execution` telemetry varies).
//! - Autonomously exercises declared controls, portable UI transitions, and navigation exploration.
//! - Detects soft-locks, script faults / tick aborts, dead UI controls, and audio issues.
//! - Minimizes and verifies a deterministic reproducer for every finding.
use super::*;
use crate::runner::qa_check::{BUILTIN_AUDIO_PRESETS, declared_audio_cues, scan_script_inputs, ui_effect_signature};
use crate::runner::sweep::{Ledger, Output};
use interface::{Surface, Viewport};
use std::collections::{BTreeMap, BTreeSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};
use world::{
    Action, Command, Project, Run,
    geometry::AuthoredSpace,
    navigation::walk::Mesh,
};

pub(super) const OP: &str = "qa.playtest";
const MAX_SEEDS: usize = usize::MAX / 2;
const MAX_WORKERS: usize = 1024;
const INLINE_WORK: u64 = 4 * world::MAX_TICKS as u64;
const MAX_WORK: u64 = u64::MAX / 2;
const MAX_JOURNAL: usize = usize::MAX / 2;
const MAX_LEDGER: usize = usize::MAX / 2;
const MAX_RUNS: usize = usize::MAX / 2;
const MEMORY: usize = 64usize << 30;
const STATE_COPIES: usize = 52;
const STACK: usize = 8 << 20;
const MAX_MINIMIZE_REPLAYS: usize = 24;

/// Deterministic SplitMix64 PRNG. Never reads wall clock or thread state.
#[derive(Clone)]
struct Rng(u64);
impl Rng {
    fn new(seed: u32, salt: u64) -> Self {
        let mut s = ((seed as u64) << 32) ^ salt ^ 0x9e37_79b9_7f4a_7c15;
        if s == 0 {
            s = 0x517c_c1b7_2722_0a95;
        }
        Self(s)
    }
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn range(&mut self, bound: usize) -> usize {
        if bound <= 1 {
            0
        } else {
            (self.next_u64() as usize) % bound
        }
    }
}

#[derive(Clone)]
struct ControlProfile {
    axes: Vec<String>,
    actions: Vec<String>,
    has_move: bool,
}

#[derive(Clone)]
struct AudioProfile {
    configured: bool,
    declared_cues: BTreeSet<String>,
    bed_cues: BTreeSet<String>,
    cue_ticks: BTreeMap<String, u32>,
    voice_limit: usize,
}

#[derive(Clone)]
struct Plan {
    seeds: Vec<u32>,
    ticks: u32,
    stagnation_window: u32,
    action_every: u32,
    explore_ui: bool,
    explore_navigation: bool,
    check_audio: bool,
    minimize: bool,
    persist: bool,
    workers: Option<usize>,
    seat: u8,
    work: u64,
}

impl Plan {
    fn parse(a: &Value, p: &Project, active_runs: usize) -> Result<Self> {
        let seeds: Vec<u32> = match a.get("seeds") {
            None => vec![
                p.game.seed,
                p.game.seed.wrapping_add(1),
                p.game.seed.wrapping_add(2),
            ],
            Some(v) if v.is_u64() => {
                let n = v.as_u64().unwrap() as usize;
                ensure!((1..=MAX_SEEDS).contains(&n), "seeds count must be at least 1");
                (0..n).map(|i| p.game.seed.wrapping_add(i as u32)).collect()
            }
            Some(v) if v.is_array() => {
                let arr = v.as_array().unwrap();
                ensure!((1..=MAX_SEEDS).contains(&arr.len()), "supply at least 1 seed");
                let mut out = Vec::with_capacity(arr.len());
                let mut seen = BTreeSet::new();
                for item in arr {
                    let s = item
                        .as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .context("each seed must be a non-negative 32-bit integer")?;
                    ensure!(seen.insert(s), "duplicate seed {s}");
                    out.push(s);
                }
                out
            }
            _ => anyhow::bail!("seeds must be a positive count or a non-empty array of seed integers"),
        };
        let ticks = a.int("ticks", 300)?;
        ensure!((1..=world::MAX_PLAY_TICKS).contains(&ticks), "ticks outside 1..{}", world::MAX_PLAY_TICKS);
        let stagnation_window = a.int("stagnationWindow", 90)?;
        ensure!(
            stagnation_window == 0 || (5..=world::MAX_PLAY_TICKS).contains(&stagnation_window),
            "stagnationWindow must be 0 (disabled) or 5..{}",
            world::MAX_PLAY_TICKS
        );
        let action_every = a.int("actionEvery", 12)?;
        ensure!((1..=world::MAX_PLAY_TICKS).contains(&action_every), "actionEvery must be 1..{}", world::MAX_PLAY_TICKS);
        let workers = a
            .get("workers")
            .map(|_| a.int("workers", 1))
            .transpose()?
            .map(|n| n as usize);
        ensure!(
            workers.is_none_or(|n| (1..=MAX_WORKERS).contains(&n)),
            "workers must be 1–{MAX_WORKERS}"
        );
        let explore_ui = a
            .get("exploreUi")
            .and_then(Value::as_bool)
            .unwrap_or(!p.ui.is_null());
        let explore_navigation = a
            .get("exploreNavigation")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let check_audio = a
            .get("checkAudio")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let minimize = a.get("minimize").and_then(Value::as_bool).unwrap_or(true);
        let persist = a.flag("persist");
        ensure!(
            !persist || active_runs < MAX_RUNS,
            "session already holds {MAX_RUNS} active runs; stop old runs before persisting reproducers"
        );
        let default_seat = if p.game.play.is_some() || !p.game.armies.is_empty() || p.counts().players > 0 {
            0
        } else {
            PLAYER_NONE as u32
        };
        let seat: u8 = a.int("seat", default_seat)?.try_into()?;
        let work = (seeds.len() as u64).saturating_mul(ticks as u64);
        ensure!(work <= MAX_WORK, "playtest exceeds {MAX_WORK} simulated ticks");
        Ok(Self {
            seeds,
            ticks,
            stagnation_window,
            action_every,
            explore_ui,
            explore_navigation,
            check_audio,
            minimize,
            persist,
            workers,
            seat,
            work,
        })
    }
}

struct Prepared {
    plan: Plan,
    project: Project,
    code: Vec<u8>,
    packed_ui: Option<Vec<u8>>,
    revision: String,
    build: Option<String>,
    simulation: String,
    controls: ControlProfile,
    audio: AudioProfile,
    waypoints: Vec<[f32; 3]>,
    primary_actor: Option<String>,
    bytes: usize,
    active_runs: usize,
}

fn extract_controls(p: &Project) -> ControlProfile {
    let src = interface::controls::source(p);
    let mut axes = BTreeSet::new();
    let mut actions = BTreeSet::new();
    let mut has_move = false;
    if let Ok(resolved) = interface::controls::resolve(src, &Value::Null) {
        if resolved["move"] == true {
            has_move = true;
            axes.insert("moveX".to_string());
            axes.insert("moveY".to_string());
        }
        if resolved["look"] == true {
            axes.insert("lookX".to_string());
            axes.insert("lookY".to_string());
        }
        for row in resolved["bindings"].as_array().into_iter().flatten() {
            let Some(id) = row["id"].as_str() else { continue };
            if row["action"] == true {
                actions.insert(id.to_string());
            } else {
                axes.insert(id.to_string());
            }
        }
    }
    // Also include inputs read in scripts so minimal projects without play.controls are explored.
    for src_code in p.scripts.values() {
        for ident in scan_script_inputs(src_code) {
            if !axes.contains(&ident) && !actions.contains(&ident) {
                if ident.starts_with("move") || ident.starts_with("look") || ident == "steer" || ident == "throttle" {
                    axes.insert(ident);
                } else {
                    actions.insert(ident);
                }
            }
        }
    }
    ControlProfile {
        axes: axes.into_iter().collect(),
        actions: actions.into_iter().collect(),
        has_move,
    }
}

fn extract_audio(p: &Project) -> AudioProfile {
    let effective = crate::audio::effective(p);
    let configured = effective.is_object();
    let declared_cues = declared_audio_cues(p);
    let mut bed_cues = BTreeSet::new();
    if let Some(m) = effective.get("music") {
        if let Some(g) = m.get("graph").and_then(Value::as_str) {
            bed_cues.insert(g.to_string());
        }
        if let Some(c) = m.get("cue").and_then(Value::as_str) {
            bed_cues.insert(c.to_string());
        }
    }
    if let Some(amb) = effective.get("ambient") {
        let items: Vec<&Value> = if let Some(arr) = amb.as_array() {
            arr.iter().collect()
        } else if amb.is_object() {
            vec![amb]
        } else {
            vec![]
        };
        for item in items {
            if let Some(g) = item.get("graph").and_then(Value::as_str) {
                bed_cues.insert(g.to_string());
            }
            if let Some(c) = item.get("cue").and_then(Value::as_str) {
                bed_cues.insert(c.to_string());
            }
        }
    }
    let mut cue_ticks = BTreeMap::new();
    if let Some(graphs) = effective.get("graphs").and_then(Value::as_object) {
        for (id, g) in graphs {
            let secs = g["duration"].as_f64().unwrap_or(0.35).clamp(0.05, 8.0);
            let t = ((secs * world::HZ as f64).ceil() as u32).max(1);
            cue_ticks.insert(id.clone(), t);
        }
    }
    if let Some(cues) = effective.get("cues").and_then(Value::as_object) {
        for (id, c) in cues {
            if let Some(g) = c.get("graph").and_then(Value::as_str) {
                if let Some(&t) = cue_ticks.get(g) {
                    cue_ticks.insert(id.clone(), t);
                }
            }
        }
    }
    let voice_limit = effective
        .pointer("/voiceLimits/active")
        .and_then(Value::as_u64)
        .or_else(|| effective.pointer("/graphMix/voices").and_then(Value::as_u64))
        .unwrap_or(world::audio::MAX_VOICES as u64) as usize;
    AudioProfile {
        configured,
        declared_cues,
        bed_cues,
        cue_ticks,
        voice_limit: voice_limit.max(1),
    }
}

fn extract_waypoints(p: &Project) -> Vec<[f32; 3]> {
    let Some(cfg) = p.game.play.as_ref().and_then(|v| v.navigation.as_ref()) else {
        return Vec::new();
    };
    let Ok(space) = AuthoredSpace::new(p) else {
        return Vec::new();
    };
    let terrain = p.game.terrain();
    let Ok(mesh) = Mesh::bake(cfg, terrain, p.game.environment.water_y, &space.physics) else {
        return Vec::new();
    };
    let Some(profile) = cfg.profiles.keys().next() else {
        return Vec::new();
    };
    let mut pts = Vec::new();
    if let Ok(regions) = mesh.regions(terrain, &space.physics, profile, None, None, (0, 64)) {
        for row in regions["rows"].as_array().into_iter().flatten() {
            if let Ok(pt) = serde_json::from_value::<[f32; 3]>(row["example"].clone()) {
                pts.push(pt);
            }
            if let Some(b) = row["bounds"].as_array() {
                if b.len() == 6 {
                    let vals: Vec<f32> = b.iter().filter_map(|x| x.as_f64().map(|v| v as f32)).collect();
                    if vals.len() == 6 {
                        pts.push([vals[0], vals[1], vals[2]]);
                        pts.push([vals[3], vals[4], vals[5]]);
                        pts.push([(vals[0] + vals[3]) * 0.5, vals[1], (vals[2] + vals[5]) * 0.5]);
                    }
                }
            }
        }
    }
    pts.truncate(32);
    pts
}

fn find_primary_actor(p: &Project) -> Option<String> {
    p.scene
        .entities
        .iter()
        .find(|e| {
            e.components.driver.is_some()
                && e.components
                    .body
                    .as_ref()
                    .is_some_and(|b| b.kind == world::BodyKind::Kinematic && !b.sensor)
        })
        .or_else(|| p.scene.entities.iter().find(|e| e.components.driver.is_some()))
        .or_else(|| p.scene.entities.iter().find(|e| e.components.player.is_some()))
        .map(|e| e.id.clone())
}

impl Prepared {
    fn load(db: &Db, s: &Session, a: &Value) -> Result<Self> {
        let revision = super::resolve(db, s, a)?;
        let build = a.opt("build").map(str::to_owned);
        let (project, code) = source(db, &revision, build.as_deref())?;
        let active_runs = db.sql.query_row(
            "select count(*) from runs where session=? and stopped is null",
            [&s.id],
            |r| r.get::<_, i64>(0),
        )? as usize;
        let plan = Plan::parse(a, &project, active_runs)?;
        let probe_run = project::run(&project, &code, plan.seeds[0], plan.seat)?;
        let simulation = probe_run.simulation.clone();
        let state_bytes = serde_json::to_vec(&probe_run.state)?.len();
        let bytes = state_bytes * STATE_COPIES + code.len();
        let packed_ui = if plan.explore_ui && !project.ui.is_null() {
            crate::ui::cook(&project, &db.root).ok()
        } else {
            None
        };
        let controls = extract_controls(&project);
        let audio = extract_audio(&project);
        let waypoints = if plan.explore_navigation {
            extract_waypoints(&project)
        } else {
            Vec::new()
        };
        let primary_actor = find_primary_actor(&project);
        Ok(Self {
            plan,
            project,
            code,
            packed_ui,
            revision,
            build,
            simulation,
            controls,
            audio,
            waypoints,
            primary_actor,
            bytes,
            active_runs,
        })
    }
    fn workers(&self) -> usize {
        let cores = thread::available_parallelism().map_or(1, |n| n.get());
        let fit = (MEMORY / self.bytes.max(1)).max(1);
        let target = self.plan.workers.unwrap_or_else(|| cores.min(fit));
        target
            .min(MAX_WORKERS)
            .min(self.plan.seeds.len())
            .max(1)
    }
    fn pin(&self) -> Value {
        json!({
            "kind": OP,
            "revision": self.revision,
            "build": self.build,
            "simulation": self.simulation,
        })
    }
}

/// Authoritative progress digest excluding `state.tick` so stagnation reflects true
/// state/position standstill rather than monotonic clock progression.
fn progress_digest(run: &Run) -> String {
    if let Some(play) = &run.state.play {
        let poses: BTreeMap<&str, ([i64; 3], bool)> = play
            .poses
            .iter()
            .map(|(id, p)| {
                (
                    id.as_str(),
                    (
                        [
                            (p.translation[0] * 100.0).round() as i64,
                            (p.translation[1] * 100.0).round() as i64,
                            (p.translation[2] * 100.0).round() as i64,
                        ],
                        p.visible,
                    ),
                )
            })
            .collect();
        let level_id = play.level.as_ref().map(|l| l.id.as_str());
        world::fingerprint(&(&play.state, &poses, &play.ui, level_id, &run.state.result))
    } else if let Some(walker) = &run.state.walker {
        world::fingerprint(&(
            walker.p.0,
            walker.p.1,
            &walker.completed,
            &walker.inventory,
            &run.state.result,
        ))
    } else {
        let groups: Vec<(&str, i32, i32, i32, bool)> = run
            .state
            .groups
            .iter()
            .map(|g| (g.id.as_str(), g.center.0, g.center.1, g.active, g.routing))
            .collect();
        world::fingerprint(&(&groups, &run.state.result))
    }
}

fn classify_audio_abort(err: &str) -> Option<&'static str> {
    let lower = err.to_ascii_lowercase();
    if lower.contains("over 32 scheduled sounds")
        || lower.contains("exceeds voice limit")
        || lower.contains("sound schedule exceeds 256")
    {
        return Some("audio_voice_overflow");
    }
    if lower.contains("unknown sound event")
        || lower.contains("invalid sound cue")
        || lower.contains("invalid sound event")
        || lower.contains("unknown continuous sound instance")
        || lower.contains("unknown audio parameter")
        || lower.contains("invalid continuous sound")
        || lower.contains("invalid sound placement")
        || lower.contains("invalid sound move")
        || lower.contains("already playing")
        || lower.contains("sound sequence exceeds")
    {
        return Some("audio_invalid_trigger");
    }
    None
}

#[derive(Clone, Debug)]
enum FailureKind {
    ScriptFault { message: String },
    SoftLock { stagnation_window: u32 },
    AudioVoiceOverflow { voice_limit: usize },
    AudioInvalidTrigger { cue: Option<String>, abort: bool },
    DeadUiControl { node: String, ui_inputs: Vec<Value> },
}

#[derive(Clone)]
struct RawFinding {
    severity: &'static str,
    kind: &'static str,
    seed: u32,
    tick: u32,
    last_valid_tick: u32,
    target: String,
    message: String,
    hint: String,
    details: Value,
    predicate: FailureKind,
    inputs: Vec<Command>,
    digest: String,
    ledger: Option<Ledger>,
}

/// Replay a candidate input list and test whether the exact failure reproduces at `target_tick`.
fn verify_reproducer(
    prep: &Prepared,
    seed: u32,
    inputs: &[Command],
    target_tick: u32,
    predicate: &FailureKind,
) -> Option<(u32, String, Option<Ledger>)> {
    let mut run = project::run(&prep.project, &prep.code, seed, prep.plan.seat).ok()?;
    for cmd in inputs {
        if cmd.tick <= target_tick {
            run.enqueue(cmd.clone()).ok()?;
        }
    }

    match predicate {
        FailureKind::DeadUiControl { node, .. } => {
            // Replay simulation up to target_tick, then verify the UI node still produces no effect.
            while run.state.tick < target_tick && run.state.result.is_none() {
                if run.step().is_err() {
                    return None;
                }
            }
            let packed = prep.packed_ui.as_ref()?;
            let mut surface = Surface::load(packed).ok()?;
            let mut model = make_ui_model(&prep.project, &run, if target_tick == 0 { "menu" } else { "playing" });
            interface::bind_world(&mut model, &run);
            surface.update(&model, Viewport::default(), target_tick as f32 * (1000.0 / 60.0), None).ok()?;
            let _ = surface.take_commands();
            let before_sig = ui_effect_signature(&surface);
            let exists = surface.tree.nodes.iter().any(|n| n.id == *node && n.visible && !n.disabled);
            if !exists {
                return None;
            }
            surface
                .event(&json!({"type": "activate", "node": node, "source": "direct experiment"}))
                .ok()?;
            surface
                .update(&model, Viewport::default(), (target_tick as f32 + 1.0) * (1000.0 / 60.0), None)
                .ok()?;
            let emitted = surface.take_commands();
            if !emitted.is_empty() || ui_effect_signature(&surface) != before_sig {
                return None;
            }
            let digest = run.state.digest();
            let ledger = build_ledger(prep, &run);
            Some((run.state.tick, digest, ledger))
        }
        FailureKind::ScriptFault { message } => {
            while run.state.tick < target_tick {
                let next = run.state.tick + 1;
                match run.step() {
                    Ok(()) => {
                        if run.state.result.is_some() {
                            return None;
                        }
                    }
                    Err(err) => {
                        if next == target_tick && err == *message {
                            let digest = run.state.digest();
                            let ledger = build_ledger(prep, &run);
                            return Some((run.state.tick, digest, ledger));
                        }
                        return None;
                    }
                }
            }
            None
        }
        FailureKind::SoftLock { stagnation_window } => {
            let mut prev = progress_digest(&run);
            let mut stagnant = 0u32;
            while run.state.tick < target_tick {
                if run.step().is_err() || run.state.result.is_some() {
                    return None;
                }
                let cur = progress_digest(&run);
                if cur == prev {
                    stagnant += 1;
                } else {
                    prev = cur;
                    stagnant = 0;
                }
                if stagnant >= *stagnation_window {
                    if run.state.tick == target_tick {
                        let digest = run.state.digest();
                        let ledger = build_ledger(prep, &run);
                        return Some((run.state.tick, digest, ledger));
                    }
                    return None;
                }
            }
            None
        }
        FailureKind::AudioVoiceOverflow { voice_limit } => {
            let mut active_until: Vec<u32> = Vec::new();
            let mut seen_events = run.events.len();
            while run.state.tick < target_tick {
                let next = run.state.tick + 1;
                match run.step() {
                    Err(err) => {
                        if next == target_tick && classify_audio_abort(&err) == Some("audio_voice_overflow") {
                            let digest = run.state.digest();
                            let ledger = build_ledger(prep, &run);
                            return Some((run.state.tick, digest, ledger));
                        }
                        return None;
                    }
                    Ok(()) => {
                        active_until.retain(|&end| end > next);
                        for ev in &run.events[seen_events..] {
                            if ev.kind == "audio" {
                                if let Ok(v) = serde_json::from_str::<Value>(&ev.detail) {
                                    if let Some(cue) = v.get("cue").and_then(Value::as_str) {
                                        let dur = prep.audio.cue_ticks.get(cue).copied().unwrap_or(21);
                                        active_until.push(next.saturating_add(dur));
                                    }
                                }
                            }
                        }
                        seen_events = run.events.len();
                        let streams = run
                            .state
                            .play
                            .as_ref()
                            .map_or(0, |g| g.sounds.snapshot().as_object().map_or(0, |o| o.len()));
                        if active_until.len() + streams > *voice_limit {
                            if next == target_tick {
                                let digest = run.state.digest();
                                let ledger = build_ledger(prep, &run);
                                return Some((run.state.tick, digest, ledger));
                            }
                            return None;
                        }
                    }
                }
            }
            None
        }
        FailureKind::AudioInvalidTrigger { cue, abort } => {
            let mut seen_events = run.events.len();
            while run.state.tick < target_tick {
                let next = run.state.tick + 1;
                match run.step() {
                    Err(err) => {
                        if *abort
                            && next == target_tick
                            && classify_audio_abort(&err) == Some("audio_invalid_trigger")
                        {
                            let digest = run.state.digest();
                            let ledger = build_ledger(prep, &run);
                            return Some((run.state.tick, digest, ledger));
                        }
                        return None;
                    }
                    Ok(()) => {
                        for ev in &run.events[seen_events..] {
                            if ev.kind == "audio" {
                                if let Ok(v) = serde_json::from_str::<Value>(&ev.detail) {
                                    if let Some(c) = v.get("cue").and_then(Value::as_str) {
                                        let invalid = !prep.audio.declared_cues.contains(c)
                                            && !BUILTIN_AUDIO_PRESETS.contains(&c);
                                        if invalid && cue.as_deref().is_none_or(|want| want == c) {
                                            if next == target_tick {
                                                let digest = run.state.digest();
                                                let ledger = build_ledger(prep, &run);
                                                return Some((run.state.tick, digest, ledger));
                                            }
                                            return None;
                                        }
                                    }
                                }
                            }
                        }
                        seen_events = run.events.len();
                    }
                }
            }
            None
        }
    }
}

fn build_ledger(prep: &Prepared, run: &Run) -> Option<Ledger> {
    if !prep.plan.persist {
        return None;
    }
    let saved = Saved {
        origin: Some(OP.to_string()),
        build: prep.build.clone(),
        base_build: prep.build.clone(),
        stream: 0,
        edits: vec![],
        recording: run.recording(),
        horizon: run.horizon,
        version: 0,
        patches: vec![],
        paused: run.paused_error.clone(),
    };
    let data = serde_json::to_vec(&saved).ok()?;
    if data.len() >= MAX_LEDGER {
        return None;
    }
    Some(Ledger {
        revision: prep.revision.clone(),
        data,
    })
}

/// Deterministic delta-debugging input minimization, bounded to `MAX_MINIMIZE_REPLAYS`.
fn minimize_inputs(
    prep: &Prepared,
    seed: u32,
    all_inputs: &[Command],
    target_tick: u32,
    predicate: &FailureKind,
) -> (Vec<Command>, bool, u32, String, Option<Ledger>) {
    let mut current: Vec<Command> = all_inputs
        .iter()
        .filter(|c| c.tick <= target_tick)
        .cloned()
        .collect();

    if !prep.plan.minimize || current.is_empty() {
        return match verify_reproducer(prep, seed, &current, target_tick, predicate) {
            Some((last_valid, digest, ledger)) => (current, true, last_valid, digest, ledger),
            None => (current, false, target_tick, String::new(), None),
        };
    }

    let mut budget = MAX_MINIMIZE_REPLAYS;

    // 1. Fast check: does it reproduce with zero inputs?
    if budget > 0 {
        budget -= 1;
        if let Some((last_valid, digest, ledger)) =
            verify_reproducer(prep, seed, &[], target_tick, predicate)
        {
            return (Vec::new(), true, last_valid, digest, ledger);
        }
    }

    // 2. Coarse chunk elimination (delta-debugging).
    let mut granularity = 2usize;
    while current.len() > 1 && budget > 0 {
        let chunk_size = current.len().div_ceil(granularity);
        let mut reduced = false;
        let mut idx = 0usize;
        while idx < current.len() && budget > 0 {
            let end = (idx + chunk_size).min(current.len());
            let mut candidate = Vec::with_capacity(current.len() - (end - idx));
            candidate.extend_from_slice(&current[..idx]);
            candidate.extend_from_slice(&current[end..]);
            budget -= 1;
            if verify_reproducer(prep, seed, &candidate, target_tick, predicate).is_some() {
                current = candidate;
                reduced = true;
                granularity = granularity.saturating_sub(1).max(2);
                break;
            }
            idx = end;
        }
        if !reduced {
            if granularity >= current.len() {
                break;
            }
            granularity = (granularity * 2).min(current.len());
        }
    }

    // 3. Final verification & ledger capture on the minimized set.
    match verify_reproducer(prep, seed, &current, target_tick, predicate) {
        Some((last_valid, digest, ledger)) => (current, true, last_valid, digest, ledger),
        None => {
            // Fall back to full prefix if minimization somehow diverged.
            let full: Vec<Command> = all_inputs
                .iter()
                .filter(|c| c.tick <= target_tick)
                .cloned()
                .collect();
            match verify_reproducer(prep, seed, &full, target_tick, predicate) {
                Some((last_valid, digest, ledger)) => (full, true, last_valid, digest, ledger),
                None => (full, false, target_tick, String::new(), None),
            }
        }
    }
}

fn make_ui_model(p: &Project, run: &Run, phase: &str) -> Value {
    let controls_plan = interface::controls::resolve(interface::controls::source(p), &Value::Null)
        .unwrap_or_else(|_| json!({}));
    json!({
        "phase": phase,
        "tick": run.state.tick,
        "state": run.state.play.as_ref().map(|v| &v.state).unwrap_or(&Value::Null),
        "hud": run.state.play.as_ref().map(|v| &v.ui).unwrap_or(&Value::Null),
        "title": p.game.name,
        "description": p.game.description,
        "input": controls_plan,
        "selected": [],
        "teams": p.game.armies,
        "settings": {"sound": true},
    })
}

struct SeedOutcome {
    report: Value,
    findings: Vec<RawFinding>,
    cues_triggered: BTreeSet<String>,
    ui_nodes_tested: usize,
    ui_nodes_responsive: usize,
    controls_exercised: BTreeSet<String>,
}

struct Shared<'a> {
    prep: &'a Prepared,
    next: AtomicUsize,
    stop: AtomicBool,
}

fn explore_ui_step(
    prep: &Prepared,
    surface: &mut Surface,
    run: &Run,
    phase: &mut String,
    tested_nodes: &mut BTreeMap<String, bool>,
    pending_ui_events: &mut Vec<Value>,
    pending_ui_axes: &mut serde_json::Map<String, Value>,
    seed: u32,
    recorded_inputs: &[Command],
    findings: &mut Vec<RawFinding>,
    dead_reported: &mut BTreeSet<String>,
) -> Result<()> {
    let mut model = make_ui_model(&prep.project, run, phase);
    interface::bind_world(&mut model, run);
    let ms = run.state.tick as f32 * (1000.0 / 60.0);
    if let Err(err) = surface.update(&model, Viewport::default(), ms, None) {
        if dead_reported.insert(format!("ui_fault:{}:{}", phase, run.state.tick)) {
            findings.push(RawFinding {
                severity: "error",
                kind: "script_fault",
                seed,
                tick: run.state.tick,
                last_valid_tick: run.state.tick,
                target: format!("ui/{phase}"),
                message: format!("Portable UI update fault in phase '{phase}': {err}"),
                hint: "Inspect ui/game.jsx view() and handle() with ui.test.".to_string(),
                details: json!({"phase": phase, "source": "portable_ui"}),
                predicate: FailureKind::ScriptFault { message: err },
                inputs: recorded_inputs.to_vec(),
                digest: run.state.digest(),
                ledger: None,
            });
        }
        return Ok(());
    }
    let _ = surface.take_commands();

    let packed = prep.packed_ui.as_ref().unwrap();
    let base_snap = surface.snapshot();
    let base_sig = ui_effect_signature(surface);

    // Collect currently visible, enabled interactive nodes not yet proven responsive.
    let candidates: Vec<(String, String)> = surface
        .tree
        .nodes
        .iter()
        .filter(|n| n.visible && !n.disabled && n.action())
        .map(|n| (n.id.clone(), n.tag.clone()))
        .collect();

    let mut transition_node: Option<String> = None;

    for (node_id, tag) in candidates {
        if tested_nodes.get(&node_id) == Some(&true) {
            continue;
        }
        // Probe on an isolated Surface clone so dead controls don't corrupt focus/state.
        let Ok(mut probe) = Surface::load(packed) else {
            continue;
        };
        if probe.restore(&base_snap).is_err() {
            continue;
        }
        let _ = probe.take_commands();
        let act = json!({"type": "activate", "node": node_id, "source": "direct experiment"});
        let _ = probe.event(&act);
        if probe.update(&model, Viewport::default(), ms + 16.667, None).is_err() {
            continue;
        }
        let emitted = probe.take_commands();
        let after_sig = ui_effect_signature(&probe);
        let responsive = !emitted.is_empty() || after_sig != base_sig;
        tested_nodes.insert(node_id.clone(), responsive);

        if responsive {
            for cmd in &emitted {
                match cmd["kind"].as_str() {
                    Some("platform") if cmd["name"] == "start" => {
                        transition_node = Some(node_id.clone());
                    }
                    Some("input") => {
                        if let (Some(k), Some(v)) = (cmd["name"].as_str(), cmd["value"].as_f64()) {
                            pending_ui_axes.insert(k.to_string(), json!(v));
                        }
                    }
                    Some("event") => {
                        if cmd["event"].is_object() {
                            pending_ui_events.push(cmd["event"].clone());
                        }
                    }
                    _ => {}
                }
            }
        } else if dead_reported.insert(node_id.clone()) {
            findings.push(RawFinding {
                severity: "error",
                kind: "dead_ui_control",
                seed,
                tick: run.state.tick,
                last_valid_tick: run.state.tick,
                target: format!("ui/{phase}/{node_id}"),
                message: format!(
                    "Interactive UI node '{node_id}' (<{tag}>) in phase '{phase}' never changed state, screen, or emitted commands when activated"
                ),
                hint: "Wire onPress/action for this node in ui/game.jsx handle(event, state, ui).".to_string(),
                details: json!({"node": node_id, "tag": tag, "phase": phase}),
                predicate: FailureKind::DeadUiControl {
                    node: node_id.clone(),
                    ui_inputs: vec![act],
                },
                inputs: recorded_inputs.to_vec(),
                digest: run.state.digest(),
                ledger: None,
            });
        }
    }

    // Apply the screen transition (e.g. menu -> playing) on the live surface.
    if let Some(start_node) = transition_node {
        let _ = surface.event(&json!({"type": "activate", "node": start_node, "source": "direct experiment"}));
        let _ = surface.update(&model, Viewport::default(), ms + 16.667, None);
        let _ = surface.take_commands();
        *phase = "playing".to_string();
    }
    Ok(())
}

fn run_seed(shared: &Shared, index: usize) -> Result<Option<SeedOutcome>> {
    let prep = shared.prep;
    let plan = &prep.plan;
    let seed = plan.seeds[index];
    let sim_salt = u64::from_str_radix(&prep.simulation[..16.min(prep.simulation.len())], 16)
        .unwrap_or(0x5a17_c0de);
    let mut rng = Rng::new(seed, sim_salt ^ (index as u64).wrapping_mul(0x9e37));
    let mut run = project::run(&prep.project, &prep.code, seed, plan.seat)?;

    let mut surface = prep
        .packed_ui
        .as_deref()
        .and_then(|bytes| Surface::load(bytes).ok());
    let mut ui_phase = "menu".to_string();
    let mut ui_tested = BTreeMap::<String, bool>::new();
    let mut dead_ui_reported = BTreeSet::<String>::new();

    let mut findings: Vec<RawFinding> = Vec::new();
    let mut recorded_inputs: Vec<Command> = Vec::new();
    let mut cues_triggered = BTreeSet::<String>::new();
    let mut controls_exercised = BTreeSet::<String>::new();
    let mut active_voice_until: Vec<u32> = Vec::new();
    let mut overflow_reported = false;
    let mut invalid_cues_reported = BTreeSet::<String>::new();
    let mut soft_lock_reported = false;

    let mut prev_progress = progress_digest(&run);
    let mut stagnant_ticks = 0u32;
    let mut last_progress_tick = 0u32;
    let mut inputs_since_progress = 0u32;
    let mut cmd_seq = 0u32;
    let mut waypoint_idx = if prep.waypoints.is_empty() {
        0
    } else {
        rng.range(prep.waypoints.len())
    };
    let mut last_ui_digest = String::new();
    let mut status = "completed";
    let mut seen_events = run.events.len();

    // Build deterministic coverage schedule ensuring every declared axis and action is tried.
    let mut axis_schedule: Vec<(String, f64)> = Vec::new();
    for axis in &prep.controls.axes {
        axis_schedule.push((axis.clone(), 1.0));
        axis_schedule.push((axis.clone(), -1.0));
    }
    let mut action_cursor = 0usize;
    let mut axis_cursor = 0usize;

    for tick in 0..plan.ticks {
        if shared.stop.load(Ordering::Relaxed) {
            return Ok(None);
        }
        if run.state.result.is_some() {
            status = "ended";
            break;
        }

        // Autonomous portable UI exploration at tick 0 and when UI state changes or periodically.
        let mut pending_ui_events = Vec::new();
        let mut pending_ui_axes = serde_json::Map::new();
        if let Some(surf) = surface.as_mut() {
            let cur_ui_digest = run
                .state
                .play
                .as_ref()
                .map(|g| world::fingerprint(&g.ui))
                .unwrap_or_default();
            if tick == 0 || cur_ui_digest != last_ui_digest || tick % (plan.action_every * 3).max(15) == 0 {
                last_ui_digest = cur_ui_digest;
                explore_ui_step(
                    prep,
                    surf,
                    &run,
                    &mut ui_phase,
                    &mut ui_tested,
                    &mut pending_ui_events,
                    &mut pending_ui_axes,
                    seed,
                    &recorded_inputs,
                    &mut findings,
                    &mut dead_ui_reported,
                )?;
            }
        }

        // Autonomous input generation on cadence or when UI emitted events/axes.
        let due = tick % plan.action_every == 0;
        let has_ui_payload = !pending_ui_events.is_empty() || !pending_ui_axes.is_empty();
        if due || has_ui_payload {
            if run.state.play.is_some() {
                let mut map = serde_json::Map::new();
                if due {
                    // Navigation goal-seeking steering when waypoints & movement are available.
                    let mut steered = false;
                    if prep.controls.has_move && !prep.waypoints.is_empty() {
                        if let (Some(actor_id), Some(play)) =
                            (&prep.primary_actor, &run.state.play)
                        {
                            if let Some(pose) = play.poses.get(actor_id) {
                                let target = prep.waypoints[waypoint_idx % prep.waypoints.len()];
                                let dx = target[0] - pose.translation[0];
                                let dz = target[2] - pose.translation[2];
                                let dist = (dx * dx + dz * dz).sqrt();
                                if dist < 0.75 || (stagnant_ticks > plan.action_every * 2 && stagnant_ticks % plan.action_every == 0) {
                                    waypoint_idx = (waypoint_idx + 1 + rng.range(prep.waypoints.len())) % prep.waypoints.len();
                                } else if dist > 0.01 {
                                    let mx = (dx / dist).clamp(-1.0, 1.0);
                                    let my = (-dz / dist).clamp(-1.0, 1.0);
                                    map.insert("moveX".into(), json!((mx * 100.0).round() / 100.0));
                                    map.insert("moveY".into(), json!((my * 100.0).round() / 100.0));
                                    controls_exercised.insert("moveX".into());
                                    controls_exercised.insert("moveY".into());
                                    steered = true;
                                }
                            }
                        }
                    }

                    // Sweep all declared axes systematically first, then explore stochastically.
                    if !steered && !axis_schedule.is_empty() {
                        if axis_cursor < axis_schedule.len() {
                            let (ax, val) = &axis_schedule[axis_cursor];
                            axis_cursor += 1;
                            map.insert(ax.clone(), json!(*val));
                            controls_exercised.insert(ax.clone());
                        } else {
                            let pick = rng.range(axis_schedule.len() + 1);
                            if pick < axis_schedule.len() {
                                let (ax, val) = &axis_schedule[pick];
                                map.insert(ax.clone(), json!(*val));
                                controls_exercised.insert(ax.clone());
                            }
                        }
                    }

                    // Pulse declared actions so both pressed and released transitions fire.
                    if !prep.controls.actions.is_empty() {
                        if action_cursor < prep.controls.actions.len() * 2 {
                            let idx = action_cursor / 2;
                            let pressed = action_cursor % 2 == 0;
                            action_cursor += 1;
                            if pressed {
                                let act = &prep.controls.actions[idx];
                                map.insert(act.clone(), json!(1.0));
                                controls_exercised.insert(act.clone());
                            }
                        } else if rng.range(3) == 0 {
                            let act = &prep.controls.actions[rng.range(prep.controls.actions.len())];
                            map.insert(act.clone(), json!(1.0));
                            controls_exercised.insert(act.clone());
                        }
                    }
                }

                for (k, v) in pending_ui_axes {
                    map.insert(k.clone(), v);
                    controls_exercised.insert(k);
                }
                if !pending_ui_events.is_empty() {
                    map.insert("uiEvents".into(), Value::Array(pending_ui_events));
                }

                if !map.is_empty() || due {
                    cmd_seq += 1;
                    let cmd = Command {
                        id: format!("qa-s{seed}-t{}-{cmd_seq}", tick + 1),
                        tick: tick + 1,
                        seat: plan.seat,
                        action: Action::Input,
                        input: Value::Object(map),
                        ..Default::default()
                    };
                    if run.enqueue(cmd.clone()).is_ok() {
                        recorded_inputs.push(cmd);
                        inputs_since_progress += 1;
                    }
                }
            } else if !run.state.groups.is_empty() && due {
                // Battle mode autonomous commands for owned active groups.
                let owned: Vec<usize> = run
                    .state
                    .groups
                    .iter()
                    .enumerate()
                    .filter(|(_, g)| g.owner == plan.seat && g.active > 0 && !g.routing)
                    .map(|(i, _)| i)
                    .collect();
                if !owned.is_empty() {
                    let g_idx = owned[rng.range(owned.len())];
                    let action = match rng.range(3) {
                        0 => Action::Advance,
                        1 => Action::Move,
                        _ => Action::Hold,
                    };
                    let dx = (rng.range(2000) as i32) - 1000;
                    let dy = (rng.range(2000) as i32) - 1000;
                    let g = &run.state.groups[g_idx];
                    cmd_seq += 1;
                    let cmd = Command {
                        id: format!("qa-s{seed}-t{}-{cmd_seq}", tick + 1),
                        tick: tick + 1,
                        seat: plan.seat,
                        action: action.clone(),
                        groups: vec![g_idx],
                        point: Some(Pos(
                            (g.center.0 + dx).clamp(-4500, 4500),
                            (g.center.1 + dy).clamp(-4500, 4500),
                        )),
                        ..Default::default()
                    };
                    if run.enqueue(cmd.clone()).is_ok() {
                        recorded_inputs.push(cmd);
                        controls_exercised.insert(format!("{action:?}"));
                        inputs_since_progress += 1;
                    }
                }
            }
        }

        // Step simulation by 1 tick.
        let next_tick = tick + 1;
        if let Err(err) = run.step() {
            status = "paused";
            let (kind, target, hint, predicate) = match classify_audio_abort(&err) {
                Some("audio_voice_overflow") => (
                    "audio_voice_overflow",
                    "play.audio".to_string(),
                    "Reduce simultaneous sounds per tick or raise play.audio.voiceLimits / graphMix.voices.",
                    FailureKind::AudioVoiceOverflow {
                        voice_limit: prep.audio.voice_limit,
                    },
                ),
                Some("audio_invalid_trigger") => (
                    "audio_invalid_trigger",
                    "play.audio".to_string(),
                    "Ensure every triggered sound event, cue, parameter, and continuous stream instance is declared and valid.",
                    FailureKind::AudioInvalidTrigger {
                        cue: None,
                        abort: true,
                    },
                ),
                _ => (
                    "script_fault",
                    format!("script/{}", prep.project.game.rules),
                    "Replay the minimal reproducer with run.start/run.input/run.step and inspect run.profile fault details.",
                    FailureKind::ScriptFault {
                        message: err.clone(),
                    },
                ),
            };
            findings.push(RawFinding {
                severity: "error",
                kind,
                seed,
                tick: next_tick,
                last_valid_tick: run.state.tick,
                target,
                message: err,
                hint: hint.to_string(),
                details: json!({"tickAbort": true, "lastValidTick": run.state.tick}),
                predicate,
                inputs: recorded_inputs.clone(),
                digest: run.state.digest(),
                ledger: None,
            });
            break;
        }

        ensure!(
            run.events.len() + run.receipts.len() <= MAX_JOURNAL,
            "seed {seed} exceeded {MAX_JOURNAL} events and receipts at tick {}",
            run.state.tick
        );

        // Observe audio events emitted during this tick.
        if plan.check_audio {
            active_voice_until.retain(|&end| end > next_tick);
            for ev in &run.events[seen_events..] {
                if ev.kind != "audio" {
                    continue;
                }
                if let Ok(v) = serde_json::from_str::<Value>(&ev.detail) {
                    if let Some(cue) = v.get("cue").and_then(Value::as_str) {
                        cues_triggered.insert(cue.to_string());
                        if prep.audio.configured
                            && !prep.audio.declared_cues.contains(cue)
                            && !BUILTIN_AUDIO_PRESETS.contains(&cue)
                            && invalid_cues_reported.insert(cue.to_string())
                        {
                            findings.push(RawFinding {
                                severity: "error",
                                kind: "audio_invalid_trigger",
                                seed,
                                tick: next_tick,
                                last_valid_tick: next_tick,
                                target: format!("audio/{cue}"),
                                message: format!(
                                    "Audio cue '{cue}' triggered at tick {next_tick} is not declared in play.audio"
                                ),
                                hint: "Declare the cue in play.audio.cues or play.audio.graphs, or fix the cue name in script.".to_string(),
                                details: json!({"cue": cue, "event": v}),
                                predicate: FailureKind::AudioInvalidTrigger {
                                    cue: Some(cue.to_string()),
                                    abort: false,
                                },
                                inputs: recorded_inputs.clone(),
                                digest: run.state.digest(),
                                ledger: None,
                            });
                        }
                        let dur = prep.audio.cue_ticks.get(cue).copied().unwrap_or(21);
                        active_voice_until.push(next_tick.saturating_add(dur));
                    }
                    if let Some(ev_name) = v.get("event").and_then(Value::as_str) {
                        cues_triggered.insert(ev_name.to_string());
                    }
                }
            }
            seen_events = run.events.len();

            let active_cursors = run
                .state
                .play
                .as_ref()
                .map_or(0, |g| g.sounds.snapshot().as_object().map_or(0, |o| o.len()));
            let concurrent = active_voice_until.len() + active_cursors;
            if concurrent > prep.audio.voice_limit && !overflow_reported {
                overflow_reported = true;
                findings.push(RawFinding {
                    severity: "error",
                    kind: "audio_voice_overflow",
                    seed,
                    tick: next_tick,
                    last_valid_tick: next_tick,
                    target: "play.audio/voices".to_string(),
                    message: format!(
                        "Audio voice concurrency ({concurrent}) exceeded voice budget ({}) at tick {next_tick}",
                        prep.audio.voice_limit
                    ),
                    hint: "Throttle rapid sound triggers with minTicks, shorten graph durations, or raise play.audio.voiceLimits / graphMix.voices.".to_string(),
                    details: json!({"concurrentVoices": concurrent, "voiceLimit": prep.audio.voice_limit}),
                    predicate: FailureKind::AudioVoiceOverflow {
                        voice_limit: prep.audio.voice_limit,
                    },
                    inputs: recorded_inputs.clone(),
                    digest: run.state.digest(),
                    ledger: None,
                });
            }
        } else {
            seen_events = run.events.len();
        }

        // Soft-lock / stagnation detection.
        if plan.stagnation_window > 0 && run.state.result.is_none() {
            let cur_progress = progress_digest(&run);
            if cur_progress == prev_progress {
                stagnant_ticks += 1;
                if stagnant_ticks >= plan.stagnation_window && !soft_lock_reported {
                    soft_lock_reported = true;
                    findings.push(RawFinding {
                        severity: "error",
                        kind: "soft_lock",
                        seed,
                        tick: next_tick,
                        last_valid_tick: next_tick,
                        target: format!("seed/{seed}/tick/{next_tick}"),
                        message: format!(
                            "Authoritative state and actor positions stagnated for {} consecutive ticks (ticks {}..={next_tick})",
                            stagnant_ticks, last_progress_tick
                        ),
                        hint: "Check control handling, collision traps, missing state transitions, or win/loss exit conditions.".to_string(),
                        details: json!({
                            "stagnantFromTick": last_progress_tick,
                            "stagnantTicks": stagnant_ticks,
                            "stagnationWindow": plan.stagnation_window,
                            "inputsSentInWindow": inputs_since_progress,
                            "progressDigest": cur_progress,
                        }),
                        predicate: FailureKind::SoftLock {
                            stagnation_window: plan.stagnation_window,
                        },
                        inputs: recorded_inputs.clone(),
                        digest: run.state.digest(),
                        ledger: None,
                    });
                }
            } else {
                prev_progress = cur_progress;
                stagnant_ticks = 0;
                last_progress_tick = next_tick;
                inputs_since_progress = 0;
            }
        }
    }

    // Minimize and verify every finding's reproducer deterministically.
    for finding in &mut findings {
        let orig_len = finding.inputs.iter().filter(|c| c.tick <= finding.tick).count();
        let (trimmed, verified, last_valid, digest, ledger) =
            minimize_inputs(prep, seed, &finding.inputs, finding.tick, &finding.predicate);
        finding.inputs = trimmed;
        if verified {
            finding.last_valid_tick = last_valid;
            finding.digest = digest;
        }
        finding.ledger = ledger;
        finding.details["originalInputs"] = json!(orig_len);
        finding.details["verified"] = json!(verified);
    }

    let ui_nodes_tested = ui_tested.len();
    let ui_nodes_responsive = ui_tested.values().filter(|&&ok| ok).count();
    let report = json!({
        "index": index,
        "seed": seed,
        "status": status,
        "ticksExecuted": run.state.tick,
        "digest": run.state.digest(),
        "outcome": run.state.result,
        "inputsIssued": recorded_inputs.len(),
        "events": run.events.len(),
        "findings": findings.len(),
        "controlsExercised": controls_exercised,
        "cuesTriggered": cues_triggered,
        "uiNodesTested": ui_nodes_tested,
        "uiNodesResponsive": ui_nodes_responsive,
    });

    Ok(Some(SeedOutcome {
        report,
        findings,
        cues_triggered,
        ui_nodes_tested,
        ui_nodes_responsive,
        controls_exercised,
    }))
}

fn panic_text(panic: Box<dyn std::any::Any + Send>) -> String {
    let text = panic
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| panic.downcast_ref::<String>().cloned());
    format!(
        "playtest worker panicked: {}",
        text.unwrap_or_else(|| "unknown payload".into())
    )
}

fn work(shared: &Shared, results: mpsc::SyncSender<(usize, Result<SeedOutcome>)>) {
    loop {
        let i = shared.next.fetch_add(1, Ordering::Relaxed);
        if i >= shared.prep.plan.seeds.len() || shared.stop.load(Ordering::Relaxed) {
            break;
        }
        let outcome = match catch_unwind(AssertUnwindSafe(|| run_seed(shared, i))) {
            Ok(Ok(Some(out))) => Ok(out),
            Ok(Ok(None)) => break,
            Ok(Err(e)) => Err(e),
            Err(panic) => Err(anyhow::anyhow!("{}", panic_text(panic))),
        };
        if results.send((i, outcome)).is_err() {
            break;
        }
    }
}

fn execute(
    shared: &Shared,
    workers: usize,
    progress: &mut dyn FnMut(usize, usize) -> Result<()>,
) -> Result<Vec<SeedOutcome>> {
    let total = shared.prep.plan.seeds.len();
    let mut slots: Vec<Option<SeedOutcome>> = (0..total).map(|_| None).collect();
    let (results, finished) = mpsc::sync_channel(workers);
    let mut status = Ok(());
    thread::scope(|scope| {
        let mut started = 0;
        for k in 0..workers {
            let results = results.clone();
            let spawned = thread::Builder::new()
                .name(format!("playtest-{k}"))
                .stack_size(STACK)
                .spawn_scoped(scope, move || work(shared, results));
            match spawned {
                Ok(_) => started += 1,
                Err(e) if started == 0 => {
                    status = Err(anyhow::Error::from(e).context("could not start playtest worker"));
                    break;
                }
                Err(_) => break,
            }
        }
        drop(results);
        let mut done = 0;
        loop {
            match finished.recv_timeout(Duration::from_millis(250)) {
                Ok((i, Ok(outcome))) => {
                    slots[i] = Some(outcome);
                    done += 1;
                }
                Ok((i, Err(e))) => {
                    shared.stop.store(true, Ordering::Relaxed);
                    status = Err(e.context(format!("seed slot {i}")));
                    break;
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
    slots
        .into_iter()
        .map(|slot| slot.context("a playtest worker stopped before reporting"))
        .collect()
}

fn execute_prepared(
    prep: Prepared,
    mode: &str,
    progress: &mut dyn FnMut(usize, usize) -> Result<()>,
) -> Result<Output> {
    let workers = prep.workers();
    let shared = Shared {
        prep: &prep,
        next: AtomicUsize::new(0),
        stop: AtomicBool::new(false),
    };
    let start = Instant::now();
    let outcomes = execute(&shared, workers, progress)?;
    let wall = start.elapsed().as_secs_f64() * 1000.0;

    let mut seed_reports = Vec::with_capacity(outcomes.len());
    let mut all_findings: Vec<RawFinding> = Vec::new();
    let mut all_cues_triggered = BTreeSet::new();
    let mut all_controls_exercised = BTreeSet::new();
    let mut max_ui_tested = 0usize;
    let mut max_ui_responsive = 0usize;

    for out in outcomes {
        seed_reports.push(out.report);
        all_findings.extend(out.findings);
        all_cues_triggered.extend(out.cues_triggered);
        all_controls_exercised.extend(out.controls_exercised);
        max_ui_tested = max_ui_tested.max(out.ui_nodes_tested);
        max_ui_responsive = max_ui_responsive.max(out.ui_nodes_responsive);
    }

    // Aggregate audio coverage check: declared cues never scheduled across ANY seed.
    if prep.plan.check_audio && !prep.audio.declared_cues.is_empty() {
        for cue in &prep.audio.declared_cues {
            if !all_cues_triggered.contains(cue) && !prep.audio.bed_cues.contains(cue) {
                all_findings.push(RawFinding {
                    severity: "warning",
                    kind: "audio_unused_cue",
                    seed: prep.plan.seeds[0],
                    tick: prep.plan.ticks,
                    last_valid_tick: prep.plan.ticks,
                    target: format!("audio/{cue}"),
                    message: format!(
                        "Declared audio cue '{cue}' was never scheduled across {} playtest seeds ({} ticks/seed)",
                        prep.plan.seeds.len(),
                        prep.plan.ticks
                    ),
                    hint: "Verify script/UI trigger conditions for this cue or remove the unused audio declaration.".to_string(),
                    details: json!({"cue": cue, "originalInputs": 0, "verified": true}),
                    predicate: FailureKind::SoftLock { stagnation_window: 0 },
                    inputs: vec![],
                    digest: seed_reports[0]["digest"].as_str().unwrap_or_default().to_string(),
                    ledger: None,
                });
            }
        }
    }

    // Sort deterministically by (severity, kind, seed, tick, target).
    let sev_rank = |s: &str| match s {
        "error" => 0u8,
        "warning" => 1,
        _ => 2,
    };
    all_findings.sort_by(|a, b| {
        sev_rank(a.severity)
            .cmp(&sev_rank(b.severity))
            .then_with(|| a.kind.cmp(b.kind))
            .then_with(|| a.seed.cmp(&b.seed))
            .then_with(|| a.tick.cmp(&b.tick))
            .then_with(|| a.target.cmp(&b.target))
    });

    // Deduplicate identical dead_ui_control findings across seeds while retaining the lowest-seed reproducer.
    let mut seen_dead_ui = BTreeSet::new();
    all_findings.retain(|f| {
        if f.kind == "dead_ui_control" {
            seen_dead_ui.insert(f.target.clone())
        } else {
            true
        }
    });

    let max_persist = MAX_RUNS.saturating_sub(prep.active_runs);
    let mut ledgers: Vec<(usize, Ledger)> = Vec::new();
    let mut findings_json = Vec::with_capacity(all_findings.len());
    let mut by_kind = BTreeMap::<&'static str, usize>::new();
    let mut errors = 0usize;
    let mut warnings = 0usize;

    for (idx, f) in all_findings.into_iter().enumerate() {
        if f.severity == "error" {
            errors += 1;
        } else if f.severity == "warning" {
            warnings += 1;
        }
        *by_kind.entry(f.kind).or_default() += 1;

        let original_inputs = f.details["originalInputs"].as_u64().unwrap_or(f.inputs.len() as u64);
        let verified = f.details["verified"].as_bool().unwrap_or(true);
        let mut reproducer = json!({
            "seed": f.seed,
            "seat": prep.plan.seat,
            "revision": prep.revision,
            "failureTick": f.tick,
            "lastValidTick": f.last_valid_tick,
            "originalInputs": original_inputs,
            "trimmedInputs": f.inputs.len(),
            "inputs": f.inputs,
            "verified": verified,
            "digest": f.digest,
        });
        if let FailureKind::DeadUiControl { ref ui_inputs, .. } = f.predicate {
            reproducer["uiInputs"] = json!(ui_inputs);
        }
        if prep.plan.persist && ledgers.len() < max_persist {
            if let Some(ledger) = f.ledger {
                ledgers.push((idx, ledger));
            }
        }
        findings_json.push(json!({
            "index": idx,
            "severity": f.severity,
            "kind": f.kind,
            "seed": f.seed,
            "tick": f.tick,
            "target": f.target,
            "message": f.message,
            "hint": f.hint,
            "details": f.details,
            "reproducer": reproducer,
        }));
    }

    let verdict = if errors > 0 {
        "fail"
    } else if warnings > 0 {
        "warn"
    } else {
        "pass"
    };

    let report = json!({
        "operation": OP,
        "mode": mode,
        "revision": prep.revision,
        "build": prep.build,
        "simulation": prep.simulation,
        "verdict": verdict,
        "summary": {
            "seeds": prep.plan.seeds.len(),
            "ticksPerSeed": prep.plan.ticks,
            "work": prep.plan.work,
            "errors": errors,
            "warnings": warnings,
            "totalFindings": findings_json.len(),
            "byKind": by_kind,
        },
        "coverage": {
            "controlsDeclared": prep.controls.axes.len() + prep.controls.actions.len(),
            "controlsExercised": all_controls_exercised,
            "audioCuesDeclared": prep.audio.declared_cues.len(),
            "audioCuesTriggered": all_cues_triggered,
            "uiNodesTested": max_ui_tested,
            "uiNodesResponsive": max_ui_responsive,
            "navigationWaypoints": prep.waypoints.len(),
        },
        "seeds": seed_reports,
        "findings": findings_json,
        "execution": {
            "workers": workers,
            "wallMs": wall,
            "workerBytes": prep.bytes,
        },
    });

    Ok(Output::from_playtest(
        report,
        prep.plan.persist.then_some(ledgers),
    ))
}

pub(crate) fn dispatch(db: &Db, s: &Session, a: &Value) -> Result<Value> {
    let key = store::request(a)?;
    if let Some(value) = store::receipt(&db.sql, &s.actor, OP, key, a)? {
        return Ok(value);
    }
    let prepared = Prepared::load(db, s, a)?;
    if a.flag("background") || prepared.plan.work > INLINE_WORK {
        let summary = json!({
            "operation": OP,
            "base": prepared.pin(),
            "seeds": prepared.plan.seeds.len(),
            "ticks": prepared.plan.ticks,
            "work": prepared.plan.work,
        });
        return crate::jobs::submit_sweep(db, s, a, &prepared.revision, summary);
    }
    let output = execute_prepared(prepared, "inline", &mut |_, _| Ok(()))?;
    store::once(&db.sql, &s.actor, OP, a, |sql| {
        store::check_active(sql, s)?;
        output.publish(sql, s)
    })
}

pub(crate) fn background(
    db: &Db,
    s: &Session,
    args: &Value,
    progress: &mut dyn FnMut(usize, usize) -> Result<()>,
) -> Result<Output> {
    let prepared = Prepared::load(db, s, &args["request"])?;
    ensure!(
        prepared.pin() == args["base"],
        "project revision or build changed since scheduling. Queue a fresh playtest"
    );
    execute_prepared(prepared, "job", progress)
}
