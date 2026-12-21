//! Live Phase 4 Edge Replication Proxy (`ProxyServer`):
//! - Serves HTTP `/health` & `/status` plus RFC 6455 WebSocket upgrades on `/` and `/ws`.
//! - Maintains authenticated S2S `MeshConnection` links to the `MeshCoordinator` (optional)
//!   and every active simulation shard in the current `MeshTopology`.
//! - Merges multi-shard `SlabFrame` streams through `MeshProxy` and projects unified `0xB1`
//!   binary delta frames (or optional JSON deltas) to each joined browser client without
//!   ever stalling shard ingestion on slow peers.
//! - Transparently reroutes client inputs across live `SeatOwnerChanged` handoffs with zero
//!   WebSocket disconnects or wire NetID resets.

use super::{
    protocol::{ForwardedInput, MeshMessage, MeshTopology, ShardId, SlabFrame},
    proxy::MeshProxy,
    transport::MeshConnection,
};
use crate::network::{
    codec::{
        BinaryDeltaFrame, COMPACT_INPUT_MAGIC, FLAG_BASELINE, FLAG_PROJECTED,
        decode_compact_seat_input, decode_delta,
    },
    rfc6455::{
        FrameParser, HttpRequest, Opcode, admit, read_http_request, write_close, write_frame,
        write_http_response, write_ws_upgrade,
    },
    slab::{
        BIT_ANIM, BIT_COMPONENTS, BIT_PARENT, BIT_POS, BIT_POS_DELTA, BIT_ROT, BIT_SCALE,
        BIT_STYLE, BIT_VIS,
    },
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, BufReader, Read},
    net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc::{self, Receiver, Sender, SyncSender, TrySendError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use world::network_view::RelevancyConfig;

const MAX_SEAT_INDEX: u8 = 253;
const MAX_WS_CLIENT_FRAME: usize = 65_536;
const WS_OUTBOUND_CAP: usize = 64;
const WS_CONGESTION_HEADROOM: usize = 4;
const HTTP_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const WS_READ_POLL_TIMEOUT: Duration = Duration::from_millis(50);
const WS_WRITE_TIMEOUT: Duration = Duration::from_secs(10);
const S2S_CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const S2S_RECONNECT_INITIAL: Duration = Duration::from_millis(100);
const S2S_RECONNECT_MAX: Duration = Duration::from_secs(1);
const MAX_S2S_MSGS_PER_POLL: usize = 64;
const MAX_CLIENT_EVENTS_PER_POLL: usize = 256;

/// Runtime configuration for a live `ProxyServer`.
#[derive(Clone, Debug)]
pub struct ProxyServerConfig {
    pub proxy_id: String,
    pub bind_addr: String,
    pub coordinator_addr: Option<String>,
    pub token: String,
    pub initial_topology: MeshTopology,
    pub relevancy: RelevancyConfig,
    pub max_clients: usize,
    pub poll_interval: Duration,
}

impl Default for ProxyServerConfig {
    fn default() -> Self {
        Self {
            proxy_id: "proxy-0".to_owned(),
            bind_addr: "0.0.0.0:7777".to_owned(),
            coordinator_addr: None,
            token: String::new(),
            initial_topology: MeshTopology::default(),
            relevancy: RelevancyConfig {
                radius: 128.0,
                byte_budget: 4096,
                ..RelevancyConfig::default()
            },
            max_clients: 512,
            poll_interval: Duration::from_millis(2),
        }
    }
}

/// Live telemetry snapshot served at `GET /status` and via `ProxyHandle::status`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProxyStatus {
    pub proxy_id: String,
    pub topology_version: u64,
    pub connected_shards: Vec<ShardId>,
    pub connected_clients: usize,
    pub slab_frames_ingested: u64,
    pub binary_frames_sent: u64,
    pub inputs_forwarded: u64,
}

/// Live handle to a running Edge Replication Proxy.
pub struct ProxyHandle {
    ws_addr: SocketAddr,
    stop: Arc<AtomicBool>,
    status: Arc<Mutex<ProxyStatus>>,
    accept_thread: Option<JoinHandle<()>>,
    core_thread: Option<JoinHandle<()>>,
}

impl ProxyHandle {
    pub fn ws_addr(&self) -> SocketAddr {
        self.ws_addr
    }

    pub fn status(&self) -> ProxyStatus {
        self.status.lock().unwrap().clone()
    }

    pub fn shutdown(mut self) {
        self.stop_and_join();
    }

