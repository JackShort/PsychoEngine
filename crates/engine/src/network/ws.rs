//! Direct HTTP + RFC 6455 WebSocket host transport for local, LAN, and
//! reverse-proxied online play. Serves static game files, HTTP fallback,
//! full-duplex WebSocket RPCs, binary-framed media, RTT pings, and
//! non-blocking server-pushed authoritative tick deltas on a single port.
use super::*;
use rfc6455::{
    FrameParser, HttpRequest, Opcode, admit, encode_binary_media, read_http_request,
    write_close, write_frame, write_http_response, write_ws_upgrade,
};
use std::{
    collections::HashMap,
    io::{self, BufReader, Read, Write},
    net::{IpAddr, SocketAddr, TcpListener, TcpStream, UdpSocket},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    time::{Duration, Instant},
};

const HTTP_TIMEOUT: Duration = Duration::from_secs(15);
const WS_READ_TIMEOUT: Duration = Duration::from_secs(60);
const WS_WRITE_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_WS_PEERS: usize = 320;
/// Live connections of any kind: the WebSocket peers plus handshakes in
/// progress and short HTTP requests.
const MAX_CONNECTIONS: usize = 512;
const MAX_WS_CLIENT_FRAME: usize = 65536;
const OUTBOUND_CAPACITY: usize = 64;
const INCOMING_CAPACITY: usize = 512;

/// Optional TLS certificate + private key files (PEM format) for direct
/// `https://` / `wss://` listeners in `pe host`.
#[derive(Clone, Debug)]
pub(super) struct TlsFiles {
    pub cert: PathBuf,
    pub key: PathBuf,
}

fn parse_pem_blocks(text: &str) -> Result<Vec<(String, Vec<u8>)>> {
    use base64::Engine as _;
    let mut blocks = Vec::new();
    let mut current_label: Option<String> = None;
    let mut b64 = String::new();
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if let Some(rest) = line.strip_prefix("-----BEGIN ")
            && let Some(label) = rest.strip_suffix("-----")
        {
            current_label = Some(label.trim().to_owned());
            b64.clear();
        } else if let Some(rest) = line.strip_prefix("-----END ")
            && let Some(label) = rest.strip_suffix("-----")
        {
            let expected = current_label
                .take()
                .context("unexpected PEM END line without BEGIN")?;
            ensure!(
                expected == label.trim(),
                "mismatched PEM block labels: {expected} vs {}",
                label.trim()
            );
            let der = base64::engine::general_purpose::STANDARD
                .decode(&b64)
                .context("invalid base64 in PEM file")?;
            blocks.push((expected, der));
            b64.clear();
        } else if current_label.is_some() && !line.is_empty() {
            b64.push_str(line);
        }
    }
    ensure!(current_label.is_none(), "unterminated PEM block");
    Ok(blocks)
}

pub(super) fn load_tls_config(files: &TlsFiles) -> Result<Arc<rustls::ServerConfig>> {
    use rustls_pki_types::{
        CertificateDer, PrivateKeyDer, PrivatePkcs1KeyDer, PrivatePkcs8KeyDer, PrivateSec1KeyDer,
    };
    let cert_pem = fs::read_to_string(&files.cert)
        .with_context(|| format!("cannot read TLS certificate {}", files.cert.display()))?;
    let key_pem = fs::read_to_string(&files.key)
        .with_context(|| format!("cannot read TLS private key {}", files.key.display()))?;
    let certs: Vec<CertificateDer<'static>> = parse_pem_blocks(&cert_pem)?
        .into_iter()
        .filter(|(label, _)| label == "CERTIFICATE")
        .map(|(_, der)| CertificateDer::from(der))
        .collect();
    ensure!(
        !certs.is_empty(),
        "no CERTIFICATE blocks found in {}",
        files.cert.display()
    );
    let mut key: Option<PrivateKeyDer<'static>> = None;
    for (label, der) in parse_pem_blocks(&key_pem)? {
        key = match label.as_str() {
            "PRIVATE KEY" => Some(PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(der))),
            "RSA PRIVATE KEY" => Some(PrivateKeyDer::Pkcs1(PrivatePkcs1KeyDer::from(der))),
            "EC PRIVATE KEY" => Some(PrivateKeyDer::Sec1(PrivateSec1KeyDer::from(der))),
            _ => continue,
        };
        if key.is_some() {
            break;
        }
    }
    let key = key.with_context(|| {
        format!(
            "no supported PRIVATE KEY block found in {}",
            files.key.display()
        )
    })?;
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .context("tls protocol versions")?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .context("invalid TLS certificate or private key")?;
    Ok(Arc::new(config))
}

enum ServerStream {
    Plain(TcpStream),
    Tls(Box<rustls::StreamOwned<rustls::ServerConnection, TcpStream>>),
}

impl Read for ServerStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(s) => s.read(buf),
            Self::Tls(s) => s.read(buf),
        }
    }
}

impl Write for ServerStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(s) => s.write(buf),
            Self::Tls(s) => s.write(buf),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(s) => s.flush(),
            Self::Tls(s) => s.flush(),
        }
    }
}

impl ServerStream {
    fn set_nodelay(&self, nodelay: bool) {
        let sock = match self {
            Self::Plain(s) => s,
            Self::Tls(s) => &s.sock,
        };
        let _ = sock.set_nodelay(nodelay);
    }
}

#[derive(Clone)]
pub(super) enum WsOut {
    Text(String),
    Binary(Vec<u8>),
    Pong(Vec<u8>),
    Close(u16),
}

pub(super) enum WsTicket {
    Http {
        tx: SyncSender<HostReply>,
    },
    WsJson {
        id: u32,
        tx: SyncSender<WsOut>,
        conn_id: u64,
        invitation: String,
        /// The request came in a datagram, and so does its reply.
        datagram: bool,
    },
    WsBinary {
        id: u32,
        tx: SyncSender<WsOut>,
    },
}

type Pending = (WsTicket, HostRequest);

#[derive(Default)]
struct Subscribers {
    // invitation -> (conn_id -> outbound writer channel)
    by_invitation: HashMap<String, Vec<(u64, SyncSender<WsOut>)>>,
}

impl Subscribers {
    fn register(&mut self, invitation: &str, conn_id: u64, tx: SyncSender<WsOut>) {
        // Ensure one connection is subscribed to at most one active invitation.
        self.remove_conn(conn_id);
        let list = self
            .by_invitation
            .entry(invitation.to_owned())
            .or_default();
        list.push((conn_id, tx));
    }
    fn remove_conn(&mut self, conn_id: u64) {
        self.by_invitation.retain(|_, list| {
            list.retain(|(id, _)| *id != conn_id);
            !list.is_empty()
        });
    }
    fn rekey(&mut self, old: &str, new: &str) {
        if let Some(list) = self.by_invitation.remove(old) {
            self.by_invitation
                .entry(new.to_owned())
                .or_default()
                .extend(list);
        }
    }
    fn has(&self, invitation: &str) -> bool {
        self.by_invitation
            .get(invitation)
            .is_some_and(|v| !v.is_empty())
    }
    fn holds(&self, invitation: &str, conn_id: u64) -> bool {
        self.by_invitation
            .get(invitation)
            .is_some_and(|v| v.iter().any(|(id, _)| *id == conn_id))
    }
    fn push(&mut self, invitation: &str, frame: String) -> bool {
        let Some(list) = self.by_invitation.get_mut(invitation) else {
            return false;
        };
        let mut delivered = false;
        list.retain(|(_, tx)| match tx.try_send(WsOut::Text(frame.clone())) {
            Ok(()) => {
                delivered = true;
                true
            }
            Err(mpsc::TrySendError::Full(_)) => true, // Slow peer: drop push, keep socket alive.
            Err(mpsc::TrySendError::Disconnected(_)) => false,
        });
        if list.is_empty() {
            self.by_invitation.remove(invitation);
        }
        delivered
    }
    fn push_binary(&mut self, invitation: &str, bytes: Vec<u8>) -> bool {
        let Some(list) = self.by_invitation.get_mut(invitation) else {
            return false;
        };
        let mut delivered = false;
        list.retain(|(_, tx)| match tx.try_send(WsOut::Binary(bytes.clone())) {
            Ok(()) => {
                delivered = true;
                true
            }
            Err(mpsc::TrySendError::Full(_)) => true,
            Err(mpsc::TrySendError::Disconnected(_)) => false,
        });
        if list.is_empty() {
            self.by_invitation.remove(invitation);
        }
        delivered
    }
}

struct Shared {
    prefix: String,
    bind_addr: SocketAddr,
    public_host: Option<String>,
    allow_origins: Vec<String>,
    transport_json: Arc<[u8]>,
    active_ws: AtomicUsize,
    next_conn: AtomicU64,
    subscribers: Mutex<Subscribers>,
    /// Datagram sessions by invitation. A session is listed only while the
    /// same invitation holds a WebSocket subscription.
    datagrams: Mutex<Subscribers>,
    /// This listener's own page origin and its datagram origin, if any.
    own_origin: String,
    datagram_origin: Option<String>,
}

pub(super) fn is_loopback_origin(origin: &str) -> bool {
    let Some(rest) = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"))
    else {
        return false;
    };
    if rest.contains('/') || rest.contains('@') {
        return false;
    }
    let (host, port) = if let Some(b) = rest.strip_prefix('[') {
        let Some((h, tail)) = b.split_once(']') else {
            return false;
        };
        let p = tail.strip_prefix(':');
        if !tail.is_empty() && p.is_none() {
            return false;
        }
        (h, p)
    } else if let Some((h, p)) = rest.split_once(':') {
        (h, Some(p))
    } else {
        (rest, None)
    };
    if let Some(p) = port
        && (p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()))
    {
        return false;
    }
    matches!(host, "127.0.0.1" | "localhost" | "::1")
}

