//! Outbound host-side HostTransport that connects to a PsychoEngine room relay
//! over ws:// or wss:// (zero inbound ports required on the game host).
use super::*;
use rfc6455::{
    ClientStream, FrameParser, Opcode, WsUrl, connect_ws, encode_binary_media, write_close,
    write_frame,
};
use std::{
    collections::HashMap,
    io::{self, Read},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    time::{Duration, Instant},
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_RELAY_FRAME: usize = 256 * 1024;
const OUTBOUND_CAP: usize = 96;
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);

enum OutFrame {
    Text(String),
    Binary(Vec<u8>),
    Ping(Vec<u8>),
    Pong(Vec<u8>),
    Close(u16),
}

pub(super) enum RelayTicket {
    WsJson {
        cid: u32,
        id: u32,
        invitation: String,
    },
    WsBinary {
        cid: u32,
        id: u32,
    },
    HttpGet {
        id: u32,
    },
}

type Pending = (RelayTicket, HostRequest);

#[derive(Default)]
struct RelaySubscribers {
    // invitation -> list of peer connection IDs (cids)
    by_invitation: HashMap<String, Vec<u32>>,
}

impl RelaySubscribers {
    fn register(&mut self, invitation: &str, cid: u32) {
        self.remove_cid(cid);
        self.by_invitation
            .entry(invitation.to_owned())
            .or_default()
            .push(cid);
    }
    fn remove_cid(&mut self, cid: u32) {
        self.by_invitation.retain(|_, list| {
            list.retain(|&id| id != cid);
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
    fn cids(&self, invitation: &str) -> Vec<u32> {
        self.by_invitation
            .get(invitation)
            .cloned()
            .unwrap_or_default()
    }
}

fn normalize_host_endpoint(raw: &str) -> Result<String> {
    let parsed = WsUrl::parse(raw)?;
    let trimmed = raw.trim_end_matches('/');
    if parsed.path == "/" || parsed.path.is_empty() {
        Ok(format!("{trimmed}/host"))
    } else {
        Ok(raw.to_owned())
    }
}

fn encode_relayed_binary(cid: u32, req_id: u32, status: u16, mime: &str, body: &[u8]) -> Vec<u8> {
    let inner = encode_binary_media(req_id, status, mime, body);
    let mut out = Vec::with_capacity(4 + inner.len());
    out.extend_from_slice(&cid.to_be_bytes());
    out.extend_from_slice(&inner);
    out
}

fn send_out(stream: &mut ClientStream, msg: OutFrame) -> io::Result<()> {
    match msg {
        OutFrame::Text(t) => write_frame(stream, Opcode::Text, t.as_bytes(), true),
        OutFrame::Binary(b) => write_frame(stream, Opcode::Binary, &b, true),
        OutFrame::Ping(p) => write_frame(stream, Opcode::Ping, &p, true),
        OutFrame::Pong(p) => write_frame(stream, Opcode::Pong, &p, true),
        OutFrame::Close(code) => {
            write_close(stream, code, true);
            Err(io::Error::new(io::ErrorKind::ConnectionAborted, "closed"))
        }
    }
}

pub(super) struct RelayHost {
    room: String,
    url: String,
    ws_url: String,
    /// The lifetime the relay granted, which its `--max-ttl` may shorten.
    granted_ttl: u32,
    out_tx: SyncSender<OutFrame>,
    incoming: Receiver<Pending>,
    subscribers: Arc<Mutex<RelaySubscribers>>,
    closed: Arc<AtomicBool>,
}

impl RelayHost {
    pub fn connect(
        relay_url: &str,
        token: Option<&str>,
        ttl: u32,
        lobby: bool,
        spectators: bool,
    ) -> Result<Self> {
        let endpoint = normalize_host_endpoint(relay_url)?;
        let (mut stream, leftover) = connect_ws(&endpoint, &[], CONNECT_TIMEOUT)?;
        let open_msg = json!({
            "type": "host_open",
            "ttlSeconds": ttl,
            "token": token,
            "lobby": lobby,
            "spectators": spectators
        });
        write_frame(&mut stream, Opcode::Text, open_msg.to_string().as_bytes(), true)?;

        let mut parser = FrameParser::new(MAX_RELAY_FRAME, false);
        if !leftover.is_empty() {
            parser.push(&leftover);
        }
        let frame = parser
            .read_next(&mut stream)?
            .context("relay closed before host_ready")?;
        ensure!(frame.opcode == Opcode::Text, "unexpected relay handshake frame");
        let ready: Value = serde_json::from_slice(&frame.payload)?;
        if ready.get("type").and_then(Value::as_str) != Some("host_ready") {
            let reason = ready
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("relay rejected room registration");
            bail!("{reason}");
        }
        let room = ready.text("room")?.to_owned();
        let url = ready.text("url")?.to_owned();
        let ws_url = ready.text("wsUrl")?.to_owned();
        let granted_ttl = ready["ttlSeconds"]
            .as_u64()
            .map_or(ttl, |granted| ttl.min(u32::try_from(granted).unwrap_or(u32::MAX)));

        let (out_tx, out_rx) = mpsc::sync_channel::<OutFrame>(OUTBOUND_CAP);
        let (in_tx, incoming) = mpsc::sync_channel::<Pending>(32);
        let subscribers = Arc::new(Mutex::new(RelaySubscribers::default()));
        let closed = Arc::new(AtomicBool::new(false));

        let pump_subs = Arc::clone(&subscribers);
        let pump_closed = Arc::clone(&closed);
        let pump_out = out_tx.clone();

        // Single full-duplex I/O pump works identically for both plain ws:// and rustls wss://.
        let _ = stream.set_read_timeout(Some(Duration::from_millis(4)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(15)));

        std::thread::spawn(move || {
            let mut last_ping = Instant::now();
            let mut buf = [0u8; 8192];
            'pump: loop {
                if pump_closed.load(Ordering::Relaxed) {
                    let _ = send_out(&mut stream, OutFrame::Close(1000));
                    break;
                }
                // Drain all queued outbound frames immediately (non-blocking).
                while let Ok(msg) = out_rx.try_recv() {
                    if send_out(&mut stream, msg).is_err() {
                        break 'pump;
                    }
                }
                if last_ping.elapsed() >= KEEPALIVE_INTERVAL {
                    last_ping = Instant::now();
                    if send_out(&mut stream, OutFrame::Ping(b"pe".to_vec())).is_err() {
                        break;
                    }
                }
                match stream.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        parser.push(&buf[..n]);
                        loop {
                            match parser.next_frame() {
                                Ok(Some(f)) => match f.opcode {
                                    Opcode::Close => {
                                        let _ = send_out(&mut stream, OutFrame::Close(1000));
                                        break 'pump;
                                    }
                                    Opcode::Ping => {
                                        let _ = pump_out.try_send(OutFrame::Pong(f.payload));
                                    }
                                    Opcode::Pong | Opcode::Binary => {}
                                    Opcode::Text => {
                                        let Ok(val) = serde_json::from_slice::<Value>(&f.payload)
                                        else {
                                            continue;
                                        };
                                        let kind =
                                            val.get("type").and_then(Value::as_str).unwrap_or("");
                                        match kind {
                                            "ping" => {
                                                let cid = val.get("cid").and_then(Value::as_u64);
                                                let pong = json!({
                                                    "type": "pong",
                                                    "cid": cid,
                                                    "t": val.get("t").cloned().unwrap_or(Value::Null)
                                                });
                                                let _ = pump_out.try_send(OutFrame::Text(pong.to_string()));
                                            }
                                            "peer_closed" => {
                                                if let Some(cid) = val
                                                    .get("cid")
                                                    .and_then(Value::as_u64)
                                                    .and_then(|v| u32::try_from(v).ok())
                                                {
                                                    pump_subs.lock().unwrap().remove_cid(cid);
                                                }
                                            }
                                            "req" => {
                                                let Some(cid) = val
                                                    .get("cid")
                                                    .and_then(Value::as_u64)
                                                    .and_then(|v| u32::try_from(v).ok())
                                                else {
                                                    continue;
                                                };
                                                let Some(id) = val
                                                    .get("id")
                                                    .and_then(Value::as_u64)
                                                    .and_then(|v| u32::try_from(v).ok())
                                                else {
                                                    continue;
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
                                                let ticket = RelayTicket::WsJson {
                                                    cid,
                                                    id,
                                                    invitation: invitation.clone(),
                                                };
                                                if in_tx
                                                    .try_send((
                                                        ticket,
                                                        HostRequest::Message { invitation, body },
                                                    ))
                                                    .is_err()
                                                {
                                                    let busy = json!({"type":"res","cid":cid,"id":id,"status":503,"body":{"message":"The game host is busy."}});
                                                    let _ = pump_out
                                                        .try_send(OutFrame::Text(busy.to_string()));
                                                }
                                            }
                                            "media" => {
                                                let Some(cid) = val
                                                    .get("cid")
                                                    .and_then(Value::as_u64)
                                                    .and_then(|v| u32::try_from(v).ok())
                                                else {
                                                    continue;
                                                };
                                                let Some(id) = val
                                                    .get("id")
                                                    .and_then(Value::as_u64)
                                                    .and_then(|v| u32::try_from(v).ok())
                                                else {
                                                    continue;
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
                                                let ticket = RelayTicket::WsBinary { cid, id };
                                                if in_tx
                                                    .try_send((
                                                        ticket,
                                                        HostRequest::Read { invitation, path },
                                                    ))
                                                    .is_err()
                                                {
                                                    let bin = encode_relayed_binary(
                                                        cid,
                                                        id,
                                                        503,
                                                        "text/plain",
                                                        b"busy",
                                                    );
                                                    let _ = pump_out.try_send(OutFrame::Binary(bin));
                                                }
                                            }
                                            "http_get" => {
                                                let Some(id) = val
                                                    .get("id")
                                                    .and_then(Value::as_u64)
                                                    .and_then(|v| u32::try_from(v).ok())
                                                else {
                                                    continue;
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
                                                let ticket = RelayTicket::HttpGet { id };
                                                if in_tx
                                                    .try_send((
                                                        ticket,
                                                        HostRequest::Read { invitation, path },
                                                    ))
                                                    .is_err()
                                                {
                                                    let bin = encode_relayed_binary(
                                                        0,
                                                        id,
                                                        503,
                                                        "text/plain",
                                                        b"busy",
                                                    );
                                                    let _ = pump_out.try_send(OutFrame::Binary(bin));
                                                }
                                            }
                                            _ => {}
                                        }
                                    }
                                },
                                Ok(None) => break,
                                Err(_) => break 'pump,
                            }
                        }
                    }
                    Err(e)
                        if matches!(
                            e.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                        ) => {}
                    Err(_) => break,
                }
            }
            pump_closed.store(true, Ordering::SeqCst);
            stream.shutdown();
        });

        Ok(Self {
            room,
            url,
            ws_url,
            granted_ttl,
            out_tx,
            incoming,
            subscribers,
            closed,
        })
    }
}

impl RelayHost {
    pub fn granted_ttl(&self) -> u32 {
        self.granted_ttl
    }
}

impl Drop for RelayHost {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::SeqCst);
        let _ = self.out_tx.try_send(OutFrame::Close(1000));
    }
}

impl HostTransport for RelayHost {
    type Ticket = RelayTicket;
    fn name(&self) -> &str {
        "relay-ws"
    }
    fn address(&self) -> String {
        self.url.clone()
    }
    fn ws_address(&self) -> Option<String> {
        Some(self.ws_url.clone())
    }
    fn room_id(&self) -> Option<String> {
        Some(self.room.clone())
    }
    fn receive(&mut self, wait: Duration) -> Result<Option<Pending>> {
        if self.closed.load(Ordering::Relaxed) {
            bail!("relay connection closed");
        }
        match self.incoming.recv_timeout(wait) {
            Ok(item) => Ok(Some(item)),
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(None),
            Err(_) => bail!("relay host transport closed"),
        }
    }
    fn respond(&mut self, ticket: RelayTicket, reply: HostReply) {
        match ticket {
            RelayTicket::WsJson {
                cid,
                id,
                invitation,
            } => {
                if reply.status == 200 {
                    let parsed = serde_json::from_slice::<Value>(&reply.body).ok();
                    if parsed.as_ref().is_some_and(|v| v.get("left") == Some(&json!(true))) {
                        self.subscribers.lock().unwrap().remove_cid(cid);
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
                        if !effective.is_empty() && effective != "lobby" {
                            self.subscribers.lock().unwrap().register(&effective, cid);
                        }
                    }
                }
                let body_str = std::str::from_utf8(&reply.body).unwrap_or("{}");
                let frame = format!(
                    "{{\"type\":\"res\",\"cid\":{cid},\"id\":{id},\"status\":{},\"body\":{body_str}}}",
                    reply.status
                );
                let _ = self.out_tx.try_send(OutFrame::Text(frame));
            }
            RelayTicket::WsBinary { cid, id } => {
                let encoded =
                    encode_relayed_binary(cid, id, reply.status, reply.content_type, &reply.body);
                let _ = self.out_tx.try_send(OutFrame::Binary(encoded));
            }
            RelayTicket::HttpGet { id } => {
                let encoded =
                    encode_relayed_binary(0, id, reply.status, reply.content_type, &reply.body);
                let _ = self.out_tx.try_send(OutFrame::Binary(encoded));
            }
        }
    }
    fn supports_push(&self) -> bool {
        true
    }
    fn has_subscriber(&self, invitation: &str) -> bool {
        self.subscribers.lock().unwrap().has(invitation)
    }
    fn rekey_subscriber(&mut self, old_invitation: &str, new_invitation: &str) {
        self.subscribers
            .lock()
            .unwrap()
            .rekey(old_invitation, new_invitation);
    }
    fn push(&mut self, invitation: &str, reply: HostReply) -> bool {
        let cids = self.subscribers.lock().unwrap().cids(invitation);
        if cids.is_empty() {
            return false;
        }
        let mut delivered = false;
        if reply.content_type == host::BINARY_DELTA_MIME {
            for cid in cids {
                let mut framed = Vec::with_capacity(4 + reply.body.len());
                framed.extend_from_slice(&cid.to_be_bytes());
                framed.extend_from_slice(&reply.body);
                if self.out_tx.try_send(OutFrame::Binary(framed)).is_ok() {
                    delivered = true;
                }
            }
            return delivered;
        }
        let body_str = std::str::from_utf8(&reply.body).unwrap_or("{}");
        for cid in cids {
            let frame = format!("{{\"type\":\"push\",\"cid\":{cid},\"body\":{body_str}}}");
            if self.out_tx.try_send(OutFrame::Text(frame)).is_ok() {
                delivered = true;
            }
        }
        delivered
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rfc6455::decode_binary_media;

    #[test]
    fn relay_end_to_end_rpc_push_ping_binary_media_and_token_guard() {
        let relay = relay::start_relay(relay::RelayConfig {
            bind: "127.0.0.1:0".into(),
            token: Some("secret-room-key".into()),
            max_rooms: 4,
            max_ttl: 120,
            ..Default::default()
        })
        .unwrap();
        let relay_ws = relay.info["wsUrl"].as_str().unwrap().to_owned();

        // Wrong token rejected.
        assert!(RelayHost::connect(&relay_ws, Some("wrong"), 60, false, false).is_err());

        // Valid host registers room outbound.
        let mut host =
            RelayHost::connect(&relay_ws, Some("secret-room-key"), 60, false, false).unwrap();
        let peer_ws = host.ws_address().unwrap();
        assert!(peer_ws.contains("/r/rm_"));
        assert!(host.room_id().unwrap().starts_with("rm_"));

        // Peer connects to relay room.
        let (mut peer_sock, leftover) =
            connect_ws(&peer_ws, &[("Origin", "http://127.0.0.1:8080")], Duration::from_secs(3))
                .unwrap();
        let mut parser = FrameParser::new(1024 * 1024, false);
        parser.push(&leftover);

        // 1. End-to-end ping -> relayed to host -> pong returned to peer!
        write_frame(&mut peer_sock, Opcode::Text, br#"{"type":"ping","t":999}"#, true).unwrap();
        let pong = parser.read_next(&mut peer_sock).unwrap().unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&pong.payload).unwrap(),
            json!({"type":"pong","t":999})
        );

        // 2. Peer JSON RPC -> relay -> host -> relay -> peer!
        write_frame(
            &mut peer_sock,
            Opcode::Text,
            br#"{"type":"req","id":1,"invitation":"peer_11111111111111111111111111111111","message":{"op":"sync"}}"#,
            true,
        )
        .unwrap();
        let (ticket, req) = host.receive(Duration::from_secs(3)).unwrap().unwrap();
        match req {
            HostRequest::Message { invitation, body } => {
                assert_eq!(invitation, "peer_11111111111111111111111111111111");
                assert_eq!(serde_json::from_slice::<Value>(&body).unwrap(), json!({"op":"sync"}));
            }
            _ => panic!("expected message"),
        }
        host.respond(ticket, HostReply::json(200, json!({"to":5})));
        let res = parser.read_next(&mut peer_sock).unwrap().unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&res.payload).unwrap(),
            json!({"type":"res","id":1,"status":200,"body":{"to":5}})
        );

