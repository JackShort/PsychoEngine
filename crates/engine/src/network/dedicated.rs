//! `pe host`: a dedicated server. One process seals a build of a project,
//! opens a room, serves its lobby and runs the match. There is no window,
//! no player on this machine and no operator: players start the match by
//! readying up, the listener keeps the clock running, and the room closes
//! when the game is over or everyone has left.
//!
//! The room is the same authority that `network.listen` serves, behind the
//! same WebSocket host or relay connection, so every bound on what a peer
//! may send or hold open applies unchanged.
use super::*;
use crate::service::Service;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

const USAGE: &str = "Usage: pe host --project DIR [--room FILE] [--rooms N | --rooms-file FILE] \
[--build ID] [--bind 0.0.0.0:7777] [--public-url URL] [--allow-origin ORIGIN] \
[--tls-cert FILE --tls-key FILE] [--relay URL] [--relay-token SECRET] \
[--mode lockstep|projected] [--diagnostics off|sampled|all] [--join-code CODE] \
[--spectators N] [--min-ready N] [--datagram] [--standby] [--no-page] \
[--ttl-seconds 3600] [--empty-seconds 60] [--linger-seconds 30] \
[--interval-ticks 3600] [--drain-seconds 15]";
const DEFAULT_BIND: &str = "0.0.0.0:7777";
const ROOM_FILE_BYTES: u64 = 64 * 1024;
const ROOMS_FILE_BYTES: u64 = 256 * 1024;
const MAX_MULTI_ROOMS: u32 = 32;

#[derive(Clone, Debug)]
struct Options {
    project: PathBuf,
    room: Option<PathBuf>,
    rooms: Option<u32>,
    rooms_file: Option<PathBuf>,
    build: Option<String>,
    bind: Option<String>,
    public_url: Option<String>,
    allow_origins: Vec<String>,
    tls_cert: Option<PathBuf>,
    tls_key: Option<PathBuf>,
    relay: Option<String>,
    relay_token: Option<String>,
    mode: Option<String>,
    diagnostics: Option<String>,
    join_code: Option<String>,
    spectators: Option<u32>,
    min_ready: Option<u32>,
    datagram: bool,
    standby: bool,
    page: bool,
    ttl: u32,
    drain_seconds: u32,
    policy: lobby::Dedicated,
}

#[derive(Clone, Debug)]
struct RoomSpec {
    slug: String,
    project: PathBuf,
    build: Option<String>,
    room_override: Value,
    join_code: Option<String>,
    spectators: Option<u32>,
    min_ready: Option<u32>,
    mode: Option<String>,
    diagnostics: Option<String>,
    page: bool,
    policy: lobby::Dedicated,
}

