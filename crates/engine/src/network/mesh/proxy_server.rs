//! Live Phase 4 Edge Replication Proxy (`ProxyServer`):
//! - Serves HTTP/HTTPS `/health` & `/status` plus RFC 6455 `ws://`/`wss://` WebSocket upgrades
//!   on `/` and `/ws`, with optional WebTransport UDP datagrams on `/wt?token=<hex>`.
//! - Maintains authenticated S2S `MeshConnection` links (plain TCP or mTLS) to the
//!   `MeshCoordinator` (optional) and every active simulation shard in the current `MeshTopology`.
//! - Merges multi-shard `SlabFrame` streams through `MeshProxy` and projects unified `0xB1`
//!   binary delta frames (or optional JSON deltas) to each joined browser client without
//!   ever stalling shard ingestion on slow peers — delivering initial baselines over reliable
//!   WebSocket and post-baseline deltas over unreliable WebTransport UDP datagrams when attached.
//! - Transparently reroutes client inputs (JSON, binary `0xB2`, or datagram `0xB2`) across live
//!   `SeatOwnerChanged` handoffs with zero WebSocket disconnects or wire NetID resets.

use super::{
    protocol::{ForwardedInput, MeshMessage, MeshTopology, ShardId, SlabFrame},
    proxy::MeshProxy,
    tls::{MeshClientTls, MeshServerTls, MeshStream},
    transport::MeshConnection,
};
use crate::network::{
    codec::{
        BinaryDeltaFrame, COMPACT_INPUT_MAGIC, FLAG_BASELINE, FLAG_PROJECTED,
        decode_compact_seat_input, decode_delta,
    },
    datagram,
    rfc6455::{
        FrameParser, HttpRequest, Opcode, admit, random_bytes, read_http_request, write_close,
        write_frame, write_http_response, write_ws_upgrade,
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
    fmt::Write as _,
    io::{self, BufReader, Read},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream, ToSocketAddrs},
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
const TLS_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const HTTP_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const WS_WRITE_TIMEOUT: Duration = Duration::from_secs(10);
const WS_IDLE_SLEEP: Duration = Duration::from_millis(1);
const MAX_WS_READS_PER_ITER: usize = 16;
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
    /// Optional server-side TLS configuration enabling `wss://` and `https://` for browser peers.
    pub tls: Option<MeshServerTls>,
    /// Optional outbound S2S TLS/mTLS client configuration for coordinator and shard links.
    pub s2s_tls: Option<MeshClientTls>,
    /// Enable the WebTransport UDP datagram listener alongside WebSocket.
    pub datagram: bool,
    /// Optional explicit UDP `ip:port` for WebTransport datagrams (defaults to the WS listener addr).
    pub datagram_bind: Option<String>,
    /// Diagnostic deterministic datagram loss percentage (`0..=90`).
    pub datagram_loss: u32,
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
            tls: None,
            s2s_tls: None,
            datagram: false,
            datagram_bind: None,
            datagram_loss: 0,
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
    pub tls_enabled: bool,
    pub s2s_tls_enabled: bool,
    pub datagram_port: Option<u16>,
    pub datagram_certificate: Option<String>,
    pub datagram_sessions: usize,
    pub datagram_frames_sent: u64,
    pub datagram_frames_received: u64,
}

/// Live handle to a running Edge Replication Proxy.
pub struct ProxyHandle {
    ws_addr: SocketAddr,
    datagram_info: Option<(u16, String)>,
    stop: Arc<AtomicBool>,
    status: Arc<Mutex<ProxyStatus>>,
    datagram_listener: Option<datagram::Listener>,
    accept_thread: Option<JoinHandle<()>>,
    core_thread: Option<JoinHandle<()>>,
}

impl ProxyHandle {
    pub fn ws_addr(&self) -> SocketAddr {
        self.ws_addr
    }

    pub fn datagram_info(&self) -> Option<(u16, String)> {
        self.datagram_info.clone()
    }

    pub fn status(&self) -> ProxyStatus {
        self.status.lock().unwrap().clone()
    }

    pub fn shutdown(mut self) {
        self.stop_and_join();
    }

    fn stop_and_join(&mut self) {
        self.datagram_listener = None;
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
    Connected {
        conn_id: u64,
        out: ClientOutbound,
    },
    Text {
        conn_id: u64,
        text: String,
    },
    Binary {
        conn_id: u64,
        payload: Vec<u8>,
    },
    DatagramAttached {
        conn_id: u64,
        dg_id: u64,
        out: datagram::Outbound,
    },
    DatagramFrame {
        conn_id: u64,
        payload: Vec<u8>,
    },
    DatagramDetached {
        conn_id: u64,
        dg_id: u64,
    },
    Disconnected {
        conn_id: u64,
    },
}

struct DatagramState {
    port: u16,
    certificate: String,
    advertise_host: String,
    tickets: Arc<Mutex<BTreeMap<String, u64>>>,
}

struct ProxyDatagramRoom {
    tickets: Arc<Mutex<BTreeMap<String, u64>>>,
    client_tx: Sender<ClientEvent>,
    next_session_id: AtomicU64,
}

struct ProxyDatagramSession {
    conn_id: u64,
    dg_id: u64,
    client_tx: Sender<ClientEvent>,
}

impl datagram::Room for ProxyDatagramRoom {
    fn admits(&self, path: &str, _origin: Option<&str>, _authority: &str) -> bool {
        let Some(token) = extract_wt_token(path) else {
            return false;
        };
        self.tickets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(token)
    }

