//! Live Phase 3 & Phase 5 simulation shard runtime (`ShardServer`).
//!
//! Drives a real `world::Run` + `TickSlab` + `MeshShard` state machine over authenticated
//! framed TCP (`MeshListener` / `MeshConnection`) with:
//! - Periodic 1-cell border-ghost streaming across adjacent shard seams and live kinematic
//!   ghost injection into `world::Run` via `world::network_view::sync_border_ghosts`.
//! - Hysteresis-guarded seam crossings and active `RebalancePlan::{Split, Merge}` drains
//!   using atomic `HandoffOffer` / `HandoffAck` / `HandoffReject` subtree transfers.
//! - Bidirectional Psychoscript cross-shard intent delivery (`__meshInbox` / `__meshOutbox`).
//! - Edge Replication Proxy subscriptions (`ProxySubscribe`, `RequestSpawn`/`SpawnAck`,
//!   `SeatInput`, `SlabFrame`, and `SeatOwnerChanged` broadcasts).
//! - Coordinator heartbeat telemetry (`ShardHealth`), periodic subtree checkpoints
//!   (`CheckpointBatch`), and Phase 5 crash-recovery hydration (`RecoverEntities`).

use super::{
    protocol::{
        CellBounds, CrossShardIntent, EntitySubtreeSnapshot, ForwardedInput, GlobalNetId,
        HandoffReject, MeshEntity, MeshEvent, MeshMessage, MeshTopology, RebalancePlan, ShardId,
        SubtreeEntityRecord,
    },
    shard::{
        DEFAULT_HALO_CELLS, DEFAULT_HYSTERESIS_M, EntityOwnership, MeshShard, MeshShardConfig,
    },
    snapshot_from_world_subtree,
    tls::MeshS2sTls,
    transport::{MeshConnection, MeshListener},
    world_subtree_from_snapshot,
};
use crate::slab::{
    TickSlab, dequantize_pos, dequantize_scale, unpack_quat_smallest_three,
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use world::{
    Action, Body, BodyAction, BodyKind, Command, Presentation, Project, Run, Shape, cook_rules,
    network_view::{
        BorderGhostPose, INPUT_RECORD_V2, WorldSubtree, WorldSubtreeEntity,
        drain_mesh_inbox_intents, drain_mesh_outbox_intents, effective_entity_visibility,
        entity_team, export_subtree, import_subtree, parent_map, parse_controls,
        push_mesh_inbox_intent, remove_exported_subtree, remove_subtree_with_project,
        sync_border_ghosts,
    },
    valid_id,
};

const ACCEPT_HANDSHAKE_TIMEOUT: Duration = Duration::from_millis(500);
const COORDINATOR_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const NEIGHBOR_CONNECT_TIMEOUT: Duration = Duration::from_millis(500);
const RECONNECT_BACKOFF: Duration = Duration::from_millis(100);
const IDLE_POLL_SLEEP: Duration = Duration::from_millis(2);
const MAX_ACCEPTS_PER_POLL: usize = 16;
const MAX_MESSAGES_PER_PEER_PER_POLL: usize = 64;
const TICK_MS_WINDOW: usize = 64;
const HANDOFF_TIMEOUT_TICKS: u32 = 120;
const DEFAULT_HEALTH_INTERVAL_TICKS: u32 = 15;
const DEFAULT_CHECKPOINT_INTERVAL_TICKS: u32 = 30;
const DEFAULT_GHOST_RADIUS_M: f32 = 0.5;

/// Runtime configuration for launching a live `ShardServer`.
#[derive(Clone)]
pub struct ShardServerConfig {
    pub shard_id: ShardId,
    pub bind_addr: String,
    pub coordinator_addr: Option<String>,
    pub token: String,
    pub initial_topology: MeshTopology,
    pub project: Project,
    pub compiled_rules: Option<Vec<u8>>,
    pub seed: u32,
    pub tick_interval: Duration,
    pub health_interval_ticks: u32,
    pub checkpoint_interval_ticks: u32,
    pub hysteresis_m: f32,
    pub halo_cells: i32,
    pub initial_actor_seats: BTreeMap<String, u8>,
    pub s2s_tls: Option<MeshS2sTls>,
}

impl ShardServerConfig {
    /// Construct a shard server configuration with standard 60 Hz simulation defaults.
    pub fn new(
        shard_id: ShardId,
        bind_addr: impl Into<String>,
        token: impl Into<String>,
        initial_topology: MeshTopology,
        project: Project,
    ) -> Self {
        Self {
            shard_id,
            bind_addr: bind_addr.into(),
            coordinator_addr: None,
            token: token.into(),
            initial_topology,
            project,
            compiled_rules: None,
            seed: 1,
            tick_interval: Duration::from_millis(16),
            health_interval_ticks: DEFAULT_HEALTH_INTERVAL_TICKS,
            checkpoint_interval_ticks: DEFAULT_CHECKPOINT_INTERVAL_TICKS,
            hysteresis_m: DEFAULT_HYSTERESIS_M,
            halo_cells: DEFAULT_HALO_CELLS,
            initial_actor_seats: BTreeMap::new(),
            s2s_tls: None,
        }
    }
}

/// Live operational telemetry snapshot returned by `ShardHandle::status()`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShardStatus {
    pub shard_id: ShardId,
    pub tick: u32,
    pub topology_version: u64,
    pub bounds: CellBounds,
    pub owned_entities: usize,
    pub ghost_entities: usize,
    pub handoffs_completed: u64,
    pub handoffs_received: u64,
    pub intents_processed: u64,
    pub recoveries_applied: u64,
    pub subscribed_proxies: usize,
}

enum ShardCommand {
    EnqueueCommand {
        cmd: Command,
        reply: Sender<Result<()>>,
    },
    RegisterOwnedActor {
        actor_id: String,
        global_id: GlobalNetId,
        owner_seat: Option<u8>,
        reply: Sender<Result<()>>,
    },
    StepTicks {
        ticks: u32,
        reply: Sender<Result<ShardStatus>>,
    },
    UpdateTopology {
        topology: MeshTopology,
        reply: Sender<Result<()>>,
    },
    SnapshotActors {
        reply: Sender<BTreeMap<String, [f32; 3]>>,
    },
    TrackedGhosts {
        reply: Sender<BTreeSet<String>>,
    },
    OwnedActorIds {
        reply: Sender<BTreeSet<String>>,
    },
}

/// Control handle for a live `ShardServer` background thread.
pub struct ShardHandle {
    addr: SocketAddr,
    shard_id: ShardId,
    stop: Arc<AtomicBool>,
    status: Arc<Mutex<ShardStatus>>,
    cmd_tx: Sender<ShardCommand>,
    thread: Option<JoinHandle<()>>,
}

impl ShardHandle {
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn shard_id(&self) -> ShardId {
        self.shard_id
    }

    pub fn status(&self) -> ShardStatus {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Enqueue a deterministic `world::Command` directly into this shard's live `world::Run`.
    pub fn enqueue_command(&self, cmd: Command) -> Result<()> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.cmd_tx
            .send(ShardCommand::EnqueueCommand {
                cmd,
                reply: reply_tx,
            })
            .map_err(|_| {
                anyhow!(
                    "shard {:?} runtime thread is no longer running",
                    self.shard_id
                )
            })?;
        reply_rx.recv().map_err(|_| {
            anyhow!(
                "shard {:?} stopped before acknowledging command",
                self.shard_id
            )
        })?
    }

    /// Bind an actor ID to a specific `GlobalNetId` and register it as locally owned on this shard.
    pub fn register_owned_actor(
        &self,
        actor_id: String,
        global_id: GlobalNetId,
        owner_seat: Option<u8>,
    ) -> Result<()> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.cmd_tx
            .send(ShardCommand::RegisterOwnedActor {
                actor_id,
                global_id,
                owner_seat,
                reply: reply_tx,
            })
            .map_err(|_| {
                anyhow!(
                    "shard {:?} runtime thread is no longer running",
                    self.shard_id
                )
            })?;
        reply_rx.recv().map_err(|_| {
            anyhow!(
                "shard {:?} stopped before registering owned actor",
                self.shard_id
            )
        })?
    }

    /// Immediately advance this shard by `ticks` simulation ticks (processing network I/O between ticks).
    pub fn step_ticks(&self, ticks: u32) -> Result<ShardStatus> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.cmd_tx
            .send(ShardCommand::StepTicks {
                ticks,
                reply: reply_tx,
            })
            .map_err(|_| {
                anyhow!(
                    "shard {:?} runtime thread is no longer running",
                    self.shard_id
                )
            })?;
        reply_rx
            .recv()
            .map_err(|_| anyhow!("shard {:?} stopped during step_ticks", self.shard_id))?
    }

    /// Install an updated `MeshTopology` locally (useful when operating without a coordinator).
    pub fn update_topology(&self, topology: MeshTopology) -> Result<()> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.cmd_tx
            .send(ShardCommand::UpdateTopology {
                topology,
                reply: reply_tx,
            })
            .map_err(|_| {
                anyhow!(
                    "shard {:?} runtime thread is no longer running",
                    self.shard_id
                )
            })?;
        reply_rx.recv().map_err(|_| {
            anyhow!(
                "shard {:?} stopped before applying topology update",
                self.shard_id
            )
        })?
    }

    /// Snapshot live world translations of all poses currently present in `world::Run` (owned + ghosts).
    pub fn snapshot_actors(&self) -> Result<BTreeMap<String, [f32; 3]>> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.cmd_tx
            .send(ShardCommand::SnapshotActors { reply: reply_tx })
            .map_err(|_| {
                anyhow!(
                    "shard {:?} runtime thread is no longer running",
                    self.shard_id
                )
            })?;
        reply_rx
            .recv()
            .map_err(|_| anyhow!("shard {:?} stopped before returning actors", self.shard_id))
    }

    /// Return actor IDs currently mirrored as kinematic border ghosts inside this shard's `world::Run`.
    pub fn tracked_ghosts(&self) -> Result<BTreeSet<String>> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.cmd_tx
            .send(ShardCommand::TrackedGhosts { reply: reply_tx })
            .map_err(|_| {
                anyhow!(
                    "shard {:?} runtime thread is no longer running",
                    self.shard_id
                )
            })?;
        reply_rx.recv().map_err(|_| {
            anyhow!(
                "shard {:?} stopped before returning tracked ghosts",
                self.shard_id
            )
        })
    }

    /// Return actor IDs currently tracked as authoritatively `Owned` by this shard.
    pub fn owned_actor_ids(&self) -> Result<BTreeSet<String>> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.cmd_tx
            .send(ShardCommand::OwnedActorIds { reply: reply_tx })
            .map_err(|_| {
                anyhow!(
                    "shard {:?} runtime thread is no longer running",
                    self.shard_id
                )
            })?;
        reply_rx.recv().map_err(|_| {
            anyhow!(
                "shard {:?} stopped before returning owned actors",
                self.shard_id
            )
        })
    }

    /// Gracefully stop the shard server thread and wait for it to join.
    pub fn shutdown(mut self) {
        self.stop_and_join();
    }

    fn stop_and_join(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for ShardHandle {
    fn drop(&mut self) {
        self.stop_and_join();
    }
}

struct NeighborConn {
    dialed_addr: Option<String>,
    conn: MeshConnection,
}

struct PendingOutgoingHandoff {
    root_gid: GlobalNetId,
    started_tick: u32,
    subtree: WorldSubtree,
}

struct ShardRuntime {
    shard_id: ShardId,
    local_addr: SocketAddr,
    token: String,
    coordinator_addr: Option<String>,
    s2s_tls: Option<MeshS2sTls>,
    project: Project,
    tick_interval: Duration,
    health_interval_ticks: u32,
    checkpoint_interval_ticks: u32,
    initial_actor_seats: BTreeMap<String, u8>,

    run: Run,
    slab: TickSlab,
    mesh_shard: MeshShard,
    topology: MeshTopology,
    listener: MeshListener,

    coordinator_conn: Option<MeshConnection>,
    coordinator_retry_at: Option<Instant>,
    neighbor_conns: BTreeMap<ShardId, Vec<NeighborConn>>,
    neighbor_retry_at: BTreeMap<ShardId, Instant>,
    proxy_conns: BTreeMap<String, MeshConnection>,
    unclassified_conns: BTreeMap<u64, MeshConnection>,
    next_conn_id: u64,

    actor_to_global: BTreeMap<String, GlobalNetId>,
    global_to_actor: BTreeMap<GlobalNetId, String>,
    next_local_id: u32,
    seat_to_actor: BTreeMap<u8, String>,
    seat_to_global: BTreeMap<u8, GlobalNetId>,
    tracked_ghosts: BTreeSet<String>,

    pending_outgoing_handoffs: BTreeMap<u64, PendingOutgoingHandoff>,
    pending_slab_removals: Vec<GlobalNetId>,
    seat_axes: BTreeMap<u8, Map<String, Value>>,
    seat_axes_dirty: bool,
    next_cmd_seq: u64,

    tick: u32,
    last_event_idx: usize,
    tick_ms_samples: VecDeque<f32>,
    handoffs_completed: u64,
    handoffs_received: u64,
    intents_processed: u64,
    recoveries_applied: u64,

    stop: Arc<AtomicBool>,
    shared_status: Arc<Mutex<ShardStatus>>,
    cmd_rx: Receiver<ShardCommand>,
}

/// Start a live `ShardServer` thread driving `world::Run`, `TickSlab`, and `MeshShard` over TCP.
pub fn start_shard_server(config: ShardServerConfig) -> Result<ShardHandle> {
    let rules_bytecode = resolve_rules_bytecode(&config)?;

    let mut topology = config.initial_topology.clone();
    if !topology.cell_size.is_finite() || topology.cell_size <= 0.0 {
        topology.cell_size = 64.0;
    }

    let mut listener = MeshListener::bind_with_tls(
        &config.bind_addr,
        &config.token,
        topology.clone(),
        config.s2s_tls.as_ref().map(|t| t.server.clone()),
    )
    .with_context(|| {
        format!(
            "bind mesh shard {:?} on {}",
            config.shard_id, config.bind_addr
        )
    })?;
    let local_addr = listener.local_addr()?;

    if let Some(assign) = topology.shards.get_mut(&config.shard_id)
        && (assign.address.trim().is_empty() || assign.address.trim().ends_with(":0"))
    {
        assign.address = local_addr.to_string();
        listener.set_topology(topology.clone());
    }

    let coordinator_conn = if let Some(coord_addr) = config
        .coordinator_addr
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let sender = format!("shard-{}@{}", config.shard_id.0, local_addr);
        let (conn, welcome_topo) = MeshConnection::connect_with_tls(
            coord_addr,
            sender,
            Some(config.shard_id),
            &config.token,
            COORDINATOR_CONNECT_TIMEOUT,
            config.s2s_tls.as_ref().map(|t| &t.client),
        )
        .with_context(|| {
            format!(
                "connect shard {:?} to mesh coordinator at {coord_addr}",
                config.shard_id
            )
        })?;
        if welcome_topo.version >= topology.version
            && (!welcome_topo.shards.is_empty() || welcome_topo.version > 0)
        {
            topology = welcome_topo;
            if !topology.cell_size.is_finite() || topology.cell_size <= 0.0 {
                topology.cell_size = 64.0;
            }
            listener.set_topology(topology.clone());
        }
        Some(conn)
    } else {
        None
    };

    let (active_in_topology, bounds, initial_epoch) = match topology.shards.get(&config.shard_id) {
        Some(assign) => (true, assign.bounds, assign.epoch.max(1)),
        None => (false, CellBounds::default(), 1),
    };

    let mut shard_cfg = MeshShardConfig::new(config.shard_id, bounds, topology.cell_size);
    shard_cfg.hysteresis_m = if config.hysteresis_m.is_finite() && config.hysteresis_m >= 0.0 {
        config.hysteresis_m
    } else {
        DEFAULT_HYSTERESIS_M
    };
    shard_cfg.halo_cells = config.halo_cells.max(0);

    let mut mesh_shard = MeshShard::new(shard_cfg);
    mesh_shard.topology_version = topology.version;

    let placeholder_status = ShardStatus {
        shard_id: config.shard_id,
        tick: 0,
        topology_version: mesh_shard.topology_version,
        bounds: mesh_shard.bounds(),
        owned_entities: 0,
        ghost_entities: 0,
        handoffs_completed: 0,
        handoffs_received: 0,
        intents_processed: 0,
        recoveries_applied: 0,
        subscribed_proxies: 0,
    };

    let stop = Arc::new(AtomicBool::new(false));
    let shared_status = Arc::new(Mutex::new(placeholder_status));
    let (cmd_tx, cmd_rx) = mpsc::channel();
    let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<()>>(1);

    let shard_id = config.shard_id;
    let stop_for_thread = Arc::clone(&stop);
    let status_for_thread = Arc::clone(&shared_status);

    let thread = thread::Builder::new()
        .name(format!("mesh-shard-{}", shard_id.0))
        .spawn(move || {
            let mut run = match Run::new(&config.project, &rules_bytecode, config.seed, 0)
                .map_err(anyhow::Error::msg)
                .with_context(|| format!("initialize world::Run for shard {shard_id:?}"))
            {
                Ok(run) => run,
                Err(err) => {
                    let _ = ready_tx.send(Err(err));
                    return;
                }
            };

            let mut actor_to_global = BTreeMap::new();
            let mut global_to_actor = BTreeMap::new();
            let mut next_local_id = 1u32;
            let mut seat_to_actor = BTreeMap::new();
            let mut seat_to_global = BTreeMap::new();

            initialize_partitioned_actors(
                &mut run,
                &config.project,
                &mut mesh_shard,
                &topology,
                active_in_topology,
                initial_epoch,
                &config.initial_actor_seats,
                &mut actor_to_global,
                &mut global_to_actor,
                &mut next_local_id,
                &mut seat_to_actor,
                &mut seat_to_global,
            );

            let mut slab = TickSlab::new(&config.project);
            let initial_tick = run.state.tick;
            slab.capture(initial_tick, &run.state, &config.project);
            let last_event_idx = run.events.len();

            if let Ok(mut guard) = status_for_thread.lock() {
                guard.tick = initial_tick;
                guard.owned_entities = mesh_shard.owned_count();
                guard.ghost_entities = mesh_shard.ghost_count();
            }

            let runtime = ShardRuntime {
                shard_id,
                local_addr,
                token: config.token,
                coordinator_addr: config.coordinator_addr,
                s2s_tls: config.s2s_tls,
                project: config.project,
                tick_interval: config.tick_interval,
                health_interval_ticks: config.health_interval_ticks,
                checkpoint_interval_ticks: config.checkpoint_interval_ticks,
                initial_actor_seats: config.initial_actor_seats,
                run,
                slab,
                mesh_shard,
                topology,
                listener,
                coordinator_conn,
                coordinator_retry_at: None,
                neighbor_conns: BTreeMap::new(),
                neighbor_retry_at: BTreeMap::new(),
                proxy_conns: BTreeMap::new(),
                unclassified_conns: BTreeMap::new(),
                next_conn_id: 1,
                actor_to_global,
                global_to_actor,
                next_local_id,
                seat_to_actor,
                seat_to_global,
                tracked_ghosts: BTreeSet::new(),
                pending_outgoing_handoffs: BTreeMap::new(),
                pending_slab_removals: Vec::new(),
                seat_axes: BTreeMap::new(),
                seat_axes_dirty: false,
                next_cmd_seq: 1,
                tick: initial_tick,
                last_event_idx,
                tick_ms_samples: VecDeque::with_capacity(TICK_MS_WINDOW),
                handoffs_completed: 0,
                handoffs_received: 0,
                intents_processed: 0,
                recoveries_applied: 0,
                stop: stop_for_thread,
                shared_status: status_for_thread,
                cmd_rx,
            };

            let _ = ready_tx.send(Ok(()));
            runtime.run_loop();
        })
        .with_context(|| format!("spawn runtime thread for shard {shard_id:?}"))?;

    match ready_rx.recv() {
        Ok(Ok(())) => {}
        Ok(Err(err)) => {
            let _ = thread.join();
            return Err(err);
        }
        Err(_) => {
            let _ = thread.join();
            bail!("shard {shard_id:?} runtime thread exited before initialization");
        }
    }

    Ok(ShardHandle {
        addr: local_addr,
        shard_id,
        stop,
        status: shared_status,
        cmd_tx,
        thread: Some(thread),
    })
}

