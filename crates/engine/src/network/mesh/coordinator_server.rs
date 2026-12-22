//! Live Phase 5 `CoordinatorServer` daemon with automated rebalance broadcasting,
//! SQLite checkpoint persistence, and shard crash-failover recovery.

use super::{
    coordinator::{MeshCoordinator, MeshStore, RebalancePolicy},
    protocol::{
        CellBounds, MeshMessage, MeshTopology, RebalancePlan, ShardAssignment, ShardHealth, ShardId,
    },
    tls::MeshServerTls,
    transport::{MeshConnection, MeshListener},
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    net::SocketAddr,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const ACCEPT_HANDSHAKE_TIMEOUT: Duration = Duration::from_millis(500);
const MAX_ACCEPTS_PER_TICK: usize = 32;
const MAX_MESSAGES_PER_PEER_PER_TICK: usize = 64;

/// Runtime configuration for the live mesh coordinator daemon.
#[derive(Clone, Debug)]
pub struct CoordinatorServerConfig {
    pub bind_addr: String,
    pub token: String,
    pub db_path: Option<PathBuf>,
    pub initial_topology: MeshTopology,
    pub rebalance_policy: RebalancePolicy,
    pub heartbeat_timeout: Duration,
    pub poll_interval: Duration,
    pub s2s_tls: Option<MeshServerTls>,
}

impl Default for CoordinatorServerConfig {
    fn default() -> Self {
        Self {
            bind_addr: "127.0.0.1:7000".into(),
            token: String::new(),
            db_path: None,
            initial_topology: MeshTopology {
                version: 0,
                cell_size: 64.0,
                shards: BTreeMap::new(),
            },
            rebalance_policy: RebalancePolicy::default(),
            heartbeat_timeout: Duration::from_secs(5),
            poll_interval: Duration::from_millis(5),
            s2s_tls: None,
        }
    }
}

/// Live operational telemetry snapshot reported by `CoordinatorHandle::status()`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoordinatorStatus {
    pub topology_version: u64,
    pub active_shards: usize,
    pub connected_shards: Vec<ShardId>,
    pub connected_proxies: Vec<String>,
    pub idle_standby_shards: Vec<ShardId>,
    pub rebalances_applied: u64,
    pub failovers_completed: u64,
    pub checkpoints_stored: u64,
    #[serde(default)]
    pub s2s_tls_enabled: bool,
}

struct SharedCoordinatorState {
    topology: MeshTopology,
    status: CoordinatorStatus,
}

enum ControlCommand {
    UpdateShardAddress {
        shard: ShardId,
        addr: String,
        reply: Sender<Result<()>>,
    },
}

/// Handle controlling a running `CoordinatorServer` background daemon thread.
pub struct CoordinatorHandle {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    shared: Arc<Mutex<SharedCoordinatorState>>,
    cmd_tx: Sender<ControlCommand>,
    thread: Option<JoinHandle<()>>,
}

impl CoordinatorHandle {
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn status(&self) -> CoordinatorStatus {
        self.shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .status
            .clone()
    }

    pub fn topology(&self) -> MeshTopology {
        self.shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .topology
            .clone()
    }

    /// Update a shard's advertised listen address in the live topology (or idle standby pool),
    /// persist the new topology version to SQLite, and broadcast `TopologyUpdate` to all peers.
    pub fn update_shard_address(&self, shard: ShardId, addr: String) -> Result<()> {
        ensure!(
            !addr.trim().is_empty(),
            "shard address for {:?} cannot be empty",
            shard
        );
        let (reply_tx, reply_rx) = mpsc::channel();
        self.cmd_tx
            .send(ControlCommand::UpdateShardAddress {
                shard,
                addr,
                reply: reply_tx,
            })
            .map_err(|_| anyhow!("coordinator server thread is no longer running"))?;
        reply_rx
            .recv()
            .map_err(|_| anyhow!("coordinator server stopped before completing address update"))?
    }

    /// Gracefully stop the coordinator daemon thread and wait for it to join.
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

impl Drop for CoordinatorHandle {
    fn drop(&mut self) {
        self.stop_and_join();
    }
}

struct PeerState {
    conn: MeshConnection,
    sender: String,
    shard: Option<ShardId>,
    last_seen: Instant,
}

#[derive(Clone, Copy, Debug)]
struct ShardLiveness {
    connected: bool,
    last_seen: Instant,
}

enum OutboundAction {
    BroadcastAll(MeshMessage),
    BroadcastProxies(MeshMessage),
    SendToShard(ShardId, MeshMessage),
}

struct CoordinatorRuntime {
    config: CoordinatorServerConfig,
    listener: MeshListener,
    coordinator: MeshCoordinator,
    topology: MeshTopology,
    idle_shards: BTreeMap<ShardId, String>,
    health: BTreeMap<ShardId, ShardHealth>,
    store: MeshStore,
    peers: BTreeMap<u64, PeerState>,
    next_peer_id: u64,
    shard_liveness: BTreeMap<ShardId, ShardLiveness>,
    last_tick: u32,
    last_rebalance_tick: Option<u32>,
    rebalances_applied: u64,
    failovers_completed: u64,
    checkpoints_stored: u64,
    shared: Arc<Mutex<SharedCoordinatorState>>,
    cmd_rx: Receiver<ControlCommand>,
    stop: Arc<AtomicBool>,
}

/// Start a live `CoordinatorServer` daemon thread accepting S2S mesh shards and edge proxies.
pub fn start_coordinator_server(config: CoordinatorServerConfig) -> Result<CoordinatorHandle> {
    let store = match &config.db_path {
        Some(path) => MeshStore::open(path)
            .with_context(|| format!("open mesh coordinator store at {}", path.display()))?,
        None => MeshStore::in_memory().context("open in-memory mesh coordinator store")?,
    };

    let mut initial_topology = config.initial_topology.clone();
    if !initial_topology.cell_size.is_finite() || initial_topology.cell_size <= 0.0 {
        initial_topology.cell_size = 1.0;
    }

    let (topology, should_persist) = match store.load_latest_topology()? {
        Some(persisted) if persisted.version > initial_topology.version => (persisted, false),
        Some(persisted)
            if persisted.version == initial_topology.version
                && initial_topology.shards.is_empty()
                && !persisted.shards.is_empty() =>
        {
            (persisted, false)
        }
        _ => (initial_topology, true),
    };

    let coordinator = rebuild_coordinator(
        &topology,
        &BTreeMap::new(),
        &BTreeMap::new(),
        config.rebalance_policy,
    )?;
    if should_persist {
        store.save_topology(&topology, 0)?;
    }

    let listener = MeshListener::bind_with_tls(
        &config.bind_addr,
        &config.token,
        topology.clone(),
        config.s2s_tls.clone(),
    )
    .with_context(|| format!("bind mesh coordinator on {}", config.bind_addr))?;
    let local_addr = listener.local_addr()?;

    let initial_status = CoordinatorStatus {
        topology_version: topology.version,
        active_shards: topology.shards.len(),
        connected_shards: Vec::new(),
        connected_proxies: Vec::new(),
        idle_standby_shards: Vec::new(),
        rebalances_applied: 0,
        failovers_completed: 0,
        checkpoints_stored: 0,
        s2s_tls_enabled: listener.is_tls(),
    };

    let shared = Arc::new(Mutex::new(SharedCoordinatorState {
        topology: topology.clone(),
        status: initial_status,
    }));
    let stop = Arc::new(AtomicBool::new(false));
    let (cmd_tx, cmd_rx) = mpsc::channel();

    let runtime = CoordinatorRuntime {
        config,
        listener,
        coordinator,
        topology,
        idle_shards: BTreeMap::new(),
        health: BTreeMap::new(),
        store,
        peers: BTreeMap::new(),
        next_peer_id: 1,
        shard_liveness: BTreeMap::new(),
        last_tick: 0,
        last_rebalance_tick: None,
        rebalances_applied: 0,
        failovers_completed: 0,
        checkpoints_stored: 0,
        shared: Arc::clone(&shared),
        cmd_rx,
        stop: Arc::clone(&stop),
    };

    let thread = thread::Builder::new()
        .name("mesh-coordinator".into())
        .spawn(move || runtime.run())
        .context("spawn mesh coordinator daemon thread")?;

    Ok(CoordinatorHandle {
        addr: local_addr,
        stop,
        shared,
        cmd_tx,
        thread: Some(thread),
    })
}

impl CoordinatorRuntime {
    fn run(mut self) {
        while !self.stop.load(Ordering::Relaxed) {
            let mut did_work = false;

            if self.accept_incoming_peers() {
                did_work = true;
            }
            if self.process_control_commands() {
                did_work = true;
            }
            if self.poll_peers() {
                did_work = true;
            }
            if self.check_failovers() {
                did_work = true;
            }

            self.publish_shared_state();

            if !did_work {
                sleep_interruptible(self.config.poll_interval, &self.stop);
            }
        }
    }

