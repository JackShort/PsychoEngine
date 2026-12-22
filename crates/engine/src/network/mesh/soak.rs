//! Multi-process Layer 2 world-mesh soak benchmark harness (`pe mesh soak`).
//!
//! Spawns real OS processes for `CoordinatorServer`, multiple `ShardServer`s (active
//! + idle `--standby` shards), and an Edge Replication `ProxyServer`, drives 200+
//! concurrent RFC 6455 WebSocket clients across a compact multiplexed worker pool,
//! triggers live hot-cell splitting and mid-soak shard crash failover, validates
//! every received `0xB1` binary delta frame, and reports p50/p95/max frame interval
//! latency and proxy bandwidth telemetry.

use super::protocol::{CellBounds, MeshTopology, ShardAssignment, ShardId};
use crate::network::{
    MAX_SEATS,
    codec::{decode_delta, encode_compact_seat_input},
    rfc6455::{ClientStream, FrameParser, Opcode, connect_ws, write_close, write_frame},
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    net::{TcpStream, ToSocketAddrs},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const DEFAULT_SOAK_SEATS: usize = 204;
const DEFAULT_SOAK_DURATION_SECS: u64 = 5;
const DEFAULT_SOAK_TICK_HZ: u32 = 60;
const DEFAULT_SOAK_SPLIT_SEATS: usize = 120;
const DEFAULT_CELL_SIZE: f32 = 64.0;
const DEFAULT_PROXY_RADIUS: f32 = 512.0;
const DEFAULT_PROXY_BYTE_BUDGET: usize = 8192;
const DEFAULT_PROXY_MAX_CLIENTS: usize = 512;
const WORKER_THREADS: usize = 8;
const PROCESS_READY_TIMEOUT: Duration = Duration::from_secs(15);
const PROXY_SHARDS_READY_TIMEOUT: Duration = Duration::from_secs(5);
const WS_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const HTTP_STATUS_TIMEOUT: Duration = Duration::from_secs(5);
const WS_MAX_FRAME_BYTES: usize = 1024 * 1024;
const INPUT_INTERVAL: Duration = Duration::from_millis(100);
const MAX_WRITE_BUF_BYTES: usize = 16 * 1024;
const MAX_STDERR_LINES: usize = 64;

const SOAK_USAGE: &str = "\
Usage: pe mesh soak [OPTIONS]

Run a multi-process Layer 2 mesh soak benchmark spawning coordinator, shards,
standby shards, and edge replication proxy with 200+ concurrent WebSocket seats.

Options:
  --seats N             Concurrent WebSocket seats to drive (1..=254, default: 204)
  --duration-seconds N  Measured soak duration in seconds (default: 5)
  --tick-hz N           Shard simulation tick rate in Hz (1..=240, default: 60)
  --split-seats N       Coordinator hot-split seat threshold (default: 120)
  --datagram            Enable WebTransport datagram endpoint on proxy
  --no-failover         Disable mid-soak shard kill / failover check
  --project DIR         Use an existing PsychoEngine project directory
  -h, --help            Show this usage text";

/// Configuration for the multi-process Layer 2 mesh soak harness.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SoakConfig {
    pub seats: usize,
    pub duration_secs: u64,
    pub tick_hz: u32,
    pub split_seats: usize,
    pub trigger_failover: bool,
    pub enable_datagrams: bool,
    pub pe_binary: Option<PathBuf>,
    pub project_dir: Option<PathBuf>,
}

impl Default for SoakConfig {
    fn default() -> Self {
        Self {
            seats: DEFAULT_SOAK_SEATS,
            duration_secs: DEFAULT_SOAK_DURATION_SECS,
            tick_hz: DEFAULT_SOAK_TICK_HZ,
            split_seats: DEFAULT_SOAK_SPLIT_SEATS,
            trigger_failover: true,
            enable_datagrams: false,
            pe_binary: None,
            project_dir: None,
        }
    }
}

/// Aggregated latency, throughput, topology, and stability report from a soak run.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SoakReport {
    pub seats_requested: usize,
    pub seats_connected: usize,
    pub processes_spawned: usize,
    pub duration_secs: f64,
    pub total_ws_inputs_sent: u64,
    pub total_binary_frames_received: u64,
    pub total_binary_bytes_received: u64,
    pub proxy_bandwidth_bytes_per_sec: f64,
    pub proxy_bandwidth_mbps: f64,
    pub client_frame_interval_p50_ms: f64,
    pub client_frame_interval_p95_ms: f64,
    pub client_frame_interval_max_ms: f64,
    pub topology_version_start: u64,
    pub topology_version_end: u64,
    pub failovers_triggered: u64,
    pub unexpected_disconnects: u64,
    pub wire_net_id_pops: u64,
    pub proxy_status_final: Value,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum SoakCliAction {
    Help(&'static str),
    Run(SoakConfig),
}

/// CLI entrypoint for `pe mesh soak [...]`.
pub fn run_soak_cli(args: &[String]) -> Result<()> {
    match parse_soak_args(args)? {
        SoakCliAction::Help(usage) => {
            println!("{usage}");
            Ok(())
        }
        SoakCliAction::Run(config) => {
            let report = run_multi_process_soak(&config)?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            Ok(())
        }
    }
}

fn parse_soak_args(args: &[String]) -> Result<SoakCliAction> {
    let mut cfg = SoakConfig::default();
    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].as_str();
        let next = |idx: &mut usize, name: &str| -> Result<String> {
            *idx += 1;
            args.get(*idx)
                .cloned()
                .with_context(|| format!("missing value for {name}\n{SOAK_USAGE}"))
        };
        match arg {
            "-h" | "--help" => return Ok(SoakCliAction::Help(SOAK_USAGE)),
            "--seats" => {
                let raw = next(&mut i, "--seats")?;
                cfg.seats = raw
                    .parse::<usize>()
                    .with_context(|| format!("invalid --seats {raw:?}"))?;
                ensure!(
                    (1..=MAX_SEATS).contains(&cfg.seats),
                    "--seats must be between 1 and {MAX_SEATS}"
                );
            }
            "--duration-seconds" => {
                let raw = next(&mut i, "--duration-seconds")?;
                cfg.duration_secs = raw
                    .parse::<u64>()
                    .with_context(|| format!("invalid --duration-seconds {raw:?}"))?;
                ensure!(
                    cfg.duration_secs >= 1,
                    "--duration-seconds must be at least 1"
                );
            }
            "--tick-hz" => {
                let raw = next(&mut i, "--tick-hz")?;
                cfg.tick_hz = raw
                    .parse::<u32>()
                    .with_context(|| format!("invalid --tick-hz {raw:?}"))?;
                ensure!(
                    (1..=240).contains(&cfg.tick_hz),
                    "--tick-hz must be between 1 and 240"
                );
            }
            "--split-seats" => {
                let raw = next(&mut i, "--split-seats")?;
                cfg.split_seats = raw
                    .parse::<usize>()
                    .with_context(|| format!("invalid --split-seats {raw:?}"))?;
                ensure!(cfg.split_seats >= 1, "--split-seats must be at least 1");
            }
            "--datagram" => cfg.enable_datagrams = true,
            "--no-failover" => cfg.trigger_failover = false,
            "--project" => {
                let raw = next(&mut i, "--project")?;
                ensure!(!raw.trim().is_empty(), "--project must not be empty");
                cfg.project_dir = Some(PathBuf::from(raw));
            }
            other => bail!("unknown soak option {other}\n{SOAK_USAGE}"),
        }
        i += 1;
    }
    Ok(SoakCliAction::Run(cfg))
}

