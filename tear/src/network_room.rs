//! M-NET: concurrent `network::Room` + real loopback `start_relay` WebSocket/HTTP server model.
//!
//! Exercises concurrent join/seat contention, disconnect/reconnect generation fencing,
//! packet loss/jitter rollback convergence, and real TCP/WS relay auth, room-cap,
//! teardown, and CORS enforcement.

use engine::network::{RelayConfig, RelayHandle, start_relay, test_hooks::ScriptedRoom};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::Mutex;
use std::time::Duration;
use tear_host::{
    Choice, CoverRequirement, Failure, Host, HostCtx, Hosts, Sent, Test, TestInfo, World,
    expect_eq, parallel_round,
};

const BUG: &str = "net-accept-stale-gen";
const CLIENTS: [&str; 3] = ["c0", "c1", "c2"];
const RELAY_TOKEN: &str = "tear-relay-secret";
const MAX_RELAY_ROOMS: usize = 2;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum NetAction {
    Join { client: u8, seat: u8 },
    Disconnect { client: u8 },
    Reconnect { client: u8 },
    SubmitInput { client: u8, axis: i8, stale_gen: bool },
    SetLink { client: u8, latency: u32, loss: u8 },
    Advance { ticks: u32, settle: bool },
    RelayHostOpen { valid_token: bool },
    RelayHostClose,
    RelayOriginCheck { allowed_origin: bool },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NetReply {
    pub op: String,
    pub ok: bool,
    pub client: Option<u8>,
    pub seat: Option<u8>,
    pub generation: Option<u32>,
    pub stale_gen: bool,
    pub settled_ok: Option<bool>,
    pub relay_code: Option<String>,
    pub http_status: Option<u16>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NetSnap {
    pub tick: u32,
    pub seat0_owner: Option<String>,
    pub seat1_owner: Option<String>,
    pub active_peers: usize,
    pub relay_open_hosts: usize,
    pub relay_health_rooms: Option<usize>,
    pub gens: BTreeMap<String, u32>,
}

struct OpenHost {
    room_id: String,
    stream: TcpStream,
}

enum RoomReq {
    Apply {
        op: &'static str,
        args: Value,
        reply: std::sync::mpsc::Sender<Result<Value, String>>,
    },
    SubmitInput {
        client_idx: usize,
        axis: i8,
        stale_gen: bool,
        reply: std::sync::mpsc::Sender<(bool, u32)>,
    },
    Advance {
        ticks: u32,
        settle: bool,
        reply: std::sync::mpsc::Sender<(bool, Option<bool>)>,
    },
    Snapshot {
        reply: std::sync::mpsc::Sender<(u32, Option<String>, Option<String>, usize, BTreeMap<String, u32>)>,
    },
    Stop,
}

pub struct NetApp {
    room_tx: Mutex<std::sync::mpsc::Sender<RoomReq>>,
    room_thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    hosts: Mutex<Vec<OpenHost>>,
    _relay: RelayHandle,
    relay_addr: SocketAddr,
    plant_bug: bool,
}

impl Drop for NetApp {
    fn drop(&mut self) {
        if let Ok(tx) = self.room_tx.lock() {
            let _ = tx.send(RoomReq::Stop);
        }
        if let Ok(mut h) = self.room_thread.lock()
            && let Some(join) = h.take()
        {
            let _ = join.join();
        }
    }
}

fn ws_client_mask_frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(14 + payload.len());
    out.push(0x80 | (opcode & 0x0F));
    let len = payload.len();
    if len <= 125 {
        out.push(0x80 | (len as u8));
    } else {
        out.push(0x80 | 126);
        out.extend_from_slice(&(len as u16).to_be_bytes());
    }
    let mask = [0x37u8, 0xFA, 0x21, 0x3D];
    out.extend_from_slice(&mask);
    for (i, &b) in payload.iter().enumerate() {
        out.push(b ^ mask[i & 3]);
    }
    out
}

fn read_ws_server_text(stream: &mut TcpStream) -> Option<String> {
    let mut hdr = [0u8; 2];
    stream.read_exact(&mut hdr).ok()?;
    let op = hdr[0] & 0x0F;
    let len_code = (hdr[1] & 0x7F) as usize;
    let len = match len_code {
        0..=125 => len_code,
        126 => {
            let mut b = [0u8; 2];
            stream.read_exact(&mut b).ok()?;
            u16::from_be_bytes(b) as usize
        }
        _ => return None,
    };
    let mut payload = vec![0u8; len];
    stream.read_exact(&mut payload).ok()?;
    if op == 1 {
        String::from_utf8(payload).ok()
    } else {
        None
    }
}

fn read_http_status_and_body(stream: &mut TcpStream) -> Option<(u16, String)> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 1024];
    loop {
        match stream.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&tmp[..n]);
                if buf.len() > 16384 {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    let text = String::from_utf8_lossy(&buf);
    let (head, body) = text.split_once("\r\n\r\n")?;
    let status = head
        .lines()
        .next()?
        .split_whitespace()
        .nth(1)?
        .parse::<u16>()
        .ok()?;
    Some((status, body.to_string()))
}