fn resolve_rules_bytecode(config: &ShardServerConfig) -> Result<Vec<u8>> {
    if let Some(code) = &config.compiled_rules
        && !code.is_empty()
    {
        return Ok(code.clone());
    }
    if config
        .project
        .scripts
        .contains_key(&config.project.game.rules)
    {
        engine::project::compile(&config.project)
    } else {
        cook_rules("return { step() { return {}; } }").map_err(anyhow::Error::msg)
    }
}

fn is_static_environment(
    project: &Project,
    actor_id: &str,
    initial_actor_seats: &BTreeMap<String, u8>,
) -> bool {
    if initial_actor_seats.contains_key(actor_id) {
        return false;
    }
    project.by_id(actor_id).is_some_and(|ent| {
        ent.components.driver.is_none()
            && ent
                .components
                .body
                .as_ref()
                .is_some_and(|b| b.kind == BodyKind::Static)
    })
}

#[allow(clippy::too_many_arguments)]
fn initialize_partitioned_actors(
    run: &mut Run,
    project: &Project,
    mesh_shard: &mut MeshShard,
    topology: &MeshTopology,
    active_in_topology: bool,
    initial_epoch: u32,
    initial_actor_seats: &BTreeMap<String, u8>,
    actor_to_global: &mut BTreeMap<String, GlobalNetId>,
    global_to_actor: &mut BTreeMap<GlobalNetId, String>,
    next_local_id: &mut u32,
    seat_to_actor: &mut BTreeMap<u8, String>,
    seat_to_global: &mut BTreeMap<u8, GlobalNetId>,
) {
    let Some(play) = run.state.play.as_ref() else {
        return;
    };
    let parents = parent_map(project);
    let mut root_candidates: Vec<(String, [f32; 3])> = play
        .poses
        .iter()
        .filter(|(id, _)| {
            parents
                .get(*id)
                .is_none_or(|parent_id| !play.poses.contains_key(parent_id))
        })
        .map(|(id, pose)| (id.clone(), pose.translation))
        .collect();
    root_candidates.sort_by(|a, b| a.0.cmp(&b.0));

    let shard_id = mesh_shard.shard_id();
    let bounds = mesh_shard.bounds();
    let cell_size = mesh_shard.config.cell_size;
    let should_prune_foreign = active_in_topology || !topology.shards.is_empty();

    let mut to_prune = Vec::new();
    for (root_id, pos) in root_candidates {
        if is_static_environment(project, &root_id, initial_actor_seats) {
            continue;
        }
        let cell = CellBounds::cell_of_pos(pos, cell_size);
        if active_in_topology && bounds.contains_cell(cell) {
            let member_ids: Vec<String> = match export_subtree(&run.state, project, &root_id) {
                Ok(sub) => sub.entities.into_iter().map(|e| e.id).collect(),
                Err(_) => vec![root_id.clone()],
            };
            for eid in member_ids {
                if actor_to_global.contains_key(&eid) {
                    continue;
                }
                let gid = alloc_local_global_id(shard_id, next_local_id);
                actor_to_global.insert(eid.clone(), gid);
                global_to_actor.insert(gid, eid.clone());
                let seat = initial_actor_seats.get(&eid).copied();
                mesh_shard.register_owned(gid, initial_epoch, seat);
                if let Some(s) = seat {
                    seat_to_actor.insert(s, eid);
                    seat_to_global.insert(s, gid);
                }
            }
        } else if should_prune_foreign {
            to_prune.push(root_id);
        }
    }

    for root_id in to_prune {
        remove_subtree_with_project(&mut run.state, project, &root_id);
    }
}

fn alloc_local_global_id(shard_id: ShardId, next_local_id: &mut u32) -> GlobalNetId {
    let local_id = *next_local_id;
    *next_local_id = next_local_id.saturating_add(1).max(1);
    GlobalNetId::new(shard_id.0, local_id)
}

impl ShardRuntime {
    fn run_loop(mut self) {
        let mut next_tick_at = Instant::now() + self.tick_interval;

        while !self.stop.load(Ordering::Acquire) {
            self.maybe_reconnect_coordinator();
            self.accept_incoming_peers();
            self.drain_all_network_messages();
            self.drain_handle_commands();

            if self.stop.load(Ordering::Acquire) {
                break;
            }

            if !self.tick_interval.is_zero() {
                let now = Instant::now();
                if now >= next_tick_at {
                    self.execute_tick();
                    next_tick_at = (next_tick_at + self.tick_interval).max(now);
                    continue;
                }
                let remaining = next_tick_at.saturating_duration_since(now);
                thread::sleep(remaining.min(IDLE_POLL_SLEEP));
            } else {
                thread::sleep(IDLE_POLL_SLEEP);
            }
        }
    }

    fn maybe_reconnect_coordinator(&mut self) {
        if self.coordinator_conn.is_some() {
            return;
        }
        let Some(coord_addr) = self
            .coordinator_addr
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
        else {
            return;
        };
        let now = Instant::now();
        if self.coordinator_retry_at.is_some_and(|at| now < at) {
            return;
        }
        let sender = format!("shard-{}@{}", self.shard_id.0, self.local_addr);
        match MeshConnection::connect_with_tls(
            &coord_addr,
            sender,
            Some(self.shard_id),
            &self.token,
            NEIGHBOR_CONNECT_TIMEOUT,
            self.s2s_tls.as_ref().map(|t| &t.client),
        ) {
            Ok((conn, welcome_topo)) => {
                self.coordinator_conn = Some(conn);
                self.coordinator_retry_at = None;
                if welcome_topo.version >= self.topology.version
                    && (!welcome_topo.shards.is_empty() || welcome_topo.version > 0)
                {
                    self.apply_topology(welcome_topo);
                }
            }
            Err(_) => {
                self.coordinator_retry_at = Some(now + RECONNECT_BACKOFF);
            }
        }
    }

    fn accept_incoming_peers(&mut self) {
        for _ in 0..MAX_ACCEPTS_PER_POLL {
            if self.stop.load(Ordering::Acquire) {
                break;
            }
            match self.listener.try_accept_handshake(ACCEPT_HANDSHAKE_TIMEOUT) {
                Ok(Some((conn, _sender, maybe_shard))) => {
                    if let Some(peer_shard) = maybe_shard
                        && peer_shard != self.shard_id
                    {
                        self.neighbor_retry_at.remove(&peer_shard);
                        self.neighbor_conns
                            .entry(peer_shard)
                            .or_default()
                            .push(NeighborConn {
                                dialed_addr: None,
                                conn,
                            });
                    } else {
                        let cid = self.next_conn_id;
                        self.next_conn_id = self.next_conn_id.saturating_add(1);
                        self.unclassified_conns.insert(cid, conn);
                    }
                }
                Ok(None) => break,
                Err(_) => continue,
            }
        }
    }

    fn drain_all_network_messages(&mut self) {
        // 1. Coordinator link.
        let mut coord_messages = Vec::new();
        let mut coord_dead = false;
        if let Some(conn) = self.coordinator_conn.as_mut() {
            for _ in 0..MAX_MESSAGES_PER_PEER_PER_POLL {
                match conn.try_recv() {
                    Ok(Some(msg)) => coord_messages.push(msg),
                    Ok(None) => break,
                    Err(_) => {
                        coord_dead = true;
                        break;
                    }
                }
            }
        }
        if coord_dead {
            self.coordinator_conn = None;
            self.coordinator_retry_at = Some(Instant::now() + RECONNECT_BACKOFF);
        }
        for msg in coord_messages {
            self.handle_message(msg, MessageSource::Coordinator);
        }

        // 2. Neighbor shard links (both inbound and outbound).
        let neighbor_ids: Vec<ShardId> = self.neighbor_conns.keys().copied().collect();
        let mut neighbor_messages: Vec<(ShardId, usize, MeshMessage)> = Vec::new();
        for sid in neighbor_ids {
            let mut dead_indices = Vec::new();
            if let Some(list) = self.neighbor_conns.get_mut(&sid) {
                for (idx, nc) in list.iter_mut().enumerate() {
                    for _ in 0..MAX_MESSAGES_PER_PEER_PER_POLL {
                        match nc.conn.try_recv() {
                            Ok(Some(msg)) => neighbor_messages.push((sid, idx, msg)),
                            Ok(None) => break,
                            Err(_) => {
                                dead_indices.push(idx);
                                break;
                            }
                        }
                    }
                }
                for &idx in dead_indices.iter().rev() {
                    if idx < list.len() {
                        list.remove(idx);
                    }
                }
            }
            if self.neighbor_conns.get(&sid).is_some_and(Vec::is_empty) {
                self.neighbor_conns.remove(&sid);
            }
        }
        for (sid, _idx, msg) in neighbor_messages {
            self.handle_message(msg, MessageSource::Shard(sid));
        }

        // 3. Subscribed proxy links.
        let proxy_ids: Vec<String> = self.proxy_conns.keys().cloned().collect();
        let mut proxy_messages: Vec<(String, MeshMessage)> = Vec::new();
        let mut dead_proxies = Vec::new();
        for pid in proxy_ids {
            if let Some(conn) = self.proxy_conns.get_mut(&pid) {
                for _ in 0..MAX_MESSAGES_PER_PEER_PER_POLL {
                    match conn.try_recv() {
                        Ok(Some(msg)) => proxy_messages.push((pid.clone(), msg)),
                        Ok(None) => break,
                        Err(_) => {
                            dead_proxies.push(pid.clone());
                            break;
                        }
                    }
                }
            }
        }
        if !dead_proxies.is_empty() {
            for pid in dead_proxies {
                self.proxy_conns.remove(&pid);
            }
            self.publish_status();
        }
        for (pid, msg) in proxy_messages {
            self.handle_message(msg, MessageSource::Proxy(pid));
        }

        // 4. Unclassified connections (e.g. newly connected proxies before `ProxySubscribe` or admin links).
        let unclass_ids: Vec<u64> = self.unclassified_conns.keys().copied().collect();
        let mut unclass_messages: Vec<(u64, MeshMessage)> = Vec::new();
        let mut dead_unclass = Vec::new();
        for cid in unclass_ids {
            if let Some(conn) = self.unclassified_conns.get_mut(&cid) {
                for _ in 0..MAX_MESSAGES_PER_PEER_PER_POLL {
                    match conn.try_recv() {
                        Ok(Some(msg)) => unclass_messages.push((cid, msg)),
                        Ok(None) => break,
                        Err(_) => {
                            dead_unclass.push(cid);
                            break;
                        }
                    }
                }
            }
        }
        for cid in dead_unclass {
            self.unclassified_conns.remove(&cid);
        }
        let mut promoted_proxies: BTreeMap<u64, String> = BTreeMap::new();
        for (cid, msg) in unclass_messages {
            if let MeshMessage::ProxySubscribe { proxy_id, shards } = msg {
                if let Some(conn) = self.unclassified_conns.remove(&cid)
                    && (shards.is_empty() || shards.contains(&self.shard_id))
                {
                    promoted_proxies.insert(cid, proxy_id.clone());
                    self.register_proxy_connection(proxy_id, conn);
                }
            } else {
                let source = match promoted_proxies.get(&cid) {
                    Some(pid) => MessageSource::Proxy(pid.clone()),
                    None => MessageSource::Unclassified(cid),
                };
                self.handle_message(msg, source);
            }
        }
    }