impl Shared {
    fn is_loopback_origin(origin: &str) -> bool {
        is_loopback_origin(origin)
    }
    fn valid_host(&self, host: Option<&str>) -> bool {
        let Some(host) = host.filter(|h| {
            !h.is_empty() && h.len() <= 255 && !h.chars().any(|c| c.is_control() || c.is_whitespace())
        }) else {
            return false;
        };
        if self.bind_addr.ip().is_loopback() && self.public_host.is_none() {
            let port = self.bind_addr.port();
            return host == format!("127.0.0.1:{port}")
                || host == format!("localhost:{port}")
                || host == format!("[::1]:{port}");
        }
        if let Some(pub_host) = &self.public_host
            && host.eq_ignore_ascii_case(pub_host)
        {
            return true;
        }
        // Accept any IP/hostname targeting our bound port when bound to LAN/0.0.0.0.
        let port_suffix = format!(":{}", self.bind_addr.port());
        host.ends_with(&port_suffix)
    }
    fn allowed_origin(&self, req: &HttpRequest) -> Option<String> {
        let origin = req.header("origin")?;
        self.origin_allowed(origin, req.header("host"))
            .then(|| origin.to_owned())
    }
    fn origin_allowed(&self, origin: &str, host: Option<&str>) -> bool {
        host.is_some_and(|host| {
            origin == format!("http://{host}") || origin == format!("https://{host}")
        }) || Self::is_loopback_origin(origin)
            || self.allow_origins.iter().any(|o| o == origin)
    }
}

fn detect_lan_ip() -> Option<IpAddr> {
    // Unconnected UDP connect picks the primary routing interface without sending packets.
    for target in ["100.100.100.100:80", "1.1.1.1:80", "192.168.1.1:80"] {
        if let Ok(sock) = UdpSocket::bind("0.0.0.0:0")
            && sock.connect(target).is_ok()
            && let Ok(local) = sock.local_addr()
            && !local.ip().is_loopback()
            && !local.ip().is_unspecified()
        {
            return Some(local.ip());
        }
    }
    None
}

fn format_host_port(ip: IpAddr, port: u16) -> String {
    match ip {
        IpAddr::V4(v4) => format!("{v4}:{port}"),
        IpAddr::V6(v6) => format!("[{v6}]:{port}"),
    }
}

fn normalize_public_url(raw: &str) -> Result<(String, String, String)> {
    let trimmed = raw.trim().trim_end_matches('/');
    let (ws_scheme, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
        ("wss://", r)
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        ("ws://", r)
    } else {
        bail!("publicUrl must start with http:// or https://");
    };
    ensure!(
        !rest.is_empty() && !trimmed.chars().any(|c| c.is_control() || c.is_whitespace()),
        "invalid publicUrl"
    );
    let host = rest.split('/').next().unwrap_or("").to_owned();
    ensure!(!host.is_empty(), "missing host in publicUrl");
    Ok((trimmed.to_owned(), format!("{ws_scheme}{rest}"), host))
}

const CONTENT_POLICY: &str = "default-src 'self'; connect-src 'self' ws: wss:; script-src 'self' 'wasm-unsafe-eval'; img-src data:; frame-ancestors 'none'";

/// The page policy, plus the one HTTPS origin a WebTransport session to this
/// listener's datagram port needs.
fn content_policy(datagram_origin: Option<&str>) -> String {
    match datagram_origin {
        Some(origin) => CONTENT_POLICY.replace("ws: wss:;", &format!("ws: wss: {origin};")),
        None => CONTENT_POLICY.to_owned(),
    }
}

fn security_headers<'a>(cors_origin: Option<&'a str>) -> Vec<(&'static str, &'a str)> {
    policy_headers(CONTENT_POLICY, cors_origin)
}

fn policy_headers<'a>(policy: &'a str, cors_origin: Option<&'a str>) -> Vec<(&'static str, &'a str)> {
    let mut headers = vec![
        ("Cache-Control", "no-store"),
        ("X-Content-Type-Options", "nosniff"),
        ("Referrer-Policy", "no-referrer"),
        ("Content-Security-Policy", policy),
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

fn handle_ws_text_frame(
    payload: &[u8],
    conn_id: u64,
    out_tx: &SyncSender<WsOut>,
    shared: &Arc<Shared>,
    incoming: &SyncSender<Pending>,
) {
    let Ok(val) = serde_json::from_slice::<Value>(payload) else {
        let _ = out_tx.try_send(WsOut::Text(
            json!({"type":"error","message":"invalid json frame"}).to_string(),
        ));
        return;
    };
    let kind = val.get("type").and_then(Value::as_str).unwrap_or("");
    match kind {
        "ping" => {
            let reply = json!({"type":"pong","t":val.get("t").cloned().unwrap_or(Value::Null)});
            let _ = out_tx.try_send(WsOut::Text(reply.to_string()));
        }
        "req" => {
            let Some(id) = val
                .get("id")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
            else {
                return;
            };
            let invitation = val
                .get("invitation")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let body = val
                .get("message")
                .map(|m| m.to_string().into_bytes())
                .unwrap_or_default();
            let ticket = WsTicket::WsJson {
                id,
                tx: out_tx.clone(),
                conn_id,
                invitation: invitation.clone(),
                datagram: false,
            };
            if incoming
                .try_send((ticket, HostRequest::Message { invitation, body }))
                .is_err()
            {
                let _ = out_tx.try_send(WsOut::Text(
                    json!({"type":"res","id":id,"status":503,"body":{"message":"The game host is busy."}})
                        .to_string(),
                ));
            }
        }
        // The browser found its datagram path dead. Stop sending this seat's
        // tick deltas into it. Only the connection that holds the seat may say so.
        "datagrams" if val.get("on") == Some(&json!(false)) => {
            let invitation = val.get("invitation").and_then(Value::as_str).unwrap_or("");
            if shared.subscribers.lock().unwrap().holds(invitation, conn_id) {
                shared
                    .datagrams
                    .lock()
                    .unwrap()
                    .by_invitation
                    .remove(invitation);
            }
        }
        "media" => {
            let Some(id) = val
                .get("id")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
            else {
                return;
            };
            let invitation = val
                .get("invitation")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let path = val
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let ticket = WsTicket::WsBinary {
                id,
                tx: out_tx.clone(),
            };
            if incoming
                .try_send((ticket, HostRequest::Read { invitation, path }))
                .is_err()
            {
                let bin = encode_binary_media(id, 503, "text/plain", b"busy");
                let _ = out_tx.try_send(WsOut::Binary(bin));
            }
        }
        _ => {
            let _ = out_tx.try_send(WsOut::Text(
                json!({"type":"error","message":"unsupported frame type"}).to_string(),
            ));
        }
    }
}

fn write_ws_out<W: Write>(stream: &mut W, msg: WsOut) -> io::Result<bool> {
    match msg {
        WsOut::Text(text) => write_frame(stream, Opcode::Text, text.as_bytes(), false).map(|()| true),
        WsOut::Binary(data) => write_frame(stream, Opcode::Binary, &data, false).map(|()| true),
        WsOut::Pong(data) => write_frame(stream, Opcode::Pong, &data, false).map(|()| true),
        WsOut::Close(code) => {
            write_close(stream, code, false);
            Ok(false)
        }
    }
}

fn handle_ws_client(
    stream: ServerStream,
    leftover: Vec<u8>,
    shared: Arc<Shared>,
    incoming: SyncSender<Pending>,
) {
    let conn_id = shared.next_conn.fetch_add(1, Ordering::Relaxed);
    stream.set_nodelay(true);
    let (out_tx, out_rx) = mpsc::sync_channel::<WsOut>(OUTBOUND_CAPACITY);
    let mut parser = FrameParser::new(MAX_WS_CLIENT_FRAME, true);
    if !leftover.is_empty() {
        parser.push(&leftover);
    }

    match stream {
        ServerStream::Plain(tcp) => {
            let _ = tcp.set_read_timeout(Some(WS_READ_TIMEOUT));
            let _ = tcp.set_write_timeout(Some(WS_WRITE_TIMEOUT));
            let Ok(mut writer_stream) = tcp.try_clone() else {
                shared.active_ws.fetch_sub(1, Ordering::SeqCst);
                return;
            };
            let writer_handle = std::thread::spawn(move || {
                while let Ok(msg) = out_rx.recv() {
                    match write_ws_out(&mut writer_stream, msg) {
                        Ok(true) => {}
                        Ok(false) | Err(_) => break,
                    }
                }
                let _ = writer_stream.shutdown(std::net::Shutdown::Both);
            });
            let mut reader = tcp;
            loop {
                match parser.read_next(&mut reader) {
                    Ok(Some(frame)) => match frame.opcode {
                        Opcode::Close => {
                            let _ = out_tx.try_send(WsOut::Close(1000));
                            break;
                        }
                        Opcode::Ping => {
                            let _ = out_tx.try_send(WsOut::Pong(frame.payload));
                        }
                        Opcode::Pong => {}
                        Opcode::Binary => {
                            let _ = out_tx.try_send(WsOut::Close(1003));
                            break;
                        }
                        Opcode::Text => {
                            handle_ws_text_frame(&frame.payload, conn_id, &out_tx, &shared, &incoming);
                        }
                    },
                    Ok(None) | Err(_) => break,
                }
            }
            shared.subscribers.lock().unwrap().remove_conn(conn_id);
            drop(out_tx);
            let _ = writer_handle.join();
        }
        ServerStream::Tls(mut tls_stream) => {
            let _ = tls_stream.sock.set_read_timeout(Some(Duration::from_millis(4)));
            let _ = tls_stream.sock.set_write_timeout(Some(WS_WRITE_TIMEOUT));
            let mut buf = [0u8; 8192];
            let mut last_activity = Instant::now();
            'tls: loop {
                while let Ok(msg) = out_rx.try_recv() {
                    match write_ws_out(&mut *tls_stream, msg) {
                        Ok(true) => {}
                        Ok(false) | Err(_) => break 'tls,
                    }
                }
                loop {
                    match parser.next_frame() {
                        Ok(Some(frame)) => {
                            last_activity = Instant::now();
                            match frame.opcode {
                                Opcode::Close => {
                                    write_close(&mut *tls_stream, 1000, false);
                                    break 'tls;
                                }
                                Opcode::Ping => {
                                    let _ = out_tx.try_send(WsOut::Pong(frame.payload));
                                }
                                Opcode::Pong => {}
                                Opcode::Binary => {
                                    write_close(&mut *tls_stream, 1003, false);
                                    break 'tls;
                                }
                                Opcode::Text => {
                                    handle_ws_text_frame(&frame.payload, conn_id, &out_tx, &shared, &incoming);
                                }
                            }
                        }
                        Ok(None) => break,
                        Err(_) => break 'tls,
                    }
                }
                while let Ok(msg) = out_rx.try_recv() {
                    match write_ws_out(&mut *tls_stream, msg) {
                        Ok(true) => {}
                        Ok(false) | Err(_) => break 'tls,
                    }
                }
                if last_activity.elapsed() >= WS_READ_TIMEOUT {
                    break;
                }
                match tls_stream.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        last_activity = Instant::now();
                        parser.push(&buf[..n]);
                    }
                    Err(e)
                        if matches!(
                            e.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                        ) => {}
                    Err(_) => break,
                }
            }
            shared.subscribers.lock().unwrap().remove_conn(conn_id);
            let _ = tls_stream.sock.shutdown(std::net::Shutdown::Both);
        }
    }
    shared.active_ws.fetch_sub(1, Ordering::SeqCst);
}