    fn open(&self, path: &str, out: datagram::Outbound) -> Option<Box<dyn datagram::Session>> {
        let token = extract_wt_token(path)?;
        let conn_id = self
            .tickets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(token)?;
        let dg_id = self.next_session_id.fetch_add(1, Ordering::Relaxed);
        if self
            .client_tx
            .send(ClientEvent::DatagramAttached {
                conn_id,
                dg_id,
                out,
            })
            .is_err()
        {
            return None;
        }
        Some(Box::new(ProxyDatagramSession {
            conn_id,
            dg_id,
            client_tx: self.client_tx.clone(),
        }))
    }
}

impl datagram::Session for ProxyDatagramSession {
    fn frame(&mut self, bytes: Vec<u8>) {
        let _ = self.client_tx.send(ClientEvent::DatagramFrame {
            conn_id: self.conn_id,
            payload: bytes,
        });
    }

    fn close(&mut self) {
        let _ = self.client_tx.send(ClientEvent::DatagramDetached {
            conn_id: self.conn_id,
            dg_id: self.dg_id,
        });
    }
}

fn extract_wt_token(path: &str) -> Option<&str> {
    let (route, query) = path.split_once('?')?;
    if route != "/wt" {
        return None;
    }
    for pair in query.split('&') {
        if let Some(tok) = pair.strip_prefix("token=")
            && !tok.is_empty()
        {
            return Some(tok);
        }
    }
    None
}

fn generate_datagram_ticket() -> String {
    let raw = random_bytes::<16>();
    let mut out = String::with_capacity(32);
    for b in raw {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn resolve_datagram_bind(datagram_bind: Option<&str>, ws_addr: SocketAddr) -> Result<SocketAddr> {
    let Some(raw) = datagram_bind.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(ws_addr);
    };
    if let Ok(addr) = raw.parse::<SocketAddr>() {
        return Ok(addr);
    }
    raw.to_socket_addrs()
        .with_context(|| format!("resolve datagram bind address {raw:?}"))?
        .next()
        .with_context(|| format!("datagram bind address {raw:?} resolved to no socket addresses"))
}

fn datagram_advertise_host(addr: SocketAddr) -> String {
    match addr.ip() {
        IpAddr::V4(ip) if ip.is_unspecified() => Ipv4Addr::LOCALHOST.to_string(),
        IpAddr::V4(ip) => ip.to_string(),
        IpAddr::V6(ip) if ip.is_unspecified() => format!("[{}]", Ipv6Addr::LOCALHOST),
        IpAddr::V6(ip) => format!("[{ip}]"),
    }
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
    datagram: Option<datagram::Outbound>,
    datagram_id: Option<u64>,
    seat: Option<u8>,
    pos: [f32; 3],
    forward: [f32; 3],
    radius: f32,
    binary: bool,
    notices: bool,
    baseline_sent: bool,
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

    let (client_tx, client_rx) = mpsc::channel::<ClientEvent>();
    let (datagram_listener, datagram_state, datagram_info) = if config.datagram {
        let prefer_addr = resolve_datagram_bind(config.datagram_bind.as_deref(), ws_addr)?;
        let mut names = vec!["localhost".to_owned(), "127.0.0.1".to_owned(), "::1".to_owned()];
        for ip in [prefer_addr.ip(), ws_addr.ip()] {
            if !ip.is_unspecified() {
                let ip_str = ip.to_string();
                if !names.contains(&ip_str) {
                    names.push(ip_str);
                }
            }
        }
        let prepared = datagram::prepare(prefer_addr, &names)?;
        let port = prepared.port;
        let certificate = prepared.certificate.clone();
        let advertise_host = datagram_advertise_host(prefer_addr);
        let tickets = Arc::new(Mutex::new(BTreeMap::new()));
        let room = Arc::new(ProxyDatagramRoom {
            tickets: Arc::clone(&tickets),
            client_tx: client_tx.clone(),
            next_session_id: AtomicU64::new(1),
        });
        let dg_listener = prepared.start(config.datagram_loss, room)?;
        let dg_state = DatagramState {
            port,
            certificate: certificate.clone(),
            advertise_host,
            tickets,
        };
        (Some(dg_listener), Some(dg_state), Some((port, certificate)))
    } else {
        (None, None, None)
    };

    let stop = Arc::new(AtomicBool::new(false));
    let initial_status = ProxyStatus {
        proxy_id: config.proxy_id.clone(),
        topology_version: config.initial_topology.version,
        connected_shards: Vec::new(),
        connected_clients: 0,
        slab_frames_ingested: 0,
        binary_frames_sent: 0,
        inputs_forwarded: 0,
        tls_enabled: config.tls.is_some(),
        s2s_tls_enabled: config.s2s_tls.is_some(),
        datagram_port: datagram_info.as_ref().map(|(p, _)| *p),
        datagram_certificate: datagram_info.as_ref().map(|(_, c)| c.clone()),
        datagram_sessions: 0,
        datagram_frames_sent: 0,
        datagram_frames_received: 0,
    };
    let status = Arc::new(Mutex::new(initial_status));

    let next_conn_id = Arc::new(AtomicU64::new(1));

    let core_stop = Arc::clone(&stop);
    let core_status = Arc::clone(&status);
    let core_cfg = config.clone();
    let core_thread = thread::Builder::new()
        .name(format!("proxy-core-{}", config.proxy_id))
        .spawn(move || {
            let mut core = ProxyCore::new(
                core_cfg,
                core_stop,
                core_status,
                client_rx,
                datagram_state,
            );
            core.run();
        })
        .context("spawn proxy core thread")?;

    let accept_stop = Arc::clone(&stop);
    let accept_status = Arc::clone(&status);
    let accept_proxy_id = config.proxy_id.clone();
    let accept_tls = config.tls.clone();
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
                let tls = accept_tls.clone();
                let tx = client_tx.clone();
                let _ = thread::Builder::new()
                    .name(format!("proxy-peer-{conn_id}"))
                    .spawn(move || {
                        let _slot = slot;
                        handle_incoming_connection(
                            stream,
                            tls.as_ref(),
                            conn_id,
                            &proxy_id,
                            stop_flag,
                            status_ref,
                            tx,
                        );
                    });
            }
        })
        .context("spawn proxy accept thread")?;

    Ok(ProxyHandle {
        ws_addr,
        datagram_info,
        stop,
        status,
        datagram_listener,
        accept_thread: Some(accept_thread),
        core_thread: Some(core_thread),
    })
}