/// RAII wrapper around a spawned child process that guarantees termination and reaping on drop.
struct ChildGuard {
    child: Option<Child>,
}

impl ChildGuard {
    fn new(child: Child) -> Self {
        Self { child: Some(child) }
    }

    fn kill_now(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        self.kill_now();
    }
}

/// RAII temporary workspace directory removed automatically on drop.
struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Result<Self> {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("{prefix}-{}-{nanos}-{seq}", std::process::id()));
        fs::create_dir_all(&dir)
            .with_context(|| format!("create temporary soak directory {}", dir.display()))?;
        let canonical = crate::project::canonical(&dir).unwrap_or(dir);
        Ok(Self { path: canonical })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Run the real multi-process Layer 2 world-mesh soak benchmark.
pub fn run_multi_process_soak(config: &SoakConfig) -> Result<SoakReport> {
    ensure!(
        (1..=MAX_SEATS).contains(&config.seats),
        "seats must be between 1 and {MAX_SEATS}, got {}",
        config.seats
    );
    ensure!(
        config.duration_secs >= 1,
        "duration_secs must be at least 1"
    );
    ensure!(
        (1..=240).contains(&config.tick_hz),
        "tick_hz must be between 1 and 240, got {}",
        config.tick_hz
    );
    ensure!(config.split_seats >= 1, "split_seats must be at least 1");

    let pe_binary = match &config.pe_binary {
        Some(path) => path.clone(),
        None => std::env::current_exe().context("resolve current pe binary path")?,
    };
    ensure!(
        pe_binary.is_file(),
        "pe binary does not exist at {}",
        pe_binary.display()
    );

    // Declare `tmp_dir` BEFORE all `ChildGuard`s so child processes are killed and reaped
    // before the temporary workspace (and SQLite WAL files) are removed on drop.
    let tmp_dir = TempDirGuard::new("pe-mesh-soak")?;

    let project_dir = match &config.project_dir {
        Some(dir) => {
            ensure!(
                dir.is_dir(),
                "project directory does not exist at {}",
                dir.display()
            );
            dir.clone()
        }
        None => {
            let synth = tmp_dir.path().join("project");
            create_temp_soak_project(&synth)?;
            synth
        }
    };

    let topology_path = tmp_dir.path().join("topology.json");
    write_initial_topology(&topology_path)?;
    let db_path = tmp_dir.path().join("mesh.sqlite");
    let token = format!("soak-tok-{}", std::process::id());
    let tick_hz_str = config.tick_hz.to_string();
    let split_seats_str = config.split_seats.to_string();
    let project_str = project_dir
        .to_str()
        .context("project directory path must be valid UTF-8")?
        .to_owned();
    let db_str = db_path
        .to_str()
        .context("sqlite path must be valid UTF-8")?
        .to_owned();
    let topology_str = topology_path
        .to_str()
        .context("topology path must be valid UTF-8")?
        .to_owned();

    let mut processes_spawned = 0usize;

    // 1. Spawn Mesh Coordinator process.
    let (_coord_guard, coord_addr) = spawn_mesh_child(
        &pe_binary,
        "coordinator",
        &[
            "mesh".into(),
            "coordinator".into(),
            "--bind".into(),
            "127.0.0.1:0".into(),
            "--token".into(),
            token.clone(),
            "--db".into(),
            db_str,
            "--cell-size".into(),
            "64".into(),
            "--topology".into(),
            topology_str,
            "--heartbeat-ms".into(),
            "900".into(),
            "--split-seats".into(),
            split_seats_str,
            "--merge-seats".into(),
            "0".into(),
            "--cooldown-ticks".into(),
            "20".into(),
        ],
    )?;
    processes_spawned += 1;

    // 2. Spawn Edge Replication Proxy process.
    let max_clients = DEFAULT_PROXY_MAX_CLIENTS.max(config.seats.saturating_add(64));
    let mut proxy_args = vec![
        "mesh".into(),
        "proxy".into(),
        "--bind".into(),
        "127.0.0.1:0".into(),
        "--coordinator".into(),
        coord_addr.clone(),
        "--token".into(),
        token.clone(),
        "--radius".into(),
        (DEFAULT_PROXY_RADIUS as u32).to_string(),
        "--byte-budget".into(),
        DEFAULT_PROXY_BYTE_BUDGET.to_string(),
        "--max-clients".into(),
        max_clients.to_string(),
    ];
    if config.enable_datagrams {
        proxy_args.push("--datagram".into());
    }
    let (_proxy_guard, proxy_addr) = spawn_mesh_child(&pe_binary, "proxy", &proxy_args)?;
    processes_spawned += 1;

    // 3. Spawn idle standby Shard 2 (hot-split target) and Shard 3 (crash-failover standby).
    let (_shard2_guard, _shard2_addr) = spawn_mesh_child(
        &pe_binary,
        "shard-2-standby",
        &shard_standby_args(&project_str, 2, &coord_addr, &token, &tick_hz_str),
    )?;
    processes_spawned += 1;

    let _shard3_guard = if config.trigger_failover {
        let (guard, _addr) = spawn_mesh_child(
            &pe_binary,
            "shard-3-standby",
            &shard_standby_args(&project_str, 3, &coord_addr, &token, &tick_hz_str),
        )?;
        processes_spawned += 1;
        Some(guard)
    } else {
        None
    };

    // 4. Spawn active Shard 0 (`[-2,0,-1]..=[1,0,1]`).
    let (_shard0_guard, _shard0_addr) = spawn_mesh_child(
        &pe_binary,
        "shard-0",
        &shard_active_args(
            &project_str,
            0,
            "-2,0,-1:1,0,1",
            &coord_addr,
            &token,
            &tick_hz_str,
        ),
    )?;
    processes_spawned += 1;

    // Wait until Proxy connects to Shard 0, then seat Seat 0 on Shard 0 before spawning
    // Shard 1 so Shard 0 reports `seats >= 1` and cannot prematurely cold-merge with an
    // empty Shard 1 before the remaining seats connect.
    wait_for_proxy_shards(&proxy_addr, &[0], PROXY_SHARDS_READY_TIMEOUT)?;

    let ws_url = format!("ws://{proxy_addr}/ws");
    let mut seat0 = connect_and_join_seat(&ws_url, 0)?;
    bootstrap_seat0(&mut seat0, config.tick_hz)?;

    // 5. Spawn active Shard 1 (`[2,0,-1]..=[3,0,1]`) and wait until Proxy connects to both 0 and 1.
    let (mut shard1_guard, _shard1_addr) = spawn_mesh_child(
        &pe_binary,
        "shard-1",
        &shard_active_args(
            &project_str,
            1,
            "2,0,-1:3,0,1",
            &coord_addr,
            &token,
            &tick_hz_str,
        ),
    )?;
    processes_spawned += 1;

    let initial_status = wait_for_proxy_shards(&proxy_addr, &[0, 1], PROXY_SHARDS_READY_TIMEOUT)?;
    let topology_version_start = initial_status
        .get("topologyVersion")
        .and_then(Value::as_u64)
        .unwrap_or(0);

    // 6. Partition remaining seats `1..config.seats` across a compact 8-thread multiplexed pool.
    let worker_count = WORKER_THREADS.min(config.seats.max(1));
    let mut worker_seats: Vec<Vec<u8>> = vec![Vec::new(); worker_count];
    for seat in 1..config.seats {
        worker_seats[seat % worker_count].push(seat as u8);
    }

    let connected_workers = Arc::new(AtomicUsize::new(0));
    let soak_started = Arc::new(AtomicBool::new(false));
    let soak_done = Arc::new(AtomicBool::new(false));
    let abort = Arc::new(AtomicBool::new(false));

    let mut handles = Vec::with_capacity(worker_count);
    let mut seat0_slot = Some(seat0);

    for (idx, assigned_seats) in worker_seats.into_iter().enumerate() {
        let initial_client = if idx == 0 { seat0_slot.take() } else { None };
        let url = ws_url.clone();
        let connected_ref = Arc::clone(&connected_workers);
        let started_ref = Arc::clone(&soak_started);
        let done_ref = Arc::clone(&soak_done);
        let abort_ref = Arc::clone(&abort);
        let handle = thread::Builder::new()
            .name(format!("mesh-soak-ws-{idx}"))
            .spawn(move || {
                run_ws_worker(
                    &url,
                    initial_client,
                    assigned_seats,
                    &connected_ref,
                    &started_ref,
                    &done_ref,
                    &abort_ref,
                )
            })
            .with_context(|| format!("spawn soak websocket worker {idx}"))?;
        handles.push(handle);
    }

    // Wait for every worker to connect and receive `welcome` for all assigned seats.
    let connect_deadline = Instant::now() + Duration::from_secs(30);
    while connected_workers.load(Ordering::Acquire) < worker_count {
        if abort.load(Ordering::Acquire) {
            break;
        }
        if Instant::now() >= connect_deadline {
            abort.store(true, Ordering::Release);
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }

    if abort.load(Ordering::Acquire) {
        soak_done.store(true, Ordering::Release);
        let mut first_err: Option<anyhow::Error> = None;
        for h in handles {
            match h.join() {
                Ok(Ok(_)) => {}
                Ok(Err(e)) if first_err.is_none() => first_err = Some(e),
                Ok(Err(_)) => {}
                Err(_) if first_err.is_none() => {
                    first_err = Some(anyhow!("soak websocket worker panicked"));
                }
                Err(_) => {}
            }
        }
        return Err(first_err.unwrap_or_else(|| {
            anyhow!(
                "timed out connecting {} soak WebSocket clients",
                config.seats
            )
        }));
    }

    // 7. Run timed soak window; trigger mid-soak Shard 1 crash failover if enabled.
    let soak_duration = Duration::from_secs(config.duration_secs);
    let failover_at = Duration::from_secs_f64(config.duration_secs as f64 / 2.0);
    let soak_start = Instant::now();
    soak_started.store(true, Ordering::Release);

    let mut failovers_triggered = 0u64;
    while soak_start.elapsed() < soak_duration && !abort.load(Ordering::Acquire) {
        if config.trigger_failover
            && failovers_triggered == 0
            && soak_start.elapsed() >= failover_at
        {
            shard1_guard.kill_now();
            failovers_triggered = 1;
        }
        let remaining = soak_duration.saturating_sub(soak_start.elapsed());
        thread::sleep(remaining.min(Duration::from_millis(25)));
    }

    let elapsed_secs = soak_start.elapsed().as_secs_f64().max(1e-6);

    // Capture live proxy `/status` while all WebSocket clients are still connected.
    let proxy_status_final = http_get_json(&proxy_addr, "/status", HTTP_STATUS_TIMEOUT)
        .context("fetch final proxy /status")?;
    let topology_version_end = proxy_status_final
        .get("topologyVersion")
        .and_then(Value::as_u64)
        .unwrap_or(topology_version_start);

    // 8. Signal clean worker shutdown and aggregate telemetry.
    soak_done.store(true, Ordering::Release);

    let mut seats_connected = 0usize;
    let mut total_ws_inputs_sent = 0u64;
    let mut total_binary_frames_received = 0u64;
    let mut total_binary_bytes_received = 0u64;
    let mut unexpected_disconnects = 0u64;
    let mut wire_net_id_pops = 0u64;
    let mut all_intervals_ms = Vec::new();

    for h in handles {
        let worker_stats = h
            .join()
            .map_err(|_| anyhow!("soak websocket worker panicked"))??;
        seats_connected += worker_stats.seats_connected;
        total_ws_inputs_sent = total_ws_inputs_sent.saturating_add(worker_stats.inputs_sent);
        total_binary_frames_received =
            total_binary_frames_received.saturating_add(worker_stats.binary_frames_received);
        total_binary_bytes_received =
            total_binary_bytes_received.saturating_add(worker_stats.binary_bytes_received);
        unexpected_disconnects =
            unexpected_disconnects.saturating_add(worker_stats.unexpected_disconnects);
        wire_net_id_pops = wire_net_id_pops.saturating_add(worker_stats.wire_net_id_pops);
        all_intervals_ms.extend(worker_stats.intervals_ms);
    }

    let (p50_ms, p95_ms, max_ms) = compute_interval_percentiles(all_intervals_ms);
    let proxy_bandwidth_bytes_per_sec = total_binary_bytes_received as f64 / elapsed_secs;
    let proxy_bandwidth_mbps = (proxy_bandwidth_bytes_per_sec * 8.0) / 1_000_000.0;

    Ok(SoakReport {
        seats_requested: config.seats,
        seats_connected,
        processes_spawned,
        duration_secs: elapsed_secs,
        total_ws_inputs_sent,
        total_binary_frames_received,
        total_binary_bytes_received,
        proxy_bandwidth_bytes_per_sec,
        proxy_bandwidth_mbps,
        client_frame_interval_p50_ms: p50_ms,
        client_frame_interval_p95_ms: p95_ms,
        client_frame_interval_max_ms: max_ms,
        topology_version_start,
        topology_version_end,
        failovers_triggered,
        unexpected_disconnects,
        wire_net_id_pops,
        proxy_status_final,
    })
}

fn shard_active_args(
    project: &str,
    shard: u16,
    bounds: &str,
    coord_addr: &str,
    token: &str,
    tick_hz: &str,
) -> Vec<String> {
    vec![
        "mesh".into(),
        "shard".into(),
        "--project".into(),
        project.into(),
        "--shard".into(),
        shard.to_string(),
        "--bounds".into(),
        bounds.into(),
        "--bind".into(),
        "127.0.0.1:0".into(),
        "--coordinator".into(),
        coord_addr.into(),
        "--token".into(),
        token.into(),
        "--cell-size".into(),
        "64".into(),
        "--tick-hz".into(),
        tick_hz.into(),
        "--health-ticks".into(),
        "5".into(),
        "--checkpoint-ticks".into(),
        "15".into(),
    ]
}

fn shard_standby_args(
    project: &str,
    shard: u16,
    coord_addr: &str,
    token: &str,
    tick_hz: &str,
) -> Vec<String> {
    vec![
        "mesh".into(),
        "shard".into(),
        "--project".into(),
        project.into(),
        "--shard".into(),
        shard.to_string(),
        "--standby".into(),
        "--bind".into(),
        "127.0.0.1:0".into(),
        "--coordinator".into(),
        coord_addr.into(),
        "--token".into(),
        token.into(),
        "--cell-size".into(),
        "64".into(),
        "--tick-hz".into(),
        tick_hz.into(),
        "--health-ticks".into(),
        "5".into(),
        "--checkpoint-ticks".into(),
        "15".into(),
    ]
}

fn write_initial_topology(path: &Path) -> Result<()> {
    let mut shards = BTreeMap::new();
    shards.insert(
        ShardId(0),
        ShardAssignment {
            shard: ShardId(0),
            bounds: CellBounds::new([-2, 0, -1], [1, 0, 1]),
            address: String::new(),
            epoch: 1,
        },
    );
    shards.insert(
        ShardId(1),
        ShardAssignment {
            shard: ShardId(1),
            bounds: CellBounds::new([2, 0, -1], [3, 0, 1]),
            address: String::new(),
            epoch: 1,
        },
    );
    let topology = MeshTopology {
        version: 1,
        cell_size: DEFAULT_CELL_SIZE,
        shards,
    };
    let bytes = serde_json::to_vec_pretty(&topology).context("serialize initial soak topology")?;
    fs::write(path, bytes).with_context(|| format!("write initial topology to {}", path.display()))
}

fn create_temp_soak_project(dir: &Path) -> Result<()> {
    let mut project = crate::project::template("blank")
        .context("initialize blank project template for soak benchmark")?;
    if let Some(play) = project.game.play.as_mut() {
        play.sdk = None;
    }
    let script = r#"
function step(f) {
  const dt = f.dt || (1 / 60)
  const t = (f.tick || 0) * dt
  const inp = f.input || {}
  const dx = (inp.moveX || 0) * 4.0 * dt
  const dz = (inp.moveZ || 0) * 4.0 * dt
  const actors = {}
  if (f.actors.hero) {
    const p = f.actors.hero.translation
    const nx = Math.max(-116.0, Math.min(-76.0, p[0] + dx + Math.sin(t * 2.1) * 0.08))
    const nz = Math.max(-52.0, Math.min(108.0, p[2] + dz + Math.cos(t * 1.9) * 0.08))
    actors.hero = { translation: [nx, p[1], nz] }
  }
  if (f.actors.npc_west) {
    actors.npc_west = { translation: [-96.0 + Math.sin(t * 1.7) * 4.0, 1.0, 12.0 + Math.cos(t * 1.3) * 4.0] }
  }
  if (f.actors.npc_mid) {
    actors.npc_mid = { translation: [32.0 + Math.sin(t * 1.5) * 4.0, 1.0, -12.0 + Math.cos(t * 1.9) * 4.0] }
  }
  if (f.actors.npc_east) {
    actors.npc_east = { translation: [160.0 + Math.sin(t * 1.4) * 4.0, 1.0, Math.cos(t * 1.6) * 4.0] }
  }
  return { actors }
}
return { step }
"#;
    project
        .scripts
        .insert(project.game.rules.clone(), script.to_owned());
    let extra: Vec<world::Entity> = serde_json::from_value(json!([
        {
            "id": "hero",
            "name": "Soak Hero",
            "components": {
                "Transform": {"translation": [-96.0, 1.0, -40.0]},
                "Body": {"kind": "kinematic", "shape": {"type": "box", "halfExtents": [0.4, 0.9, 0.4]}},
                "Visual": {"kind": "capsule"}
            }
        },
        {
            "id": "npc_west",
            "name": "Soak West Patrol",
            "components": {
                "Transform": {"translation": [-96.0, 1.0, 12.0]},
                "Body": {"kind": "kinematic", "shape": {"type": "box", "halfExtents": [0.4, 0.9, 0.4]}},
                "Visual": {"kind": "capsule"}
            }
        },
        {
            "id": "npc_mid",
            "name": "Soak Mid Patrol",
            "components": {
                "Transform": {"translation": [32.0, 1.0, -12.0]},
                "Body": {"kind": "kinematic", "shape": {"type": "box", "halfExtents": [0.4, 0.9, 0.4]}},
                "Visual": {"kind": "capsule"}
            }
        },
        {
            "id": "npc_east",
            "name": "Soak East Patrol",
            "components": {
                "Transform": {"translation": [160.0, 1.0, 0.0]},
                "Body": {"kind": "kinematic", "shape": {"type": "box", "halfExtents": [0.4, 0.9, 0.4]}},
                "Visual": {"kind": "capsule"}
            }
        }
    ]))
    .context("construct soak scene actors")?;
    project.scene.entities.extend(extra);
    crate::project::write(dir, &project)
        .with_context(|| format!("write temporary soak project to {}", dir.display()))
}

fn spawn_mesh_child(binary: &Path, label: &str, args: &[String]) -> Result<(ChildGuard, String)> {
    let mut child = Command::new(binary)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("spawn {label} process ({})", binary.display()))?;

    let stdout = child
        .stdout
        .take()
        .with_context(|| format!("capture stdout for {label}"))?;
    let stderr = child
        .stderr
        .take()
        .with_context(|| format!("capture stderr for {label}"))?;

    let guard = ChildGuard::new(child);
    let stderr_tail = Arc::new(Mutex::new(Vec::<String>::new()));
    let stderr_sink = Arc::clone(&stderr_tail);
    let _ = thread::Builder::new()
        .name(format!("soak-stderr-{label}"))
        .spawn(move || {
            let reader = BufReader::new(stderr);
            for line in reader.lines().map_while(Result::ok) {
                if let Ok(mut buf) = stderr_sink.lock() {
                    if buf.len() >= MAX_STDERR_LINES {
                        buf.remove(0);
                    }
                    buf.push(line);
                }
            }
        });

    let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<String>>(1);
    let label_owned = label.to_owned();
    let _ = thread::Builder::new()
        .name(format!("soak-stdout-{label}"))
        .spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            let mut sent_ready = false;
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) => {
                        if !sent_ready {
                            let _ = ready_tx.send(Err(anyhow!(
                                "{label_owned} exited before emitting ready banner"
                            )));
                        }
                        break;
                    }
                    Ok(_) => {
                        if !sent_ready
                            && let Ok(val) = serde_json::from_str::<Value>(line.trim())
                            && val.get("ready").and_then(Value::as_bool) == Some(true)
                            && let Some(bind) = val.get("bind").and_then(Value::as_str)
                            && !bind.trim().is_empty()
                        {
                            let _ = ready_tx.send(Ok(bind.trim().to_owned()));
                            sent_ready = true;
                        }
                    }
                    Err(err) => {
                        if !sent_ready {
                            let _ = ready_tx.send(Err(anyhow!(
                                "failed reading stdout from {label_owned}: {err}"
                            )));
                        }
                        break;
                    }
                }
            }
        });

    let bind = match ready_rx.recv_timeout(PROCESS_READY_TIMEOUT) {
        Ok(Ok(bind)) => bind,
        Ok(Err(err)) => {
            let logs = format_stderr_tail(&stderr_tail);
            return Err(err.context(format!("{label} failed to start{logs}")));
        }
        Err(_) => {
            let logs = format_stderr_tail(&stderr_tail);
            bail!(
                "timed out after {}s waiting for {label} readiness banner{logs}",
                PROCESS_READY_TIMEOUT.as_secs()
            );
        }
    };

    Ok((guard, bind))
}