    fn accept_incoming_peers(&mut self) -> bool {
        let mut accepted_any = false;
        for _ in 0..MAX_ACCEPTS_PER_TICK {
            if self.stop.load(Ordering::Relaxed) {
                break;
            }
            match self.listener.try_accept_handshake(ACCEPT_HANDSHAKE_TIMEOUT) {
                Ok(Some((conn, sender, shard))) => {
                    accepted_any = true;
                    self.admit_peer(conn, sender, shard);
                }
                Ok(None) => break,
                Err(err) => {
                    eprintln!("mesh coordinator: rejected incoming peer handshake: {err:#}");
                }
            }
        }
        accepted_any
    }

    fn admit_peer(&mut self, conn: MeshConnection, sender: String, shard: Option<ShardId>) {
        let now = Instant::now();
        let advertised_addr = parse_advertised_address(&sender);
        let fallback_addr = conn
            .peer_addr()
            .map(|a| a.to_string())
            .unwrap_or_else(|_| sender.clone());

        // Replace any stale connection registered for the same ShardId so reconnects
        // do not leave duplicate sockets or trigger false disconnect failovers.
        if let Some(shard_id) = shard {
            let stale_ids: Vec<u64> = self
                .peers
                .iter()
                .filter(|(_, p)| p.shard == Some(shard_id))
                .map(|(&pid, _)| pid)
                .collect();
            for pid in stale_ids {
                self.peers.remove(&pid);
            }
        }

        let peer_id = self.next_peer_id;
        self.next_peer_id = self.next_peer_id.saturating_add(1);
        self.peers.insert(
            peer_id,
            PeerState {
                conn,
                sender,
                shard,
                last_seen: now,
            },
        );

        let Some(shard_id) = shard else {
            return;
        };

        if let Some(assignment) = self.topology.shards.get(&shard_id) {
            self.shard_liveness.insert(
                shard_id,
                ShardLiveness {
                    connected: true,
                    last_seen: now,
                },
            );
            if let Some(new_addr) = advertised_addr {
                if assignment.address != new_addr {
                    if let Err(err) = self.apply_shard_address_update(shard_id, new_addr) {
                        eprintln!(
                            "mesh coordinator: failed updating advertised address for {shard_id:?}: {err:#}"
                        );
                    }
                }
            }
        } else {
            let standby_addr = advertised_addr
                .or_else(|| self.idle_shards.get(&shard_id).cloned())
                .unwrap_or(fallback_addr);
            if let Err(err) = self
                .coordinator
                .add_idle_shard(shard_id, standby_addr.clone())
            {
                eprintln!(
                    "mesh coordinator: failed registering idle standby {shard_id:?}: {err:#}"
                );
            } else {
                self.idle_shards.insert(shard_id, standby_addr);
            }
        }
    }

    fn process_control_commands(&mut self) -> bool {
        let mut processed_any = false;
        while let Ok(cmd) = self.cmd_rx.try_recv() {
            processed_any = true;
            match cmd {
                ControlCommand::UpdateShardAddress { shard, addr, reply } => {
                    let res = self.apply_shard_address_update(shard, addr);
                    let _ = reply.send(res);
                }
            }
        }
        processed_any
    }

    fn apply_shard_address_update(&mut self, shard: ShardId, addr: String) -> Result<()> {
        if let Some(assignment) = self.topology.shards.get(&shard) {
            if assignment.address == addr {
                return Ok(());
            }
            let mut next_topology = self.topology.clone();
            next_topology
                .shards
                .get_mut(&shard)
                .expect("shard present in topology")
                .address = addr;
            next_topology.version = next_topology.version.saturating_add(1);

            let next_coordinator = rebuild_coordinator(
                &next_topology,
                &self.idle_shards,
                &self.health,
                *self.coordinator.policy(),
            )?;
            self.store.save_topology(&next_topology, self.last_tick)?;
            self.topology = next_topology;
            self.coordinator = next_coordinator;
            self.listener.set_topology(self.topology.clone());
            self.dispatch_outbound(vec![OutboundAction::BroadcastAll(
                MeshMessage::TopologyUpdate {
                    topology: self.topology.clone(),
                },
            )]);
            return Ok(());
        }

        if self.idle_shards.contains_key(&shard) {
            self.coordinator.add_idle_shard(shard, addr.clone())?;
            self.idle_shards.insert(shard, addr);
            return Ok(());
        }

        bail!("shard {:?} is not registered in topology or idle pool", shard)
    }

