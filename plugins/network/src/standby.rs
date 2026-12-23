//! Host migration. A standby is a second engine process, on another player's
//! machine or anywhere else, with the room's sealed build in its own project.
//! It follows the room's journal over the room's own WebSocket, replays every
//! operation and checks the host's digest. When the host stops answering it
//! stores the journal as a room of its own session and serves it from the
//! listener it has held open all along. Players learn that address from the
//! roster while the host is still alive.
//!
//! No world state crosses the link. A standby receives what a restarted host
//! would read from its own disk: the build pin and the journal of inputs.
use super::*;
use host::{HostReply, HostTransport, Invitation, Startup};
use journal::{Network, Replica};
use rfc6455::{ClientStream, FrameParser, Opcode, connect_ws, write_frame};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU8, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

/// Seconds without an answer from the host before a standby takes over.
pub(super) const TAKEOVER_SECONDS: u32 = 5;
/// A successor that has not reported for this long leaves the roster.
pub(super) const SUCCESSOR_FRESH: Duration = Duration::from_secs(10);
/// A standby polls ten times a second. One that has been silent this long
/// no longer blocks another standby from taking its place.
pub(super) const RIVAL_WINDOW: Duration = Duration::from_secs(2);
/// How long a promoted standby keeps a spectator slot for its owner.
pub(super) const RETURN_GRACE: Duration = Duration::from_secs(40);
/// Journal bytes in one reply. A long journal arrives over several replies.
const REPLY_BYTES: usize = 256 * 1024;
/// One reply plus its envelope. A single operation is at most 32 KiB.
const MAX_LINK_FRAME: usize = 1024 * 1024;
const POLL: Duration = Duration::from_millis(100);
const LINK_TIMEOUT: Duration = Duration::from_secs(2);
/// How long a promoted standby keeps trying to reach the host it replaced.
const FENCE_WINDOW: Duration = Duration::from_secs(600);
const FENCE_INTERVAL: Duration = Duration::from_secs(2);

/// A promoted standby that the old host refuses, and that nobody has moved
/// to, gives up after this long. Players need a moment to arrive.
const ARRIVAL_WINDOW: Duration = Duration::from_secs(10);
/// A refused standby that does have players gives up after this long. By
/// then the old host has dropped every connection that was only stale (its
/// WebSocket read timeout is 60 s), so its count of players is a true one.
const SETTLE_WINDOW: Duration = Duration::from_secs(75);

const PENDING: u8 = 0;
const YIELDED: u8 = 1;
const REFUSED: u8 = 2;
const STOPPED: u8 = 3;

/// The listener of a standby, as players will dial it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Successor {
    pub url: String,
    pub ws_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub datagram: Option<Value>,
}
impl Successor {
    fn validate_datagram(raw: &Value) -> Result<Value> {
        use base64::Engine as _;
        let obj = raw
            .as_object()
            .context("datagram metadata must be an object")?;
        let url = obj
            .get("url")
            .and_then(Value::as_str)
            .context("datagram metadata missing url")?;
        ensure!(
            url.starts_with("https://")
                && url.len() <= 512
                && !url.chars().any(|c| c.is_control() || c.is_whitespace()),
            "invalid standby datagram url"
        );
        let hashes_raw = obj
            .get("certificateHashes")
            .and_then(Value::as_array)
            .context("datagram metadata missing certificateHashes")?;
        ensure!(
            (1..=4).contains(&hashes_raw.len()),
            "datagram certificateHashes must contain 1 to 4 entries"
        );
        let mut hashes = Vec::with_capacity(hashes_raw.len());
        for entry in hashes_raw {
            let s = entry
                .as_str()
                .context("datagram certificateHash must be a string")?;
            let decoded = base64::engine::general_purpose::STANDARD
                .decode(s)
                .context("invalid base64 in datagram certificateHash")?;
            ensure!(
                decoded.len() == 32,
                "datagram certificateHash must decode to 32 bytes"
            );
            hashes.push(s.to_owned());
        }
        let mut out = json!({
            "url": url,
            "certificateHashes": hashes,
        });
        if let Some(max_frame) = obj.get("maxFrameBytes") {
            let n = max_frame
                .as_u64()
                .context("datagram maxFrameBytes must be an integer")?;
            ensure!(
                (1..=datagram::MAX_FRAME as u64).contains(&n),
                "datagram maxFrameBytes out of range"
            );
            out["maxFrameBytes"] = json!(n);
        }
        Ok(out)
    }
    fn read(data: &Value) -> Result<Option<Self>> {
        let (Some(url), Some(ws_url)) = (data.opt("url"), data.opt("wsUrl")) else {
            return Ok(None);
        };
        let clean = |s: &str| s.len() <= 512 && !s.chars().any(|c| c.is_control() || c.is_whitespace());
        ensure!(
            clean(url)
                && clean(ws_url)
                && (url.starts_with("http://") || url.starts_with("https://"))
                && rfc6455::WsUrl::parse(ws_url).is_ok(),
            "invalid standby listener address"
        );
        let datagram = match data.get("datagram") {
            Some(v) if !v.is_null() => Some(Self::validate_datagram(v)?),
            _ => None,
        };
        Ok(Some(Self {
            url: url.into(),
            ws_url: ws_url.into(),
            datagram,
        }))
    }
}

/// The host a standby follows.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Follow {
    pub host: String,
    pub token: String,
    pub takeover: u32,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct AdoptedSpectator {
    pub id: String,
    pub name: String,
    /// Digest of the token the previous host issued.
    pub key: String,
    /// Unguessable stand-in until the spectator presents that token.
    pub placeholder: String,
}