fn format_stderr_tail(stderr_tail: &Arc<Mutex<Vec<String>>>) -> String {
    let Ok(lines) = stderr_tail.lock() else {
        return String::new();
    };
    if lines.is_empty() {
        return String::new();
    }
    format!("\n--- stderr ---\n{}", lines.join("\n"))
}

fn http_get_json(addr: &str, path: &str, timeout: Duration) -> Result<Value> {
    let sock_addr = addr
        .to_socket_addrs()
        .with_context(|| format!("resolve HTTP target {addr}"))?
        .next()
        .with_context(|| format!("no socket address resolved for {addr}"))?;
    let mut tcp = TcpStream::connect_timeout(&sock_addr, timeout)
        .with_context(|| format!("connect HTTP {addr}{path}"))?;
    tcp.set_read_timeout(Some(timeout))?;
    tcp.set_write_timeout(Some(timeout))?;
    write!(
        tcp,
        "GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
    )?;
    tcp.flush()?;

    let mut raw = Vec::new();
    tcp.read_to_end(&mut raw)?;
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .context("malformed HTTP response missing header terminator")?;
    let head = std::str::from_utf8(&raw[..split]).context("non-UTF-8 HTTP status line")?;
    let status_code = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .context("missing HTTP status code")?;
    ensure!(
        status_code == 200,
        "GET {addr}{path} returned HTTP {status_code}"
    );
    serde_json::from_slice(&raw[split + 4..])
        .with_context(|| format!("parse JSON response from GET {addr}{path}"))
}