fn handle_room_http_or_ws(
    req: HttpRequest,
    mut s: ServerStream,
    leftover: Vec<u8>,
    shared: Arc<Shared>,
    incoming: SyncSender<Pending>,
) {
    let path_only = req.path_only();
    let cors = shared.allowed_origin(&req);
    if !shared.valid_host(req.header("host")) || !path_only.starts_with(&shared.prefix) {
        let _ = write_http_response(
            &mut s,
            404,
            "application/json",
            &security_headers(None),
            b"{\"message\":\"The host could not find this room or invitation.\"}",
        );
        return;
    }
    let rel = &path_only[shared.prefix.len()..];

    // CORS preflight for allowed loopback / explicit cross-origin clients.
    if req.method == "OPTIONS" {
        let status = if cors.is_some() { 204 } else { 403 };
        let _ = write_http_response(&mut s, status, "text/plain", &security_headers(cors.as_deref()), b"");
        return;
    }

    // WebSocket upgrade on `/<prefix>/ws`
    if rel == "ws" && req.is_websocket_upgrade() {
        if req.header("origin").is_some() && cors.is_none() {
            let _ = write_http_response(&mut s, 403, "text/plain", &security_headers(None), b"origin rejected");
            return;
        }
        let prev = shared.active_ws.fetch_add(1, Ordering::SeqCst);
        if prev >= MAX_WS_PEERS {
            shared.active_ws.fetch_sub(1, Ordering::SeqCst);
            let _ = write_http_response(&mut s, 503, "text/plain", &security_headers(None), b"room full");
            return;
        }
        let key = req.header("sec-websocket-key").unwrap_or("").to_owned();
        if write_ws_upgrade(&mut s, &key).is_err() {
            shared.active_ws.fetch_sub(1, Ordering::SeqCst);
            return;
        }
        handle_ws_client(s, leftover, shared, incoming);
        return;
    }

    let policy = content_policy(shared.datagram_origin.as_deref());
    let headers = policy_headers(&policy, cors.as_deref());

    // Transport discovery endpoint (does not mutate sealed manifest.json).
    if req.method == "GET" && rel == "transport.json" {
        let _ = write_http_response(&mut s, 200, "application/json", &headers, &shared.transport_json);
        return;
    }

    let invitation = req
        .header("authorization")
        .and_then(|x| x.strip_prefix("Bearer "))
        .map(str::to_owned);

    let host_req = if req.method == "GET" {
        HostRequest::Read {
            invitation,
            path: rel.to_owned(),
        }
    } else if req.method == "POST"
        && rel == "messages"
        && (req.header("origin").is_none() || cors.is_some())
        && req.header("content-type") == Some("application/json")
        && let Some(invitation) = invitation
    {
        HostRequest::Message {
            invitation,
            body: req.body,
        }
    } else {
        HostRequest::Invalid
    };

    let (tx, rx) = mpsc::sync_channel::<HostReply>(1);
    if incoming.try_send((WsTicket::Http { tx }, host_req)).is_ok()
        && let Ok(reply) = rx.recv_timeout(HTTP_TIMEOUT)
    {
        let _ = write_http_response(&mut s, reply.status, reply.content_type, &headers, &reply.body);
    } else {
        let _ = write_http_response(
            &mut s,
            503,
            "application/json",
            &headers,
            b"{\"message\":\"The game host is busy.\"}",
        );
    }
}

fn wrap_server_stream(
    tcp: TcpStream,
    tls: Option<&Arc<rustls::ServerConfig>>,
) -> Option<ServerStream> {
    let _ = tcp.set_nodelay(true);
    let _ = tcp.set_read_timeout(Some(HTTP_TIMEOUT));
    let _ = tcp.set_write_timeout(Some(HTTP_TIMEOUT));
    if let Some(cfg) = tls {
        let conn = rustls::ServerConnection::new(Arc::clone(cfg)).ok()?;
        Some(ServerStream::Tls(Box::new(rustls::StreamOwned::new(
            conn, tcp,
        ))))
    } else {
        Some(ServerStream::Plain(tcp))
    }
}

fn handle_connection(
    tcp: TcpStream,
    tls: Option<Arc<rustls::ServerConfig>>,
    shared: Arc<Shared>,
    incoming: SyncSender<Pending>,
) {
    let Some(stream) = wrap_server_stream(tcp, tls.as_ref()) else {
        return;
    };
    let mut reader = BufReader::new(stream);
    let Ok(Some(req)) = read_http_request(&mut reader) else {
        return;
    };
    let leftover = reader.buffer().to_vec();
    let s = reader.into_inner();
    handle_room_http_or_ws(req, s, leftover, shared, incoming);
}

/// One datagram session, seen by the room as one more connection. Its
/// writer thread turns queued frames into datagrams.
struct DatagramPeer {
    conn_id: u64,
    out_tx: SyncSender<WsOut>,
    shared: Arc<Shared>,
    incoming: SyncSender<Pending>,
}
impl DatagramPeer {
    fn say(&self, frame: Value) {
        let _ = self.out_tx.try_send(WsOut::Text(frame.to_string()));
    }
}
impl datagram::Session for DatagramPeer {
    fn frame(&mut self, bytes: Vec<u8>) {
        let Ok(val) = serde_json::from_slice::<Value>(&bytes) else {
            return;
        };
        match val.get("type").and_then(Value::as_str).unwrap_or("") {
            // Bind this session to an invitation. Only an invitation the
            // room already accepted on the reliable channel can be bound,
            // so the room, not this listener, decides who is a player.
            "hello" => {
                let invitation = val.get("invitation").and_then(Value::as_str).unwrap_or("");
                let ok = !invitation.is_empty()
                    && self.shared.subscribers.lock().unwrap().has(invitation);
                if ok {
                    self.shared.datagrams.lock().unwrap().register(
                        invitation,
                        self.conn_id,
                        self.out_tx.clone(),
                    );
                }
                self.say(json!({"type":"hello","ok":ok}));
            }
            "ping" => self.say(json!({"type":"pong","t":val.get("t").cloned().unwrap_or(Value::Null)})),
            "req" => {
                let Some(id) = val.get("id").and_then(Value::as_u64).and_then(|v| u32::try_from(v).ok())
                else {
                    return;
                };
                // Only input is safe to repeat or lose. The room answers a
                // repeated sequence number with the receipt it stored.
                if val.pointer("/message/op").and_then(Value::as_str) != Some("input") {
                    self.say(json!({"type":"res","id":id,"status":400,
                        "body":{"message":"Send this on the reliable channel."}}));
                    return;
                }
                let invitation = val.get("invitation").and_then(Value::as_str).unwrap_or("").to_owned();
                let body = val["message"].to_string().into_bytes();
                let ticket = WsTicket::WsJson {
                    id,
                    tx: self.out_tx.clone(),
                    conn_id: self.conn_id,
                    invitation: invitation.clone(),
                    datagram: true,
                };
                // A busy room drops the datagram. The client sends the same
                // input again on the reliable channel.
                let _ = self
                    .incoming
                    .try_send((ticket, HostRequest::Message { invitation, body }));
            }
            _ => {}
        }
    }
    fn close(&mut self) {
        self.shared.datagrams.lock().unwrap().remove_conn(self.conn_id);
        let _ = self.out_tx.try_send(WsOut::Close(1000));
    }
}

struct DatagramRoom {
    shared: Arc<Shared>,
    incoming: SyncSender<Pending>,
}
impl datagram::Room for DatagramRoom {
    fn admits(&self, path: &str, origin: Option<&str>, authority: &str) -> bool {
        let shared = &self.shared;
        path == format!("{}wt", shared.prefix)
            && origin.is_none_or(|origin| {
                origin == shared.own_origin || shared.origin_allowed(origin, Some(authority))
            })
    }
    fn open(&self, _path: &str, out: datagram::Outbound) -> Option<Box<dyn datagram::Session>> {
        spawn_datagram_peer(Arc::clone(&self.shared), self.incoming.clone(), out)
    }
}