impl Options {
    /// `None` when the caller asked for the usage line.
    fn parse(args: &[String], relay_token: Option<String>) -> Result<Option<Self>> {
        let mut options = Self {
            project: PathBuf::new(),
            room: None,
            rooms: None,
            rooms_file: None,
            build: None,
            bind: None,
            public_url: None,
            allow_origins: Vec::new(),
            tls_cert: None,
            tls_key: None,
            relay: None,
            relay_token,
            mode: None,
            diagnostics: None,
            join_code: None,
            spectators: None,
            min_ready: None,
            datagram: false,
            standby: false,
            page: true,
            ttl: 3600,
            drain_seconds: 15,
            policy: lobby::Dedicated {
                interval_ticks: 3600,
                empty_seconds: 60,
                linger_seconds: 30,
            },
        };
        let mut rest = args.iter();
        while let Some(arg) = rest.next() {
            let mut value = || {
                rest.next()
                    .cloned()
                    .with_context(|| format!("missing value for {arg}"))
            };
            let number = |text: String, range: std::ops::RangeInclusive<u32>| -> Result<u32> {
                let n = text.parse().ok().filter(|n| range.contains(n));
                n.with_context(|| format!("{arg} is {} to {}", range.start(), range.end()))
            };
            match arg.as_str() {
                "-h" | "--help" => return Ok(None),
                "--project" => options.project = value()?.into(),
                "--room" => options.room = Some(value()?.into()),
                "--rooms" => options.rooms = Some(number(value()?, 1..=MAX_MULTI_ROOMS)?),
                "--rooms-file" => options.rooms_file = Some(value()?.into()),
                "--build" => options.build = Some(value()?),
                "--bind" => options.bind = Some(value()?),
                "--public-url" => options.public_url = Some(value()?),
                "--allow-origin" => options.allow_origins.push(value()?),
                "--tls-cert" => options.tls_cert = Some(value()?.into()),
                "--tls-key" => options.tls_key = Some(value()?.into()),
                "--relay" => options.relay = Some(value()?),
                "--relay-token" => options.relay_token = Some(value()?),
                "--mode" => {
                    let v = value()?;
                    ensure!(
                        matches!(v.as_str(), "lockstep" | "projected"),
                        "--mode must be lockstep or projected"
                    );
                    options.mode = Some(v);
                }
                "--diagnostics" => {
                    let v = value()?;
                    ensure!(
                        matches!(v.as_str(), "off" | "sampled" | "all"),
                        "--diagnostics must be off, sampled or all"
                    );
                    options.diagnostics = Some(v);
                }
                "--join-code" => options.join_code = Some(value()?),
                "--spectators" => {
                    options.spectators =
                        Some(number(value()?, 0..=lobby::MAX_SPECTATORS_CAP as u32)?)
                }
                "--min-ready" => options.min_ready = Some(number(value()?, 1..=MAX_SEATS as u32)?),
                "--datagram" => options.datagram = true,
                "--standby" => options.standby = true,
                "--no-page" => options.page = false,
                "--ttl-seconds" => options.ttl = number(value()?, 30..=host::DEDICATED_TTL)?,
                "--empty-seconds" => options.policy.empty_seconds = number(value()?, 5..=3600)?,
                "--linger-seconds" => options.policy.linger_seconds = number(value()?, 0..=600)?,
                "--interval-ticks" => options.policy.interval_ticks = number(value()?, 1..=3600)?,
                "--drain-seconds" => options.drain_seconds = number(value()?, 0..=300)?,
                _ => bail!("unknown host option {arg}\n{USAGE}"),
            }
        }
        ensure!(
            !(options.rooms.is_some() && options.rooms_file.is_some()),
            "choose either --rooms or --rooms-file, not both"
        );
        ensure!(
            options.tls_cert.is_some() == options.tls_key.is_some(),
            "--tls-cert and --tls-key must be given together"
        );
        if options.rooms_file.is_none() {
            ensure!(
                !options.project.as_os_str().is_empty(),
                "choose the game with --project DIR\n{USAGE}"
            );
        }
        if options.rooms.is_some_and(|n| n > 1) && options.join_code.is_some() {
            bail!("--join-code applies to a single room; use --rooms-file for per-room join codes");
        }
        if options.relay.is_some() {
            ensure!(
                options.bind.is_none()
                    && options.public_url.is_none()
                    && options.allow_origins.is_empty(),
                "--bind, --public-url and --allow-origin belong to a direct listener, not to --relay"
            );
            ensure!(
                options.tls_cert.is_none(),
                "--tls-cert and --tls-key belong to a direct listener, not to --relay"
            );
            ensure!(
                options.rooms.is_none() && options.rooms_file.is_none(),
                "multi-room hosting (--rooms / --rooms-file) needs a direct listener, not --relay"
            );
            ensure!(
                !options.datagram,
                "--datagram needs a direct listener. A relay forwards WebSocket frames only."
            );
        } else {
            options.relay_token = None;
        }
        Ok(Some(options))
    }
    fn tls_files(&self) -> Option<ws::TlsFiles> {
        match (&self.tls_cert, &self.tls_key) {
            (Some(cert), Some(key)) => Some(ws::TlsFiles {
                cert: cert.clone(),
                key: key.clone(),
            }),
            _ => None,
        }
    }
    fn is_multi_room(&self) -> bool {
        self.rooms.is_some() || self.rooms_file.is_some()
    }
    /// The arguments of `network.open` other than the build: seats, seed and
    /// the prediction settings. Without a file the build's own owners apply.
    fn room(&self) -> Result<Value> {
        let Some(path) = &self.room else {
            return Ok(json!({}));
        };
        read_room_file(path)
    }
    fn apply_open_defaults(&self, open: &mut Value) {
        if let Some(mode) = &self.mode
            && open.get("mode").is_none()
        {
            open["mode"] = json!(mode);
        }
        if open.get("diagnostics").is_none() {
            // Dedicated servers step 1 simulation per tick by default (not 2N + 1).
            open["diagnostics"] = json!(self.diagnostics.as_deref().unwrap_or("off"));
        }
    }
    /// Expand `--rooms N` or `--rooms-file FILE` into concrete isolated room specs.
    fn multi_room_specs(&self) -> Result<Vec<RoomSpec>> {
        let base_room = self.room()?;
        if let Some(count) = self.rooms {
            let mut specs = Vec::with_capacity(count as usize);
            for i in 1..=count {
                specs.push(RoomSpec {
                    slug: format!("room-{i}"),
                    project: self.project.clone(),
                    build: self.build.clone(),
                    room_override: base_room.clone(),
                    join_code: if count == 1 {
                        self.join_code.clone()
                    } else {
                        None
                    },
                    spectators: self.spectators,
                    min_ready: self.min_ready,
                    mode: self.mode.clone(),
                    diagnostics: self.diagnostics.clone(),
                    page: self.page,
                    policy: self.policy.clone(),
                });
            }
            return Ok(specs);
        }
        let path = self
            .rooms_file
            .as_ref()
            .context("missing --rooms-file path")?;
        let file = fs::File::open(path)
            .with_context(|| format!("cannot read rooms file {}", path.display()))?;
        let mut text = String::new();
        std::io::Read::read_to_string(
            &mut std::io::Read::take(file, ROOMS_FILE_BYTES + 1),
            &mut text,
        )?;
        ensure!(
            text.len() as u64 <= ROOMS_FILE_BYTES,
            "the rooms file is larger than 256 KiB"
        );
        let raw: Value = serde_json::from_str(&text).context("the rooms file is not JSON")?;
        let arr = raw
            .as_array()
            .context("the rooms file must hold a JSON array of room objects")?;
        ensure!(
            (1..=MAX_MULTI_ROOMS as usize).contains(&arr.len()),
            "the rooms file must list 1 to {MAX_MULTI_ROOMS} rooms"
        );
        let mut seen = BTreeSet::new();
        let mut specs = Vec::with_capacity(arr.len());
        for (idx, item) in arr.iter().enumerate() {
            let obj = item
                .as_object()
                .with_context(|| format!("rooms[{idx}] must be a JSON object"))?;
            let slug = obj
                .get("slug")
                .and_then(Value::as_str)
                .with_context(|| format!("rooms[{idx}] is missing slug"))?;
            ws::validate_room_slug(slug)?;
            ensure!(
                seen.insert(slug.to_owned()),
                "duplicate room slug {slug:?} in rooms file"
            );
            let project = match obj.get("project").and_then(Value::as_str) {
                Some(p) => PathBuf::from(p),
                None => {
                    ensure!(
                        !self.project.as_os_str().is_empty(),
                        "rooms[{idx}] ({slug}) needs a project path or --project DIR"
                    );
                    self.project.clone()
                }
            };
            let room_override = match obj.get("room") {
                None | Some(Value::Null) => base_room.clone(),
                Some(Value::String(p)) => read_room_file(Path::new(p))?,
                Some(Value::Object(_)) => {
                    validate_room_object(obj.get("room").unwrap())?;
                    obj.get("room").unwrap().clone()
                }
                _ => bail!("rooms[{idx}].room must be a file path or JSON object"),
            };
            let mode = match obj.get("mode").and_then(Value::as_str) {
                Some(m) => {
                    ensure!(
                        matches!(m, "lockstep" | "projected"),
                        "rooms[{idx}].mode must be lockstep or projected"
                    );
                    Some(m.to_owned())
                }
                None => self.mode.clone(),
            };
            let diagnostics = match obj.get("diagnostics").and_then(Value::as_str) {
                Some(d) => {
                    ensure!(
                        matches!(d, "off" | "sampled" | "all"),
                        "rooms[{idx}].diagnostics must be off, sampled or all"
                    );
                    Some(d.to_owned())
                }
                None => self.diagnostics.clone(),
            };
            let spectators = match obj.get("spectators") {
                Some(v) => {
                    let n = v
                        .as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .filter(|&n| n <= lobby::MAX_SPECTATORS_CAP as u32)
                        .with_context(|| {
                            format!(
                                "rooms[{idx}].spectators is 0 to {}",
                                lobby::MAX_SPECTATORS_CAP
                            )
                        })?;
                    Some(n)
                }
                None => self.spectators,
            };
            let min_ready = match obj.get("minReady") {
                Some(v) => {
                    let n = v
                        .as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .filter(|&n| (1..=MAX_SEATS as u32).contains(&n))
                        .with_context(|| format!("rooms[{idx}].minReady is 1 to {MAX_SEATS}"))?;
                    Some(n)
                }
                None => self.min_ready,
            };
            let mut policy = self.policy.clone();
            if let Some(v) = obj.get("emptySeconds").and_then(Value::as_u64) {
                ensure!(
                    (5..=3600).contains(&v),
                    "rooms[{idx}].emptySeconds is 5 to 3600"
                );
                policy.empty_seconds = v as u32;
            }
            if let Some(v) = obj.get("lingerSeconds").and_then(Value::as_u64) {
                ensure!(
                    (0..=600).contains(&v),
                    "rooms[{idx}].lingerSeconds is 0 to 600"
                );
                policy.linger_seconds = v as u32;
            }
            if let Some(v) = obj.get("intervalTicks").and_then(Value::as_u64) {
                ensure!(
                    (1..=3600).contains(&v),
                    "rooms[{idx}].intervalTicks is 1 to 3600"
                );
                policy.interval_ticks = v as u32;
            }
            let page = obj
                .get("page")
                .and_then(Value::as_bool)
                .unwrap_or(self.page);
            specs.push(RoomSpec {
                slug: slug.to_owned(),
                project,
                build: obj
                    .get("build")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .or_else(|| self.build.clone()),
                room_override,
                join_code: obj
                    .get("joinCode")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                spectators,
                min_ready,
                mode,
                diagnostics,
                page,
                policy,
            });
        }
        Ok(specs)
    }
    /// The arguments of `network.listen` this server passes on.
    fn listen(&self, network: &str, package: Option<&str>) -> Value {
        let mut args = json!({
            "network": network,
            "lobby": true,
            "autoStartTicks": self.policy.interval_ticks,
            "ttlSeconds": self.ttl,
            "transport": if self.relay.is_some() { "relay" } else { "ws" },
        });
        let mut set = |name: &str, value: Option<Value>| {
            if let Some(value) = value {
                args[name] = value;
            }
        };
        set("package", package.map(|path| json!(path)));
        set("joinCode", self.join_code.as_ref().map(|code| json!(code)));
        set("maxSpectators", self.spectators.map(|n| json!(n)));
        set("minReady", self.min_ready.map(|n| json!(n)));
        set("standby", self.standby.then(|| json!(true)));
        set("datagram", self.datagram.then(|| json!(true)));
        if let Some(relay) = &self.relay {
            set("relay", Some(json!(relay)));
            set("relayToken", self.relay_token.as_ref().map(|t| json!(t)));
        } else {
            set("bind", Some(json!(self.bind())));
            set("publicUrl", self.public_url.as_ref().map(|url| json!(url)));
            if !self.allow_origins.is_empty() {
                set("allowOrigins", Some(json!(self.allow_origins)));
            }
        }
        args
    }
    fn bind(&self) -> &str {
        self.bind.as_deref().unwrap_or(DEFAULT_BIND)
    }
    fn spectators(&self) -> bool {
        self.spectators != Some(0)
    }
}