    fn register_proxy_connection(&mut self, proxy_id: String, mut conn: MeshConnection) {
        let owned = self.collect_owned_mesh_entities();
        if !owned.is_empty() {
            let frame = self.mesh_shard.build_slab_frame(
                self.tick,
                self.run.state.digest(),
                owned,
                Vec::new(),
                Vec::new(),
            );
            if conn.send(&MeshMessage::SlabFrame(frame)).is_err() {
                return;
            }
        }
        self.proxy_conns.insert(proxy_id, conn);
        self.publish_status();
    }

    fn drain_handle_commands(&mut self) {
        while let Ok(cmd) = self.cmd_rx.try_recv() {
            match cmd {
                ShardCommand::EnqueueCommand { cmd, reply } => {
                    let res = self.enqueue_world_command(cmd);
                    let _ = reply.send(res);
                }
                ShardCommand::RegisterOwnedActor {
                    actor_id,
                    global_id,
                    owner_seat,
                    reply,
                } => {
                    let res = self.register_owned_actor_local(actor_id, global_id, owner_seat);
                    self.publish_status();
                    let _ = reply.send(res);
                }
                ShardCommand::StepTicks { ticks, reply } => {
                    for _ in 0..ticks {
                        self.accept_incoming_peers();
                        self.drain_all_network_messages();
                        self.execute_tick();
                    }
                    let _ = reply.send(Ok(self.current_status()));
                }
                ShardCommand::UpdateTopology { topology, reply } => {
                    self.apply_topology(topology);
                    self.publish_status();
                    let _ = reply.send(Ok(()));
                }
                ShardCommand::SnapshotActors { reply } => {
                    let actors = self.snapshot_actor_positions();
                    let _ = reply.send(actors);
                }
                ShardCommand::TrackedGhosts { reply } => {
                    let _ = reply.send(self.tracked_ghosts.clone());
                }
                ShardCommand::OwnedActorIds { reply } => {
                    let owned: BTreeSet<String> = self
                        .actor_to_global
                        .iter()
                        .filter(|(_, gid)| {
                            self.mesh_shard
                                .ownership_of(**gid)
                                .is_some_and(EntityOwnership::is_owned)
                        })
                        .map(|(id, _)| id.clone())
                        .collect();
                    let _ = reply.send(owned);
                }
            }
        }
    }

    fn enqueue_world_command(&mut self, mut cmd: Command) -> Result<()> {
        if cmd.tick <= self.run.state.tick {
            cmd.tick = self.run.state.tick.saturating_add(1);
        }
        if cmd.id.is_empty() || !valid_id(&cmd.id) {
            let seq = self.next_cmd_seq;
            self.next_cmd_seq = self.next_cmd_seq.saturating_add(1);
            cmd.id = format!("shard-cmd-{seq}");
        }
        self.run
            .enqueue(cmd)
            .map(|_| ())
            .map_err(anyhow::Error::msg)
    }

    fn register_owned_actor_local(
        &mut self,
        actor_id: String,
        global_id: GlobalNetId,
        owner_seat: Option<u8>,
    ) -> Result<()> {
        ensure!(valid_id(&actor_id), "invalid actor ID {actor_id:?}");
        if let Some(old_gid) = self.actor_to_global.get(&actor_id).copied()
            && old_gid != global_id
        {
            self.mesh_shard.unregister_entity(old_gid);
            self.global_to_actor.remove(&old_gid);
        }
        self.bind_global_id(actor_id.clone(), global_id);
        let epoch = self
            .topology
            .shards
            .get(&self.shard_id)
            .map_or(1, |a| a.epoch.max(1));
        self.mesh_shard.register_owned(global_id, epoch, owner_seat);
        self.tracked_ghosts.remove(&actor_id);
        if let Some(seat) = owner_seat {
            self.seat_to_actor.insert(seat, actor_id);
            self.seat_to_global.insert(seat, global_id);
        }
        Ok(())
    }

    fn bind_global_id(&mut self, actor_id: String, global_id: GlobalNetId) {
        if let Some(prev_actor) = self.global_to_actor.insert(global_id, actor_id.clone())
            && prev_actor != actor_id
        {
            self.actor_to_global.remove(&prev_actor);
        }
        self.actor_to_global.insert(actor_id, global_id);
        if global_id.origin_shard == self.shard_id.0 {
            self.next_local_id = self.next_local_id.max(global_id.local_id.saturating_add(1));
        }
    }

    fn resolve_or_alloc_global_id(&mut self, actor_id: &str) -> GlobalNetId {
        if let Some(&gid) = self.actor_to_global.get(actor_id) {
            return gid;
        }
        let gid = alloc_local_global_id(self.shard_id, &mut self.next_local_id);
        self.bind_global_id(actor_id.to_owned(), gid);
        gid
    }

    fn handle_message(&mut self, msg: MeshMessage, source: MessageSource) {
        match msg {
            MeshMessage::TopologyUpdate { topology } | MeshMessage::Welcome { topology } => {
                self.apply_topology(topology);
                self.publish_status();
            }
            MeshMessage::Rebalance(plan) => {
                self.handle_rebalance(plan);
                self.publish_status();
            }
            MeshMessage::RecoverEntities {
                shard,
                from_dead_shard: _,
                topology_version,
                snapshots,
            } => {
                if shard == self.shard_id {
                    self.handle_recover_entities(topology_version, snapshots);
                    self.publish_status();
                }
            }
            MeshMessage::GhostBatch(batch) => {
                self.mesh_shard.ingest_ghost_batch(batch);
                let _ = self.sync_ghosts_to_world();
                self.publish_status();
            }
            MeshMessage::HandoffOffer(offer) => {
                self.handle_handoff_offer(offer, &source);
                self.publish_status();
            }
            MeshMessage::HandoffAck(ack) => {
                self.handle_handoff_ack(ack);
                self.publish_status();
            }
            MeshMessage::HandoffReject(reject) => {
                self.handle_handoff_reject(reject);
                self.publish_status();
            }
            MeshMessage::CrossShardIntent(intent) => {
                self.mesh_shard.ingest_intent(intent);
            }
            MeshMessage::ProxySubscribe { proxy_id, shards } => {
                if shards.is_empty() || shards.contains(&self.shard_id) {
                    if let MessageSource::Unclassified(cid) = source
                        && let Some(conn) = self.unclassified_conns.remove(&cid)
                    {
                        self.register_proxy_connection(proxy_id, conn);
                    }
                }
            }
            MeshMessage::RequestSpawn {
                seat,
                client_id,
                pos,
            } => {
                self.handle_request_spawn(seat, client_id, pos, &source);
                self.publish_status();
            }
            MeshMessage::SeatInput(input) => {
                self.handle_seat_input(input);
            }
            MeshMessage::Hello { .. }
            | MeshMessage::SlabFrame(_)
            | MeshMessage::SeatOwnerChanged { .. }
            | MeshMessage::Health(_)
            | MeshMessage::CheckpointBatch { .. }
            | MeshMessage::SpawnAck { .. } => {}
        }
    }

    fn apply_topology(&mut self, topology: MeshTopology) {
        if !self.topology.shards.is_empty() && topology.version < self.topology.version {
            return;
        }
        let mut next = topology;
        if !next.cell_size.is_finite() || next.cell_size <= 0.0 {
            next.cell_size = self.mesh_shard.config.cell_size.max(1.0);
        }
        if let Some(assign) = next.shards.get_mut(&self.shard_id)
            && (assign.address.trim().is_empty() || assign.address.trim().ends_with(":0"))
        {
            assign.address = self.local_addr.to_string();
        }

        self.mesh_shard.config.cell_size = next.cell_size;
        self.mesh_shard.topology_version = self.mesh_shard.topology_version.max(next.version);
        if let Some(assign) = next.shards.get(&self.shard_id) {
            self.mesh_shard.update_bounds(assign.bounds, next.version);
        }

        // Drop stale outbound neighbor links whose target address changed.
        let shard_ids: Vec<ShardId> = self.neighbor_conns.keys().copied().collect();
        for sid in shard_ids {
            let expected_addr = next.shards.get(&sid).map(|a| a.address.trim());
            if let Some(list) = self.neighbor_conns.get_mut(&sid) {
                list.retain(|nc| match (&nc.dialed_addr, expected_addr) {
                    (Some(dialed), Some(exp)) => dialed == exp,
                    (Some(_), None) => false,
                    (None, _) => true,
                });
            }
            if self.neighbor_conns.get(&sid).is_some_and(Vec::is_empty) {
                self.neighbor_conns.remove(&sid);
            }
            self.neighbor_retry_at.remove(&sid);
        }

        self.listener.set_topology(next.clone());
        self.topology = next;
    }

    fn handle_rebalance(&mut self, plan: RebalancePlan) {
        match plan {
            RebalancePlan::Split {
                from_shard,
                new_shard,
                keep_bounds,
                transfer_bounds,
                new_topology_version,
            } => {
                if from_shard == self.shard_id {
                    self.mesh_shard
                        .update_bounds(keep_bounds, new_topology_version);
                    if let Some(assign) = self.topology.shards.get_mut(&from_shard) {
                        assign.bounds = keep_bounds;
                    }
                    if let Some(assign) = self.topology.shards.get_mut(&new_shard) {
                        assign.bounds = transfer_bounds;
                    }
                    self.topology.version = self.topology.version.max(new_topology_version);
                    self.listener.set_topology(self.topology.clone());

                    let roots = self.owned_root_entities_in_bounds(Some(transfer_bounds));
                    for root_gid in roots {
                        let _ = self.initiate_handoff_for_root(root_gid, new_shard);
                    }
                } else if new_shard == self.shard_id {
                    self.mesh_shard
                        .update_bounds(transfer_bounds, new_topology_version);
                    if let Some(assign) = self.topology.shards.get_mut(&new_shard) {
                        assign.bounds = transfer_bounds;
                    }
                    self.topology.version = self.topology.version.max(new_topology_version);
                    self.listener.set_topology(self.topology.clone());
                }
            }
            RebalancePlan::Merge {
                absorbed_shard,
                into_shard,
                merged_bounds,
                new_topology_version,
            } => {
                if into_shard == self.shard_id {
                    self.mesh_shard
                        .update_bounds(merged_bounds, new_topology_version);
                    if let Some(assign) = self.topology.shards.get_mut(&into_shard) {
                        assign.bounds = merged_bounds;
                    }
                    self.topology.version = self.topology.version.max(new_topology_version);
                    self.listener.set_topology(self.topology.clone());
                } else if absorbed_shard == self.shard_id {
                    self.topology.version = self.topology.version.max(new_topology_version);
                    let roots = self.owned_root_entities_in_bounds(None);
                    for root_gid in roots {
                        let _ = self.initiate_handoff_for_root(root_gid, into_shard);
                    }
                }
            }
        }
    }

    fn owned_root_entities_in_bounds(&self, filter_bounds: Option<CellBounds>) -> Vec<GlobalNetId> {
        let cell_size = self.mesh_shard.config.cell_size;
        let parents = &self.slab.parents;
        let mut roots = Vec::new();

        for (&gid, state) in &self.mesh_shard.ownership {
            if !state.is_owned() {
                continue;
            }
            let Some(actor_id) = self.global_to_actor.get(&gid) else {
                continue;
            };
            // Skip child entities; their root owns migration of the whole subtree.
            if let Some(parent_id) = parents.get(actor_id)
                && self.actor_to_global.get(parent_id).is_some_and(|pgid| {
                    self.mesh_shard
                        .ownership_of(*pgid)
                        .is_some_and(EntityOwnership::is_owned)
                })
            {
                continue;
            }
            if let Some(target_bounds) = filter_bounds {
                let Some(pos) = self.actor_world_pos(actor_id) else {
                    continue;
                };
                let cell = CellBounds::cell_of_pos(pos, cell_size);
                if !target_bounds.contains_cell(cell) {
                    continue;
                }
            }
            roots.push(gid);
        }
        roots.sort();
        roots
    }

    fn handle_recover_entities(
        &mut self,
        topology_version: u64,
        snapshots: Vec<EntitySubtreeSnapshot>,
    ) {
        if topology_version > self.mesh_shard.topology_version {
            self.mesh_shard.topology_version = topology_version;
        }
        for snapshot in snapshots {
            let Ok(subtree) = subtree_from_snapshot_or_records(&snapshot, self.tick) else {
                continue;
            };
            let new_epoch = snapshot.authority_epoch.saturating_add(1);

            // Register ownership first so `sync_ghosts_to_world` clears any conflicting border ghost
            // before `import_subtree` installs the authoritative bodies and poses.
            self.mesh_shard
                .register_owned(snapshot.root_global_id, new_epoch, snapshot.owner_seat);
            self.mesh_shard
                .record_input_seq(snapshot.root_global_id, snapshot.last_input_seq);
            self.bind_global_id(snapshot.root_id.clone(), snapshot.root_global_id);

            for rec in &snapshot.entities {
                if rec.global_id != snapshot.root_global_id {
                    self.mesh_shard
                        .register_owned(rec.global_id, new_epoch, None);
                }
                self.bind_global_id(rec.id.clone(), rec.global_id);
                if let Some(parent_id) = &rec.parent_id {
                    self.slab.parents.insert(rec.id.clone(), parent_id.clone());
                }
            }

            let _ = self.sync_ghosts_to_world();

            if import_subtree(&mut self.run.state, &subtree).is_err() {
                for rec in &snapshot.entities {
                    self.mesh_shard.unregister_entity(rec.global_id);
                }
                self.mesh_shard.unregister_entity(snapshot.root_global_id);
                continue;
            }

            if let Some(seat) = snapshot.owner_seat {
                self.seat_to_actor.insert(seat, snapshot.root_id.clone());
                self.seat_to_global.insert(seat, snapshot.root_global_id);
                self.notify_seat_owner_changed(seat, self.shard_id, new_epoch, self.tick);
            }

            self.recoveries_applied = self.recoveries_applied.saturating_add(1);
        }

        self.slab.capture(self.tick, &self.run.state, &self.project);
    }