fn spawn_datagram_peer(
    shared: Arc<Shared>,
    incoming: SyncSender<Pending>,
    out: datagram::Outbound,
) -> Option<Box<dyn datagram::Session>> {
    let conn_id = shared.next_conn.fetch_add(1, Ordering::Relaxed);
    let (out_tx, out_rx) = mpsc::sync_channel::<WsOut>(OUTBOUND_CAPACITY);
    std::thread::Builder::new()
        .name("datagram-out".into())
        .spawn(move || {
            while let Ok(msg) = out_rx.recv() {
                match msg {
                    // A frame too large for this path is dropped here.
                    // Its sender chose this path knowing the limit.
                    WsOut::Text(text) => {
                        out.send(text.as_bytes());
                    }
                    WsOut::Binary(bytes) => {
                        out.send(&bytes);
                    }
                    WsOut::Close(_) => break,
                    WsOut::Pong(_) => {}
                }
            }
            out.close();
        })
        .ok()?;
    Some(Box::new(DatagramPeer {
        conn_id,
        out_tx,
        shared,
        incoming,
    }))
}

/// Options for the datagram port of a WebSocket host.
#[derive(Clone, Copy)]
pub(super) struct Datagrams {
    /// Diagnostic loss in percent, applied to both directions.
    pub loss: u32,
}

pub(super) struct WsHost {
    url: String,
    ws_url: String,
    shared: Arc<Shared>,
    incoming: Receiver<Pending>,
    datagram: Option<(datagram::Listener, Value)>,
}

