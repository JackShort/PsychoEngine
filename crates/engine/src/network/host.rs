//! Runtime transport contract for local network games. Only this module owns
//! seat resolution, the authoritative clock and the peer protocol. An adapter
//! receives and returns bytes and never obtains an authoring session.
use super::*;
use journal::Network;
use std::{
    io::{self, BufRead, Read, Write},
    process::{Command as Process, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

/// Untrusted inbound message. Only the holder of the corresponding invitation
/// can submit a command. Read requests are limited to the sealed player files.
pub enum HostRequest {
    Message {
        invitation: String,
        body: Vec<u8>,
    },
    Read {
        invitation: Option<String>,
        path: String,
    },
    Invalid,
}
pub struct HostReply {
    pub status: u16,
    pub content_type: &'static str,
    pub body: Arc<[u8]>,
}
impl HostReply {
    pub(super) fn json(status: u16, value: Value) -> Self {
        Self {
            status,
            content_type: "application/json",
            body: value.to_string().into_bytes().into(),
        }
    }
    fn invalid() -> Self {
        Self::json(
            404,
            json!({"message":"The host could not find this room or invitation."}),
        )
    }
}
/// An adapter controls framing and I/O only. Return None on a receive timeout.
/// Keep send nonblocking and bound inbound queues. Tickets correlate replies
/// and must never carry a mutable world or a connection to the authoring API.
pub trait HostTransport {
    type Ticket;
    fn name(&self) -> &str;
    fn address(&self) -> String;
    fn ws_address(&self) -> Option<String> {
        None
    }
    fn room_id(&self) -> Option<String> {
        None
    }
    fn receive(&mut self, wait: Duration) -> Result<Option<(Self::Ticket, HostRequest)>>;
    fn respond(&mut self, ticket: Self::Ticket, reply: HostReply);
    fn supports_push(&self) -> bool {
        false
    }
    fn has_subscriber(&self, _invitation: &str) -> bool {
        false
    }
    fn rekey_subscriber(&mut self, _old_invitation: &str, _new_invitation: &str) {}
    fn push(&mut self, _invitation: &str, _reply: HostReply) -> bool {
        false
    }
}

#[derive(Serialize, Deserialize)]
struct Invitation {
    client: String,
    generation: u32,
    key: String,
    #[serde(skip)]
    retry: Option<(String, String, Value)>,
    #[serde(skip)]
    synced_tick: Option<u32>,
    #[serde(skip)]
    synced_clock: Option<Value>,
}
#[derive(Serialize, Deserialize)]
struct Startup {
    root: PathBuf,
    session: String,
    actor: String,
    network: String,
    path: String,
    transport: String,
    package: Option<String>,
    listener: String,
    ttl: u32,
    presentation: bool,
    #[serde(default)]
    bind: Option<String>,
    #[serde(default)]
    public_url: Option<String>,
    #[serde(default)]
    allow_origins: Vec<String>,
    #[serde(default)]
    relay: Option<String>,
    #[serde(default)]
    relay_token: Option<String>,
    seats: Vec<Invitation>,
}
fn settings(db: &Db, s: &Session, n: &Network, a: &Value) -> Result<(Startup, Value)> {
    ensure!(!n.room.closed, "network is closed");
    let transport: String = a.opt("transport").unwrap_or("http").into();
    let max_ttl = if matches!(transport.as_str(), "ws" | "relay") {
        3600
    } else {
        900
    };
    let ttl = a.int("ttlSeconds", 120)?;
    ensure!(
        (5..=max_ttl).contains(&ttl),
        "listener TTL is 5 to {max_ttl} seconds"
    );
    let ids = a["clients"]
        .as_array()
        .context("provide a list of already joined clients")?;
    ensure!(
        (1..=8).contains(&ids.len()),
        "choose one to eight clients"
    );
    let mut seats = Vec::new();
    let mut keys = json!({});
    for v in ids {
        let id = v.as_str().context("expected a client ID")?;
        let p = n.room.peer(id)?;
        ensure!(
            p.status.is_none() && keys.get(id).is_none(),
            "duplicate or disconnected browser client"
        );
        let key = store::token(&db.sql, "peer")?;
        keys[id] = json!(key);
        seats.push(Invitation {
            client: id.into(),
            generation: p.generation,
            key,
            retry: None,
            synced_tick: None,
            synced_clock: None,
        });
    }
    let bind = a.opt("bind").map(str::to_owned);
    let public_url = a.opt("publicUrl").map(str::to_owned);
    let relay = a.opt("relay").map(str::to_owned);
    let relay_token = a.opt("relayToken").map(str::to_owned);
    let mut allow_origins = Vec::new();
    if let Some(list) = a.get("allowOrigins") {
        let arr = list.as_array().context("allowOrigins must be an array")?;
        ensure!(arr.len() <= 16, "at most 16 allowed origins");
        for item in arr {
            let origin = item
                .as_str()
                .context("each allowOrigins entry must be a string")?;
            ensure!(
                (origin.starts_with("http://") || origin.starts_with("https://"))
                    && origin.len() <= 256
                    && !origin.chars().any(|c| c.is_control() || c.is_whitespace()),
                "invalid allowOrigins entry"
            );
            allow_origins.push(origin.to_owned());
        }
    }
    let init = Startup {
        root: db.root.clone(),
        session: s.id.clone(),
        actor: s.actor.clone(),
        network: n.id.clone(),
        path: store::token(&db.sql, "loopback")?,
        listener: store::token(&db.sql, "listener")?,
        ttl,
        presentation: a.flag("presentation") || a.get("package").is_some(),
        transport,
        package: a.opt("package").map(str::to_owned),
        bind,
        public_url,
        allow_origins,
        relay,
        relay_token,
        seats,
    };
    Ok((init, keys))
}
pub(super) fn listen(db: &Db, s: &Session, n: &Network, a: &Value) -> Result<Value> {
    let (init, keys) = settings(db, s, n, a)?;
    ensure!(
        matches!(init.transport.as_str(), "http" | "tcp-json" | "ws" | "relay"),
        "choose http, tcp-json, ws or relay for the built-in listener"
    );
    ensure!(
        init.transport != "tcp-json" || !init.presentation,
        "TCP carries simulation messages. Choose http, ws or relay for a browser game."
    );
    ensure!(
        init.transport == "ws"
            || (init.bind.is_none() && init.public_url.is_none() && init.allow_origins.is_empty()),
        "bind, publicUrl and allowOrigins are supported only with transport ws"
    );
    ensure!(
        init.transport == "relay" || (init.relay.is_none() && init.relay_token.is_none()),
        "relay and relayToken are supported only with transport relay"
    );
    if init.transport == "relay" {
        let url = init
            .relay
            .as_deref()
            .context("transport relay requires a ws:// or wss:// relay URL")?;
        rfc6455::WsUrl::parse(url)?;
    }
    let mut child = Process::new(std::env::current_exe()?)
        .arg("__network")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    child
        .stdin
        .take()
        .context("cannot start transport worker")?
        .write_all(&serde_json::to_vec(&init)?)?;
    let stdout = child
        .stdout
        .take()
        .context("no transport listener status")?;
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = io::BufReader::new(stdout).read_line(&mut line);
        let _ = tx.send(line);
    });
    let line = match rx.recv_timeout(Duration::from_secs(30)) {
        Ok(line) => line,
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            bail!("local transport listener timed out");
        }
    };
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    let mut ready: Value =
        serde_json::from_str(&line).context("local transport listener failed to start")?;
    ensure!(
        ready["ready"] == true,
        "local transport listener unavailable: {}",
        ready["message"]
    );
    ready["invitations"] = keys;
    Ok(ready)
}

