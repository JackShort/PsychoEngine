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
pub(super) const BINARY_DELTA_MIME: &str = "application/x-pe-delta-b1";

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
    pub(super) fn binary(bytes: Vec<u8>) -> Self {
        Self {
            status: 200,
            content_type: BINARY_DELTA_MIME,
            body: bytes.into(),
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
    /// Push a tick delta that the client can afford to miss: it names the
    /// interval it covers, and a client that sees a gap asks again on the
    /// reliable channel. A transport without datagrams sends it reliably.
    fn push_unreliable(&mut self, invitation: &str, reply: HostReply) -> bool {
        self.push(invitation, reply)
    }
    /// Where browsers open a datagram session, if this transport has one.
    fn datagram_address(&self) -> Option<Value> {
        None
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct Invitation {
    pub(super) client: String,
    pub(super) generation: u32,
    pub(super) key: String,
    /// Set on a promoted standby: the digest of the invitation the previous
    /// host issued. `key` is an unguessable placeholder until the player
    /// presents the invitation that matches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) adopted: Option<String>,
    #[serde(skip)]
    pub(super) retry: Option<(String, String, Value)>,
    #[serde(skip)]
    pub(super) synced_tick: Option<u32>,
    #[serde(skip)]
    pub(super) synced_clock: Option<Value>,
    #[serde(skip)]
    pub(super) synced_roster_rev: Option<u64>,
    #[serde(skip)]
    pub(super) binary_delta: bool,
}
#[derive(Serialize, Deserialize)]
pub(super) struct Startup {
    pub(super) root: PathBuf,
    pub(super) session: String,
    pub(super) actor: String,
    pub(super) network: String,
    path: String,
    transport: String,
    pub(super) package: Option<String>,
    pub(super) listener: String,
    pub(super) ttl: u32,
    presentation: bool,
    #[serde(default)]
    bind: Option<String>,
    #[serde(default)]
    public_url: Option<String>,
    #[serde(default)]
    allow_origins: Vec<String>,
    /// Diagnostic loss in percent when the listener has a datagram port.
    #[serde(default)]
    datagram: Option<u32>,
    #[serde(default)]
    relay: Option<String>,
    #[serde(default)]
    relay_token: Option<String>,
    #[serde(default)]
    pub(super) lobby: lobby::LobbyConfig,
    pub(super) seats: Vec<Invitation>,
    /// The token a standby presents to follow this room's journal.
    #[serde(default)]
    pub(super) standby_key: Option<String>,
    /// Present on a standby worker: the host it follows.
    #[serde(default)]
    pub(super) follow: Option<standby::Follow>,
    /// Present once a standby has taken a room over.
    #[serde(default)]
    pub(super) adoption: Option<standby::Adoption>,
}
/// Where a listener is reachable. `network.listen` and `network.standby`
/// accept the same options.
struct Endpoint {
    transport: String,
    ttl: u32,
    bind: Option<String>,
    public_url: Option<String>,
    allow_origins: Vec<String>,
    relay: Option<String>,
    relay_token: Option<String>,
    datagram: Option<u32>,
}
impl Endpoint {
    /// `long` is the lifetime bound of a dedicated server, which no
    /// operator renews.
    fn read(a: &Value, default: &str, long: Option<u32>) -> Result<Self> {
        let transport: String = a.opt("transport").unwrap_or(default).into();
        let max_ttl = if matches!(transport.as_str(), "ws" | "relay") {
            long.unwrap_or(3600)
        } else {
            900
        };
        let ttl = a.int("ttlSeconds", 120)?;
        ensure!(
            (5..=max_ttl).contains(&ttl),
            "listener TTL is 5 to {max_ttl} seconds"
        );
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
        // Datagrams ride next to the direct WebSocket listener. A relay
        // forwards WebSocket frames only.
        let datagram = if a.flag("datagram") {
            ensure!(transport == "ws", "datagram needs the ws transport");
            let loss = a.int("datagramLoss", 0)?;
            ensure!(loss <= 90, "datagramLoss is 0 to 90 percent");
            Some(loss)
        } else {
            ensure!(
                a.get("datagramLoss").is_none(),
                "datagramLoss needs datagram:true"
            );
            None
        };
        Ok(Self {
            transport,
            ttl,
            datagram,
            bind: a.opt("bind").map(str::to_owned),
            public_url: a.opt("publicUrl").map(str::to_owned),
            allow_origins,
            relay: a.opt("relay").map(str::to_owned),
            relay_token: a.opt("relayToken").map(str::to_owned),
        })
    }
}
fn settings(
    db: &Db,
    s: &Session,
    n: &Network,
    a: &Value,
    dedicated: Option<lobby::Dedicated>,
) -> Result<(Startup, Value)> {
    ensure!(!n.room.closed, "network is closed");
    let endpoint = Endpoint::read(a, "http", dedicated.as_ref().map(|_| DEDICATED_TTL))?;
    let standby_key = if a.flag("standby") {
        ensure!(
            matches!(endpoint.transport.as_str(), "ws" | "relay"),
            "a standby follows a ws or relay listener"
        );
        Some(store::token(&db.sql, "stby")?)
    } else {
        None
    };

    let explicit_code = a
        .opt("joinCode")
        .map(lobby::validate_join_code)
        .transpose()?;
    let explicit_max_spec = a
        .get("maxSpectators")
        .map(|_| a.int("maxSpectators", 0))
        .transpose()?;
    if let Some(n_spec) = explicit_max_spec {
        ensure!(
            n_spec as usize <= lobby::MAX_SPECTATORS_CAP,
            "maxSpectators must be 0 to {}",
            lobby::MAX_SPECTATORS_CAP
        );
    }
    let auto_start_ticks = a
        .get("autoStartTicks")
        .map(|_| a.int("autoStartTicks", 0))
        .transpose()?;
    if let Some(ticks) = auto_start_ticks {
        ensure!(
            (1..=3600).contains(&ticks),
            "autoStartTicks must be 1 to 3600 ticks"
        );
    }
    let min_ready = a
        .get("minReady")
        .map(|_| a.int("minReady", 0))
        .transpose()?
        .map(|v| v as usize);
    if let Some(m) = min_ready {
        ensure!(
            (1..=n.room.config.seats.len()).contains(&m),
            "minReady must be 1 to {}",
            n.room.config.seats.len()
        );
    }
    let lobby_enabled = a.flag("lobby")
        || explicit_code.is_some()
        || explicit_max_spec.is_some_and(|n_spec| n_spec > 0);
    let join_code = if lobby_enabled {
        Some(explicit_code.unwrap_or_else(lobby::generate_join_code))
    } else {
        None
    };
    let max_spectators = if lobby_enabled {
        explicit_max_spec
            .map(|n_spec| n_spec as usize)
            .unwrap_or(lobby::DEFAULT_MAX_SPECTATORS)
    } else {
        0
    };
    let lobby_cfg = lobby::LobbyConfig {
        enabled: lobby_enabled,
        join_code,
        max_spectators,
        auto_start_ticks,
        min_ready,
        dedicated,
    };

    let empty_clients = Vec::new();
    let ids = if let Some(val) = a.get("clients") {
        val.as_array()
            .context("provide a list of already joined clients")?
    } else if lobby_enabled {
        &empty_clients
    } else {
        bail!("provide a list of already joined clients or enable lobby");
    };
    if lobby_enabled {
        ensure!(
            ids.len() <= MAX_SEATS,
            "choose at most {MAX_SEATS} pre-joined clients"
        );
    } else {
        ensure!(
            (1..=MAX_SEATS).contains(&ids.len()),
            "choose one to {MAX_SEATS} clients"
        );
    }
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
            adopted: None,
            retry: None,
            synced_tick: None,
            synced_clock: None,
            synced_roster_rev: None,
            binary_delta: false,
        });
    }
    let init = Startup {
        root: db.root.clone(),
        session: s.id.clone(),
        actor: s.actor.clone(),
        network: n.id.clone(),
        path: store::token(&db.sql, "loopback")?,
        listener: store::token(&db.sql, "listener")?,
        ttl: endpoint.ttl,
        presentation: a.flag("presentation") || a.get("package").is_some(),
        transport: endpoint.transport,
        package: a.opt("package").map(str::to_owned),
        bind: endpoint.bind,
        public_url: endpoint.public_url,
        allow_origins: endpoint.allow_origins,
        relay: endpoint.relay,
        relay_token: endpoint.relay_token,
        datagram: endpoint.datagram,
        lobby: lobby_cfg,
        seats,
        standby_key,
        follow: None,
        adoption: None,
    };
    Ok((init, keys))
}
/// The worker arguments of `network.standby`: a listener of its own, with no
/// room yet, and the host whose journal it follows.
pub(super) fn standby_settings(db: &Db, s: &Session, a: &Value) -> Result<Startup> {
    let endpoint = Endpoint::read(a, "ws", None)?;
    ensure!(
        matches!(endpoint.transport.as_str(), "ws" | "relay"),
        "a standby listens with transport ws or relay"
    );
    let host = a.text("host")?;
    rfc6455::WsUrl::parse(host).context("host is the ws:// or wss:// URL of the room to follow")?;
    let token = a.text("token")?;
    ensure!(
        token.starts_with("stby_") && token.len() <= 128,
        "token is the standbyToken that network.listen returned"
    );
    let takeover = a.int("takeoverSeconds", standby::TAKEOVER_SECONDS)?;
    ensure!(
        (2..=120).contains(&takeover),
        "takeoverSeconds must be 2 to 120"
    );
    let init = Startup {
        root: db.root.clone(),
        session: s.id.clone(),
        actor: s.actor.clone(),
        network: String::new(),
        path: store::token(&db.sql, "loopback")?,
        listener: store::token(&db.sql, "listener")?,
        ttl: endpoint.ttl,
        presentation: a.flag("presentation") || a.get("package").is_some(),
        transport: endpoint.transport,
        package: a.opt("package").map(str::to_owned),
        bind: endpoint.bind,
        public_url: endpoint.public_url,
        allow_origins: endpoint.allow_origins,
        relay: endpoint.relay,
        relay_token: endpoint.relay_token,
        datagram: endpoint.datagram,
        lobby: lobby::LobbyConfig::default(),
        seats: Vec::new(),
        // A standby that takes over can be followed in turn.
        standby_key: Some(store::token(&db.sql, "stby")?),
        follow: Some(standby::Follow {
            host: host.into(),
            token: token.into(),
            takeover,
        }),
        adoption: None,
    };
    check_endpoint(&init)?;
    Ok(init)
}
fn check_endpoint(init: &Startup) -> Result<()> {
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
    Ok(())
}
pub(super) fn listen(db: &Db, s: &Session, n: &Network, a: &Value) -> Result<Value> {
    let (init, keys) = settings(db, s, n, a, None)?;
    check_endpoint(&init)?;
    let mut ready = spawn(&init)?;
    ready["invitations"] = keys;
    if let Some(code) = &init.lobby.join_code {
        ready["joinCode"] = json!(code);
        if let Some(url) = ready["url"].as_str() {
            ready["shareUrl"] = json!(format!("{url}?code={code}"));
        }
    }
    if let Some(key) = &init.standby_key {
        ready["standbyToken"] = json!(key);
    }
    Ok(ready)
}
/// Start the listener worker and wait for the one status line it prints.
pub(super) fn spawn(init: &Startup) -> Result<Value> {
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
        .write_all(&serde_json::to_vec(init)?)?;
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
    let ready: Value =
        serde_json::from_str(&line).context("local transport listener failed to start")?;
    ensure!(
        ready["ready"] == true,
        "local transport listener unavailable: {}",
        ready["message"]
    );
    Ok(ready)
}