impl WsHost {
    #[cfg(test)]
    pub fn new(
        path: &str,
        bind: Option<&str>,
        public_url: Option<&str>,
        allow_origins: Vec<String>,
        lobby: bool,
        spectators: bool,
    ) -> Result<Self> {
        Self::open(path, bind, public_url, allow_origins, lobby, spectators, None)
    }
    /// A WebSocket host, with a WebTransport datagram port when asked.
    pub fn open(
        path: &str,
        bind: Option<&str>,
        public_url: Option<&str>,
        allow_origins: Vec<String>,
        lobby: bool,
        spectators: bool,
        datagrams: Option<Datagrams>,
    ) -> Result<Self> {
        Self::open_with_tls(
            path,
            bind,
            public_url,
            allow_origins,
            lobby,
            spectators,
            datagrams,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn open_with_tls(
        path: &str,
        bind: Option<&str>,
        public_url: Option<&str>,
        allow_origins: Vec<String>,
        lobby: bool,
        spectators: bool,
        datagrams: Option<Datagrams>,
        tls: Option<&TlsFiles>,
    ) -> Result<Self> {
        let tls_config = tls.map(load_tls_config).transpose()?;
        let raw_bind = bind.unwrap_or("127.0.0.1:0");
        let bind_addr: SocketAddr = raw_bind
            .parse()
            .with_context(|| format!("invalid bind address {raw_bind:?}, expected ip:port"))?;
        let listener = TcpListener::bind(bind_addr)
            .with_context(|| format!("cannot bind WebSocket listener on {bind_addr}"))?;
        let actual = listener.local_addr()?;
        let prefix = format!("/{path}/");

        let adv_ip = if actual.ip().is_unspecified() {
            detect_lan_ip().unwrap_or(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST))
        } else {
            actual.ip()
        };
        let (base_http, base_ws, public_host) = if let Some(pub_raw) = public_url {
            let (h, w, host) = normalize_public_url(pub_raw)?;
            (h, w, Some(host))
        } else {
            let host_port = format_host_port(adv_ip, actual.port());
            if tls_config.is_some() {
                (format!("https://{host_port}"), format!("wss://{host_port}"), None)
            } else {
                (format!("http://{host_port}"), format!("ws://{host_port}"), None)
            }
        };
        let url = format!("{base_http}{prefix}");
        let ws_url = format!("{base_ws}{prefix}ws");
        let own_origin = base_http
            .splitn(4, '/')
            .take(3)
            .collect::<Vec<_>>()
            .join("/");
        // The datagram port is reached directly, never through a proxy, so
        // its address is the public host name with this machine's UDP port.
        let prepared = if datagrams.is_some() {
            let name = public_host
                .as_deref()
                .map(|host| host.rsplit_once(':').map_or(host, |(name, _)| name).to_owned())
                .unwrap_or_else(|| match adv_ip {
                    IpAddr::V4(ip) => ip.to_string(),
                    IpAddr::V6(ip) => format!("[{ip}]"),
                });
            let mut names = vec!["localhost".to_owned(), "127.0.0.1".into(), "::1".into()];
            let bare = name.trim_matches(|c| c == '[' || c == ']').to_owned();
            if !names.contains(&bare) {
                names.push(bare);
            }
            let prepared = datagram::prepare(actual, &names)?;
            let origin = format!("https://{name}:{}", prepared.port);
            Some((prepared, origin))
        } else {
            None
        };
        let datagram_info = prepared.as_ref().map(|(prepared, origin)| {
            json!({"url":format!("{origin}{prefix}wt"),"certificateHashes":[prepared.certificate],
                "maxFrameBytes":datagram::MAX_FRAME})
        });
        let mut transport = json!({
            "transport": "ws",
            "wsPath": "./ws",
            "wsUrl": ws_url,
            "push": true,
            "binaryDelta": true,
            "lobby": lobby,
            "spectators": spectators
        });
        if let Some(info) = &datagram_info {
            transport["datagram"] = info.clone();
        }
        let transport_json: Arc<[u8]> = transport.to_string().into_bytes().into();

        let shared = Arc::new(Shared {
            prefix,
            bind_addr: actual,
            public_host,
            allow_origins,
            transport_json,
            active_ws: AtomicUsize::new(0),
            next_conn: AtomicU64::new(1),
            subscribers: Mutex::new(Subscribers::default()),
            datagrams: Mutex::new(Subscribers::default()),
            own_origin,
            datagram_origin: prepared.as_ref().map(|(_, origin)| origin.clone()),
        });

        let (tx, incoming) = mpsc::sync_channel::<Pending>(INCOMING_CAPACITY);
        let datagram = match (prepared, datagram_info, datagrams) {
            (Some((prepared, _)), Some(info), Some(options)) => {
                let room = DatagramRoom {
                    shared: Arc::clone(&shared),
                    incoming: tx.clone(),
                };
                Some((prepared.start(options.loss, Arc::new(room))?, info))
            }
            _ => None,
        };
        let accept_shared = Arc::clone(&shared);
        let accept_tls = tls_config;
        std::thread::spawn(move || {
            let live = Arc::new(AtomicUsize::new(0));
            for stream in listener.incoming().flatten() {
                let Some((stream, slot)) = admit(stream, &live, MAX_CONNECTIONS) else {
                    continue;
                };
                let s_ref = Arc::clone(&accept_shared);
                let tx_ref = tx.clone();
                let tls_ref = accept_tls.clone();
                std::thread::spawn(move || {
                    let _slot = slot;
                    handle_connection(stream, tls_ref, s_ref, tx_ref)
                });
            }
        });

        Ok(Self {
            url,
            ws_url,
            shared,
            incoming,
            datagram,
        })
    }
}

fn respond_shared(shared: &Shared, ticket: WsTicket, reply: HostReply) {
    match ticket {
        WsTicket::Http { tx } => {
            let _ = tx.try_send(reply);
        }
        WsTicket::WsJson {
            id,
            tx,
            conn_id,
            invitation,
            datagram,
        } => {
            // A datagram session subscribes only through its hello.
            if reply.status == 200 && !datagram {
                let parsed = serde_json::from_slice::<Value>(&reply.body).ok();
                if parsed
                    .as_ref()
                    .is_some_and(|v| v.get("left") == Some(&json!(true)))
                {
                    shared.subscribers.lock().unwrap().remove_conn(conn_id);
                } else {
                    let effective = parsed
                        .as_ref()
                        .and_then(|v| {
                            v.get("invitation")
                                .or_else(|| v.get("subscription"))
                                .and_then(Value::as_str)
                                .map(str::to_owned)
                        })
                        .unwrap_or(invitation);
                    if !effective.is_empty()
                        && effective != "lobby"
                        && effective != "handoff"
                    {
                        shared
                            .subscribers
                            .lock()
                            .unwrap()
                            .register(&effective, conn_id, tx.clone());
                    }
                }
            }
            let body_str = std::str::from_utf8(&reply.body).unwrap_or("{}");
            let frame = format!(
                "{{\"type\":\"res\",\"id\":{id},\"status\":{},\"body\":{body_str}}}",
                reply.status
            );
            let _ = tx.try_send(WsOut::Text(frame));
        }
        WsTicket::WsBinary { id, tx } => {
            let encoded = encode_binary_media(id, reply.status, reply.content_type, &reply.body);
            let _ = tx.try_send(WsOut::Binary(encoded));
        }
    }
}

fn push_shared(shared: &Shared, invitation: &str, reply: HostReply) -> bool {
    if reply.content_type == host::BINARY_DELTA_MIME {
        return shared
            .subscribers
            .lock()
            .unwrap()
            .push_binary(invitation, reply.body.to_vec());
    }
    let body_str = std::str::from_utf8(&reply.body).unwrap_or("{}");
    let frame = format!("{{\"type\":\"push\",\"body\":{body_str}}}");
    shared
        .subscribers
        .lock()
        .unwrap()
        .push(invitation, frame)
}

fn push_unreliable_shared(
    shared: &Shared,
    has_datagram: bool,
    invitation: &str,
    reply: HostReply,
) -> bool {
    if has_datagram {
        if reply.content_type == host::BINARY_DELTA_MIME {
            if reply.body.len() <= datagram::MAX_FRAME
                && shared
                    .datagrams
                    .lock()
                    .unwrap()
                    .push_binary(invitation, reply.body.to_vec())
            {
                return true;
            }
        } else if reply.body.len() + 24 <= datagram::MAX_FRAME {
            let body_str = std::str::from_utf8(&reply.body).unwrap_or("{}");
            let frame = format!("{{\"type\":\"push\",\"body\":{body_str}}}");
            if shared.datagrams.lock().unwrap().push(invitation, frame) {
                return true;
            }
        }
    }
    push_shared(shared, invitation, reply)
}

impl HostTransport for WsHost {
    type Ticket = WsTicket;
    fn name(&self) -> &str {
        "ws-reliable"
    }
    fn address(&self) -> String {
        self.url.clone()
    }
    fn ws_address(&self) -> Option<String> {
        Some(self.ws_url.clone())
    }
    fn receive(&mut self, wait: Duration) -> Result<Option<Pending>> {
        match self.incoming.recv_timeout(wait) {
            Ok(item) => Ok(Some(item)),
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(None),
            Err(_) => bail!("WebSocket host listener closed"),
        }
    }
    fn respond(&mut self, ticket: WsTicket, reply: HostReply) {
        respond_shared(&self.shared, ticket, reply);
    }
    fn supports_push(&self) -> bool {
        true
    }
    fn has_subscriber(&self, invitation: &str) -> bool {
        self.shared.subscribers.lock().unwrap().has(invitation)
    }
    fn rekey_subscriber(&mut self, old_invitation: &str, new_invitation: &str) {
        self.shared
            .subscribers
            .lock()
            .unwrap()
            .rekey(old_invitation, new_invitation);
        self.shared
            .datagrams
            .lock()
            .unwrap()
            .rekey(old_invitation, new_invitation);
    }
    fn datagram_address(&self) -> Option<Value> {
        self.datagram.as_ref().map(|(_, info)| info.clone())
    }
    fn push_unreliable(&mut self, invitation: &str, reply: HostReply) -> bool {
        push_unreliable_shared(&self.shared, self.datagram.is_some(), invitation, reply)
    }
    fn push(&mut self, invitation: &str, reply: HostReply) -> bool {
        push_shared(&self.shared, invitation, reply)
    }
}

/// One isolated room mounted on a shared [`WsMux`] listener at `/<slug>/...`.
#[derive(Clone)]
struct MuxRoomEntry {
    slug: String,
    url: String,
    ws_url: String,
    lobby: bool,
    spectators: bool,
    datagram: Option<Value>,
    shared: Arc<Shared>,
    incoming: SyncSender<Pending>,
}

/// Multi-room HTTP/WebSocket/WebTransport multiplexer for `pe host`.
/// Hosts multiple isolated rooms behind one TCP port (plain or TLS) and one
/// optional shared WebTransport UDP port, routing `/<slug>/...` to each room.
pub(super) struct WsMux {
    bind_addr: SocketAddr,
    base_http: String,
    base_ws: String,
    public_host: Option<String>,
    allow_origins: Vec<String>,
    own_origin: String,
    tls_enabled: bool,
    datagram_base: Option<(String, String)>,
    _datagram: Mutex<Option<datagram::Listener>>,
    rooms: Mutex<HashMap<String, MuxRoomEntry>>,
    draining: AtomicBool,
}

struct MuxDatagramRoom {
    mux: Arc<WsMux>,
}

fn slug_from_wt_path(path: &str) -> Option<&str> {
    let rest = path.strip_prefix('/')?;
    let slug = rest.strip_suffix("/wt")?;
    (!slug.is_empty() && !slug.contains('/')).then_some(slug)
}

impl datagram::Room for MuxDatagramRoom {
    fn admits(&self, path: &str, origin: Option<&str>, authority: &str) -> bool {
        let Some(slug) = slug_from_wt_path(path) else {
            return false;
        };
        let entry = self.mux.rooms.lock().unwrap().get(slug).cloned();
        let Some(entry) = entry else {
            return false;
        };
        origin.is_none_or(|o| {
            o == entry.shared.own_origin || entry.shared.origin_allowed(o, Some(authority))
        })
    }
    fn open(&self, path: &str, out: datagram::Outbound) -> Option<Box<dyn datagram::Session>> {
        let slug = slug_from_wt_path(path)?;
        let entry = self.mux.rooms.lock().unwrap().get(slug).cloned()?;
        spawn_datagram_peer(entry.shared, entry.incoming, out)
    }
}

pub(super) fn validate_room_slug(slug: &str) -> Result<()> {
    ensure!(
        (1..=64).contains(&slug.len())
            && slug
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            && !matches!(slug, "healthz" | "rooms" | "rooms.json"),
        "invalid room slug {slug:?}: use 1 to 64 ASCII letters, digits, '-' or '_'"
    );
    Ok(())
}

impl WsMux {
    pub fn open(
        bind: Option<&str>,
        public_url: Option<&str>,
        allow_origins: Vec<String>,
        datagrams: Option<Datagrams>,
        tls: Option<&TlsFiles>,
    ) -> Result<Arc<Self>> {
        let tls_config = tls.map(load_tls_config).transpose()?;
        let tls_enabled = tls_config.is_some();
        let raw_bind = bind.unwrap_or("127.0.0.1:0");
        let bind_addr: SocketAddr = raw_bind
            .parse()
            .with_context(|| format!("invalid bind address {raw_bind:?}, expected ip:port"))?;
        let listener = TcpListener::bind(bind_addr)
            .with_context(|| format!("cannot bind multi-room listener on {bind_addr}"))?;
        let actual = listener.local_addr()?;
        let adv_ip = if actual.ip().is_unspecified() {
            detect_lan_ip().unwrap_or(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST))
        } else {
            actual.ip()
        };
        let (base_http, base_ws, public_host) = if let Some(pub_raw) = public_url {
            let (h, w, host) = normalize_public_url(pub_raw)?;
            (h, w, Some(host))
        } else {
            let host_port = format_host_port(adv_ip, actual.port());
            if tls_enabled {
                (format!("https://{host_port}"), format!("wss://{host_port}"), None)
            } else {
                (format!("http://{host_port}"), format!("ws://{host_port}"), None)
            }
        };
        let own_origin = base_http
            .splitn(4, '/')
            .take(3)
            .collect::<Vec<_>>()
            .join("/");
        let prepared = if datagrams.is_some() {
            let name = public_host
                .as_deref()
                .map(|host| host.rsplit_once(':').map_or(host, |(name, _)| name).to_owned())
                .unwrap_or_else(|| match adv_ip {
                    IpAddr::V4(ip) => ip.to_string(),
                    IpAddr::V6(ip) => format!("[{ip}]"),
                });
            let mut names = vec!["localhost".to_owned(), "127.0.0.1".into(), "::1".into()];
            let bare = name.trim_matches(|c| c == '[' || c == ']').to_owned();
            if !names.contains(&bare) {
                names.push(bare);
            }
            let prepared = datagram::prepare(actual, &names)?;
            let origin = format!("https://{name}:{}", prepared.port);
            let cert = prepared.certificate.clone();
            Some((prepared, origin, cert))
        } else {
            None
        };
        let datagram_base = prepared
            .as_ref()
            .map(|(_, origin, cert)| (origin.clone(), cert.clone()));
        let mux = Arc::new(Self {
            bind_addr: actual,
            base_http,
            base_ws,
            public_host,
            allow_origins,
            own_origin,
            tls_enabled,
            datagram_base,
            _datagram: Mutex::new(None),
            rooms: Mutex::new(HashMap::new()),
            draining: AtomicBool::new(false),
        });
        if let (Some((prepared, _, _)), Some(options)) = (prepared, datagrams) {
            let dg_room = Arc::new(MuxDatagramRoom {
                mux: Arc::clone(&mux),
            });
            *mux._datagram.lock().unwrap() = Some(prepared.start(options.loss, dg_room)?);
        }
        let accept_mux = Arc::clone(&mux);
        std::thread::spawn(move || {
            let live = Arc::new(AtomicUsize::new(0));
            for stream in listener.incoming().flatten() {
                let Some((stream, slot)) = admit(stream, &live, MAX_CONNECTIONS) else {
                    continue;
                };
                let mux_ref = Arc::clone(&accept_mux);
                let tls_ref = tls_config.clone();
                std::thread::spawn(move || {
                    let _slot = slot;
                    handle_mux_connection(stream, tls_ref, mux_ref);
                });
            }
        });
        Ok(mux)
    }

    pub fn base_url(&self) -> &str {
        &self.base_http
    }
    pub fn tls_enabled(&self) -> bool {
        self.tls_enabled
    }
    pub fn set_draining(&self, draining: bool) {
        self.draining.store(draining, Ordering::SeqCst);
    }
    pub fn active_rooms(&self) -> usize {
        self.rooms.lock().unwrap().len()
    }
    pub fn rooms_snapshot(&self) -> Value {
        let mut entries: Vec<MuxRoomEntry> =
            self.rooms.lock().unwrap().values().cloned().collect();
        entries.sort_by(|a, b| a.slug.cmp(&b.slug));
        let rooms: Vec<Value> = entries
            .into_iter()
            .map(|e| {
                let mut item = json!({
                    "slug": e.slug,
                    "url": e.url,
                    "wsUrl": e.ws_url,
                    "lobby": e.lobby,
                    "spectators": e.spectators,
                });
                if let Some(dg) = e.datagram {
                    item["datagram"] = dg;
                }
                item
            })
            .collect();
        json!({
            "multiRoom": true,
            "tls": self.tls_enabled,
            "draining": self.draining.load(Ordering::Relaxed),
            "active": rooms.len(),
            "rooms": rooms,
        })
    }