fn validate_room_object(room: &Value) -> Result<()> {
    let fields = room
        .as_object()
        .context("the room file holds one JSON object")?;
    for reserved in ["session", "build", "network", "requestKey"] {
        ensure!(
            !fields.contains_key(reserved),
            "the room file cannot set {reserved}"
        );
    }
    Ok(())
}

fn read_room_file(path: &Path) -> Result<Value> {
    let file = fs::File::open(path)
        .with_context(|| format!("cannot read the room file {}", path.display()))?;
    let mut text = String::new();
    std::io::Read::read_to_string(
        &mut std::io::Read::take(file, ROOM_FILE_BYTES + 1),
        &mut text,
    )?;
    ensure!(
        text.len() as u64 <= ROOM_FILE_BYTES,
        "the room file is larger than 64 KiB"
    );
    let room: Value = serde_json::from_str(&text).context("the room file is not JSON")?;
    validate_room_object(&room)?;
    Ok(room)
}

/// One line on stdout. The first says where the room is, the last how it
/// ended. Progress goes to stderr.
fn line(value: &Value) -> Result<()> {
    let mut out = std::io::stdout().lock();
    writeln!(out, "{value}")?;
    out.flush()?;
    Ok(())
}

/// Numbers this run's writes, so a repeated call is recognised.
struct Calls<'a> {
    service: &'a Service,
    run: String,
    next: std::cell::Cell<u32>,
}
impl Calls<'_> {
    fn write(&self, op: &str, mut args: Value) -> Result<Value> {
        self.next.set(self.next.get() + 1);
        args["requestKey"] = json!(format!("{}/{}", self.run, self.next.get()));
        self.service.call(op, args)
    }
}

