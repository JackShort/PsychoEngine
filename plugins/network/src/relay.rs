//! Standalone zero-trust WebSocket + HTTP room relay (`pe relay`).
//! Holds no game state, sessions, or authoring authority: it only forwards
//! bounded opaque frames between an outbound-connected host and up to 254 peers
//! per room, plus proxies read-only sealed game files when requested over HTTP.
use super::*;
use rfc6455::{
    FrameParser, HttpRequest, Opcode, admit, random_bytes, read_http_request, write_close,
    write_frame, write_http_response, write_ws_upgrade,
};
use std::{
    collections::HashMap,
    io::{BufReader, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering},
        mpsc::{self, SyncSender},
    },
    time::{Duration, Instant},
};

const MAX_PEERS_PER_ROOM: usize = crate::config::MAX_SEATS;
/// Live connections allowed beyond one host and a full set of peers per room:
/// handshakes in progress and short HTTP requests.
const TRANSIENT_CONNECTIONS: usize = 256;
const MAX_PEER_FRAME: usize = 65536;
const MAX_HOST_FRAME: usize = 32 * 1024 * 1024;
/// Bounded outbound queue toward the host; sized above `MAX_PEERS_PER_ROOM` so
/// a full-room burst does not drop peers.
const HOST_OUTBOUND_CAP: usize = 512;
const PEER_OUTBOUND_CAP: usize = 48;
const HTTP_TIMEOUT: Duration = Duration::from_secs(25);
const WS_READ_TIMEOUT: Duration = Duration::from_secs(60);
const WS_WRITE_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone)]
enum RelayOut {
    Text(String),
    Binary(Vec<u8>),
    Pong(Vec<u8>),
    Close(u16),
}

struct HttpWaiterReply {
    status: u16,
    mime: String,
    body: Vec<u8>,
}

struct RelayRoom {
    host_tx: SyncSender<RelayOut>,
    expires: Instant,
    lobby: bool,
    spectators: bool,
    next_cid: AtomicU32,
    next_http_id: AtomicU32,
    peers: Mutex<HashMap<u32, SyncSender<RelayOut>>>,
    http_waiters: Mutex<HashMap<u32, SyncSender<HttpWaiterReply>>>,
}

impl RelayRoom {
    fn close_all(&self) {
        for (_, tx) in self.peers.lock().unwrap().drain() {
            let _ = tx.try_send(RelayOut::Close(1001));
        }
        self.http_waiters.lock().unwrap().clear();
    }
}

pub struct RelayConfig {
    pub bind: String,
    pub public_url: Option<String>,
    pub token: Option<String>,
    pub max_rooms: usize,
    pub max_ttl: u32,
    pub ttl_seconds: Option<u64>,
    pub allow_origins: Vec<String>,
}

impl Default for RelayConfig {
    fn default() -> Self {
        Self {
            bind: "0.0.0.0:7777".into(),
            public_url: None,
            token: None,
            max_rooms: 64,
            max_ttl: 3600,
            ttl_seconds: None,
            allow_origins: Vec::new(),
        }
    }
}

struct RelayState {
    base_http: String,
    base_ws: String,
    token: Option<String>,
    max_rooms: usize,
    max_ttl: u32,
    allow_origins: Vec<String>,
    stop: AtomicBool,
    rooms: Mutex<HashMap<String, Arc<RelayRoom>>>,
}