        // 3. Server push from host -> relay -> peer!
        assert!(host.has_subscriber("peer_11111111111111111111111111111111"));
        assert!(host.push(
            "peer_11111111111111111111111111111111",
            HostReply::json(200, json!({"to":8,"commits":[]}))
        ));
        let push = parser.read_next(&mut peer_sock).unwrap().unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&push.payload).unwrap(),
            json!({"type":"push","body":{"to":8,"commits":[]}})
        );

        // 4. Binary media fetch over relay!
        write_frame(
            &mut peer_sock,
            Opcode::Text,
            br#"{"type":"media","id":3,"invitation":"peer_11111111111111111111111111111111","path":"world.json"}"#,
            true,
        )
        .unwrap();
        let (ticket, req) = host.receive(Duration::from_secs(3)).unwrap().unwrap();
        assert!(matches!(req, HostRequest::Read { path, .. } if path == "world.json"));
        host.respond(
            ticket,
            HostReply {
                status: 200,
                content_type: "application/json",
                body: Arc::from(b"{\"world\":true}".as_slice()),
            },
        );
        let bin = parser.read_next(&mut peer_sock).unwrap().unwrap();
        assert_eq!(bin.opcode, Opcode::Binary);
        let (id, status, mime, body) = decode_binary_media(&bin.payload).unwrap();
        assert_eq!((id, status, mime, body), (3, 200, "application/json", b"{\"world\":true}".as_slice()));

        drop(host);
        relay.stop();
    }
}