/// Close the room when the process is asked to stop, so players are told
/// the game ended and a standby does not take over a room that was stopped
/// on purpose. The listener sees the closed room within one pass and the
/// process ends with its last line. A second signal, or a close that fails,
/// ends the process at once. A killed server gives no notice, and a standby
/// treats it as a lost host.
fn close_on_signal(session: String, network: String, run: String) {
    let watch = move || -> Result<()> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        runtime.block_on(async {
            #[cfg(unix)]
            {
                use std::task::Poll;
                use tokio::signal::unix::{SignalKind, signal};
                let mut terminate = signal(SignalKind::terminate())?;
                let mut interrupt = signal(SignalKind::interrupt())?;
                for first in [true, false] {
                    std::future::poll_fn(|cx| {
                        // Poll both, so each registers this task for wakeup.
                        let a = terminate.poll_recv(cx).is_ready();
                        let b = interrupt.poll_recv(cx).is_ready();
                        if a || b { Poll::Ready(()) } else { Poll::Pending }
                    })
                    .await;
                    if first {
                        close(&session, &network, &run);
                    }
                }
            }
            #[cfg(not(unix))]
            {
                tokio::signal::ctrl_c().await?;
                close(&session, &network, &run);
                tokio::signal::ctrl_c().await?;
            }
            eprintln!("pe host: stopped before the room finished closing");
            std::process::exit(130)
        })
    };
    fn close(session: &str, network: &str, run: &str) {
        eprintln!("pe host: stopping, closing the room");
        let service = Service::local();
        let closed = service.call(
            "network.close",
            json!({"session":session,"network":network,"requestKey":format!("{run}/stop")}),
        );
        if let Err(error) = closed {
            // A room that ended by itself meanwhile needs nothing more.
            let ended = service
                .call("network.inspect", json!({"session":session,"network":network}))
                .is_ok_and(|room| room["closed"] == true);
            if !ended {
                eprintln!("pe host: the room could not be closed: {error:#}");
                std::process::exit(1)
            }
        }
    }
    let _ = std::thread::Builder::new()
        .name("signals".into())
        .spawn(move || {
            if let Err(error) = watch() {
                eprintln!("pe host: cannot watch for signals: {error:#}");
            }
        });
}

fn serve<T: HostTransport>(
    calls: &Calls,
    session: &str,
    network: &str,
    build: &str,
    options: &Options,
    package: Option<&str>,
    db: &Db,
    s: &Session,
    adapter: T,
) -> Result<Option<&'static str>> {
    let args = options.listen(network, package);
    host::run_dedicated_host(db, s, &args, options.policy.clone(), adapter, |mut ready| {
        ready["dedicated"] = json!(true);
        ready["session"] = json!(session);
        ready["network"] = json!(network);
        ready["build"] = json!(build);
        ready["emptySeconds"] = json!(options.policy.empty_seconds);
        ready["lingerSeconds"] = json!(options.policy.linger_seconds);
        // This server holds no seat. Players claim theirs with the join code.
        ready.as_object_mut().unwrap().remove("invitations");
        close_on_signal(session.into(), network.into(), calls.run.clone());
        line(&ready)
    })
}

fn host(calls: &Calls, session: &str, revision: &Value, options: &Options, root: &Path) -> Result<Value> {
    let service = calls.service;
    let build = match &options.build {
        Some(id) => id.clone(),
        None => {
            eprintln!("pe host: sealing a build of {}", root.display());
            let job = calls.write("build.create", json!({"session":session,"revision":revision}))?;
            let id = job.text("id")?.to_owned();
            loop {
                let status =
                    service.call("job.wait", json!({"session":session,"job":id,"timeoutMs":30000}))?;
                match status["state"].as_str() {
                    Some("succeeded") => break status.text("build")?.to_owned(),
                    Some("failed" | "cancelled") => {
                        bail!("the build did not finish: {}", status["error"])
                    }
                    _ => {}
                }
            }
        }
    };
    let mut open = options.room()?;
    options.apply_open_defaults(&mut open);
    open["session"] = json!(session);
    open["build"] = json!(build);
    let room = calls.write("network.open", open)?;
    let network = room.text("network")?.to_owned();
    // The page players load. It is written under the project's dist folder
    // and removed again when the server ends, if this server wrote it.
    let package = options.page.then(|| {
        let tail = &network[network.len().saturating_sub(12)..];
        format!("dist/host-{tail}")
    });
    let exported = std::cell::Cell::new(false);
    let served = (|| {
        if let Some(path) = &package {
            calls.write(
                "network.export",
                json!({"session":session,"network":network,"path":path}),
            )?;
            exported.set(true);
        }
        let (db, s) = service.connect(session)?;
        let path = store::token(&db.sql, "loopback")?;
        let package = package.as_deref();
        if let Some(relay) = &options.relay {
            let adapter = relay_client::RelayHost::connect(
                relay,
                options.relay_token.as_deref(),
                options.ttl,
                true,
                options.spectators(),
            )?;
            // A relay's --max-ttl can grant less than this server asked for.
            // The room then ends with the relay's room, not after it.
            let granted = Options {
                ttl: adapter.granted_ttl(),
                ..options.clone()
            };
            if granted.ttl < options.ttl {
                eprintln!("pe host: the relay grants {} s, not {} s", granted.ttl, options.ttl);
            }
            serve(calls, session, &network, &build, &granted, package, &db, &s, adapter)
        } else {
            let tls = options.tls_files();
            let adapter = ws::WsHost::open_with_tls(
                &path,
                Some(options.bind()),
                options.public_url.as_deref(),
                options.allow_origins.clone(),
                true,
                options.spectators(),
                options.datagram.then_some(ws::Datagrams { loss: 0 }),
                tls.as_ref(),
            )?;
            serve(calls, session, &network, &build, options, package, &db, &s, adapter)
        }
    })();
    if let Some(path) = package.as_ref().filter(|_| exported.get()) {
        let _ = fs::remove_dir_all(root.join(path));
    }
    // How the room stands now. A room nobody closed ran out of lifetime, or
    // the listener failed. Either way it does not outlive this server.
    let end = service.call(
        "network.inspect",
        json!({"session":session,"network":network,"fields":["/result"]}),
    );
    let closed = end.as_ref().is_ok_and(|end| end["closed"] == true);
    if !closed {
        let _ = calls.write("network.close", json!({"session":session,"network":network}));
    }
    let reason = served?;
    let end = end?;
    Ok(json!({
        "ended": true,
        "reason": reason.unwrap_or(if closed { "closed" } else { "expired" }),
        "network": network,
        "tick": end["tick"],
        "result": end["fields"]["/result"]["value"],
    }))
}