impl RelayState {
    fn prune_expired(&self) {
        let now = Instant::now();
        let mut guard = self.rooms.lock().unwrap();
        let expired: Vec<String> = guard
            .iter()
            .filter(|(_, r)| r.expires <= now)
            .map(|(k, _)| k.clone())
            .collect();
        for id in expired {
            if let Some(room) = guard.remove(&id) {
                room.close_all();
                let _ = room.host_tx.try_send(RelayOut::Close(1000));
            }
        }
    }
    fn get_room(&self, id: &str) -> Option<Arc<RelayRoom>> {
        let now = Instant::now();
        let guard = self.rooms.lock().unwrap();
        guard.get(id).filter(|r| r.expires > now).cloned()
    }
    fn token_matches(&self, candidate: Option<&str>) -> bool {
        let Some(expected) = &self.token else {
            return true;
        };
        let Some(got) = candidate else {
            return false;
        };
        if expected.len() != got.len() {
            return false;
        }
        let mut diff = 0u8;
        for (a, b) in expected.bytes().zip(got.bytes()) {
            diff |= a ^ b;
        }
        diff == 0
    }
    fn allowed_origin(&self, req: &HttpRequest) -> Option<String> {
        let origin = req.header("origin")?;
        if let Some(host) = req.header("host")
            && (origin == format!("http://{host}") || origin == format!("https://{host}"))
        {
            return Some(origin.to_owned());
        }
        if ws::is_loopback_origin(origin) {
            return Some(origin.to_owned());
        }
        if self.allow_origins.iter().any(|o| o == origin) {
            return Some(origin.to_owned());
        }
        None
    }
}

fn new_room_id() -> String {
    let bytes = random_bytes::<12>();
    let mut id = String::with_capacity(3 + 24);
    id.push_str("rm_");
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut id, "{b:02x}");
    }
    id
}

fn detect_ip() -> IpAddr {
    for target in ["100.100.100.100:80", "1.1.1.1:80", "192.168.1.1:80"] {
        if let Ok(sock) = UdpSocket::bind("0.0.0.0:0")
            && sock.connect(target).is_ok()
            && let Ok(local) = sock.local_addr()
            && !local.ip().is_loopback()
            && !local.ip().is_unspecified()
        {
            return local.ip();
        }
    }
    IpAddr::V4(Ipv4Addr::LOCALHOST)
}

fn format_host_port(ip: IpAddr, port: u16) -> String {
    match ip {
        IpAddr::V4(v4) => format!("{v4}:{port}"),
        IpAddr::V6(v6) => format!("[{v6}]:{port}"),
    }
}

fn security_headers<'a>(cors_origin: Option<&'a str>) -> Vec<(&'static str, &'a str)> {
    let mut headers = vec![
        ("Cache-Control", "no-store"),
        ("X-Content-Type-Options", "nosniff"),
        ("Referrer-Policy", "no-referrer"),
        (
            "Content-Security-Policy",
            "default-src 'self'; connect-src 'self' ws: wss:; script-src 'self' 'wasm-unsafe-eval'; img-src data:; frame-ancestors 'none'",
        ),
    ];
    if let Some(origin) = cors_origin {
        headers.push(("Access-Control-Allow-Origin", origin));
        headers.push(("Access-Control-Allow-Headers", "Authorization, Content-Type"));
        headers.push(("Access-Control-Allow-Methods", "GET, POST, OPTIONS"));
        headers.push(("Vary", "Origin"));
    } else {
        headers.push(("Cross-Origin-Resource-Policy", "same-origin"));
    }
    headers
}

fn spawn_writer(mut stream: TcpStream, rx: mpsc::Receiver<RelayOut>) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        while let Ok(msg) = rx.recv() {
            let res = match msg {
                RelayOut::Text(text) => write_frame(&mut stream, Opcode::Text, text.as_bytes(), false),
                RelayOut::Binary(data) => write_frame(&mut stream, Opcode::Binary, &data, false),
                RelayOut::Pong(data) => write_frame(&mut stream, Opcode::Pong, &data, false),
                RelayOut::Close(code) => {
                    write_close(&mut stream, code, false);
                    break;
                }
            };
            if res.is_err() {
                break;
            }
        }
        let _ = stream.shutdown(std::net::Shutdown::Both);
    })
}