    fn stop_and_join(&mut self) {
        if !self.stop.swap(true, Ordering::SeqCst) {
            let wake_ip = if self.ws_addr.ip().is_unspecified() {
                IpAddr::V4(Ipv4Addr::LOCALHOST)
            } else {
                self.ws_addr.ip()
            };
            let _ = TcpStream::connect_timeout(
                &SocketAddr::new(wake_ip, self.ws_addr.port()),
                Duration::from_millis(100),
            );
        }
        if let Some(handle) = self.accept_thread.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.core_thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for ProxyHandle {
    fn drop(&mut self) {
        self.stop_and_join();
    }
}

#[derive(Clone)]
enum WsOut {
    Text(String),
    Binary(Vec<u8>),
    Pong(Vec<u8>),
    Close(u16),
}

struct ClientOutbound {
    tx: SyncSender<WsOut>,
    queued: Arc<AtomicUsize>,
}

impl ClientOutbound {
    fn try_send(&self, msg: WsOut) -> Result<(), TrySendError<WsOut>> {
        self.queued.fetch_add(1, Ordering::AcqRel);
        match self.tx.try_send(msg) {
            Ok(()) => Ok(()),
            Err(err) => {
                self.queued.fetch_sub(1, Ordering::AcqRel);
                Err(err)
            }
        }
    }

    fn is_congested(&self) -> bool {
        self.queued.load(Ordering::Acquire)
            >= WS_OUTBOUND_CAP.saturating_sub(WS_CONGESTION_HEADROOM)
    }
}

enum ClientEvent {
    Connected { conn_id: u64, out: ClientOutbound },
    Text { conn_id: u64, text: String },
    Binary { conn_id: u64, payload: Vec<u8> },
    Disconnected { conn_id: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum ConnectTarget {
    Coordinator,
    Shard(ShardId),
}

struct ConnectOutcome {
    target: ConnectTarget,
    addr: String,
    result: Result<(MeshConnection, MeshTopology)>,
}

struct ShardLink {
    addr: String,
    conn: MeshConnection,
}

struct ClientSession {
    out: ClientOutbound,
    seat: Option<u8>,
    pos: [f32; 3],
    forward: [f32; 3],
    radius: f32,
    binary: bool,
    notices: bool,
    next_auto_seq: u32,
}

struct PendingSpawn {
    seat: u8,
    client_id: String,
    pos: [f32; 3],
}

/// Start the live Edge Replication Proxy on `config.bind_addr`.
pub fn start_proxy_server(config: ProxyServerConfig) -> Result<ProxyHandle> {
    ensure!(
        !config.proxy_id.trim().is_empty(),
        "proxy_id must not be empty"
    );
    ensure!(config.max_clients > 0, "max_clients must be at least 1");
    config
        .relevancy
        .validate()
        .map_err(|e| anyhow::anyhow!("invalid proxy relevancy config: {e}"))?;

    let listener = TcpListener::bind(&config.bind_addr)
        .with_context(|| format!("bind proxy server on {}", config.bind_addr))?;
    let ws_addr = listener.local_addr()?;

    let stop = Arc::new(AtomicBool::new(false));
    let initial_status = ProxyStatus {
        proxy_id: config.proxy_id.clone(),
        topology_version: config.initial_topology.version,
        connected_shards: Vec::new(),
        connected_clients: 0,
        slab_frames_ingested: 0,
        binary_frames_sent: 0,
        inputs_forwarded: 0,
    };
    let status = Arc::new(Mutex::new(initial_status));

    let (client_tx, client_rx) = mpsc::channel::<ClientEvent>();
    let next_conn_id = Arc::new(AtomicU64::new(1));

    let core_stop = Arc::clone(&stop);
    let core_status = Arc::clone(&status);
    let core_cfg = config.clone();
    let core_thread = thread::Builder::new()
        .name(format!("proxy-core-{}", config.proxy_id))
        .spawn(move || {
            let mut core = ProxyCore::new(core_cfg, core_stop, core_status, client_rx);
            core.run();
        })
        .context("spawn proxy core thread")?;

    let accept_stop = Arc::clone(&stop);
    let accept_status = Arc::clone(&status);
    let accept_proxy_id = config.proxy_id.clone();
    let max_clients = config.max_clients;
    let accept_thread = thread::Builder::new()
        .name(format!("proxy-accept-{}", config.proxy_id))
        .spawn(move || {
            let live_conns = Arc::new(AtomicUsize::new(0));
            for stream in listener.incoming().flatten() {
                if accept_stop.load(Ordering::Acquire) {
                    break;
                }
                let Some((stream, slot)) = admit(stream, &live_conns, max_clients) else {
                    continue;
                };
                let conn_id = next_conn_id.fetch_add(1, Ordering::Relaxed);
                let stop_flag = Arc::clone(&accept_stop);
                let status_ref = Arc::clone(&accept_status);
                let proxy_id = accept_proxy_id.clone();
                let tx = client_tx.clone();
                let _ = thread::Builder::new()
                    .name(format!("proxy-peer-{conn_id}"))
                    .spawn(move || {
                        let _slot = slot;
                        handle_incoming_connection(
                            stream, conn_id, &proxy_id, stop_flag, status_ref, tx,
                        );
                    });
            }
        })
        .context("spawn proxy accept thread")?;

    Ok(ProxyHandle {
        ws_addr,
        stop,
        status,
        accept_thread: Some(accept_thread),
        core_thread: Some(core_thread),
    })
}

fn handle_incoming_connection(
    stream: TcpStream,
    conn_id: u64,
    proxy_id: &str,
    stop: Arc<AtomicBool>,
    status: Arc<Mutex<ProxyStatus>>,
    client_tx: Sender<ClientEvent>,
) {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(HTTP_HANDSHAKE_TIMEOUT));
    let _ = stream.set_write_timeout(Some(HTTP_HANDSHAKE_TIMEOUT));

    let mut reader = BufReader::new(stream);
    let req = match read_http_request(&mut reader) {
        Ok(Some(req)) => req,
        Ok(None) | Err(_) => return,
    };

    if req.is_websocket_upgrade() {
        let path = req.path_only();
        if path != "/" && path != "/ws" {
            let mut s = reader.into_inner();
            let _ = write_http_response(
                &mut s,
                404,
                "application/json",
                &[],
                b"{\"error\":\"unknown websocket path\"}",
            );
            return;
        }
        let Some(ws_key) = req.header("sec-websocket-key").map(str::to_owned) else {
            return;
        };
        let leftover = reader.buffer().to_vec();
        let mut read_stream = reader.into_inner();
        if write_ws_upgrade(&mut read_stream, &ws_key).is_err() {
            return;
        }
        run_websocket_session(read_stream, leftover, conn_id, stop, client_tx);
        return;
    }

    let mut s = reader.into_inner();
    handle_http_request(&req, &mut s, proxy_id, &status);
}

fn handle_http_request(
    req: &HttpRequest,
    stream: &mut TcpStream,
    proxy_id: &str,
    status: &Arc<Mutex<ProxyStatus>>,
) {
    let headers = [("Cache-Control", "no-store")];
    match req.path_only() {
        "/health" => {
            if req.method != "GET" {
                let _ = write_http_response(
                    stream,
                    405,
                    "application/json",
                    &headers,
                    b"{\"error\":\"method not allowed\"}",
                );
                return;
            }
            let body = json!({
                "ok": true,
                "proxyId": proxy_id,
            })
            .to_string();
            let _ = write_http_response(stream, 200, "application/json", &headers, body.as_bytes());
        }
        "/status" => {
            if req.method != "GET" {
                let _ = write_http_response(
                    stream,
                    405,
                    "application/json",
                    &headers,
                    b"{\"error\":\"method not allowed\"}",
                );
                return;
            }
            let snapshot = status.lock().unwrap().clone();
            let body = serde_json::to_vec(&snapshot).unwrap_or_else(|_| b"{}".to_vec());
            let _ = write_http_response(stream, 200, "application/json", &headers, &body);
        }
        _ => {
            let _ = write_http_response(
                stream,
                404,
                "application/json",
                &headers,
                b"{\"error\":\"not found\"}",
            );
        }
    }
}

fn run_websocket_session(
    mut read_stream: TcpStream,
    leftover: Vec<u8>,
    conn_id: u64,
    stop: Arc<AtomicBool>,
    client_tx: Sender<ClientEvent>,
) {
    let Ok(mut write_stream) = read_stream.try_clone() else {
        return;
    };
    let _ = read_stream.set_read_timeout(Some(WS_READ_POLL_TIMEOUT));
    let _ = write_stream.set_write_timeout(Some(WS_WRITE_TIMEOUT));

    let (out_tx, out_rx) = mpsc::sync_channel::<WsOut>(WS_OUTBOUND_CAP);
    let queued = Arc::new(AtomicUsize::new(0));
    let writer_queued = Arc::clone(&queued);
    let writer_stop = Arc::clone(&stop);

    let writer_handle = thread::Builder::new()
        .name(format!("proxy-ws-tx-{conn_id}"))
        .spawn(move || {
            while let Ok(msg) = out_rx.recv() {
                writer_queued.fetch_sub(1, Ordering::AcqRel);
                let ok = match msg {
                    WsOut::Text(text) => {
                        write_frame(&mut write_stream, Opcode::Text, text.as_bytes(), false).is_ok()
                    }
                    WsOut::Binary(bytes) => {
                        write_frame(&mut write_stream, Opcode::Binary, &bytes, false).is_ok()
                    }
                    WsOut::Pong(payload) => {
                        write_frame(&mut write_stream, Opcode::Pong, &payload, false).is_ok()
                    }
                    WsOut::Close(code) => {
                        write_close(&mut write_stream, code, false);
                        false
                    }
                };
                if !ok || writer_stop.load(Ordering::Acquire) {
                    break;
                }
            }
            let _ = write_stream.shutdown(Shutdown::Both);
        });

    let Ok(writer_handle) = writer_handle else {
        return;
    };

    let outbound_for_core = ClientOutbound {
        tx: out_tx.clone(),
        queued: Arc::clone(&queued),
    };
    let outbound_local = ClientOutbound { tx: out_tx, queued };

    if client_tx
        .send(ClientEvent::Connected {
            conn_id,
            out: outbound_for_core,
        })
        .is_err()
    {
        drop(outbound_local);
        let _ = writer_handle.join();
        return;
    }

    let mut parser = FrameParser::new(MAX_WS_CLIENT_FRAME, true);
    if !leftover.is_empty() {
        parser.push(&leftover);
    }

    let mut buf = [0u8; 8192];
    'read_loop: loop {
        loop {
            match parser.next_frame() {
                Ok(Some(frame)) => match frame.opcode {
                    Opcode::Text => {
                        let Ok(text) = String::from_utf8(frame.payload) else {
                            let _ = outbound_local.try_send(WsOut::Close(1007));
                            break 'read_loop;
                        };
                        if client_tx.send(ClientEvent::Text { conn_id, text }).is_err() {
                            break 'read_loop;
                        }
                    }
                    Opcode::Binary => {
                        if client_tx
                            .send(ClientEvent::Binary {
                                conn_id,
                                payload: frame.payload,
                            })
                            .is_err()
                        {
                            break 'read_loop;
                        }
                    }
                    Opcode::Ping => {
                        let _ = outbound_local.try_send(WsOut::Pong(frame.payload));
                    }
                    Opcode::Pong => {}
                    Opcode::Close => {
                        let _ = outbound_local.try_send(WsOut::Close(1000));
                        break 'read_loop;
                    }
                },
                Ok(None) => break,
                Err(_) => {
                    let _ = outbound_local.try_send(WsOut::Close(1002));
                    break 'read_loop;
                }
            }
        }

        if stop.load(Ordering::Acquire) {
            let _ = outbound_local.try_send(WsOut::Close(1001));
            break;
        }

        match read_stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => parser.push(&buf[..n]),
            Err(err)
                if err.kind() == io::ErrorKind::WouldBlock
                    || err.kind() == io::ErrorKind::TimedOut =>
            {
                continue;
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }

    let _ = client_tx.send(ClientEvent::Disconnected { conn_id });
    drop(outbound_local);
    let _ = read_stream.shutdown(Shutdown::Both);
    let _ = writer_handle.join();
}

struct ProxyCore {
    config: ProxyServerConfig,
    stop: Arc<AtomicBool>,
    status: Arc<Mutex<ProxyStatus>>,
    client_rx: Receiver<ClientEvent>,
    connect_tx: Sender<ConnectOutcome>,
    connect_rx: Receiver<ConnectOutcome>,
    topology: MeshTopology,
    mesh_proxy: MeshProxy,
    coordinator: Option<ShardLink>,
    shards: BTreeMap<ShardId, ShardLink>,
    in_flight_connects: BTreeSet<ConnectTarget>,
    retry_after: BTreeMap<ConnectTarget, (Instant, Duration)>,
    clients: BTreeMap<u64, ClientSession>,
    seat_to_conn: BTreeMap<u8, u64>,
    pending_spawns: BTreeMap<ShardId, Vec<PendingSpawn>>,
    slab_frames_ingested: u64,
    binary_frames_sent: u64,
    inputs_forwarded: u64,
    status_dirty: bool,
}

impl ProxyCore {
    fn new(
        config: ProxyServerConfig,
        stop: Arc<AtomicBool>,
        status: Arc<Mutex<ProxyStatus>>,
        client_rx: Receiver<ClientEvent>,
    ) -> Self {
        let (connect_tx, connect_rx) = mpsc::channel();
        let topology = config.initial_topology.clone();
        Self {
            config,
            stop,
            status,
            client_rx,
            connect_tx,
            connect_rx,
            topology,
            mesh_proxy: MeshProxy::new(),
            coordinator: None,
            shards: BTreeMap::new(),
            in_flight_connects: BTreeSet::new(),
            retry_after: BTreeMap::new(),
            clients: BTreeMap::new(),
            seat_to_conn: BTreeMap::new(),
            pending_spawns: BTreeMap::new(),
            slab_frames_ingested: 0,
            binary_frames_sent: 0,
            inputs_forwarded: 0,
            status_dirty: true,
        }
    }

    fn run(&mut self) {
        self.reconcile_connections();
        self.flush_status();

        while !self.stop.load(Ordering::Acquire) {
            let mut did_work = false;

            if self.drain_connect_outcomes() {
                did_work = true;
            }
            if self.drain_client_events() {
                did_work = true;
            }
            if self.poll_coordinator() {
                did_work = true;
            }
            if self.poll_shards() {
                did_work = true;
            }
            self.reconcile_connections();

            if self.status_dirty {
                self.flush_status();
            }

            if !did_work {
                thread::sleep(self.config.poll_interval);
            }
        }

        for client in self.clients.values() {
            let _ = client.out.try_send(WsOut::Close(1001));
        }
        self.clients.clear();
        self.seat_to_conn.clear();
        self.coordinator = None;
        self.shards.clear();
        self.status_dirty = true;
        self.flush_status();
    }

    fn flush_status(&mut self) {
        let mut guard = self.status.lock().unwrap();
        guard.proxy_id = self.config.proxy_id.clone();
        guard.topology_version = self.topology.version;
        guard.connected_shards = self.shards.keys().copied().collect();
        guard.connected_clients = self.clients.len();
        guard.slab_frames_ingested = self.slab_frames_ingested;
        guard.binary_frames_sent = self.binary_frames_sent;
        guard.inputs_forwarded = self.inputs_forwarded;
        self.status_dirty = false;
    }

    fn reconcile_connections(&mut self) {
        let now = Instant::now();

        // 1. Coordinator link.
        if let Some(coord_addr) = self
            .config
            .coordinator_addr
            .as_deref()
            .map(str::trim)
            .filter(|a| !a.is_empty())
            .map(str::to_owned)
        {
            let needs_connect = self
                .coordinator
                .as_ref()
                .is_none_or(|link| link.addr != coord_addr);
            if needs_connect {
                self.coordinator = None;
                self.maybe_spawn_connect(ConnectTarget::Coordinator, coord_addr, now);
            }
        }

        // 2. Active shard links from `self.topology`.
        let desired: BTreeMap<ShardId, String> = self
            .topology
            .shards
            .iter()
            .filter_map(|(&id, assignment)| {
                let addr = assignment.address.trim();
                (!addr.is_empty()).then(|| (id, addr.to_owned()))
            })
            .collect();

        let obsolete: Vec<ShardId> = self
            .shards
            .iter()
            .filter(|(id, link)| desired.get(id).is_none_or(|addr| addr != &link.addr))
            .map(|(&id, _)| id)
            .collect();
        if !obsolete.is_empty() {
            for id in obsolete {
                self.shards.remove(&id);
            }
            self.status_dirty = true;
        }

        for (shard_id, addr) in desired {
            if !self.shards.contains_key(&shard_id) {
                self.maybe_spawn_connect(ConnectTarget::Shard(shard_id), addr, now);
            }
        }
    }

    fn maybe_spawn_connect(&mut self, target: ConnectTarget, addr: String, now: Instant) {
        if self.in_flight_connects.contains(&target) {
            return;
        }
        if let Some(&(retry_at, _)) = self.retry_after.get(&target)
            && now < retry_at
        {
            return;
        }
        self.in_flight_connects.insert(target);

        let sender_name = self.config.proxy_id.clone();
        let token = self.config.token.clone();
        let tx = self.connect_tx.clone();
        let _ = thread::Builder::new()
            .name(format!("proxy-dial-{target:?}"))
            .spawn(move || {
                let result =
                    MeshConnection::connect(&addr, sender_name, None, token, S2S_CONNECT_TIMEOUT);
                let _ = tx.send(ConnectOutcome {
                    target,
                    addr,
                    result,
                });
            });
    }

    fn schedule_retry(&mut self, target: ConnectTarget) {
        let next_backoff = self
            .retry_after
            .get(&target)
            .map(|&(_, prev)| (prev * 2).min(S2S_RECONNECT_MAX))
            .unwrap_or(S2S_RECONNECT_INITIAL);
        self.retry_after
            .insert(target, (Instant::now() + next_backoff, next_backoff));
    }

    fn drain_connect_outcomes(&mut self) -> bool {
        let mut did_work = false;
        while let Ok(outcome) = self.connect_rx.try_recv() {
            did_work = true;
            self.in_flight_connects.remove(&outcome.target);
            match outcome.result {
                Ok((mut conn, welcome_topology)) => {
                    self.retry_after.remove(&outcome.target);
                    match outcome.target {
                        ConnectTarget::Coordinator => {
                            let expected = self
                                .config
                                .coordinator_addr
                                .as_deref()
                                .map(str::trim)
                                .unwrap_or("");
                            if expected != outcome.addr {
                                continue;
                            }
                            let sub = MeshMessage::ProxySubscribe {
                                proxy_id: self.config.proxy_id.clone(),
                                shards: welcome_topology.shards.keys().copied().collect(),
                            };
                            if conn.send(&sub).is_err() {
                                self.schedule_retry(ConnectTarget::Coordinator);
                                continue;
                            }
                            self.coordinator = Some(ShardLink {
                                addr: outcome.addr,
                                conn,
                            });
                            if !welcome_topology.shards.is_empty()
                                || welcome_topology.version > self.topology.version
                            {
                                self.apply_topology(welcome_topology);
                            }
                        }
                        ConnectTarget::Shard(shard_id) => {
                            let still_expected = self
                                .topology
                                .shards
                                .get(&shard_id)
                                .is_some_and(|a| a.address.trim() == outcome.addr);
                            if !still_expected {
                                continue;
                            }
                            let sub = MeshMessage::ProxySubscribe {
                                proxy_id: self.config.proxy_id.clone(),
                                shards: vec![shard_id],
                            };
                            if conn.send(&sub).is_err() {
                                self.schedule_retry(ConnectTarget::Shard(shard_id));
                                continue;
                            }
                            self.shards.insert(
                                shard_id,
                                ShardLink {
                                    addr: outcome.addr,
                                    conn,
                                },
                            );
                            self.status_dirty = true;
                            if welcome_topology.version > self.topology.version
                                && !welcome_topology.shards.is_empty()
                            {
                                self.apply_topology(welcome_topology);
                            }
                            self.flush_pending_spawns(shard_id);
                        }
                    }
                }
                Err(_) => {
                    self.schedule_retry(outcome.target);
                }
            }
        }
        did_work
    }

    fn flush_pending_spawns(&mut self, shard_id: ShardId) {
        let Some(spawns) = self.pending_spawns.remove(&shard_id) else {
            return;
        };
        let mut broken = false;
        for spawn in spawns {
            let still_owned = self
                .mesh_proxy
                .seat_route(spawn.seat)
                .is_some_and(|r| r.owner_shard == shard_id);
            if !still_owned {
                continue;
            }
            if let Some(link) = self.shards.get_mut(&shard_id) {
                let msg = MeshMessage::RequestSpawn {
                    seat: spawn.seat,
                    client_id: spawn.client_id,
                    pos: spawn.pos,
                };
                if link.conn.send(&msg).is_err() {
                    broken = true;
                    break;
                }
            }
        }
        if broken {
            self.shards.remove(&shard_id);
            self.schedule_retry(ConnectTarget::Shard(shard_id));
            self.status_dirty = true;
        }
    }

    fn poll_coordinator(&mut self) -> bool {
        let mut incoming = Vec::new();
        let mut broken = false;
        if let Some(link) = self.coordinator.as_mut() {
            for _ in 0..MAX_S2S_MSGS_PER_POLL {
                match link.conn.try_recv() {
                    Ok(Some(msg)) => incoming.push(msg),
                    Ok(None) => break,
                    Err(_) => {
                        broken = true;
                        break;
                    }
                }
            }
        }
        if broken {
            self.coordinator = None;
            self.schedule_retry(ConnectTarget::Coordinator);
        }
        let did_work = !incoming.is_empty() || broken;
        for msg in incoming {
            self.handle_s2s_message(msg);
        }
        did_work
    }

    fn poll_shards(&mut self) -> bool {
        let shard_ids: Vec<ShardId> = self.shards.keys().copied().collect();
        let mut incoming = Vec::new();
        let mut broken_shards = Vec::new();

        for shard_id in shard_ids {
            if let Some(link) = self.shards.get_mut(&shard_id) {
                for _ in 0..MAX_S2S_MSGS_PER_POLL {
                    match link.conn.try_recv() {
                        Ok(Some(msg)) => incoming.push(msg),
                        Ok(None) => break,
                        Err(_) => {
                            broken_shards.push(shard_id);
                            break;
                        }
                    }
                }
            }
        }

        if !broken_shards.is_empty() {
            for shard_id in &broken_shards {
                self.shards.remove(shard_id);
                self.schedule_retry(ConnectTarget::Shard(*shard_id));
            }
            self.status_dirty = true;
        }

        let did_work = !incoming.is_empty() || !broken_shards.is_empty();
        for msg in incoming {
            self.handle_s2s_message(msg);
        }
        did_work
    }

    fn drain_client_events(&mut self) -> bool {
        let mut did_work = false;
        for _ in 0..MAX_CLIENT_EVENTS_PER_POLL {
            let Ok(event) = self.client_rx.try_recv() else {
                break;
            };
            did_work = true;
            match event {
                ClientEvent::Connected { conn_id, out } => {
                    self.clients.insert(
                        conn_id,
                        ClientSession {
                            out,
                            seat: None,
                            pos: [0.0, 0.0, 0.0],
                            forward: [0.0, 0.0, -1.0],
                            radius: self.config.relevancy.radius,
                            binary: true,
                            notices: false,
                            next_auto_seq: 1,
                        },
                    );
                    self.status_dirty = true;
                }
                ClientEvent::Text { conn_id, text } => {
                    self.handle_client_text(conn_id, &text);
                }
                ClientEvent::Binary { conn_id, payload } => {
                    self.handle_client_binary(conn_id, &payload);
                }
                ClientEvent::Disconnected { conn_id } => {
                    self.disconnect_client(conn_id);
                }
            }
        }
        did_work
    }

    fn disconnect_client(&mut self, conn_id: u64) {
        if let Some(session) = self.clients.remove(&conn_id) {
            if let Some(seat) = session.seat {
                if self.seat_to_conn.get(&seat) == Some(&conn_id) {
                    self.seat_to_conn.remove(&seat);
                }
                self.mesh_proxy.unregister_seat(seat);
                for pending in self.pending_spawns.values_mut() {
                    pending.retain(|p| p.seat != seat);
                }
            }
            self.status_dirty = true;
        }
    }

    fn send_client_json(&mut self, conn_id: u64, value: Value) {
        let disconnected = match self.clients.get(&conn_id) {
            Some(client) => matches!(
                client.out.try_send(WsOut::Text(value.to_string())),
                Err(TrySendError::Disconnected(_))
            ),
            None => false,
        };
        if disconnected {
            self.disconnect_client(conn_id);
        }
    }

    fn handle_client_text(&mut self, conn_id: u64, text: &str) {
        if !self.clients.contains_key(&conn_id) {
            return;
        }
        let parsed: Value = match serde_json::from_str(text) {
            Ok(v) => v,
            Err(err) => {
                self.send_client_json(
                    conn_id,
                    json!({"op": "error", "message": format!("invalid json: {err}")}),
                );
                return;
            }
        };
        let Some(op) = parsed.get("op").and_then(Value::as_str) else {
            self.send_client_json(
                conn_id,
                json!({"op": "error", "message": "missing op field"}),
            );
            return;
        };

        match op {
            "join" => self.handle_join(conn_id, &parsed),
            "input" => self.handle_input(conn_id, &parsed),
            "interest" => self.handle_interest(conn_id, &parsed),
            "ping" => self.send_client_json(conn_id, json!({"op": "pong"})),
            other => {
                self.send_client_json(
                    conn_id,
                    json!({"op": "error", "message": format!("unknown op: {other}")}),
                );
            }
        }
    }

    fn handle_client_binary(&mut self, conn_id: u64, payload: &[u8]) {
        if payload.first() != Some(&COMPACT_INPUT_MAGIC) {
            return;
        }
        let Some(assigned_seat) = self.clients.get(&conn_id).and_then(|c| c.seat) else {
            return;
        };
        let Ok((_wire_seat, sequence, tick, axes)) = decode_compact_seat_input(payload) else {
            return;
        };
        let mut map = Map::new();
        for (axis, raw) in axes {
            map.insert(axis, json!(f64::from(raw) / 1000.0));
        }
        self.forward_input_for_seat(
            conn_id,
            ForwardedInput {
                seat: assigned_seat,
                sequence,
                tick,
                payload: Value::Object(map),
            },
        );
    }

    fn handle_join(&mut self, conn_id: u64, msg: &Value) {
        let prev_seat = self.clients.get(&conn_id).and_then(|c| c.seat);

        let requested_seat = match msg.get("seat") {
            None | Some(Value::Null) => None,
            Some(v) => {
                let Some(raw) = v.as_u64() else {
                    self.send_client_json(
                        conn_id,
                        json!({"op": "error", "message": "seat must be an integer 0..=253"}),
                    );
                    return;
                };
                if raw > u64::from(MAX_SEAT_INDEX) {
                    self.send_client_json(
                        conn_id,
                        json!({"op": "error", "message": "seat must be in 0..=253"}),
                    );
                    return;
                }
                Some(raw as u8)
            }
        };

        let seat = match requested_seat {
            Some(s) => {
                if self
                    .seat_to_conn
                    .get(&s)
                    .is_some_and(|&owner| owner != conn_id)
                {
                    self.send_client_json(
                        conn_id,
                        json!({"op": "error", "message": format!("seat {s} is already occupied")}),
                    );
                    return;
                }
                s
            }
            None => {
                let Some(free) = (0..=MAX_SEAT_INDEX).find(|s| {
                    self.seat_to_conn
                        .get(s)
                        .is_none_or(|&owner| owner == conn_id)
                }) else {
                    self.send_client_json(
                        conn_id,
                        json!({"op": "error", "message": "no free seats available"}),
                    );
                    return;
                };
                free
            }
        };

        if let Some(old) = prev_seat
            && old != seat
        {
            if self.seat_to_conn.get(&old) == Some(&conn_id) {
                self.seat_to_conn.remove(&old);
            }
            self.mesh_proxy.unregister_seat(old);
        }

        let client_id = msg
            .get("client")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("client-{conn_id}"));
        let pos = parse_vec3(msg.get("pos")).unwrap_or([0.0, 0.0, 0.0]);
        let forward = parse_vec3(msg.get("forward")).unwrap_or([0.0, 0.0, -1.0]);
        let radius = msg
            .get("radius")
            .and_then(Value::as_f64)
            .map(|r| r as f32)
            .filter(|r| r.is_finite() && *r > 0.0)
            .unwrap_or(self.config.relevancy.radius);
        let binary = msg.get("binary").and_then(Value::as_bool).unwrap_or(true);
        let notices = msg.get("notices").and_then(Value::as_bool).unwrap_or(false);
        let team = msg
            .get("team")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let owner_shard = self
            .topology
            .owner_of_pos(pos)
            .or_else(|| self.topology.shards.keys().next().copied())
            .unwrap_or(ShardId(0));

        self.mesh_proxy
            .register_seat(seat, client_id.clone(), owner_shard, team);
        self.mesh_proxy
            .update_seat_subscriptions(seat, pos, radius, &self.topology);
        self.seat_to_conn.insert(seat, conn_id);

        if let Some(session) = self.clients.get_mut(&conn_id) {
            session.seat = Some(seat);
            session.pos = pos;
            session.forward = forward;
            session.radius = radius;
            session.binary = binary;
            session.notices = notices;
        }

        let spawn_msg = MeshMessage::RequestSpawn {
            seat,
            client_id: client_id.clone(),
            pos,
        };
        if let Some(link) = self.shards.get_mut(&owner_shard) {
            if link.conn.send(&spawn_msg).is_err() {
                self.shards.remove(&owner_shard);
                self.schedule_retry(ConnectTarget::Shard(owner_shard));
                self.pending_spawns
                    .entry(owner_shard)
                    .or_default()
                    .push(PendingSpawn {
                        seat,
                        client_id: client_id.clone(),
                        pos,
                    });
                self.status_dirty = true;
            }
        } else {
            self.pending_spawns
                .entry(owner_shard)
                .or_default()
                .push(PendingSpawn {
                    seat,
                    client_id: client_id.clone(),
                    pos,
                });
        }

        self.send_client_json(
            conn_id,
            json!({
                "op": "welcome",
                "seat": seat,
                "client": client_id,
                "ownerShard": owner_shard.0,
                "topologyVersion": self.topology.version,
            }),
        );
    }

    fn handle_input(&mut self, conn_id: u64, msg: &Value) {
        let Some(session) = self.clients.get_mut(&conn_id) else {
            return;
        };
        let Some(seat) = session.seat else {
            self.send_client_json(
                conn_id,
                json!({"op": "error", "message": "join before sending input"}),
            );
            return;
        };

        let sequence = msg
            .get("seq")
            .or_else(|| msg.get("sequence"))
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
            .unwrap_or_else(|| {
                let s = session.next_auto_seq;
                session.next_auto_seq = session.next_auto_seq.saturating_add(1);
                s
            });
        session.next_auto_seq = session.next_auto_seq.max(sequence.saturating_add(1));

        let tick = msg
            .get("tick")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
            .unwrap_or(0);
        let payload = msg.get("payload").cloned().unwrap_or_else(|| json!({}));

        self.forward_input_for_seat(
            conn_id,
            ForwardedInput {
                seat,
                sequence,
                tick,
                payload,
            },
        );
    }

    fn forward_input_for_seat(&mut self, conn_id: u64, input: ForwardedInput) {
        let Ok((owner_shard, routed)) = self.mesh_proxy.route_seat_input(input) else {
            self.send_client_json(
                conn_id,
                json!({"op": "error", "message": "seat is not registered"}),
            );
            return;
        };

        if let Some(link) = self.shards.get_mut(&owner_shard) {
            if link.conn.send(&MeshMessage::SeatInput(routed)).is_ok() {
                self.inputs_forwarded = self.inputs_forwarded.saturating_add(1);
                self.status_dirty = true;
            } else {
                self.shards.remove(&owner_shard);
                self.schedule_retry(ConnectTarget::Shard(owner_shard));
                self.status_dirty = true;
            }
        }
    }

    fn handle_interest(&mut self, conn_id: u64, msg: &Value) {
        let Some(session) = self.clients.get_mut(&conn_id) else {
            return;
        };
        if let Some(pos) = parse_vec3(msg.get("pos")) {
            session.pos = pos;
        }
        if let Some(forward) = parse_vec3(msg.get("forward")) {
            session.forward = forward;
        }
        if let Some(radius) = msg
            .get("radius")
            .and_then(Value::as_f64)
            .map(|r| r as f32)
            .filter(|r| r.is_finite() && *r > 0.0)
        {
            session.radius = radius;
        }
        let pos = session.pos;
        let radius = session.radius;
        if let Some(seat) = session.seat {
            self.mesh_proxy
                .update_seat_subscriptions(seat, pos, radius, &self.topology);
        }
    }

    fn apply_topology(&mut self, topology: MeshTopology) {
        if topology.version < self.topology.version && !self.topology.shards.is_empty() {
            return;
        }
        self.topology = topology;
        let seat_updates: Vec<(u8, [f32; 3], f32)> = self
            .clients
            .values()
            .filter_map(|c| c.seat.map(|s| (s, c.pos, c.radius)))
            .collect();
        for (seat, pos, radius) in seat_updates {
            self.mesh_proxy
                .update_seat_subscriptions(seat, pos, radius, &self.topology);
        }
        self.status_dirty = true;
        self.reconcile_connections();
    }

    fn handle_s2s_message(&mut self, msg: MeshMessage) {
        match msg {
            MeshMessage::Welcome { topology } | MeshMessage::TopologyUpdate { topology } => {
                self.apply_topology(topology);
            }
            MeshMessage::SeatOwnerChanged {
                seat,
                new_owner,
                epoch,
                handoff_tick,
            } => {
                let applied =
                    self.mesh_proxy
                        .apply_seat_migration(seat, new_owner, epoch, handoff_tick);
                if applied
                    && let Some(&conn_id) = self.seat_to_conn.get(&seat)
                    && self.clients.get(&conn_id).is_some_and(|c| c.notices)
                {
                    self.send_client_json(
                        conn_id,
                        json!({
                            "op": "seatRoute",
                            "seat": seat,
                            "ownerShard": new_owner.0,
                            "epoch": epoch,
                        }),
                    );
                }
            }
            MeshMessage::SpawnAck {
                seat,
                owner_shard,
                epoch,
                ..
            } => {
                let applied = self
                    .mesh_proxy
                    .apply_seat_migration(seat, owner_shard, epoch, 0);
                if applied
                    && let Some(&conn_id) = self.seat_to_conn.get(&seat)
                    && self.clients.get(&conn_id).is_some_and(|c| c.notices)
                {
                    self.send_client_json(
                        conn_id,
                        json!({
                            "op": "seatRoute",
                            "seat": seat,
                            "ownerShard": owner_shard.0,
                            "epoch": epoch,
                        }),
                    );
                }
            }
            MeshMessage::SlabFrame(frame) => {
                self.handle_slab_frame(frame);
            }
            _ => {}
        }
    }

    fn handle_slab_frame(&mut self, frame: SlabFrame) {
        let shard_id = frame.shard;
        let tick = frame.tick;
        self.mesh_proxy.ingest_slab(frame);
        self.slab_frames_ingested = self.slab_frames_ingested.saturating_add(1);
        self.status_dirty = true;

        let targets: Vec<(u64, u8, [f32; 3], [f32; 3], f32, bool)> = self
            .clients
            .iter()
            .filter_map(|(&conn_id, session)| {
                let seat = session.seat?;
                if session.out.is_congested() {
                    return None;
                }
                let route = self.mesh_proxy.seat_route(seat)?;
                let interested = route.owner_shard == shard_id
                    || route.visible_shards.contains(&shard_id)
                    || route.visible_shards.is_empty();
                interested.then_some((
                    conn_id,
                    seat,
                    session.pos,
                    session.forward,
                    session.radius,
                    session.binary,
                ))
            })
            .collect();

        let mut disconnected = Vec::new();
        for (conn_id, seat, pos, forward, radius, binary) in targets {
            let mut relevancy = self.config.relevancy.clone();
            relevancy.radius = radius;
            let Ok(encoded) = self
                .mesh_proxy
                .project_seat_delta(seat, pos, forward, &relevancy, tick)
            else {
                continue;
            };
            let outbound = if binary {
                WsOut::Binary(encoded)
            } else {
                match decode_delta(&encoded) {
                    Ok(decoded) => WsOut::Text(decoded_frame_to_json(&decoded).to_string()),
                    Err(_) => continue,
                }
            };
            if let Some(session) = self.clients.get(&conn_id) {
                match session.out.try_send(outbound) {
                    Ok(()) => {
                        self.binary_frames_sent = self.binary_frames_sent.saturating_add(1);
                        self.status_dirty = true;
                    }
                    Err(TrySendError::Disconnected(_)) => {
                        disconnected.push(conn_id);
                    }
                    Err(TrySendError::Full(_)) => {}
                }
            }
        }
        for conn_id in disconnected {
            self.disconnect_client(conn_id);
        }
    }
}

fn parse_vec3(value: Option<&Value>) -> Option<[f32; 3]> {
    let arr = value?.as_array()?;
    if arr.len() != 3 {
        return None;
    }
    let x = arr[0].as_f64()? as f32;
    let y = arr[1].as_f64()? as f32;
    let z = arr[2].as_f64()? as f32;
    if x.is_finite() && y.is_finite() && z.is_finite() {
        Some([x, y, z])
    } else {
        None
    }
}

fn decoded_frame_to_json(frame: &BinaryDeltaFrame) -> Value {
    let names: Vec<Value> = frame
        .names
        .iter()
        .map(|(id, name)| json!([id, name]))
        .collect();
    let entities: Vec<Value> = frame
        .entities
        .iter()
        .map(|e| {
            let mut obj = Map::new();
            obj.insert("netId".into(), json!(e.net_id));
            obj.insert("mask".into(), json!(e.field_mask));
            if e.field_mask & BIT_POS != 0 {
                obj.insert("pos".into(), json!(e.pos));
                if e.field_mask & BIT_POS_DELTA != 0 {
                    obj.insert("posDelta".into(), json!(true));
                }
            }
            if e.field_mask & BIT_ROT != 0 {
                obj.insert("rot".into(), json!(e.rot));
            }
            if e.field_mask & BIT_SCALE != 0 {
                obj.insert("scale".into(), json!(e.scale));
            }
            if e.field_mask & BIT_VIS != 0 {
                obj.insert("visible".into(), json!(e.visible));
            }
            if e.field_mask & BIT_ANIM != 0 {
                obj.insert("clip".into(), json!(e.clip));
                obj.insert("secondsMs".into(), json!(e.seconds_ms));
            }
            if e.field_mask & BIT_STYLE != 0 {
                obj.insert("tint".into(), json!(e.tint));
                obj.insert("emission".into(), json!(e.emission));
                obj.insert("opacity".into(), json!(e.opacity));
            }
            if e.field_mask & BIT_PARENT != 0 {
                obj.insert("parentNetId".into(), json!(e.parent_net_id));
            }
            if e.field_mask & BIT_COMPONENTS != 0 {
                let comps = e
                    .components_json
                    .as_deref()
                    .and_then(|raw| serde_json::from_slice::<Value>(raw).ok())
                    .unwrap_or_else(|| json!({}));
                obj.insert("components".into(), comps);
            }
            Value::Object(obj)
        })
        .collect();
    let events: Vec<Value> = frame
        .events
        .iter()
        .map(|ev| {
            json!({
                "tick": ev.tick,
                "id": ev.id,
                "kind": ev.kind,
                "detail": ev.detail,
            })
        })
        .collect();
    json!({
        "op": "delta",
        "baseline": (frame.flags & FLAG_BASELINE) != 0,
        "projected": (frame.flags & FLAG_PROJECTED) != 0,
        "fromTick": frame.from_tick,
        "toTick": frame.to_tick,
        "serverTick": frame.server_tick,
        "ack": frame.ack,
        "nextSeq": frame.next_seq,
        "seat": frame.seat,
        "generation": frame.generation,
        "digest": frame.digest,
        "names": names,
        "entities": entities,
        "removed": frame.removed,
        "events": events,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::{
        mesh::{
            protocol::{CellBounds, GlobalNetId, MeshEntity, ShardAssignment},
            transport::MeshListener,
        },
        rfc6455::{ClientStream, Frame, connect_ws},
        slab::{pack_quat_smallest_three, quantize_pos},
    };
    use std::io::Write;
    use world::network_view::Visibility;

    struct TestWsClient {
        stream: ClientStream,
        parser: FrameParser,
    }

    impl TestWsClient {
        fn connect(addr: SocketAddr, path: &str) -> Self {
            let url = format!("ws://{addr}{path}");
            let (stream, leftover) =
                connect_ws(&url, &[], Duration::from_secs(3)).expect("ws connect");
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .expect("set read timeout");
            let mut parser = FrameParser::new(1024 * 1024, false);
            if !leftover.is_empty() {
                parser.push(&leftover);
            }
            Self { stream, parser }
        }

        fn send_json(&mut self, value: &Value) {
            let payload = value.to_string();
            write_frame(&mut self.stream, Opcode::Text, payload.as_bytes(), true)
                .expect("send ws text");
        }

        fn recv_frame(&mut self) -> Frame {
            self.parser
                .read_next(&mut self.stream)
                .expect("read ws frame")
                .expect("expected ws frame before EOF")
        }

        fn recv_json(&mut self) -> Value {
            let frame = self.recv_frame();
            assert_eq!(frame.opcode, Opcode::Text, "expected text ws frame");
            serde_json::from_slice(&frame.payload).expect("parse ws json")
        }
    }

    fn http_get(addr: SocketAddr, path: &str) -> (u16, String) {
        let mut tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).expect("tcp");
        tcp.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        write!(
            tcp,
            "GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        tcp.flush().unwrap();
        let mut raw = String::new();
        tcp.read_to_string(&mut raw).unwrap();
        let (head, body) = raw.split_once("\r\n\r\n").expect("http header separator");
        let status = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|s| s.parse::<u16>().ok())
            .expect("http status code");
        (status, body.to_owned())
    }

    fn make_mesh_entity(
        gid: GlobalNetId,
        id: &str,
        owner: ShardId,
        epoch: u32,
        pos: [f32; 3],
        tick: u32,
    ) -> MeshEntity {
        MeshEntity {
            global_id: gid,
            id: id.to_owned(),
            owner_shard: owner,
            authority_epoch: epoch,
            authoritative: true,
            pos: quantize_pos(pos),
            rot: pack_quat_smallest_three([0.0, 0.0, 0.0, 1.0]),
            scale: [1000, 1000, 1000],
            visible: true,
            clip: String::new(),
            seconds_ms: 0,
            tint: [255, 255, 255],
            emission: 256,
            opacity: 255,
            parent_global_id: None,
            parent_id: None,
            components: BTreeMap::new(),
            state_hash: 0,
            last_changed_tick: tick,
            sleeping: false,
            owner_seat: Some(0),
            team: None,
            visibility: Visibility::All,
        }
    }

    #[test]
    fn live_ws_proxy_health_join_input_slab_and_seamless_seat_reroute() {
        let token = "proxy-test-secret";
        let mut shards = BTreeMap::new();
        let listener0 =
            MeshListener::bind("127.0.0.1:0", token, MeshTopology::default()).expect("bind s0");
        let listener1 =
            MeshListener::bind("127.0.0.1:0", token, MeshTopology::default()).expect("bind s1");
        let s0_addr = listener0.local_addr().unwrap().to_string();
        let s1_addr = listener1.local_addr().unwrap().to_string();

        shards.insert(
            ShardId(0),
            ShardAssignment {
                shard: ShardId(0),
                bounds: CellBounds::new([0, 0, 0], [3, 0, 3]),
                address: s0_addr,
                epoch: 1,
            },
        );
        shards.insert(
            ShardId(1),
            ShardAssignment {
                shard: ShardId(1),
                bounds: CellBounds::new([4, 0, 0], [7, 0, 3]),
                address: s1_addr,
                epoch: 1,
            },
        );
        let topology = MeshTopology {
            version: 5,
            cell_size: 64.0,
            shards,
        };

        let proxy = start_proxy_server(ProxyServerConfig {
            proxy_id: "edge-test-0".into(),
            bind_addr: "127.0.0.1:0".into(),
            coordinator_addr: None,
            token: token.into(),
            initial_topology: topology,
            relevancy: RelevancyConfig {
                radius: 256.0,
                byte_budget: 4096,
                ..RelevancyConfig::default()
            },
            max_clients: 32,
            poll_interval: Duration::from_millis(2),
        })
        .expect("start proxy server");

        let timeout = Duration::from_secs(3);
        let (mut shard0_conn, sender0, shard0_opt) = listener0
            .accept_handshake(timeout)
            .expect("accept proxy on shard 0");
        assert_eq!(sender0, "edge-test-0");
        assert_eq!(shard0_opt, None);
        let sub0 = shard0_conn
            .recv_timeout(timeout)
            .unwrap()
            .expect("proxy subscribe shard 0");
        assert_eq!(
            sub0,
            MeshMessage::ProxySubscribe {
                proxy_id: "edge-test-0".into(),
                shards: vec![ShardId(0)],
            }
        );

        let (mut shard1_conn, sender1, shard1_opt) = listener1
            .accept_handshake(timeout)
            .expect("accept proxy on shard 1");
        assert_eq!(sender1, "edge-test-0");
        assert_eq!(shard1_opt, None);
        let sub1 = shard1_conn
            .recv_timeout(timeout)
            .unwrap()
            .expect("proxy subscribe shard 1");
        assert_eq!(
            sub1,
            MeshMessage::ProxySubscribe {
                proxy_id: "edge-test-0".into(),
                shards: vec![ShardId(1)],
            }
        );

        // 1. Verify HTTP GET /health and GET /status.
        let (health_code, health_body) = http_get(proxy.ws_addr(), "/health");
        assert_eq!(health_code, 200);
        let health_json: Value = serde_json::from_str(&health_body).unwrap();
        assert_eq!(health_json["ok"], json!(true));
        assert_eq!(health_json["proxyId"], json!("edge-test-0"));

        // 2. Connect WebSocket client, verify ping -> pong and join -> welcome + RequestSpawn.
        let mut ws = TestWsClient::connect(proxy.ws_addr(), "/ws");
        ws.send_json(&json!({"op": "ping"}));
        assert_eq!(ws.recv_json(), json!({"op": "pong"}));

        ws.send_json(&json!({
            "op": "join",
            "client": "p1",
            "seat": 0,
            "pos": [10.0, 0.0, 10.0],
            "radius": 256.0,
            "binary": true
        }));
        let welcome = ws.recv_json();
        assert_eq!(welcome["op"], json!("welcome"));
        assert_eq!(welcome["seat"], json!(0));
        assert_eq!(welcome["client"], json!("p1"));
        assert_eq!(welcome["ownerShard"], json!(0));
        assert_eq!(welcome["topologyVersion"], json!(5));

        let spawn_req = shard0_conn
            .recv_timeout(timeout)
            .unwrap()
            .expect("RequestSpawn on shard 0");
        assert_eq!(
            spawn_req,
            MeshMessage::RequestSpawn {
                seat: 0,
                client_id: "p1".into(),
                pos: [10.0, 0.0, 10.0],
            }
        );

        // 3. Input forwarding to shard 0.
        ws.send_json(&json!({
            "op": "input",
            "seq": 1,
            "tick": 5,
            "payload": {"moveX": 1.0}
        }));
        let forwarded0 = shard0_conn
            .recv_timeout(timeout)
            .unwrap()
            .expect("SeatInput on shard 0");
        assert_eq!(
            forwarded0,
            MeshMessage::SeatInput(ForwardedInput {
                seat: 0,
                sequence: 1,
                tick: 5,
                payload: json!({"moveX": 1.0}),
            })
        );

        // 4. SlabFrame from shard 0 -> raw 0xB1 binary WebSocket frame decodable via decode_delta.
        let hero_gid = GlobalNetId::new(0, 42);
        let hero_s0 = make_mesh_entity(hero_gid, "hero", ShardId(0), 1, [12.0, 0.0, 10.0], 5);
        shard0_conn
            .send(&MeshMessage::SlabFrame(SlabFrame {
                shard: ShardId(0),
                tick: 5,
                topology_version: 5,
                digest: "s0-t5".into(),
                entities: vec![hero_s0],
                removed: vec![],
                events: vec![],
            }))
            .unwrap();

        let bin_frame = ws.recv_frame();
        assert_eq!(bin_frame.opcode, Opcode::Binary);
        assert_eq!(bin_frame.payload.first(), Some(&0xB1));
        let decoded = decode_delta(&bin_frame.payload).expect("decode 0xB1 delta");
        assert_eq!(decoded.to_tick, 5);
        assert_eq!(decoded.seat, 0);
        assert_eq!(decoded.ack, 1);
        assert_eq!(decoded.names.len(), 1);
        assert_eq!(decoded.names[0].1, "hero");
        let hero_wire_id = decoded.names[0].0;
        assert_eq!(decoded.entities.len(), 1);
        assert_eq!(decoded.entities[0].net_id, hero_wire_id);
        assert_eq!(decoded.entities[0].pos, quantize_pos([12.0, 0.0, 10.0]));

        // 5. Live SeatOwnerChanged reroutes subsequent inputs to shard 1 with ZERO WS disconnect!
        // Send shard 1's epoch-2 SlabFrame first, then on shard 0's TCP stream send
        // SeatOwnerChanged followed by shard 0's post-handoff removal SlabFrame (strict TCP FIFO).
        let hero_s1 = make_mesh_entity(hero_gid, "hero", ShardId(1), 2, [260.0, 0.0, 10.0], 6);
        shard1_conn
            .send(&MeshMessage::SlabFrame(SlabFrame {
                shard: ShardId(1),
                tick: 6,
                topology_version: 5,
                digest: "s1-t6".into(),
                entities: vec![hero_s1],
                removed: vec![],
                events: vec![],
            }))
            .unwrap();

        ws.send_json(&json!({"op": "interest", "pos": [260.0, 0.0, 10.0], "radius": 256.0}));
        let bin_frame_s1 = ws.recv_frame();
        assert_eq!(
            bin_frame_s1.opcode,
            Opcode::Binary,
            "pure 0xB1 stream must stay clean without unsolicited JSON notices"
        );
        let decoded_s1 = decode_delta(&bin_frame_s1.payload).expect("decode shard-1 0xB1 delta");
        assert_eq!(decoded_s1.to_tick, 6);
        assert!(
            decoded_s1.removed.is_empty(),
            "entity must never pop on handoff"
        );
        assert_eq!(decoded_s1.entities.len(), 1);
        assert_eq!(
            decoded_s1.entities[0].net_id, hero_wire_id,
            "wire NetID must remain identical across shard handoff"
        );

        shard0_conn
            .send(&MeshMessage::SeatOwnerChanged {
                seat: 0,
                new_owner: ShardId(1),
                epoch: 2,
                handoff_tick: 6,
            })
            .unwrap();
        // Sending a tick-7 removal SlabFrame on shard 0 after SeatOwnerChanged guarantees
        // via TCP FIFO ordering that once the client receives tick 7, SeatOwnerChanged is applied.
        shard0_conn
            .send(&MeshMessage::SlabFrame(SlabFrame {
                shard: ShardId(0),
                tick: 7,
                topology_version: 5,
                digest: "s0-t7".into(),
                entities: vec![],
                removed: vec![hero_gid],
                events: vec![],
            }))
            .unwrap();

        let bin_frame_fifo = ws.recv_frame();
        assert_eq!(
            bin_frame_fifo.opcode,
            Opcode::Binary,
            "default stream must emit only 0xB1 binary frames during handoff"
        );
        let decoded_fifo = decode_delta(&bin_frame_fifo.payload).expect("decode tick-7 0xB1 delta");
        assert_eq!(decoded_fifo.to_tick, 7);
        assert!(
            decoded_fifo.removed.is_empty(),
            "old shard removal must not despawn entity now owned by shard 1"
        );

        // Next input MUST land on shard 1!
        ws.send_json(&json!({
            "op": "input",
            "seq": 2,
            "tick": 7,
            "payload": {"moveX": -0.5}
        }));
        let forwarded1 = shard1_conn
            .recv_timeout(timeout)
            .unwrap()
            .expect("SeatInput rerouted to shard 1");
        assert_eq!(
            forwarded1,
            MeshMessage::SeatInput(ForwardedInput {
                seat: 0,
                sequence: 2,
                tick: 7,
                payload: json!({"moveX": -0.5}),
            })
        );

        // Verify GET /status reflects live counters & connected shards.
        let (status_code, status_body) = http_get(proxy.ws_addr(), "/status");
        assert_eq!(status_code, 200);
        let status: ProxyStatus = serde_json::from_str(&status_body).expect("parse ProxyStatus");
        assert_eq!(status.proxy_id, "edge-test-0");
        assert_eq!(status.topology_version, 5);
        assert_eq!(status.connected_shards, vec![ShardId(0), ShardId(1)]);
        assert_eq!(status.connected_clients, 1);
        assert!(status.slab_frames_ingested >= 3);
        assert!(status.binary_frames_sent >= 3);
        assert_eq!(status.inputs_forwarded, 2);

        proxy.shutdown();
    }

    #[test]
    fn coordinator_topology_update_hot_split_json_mode_and_seat_notices() {
        let token = "coord-proxy-secret";
        let timeout = Duration::from_secs(3);

        let shard0_listener =
            MeshListener::bind("127.0.0.1:0", token, MeshTopology::default()).expect("bind s0");
        let shard2_listener =
            MeshListener::bind("127.0.0.1:0", token, MeshTopology::default()).expect("bind s2");
        let s0_addr = shard0_listener.local_addr().unwrap().to_string();
        let s2_addr = shard2_listener.local_addr().unwrap().to_string();

        let mut initial_shards = BTreeMap::new();
        initial_shards.insert(
            ShardId(0),
            ShardAssignment {
                shard: ShardId(0),
                bounds: CellBounds::new([0, 0, 0], [3, 0, 3]),
                address: s0_addr.clone(),
                epoch: 1,
            },
        );
        let initial_topo = MeshTopology {
            version: 1,
            cell_size: 64.0,
            shards: initial_shards,
        };

        let coord_listener =
            MeshListener::bind("127.0.0.1:0", token, initial_topo.clone()).expect("bind coord");
        let coord_addr = coord_listener.local_addr().unwrap().to_string();

        let proxy = start_proxy_server(ProxyServerConfig {
            proxy_id: "edge-coord-0".into(),
            bind_addr: "127.0.0.1:0".into(),
            coordinator_addr: Some(coord_addr),
            token: token.into(),
            initial_topology: MeshTopology::default(),
            relevancy: RelevancyConfig::default(),
            max_clients: 16,
            poll_interval: Duration::from_millis(2),
        })
        .expect("start proxy with coordinator");

        let (mut coord_conn, coord_sender, coord_shard) = coord_listener
            .accept_handshake(timeout)
            .expect("accept proxy on coord");
        assert_eq!(coord_sender, "edge-coord-0");
        assert_eq!(coord_shard, None);
        let coord_sub = coord_conn
            .recv_timeout(timeout)
            .unwrap()
            .expect("coord proxy subscribe");
        assert!(matches!(coord_sub, MeshMessage::ProxySubscribe { .. }));

        let (mut s0_conn, _, _) = shard0_listener
            .accept_handshake(timeout)
            .expect("accept proxy on s0");
        let _ = s0_conn
            .recv_timeout(timeout)
            .unwrap()
            .expect("s0 subscribe");

        // Join with auto-assigned seat, JSON delta mode (`binary: false`), and route notices enabled.
        let mut ws = TestWsClient::connect(proxy.ws_addr(), "/");
        ws.send_json(&json!({
            "op": "join",
            "client": "observer",
            "pos": [10.0, 0.0, 10.0],
            "radius": 200.0,
            "binary": false,
            "notices": true
        }));
        let welcome = ws.recv_json();
        assert_eq!(welcome["op"], json!("welcome"));
        assert_eq!(welcome["seat"], json!(0));
        assert_eq!(welcome["ownerShard"], json!(0));
        assert_eq!(welcome["topologyVersion"], json!(1));
        let _ = s0_conn.recv_timeout(timeout).unwrap().expect("spawn req");

        // Hot-split topology update from coordinator adding ShardId(2).
        let mut split_shards = BTreeMap::new();
        split_shards.insert(
            ShardId(0),
            ShardAssignment {
                shard: ShardId(0),
                bounds: CellBounds::new([0, 0, 0], [1, 0, 3]),
                address: s0_addr,
                epoch: 2,
            },
        );
        split_shards.insert(
            ShardId(2),
            ShardAssignment {
                shard: ShardId(2),
                bounds: CellBounds::new([2, 0, 0], [3, 0, 3]),
                address: s2_addr,
                epoch: 2,
            },
        );
        coord_conn
            .send(&MeshMessage::TopologyUpdate {
                topology: MeshTopology {
                    version: 2,
                    cell_size: 64.0,
                    shards: split_shards,
                },
            })
            .unwrap();

        // Proxy must automatically dial and subscribe to new ShardId(2).
        let (mut s2_conn, _, _) = shard2_listener
            .accept_handshake(timeout)
            .expect("accept proxy on hot-split s2");
        let sub2 = s2_conn
            .recv_timeout(timeout)
            .unwrap()
            .expect("subscribe on hot-split s2");
        assert_eq!(
            sub2,
            MeshMessage::ProxySubscribe {
                proxy_id: "edge-coord-0".into(),
                shards: vec![ShardId(2)],
            }
        );

        // SeatOwnerChanged emits JSON seatRoute notice when `notices: true`.
        coord_conn
            .send(&MeshMessage::SeatOwnerChanged {
                seat: 0,
                new_owner: ShardId(2),
                epoch: 2,
                handoff_tick: 12,
            })
            .unwrap();
        let notice = ws.recv_json();
        assert_eq!(
            notice,
            json!({
                "op": "seatRoute",
                "seat": 0,
                "ownerShard": 2,
                "epoch": 2
            })
        );

        // SlabFrame from shard 2 projects a JSON delta when `binary: false`.
        let ent = make_mesh_entity(
            GlobalNetId::new(2, 7),
            "drone",
            ShardId(2),
            2,
            [140.0, 0.0, 10.0],
            12,
        );
        s2_conn
            .send(&MeshMessage::SlabFrame(SlabFrame {
                shard: ShardId(2),
                tick: 12,
                topology_version: 2,
                digest: "s2-t12".into(),
                entities: vec![ent],
                removed: vec![],
                events: vec![],
            }))
            .unwrap();
        let delta_json = ws.recv_json();
        assert_eq!(delta_json["op"], json!("delta"));
        assert_eq!(delta_json["toTick"], json!(12));
        assert_eq!(delta_json["seat"], json!(0));
        assert_eq!(delta_json["entities"].as_array().unwrap().len(), 1);

        proxy.shutdown();
    }
}