    fn handle_handoff_offer(
        &mut self,
        offer: super::protocol::HandoffOffer,
        source: &MessageSource,
    ) {
        let from_shard = offer.from_shard;
        let handoff_id = offer.handoff_id;
        let root_gid = offer.snapshot.root_global_id;

        let subtree = match subtree_from_snapshot_or_records(&offer.snapshot, self.tick) {
            Ok(sub) => sub,
            Err(err) => {
                let reject = HandoffReject {
                    handoff_id,
                    root_global_id: root_gid,
                    reason: format!("invalid subtree snapshot: {err}"),
                };
                self.send_handoff_reply(from_shard, source, &MeshMessage::HandoffReject(reject));
                return;
            }
        };

        match self.mesh_shard.receive_handoff_offer(offer, self.tick) {
            Ok((ack, updated_snapshot, inputs_to_replay)) => {
                // Purge any border-ghost collider/pose for the arriving subtree BEFORE importing
                // the authoritative `WorldSubtree`, so `import_subtree` installs the real body.
                let _ = self.sync_ghosts_to_world();

                if let Err(err) = import_subtree(&mut self.run.state, &subtree) {
                    self.mesh_shard.unregister_entity(root_gid);
                    for rec in &updated_snapshot.entities {
                        self.mesh_shard.unregister_entity(rec.global_id);
                    }
                    let reject = HandoffReject {
                        handoff_id,
                        root_global_id: root_gid,
                        reason: format!("import_subtree failed: {err}"),
                    };
                    self.send_handoff_reply(
                        from_shard,
                        source,
                        &MeshMessage::HandoffReject(reject),
                    );
                    return;
                }

                self.bind_global_id(updated_snapshot.root_id.clone(), root_gid);
                for rec in &updated_snapshot.entities {
                    self.bind_global_id(rec.id.clone(), rec.global_id);
                    if let Some(parent_id) = &rec.parent_id {
                        self.slab.parents.insert(rec.id.clone(), parent_id.clone());
                    }
                }
                if let Some(seat) = ack.seat {
                    self.seat_to_actor
                        .insert(seat, updated_snapshot.root_id.clone());
                    self.seat_to_global.insert(seat, root_gid);
                }

                for inp in inputs_to_replay {
                    self.apply_forwarded_input(inp);
                }

                self.handoffs_received = self.handoffs_received.saturating_add(1);
                self.send_handoff_reply(from_shard, source, &MeshMessage::HandoffAck(ack.clone()));

                if let Some(seat) = ack.seat {
                    self.notify_seat_owner_changed(
                        seat,
                        self.shard_id,
                        ack.new_epoch,
                        ack.accepted_tick,
                    );
                }
            }
            Err(reject) => {
                self.send_handoff_reply(from_shard, source, &MeshMessage::HandoffReject(reject));
            }
        }
    }

    fn handle_handoff_ack(&mut self, ack: super::protocol::HandoffAck) {
        let Ok(post_inputs) = self.mesh_shard.complete_handoff(&ack) else {
            return;
        };

        let pending = self.pending_outgoing_handoffs.remove(&ack.handoff_id);
        let removed_gids: Vec<GlobalNetId> = if let Some(pending) = pending {
            let ids: Vec<GlobalNetId> = pending
                .subtree
                .entities
                .iter()
                .filter_map(|e| self.actor_to_global.get(&e.id).copied())
                .collect();
            remove_exported_subtree(&mut self.run.state, &pending.subtree);
            ids
        } else {
            if let Some(root_actor) = self.global_to_actor.get(&ack.root_global_id).cloned() {
                remove_subtree_with_project(&mut self.run.state, &self.project, &root_actor);
            }
            vec![ack.root_global_id]
        };

        for gid in removed_gids {
            if self.mesh_shard.ownership_of(gid).is_none() {
                self.pending_slab_removals.push(gid);
            }
        }

        if let Some(seat) = ack.seat
            && self.seat_to_global.get(&seat) == Some(&ack.root_global_id)
        {
            self.seat_to_global.remove(&seat);
            self.seat_to_actor.remove(&seat);
            if self.seat_axes.remove(&seat).is_some() {
                self.seat_axes_dirty = true;
            }
        }

        // Immediately sync border ghosts in case `complete_handoff` converted the migrated
        // entity into a halo ghost on this shard.
        let _ = self.sync_ghosts_to_world();

        for inp in post_inputs {
            let _ = self.send_to_shard(ack.new_owner, &MeshMessage::SeatInput(inp));
        }

        self.handoffs_completed = self.handoffs_completed.saturating_add(1);

        if let Some(seat) = ack.seat {
            self.notify_seat_owner_changed(seat, ack.new_owner, ack.new_epoch, ack.accepted_tick);
        }
    }

    fn handle_handoff_reject(&mut self, reject: HandoffReject) {
        self.pending_outgoing_handoffs.remove(&reject.handoff_id);
        if let Ok(replay_inputs) = self.mesh_shard.abort_handoff(&reject) {
            for inp in replay_inputs {
                self.apply_forwarded_input(inp);
            }
        }
    }

    fn initiate_handoff_for_root(
        &mut self,
        root_gid: GlobalNetId,
        target_shard: ShardId,
    ) -> Result<()> {
        let Some(root_actor_id) = self.global_to_actor.get(&root_gid).cloned() else {
            bail!("missing actor_id mapping for {root_gid:?}");
        };
        let (epoch, seat, last_input_seq) = match self.mesh_shard.ownership_of(root_gid) {
            Some(EntityOwnership::Owned {
                epoch,
                seat,
                last_input_seq,
            }) => (*epoch, *seat, *last_input_seq),
            _ => bail!(
                "entity {root_gid:?} is not Owned on shard {:?}",
                self.shard_id
            ),
        };

        let subtree = export_subtree(&self.run.state, &self.project, &root_actor_id)
            .map_err(anyhow::Error::msg)?;
        let snapshot =
            snapshot_from_world_subtree(&subtree, epoch, seat, last_input_seq, |name| {
                self.resolve_or_alloc_global_id(name)
            })?;

        let offer = self
            .mesh_shard
            .begin_handoff(root_gid, target_shard, self.tick, snapshot)?;
        let handoff_id = offer.handoff_id;

        if let Err(err) = self.send_to_shard(target_shard, &MeshMessage::HandoffOffer(offer)) {
            let _ = self.mesh_shard.abort_handoff(&HandoffReject {
                handoff_id,
                root_global_id: root_gid,
                reason: format!("transport send failed: {err}"),
            });
            return Err(err);
        }

        self.pending_outgoing_handoffs.insert(
            handoff_id,
            PendingOutgoingHandoff {
                root_gid,
                started_tick: self.tick,
                subtree,
            },
        );
        Ok(())
    }

    fn abort_timed_out_handoffs(&mut self) {
        let expired: Vec<(u64, GlobalNetId)> = self
            .pending_outgoing_handoffs
            .iter()
            .filter(|(_, h)| self.tick.saturating_sub(h.started_tick) > HANDOFF_TIMEOUT_TICKS)
            .map(|(&hid, h)| (hid, h.root_gid))
            .collect();
        for (handoff_id, root_gid) in expired {
            self.pending_outgoing_handoffs.remove(&handoff_id);
            if let Ok(replay_inputs) = self.mesh_shard.abort_handoff(&HandoffReject {
                handoff_id,
                root_global_id: root_gid,
                reason: "handoff timed out waiting for HandoffAck".into(),
            }) {
                for inp in replay_inputs {
                    self.apply_forwarded_input(inp);
                }
            }
        }
    }

    fn handle_request_spawn(
        &mut self,
        seat: u8,
        client_id: String,
        pos: [f32; 3],
        source: &MessageSource,
    ) {
        let safe_pos = sanitize_spawn_pos(pos);
        let default_epoch = self
            .topology
            .shards
            .get(&self.shard_id)
            .map_or(1, |a| a.epoch.max(1));

        // 1. Reuse existing actor bound to `seat` if still owned by this shard.
        if let Some(existing_actor) = self.seat_to_actor.get(&seat).cloned()
            && let Some(&existing_gid) = self.actor_to_global.get(&existing_actor)
            && let Some(EntityOwnership::Owned { epoch, .. }) =
                self.mesh_shard.ownership_of(existing_gid)
        {
            let epoch = *epoch;
            self.move_actor_to_pos(&existing_actor, safe_pos);
            let ack = MeshMessage::SpawnAck {
                seat,
                client_id,
                owner_shard: self.shard_id,
                root_global_id: existing_gid,
                epoch,
            };
            self.send_source_reply(source, &ack);
            return;
        }

        // 2. Try matching a pre-configured or conventional unbound actor already in `run.state`.
        let matched_actor = self.find_unbound_actor_for_seat(seat);
        let actor_id = match matched_actor {
            Some(existing) => {
                self.move_actor_to_pos(&existing, safe_pos);
                existing
            }
            None => {
                let candidate = format!("seat-{seat}");
                let _ = self.spawn_actor_in_world(&candidate, safe_pos);
                candidate
            }
        };

        let root_gid = self.resolve_or_alloc_global_id(&actor_id);
        let epoch = self
            .mesh_shard
            .ownership_of(root_gid)
            .filter(|o| o.is_owned())
            .map_or(default_epoch, EntityOwnership::epoch);

        self.tracked_ghosts.remove(&actor_id);
        self.mesh_shard.register_owned(root_gid, epoch, Some(seat));

        // Also ensure any children of this actor in `run.state` are registered as owned.
        if let Ok(subtree) = export_subtree(&self.run.state, &self.project, &actor_id) {
            for child in subtree.entities {
                if child.id != actor_id {
                    let cgid = self.resolve_or_alloc_global_id(&child.id);
                    if !self
                        .mesh_shard
                        .ownership_of(cgid)
                        .is_some_and(EntityOwnership::is_owned)
                    {
                        self.mesh_shard.register_owned(cgid, epoch, None);
                    }
                }
            }
        }

        self.seat_to_actor.insert(seat, actor_id);
        self.seat_to_global.insert(seat, root_gid);
        self.slab.capture(self.tick, &self.run.state, &self.project);

        let ack = MeshMessage::SpawnAck {
            seat,
            client_id,
            owner_shard: self.shard_id,
            root_global_id: root_gid,
            epoch,
        };
        self.send_source_reply(source, &ack);
    }

    fn find_unbound_actor_for_seat(&self, seat: u8) -> Option<String> {
        let play = self.run.state.play.as_ref()?;
        let bound_actors: BTreeSet<&str> =
            self.seat_to_actor.values().map(String::as_str).collect();

        // Pre-configured seat binding takes priority.
        if let Some((actor, _)) = self.initial_actor_seats.iter().find(|(actor, s)| {
            **s == seat
                && play.poses.contains_key(*actor)
                && !self.tracked_ghosts.contains(*actor)
                && !bound_actors.contains(actor.as_str())
        }) {
            return Some(actor.clone());
        }

        let mut candidates = vec![
            format!("seat-{seat}"),
            format!("player-{seat}"),
            format!("player{seat}"),
        ];
        if seat == 0 {
            candidates.push("hero".to_owned());
            candidates.push("player".to_owned());
        }

        candidates.into_iter().find(|name| {
            play.poses.contains_key(name)
                && !self.tracked_ghosts.contains(name)
                && !bound_actors.contains(name.as_str())
        })
    }

    fn move_actor_to_pos(&mut self, actor_id: &str, pos: [f32; 3]) {
        let Some(play) = self.run.state.play.as_mut() else {
            return;
        };
        if let Some(pose) = play.poses.get_mut(actor_id) {
            let dx = (pose.translation[0] - pos[0]).abs();
            let dy = (pose.translation[1] - pos[1]).abs();
            let dz = (pose.translation[2] - pos[2]).abs();
            if dx < 1e-4 && dy < 1e-4 && dz < 1e-4 {
                return;
            }
            pose.translation = pos;
            if let Some(prev) = play.previous.get_mut(actor_id) {
                prev.translation = pos;
            }
            let rot = pose.rotation;
            if play.physics.body(actor_id).is_some() {
                let _ = play.physics.apply(
                    actor_id,
                    BodyAction::Teleport {
                        translation: pos,
                        rotation: rot,
                    },
                );
            }
        }
    }