/// What a promoted standby carries over besides the journal: the lobby, the
/// clock interval in progress and the host it replaced.
#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Adoption {
    pub names: BTreeMap<String, String>,
    pub ready: BTreeMap<String, bool>,
    pub spectators: Vec<AdoptedSpectator>,
    pub auto_started: bool,
    clock_target: Option<u32>,
    ttl: u32,
    previous: Option<Follow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    previous_datagram: Option<Value>,
    #[serde(skip)]
    verdict: Arc<AtomicU8>,
    #[serde(skip)]
    serving: Arc<AtomicUsize>,
    #[serde(skip)]
    since: Option<Instant>,
}
impl Adoption {
    /// Continue the clock interval the previous host was running, then tell
    /// that host, if it ever answers again, that this room has moved.
    pub fn resume<T: HostTransport>(
        &mut self,
        db: &Db,
        s: &Session,
        n: &Network,
        listener: &str,
        adapter: &T,
    ) {
        let lifetime = self.ttl.saturating_sub(3) * world::HZ as u32;
        if let Some(target) = self.clock_target
            && target > n.room.tick()
            && lifetime > 0
        {
            let ticks = (target - n.room.tick()).min(3600).min(lifetime);
            let _ = (|| -> Result<()> {
                let tx = store::transaction(&db.sql)?;
                store::check_active(&tx, s)?;
                pace::play(&tx, n, &json!({"listener":listener,"ticks":ticks}))?;
                tx.commit()?;
                Ok(())
            })();
        }
        if let (Some(previous), Some(ws_url)) = (self.previous.clone(), adapter.ws_address()) {
            let me = Successor {
                url: adapter.address(),
                ws_url,
                datagram: adapter.datagram_address(),
            };
            let verdict = Arc::clone(&self.verdict);
            let serving = Arc::clone(&self.serving);
            std::thread::spawn(move || fence(previous, me, verdict, serving));
        }
        self.since = Some(Instant::now());
    }
    /// Whether this copy of the room should end because the host it replaced
    /// is alive and keeps the room. `serving` is this copy's player count.
    pub fn stands_down(&self, serving: usize) -> bool {
        self.serving.store(serving, Ordering::Relaxed);
        let waited = self.since.map(|t| t.elapsed()).unwrap_or_default();
        self.verdict.load(Ordering::Relaxed) == REFUSED
            && (waited >= SETTLE_WINDOW || (serving == 0 && waited >= ARRIVAL_WINDOW))
    }
    /// Where to send players when this copy stands down.
    pub fn previous(&self) -> Option<Successor> {
        let host = &self.previous.as_ref()?.host;
        Some(Successor {
            url: host.replacen("ws", "http", 1),
            ws_url: host.clone(),
            datagram: self.previous_datagram.clone(),
        })
    }
    pub fn stop(&self) {
        self.verdict.store(STOPPED, Ordering::Relaxed);
    }
}

/// Two authorities for one room can exist only when the old host is alive
/// and merely lost its standby, or lost part of the network. Keep asking it.
/// It yields when it has no players or fewer than this copy has, and it
/// keeps the room otherwise. `Adoption::stands_down` acts on a refusal.
fn fence(previous: Follow, me: Successor, verdict: Arc<AtomicU8>, serving: Arc<AtomicUsize>) {
    let deadline = Instant::now() + FENCE_WINDOW;
    let settle = |from: u8, to: u8| {
        let _ = verdict.compare_exchange(from, to, Ordering::Relaxed, Ordering::Relaxed);
    };
    let resolved = || matches!(verdict.load(Ordering::Relaxed), YIELDED | STOPPED);
    while Instant::now() < deadline && !resolved() {
        let mut message = json!({"op":"promoted","url":me.url,"wsUrl":me.ws_url,
            "serving":serving.load(Ordering::Relaxed)});
        if let Some(dg) = &me.datagram {
            message["datagram"] = dg.clone();
        }
        let answer = Link::connect(&previous.host)
            .and_then(|mut link| link.call(&previous.token, &message));
        match answer {
            Ok((200, body)) if body["yielded"] == true => {
                settle(PENDING, YIELDED);
                settle(REFUSED, YIELDED);
            }
            Ok((200, _)) => settle(PENDING, REFUSED),
            // That listener ended or no longer knows this standby.
            Ok((404 | 410, _)) => {
                settle(PENDING, YIELDED);
                settle(REFUSED, YIELDED);
            }
            // An unreachable host cannot be keeping the room.
            _ => settle(REFUSED, PENDING),
        }
        let wake = Instant::now() + FENCE_INTERVAL;
        while Instant::now() < wake && !resolved() {
            std::thread::sleep(POLL);
        }
    }
}

fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

/// Seats whose player is connected to this listener right now.
pub(super) fn online<T: HostTransport>(n: &Network, seats: &[Invitation], adapter: &T) -> usize {
    seats
        .iter()
        .filter(|seat| {
            n.room
                .peer(&seat.client)
                .is_ok_and(|p| p.status.is_none() && p.generation == seat.generation)
                && if adapter.supports_push() {
                    adapter.has_subscriber(&seat.key)
                } else {
                    seat.synced_tick.is_some()
                }
        })
        .count()
}