fn handle_host_ws(mut stream: TcpStream, leftover: Vec<u8>, state: Arc<RelayState>) {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(WS_READ_TIMEOUT));
    let _ = stream.set_write_timeout(Some(WS_WRITE_TIMEOUT));

    let Ok(writer_stream) = stream.try_clone() else {
        return;
    };
    let (host_tx, host_rx) = mpsc::sync_channel::<RelayOut>(HOST_OUTBOUND_CAP);
    let writer_handle = spawn_writer(writer_stream, host_rx);

    let mut parser = FrameParser::new(MAX_HOST_FRAME, true);
    if !leftover.is_empty() {
        parser.push(&leftover);
    }

    let Ok(Some(first)) = parser.read_next(&mut stream) else {
        drop(host_tx);
        let _ = writer_handle.join();
        return;
    };
    if first.opcode != Opcode::Text {
        let _ = host_tx.try_send(RelayOut::Close(1002));
        drop(host_tx);
        let _ = writer_handle.join();
        return;
    }
    let Ok(open_msg) = serde_json::from_slice::<Value>(&first.payload) else {
        let _ = host_tx.try_send(RelayOut::Close(1002));
        drop(host_tx);
        let _ = writer_handle.join();
        return;
    };
    if open_msg.get("type").and_then(Value::as_str) != Some("host_open") {
        let _ = host_tx.try_send(RelayOut::Text(
            json!({"type":"host_error","message":"expected host_open"}).to_string(),
        ));
        let _ = host_tx.try_send(RelayOut::Close(1002));
        drop(host_tx);
        let _ = writer_handle.join();
        return;
    }
    if !state.token_matches(open_msg.get("token").and_then(Value::as_str)) {
        let _ = host_tx.try_send(RelayOut::Text(
            json!({"type":"host_error","message":"invalid relay token"}).to_string(),
        ));
        let _ = host_tx.try_send(RelayOut::Close(1008));
        drop(host_tx);
        let _ = writer_handle.join();
        return;
    }

    state.prune_expired();
    let req_ttl = open_msg
        .get("ttlSeconds")
        .and_then(Value::as_u64)
        .unwrap_or(120)
        .clamp(5, u64::from(state.max_ttl)) as u32;

    let lobby = open_msg.get("lobby").and_then(Value::as_bool).unwrap_or(false);
    let spectators = open_msg
        .get("spectators")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let room_id = new_room_id();
    let room = Arc::new(RelayRoom {
        host_tx: host_tx.clone(),
        expires: Instant::now() + Duration::from_secs(u64::from(req_ttl)),
        lobby,
        spectators,
        next_cid: AtomicU32::new(1),
        next_http_id: AtomicU32::new(1),
        peers: Mutex::new(HashMap::new()),
        http_waiters: Mutex::new(HashMap::new()),
    });
    {
        let mut guard = state.rooms.lock().unwrap();
        if guard.len() >= state.max_rooms {
            let _ = host_tx.try_send(RelayOut::Text(
                json!({"type":"host_error","message":"relay room limit reached"}).to_string(),
            ));
            let _ = host_tx.try_send(RelayOut::Close(1013));
            drop(host_tx);
            let _ = writer_handle.join();
            return;
        }
        guard.insert(room_id.clone(), Arc::clone(&room));
    }

    let url = format!("{}/r/{room_id}/", state.base_http);
    let ws_url = format!("{}/r/{room_id}/ws", state.base_ws);
    let ready = json!({
        "type": "host_ready",
        "room": room_id,
        "url": url,
        "wsUrl": ws_url,
        "ttlSeconds": req_ttl,
        "expiresAt": store::now() + i64::from(req_ttl)
    });
    if host_tx.try_send(RelayOut::Text(ready.to_string())).is_err() {
        state.rooms.lock().unwrap().remove(&room_id);
        drop(host_tx);
        let _ = writer_handle.join();
        return;
    }

    while !state.stop.load(Ordering::Relaxed) && Instant::now() < room.expires {
        match parser.read_next(&mut stream) {
            Ok(Some(frame)) => match frame.opcode {
                Opcode::Close => {
                    let _ = host_tx.try_send(RelayOut::Close(1000));
                    break;
                }
                Opcode::Ping => {
                    let _ = host_tx.try_send(RelayOut::Pong(frame.payload));
                }
                Opcode::Pong => {}
                Opcode::Text => {
                    let Ok(mut val) = serde_json::from_slice::<Value>(&frame.payload) else {
                        continue;
                    };
                    let kind = val.get("type").and_then(Value::as_str).unwrap_or("").to_owned();
                    match kind.as_str() {
                        "res" | "push" | "pong" => {
                            let Some(cid) = val
                                .get("cid")
                                .and_then(Value::as_u64)
                                .and_then(|v| u32::try_from(v).ok())
                            else {
                                continue;
                            };
                            if let Some(obj) = val.as_object_mut() {
                                obj.remove("cid");
                            }
                            let peer_tx = room.peers.lock().unwrap().get(&cid).cloned();
                            if let Some(ptx) = peer_tx {
                                let _ = ptx.try_send(RelayOut::Text(val.to_string()));
                            }
                        }
                        "ping" => {
                            let reply = json!({"type":"pong","t":val.get("t").cloned().unwrap_or(Value::Null)});
                            let _ = host_tx.try_send(RelayOut::Text(reply.to_string()));
                        }
                        _ => {}
                    }
                }
                Opcode::Binary => {
                    if frame.payload.len() < 5 {
                        continue;
                    }
                    let cid = u32::from_be_bytes([
                        frame.payload[0],
                        frame.payload[1],
                        frame.payload[2],
                        frame.payload[3],
                    ]);
                    let inner = &frame.payload[4..];
                    if cid == 0 {
                        if inner.len() < 8 {
                            continue;
                        }
                        if let Some((req_id, status, mime, body)) =
                            rfc6455::decode_binary_media(inner)
                            && let Some(waiter) = room.http_waiters.lock().unwrap().remove(&req_id)
                        {
                            let _ = waiter.try_send(HttpWaiterReply {
                                status,
                                mime: mime.to_owned(),
                                body: body.to_vec(),
                            });
                        }
                    } else {
                        let peer_tx = room.peers.lock().unwrap().get(&cid).cloned();
                        if let Some(ptx) = peer_tx {
                            let _ = ptx.try_send(RelayOut::Binary(inner.to_vec()));
                        }
                    }
                }
            },
            Ok(None) | Err(_) => break,
        }
    }

    state.rooms.lock().unwrap().remove(&room_id);
    room.close_all();
    drop(host_tx);
    let _ = writer_handle.join();
}