fn handle_incoming_connection(
    tcp: TcpStream,
    tls: Option<&MeshServerTls>,
    conn_id: u64,
    proxy_id: &str,
    stop: Arc<AtomicBool>,
    status: Arc<Mutex<ProxyStatus>>,
    client_tx: Sender<ClientEvent>,
) {
    let _ = tcp.set_nodelay(true);
    let stream = match tls {
        Some(server_tls) => match MeshStream::accept_tls(tcp, server_tls, TLS_HANDSHAKE_TIMEOUT) {
            Ok(s) => s,
            Err(_) => return,
        },
        None => MeshStream::plain(tcp),
    };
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
        let mut ws_stream = reader.into_inner();
        if write_ws_upgrade(&mut ws_stream, &ws_key).is_err() {
            return;
        }
        run_websocket_session(ws_stream, leftover, conn_id, stop, client_tx);
        return;
    }

    let mut s = reader.into_inner();
    handle_http_request(&req, &mut s, proxy_id, &status);
}

fn handle_http_request(
    req: &HttpRequest,
    stream: &mut MeshStream,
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
            let mut value = serde_json::to_value(&snapshot).unwrap_or_else(|_| json!({}));
            if let (Some(port), Some(cert)) = (snapshot.datagram_port, snapshot.datagram_certificate)
                && let Some(obj) = value.as_object_mut()
            {
                obj.insert(
                    "datagram".into(),
                    json!({
                        "port": port,
                        "certificate": cert,
                        "maxFrameBytes": datagram::MAX_FRAME,
                    }),
                );
            }
            let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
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

fn write_ws_out(stream: &mut MeshStream, msg: WsOut) -> bool {
    match msg {
        WsOut::Text(text) => write_frame(stream, Opcode::Text, text.as_bytes(), false).is_ok(),
        WsOut::Binary(bytes) => write_frame(stream, Opcode::Binary, &bytes, false).is_ok(),
        WsOut::Pong(payload) => write_frame(stream, Opcode::Pong, &payload, false).is_ok(),
        WsOut::Close(code) => {
            write_close(stream, code, false);
            false
        }
    }
}

fn run_websocket_session(
    mut stream: MeshStream,
    leftover: Vec<u8>,
    conn_id: u64,
    stop: Arc<AtomicBool>,
    client_tx: Sender<ClientEvent>,
) {
    let _ = stream.set_read_timeout(None);
    let _ = stream.set_write_timeout(Some(WS_WRITE_TIMEOUT));
    let _ = stream.set_nonblocking(true);

    let (out_tx, out_rx) = mpsc::sync_channel::<WsOut>(WS_OUTBOUND_CAP);
    let queued = Arc::new(AtomicUsize::new(0));
    let outbound_for_core = ClientOutbound {
        tx: out_tx,
        queued: Arc::clone(&queued),
    };

    if client_tx
        .send(ClientEvent::Connected {
            conn_id,
            out: outbound_for_core,
        })
        .is_err()
    {
        stream.shutdown();
        return;
    }

    let mut parser = FrameParser::new(MAX_WS_CLIENT_FRAME, true);
    if !leftover.is_empty() {
        parser.push(&leftover);
    }

    let mut buf = [0u8; 8192];
    let mut local_out: Vec<WsOut> = Vec::new();

    'pump: loop {
        let mut did_work = false;

        // 1. Drain all pending outbound frames queued by ProxyCore.
        match out_rx.try_recv() {
            Ok(first) => {
                did_work = true;
                let _ = stream.set_nonblocking(false);
                let mut pending = Some(first);
                while let Some(msg) = pending.take() {
                    queued.fetch_sub(1, Ordering::AcqRel);
                    if !write_ws_out(&mut stream, msg) {
                        break 'pump;
                    }
                    if let Ok(next_msg) = out_rx.try_recv() {
                        pending = Some(next_msg);
                    }
                }
                let _ = stream.set_nonblocking(true);
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => break 'pump,
        }

        // 2. Non-blocking read into the incremental RFC 6455 parser.
        for _ in 0..MAX_WS_READS_PER_ITER {
            match stream.read(&mut buf) {
                Ok(0) => break 'pump,
                Ok(n) => {
                    did_work = true;
                    parser.push(&buf[..n]);
                }
                Err(err)
                    if err.kind() == io::ErrorKind::WouldBlock
                        || err.kind() == io::ErrorKind::TimedOut =>
                {
                    break;
                }
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break 'pump,
            }
        }

        // 3. Parse and dispatch all complete client frames.
        loop {
            match parser.next_frame() {
                Ok(Some(frame)) => {
                    did_work = true;
                    match frame.opcode {
                        Opcode::Text => {
                            let Ok(text) = String::from_utf8(frame.payload) else {
                                let _ = stream.set_nonblocking(false);
                                write_close(&mut stream, 1007, false);
                                break 'pump;
                            };
                            if client_tx.send(ClientEvent::Text { conn_id, text }).is_err() {
                                break 'pump;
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
                                break 'pump;
                            }
                        }
                        Opcode::Ping => {
                            local_out.push(WsOut::Pong(frame.payload));
                        }
                        Opcode::Pong => {}
                        Opcode::Close => {
                            let _ = stream.set_nonblocking(false);
                            write_close(&mut stream, 1000, false);
                            break 'pump;
                        }
                    }
                }
                Ok(None) => break,
                Err(_) => {
                    let _ = stream.set_nonblocking(false);
                    write_close(&mut stream, 1002, false);
                    break 'pump;
                }
            }
        }

        // 4. Flush immediate Pongs and any outbound frames produced in response.
        if !local_out.is_empty() {
            did_work = true;
            let _ = stream.set_nonblocking(false);
            for msg in local_out.drain(..) {
                if !write_ws_out(&mut stream, msg) {
                    break 'pump;
                }
            }
            let _ = stream.set_nonblocking(true);
        }
        match out_rx.try_recv() {
            Ok(first) => {
                did_work = true;
                let _ = stream.set_nonblocking(false);
                let mut pending = Some(first);
                while let Some(msg) = pending.take() {
                    queued.fetch_sub(1, Ordering::AcqRel);
                    if !write_ws_out(&mut stream, msg) {
                        break 'pump;
                    }
                    if let Ok(next_msg) = out_rx.try_recv() {
                        pending = Some(next_msg);
                    }
                }
                let _ = stream.set_nonblocking(true);
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => break 'pump,
        }

        if stop.load(Ordering::Acquire) {
            let _ = stream.set_nonblocking(false);
            write_close(&mut stream, 1001, false);
            break 'pump;
        }

        if !did_work {
            thread::sleep(WS_IDLE_SLEEP);
        }
    }

    let _ = client_tx.send(ClientEvent::Disconnected { conn_id });
    stream.shutdown();
}

struct ProxyCore {
    config: ProxyServerConfig,
    stop: Arc<AtomicBool>,
    status: Arc<Mutex<ProxyStatus>>,
    client_rx: Receiver<ClientEvent>,
    datagram: Option<DatagramState>,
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
    datagram_frames_sent: u64,
    datagram_frames_received: u64,
    status_dirty: bool,
}

impl ProxyCore {
    fn new(
        config: ProxyServerConfig,
        stop: Arc<AtomicBool>,
        status: Arc<Mutex<ProxyStatus>>,
        client_rx: Receiver<ClientEvent>,
        datagram: Option<DatagramState>,
    ) -> Self {
        let (connect_tx, connect_rx) = mpsc::channel();
        let topology = config.initial_topology.clone();
        Self {
            config,
            stop,
            status,
            client_rx,
            datagram,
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
            datagram_frames_sent: 0,
            datagram_frames_received: 0,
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
            if let Some(dg) = &client.datagram {
                dg.close();
            }
        }
        if let Some(dg) = &self.datagram {
            dg.tickets
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear();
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
        guard.tls_enabled = self.config.tls.is_some();
        guard.s2s_tls_enabled = self.config.s2s_tls.is_some();
        guard.datagram_port = self.datagram.as_ref().map(|d| d.port);
        guard.datagram_certificate = self.datagram.as_ref().map(|d| d.certificate.clone());
        guard.datagram_sessions = self
            .clients
            .values()
            .filter(|c| c.datagram.is_some())
            .count();
        guard.datagram_frames_sent = self.datagram_frames_sent;
        guard.datagram_frames_received = self.datagram_frames_received;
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
        let s2s_tls = self.config.s2s_tls.clone();
        let tx = self.connect_tx.clone();
        let _ = thread::Builder::new()
            .name(format!("proxy-dial-{target:?}"))
            .spawn(move || {
                let result = MeshConnection::connect_with_tls(
                    &addr,
                    sender_name,
                    None,
                    token,
                    S2S_CONNECT_TIMEOUT,
                    s2s_tls.as_ref(),
                );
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
        // Coalesce queued SlabFrames per poll cycle: ingest every frame (preserving monotonic
        // epochs, removals, and events) and project each interested client at most ONCE per cycle
        // so burst queues cannot starve WebSocket joins or inputs at 200+ seats.
        let mut dirty_shards: BTreeMap<ShardId, u32> = BTreeMap::new();
        for msg in incoming {
            if let MeshMessage::SlabFrame(frame) = msg {
                let shard_id = frame.shard;
                let tick = frame.tick;
                self.mesh_proxy.ingest_slab(frame);
                self.slab_frames_ingested = self.slab_frames_ingested.saturating_add(1);
                self.status_dirty = true;
                dirty_shards
                    .entry(shard_id)
                    .and_modify(|t| *t = (*t).max(tick))
                    .or_insert(tick);
            } else {
                self.handle_s2s_message(msg);
            }
        }
        if !dirty_shards.is_empty() {
            self.project_dirty_shards(&dirty_shards);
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
                            datagram: None,
                            datagram_id: None,
                            seat: None,
                            pos: [0.0, 0.0, 0.0],
                            forward: [0.0, 0.0, -1.0],
                            radius: self.config.relevancy.radius,
                            binary: true,
                            notices: false,
                            baseline_sent: false,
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
                ClientEvent::DatagramAttached {
                    conn_id,
                    dg_id,
                    out,
                } => {
                    if let Some(session) = self.clients.get_mut(&conn_id) {
                        if let Some(prev) = session.datagram.replace(out) {
                            prev.close();
                        }
                        session.datagram_id = Some(dg_id);
                        self.status_dirty = true;
                    } else {
                        out.close();
                    }
                }
                ClientEvent::DatagramFrame { conn_id, payload } => {
                    self.datagram_frames_received = self.datagram_frames_received.saturating_add(1);
                    self.status_dirty = true;
                    if payload.first() == Some(&COMPACT_INPUT_MAGIC) {
                        self.handle_client_binary(conn_id, &payload);
                    } else if let Ok(text) = std::str::from_utf8(&payload) {
                        self.handle_client_text(conn_id, text);
                    }
                }
                ClientEvent::DatagramDetached { conn_id, dg_id } => {
                    if let Some(session) = self.clients.get_mut(&conn_id)
                        && session.datagram_id == Some(dg_id)
                    {
                        session.datagram = None;
                        session.datagram_id = None;
                        self.status_dirty = true;
                    }
                }
                ClientEvent::Disconnected { conn_id } => {
                    self.disconnect_client(conn_id);
                }
            }
        }
        did_work
    }

    fn disconnect_client(&mut self, conn_id: u64) {
        if let Some(dg) = &self.datagram {
            dg.tickets
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|_, &mut cid| cid != conn_id);
        }
        if let Some(session) = self.clients.remove(&conn_id) {
            if let Some(dg) = session.datagram {
                dg.close();
            }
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
            session.baseline_sent = false;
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

        let mut welcome = json!({
            "op": "welcome",
            "seat": seat,
            "client": client_id,
            "ownerShard": owner_shard.0,
            "topologyVersion": self.topology.version,
        });
        if let Some(dg) = &self.datagram {
            let ticket = generate_datagram_ticket();
            {
                let mut tickets = dg.tickets.lock().unwrap_or_else(|e| e.into_inner());
                tickets.retain(|_, &mut cid| cid != conn_id);
                tickets.insert(ticket.clone(), conn_id);
            }
            let url = format!(
                "https://{}:{}/wt?token={ticket}",
                dg.advertise_host, dg.port
            );
            welcome["datagram"] = json!({
                "url": url,
                "certificateHashes": [dg.certificate],
                "maxFrameBytes": datagram::MAX_FRAME,
            });
        }
        self.send_client_json(conn_id, welcome);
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
        let mut dirty = BTreeMap::new();
        dirty.insert(shard_id, tick);
        self.project_dirty_shards(&dirty);
    }

    fn project_dirty_shards(&mut self, dirty_shards: &BTreeMap<ShardId, u32>) {
        let max_tick = dirty_shards.values().copied().max().unwrap_or(0);
        let targets: Vec<(u64, u8, [f32; 3], [f32; 3], f32, bool)> = self
            .clients
            .iter()
            .filter_map(|(&conn_id, session)| {
                let seat = session.seat?;
                let can_use_datagram =
                    session.binary && session.baseline_sent && session.datagram.is_some();
                if !can_use_datagram && session.out.is_congested() {
                    return None;
                }
                let route = self.mesh_proxy.seat_route(seat)?;
                let interested = dirty_shards.keys().any(|shard_id| {
                    route.owner_shard == *shard_id
                        || route.visible_shards.contains(shard_id)
                        || route.visible_shards.is_empty()
                });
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
            if !self.project_and_push_for_seat(conn_id, seat, pos, forward, radius, binary, max_tick) {
                disconnected.push(conn_id);
            }
        }
        for conn_id in disconnected {
            self.disconnect_client(conn_id);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn project_and_push_for_seat(
        &mut self,
        conn_id: u64,
        seat: u8,
        pos: [f32; 3],
        forward: [f32; 3],
        radius: f32,
        binary: bool,
        tick: u32,
    ) -> bool {
        let mut relevancy = self.config.relevancy.clone();
        relevancy.radius = radius;
        let Ok(encoded) = self
            .mesh_proxy
            .project_seat_delta(seat, pos, forward, &relevancy, tick)
        else {
            return true;
        };
        let Some(session) = self.clients.get_mut(&conn_id) else {
            return true;
        };
        if binary {
            if session.baseline_sent
                && encoded.len() <= datagram::MAX_FRAME
                && let Some(dg) = session.datagram.as_ref()
                && dg.send(&encoded)
            {
                self.datagram_frames_sent = self.datagram_frames_sent.saturating_add(1);
                self.binary_frames_sent = self.binary_frames_sent.saturating_add(1);
                self.status_dirty = true;
                return true;
            }
            match session.out.try_send(WsOut::Binary(encoded)) {
                Ok(()) => {
                    session.baseline_sent = true;
                    self.binary_frames_sent = self.binary_frames_sent.saturating_add(1);
                    self.status_dirty = true;
                    true
                }
                Err(TrySendError::Disconnected(_)) => false,
                Err(TrySendError::Full(_)) => true,
            }
        } else {
            let Ok(decoded) = decode_delta(&encoded) else {
                return true;
            };
            match session
                .out
                .try_send(WsOut::Text(decoded_frame_to_json(&decoded).to_string()))
            {
                Ok(()) => {
                    session.baseline_sent = true;
                    self.binary_frames_sent = self.binary_frames_sent.saturating_add(1);
                    self.status_dirty = true;
                    true
                }
                Err(TrySendError::Disconnected(_)) => false,
                Err(TrySendError::Full(_)) => true,
            }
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
        codec::encode_compact_seat_input,
        mesh::{
            protocol::{CellBounds, GlobalNetId, MeshEntity, ShardAssignment},
            tls::test_certs::generate_test_mtls_bundle,
            transport::MeshListener,
        },
        rfc6455::{ClientStream, Frame, connect_ws, connect_ws_with_tls},
        slab::{pack_quat_smallest_three, quantize_pos},
    };
    use base64::Engine as _;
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
            Self::from_parts(stream, leftover)
        }

        fn connect_tls(url: &str, client_tls: &MeshClientTls) -> Self {
            let (stream, leftover) = connect_ws_with_tls(
                url,
                &[],
                Duration::from_secs(3),
                Some(client_tls.rustls_config()),
            )
            .expect("wss connect");
            Self::from_parts(stream, leftover)
        }

        fn from_parts(stream: ClientStream, leftover: Vec<u8>) -> Self {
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

    fn https_get(addr: SocketAddr, path: &str, client_tls: &MeshClientTls) -> (u16, String) {
        let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(3)).expect("tcp");
        let mut tls =
            MeshStream::connect_tls(tcp, client_tls, &addr.to_string(), Duration::from_secs(3))
                .expect("https tls connect");
        tls.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        write!(
            tls,
            "GET {path} HTTP/1.1\r\nHost: localhost:{}\r\nConnection: close\r\n\r\n",
            addr.port()
        )
        .unwrap();
        tls.flush().unwrap();
        let mut bytes = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            match tls.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => bytes.extend_from_slice(&buf[..n]),
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) if err.kind() == io::ErrorKind::UnexpectedEof && !bytes.is_empty() => {
                    break;
                }
                Err(err) => panic!("https read failed: {err}"),
            }
        }
        let raw = String::from_utf8(bytes).expect("utf-8 https response");
        let (head, body) = raw.split_once("\r\n\r\n").expect("https header separator");
        let status = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|s| s.parse::<u16>().ok())
            .expect("https status code");
        (status, body.to_owned())
    }

    struct TestDatagramClient {
        runtime: tokio::runtime::Runtime,
        link: wtransport::Connection,
        _endpoint: wtransport::Endpoint<wtransport::endpoint::endpoint_side::Client>,
        inbox: datagram::Reassembly,
        next_id: u32,
    }

    impl TestDatagramClient {
        fn connect(url: &str, cert_b64: &str) -> Result<Self> {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            let hash: [u8; 32] = base64::engine::general_purpose::STANDARD
                .decode(cert_b64)?
                .try_into()
                .map_err(|_| anyhow::anyhow!("certificate hash must be 32 bytes"))?;
            let (endpoint, link) = runtime.block_on(async {
                let config = wtransport::ClientConfig::builder()
                    .with_bind_default()
                    .with_server_certificate_hashes([wtransport::tls::Sha256Digest::new(hash)])
                    .build();
                let endpoint = wtransport::Endpoint::client(config)?;
                let options = wtransport::endpoint::ConnectOptions::builder(url).build();
                let link = tokio::time::timeout(Duration::from_secs(5), endpoint.connect(options))
                    .await??;
                anyhow::Ok((endpoint, link))
            })?;
            Ok(Self {
                runtime,
                link,
                _endpoint: endpoint,
                inbox: datagram::Reassembly::default(),
                next_id: 1,
            })
        }

        fn send_raw(&mut self, payload: &[u8]) {
            self.next_id += 1;
            let parts = datagram::split(self.next_id, payload, 1000).expect("split datagram");
            for part in parts {
                self.link.send_datagram(part).expect("send quic datagram");
            }
            self.runtime
                .block_on(async { tokio::time::sleep(Duration::from_millis(30)).await });
        }

        fn recv_raw(&mut self, wait: Duration) -> Option<Vec<u8>> {
            let Self {
                runtime,
                link,
                inbox,
                ..
            } = self;
            runtime.block_on(async {
                tokio::time::timeout(wait, async {
                    loop {
                        let dgram = link.receive_datagram().await.ok()?;
                        if let Some(frame) = inbox.accept(&dgram.payload()) {
                            return Some(frame);
                        }
                    }
                })
                .await
                .ok()
                .flatten()
            })
        }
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
            ..ProxyServerConfig::default()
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
            ..ProxyServerConfig::default()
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

    #[test]
    fn live_wss_tls_proxy_and_mtls_s2s_rejects_untrusted_ca() {
        let bundle = generate_test_mtls_bundle("proxy-wss");
        let token = "proxy-wss-mtls-secret";
        let timeout = Duration::from_secs(3);

        let shard0_listener = MeshListener::bind_with_tls(
            "127.0.0.1:0",
            token,
            MeshTopology::default(),
            Some(bundle.s2s_mtls().server),
        )
        .expect("bind mTLS shard listener");
        let s0_addr = shard0_listener.local_addr().unwrap().to_string();

        let mut shards = BTreeMap::new();
        shards.insert(
            ShardId(0),
            ShardAssignment {
                shard: ShardId(0),
                bounds: CellBounds::new([0, 0, 0], [3, 0, 3]),
                address: s0_addr,
                epoch: 1,
            },
        );
        let topology = MeshTopology {
            version: 3,
            cell_size: 64.0,
            shards,
        };

        let proxy = start_proxy_server(ProxyServerConfig {
            proxy_id: "edge-tls-0".into(),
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
            tls: Some(bundle.proxy_server_tls()),
            s2s_tls: Some(bundle.s2s_client_mtls()),
            ..ProxyServerConfig::default()
        })
        .expect("start TLS proxy server");

        // 1. Proxy connects to shard 0 over S2S mTLS.
        let (mut shard0_conn, sender0, shard0_opt) = shard0_listener
            .accept_handshake(timeout)
            .expect("accept mTLS proxy on shard 0");
        assert_eq!(sender0, "edge-tls-0");
        assert_eq!(shard0_opt, None);
        let sub0 = shard0_conn
            .recv_timeout(timeout)
            .unwrap()
            .expect("mTLS proxy subscribe");
        assert_eq!(
            sub0,
            MeshMessage::ProxySubscribe {
                proxy_id: "edge-tls-0".into(),
                shards: vec![ShardId(0)],
            }
        );

        let wss_url = format!("wss://localhost:{}/ws", proxy.ws_addr().port());

        // 2. Default webpki roots must reject our custom test CA.
        assert!(
            connect_ws(&wss_url, &[], timeout).is_err(),
            "wss:// connect without custom CA must be rejected"
        );

        // 3. HTTPS /health and /status succeed with the trusted CA.
        let browser_tls = bundle.browser_client_tls();
        let (health_code, health_body) = https_get(proxy.ws_addr(), "/health", &browser_tls);
        assert_eq!(health_code, 200);
        let health_json: Value = serde_json::from_str(&health_body).unwrap();
        assert_eq!(health_json["ok"], json!(true));
        assert_eq!(health_json["proxyId"], json!("edge-tls-0"));

        let (status_code, status_body) = https_get(proxy.ws_addr(), "/status", &browser_tls);
        assert_eq!(status_code, 200);
        let status: ProxyStatus = serde_json::from_str(&status_body).unwrap();
        assert!(status.tls_enabled);
        assert!(status.s2s_tls_enabled);
        assert_eq!(status.connected_shards, vec![ShardId(0)]);

        // 4. Trusted wss:// connection joins, forwards input over mTLS, and receives 0xB1 binary delta.
        let mut ws = TestWsClient::connect_tls(&wss_url, &browser_tls);
        ws.send_json(&json!({"op": "ping"}));
        assert_eq!(ws.recv_json(), json!({"op": "pong"}));

        ws.send_json(&json!({
            "op": "join",
            "client": "tls-hero",
            "seat": 0,
            "pos": [10.0, 0.0, 10.0],
            "radius": 256.0,
            "binary": true
        }));
        let welcome = ws.recv_json();
        assert_eq!(welcome["op"], json!("welcome"));
        assert_eq!(welcome["seat"], json!(0));
        assert_eq!(welcome["ownerShard"], json!(0));

        let spawn_req = shard0_conn
            .recv_timeout(timeout)
            .unwrap()
            .expect("RequestSpawn over mTLS");
        assert!(matches!(spawn_req, MeshMessage::RequestSpawn { seat: 0, .. }));

        ws.send_json(&json!({
            "op": "input",
            "seq": 1,
            "tick": 3,
            "payload": {"moveX": 0.5}
        }));
        let forwarded = shard0_conn
            .recv_timeout(timeout)
            .unwrap()
            .expect("SeatInput over mTLS");
        assert_eq!(
            forwarded,
            MeshMessage::SeatInput(ForwardedInput {
                seat: 0,
                sequence: 1,
                tick: 3,
                payload: json!({"moveX": 0.5}),
            })
        );

        let hero_gid = GlobalNetId::new(0, 77);
        let hero = make_mesh_entity(hero_gid, "hero", ShardId(0), 1, [14.0, 0.0, 10.0], 3);
        shard0_conn
            .send(&MeshMessage::SlabFrame(SlabFrame {
                shard: ShardId(0),
                tick: 3,
                topology_version: 3,
                digest: "tls-t3".into(),
                entities: vec![hero],
                removed: vec![],
                events: vec![],
            }))
            .unwrap();

        let bin_frame = ws.recv_frame();
        assert_eq!(bin_frame.opcode, Opcode::Binary);
        assert_eq!(bin_frame.payload.first(), Some(&0xB1));
        let decoded = decode_delta(&bin_frame.payload).expect("decode 0xB1 delta over wss://");
        assert_eq!(decoded.to_tick, 3);
        assert_eq!(decoded.entities.len(), 1);
        assert_eq!(decoded.entities[0].pos, quantize_pos([14.0, 0.0, 10.0]));

        proxy.shutdown();
    }

    #[test]
    fn live_webtransport_datagrams_carry_compact_inputs_and_binary_deltas() {
        let token = "proxy-wt-secret";
        let timeout = Duration::from_secs(3);

        let shard0_listener =
            MeshListener::bind("127.0.0.1:0", token, MeshTopology::default()).expect("bind s0");
        let s0_addr = shard0_listener.local_addr().unwrap().to_string();

        let mut shards = BTreeMap::new();
        shards.insert(
            ShardId(0),
            ShardAssignment {
                shard: ShardId(0),
                bounds: CellBounds::new([0, 0, 0], [3, 0, 3]),
                address: s0_addr,
                epoch: 1,
            },
        );
        let topology = MeshTopology {
            version: 1,
            cell_size: 64.0,
            shards,
        };

        let proxy = start_proxy_server(ProxyServerConfig {
            proxy_id: "edge-wt-0".into(),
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
            datagram: true,
            datagram_loss: 0,
            ..ProxyServerConfig::default()
        })
        .expect("start datagram proxy server");

        let (mut shard0_conn, _, _) = shard0_listener
            .accept_handshake(timeout)
            .expect("accept proxy on shard 0");
        let _ = shard0_conn
            .recv_timeout(timeout)
            .unwrap()
            .expect("proxy subscribe");

        let (dg_port, dg_cert) = proxy
            .datagram_info()
            .expect("datagram_info should be present when datagram=true");
        assert!(dg_port > 0);
        assert!(!dg_cert.is_empty());

        // Verify GET /status publishes both ProxyStatus fields and nested `datagram` object.
        let (status_code, status_body) = http_get(proxy.ws_addr(), "/status");
        assert_eq!(status_code, 200);
        let status_json: Value = serde_json::from_str(&status_body).unwrap();
        assert_eq!(status_json["datagram"]["port"], json!(dg_port));
        assert_eq!(status_json["datagram"]["certificate"], json!(dg_cert));
        assert_eq!(
            status_json["datagram"]["maxFrameBytes"],
            json!(datagram::MAX_FRAME)
        );
        let parsed_status: ProxyStatus = serde_json::from_str(&status_body).unwrap();
        assert_eq!(parsed_status.datagram_port, Some(dg_port));
        assert_eq!(parsed_status.datagram_certificate.as_deref(), Some(dg_cert.as_str()));

        // Join over WebSocket and inspect the one-time WebTransport datagram ticket.
        let mut ws = TestWsClient::connect(proxy.ws_addr(), "/ws");
        ws.send_json(&json!({
            "op": "join",
            "client": "dg-player",
            "seat": 0,
            "pos": [10.0, 0.0, 10.0],
            "radius": 256.0,
            "binary": true
        }));
        let welcome = ws.recv_json();
        assert_eq!(welcome["op"], json!("welcome"));
        let dg_info = &welcome["datagram"];
        let dg_url = dg_info["url"].as_str().expect("welcome datagram url");
        assert!(dg_url.starts_with(&format!("https://127.0.0.1:{dg_port}/wt?token=")));
        assert_eq!(dg_info["certificateHashes"][0], json!(dg_cert));
        assert_eq!(dg_info["maxFrameBytes"], json!(datagram::MAX_FRAME));

        let _ = shard0_conn
            .recv_timeout(timeout)
            .unwrap()
            .expect("RequestSpawn on shard 0");

        // Bogus WebTransport ticket must be refused.
        let bogus_url = format!("https://127.0.0.1:{dg_port}/wt?token=invalidticket");
        assert!(
            TestDatagramClient::connect(&bogus_url, &dg_cert).is_err(),
            "unregistered WebTransport ticket must be refused"
        );

        // Connect real WebTransport QUIC session with the issued ticket.
        let mut wt = TestDatagramClient::connect(dg_url, &dg_cert)
            .expect("connect WebTransport datagram session");

        // Wait until ProxyCore attaches the datagram session.
        let attach_deadline = Instant::now() + Duration::from_secs(3);
        while proxy.status().datagram_sessions < 1 {
            assert!(
                Instant::now() < attach_deadline,
                "timed out waiting for datagram session attachment"
            );
            thread::sleep(Duration::from_millis(10));
        }

        // Send a 0xB2 compact seat input over QUIC datagram -> verify shard receives SeatInput.
        let mut axes = BTreeMap::new();
        axes.insert("moveX".to_owned(), 750i16);
        axes.insert("moveZ".to_owned(), -250i16);
        let compact_in = encode_compact_seat_input(0, 7, 10, &axes);
        wt.send_raw(&compact_in);

        let forwarded = shard0_conn
            .recv_timeout(timeout)
            .unwrap()
            .expect("SeatInput from 0xB2 WebTransport datagram");
        assert_eq!(
            forwarded,
            MeshMessage::SeatInput(ForwardedInput {
                seat: 0,
                sequence: 7,
                tick: 10,
                payload: json!({"moveX": 0.75, "moveZ": -0.25}),
            })
        );

        // Emit tick 1 SlabFrame -> initial baseline 0xB1 MUST arrive on reliable WebSocket.
        let hero_gid = GlobalNetId::new(0, 99);
        let hero_t1 = make_mesh_entity(hero_gid, "hero", ShardId(0), 1, [12.0, 0.0, 10.0], 1);
        shard0_conn
            .send(&MeshMessage::SlabFrame(SlabFrame {
                shard: ShardId(0),
                tick: 1,
                topology_version: 1,
                digest: "wt-t1".into(),
                entities: vec![hero_t1],
                removed: vec![],
                events: vec![],
            }))
            .unwrap();

        let baseline_ws = ws.recv_frame();
        assert_eq!(baseline_ws.opcode, Opcode::Binary);
        let baseline_dec = decode_delta(&baseline_ws.payload).expect("decode baseline 0xB1");
        assert_ne!(baseline_dec.flags & FLAG_BASELINE, 0);
        assert_eq!(baseline_dec.to_tick, 1);
        assert_eq!(baseline_dec.entities.len(), 1);
        let hero_wire_id = baseline_dec.entities[0].net_id;

        // Emit tick 2 SlabFrame -> incremental 0xB1 delta takes the WebTransport QUIC datagram fast path!
        let hero_t2 = make_mesh_entity(hero_gid, "hero", ShardId(0), 1, [18.0, 0.0, 10.0], 2);
        shard0_conn
            .send(&MeshMessage::SlabFrame(SlabFrame {
                shard: ShardId(0),
                tick: 2,
                topology_version: 1,
                digest: "wt-t2".into(),
                entities: vec![hero_t2],
                removed: vec![],
                events: vec![],
            }))
            .unwrap();

        let dg_bytes = wt
            .recv_raw(Duration::from_secs(3))
            .expect("expected 0xB1 binary delta over WebTransport datagram");
        assert_eq!(dg_bytes.first(), Some(&0xB1));
        let dg_dec = decode_delta(&dg_bytes).expect("decode datagram 0xB1 delta");
        assert_eq!(dg_dec.flags & FLAG_BASELINE, 0);
        assert_eq!(dg_dec.to_tick, 2);
        assert_eq!(dg_dec.entities.len(), 1);
        assert_eq!(dg_dec.entities[0].net_id, hero_wire_id);

        // The client can read a frame before the proxy has counted it.
        let counted_deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let st = proxy.status();
            if st.datagram_sessions == 1
                && st.datagram_frames_sent >= 1
                && st.datagram_frames_received >= 1
                && st.binary_frames_sent >= 2
                && st.inputs_forwarded >= 1
            {
                break;
            }
            assert!(Instant::now() < counted_deadline, "proxy status never settled: {st:?}");
            thread::sleep(Duration::from_millis(10));
        }

        drop(wt);
        proxy.shutdown();
    }
}