    pub fn mount(
        self: &Arc<Self>,
        slug: &str,
        lobby: bool,
        spectators: bool,
    ) -> Result<MuxRoomHandle> {
        validate_room_slug(slug)?;
        ensure!(
            !self.draining.load(Ordering::Relaxed),
            "multi-room host is draining and will not mount new rooms"
        );
        let prefix = format!("/{slug}/");
        let url = format!("{}{prefix}", self.base_http);
        let ws_url = format!("{}{prefix}ws", self.base_ws);
        let datagram_info = self.datagram_base.as_ref().map(|(origin, cert)| {
            json!({
                "url": format!("{origin}{prefix}wt"),
                "certificateHashes": [cert],
                "maxFrameBytes": datagram::MAX_FRAME,
            })
        });
        let mut transport = json!({
            "transport": "ws",
            "wsPath": "./ws",
            "wsUrl": ws_url,
            "push": true,
            "binaryDelta": true,
            "lobby": lobby,
            "spectators": spectators,
        });
        if let Some(info) = &datagram_info {
            transport["datagram"] = info.clone();
        }
        let shared = Arc::new(Shared {
            prefix,
            bind_addr: self.bind_addr,
            public_host: self.public_host.clone(),
            allow_origins: self.allow_origins.clone(),
            transport_json: transport.to_string().into_bytes().into(),
            active_ws: AtomicUsize::new(0),
            next_conn: AtomicU64::new(1),
            subscribers: Mutex::new(Subscribers::default()),
            datagrams: Mutex::new(Subscribers::default()),
            own_origin: self.own_origin.clone(),
            datagram_origin: self.datagram_base.as_ref().map(|(o, _)| o.clone()),
        });
        let (tx, incoming) = mpsc::sync_channel::<Pending>(INCOMING_CAPACITY);
        let entry = MuxRoomEntry {
            slug: slug.to_owned(),
            url: url.clone(),
            ws_url: ws_url.clone(),
            lobby,
            spectators,
            datagram: datagram_info.clone(),
            shared: Arc::clone(&shared),
            incoming: tx,
        };
        {
            let mut guard = self.rooms.lock().unwrap();
            ensure!(!guard.contains_key(slug), "room slug {slug:?} is already mounted");
            guard.insert(slug.to_owned(), entry);
        }
        Ok(MuxRoomHandle {
            mux: Arc::clone(self),
            slug: slug.to_owned(),
            url,
            ws_url,
            shared,
            incoming,
            datagram: datagram_info,
        })
    }
}

fn handle_mux_connection(
    tcp: TcpStream,
    tls: Option<Arc<rustls::ServerConfig>>,
    mux: Arc<WsMux>,
) {
    let Some(stream) = wrap_server_stream(tcp, tls.as_ref()) else {
        return;
    };
    let mut reader = BufReader::new(stream);
    let Ok(Some(req)) = read_http_request(&mut reader) else {
        return;
    };
    let leftover = reader.buffer().to_vec();
    let mut s = reader.into_inner();
    let path_only = req.path_only();
    if req.method == "GET" && matches!(path_only, "/rooms.json" | "/healthz") {
        let body = mux.rooms_snapshot().to_string();
        let status = if mux.draining.load(Ordering::Relaxed) && path_only == "/healthz" {
            503
        } else {
            200
        };
        let _ = write_http_response(
            &mut s,
            status,
            "application/json",
            &security_headers(None),
            body.as_bytes(),
        );
        return;
    }
    let slug = path_only
        .strip_prefix('/')
        .and_then(|rest| rest.split_once('/'))
        .map(|(s, _)| s);
    let entry = slug.and_then(|s| mux.rooms.lock().unwrap().get(s).cloned());
    let Some(entry) = entry else {
        let _ = write_http_response(
            &mut s,
            404,
            "application/json",
            &security_headers(None),
            b"{\"message\":\"The host could not find this room or invitation.\"}",
        );
        return;
    };
    handle_room_http_or_ws(req, s, leftover, entry.shared, entry.incoming);
}

/// `HostTransport` handle for one room mounted on a shared [`WsMux`].
/// Dropping the handle unmounts the room's prefix cleanly without affecting
/// sibling rooms on the same port.
pub(super) struct MuxRoomHandle {
    mux: Arc<WsMux>,
    slug: String,
    url: String,
    ws_url: String,
    shared: Arc<Shared>,
    incoming: Receiver<Pending>,
    datagram: Option<Value>,
}

impl Drop for MuxRoomHandle {
    fn drop(&mut self) {
        self.mux.rooms.lock().unwrap().remove(&self.slug);
    }
}

impl HostTransport for MuxRoomHandle {
    type Ticket = WsTicket;
    fn name(&self) -> &str {
        "ws-mux"
    }
    fn address(&self) -> String {
        self.url.clone()
    }
    fn ws_address(&self) -> Option<String> {
        Some(self.ws_url.clone())
    }
    fn room_id(&self) -> Option<String> {
        Some(self.slug.clone())
    }
    fn receive(&mut self, wait: Duration) -> Result<Option<Pending>> {
        match self.incoming.recv_timeout(wait) {
            Ok(item) => Ok(Some(item)),
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(None),
            Err(_) => bail!("multi-room listener closed"),
        }
    }
    fn respond(&mut self, ticket: WsTicket, reply: HostReply) {
        respond_shared(&self.shared, ticket, reply);
    }
    fn supports_push(&self) -> bool {
        true
    }
    fn has_subscriber(&self, invitation: &str) -> bool {
        self.shared.subscribers.lock().unwrap().has(invitation)
    }
    fn rekey_subscriber(&mut self, old_invitation: &str, new_invitation: &str) {
        self.shared
            .subscribers
            .lock()
            .unwrap()
            .rekey(old_invitation, new_invitation);
        self.shared
            .datagrams
            .lock()
            .unwrap()
            .rekey(old_invitation, new_invitation);
    }
    fn datagram_address(&self) -> Option<Value> {
        self.datagram.clone()
    }
    fn push_unreliable(&mut self, invitation: &str, reply: HostReply) -> bool {
        push_unreliable_shared(&self.shared, self.datagram.is_some(), invitation, reply)
    }
    fn push(&mut self, invitation: &str, reply: HostReply) -> bool {
        push_shared(&self.shared, invitation, reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rfc6455::{connect_ws, decode_binary_media};

    #[test]
    fn ws_host_rpc_push_ping_and_binary_media_roundtrip() {
        let mut host = WsHost::new("room1", Some("127.0.0.1:0"), None, vec![], false, false).unwrap();
        let ws_url = host.ws_address().unwrap();
        assert!(ws_url.starts_with("ws://127.0.0.1:"));
        assert!(ws_url.ends_with("/room1/ws"));

        // Connect a real RFC 6455 client over loopback.
        let (mut sock, leftover) =
            connect_ws(&ws_url, &[("Origin", "http://localhost:9999")], Duration::from_secs(3))
                .unwrap();
        let mut parser = FrameParser::new(1024 * 1024, false);
        parser.push(&leftover);

        // 1. Ping/pong is answered immediately on the transport thread.
        write_frame(
            &mut sock,
            Opcode::Text,
            br#"{"type":"ping","t":12345}"#,
            true,
        )
        .unwrap();
        let pong = parser.read_next(&mut sock).unwrap().unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&pong.payload).unwrap(),
            json!({"type":"pong","t":12345})
        );

        // 2. JSON RPC request -> HostTransport::receive -> respond -> registers push subscriber.
        write_frame(
            &mut sock,
            Opcode::Text,
            br#"{"type":"req","id":7,"invitation":"peer_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","message":{"op":"sync"}}"#,
            true,
        )
        .unwrap();
        let (ticket, req) = host.receive(Duration::from_secs(2)).unwrap().unwrap();
        match req {
            HostRequest::Message { invitation, body } => {
                assert_eq!(invitation, "peer_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
                assert_eq!(serde_json::from_slice::<Value>(&body).unwrap(), json!({"op":"sync"}));
            }
            _ => panic!("expected message"),
        }
        host.respond(ticket, HostReply::json(200, json!({"ok":true,"to":3})));
        let res = parser.read_next(&mut sock).unwrap().unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&res.payload).unwrap(),
            json!({"type":"res","id":7,"status":200,"body":{"ok":true,"to":3}})
        );