fn handle_peer_ws(
    mut stream: TcpStream,
    leftover: Vec<u8>,
    room: Arc<RelayRoom>,
    state: Arc<RelayState>,
) {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(WS_READ_TIMEOUT));
    let _ = stream.set_write_timeout(Some(WS_WRITE_TIMEOUT));

    let Ok(writer_stream) = stream.try_clone() else {
        return;
    };
    let (peer_tx, peer_rx) = mpsc::sync_channel::<RelayOut>(PEER_OUTBOUND_CAP);
    let cid = room.next_cid.fetch_add(1, Ordering::Relaxed);
    {
        let mut peers = room.peers.lock().unwrap();
        if peers.len() >= MAX_PEERS_PER_ROOM {
            let mut s = writer_stream;
            write_close(&mut s, 1013, false);
            return;
        }
        peers.insert(cid, peer_tx.clone());
    }
    let writer_handle = spawn_writer(writer_stream, peer_rx);

    let mut parser = FrameParser::new(MAX_PEER_FRAME, true);
    if !leftover.is_empty() {
        parser.push(&leftover);
    }

    while !state.stop.load(Ordering::Relaxed) && Instant::now() < room.expires {
        match parser.read_next(&mut stream) {
            Ok(Some(frame)) => match frame.opcode {
                Opcode::Close => {
                    let _ = peer_tx.try_send(RelayOut::Close(1000));
                    break;
                }
                Opcode::Ping => {
                    let _ = peer_tx.try_send(RelayOut::Pong(frame.payload));
                }
                Opcode::Pong => {}
                Opcode::Binary => {
                    let _ = peer_tx.try_send(RelayOut::Close(1003));
                    break;
                }
                Opcode::Text => {
                    let Ok(mut val) = serde_json::from_slice::<Value>(&frame.payload) else {
                        continue;
                    };
                    let kind = val.get("type").and_then(Value::as_str).unwrap_or("");
                    if !matches!(kind, "req" | "media" | "ping") {
                        continue;
                    }
                    if let Some(obj) = val.as_object_mut() {
                        obj.insert("cid".into(), json!(cid));
                    }
                    if room.host_tx.try_send(RelayOut::Text(val.to_string())).is_err() {
                        let _ = peer_tx.try_send(RelayOut::Close(1011));
                        break;
                    }
                }
            },
            Ok(None) | Err(_) => break,
        }
    }

    room.peers.lock().unwrap().remove(&cid);
    let _ = room.host_tx.try_send(RelayOut::Text(
        json!({"type":"peer_closed","cid":cid}).to_string(),
    ));
    drop(peer_tx);
    let _ = writer_handle.join();
}