fn wait_for_proxy_shards(
    proxy_addr: &str,
    required_shards: &[u16],
    timeout: Duration,
) -> Result<Value> {
    let deadline = Instant::now() + timeout;
    let mut last_status = Value::Null;
    while Instant::now() < deadline {
        if let Ok(status) = http_get_json(proxy_addr, "/status", Duration::from_secs(1)) {
            let connected: Vec<u16> = status
                .get("connectedShards")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_u64().and_then(|n| u16::try_from(n).ok()))
                        .collect()
                })
                .unwrap_or_default();
            if required_shards.iter().all(|s| connected.contains(s)) {
                return Ok(status);
            }
            last_status = status;
        }
        thread::sleep(Duration::from_millis(20));
    }
    bail!(
        "timed out waiting for proxy at {proxy_addr} to connect shards {required_shards:?}; last status: {last_status}"
    )
}

/// Deterministic spawn position inside Shard 0 (`[-2,0,-1]..=[1,0,1]` at `cellSize = 64.0`),
/// distributed evenly across all four X-cells so heatmap-balanced hot-split bisects 50/50.
fn seat_spawn_pos(seat: usize) -> [f32; 3] {
    const CELL_X_CENTERS: [f32; 4] = [-96.0, 96.0, -32.0, 32.0];
    let base_x = CELL_X_CENTERS[seat % 4];
    let slot = seat / 4;
    let jitter_x = ((slot % 9) as f32 - 4.0) * 2.5;
    let z = -40.0 + ((slot * 7) % 57) as f32 * 2.5;
    [base_x + jitter_x, 1.0, z]
}