    fn poll_peers(&mut self) -> bool {
        let peer_ids: Vec<u64> = self.peers.keys().copied().collect();
        let mut did_work = false;
        let mut dead_peers = Vec::new();
        let mut inbound: Vec<(u64, Option<ShardId>, MeshMessage)> = Vec::new();

        for peer_id in peer_ids {
            let Some(peer) = self.peers.get_mut(&peer_id) else {
                continue;
            };
            let peer_shard = peer.shard;
            for _ in 0..MAX_MESSAGES_PER_PEER_PER_TICK {
                match peer.conn.try_recv() {
                    Ok(Some(msg)) => {
                        did_work = true;
                        peer.last_seen = Instant::now();
                        inbound.push((peer_id, peer_shard, msg));
                    }
                    Ok(None) => break,
                    Err(_) => {
                        did_work = true;
                        dead_peers.push(peer_id);
                        break;
                    }
                }
            }
        }

        // Remove dead peers before handling inbound rebalance triggers so a dead standby
        // cannot be chosen as a split target, while still persisting any final checkpoints
        // received from a dying active shard before check_failovers() runs.
        for &peer_id in &dead_peers {
            self.remove_dead_peer(peer_id);
        }

        let mut outbound = Vec::new();
        for (peer_id, peer_shard, msg) in inbound {
            let now = Instant::now();
            if !dead_peers.contains(&peer_id) {
                if let Some(shard_id) = peer_shard {
                    if self.topology.shards.contains_key(&shard_id) {
                        self.shard_liveness.insert(
                            shard_id,
                            ShardLiveness {
                                connected: true,
                                last_seen: now,
                            },
                        );
                    }
                }
            }
            self.handle_message(msg, now, &mut outbound);
        }

        if !outbound.is_empty() {
            self.dispatch_outbound(outbound);
        }

        did_work
    }

    fn handle_message(
        &mut self,
        msg: MeshMessage,
        now: Instant,
        outbound: &mut Vec<OutboundAction>,
    ) {
        match msg {
            MeshMessage::Health(health) => {
                self.last_tick = self.last_tick.max(health.tick);
                if self.topology.shards.contains_key(&health.shard)
                    && self
                        .shard_liveness
                        .get(&health.shard)
                        .is_some_and(|l| l.connected)
                {
                    self.shard_liveness.insert(
                        health.shard,
                        ShardLiveness {
                            connected: true,
                            last_seen: now,
                        },
                    );
                }
                self.health.insert(health.shard, health.clone());
                self.coordinator.record_health(health.clone());

                let in_cooldown = self.last_rebalance_tick.is_some_and(|last| {
                    health.tick.saturating_sub(last) < self.coordinator.policy().cooldown_ticks
                });
                if in_cooldown {
                    return;
                }

                if let Some(plan) = self.coordinator.evaluate_rebalance(health.tick) {
                    self.apply_rebalance_plan(plan, health.tick, now, outbound);
                }
            }
            MeshMessage::CheckpointBatch {
                shard,
                tick,
                snapshots,
            } => {
                self.last_tick = self.last_tick.max(tick);
                for snap in &snapshots {
                    match self.store.checkpoint_entity(shard, snap, tick) {
                        Ok(true) => {
                            self.checkpoints_stored = self.checkpoints_stored.saturating_add(1);
                        }
                        Ok(false) => {}
                        Err(err) => {
                            eprintln!(
                                "mesh coordinator: failed storing checkpoint {} for {shard:?}: {err:#}",
                                snap.root_id
                            );
                        }
                    }
                }
            }
            MeshMessage::SeatOwnerChanged {
                seat,
                new_owner,
                epoch,
                handoff_tick,
            } => {
                self.last_tick = self.last_tick.max(handoff_tick);
                outbound.push(OutboundAction::BroadcastProxies(
                    MeshMessage::SeatOwnerChanged {
                        seat,
                        new_owner,
                        epoch,
                        handoff_tick,
                    },
                ));
            }
            _ => {}
        }
    }

    fn apply_rebalance_plan(
        &mut self,
        plan: RebalancePlan,
        tick: u32,
        now: Instant,
        outbound: &mut Vec<OutboundAction>,
    ) {
        let mut next_topology = self.topology.clone();
        let next_version = next_topology.version.saturating_add(1);
        let mut broadcasted_plan = plan.clone();

        match &mut broadcasted_plan {
            RebalancePlan::Split {
                from_shard,
                new_shard,
                keep_bounds,
                transfer_bounds,
                new_topology_version,
            } => {
                let Some(new_addr) = self.idle_shards.get(new_shard).cloned() else {
                    return;
                };
                let Some(from_assignment) = next_topology.shards.get_mut(from_shard) else {
                    return;
                };
                from_assignment.bounds = *keep_bounds;
                from_assignment.epoch = from_assignment.epoch.saturating_add(1);
                next_topology.shards.insert(
                    *new_shard,
                    ShardAssignment {
                        shard: *new_shard,
                        bounds: *transfer_bounds,
                        address: new_addr,
                        epoch: 1,
                    },
                );
                next_topology.version = next_version;
                *new_topology_version = next_version;
            }
            RebalancePlan::Merge {
                absorbed_shard,
                into_shard,
                merged_bounds,
                new_topology_version,
            } => {
                if next_topology.shards.remove(absorbed_shard).is_none() {
                    return;
                }
                let Some(into_assignment) = next_topology.shards.get_mut(into_shard) else {
                    return;
                };
                into_assignment.bounds = *merged_bounds;
                into_assignment.epoch = into_assignment.epoch.saturating_add(1);
                next_topology.version = next_version;
                *new_topology_version = next_version;
            }
        }

        if let Err(err) = self.coordinator.apply_rebalance(&plan, tick) {
            eprintln!("mesh coordinator: failed applying rebalance plan: {err:#}");
            return;
        }

        if let Err(err) = self.store.save_topology(&next_topology, tick) {
            eprintln!("mesh coordinator: failed persisting rebalanced topology: {err:#}");
        }
        if let Err(err) = self.store.record_rebalance(&broadcasted_plan, tick) {
            eprintln!("mesh coordinator: failed recording rebalance audit entry: {err:#}");
        }

        self.topology = next_topology;
        self.idle_shards = self.coordinator.idle_shards().clone();
        self.last_rebalance_tick = Some(tick);
        self.rebalances_applied = self.rebalances_applied.saturating_add(1);

        match &broadcasted_plan {
            RebalancePlan::Split { new_shard, .. } => {
                // Refresh newly activated shard liveness so a quiet standby does not immediately time out.
                let connected = self
                    .peers
                    .values_mut()
                    .find(|p| p.shard == Some(*new_shard))
                    .map(|p| {
                        p.last_seen = now;
                        true
                    })
                    .unwrap_or(false);
                self.shard_liveness.insert(
                    *new_shard,
                    ShardLiveness {
                        connected,
                        last_seen: now,
                    },
                );
            }
            RebalancePlan::Merge { absorbed_shard, .. } => {
                self.shard_liveness.remove(absorbed_shard);
                self.health.remove(absorbed_shard);
            }
        }

        self.listener.set_topology(self.topology.clone());
        outbound.push(OutboundAction::BroadcastAll(MeshMessage::TopologyUpdate {
            topology: self.topology.clone(),
        }));
        outbound.push(OutboundAction::BroadcastAll(MeshMessage::Rebalance(
            broadcasted_plan,
        )));
    }