fn handle_http_or_ws(stream: TcpStream, state: Arc<RelayState>) {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(HTTP_TIMEOUT));
    let _ = stream.set_write_timeout(Some(HTTP_TIMEOUT));
    let mut reader = BufReader::new(stream);
    let Ok(Some(req)) = read_http_request(&mut reader) else {
        return;
    };
    let path = req.path_only().to_owned();
    let cors = state.allowed_origin(&req);

    if req.method == "OPTIONS" {
        let mut s = reader.into_inner();
        let status = if cors.is_some() { 204 } else { 403 };
        let _ = write_http_response(&mut s, status, "text/plain", &security_headers(cors.as_deref()), b"");
        return;
    }

    if req.method == "GET" && path == "/health" {
        state.prune_expired();
        let count = state.rooms.lock().unwrap().len();
        let body = json!({"ok":true,"rooms":count}).to_string();
        let mut s = reader.into_inner();
        let _ = write_http_response(&mut s, 200, "application/json", &security_headers(cors.as_deref()), body.as_bytes());
        return;
    }

    if path == "/host" && req.is_websocket_upgrade() {
        let key = req.header("sec-websocket-key").unwrap_or("").to_owned();
        let leftover = reader.buffer().to_vec();
        let mut s = reader.into_inner();
        if write_ws_upgrade(&mut s, &key).is_ok() {
            handle_host_ws(s, leftover, state);
        }
        return;
    }

    if let Some(rest) = path.strip_prefix("/r/")
        && let Some((room_id, rel)) = rest.split_once('/')
        && let Some(room) = state.get_room(room_id)
    {
        if rel == "ws" && req.is_websocket_upgrade() {
            if req.header("origin").is_some() && cors.is_none() {
                let mut s = reader.into_inner();
                let _ = write_http_response(&mut s, 403, "text/plain", &security_headers(None), b"origin rejected");
                return;
            }
            let key = req.header("sec-websocket-key").unwrap_or("").to_owned();
            let leftover = reader.buffer().to_vec();
            let mut s = reader.into_inner();
            if write_ws_upgrade(&mut s, &key).is_ok() {
                handle_peer_ws(s, leftover, room, state);
            }
            return;
        }
        let mut s = reader.into_inner();
        let headers = security_headers(cors.as_deref());
        if req.method == "GET" && rel == "transport.json" {
            let body = json!({
                "transport": "ws",
                "wsPath": "./ws",
                "wsUrl": format!("{}/r/{room_id}/ws", state.base_ws),
                "push": true,
                "relayed": true,
                "lobby": room.lobby,
                "spectators": room.spectators
            })
            .to_string();
            let _ = write_http_response(&mut s, 200, "application/json", &headers, body.as_bytes());
            return;
        }
        if req.method == "GET" {
            let req_id = room.next_http_id.fetch_add(1, Ordering::Relaxed);
            let (tx, rx) = mpsc::sync_channel::<HttpWaiterReply>(1);
            room.http_waiters.lock().unwrap().insert(req_id, tx);
            let invitation = req
                .header("authorization")
                .and_then(|x| x.strip_prefix("Bearer "))
                .map(str::to_owned);
            let msg = json!({
                "type": "http_get",
                "id": req_id,
                "invitation": invitation,
                "path": rel
            });
            if room.host_tx.try_send(RelayOut::Text(msg.to_string())).is_err() {
                room.http_waiters.lock().unwrap().remove(&req_id);
                let _ = write_http_response(&mut s, 502, "application/json", &headers, b"{\"message\":\"Room host disconnected.\"}");
                return;
            }
            match rx.recv_timeout(HTTP_TIMEOUT) {
                Ok(reply) => {
                    let _ = write_http_response(&mut s, reply.status, &reply.mime, &headers, &reply.body);
                }
                Err(_) => {
                    room.http_waiters.lock().unwrap().remove(&req_id);
                    let _ = write_http_response(&mut s, 504, "application/json", &headers, b"{\"message\":\"Room host timed out.\"}");
                }
            }
            return;
        }
        let _ = write_http_response(
            &mut s,
            405,
            "application/json",
            &headers,
            b"{\"message\":\"Unsupported relay method.\"}",
        );
        return;
    }

    let mut s = reader.into_inner();
    let _ = write_http_response(
        &mut s,
        404,
        "application/json",
        &security_headers(None),
        b"{\"message\":\"Unknown relay room or endpoint.\"}",
    );
}