fn set_stream_nonblocking(stream: &ClientStream, nonblocking: bool) -> io::Result<()> {
    match stream {
        ClientStream::Plain(tcp) => tcp.set_nonblocking(nonblocking),
        ClientStream::Tls(tls) => tls.sock.set_nonblocking(nonblocking),
    }
}

struct WsSeatClient {
    seat: u8,
    stream: ClientStream,
    parser: FrameParser,
    write_buf: Vec<u8>,
    write_offset: usize,
    next_seq: u32,
    next_input_at: Instant,
    last_binary_frame_at: Option<Instant>,
    name_to_wire_id: BTreeMap<String, u32>,
    closed: bool,
}

#[derive(Default)]
struct WorkerStats {
    seats_connected: usize,
    inputs_sent: u64,
    binary_frames_received: u64,
    binary_bytes_received: u64,
    unexpected_disconnects: u64,
    wire_net_id_pops: u64,
    intervals_ms: Vec<f64>,
}

fn connect_and_join_seat(ws_url: &str, seat: u8) -> Result<WsSeatClient> {
    let mut last_err = None;
    let mut connected = None;
    for attempt in 0..3 {
        match connect_ws(ws_url, &[], WS_CONNECT_TIMEOUT) {
            Ok(pair) => {
                connected = Some(pair);
                break;
            }
            Err(err) => {
                last_err = Some(err);
                if attempt < 2 {
                    thread::sleep(Duration::from_millis(50));
                }
            }
        }
    }
    let (mut stream, leftover) = connected.ok_or_else(|| {
        last_err.unwrap_or_else(|| anyhow!("failed to connect seat {seat} to {ws_url}"))
    })?;
    stream.set_read_timeout(Some(WS_CONNECT_TIMEOUT))?;
    stream.set_write_timeout(Some(WS_CONNECT_TIMEOUT))?;

    let mut parser = FrameParser::new(WS_MAX_FRAME_BYTES, false);
    if !leftover.is_empty() {
        parser.push(&leftover);
    }

    let pos = seat_spawn_pos(usize::from(seat));
    let join = json!({
        "op": "join",
        "client": format!("soak-{seat}"),
        "seat": seat,
        "pos": pos,
        "radius": DEFAULT_PROXY_RADIUS,
        "binary": true,
    })
    .to_string();
    write_frame(&mut stream, Opcode::Text, join.as_bytes(), true)
        .with_context(|| format!("send join for seat {seat}"))?;

    let mut name_to_wire_id = BTreeMap::new();
    let welcome_deadline = Instant::now() + WS_CONNECT_TIMEOUT;
    let mut welcomed = false;
    while !welcomed && Instant::now() < welcome_deadline {
        let Some(frame) = parser
            .read_next(&mut stream)
            .with_context(|| format!("await welcome for seat {seat}"))?
        else {
            bail!("websocket closed before welcome for seat {seat}");
        };
        match frame.opcode {
            Opcode::Text => {
                let msg: Value = serde_json::from_slice(&frame.payload)
                    .with_context(|| format!("parse welcome JSON for seat {seat}"))?;
                match msg.get("op").and_then(Value::as_str) {
                    Some("welcome") => welcomed = true,
                    Some("error") => bail!("proxy rejected join for seat {seat}: {msg}"),
                    _ => {}
                }
            }
            Opcode::Binary => {
                let decoded = decode_delta(&frame.payload)
                    .with_context(|| format!("decode early 0xB1 delta for seat {seat}"))?;
                for (wire_id, name) in decoded.names {
                    name_to_wire_id.insert(name, wire_id);
                }
            }
            Opcode::Ping => {
                write_frame(&mut stream, Opcode::Pong, &frame.payload, true)?;
            }
            Opcode::Pong => {}
            Opcode::Close => bail!("websocket received Close before welcome for seat {seat}"),
        }
    }
    ensure!(welcomed, "timed out waiting for welcome on seat {seat}");

    set_stream_nonblocking(&stream, true)
        .with_context(|| format!("enable nonblocking mode on seat {seat}"))?;

    let stagger = Duration::from_millis((u64::from(seat) * 7) % 100);
    Ok(WsSeatClient {
        seat,
        stream,
        parser,
        write_buf: Vec::new(),
        write_offset: 0,
        next_seq: 1,
        next_input_at: Instant::now() + stagger,
        last_binary_frame_at: None,
        name_to_wire_id,
        closed: false,
    })
}