    fn remove_dead_peer(&mut self, peer_id: u64) {
        let Some(peer) = self.peers.remove(&peer_id) else {
            return;
        };
        let Some(shard_id) = peer.shard else {
            return;
        };

        // Do not mark the shard dead if a fresh replacement connection already exists for this ShardId.
        let still_connected = self.peers.values().any(|p| p.shard == Some(shard_id));
        if still_connected {
            return;
        }

        if self.topology.shards.contains_key(&shard_id) {
            let entry = self.shard_liveness.entry(shard_id).or_insert(ShardLiveness {
                connected: false,
                last_seen: peer.last_seen,
            });
            entry.connected = false;
        } else if self.idle_shards.remove(&shard_id).is_some() {
            match rebuild_coordinator(
                &self.topology,
                &self.idle_shards,
                &self.health,
                *self.coordinator.policy(),
            ) {
                Ok(coord) => self.coordinator = coord,
                Err(err) => {
                    eprintln!(
                        "mesh coordinator: failed rebuilding coordinator after idle shard {shard_id:?} disconnect: {err:#}"
                    );
                }
            }
        }
    }

    fn check_failovers(&mut self) -> bool {
        let now = Instant::now();
        let candidates: Vec<ShardId> = self
            .shard_liveness
            .iter()
            .filter(|(shard_id, liveness)| {
                self.topology.shards.contains_key(shard_id)
                    && (!liveness.connected
                        || now.saturating_duration_since(liveness.last_seen)
                            > self.config.heartbeat_timeout)
            })
            .map(|(&shard_id, _)| shard_id)
            .collect();

        if candidates.is_empty() {
            return false;
        }

        let mut completed_any = false;
        for dead_shard in candidates {
            if !self.topology.shards.contains_key(&dead_shard) {
                continue;
            }

            // Evict any hung TCP connection still attached to the timed-out shard.
            let hung_peer_ids: Vec<u64> = self
                .peers
                .iter()
                .filter(|(_, p)| p.shard == Some(dead_shard))
                .map(|(&pid, _)| pid)
                .collect();
            for pid in hung_peer_ids {
                self.peers.remove(&pid);
            }
            if let Some(liveness) = self.shard_liveness.get_mut(&dead_shard) {
                liveness.connected = false;
            }

            let Some(dead_assignment) = self.topology.shards.get(&dead_shard).cloned() else {
                continue;
            };

            let Some((replacement, next_topology, next_idle)) =
                self.plan_failover(dead_shard, &dead_assignment, now)
            else {
                continue;
            };

            let next_coordinator = match rebuild_coordinator(
                &next_topology,
                &next_idle,
                &self.health,
                *self.coordinator.policy(),
            ) {
                Ok(coord) => coord,
                Err(err) => {
                    eprintln!(
                        "mesh coordinator: failover validation failed for {dead_shard:?} -> {replacement:?}: {err:#}"
                    );
                    continue;
                }
            };

            if let Err(err) = self.store.save_topology(&next_topology, self.last_tick) {
                eprintln!(
                    "mesh coordinator: failed saving failover topology for {dead_shard:?}: {err:#}"
                );
                continue;
            }

            let snapshots = match self.store.load_entities_for_shard(dead_shard) {
                Ok(snaps) => snaps,
                Err(err) => {
                    eprintln!(
                        "mesh coordinator: failed loading checkpoints for dead shard {dead_shard:?}: {err:#}"
                    );
                    Vec::new()
                }
            };

            // Re-checkpoint recovered subtrees under the replacement shard so subsequent
            // cascading failovers retain every entity.
            for snap in &snapshots {
                if let Err(err) = self
                    .store
                    .checkpoint_entity(replacement, snap, self.last_tick)
                {
                    eprintln!(
                        "mesh coordinator: failed reassigning checkpoint {} to {replacement:?}: {err:#}",
                        snap.root_id
                    );
                }
            }

            self.topology = next_topology;
            self.idle_shards = next_idle;
            self.coordinator = next_coordinator;
            self.shard_liveness.remove(&dead_shard);
            self.health.remove(&dead_shard);

            if let Some(peer) = self
                .peers
                .values_mut()
                .find(|p| p.shard == Some(replacement))
            {
                peer.last_seen = now;
            }
            self.shard_liveness.insert(
                replacement,
                ShardLiveness {
                    connected: true,
                    last_seen: now,
                },
            );

            self.listener.set_topology(self.topology.clone());
            self.failovers_completed = self.failovers_completed.saturating_add(1);
            completed_any = true;

            let topology_version = self.topology.version;
            self.dispatch_outbound(vec![
                OutboundAction::BroadcastAll(MeshMessage::TopologyUpdate {
                    topology: self.topology.clone(),
                }),
                OutboundAction::SendToShard(
                    replacement,
                    MeshMessage::RecoverEntities {
                        shard: replacement,
                        from_dead_shard: dead_shard,
                        topology_version,
                        snapshots,
                    },
                ),
            ]);
        }

        completed_any
    }

    fn plan_failover(
        &self,
        dead_shard: ShardId,
        dead_assignment: &ShardAssignment,
        now: Instant,
    ) -> Option<(ShardId, MeshTopology, BTreeMap<ShardId, String>)> {
        let next_version = self.topology.version.saturating_add(1);

        // 1. Prefer a connected idle standby shard for clean 1:1 cell takeover.
        let idle_candidate = self
            .idle_shards
            .iter()
            .find(|&(&sid, _)| self.peers.values().any(|p| p.shard == Some(sid)))
            .map(|(&sid, addr)| (sid, addr.clone()));

        if let Some((replacement, replacement_addr)) = idle_candidate {
            let mut next_topology = self.topology.clone();
            let mut next_idle = self.idle_shards.clone();
            next_topology.shards.remove(&dead_shard);
            next_idle.remove(&replacement);
            next_topology.shards.insert(
                replacement,
                ShardAssignment {
                    shard: replacement,
                    bounds: dead_assignment.bounds,
                    address: replacement_addr,
                    epoch: dead_assignment.epoch.saturating_add(1),
                },
            );
            next_topology.version = next_version;
            return Some((replacement, next_topology, next_idle));
        }

        // 2. Fallback: pick a live healthy connected assigned shard.
        let healthy_shards: Vec<&ShardAssignment> = self
            .topology
            .shards
            .values()
            .filter(|a| {
                a.shard != dead_shard && self.is_healthy_connected_shard(a.shard, now)
            })
            .collect();

        if healthy_shards.is_empty() {
            return None;
        }

        // 2a. Prefer an adjacent exact-face-mergeable shard with lowest seat/entity load.
        let exact_match = healthy_shards
            .iter()
            .filter_map(|a| {
                let merged = exact_merge_bounds(a.bounds, dead_assignment.bounds)?;
                let (seats, entities) = self.shard_load_key(a.shard);
                Some(((seats, entities, a.shard), a.shard, merged))
            })
            .min_by_key(|(rank, _, _)| *rank);

        if let Some((_, replacement, merged_bounds)) = exact_match {
            let mut next_topology = self.topology.clone();
            next_topology.shards.remove(&dead_shard);
            if let Some(target) = next_topology.shards.get_mut(&replacement) {
                target.bounds = merged_bounds;
                target.epoch = target.epoch.saturating_add(1);
            }
            next_topology.version = next_version;
            return Some((replacement, next_topology, self.idle_shards.clone()));
        }

        // 2b. Otherwise choose a healthy shard whose bounding-box union with dead bounds
        // does not overlap any remaining active shard (preferring adjacent shards, then lowest load).
        let bbox_match = healthy_shards
            .iter()
            .filter_map(|a| {
                let union = bounding_union(a.bounds, dead_assignment.bounds);
                let overlaps_other = self.topology.shards.values().any(|other| {
                    other.shard != dead_shard
                        && other.shard != a.shard
                        && other.bounds.intersects(&union)
                });
                if overlaps_other {
                    return None;
                }
                let not_adjacent = !a.bounds.adjacent_to(&dead_assignment.bounds, 1);
                let (seats, entities) = self.shard_load_key(a.shard);
                Some(((not_adjacent, seats, entities, a.shard), a.shard, union))
            })
            .min_by_key(|(rank, _, _)| *rank);

        if let Some((_, replacement, union_bounds)) = bbox_match {
            let mut next_topology = self.topology.clone();
            next_topology.shards.remove(&dead_shard);
            if let Some(target) = next_topology.shards.get_mut(&replacement) {
                target.bounds = union_bounds;
                target.epoch = target.epoch.saturating_add(1);
            }
            next_topology.version = next_version;
            return Some((replacement, next_topology, self.idle_shards.clone()));
        }

        None
    }