    fn spawn_actor_in_world(&mut self, actor_id: &str, pos: [f32; 3]) -> Result<()> {
        if self.run.state.play.is_none() {
            return Ok(());
        }
        let body = Body {
            kind: BodyKind::Kinematic,
            shape: Shape::Capsule {
                radius: 0.4,
                half_height: 0.5,
            },
            ..Body::default()
        };
        let pres = Presentation {
            translation: pos,
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0, 1.0, 1.0],
            visible: true,
            ..Presentation::default()
        };
        let subtree = WorldSubtree {
            root_id: actor_id.to_owned(),
            tick: self.tick,
            entities: vec![WorldSubtreeEntity {
                id: actor_id.to_owned(),
                parent_id: None,
                translation: pos,
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: [1.0, 1.0, 1.0],
                linear_velocity: [0.0; 3],
                angular_velocity: [0.0; 3],
                grounded: false,
                presentation: pres,
                local_transform: None,
                body: Some(body),
                body_enabled: true,
                components: BTreeMap::new(),
                sdk_handle: None,
                sdk_bindings: BTreeMap::new(),
            }],
            state_entries: BTreeMap::new(),
            timers: BTreeMap::new(),
        };
        import_subtree(&mut self.run.state, &subtree).map_err(anyhow::Error::msg)
    }

    fn handle_seat_input(&mut self, input: ForwardedInput) {
        if self
            .mesh_shard
            .buffer_input_if_migrating(input.seat, input.clone())
        {
            return;
        }
        if let Some(&gid) = self.seat_to_global.get(&input.seat) {
            self.mesh_shard.record_input_seq(gid, input.sequence);
        }
        self.apply_forwarded_input(input);
    }

    fn apply_forwarded_input(&mut self, input: ForwardedInput) {
        let seat = input.seat;
        let sequence = input.sequence;
        let tick = input.tick;
        self.apply_input_payload(seat, sequence, tick, &input.payload, 0);
    }

    fn apply_input_payload(
        &mut self,
        seat: u8,
        sequence: u32,
        tick: u32,
        payload: &Value,
        sub_index: usize,
    ) {
        let Some(obj) = payload.as_object() else {
            return;
        };
        // A client can write anything into its own store.
        if world::hands_progress(obj.get("input").unwrap_or(payload)) {
            return;
        }

        // 1. Batch `{"commands": [...]}` payload.
        if let Some(items) = obj.get("commands").and_then(Value::as_array) {
            for (idx, item) in items.iter().enumerate() {
                self.apply_input_payload(seat, sequence, tick, item, idx);
            }
            return;
        }

        // 2. Direct `world::Command` JSON payload (identified by an `"action"` string field).
        if obj.get("action").and_then(Value::as_str).is_some()
            && let Ok(mut cmd) = serde_json::from_value::<Command>(payload.clone())
        {
            let target_tick = cmd
                .tick
                .max(tick)
                .max(self.run.state.tick.saturating_add(1));
            cmd.tick = target_tick;
            if cmd.action == Action::Input && self.run.state.play.is_some() {
                cmd.seat = self.run.state.player;
            } else {
                cmd.seat = seat;
            }
            if cmd.id.is_empty() || !valid_id(&cmd.id) {
                let seq = self.next_cmd_seq;
                self.next_cmd_seq = self.next_cmd_seq.saturating_add(1);
                cmd.id = format!("mesh-s{seat}-q{sequence}-{sub_index}-{seq}");
            }
            let _ = self.run.enqueue(cmd);
            return;
        }

        // Only scripted `play` scenes accept `Action::Input` axis records.
        if self.run.state.play.is_none() {
            return;
        }

        // 3. `{"move": [dx, dy, dz]}` shorthand.
        if let Some(arr) = obj.get("move").and_then(Value::as_array)
            && arr.len() >= 2
        {
            let dx = arr[0].as_f64().unwrap_or(0.0).clamp(-1.0, 1.0);
            let dy = if arr.len() >= 3 {
                arr[1].as_f64().unwrap_or(0.0).clamp(-1.0, 1.0)
            } else {
                0.0
            };
            let dz = if arr.len() >= 3 {
                arr[2].as_f64().unwrap_or(0.0).clamp(-1.0, 1.0)
            } else {
                arr[1].as_f64().unwrap_or(0.0).clamp(-1.0, 1.0)
            };
            let mut axes = Map::new();
            axes.insert("moveX".to_owned(), json!(dx));
            axes.insert("moveY".to_owned(), json!(dy));
            axes.insert("moveZ".to_owned(), json!(dz));
            self.seat_axes.insert(seat, axes);
            self.seat_axes_dirty = true;
            return;
        }

        // 4. `{"axis": ...}` shorthand (either nested object or `{"axis": "moveX", "value": 1.0}`).
        if let Some(axis_val) = obj.get("axis") {
            if let Some(axis_obj) = axis_val.as_object() {
                let axes = extract_clamped_axes(axis_obj);
                if axes.is_empty() {
                    self.seat_axes.remove(&seat);
                } else {
                    self.seat_axes.insert(seat, axes);
                }
                self.seat_axes_dirty = true;
                return;
            }
            if let Some(axis_name) = axis_val.as_str()
                && valid_id(axis_name)
            {
                let v = obj
                    .get("value")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0)
                    .clamp(-1.0, 1.0);
                let entry = self.seat_axes.entry(seat).or_default();
                if v.abs() < 1e-6 {
                    entry.remove(axis_name);
                } else {
                    entry.insert(axis_name.to_owned(), json!(v));
                }
                self.seat_axes_dirty = true;
                return;
            }
        }

        // 5. Already-formatted v2 compact input record (`{"v": 2, "seats": {...}}`).
        if obj.get("v").and_then(Value::as_u64) == Some(u64::from(INPUT_RECORD_V2))
            && parse_controls(payload).is_ok()
        {
            let seq = self.next_cmd_seq;
            self.next_cmd_seq = self.next_cmd_seq.saturating_add(1);
            let cmd = Command {
                action: Action::Input,
                seat: self.run.state.player,
                tick: tick.max(self.run.state.tick.saturating_add(1)),
                id: format!("mesh-v2-s{seat}-q{sequence}-{seq}"),
                input: payload.clone(),
            };
            let _ = self.run.enqueue(cmd);
            return;
        }

        // 6. Standard flat axis map (`{"moveX": 1.0, "jump": 1.0, ...}`) plus optional reserved keys.
        let has_reserved = obj
            .keys()
            .any(|k| matches!(k.as_str(), "uiEvents" | "params" | "triggers" | "xr"));
        if has_reserved && parse_controls(payload).is_ok() {
            let seq = self.next_cmd_seq;
            self.next_cmd_seq = self.next_cmd_seq.saturating_add(1);
            let cmd = Command {
                action: Action::Input,
                seat: self.run.state.player,
                tick: tick.max(self.run.state.tick.saturating_add(1)),
                id: format!("mesh-res-s{seat}-q{sequence}-{seq}"),
                input: payload.clone(),
            };
            let _ = self.run.enqueue(cmd);
            return;
        }

        let axes = extract_clamped_axes(obj);
        if axes.is_empty() {
            self.seat_axes.remove(&seat);
        } else {
            self.seat_axes.insert(seat, axes);
        }
        self.seat_axes_dirty = true;
    }

    fn flush_seat_axes_command(&mut self) {
        if !self.seat_axes_dirty || self.run.state.play.is_none() {
            return;
        }
        self.seat_axes_dirty = false;

        let mut seats_obj = Map::new();
        for (&seat, axes) in &self.seat_axes {
            if usize::from(seat) < world::network_view::MAX_COMPACT_SEATS {
                seats_obj.insert(seat.to_string(), Value::Object(axes.clone()));
            }
        }
        let mut record = Map::new();
        record.insert("v".to_owned(), json!(INPUT_RECORD_V2));
        record.insert("seats".to_owned(), Value::Object(seats_obj));

        let seq = self.next_cmd_seq;
        self.next_cmd_seq = self.next_cmd_seq.saturating_add(1);
        let cmd = Command {
            action: Action::Input,
            seat: self.run.state.player,
            tick: self.run.state.tick.saturating_add(1),
            id: format!("mesh-axes-{seq}"),
            input: Value::Object(record),
        };
        let _ = self.run.enqueue(cmd);
    }

    fn execute_tick(&mut self) {
        let started = Instant::now();

        self.abort_timed_out_handoffs();

        // Expire stale border ghosts and clean them out of `world::Run`.
        let expired_ghosts = self.mesh_shard.expire_stale_ghosts(self.tick);
        if !expired_ghosts.is_empty() {
            let _ = self.sync_ghosts_to_world();
        }

        // Step 3: Drain due cross-shard intents into `world::Run`'s `__meshInbox`.
        let due_intents = self.mesh_shard.drain_intents_for_tick();
        for intent in due_intents {
            let target_actor_id = self.global_to_actor.get(&intent.target_entity).cloned();
            let intent_val = json!({
                "originShard": intent.origin_shard.0,
                "intentId": intent.intent_id,
                "targetShard": intent.target_shard.0,
                "targetEntity": {
                    "originShard": intent.target_entity.origin_shard,
                    "localId": intent.target_entity.local_id,
                },
                "targetActorId": target_actor_id,
                "sourceTick": intent.source_tick,
                "kind": intent.kind,
                "payload": intent.payload,
            });
            if push_mesh_inbox_intent(&mut self.run.state, intent_val).is_ok() {
                self.intents_processed = self.intents_processed.saturating_add(1);
            }
        }

        // Flush any buffered per-seat controls before stepping.
        self.flush_seat_axes_command();

        // Step 4: Advance `world::Run` by one authoritative simulation tick.
        if self.run.state.tick < self.run.state.limit && self.run.state.result.is_none() {
            let _ = self.run.step();
        }
        self.tick = self.run.state.tick;

        // Clear delivered inbox intents after the tick so they are processed once and never overflow.
        let _ = drain_mesh_inbox_intents(&mut self.run.state);

        let new_events: Vec<MeshEvent> = self.run.events[self.last_event_idx..]
            .iter()
            .enumerate()
            .map(|(offset, ev)| MeshEvent {
                id: format!("s{}-e{}", self.shard_id.0, self.last_event_idx + offset),
                tick: ev.tick,
                kind: ev.kind.clone(),
                detail: ev.detail.clone(),
            })
            .collect();
        self.last_event_idx = self.run.events.len();

        // Drain outbound intents emitted by Psychoscript and forward over TCP.
        for raw_intent in drain_mesh_outbox_intents(&mut self.run.state) {
            if let Some(intent) = self.build_outbox_intent(raw_intent) {
                let target = intent.target_shard;
                if target == self.shard_id {
                    self.mesh_shard.ingest_intent(intent);
                } else {
                    let _ = self.send_to_shard(target, &MeshMessage::CrossShardIntent(intent));
                }
            }
        }

        // Step 5: Capture `TickSlab`, discover any newly spawned local actors, and detect crossings.
        self.slab.capture(self.tick, &self.run.state, &self.project);
        self.adopt_new_local_actors();

        let mut slab_removed: Vec<GlobalNetId> = self.pending_slab_removals.drain(..).collect();
        let vanished_local: Vec<u32> = self.slab.removed.clone();
        for net_id in vanished_local {
            if let Some(actor_id) = self.slab.table.get_name(net_id)
                && !self.tracked_ghosts.contains(actor_id)
                && let Some(&gid) = self.actor_to_global.get(actor_id)
                && self
                    .mesh_shard
                    .ownership_of(gid)
                    .is_some_and(EntityOwnership::is_owned)
            {
                self.mesh_shard.unregister_entity(gid);
                slab_removed.push(gid);
            }
        }

        let owned_entities = self.collect_owned_mesh_entities();
        let (velocities, radii) = self.collect_owned_physics_metadata(&owned_entities);

        let crossings = self
            .mesh_shard
            .detect_crossings(&owned_entities, &self.topology);
        for (root_gid, target_shard) in crossings {
            let _ = self.initiate_handoff_for_root(root_gid, target_shard);
        }

        // Step 6: Extract 1-cell border `GhostBatch`es for every adjacent neighbor and send over TCP.
        let ghost_batches = self.mesh_shard.extract_border_ghosts(
            &owned_entities,
            &velocities,
            &radii,
            &self.topology,
            self.tick,
        );
        for batch in ghost_batches {
            let target = batch.to_shard;
            let _ = self.send_to_shard(target, &MeshMessage::GhostBatch(batch));
        }

        // Step 7: Build `SlabFrame` and stream to every subscribed proxy.
        if !self.proxy_conns.is_empty() {
            let digest = self.run.state.digest();
            let frame = self.mesh_shard.build_slab_frame(
                self.tick,
                digest,
                owned_entities.clone(),
                slab_removed,
                new_events,
            );
            self.broadcast_to_proxies(&MeshMessage::SlabFrame(frame));
        }

        let tick_ms = started.elapsed().as_secs_f32() * 1000.0;
        self.record_tick_ms(tick_ms);

        // Step 8: Periodic health telemetry and subtree checkpoints to coordinator.
        if self.health_interval_ticks > 0
            && self.tick > 0
            && self.tick % self.health_interval_ticks == 0
        {
            let health =
                self.mesh_shard
                    .build_health(self.tick, self.tick_ms_p95(), &owned_entities);
            self.send_to_coordinator(&MeshMessage::Health(health));
        }

        if self.checkpoint_interval_ticks > 0
            && self.tick > 0
            && self.tick % self.checkpoint_interval_ticks == 0
        {
            let snapshots = self.export_owned_root_snapshots();
            if !snapshots.is_empty() {
                self.send_to_coordinator(&MeshMessage::CheckpointBatch {
                    shard: self.shard_id,
                    tick: self.tick,
                    snapshots,
                });
            }
        }

        self.publish_status();
    }

    fn adopt_new_local_actors(&mut self) {
        let Some(assign) = self.topology.shards.get(&self.shard_id) else {
            return;
        };
        let bounds = assign.bounds;
        let epoch = assign.epoch.max(1);
        let cell_size = self.mesh_shard.config.cell_size;

        let candidates: Vec<(String, [f32; 3], Option<String>)> = self
            .slab
            .current
            .values()
            .filter(|q| {
                !self.tracked_ghosts.contains(&q.id)
                    && !self.actor_to_global.contains_key(&q.id)
                    && !is_static_environment(&self.project, &q.id, &self.initial_actor_seats)
            })
            .map(|q| (q.id.clone(), q.world_pos(), q.parent_id.clone()))
            .collect();

        for (actor_id, pos, parent_id) in candidates {
            let parent_owned = parent_id.as_deref().is_some_and(|pid| {
                self.actor_to_global.get(pid).is_some_and(|pgid| {
                    self.mesh_shard
                        .ownership_of(*pgid)
                        .is_some_and(EntityOwnership::is_owned)
                })
            });
            let cell = CellBounds::cell_of_pos(pos, cell_size);
            if parent_owned || bounds.contains_cell(cell) {
                let gid = self.resolve_or_alloc_global_id(&actor_id);
                let seat = self.initial_actor_seats.get(&actor_id).copied();
                self.mesh_shard.register_owned(gid, epoch, seat);
                if let Some(s) = seat {
                    self.seat_to_actor.insert(s, actor_id);
                    self.seat_to_global.insert(s, gid);
                }
            }
        }
    }

    fn collect_owned_mesh_entities(&self) -> Vec<MeshEntity> {
        let mut out = Vec::new();
        for q in self.slab.current.values() {
            if self.tracked_ghosts.contains(&q.id) {
                continue;
            }
            let Some(&gid) = self.actor_to_global.get(&q.id) else {
                continue;
            };
            let Some(EntityOwnership::Owned { epoch, seat, .. }) =
                self.mesh_shard.ownership_of(gid)
            else {
                continue;
            };
            let parent_gid = q
                .parent_id
                .as_ref()
                .and_then(|pid| self.actor_to_global.get(pid).copied());
            let mut ent =
                MeshEntity::from_quantized(q, gid, self.shard_id, *epoch, true, parent_gid);
            ent.owner_seat = *seat;
            ent.visibility = effective_entity_visibility(&self.project, &q.id);
            ent.team = entity_team(&self.project, &q.id, None).map(str::to_owned);
            out.push(ent);
        }
        out
    }

    fn collect_owned_physics_metadata(
        &self,
        owned_entities: &[MeshEntity],
    ) -> (BTreeMap<GlobalNetId, [f32; 3]>, BTreeMap<GlobalNetId, f32>) {
        let mut velocities = BTreeMap::new();
        let mut radii = BTreeMap::new();
        let Some(play) = self.run.state.play.as_ref() else {
            return (velocities, radii);
        };
        for ent in owned_entities {
            if let Some(pose) = play.physics.pose(&ent.id) {
                velocities.insert(ent.global_id, pose.velocity);
            }
            if let Some(body) = play.physics.body(&ent.id) {
                radii.insert(ent.global_id, shape_bounding_radius(&body.shape));
            }
        }
        (velocities, radii)
    }

    fn sync_ghosts_to_world(&mut self) -> Result<()> {
        if self.run.state.play.is_none() {
            return Ok(());
        }
        let mut poses = Vec::new();
        let mut seen_ids = BTreeSet::new();
        for ghost in self.mesh_shard.ghosts() {
            let actor_id = &ghost.entity.id;
            if !valid_id(actor_id) || !seen_ids.insert(actor_id.clone()) {
                continue;
            }
            if self.is_locally_owned_or_migrating_actor(actor_id) {
                continue;
            }
            let translation = sanitize_vec3(dequantize_pos(ghost.entity.pos), 99_000.0);
            let rotation = normalize_quat_or_identity(unpack_quat_smallest_three(ghost.entity.rot));
            let scale = sanitize_scale(dequantize_scale(ghost.entity.scale));
            let linear_velocity = sanitize_vec3(ghost.linear_velocity, 9_900.0);
            let radius_m = if ghost.radius_m.is_finite() {
                ghost.radius_m.clamp(0.1, 16.0)
            } else {
                DEFAULT_GHOST_RADIUS_M
            };
            poses.push(BorderGhostPose {
                id: actor_id.clone(),
                translation,
                rotation,
                scale,
                linear_velocity,
                radius_m,
                visible: ghost.entity.visible,
            });
        }
        sync_border_ghosts(&mut self.run.state, &mut self.tracked_ghosts, &poses)
            .map_err(anyhow::Error::msg)
    }

    fn is_locally_owned_or_migrating_actor(&self, actor_id: &str) -> bool {
        self.actor_to_global.get(actor_id).is_some_and(|gid| {
            self.mesh_shard
                .ownership_of(*gid)
                .is_some_and(|o| o.is_owned() || o.is_migrating())
        })
    }

    fn build_outbox_intent(&mut self, raw: Value) -> Option<CrossShardIntent> {
        let obj = raw.as_object()?;
        let kind = obj
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("event")
            .to_owned();
        let payload = obj.get("payload").cloned().unwrap_or_else(|| raw.clone());

        let mut target_entity: Option<GlobalNetId> = None;
        let mut inferred_shard: Option<ShardId> = None;

        if let Some(te) = obj.get("targetEntity") {
            if let Some(te_obj) = te.as_object() {
                let origin = te_obj
                    .get("originShard")
                    .and_then(Value::as_u64)
                    .and_then(|v| u16::try_from(v).ok());
                let local = te_obj
                    .get("localId")
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok());
                if let (Some(o), Some(l)) = (origin, local) {
                    target_entity = Some(GlobalNetId::new(o, l));
                }
            } else if let Some(packed) = te.as_u64() {
                target_entity = Some(GlobalNetId::unpack(packed));
            } else if let Some(actor_name) = te.as_str() {
                let (gid, shard) = self.lookup_actor_target(actor_name);
                target_entity = gid;
                inferred_shard = shard;
            }
        }

        if target_entity.is_none()
            && let Some(actor_name) = obj
                .get("targetActorId")
                .or_else(|| obj.get("target"))
                .and_then(Value::as_str)
        {
            let (gid, shard) = self.lookup_actor_target(actor_name);
            target_entity = gid;
            inferred_shard = shard;
        }

        let target_entity = target_entity.unwrap_or_default();

        if inferred_shard.is_none()
            && let Some(state) = self.mesh_shard.ownership_of(target_entity)
        {
            inferred_shard = match state {
                EntityOwnership::Ghost { from_shard, .. } => Some(*from_shard),
                EntityOwnership::Migrating { to_shard, .. } => Some(*to_shard),
                EntityOwnership::Owned { .. } => Some(self.shard_id),
            };
        }

        let explicit_shard = obj
            .get("targetShard")
            .and_then(Value::as_u64)
            .and_then(|v| u16::try_from(v).ok())
            .map(ShardId);

        let pos_shard = obj
            .get("pos")
            .and_then(parse_vec3_value)
            .and_then(|pos| self.topology.owner_of_pos(pos));

        let target_shard = explicit_shard.or(inferred_shard).or(pos_shard)?;

        Some(
            self.mesh_shard
                .create_intent(target_shard, target_entity, self.tick, kind, payload),
        )
    }

    fn lookup_actor_target(&self, actor_name: &str) -> (Option<GlobalNetId>, Option<ShardId>) {
        if let Some(ghost) = self.mesh_shard.ghosts().find(|g| g.entity.id == actor_name) {
            return (Some(ghost.entity.global_id), Some(ghost.entity.owner_shard));
        }
        if let Some(&gid) = self.actor_to_global.get(actor_name) {
            let shard = self.mesh_shard.ownership_of(gid).map(|o| match o {
                EntityOwnership::Owned { .. } => self.shard_id,
                EntityOwnership::Migrating { to_shard, .. } => *to_shard,
                EntityOwnership::Ghost { from_shard, .. } => *from_shard,
            });
            return (Some(gid), shard);
        }
        (None, None)
    }

    fn export_owned_root_snapshots(&mut self) -> Vec<EntitySubtreeSnapshot> {
        let roots = self.owned_root_entities_in_bounds(None);
        let mut snapshots = Vec::with_capacity(roots.len());
        for root_gid in roots {
            let Some(root_actor_id) = self.global_to_actor.get(&root_gid).cloned() else {
                continue;
            };
            let Some(EntityOwnership::Owned {
                epoch,
                seat,
                last_input_seq,
            }) = self.mesh_shard.ownership_of(root_gid).cloned()
            else {
                continue;
            };
            let Ok(subtree) = export_subtree(&self.run.state, &self.project, &root_actor_id) else {
                continue;
            };
            if let Ok(snap) =
                snapshot_from_world_subtree(&subtree, epoch, seat, last_input_seq, |name| {
                    self.resolve_or_alloc_global_id(name)
                })
            {
                snapshots.push(snap);
            }
        }
        snapshots
    }

    fn actor_world_pos(&self, actor_id: &str) -> Option<[f32; 3]> {
        if let Some(play) = self.run.state.play.as_ref() {
            if let Some(phys) = play.physics.pose(actor_id) {
                return Some(phys.translation);
            }
            if let Some(pose) = play.poses.get(actor_id) {
                return Some(pose.translation);
            }
        }
        self.slab
            .table
            .get_id(actor_id)
            .and_then(|nid| self.slab.current.get(&nid))
            .map(|q| q.world_pos())
    }

    fn snapshot_actor_positions(&self) -> BTreeMap<String, [f32; 3]> {
        let mut out = BTreeMap::new();
        if let Some(play) = self.run.state.play.as_ref() {
            for (id, pose) in &play.poses {
                out.insert(id.clone(), pose.translation);
            }
        }
        out
    }

    fn send_to_coordinator(&mut self, msg: &MeshMessage) {
        let Some(conn) = self.coordinator_conn.as_mut() else {
            return;
        };
        if conn.send(msg).is_err() {
            self.coordinator_conn = None;
            self.coordinator_retry_at = Some(Instant::now() + RECONNECT_BACKOFF);
        }
    }

    fn broadcast_to_proxies(&mut self, msg: &MeshMessage) {
        let mut dead = Vec::new();
        for (pid, conn) in &mut self.proxy_conns {
            if conn.send(msg).is_err() {
                dead.push(pid.clone());
            }
        }
        if !dead.is_empty() {
            for pid in dead {
                self.proxy_conns.remove(&pid);
            }
            self.publish_status();
        }
    }

    fn notify_seat_owner_changed(
        &mut self,
        seat: u8,
        new_owner: ShardId,
        epoch: u32,
        handoff_tick: u32,
    ) {
        let msg = MeshMessage::SeatOwnerChanged {
            seat,
            new_owner,
            epoch,
            handoff_tick,
        };
        self.broadcast_to_proxies(&msg);
        self.send_to_coordinator(&msg);
    }

    fn send_handoff_reply(
        &mut self,
        from_shard: ShardId,
        source: &MessageSource,
        reply: &MeshMessage,
    ) {
        if self.send_to_shard(from_shard, reply).is_err() {
            self.send_source_reply(source, reply);
        }
    }

    fn send_source_reply(&mut self, source: &MessageSource, msg: &MeshMessage) {
        match source {
            MessageSource::Coordinator => self.send_to_coordinator(msg),
            MessageSource::Shard(sid) => {
                let _ = self.send_to_shard(*sid, msg);
            }
            MessageSource::Proxy(pid) => {
                if let Some(conn) = self.proxy_conns.get_mut(pid)
                    && conn.send(msg).is_err()
                {
                    self.proxy_conns.remove(pid);
                    self.publish_status();
                }
            }
            MessageSource::Unclassified(cid) => {
                if let Some(conn) = self.unclassified_conns.get_mut(cid)
                    && conn.send(msg).is_err()
                {
                    self.unclassified_conns.remove(cid);
                }
            }
        }
    }

    fn send_to_shard(&mut self, target: ShardId, msg: &MeshMessage) -> Result<()> {
        ensure!(
            target != self.shard_id,
            "cannot send S2S frame to self ({target:?})"
        );

        // 1. Try any already-open TCP connection to `target`, pruning broken sockets.
        if let Some(list) = self.neighbor_conns.get_mut(&target) {
            let idx = 0;
            while idx < list.len() {
                if list[idx].conn.send(msg).is_ok() {
                    return Ok(());
                }
                list.remove(idx);
            }
            if list.is_empty() {
                self.neighbor_conns.remove(&target);
            }
        }

        // 2. Lazily dial `target` using the address in `self.topology`.
        let now = Instant::now();
        if self
            .neighbor_retry_at
            .get(&target)
            .is_some_and(|&at| now < at)
        {
            bail!("dial to shard {target:?} is backing off");
        }
        let addr = self
            .topology
            .shards
            .get(&target)
            .map(|a| a.address.trim().to_owned())
            .filter(|a| !a.is_empty() && !a.ends_with(":0"))
            .with_context(|| format!("no routable address for shard {target:?} in topology"))?;

        let sender = format!("shard-{}@{}", self.shard_id.0, self.local_addr);
        let (mut conn, welcome_topo) = match MeshConnection::connect_with_tls(
            &addr,
            sender,
            Some(self.shard_id),
            &self.token,
            NEIGHBOR_CONNECT_TIMEOUT,
            self.s2s_tls.as_ref().map(|t| &t.client),
        ) {
            Ok(pair) => {
                self.neighbor_retry_at.remove(&target);
                pair
            }
            Err(err) => {
                self.neighbor_retry_at
                    .insert(target, now + RECONNECT_BACKOFF);
                return Err(err);
            }
        };

        if welcome_topo.version > self.topology.version && !welcome_topo.shards.is_empty() {
            self.apply_topology(welcome_topo);
        }

        conn.send(msg)?;
        self.neighbor_conns
            .entry(target)
            .or_default()
            .push(NeighborConn {
                dialed_addr: Some(addr),
                conn,
            });
        Ok(())
    }

    fn record_tick_ms(&mut self, ms: f32) {
        if self.tick_ms_samples.len() >= TICK_MS_WINDOW {
            self.tick_ms_samples.pop_front();
        }
        self.tick_ms_samples.push_back(ms);
    }

    fn tick_ms_p95(&self) -> f32 {
        if self.tick_ms_samples.is_empty() {
            return 0.0;
        }
        let mut sorted: Vec<f32> = self.tick_ms_samples.iter().copied().collect();
        sorted.sort_by(|a, b| a.total_cmp(b));
        let idx = ((sorted.len() as f32) * 0.95).ceil() as usize;
        sorted[idx.saturating_sub(1).min(sorted.len() - 1)]
    }

    fn current_status(&self) -> ShardStatus {
        ShardStatus {
            shard_id: self.shard_id,
            tick: self.tick,
            topology_version: self.mesh_shard.topology_version,
            bounds: self.mesh_shard.bounds(),
            owned_entities: self.mesh_shard.owned_count(),
            ghost_entities: self.mesh_shard.ghost_count(),
            handoffs_completed: self.handoffs_completed,
            handoffs_received: self.handoffs_received,
            intents_processed: self.intents_processed,
            recoveries_applied: self.recoveries_applied,
            subscribed_proxies: self.proxy_conns.len(),
        }
    }

    fn publish_status(&self) {
        let snapshot = self.current_status();
        if let Ok(mut guard) = self.shared_status.lock() {
            *guard = snapshot;
        }
    }
}