pub struct RelayHandle {
    pub info: Value,
    addr: SocketAddr,
    state: Arc<RelayState>,
}

impl RelayHandle {
    pub fn stop(&self) {
        self.state.stop.store(true, Ordering::SeqCst);
        let rooms: Vec<Arc<RelayRoom>> = self
            .state
            .rooms
            .lock()
            .unwrap()
            .drain()
            .map(|(_, r)| r)
            .collect();
        for room in rooms {
            room.close_all();
            let _ = room.host_tx.try_send(RelayOut::Close(1001));
        }
        let wake_ip = if self.addr.ip().is_unspecified() {
            IpAddr::V4(Ipv4Addr::LOCALHOST)
        } else {
            self.addr.ip()
        };
        let _ = TcpStream::connect_timeout(
            &SocketAddr::new(wake_ip, self.addr.port()),
            Duration::from_millis(100),
        );
    }
}

impl Drop for RelayHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn start_relay(cfg: RelayConfig) -> Result<RelayHandle> {
    let bind_addr: SocketAddr = cfg
        .bind
        .parse()
        .with_context(|| format!("invalid relay bind address {:?}", cfg.bind))?;
    ensure!(
        (1..=256).contains(&cfg.max_rooms),
        "maxRooms must be between 1 and 256"
    );
    ensure!(
        (5..=86400).contains(&cfg.max_ttl),
        "maxTtl must be between 5 and 86400 seconds"
    );
    let listener = TcpListener::bind(bind_addr)
        .with_context(|| format!("cannot bind relay on {bind_addr}"))?;
    let actual = listener.local_addr()?;

    let (base_http, base_ws) = if let Some(pub_raw) = &cfg.public_url {
        let trimmed = pub_raw.trim().trim_end_matches('/');
        if let Some(rest) = trimmed.strip_prefix("https://") {
            (trimmed.to_owned(), format!("wss://{rest}"))
        } else if let Some(rest) = trimmed.strip_prefix("http://") {
            (trimmed.to_owned(), format!("ws://{rest}"))
        } else {
            bail!("--public-url must start with http:// or https://");
        }
    } else {
        let adv_ip = if actual.ip().is_unspecified() {
            detect_ip()
        } else {
            actual.ip()
        };
        let hp = format_host_port(adv_ip, actual.port());
        (format!("http://{hp}"), format!("ws://{hp}"))
    };

    let state = Arc::new(RelayState {
        base_http: base_http.clone(),
        base_ws: base_ws.clone(),
        token: cfg.token.clone(),
        max_rooms: cfg.max_rooms,
        max_ttl: cfg.max_ttl,
        allow_origins: cfg.allow_origins.clone(),
        stop: AtomicBool::new(false),
        rooms: Mutex::new(HashMap::new()),
    });