fn peer_message(
    data: &Value,
    db: &Db,
    s: &Session,
    n: &mut Network,
    seat: &mut Invitation,
) -> Result<Value> {
    let generation = seat.generation;
    let peer = n.room.peer(&seat.client)?;
    ensure!(
        peer.generation == generation,
        "Your seat has been reassigned. Ask the host for a new invitation."
    );
    let id = &world::digest(seat.client.as_bytes())[..16];
    let request = |suffix: &str| format!("network/{}/{}/{}/{}", n.id, id, generation, suffix);
    match data.text("op")? {
        "sync" => {
            if let Some(handshake) = data.get("handshake") {
                ensure!(
                    handshake == &n.room.config.handshake(),
                    "incompatible build handshake"
                );
            }
            let after = data
                .get("after")
                .map(|_| data.int("after", 0))
                .transpose()?;
            let mut result = n.room.sync(&seat.client, generation, after)?;
            let clock = pace::status(&db.sql, &n.id)?;
            result["clock"] = clock.clone();
            result["network"] = json!(n.id);
            if let Some(to) = result.get("to").and_then(Value::as_u64).and_then(|v| u32::try_from(v).ok()) {
                seat.synced_tick = Some(to);
                seat.synced_clock = Some(clock);
            }
            Ok(result)
        }
        "input" => {
            ensure!(peer.status.is_none(), "reconnect before sending input");
            let seq = data.int("sequence", 0)?;
            let mut args = json!({"session":s.id,"network":n.id,"client":seat.client,"generation":generation,
                "requestKey":request(&seq.to_string()),"sequence":seq});
            for k in ["input", "command", "condition", "tick"] {
                if let Some(v) = data.get(k) {
                    args[k] = v.clone()
                }
            }
            n.submit(db, s, "network.input", &args)
        }
        "disconnect" => {
            // A lost reply can be re-read before the seat reconnects.
            let args = json!({"session":s.id,"network":n.id,"client":seat.client,
                "generation":generation,"requestKey":request("leave")});
            let res = n.submit(db, s, "network.disconnect", &args)?;
            seat.synced_tick = None;
            seat.synced_clock = None;
            Ok(res)
        }
        "rejoin" => {
            let nonce = error::id(data.text("attempt")?)?.to_owned();
            ensure!(peer.status.is_some(), "This seat is already active.");
            ensure!(
                data["handshake"] == n.room.config.handshake(),
                "incompatible build handshake"
            );
            let next = store::token(&db.sql, "peer")?;
            let args = json!({"session":s.id,"network":n.id,"client":seat.client,
                "handshake":data["handshake"],"requestKey":request("return")});
            let info = n.submit(db, s, "network.reconnect", &args)?;
            let result = json!({"client":seat.client,"seat":info["seat"],"generation":info["generation"],
                "ack":info["baseline"]["ack"],"invitation":next});
            seat.retry = Some((world::digest(seat.key.as_bytes()), nonce, result.clone()));
            seat.key = next;
            seat.generation = info.int("generation", 0)?;
            seat.synced_tick = None;
            seat.synced_clock = None;
            Ok(result)
        }
        _ => bail!("unsupported peer message"),
    }
}