enum MessageSource {
    Coordinator,
    Shard(ShardId),
    Proxy(String),
    Unclassified(u64),
}

fn subtree_from_snapshot_or_records(
    snapshot: &EntitySubtreeSnapshot,
    fallback_tick: u32,
) -> Result<WorldSubtree> {
    if let Ok(subtree) = world_subtree_from_snapshot(snapshot) {
        return Ok(subtree);
    }
    ensure!(
        !snapshot.entities.is_empty(),
        "snapshot for {:?} has neither serialized WorldSubtree nor entity records",
        snapshot.root_id
    );
    let mut entities = Vec::with_capacity(snapshot.entities.len());
    for rec in &snapshot.entities {
        entities.push(world_entity_from_record(rec));
    }
    let state_entries: BTreeMap<String, Value> = snapshot
        .actor_state
        .iter()
        .filter(|(k, _)| k.as_str() != "__worldSubtree")
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    Ok(WorldSubtree {
        root_id: snapshot.root_id.clone(),
        tick: fallback_tick,
        entities,
        state_entries,
        timers: BTreeMap::new(),
    })
}

fn world_entity_from_record(rec: &SubtreeEntityRecord) -> WorldSubtreeEntity {
    let translation = sanitize_vec3(rec.translation, 9999.0);
    let rotation = normalize_quat_or_identity(rec.rotation);
    let scale = sanitize_scale(rec.scale);
    let linear_velocity = sanitize_vec3(rec.linear_velocity, 9999.0);
    let angular_velocity = sanitize_vec3(rec.angular_velocity, 999.0);

    let mut presentation = rec
        .presentation
        .as_ref()
        .and_then(|v| serde_json::from_value::<Presentation>(v.clone()).ok())
        .unwrap_or_default();
    presentation.translation = translation;
    presentation.rotation = rotation;
    presentation.scale = scale;
    presentation.visible = rec.visible;

    WorldSubtreeEntity {
        id: rec.id.clone(),
        parent_id: rec.parent_id.clone(),
        translation,
        rotation,
        scale,
        linear_velocity,
        angular_velocity,
        grounded: rec.grounded,
        presentation,
        local_transform: None,
        body: None,
        body_enabled: true,
        components: rec.components.clone(),
        sdk_handle: None,
        sdk_bindings: BTreeMap::new(),
    }
}

fn extract_clamped_axes(obj: &Map<String, Value>) -> Map<String, Value> {
    let mut axes = Map::new();
    for (k, v) in obj {
        if !valid_id(k)
            || matches!(
                k.as_str(),
                "uiEvents" | "params" | "triggers" | "xr" | "v" | "seats"
            )
        {
            continue;
        }
        if let Some(num) = v.as_f64()
            && num.is_finite()
        {
            let clamped = num.clamp(-1.0, 1.0);
            if clamped.abs() >= 1e-4 {
                axes.insert(k.clone(), json!(clamped));
            }
        }
    }
    axes
}