    let max_connections = cfg.max_rooms * (MAX_PEERS_PER_ROOM + 1) + TRANSIENT_CONNECTIONS;
    let info = json!({
        "ready": true,
        "bind": actual.to_string(),
        "url": base_http,
        "wsUrl": format!("{base_ws}/host"),
        "maxRooms": cfg.max_rooms,
        "maxPeersPerRoom": MAX_PEERS_PER_ROOM,
        "maxConnections": max_connections,
        "maxTtl": cfg.max_ttl,
        "tokenRequired": cfg.token.is_some()
    });

    let accept_state = Arc::clone(&state);
    std::thread::spawn(move || {
        let live = Arc::new(AtomicUsize::new(0));
        for stream in listener.incoming().flatten() {
            if accept_state.stop.load(Ordering::Relaxed) {
                break;
            }
            let Some((stream, slot)) = admit(stream, &live, max_connections) else {
                continue;
            };
            let st = Arc::clone(&accept_state);
            std::thread::spawn(move || {
                let _slot = slot;
                handle_http_or_ws(stream, st)
            });
        }
    });

    Ok(RelayHandle {
        info,
        addr: actual,
        state,
    })
}

/// CLI entrypoint for `pe relay [...]`.
pub fn run_relay_cli(args: &[String]) -> Result<()> {
    let mut cfg = RelayConfig {
        token: std::env::var("PSYCHOENGINE_RELAY_TOKEN")
            .ok()
            .filter(|s| !s.is_empty()),
        ..RelayConfig::default()
    };
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        let next = |idx: &mut usize, name: &str| -> Result<String> {
            *idx += 1;
            args.get(*idx)
                .cloned()
                .with_context(|| format!("missing value for {name}"))
        };
        match arg {
            "-h" | "--help" => {
                println!(
                    "Usage: pe relay [--bind 0.0.0.0:7777] [--public-url URL] [--token SECRET] [--max-rooms 64] [--max-ttl 3600] [--ttl-seconds N] [--allow-origin ORIGIN]"
                );
                return Ok(());
            }
            "--bind" => cfg.bind = next(&mut i, "--bind")?,
            "--public-url" => cfg.public_url = Some(next(&mut i, "--public-url")?),
            "--token" => cfg.token = Some(next(&mut i, "--token")?),
            "--max-rooms" => {
                cfg.max_rooms = next(&mut i, "--max-rooms")?
                    .parse()
                    .context("invalid --max-rooms")?
            }
            "--max-ttl" => {
                cfg.max_ttl = next(&mut i, "--max-ttl")?
                    .parse()
                    .context("invalid --max-ttl")?
            }
            "--ttl-seconds" => {
                cfg.ttl_seconds = Some(
                    next(&mut i, "--ttl-seconds")?
                        .parse()
                        .context("invalid --ttl-seconds")?,
                )
            }
            "--allow-origin" => cfg.allow_origins.push(next(&mut i, "--allow-origin")?),
            _ => bail!("unknown relay option {arg}"),
        }
        i += 1;
    }
    let ttl = cfg.ttl_seconds;
    let handle = start_relay(cfg)?;
    println!("{}", handle.info);
    std::io::stdout().flush()?;
    if let Some(secs) = ttl {
        std::thread::sleep(Duration::from_secs(secs));
        handle.stop();
    } else {
        loop {
            std::thread::sleep(Duration::from_secs(1));
            handle.state.prune_expired();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relay_peer_limit_matches_max_seats() {
        assert_eq!(MAX_PEERS_PER_ROOM, crate::config::MAX_SEATS);
        assert_eq!(MAX_PEERS_PER_ROOM, 254);
        assert!(HOST_OUTBOUND_CAP >= MAX_PEERS_PER_ROOM);
        let relay = start_relay(RelayConfig {
            bind: "127.0.0.1:0".into(),
            max_rooms: 2,
            max_ttl: 60,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(relay.info["maxPeersPerRoom"], 254);
        assert_eq!(
            relay.info["maxConnections"],
            2 * (254 + 1) + TRANSIENT_CONNECTIONS
        );
        relay.stop();
    }
}