/// The host side: one optional standby, authenticated by its own token.
pub(super) struct Succession {
    key: Option<String>,
    /// Manifest digest of the playable package this host serves, if any.
    pub package: Option<String>,
    /// Set when a promoted standby reported in and this host yielded.
    pub fenced: Option<Successor>,
}
impl Succession {
    pub fn new(key: Option<String>) -> Self {
        Self {
            key,
            package: None,
            fenced: None,
        }
    }
    pub fn accepts(&self, invitation: &str) -> bool {
        self.key.as_deref().is_some_and(|key| same(key, invitation))
    }
    pub fn reply<T: HostTransport>(
        &mut self,
        data: &Value,
        db: &Db,
        n: &Network,
        seats: &[Invitation],
        lobby: &mut lobby::Lobby,
        adapter: &T,
    ) -> HostReply {
        let result = (|| -> Result<Value> {
            match data.opt("op") {
                Some("standby") => {
                    let after = data["after"].as_u64().context("missing journal cursor")?;
                    if let Some(next) = Successor::read(data)? {
                        // Two standbys would both take over when the host dies.
                        ensure!(
                            !lobby.has_other_successor(&next),
                            "this room already has a standby"
                        );
                        lobby.set_successor(next);
                    }
                    let mut out = n.replicate(after as usize, REPLY_BYTES)?;
                    // A standby authenticates returning players by digest. It
                    // never holds an invitation it could use to pose as one.
                    let digest = |key: &str, adopted: &Option<String>| {
                        adopted
                            .clone()
                            .unwrap_or_else(|| world::digest(key.as_bytes()))
                    };
                    out["standby"] = json!(true);
                    out["packageSha256"] = json!(self.package);
                    out["seats"] = seats
                        .iter()
                        .map(|i| json!({"client":i.client,"generation":i.generation,"key":digest(&i.key,&i.adopted)}))
                        .collect();
                    out["spectators"] = lobby
                        .spectators
                        .iter()
                        .map(|x| json!({"id":x.id,"name":x.name,"key":digest(&x.key,&x.adopted)}))
                        .collect();
                    out["lobby"] = json!({"config":lobby.config,"names":lobby.names,
                        "ready":lobby.ready,"autoStarted":lobby.auto_started});
                    out["clock"] = pace::status(&db.sql, &n.id)?;
                    if let Some(dg) = adapter.datagram_address() {
                        out["datagram"] = dg;
                    }
                    Ok(out)
                }
                Some("promoted") => {
                    let next =
                        Successor::read(data)?.context("a promoted standby names its listener")?;
                    // The copy with more connected players keeps the room.
                    // A tie stays here: this host has the longer journal.
                    let theirs = data["serving"].as_u64().unwrap_or(0) as usize;
                    let serving = online(n, seats, adapter);
                    let yielded = serving == 0 || theirs > serving;
                    if yielded {
                        self.fenced = Some(next);
                    }
                    Ok(json!({"yielded":yielded,"serving":serving}))
                }
                _ => bail!("unsupported standby message"),
            }
        })();
        match result {
            Ok(value) => HostReply::json(200, value),
            Err(e) => HostReply::json(400, json!({"message":e.to_string()})),
        }
    }
    /// Closing a room ends it for the standby too. Tell it before the
    /// listener goes away, so it does not mistake the silence for a crash.
    pub fn farewell<T: HostTransport>(&self, adapter: &mut T) {
        if let Some(key) = &self.key
            && adapter.has_subscriber(key)
            && adapter.push(key, HostReply::json(200, json!({"kind":"closed"})))
        {
            std::thread::sleep(Duration::from_millis(150));
        }
    }
}