fn sanitize_spawn_pos(pos: [f32; 3]) -> [f32; 3] {
    sanitize_vec3(pos, 9999.0)
}

fn sanitize_vec3(v: [f32; 3], limit: f32) -> [f32; 3] {
    [
        if v[0].is_finite() {
            v[0].clamp(-limit, limit)
        } else {
            0.0
        },
        if v[1].is_finite() {
            v[1].clamp(-limit, limit)
        } else {
            0.0
        },
        if v[2].is_finite() {
            v[2].clamp(-limit, limit)
        } else {
            0.0
        },
    ]
}

fn sanitize_scale(s: [f32; 3]) -> [f32; 3] {
    [
        if s[0].is_finite() {
            s[0].clamp(0.001, 1000.0)
        } else {
            1.0
        },
        if s[1].is_finite() {
            s[1].clamp(0.001, 1000.0)
        } else {
            1.0
        },
        if s[2].is_finite() {
            s[2].clamp(0.001, 1000.0)
        } else {
            1.0
        },
    ]
}

fn normalize_quat_or_identity(q: [f32; 4]) -> [f32; 4] {
    if !q.iter().all(|v| v.is_finite()) {
        return [0.0, 0.0, 0.0, 1.0];
    }
    let len_sq = q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3];
    if len_sq <= 1e-12 {
        return [0.0, 0.0, 0.0, 1.0];
    }
    let inv = len_sq.sqrt().recip();
    [q[0] * inv, q[1] * inv, q[2] * inv, q[3] * inv]
}

fn parse_vec3_value(val: &Value) -> Option<[f32; 3]> {
    let arr = val.as_array()?;
    if arr.len() != 3 {
        return None;
    }
    let x = arr[0].as_f64()? as f32;
    let y = arr[1].as_f64()? as f32;
    let z = arr[2].as_f64()? as f32;
    (x.is_finite() && y.is_finite() && z.is_finite()).then_some([x, y, z])
}

