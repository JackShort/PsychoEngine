//! M-CINEMA / M-RUNNER: stateful & concurrent model-based test of PsychoEngine's
//! `engine::cinema` (sequence authoring, track patching, validation, deterministic take sampling)
//! and `engine::runner` (durable headless runs, step/seek/fork/snapshot/restore, optimistic
//! `expectedTick` / `run_conflict` guards, experiment recording isolation, and `state.diff`).

use engine::service::{GRANTS, Service};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;
use tear_host::{
    Choice, CoverRequirement, Failure, Host, HostCtx, Hosts, Sent, Test, TestInfo, World,
    expect_eq, parallel_round,
};

const BUG: &str = "corrupt-seek-digest";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum CinemaRunnerAction {
    /// Step the primary run forward by `ticks` (optionally with a stale `expectedTick`).
    RunStep { ticks: u32, stale_tick: bool },
    /// Seek the primary run back to a previously visited tick `0..=horizon`.
    RunSeek { frac: u8 },
    /// Save a named snapshot of the primary run at its current tick.
    RunSnapshot,
    /// Restore the primary run from the latest saved snapshot.
    RunRestore,
    /// Fork the primary run at its current tick (`experiment = false` or `true`),
    /// then check `state.diff` and `run.recording` isolation.
    RunForkCheck { experiment: bool },
    /// Patch camera FOV keyframe on the authored film sequence.
    SequencePatchFov { fov: u16 },
    /// Validate and sample the authored film sequence and verify determinism.
    SequenceValidateAndSample { frame: u32 },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CinemaRunnerReply {
    pub op: String,
    pub ok: bool,
    pub code: Option<String>,
    pub message: Option<String>,
    pub tick: Option<u32>,
    pub digest: Option<String>,
    pub stream: Option<u32>,
    pub stale_requested: bool,
    pub experiment: bool,
    pub fork_diff_equal: Option<bool>,
    pub experiment_rec_code: Option<String>,
    pub seq_valid: Option<bool>,
    pub seq_frames: Option<u32>,
    pub seq_sample_match: Option<bool>,
    pub snapshot_id: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CinemaRunnerSnap {
    pub primary_tick: u32,
    pub primary_digest: String,
    pub primary_stream: u32,
    pub seq_fov: Option<u16>,
    pub has_snapshot: bool,
    pub snapshot_tick: Option<u32>,
    pub snapshot_digest: Option<String>,
}

struct Shared {
    session: String,
    primary_run: String,
    last_snapshot: Option<(String, u32, String)>,
    current_fov: u16,
    fork_runs: Vec<String>,
}

pub struct CinemaRunnerApp {
    root: PathBuf,
    svc: Service,
    shared: Mutex<Shared>,
    seq: std::sync::atomic::AtomicU64,
    plant_bug: bool,
}

impl Drop for CinemaRunnerApp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn temp_dir(prefix: &str) -> PathBuf {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let p = std::env::temp_dir().join(format!(
        "pe-tear-{prefix}-{}-{n}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).expect("create temp dir");
    p
}

fn default_timeline(fov: u16) -> Value {
    json!({
        "version": 1,
        "fps": [24, 1],
        "sensorMm": 36,
        "shots": [
            {
                "id": "a",
                "range": [0, 8],
                "camera": "camera",
                "tracks": {
                    "focalMm": {
                        "interpolation": "linear",
                        "keys": [
                            {"frame": 0, "value": fov},
                            {"frame": 8, "value": fov + 5}
                        ]
                    }
                }
            },
            {
                "id": "b",
                "range": [8, 16],
                "camera": "camera"
            }
        ]
    })
}

impl CinemaRunnerApp {
    fn open(plant_bug: bool) -> Result<Self, String> {
        let root = temp_dir("cinema-runner");
        let root = root.canonicalize().map_err(|e| e.to_string())?;
        let state = root.join("st");
        std::fs::create_dir_all(&state).map_err(|e| e.to_string())?;
        let mut svc = Service::local();
        svc.actor = "director".into();
        svc.allowed = GRANTS.iter().map(|s| (*s).to_string()).collect();
        svc.scope = Some(root.clone());
        svc.state = state;

        let project = root.join("game");
        let created = svc
            .call(
                "project.create",
                json!({
                    "path": project,
                    "template": "blank",
                    "id": "tear_cinema",
                    "requestKey": "cr-create-0"
                }),
            )
            .map_err(|e| format!("project.create init: {e}"))?;
        let base_rev = created["revision"]
            .as_str()
            .ok_or("missing revision")?
            .to_string();

        let opened = svc
            .call(
                "session.open",
                json!({"project": project, "branch": "main", "requestKey": "cr-open-0"}),
            )
            .map_err(|e| format!("session.open init: {e}"))?;
        let sid = opened["session"]
            .as_str()
            .ok_or("missing session")?
            .to_string();

        // Create initial film sequence `main`.
        svc.call(
            "sequence.create",
            json!({
                "session": sid,
                "base": base_rev,
                "requestKey": "cr-seq-0",
                "sequence": "main",
                "timeline": default_timeline(45),
            }),
        )
        .map_err(|e| format!("sequence.create init: {e}"))?;

        // Start primary headless run.
        let started = svc
            .call(
                "run.start",
                json!({
                    "session": sid,
                    "seed": 7,
                    "requestKey": "cr-run-0",
                }),
            )
            .map_err(|e| format!("run.start init: {e}"))?;
        let run_id = started["run"]
            .as_str()
            .ok_or("missing run id")?
            .to_string();

        Ok(Self {
            root,
            svc,
            shared: Mutex::new(Shared {
                session: sid,
                primary_run: run_id,
                last_snapshot: None,
                current_fov: 45,
                fork_runs: Vec::new(),
            }),
            seq: std::sync::atomic::AtomicU64::new(1),
            plant_bug,
        })
    }

    fn err_code(err: &anyhow::Error) -> Option<String> {
        let s = err.to_string();
        serde_json::from_str::<Value>(&s)
            .ok()
            .and_then(|v| v["code"].as_str().map(str::to_string))
    }

    fn run_inspect(&self, sid: &str, run_id: &str) -> Result<(u32, String, u32), String> {
        let info = self
            .svc
            .call("run.recording", json!({"session": sid, "run": run_id}))
            .map_err(|e| e.to_string())?;
        let tick = info["recording"]["ticks"].as_u64().unwrap_or(0) as u32;
        let digest = info["recording"]["digest"]
            .as_str()
            .unwrap_or("")
            .to_string();
        // Query live stream via a zero-side-effect measure or read; fall back to 0 if absent.
        let stream = info["stream"].as_u64().unwrap_or(0) as u32;
        Ok((tick, digest, stream))
    }

    fn apply(&self, action: CinemaRunnerAction) -> CinemaRunnerReply {
        let seq = self.seq.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (sid, primary_run) = {
            let g = self.shared.lock().unwrap();
            (g.session.clone(), g.primary_run.clone())
        };

        match action {
            CinemaRunnerAction::RunStep { ticks, stale_tick } => {
                let (cur_tick, _, _) = self
                    .run_inspect(&sid, &primary_run)
                    .unwrap_or((0, String::new(), 0));
                let expected = if stale_tick { 999_999u32 } else { cur_tick };
                let args = json!({
                    "session": sid,
                    "run": primary_run,
                    "ticks": ticks,
                    "expectedTick": expected,
                    "requestKey": format!("step-{seq}"),
                });
                match self.svc.call("run.step", args) {
                    Ok(v) => CinemaRunnerReply {
                        op: "run.step".into(),
                        ok: true,
                        code: None,
                        message: None,
                        tick: v["tick"].as_u64().map(|t| t as u32),
                        digest: v["digest"].as_str().map(str::to_string),
                        stream: v["stream"].as_u64().map(|s| s as u32),
                        stale_requested: stale_tick,
                        experiment: false,
                        fork_diff_equal: None,
                        experiment_rec_code: None,
                        seq_valid: None,
                        seq_frames: None,
                        seq_sample_match: None,
                        snapshot_id: None,
                    },
                    Err(e) => CinemaRunnerReply {
                        op: "run.step".into(),
                        ok: false,
                        code: Self::err_code(&e),
                        message: Some(e.to_string()),
                        tick: None,
                        digest: None,
                        stream: None,
                        stale_requested: stale_tick,
                        experiment: false,
                        fork_diff_equal: None,
                        experiment_rec_code: None,
                        seq_valid: None,
                        seq_frames: None,
                        seq_sample_match: None,
                        snapshot_id: None,
                    },
                }
            }
            CinemaRunnerAction::RunSeek { frac } => {
                let (cur_tick, _, _) = self
                    .run_inspect(&sid, &primary_run)
                    .unwrap_or((0, String::new(), 0));
                let target = if cur_tick == 0 {
                    0
                } else {
                    (u32::from(frac) * cur_tick) / 100
                };
                match self.svc.call(
                    "run.seek",
                    json!({
                        "session": sid,
                        "run": primary_run,
                        "tick": target,
                        "expectedTick": cur_tick,
                        "requestKey": format!("seek-{seq}"),
                    }),
                ) {
                    Ok(v) => {
                        let mut digest = v["digest"].as_str().map(str::to_string);
                        if self.plant_bug {
                            digest = Some("planted-bad-digest".into());
                        }
                        CinemaRunnerReply {
                            op: "run.seek".into(),
                            ok: true,
                            code: None,
                            message: None,
                            tick: v["tick"].as_u64().map(|t| t as u32),
                            digest,
                            stream: v["stream"].as_u64().map(|s| s as u32),
                            stale_requested: false,
                            experiment: false,
                            fork_diff_equal: None,
                            experiment_rec_code: None,
                            seq_valid: None,
                            seq_frames: None,
                            seq_sample_match: None,
                            snapshot_id: None,
                        }
                    }
                    Err(e) => CinemaRunnerReply {
                        op: "run.seek".into(),
                        ok: false,
                        code: Self::err_code(&e),
                        message: Some(e.to_string()),
                        tick: None,
                        digest: None,
                        stream: None,
                        stale_requested: false,
                        experiment: false,
                        fork_diff_equal: None,
                        experiment_rec_code: None,
                        seq_valid: None,
                        seq_frames: None,
                        seq_sample_match: None,
                        snapshot_id: None,
                    },
                }
            }
            CinemaRunnerAction::RunSnapshot => {
                let (cur_tick, _, _) = self
                    .run_inspect(&sid, &primary_run)
                    .unwrap_or((0, String::new(), 0));
                match self.svc.call(
                    "run.snapshot",
                    json!({
                        "session": sid,
                        "run": primary_run,
                        "expectedTick": cur_tick,
                        "requestKey": format!("snap-{seq}"),
                    }),
                ) {
                    Ok(v) => {
                        let snap_id = v["snapshot"].as_str().map(str::to_string);
                        let tick = v["tick"].as_u64().map(|t| t as u32);
                        let digest = v["digest"].as_str().map(str::to_string);
                        if let (Some(id), Some(t), Some(d)) = (&snap_id, tick, &digest) {
                            let mut g = self.shared.lock().unwrap();
                            g.last_snapshot = Some((id.clone(), t, d.clone()));
                        }
                        CinemaRunnerReply {
                            op: "run.snapshot".into(),
                            ok: true,
                            code: None,
                            message: None,
                            tick,
                            digest,
                            stream: None,
                            stale_requested: false,
                            experiment: false,
                            fork_diff_equal: None,
                            experiment_rec_code: None,
                            seq_valid: None,
                            seq_frames: None,
                            seq_sample_match: None,
                            snapshot_id: snap_id,
                        }
                    }
                    Err(e) => CinemaRunnerReply {
                        op: "run.snapshot".into(),
                        ok: false,
                        code: Self::err_code(&e),
                        message: Some(e.to_string()),
                        tick: None,
                        digest: None,
                        stream: None,
                        stale_requested: false,
                        experiment: false,
                        fork_diff_equal: None,
                        experiment_rec_code: None,
                        seq_valid: None,
                        seq_frames: None,
                        seq_sample_match: None,
                        snapshot_id: None,
                    },
                }
            }
            CinemaRunnerAction::RunRestore => {
                let snap = {
                    let g = self.shared.lock().unwrap();
                    g.last_snapshot.clone()
                };
                let Some((snap_id, _, _)) = snap else {
                    return CinemaRunnerReply {
                        op: "run.restore".into(),
                        ok: true,
                        code: Some("no_snapshot".into()),
                        message: None,
                        tick: None,
                        digest: None,
                        stream: None,
                        stale_requested: false,
                        experiment: false,
                        fork_diff_equal: None,
                        experiment_rec_code: None,
                        seq_valid: None,
                        seq_frames: None,
                        seq_sample_match: None,
                        snapshot_id: None,
                    };
                };
                let (cur_tick, _, _) = self
                    .run_inspect(&sid, &primary_run)
                    .unwrap_or((0, String::new(), 0));
                match self.svc.call(
                    "run.restore",
                    json!({
                        "session": sid,
                        "run": primary_run,
                        "snapshot": snap_id,
                        "expectedTick": cur_tick,
                        "requestKey": format!("rest-{seq}"),
                    }),
                ) {
                    Ok(v) => CinemaRunnerReply {
                        op: "run.restore".into(),
                        ok: true,
                        code: None,
                        message: None,
                        tick: v["tick"].as_u64().map(|t| t as u32),
                        digest: v["digest"].as_str().map(str::to_string),
                        stream: v["stream"].as_u64().map(|s| s as u32),
                        stale_requested: false,
                        experiment: false,
                        fork_diff_equal: None,
                        experiment_rec_code: None,
                        seq_valid: None,
                        seq_frames: None,
                        seq_sample_match: None,
                        snapshot_id: Some(snap_id),
                    },
                    Err(e) => CinemaRunnerReply {
                        op: "run.restore".into(),
                        ok: false,
                        code: Self::err_code(&e),
                        message: Some(e.to_string()),
                        tick: None,
                        digest: None,
                        stream: None,
                        stale_requested: false,
                        experiment: false,
                        fork_diff_equal: None,
                        experiment_rec_code: None,
                        seq_valid: None,
                        seq_frames: None,
                        seq_sample_match: None,
                        snapshot_id: Some(snap_id),
                    },
                }
            }
            CinemaRunnerAction::RunForkCheck { experiment } => {
                // Keep active runs well below the 32-run session limit.
                let old_forks: Vec<String> = {
                    let mut g = self.shared.lock().unwrap();
                    if g.fork_runs.len() >= 12 {
                        g.fork_runs.drain(..6).collect()
                    } else {
                        Vec::new()
                    }
                };
                for (idx, old) in old_forks.into_iter().enumerate() {
                    let (old_tick, _, _) = self
                        .run_inspect(&sid, &old)
                        .unwrap_or((0, String::new(), 0));
                    let _ = self.svc.call(
                        "run.stop",
                        json!({"session": sid, "run": old, "expectedTick": old_tick, "requestKey": format!("stop-{seq}-{idx}")}),
                    );
                }

                let (cur_tick, _, _) = self
                    .run_inspect(&sid, &primary_run)
                    .unwrap_or((0, String::new(), 0));
                match self.svc.call(
                    "run.fork",
                    json!({
                        "session": sid,
                        "run": primary_run,
                        "tick": cur_tick,
                        "expectedTick": cur_tick,
                        "experiment": experiment,
                        "requestKey": format!("fork-{seq}"),
                    }),
                ) {
                    Ok(v) => {
                        let fork_id = v["run"].as_str().unwrap_or("").to_string();
                        if !fork_id.is_empty() {
                            self.shared.lock().unwrap().fork_runs.push(fork_id.clone());
                        }
                        let diff = self
                            .svc
                            .call(
                                "state.diff",
                                json!({"session": sid, "left": primary_run, "right": fork_id}),
                            )
                            .ok();
                        let equal = diff.as_ref().and_then(|d| d["equal"].as_bool());
                        let exp_rec_code = if experiment {
                            match self
                                .svc
                                .call("run.recording", json!({"session": sid, "run": fork_id}))
                            {
                                Ok(_) => Some("unexpected_ok".into()),
                                Err(e) => Self::err_code(&e).or_else(|| Some(e.to_string())),
                            }
                        } else {
                            None
                        };
                        CinemaRunnerReply {
                            op: "run.fork".into(),
                            ok: true,
                            code: None,
                            message: None,
                            tick: v["tick"].as_u64().map(|t| t as u32),
                            digest: v["digest"].as_str().map(str::to_string),
                            stream: None,
                            stale_requested: false,
                            experiment,
                            fork_diff_equal: equal,
                            experiment_rec_code: exp_rec_code,
                            seq_valid: None,
                            seq_frames: None,
                            seq_sample_match: None,
                            snapshot_id: None,
                        }
                    }
                    Err(e) => CinemaRunnerReply {
                        op: "run.fork".into(),
                        ok: false,
                        code: Self::err_code(&e),
                        message: Some(e.to_string()),
                        tick: None,
                        digest: None,
                        stream: None,
                        stale_requested: false,
                        experiment,
                        fork_diff_equal: None,
                        experiment_rec_code: None,
                        seq_valid: None,
                        seq_frames: None,
                        seq_sample_match: None,
                        snapshot_id: None,
                    },
                }
            }
            CinemaRunnerAction::SequencePatchFov { fov } => {
                let base = self
                    .svc
                    .call("session.attach", json!({"session": sid}))
                    .ok()
                    .and_then(|v| v["revision"].as_str().map(str::to_string))
                    .unwrap_or_default();
                match self.svc.call(
                    "sequence.patch",
                    json!({
                        "session": sid,
                        "base": base,
                        "requestKey": format!("sp-{seq}"),
                        "sequence": "main",
                        "shot": "a",
                        "track": "camera.focalMm",
                        "interpolation": "linear",
                        "keys": [
                            {"frame": 0, "value": fov},
                            {"frame": 8, "value": fov + 5}
                        ]
                    }),
                ) {
                    Ok(v) => {
                        self.shared.lock().unwrap().current_fov = fov;
                        CinemaRunnerReply {
                            op: "sequence.patch".into(),
                            ok: true,
                            code: None,
                            message: None,
                            tick: None,
                            digest: v["details"]["digest"]
                                .as_str()
                                .or_else(|| v["digest"].as_str())
                                .map(str::to_string),
                            stream: None,
                            stale_requested: false,
                            experiment: false,
                            fork_diff_equal: None,
                            experiment_rec_code: None,
                            seq_valid: Some(true),
                            seq_frames: v["details"]["frames"]
                                .as_u64()
                                .or_else(|| v["frames"].as_u64())
                                .map(|f| f as u32),
                            seq_sample_match: None,
                            snapshot_id: None,
                        }
                    }
                    Err(e) => CinemaRunnerReply {
                        op: "sequence.patch".into(),
                        ok: false,
                        code: Self::err_code(&e),
                        message: Some(e.to_string()),
                        tick: None,
                        digest: None,
                        stream: None,
                        stale_requested: false,
                        experiment: false,
                        fork_diff_equal: None,
                        experiment_rec_code: None,
                        seq_valid: None,
                        seq_frames: None,
                        seq_sample_match: None,
                        snapshot_id: None,
                    },
                }
            }
            CinemaRunnerAction::SequenceValidateAndSample { frame } => {
                let val = self.svc.call(
                    "sequence.validate",
                    json!({"session": sid, "sequence": "main"}),
                );
                let s1 = self.svc.call(
                    "sequence.sample",
                    json!({"session": sid, "sequence": "main", "frame": frame}),
                );
                let s2 = self.svc.call(
                    "sequence.sample",
                    json!({"session": sid, "sequence": "main", "frame": frame}),
                );
                match (val, s1, s2) {
                    (Ok(v), Ok(a), Ok(b)) => {
                        let deterministic = a["take"] == b["take"]
                            && a["stateHash"] == b["stateHash"]
                            && a["eventHash"] == b["eventHash"]
                            && a["frames"] == b["frames"];
                        CinemaRunnerReply {
                            op: "sequence.validate".into(),
                            ok: true,
                            code: None,
                            message: None,
                            tick: None,
                            digest: a["take"].as_str().map(str::to_string),
                            stream: None,
                            stale_requested: false,
                            experiment: false,
                            fork_diff_equal: None,
                            experiment_rec_code: None,
                            seq_valid: v["valid"].as_bool(),
                            seq_frames: v["frames"].as_u64().map(|f| f as u32),
                            seq_sample_match: Some(deterministic),
                            snapshot_id: None,
                        }
                    }
                    (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => CinemaRunnerReply {
                        op: "sequence.validate".into(),
                        ok: false,
                        code: Self::err_code(&e),
                        message: Some(e.to_string()),
                        tick: None,
                        digest: None,
                        stream: None,
                        stale_requested: false,
                        experiment: false,
                        fork_diff_equal: None,
                        experiment_rec_code: None,
                        seq_valid: None,
                        seq_frames: None,
                        seq_sample_match: None,
                        snapshot_id: None,
                    },
                }
            }
        }
    }

    fn snap(&self) -> CinemaRunnerSnap {
        let (sid, primary_run, last_snap) = {
            let g = self.shared.lock().unwrap();
            (
                g.session.clone(),
                g.primary_run.clone(),
                g.last_snapshot.clone(),
            )
        };
        let (primary_tick, primary_digest, primary_stream) = self
            .run_inspect(&sid, &primary_run)
            .unwrap_or((0, String::new(), 0));
        let seq_fov = self
            .svc
            .call(
                "sequence.read",
                json!({"session": sid, "sequence": "main"}),
            )
            .ok()
            .and_then(|v| {
                v["timeline"]["shots"][0]["tracks"]["focalMm"]["keys"][0]["value"]
                    .as_u64()
                    .map(|n| n as u16)
            });
        CinemaRunnerSnap {
            primary_tick,
            primary_digest,
            primary_stream,
            seq_fov,
            has_snapshot: last_snap.is_some(),
            snapshot_tick: last_snap.as_ref().map(|x| x.1),
            snapshot_digest: last_snap.as_ref().map(|x| x.2.clone()),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CinemaRunnerState {
    pub tick_digests: BTreeMap<u32, String>,
    pub has_snapshot: bool,
    pub saw_step: bool,
    pub saw_seek: bool,
    pub saw_conflict: bool,
    pub saw_fork: bool,
    pub saw_experiment_guard: bool,
    pub saw_snapshot_restore: bool,
    pub saw_sequence_patch: bool,
    pub saw_sequence_sample: bool,
}

struct CinemaRunnerHost;
impl Host for CinemaRunnerHost {
    type App = CinemaRunnerApp;
    type Action = CinemaRunnerAction;
    type Reply = CinemaRunnerReply;
    type Snap = CinemaRunnerSnap;

    fn open(&self, ctx: &HostCtx) -> Result<Self::App, Failure> {
        CinemaRunnerApp::open(ctx.bug.as_deref() == Some(BUG))
            .map_err(|e| Failure::assert("M-CINEMA-0@open", e))
    }

    fn act(
        &self,
        app: &mut Self::App,
        action: Self::Action,
        _ctx: &HostCtx,
    ) -> Result<Self::Reply, Failure> {
        Ok(app.apply(action))
    }

    fn round(
        &self,
        app: &mut Self::App,
        actions: Vec<Self::Action>,
        _ctx: &HostCtx,
    ) -> Result<Vec<Self::Reply>, Failure> {
        parallel_round(app, actions, |app, action| Ok(app.apply(action)))
    }

    fn observe(&self, app: &Self::App, _ctx: &HostCtx) -> Option<Self::Snap> {
        Some(app.snap())
    }
}

struct CinemaRunnerTest;
impl Test for CinemaRunnerTest {
    type Action = CinemaRunnerAction;
    type State = CinemaRunnerState;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "cinema-runner".into(),
            description: Some(
                "Cinema sequence timeline/validation/sampling and durable headless runner step/seek/fork/snapshot/restore invariants"
                    .into(),
            ),
            max_steps: Some(14),
            bug: Some(BUG.into()),
            services: None,
            hosts: vec!["cr".into()],
            concurrency: Some(2),
            allow_pending: None,
            processes: None,
            cover: Some(vec![
                CoverRequirement { label: "run-step".into(), min_percent: 50.0 },
                CoverRequirement { label: "run-seek".into(), min_percent: 30.0 },
                CoverRequirement { label: "tick-conflict".into(), min_percent: 20.0 },
                CoverRequirement { label: "fork-experiment-guard".into(), min_percent: 20.0 },
                CoverRequirement { label: "snapshot-restore".into(), min_percent: 20.0 },
                CoverRequirement { label: "sequence-sample".into(), min_percent: 30.0 },
            ]),
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("cr", CinemaRunnerHost)
    }

    fn state(&self) -> Self::State {
        CinemaRunnerState::default()
    }

    fn choices(&self, w: &World<'_, Self::State>) -> Vec<Choice<Self::Action>> {
        let s = w.step as u32 + 1;
        let mut out = vec![
            Choice::exact(CinemaRunnerAction::RunStep {
                ticks: 1 + (s % 4),
                stale_tick: false,
            })
            .weight(4),
            Choice::exact(CinemaRunnerAction::RunStep {
                ticks: 1,
                stale_tick: true,
            })
            .weight(2),
            Choice::exact(CinemaRunnerAction::RunSeek {
                frac: ((s * 29) % 100) as u8,
            })
            .weight(3),
            Choice::exact(CinemaRunnerAction::RunSnapshot).weight(2),
            Choice::exact(CinemaRunnerAction::RunForkCheck {
                experiment: s % 2 == 0,
            })
            .weight(3),
            Choice::exact(CinemaRunnerAction::SequencePatchFov {
                fov: 35 + ((s * 7) % 40) as u16,
            })
            .weight(2),
            Choice::exact(CinemaRunnerAction::SequenceValidateAndSample {
                frame: (s * 3) % 16,
            })
            .weight(3),
        ];
        if w.state.has_snapshot {
            out.push(Choice::exact(CinemaRunnerAction::RunRestore).weight(3));
        }
        out
    }

    fn act(&self, w: &mut World<'_, Self::State>, action: Self::Action) -> Result<(), Failure> {
        w.send("cr", action);
        Ok(())
    }

    fn reply(
        &self,
        w: &mut World<'_, Self::State>,
        _sent: &Sent,
        reply: Value,
    ) -> Result<(), Failure> {
        let r: CinemaRunnerReply = serde_json::from_value(reply)
            .map_err(|e| Failure::assert("M-CINEMA-0@decode", format!("bad reply: {e}")))?;
        match r.op.as_str() {
            "run.step" if r.stale_requested => {
                if r.ok {
                    return Err(Failure::assert(
                        "M-RUNNER-2@stale-expected-tick-rejected",
                        "run.step accepted a wildly stale expectedTick",
                    ));
                }
                let code = r.code.as_deref().unwrap_or("");
                if code != "tick_conflict" && code != "run_conflict" {
                    return Err(Failure::assert(
                        "M-RUNNER-2@conflict-code",
                        format!("expected tick_conflict or run_conflict, got {code:?} ({:?})", r.message),
                    ));
                }
                w.state.saw_conflict = true;
            }
            "run.step" => {
                if r.ok {
                    w.state.saw_step = true;
                    if let (Some(t), Some(d)) = (r.tick, r.digest) {
                        if let Some(prev) = w.state.tick_digests.get(&t) {
                            expect_eq!(
                                "M-RUNNER-1@step-deterministic-digest",
                                prev.as_str(),
                                d.as_str()
                            );
                        } else {
                            w.state.tick_digests.insert(t, d);
                        }
                    }
                } else {
                    let code = r.code.as_deref().unwrap_or("");
                    if code != "run_conflict" && code != "tick_conflict" {
                        return Err(Failure::assert(
                            "M-RUNNER-1@unexpected-step-error",
                            format!("run.step failed with {code:?}: {:?}", r.message),
                        ));
                    }
                    w.state.saw_conflict = true;
                }
            }
            "run.seek" => {
                if r.ok {
                    w.state.saw_seek = true;
                    if let (Some(t), Some(d)) = (r.tick, r.digest) {
                        if let Some(prev) = w.state.tick_digests.get(&t) {
                            expect_eq!(
                                "M-RUNNER-1@seek-digest-matches-recorded-tick",
                                prev.as_str(),
                                d.as_str()
                            );
                        } else {
                            w.state.tick_digests.insert(t, d);
                        }
                    }
                } else {
                    let code = r.code.as_deref().unwrap_or("");
                    if code != "run_conflict" && code != "tick_conflict" {
                        return Err(Failure::assert(
                            "M-RUNNER-1@unexpected-seek-error",
                            format!("run.seek failed with {code:?}: {:?}", r.message),
                        ));
                    }
                    w.state.saw_conflict = true;
                }
            }
            "run.snapshot" => {
                if r.ok {
                    w.state.has_snapshot = true;
                    if let (Some(t), Some(d)) = (r.tick, r.digest) {
                        if let Some(prev) = w.state.tick_digests.get(&t) {
                            expect_eq!(
                                "M-RUNNER-1@snapshot-digest-consistent",
                                prev.as_str(),
                                d.as_str()
                            );
                        } else {
                            w.state.tick_digests.insert(t, d);
                        }
                    }
                } else {
                    let code = r.code.as_deref().unwrap_or("");
                    if code != "run_conflict" && code != "tick_conflict" {
                        return Err(Failure::assert(
                            "M-RUNNER-1@unexpected-snapshot-error",
                            format!("run.snapshot failed with {code:?}: {:?}", r.message),
                        ));
                    }
                }
            }
            "run.restore" => {
                if r.code.as_deref() == Some("no_snapshot") {
                    return Ok(());
                }
                if r.ok {
                    w.state.saw_snapshot_restore = true;
                    if let (Some(t), Some(d)) = (r.tick, r.digest) {
                        if let Some(prev) = w.state.tick_digests.get(&t) {
                            expect_eq!(
                                "M-RUNNER-3@restore-digest-matches-tick",
                                prev.as_str(),
                                d.as_str()
                            );
                        } else {
                            w.state.tick_digests.insert(t, d);
                        }
                    }
                } else {
                    let code = r.code.as_deref().unwrap_or("");
                    if code != "run_conflict" && code != "tick_conflict" {
                        return Err(Failure::assert(
                            "M-RUNNER-3@unexpected-restore-error",
                            format!("run.restore failed with {code:?}: {:?}", r.message),
                        ));
                    }
                    w.state.saw_conflict = true;
                }
            }
            "run.fork" => {
                if r.ok {
                    w.state.saw_fork = true;
                    if r.experiment {
                        expect_eq!(
                            "M-RUNNER-4@experiment-recording-isolated",
                            r.experiment_rec_code.as_deref(),
                            Some("experimental_run")
                        );
                        w.state.saw_experiment_guard = true;
                    }
                } else {
                    let code = r.code.as_deref().unwrap_or("");
                    if code != "run_conflict" && code != "tick_conflict" {
                        return Err(Failure::assert(
                            "M-RUNNER-4@unexpected-fork-error",
                            format!("run.fork failed with {code:?}: {:?}", r.message),
                        ));
                    }
                    w.state.saw_conflict = true;
                }
            }
            "sequence.patch" => {
                if r.ok {
                    w.state.saw_sequence_patch = true;
                    expect_eq!("M-CINEMA-1@patch-frame-count", r.seq_frames, Some(16));
                } else {
                    let code = r.code.as_deref().unwrap_or("");
                    if code != "revision_conflict" {
                        return Err(Failure::assert(
                            "M-CINEMA-1@unexpected-patch-error",
                            format!("sequence.patch failed with {code:?}: {:?}", r.message),
                        ));
                    }
                }
            }
            "sequence.validate" => {
                if !r.ok {
                    return Err(Failure::assert(
                        "M-CINEMA-2@validate-sample-ok",
                        format!("sequence.validate/sample failed: {:?}", r.message),
                    ));
                }
                expect_eq!("M-CINEMA-2@sequence-valid", r.seq_valid, Some(true));
                expect_eq!("M-CINEMA-2@sequence-frames", r.seq_frames, Some(16));
                expect_eq!(
                    "M-CINEMA-3@sample-deterministic",
                    r.seq_sample_match,
                    Some(true)
                );
                w.state.saw_sequence_sample = true;
            }
            other => {
                return Err(Failure::assert(
                    "M-CINEMA-0@unknown-op",
                    format!("unexpected op {other}"),
                ));
            }
        }
        Ok(())
    }

    fn check(&self, w: &World<'_, Self::State>) -> Result<(), Failure> {
        let Some(snap_val) = w.snapshot("cr") else {
            return Err(Failure::assert("M-RUNNER-1@snap-present", "missing cr snap"));
        };
        let snap: CinemaRunnerSnap = serde_json::from_value(snap_val.clone())
            .map_err(|e| Failure::assert("M-RUNNER-1@snap-decode", format!("bad snap: {e}")))?;
        if let Some(known) = w.state.tick_digests.get(&snap.primary_tick) {
            expect_eq!(
                "M-RUNNER-1@observed-digest-matches-tick",
                snap.primary_digest.as_str(),
                known.as_str()
            );
        }
        if snap.seq_fov.is_none() {
            return Err(Failure::assert(
                "M-CINEMA-1@sequence-readable",
                "sequence.read lost authored camera.fov keyframe",
            ));
        }

        if w.state.saw_step {
            w.collect("run-step");
        }
        if w.state.saw_seek {
            w.collect("run-seek");
        }
        if w.state.saw_conflict {
            w.collect("tick-conflict");
        }
        if w.state.saw_experiment_guard {
            w.collect("fork-experiment-guard");
        }
        if w.state.saw_snapshot_restore {
            w.collect("snapshot-restore");
        }
        if w.state.saw_sequence_sample {
            w.collect("sequence-sample");
        }
        Ok(())
    }
}

pub fn tests() -> Vec<Box<dyn tear_host::ErasedTest>> {
    vec![Box::new(CinemaRunnerTest)]
}