fn peer_message<T: HostTransport>(
    data: &Value,
    db: &Db,
    s: &Session,
    n: &mut Network,
    seat: &mut Invitation,
    lobby: &mut lobby::Lobby,
    roster_snapshot: Option<Value>,
    listener: &str,
    supports_push: bool,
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
            if let Some(bin) = data.get("binaryDelta").and_then(Value::as_bool) {
                seat.binary_delta = bin;
            }
            let after = data
                .get("after")
                .map(|_| data.int("after", 0))
                .transpose()?;
            let mut result = if n.room.config.mode == ReplicationMode::Projected {
                let json = n
                    .room
                    .sync_projected(&seat.client, generation, after, data.opt("digest"), None)?
                    .json;
                if seat.binary_delta
                    && let Ok(p) = n.room.peer_mut(&seat.client)
                {
                    p.projection.known_names.clear();
                    p.projection.sent_baselines.clear();
                }
                json
            } else {
                n.room
                    .sync(&seat.client, generation, after, data.opt("digest"))?
            };
            let clock = pace::status(&db.sql, &n.id)?;
            result["clock"] = clock.clone();
            result["network"] = json!(n.id);
            if let Some(name) = lobby.names.get(&seat.client) {
                result["name"] = json!(name);
            }
            if let Some(roster) = roster_snapshot
                && (after.is_none()
                    || (!supports_push && seat.synced_roster_rev != Some(lobby.revision)))
            {
                result["roster"] = roster;
                seat.synced_roster_rev = Some(lobby.revision);
            }
            if let Some(to) = result
                .get("to")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
            {
                seat.synced_tick = Some(to);
                seat.synced_clock = Some(clock);
            }
            Ok(result)
        }
        "ready" => {
            ensure!(peer.status.is_none(), "reconnect before changing ready state");
            let current = lobby.ready.get(&seat.client).copied().unwrap_or(false);
            let next_ready = data
                .get("ready")
                .and_then(Value::as_bool)
                .unwrap_or(!current);
            lobby.ready.insert(seat.client.clone(), next_ready);
            lobby.bump();
            let auto_clock = lobby.maybe_auto_start(db, s, n, listener)?;
            let clock = match auto_clock.clone() {
                Some(c) => c,
                None => pace::status(&db.sql, &n.id)?,
            };
            Ok(json!({
                "client": seat.client,
                "seat": peer.seat,
                "ready": next_ready,
                "autoStarted": auto_clock.is_some(),
                "clock": clock
            }))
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
            seat.synced_roster_rev = None;
            lobby.clear_ready(&seat.client);
            lobby.bump();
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
            seat.synced_roster_rev = None;
            lobby.bump();
            Ok(result)
        }
        "hotpatch_ack" => {
            let patch_id = data.text("patchId")?;
            let version = data.int("version", 1)?;
            let digest = data.text("digest")?;
            let ok = data.get("ok").and_then(Value::as_bool).unwrap_or(true);
            let reason = data.opt("reason");
            Ok(n.room.hotpatches.record_peer_ack(
                &seat.client,
                patch_id,
                version,
                digest,
                ok,
                reason,
                n.room.tick(),
                &mut n.room.trace,
            ))
        }
        _ => bail!("unsupported peer message"),
    }
}