    fn is_healthy_connected_shard(&self, shard: ShardId, now: Instant) -> bool {
        let Some(peer) = self.peers.values().find(|p| p.shard == Some(shard)) else {
            return false;
        };
        if now.saturating_duration_since(peer.last_seen) > self.config.heartbeat_timeout {
            return false;
        }
        self.shard_liveness.get(&shard).is_none_or(|l| {
            l.connected && now.saturating_duration_since(l.last_seen) <= self.config.heartbeat_timeout
        })
    }

    fn shard_load_key(&self, shard: ShardId) -> (usize, usize) {
        self.health
            .get(&shard)
            .map(|h| (h.seats, h.owned_entities))
            .unwrap_or((0, 0))
    }

    fn dispatch_outbound(&mut self, actions: Vec<OutboundAction>) {
        let mut dead_peers = Vec::new();

        for action in actions {
            match action {
                OutboundAction::BroadcastAll(msg) => {
                    for (&peer_id, peer) in &mut self.peers {
                        if dead_peers.contains(&peer_id) {
                            continue;
                        }
                        if peer.conn.send(&msg).is_err() {
                            dead_peers.push(peer_id);
                        }
                    }
                }
                OutboundAction::BroadcastProxies(msg) => {
                    for (&peer_id, peer) in &mut self.peers {
                        if peer.shard.is_some() || dead_peers.contains(&peer_id) {
                            continue;
                        }
                        if peer.conn.send(&msg).is_err() {
                            dead_peers.push(peer_id);
                        }
                    }
                }
                OutboundAction::SendToShard(target_shard, msg) => {
                    for (&peer_id, peer) in &mut self.peers {
                        if peer.shard != Some(target_shard) || dead_peers.contains(&peer_id) {
                            continue;
                        }
                        if peer.conn.send(&msg).is_err() {
                            dead_peers.push(peer_id);
                        }
                    }
                }
            }
        }

        for peer_id in dead_peers {
            self.remove_dead_peer(peer_id);
        }
    }