fn seal_or_reuse_build(
    calls: &Calls,
    session: &str,
    revision: &Value,
    root: &Path,
    explicit: Option<&str>,
) -> Result<String> {
    if let Some(id) = explicit {
        return Ok(id.to_owned());
    }
    eprintln!("pe host: sealing a build of {}", root.display());
    let job = calls.write("build.create", json!({"session":session,"revision":revision}))?;
    let id = job.text("id")?.to_owned();
    loop {
        let status =
            calls
                .service
                .call("job.wait", json!({"session":session,"job":id,"timeoutMs":30000}))?;
        match status["state"].as_str() {
            Some("succeeded") => return Ok(status.text("build")?.to_owned()),
            Some("failed" | "cancelled") => {
                bail!("the build did not finish: {}", status["error"])
            }
            _ => {}
        }
    }
}

fn drain_multi_on_signal(
    mux: Arc<ws::WsMux>,
    targets: Arc<Mutex<Vec<(String, String)>>>,
    draining: Arc<AtomicBool>,
    run: String,
    drain_seconds: u32,
) {
    let watch = move || -> Result<()> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        runtime.block_on(async {
            #[cfg(unix)]
            {
                use std::task::Poll;
                use tokio::signal::unix::{SignalKind, signal};
                let mut terminate = signal(SignalKind::terminate())?;
                let mut interrupt = signal(SignalKind::interrupt())?;
                for first in [true, false] {
                    std::future::poll_fn(|cx| {
                        let a = terminate.poll_recv(cx).is_ready();
                        let b = interrupt.poll_recv(cx).is_ready();
                        if a || b { Poll::Ready(()) } else { Poll::Pending }
                    })
                    .await;
                    if first {
                        start_drain(&mux, &targets, &draining, &run, drain_seconds);
                    }
                }
            }
            #[cfg(not(unix))]
            {
                tokio::signal::ctrl_c().await?;
                start_drain(&mux, &targets, &draining, &run, drain_seconds);
                tokio::signal::ctrl_c().await?;
            }
            eprintln!("pe host: stopped before all rooms finished draining");
            std::process::exit(130)
        })
    };
    fn start_drain(
        mux: &Arc<ws::WsMux>,
        targets: &Arc<Mutex<Vec<(String, String)>>>,
        draining: &Arc<AtomicBool>,
        run: &str,
        drain_seconds: u32,
    ) {
        draining.store(true, Ordering::SeqCst);
        mux.set_draining(true);
        let list = targets.lock().unwrap().clone();
        eprintln!(
            "pe host: draining {} room(s) (grace {} s)",
            list.len(),
            drain_seconds
        );
        let service = Service::local();
        for (idx, (session, network)) in list.into_iter().enumerate() {
            let _ = service.call(
                "network.close",
                json!({
                    "session": session,
                    "network": network,
                    "requestKey": format!("{run}/drain-{idx}")
                }),
            );
        }
        if drain_seconds > 0 {
            let mux_watch = Arc::clone(mux);
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(u64::from(drain_seconds)));
                if mux_watch.active_rooms() > 0 {
                    eprintln!(
                        "pe host: drain timeout ({drain_seconds} s) expired with {} active room(s)",
                        mux_watch.active_rooms()
                    );
                    std::process::exit(0);
                }
            });
        }
    }
    let _ = std::thread::Builder::new()
        .name("signals-multi".into())
        .spawn(move || {
            if let Err(error) = watch() {
                eprintln!("pe host: cannot watch for signals: {error:#}");
            }
        });
}