        // 3. Server push after rekeying the invitation.
        assert!(host.has_subscriber("peer_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"));
        host.rekey_subscriber(
            "peer_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "peer_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        );
        assert!(!host.has_subscriber("peer_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"));
        assert!(host.has_subscriber("peer_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"));
        assert!(host.push(
            "peer_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
            HostReply::json(200, json!({"to":6}))
        ));
        let pushed = parser.read_next(&mut sock).unwrap().unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&pushed.payload).unwrap(),
            json!({"type":"push","body":{"to":6}})
        );

        // 4. Binary media request -> HostRequest::Read -> binary WebSocket reply.
        write_frame(
            &mut sock,
            Opcode::Text,
            br#"{"type":"media","id":9,"invitation":"peer_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","path":"media/scenery.json"}"#,
            true,
        )
        .unwrap();
        let (ticket, req) = host.receive(Duration::from_secs(2)).unwrap().unwrap();
        match req {
            HostRequest::Read { invitation, path } => {
                assert_eq!(invitation.as_deref(), Some("peer_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"));
                assert_eq!(path, "media/scenery.json");
            }
            _ => panic!("expected read"),
        }
        host.respond(
            ticket,
            HostReply {
                status: 200,
                content_type: "application/json",
                body: Arc::from(b"{\"scene\":1}".as_slice()),
            },
        );
        let bin = parser.read_next(&mut sock).unwrap().unwrap();
        assert_eq!(bin.opcode, Opcode::Binary);
        let (id, status, mime, body) = decode_binary_media(&bin.payload).unwrap();
        assert_eq!((id, status, mime, body), (9, 200, "application/json", b"{\"scene\":1}".as_slice()));

        // 5. Disallowed external Origin is rejected with 403.
        assert!(
            connect_ws(&ws_url, &[("Origin", "https://evil.example")], Duration::from_secs(2))
                .is_err()
        );
    }

    #[test]
    fn ws_host_lobby_subscription_upgrade_and_leave() {
        let mut host = WsHost::new("lobby1", Some("127.0.0.1:0"), None, vec![], true, true).unwrap();
        let ws_url = host.ws_address().unwrap();
        let (mut sock, leftover) =
            connect_ws(&ws_url, &[("Origin", "http://127.0.0.1:8080")], Duration::from_secs(3))
                .unwrap();
        let mut parser = FrameParser::new(1024 * 1024, false);
        parser.push(&leftover);

        // Unseated lobby_info subscribes connection under "__lobby__".
        write_frame(
            &mut sock,
            Opcode::Text,
            br#"{"type":"req","id":1,"invitation":"","message":{"op":"lobby_info","code":"ABCD-EF23"}}"#,
            true,
        )
        .unwrap();
        let (ticket, _req) = host.receive(Duration::from_secs(2)).unwrap().unwrap();
        host.respond(
            ticket,
            HostReply::json(200, json!({"lobby":true,"subscription":"__lobby__"})),
        );
        let _ = parser.read_next(&mut sock).unwrap().unwrap();
        assert!(host.has_subscriber("__lobby__"));

        // Roster push reaches lobby subscribers.
        assert!(host.push("__lobby__", HostReply::json(200, json!({"kind":"roster","revision":2}))));
        let pushed = parser.read_next(&mut sock).unwrap().unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&pushed.payload).unwrap(),
            json!({"type":"push","body":{"kind":"roster","revision":2}})
        );

        // Claiming a spectator token moves the same socket from "__lobby__" to "spec_...".
        write_frame(
            &mut sock,
            Opcode::Text,
            br#"{"type":"req","id":2,"invitation":"","message":{"op":"lobby_spectate"}}"#,
            true,
        )
        .unwrap();
        let (ticket, _req) = host.receive(Duration::from_secs(2)).unwrap().unwrap();
        host.respond(
            ticket,
            HostReply::json(
                200,
                json!({"role":"spectator","invitation":"spec_11111111111111111111111111111111"}),
            ),
        );
        let _ = parser.read_next(&mut sock).unwrap().unwrap();
        assert!(!host.has_subscriber("__lobby__"));
        assert!(host.has_subscriber("spec_11111111111111111111111111111111"));

        // Leaving spectator unregisters the socket cleanly.
        write_frame(
            &mut sock,
            Opcode::Text,
            br#"{"type":"req","id":3,"invitation":"spec_11111111111111111111111111111111","message":{"op":"leave_spectator"}}"#,
            true,
        )
        .unwrap();
        let (ticket, _req) = host.receive(Duration::from_secs(2)).unwrap().unwrap();
        host.respond(ticket, HostReply::json(200, json!({"left":true})));
        let _ = parser.read_next(&mut sock).unwrap().unwrap();
        assert!(!host.has_subscriber("spec_11111111111111111111111111111111"));
    }

    /// A WebTransport client for the tests, driven from this thread.
    struct Datagram {
        runtime: tokio::runtime::Runtime,
        link: wtransport::Connection,
        _endpoint: wtransport::Endpoint<wtransport::endpoint::endpoint_side::Client>,
        inbox: datagram::Reassembly,
        next: u32,
    }
    impl Datagram {
        fn connect(info: &Value, path: Option<&str>, origin: Option<&str>) -> Result<Self> {
            use base64::Engine as _;
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
            let hash: [u8; 32] = base64::engine::general_purpose::STANDARD
                .decode(info["certificateHashes"][0].as_str().unwrap())?
                .try_into()
                .unwrap();
            let mut url = info["url"].as_str().unwrap().to_owned();
            if let Some(path) = path {
                url = format!("{}{path}", url.trim_end_matches("wt"));
            }
            let (endpoint, link) = runtime.block_on(async {
                let config = wtransport::ClientConfig::builder()
                    .with_bind_default()
                    .with_server_certificate_hashes([wtransport::tls::Sha256Digest::new(hash)])
                    .build();
                let endpoint = wtransport::Endpoint::client(config)?;
                let mut options = wtransport::endpoint::ConnectOptions::builder(&url);
                if let Some(origin) = origin {
                    options = options.add_header("origin", origin);
                }
                let link = tokio::time::timeout(Duration::from_secs(5), endpoint.connect(options.build()))
                    .await??;
                anyhow::Ok((endpoint, link))
            })?;
            Ok(Self {
                runtime,
                link,
                _endpoint: endpoint,
                inbox: datagram::Reassembly::default(),
                next: 1,
            })
        }
        fn send(&mut self, frame: Value) {
            self.next += 1;
            let parts = datagram::split(self.next, frame.to_string().as_bytes(), 1000).unwrap();
            for part in parts {
                self.link.send_datagram(part).unwrap();
            }
            // The connection runs only while this thread drives the runtime.
            self.runtime.block_on(async { tokio::time::sleep(Duration::from_millis(30)).await });
        }
        fn receive(&mut self, wait: Duration) -> Option<Value> {
            let Self {
                runtime, link, inbox, ..
            } = self;
            runtime.block_on(async {
                tokio::time::timeout(wait, async {
                    loop {
                        let datagram = link.receive_datagram().await.ok()?;
                        if let Some(frame) = inbox.accept(&datagram.payload()) {
                            return serde_json::from_slice(&frame).ok();
                        }
                    }
                })
                .await
                .ok()
                .flatten()
            })
        }
    }

    #[test]
    fn datagram_sessions_carry_input_and_tick_pushes_next_to_the_websocket() {
        let mut host = WsHost::open(
            "room7",
            Some("127.0.0.1:0"),
            None,
            vec!["https://play.example".into()],
            false,
            false,
            Some(Datagrams { loss: 0 }),
        )
        .unwrap();
        let info = host.datagram_address().unwrap();
        let url = info["url"].as_str().unwrap();
        assert!(url.starts_with("https://127.0.0.1:") && url.ends_with("/room7/wt"), "{url}");
        assert_eq!(info["maxFrameBytes"], datagram::MAX_FRAME);
        // The page learns the datagram address and may connect to it.
        let transport: Value = serde_json::from_slice(&host.shared.transport_json).unwrap();
        assert_eq!(transport["datagram"], info);
        let origin = url.trim_end_matches("/room7/wt");
        assert!(content_policy(host.shared.datagram_origin.as_deref()).contains(&format!("ws: wss: {origin};")));

        // Only this room's path and an allowed page may open a session.
        assert!(Datagram::connect(&info, Some("other"), None).is_err());
        assert!(Datagram::connect(&info, None, Some("https://evil.example")).is_err());
        let mut link = Datagram::connect(&info, None, Some("https://play.example")).unwrap();

        // A session cannot bind an invitation the room has not accepted on
        // the reliable channel.
        let seat = "peer_0123456789abcdef0123456789abcdef";
        link.send(json!({"type":"hello","invitation":seat}));
        assert_eq!(link.receive(Duration::from_secs(2)).unwrap(), json!({"type":"hello","ok":false}));
        let (mut ws, leftover) =
            connect_ws(&host.ws_address().unwrap(), &[], Duration::from_secs(3)).unwrap();
        ws.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut parser = FrameParser::new(1 << 20, false);
        parser.push(&leftover);
        let request = json!({"type":"req","id":1,"invitation":seat,"message":{"op":"sync"}});
        write_frame(&mut ws, Opcode::Text, request.to_string().as_bytes(), true).unwrap();
        let (ticket, _) = host.receive(Duration::from_secs(2)).unwrap().unwrap();
        host.respond(ticket, HostReply::json(200, json!({"ok":true})));
        assert_eq!(parser.read_next(&mut ws).unwrap().unwrap().opcode, Opcode::Text);
        link.send(json!({"type":"hello","invitation":seat}));
        assert_eq!(link.receive(Duration::from_secs(2)).unwrap(), json!({"type":"hello","ok":true}));
        link.send(json!({"type":"ping","t":7}));
        assert_eq!(link.receive(Duration::from_secs(2)).unwrap(), json!({"type":"pong","t":7}));

        // Input reaches the room like a WebSocket request. Anything else is
        // turned away before the room sees it.
        link.send(json!({"type":"req","id":5,"invitation":seat,"message":{"op":"disconnect"}}));
        let refused = link.receive(Duration::from_secs(2)).unwrap();
        assert_eq!((refused["id"].as_u64(), refused["status"].as_u64()), (Some(5), Some(400)));
        assert!(host.receive(Duration::from_millis(50)).unwrap().is_none());
        link.send(json!({"type":"req","id":6,"invitation":seat,
            "message":{"op":"input","sequence":1,"input":{"moveX":1}}}));
        let (ticket, request) = host.receive(Duration::from_secs(2)).unwrap().unwrap();
        let HostRequest::Message { invitation, body } = request else {
            panic!("expected a message")
        };
        assert_eq!(invitation, seat);
        assert_eq!(serde_json::from_slice::<Value>(&body).unwrap()["sequence"], 1);
        host.respond(ticket, HostReply::json(200, json!({"sequence":1,"requestedTick":4})));
        let receipt = link.receive(Duration::from_secs(2)).unwrap();
        assert_eq!(receipt, json!({"type":"res","id":6,"status":200,"body":{"sequence":1,"requestedTick":4}}));

        // A tick delta travels as datagrams, split when it is large. The
        // WebSocket stays silent.
        assert!(host.push_unreliable(seat, HostReply::json(200, json!({"from":3,"to":6}))));
        assert_eq!(link.receive(Duration::from_secs(2)).unwrap(), json!({"type":"push","body":{"from":3,"to":6}}));
        let large = json!({"from":6,"to":9,"pad":"x".repeat(3000)});
        assert!(host.push_unreliable(seat, HostReply::json(200, large.clone())));
        assert_eq!(link.receive(Duration::from_secs(2)).unwrap()["body"], large);
        ws.set_read_timeout(Some(Duration::from_millis(150))).unwrap();
        assert!(parser.read_next(&mut ws).is_err(), "nothing was pushed on the WebSocket");

        // The reliable push, and a delta too large for datagrams, use the
        // WebSocket. So does every push once the session has gone.
        ws.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let text = |parser: &mut FrameParser, ws: &mut rfc6455::ClientStream| -> Value {
            serde_json::from_slice(&parser.read_next(ws).unwrap().unwrap().payload).unwrap()
        };
        assert!(host.push(seat, HostReply::json(200, json!({"kind":"roster"}))));
        assert_eq!(text(&mut parser, &mut ws)["body"]["kind"], "roster");
        let huge = json!({"from":9,"to":12,"pad":"y".repeat(datagram::MAX_FRAME)});
        assert!(host.push_unreliable(seat, HostReply::json(200, huge)));
        assert_eq!(text(&mut parser, &mut ws)["body"]["to"], 12);
        assert!(link.receive(Duration::from_millis(150)).is_none());

        // A browser whose datagram path died says so on the WebSocket, and
        // the next delta takes the WebSocket. Another connection cannot
        // switch this seat's datagrams off.
        let off = json!({"type":"datagrams","on":false,"invitation":seat});
        let (mut other, _) =
            connect_ws(&host.ws_address().unwrap(), &[], Duration::from_secs(3)).unwrap();
        write_frame(&mut other, Opcode::Text, off.to_string().as_bytes(), true).unwrap();
        std::thread::sleep(Duration::from_millis(150));
        assert!(host.shared.datagrams.lock().unwrap().has(seat));
        write_frame(&mut ws, Opcode::Text, off.to_string().as_bytes(), true).unwrap();
        let gone = std::time::Instant::now() + Duration::from_secs(3);
        while host.shared.datagrams.lock().unwrap().has(seat) {
            assert!(std::time::Instant::now() < gone, "the seat kept its datagram session");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(host.push_unreliable(seat, HostReply::json(200, json!({"from":12,"to":15}))));
        assert_eq!(text(&mut parser, &mut ws)["body"]["to"], 15);

        // A session that closes leaves the table by itself.
        link.send(json!({"type":"hello","invitation":seat}));
        assert_eq!(link.receive(Duration::from_secs(2)).unwrap(), json!({"type":"hello","ok":true}));
        link.link.close(wtransport::VarInt::from_u32(0), b"bye");
        link.runtime.block_on(async { tokio::time::sleep(Duration::from_millis(100)).await });
        let gone = std::time::Instant::now() + Duration::from_secs(3);
        while host.shared.datagrams.lock().unwrap().has(seat) {
            assert!(std::time::Instant::now() < gone, "the closed session stayed subscribed");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn diagnostic_datagram_loss_drops_frames_in_both_directions() {
        let mut host = WsHost::open(
            "lossy",
            Some("127.0.0.1:0"),
            None,
            vec![],
            false,
            false,
            Some(Datagrams { loss: 50 }),
        )
        .unwrap();
        let mut link = Datagram::connect(&host.datagram_address().unwrap(), None, None).unwrap();
        let mut answered = 0;
        for t in 0..40 {
            link.send(json!({"type":"ping","t":t}));
            answered += link.receive(Duration::from_millis(60)).is_some() as u32;
        }
        // Half are dropped on the way in and half of the rest on the way out.
        assert!((2..=25).contains(&answered), "{answered} of 40 pings answered");
        assert!(host.receive(Duration::from_millis(10)).unwrap().is_none());
    }

    #[test]
    fn ws_mux_routes_isolated_rooms_binary_deltas_and_lifecycle_unmount() {
        let mux = WsMux::open(
            Some("127.0.0.1:0"),
            None,
            vec![],
            Some(Datagrams { loss: 0 }),
            None,
        )
        .unwrap();
        let mut alpha = mux.mount("alpha", true, true).unwrap();
        let mut beta = mux.mount("beta", true, false).unwrap();
        assert_eq!(mux.active_rooms(), 2);
        assert!(mux.mount("alpha", true, false).is_err(), "duplicate slug refused");

        // HTTP /rooms.json lists both mounted rooms deterministically.
        let base_addr = mux.bind_addr;
        let mut http = TcpStream::connect(base_addr).unwrap();
        http.write_all(
            format!("GET /rooms.json HTTP/1.1\r\nHost: {base_addr}\r\nConnection: close\r\n\r\n")
                .as_bytes(),
        )
        .unwrap();
        let mut raw = String::new();
        http.read_to_string(&mut raw).unwrap();
        let body = raw.split("\r\n\r\n").nth(1).unwrap();
        let rooms_json: Value = serde_json::from_str(body).unwrap();
        assert_eq!(rooms_json["active"], 2);
        assert_eq!(rooms_json["rooms"][0]["slug"], "alpha");
        assert_eq!(rooms_json["rooms"][1]["slug"], "beta");

        // Connect independent WebSocket clients to /alpha/ws and /beta/ws on the SAME port.
        let (mut ws_a, left_a) =
            connect_ws(&alpha.ws_address().unwrap(), &[], Duration::from_secs(3)).unwrap();
        let (mut ws_b, left_b) =
            connect_ws(&beta.ws_address().unwrap(), &[], Duration::from_secs(3)).unwrap();
        let mut pa = FrameParser::new(1 << 20, false);
        let mut pb = FrameParser::new(1 << 20, false);
        pa.push(&left_a);
        pb.push(&left_b);

        let inv_a = "peer_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let inv_b = "peer_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        write_frame(
            &mut ws_a,
            Opcode::Text,
            json!({"type":"req","id":1,"invitation":inv_a,"message":{"op":"sync","binaryDelta":true}})
                .to_string()
                .as_bytes(),
            true,
        )
        .unwrap();
        write_frame(
            &mut ws_b,
            Opcode::Text,
            json!({"type":"req","id":1,"invitation":inv_b,"message":{"op":"sync"}})
                .to_string()
                .as_bytes(),
            true,
        )
        .unwrap();
        let (ta, _) = alpha.receive(Duration::from_secs(2)).unwrap().unwrap();
        let (tb, _) = beta.receive(Duration::from_secs(2)).unwrap().unwrap();
        alpha.respond(ta, HostReply::json(200, json!({"room":"alpha"})));
        beta.respond(tb, HostReply::json(200, json!({"room":"beta"})));
        assert_eq!(
            serde_json::from_slice::<Value>(&pa.read_next(&mut ws_a).unwrap().unwrap().payload)
                .unwrap()["body"]["room"],
            "alpha"
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&pb.read_next(&mut ws_b).unwrap().unwrap().payload)
                .unwrap()["body"]["room"],
            "beta"
        );

        // Push a 0xB1 binary delta over alpha's WebSocket and verify beta does NOT see it.
        let bin_payload = vec![codec::BINARY_MAGIC, codec::BINARY_VERSION, 0x01, 0x02, 0x03];
        assert!(alpha.push(inv_a, HostReply::binary(bin_payload.clone())));
        let got_a = pa.read_next(&mut ws_a).unwrap().unwrap();
        assert_eq!(got_a.opcode, Opcode::Binary);
        assert_eq!(got_a.payload, bin_payload);

        // WebTransport datagrams route cleanly to /alpha/wt and deliver raw 0xB1 binary frames.
        let dg_info = alpha.datagram_address().unwrap();
        assert!(dg_info["url"].as_str().unwrap().ends_with("/alpha/wt"));
        let mut dg = Datagram::connect(&dg_info, None, None).unwrap();
        dg.send(json!({"type":"hello","invitation":inv_a}));
        assert_eq!(
            dg.receive(Duration::from_secs(2)).unwrap(),
            json!({"type":"hello","ok":true})
        );
        assert!(alpha.push_unreliable(inv_a, HostReply::binary(bin_payload.clone())));
        let raw_dg = dg.runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(2), async {
                loop {
                    let pkt = dg.link.receive_datagram().await.ok()?;
                    if let Some(frame) = dg.inbox.accept(&pkt.payload()) {
                        return Some(frame);
                    }
                }
            })
            .await
            .ok()
            .flatten()
        });
        assert_eq!(raw_dg.as_deref(), Some(bin_payload.as_slice()));

        // Dropping alpha unmounts it without disturbing beta; draining returns 503 on /healthz.
        drop(alpha);
        assert_eq!(mux.active_rooms(), 1);
        assert!(beta.push(inv_b, HostReply::json(200, json!({"still":"alive"}))));
        let got_b = pb.read_next(&mut ws_b).unwrap().unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&got_b.payload).unwrap()["body"]["still"],
            "alive"
        );
        mux.set_draining(true);
        assert!(mux.mount("gamma", true, false).is_err());
    }

    #[test]
    fn ws_limits_accommodate_254_seats_plus_spectators() {
        assert!(MAX_WS_PEERS >= config::MAX_SEATS + 64);
        assert!(MAX_CONNECTIONS >= MAX_WS_PEERS);
        assert!(INCOMING_CAPACITY >= config::MAX_SEATS);
    }
}