fn bootstrap_seat0(seat0: &mut WsSeatClient, tick_hz: u32) -> Result<()> {
    // Wait until Seat 0 receives at least one 0xB1 frame and Shard 0 has subsequently
    // ticked >= 6 ticks so it is guaranteed to have published `ShardHealth { seats: 1 }`
    // to the Coordinator before Shard 1 spawns.
    let min_health_wait = Duration::from_millis((6_000u64 / u64::from(tick_hz.max(1))).max(80));
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut got_frame_at: Option<Instant> = None;
    let mut read_buf = [0u8; 8192];
    let dummy_done = AtomicBool::new(false);
    let mut scratch_stats = WorkerStats::default();

    while Instant::now() < deadline {
        let before = scratch_stats.binary_frames_received;
        let _ = poll_client_nonblocking(
            seat0,
            &mut read_buf,
            true,
            false,
            &mut scratch_stats,
            &dummy_done,
        )?;
        if got_frame_at.is_none() && scratch_stats.binary_frames_received > before {
            got_frame_at = Some(Instant::now());
        }
        ensure!(
            !seat0.closed,
            "seat 0 unexpectedly disconnected during cluster bootstrap"
        );
        if got_frame_at.is_some_and(|at| at.elapsed() >= min_health_wait) {
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    seat0.last_binary_frame_at = None;
    Ok(())
}

fn run_ws_worker(
    ws_url: &str,
    initial_client: Option<WsSeatClient>,
    seats_to_connect: Vec<u8>,
    connected_workers: &AtomicUsize,
    soak_started: &AtomicBool,
    soak_done: &AtomicBool,
    abort: &AtomicBool,
) -> Result<WorkerStats> {
    run_ws_worker_inner(
        ws_url,
        initial_client,
        seats_to_connect,
        connected_workers,
        soak_started,
        soak_done,
        abort,
    )
    .inspect_err(|_| abort.store(true, Ordering::Release))
}

fn run_ws_worker_inner(
    ws_url: &str,
    initial_client: Option<WsSeatClient>,
    seats_to_connect: Vec<u8>,
    connected_workers: &AtomicUsize,
    soak_started: &AtomicBool,
    soak_done: &AtomicBool,
    abort: &AtomicBool,
) -> Result<WorkerStats> {
    let mut stats = WorkerStats::default();
    let mut clients =
        Vec::with_capacity(seats_to_connect.len() + usize::from(initial_client.is_some()));
    if let Some(c) = initial_client {
        clients.push(c);
        stats.seats_connected += 1;
    }

    let mut read_buf = [0u8; 16_384];

    // Phase 1: Connect and join all seats owned by this worker thread.
    for seat in seats_to_connect {
        if abort.load(Ordering::Acquire) {
            return Ok(stats);
        }
        for existing in &mut clients {
            let _ = poll_client_nonblocking(
                existing,
                &mut read_buf,
                false,
                false,
                &mut stats,
                soak_done,
            )?;
        }
        let client = connect_and_join_seat(ws_url, seat)?;
        clients.push(client);
        stats.seats_connected += 1;
    }

    connected_workers.fetch_add(1, Ordering::AcqRel);

    // Phase 2: Keep sockets drained while sibling workers finish connecting.
    while !soak_started.load(Ordering::Acquire)
        && !soak_done.load(Ordering::Acquire)
        && !abort.load(Ordering::Acquire)
    {
        let mut active = false;
        for client in &mut clients {
            if poll_client_nonblocking(client, &mut read_buf, false, false, &mut stats, soak_done)?
            {
                active = true;
            }
        }
        if !active {
            thread::sleep(Duration::from_millis(1));
        }
    }

    // Reset per-client arrival timestamps right as the measured window starts.
    let window_start = Instant::now();
    for client in &mut clients {
        client.last_binary_frame_at = None;
        let stagger = Duration::from_millis((u64::from(client.seat) * 7) % 100);
        client.next_input_at = window_start + stagger;
    }

    // Phase 3: Timed soak loop — send periodic compact 0xB2 inputs & decode every 0xB1 delta.
    while !soak_done.load(Ordering::Acquire) && !abort.load(Ordering::Acquire) {
        let mut active = false;
        for client in &mut clients {
            if poll_client_nonblocking(client, &mut read_buf, true, true, &mut stats, soak_done)? {
                active = true;
            }
        }
        if !active {
            thread::sleep(Duration::from_millis(1));
        }
    }

    // Phase 4: Clean shutdown of all client sockets.
    for client in &mut clients {
        if !client.closed {
            let _ = set_stream_nonblocking(&client.stream, false);
            let _ = client
                .stream
                .set_write_timeout(Some(Duration::from_millis(50)));
            write_close(&mut client.stream, 1000, true);
            client.stream.shutdown();
            client.closed = true;
        }
    }

    Ok(stats)
}

fn poll_client_nonblocking(
    client: &mut WsSeatClient,
    read_buf: &mut [u8],
    measure: bool,
    send_inputs: bool,
    stats: &mut WorkerStats,
    soak_done: &AtomicBool,
) -> Result<bool> {
    if client.closed {
        return Ok(false);
    }

    let mut did_work = false;

    // 1. Enqueue periodic compact 0xB2 input frames into the client's outbound buffer.
    if send_inputs {
        let now = Instant::now();
        if now >= client.next_input_at && client.write_buf.len() < MAX_WRITE_BUF_BYTES {
            let dir: i16 = if (client.next_seq & 1) == 0 {
                250
            } else {
                -250
            };
            let mut axes = BTreeMap::new();
            axes.insert("moveX".to_owned(), dir);
            axes.insert("moveZ".to_owned(), -dir / 2);
            let payload =
                encode_compact_seat_input(client.seat, client.next_seq, client.next_seq, &axes);
            write_frame(&mut client.write_buf, Opcode::Binary, &payload, true)?;
            client.next_seq = client.next_seq.saturating_add(1);
            client.next_input_at = now + INPUT_INTERVAL;
            stats.inputs_sent = stats.inputs_sent.saturating_add(1);
            did_work = true;
        }
    }

    // 2. Non-blocking flush of queued outbound WebSocket frames.
    if flush_client_writes(client, stats, soak_done) {
        did_work = true;
    }
    if client.closed {
        return Ok(did_work);
    }

    // 3. Non-blocking drain of inbound WebSocket bytes and full 0xB1 validation.
    for _ in 0..8 {
        match client.stream.read(read_buf) {
            Ok(0) => {
                if !soak_done.load(Ordering::Acquire) {
                    stats.unexpected_disconnects = stats.unexpected_disconnects.saturating_add(1);
                }
                client.closed = true;
                return Ok(true);
            }
            Ok(n) => {
                did_work = true;
                client.parser.push(&read_buf[..n]);
                if n < read_buf.len() {
                    break;
                }
            }
            Err(err)
                if err.kind() == io::ErrorKind::WouldBlock
                    || err.kind() == io::ErrorKind::Interrupted =>
            {
                break;
            }
            Err(_) => {
                if !soak_done.load(Ordering::Acquire) {
                    stats.unexpected_disconnects = stats.unexpected_disconnects.saturating_add(1);
                }
                client.closed = true;
                return Ok(true);
            }
        }
    }

    loop {
        match client.parser.next_frame() {
            Ok(Some(frame)) => {
                did_work = true;
                match frame.opcode {
                    Opcode::Binary => {
                        let decoded = decode_delta(&frame.payload).with_context(|| {
                            format!("decode 0xB1 binary delta frame on seat {}", client.seat)
                        })?;
                        for (wire_id, name) in decoded.names {
                            if let Some(&prev_id) = client.name_to_wire_id.get(&name)
                                && prev_id != wire_id
                            {
                                stats.wire_net_id_pops = stats.wire_net_id_pops.saturating_add(1);
                            }
                            client.name_to_wire_id.insert(name, wire_id);
                        }
                        if measure && !soak_done.load(Ordering::Acquire) {
                            let now = Instant::now();
                            if let Some(prev) = client.last_binary_frame_at {
                                let dt_ms =
                                    now.saturating_duration_since(prev).as_secs_f64() * 1000.0;
                                stats.intervals_ms.push(dt_ms);
                            }
                            client.last_binary_frame_at = Some(now);
                            stats.binary_frames_received =
                                stats.binary_frames_received.saturating_add(1);
                            stats.binary_bytes_received = stats
                                .binary_bytes_received
                                .saturating_add(frame.payload.len() as u64);
                        }
                    }
                    Opcode::Ping => {
                        if client.write_buf.len() < MAX_WRITE_BUF_BYTES {
                            write_frame(&mut client.write_buf, Opcode::Pong, &frame.payload, true)?;
                            let _ = flush_client_writes(client, stats, soak_done);
                        }
                    }
                    Opcode::Text | Opcode::Pong => {}
                    Opcode::Close => {
                        if !soak_done.load(Ordering::Acquire) {
                            stats.unexpected_disconnects =
                                stats.unexpected_disconnects.saturating_add(1);
                        }
                        client.closed = true;
                        break;
                    }
                }
            }
            Ok(None) => break,
            Err(err) => {
                if !soak_done.load(Ordering::Acquire) {
                    stats.unexpected_disconnects = stats.unexpected_disconnects.saturating_add(1);
                }
                client.closed = true;
                return Err(anyhow!(
                    "websocket protocol framing error on seat {}: {err}",
                    client.seat
                ));
            }
        }
    }

    Ok(did_work)
}

fn flush_client_writes(
    client: &mut WsSeatClient,
    stats: &mut WorkerStats,
    soak_done: &AtomicBool,
) -> bool {
    let mut wrote_any = false;
    while client.write_offset < client.write_buf.len() {
        match client
            .stream
            .write(&client.write_buf[client.write_offset..])
        {
            Ok(0) => {
                if !soak_done.load(Ordering::Acquire) {
                    stats.unexpected_disconnects = stats.unexpected_disconnects.saturating_add(1);
                }
                client.closed = true;
                break;
            }
            Ok(n) => {
                client.write_offset += n;
                wrote_any = true;
            }
            Err(err)
                if err.kind() == io::ErrorKind::WouldBlock
                    || err.kind() == io::ErrorKind::Interrupted =>
            {
                break;
            }
            Err(_) => {
                if !soak_done.load(Ordering::Acquire) {
                    stats.unexpected_disconnects = stats.unexpected_disconnects.saturating_add(1);
                }
                client.closed = true;
                break;
            }
        }
    }
    if client.write_offset >= client.write_buf.len() {
        client.write_buf.clear();
        client.write_offset = 0;
    }
    wrote_any
}

fn compute_interval_percentiles(mut samples: Vec<f64>) -> (f64, f64, f64) {
    samples.retain(|v| v.is_finite() && *v >= 0.0);
    if samples.is_empty() {
        return (0.0, 0.0, 0.0);
    }
    samples.sort_by(f64::total_cmp);
    let p50 = percentile_from_sorted(&samples, 0.50);
    let p95 = percentile_from_sorted(&samples, 0.95);
    let max = *samples.last().unwrap_or(&0.0);
    (p50, p95, max)
}

fn percentile_from_sorted(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let clamped = p.clamp(0.0, 1.0);
    let rank = (clamped * sorted.len() as f64).ceil() as usize;
    let idx = rank.saturating_sub(1).min(sorted.len() - 1);
    sorted[idx]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(args: &[&str]) -> Vec<String> {
        args.iter().map(|v| (*v).to_owned()).collect()
    }

    #[test]
    fn parse_soak_args_defaults_and_overrides() {
        assert_eq!(
            parse_soak_args(&[]).unwrap(),
            SoakCliAction::Run(SoakConfig::default())
        );

        let parsed = parse_soak_args(&s(&[
            "--seats",
            "240",
            "--duration-seconds",
            "12",
            "--tick-hz",
            "30",
            "--split-seats",
            "100",
            "--datagram",
            "--no-failover",
            "--project",
            "/tmp/soak-world",
        ]))
        .unwrap();
        assert_eq!(
            parsed,
            SoakCliAction::Run(SoakConfig {
                seats: 240,
                duration_secs: 12,
                tick_hz: 30,
                split_seats: 100,
                trigger_failover: false,
                enable_datagrams: true,
                pe_binary: None,
                project_dir: Some(PathBuf::from("/tmp/soak-world")),
            })
        );
    }

    #[test]
    fn parse_soak_args_handles_help_and_rejects_invalid_inputs() {
        assert_eq!(
            parse_soak_args(&s(&["--help"])).unwrap(),
            SoakCliAction::Help(SOAK_USAGE)
        );
        assert_eq!(
            parse_soak_args(&s(&["-h"])).unwrap(),
            SoakCliAction::Help(SOAK_USAGE)
        );
        assert_eq!(
            parse_soak_args(&s(&["--seats", "64", "--help"])).unwrap(),
            SoakCliAction::Help(SOAK_USAGE)
        );

        assert!(parse_soak_args(&s(&["--seats", "0"])).is_err());
        assert!(parse_soak_args(&s(&["--seats", "255"])).is_err());
        assert!(parse_soak_args(&s(&["--duration-seconds", "0"])).is_err());
        assert!(parse_soak_args(&s(&["--tick-hz", "0"])).is_err());
        assert!(parse_soak_args(&s(&["--tick-hz", "241"])).is_err());
        assert!(parse_soak_args(&s(&["--split-seats", "0"])).is_err());
        assert!(parse_soak_args(&s(&["--project"])).is_err());
        assert!(parse_soak_args(&s(&["--unknown-flag"])).is_err());
    }

    #[test]
    fn percentile_math_handles_empty_single_unsorted_and_non_finite_samples() {
        assert_eq!(compute_interval_percentiles(vec![]), (0.0, 0.0, 0.0));
        assert_eq!(
            compute_interval_percentiles(vec![f64::NAN, f64::INFINITY, -1.0]),
            (0.0, 0.0, 0.0)
        );
        assert_eq!(compute_interval_percentiles(vec![16.5]), (16.5, 16.5, 16.5));

        let mut samples: Vec<f64> = (1..=100).rev().map(f64::from).collect();
        samples.push(f64::NAN);
        let (p50, p95, max) = compute_interval_percentiles(samples);
        assert_eq!(p50, 50.0);
        assert_eq!(p95, 95.0);
        assert_eq!(max, 100.0);
    }

    #[test]
    fn seat_spawn_positions_distribute_evenly_across_shard0_x_cells() {
        let shard0_bounds = CellBounds::new([-2, 0, -1], [1, 0, 1]);
        let mut x_counts: BTreeMap<i32, usize> = BTreeMap::new();
        for seat in 0..204 {
            let pos = seat_spawn_pos(seat);
            let cell = CellBounds::cell_of_pos(pos, DEFAULT_CELL_SIZE);
            assert!(
                shard0_bounds.contains_cell(cell),
                "seat {seat} pos {pos:?} mapped to cell {cell:?} outside shard 0 bounds"
            );
            *x_counts.entry(cell[0]).or_insert(0) += 1;
        }
        assert_eq!(x_counts.len(), 4);
        for cx in -2..=1 {
            assert_eq!(
                x_counts.get(&cx).copied(),
                Some(51),
                "expected 51 seats in X-cell {cx}"
            );
        }
    }

    #[test]
    fn temp_soak_project_writes_reads_compiles_and_steps_cleanly() {
        let tmp = TempDirGuard::new("pe-mesh-soak-proj-test").unwrap();
        let dir = tmp.path().join("project");
        create_temp_soak_project(&dir).unwrap();
        let loaded = crate::project::read(&dir).unwrap();
        let code = crate::project::compile(&loaded).unwrap();
        let mut run = crate::project::run(&loaded, &code, loaded.game.seed, 0).unwrap();
        for _ in 0..5 {
            run.step().unwrap();
        }
        let play = run.state.play.as_ref().expect("play state");
        assert!(play.poses.contains_key("hero"));
        assert!(play.poses.contains_key("npc_west"));
        assert!(play.poses.contains_key("npc_mid"));
        assert!(play.poses.contains_key("npc_east"));
    }
}