fn run_multi_room(options: &Options, run: String) -> Result<()> {
    let specs = options.multi_room_specs()?;
    let tls = options.tls_files();
    let mux = ws::WsMux::open(
        Some(options.bind()),
        options.public_url.as_deref(),
        options.allow_origins.clone(),
        options.datagram.then_some(ws::Datagrams { loss: 0 }),
        tls.as_ref(),
    )?;
    let service = Service::local();
    let calls = Calls {
        service: &service,
        run: run.clone(),
        next: std::cell::Cell::new(0),
    };

    // Reuse one authoring session + sealed build per distinct project directory.
    struct ProjectCtx {
        session: String,
        revision: Value,
        default_build: Option<String>,
    }
    let mut projects: BTreeMap<PathBuf, ProjectCtx> = BTreeMap::new();
    struct PreparedRoom {
        slug: String,
        root: PathBuf,
        session: String,
        network: String,
        build: String,
        package: Option<String>,
        options: Options,
        adapter: ws::MuxRoomHandle,
    }
    let mut prepared: Vec<PreparedRoom> = Vec::with_capacity(specs.len());
    let mut active_targets: Vec<(String, String)> = Vec::with_capacity(specs.len());

    let setup_res: Result<()> = (|| {
        for spec in &specs {
            let root = spec
                .project
                .canonicalize()
                .with_context(|| format!("no project at {}", spec.project.display()))?;
            let ctx = if let Some(ctx) = projects.get_mut(&root) {
                ctx
            } else {
                let opened = calls.write("session.open", json!({"project": root}))?;
                let session = opened.text("session")?.to_owned();
                projects.insert(
                    root.clone(),
                    ProjectCtx {
                        session,
                        revision: opened["revision"].clone(),
                        default_build: None,
                    },
                );
                projects.get_mut(&root).unwrap()
            };
            let build = if let Some(explicit) = &spec.build {
                explicit.clone()
            } else if let Some(cached) = &ctx.default_build {
                cached.clone()
            } else {
                let built = seal_or_reuse_build(&calls, &ctx.session, &ctx.revision, &root, None)?;
                ctx.default_build = Some(built.clone());
                built
            };

            let mut room_opts = options.clone();
            room_opts.project = root.clone();
            room_opts.build = Some(build.clone());
            room_opts.join_code = spec.join_code.clone();
            room_opts.spectators = spec.spectators;
            room_opts.min_ready = spec.min_ready;
            room_opts.mode = spec.mode.clone();
            room_opts.diagnostics = spec.diagnostics.clone();
            room_opts.page = spec.page;
            room_opts.policy = spec.policy.clone();

            let mut open = spec.room_override.clone();
            room_opts.apply_open_defaults(&mut open);
            open["session"] = json!(ctx.session);
            open["build"] = json!(build);
            let opened_room = calls.write("network.open", open)?;
            let network = opened_room.text("network")?.to_owned();
            let package = room_opts.page.then(|| {
                let tail = &network[network.len().saturating_sub(12)..];
                format!("dist/host-{tail}")
            });
            if let Some(path) = &package {
                calls.write(
                    "network.export",
                    json!({"session":ctx.session,"network":network,"path":path}),
                )?;
            }
            let adapter = mux.mount(&spec.slug, true, room_opts.spectators())?;
            active_targets.push((ctx.session.clone(), network.clone()));
            prepared.push(PreparedRoom {
                slug: spec.slug.clone(),
                root,
                session: ctx.session.clone(),
                network,
                build,
                package,
                options: room_opts,
                adapter,
            });
        }
        Ok(())
    })();

    if let Err(err) = setup_res {
        for r in &prepared {
            if let Some(path) = &r.package {
                let _ = fs::remove_dir_all(r.root.join(path));
            }
            let _ = calls.write(
                "network.close",
                json!({"session": r.session, "network": r.network}),
            );
        }
        for ctx in projects.values() {
            let _ = calls.write("session.close", json!({"session": ctx.session}));
        }
        return Err(err);
    }

    let targets = Arc::new(Mutex::new(active_targets));
    let draining = Arc::new(AtomicBool::new(false));
    drain_multi_on_signal(
        Arc::clone(&mux),
        Arc::clone(&targets),
        Arc::clone(&draining),
        run,
        options.drain_seconds,
    );

    let rooms_url = format!("{}/rooms.json", mux.base_url());
    let (ready_tx, ready_rx) = mpsc::channel::<Result<Value>>();
    let mut handles = Vec::with_capacity(prepared.len());

    for room in prepared {
        let ready_tx = ready_tx.clone();
        let rooms_url = rooms_url.clone();
        let slug = room.slug.clone();
        let handle = std::thread::Builder::new()
            .name(format!("host-{slug}"))
            .spawn(move || -> Value {
                let svc = Service::local();
                let res = (|| -> Result<Option<&'static str>> {
                    let (db, s) = svc.connect(&room.session)?;
                    let listen_args = room
                        .options
                        .listen(&room.network, room.package.as_deref());
                    let slug_inner = room.slug.clone();
                    let session_inner = room.session.clone();
                    let network_inner = room.network.clone();
                    let build_inner = room.build.clone();
                    let policy_inner = room.options.policy.clone();
                    let rooms_url_inner = rooms_url.clone();
                    let ready_tx_inner = ready_tx.clone();
                    host::run_dedicated_host(
                        &db,
                        &s,
                        &listen_args,
                        room.options.policy.clone(),
                        room.adapter,
                        move |mut ready| {
                            ready["dedicated"] = json!(true);
                            ready["multiRoom"] = json!(true);
                            ready["slug"] = json!(slug_inner);
                            ready["roomsUrl"] = json!(rooms_url_inner);
                            ready["session"] = json!(session_inner);
                            ready["network"] = json!(network_inner);
                            ready["build"] = json!(build_inner);
                            ready["emptySeconds"] = json!(policy_inner.empty_seconds);
                            ready["lingerSeconds"] = json!(policy_inner.linger_seconds);
                            ready.as_object_mut().unwrap().remove("invitations");
                            let _ = ready_tx_inner.send(Ok(ready.clone()));
                            line(&ready)
                        },
                    )
                })();
                if let Some(path) = &room.package {
                    let _ = fs::remove_dir_all(room.root.join(path));
                }
                let end = svc.call(
                    "network.inspect",
                    json!({"session": room.session, "network": room.network, "fields": ["/result"]}),
                );
                let closed = end.as_ref().is_ok_and(|e| e["closed"] == true);
                if !closed {
                    let _ = svc.call(
                        "network.close",
                        json!({"session": room.session, "network": room.network}),
                    );
                }
                let reason = match res {
                    Ok(Some(r)) => r.to_owned(),
                    Ok(None) => if closed { "closed" } else { "expired" }.to_owned(),
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        "error".to_owned()
                    }
                };
                let outcome = json!({
                    "ended": true,
                    "multiRoom": true,
                    "slug": room.slug,
                    "reason": reason,
                    "network": room.network,
                    "tick": end.as_ref().ok().map(|e| e["tick"].clone()).unwrap_or(Value::Null),
                    "result": end.as_ref().ok().map(|e| e["fields"]["/result"]["value"].clone()).unwrap_or(Value::Null),
                });
                let _ = line(&outcome);
                outcome
            })?;
        handles.push(handle);
    }
    drop(ready_tx);

    let mut ready_rooms = Vec::with_capacity(handles.len());
    for _ in 0..handles.len() {
        match ready_rx.recv() {
            Ok(Ok(info)) => ready_rooms.push(info),
            Ok(Err(err)) => {
                mux.set_draining(true);
                return Err(err);
            }
            Err(_) => break,
        }
    }
    ready_rooms.sort_by(|a, b| {
        a["slug"]
            .as_str()
            .unwrap_or("")
            .cmp(b["slug"].as_str().unwrap_or(""))
    });
    line(&json!({
        "ready": true,
        "dedicated": true,
        "multiRoom": true,
        "url": format!("{}/", mux.base_url()),
        "roomsUrl": rooms_url,
        "tls": mux.tls_enabled(),
        "rooms": ready_rooms,
    }))?;

    let mut ended_rooms = Vec::with_capacity(handles.len());
    for handle in handles {
        if let Ok(outcome) = handle.join() {
            ended_rooms.push(outcome);
        }
    }
    for ctx in projects.values() {
        let _ = calls.write("session.close", json!({"session": ctx.session}));
    }
    let summary_reason = if draining.load(Ordering::Relaxed) {
        "drained"
    } else {
        "completed"
    };
    line(&json!({
        "ended": true,
        "multiRoom": true,
        "reason": summary_reason,
        "rooms": ended_rooms,
    }))?;
    Ok(())
}