fn push_updates<T: HostTransport>(
    db: &Db,
    network: &Network,
    seats: &mut [Invitation],
    adapter: &mut T,
) -> Result<()> {
    let clock = pace::status(&db.sql, &network.id)?;
    for seat in seats.iter_mut() {
        let Some(last) = seat.synced_tick else {
            continue;
        };
        if !adapter.has_subscriber(&seat.key) {
            continue;
        }
        let Ok(peer) = network.room.peer(&seat.client) else {
            continue;
        };
        if peer.status.is_some() || peer.generation != seat.generation {
            continue;
        }
        let confirmed = peer.confirmed.state.tick;
        let clock_changed = seat.synced_clock.as_ref() != Some(&clock);
        if confirmed <= last && !clock_changed {
            continue;
        }
        let Ok(mut delta) = network.room.sync(&seat.client, seat.generation, Some(last)) else {
            continue;
        };
        delta["clock"] = clock.clone();
        delta["network"] = json!(network.id);
        if adapter.push(&seat.key, HostReply::json(200, delta)) {
            seat.synced_tick = Some(confirmed);
            seat.synced_clock = Some(clock.clone());
        }
    }
    Ok(())
}

fn dispatch(
    req: HostRequest,
    db: &Db,
    s: &Session,
    n: &mut Network,
    seats: &mut [Invitation],
    files: &package::Media,
) -> (HostReply, Option<(String, String)>) {
    match req {
        HostRequest::Invalid => (HostReply::invalid(), None),
        HostRequest::Read { invitation, path } => {
            let active = seats.iter().any(|i| {
                Some(i.key.as_str()) == invitation.as_deref()
                    && n.room
                        .peer(&i.client)
                        .is_ok_and(|p| p.status.is_none() && p.generation == i.generation)
            });
            let reply = match files.get(&path, active) {
                Some((status, content_type, body)) => HostReply {
                    status,
                    content_type,
                    body,
                },
                None => HostReply::invalid(),
            };
            (reply, None)
        }
        HostRequest::Message { invitation, body } => {
            if body.len() > 32768 || invitation.len() > 128 {
                return (HostReply::invalid(), None);
            }
            let Ok(data) = serde_json::from_slice::<Value>(&body) else {
                return (HostReply::invalid(), None);
            };
            let Some(seat) = seats.iter_mut().find(|i| i.key == invitation) else {
                // Rejoining rotates the invitation. Replay just the transition
                // receipt when the identical request lost its first reply.
                if data["op"] == "rejoin" {
                    let hash = world::digest(invitation.as_bytes());
                    for entry in seats {
                        if let Some((old, nonce, result)) = &entry.retry
                            && old == &hash
                            && data["attempt"] == *nonce
                            && data["handshake"] == n.room.config.handshake()
                            && n.room.peer(&entry.client).is_ok_and(|p| {
                                p.generation == entry.generation && p.status.is_none()
                            })
                        {
                            return (HostReply::json(200, result.clone()), None);
                        }
                    }
                }
                return (HostReply::invalid(), None);
            };
            let old_key = seat.key.clone();
            match peer_message(&data, db, s, n, seat) {
                Ok(value) => {
                    let rotated = if seat.key != old_key {
                        Some((old_key, seat.key.clone()))
                    } else {
                        None
                    };
                    (HostReply::json(200, value), rotated)
                }
                Err(e) => (HostReply::json(400, json!({"message":e.to_string()})), None),
            }
        }
    }
}