/// Send everyone still connected to the standby that took this room over.
pub(super) fn redirect<T: HostTransport>(
    n: &Network,
    seats: &[Invitation],
    lobby: &lobby::Lobby,
    adapter: &mut T,
    next: &Successor,
) {
    let packet = json!({"kind":"migrate","network":n.id,"successor":next});
    let keys = [lobby::LOBBY_SUBSCRIPTION]
        .into_iter()
        .chain(seats.iter().map(|s| s.key.as_str()))
        .chain(lobby.spectators.iter().map(|s| s.key.as_str()));
    let mut sent = false;
    for key in keys {
        if adapter.has_subscriber(key) {
            sent |= adapter.push(key, HostReply::json(200, packet.clone()));
        }
    }
    if sent {
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// A player returns to a promoted standby with the invitation the previous
/// host issued. The first presentation that matches a stored digest binds it.
pub(super) fn claim(seats: &mut [Invitation], lobby: &mut lobby::Lobby, invitation: &str) {
    if invitation.len() > 128
        || !(invitation.starts_with("peer_") || invitation.starts_with("spec_"))
        || !(seats.iter().any(|s| s.adopted.is_some())
            || lobby.spectators.iter().any(|s| s.adopted.is_some()))
    {
        return;
    }
    let digest = world::digest(invitation.as_bytes());
    if let Some(seat) = seats
        .iter_mut()
        .find(|s| s.adopted.as_deref() == Some(digest.as_str()))
    {
        seat.key = invitation.into();
        seat.adopted = None;
    } else if let Some(spec) = lobby
        .spectators
        .iter_mut()
        .find(|s| s.adopted.as_deref() == Some(digest.as_str()))
    {
        spec.key = invitation.into();
        spec.adopted = None;
        spec.last_seen = Instant::now();
    }
}

/// Everything in a host reply except the journal.
struct Snapshot {
    seats: Vec<(String, u32, String)>,
    spectators: Vec<(String, String, String)>,
    lobby: lobby::LobbyConfig,
    names: BTreeMap<String, String>,
    ready: BTreeMap<String, bool>,
    auto_started: bool,
    clock_target: Option<u32>,
    closed: bool,
    datagram: Option<Value>,
}
impl Snapshot {
    fn read(update: &Value, config: &Config) -> Result<Self> {
        let digest = |v: &Value| -> Result<String> {
            let key = v.text("key")?;
            ensure!(
                key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit()),
                "invalid invitation digest"
            );
            Ok(key.into())
        };
        let rows = |name: &str, most: usize| -> Result<&[Value]> {
            let list = update[name].as_array().map(Vec::as_slice).unwrap_or(&[]);
            ensure!(list.len() <= most, "the host listed too many {name}");
            Ok(list)
        };
        let mut seats = Vec::new();
        for row in rows("seats", config.client_history())? {
            seats.push((
                error::id(row.text("client")?)?.to_owned(),
                row.int("generation", 0)?,
                digest(row)?,
            ));
        }
        let mut spectators = Vec::new();
        for row in rows("spectators", lobby::MAX_SPECTATORS_CAP)? {
            spectators.push((
                error::id(row.text("id")?)?.to_owned(),
                lobby::sanitize_name(row.opt("name"), "Spectator"),
                digest(row)?,
            ));
        }
        let room = &update["lobby"];
        let clock = &update["clock"];
        Ok(Self {
            seats,
            spectators,
            lobby: serde_json::from_value(room["config"].clone()).unwrap_or_default(),
            names: serde_json::from_value(room["names"].clone()).unwrap_or_default(),
            ready: serde_json::from_value(room["ready"].clone()).unwrap_or_default(),
            auto_started: room["autoStarted"] == true,
            clock_target: matches!(clock["state"].as_str(), Some("queued" | "running"))
                .then(|| clock["targetTick"].as_u64().map(|t| t as u32))
                .flatten(),
            closed: update["closed"] == true,
            datagram: update
                .get("datagram")
                .filter(|v| !v.is_null())
                .and_then(|v| Successor::validate_datagram(v).ok()),
        })
    }
}

/// The standby's end of the link: a WebSocket client that sends the same
/// request frames a browser does.
struct Link {
    stream: ClientStream,
    parser: FrameParser,
    next: u32,
    /// The host announced that it closed the room.
    closed: bool,
}
impl Link {
    fn connect(url: &str) -> Result<Self> {
        let (stream, leftover) = connect_ws(url, &[], LINK_TIMEOUT)?;
        stream.set_read_timeout(Some(LINK_TIMEOUT))?;
        stream.set_write_timeout(Some(LINK_TIMEOUT))?;
        let mut parser = FrameParser::new(MAX_LINK_FRAME, false);
        parser.push(&leftover);
        Ok(Self {
            stream,
            parser,
            next: 0,
            closed: false,
        })
    }
    fn call(&mut self, token: &str, message: &Value) -> Result<(u16, Value)> {
        self.next += 1;
        let id = self.next;
        let frame = json!({"type":"req","id":id,"invitation":token,"message":message});
        write_frame(&mut self.stream, Opcode::Text, frame.to_string().as_bytes(), true)?;
        loop {
            let frame = self
                .parser
                .read_next(&mut self.stream)?
                .context("the host closed the standby link")?;
            match frame.opcode {
                Opcode::Ping => write_frame(&mut self.stream, Opcode::Pong, &frame.payload, true)?,
                Opcode::Close => bail!("the host closed the standby link"),
                Opcode::Text => {
                    let mut value: Value = serde_json::from_slice(&frame.payload)?;
                    match value["type"].as_str() {
                        Some("res") if value["id"] == id => {
                            let status = value["status"].as_u64().unwrap_or(500) as u16;
                            return Ok((status, value["body"].take()));
                        }
                        Some("push") if value["body"]["kind"] == "closed" => self.closed = true,
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }
}

/// Answer the standby's own listener while it waits. Players who arrive
/// early are told to try again, which their client does.
fn idle<T: HostTransport>(adapter: &mut T, wait: Duration) -> Result<()> {
    let until = Instant::now() + wait;
    loop {
        let left = until.saturating_duration_since(Instant::now());
        let Some((ticket, _)) = adapter.receive(left)? else {
            return Ok(());
        };
        adapter.respond(
            ticket,
            HostReply::json(
                503,
                json!({"message":"This host is standing by.","standby":true}),
            ),
        );
        if Instant::now() >= until {
            return Ok(());
        }
    }
}

/// `network.standby`: start the worker and return its one status line.
pub(super) fn start(db: &Db, s: &Session, a: &Value) -> Result<Value> {
    let init = host::standby_settings(db, s, a)?;
    let mut ready = host::spawn(&init)?;
    ready["standbyToken"] = json!(init.standby_key);
    store::once(&db.sql, &s.actor, "network.standby", a, |sql| {
        store::check_active(sql, s)?;
        store::event(
            sql,
            "network.standby",
            &s.actor,
            &json!({"session":s.id,"network":ready["network"],"listener":ready["listener"],
                "ttlSeconds":ready["ttlSeconds"]}),
        )?;
        Ok(ready.clone())
    })
}

/// The standby worker. Follow the host until it closes the room, this
/// listener expires, or the host has been silent for the takeover window.
/// In the last case become the host.
pub(super) fn run<T: HostTransport>(
    mut init: Startup,
    mut adapter: T,
    ready: impl FnOnce(&Db, &Session, Value) -> Result<()>,
) -> Result<()> {
    let follow = init.follow.take().context("missing standby link")?;
    let db = Db::open(&init.root, &init.actor)?;
    let session = || -> Result<Session> {
        let s = db.session(&init.actor, &init.session)?;
        s.require("execute")?;
        Ok(s)
    };
    let s = session()?;
    let deadline = Instant::now() + Duration::from_secs(init.ttl as u64);
    let me = Successor {
        url: adapter.address(),
        ws_url: adapter
            .ws_address()
            .context("a standby needs a WebSocket listener")?,
        datagram: adapter.datagram_address(),
    };
    let request = |after: usize| {
        let mut req = json!({"op":"standby","after":after,"url":me.url,"wsUrl":me.ws_url});
        if let Some(dg) = &me.datagram {
            req["datagram"] = dg.clone();
        }
        req
    };

    let mut link = Link::connect(&follow.host).context("cannot reach the host to follow")?;
    // The first request names no address. The host advertises this standby
    // to players only once it has shown that it can hold the room.
    let (status, first) = link.call(&follow.token, &json!({"op":"standby","after":0}))?;
    ensure!(
        status == 200,
        "the host refused this standby: {}",
        first["message"].as_str().unwrap_or("unknown room or token")
    );
    let mut replica = Replica::open(&db, &first)?;
    if let Some(path) = &init.package {
        let seal = first["packageSha256"]
            .as_str()
            .context("the host serves no playable package, so omit package here")?;
        package::adopt(&db, &s, &replica.room.config, path, seal)?;
    }
    replica.extend(&first)?;
    let mut state = Snapshot::read(&first, &replica.room.config)?;
    let mut more = first["more"] == true;
    while more {
        let (status, next) = link.call(&follow.token, &request(replica.operations()))?;
        ensure!(status == 200, "the host stopped answering during catch-up");
        replica.extend(&next)?;
        state = Snapshot::read(&next, &replica.room.config)?;
        more = next["more"] == true;
    }
    ensure!(!state.closed, "the host already closed this room");

    init.network = replica.id.clone();
    let mut status = json!({"ready":true,"standby":true,"network":replica.id,"url":me.url,"wsUrl":me.ws_url,
        "transport":adapter.name(),"listener":init.listener,"following":follow.host,
        "takeoverSeconds":follow.takeover,"ttlSeconds":init.ttl,"expiresAt":store::now()+i64::from(init.ttl),
        "handshake":replica.room.config.handshake(),"tick":replica.room.tick()});
    if let Some(room) = adapter.room_id() {
        status["room"] = json!(room);
    }
    if let Some(datagram) = adapter.datagram_address() {
        status["datagram"] = datagram;
    }
    ready(&db, &s, status)?;

    let takeover = Duration::from_secs(follow.takeover as u64);
    let mut contact = Instant::now();
    let mut link = Some(link);
    loop {
        if Instant::now() >= deadline || session().is_err() {
            return Ok(());
        }
        if link.is_none() {
            link = Link::connect(&follow.host).ok();
        }
        if let Some(active) = link.as_mut() {
            match active.call(&follow.token, &request(replica.operations())) {
                Ok((200, update)) => {
                    // A replica that fails to replay cannot take over.
                    replica.extend(&update)?;
                    state = Snapshot::read(&update, &replica.room.config)?;
                    contact = Instant::now();
                    if state.closed {
                        return Ok(());
                    }
                    if update["more"] == true {
                        continue;
                    }
                }
                // A busy host is still a host.
                Ok((503, _)) => contact = Instant::now(),
                Ok((410, body)) if body["closed"] == true => return Ok(()),
                // The listener ended without closing the room: the host left.
                Ok((410, _)) => link = None,
                // A host that answers and refuses is alive. Never take over
                // from it.
                Ok((400..=499, body)) => bail!(
                    "the host no longer accepts this standby: {}",
                    body["message"].as_str().unwrap_or("unknown room or token")
                ),
                Ok(_) | Err(_) => {
                    if active.closed {
                        return Ok(());
                    }
                    link = None;
                }
            }
        }
        if contact.elapsed() >= takeover {
            break;
        }
        idle(&mut adapter, POLL)?;
    }

    // Take over. From here this process is an ordinary host. Nobody reads
    // this worker's output any more, so a failed takeover goes to the log.
    let s = session()?;
    let network = replica.id.clone();
    let result = promote(init, adapter, &db, &s, replica, state, follow, deadline);
    if let Err(error) = &result {
        let _ = store::event(
            &db.sql,
            "network.promote.failed",
            &s.actor,
            &json!({"session":s.id,"network":network,"message":format!("{error:#}")}),
        );
    }
    result
}

#[allow(clippy::too_many_arguments)]
fn promote<T: HostTransport>(
    mut init: Startup,
    adapter: T,
    db: &Db,
    s: &Session,
    replica: Replica,
    state: Snapshot,
    follow: Follow,
    deadline: Instant,
) -> Result<()> {
    let remaining = deadline.saturating_duration_since(Instant::now()).as_secs() as u32;
    ensure!(
        remaining >= 5,
        "the standby listener expired before it could take over"
    );
    let tick = replica.room.tick();
    let mut seats = Vec::new();
    for (client, generation, digest) in state.seats {
        seats.push(Invitation {
            client,
            generation,
            key: store::token(&db.sql, "void")?,
            adopted: Some(digest),
            retry: None,
            synced_tick: None,
            synced_clock: None,
            synced_roster_rev: None,
            binary_delta: false,
        });
    }
    let mut spectators = Vec::new();
    for (id, name, key) in state.spectators {
        spectators.push(AdoptedSpectator {
            id,
            name,
            key,
            placeholder: store::token(&db.sql, "void")?,
        });
    }
    let id = Network::adopt(db, s, replica)?.id;
    init.ttl = remaining;
    init.seats = seats;
    init.lobby = state.lobby;
    init.adoption = Some(Adoption {
        names: state.names,
        ready: state.ready,
        spectators,
        auto_started: state.auto_started,
        clock_target: state.clock_target,
        ttl: remaining,
        previous: Some(follow),
        previous_datagram: state.datagram,
        ..Default::default()
    });
    let listener = init.listener.clone();
    host::drive(init, adapter, move |db, s, result| {
        let tx = store::transaction(&db.sql)?;
        store::check_active(&tx, s)?;
        pace::register(&tx, &id, &result)?;
        store::event(
            &tx,
            "network.promote",
            &s.actor,
            &json!({"session":s.id,"network":id,"tick":tick,"listener":listener}),
        )?;
        tx.commit()?;
        Ok(())
    })
    .map(drop)
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;
    use host::HostRequest;
    use rusqlite::Connection;
    use std::collections::BTreeSet;

    /// A push transport that records what the host sends.
    #[derive(Default)]
    struct Wire {
        online: BTreeSet<String>,
        pushed: Vec<(String, Value)>,
    }
    impl HostTransport for Wire {
        type Ticket = ();
        fn name(&self) -> &str {
            "test"
        }
        fn address(&self) -> String {
            "http://127.0.0.1:1/room/".into()
        }
        fn receive(&mut self, _: Duration) -> Result<Option<((), HostRequest)>> {
            Ok(None)
        }
        fn respond(&mut self, _: (), _: HostReply) {}
        fn supports_push(&self) -> bool {
            true
        }
        fn has_subscriber(&self, invitation: &str) -> bool {
            self.online.contains(invitation)
        }
        fn push(&mut self, invitation: &str, reply: HostReply) -> bool {
            self.pushed
                .push((invitation.into(), serde_json::from_slice(&reply.body).unwrap()));
            true
        }
    }

    fn memory() -> Db {
        Db {
            root: PathBuf::new(),
            sql: Connection::open_in_memory().unwrap(),
        }
    }
    fn invitation(client: &str, key: &str) -> Invitation {
        Invitation {
            client: client.into(),
            generation: 1,
            key: key.into(),
            adopted: None,
            retry: None,
            synced_tick: None,
            synced_clock: None,
            synced_roster_rev: None,
            binary_delta: false,
        }
    }
    fn room(seats: usize) -> Network {
        let source = scripted_source(AXIS_SCRIPT);
        let config = scripted_config(&source, axis_seats(seats));
        let mut network = Network::scripted("net_room", config, source);
        let handshake = network.room.config.handshake();
        for seat in 0..seats {
            network
                .record(
                    "network.join",
                    json!({"client":format!("player-{seat}"),"seat":seat,"handshake":handshake}),
                )
                .unwrap();
        }
        network
    }
    fn roster_successor(lobby: &lobby::Lobby, n: &Network, seats: &[Invitation], wire: &Wire) -> String {
        lobby.roster_json(n, seats, wire)["successor"]["wsUrl"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    }
    fn body(reply: &HostReply) -> Value {
        serde_json::from_slice(&reply.body).unwrap()
    }
    const ALICE: &str = "peer_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const BOB: &str = "peer_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const STANDBY: &str = "stby_cccccccccccccccccccccccccccccccc";

    #[test]
    fn a_host_shares_its_journal_and_invitation_digests_with_one_standby() {
        let db = memory();
        let network = room(2);
        let seats = vec![invitation("player-0", ALICE), invitation("player-1", BOB)];
        let config = lobby::LobbyConfig {
            enabled: true,
            join_code: Some("ABCD-EF23".into()),
            max_spectators: 4,
            ..Default::default()
        };
        let mut lobby = lobby::Lobby::new(config, &network);
        let wire = Wire::default();
        let mut succession = Succession::new(Some(STANDBY.into()));
        assert!(succession.accepts(STANDBY));
        assert!(!succession.accepts(ALICE) && !succession.accepts(""));
        assert!(!Succession::new(None).accepts(""));

        let hello = json!({"op":"standby","after":0,
            "url":"http://10.0.0.2:7800/next/","wsUrl":"ws://10.0.0.2:7800/next/ws"});
        let revision = lobby.revision;
        let reply = succession.reply(&hello, &db, &network, &seats, &mut lobby, &wire);
        assert_eq!(reply.status, 200);
        let sent = body(&reply);
        assert_eq!(sent["entries"].as_array().unwrap().len(), 2);
        assert_eq!(sent["seats"][0]["key"], json!(world::digest(ALICE.as_bytes())));
        assert_eq!(sent["lobby"]["config"]["join_code"], "ABCD-EF23");
        assert_eq!(sent["closed"], false);
        // No invitation leaves the host in a form a standby could present.
        let text = String::from_utf8(reply.body.to_vec()).unwrap();
        assert!(!text.contains(ALICE) && !text.contains(BOB) && !text.contains(STANDBY));

        // Players learn the successor from the next roster revision, once.
        assert_eq!(lobby.revision, revision + 1);
        let roster = lobby.roster_json(&network, &seats, &wire);
        assert_eq!(roster["successor"]["wsUrl"], "ws://10.0.0.2:7800/next/ws");
        succession.reply(&hello, &db, &network, &seats, &mut lobby, &wire);
        assert_eq!(lobby.revision, revision + 1);
        // A second standby is refused while the first one is reporting.
        let rival = json!({"op":"standby","after":0,
            "url":"http://10.0.0.3:7800/other/","wsUrl":"ws://10.0.0.3:7800/other/ws"});
        let reply = succession.reply(&rival, &db, &network, &seats, &mut lobby, &wire);
        assert_eq!(reply.status, 400);
        assert_eq!(body(&reply)["message"], "this room already has a standby");
        assert_eq!(roster_successor(&lobby, &network, &seats, &wire), "ws://10.0.0.2:7800/next/ws");

        for bad in [
            json!({"op":"standby","after":0,"url":"javascript:alert(1)","wsUrl":"ws://10.0.0.2/ws"}),
            json!({"op":"standby","after":0,"url":"http://10.0.0.2/","wsUrl":"http://10.0.0.2/ws"}),
            json!({"op":"standby","after":99}),
            json!({"op":"standby"}),
            json!({"op":"input"}),
        ] {
            let reply = succession.reply(&bad, &db, &network, &seats, &mut lobby, &wire);
            assert_eq!(reply.status, 400, "{bad}");
        }
    }

    #[test]
    fn a_host_yields_to_a_promoted_standby_only_when_no_player_is_connected() {
        let db = memory();
        let network = room(2);
        let seats = vec![invitation("player-0", ALICE), invitation("player-1", BOB)];
        let mut lobby = lobby::Lobby::new(lobby::LobbyConfig::default(), &network);
        let mut succession = Succession::new(Some(STANDBY.into()));
        let moved = json!({"op":"promoted",
            "url":"http://10.0.0.2:7800/next/","wsUrl":"ws://10.0.0.2:7800/next/ws"});

        let mut wire = Wire::default();
        wire.online.insert(BOB.into());
        assert_eq!(online(&network, &seats, &wire), 1);
        let reply = succession.reply(&moved, &db, &network, &seats, &mut lobby, &wire);
        assert_eq!(body(&reply), json!({"yielded":false,"serving":1}));
        assert!(succession.fenced.is_none());
        // A tie stays with this host. The copy with more players wins.
        let mut tied = moved.clone();
        tied["serving"] = json!(1);
        let reply = succession.reply(&tied, &db, &network, &seats, &mut lobby, &wire);
        assert_eq!(body(&reply), json!({"yielded":false,"serving":1}));
        let mut larger = Succession::new(Some(STANDBY.into()));
        tied["serving"] = json!(2);
        let reply = larger.reply(&tied, &db, &network, &seats, &mut lobby, &wire);
        assert_eq!(body(&reply), json!({"yielded":true,"serving":1}));
        assert!(larger.fenced.is_some());

        wire.online.clear();
        wire.online.insert(STANDBY.into());
        wire.online.insert(lobby::LOBBY_SUBSCRIPTION.into());
        let reply = succession.reply(&moved, &db, &network, &seats, &mut lobby, &wire);
        assert_eq!(body(&reply), json!({"yielded":true,"serving":0}));
        let next = succession.fenced.clone().unwrap();
        assert_eq!(next.ws_url, "ws://10.0.0.2:7800/next/ws");

        // Anyone still on the join screen is sent to the new host.
        redirect(&network, &seats, &lobby, &mut wire, &next);
        assert_eq!(wire.pushed.len(), 1);
        assert_eq!(wire.pushed[0].0, lobby::LOBBY_SUBSCRIPTION);
        assert_eq!(wire.pushed[0].1["kind"], "migrate");
        assert_eq!(wire.pushed[0].1["successor"]["url"], "http://10.0.0.2:7800/next/");
        // A closed room says so to its standby.
        succession.farewell(&mut wire);
        assert_eq!(wire.pushed[1], (STANDBY.into(), json!({"kind":"closed"})));
    }

    #[test]
    fn a_refused_standby_waits_for_players_before_it_stands_down() {
        let follow = Follow {
            host: "wss://play.example/room/ws".into(),
            token: STANDBY.into(),
            takeover: 5,
        };
        let adoption = |verdict: u8, age: Duration| Adoption {
            previous: Some(follow.clone()),
            verdict: Arc::new(AtomicU8::new(verdict)),
            since: Some(Instant::now() - age),
            ..Default::default()
        };
        let second = Duration::from_secs(1);
        // Nothing is decided while the old host has not answered.
        assert!(!adoption(PENDING, SETTLE_WINDOW + second).stands_down(0));
        assert!(!adoption(YIELDED, SETTLE_WINDOW + second).stands_down(0));
        // Refused with nobody here: wait for arrivals, then give the room back.
        assert!(!adoption(REFUSED, second).stands_down(0));
        assert!(adoption(REFUSED, ARRIVAL_WINDOW + second).stands_down(0));
        // Refused with players here: wait until the old host's count is true.
        let split = adoption(REFUSED, ARRIVAL_WINDOW + second);
        assert!(!split.stands_down(2));
        assert_eq!(split.serving.load(Ordering::Relaxed), 2);
        assert!(adoption(REFUSED, SETTLE_WINDOW + second).stands_down(2));
        let back = split.previous().unwrap();
        assert_eq!(back.ws_url, "wss://play.example/room/ws");
        assert_eq!(back.url, "https://play.example/room/ws");
    }

    #[test]
    fn a_returning_player_binds_an_adopted_seat_with_the_original_invitation() {
        let network = room(2);
        let mut lobby = lobby::Lobby::new(lobby::LobbyConfig::default(), &network);
        let adopted = |client: &str, key: &str, placeholder: &str| Invitation {
            adopted: Some(world::digest(key.as_bytes())),
            ..invitation(client, placeholder)
        };
        let mut seats = vec![
            adopted("player-0", ALICE, "void_1"),
            adopted("player-1", BOB, "void_2"),
        ];
        let spectator = "spec_dddddddddddddddddddddddddddddddd";
        lobby.adopt(&Adoption {
            spectators: vec![AdoptedSpectator {
                id: "spec-3".into(),
                name: "Dana".into(),
                key: world::digest(spectator.as_bytes()),
                placeholder: "void_3".into(),
            }],
            ..Default::default()
        });
        assert!(!lobby.has_spectator_key(Some(spectator)));

        // A stranger, the digest itself and an oversized token bind nothing.
        let digest = world::digest(ALICE.as_bytes());
        for wrong in ["peer_eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee", digest.as_str(), "", &"peer_".repeat(40)] {
            claim(&mut seats, &mut lobby, wrong);
        }
        assert!(seats.iter().all(|s| s.adopted.is_some() && s.key.starts_with("void_")));

        claim(&mut seats, &mut lobby, BOB);
        assert_eq!((seats[1].key.as_str(), seats[1].adopted.is_none()), (BOB, true));
        assert_eq!(seats[0].key, "void_1");
        claim(&mut seats, &mut lobby, spectator);
        assert!(lobby.has_spectator_key(Some(spectator)));
        // The next spectator to join does not reuse an adopted identifier.
        assert_eq!(lobby.spectators[0].id, "spec-3");
    }

    #[test]
    fn a_standby_follows_a_live_websocket_host_until_the_room_closes() {
        let mut adapter =
            ws::WsHost::new("room", Some("127.0.0.1:0"), None, vec![], false, false).unwrap();
        let url = adapter.ws_address().unwrap();
        let (report, digests) = std::sync::mpsc::channel::<String>();
        let host = std::thread::spawn(move || {
            let db = memory();
            let mut network = room(2);
            let seats = vec![invitation("player-0", ALICE), invitation("player-1", BOB)];
            let mut lobby = lobby::Lobby::new(lobby::LobbyConfig::default(), &network);
            let mut succession = Succession::new(Some(STANDBY.into()));
            for served in 0..3 {
                let (ticket, request) = loop {
                    if let Some(next) = adapter.receive(Duration::from_secs(5)).unwrap() {
                        break next;
                    }
                };
                let HostRequest::Message { invitation, body } = request else {
                    panic!("expected a message")
                };
                if served == 2 {
                    // The host closes the room instead of answering.
                    succession.farewell(&mut adapter);
                    return;
                }
                assert!(succession.accepts(&invitation));
                let data: Value = serde_json::from_slice(&body).unwrap();
                let reply = succession.reply(&data, &db, &network, &seats, &mut lobby, &adapter);
                adapter.respond(ticket, reply);
                report.send(network.room.server.run.state.digest()).unwrap();
                // Play continues between the standby's polls.
                network
                    .record("network.input", json!({"client":"player-0","input":{"p0":0.5}}))
                    .unwrap();
                network
                    .record("network.advance", json!({"ticks":4,"settle":true}))
                    .unwrap();
            }
        });

        let mut link = Link::connect(&url).unwrap();
        // This is about what arrives and in which order. A busy computer may need
        // longer for an answer than a player should wait.
        link.stream.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        let me = json!({"url":"http://127.0.0.1:9/next/","wsUrl":"ws://127.0.0.1:9/next/ws"});
        let poll = |link: &mut Link, after: usize| {
            let mut message = me.clone();
            message["op"] = json!("standby");
            message["after"] = json!(after);
            link.call(STANDBY, &message)
        };
        // A wrong token reaches the host loop as an ordinary invitation, so
        // only the right one is exercised here.
        let (status, first) = poll(&mut link, 0).unwrap();
        assert_eq!(status, 200);
        let config = serde_json::from_value(first["config"].clone()).unwrap();
        let mut replica = Replica::new("net_room", config, scripted_source(AXIS_SCRIPT)).unwrap();
        replica.extend(&first).unwrap();
        assert_eq!(replica.room.server.run.state.digest(), digests.recv().unwrap());
        let state = Snapshot::read(&first, &replica.room.config).unwrap();
        assert_eq!(state.seats.len(), 2);
        assert_eq!(state.seats[1].2, world::digest(BOB.as_bytes()));
        assert!(!state.closed && state.clock_target.is_none());

        let (status, second) = poll(&mut link, replica.operations()).unwrap();
        assert_eq!(status, 200);
        assert_eq!(second["from"], 2);
        replica.extend(&second).unwrap();
        assert_eq!(replica.room.tick(), 4);
        assert_eq!(replica.room.server.run.state.digest(), digests.recv().unwrap());

        // The third poll is never answered. The farewell arrives instead.
        assert!(poll(&mut link, replica.operations()).is_err());
        assert!(link.closed);
        host.join().unwrap();
    }

    #[test]
    fn successor_carries_and_validates_datagram_endpoint_across_roster_and_migration() {
        use base64::Engine as _;
        let db = memory();
        let network = room(2);
        let seats = vec![invitation("player-0", ALICE), invitation("player-1", BOB)];
        let mut lobby = lobby::Lobby::new(lobby::LobbyConfig::default(), &network);
        let mut succession = Succession::new(Some(STANDBY.into()));
        let mut wire = Wire::default();
        wire.online.insert(lobby::LOBBY_SUBSCRIPTION.into());

        let cert = base64::engine::general_purpose::STANDARD.encode([0x42u8; 32]);
        let datagram = json!({
            "url": "https://10.0.0.2:7801/next/wt",
            "certificateHashes": [cert],
            "maxFrameBytes": datagram::MAX_FRAME,
        });
        let hello = json!({
            "op": "standby",
            "after": 0,
            "url": "http://10.0.0.2:7800/next/",
            "wsUrl": "ws://10.0.0.2:7800/next/ws",
            "datagram": datagram,
        });
        let reply = succession.reply(&hello, &db, &network, &seats, &mut lobby, &wire);
        assert_eq!(reply.status, 200);
        let roster = lobby.roster_json(&network, &seats, &wire);
        assert_eq!(roster["successor"]["datagram"], datagram);

        // Migration redirect pushes carry the standby's datagram descriptor.
        let promoted = json!({
            "op": "promoted",
            "url": "http://10.0.0.2:7800/next/",
            "wsUrl": "ws://10.0.0.2:7800/next/ws",
            "datagram": datagram,
            "serving": 2,
        });
        let reply = succession.reply(&promoted, &db, &network, &seats, &mut lobby, &wire);
        assert_eq!(reply.status, 200);
        assert_eq!(body(&reply)["yielded"], true);
        let next = succession.fenced.clone().unwrap();
        assert_eq!(next.datagram.as_ref(), Some(&datagram));
        redirect(&network, &seats, &lobby, &mut wire, &next);
        assert_eq!(wire.pushed[0].1["kind"], "migrate");
        assert_eq!(wire.pushed[0].1["successor"]["datagram"], datagram);

        // Malformed datagram descriptors are rejected cleanly.
        for bad_dg in [
            json!({"url": "http://insecure:7801/wt", "certificateHashes": [cert]}),
            json!({"url": "https://10.0.0.2:7801/wt", "certificateHashes": []}),
            json!({"url": "https://10.0.0.2:7801/wt", "certificateHashes": ["not-32-bytes"]}),
            json!({"url": "https://10.0.0.2:7801/wt", "certificateHashes": [cert], "maxFrameBytes": 999999}),
        ] {
            let mut bad = hello.clone();
            bad["datagram"] = bad_dg;
            let reply = succession.reply(&bad, &db, &network, &seats, &mut lobby, &wire);
            assert_eq!(reply.status, 400);
        }
    }
}