/// CLI entry point for `pe host [...]`.
pub fn run_host_cli(args: &[String]) -> Result<()> {
    let token = std::env::var("PSYCHOENGINE_RELAY_TOKEN")
        .ok()
        .filter(|s| !s.is_empty());
    let Some(options) = Options::parse(args, token)? else {
        println!("{USAGE}");
        return Ok(());
    };
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let run = format!("host/{:x}-{stamp:x}", std::process::id());
    if options.is_multi_room() {
        return run_multi_room(&options, run);
    }
    let root = options
        .project
        .canonicalize()
        .with_context(|| format!("no project at {}", options.project.display()))?;
    let service = Service::local();
    let calls = Calls {
        service: &service,
        run,
        next: std::cell::Cell::new(0),
    };
    let opened = calls.write("session.open", json!({"project":root}))?;
    let session = opened.text("session")?.to_owned();
    let outcome = host(&calls, &session, &opened["revision"], &options, &root);
    let _ = calls.write("session.close", json!({"session":session}));
    line(&outcome?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Option<Options>> {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        Options::parse(&args, Some("from-env".into()))
    }

    #[test]
    fn options_become_listen_arguments_for_a_lobby_room() {
        let options = parse(&["--project", "game"]).unwrap().unwrap();
        assert_eq!(options.ttl, 3600);
        assert_eq!(
            options.policy,
            lobby::Dedicated {
                interval_ticks: 3600,
                empty_seconds: 60,
                linger_seconds: 30
            }
        );
        // A direct listener on every interface, with the page, a lobby and
        // a clock that starts when the players are ready.
        assert_eq!(
            options.listen("net_1", Some("dist/host-1")),
            json!({"network":"net_1","lobby":true,"autoStartTicks":3600,"ttlSeconds":3600,
                "transport":"ws","bind":"0.0.0.0:7777","package":"dist/host-1"})
        );
        assert!(options.spectators());
        assert_eq!(options.room().unwrap(), json!({}));

        let options = parse(&[
            "--project", "game", "--bind", "127.0.0.1:0", "--public-url", "https://play.example/r/",
            "--allow-origin", "https://play.example", "--allow-origin", "https://alt.example",
            "--join-code", "ABCD-EF23", "--spectators", "0", "--min-ready", "2", "--datagram",
            "--standby", "--no-page", "--ttl-seconds", "86400", "--empty-seconds", "5",
            "--linger-seconds", "0", "--interval-ticks", "60", "--build", "build_1",
        ])
        .unwrap()
        .unwrap();
        assert_eq!(
            options.listen("net_1", None),
            json!({"network":"net_1","lobby":true,"autoStartTicks":60,"ttlSeconds":86400,
                "transport":"ws","bind":"127.0.0.1:0","publicUrl":"https://play.example/r/",
                "allowOrigins":["https://play.example","https://alt.example"],
                "joinCode":"ABCD-EF23","maxSpectators":0,"minReady":2,"standby":true,"datagram":true})
        );
        assert!(!options.spectators() && !options.page);
        assert_eq!(options.build.as_deref(), Some("build_1"));

        // Behind a relay the token comes from the flag or the environment,
        // and nothing is sent to a direct listener that does not exist.
        let relay = parse(&["--project", "game", "--relay", "wss://relay.example/"]).unwrap().unwrap();
        let args = relay.listen("net_1", None);
        assert_eq!(
            (&args["transport"], &args["relay"], &args["relayToken"]),
            (&json!("relay"), &json!("wss://relay.example/"), &json!("from-env"))
        );
        assert!(args.get("bind").is_none());
        assert!(parse(&["--project", "game"]).unwrap().unwrap().listen("n", None).get("relayToken").is_none());
    }

    #[test]
    fn options_are_bounded_and_unknown_ones_are_refused() {
        assert!(parse(&["--help"]).unwrap().is_none());
        let fails = |args: &[&str], text: &str| {
            let error = parse(args).unwrap_err().to_string();
            assert!(error.contains(text), "{args:?}: {error}");
        };
        fails(&[], "choose the game with --project");
        fails(&["--project"], "missing value for --project");
        fails(&["--project", "game", "--port", "1"], "unknown host option --port");
        fails(&["--project", "game", "--ttl-seconds", "29"], "--ttl-seconds is 30 to 86400");
        fails(&["--project", "game", "--ttl-seconds", "86401"], "--ttl-seconds is 30 to 86400");
        fails(&["--project", "game", "--empty-seconds", "4"], "--empty-seconds is 5 to 3600");
        fails(&["--project", "game", "--linger-seconds", "601"], "--linger-seconds is 0 to 600");
        fails(&["--project", "game", "--interval-ticks", "0"], "--interval-ticks is 1 to 3600");
        fails(&["--project", "game", "--interval-ticks", "3601"], "--interval-ticks is 1 to 3600");
        fails(&["--project", "game", "--spectators", "33"], "--spectators is 0 to 32");
        fails(&["--project", "game", "--min-ready", "0"], &format!("--min-ready is 1 to {MAX_SEATS}"));
        fails(&["--project", "game", "--min-ready", "x"], &format!("--min-ready is 1 to {MAX_SEATS}"));
        fails(&["--project", "game", "--relay", "ws://r/", "--bind", "0.0.0.0:1"], "belong to a direct listener");
        fails(&["--project", "game", "--relay", "ws://r/", "--datagram"], "--datagram needs a direct listener");
        fails(&["--project", "game", "--tls-cert", "a.pem"], "--tls-cert and --tls-key must be given together");
        fails(&["--project", "game", "--relay", "ws://r/", "--tls-cert", "a.pem", "--tls-key", "b.pem"], "belong to a direct listener");
        fails(&["--project", "game", "--rooms", "2", "--relay", "ws://r/"], "multi-room hosting");
        fails(&["--project", "game", "--rooms", "0"], "--rooms is 1 to 32");
        fails(&["--project", "game", "--rooms", "33"], "--rooms is 1 to 32");
        fails(&["--project", "game", "--rooms", "2", "--join-code", "ABCD-EF23"], "per-room join codes");
        fails(&["--project", "game", "--mode", "invalid"], "--mode must be lockstep or projected");
        fails(&["--project", "game", "--diagnostics", "bad"], "--diagnostics must be off, sampled or all");
        fails(&["--project", "game", "--drain-seconds", "301"], "--drain-seconds is 0 to 300");
    }

    #[test]
    fn multi_room_options_and_diagnostics_defaults_parse_cleanly() {
        let opts = parse(&[
            "--project", "game", "--rooms", "3", "--mode", "projected",
            "--tls-cert", "cert.pem", "--tls-key", "key.pem", "--drain-seconds", "10",
        ])
        .unwrap()
        .unwrap();
        assert!(opts.is_multi_room());
        assert_eq!(opts.drain_seconds, 10);
        assert!(opts.tls_files().is_some());
        let specs = opts.multi_room_specs().unwrap();
        assert_eq!(specs.len(), 3);
        assert_eq!(specs[0].slug, "room-1");
        assert_eq!(specs[2].slug, "room-3");
        let mut open = json!({});
        opts.apply_open_defaults(&mut open);
        assert_eq!(open["mode"], "projected");
        assert_eq!(open["diagnostics"], "off");

        let dir = std::env::temp_dir().join(format!("pe-host-rooms-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let rf = dir.join("rooms.json");
        fs::write(
            &rf,
            r#"[
                {"slug":"arena-a","mode":"projected","spectators":4,"joinCode":"AAAA-2222","room":{"seed":7}},
                {"slug":"arena-b","diagnostics":"sampled","minReady":2}
            ]"#,
        )
        .unwrap();
        let file_opts = parse(&["--project", "game", "--rooms-file", rf.to_str().unwrap()])
            .unwrap()
            .unwrap();
        let file_specs = file_opts.multi_room_specs().unwrap();
        assert_eq!(file_specs.len(), 2);
        assert_eq!(file_specs[0].slug, "arena-a");
        assert_eq!(file_specs[0].mode.as_deref(), Some("projected"));
        assert_eq!(file_specs[0].room_override["seed"], 7);
        assert_eq!(file_specs[1].slug, "arena-b");
        assert_eq!(file_specs[1].diagnostics.as_deref(), Some("sampled"));
        assert_eq!(file_specs[1].min_ready, Some(2));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_room_file_is_one_bounded_object_without_reserved_fields() {
        let dir = std::env::temp_dir().join(format!("pe-host-room-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("room.json");
        let with = |text: &str| {
            fs::write(&file, text).unwrap();
            parse(&["--project", "game", "--room", file.to_str().unwrap()])
                .unwrap()
                .unwrap()
                .room()
        };
        assert_eq!(
            with(r#"{"seed":4,"seats":[{"axes":["moveX"]}]}"#).unwrap(),
            json!({"seed":4,"seats":[{"axes":["moveX"]}]})
        );
        for (text, reason) in [
            ("[]", "one JSON object"),
            ("{", "not JSON"),
            (r#"{"build":"b"}"#, "cannot set build"),
            (r#"{"session":"s"}"#, "cannot set session"),
            (r#"{"requestKey":"k"}"#, "cannot set requestKey"),
        ] {
            let error = with(text).unwrap_err().to_string();
            assert!(error.contains(reason), "{text}: {error}");
        }
        let large = format!(r#"{{"pad":"{}"}}"#, "x".repeat(ROOM_FILE_BYTES as usize));
        assert!(with(&large).unwrap_err().to_string().contains("larger than 64 KiB"));
        fs::remove_dir_all(&dir).unwrap();
        let missing = parse(&["--project", "game", "--room", file.to_str().unwrap()]).unwrap().unwrap();
        assert!(missing.room().unwrap_err().to_string().contains("cannot read the room file"));
    }
}