fn drive<T: HostTransport>(
    init: Startup,
    mut adapter: T,
    ready: impl FnOnce(&Db, &Session, Value) -> Result<()>,
) -> Result<()> {
    let db = Db::open(&init.root, &init.actor)?;
    let session = || -> Result<Session> {
        let s = db.session(&init.actor, &init.session)?;
        s.require("execute")?;
        Ok(s)
    };
    let mut seats = init.seats;
    let s = session()?;
    let mut network = Network::load(&db, &s, &init.network)?;
    ensure!(!network.room.closed, "network closed");
    let files = package::Media::new(
        &db,
        &network.room.config,
        init.presentation,
        init.package.as_deref(),
    )?;
    let mut result = json!({"ready":true,"url":adapter.address(),"transport":adapter.name(),
        "presentation":init.presentation,"playable":init.package.is_some(),"package":init.package,"packageSha256":files.seal,
        "ttlSeconds":init.ttl,"expiresAt":store::now()+i64::from(init.ttl),
        "handshake":network.room.config.handshake(),"authority":"host","listener":init.listener});
    if let Some(ws_url) = adapter.ws_address() {
        result["wsUrl"] = json!(ws_url);
    }
    if let Some(room) = adapter.room_id() {
        result["room"] = json!(room);
    }
    ready(&db, &s, result)?;
    let until = Instant::now() + Duration::from_secs(init.ttl as u64);
    let mut pacer = pace::Pacer::new(&init.listener);
    while Instant::now() < until {
        let Ok(s) = session() else { break };
        network.refresh(&db, &s)?;
        if network.room.closed {
            break;
        }
        let wait = pacer.poll(&db, &s, &mut network)?;
        if adapter.supports_push() {
            push_updates(&db, &network, &mut seats, &mut adapter)?;
        }
        let Some((ticket, req)) = adapter.receive(wait)? else {
            continue;
        };
        let ended = || {
            HostReply::json(
                410,
                json!({"message":"The host ended this game. Ask for a new invitation."}),
            )
        };
        let Ok(s) = session() else {
            adapter.respond(ticket, ended());
            break;
        };
        network.refresh(&db, &s)?;
        if network.room.closed || Instant::now() >= until {
            adapter.respond(ticket, ended());
            break;
        }
        let (reply, rotated) = dispatch(req, &db, &s, &mut network, &mut seats, &files);
        adapter.respond(ticket, reply);
        if let Some((old_key, new_key)) = rotated {
            adapter.rekey_subscriber(&old_key, &new_key);
        }
    }
    Ok(())
}

/// Embedders can drive the same authority over a private local channel.
/// Pass the arguments of network.listen and a live session with execute
/// rights. The callback receives the private invitation map once. This call
/// blocks until room closure, session expiry or the listener deadline.
pub fn run_local_host<T: HostTransport>(
    db: &Db,
    s: &Session,
    args: &Value,
    adapter: T,
    ready: impl FnOnce(Value) -> Result<()>,
) -> Result<()> {
    s.require("execute")?;
    let n = Network::load(db, s, args.text("network")?)?;
    let (init, keys) = settings(db, s, &n, args)?;
    drop(n);
    drive(init, adapter, |db, s, mut result| {
        let sql = store::transaction(&db.sql)?;
        store::check_active(&sql, s)?;
        pace::register(&sql, args.text("network")?, &result)?;
        sql.commit()?;
        result["invitations"] = keys;
        ready(result)
    })
}

pub fn serve() -> Result<()> {
    let init: Startup = serde_json::from_reader(io::stdin().take(32768))?;
    let ready = |_: &Db, _: &Session, result: Value| -> Result<()> {
        println!("{result}");
        io::stdout().flush()?;
        Ok(())
    };
    let result = (|| match init.transport.as_str() {
        "http" => {
            let http = http::Http::new(&init.path)?;
            drive(init, http, ready)
        }
        "ws" => {
            let ws = ws::WsHost::new(
                &init.path,
                init.bind.as_deref(),
                init.public_url.as_deref(),
                init.allow_origins.clone(),
            )?;
            drive(init, ws, ready)
        }
        "relay" => {
            let url = init
                .relay
                .as_deref()
                .context("transport relay requires a relay URL")?;
            let relay_host =
                relay_client::RelayHost::connect(url, init.relay_token.as_deref(), init.ttl)?;
            drive(init, relay_host, ready)
        }
        "tcp-json" => drive(init, tcp::JsonLines::new()?, ready),
        _ => bail!("unknown built-in listener"),
    })();
    if let Err(e) = result {
        let _ = writeln!(
            io::stdout(),
            "{}",
            json!({"ready":false,"message":e.to_string()})
        );
    }
    Ok(())
}
