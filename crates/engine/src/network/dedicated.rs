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
use std::{io::Write, path::Path};

const USAGE: &str = "Usage: pe host --project DIR [--room FILE] [--build ID] \
[--bind 0.0.0.0:7777] [--public-url URL] [--allow-origin ORIGIN] \
[--relay URL] [--relay-token SECRET] [--join-code CODE] [--spectators N] [--min-ready N] \
[--datagram] [--standby] [--no-page] [--ttl-seconds 3600] [--empty-seconds 60] \
[--linger-seconds 30] [--interval-ticks 3600]";
const DEFAULT_BIND: &str = "0.0.0.0:7777";
const ROOM_FILE_BYTES: u64 = 64 * 1024;

#[derive(Clone, Debug)]
struct Options {
    project: PathBuf,
    room: Option<PathBuf>,
    build: Option<String>,
    bind: Option<String>,
    public_url: Option<String>,
    allow_origins: Vec<String>,
    relay: Option<String>,
    relay_token: Option<String>,
    join_code: Option<String>,
    spectators: Option<u32>,
    min_ready: Option<u32>,
    datagram: bool,
    standby: bool,
    page: bool,
    ttl: u32,
    policy: lobby::Dedicated,
}
impl Options {
    /// `None` when the caller asked for the usage line.
    fn parse(args: &[String], relay_token: Option<String>) -> Result<Option<Self>> {
        let mut options = Self {
            project: PathBuf::new(),
            room: None,
            build: None,
            bind: None,
            public_url: None,
            allow_origins: Vec::new(),
            relay: None,
            relay_token,
            join_code: None,
            spectators: None,
            min_ready: None,
            datagram: false,
            standby: false,
            page: true,
            ttl: 3600,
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
                "--build" => options.build = Some(value()?),
                "--bind" => options.bind = Some(value()?),
                "--public-url" => options.public_url = Some(value()?),
                "--allow-origin" => options.allow_origins.push(value()?),
                "--relay" => options.relay = Some(value()?),
                "--relay-token" => options.relay_token = Some(value()?),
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
                _ => bail!("unknown host option {arg}\n{USAGE}"),
            }
        }
        ensure!(
            !options.project.as_os_str().is_empty(),
            "choose the game with --project DIR\n{USAGE}"
        );
        if options.relay.is_some() {
            ensure!(
                options.bind.is_none()
                    && options.public_url.is_none()
                    && options.allow_origins.is_empty(),
                "--bind, --public-url and --allow-origin belong to a direct listener, not to --relay"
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
    /// The arguments of `network.open` other than the build: seats, seed and
    /// the prediction settings. Without a file the build's own owners apply.
    fn room(&self) -> Result<Value> {
        let Some(path) = &self.room else {
            return Ok(json!({}));
        };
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
        let fields = room
            .as_object()
            .context("the room file holds one JSON object")?;
        for reserved in ["session", "build", "network", "requestKey"] {
            ensure!(
                !fields.contains_key(reserved),
                "the room file cannot set {reserved}"
            );
        }
        Ok(room)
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
            let adapter = ws::WsHost::open(
                &path,
                Some(options.bind()),
                options.public_url.as_deref(),
                options.allow_origins.clone(),
                true,
                options.spectators(),
                options.datagram.then_some(ws::Datagrams { loss: 0 }),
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

/// CLI entry point for `pe host [...]`.
pub fn run_host_cli(args: &[String]) -> Result<()> {
    let token = std::env::var("PSYCHOENGINE_RELAY_TOKEN")
        .ok()
        .filter(|s| !s.is_empty());
    let Some(options) = Options::parse(args, token)? else {
        println!("{USAGE}");
        return Ok(());
    };
    let root = options
        .project
        .canonicalize()
        .with_context(|| format!("no project at {}", options.project.display()))?;
    let service = Service::local();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let calls = Calls {
        service: &service,
        run: format!("host/{:x}-{stamp:x}", std::process::id()),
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
        fails(&["--project", "game", "--spectators", "17"], "--spectators is 0 to 16");
        fails(&["--project", "game", "--min-ready", "0"], "--min-ready is 1 to 16");
        fails(&["--project", "game", "--min-ready", "x"], "--min-ready is 1 to 16");
        fails(&["--project", "game", "--relay", "ws://r/", "--bind", "0.0.0.0:1"], "belong to a direct listener");
        fails(&["--project", "game", "--relay", "ws://r/", "--datagram"], "--datagram needs a direct listener");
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