/// The part of a clock a client must not miss: which interval it is and
/// whether it runs. The tick it has reached is in every delta anyway.
fn clock_phase(clock: &Value) -> [&Value; 4] {
    [
        &clock["id"],
        &clock["state"],
        &clock["targetTick"],
        &clock["reason"],
    ]
}

fn push_updates<T: HostTransport>(
    db: &Db,
    network: &mut Network,
    seats: &mut [Invitation],
    lobby: &mut lobby::Lobby,
    adapter: &mut T,
) -> Result<()> {
    lobby.sync_live_state(network, seats, adapter);
    let clock = pace::status(&db.sql, &network.id)?;
    let projected = network.room.config.mode == ReplicationMode::Projected;
    let network_id = network.id.clone();
    if projected {
        let confirmed = network.room.tick();
        let mut eligible: Vec<(usize, bool)> = Vec::new();
        let mut requests: Vec<ProjectedSyncRequest> = Vec::new();
        for (idx, seat) in seats.iter().enumerate() {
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
            let clock_changed = seat.synced_clock.as_ref() != Some(&clock);
            if confirmed <= last && !clock_changed {
                continue;
            }
            // A delta that also reports a clock starting, stopping or ending
            // goes reliably: it may be the last one for a while, and nothing
            // later would reveal its loss.
            let turned = seat.synced_clock.as_ref().map(clock_phase) != Some(clock_phase(&clock));
            eligible.push((idx, turned));
            requests.push(ProjectedSyncRequest {
                client_id: seat.client.clone(),
                generation: seat.generation,
                after: Some(last),
                known: None,
            });
        }
        if !requests.is_empty()
            && let Ok(packets) = network
                .room
                .sync_projected_batch(&requests, Some(clock.clone()))
        {
            let mut packet_map: BTreeMap<String, relevancy::ProjectedPacket> =
                packets.into_iter().collect();
            for (idx, turned) in eligible {
                let seat = &mut seats[idx];
                let Some(mut pkt) = packet_map.remove(&seat.client) else {
                    continue;
                };
                let reply = if seat.binary_delta
                    && let Ok(bytes) = codec::encode_delta(&pkt.binary)
                {
                    HostReply::binary(bytes)
                } else {
                    pkt.json["clock"] = clock.clone();
                    pkt.json["network"] = json!(network_id);
                    HostReply::json(200, pkt.json)
                };
                let sent = if turned {
                    adapter.push(&seat.key, reply)
                } else {
                    adapter.push_unreliable(&seat.key, reply)
                };
                if sent {
                    seat.synced_tick = Some(confirmed);
                    seat.synced_clock = Some(clock.clone());
                }
            }
        }
    } else {
        for seat in seats.iter_mut() {
            let Some(last) = seat.synced_tick else {
                continue;
            };
            if !adapter.has_subscriber(&seat.key) {
                continue;
            }
            let confirmed = {
                let Ok(peer) = network.room.peer(&seat.client) else {
                    continue;
                };
                if peer.status.is_some() || peer.generation != seat.generation {
                    continue;
                }
                peer.confirmed_tick()
            };
            let clock_changed = seat.synced_clock.as_ref() != Some(&clock);
            if confirmed <= last && !clock_changed {
                continue;
            }
            // A delta that also reports a clock starting, stopping or ending
            // goes reliably: it may be the last one for a while, and nothing
            // later would reveal its loss.
            let turned = seat.synced_clock.as_ref().map(clock_phase) != Some(clock_phase(&clock));
            let binary_reply = if seat.binary_delta && !turned && confirmed > last {
                network
                    .room
                    .encode_lockstep_binary_delta(&seat.client, seat.generation, last, Some(&clock))
                    .ok()
                    .flatten()
                    .map(HostReply::binary)
            } else {
                None
            };
            let reply = if let Some(bin) = binary_reply {
                bin
            } else {
                let Ok(mut delta) =
                    network
                        .room
                        .sync(&seat.client, seat.generation, Some(last), None)
                else {
                    continue;
                };
                delta["clock"] = clock.clone();
                delta["network"] = json!(network_id);
                HostReply::json(200, delta)
            };
            let sent = if turned {
                adapter.push(&seat.key, reply)
            } else {
                adapter.push_unreliable(&seat.key, reply)
            };
            if sent {
                seat.synced_tick = Some(confirmed);
                seat.synced_clock = Some(clock.clone());
            }
        }
    }
    for spec in lobby.spectators.iter_mut() {
        let Some(last) = spec.synced_tick else {
            continue;
        };
        if !adapter.has_subscriber(&spec.key) {
            continue;
        }
        let server_tick = network.room.tick();
        let clock_changed = spec.synced_clock.as_ref() != Some(&clock);
        if server_tick <= last && !clock_changed {
            continue;
        }
        let turned = spec.synced_clock.as_ref().map(clock_phase) != Some(clock_phase(&clock));
        let (reply, next_actors) = if projected {
            let Ok(mut pkt) = network.room.sync_spectator_projected(
                &spec.id,
                Some(last),
                None,
                &mut spec.projection,
                Some(clock.clone()),
            ) else {
                continue;
            };
            let reply = if spec.binary_delta
                && let Ok(bytes) = codec::encode_delta(&pkt.binary)
            {
                HostReply::binary(bytes)
            } else {
                pkt.json["clock"] = clock.clone();
                pkt.json["network"] = json!(network_id);
                pkt.json["name"] = json!(spec.name);
                HostReply::json(200, pkt.json)
            };
            (reply, None)
        } else {
            let Ok((mut delta, actors)) = network.room.sync_spectator(
                &spec.id,
                Some(last),
                None,
                &spec.last_actors,
                spec.last_actors_tick,
            ) else {
                continue;
            };
            delta["clock"] = clock.clone();
            delta["network"] = json!(network_id);
            delta["name"] = json!(spec.name);
            (HostReply::json(200, delta), Some(actors))
        };
        let sent = if turned {
            adapter.push(&spec.key, reply)
        } else {
            adapter.push_unreliable(&spec.key, reply)
        };
        if sent {
            spec.synced_tick = Some(server_tick);
            spec.synced_clock = Some(clock.clone());
            if let Some(actors) = next_actors {
                spec.last_actors = actors;
                spec.last_actors_tick = server_tick;
            }
        }
    }
    if lobby.revision != lobby.last_pushed_revision {
        let roster = lobby.roster_json(network, seats, adapter);
        let ended = network.room.server.run.state.result.is_some()
            || network.room.tick() >= network.room.server.run.state.limit;
        let packet = json!({
            "kind": "roster",
            "network": network.id,
            "tick": network.room.tick(),
            "ended": ended,
            "clock": clock,
            "roster": roster
        });
        let reply_bytes: Arc<[u8]> = packet.to_string().into_bytes().into();
        let make_reply = || HostReply {
            status: 200,
            content_type: "application/json",
            body: Arc::clone(&reply_bytes),
        };
        if adapter.has_subscriber(lobby::LOBBY_SUBSCRIPTION) {
            let _ = adapter.push(lobby::LOBBY_SUBSCRIPTION, make_reply());
        }
        for seat in seats.iter_mut() {
            if adapter.has_subscriber(&seat.key) && adapter.push(&seat.key, make_reply()) {
                seat.synced_roster_rev = Some(lobby.revision);
            }
        }
        for spec in lobby.spectators.iter_mut() {
            if adapter.has_subscriber(&spec.key) && adapter.push(&spec.key, make_reply()) {
                spec.synced_roster_rev = Some(lobby.revision);
            }
        }
        lobby.last_pushed_revision = lobby.revision;
    }
    // Deliver queued cross-shard `{kind: "handoff", ...}` pushes reliably to migrating seats.
    for handoff in network.room.shard.drain_pushes() {
        if let Some(seat) = seats
            .iter()
            .find(|s| s.client == handoff.client && s.generation == handoff.generation)
            && adapter.has_subscriber(&seat.key)
        {
            let mut payload = handoff.payload;
            payload["network"] = json!(network.id);
            let _ = adapter.push(&seat.key, HostReply::json(200, payload));
        }
    }
    // Deliver scheduled live hot-patch broadcasts (`{kind: "hotpatch", ...}`) reliably to all peers.
    for mut patch_msg in network.room.hotpatches.drain_broadcasts() {
        patch_msg["network"] = json!(network.id);
        let reply_bytes: Arc<[u8]> = patch_msg.to_string().into_bytes().into();
        let make_reply = || HostReply {
            status: 200,
            content_type: "application/json",
            body: Arc::clone(&reply_bytes),
        };
        for seat in seats.iter() {
            if adapter.has_subscriber(&seat.key) {
                let _ = adapter.push(&seat.key, make_reply());
            }
        }
        for spec in lobby.spectators.iter() {
            if adapter.has_subscriber(&spec.key) {
                let _ = adapter.push(&spec.key, make_reply());
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn dispatch<T: HostTransport>(
    req: HostRequest,
    db: &Db,
    s: &Session,
    n: &mut Network,
    seats: &mut Vec<Invitation>,
    lobby: &mut lobby::Lobby,
    adapter: &T,
    listener: &str,
    files: &package::Media,
    succession: &mut standby::Succession,
) -> (HostReply, Option<(String, String)>) {
    match req {
        HostRequest::Invalid => (HostReply::invalid(), None),
        HostRequest::Read { invitation, path } => {
            if let Some(presented) = invitation.as_deref() {
                standby::claim(seats, lobby, presented);
            }
            let active_player = seats.iter().any(|i| {
                Some(i.key.as_str()) == invitation.as_deref()
                    && n.room
                        .peer(&i.client)
                        .is_ok_and(|p| p.status.is_none() && p.generation == i.generation)
            });
            let active = active_player || lobby.has_spectator_key(invitation.as_deref());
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
            if body.len() > 65536 || invitation.len() > 128 {
                return (HostReply::invalid(), None);
            }
            let Ok(data) = serde_json::from_slice::<Value>(&body) else {
                return (HostReply::invalid(), None);
            };
            let op = data.opt("op").unwrap_or("");

            // A standby host following this room's journal.
            if succession.accepts(&invitation) {
                return (succession.reply(&data, db, n, seats, lobby, adapter), None);
            }
            // A player returning to a promoted standby with the invitation
            // the previous host issued.
            standby::claim(seats, lobby, &invitation);

            // Unseated lobby operations (authenticated by join code) and cross-shard handoff acceptance
            // (authenticated by HMAC-SHA256 `handoffToken`).
            if invitation.is_empty() || invitation == "lobby" || invitation == "handoff" {
                return match op {
                    "handoff_accept" => {
                        if let Some(handshake) = data.get("handshake")
                            && handshake != &n.room.config.handshake()
                        {
                            return (
                                HostReply::json(
                                    400,
                                    json!({"message":"incompatible build handshake"}),
                                ),
                                None,
                            );
                        }
                        let Some(token) = data.opt("handoffToken") else {
                            return (
                                HostReply::json(400, json!({"message":"missing handoffToken"})),
                                None,
                            );
                        };
                        let attempt = data
                            .opt("attempt")
                            .or_else(|| data.opt("retryKey"))
                            .unwrap_or("default");
                        let req_key = format!(
                            "network/{}/handoff/{}",
                            n.id,
                            &shard::sha256_hex(format!("{token}:{attempt}").as_bytes())[..24]
                        );
                        let args = json!({
                            "session": s.id,
                            "network": n.id,
                            "handoffToken": token,
                            "attempt": attempt,
                            "requestKey": req_key,
                        });
                        match n.submit(db, s, "network.shard.import", &args) {
                            Ok(imported) => {
                                let receipt = &imported["receipt"];
                                let client = receipt["clientId"].as_str().unwrap_or("").to_owned();
                                let generation = receipt["generation"].as_u64().unwrap_or(1) as u32;
                                let seat_num = receipt["seat"].as_u64().unwrap_or(0) as usize;
                                let next_seq = receipt["nextSeq"].as_u64().unwrap_or(1) as u32;
                                let ack_seq = receipt["ackSeq"].as_u64().unwrap_or(0) as u32;
                                let key = if let Some(existing) =
                                    seats.iter_mut().find(|entry| entry.client == client)
                                {
                                    existing.generation = generation;
                                    existing.synced_tick = None;
                                    existing.synced_clock = None;
                                    existing.synced_roster_rev = None;
                                    existing.key.clone()
                                } else {
                                    let Ok(fresh_key) = store::token(&db.sql, "peer") else {
                                        return (
                                            HostReply::json(
                                                500,
                                                json!({"message":"could not mint handoff invitation"}),
                                            ),
                                            None,
                                        );
                                    };
                                    seats.push(Invitation {
                                        client: client.clone(),
                                        generation,
                                        key: fresh_key.clone(),
                                        adopted: None,
                                        retry: None,
                                        synced_tick: None,
                                        synced_clock: None,
                                        synced_roster_rev: None,
                                        binary_delta: false,
                                    });
                                    fresh_key
                                };
                                lobby.bump();
                                (
                                    HostReply::json(
                                        200,
                                        json!({
                                            "accepted": true,
                                            "idempotent": imported["idempotent"],
                                            "invitation": key,
                                            "client": client,
                                            "seat": seat_num,
                                            "generation": generation,
                                            "nextSeq": next_seq,
                                            "ackSeq": ack_seq,
                                            "handoffTick": receipt["handoffTick"],
                                            "importedTick": receipt["importedTick"],
                                            "shard": receipt["targetShard"],
                                            "network": n.id,
                                            "handshake": n.room.config.handshake(),
                                        }),
                                    ),
                                    None,
                                )
                            }
                            Err(e) => (
                                HostReply::json(400, json!({"message": e.to_string()})),
                                None,
                            ),
                        }
                    }
                    "lobby_info" | "roster" => {
                        if !lobby.config.enabled {
                            return (HostReply::invalid(), None);
                        }
                        if let Err(reply) = lobby.verify_code(data.opt("code")) {
                            return (reply, None);
                        }
                        let clock = pace::status(&db.sql, &n.id).unwrap_or(Value::Null);
                        let ended = n.room.server.run.state.result.is_some()
                            || n.room.tick() >= n.room.server.run.state.limit;
                        let roster = lobby.roster_json(n, seats, adapter);
                        let mut payload = json!({
                            "lobby": true,
                            "network": n.id,
                            "handshake": n.room.config.handshake(),
                            "clock": clock,
                            "tick": n.room.tick(),
                            "ended": ended,
                            "roster": roster
                        });
                        if op == "lobby_info" {
                            payload["subscription"] = json!(lobby::LOBBY_SUBSCRIPTION);
                        }
                        (HostReply::json(200, payload), None)
                    }
                    "lobby_claim" => match lobby.claim_seat(db, s, n, seats, adapter, &data, None) {
                        Ok((payload, rotated)) => (HostReply::json(200, payload), rotated),
                        Err(reply) => (reply, None),
                    },
                    "lobby_spectate" => match lobby.join_spectator(db, n, seats, adapter, &data) {
                        Ok(payload) => (HostReply::json(200, payload), None),
                        Err(reply) => (reply, None),
                    },
                    _ => (HostReply::invalid(), None),
                };
            }

            // Authenticated spectator operations.
            if lobby.has_spectator_key(Some(&invitation)) {
                return match op {
                    "sync" => {
                        if let Some(handshake) = data.get("handshake")
                            && handshake != &n.room.config.handshake()
                        {
                            return (
                                HostReply::json(
                                    400,
                                    json!({"message":"incompatible build handshake"}),
                                ),
                                None,
                            );
                        }
                        let after = match data.get("after").map(|_| data.int("after", 0)).transpose()
                        {
                            Ok(v) => v,
                            Err(e) => {
                                return (
                                    HostReply::json(400, json!({"message":e.to_string()})),
                                    None,
                                );
                            }
                        };
                        let roster_now = lobby.roster_json(n, seats, adapter);
                        let lobby_rev = lobby.revision;
                        let supports_push = adapter.supports_push();
                        let Some(spec) = lobby.find_spectator_mut(&invitation) else {
                            return (HostReply::invalid(), None);
                        };
                        spec.last_seen = Instant::now();
                        if let Some(bin) = data.get("binaryDelta").and_then(Value::as_bool) {
                            spec.binary_delta = bin;
                        }
                        let sync_res = if n.room.config.mode == ReplicationMode::Projected {
                            let res = n
                                .room
                                .sync_spectator_projected(
                                    &spec.id,
                                    after,
                                    data.opt("digest"),
                                    &mut spec.projection,
                                    None,
                                )
                                .map(|pkt| (pkt.json, None));
                            if spec.binary_delta && res.is_ok() {
                                spec.projection.known_names.clear();
                                spec.projection.sent_baselines.clear();
                            }
                            res
                        } else {
                            n.room
                                .sync_spectator(
                                    &spec.id,
                                    after,
                                    data.opt("digest"),
                                    &spec.last_actors,
                                    spec.last_actors_tick,
                                )
                                .map(|(json, actors)| (json, Some(actors)))
                        };
                        match sync_res {
                            Ok((mut result, actors)) => {
                                let clock = pace::status(&db.sql, &n.id).unwrap_or(Value::Null);
                                result["clock"] = clock.clone();
                                result["network"] = json!(n.id);
                                result["name"] = json!(spec.name);
                                if after.is_none()
                                    || (!supports_push && spec.synced_roster_rev != Some(lobby_rev))
                                {
                                    result["roster"] = roster_now;
                                    spec.synced_roster_rev = Some(lobby_rev);
                                }
                                if let Some(to) = result
                                    .get("to")
                                    .and_then(Value::as_u64)
                                    .and_then(|v| u32::try_from(v).ok())
                                {
                                    spec.synced_tick = Some(to);
                                    spec.synced_clock = Some(clock);
                                    if let Some(actors) = actors {
                                        spec.last_actors = actors;
                                        spec.last_actors_tick = to;
                                    }
                                }
                                (HostReply::json(200, result), None)
                            }
                            Err(e) => {
                                (HostReply::json(400, json!({"message":e.to_string()})), None)
                            }
                        }
                    }
                    "roster" | "lobby_info" => {
                        if let Some(spec) = lobby.find_spectator_mut(&invitation) {
                            spec.last_seen = Instant::now();
                        }
                        let clock = pace::status(&db.sql, &n.id).unwrap_or(Value::Null);
                        let ended = n.room.server.run.state.result.is_some()
                            || n.room.tick() >= n.room.server.run.state.limit;
                        (
                            HostReply::json(
                                200,
                                json!({
                                    "lobby": lobby.config.enabled,
                                    "network": n.id,
                                    "handshake": n.room.config.handshake(),
                                    "clock": clock,
                                    "tick": n.room.tick(),
                                    "ended": ended,
                                    "roster": lobby.roster_json(n, seats, adapter)
                                }),
                            ),
                            None,
                        )
                    }
                    "lobby_claim" => {
                        match lobby.claim_seat(db, s, n, seats, adapter, &data, Some(&invitation)) {
                            Ok((payload, rotated)) => (HostReply::json(200, payload), rotated),
                            Err(reply) => (reply, None),
                        }
                    }
                    "leave_spectator" => {
                        let _ = lobby.remove_spectator(&invitation);
                        let roster = lobby.roster_json(n, seats, adapter);
                        (
                            HostReply::json(200, json!({"left":true,"roster":roster})),
                            None,
                        )
                    }
                    "hotpatch_ack" => {
                        let spec_id = lobby
                            .find_spectator_mut(&invitation)
                            .map(|sp| sp.id.clone())
                            .unwrap_or_else(|| "spectator".into());
                        let patch_id = data.opt("patchId").unwrap_or("");
                        let version = data.int("version", 1).unwrap_or(1);
                        let digest = data.opt("digest").unwrap_or("");
                        let ok = data.get("ok").and_then(Value::as_bool).unwrap_or(true);
                        let reason = data.opt("reason");
                        let res = n.room.hotpatches.record_peer_ack(
                            &spec_id,
                            patch_id,
                            version,
                            digest,
                            ok,
                            reason,
                            n.room.tick(),
                            &mut n.room.trace,
                        );
                        (HostReply::json(200, res), None)
                    }
                    "input" | "disconnect" | "rejoin" | "ready" => (
                        HostReply::json(403, json!({"message":"Spectators are read-only."})),
                        None,
                    ),
                    _ => (
                        HostReply::json(400, json!({"message":"unsupported spectator message"})),
                        None,
                    ),
                };
            }

            // Authenticated seated player operations.
            let seat_index = seats.iter().position(|i| i.key == invitation);
            let Some(seat_idx) = seat_index else {
                // Rejoining rotates the invitation. Replay just the transition
                // receipt when the identical request lost its first reply.
                if op == "rejoin" {
                    let hash = world::digest(invitation.as_bytes());
                    for entry in seats.iter() {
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

            if matches!(op, "roster" | "lobby_info") {
                let clock = pace::status(&db.sql, &n.id).unwrap_or(Value::Null);
                let ended = n.room.server.run.state.result.is_some()
                    || n.room.tick() >= n.room.server.run.state.limit;
                return (
                    HostReply::json(
                        200,
                        json!({
                            "lobby": lobby.config.enabled,
                            "network": n.id,
                            "handshake": n.room.config.handshake(),
                            "clock": clock,
                            "tick": n.room.tick(),
                            "ended": ended,
                            "roster": lobby.roster_json(n, seats, adapter)
                        }),
                    ),
                    None,
                );
            }

            let roster_before = if op == "sync" {
                Some(lobby.roster_json(n, seats, adapter))
            } else {
                None
            };
            let supports_push = adapter.supports_push();
            let old_key = seats[seat_idx].key.clone();
            let res = peer_message::<T>(
                &data,
                db,
                s,
                n,
                &mut seats[seat_idx],
                lobby,
                roster_before,
                listener,
                supports_push,
            );
            match res {
                Ok(mut value) => {
                    if op == "ready" {
                        value["roster"] = lobby.roster_json(n, seats, adapter);
                    }
                    let new_key = seats[seat_idx].key.clone();
                    let rotated = if new_key != old_key {
                        Some((old_key, new_key))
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

pub(super) fn drive<T: HostTransport>(
    mut init: Startup,
    mut adapter: T,
    ready: impl FnOnce(&Db, &Session, Value) -> Result<()>,
) -> Result<Option<&'static str>> {
    let db = Db::open(&init.root, &init.actor)?;
    let session = || -> Result<Session> {
        let s = db.session(&init.actor, &init.session)?;
        s.require("execute")?;
        Ok(s)
    };
    let mut seats = std::mem::take(&mut init.seats);
    let s = session()?;
    let mut network = Network::load(&db, &s, &init.network)?;
    ensure!(!network.room.closed, "network closed");
    let mut lobby = lobby::Lobby::new(init.lobby.clone(), &network);
    let mut adoption = init.adoption.take();
    if let Some(adopted) = &adoption {
        lobby.adopt(adopted);
    }
    let mut succession = standby::Succession::new(init.standby_key.clone());
    let files = package::Media::new(
        &db,
        &network.room.config,
        init.presentation,
        init.package.as_deref(),
    )?;
    succession.package = files.seal.clone();
    let expires_at = store::now() + i64::from(init.ttl);
    let mut result = json!({"ready":true,"url":adapter.address(),"transport":adapter.name(),
        "presentation":init.presentation,"playable":init.package.is_some(),"package":init.package,"packageSha256":files.seal,
        "ttlSeconds":init.ttl,"expiresAt":expires_at,
        "handshake":network.room.config.handshake(),"authority":"host","listener":init.listener});
    if let Some(ws_url) = adapter.ws_address() {
        result["wsUrl"] = json!(ws_url);
    }
    if let Some(room) = adapter.room_id() {
        result["room"] = json!(room);
    }
    if let Some(datagram) = adapter.datagram_address() {
        result["datagram"] = datagram;
    }
    if lobby.config.enabled {
        result["lobby"] = json!(true);
        result["maxSpectators"] = json!(lobby.config.max_spectators);
        result["roster"] = lobby.roster_json(&network, &seats, &adapter);
    }
    if let Some(ticks) = lobby.config.auto_start_ticks {
        result["autoStartTicks"] = json!(ticks);
        result["minReady"] = json!(lobby.min_ready(network.room.config.seats.len()));
    }
    ready(&db, &s, result)?;
    let until = Instant::now() + Duration::from_secs(init.ttl as u64);
    let mut pacer = pace::Pacer::new(&init.listener);
    let mut watch = lobby::Watch::default();
    // Why an unattended room closed itself, if it did.
    let mut unattended = None;
    // Clock grants refused in a row, for example on a stale version.
    let mut refused = 0u32;
    if let Some(adopted) = &mut adoption {
        adopted.resume(&db, &s, &network, &init.listener, &adapter);
    }
    while Instant::now() < until {
        let Ok(s) = session() else { break };
        network.refresh(&db, &s)?;
        if network.room.closed {
            succession.farewell(&mut adapter);
            break;
        }
        // The host this standby replaced is alive and keeps the room. Send
        // anyone who came here back to it and end this copy.
        if let Some(adopted) = &adoption
            && adopted.stands_down(standby::online(&network, &seats, &adapter))
        {
            if let Some(back) = adopted.previous() {
                standby::redirect(&network, &seats, &lobby, &mut adapter, &back);
            }
            let _ = network.close(&db, &s, "stand-down");
            break;
        }
        let wait = pacer.poll(&db, &s, &mut network)?;
        // A dedicated server has no operator. The listener keeps the clock
        // running and ends the room itself.
        if let Some(policy) = lobby.config.dedicated.clone() {
            let state = &network.room.server.run.state;
            let clock = pace::status(&db.sql, &network.id)?;
            let standing = lobby::Standing {
                started: lobby.auto_started,
                over: state.result.is_some() || network.room.tick() >= state.limit,
                clock: clock["state"].as_str(),
                remaining: state.limit.saturating_sub(network.room.tick()),
                online: standby::online(&network, &seats, &adapter),
                // The listener's registered expiry, which network.play
                // checks a grant against.
                lifetime: u64::try_from(expires_at - store::now()).unwrap_or(0),
            };
            let mut next = watch.next(&policy, standing, Instant::now());
            if let lobby::Unattended::Play(ticks) = next {
                // A refused grant is tried again on the next pass. One that
                // keeps failing ends the match where it stands.
                match lobby.play(&db, &s, &network, &init.listener, ticks) {
                    Ok(_) => refused = 0,
                    Err(e) => {
                        refused += 1;
                        eprintln!("unattended room: clock grant refused ({refused}): {e:#}");
                        if refused >= lobby::GRANT_ATTEMPTS {
                            next = lobby::Unattended::Close("stopped");
                        }
                    }
                }
            }
            match next {
                lobby::Unattended::Wait | lobby::Unattended::Play(_) => {}
                lobby::Unattended::Close(reason) => {
                    if let Some(why) = clock["reason"].as_str() {
                        eprintln!("unattended room: the clock stopped: {why}");
                    }
                    // Players see the last tick before the room goes.
                    if adapter.supports_push() {
                        push_updates(&db, &mut network, &mut seats, &mut lobby, &mut adapter)?;
                    }
                    network.close(&db, &s, reason)?;
                    succession.farewell(&mut adapter);
                    unattended = Some(reason);
                    break;
                }
            }
        }
        if adapter.supports_push() {
            push_updates(&db, &mut network, &mut seats, &mut lobby, &mut adapter)?;
        } else {
            lobby.sync_live_state(&network, &seats, &adapter);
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
            let closed = network.room.closed;
            adapter.respond(
                ticket,
                HostReply::json(
                    410,
                    json!({"message":"The host ended this game. Ask for a new invitation.","closed":closed}),
                ),
            );
            if closed {
                succession.farewell(&mut adapter);
            }
            break;
        }
        let (reply, rotated) = dispatch(
            req,
            &db,
            &s,
            &mut network,
            &mut seats,
            &mut lobby,
            &adapter,
            &init.listener,
            &files,
            &mut succession,
        );
        adapter.respond(ticket, reply);
        if let Some((old_key, new_key)) = rotated {
            adapter.rekey_subscriber(&old_key, &new_key);
        }
        // A promoted standby reported in and nobody is connected here. Send
        // any stragglers to it and end this copy of the room.
        if let Some(next) = succession.fenced.clone() {
            standby::redirect(&network, &seats, &lobby, &mut adapter, &next);
            let _ = network.close(&db, &s, "yield");
            break;
        }
    }
    if let Some(adopted) = &adoption {
        adopted.stop();
    }
    Ok(unattended)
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
    host_in_process(db, s, args, None, adapter, ready).map(drop)
}

/// The longest a dedicated server lives.
pub(super) const DEDICATED_TTL: u32 = 86_400;

/// `pe host`: the same listener in the calling process, with no operator.
/// It takes the arguments of network.listen with a lobby, and a listener
/// lifetime of up to a day.
pub(super) fn run_dedicated_host<T: HostTransport>(
    db: &Db,
    s: &Session,
    args: &Value,
    policy: lobby::Dedicated,
    adapter: T,
    ready: impl FnOnce(Value) -> Result<()>,
) -> Result<Option<&'static str>> {
    host_in_process(db, s, args, Some(policy), adapter, ready)
}

fn host_in_process<T: HostTransport>(
    db: &Db,
    s: &Session,
    args: &Value,
    dedicated: Option<lobby::Dedicated>,
    adapter: T,
    ready: impl FnOnce(Value) -> Result<()>,
) -> Result<Option<&'static str>> {
    s.require("execute")?;
    let n = Network::load(db, s, args.text("network")?)?;
    let (init, keys) = settings(db, s, &n, args, dedicated)?;
    let join_code = init.lobby.join_code.clone();
    let standby_key = init.standby_key.clone();
    drop(n);
    drive(init, adapter, |db, s, mut result| {
        let sql = store::transaction(&db.sql)?;
        store::check_active(&sql, s)?;
        pace::register(&sql, args.text("network")?, &result)?;
        sql.commit()?;
        result["invitations"] = keys;
        if let Some(code) = &join_code {
            result["joinCode"] = json!(code);
            if let Some(url) = result["url"].as_str() {
                result["shareUrl"] = json!(format!("{url}?code={code}"));
            }
        }
        if let Some(key) = &standby_key {
            result["standbyToken"] = json!(key);
        }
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
    // A standby learns the room's lobby settings only when it takes over.
    let lobby_enabled = init.lobby.enabled || init.follow.is_some();
    let spectators_enabled = init.lobby.max_spectators > 0 || init.follow.is_some();
    fn launch<T: HostTransport>(
        init: Startup,
        adapter: T,
        ready: impl FnOnce(&Db, &Session, Value) -> Result<()>,
    ) -> Result<()> {
        if init.follow.is_some() {
            standby::run(init, adapter, ready)
        } else {
            drive(init, adapter, ready).map(drop)
        }
    }
    let result = (|| match init.transport.as_str() {
        "http" => {
            let http = http::Http::new(&init.path, lobby_enabled, spectators_enabled)?;
            drive(init, http, ready).map(drop)
        }
        "ws" => {
            let ws = ws::WsHost::open(
                &init.path,
                init.bind.as_deref(),
                init.public_url.as_deref(),
                init.allow_origins.clone(),
                lobby_enabled,
                spectators_enabled,
                init.datagram.map(|loss| ws::Datagrams { loss }),
            )?;
            launch(init, ws, ready)
        }
        "relay" => {
            let url = init
                .relay
                .as_deref()
                .context("transport relay requires a relay URL")?;
            let relay_host = relay_client::RelayHost::connect(
                url,
                init.relay_token.as_deref(),
                init.ttl,
                lobby_enabled,
                spectators_enabled,
            )?;
            launch(init, relay_host, ready)
        }
        "tcp-json" => drive(init, tcp::JsonLines::new()?, ready).map(drop),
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