    fn publish_shared_state(&self) {
        let mut connected_shards: Vec<ShardId> =
            self.peers.values().filter_map(|p| p.shard).collect();
        connected_shards.sort();
        connected_shards.dedup();

        let mut connected_proxies: Vec<String> = self
            .peers
            .values()
            .filter(|p| p.shard.is_none())
            .map(|p| p.sender.clone())
            .collect();
        connected_proxies.sort();

        let idle_standby_shards: Vec<ShardId> = self.idle_shards.keys().copied().collect();

        let status = CoordinatorStatus {
            topology_version: self.topology.version,
            active_shards: self.topology.shards.len(),
            connected_shards,
            connected_proxies,
            idle_standby_shards,
            rebalances_applied: self.rebalances_applied,
            failovers_completed: self.failovers_completed,
            checkpoints_stored: self.checkpoints_stored,
            s2s_tls_enabled: self.listener.is_tls(),
        };

        let mut guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        guard.topology = self.topology.clone();
        guard.status = status;
    }
}

fn rebuild_coordinator(
    topology: &MeshTopology,
    idle_shards: &BTreeMap<ShardId, String>,
    health: &BTreeMap<ShardId, ShardHealth>,
    policy: RebalancePolicy,
) -> Result<MeshCoordinator> {
    let mut coord = MeshCoordinator::new(topology.cell_size, policy);
    for (&shard_id, assignment) in &topology.shards {
        ensure!(
            assignment.shard == shard_id,
            "topology key {:?} mismatches assignment shard {:?}",
            shard_id,
            assignment.shard
        );
        coord.register_shard(shard_id, assignment.bounds, assignment.address.clone())?;
    }
    for (&shard_id, addr) in idle_shards {
        if !topology.shards.contains_key(&shard_id) {
            coord.add_idle_shard(shard_id, addr.clone())?;
        }
    }
    for (&shard_id, report) in health {
        if topology.shards.contains_key(&shard_id) {
            coord.record_health(report.clone());
        }
    }
    coord.validate_topology()?;
    Ok(coord)
}

fn is_host_port(candidate: &str) -> bool {
    if candidate.parse::<SocketAddr>().is_ok() {
        return true;
    }
    if let Some((host, port)) = candidate.rsplit_once(':') {
        return !host.is_empty()
            && !host.contains(char::is_whitespace)
            && port.parse::<u16>().is_ok();
    }
    false
}

/// Extract an optional advertised listen address from `Hello.sender`, accepting
/// `"<name>@<host:port>"`, `"shard:<host:port>"`, or bare `"<host:port>"`.
fn parse_advertised_address(sender: &str) -> Option<String> {
    let trimmed = sender.trim();
    if let Some((_, addr)) = trimmed.split_once('@') {
        let addr = addr.trim();
        if is_host_port(addr) {
            return Some(addr.to_owned());
        }
    }
    if let Some(addr) = trimmed.strip_prefix("shard:") {
        let addr = addr.trim();
        if is_host_port(addr) {
            return Some(addr.to_owned());
        }
    }
    if is_host_port(trimmed) {
        return Some(trimmed.to_owned());
    }
    None
}

fn bounding_union(a: CellBounds, b: CellBounds) -> CellBounds {
    CellBounds::new(
        [
            a.min[0].min(b.min[0]),
            a.min[1].min(b.min[1]),
            a.min[2].min(b.min[2]),
        ],
        [
            a.max[0].max(b.max[0]),
            a.max[1].max(b.max[1]),
            a.max[2].max(b.max[2]),
        ],
    )
}

fn exact_merge_bounds(a: CellBounds, b: CellBounds) -> Option<CellBounds> {
    if !a.valid() || !b.valid() || a.intersects(&b) {
        return None;
    }
    for axis in 0..3 {
        let other_match = (0..3)
            .filter(|&o| o != axis)
            .all(|o| a.min[o] == b.min[o] && a.max[o] == b.max[o]);
        if !other_match {
            continue;
        }
        let contiguous = a.max[axis].checked_add(1) == Some(b.min[axis])
            || b.max[axis].checked_add(1) == Some(a.min[axis]);
        if contiguous {
            let merged = bounding_union(a, b);
            if merged.valid()
                && Some(merged.cell_count()) == a.cell_count().checked_add(b.cell_count())
            {
                return Some(merged);
            }
        }
    }
    None
}

fn sleep_interruptible(duration: Duration, stop: &AtomicBool) {
    if duration.is_zero() {
        return;
    }
    let deadline = Instant::now() + duration;
    while !stop.load(Ordering::Relaxed) {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        thread::sleep(remaining.min(Duration::from_millis(10)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::mesh::protocol::{
        EntitySubtreeSnapshot, GlobalNetId, SubtreeEntityRecord,
    };
    use serde_json::json;

    fn sample_snapshot(
        origin_shard: u16,
        local_id: u32,
        root_id: &str,
        epoch: u32,
        pos: [f32; 3],
    ) -> EntitySubtreeSnapshot {
        let gid = GlobalNetId::new(origin_shard, local_id);
        let mut components = BTreeMap::new();
        components.insert("hp".into(), json!(100));
        let mut actor_state = BTreeMap::new();
        actor_state.insert("stamina".into(), json!(85.0));

        EntitySubtreeSnapshot {
            root_global_id: gid,
            root_id: root_id.to_owned(),
            authority_epoch: epoch,
            owner_seat: Some(0),
            last_input_seq: 17,
            entities: vec![SubtreeEntityRecord {
                global_id: gid,
                id: root_id.to_owned(),
                parent_id: None,
                translation: pos,
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: [1.0, 1.0, 1.0],
                linear_velocity: [1.0, 0.0, 0.0],
                angular_velocity: [0.0, 0.0, 0.0],
                grounded: true,
                visible: true,
                components,
                presentation: Some(json!({"clip": "run"})),
            }],
            actor_state,
            timers: vec![json!({"id": "dash", "remaining": 0.5})],
        }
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

    fn recv_matching<T>(
        conn: &mut MeshConnection,
        timeout: Duration,
        mut extract: impl FnMut(MeshMessage) -> Option<T>,
    ) -> T {
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(
                !remaining.is_zero(),
                "timed out waiting for expected MeshMessage"
            );
            let msg = conn
                .recv_timeout(remaining)
                .expect("recv_timeout error")
                .expect("timed out awaiting MeshMessage");
            if let Some(found) = extract(msg) {
                return found;
            }
        }
    }

    fn is_loopback_permitted(err: &anyhow::Error) -> bool {
        !err.chain().any(|c| {
            let s = c.to_string();
            s.contains("Operation not permitted") || s.contains("PermissionDenied")
        })
    }

    fn connect_or_skip(
        addr: &str,
        sender: &str,
        shard: Option<ShardId>,
        token: &str,
        timeout: Duration,
    ) -> Option<(MeshConnection, MeshTopology)> {
        match MeshConnection::connect(addr, sender, shard, token, timeout) {
            Ok(pair) => Some(pair),
            Err(err) if !is_loopback_permitted(&err) => None,
            Err(err) => panic!("connect {sender} failed: {err:#}"),
        }
    }

    #[test]
    fn live_loopback_registration_checkpoints_seat_routing_and_hotspot_split_broadcast() {
        let mut shards = BTreeMap::new();
        shards.insert(
            ShardId(0),
            ShardAssignment {
                shard: ShardId(0),
                bounds: CellBounds::new([0, 0, 0], [7, 0, 3]),
                address: "127.0.0.1:7000".into(),
                epoch: 1,
            },
        );
        let initial_topology = MeshTopology {
            version: 1,
            cell_size: 64.0,
            shards,
        };
        let token = "phase5-coord-secret";

        let handle = match start_coordinator_server(CoordinatorServerConfig {
            bind_addr: "127.0.0.1:0".into(),
            token: token.into(),
            db_path: None,
            initial_topology,
            rebalance_policy: RebalancePolicy::default(),
            heartbeat_timeout: Duration::from_secs(5),
            poll_interval: Duration::from_millis(2),
            s2s_tls: None,
        }) {
            Ok(h) => h,
            Err(err) if !is_loopback_permitted(&err) => return,
            Err(err) => panic!("start_coordinator_server failed: {err:#}"),
        };
        let addr = handle.addr().to_string();
        let timeout = Duration::from_secs(3);

        // 1. Connect Shard 0 with advertised listen address; coordinator auto-updates topology.
        let Some((mut shard0, welcome0)) = connect_or_skip(
            &addr,
            "shard-0@127.0.0.1:7100",
            Some(ShardId(0)),
            token,
            timeout,
        ) else {
            return;
        };
        assert_eq!(welcome0.version, 1);

        let updated_topo = recv_matching(&mut shard0, timeout, |m| match m {
            MeshMessage::TopologyUpdate { topology } => Some(topology),
            _ => None,
        });
        assert_eq!(updated_topo.version, 2);
        assert_eq!(
            updated_topo.shards[&ShardId(0)].address,
            "127.0.0.1:7100"
        );

        // 2. Connect unassigned Shard 1 as idle standby and an Edge Proxy.
        let (mut shard1, welcome1) = MeshConnection::connect(
            &addr,
            "shard-1@127.0.0.1:7101",
            Some(ShardId(1)),
            token,
            timeout,
        )
        .expect("shard 1 connect");
        assert_eq!(welcome1.version, 2);

        let (mut proxy, welcome_proxy) =
            MeshConnection::connect(&addr, "edge-proxy-0", None, token, timeout)
                .expect("proxy connect");
        assert_eq!(welcome_proxy.version, 2);

        assert!(wait_until(timeout, || {
            let st = handle.status();
            st.connected_shards == vec![ShardId(0), ShardId(1)]
                && st.connected_proxies == vec!["edge-proxy-0".to_owned()]
                && st.idle_standby_shards == vec![ShardId(1)]
        }));

        // 3. Explicit handle address update broadcasts TopologyUpdate to every peer.
        handle
            .update_shard_address(ShardId(0), "127.0.0.1:7200".into())
            .expect("update_shard_address");
        for peer in [&mut shard0, &mut shard1, &mut proxy] {
            let topo = recv_matching(peer, timeout, |m| match m {
                MeshMessage::TopologyUpdate { topology } if topology.version == 3 => Some(topology),
                _ => None,
            });
            assert_eq!(topo.shards[&ShardId(0)].address, "127.0.0.1:7200");
        }

        // 4. CheckpointBatch persists snapshots into SQLite and increments checkpoints_stored.
        let hero = sample_snapshot(0, 1, "hero", 1, [30.0, 0.0, 10.0]);
        let guard = sample_snapshot(0, 2, "npc_guard", 1, [34.0, 0.0, 12.0]);
        shard0
            .send(&MeshMessage::CheckpointBatch {
                shard: ShardId(0),
                tick: 40,
                snapshots: vec![hero, guard],
            })
            .expect("send checkpoint batch");
        assert!(wait_until(timeout, || handle.status().checkpoints_stored == 2));

        // 5. SeatOwnerChanged relays to connected proxies so seat routes stay in sync.
        shard0
            .send(&MeshMessage::SeatOwnerChanged {
                seat: 3,
                new_owner: ShardId(0),
                epoch: 2,
                handoff_tick: 45,
            })
            .expect("send SeatOwnerChanged");
        let relayed_seat = recv_matching(&mut proxy, timeout, |m| match m {
            MeshMessage::SeatOwnerChanged {
                seat,
                new_owner,
                epoch,
                handoff_tick,
            } => Some((seat, new_owner, epoch, handoff_tick)),
            _ => None,
        });
        assert_eq!(relayed_seat, (3, ShardId(0), 2, 45));

        // 6. 250-player hotspot Health triggers live RebalancePlan::Split + TopologyUpdate broadcast.
        let mut cell_load = BTreeMap::new();
        cell_load.insert([5, 0, 0], 40);
        cell_load.insert([6, 0, 0], 85);
        cell_load.insert([7, 0, 0], 70);
        cell_load.insert([7, 0, 1], 55);
        shard0
            .send(&MeshMessage::Health(ShardHealth {
                shard: ShardId(0),
                tick: 100,
                seats: 250,
                owned_entities: 1400,
                ghost_entities: 0,
                tick_ms_p95: 12.4,
                cell_load,
            }))
            .expect("send hotspot health");

        for peer in [&mut shard0, &mut shard1, &mut proxy] {
            let split_topo = recv_matching(peer, timeout, |m| match m {
                MeshMessage::TopologyUpdate { topology } if topology.shards.len() == 2 => {
                    Some(topology)
                }
                _ => None,
            });
            assert_eq!(split_topo.version, 4);
            assert_eq!(
                split_topo.shards[&ShardId(0)].bounds,
                CellBounds::new([0, 0, 0], [6, 0, 3])
            );
            assert_eq!(
                split_topo.shards[&ShardId(1)].bounds,
                CellBounds::new([7, 0, 0], [7, 0, 3])
            );
            assert_eq!(
                split_topo.shards[&ShardId(1)].address,
                "127.0.0.1:7101"
            );

            let plan = recv_matching(peer, timeout, |m| match m {
                MeshMessage::Rebalance(p) => Some(p),
                _ => None,
            });
            assert_eq!(
                plan,
                RebalancePlan::Split {
                    from_shard: ShardId(0),
                    new_shard: ShardId(1),
                    keep_bounds: CellBounds::new([0, 0, 0], [6, 0, 3]),
                    transfer_bounds: CellBounds::new([7, 0, 0], [7, 0, 3]),
                    new_topology_version: 4,
                }
            );
        }

        // Peers hear of a change before the coordinator publishes its status.
        let settled = wait_until(timeout, || {
            let st = handle.status();
            st.topology_version == 4
                && st.active_shards == 2
                && st.rebalances_applied == 1
                && st.idle_standby_shards.is_empty()
        });
        assert!(settled, "status after the split: {:?}", handle.status());

        handle.shutdown();
    }

    #[test]
    fn live_shard_crash_failover_reassigns_cells_and_delivers_recovered_entities() {
        let mut shards = BTreeMap::new();
        let bounds_0 = CellBounds::new([0, 0, 0], [3, 0, 3]);
        let bounds_1 = CellBounds::new([4, 0, 0], [7, 0, 3]);
        shards.insert(
            ShardId(0),
            ShardAssignment {
                shard: ShardId(0),
                bounds: bounds_0,
                address: "127.0.0.1:7300".into(),
                epoch: 1,
            },
        );
        shards.insert(
            ShardId(1),
            ShardAssignment {
                shard: ShardId(1),
                bounds: bounds_1,
                address: "127.0.0.1:7301".into(),
                epoch: 1,
            },
        );
        let initial_topology = MeshTopology {
            version: 1,
            cell_size: 64.0,
            shards,
        };
        let token = "failover-secret";

        let handle = match start_coordinator_server(CoordinatorServerConfig {
            bind_addr: "127.0.0.1:0".into(),
            token: token.into(),
            db_path: None,
            initial_topology,
            rebalance_policy: RebalancePolicy::default(),
            heartbeat_timeout: Duration::from_millis(350),
            poll_interval: Duration::from_millis(2),
            s2s_tls: None,
        }) {
            Ok(h) => h,
            Err(err) if !is_loopback_permitted(&err) => return,
            Err(err) => panic!("start_coordinator_server failed: {err:#}"),
        };
        let addr = handle.addr().to_string();
        let timeout = Duration::from_secs(3);

        let Some((mut shard0, _)) =
            connect_or_skip(&addr, "shard-0", Some(ShardId(0)), token, timeout)
        else {
            return;
        };
        let (mut shard1, _) =
            MeshConnection::connect(&addr, "shard-1", Some(ShardId(1)), token, timeout)
                .expect("shard 1 connect");
        let (mut shard2, _) = MeshConnection::connect(
            &addr,
            "shard:127.0.0.1:7302",
            Some(ShardId(2)),
            token,
            timeout,
        )
        .expect("idle standby shard 2 connect");
        let (mut proxy, _) =
            MeshConnection::connect(&addr, "edge-proxy-1", None, token, timeout)
                .expect("proxy connect");

        assert!(wait_until(timeout, || {
            let st = handle.status();
            st.connected_shards == vec![ShardId(0), ShardId(1), ShardId(2)]
                && st.idle_standby_shards == vec![ShardId(2)]
        }));

        // Refresh Shard 1 liveness and checkpoint two authoritative entity subtrees on Shard 0.
        shard1
            .send(&MeshMessage::Health(ShardHealth {
                shard: ShardId(1),
                tick: 24,
                seats: 50,
                owned_entities: 120,
                ghost_entities: 4,
                tick_ms_p95: 4.5,
                cell_load: BTreeMap::new(),
            }))
            .expect("send shard 1 initial health");
        let hero = sample_snapshot(0, 10, "hero", 2, [20.0, 0.0, 12.0]);
        let npc = sample_snapshot(0, 11, "npc_guard", 2, [28.0, 0.0, 15.0]);
        shard0
            .send(&MeshMessage::CheckpointBatch {
                shard: ShardId(0),
                tick: 25,
                snapshots: vec![hero.clone(), npc.clone()],
            })
            .expect("send checkpoint batch");
        assert!(wait_until(timeout, || handle.status().checkpoints_stored == 2));

        // Part A: Shard 0 crashes (TCP connection closed) -> idle standby Shard 2 takes over!
        drop(shard0);

        for peer in [&mut shard1, &mut shard2, &mut proxy] {
            let topo = recv_matching(peer, timeout, |m| match m {
                MeshMessage::TopologyUpdate { topology } => Some(topology),
                _ => None,
            });
            assert_eq!(topo.version, 2);
            assert!(!topo.shards.contains_key(&ShardId(0)));
            let s2 = &topo.shards[&ShardId(2)];
            assert_eq!(s2.bounds, bounds_0);
            assert_eq!(s2.address, "127.0.0.1:7302");
            assert_eq!(s2.epoch, 2);
        }

        let (rec_shard, from_dead, rec_ver, recovered) = recv_matching(&mut shard2, timeout, |m| {
            match m {
                MeshMessage::RecoverEntities {
                    shard,
                    from_dead_shard,
                    topology_version,
                    snapshots,
                } => Some((shard, from_dead_shard, topology_version, snapshots)),
                _ => None,
            }
        });
        assert_eq!(rec_shard, ShardId(2));
        assert_eq!(from_dead, ShardId(0));
        assert_eq!(rec_ver, 2);
        assert_eq!(recovered, vec![hero.clone(), npc.clone()]);
        // Peers hear of a change before the coordinator publishes its status.
        assert!(wait_until(timeout, || handle.status().failovers_completed == 1));

        // Part B: Shard 2 freezes (misses heartbeat timeout) while Shard 1 stays alive with heartbeats.
        // With no idle standbys remaining, coordinator merges Shard 2's adjacent cells into Shard 1
        // and delivers the cascading recovered entities to Shard 1.
        let freeze_deadline = Instant::now() + Duration::from_secs(2);
        let mut tick = 30u32;
        while handle.status().failovers_completed < 2 && Instant::now() < freeze_deadline {
            tick += 1;
            shard1
                .send(&MeshMessage::Health(ShardHealth {
                    shard: ShardId(1),
                    tick,
                    seats: 50,
                    owned_entities: 120,
                    ghost_entities: 4,
                    tick_ms_p95: 4.5,
                    cell_load: BTreeMap::new(),
                }))
                .expect("send shard 1 keepalive health");
            thread::sleep(Duration::from_millis(40));
        }
        assert_eq!(handle.status().failovers_completed, 2);

        for peer in [&mut shard1, &mut proxy] {
            let topo = recv_matching(peer, timeout, |m| match m {
                MeshMessage::TopologyUpdate { topology } if topology.version >= 3 => Some(topology),
                _ => None,
            });
            assert_eq!(topo.shards.len(), 1);
            assert_eq!(
                topo.shards[&ShardId(1)].bounds,
                CellBounds::new([0, 0, 0], [7, 0, 3])
            );
        }

        let (rec_shard2, from_dead2, _ver2, recovered2) =
            recv_matching(&mut shard1, timeout, |m| match m {
                MeshMessage::RecoverEntities {
                    shard,
                    from_dead_shard,
                    topology_version,
                    snapshots,
                } => Some((shard, from_dead_shard, topology_version, snapshots)),
                _ => None,
            });
        assert_eq!(rec_shard2, ShardId(1));
        assert_eq!(from_dead2, ShardId(2));
        assert_eq!(recovered2, vec![hero, npc]);

        handle.shutdown();
    }

    #[test]
    fn persisted_sqlite_topology_survives_coordinator_restart_and_beats_stale_initial() {
        let unique = format!(
            "psycho_coord_server_test_{}_{}.sqlite",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        let db_path = std::env::temp_dir().join(unique);
        let token = "restart-secret";

        let mut shards = BTreeMap::new();
        shards.insert(
            ShardId(0),
            ShardAssignment {
                shard: ShardId(0),
                bounds: CellBounds::new([0, 0, 0], [3, 0, 3]),
                address: "127.0.0.1:7400".into(),
                epoch: 1,
            },
        );
        let stale_initial = MeshTopology {
            version: 1,
            cell_size: 64.0,
            shards,
        };

        // Run #1: split Shard 0 -> Shard 0 + Shard 1 (bumps persisted version to 2).
        let handle1 = match start_coordinator_server(CoordinatorServerConfig {
            bind_addr: "127.0.0.1:0".into(),
            token: token.into(),
            db_path: Some(db_path.clone()),
            initial_topology: stale_initial.clone(),
            rebalance_policy: RebalancePolicy::default(),
            heartbeat_timeout: Duration::from_secs(5),
            poll_interval: Duration::from_millis(2),
            s2s_tls: None,
        }) {
            Ok(h) => h,
            Err(err) if !is_loopback_permitted(&err) => return,
            Err(err) => panic!("start_coordinator_server #1 failed: {err:#}"),
        };
        let addr1 = handle1.addr().to_string();
        let timeout = Duration::from_secs(3);

        let Some((mut s0, _)) =
            connect_or_skip(&addr1, "shard-0", Some(ShardId(0)), token, timeout)
        else {
            let _ = std::fs::remove_file(&db_path);
            let _ = std::fs::remove_file(db_path.with_extension("sqlite-wal"));
            let _ = std::fs::remove_file(db_path.with_extension("sqlite-shm"));
            return;
        };
        let (_s1, _) = MeshConnection::connect(
            &addr1,
            "shard-1@127.0.0.1:7401",
            Some(ShardId(1)),
            token,
            timeout,
        )
        .unwrap();
        assert!(wait_until(timeout, || {
            handle1.status().idle_standby_shards == vec![ShardId(1)]
        }));

        s0.send(&MeshMessage::Health(ShardHealth {
            shard: ShardId(0),
            tick: 10,
            seats: 200,
            owned_entities: 800,
            ghost_entities: 0,
            tick_ms_p95: 12.0,
            cell_load: BTreeMap::new(),
        }))
        .unwrap();
        assert!(wait_until(timeout, || handle1.status().rebalances_applied == 1));
        let persisted_topo = handle1.topology();
        assert_eq!(persisted_topo.version, 2);
        assert_eq!(persisted_topo.shards.len(), 2);
        handle1.shutdown();

        // Run #2: restart against the same SQLite DB with stale version 1 initial_topology.
        let handle2 = start_coordinator_server(CoordinatorServerConfig {
            bind_addr: "127.0.0.1:0".into(),
            token: token.into(),
            db_path: Some(db_path.clone()),
            initial_topology: stale_initial,
            rebalance_policy: RebalancePolicy::default(),
            heartbeat_timeout: Duration::from_secs(5),
            poll_interval: Duration::from_millis(2),
            s2s_tls: None,
        })
        .expect("start_coordinator_server #2");
        assert_eq!(handle2.topology(), persisted_topo);

        // Wrong token must be rejected without crashing the coordinator daemon.
        let addr2 = handle2.addr().to_string();
        assert!(
            MeshConnection::connect(&addr2, "rogue", Some(ShardId(9)), "bad-token", timeout)
                .is_err()
        );

        // Valid client connects and receives the recovered v2 topology in Welcome.
        let (_proxy, welcome_topo) =
            MeshConnection::connect(&addr2, "proxy-after-restart", None, token, timeout).unwrap();
        assert_eq!(welcome_topo, persisted_topo);

        handle2.shutdown();
        let _ = std::fs::remove_file(&db_path);
        let _ = std::fs::remove_file(db_path.with_extension("sqlite-wal"));
        let _ = std::fs::remove_file(db_path.with_extension("sqlite-shm"));
    }
}
