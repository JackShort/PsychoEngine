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
    fn json(status: u16, value: Value) -> Self {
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
    fn receive(&mut self, wait: Duration) -> Result<Option<(Self::Ticket, HostRequest)>>;
    fn respond(&mut self, ticket: Self::Ticket, reply: HostReply);
}

#[derive(Serialize, Deserialize)]
struct Invitation {
    client: String,
    generation: u32,
    key: String,
    #[serde(skip)]
    retry: Option<(String, String, Value)>,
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
    seats: Vec<Invitation>,
}
fn settings(db: &Db, s: &Session, n: &Network, a: &Value) -> Result<(Startup, Value)> {
    ensure!(!n.room.closed, "network is closed");
    let ttl = a.int("ttlSeconds", 120)?;
    ensure!(
        (5..=900).contains(&ttl),
        "loopback listener TTL is 5 to 900 seconds"
    );
    let ids = a["clients"]
        .as_array()
        .context("provide a list of already joined clients")?;
    ensure!(
        (1..=8).contains(&ids.len()),
        "choose one to eight local clients"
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
        });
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
        transport: a.opt("transport").unwrap_or("http").into(),
        package: a.opt("package").map(str::to_owned),
        seats,
    };
    Ok((init, keys))
}
pub(super) fn listen(db: &Db, s: &Session, n: &Network, a: &Value) -> Result<Value> {
    let (init, keys) = settings(db, s, n, a)?;
    ensure!(
        matches!(init.transport.as_str(), "http" | "tcp-json"),
        "choose http or tcp-json for the built-in listener"
    );
    ensure!(
        init.transport == "http" || !init.presentation,
        "TCP carries simulation messages. Choose HTTP for a browser game."
    );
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
            result["clock"] = pace::status(&db.sql, &n.id)?;
            result["network"] = json!(n.id);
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
            n.submit(db, s, "network.disconnect", &args)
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
            Ok(result)
        }
        _ => bail!("unsupported peer message"),
    }
}

fn dispatch(
    req: HostRequest,
    db: &Db,
    s: &Session,
    n: &mut Network,
    seats: &mut [Invitation],
    files: &package::Media,
) -> HostReply {
    match req {
        HostRequest::Invalid => HostReply::invalid(),
        HostRequest::Read { invitation, path } => {
            let active = seats.iter().any(|i| {
                Some(i.key.as_str()) == invitation.as_deref()
                    && n.room
                        .peer(&i.client)
                        .is_ok_and(|p| p.status.is_none() && p.generation == i.generation)
            });
            match files.get(&path, active) {
                Some((status, content_type, body)) => HostReply {
                    status,
                    content_type,
                    body,
                },
                None => HostReply::invalid(),
            }
        }
        HostRequest::Message { invitation, body } => {
            if body.len() > 32768 || invitation.len() > 128 {
                return HostReply::invalid();
            }
            let Ok(data) = serde_json::from_slice::<Value>(&body) else {
                return HostReply::invalid();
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
                            return HostReply::json(200, result.clone());
                        }
                    }
                }
                return HostReply::invalid();
            };
            match peer_message(&data, db, s, n, seat) {
                Ok(value) => HostReply::json(200, value),
                Err(e) => HostReply::json(400, json!({"message":e.to_string()})),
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
    let result = json!({"ready":true,"url":adapter.address(),"transport":adapter.name(),
        "presentation":init.presentation,"playable":init.package.is_some(),"package":init.package,"packageSha256":files.seal,
        "ttlSeconds":init.ttl,"expiresAt":store::now()+i64::from(init.ttl),
        "handshake":network.room.config.handshake(),"authority":"host","listener":init.listener});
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
        let result = dispatch(req, &db, &s, &mut network, &mut seats, &files);
        adapter.respond(ticket, result);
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