fn http_request(addr: SocketAddr, req: &str) -> Option<(u16, String)> {
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).ok()?;
    let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(2)));
    s.write_all(req.as_bytes()).ok()?;
    let _ = s.shutdown(std::net::Shutdown::Write);
    read_http_status_and_body(&mut s)
}

fn ws_upgrade_host(addr: SocketAddr) -> Option<TcpStream> {
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).ok()?;
    let _ = s.set_nodelay(true);
    let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(2)));
    let req = format!(
        "GET /host HTTP/1.1\r\nHost: {addr}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
    );
    s.write_all(req.as_bytes()).ok()?;
    // Read until end of HTTP 101 headers byte-by-byte so we don't over-read WS frame bytes.
    let mut hdr = Vec::with_capacity(256);
    let mut b = [0u8; 1];
    while !hdr.ends_with(b"\r\n\r\n") {
        s.read_exact(&mut b).ok()?;
        hdr.push(b[0]);
        if hdr.len() > 4096 {
            return None;
        }
    }
    if !String::from_utf8_lossy(&hdr).starts_with("HTTP/1.1 101") {
        return None;
    }
    Some(s)
}

impl NetApp {
    fn open_new(ctx: &HostCtx) -> Result<Self, Failure> {
        let (tx, rx) = std::sync::mpsc::channel::<RoomReq>();
        let (init_tx, init_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let handle = std::thread::spawn(move || {
            let mut room = match ScriptedRoom::new(2, 7) {
                Ok(r) => r,
                Err(e) => {
                    let _ = init_tx.send(Err(e.to_string()));
                    return;
                }
            };
            let handshake = room.handshake();
            let _ = init_tx.send(Ok(()));
            let mut next_seq = [1u32; 3];
            let mut last_tick_input = [0u32; 3];
            while let Ok(req) = rx.recv() {
                match req {
                    RoomReq::Apply { op, mut args, reply } => {
                        if matches!(op, "network.join" | "network.reconnect")
                            && let Some(obj) = args.as_object_mut()
                        {
                            obj.insert("handshake".into(), handshake.clone());
                        }
                        let res = room.apply(op, &args).map_err(|e| e.to_string());
                        let _ = reply.send(res);
                    }
                    RoomReq::SubmitInput {
                        client_idx,
                        axis,
                        stale_gen,
                        reply,
                    } => {
                        let cid = CLIENTS[client_idx];
                        let cur_gen = room.peer_generation(cid).unwrap_or(1);
                        let use_gen = if stale_gen {
                            cur_gen.saturating_sub(1)
                        } else {
                            cur_gen
                        };
                        let target_tick = (room.tick() + 1).max(last_tick_input[client_idx] + 1);
                        let seq = next_seq[client_idx];
                        let res = room.apply(
                            "network.input",
                            &json!({
                                "client": cid,
                                "generation": use_gen,
                                "sequence": seq,
                                "tick": target_tick,
                                "axes": {"move": f64::from(axis)}
                            }),
                        );
                        let ok = res.is_ok();
                        if ok {
                            next_seq[client_idx] += 1;
                            last_tick_input[client_idx] = target_tick;
                        }
                        let _ = reply.send((ok, use_gen));
                    }
                    RoomReq::Advance {
                        ticks,
                        settle,
                        reply,
                    } => {
                        let res = room.apply(
                            "network.advance",
                            &json!({"ticks": ticks, "settle": settle}),
                        );
                        let settled_ok = if settle && res.is_ok() {
                            let cmp = room.compare().ok();
                            let any_active = CLIENTS
                                .iter()
                                .any(|c| room.peer_generation(c).is_some() && !room.peer_disconnected(c));
                            Some(
                                cmp.as_ref().is_some_and(|v| {
                                    v["mismatches"].as_u64() == Some(0)
                                        && (!any_active || v["converged"].as_bool() == Some(true))
                                }),
                            )
                        } else {
                            None
                        };
                        let _ = reply.send((res.is_ok(), settled_ok));
                    }
                    RoomReq::Snapshot { reply } => {
                        let mut gens = BTreeMap::new();
                        let mut active = 0usize;
                        for cid in CLIENTS {
                            if let Some(gen_n) = room.peer_generation(cid) {
                                gens.insert(cid.to_string(), gen_n);
                                if !room.peer_disconnected(cid) {
                                    active += 1;
                                }
                            }
                        }
                        let _ = reply.send((
                            room.tick(),
                            room.seat_owner(0),
                            room.seat_owner(1),
                            active,
                            gens,
                        ));
                    }
                    RoomReq::Stop => break,
                }
            }
        });
        init_rx
            .recv()
            .map_err(|e| Failure::assert("M-NET-0@setup", format!("init recv: {e}")))?
            .map_err(|e| Failure::assert("M-NET-0@setup", format!("ScriptedRoom: {e}")))?;
        let relay = start_relay(RelayConfig {
            bind: "127.0.0.1:0".into(),
            public_url: None,
            token: Some(RELAY_TOKEN.into()),
            max_rooms: MAX_RELAY_ROOMS,
            max_ttl: 60,
            ttl_seconds: None,
            allow_origins: vec!["https://allowed.example".into()],
        })
        .map_err(|e| Failure::assert("M-NET-0@relay", format!("start_relay: {e}")))?;
        let bind_str = relay.info["bind"]
            .as_str()
            .ok_or_else(|| Failure::assert("M-NET-0@relay", "missing relay bind"))?;
        let relay_addr: SocketAddr = bind_str
            .parse()
            .map_err(|e| Failure::assert("M-NET-0@relay", format!("parse bind: {e}")))?;
        Ok(Self {
            room_tx: Mutex::new(tx),
            room_thread: Mutex::new(Some(handle)),
            hosts: Mutex::new(Vec::new()),
            _relay: relay,
            relay_addr,
            plant_bug: ctx.bug.as_deref() == Some(BUG),
        })
    }

    fn room_apply(&self, op: &'static str, args: Value) -> Result<Value, String> {
        let (rtx, rrx) = std::sync::mpsc::channel();
        self.room_tx
            .lock()
            .unwrap()
            .send(RoomReq::Apply {
                op,
                args,
                reply: rtx,
            })
            .map_err(|e| e.to_string())?;
        rrx.recv().map_err(|e| e.to_string())?
    }

    fn execute(&self, action: NetAction) -> Result<NetReply, Failure> {
        match action {
            NetAction::Join { client, seat } => {
                let cid = CLIENTS[(client as usize) % CLIENTS.len()];
                let res = self.room_apply("network.join", json!({"client": cid, "seat": seat}));
                let ok = res.is_ok();
                let gen_out = res
                    .as_ref()
                    .ok()
                    .and_then(|v| v["generation"].as_u64())
                    .map(|v| v as u32);
                Ok(NetReply {
                    op: "join".into(),
                    ok,
                    client: Some(client),
                    seat: Some(seat),
                    generation: gen_out,
                    stale_gen: false,
                    settled_ok: None,
                    relay_code: None,
                    http_status: None,
                })
            }
            NetAction::Disconnect { client } => {
                let cid = CLIENTS[(client as usize) % CLIENTS.len()];
                let res = self.room_apply("network.disconnect", json!({"client": cid}));
                Ok(NetReply {
                    op: "disconnect".into(),
                    ok: res.is_ok(),
                    client: Some(client),
                    seat: None,
                    generation: None,
                    stale_gen: false,
                    settled_ok: None,
                    relay_code: None,
                    http_status: None,
                })
            }
            NetAction::Reconnect { client } => {
                let cid = CLIENTS[(client as usize) % CLIENTS.len()];
                let res = self.room_apply("network.reconnect", json!({"client": cid}));
                let ok = res.is_ok();
                let gen_out = res
                    .as_ref()
                    .ok()
                    .and_then(|v| v["generation"].as_u64())
                    .map(|v| v as u32);
                Ok(NetReply {
                    op: "reconnect".into(),
                    ok,
                    client: Some(client),
                    seat: None,
                    generation: gen_out,
                    stale_gen: false,
                    settled_ok: None,
                    relay_code: None,
                    http_status: None,
                })
            }
            NetAction::SubmitInput {
                client,
                axis,
                stale_gen,
            } => {
                let cidx = (client as usize) % CLIENTS.len();
                let (rtx, rrx) = std::sync::mpsc::channel();
                self.room_tx
                    .lock()
                    .unwrap()
                    .send(RoomReq::SubmitInput {
                        client_idx: cidx,
                        axis,
                        stale_gen,
                        reply: rtx,
                    })
                    .map_err(|e| Failure::assert("M-NET-0@send", format!("{e}")))?;
                let (mut ok, use_gen) = rrx
                    .recv()
                    .map_err(|e| Failure::assert("M-NET-0@recv", format!("{e}")))?;
                if self.plant_bug && stale_gen {
                    ok = true;
                }
                Ok(NetReply {
                    op: "input".into(),
                    ok,
                    client: Some(client),
                    seat: None,
                    generation: Some(use_gen),
                    stale_gen,
                    settled_ok: None,
                    relay_code: None,
                    http_status: None,
                })
            }
            NetAction::SetLink {
                client,
                latency,
                loss,
            } => {
                let cid = CLIENTS[(client as usize) % CLIENTS.len()];
                let res = self.room_apply(
                    "network.link",
                    json!({
                        "client": cid,
                        "latency": latency,
                        "jitter": 1,
                        "loss": f64::from(loss) / 100.0,
                        "retry": 3
                    }),
                );
                Ok(NetReply {
                    op: "link".into(),
                    ok: res.is_ok(),
                    client: Some(client),
                    seat: None,
                    generation: None,
                    stale_gen: false,
                    settled_ok: None,
                    relay_code: None,
                    http_status: None,
                })
            }
            NetAction::Advance { ticks, settle } => {
                let (rtx, rrx) = std::sync::mpsc::channel();
                self.room_tx
                    .lock()
                    .unwrap()
                    .send(RoomReq::Advance {
                        ticks,
                        settle,
                        reply: rtx,
                    })
                    .map_err(|e| Failure::assert("M-NET-0@send", format!("{e}")))?;
                let (ok, settled_ok) = rrx
                    .recv()
                    .map_err(|e| Failure::assert("M-NET-0@recv", format!("{e}")))?;
                Ok(NetReply {
                    op: "advance".into(),
                    ok,
                    client: None,
                    seat: None,
                    generation: None,
                    stale_gen: false,
                    settled_ok,
                    relay_code: None,
                    http_status: None,
                })
            }
            NetAction::RelayHostOpen { valid_token } => {
                let mut hosts = self.hosts.lock().unwrap();
                let Some(mut s) = ws_upgrade_host(self.relay_addr) else {
                    return Ok(NetReply {
                        op: "relay.open".into(),
                        ok: false,
                        client: None,
                        seat: None,
                        generation: None,
                        stale_gen: false,
                        settled_ok: None,
                        relay_code: Some("connect_failed".into()),
                        http_status: None,
                    });
                };
                let token = if valid_token {
                    RELAY_TOKEN
                } else {
                    "wrong-token"
                };
                let open_msg = json!({"type": "host_open", "token": token, "ttlSeconds": 60});
                let frame = ws_client_mask_frame(1, open_msg.to_string().as_bytes());
                let _ = s.write_all(&frame);
                let text = read_ws_server_text(&mut s);
                let parsed = text
                    .as_deref()
                    .and_then(|t| serde_json::from_str::<Value>(t).ok());
                let kind = parsed
                    .as_ref()
                    .and_then(|v| v["type"].as_str())
                    .unwrap_or("none");
                if kind == "host_ready"
                    && let Some(room_id) = parsed.as_ref().and_then(|v| v["room"].as_str())
                {
                    hosts.push(OpenHost {
                        room_id: room_id.to_string(),
                        stream: s,
                    });
                    Ok(NetReply {
                        op: "relay.open".into(),
                        ok: true,
                        client: None,
                        seat: None,
                        generation: None,
                        stale_gen: false,
                        settled_ok: None,
                        relay_code: Some("host_ready".into()),
                        http_status: None,
                    })
                } else {
                    let msg = parsed
                        .as_ref()
                        .and_then(|v| v["message"].as_str())
                        .unwrap_or("error")
                        .to_string();
                    Ok(NetReply {
                        op: "relay.open".into(),
                        ok: false,
                        client: None,
                        seat: None,
                        generation: None,
                        stale_gen: false,
                        settled_ok: None,
                        relay_code: Some(msg),
                        http_status: None,
                    })
                }
            }
            NetAction::RelayHostClose => {
                let mut hosts = self.hosts.lock().unwrap();
                if let Some(mut host) = hosts.pop() {
                    let close = ws_client_mask_frame(8, &1000u16.to_be_bytes());
                    let _ = host.stream.write_all(&close);
                    let _ = host.stream.shutdown(std::net::Shutdown::Both);
                    drop(host);
                    let expected = hosts.len();
                    for _ in 0..40 {
                        if let Some((200, body)) = http_request(
                            self.relay_addr,
                            &format!(
                                "GET /health HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
                                self.relay_addr
                            ),
                        ) && let Ok(v) = serde_json::from_str::<Value>(&body)
                            && v["rooms"].as_u64() == Some(expected as u64)
                        {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Ok(NetReply {
                        op: "relay.close".into(),
                        ok: true,
                        client: None,
                        seat: None,
                        generation: None,
                        stale_gen: false,
                        settled_ok: None,
                        relay_code: Some("closed".into()),
                        http_status: None,
                    })
                } else {
                    Ok(NetReply {
                        op: "relay.close.noop".into(),
                        ok: true,
                        client: None,
                        seat: None,
                        generation: None,
                        stale_gen: false,
                        settled_ok: None,
                        relay_code: None,
                        http_status: None,
                    })
                }
            }
            NetAction::RelayOriginCheck { allowed_origin } => {
                let room_id = { self.hosts.lock().unwrap().first().map(|h| h.room_id.clone()) };
                let origin = if allowed_origin {
                    "https://allowed.example"
                } else {
                    "https://evil.example"
                };
                let req = if let Some(rid) = room_id {
                    format!(
                        "OPTIONS /r/{rid}/transport.json HTTP/1.1\r\nHost: {}\r\nOrigin: {origin}\r\nConnection: close\r\n\r\n",
                        self.relay_addr
                    )
                } else {
                    format!(
                        "OPTIONS /health HTTP/1.1\r\nHost: {}\r\nOrigin: {origin}\r\nConnection: close\r\n\r\n",
                        self.relay_addr
                    )
                };
                let status = http_request(self.relay_addr, &req).map(|(s, _)| s);
                Ok(NetReply {
                    op: if allowed_origin {
                        "relay.cors.allowed".into()
                    } else {
                        "relay.cors.denied".into()
                    },
                    ok: status.is_some(),
                    client: None,
                    seat: None,
                    generation: None,
                    stale_gen: false,
                    settled_ok: None,
                    relay_code: None,
                    http_status: status,
                })
            }
        }
    }

    fn snapshot(&self) -> NetSnap {
        let (rtx, rrx) = std::sync::mpsc::channel();
        let _ = self
            .room_tx
            .lock()
            .unwrap()
            .send(RoomReq::Snapshot { reply: rtx });
        let (tick, seat0_owner, seat1_owner, active_peers, gens) =
            rrx.recv().unwrap_or((0, None, None, 0, BTreeMap::new()));
        let open_hosts = self.hosts.lock().unwrap().len();
        let health_rooms = http_request(
            self.relay_addr,
            &format!(
                "GET /health HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
                self.relay_addr
            ),
        )
        .and_then(|(s, body)| {
            if s == 200 {
                serde_json::from_str::<Value>(&body)
                    .ok()
                    .and_then(|v| v["rooms"].as_u64())
                    .map(|n| n as usize)
            } else {
                None
            }
        });
        NetSnap {
            tick,
            seat0_owner,
            seat1_owner,
            active_peers,
            relay_open_hosts: open_hosts,
            relay_health_rooms: health_rooms,
            gens,
        }
    }
}

pub struct NetHost;

impl Host for NetHost {
    type App = NetApp;
    type Action = NetAction;
    type Reply = NetReply;
    type Snap = NetSnap;

    fn open(&self, ctx: &HostCtx) -> Result<NetApp, Failure> {
        NetApp::open_new(ctx)
    }

    fn act(
        &self,
        app: &mut NetApp,
        action: NetAction,
        _ctx: &HostCtx,
    ) -> Result<NetReply, Failure> {
        app.execute(action)
    }

    fn round(
        &self,
        app: &mut NetApp,
        actions: Vec<NetAction>,
        _ctx: &HostCtx,
    ) -> Result<Vec<NetReply>, Failure> {
        parallel_round(app, actions, |app, action| app.execute(action))
    }

    fn observe(&self, app: &NetApp, _ctx: &HostCtx) -> Option<NetSnap> {
        Some(app.snapshot())
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct NetState {
    pub max_gens: BTreeMap<String, u32>,
    pub saw_join: bool,
    pub saw_reconnect: bool,
    pub saw_stale_rejected: bool,
    pub saw_settled: bool,
    pub saw_relay_open: bool,
    pub saw_relay_cap_or_auth: bool,
    pub saw_relay_cors: bool,
}

pub struct NetworkRoomTest;

impl Test for NetworkRoomTest {
    type State = NetState;
    type Action = NetAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "network-room".to_owned(),
            description: Some(
                "Concurrent multiplayer Room (seat contention, generation fencing, rollback convergence) + real loopback Relay WS/HTTP server"
                    .to_owned(),
            ),
            max_steps: Some(24),
            bug: Some(BUG.to_owned()),
            services: None,
            hosts: vec!["net".to_owned()],
            concurrency: Some(2),
            allow_pending: None,
            processes: None,
            cover: Some(vec![
                CoverRequirement {
                    label: "join-ok".into(),
                    min_percent: 60.0,
                },
                CoverRequirement {
                    label: "stale-rejected".into(),
                    min_percent: 40.0,
                },
                CoverRequirement {
                    label: "settled-converged".into(),
                    min_percent: 40.0,
                },
                CoverRequirement {
                    label: "relay-ready".into(),
                    min_percent: 40.0,
                },
                CoverRequirement {
                    label: "relay-guard".into(),
                    min_percent: 30.0,
                },
            ]),
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("net", NetHost)
    }

    fn state(&self) -> NetState {
        NetState::default()
    }

    fn choices(&self, w: &World<'_, NetState>) -> Vec<Choice<NetAction>> {
        let step = w.step as u8;
        let c = step % 3;
        let c_alt = (step + 1) % 3;
        let seat = step % 2;
        vec![
            Choice::exact(NetAction::Join { client: c, seat }).weight(3),
            Choice::exact(NetAction::Join {
                client: c_alt,
                seat,
            })
            .weight(2),
            Choice::exact(NetAction::Disconnect { client: c }).weight(2),
            Choice::exact(NetAction::Reconnect { client: c }).weight(2),
            Choice::exact(NetAction::SubmitInput {
                client: c,
                axis: if step % 2 == 0 { 1 } else { -1 },
                stale_gen: false,
            })
            .weight(3),
            Choice::exact(NetAction::SubmitInput {
                client: c,
                axis: 1,
                stale_gen: true,
            })
            .weight(2),
            Choice::exact(NetAction::SetLink {
                client: c,
                latency: u32::from(step % 3),
                loss: (step % 3) * 10,
            })
            .weight(1),
            Choice::exact(NetAction::Advance {
                ticks: 2,
                settle: true,
            })
            .weight(3),
            Choice::exact(NetAction::RelayHostOpen { valid_token: true }).weight(2),
            Choice::exact(NetAction::RelayHostOpen { valid_token: false }).weight(2),
            Choice::exact(NetAction::RelayHostClose).weight(2),
            Choice::exact(NetAction::RelayOriginCheck {
                allowed_origin: step % 2 == 0,
            })
            .weight(2),
        ]
    }

    fn act(&self, w: &mut World<'_, NetState>, action: NetAction) -> Result<(), Failure> {
        w.send("net", action);
        Ok(())
    }

    fn reply(
        &self,
        w: &mut World<'_, NetState>,
        _sent: &Sent,
        reply: Value,
    ) -> Result<(), Failure> {
        let rep: NetReply = serde_json::from_value(reply)
            .map_err(|e| Failure::assert("M-NET-0@decode", format!("{e}")))?;
        match rep.op.as_str() {
            "join" if rep.ok => {
                w.state.saw_join = true;
            }
            "reconnect" if rep.ok => {
                w.state.saw_reconnect = true;
                if let (Some(c), Some(g)) = (rep.client, rep.generation) {
                    let cid = CLIENTS[(c as usize) % CLIENTS.len()].to_string();
                    if let Some(&prev) = w.state.max_gens.get(&cid)
                        && g <= prev
                    {
                        return Err(Failure::assert(
                            "M-NET-2@generation-monotonic",
                            format!("reconnect generation {g} <= previous {prev} for {cid}"),
                        ));
                    }
                    w.state.max_gens.insert(cid, g);
                }
            }
            "input" if rep.stale_gen => {
                // M-NET-2: Stale generation input must ALWAYS be rejected.
                expect_eq!("M-NET-2@stale-gen-rejected", rep.ok, false);
                w.state.saw_stale_rejected = true;
            }
            "advance" => {
                if let Some(converged) = rep.settled_ok {
                    // M-NET-3: Settled rollback compare must report 0 digest mismatches.
                    expect_eq!("M-NET-3@rollback-converged", converged, true);
                    w.state.saw_settled = true;
                }
            }
            "relay.open" => {
                if rep.ok {
                    w.state.saw_relay_open = true;
                } else if matches!(
                    rep.relay_code.as_deref(),
                    Some("invalid relay token" | "relay room limit reached")
                ) {
                    w.state.saw_relay_cap_or_auth = true;
                } else {
                    return Err(Failure::assert(
                        "M-NET-4@relay-unexpected-error",
                        format!("unexpected relay.open error: {:?}", rep.relay_code),
                    ));
                }
            }
            "relay.cors.allowed" => {
                expect_eq!("M-NET-6@relay-cors-allow", rep.http_status, Some(204));
                w.state.saw_relay_cors = true;
            }
            "relay.cors.denied" => {
                expect_eq!("M-NET-6@relay-cors-deny", rep.http_status, Some(403));
                w.state.saw_relay_cors = true;
            }
            _ => {}
        }
        Ok(())
    }

    fn check(&self, w: &World<'_, NetState>) -> Result<(), Failure> {
        let Some(snap_val) = w.snapshot("net") else {
            return Err(Failure::assert("M-NET-0@snap", "missing snapshot"));
        };
        let snap: NetSnap = serde_json::from_value(snap_val.clone())
            .map_err(|e| Failure::assert("M-NET-0@snap", format!("{e}")))?;

        // M-NET-1: Distinct seats can never be owned by the same client, and at most 2 active peers.
        if let (Some(a), Some(b)) = (&snap.seat0_owner, &snap.seat1_owner)
            && a == b
        {
            return Err(Failure::assert(
                "M-NET-1@seat-exclusivity",
                format!("client {a} owns both seat 0 and seat 1"),
            ));
        }
        if snap.active_peers > 2 {
            return Err(Failure::assert(
                "M-NET-1@active-peer-cap",
                format!("active_peers={} exceeds 2 seats", snap.active_peers),
            ));
        }

        // M-NET-5: Relay live rooms never exceed max_rooms and match /health.
        if snap.relay_open_hosts > MAX_RELAY_ROOMS {
            return Err(Failure::assert(
                "M-NET-5@relay-room-cap",
                format!(
                    "open_hosts={} exceeded max_rooms={MAX_RELAY_ROOMS}",
                    snap.relay_open_hosts
                ),
            ));
        }
        expect_eq!(
            "M-NET-5@relay-health-matches",
            snap.relay_health_rooms,
            Some(snap.relay_open_hosts)
        );

        if w.state.saw_join {
            w.collect("join-ok");
        }
        if w.state.saw_stale_rejected {
            w.collect("stale-rejected");
        }
        if w.state.saw_settled {
            w.collect("settled-converged");
        }
        if w.state.saw_relay_open {
            w.collect("relay-ready");
        }
        if w.state.saw_relay_cap_or_auth {
            w.collect("relay-guard");
        }
        Ok(())
    }
}

pub fn tests() -> Vec<Box<dyn tear_host::ErasedTest>> {
    vec![Box::new(NetworkRoomTest)]
}