fn shape_bounding_radius(shape: &Shape) -> f32 {
    match shape {
        Shape::Sphere { radius } => *radius,
        Shape::Box { half_extents } => (half_extents[0] * half_extents[0]
            + half_extents[1] * half_extents[1]
            + half_extents[2] * half_extents[2])
            .sqrt(),
        Shape::Capsule {
            radius,
            half_height,
        } => *radius + *half_height,
        Shape::Cylinder {
            radius,
            half_height,
            ..
        }
        | Shape::Cone {
            radius,
            half_height,
            ..
        } => (radius * radius + half_height * half_height).sqrt(),
        Shape::Convex { vertices, .. } | Shape::Mesh { vertices, .. } => vertices
            .iter()
            .map(|v| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt())
            .fold(DEFAULT_GHOST_RADIUS_M, f32::max),
        Shape::Compound { parts } => parts
            .iter()
            .map(shape_bounding_radius)
            .fold(DEFAULT_GHOST_RADIUS_M, f32::max),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::protocol::ShardAssignment;

    fn loopback_denied(err: &anyhow::Error) -> bool {
        err.chain().any(|cause| {
            let text = cause.to_string();
            text.contains("Operation not permitted") || text.contains("PermissionDenied")
        })
    }

    fn build_seam_crossing_project() -> (Project, Vec<u8>) {
        let mut p = engine::project::template("blank").expect("blank template");
        p.game.play.as_mut().unwrap().sdk = None;
        let src = r#"
function step(f) {
  const dx = (f.input.moveX || 0) * 24.0 * f.dt
  const hero = f.actors.hero
  if (!hero) return {}
  return {
    actors: {
      hero: {
        translation: [hero.translation[0] + dx, hero.translation[1], hero.translation[2]]
      }
    }
  }
}
return { step }
"#;
        p.scripts.insert(p.game.rules.clone(), src.into());
        let extra: Vec<world::Entity> = serde_json::from_value(json!([
            {
                "id": "hero",
                "name": "Hero",
                "components": {
                    "Transform": {"translation": [-2.0, 1.0, 0.0]},
                    "Body": {"kind": "kinematic", "shape": {"type": "box", "halfExtents": [0.4, 0.9, 0.4]}},
                    "Visual": {"kind": "capsule"}
                }
            },
            {
                "id": "pack",
                "name": "Backpack",
                "parent": "hero",
                "components": {
                    "Transform": {"translation": [0.0, 0.5, -0.35]},
                    "Driver": {},
                    "Visual": {"kind": "box"}
                }
            }
        ]))
        .expect("scene entities");
        p.scene.entities.extend(extra);
        let code = cook_rules(src).expect("cook rules");
        (p, code)
    }

    fn wait_until(timeout: Duration, mut cond: impl FnMut() -> bool) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if cond() {
                return true;
            }
            thread::sleep(Duration::from_millis(5));
        }
        cond()
    }

    #[test]
    fn live_two_shard_tcp_border_ghost_injection_and_hysteresis_seam_handoff() {
        let (project, code) = build_seam_crossing_project();
        let token = "live-shard-test-secret";

        // Shard 0 owns x in [-128, 0); Shard 1 owns x in [0, 128) (cell_size = 32 m).
        let bounds0 = CellBounds::new([-4, -1, -4], [-1, 1, 4]);
        let bounds1 = CellBounds::new([0, -1, -4], [3, 1, 4]);
        let initial_topo = MeshTopology {
            version: 1,
            cell_size: 32.0,
            shards: BTreeMap::from([
                (
                    ShardId(0),
                    ShardAssignment {
                        shard: ShardId(0),
                        bounds: bounds0,
                        address: "127.0.0.1:0".into(),
                        epoch: 1,
                    },
                ),
                (
                    ShardId(1),
                    ShardAssignment {
                        shard: ShardId(1),
                        bounds: bounds1,
                        address: "127.0.0.1:0".into(),
                        epoch: 1,
                    },
                ),
            ]),
        };

        let mut cfg0 = ShardServerConfig::new(
            ShardId(0),
            "127.0.0.1:0",
            token,
            initial_topo.clone(),
            project.clone(),
        );
        cfg0.compiled_rules = Some(code.clone());
        cfg0.tick_interval = Duration::from_millis(8);
        cfg0.hysteresis_m = 2.5;
        cfg0.halo_cells = 1;
        cfg0.initial_actor_seats.insert("hero".into(), 0);

        let shard0 = match start_shard_server(cfg0) {
            Ok(h) => h,
            Err(err) if loopback_denied(&err) => return,
            Err(err) => panic!("start shard 0 failed: {err:#}"),
        };

        let mut cfg1 = ShardServerConfig::new(
            ShardId(1),
            "127.0.0.1:0",
            token,
            initial_topo.clone(),
            project,
        );
        cfg1.compiled_rules = Some(code);
        cfg1.tick_interval = Duration::from_millis(8);
        cfg1.hysteresis_m = 2.5;
        cfg1.halo_cells = 1;

        let shard1 = match start_shard_server(cfg1) {
            Ok(h) => h,
            Err(err) if loopback_denied(&err) => {
                shard0.shutdown();
                return;
            }
            Err(err) => panic!("start shard 1 failed: {err:#}"),
        };

        // Publish both live ephemeral addresses into both shards' topologies.
        let mut live_topo = initial_topo;
        live_topo.version = 2;
        live_topo.shards.get_mut(&ShardId(0)).unwrap().address = shard0.addr().to_string();
        live_topo.shards.get_mut(&ShardId(1)).unwrap().address = shard1.addr().to_string();
        shard0.update_topology(live_topo.clone()).unwrap();
        shard1.update_topology(live_topo).unwrap();

        // 1. Verify live TCP border-ghost sync AND kinematic ghost injection into Shard 1's world::Run.
        let ghost_synced = wait_until(Duration::from_secs(3), || {
            shard1.status().ghost_entities >= 1
                && shard1.tracked_ghosts().is_ok_and(|g| g.contains("hero"))
        });
        assert!(
            ghost_synced,
            "Shard 1 did not mirror hero as a kinematic border ghost over TCP: status={:?}",
            shard1.status()
        );
        let shard1_actors_before = shard1.snapshot_actors().unwrap();
        let ghost_pos = shard1_actors_before
            .get("hero")
            .expect("hero border ghost must be injected into Shard 1 world::Run");
        assert!(
            (ghost_pos[0] - (-2.0)).abs() < 0.25,
            "unexpected border ghost x position: {ghost_pos:?}"
        );
        assert!(
            !shard1.owned_actor_ids().unwrap().contains("hero"),
            "hero must not yet be owned by Shard 1 before crossing hysteresis"
        );

        // 2. Connect a live proxy subscriber to Shard 0 and drive hero +X past x = +2.5 m hysteresis!
        let (mut proxy_conn0, _) = MeshConnection::connect(
            &shard0.addr().to_string(),
            "test-proxy",
            None,
            token,
            Duration::from_secs(2),
        )
        .expect("connect proxy to shard 0");
        proxy_conn0
            .send(&MeshMessage::ProxySubscribe {
                proxy_id: "test-proxy".into(),
                shards: vec![ShardId(0)],
            })
            .unwrap();
        proxy_conn0
            .send(&MeshMessage::SeatInput(ForwardedInput {
                seat: 0,
                sequence: 1,
                tick: 1,
                payload: json!({ "move": [1.0, 0.0, 0.0] }),
            }))
            .unwrap();

        let handed_off = wait_until(Duration::from_secs(5), || {
            shard0.status().handoffs_completed >= 1 && shard1.status().handoffs_received >= 1
        });
        assert!(
            handed_off,
            "expected live TCP hysteresis handoff from Shard 0 to Shard 1: s0={:?} s1={:?}",
            shard0.status(),
            shard1.status()
        );

        // Verify Shard 1 now owns BOTH hero and its child pack, while Shard 0 released ownership.
        let s1_owned = shard1.owned_actor_ids().unwrap();
        assert!(
            s1_owned.contains("hero"),
            "Shard 1 must own hero: {s1_owned:?}"
        );
        assert!(
            s1_owned.contains("pack"),
            "Shard 1 must own mounted child pack: {s1_owned:?}"
        );
        let s0_owned = shard0.owned_actor_ids().unwrap();
        assert!(
            !s0_owned.contains("hero") && !s0_owned.contains("pack"),
            "Shard 0 must release hero + pack after handoff: {s0_owned:?}"
        );

        // Verify proxy received both SlabFrame and SeatOwnerChanged over TCP.
        let mut saw_slab = false;
        let mut saw_owner_change = false;
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && !(saw_slab && saw_owner_change) {
            match proxy_conn0.recv_timeout(Duration::from_millis(50)) {
                Ok(Some(MeshMessage::SlabFrame(_))) => saw_slab = true,
                Ok(Some(MeshMessage::SeatOwnerChanged {
                    seat: 0,
                    new_owner: ShardId(1),
                    epoch,
                    ..
                })) => {
                    assert!(epoch >= 2);
                    saw_owner_change = true;
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
        assert!(saw_slab, "expected SlabFrame on subscribed proxy link");
        assert!(
            saw_owner_change,
            "expected SeatOwnerChanged(seat=0 -> Shard 1) on subscribed proxy link"
        );

        // 3. Continue driving hero on Shard 1 via live SeatInput and verify smooth +X progress.
        let x_after_handoff = shard1.snapshot_actors().unwrap()["hero"][0];
        assert!(
            x_after_handoff >= 2.4,
            "hero should be past +2.5 m hysteresis on Shard 1, got x={x_after_handoff}"
        );

        let (mut proxy_conn1, _) = MeshConnection::connect(
            &shard1.addr().to_string(),
            "test-proxy-1",
            None,
            token,
            Duration::from_secs(2),
        )
        .expect("connect proxy to shard 1");
        proxy_conn1
            .send(&MeshMessage::SeatInput(ForwardedInput {
                seat: 0,
                sequence: 2,
                tick: 1,
                payload: json!({ "moveX": 1.0 }),
            }))
            .unwrap();

        let moved_further = wait_until(Duration::from_secs(3), || {
            shard1
                .snapshot_actors()
                .ok()
                .and_then(|m| m.get("hero").copied())
                .is_some_and(|p| p[0] > x_after_handoff + 1.0)
        });
        assert!(
            moved_further,
            "hero should keep moving smoothly in +X on Shard 1 after handoff"
        );

        shard0.shutdown();
        shard1.shutdown();
    }

    #[test]
    fn live_rebalance_split_drain_spawn_intent_and_recovery_hydration() {
        let (project, code) = build_seam_crossing_project();
        let token = "live-rebalance-secret";

        // Shard 0 initially owns cells [0..=3] (x in [0, 128)); Shard 1 starts idle standby.
        let initial_topo = MeshTopology {
            version: 1,
            cell_size: 32.0,
            shards: BTreeMap::from([(
                ShardId(0),
                ShardAssignment {
                    shard: ShardId(0),
                    bounds: CellBounds::new([0, -1, -2], [3, 1, 2]),
                    address: "127.0.0.1:0".into(),
                    epoch: 1,
                },
            )]),
        };

        let mut cfg0 = ShardServerConfig::new(
            ShardId(0),
            "127.0.0.1:0",
            token,
            initial_topo.clone(),
            project.clone(),
        );
        cfg0.compiled_rules = Some(code.clone());
        cfg0.tick_interval = Duration::from_millis(8);
        let shard0 = match start_shard_server(cfg0) {
            Ok(h) => h,
            Err(err) if loopback_denied(&err) => return,
            Err(err) => panic!("start shard 0 failed: {err:#}"),
        };

        let mut cfg1 =
            ShardServerConfig::new(ShardId(1), "127.0.0.1:0", token, initial_topo, project);
        cfg1.compiled_rules = Some(code);
        cfg1.tick_interval = Duration::from_millis(8);
        let shard1 = match start_shard_server(cfg1) {
            Ok(h) => h,
            Err(err) if loopback_denied(&err) => {
                shard0.shutdown();
                return;
            }
            Err(err) => panic!("start shard 1 failed: {err:#}"),
        };

        // 1. RequestSpawn for seat 1 at x = 80.0 (cell [2, 0, 0]) on Shard 0.
        let (mut ctrl0, _) = MeshConnection::connect(
            &shard0.addr().to_string(),
            "test-proxy",
            None,
            token,
            Duration::from_secs(2),
        )
        .unwrap();
        ctrl0
            .send(&MeshMessage::RequestSpawn {
                seat: 1,
                client_id: "bob".into(),
                pos: [80.0, 1.0, 0.0],
            })
            .unwrap();
        let spawn_reply = ctrl0
            .recv_timeout(Duration::from_secs(2))
            .unwrap()
            .expect("expected SpawnAck");
        let spawned_gid = match spawn_reply {
            MeshMessage::SpawnAck {
                seat: 1,
                owner_shard: ShardId(0),
                root_global_id,
                ..
            } => root_global_id,
            other => panic!("unexpected SpawnAck reply: {other:?}"),
        };

        // 2. Broadcast split topology + RebalancePlan::Split draining cells [2..=3] to Shard 1.
        let keep_bounds = CellBounds::new([0, -1, -2], [1, 1, 2]);
        let transfer_bounds = CellBounds::new([2, -1, -2], [3, 1, 2]);
        let split_topo = MeshTopology {
            version: 2,
            cell_size: 32.0,
            shards: BTreeMap::from([
                (
                    ShardId(0),
                    ShardAssignment {
                        shard: ShardId(0),
                        bounds: keep_bounds,
                        address: shard0.addr().to_string(),
                        epoch: 2,
                    },
                ),
                (
                    ShardId(1),
                    ShardAssignment {
                        shard: ShardId(1),
                        bounds: transfer_bounds,
                        address: shard1.addr().to_string(),
                        epoch: 1,
                    },
                ),
            ]),
        };
        shard1.update_topology(split_topo.clone()).unwrap();
        ctrl0
            .send(&MeshMessage::TopologyUpdate {
                topology: split_topo,
            })
            .unwrap();
        ctrl0
            .send(&MeshMessage::Rebalance(RebalancePlan::Split {
                from_shard: ShardId(0),
                new_shard: ShardId(1),
                keep_bounds,
                transfer_bounds,
                new_topology_version: 2,
            }))
            .unwrap();

        let drained = wait_until(Duration::from_secs(3), || {
            shard0.status().handoffs_completed >= 1 && shard1.status().handoffs_received >= 1
        });
        assert!(
            drained,
            "expected rebalance split drain from Shard 0 to Shard 1: s0={:?} s1={:?}",
            shard0.status(),
            shard1.status()
        );
        assert!(shard1.owned_actor_ids().unwrap().contains("seat-1"));
        assert!(!shard0.owned_actor_ids().unwrap().contains("seat-1"));

        // 3. Deliver CrossShardIntent and RecoverEntities hydration over TCP to Shard 1.
        let (mut ctrl1, _) = MeshConnection::connect(
            &shard1.addr().to_string(),
            "test-proxy-1",
            None,
            token,
            Duration::from_secs(2),
        )
        .unwrap();
        ctrl1
            .send(&MeshMessage::ProxySubscribe {
                proxy_id: "test-proxy-1".into(),
                shards: vec![ShardId(1)],
            })
            .unwrap();
        ctrl1
            .send(&MeshMessage::CrossShardIntent(CrossShardIntent {
                origin_shard: ShardId(0),
                intent_id: 77,
                target_shard: ShardId(1),
                target_entity: spawned_gid,
                source_tick: 10,
                kind: "impulse".into(),
                payload: json!({ "force": [2.0, 0.0, 0.0] }),
            }))
            .unwrap();

        let survivor_gid = GlobalNetId::new(9, 42);
        ctrl1
            .send(&MeshMessage::RecoverEntities {
                shard: ShardId(1),
                from_dead_shard: ShardId(9),
                topology_version: 3,
                snapshots: vec![EntitySubtreeSnapshot {
                    root_global_id: survivor_gid,
                    root_id: "survivor".into(),
                    authority_epoch: 4,
                    owner_seat: Some(2),
                    last_input_seq: 12,
                    entities: vec![SubtreeEntityRecord {
                        global_id: survivor_gid,
                        id: "survivor".into(),
                        parent_id: None,
                        translation: [72.0, 1.0, 0.0],
                        rotation: [0.0, 0.0, 0.0, 1.0],
                        scale: [1.0, 1.0, 1.0],
                        linear_velocity: [0.0; 3],
                        angular_velocity: [0.0; 3],
                        grounded: true,
                        visible: true,
                        components: BTreeMap::new(),
                        presentation: None,
                    }],
                    actor_state: BTreeMap::new(),
                    timers: Vec::new(),
                }],
            })
            .unwrap();

        let recovered = wait_until(Duration::from_secs(3), || {
            shard1.status().recoveries_applied >= 1 && shard1.status().intents_processed >= 1
        });
        assert!(
            recovered,
            "expected Shard 1 to apply recovery & process cross-shard intent: {:?}",
            shard1.status()
        );
        assert!(shard1.owned_actor_ids().unwrap().contains("survivor"));
        let survivor_pos = shard1.snapshot_actors().unwrap()["survivor"];
        assert!((survivor_pos[0] - 72.0).abs() < 1e-3);

        // Subscribed proxy must receive SeatOwnerChanged for recovered seat 2 at epoch 5.
        let mut saw_recovery_owner = false;
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && !saw_recovery_owner {
            if let Ok(Some(MeshMessage::SeatOwnerChanged {
                seat: 2,
                new_owner: ShardId(1),
                epoch: 5,
                ..
            })) = ctrl1.recv_timeout(Duration::from_millis(50))
            {
                saw_recovery_owner = true;
            }
        }
        assert!(
            saw_recovery_owner,
            "expected SeatOwnerChanged for recovered seat 2 at epoch 5"
        );

        shard0.shutdown();
        shard1.shutdown();
    }

    #[test]
    fn live_coordinator_and_two_shards_full_mtls_border_ghost_and_handoff() {
        use super::super::{
            coordinator_server::{CoordinatorServerConfig, start_coordinator_server},
            tls::{MeshClientTls, test_certs::generate_test_mtls_bundle},
        };

        let bundle = generate_test_mtls_bundle("mesh-e2e");
        let coord_mtls = bundle.s2s_mtls();
        let shard_mtls = bundle.s2s_mtls();
        let proxy_client_tls = bundle.s2s_client_mtls();
        let rogue_client_tls = MeshClientTls::from_pem_files(&bundle.rogue_client_files())
            .expect("load rogue client TLS");

        let (project, code) = build_seam_crossing_project();
        let token = "live-mtls-mesh-secret";

        // Shard 0 owns x in [-128, 0); Shard 1 owns x in [0, 128) (cell_size = 32 m).
        let bounds0 = CellBounds::new([-4, -1, -4], [-1, 1, 4]);
        let bounds1 = CellBounds::new([0, -1, -4], [3, 1, 4]);
        let initial_topo = MeshTopology {
            version: 1,
            cell_size: 32.0,
            shards: BTreeMap::from([
                (
                    ShardId(0),
                    ShardAssignment {
                        shard: ShardId(0),
                        bounds: bounds0,
                        address: "127.0.0.1:0".into(),
                        epoch: 1,
                    },
                ),
                (
                    ShardId(1),
                    ShardAssignment {
                        shard: ShardId(1),
                        bounds: bounds1,
                        address: "127.0.0.1:0".into(),
                        epoch: 1,
                    },
                ),
            ]),
        };

        // 1. Start CoordinatorServer with mTLS required (disable cold-merge so both shards stay partitioned).
        let mut policy = super::super::coordinator::RebalancePolicy::default();
        policy.merge_seats = 0;
        policy.merge_entities = 0;
        policy.merge_tick_ms = 0.0;
        let coord = match start_coordinator_server(CoordinatorServerConfig {
            bind_addr: "127.0.0.1:0".into(),
            token: token.into(),
            initial_topology: initial_topo.clone(),
            rebalance_policy: policy,
            poll_interval: Duration::from_millis(2),
            s2s_tls: Some(coord_mtls.server),
            ..CoordinatorServerConfig::default()
        }) {
            Ok(h) => h,
            Err(err) if loopback_denied(&err) => return,
            Err(err) => panic!("start mTLS coordinator failed: {err:#}"),
        };
        assert!(
            coord.status().s2s_tls_enabled,
            "coordinator status must report s2s_tls_enabled = true"
        );
        let coord_addr = coord.addr().to_string();

        // Plaintext and rogue-cert peers must be rejected by the mTLS coordinator.
        assert!(
            MeshConnection::connect(
                &coord_addr,
                "plain-client",
                None,
                token,
                Duration::from_secs(2),
            )
            .is_err(),
            "mTLS coordinator must reject plaintext S2S peer"
        );
        assert!(
            MeshConnection::connect_with_tls(
                &coord_addr,
                "rogue-client",
                None,
                token,
                Duration::from_secs(2),
                Some(&rogue_client_tls),
            )
            .is_err(),
            "mTLS coordinator must reject rogue-CA client certificate"
        );

        // Connect an mTLS proxy observer to the coordinator to verify SeatOwnerChanged relay.
        let (mut coord_proxy, _) = MeshConnection::connect_with_tls(
            &coord_addr,
            "mtls-coord-proxy",
            None,
            token,
            Duration::from_secs(3),
            Some(&proxy_client_tls),
        )
        .expect("connect mTLS proxy to coordinator");
        assert!(coord_proxy.is_tls());

        // 2. Start Shard 0 and Shard 1 with full mTLS enabled, discovering each other through the coordinator.
        let mut cfg0 = ShardServerConfig::new(
            ShardId(0),
            "127.0.0.1:0",
            token,
            initial_topo.clone(),
            project.clone(),
        );
        cfg0.coordinator_addr = Some(coord_addr.clone());
        cfg0.compiled_rules = Some(code.clone());
        cfg0.tick_interval = Duration::from_millis(8);
        cfg0.health_interval_ticks = 8;
        cfg0.checkpoint_interval_ticks = 12;
        cfg0.hysteresis_m = 2.5;
        cfg0.halo_cells = 1;
        cfg0.initial_actor_seats.insert("hero".into(), 0);
        cfg0.s2s_tls = Some(shard_mtls.clone());

        let shard0 = match start_shard_server(cfg0) {
            Ok(h) => h,
            Err(err) if loopback_denied(&err) => {
                coord.shutdown();
                return;
            }
            Err(err) => panic!("start mTLS shard 0 failed: {err:#}"),
        };

        let mut cfg1 = ShardServerConfig::new(
            ShardId(1),
            "127.0.0.1:0",
            token,
            initial_topo,
            project,
        );
        cfg1.coordinator_addr = Some(coord_addr);
        cfg1.compiled_rules = Some(code);
        cfg1.tick_interval = Duration::from_millis(8);
        cfg1.health_interval_ticks = 8;
        cfg1.checkpoint_interval_ticks = 12;
        cfg1.hysteresis_m = 2.5;
        cfg1.halo_cells = 1;
        cfg1.s2s_tls = Some(shard_mtls);

        let shard1 = match start_shard_server(cfg1) {
            Ok(h) => h,
            Err(err) if loopback_denied(&err) => {
                shard0.shutdown();
                coord.shutdown();
                return;
            }
            Err(err) => panic!("start mTLS shard 1 failed: {err:#}"),
        };

        // Wait for both shards to register with the coordinator, receive each other's live addresses,
        // and persist at least one checkpoint over mTLS.
        let coord_synced = wait_until(Duration::from_secs(5), || {
            let st = coord.status();
            let topo = coord.topology();
            st.s2s_tls_enabled
                && st.connected_shards == vec![ShardId(0), ShardId(1)]
                && st.checkpoints_stored >= 1
                && topo
                    .shards
                    .get(&ShardId(0))
                    .is_some_and(|a| a.address == shard0.addr().to_string())
                && topo
                    .shards
                    .get(&ShardId(1))
                    .is_some_and(|a| a.address == shard1.addr().to_string())
        });
        assert!(
            coord_synced,
            "expected both mTLS shards to register and checkpoint with coordinator: status={:?} topo={:?}",
            coord.status(),
            coord.topology()
        );

        // 3. Verify shard-to-shard mTLS border-ghost replication from Shard 0 to Shard 1.
        let ghost_synced = wait_until(Duration::from_secs(5), || {
            shard1.status().ghost_entities >= 1
                && shard1.tracked_ghosts().is_ok_and(|g| g.contains("hero"))
        });
        assert!(
            ghost_synced,
            "expected Shard 1 to mirror hero border ghost over mTLS: s0={:?} s1={:?}",
            shard0.status(),
            shard1.status()
        );
        let ghost_pos = shard1.snapshot_actors().unwrap()["hero"];
        assert!(
            (ghost_pos[0] - (-2.0)).abs() < 0.25,
            "unexpected mTLS border ghost position: {ghost_pos:?}"
        );

        // Verify Shard 0 rejects rogue-cert mTLS peer.
        assert!(
            MeshConnection::connect_with_tls(
                &shard0.addr().to_string(),
                "rogue-proxy",
                None,
                token,
                Duration::from_secs(2),
                Some(&rogue_client_tls),
            )
            .is_err(),
            "mTLS shard listener must reject rogue-CA client certificate"
        );

        // 4. Drive hero across the x = 0 seam (+2.5 m hysteresis) over mTLS and verify atomic handoff.
        let (mut shard0_proxy, _) = MeshConnection::connect_with_tls(
            &shard0.addr().to_string(),
            "mtls-shard0-proxy",
            None,
            token,
            Duration::from_secs(3),
            Some(&proxy_client_tls),
        )
        .expect("connect mTLS proxy to shard 0");
        assert!(shard0_proxy.is_tls());
        shard0_proxy
            .send(&MeshMessage::ProxySubscribe {
                proxy_id: "mtls-shard0-proxy".into(),
                shards: vec![ShardId(0)],
            })
            .unwrap();
        shard0_proxy
            .send(&MeshMessage::SeatInput(ForwardedInput {
                seat: 0,
                sequence: 1,
                tick: 1,
                payload: json!({ "move": [1.0, 0.0, 0.0] }),
            }))
            .unwrap();

        let handed_off = wait_until(Duration::from_secs(5), || {
            shard0.status().handoffs_completed >= 1 && shard1.status().handoffs_received >= 1
        });
        assert!(
            handed_off,
            "expected live mTLS seam handoff from Shard 0 to Shard 1: s0={:?} s1={:?}",
            shard0.status(),
            shard1.status()
        );

        let s1_owned = shard1.owned_actor_ids().unwrap();
        assert!(
            s1_owned.contains("hero") && s1_owned.contains("pack"),
            "Shard 1 must own hero + mounted child pack after mTLS handoff: {s1_owned:?}"
        );
        let s0_owned = shard0.owned_actor_ids().unwrap();
        assert!(
            !s0_owned.contains("hero") && !s0_owned.contains("pack"),
            "Shard 0 must release hero + pack after mTLS handoff: {s0_owned:?}"
        );

        // Verify SeatOwnerChanged propagated over mTLS through Coordinator -> Proxy.
        let mut saw_coord_seat_change = false;
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && !saw_coord_seat_change {
            match coord_proxy.recv_timeout(Duration::from_millis(50)) {
                Ok(Some(MeshMessage::SeatOwnerChanged {
                    seat: 0,
                    new_owner: ShardId(1),
                    epoch,
                    ..
                })) => {
                    assert!(epoch >= 2);
                    saw_coord_seat_change = true;
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
        assert!(
            saw_coord_seat_change,
            "expected Coordinator to relay SeatOwnerChanged(seat=0 -> Shard 1) over mTLS"
        );

        shard0.shutdown();
        shard1.shutdown();
        coord.shutdown();
    }
}
