//! One private preview worker per session. A request is always pinned to a
//! checked build. No development handles are ever installed in the player.
use crate::{
    error::Args,
    evidence::{self, layers::{self, Layers}},
    interface_layer::{self, Interface, Mode},
    jobs,
    last_words::LastWords,
    pack, path_trace, project, runner,
    store::{self, Db, Session},
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::Stdio,
    thread,
    time::{Duration, Instant},
};

mod frame;
mod pages;
mod stage;
pub use stage::prune_dir;
#[cfg(target_os = "macos")]
pub(crate) use stage::clone_folder;
mod trial;

/// Make the files that a preview of `p` opens, without a player to open them. Returns their
/// folder and whether the scene had to be cooked for it.
pub fn prepare_files(db: &Db, p: &world::Project) -> Result<(PathBuf, bool)> {
    let stage = stage::prepare_world(db, p, &db.root, stage::LOOSE)?;
    Ok((stage.dir, stage.cooked))
}

/// The key under which a preview keeps the cooked files of `p`.
#[cfg(test)]
pub(crate) fn cook_key(p: &world::Project) -> Result<String> {
    Ok(stage::component_hashes(p)?.cook_key)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BackendRequest {
    Auto,
    Native,
    Browser,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Backend {
    Native,
    Browser,
}
impl Backend {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::Browser => "browser",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ResolvedBackend {
    pub(crate) backend: Backend,
    pub(crate) player_bin: Option<PathBuf>,
    pub(crate) fallback: Option<&'static str>,
}

fn parse_backend_choice(value: &str) -> Result<BackendRequest> {
    match value {
        "auto" => Ok(BackendRequest::Auto),
        "native" => Ok(BackendRequest::Native),
        "browser" => Ok(BackendRequest::Browser),
        other => bail!("unsupported preview backend {other}; choose auto, native or browser"),
    }
}

fn parse_backend(a: &Value, env_override: Option<&str>) -> Result<BackendRequest> {
    if let Some(raw) = a.get("backend")
        && !raw.is_null()
    {
        let text = raw
            .as_str()
            .context("backend must be auto, native or browser")?;
        return parse_backend_choice(text);
    }
    if let Some(text) = env_override.filter(|s| !s.is_empty()) {
        return parse_backend_choice(text);
    }
    Ok(BackendRequest::Auto)
}

fn resolve_backend_with(
    requested: BackendRequest,
    local_player: Result<PathBuf>,
) -> Result<ResolvedBackend> {
    match requested {
        BackendRequest::Auto => match local_player {
            Ok(bin) => Ok(ResolvedBackend {
                backend: Backend::Native,
                player_bin: Some(bin),
                fallback: None,
            }),
            Err(_) => Ok(ResolvedBackend {
                backend: Backend::Browser,
                player_bin: None,
                fallback: Some("native player binary not found"),
            }),
        },
        BackendRequest::Native => {
            let bin = local_player.context(
                "native preview backend requested, but psychoengine-player was not found; build it with ./scripts/native.sh or set PSYCHOENGINE_PLAYER_BIN",
            )?;
            Ok(ResolvedBackend {
                backend: Backend::Native,
                player_bin: Some(bin),
                fallback: None,
            })
        }
        BackendRequest::Browser => Ok(ResolvedBackend {
            backend: Backend::Browser,
            player_bin: None,
            fallback: None,
        }),
    }
}

pub(crate) fn resolve_backend(a: &Value) -> Result<ResolvedBackend> {
    let env_backend = std::env::var("PSYCHOENGINE_PREVIEW_BACKEND").ok();
    let requested = parse_backend(a, env_backend.as_deref())?;
    resolve_backend_with(requested, crate::desktop::local())
}

/// Only the native player has the path tracer.
fn resolve_tracer(a: &Value) -> Result<ResolvedBackend> {
    let env = std::env::var("PSYCHOENGINE_PREVIEW_BACKEND").ok();
    ensure!(
        parse_backend(a, env.as_deref())? != BackendRequest::Browser,
        "pathTrace draws with the native player and never in the browser. Leave out backend, or choose native"
    );
    Ok(ResolvedBackend {
        backend: Backend::Native,
        player_bin: Some(crate::desktop::tracer()?.0),
        fallback: None,
    })
}

pub(crate) fn is_stage_id(id: &str) -> bool {
    stage::is_stage_id(id)
}

pub(crate) struct NativeDiagnoseTarget {
    pub(crate) build: String,
    pub(crate) dir: PathBuf,
    pub(crate) seal: String,
    pub(crate) fingerprints: Value,
}

/// Resolve a sealed build, existing native preview stage, or freshly prepared
/// native preview stage (bypassing `build.create` / Wasm / Brotli) for
/// `view.diagnose` on the warm native preview worker.
pub(crate) fn prepare_native_diagnose(
    db: &Db,
    s: &Session,
    rev: &str,
    a: &Value,
    profile: &str,
    width: u32,
    height: u32,
) -> Result<NativeDiagnoseTarget> {
    let (build, dir, seal, hashes, world_sha, orders_sha) = match a.opt("build") {
        Some(explicit) if stage::is_stage_id(explicit) => {
            let (_, staged) = stage::locate(db, explicit, Some(rev))?;
            (
                staged.id,
                staged.dir,
                staged.seal,
                staged.hashes,
                staged.world_sha,
                staged.orders_sha,
            )
        }
        Some(explicit) => {
            let dir = jobs::locate(db, explicit)?;
            jobs::plays_here(db, explicit)?;
            // The native player reads the originals alone, and checks each one itself.
            let seal_doc = pack::verify_originals(&dir)?;
            let seal = seal_doc["manifestSha256"]
                .as_str()
                .context("missing manifestSha256")?
                .to_owned();
            let (hashes, world_sha, orders_sha) = stage::fingerprints_for_sealed(db, rev, &dir)?;
            (explicit.to_owned(), dir, seal, hashes, world_sha, orders_sha)
        }
        None => {
            let staged = stage::prepare(db, s, rev)?;
            (
                staged.id,
                staged.dir,
                staged.seal,
                staged.hashes,
                staged.world_sha,
                staged.orders_sha,
            )
        }
    };
    let fingerprints =
        stage::fingerprints_json(&hashes, profile, &world_sha, &orders_sha, width, height);
    Ok(NativeDiagnoseTarget {
        build,
        dir,
        seal,
        fingerprints,
    })
}

pub(crate) fn send_diagnose(
    db: &Db,
    s: &Session,
    resolved: &ResolvedBackend,
    work: Value,
    watch: &mut dyn FnMut(&Value) -> Result<()>,
) -> Result<Value> {
    send(db, s, resolved, work, watch)
}

/// Dispatch a custom compute/authoring operation (such as `mode: "terrain_erode"`)
/// to the session's warm headless native GPU worker. Returns `Ok(None)` when no
/// native player binary is available so callers can transparently fall back to CPU.
pub fn call_native_worker(db: &Db, s: &Session, work: Value) -> Result<Option<Value>> {
    let resolved = resolve_backend(&json!({ "backend": "auto" }))?;
    if resolved.backend != Backend::Native {
        return Ok(None);
    }
    let reply = send(db, s, &resolved, work, &mut |_| Ok(()))?;
    Ok(Some(reply))
}

fn is_frame_capture(op: &str, a: &Value) -> bool {
    if op != "render.capture" {
        return false;
    }
    // The path tracer keeps its passes beside the picture that it draws.
    let traced = a.get("pathTrace").is_some_and(|v| !v.is_null() && *v != json!(false));
    // A view of the mesh is no light, so the picture's own shader lacks it.
    let mesh = || a.opt("pass").is_some_and(|p| pass_code(p).is_err() && layers::names(false).contains(&p));
    !traced && mesh()
        || [
            "passes",
            "source",
            "attachment",
            "run",
            "hdrPoints",
            "previewStops",
        ]
        .iter()
        .any(|k| a.get(k).is_some() && !(traced && *k == "passes"))
}

fn ensure_worker_tables(sql: &rusqlite::Connection) -> Result<()> {
    sql.execute_batch(
        "CREATE TABLE IF NOT EXISTS preview_hosts(session TEXT PRIMARY KEY, channel TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS preview_workers(session TEXT NOT NULL, backend TEXT NOT NULL, channel TEXT NOT NULL, PRIMARY KEY(session, backend));
         CREATE TABLE IF NOT EXISTS preview_players(channel TEXT PRIMARY KEY, player TEXT NOT NULL);",
    )?;
    Ok(())
}
struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        if !self.0.as_os_str().is_empty() {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

/// A capture may run for as long as it keeps getting somewhere. The worker
/// writes every second while it lives, so silence means it hung. `stall` bounds
/// one step inside its page, such as a draw, a file or a slice of replay.
struct Patience {
    silence: Duration,
    stall: Duration,
    /// Longest line in bytes. No client of the daemon could take a longer answer.
    line: usize,
}
const PATIENCE: Patience = Patience {
    silence: Duration::from_secs(60),
    stall: Duration::from_secs(240),
    line: crate::transport::protocol::RESPONSE_LIMIT as usize,
};
/// Hears what a capture is doing, about once a second. An error stops it.
type Watch<'a> = &'a mut dyn FnMut(&Value) -> Result<()>;

fn place(progress: &Value) -> String {
    let phase = progress.opt("phase").unwrap_or("load");
    match (progress["completed"].as_u64(), progress["total"].as_u64()) {
        (Some(done), Some(total)) => format!("{phase}, {done} of {total}"),
        _ => phase.into(),
    }
}
/// Read one line of any length, up to what `patience` allows, so that a worker
/// that never ends its line cannot hold the caller. False is a closed socket.
fn hear(from: &mut impl BufRead, line: &mut Vec<u8>, patience: &Patience) -> io::Result<bool> {
    line.clear();
    let start = Instant::now();
    loop {
        let part = match from.fill_buf() {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            part => part?,
        };
        if part.is_empty() {
            return Ok(false);
        }
        let end = part.iter().position(|b| *b == b'\n');
        let n = end.map_or(part.len(), |at| at + 1);
        if line.len() + n > patience.line {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        line.extend_from_slice(&part[..n]);
        from.consume(n);
        if end.is_some() {
            return Ok(true);
        }
        if start.elapsed() > patience.stall {
            return Err(io::ErrorKind::TimedOut.into());
        }
    }
}
/// Begins what a worker says that it could not do.
const FAILED: &str = "Preview failed: ";
/// It ended before it answered, at the start or later.
const GONE: &str = "Preview worker stopped (";
const UNBORN: &str = "Native preview worker failed to start";
const LATE: &str = "Preview worker startup timeout";
/// Read progress lines up to the result. Returning early drops the socket,
/// which tells the worker to stop. `lost` is set when the worker is gone.
fn follow(socket: impl Read, patience: &Patience, lost: &mut bool, watch: Watch) -> Result<Value> {
    let mut lines = BufReader::new(socket);
    let mut line = vec![];
    let mut progress = json!({"phase":"load"});
    let mut steps = 0;
    let mut moved = Instant::now();
    loop {
        match hear(&mut lines, &mut line, patience) {
            Ok(true) => {}
            // The worker is well and stops this answer once the socket closes.
            Err(e) if e.kind() == io::ErrorKind::FileTooLarge => bail!(
                "The preview's answer is larger than {} MB. Ask for fewer frames, views or points at once.",
                patience.line >> 20
            ),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                *lost = true;
                bail!(
                    "Preview worker stopped responding ({}). Retry the same request.",
                    place(&progress)
                )
            }
            // End of file or a reset connection.
            _ => {
                *lost = true;
                bail!(
                    "{GONE}{}). Retry the same request.",
                    place(&progress)
                )
            }
        }
        let message: Value = serde_json::from_slice(&line)
            .context("Preview host interrupted. Retry the same request.")?;
        let Some(count) = message["steps"].as_u64() else {
            if let Some(e) = message.opt("error") {
                bail!("{FAILED}{e}")
            }
            return Ok(message);
        };
        progress = message["progress"].clone();
        if count != steps {
            steps = count;
            moved = Instant::now();
        }
        ensure!(
            moved.elapsed() < patience.stall,
            "Preview made no progress for {} seconds ({}). Try fewer frames or a smaller resolution.",
            patience.stall.as_secs(),
            place(&progress)
        );
        watch(&progress)?;
    }
}

/// What a player says about files that are newer than itself. Its own words don't name the reason.
fn older_player(e: anyhow::Error, backend: Backend) -> anyhow::Error {
    let said = e.to_string();
    if backend == Backend::Native && ["Unsupported game manifest", "invalid art header"].iter().any(|s| said.contains(s)) {
        return e.context(format!("this native player is older than the engine and cannot read its pages of geometry. {}. Check PSYCHOENGINE_PLAYER_BIN too, if it is set", crate::desktop::rebuild()));
    }
    e
}

fn send(
    db: &Db,
    s: &Session,
    resolved: &ResolvedBackend,
    mut work: Value,
    watch: Watch,
) -> Result<Value> {
    use crate::browser::ipc;
    ensure_worker_tables(&db.sql)?;
    let backend_name = resolved.backend.as_str();
    let explain = |e| explained(e, resolved.backend, || resolved.player_bin.as_deref().and_then(crate::desktop::outdated));
    // A cold browser download must not hold the studio write transaction.
    let mut command = match resolved.backend {
        Backend::Native => {
            let bin = resolved
                .player_bin
                .as_ref()
                .context("Native preview player path unavailable")?;
            std::process::Command::new(bin)
        }
        Backend::Browser => crate::browser::command()?,
    };
    let tx = store::transaction(&db.sql)?;
    store::check_active(&tx, s)?;
    let previous: Option<String> = tx
        .query_row(
            "select channel from preview_workers where session=? and backend=?",
            params![s.id, backend_name],
            |r| r.get(0),
        )
        .optional()?;
    let player = resolved.player_bin.as_deref().and_then(program);
    let previous = match (previous, &player) {
        (Some(key), Some(player)) if !started_by(&tx, &key, player)? => {
            dismiss(&tx, &key)?;
            None
        }
        (previous, _) => previous,
    };
    let legacy_previous: Option<String> = if previous.is_none() && resolved.backend == Backend::Browser {
        tx.query_row(
            "select channel from preview_hosts where session=?",
            [&s.id],
            |r| r.get(0),
        )
        .optional()?
    } else {
        None
    };
    let connect = |key: &str| ipc::Stream::connect(ipc::directory(key).join("gpu"));
    let (key, mut socket) = if let Some((key, socket)) = previous
        .and_then(|key| match connect(&key) {
            Ok(x) => Some((key, x)),
            Err(_) => {
                // It ended while nobody waited for it.
                last_words(&key).clear();
                None
            }
        })
        .or_else(|| legacy_previous.and_then(|key| connect(&key).ok().map(|x| (key, x))))
    {
        tx.execute(
            "insert or replace into preview_workers(session, backend, channel) values(?,?,?)",
            params![s.id, backend_name, key],
        )?;
        if resolved.backend == Backend::Browser {
            tx.execute("delete from preview_hosts where session=?", [&s.id])?;
        }
        (key, socket)
    } else {
        let key = store::token(&tx, "preview")?;
        let dir = ipc::directory(&key);
        store::private_dir(&dir)?;
        let mut startup = Scratch(dir.clone());
        let words = last_words(&key);
        let mut child = match resolved.backend {
            Backend::Native => command
                .arg("--preview-worker")
                .arg(&dir)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(words.stderr())
                .spawn()
                .context("Could not launch native preview worker. Check psychoengine-player")?,
            Backend::Browser => command
                .arg(crate::project::canonical(pack::root())?.join("tools/preview.mjs"))
                .arg(&dir)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(words.stderr())
                .spawn()
                .context("Could not launch preview. Check browser verify")?,
        };
        let start = Instant::now();
        let socket = loop {
            if let Ok(x) = connect(&key) {
                break x;
            }
            if child.try_wait()?.is_some() {
                let told = words.quote_child(&mut child);
                match resolved.backend {
                    Backend::Native => {
                        let player = resolved.player_bin.as_deref().unwrap_or(Path::new("psychoengine-player"));
                        return Err(explain(anyhow::anyhow!("{UNBORN}. Check {} --preview-worker.{told}", player.display())));
                    }
                    Backend::Browser => {
                        bail!("Preview worker failed to start. Check Node and tools/preview.mjs.{told}")
                    }
                }
            }
            if start.elapsed() > Duration::from_secs(6) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(explain(anyhow::anyhow!("{LATE}.{}", words.quote(Duration::ZERO))));
            }
            thread::sleep(Duration::from_millis(25));
        };
        startup.0.clear(); // Worker now owns its socket directory.
        words.follow(child);
        tx.execute(
            "insert or replace into preview_workers(session, backend, channel) values(?,?,?)",
            params![s.id, backend_name, key],
        )?;
        if let Some(player) = &player {
            tx.execute("insert or replace into preview_players(channel, player) values(?,?)", params![key, player])?;
        }
        if resolved.backend == Backend::Browser {
            tx.execute("delete from preview_hosts where session=?", [&s.id])?;
        }
        (key, socket)
    };
    tx.commit()?;
    socket.set_read_timeout(Some(PATIENCE.silence))?;
    socket.set_write_timeout(Some(Duration::from_secs(10)))?;
    work["channel"] = json!(key);
    match writeln!(&mut socket, "{}", work) {
        Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => return Err(e.into()),
        // A worker that ended meanwhile is reported below.
        _ => {}
    }
    let mut lost = false;
    let words = last_words(&key);
    let mut result = follow(socket, &PATIENCE, &mut lost, &mut |progress| {
        words.trim();
        watch(progress)
    });
    if lost {
        result = result.map_err(|e| {
            let gone = e.to_string().starts_with(GONE);
            let told = words.quote(if gone { Duration::from_secs(3) } else { Duration::ZERO });
            if gone {
                words.clear();
            }
            anyhow::anyhow!("{e}{told}")
        });
        // The next request starts a fresh worker instead of finding this one.
        db.sql.execute(
            "delete from preview_workers where session=? and backend=? and channel=?",
            params![s.id, backend_name, key],
        )?;
    }
    result.map_err(explain)
}
/// What the worker of this channel writes when something goes wrong.
fn last_words(channel: &str) -> LastWords {
    LastWords::new(crate::browser::ipc::directory(channel).join(crate::last_words::FILE))
}
/// Which player a file is: its place, when it was written and its size.
fn program(path: &Path) -> Option<String> {
    let info = fs::metadata(path).ok()?;
    let written = info.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(format!("{}/{}/{}", written.as_nanos(), info.len(), path.display()))
}
/// Whether a worker runs this player. Another one stays open when the player is built again, and
/// would go on to draw what the older engine drew.
fn started_by(sql: &rusqlite::Connection, channel: &str, player: &str) -> Result<bool> {
    let known: Option<String> = sql.query_row("select player from preview_players where channel=?", [channel], |r| r.get(0)).optional()?;
    Ok(known.as_deref() == Some(player))
}
/// Let a worker end without waiting for it.
fn dismiss(sql: &rusqlite::Connection, channel: &str) -> Result<()> {
    sql.execute("delete from preview_workers where channel=?", [channel])?;
    sql.execute("delete from preview_players where channel=?", [channel])?;
    if let Ok(mut socket) = crate::browser::ipc::Stream::connect(crate::browser::ipc::directory(channel).join("gpu")) {
        let _ = socket.set_write_timeout(Some(Duration::from_secs(2)));
        let _ = writeln!(&mut socket, "{}", json!({"close": true, "detach": true, "channel": channel}));
    }
    Ok(())
}
/// What to do about a player that can't run the scripts that this engine compiled. Which of the two
/// is older can't be told, and its own words name neither.
pub(crate) fn other_scripts(said: &str, backend: Backend) -> Option<String> {
    if ![world::OTHER_ENGINE, "Incompatible module bytes", "Unsupported module bytecode"].iter().any(|s| said.contains(s)) {
        return None;
    }
    Some(match backend {
        Backend::Native => format!("The native player and this engine were built from different versions, so the player can't run the scripts of this game. Build both from the same source. For the engine run ./scripts/build.sh. For the player: {}. Check PSYCHOENGINE_PLAYER_BIN too, if it is set", crate::desktop::rebuild()),
        Backend::Browser => "The web player in target/client and this engine were built from different versions, so the player can't run the scripts of this game. Build both with ./scripts/build.sh, then make a new build with build.create".into(),
    })
}
/// Whether the player itself may be the reason, and not the request or a slow machine.
fn blames_player(said: &str) -> bool {
    [FAILED, GONE, UNBORN, LATE].iter().any(|s| said.starts_with(s))
}
/// An error of a preview, with a note on the player that drew it if that is older than its source.
fn explained(e: anyhow::Error, backend: Backend, outdated: impl FnOnce() -> Option<String>) -> anyhow::Error {
    if let Some(told) = other_scripts(&e.to_string(), backend) {
        return anyhow::anyhow!(told);
    }
    let note = if backend == Backend::Native && blames_player(&e.to_string()) { outdated() } else { None };
    match note {
        Some(note) => anyhow::anyhow!("{e}{} {note}", if e.to_string().ends_with(['.', '!', '?']) { "" } else { "." }),
        None => older_player(e, backend),
    }
}

/// A recording for the page. Its commands go as text, because `integrity` covers
/// 1.0 versus 1 and JavaScript would write both as 1.
fn replay(recording: &Value) -> Result<Value> {
    if recording.is_null() {
        return Ok(Value::Null);
    }
    let r: world::Recording =
        serde_json::from_value(recording.clone()).context("invalid pinned input recording")?;
    let r = r.as_written();
    let mut out = json!(r);
    if r.epochs.is_empty() {
        let text = r.inputs.iter().map(serde_json::to_string);
        out["inputs"] = json!(text.collect::<std::result::Result<Vec<_>, _>>()?);
    }
    Ok(out)
}

fn close_all(db: &Db, s: &Session, detach: bool) -> Result<Value> {
    use crate::browser::ipc;
    ensure_worker_tables(&db.sql)?;
    let tx = store::transaction(&db.sql)?;
    let mut channels: Vec<String> = Vec::new();
    {
        let mut q = tx.prepare("select channel from preview_workers where session=?")?;
        for row in q.query_map([&s.id], |r| r.get::<_, String>(0))? {
            channels.push(row?);
        }
    }
    {
        let mut q = tx.prepare("select channel from preview_hosts where session=?")?;
        for row in q.query_map([&s.id], |r| r.get::<_, String>(0))? {
            let ch = row?;
            if !channels.contains(&ch) {
                channels.push(ch);
            }
        }
    }
    tx.execute("delete from preview_players where channel in (select channel from preview_workers where session=?)", [&s.id])?;
    tx.execute("delete from preview_workers where session=?", [&s.id])?;
    tx.execute("delete from preview_hosts where session=?", [&s.id])?;
    tx.commit()?;
    let mut closed_any = false;
    for key in channels {
        let Ok(mut socket) = ipc::Stream::connect(ipc::directory(&key).join("gpu")) else {
            last_words(&key).clear();
            continue;
        };
        let _ = socket.set_read_timeout(Some(PATIENCE.silence));
        let _ = socket.set_write_timeout(Some(Duration::from_secs(10)));
        let mut msg = json!({"close": true, "channel": key});
        if detach {
            msg["detach"] = json!(true);
        }
        if writeln!(&mut socket, "{msg}").is_err() {
            continue;
        }
        if detach {
            closed_any = true;
        } else {
            let mut lost = false;
            if follow(socket, &PATIENCE, &mut lost, &mut |_| Ok(())).is_ok() {
                closed_any = true;
            }
        }
    }
    Ok(json!({"closed": closed_any}))
}
pub fn build(db: &Db, s: &Session, a: &Value, rev: &str) -> Result<String> {
    if let Some(b) = a.opt("build") {
        return Ok(b.into());
    }
    let key = format!(
        "preview/{}",
        world::fingerprint(&(&s.id, rev, store::request(a)?))
    );
    let plan = jobs::dispatch(db, s, "build.plan", &json!({"revision":rev}))?;
    let cached:Option<String>=db.sql.query_row(
        "select b.id from builds b join build_seals x on x.id=b.id where b.revision=? and json_extract(x.inputs,'$.fingerprint')=? limit 1",
        params![rev,plan.text("fingerprint")?],|r|r.get(0)).optional()?;
    if let Some(id) = cached {
        return Ok(id);
    }
    let job = jobs::dispatch(
        db,
        s,
        "build.create",
        &json!({"revision":rev,"requestKey":key}),
    )?;
    built(BUILD_LIMIT, || {
        store::check_active(&db.sql, s)?;
        jobs::dispatch(db, s, "job.wait", &json!({"job":job["id"],"timeoutMs":5000}))
    })
}

/// A build that takes longer than this has most likely stopped getting anywhere.
const BUILD_LIMIT: Duration = Duration::from_secs(3600);

/// Wait for a build for as long as a worker is at it, because packing a new
/// player takes minutes on a busy computer. `look` waits a little and says how
/// the job stands. It starts another worker when one was lost.
fn built(limit: Duration, mut look: impl FnMut() -> Result<Value>) -> Result<String> {
    let started = Instant::now();
    loop {
        let job = look()?;
        match job.opt("state") {
            Some("succeeded") => return Ok(job.text("build")?.into()),
            Some("queued" | "running" | "interrupted") if started.elapsed() < limit => {}
            Some("queued" | "running" | "interrupted") => bail!(
                "The build of this preview still runs after {} minutes. Wait for it with job.wait for {} and capture again. Progress: {}",
                limit.as_secs() / 60,
                job["id"],
                job["progress"]
            ),
            _ => bail!("Preview build did not complete. Inspect job.status for {}. {}", job["id"], job["error"]),
        }
    }
}

fn pass_code(name: &str) -> Result<(&'static str, u32)> {
    Ok(match name {
        "beauty" => ("beauty", 0),
        "direct" => ("direct", 1),
        "indirect" => ("indirect", 2),
        "specular" => ("specular", 3),
        "normals" => ("normals", 5),
        "shadow" | "shadows" => ("shadows", 6),
        "albedo" => ("albedo", 7),
        "bounce" => ("bounce", 8),
        "emission" => ("emission", 10),
        "fog" => ("fog", 13),
        "material" => ("material", 15),
        "localRadiance" => ("localRadiance", 17),
        "airVisibility" => ("airVisibility", 18),
        "skin" => ("skin", 19),
        "cloud" => ("cloud", 25),
        other => bail!(
            "unsupported preview pass {other}. Choose beauty, direct, indirect, specular, normals, shadows, albedo, bounce, emission, fog, material, localRadiance, airVisibility, cloud or skin. Stills also have geomNormals, tangents, bitangents, tangentSign, uv, uvChecker, backfaces, position, roughness, metallic, ao and matcap"
        ),
    })
}

fn clip_frames(a: &Value, fps: u32) -> Result<u32> {
    if let Some(duration) = a.get("duration") {
        ensure!(a.get("frames").is_none(), "choose frames or duration");
        let seconds = duration
            .as_f64()
            .filter(|v| v.is_finite() && *v > 0.0 && *v <= 36_000.0)
            .context("duration must be a number of seconds in (0, 36000]")?;
        let frames = (seconds * f64::from(fps)).round() as u64;
        ensure!(
            (2..=36_000).contains(&frames),
            "duration must span 2..36000 frames at the chosen fps"
        );
        return Ok(frames as u32);
    }
    let frames = a.int("frames", 1)?;
    ensure!((1..=36_000).contains(&frames), "frames must be 1..36000");
    Ok(frames)
}

fn retain(
    db: &Db,
    rev: &str,
    dir: &Path,
    file: &str,
    kind: &str,
    meta: &Value,
) -> Result<(Value, PathBuf)> {
    let path = project::local(dir, file)?;
    let data = fs::read(path)?;
    let item = evidence::retain(db, rev, kind, &data, meta.clone())?;
    let ext = match kind {
        "image/png" => "png",
        "video/webm" => "webm",
        "video/mp4" => "mp4",
        "audio/wav" => "wav",
        _ => "bin",
    };
    let dest = project::local(
        &db.root,
        &format!(".engine/previews/{}.{}", item.text("id")?, ext),
    )?;
    project::atomic(&dest, &data)?;
    Ok((item, dest))
}

pub fn release(db: &Db, s: &Session) {
    // The session is already closed. Avoid waiting on GPU work during shutdown.
    let has_worker = db
        .sql
        .query_row(
            "select 1 from preview_workers where session=? limit 1",
            [&s.id],
            |_| Ok(()),
        )
        .is_ok();
    let has_legacy = db
        .sql
        .query_row(
            "select 1 from preview_hosts where session=? limit 1",
            [&s.id],
            |_| Ok(()),
        )
        .is_ok();
    if has_worker || has_legacy {
        let _ = close_all(db, s, true);
    }
}

/// Maximum still/clip dimension per axis (16K 2D texture dimension).
const MAX_PREVIEW_DIM: u32 = 16384;
/// Maximum total clip pixels (`width * height * frames`): covers up to 36,000 frames
/// at 4K UHD (3840×2160) or 9,000 frames at 8K UHD (7680×4320).
const MAX_CLIP_PIXELS: u64 = 300_000_000_000;
/// Maximum combined still/contact-sheet pixels (`width * height * views`): covers
/// a full 16384×16384 still, eight 8K UHD views, or thirty-two 4K UHD views.
const MAX_STILL_PIXELS: u64 = (MAX_PREVIEW_DIM as u64) * (MAX_PREVIEW_DIM as u64);

/// Pictures of a world that is no revision of the project, such as a stage
/// built around one asset, drawn by the native player's preview worker.
pub struct Stills {
    /// One for each camera, in order.
    pub images: Vec<image::RgbaImage>,
    /// For each camera the buffers that its passes are drawn from.
    pub views: Vec<Layers>,
    /// What the worker says it had to load.
    pub about: Value,
}
/// Draw `p` through each camera. Assets are read below `home`. Only the caches
/// of the project change: it gets no revision, build or evidence. `trace` asks
/// for path-traced pictures. `watch` hears about once a second how far they
/// are, and an error from it stops them. `passes` are views of the surfaces and
/// their light beside them: see [`layers`].
#[allow(clippy::too_many_arguments)]
pub fn stills(
    db: &Db,
    s: &Session,
    p: &world::Project,
    home: &Path,
    [w, h]: [u32; 2],
    cameras: &[Value],
    trace: Option<&path_trace::Options>,
    passes: &[String],
    watch: &mut dyn FnMut(&Value) -> Result<()>,
) -> Result<Stills> {
    // Frames until light that is gathered over time has settled.
    const SETTLE: u32 = 32;
    let player = match trace {
        Some(_) => crate::desktop::tracer().map(|(path, _)| path),
        None => crate::desktop::local(),
    };
    let resolved = resolve_backend_with(BackendRequest::Native, player)?;
    let stage = stage::prepare_world(db, p, home, stage::LOOSE)?;
    let scratch = Scratch(project::local(&db.root, &format!(".engine/work/{}", store::token(&db.sql, "preview")?))?);
    store::private_dir(&scratch.0)?;
    let fingerprints = stage::fingerprints_json(&stage.hashes, "standard", &stage.world_sha, &stage.orders_sha, w, h);
    let buffers = layers::needed(passes);
    let trace = trace.map(|options| path_trace::Options { passes: buffers.clone(), ..options.clone() });
    let layered = (trace.is_none() && !buffers.is_empty()).then_some(&buffers);
    let about = send(
        db,
        s,
        &resolved,
        json!({"build":stage.id,"seal":stage.seal,"dir":stage.dir,"work":scratch.0,"width":w,"height":h,"fingerprints":fingerprints,
            "compact":false,"jitter":true,"views":cameras,"tick":0,"warmup":SETTLE,"frames":1,"fps":24,"pathTrace":trace,"layers":layered}),
        &mut |progress| {
            store::check_active(&db.sql, s)?;
            watch(progress)
        },
    )?;
    let sheet = image::load_from_memory(&fs::read(scratch.0.join("image.png"))?)?.to_rgba8();
    // The worker lays them out in rows of this many.
    let count = cameras.len() as u32;
    let across = f64::from(count).sqrt().ceil() as u32;
    ensure!(sheet.dimensions() == (w * across, h * count.div_ceil(across)), "the preview has another size than was asked for");
    let one = |i: u32| image::imageops::crop_imm(&sheet, i % across * w, i / across * h, w, h).to_image();
    let views = if buffers.is_empty() {
        vec![]
    } else {
        (0..cameras.len()).map(|i| Layers::read(&scratch.0, i, &about["layers"][i], [w, h], &buffers, trace.is_some())).collect::<Result<_>>()?
    };
    Ok(Stills { images: (0..count).map(one).collect(), views, about })
}

/// A scene cooked with room for baked light, for the path tracer to work in.
pub struct Bench {
    stage: stage::PreparedStage,
    player: ResolvedBackend,
}
impl Bench {
    /// `p` is one scene whose light asset asks for room.
    pub fn new(db: &Db, p: &world::Project) -> Result<Self> {
        let player = resolve_backend_with(BackendRequest::Native, crate::desktop::tracer().map(|(path, _)| path))?;
        Ok(Self { stage: stage::prepare_world(db, p, &db.root, stage::LOOSE)?, player })
    }
    /// A file of the cooked scene.
    pub fn read(&self, name: &str) -> Result<Vec<u8>> {
        self.stage.read(name)
    }
    /// Trace the light of the scene. The player leaves each finished part in
    /// `folder`. `watch` hears about once a second how far it is, and an error
    /// from it stops the work.
    pub fn bake(&self, db: &Db, s: &Session, folder: &Path, options: &Value, watch: &mut dyn FnMut(&Value) -> Result<()>) -> Result<Value> {
        const SIZE: [u32; 2] = [320, 180];
        let st = &self.stage;
        let fingerprints = stage::fingerprints_json(&st.hashes, "standard", &st.world_sha, &st.orders_sha, SIZE[0], SIZE[1]);
        let about = send(
            db,
            s,
            &self.player,
            // Not as "work": the player clears that when a request is
            // cancelled, and what a stopped bake finished has to stay.
            json!({"mode":"bake","build":st.id,"seal":st.seal,"dir":st.dir,"folder":folder,
                "width":SIZE[0],"height":SIZE[1],"fingerprints":fingerprints,"options":options}),
            &mut |progress| {
                store::check_active(&db.sql, s)?;
                watch(progress)
            },
        )?;
        ensure!(about["baked"].is_object(), "this player cannot bake light. Build one as new as the engine with ./scripts/native.sh");
        Ok(about)
    }
}

struct Settings {
    size: [u32; 2],
    sweep: bool,
    profile: String,
    tick: u32,
    warmup: u32,
    fps: u32,
    frames: u32,
    audio: bool,
    audio_samples: u64,
    clip_format: String,
    pass: (&'static str, u32),
    views: Value,
    path_trace: Option<path_trace::Options>,
    /// Passes of a traced still, beside its picture.
    traced: Vec<String>,
    interface: Option<Interface>,
}
impl Settings {
    fn read(op: &str, a: &Value) -> Result<Self> {
        let [w, h]: [u32; 2] =
            serde_json::from_value(a.get("resolution").cloned().unwrap_or(json!([1280, 720])))?;
        ensure!(
            (64..=MAX_PREVIEW_DIM).contains(&w) && (64..=MAX_PREVIEW_DIM).contains(&h),
            "resolution must be [width,height] up to {MAX_PREVIEW_DIM}x{MAX_PREVIEW_DIM}"
        );
        let sweep = op == "render.sweep";
        if sweep {
            trial::validate(a, w, h)?
        }
        let profile = a.opt("profile").unwrap_or("standard");
        ensure!(
            matches!(profile, "standard" | "compact"),
            "expected standard or compact"
        );
        let tick = a.int("tick", 0)?;
        let warmup = a.int("warmup", if sweep { 1 } else { 16 })?;
        let fps = a.int("fps", 24)?;
        ensure!(
            warmup <= 600 && (1..=240).contains(&fps),
            "warmup 0..600, fps 1..240"
        );
        let frames = clip_frames(a, fps)?;
        let audio = match a.get("audio") {
            Some(v) => v.as_bool().context("audio must be a boolean")?,
            None => false,
        };
        let format = match a.get("format") {
            Some(v) => {
                let fmt = v.as_str().context("format must be webm or mp4")?;
                ensure!(matches!(fmt, "webm" | "mp4"), "choose webm or mp4");
                Some(fmt)
            }
            None => None,
        };
        let mut path_trace = path_trace::Options::parse(a)?;
        let traced = if path_trace.is_some() { layers::asked(a, true)? } else { vec![] };
        let (pass_name, pass_debug) = match a.get("pass") {
            Some(_) if path_trace.is_some() => ("beauty", 0),
            Some(v) => pass_code(v.as_str().context("pass must be a string")?)?,
            None => ("beauty", 0),
        };
        if sweep {
            ensure!(
                frames == 1 && !audio && format.is_none() && pass_debug == 0,
                "render.sweep captures still beauty tiles, not clips or audio"
            );
        }
        if audio {
            ensure!(
                frames > 1,
                "audio requires a multi-frame clip (set frames > 1 or duration)"
            );
        }
        if format.is_some() {
            ensure!(
                frames > 1,
                "video format requires a multi-frame clip (set frames > 1 or duration)"
            );
        }
        let interface = interface_layer::parse(a.get("interface"), [w, h])?;
        ensure!(
            frames == 1 || interface.as_ref().is_none_or(|v| v.mode == Mode::Composite),
            "a clip takes interface:composite. Use film.direct for a layer of every frame"
        );
        let clip_format = format.unwrap_or("webm");
        if frames > 1 && clip_format == "mp4" {
            ensure!(
                w % 2 == 0 && h % 2 == 0,
                "mp4 clips require even width and height"
            );
        }
        let audio_samples = (u64::from(frames) * 48000 + u64::from(fps) / 2) / u64::from(fps);
        let end_tick = u64::from(tick).saturating_add(
            (u64::from(frames - 1) * 60 + u64::from(fps) / 2) / u64::from(fps),
        );
        ensure!(
            end_tick <= u64::from(world::MAX_PLAY_TICKS)
                && u64::from(w) * u64::from(h) * u64::from(frames) <= MAX_CLIP_PIXELS,
            "preview tick or clip pixel budget exceeded"
        );
        if let Some(rec) = a.get("recording") {
            ensure!(
                u64::from(rec.int("ticks", 0)?) >= end_tick,
                "requested clip exceeds recording"
            );
        }
        let views = a.get("views").cloned().unwrap_or(json!([a["camera"]]));
        let count = views.as_array().context("views must be an array")?.len();
        ensure!(
            (1..=8).contains(&count)
                && !(a.get("views").is_some() && a.get("camera").is_some())
                && (frames == 1 || count == 1),
            "choose one camera or 1..8 still views"
        );
        ensure!(
            u64::from(w) * u64::from(h) * count as u64 <= MAX_STILL_PIXELS,
            "contact sheet exceeds {MAX_PREVIEW_DIM}x{MAX_PREVIEW_DIM} pixels ({MAX_STILL_PIXELS})"
        );
        if let Some(options) = path_trace.as_mut().filter(|_| !traced.is_empty()) {
            options.passes = layers::needed(&traced);
            ensure!(
                frames == 1 && views.as_array().is_none_or(|v| v.len() == 1),
                "traced passes belong to one still. For a clip use film.render with pathTrace and passes, and for several views ask once for each"
            );
            ensure!(w <= 2048 && h <= 2048, "traced passes of a still go up to 2048 pixels a side. film.render writes larger ones as OpenEXR");
        }
        ensure!(
            path_trace.is_none() || (!sweep && profile == "standard" && pass_debug == 0),
            "pathTrace draws beauty stills and clips in the standard profile"
        );
        Ok(Self {
            size: [w, h],
            sweep,
            profile: profile.into(),
            tick,
            warmup,
            fps,
            frames,
            audio,
            audio_samples,
            clip_format: clip_format.into(),
            pass: (pass_name, pass_debug),
            views,
            path_trace,
            traced,
            interface,
        })
    }
}

pub fn dispatch(db: &Db, s: &Session, op: &str, a: &Value) -> Result<Value> {
    if op == "render.close" {
        return close_all(db, s, false);
    }
    s.require("read")?;
    if let Some(r) = store::receipt(&db.sql, &s.actor, op, store::request(a)?, a)? {
        return Ok(r);
    }
    if op == "render.export" {
        return frame::export(db, s, a);
    }
    let background = a.flag("background");
    if is_frame_capture(op, a) {
        ensure!(
            path_trace::Options::parse(a)?.is_none(),
            "pathTrace replays a build, optionally with a recording. For a running game use runtime.capture with pathTrace"
        );
        ensure!(
            !background,
            "background applies to stills and clips replayed from a build"
        );
        ensure!(
            a.get("interface").is_none(),
            "interface applies to stills and clips replayed from a build. A live capture shows the player's own"
        );
        return frame::capture(db, s, a);
    }
    if background {
        // Check the request and stage/seal its build now, so the job only captures.
        Settings::read(op, a)?;
        let resolved = resolve_backend(a)?;
        let (rev, pinned_build) = match a.opt("build") {
            Some(explicit) if stage::is_stage_id(explicit) => {
                ensure!(
                    resolved.backend == Backend::Native,
                    "native preview stage {explicit} cannot be rendered by the browser backend; omit build or use backend: \"native\""
                );
                let (rev, _) = stage::locate(db, explicit, a.opt("revision"))?;
                (rev, explicit.to_owned())
            }
            Some(explicit) => (runner::resolve(db, s, a)?, explicit.to_owned()),
            None if resolved.backend == Backend::Native => {
                let rev = runner::resolve(db, s, a)?;
                let staged = stage::prepare(db, s, &rev)?;
                (rev, staged.id)
            }
            None => {
                let rev = runner::resolve(db, s, a)?;
                let id = build(db, s, a, &rev)?;
                (rev, id)
            }
        };
        let mut request = a.clone();
        request["build"] = json!(pinned_build);
        request["revision"] = json!(rev);
        request["backend"] = json!(resolved.backend.as_str());
        return jobs::submit_capture(db, s, a, &rev, request);
    }
    let out = produce(db, s, op, a, &mut |_| store::check_active(&db.sql, s))?;
    store::once(&db.sql, &s.actor, op, a, |tx| {
        store::check_active(tx, s)?;
        Ok(out)
    })
}

/// A path-traced still of a running game: its inputs so far are replayed in
/// the preview worker, so the game itself neither waits nor changes.
pub(crate) fn path_traced(db: &Db, s: &Session, request: &Value) -> Result<Value> {
    produce(db, s, "render.capture", request, &mut |_| {
        store::check_active(&db.sql, s)
    })
}

/// Job entry point. The caller publishes the result with the job's lease.
pub(crate) fn background(db: &Db, s: &Session, request: &Value, watch: Watch) -> Result<Value> {
    produce(db, s, "render.capture", request, watch)
}

fn produce(db: &Db, s: &Session, op: &str, a: &Value, watch: Watch) -> Result<Value> {
    let resolved = if path_trace::Options::parse(a)?.is_some() {
        resolve_tracer(a)?
    } else {
        resolve_backend(a)?
    };
    produce_with(db, s, op, a, resolved, watch)
}

fn produce_with(
    db: &Db,
    s: &Session,
    op: &str,
    a: &Value,
    resolved: ResolvedBackend,
    watch: Watch,
) -> Result<Value> {
    let started = Instant::now();
    let Settings {
        size: [w, h],
        sweep,
        profile,
        tick,
        warmup,
        fps,
        frames,
        audio,
        audio_samples,
        clip_format,
        pass: (pass_name, pass_debug),
        views,
        path_trace,
        traced,
        interface,
    } = Settings::read(op, a)?;
    let (rev, build, dir, seal, base_hashes, base_world_sha, base_orders_sha) = match a.opt("build")
    {
        Some(explicit) if stage::is_stage_id(explicit) => {
            ensure!(
                resolved.backend == Backend::Native,
                "native preview stage {explicit} cannot be rendered by the browser backend; omit build or use backend: \"native\""
            );
            let (rev, staged) = stage::locate(db, explicit, a.opt("revision"))?;
            (
                rev,
                staged.id,
                staged.dir,
                staged.seal,
                staged.hashes,
                staged.world_sha,
                staged.orders_sha,
            )
        }
        Some(explicit) => {
            let rev = runner::resolve(db, s, a)?;
            let dir = jobs::locate(db, explicit)?;
            if resolved.backend == Backend::Native {
                jobs::plays_here(db, explicit)?;
            }
            let seal = pack::sha(&fs::read(dir.join("manifest.json"))?);
            let (hashes, world_sha, orders_sha) = stage::fingerprints_for_sealed(db, &rev, &dir)?;
            (rev, explicit.to_owned(), dir, seal, hashes, world_sha, orders_sha)
        }
        None if resolved.backend == Backend::Native => {
            let rev = runner::resolve(db, s, a)?;
            let staged = stage::prepare(db, s, &rev)?;
            (
                rev,
                staged.id,
                staged.dir,
                staged.seal,
                staged.hashes,
                staged.world_sha,
                staged.orders_sha,
            )
        }
        None => {
            let rev = runner::resolve(db, s, a)?;
            let build = build(db, s, a, &rev)?;
            let dir = jobs::locate(db, &build)?;
            let seal = pack::sha(&fs::read(dir.join("manifest.json"))?);
            let (hashes, world_sha, orders_sha) = stage::fingerprints_for_sealed(db, &rev, &dir)?;
            (rev, build, dir, seal, hashes, world_sha, orders_sha)
        }
    };
    let scratch = Scratch(project::local(
        &db.root,
        &format!(".engine/work/{}", store::token(&db.sql, "preview")?),
    )?);
    store::private_dir(&scratch.0)?;
    let (candidate, candidate_materials_hash) =
        trial::prepare_with_materials(db, &rev, &dir, &build, &scratch.0, a)?;
    let mut effective_hashes = base_hashes;
    if let Some(mat_hash) = candidate_materials_hash {
        effective_hashes.materials = mat_hash;
    }
    let effective_world = candidate.opt("world").unwrap_or(&base_world_sha);
    let effective_orders = candidate.opt("code").unwrap_or(&base_orders_sha);
    let fingerprints = stage::fingerprints_json(
        &effective_hashes,
        &profile,
        effective_world,
        effective_orders,
        w,
        h,
    );
    let mut recording = replay(&a["recording"])?;
    if !recording.is_null()
        && let Some(r) = runner::fitting(db, &rev, &dir, &serde_json::from_value(a["recording"].clone())?)?
    {
        recording = replay(&json!(r))?;
    }
    let setup = started.elapsed().as_millis() as u64;
    let mut meta = send(
        db,
        s,
        &resolved,
        json!({"build":build,"seal":seal,"dir":dir,"work":scratch.0,"width":w,"height":h,
       "fingerprints":fingerprints,
       "series":a["series"],"columns":a["columns"],"candidate":candidate,"compact":profile=="compact",
       "jitter":a.get("jitter").and_then(Value::as_bool).unwrap_or(!sweep),
       "views":views,"tick":tick,"warmup":warmup,"recording":recording,"frames":frames,"fps":fps,
       "audio":audio,"audioSamples":if audio{audio_samples}else{0},"debug":pass_debug,
       "pathTrace":path_trace,"interface":interface,"debugDraw":!sweep&&a.get("debugDraw").and_then(Value::as_bool).unwrap_or(false)}),
        watch,
    )?;
    meta["camera"] = meta["lenses"].clone();
    meta["profile"] = json!({"mode":"preview","warmup":warmup,"quality":profile});
    meta["operation"] = json!(op);
    meta["backend"] = json!(resolved.backend.as_str());
    if let Some(reason) = resolved.fallback {
        meta["backendFallback"] = json!(reason);
    }
    if a.get("pass").is_some() {
        meta["pass"] = json!(pass_name);
    }
    if !sweep && a.get("debugDraw").and_then(Value::as_bool).unwrap_or(false) {
        // Mark the image so it is never mistaken for a clean frame.
        meta["debugDraw"] = json!(true);
    }
    if let Some(v) = &interface {
        meta["interface"] = json!(v);
    }
    if !candidate.is_null() {
        meta["candidate"] = candidate.clone()
    }
    meta["revision"] = json!(rev);
    meta["build"] = json!(build);
    meta["setupMs"] = json!(setup);
    meta["elapsedMs"] = json!(started.elapsed().as_millis() as u64);
    let mut header = meta.clone();
    if sweep {
        // Pin the controls at capture time. A client-supplied tile summary
        // cannot relabel an artifact from another quality, device or clock.
        let host = if meta["browser"].is_null() {
            json!(format!("{}/{}", resolved.backend.as_str(), crate::VERSION))
        } else {
            meta["browser"].clone()
        };
        let conditions=json!({"profile":meta["profile"],"exposure":meta["exposure"],
            "device":meta["device"],"browser":host,"backend":meta["backend"],"jitter":meta["jitter"],
            "resolution":meta["resolution"]});
        let rows = meta["tiles"]
            .as_array_mut()
            .context("missing sample frames")?;
        ensure!(rows.len() <= 256, "too many sample frames");
        for (i, row) in rows.iter_mut().enumerate() {
            let data = fs::read(scratch.0.join(format!("tile-{i}.png")))?;
            ensure!(
                pack::sha(&data) == row["sha256"],
                "sample checksum mismatch"
            );
            let retained = evidence::retain(
                db,
                &rev,
                "image/png",
                &data,
                json!({"operation":op,"build":build,"candidate":candidate["id"],"index":i,"sample":row,"quality":profile,"capture":conditions}),
            )?;
            row["image"] = retained["id"].clone();
        }
        header.as_object_mut().unwrap().remove("tiles");
        header["images"] = json!(rows.iter().map(|r| &r["image"]).collect::<Vec<_>>());
    }
    let (image, path) = retain(db, &rev, &scratch.0, "image.png", "image/png", &header)?;
    let mut out = meta.clone();
    out["previews"] = json!([path]);
    out["image"] = image;
    if interface.is_some_and(|v| v.mode == Mode::Layer) {
        let mut layers = vec![];
        for i in 0..meta["lenses"].as_array().map_or(0, Vec::len) {
            let raw = fs::read(scratch.0.join(format!("interface-{i}.rgba")))?;
            ensure!(raw.len() == (w * h * 4) as usize, "incomplete interface layer");
            let file = format!("interface-{i}.png");
            let png = interface_layer::png(w, h, raw.as_chunks().0.iter().copied())?;
            project::atomic(scratch.0.join(&file), &png)?;
            let about = json!({"operation":op,"build":build,"tick":tick,"index":i,"interface":meta["interface"],"over":out["image"]["id"]});
            let (item, path) = retain(db, &rev, &scratch.0, &file, "image/png", &about)?;
            layers.push(json!({"image":item["id"],"path":path}));
        }
        out["interfaceLayers"] = json!(layers);
    }
    let small = fs::read(scratch.0.join("thumb.jpg"))?;
    ensure!(small.len() <= 262144, "oversized preview");
    let artifact = evidence::retain(
        db,
        &rev,
        "image/jpeg",
        &small,
        json!({"previewOf":out["image"]["id"]}),
    )?;
    out["thumbnails"] = json!([artifact["id"]]);
    if let Some(options) = path_trace.as_ref().filter(|o| !o.passes.is_empty()) {
        let layers = Layers::read(&scratch.0, 0, &meta["layers"][0], [w, h], &options.passes, true)?;
        frame::traced(db, &rev, &layers, &traced, &mut out)?;
    }
    if frames > 1 {
        let clip_file = format!("delivery.{clip_format}");
        let clip_dest = scratch.0.join(&clip_file);
        if audio {
            let wav_bytes = fs::read(scratch.0.join("mix.wav"))
                .context("preview worker did not produce mix.wav")?;
            crate::clip::validate_wav(&wav_bytes, audio_samples)?;
            let audio_meta = json!({
                "operation": op,
                "build": build,
                "revision": rev,
                "tick": tick,
                "frames": frames,
                "fps": fps,
                "rate": 48000,
                "channels": 2,
                "samples": audio_samples,
                "report": meta["audioReport"]
            });
            let (audio_item, audio_path) =
                retain(db, &rev, &scratch.0, "mix.wav", "audio/wav", &audio_meta)?;
            out["audio"] = audio_item;
            out["audioPath"] = json!(audio_path);
        }
        let encoding_now = json!({"phase":"encode","completed":frames,"total":frames});
        watch(&encoding_now)?;
        let (mut most, mut moved) = (0, Instant::now());
        let mut encoding = crate::clip::encode_clip(
            db,
            &crate::clip::ClipSpec {
                input_dir: &scratch.0,
                format: &clip_format,
                adapter: None,
                width: w,
                height: h,
                source_width: w,
                source_height: h,
                frames: frames as usize,
                start: 0,
                fps: [fps, 1],
                audio_samples: audio.then_some(audio_samples),
            },
            &clip_dest,
            &mut |bytes| {
                if bytes > most {
                    most = bytes;
                    moved = Instant::now();
                }
                ensure!(
                    moved.elapsed() < PATIENCE.stall,
                    "Video encoder wrote nothing for {} seconds. Retry the same request.",
                    PATIENCE.stall.as_secs()
                );
                watch(&encoding_now)
            },
            || store::check_active(&db.sql, s),
        )?;
        encoding["codec"] = encoding["video"].clone();
        out["encoding"] = encoding.clone();
        out["format"] = json!(clip_format);
        out["hasAudio"] = json!(audio);
        out["duration"] = json!(f64::from(frames) / f64::from(fps));
        out["elapsedMs"] = json!(started.elapsed().as_millis() as u64);
        meta["encoding"] = encoding;
        meta["format"] = json!(clip_format);
        meta["hasAudio"] = json!(audio);
        let mime = if clip_format == "mp4" {
            "video/mp4"
        } else {
            "video/webm"
        };
        let (video, path) = retain(db, &rev, &scratch.0, &clip_file, mime, &meta)?;
        out["video"] = video;
        out["videoPath"] = json!(path);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_capture_waits_for_its_build_while_a_worker_is_at_it() {
        let wait = |limit, states: &[&str]| {
            let mut states = states.iter();
            built(Duration::from_secs(limit), || {
                Ok(json!({"id":"job_a","state":states.next().unwrap(),"build":"b1","error":"no space",
                    "progress":{"phase":"files","completed":3,"total":40}}))
            })
        };
        assert_eq!(wait(3600, &["queued", "running", "interrupted", "running", "succeeded"]).unwrap(), "b1");
        let failed = wait(3600, &["running", "failed"]).unwrap_err().to_string();
        assert!(failed.contains("job_a") && failed.contains("no space"), "{failed}");
        assert!(wait(3600, &["cancelled"]).is_err());
        let slow = wait(0, &["running"]).unwrap_err().to_string();
        assert!(slow.contains("still runs") && slow.contains("job.wait for \"job_a\"") && slow.contains("\"completed\":3"), "{slow}");
    }

    #[test]
    fn clip_frames_and_passes_validate_cleanly() {
        assert_eq!(clip_frames(&json!({}), 24).unwrap(), 1);
        assert_eq!(clip_frames(&json!({"frames": 48}), 24).unwrap(), 48);
        assert_eq!(clip_frames(&json!({"frames": 36_000}), 60).unwrap(), 36_000);
        assert_eq!(clip_frames(&json!({"duration": 2.0}), 24).unwrap(), 48);
        assert_eq!(clip_frames(&json!({"duration": 61.0}), 24).unwrap(), 1464);
        assert!(clip_frames(&json!({"frames": 10, "duration": 1.0}), 24).is_err());
        assert!(clip_frames(&json!({"frames": 36_001}), 60).is_err());
        assert!(clip_frames(&json!({"duration": 0.0}), 24).is_err());
        assert!(clip_frames(&json!({"duration": 1501.0}), 24).is_err());
        assert!(clip_frames(&json!({"duration": 0.01}), 24).is_err());
        assert_eq!(pass_code("beauty").unwrap(), ("beauty", 0));
        assert_eq!(pass_code("normals").unwrap(), ("normals", 5));
        assert_eq!(pass_code("shadow").unwrap(), ("shadows", 6));
        assert_eq!(pass_code("shadows").unwrap(), ("shadows", 6));
        assert_eq!(pass_code("indirect").unwrap(), ("indirect", 2));
        assert!(pass_code("unknown").is_err());
    }

    #[test]
    fn preview_settings_accept_4k_and_8k_stills_and_clips() {
        // 4K, 8K UHD, 8192x8192, and 16384x16384 stills succeed.
        for [w, h] in [[3840, 2160], [7680, 4320], [8192, 8192], [16384, 16384]] {
            let s = Settings::read("render.capture", &json!({"resolution": [w, h]})).unwrap();
            assert_eq!(s.size, [w, h]);
        }
        // Multi-view contact sheet of 8x 4K UHD stills fits in MAX_STILL_PIXELS.
        let eight_views = vec![Value::Null; 8];
        Settings::read(
            "render.capture",
            &json!({"resolution": [3840, 2160], "views": eight_views}),
        )
        .unwrap();

        // 4K 36,000-frame clip at 240 fps with 600-frame warmup and 8K UHD 120-frame clip fit cleanly.
        Settings::read(
            "render.capture",
            &json!({"resolution": [3840, 2160], "frames": 36_000, "fps": 240, "warmup": 600}),
        )
        .unwrap();
        Settings::read(
            "render.capture",
            &json!({"resolution": [7680, 4320], "frames": 120, "fps": 24}),
        )
        .unwrap();

        // Dimensions beyond 16384, clip pixel budget overflow, and oversized contact sheet fail.
        for bad in [
            json!({"resolution": [16385, 2160]}),
            json!({"resolution": [3840, 16385]}),
            json!({"resolution": [63, 720]}),
            json!({"resolution": [16384, 16384], "frames": 2000, "fps": 24}),
            json!({"resolution": [16384, 16384], "views": [null, null]}),
        ] {
            assert!(Settings::read("render.capture", &bad).is_err(), "{bad}");
        }
    }

    /// Lines arrive after a delay each. The end of the list is a closed socket.
    struct Script(Vec<(u64, &'static str)>, Vec<u8>);
    impl Read for Script {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            if self.1.is_empty() {
                if self.0.is_empty() {
                    return Ok(0);
                }
                let (ms, line) = self.0.remove(0);
                thread::sleep(Duration::from_millis(ms));
                if line.is_empty() {
                    return Err(io::ErrorKind::WouldBlock.into());
                }
                self.1 = format!("{line}\n").into_bytes();
            }
            let n = out.len().min(self.1.len());
            out[..n].copy_from_slice(&self.1[..n]);
            self.1.drain(..n);
            Ok(n)
        }
    }

    #[test]
    fn a_capture_lasts_while_it_advances_and_fails_once_it_stops() {
        let patience = Patience {
            silence: Duration::from_secs(1),
            stall: Duration::from_millis(90),
            line: 1 << 20,
        };
        let run = |rows: Vec<(u64, &'static str)>, stop: u64| {
            let (mut lost, mut heard) = (false, vec![]);
            let result = follow(Script(rows, vec![]), &patience, &mut lost, &mut |p| {
                heard.push(place(p));
                ensure!(p["completed"] != stop, "cancelled");
                Ok(())
            });
            (result.map_err(|e| e.to_string()), lost, heard)
        };
        let one = r#"{"steps":1,"progress":{"phase":"replay"}}"#;
        let two = r#"{"steps":2,"progress":{"phase":"frames","completed":1,"total":9}}"#;
        let three = r#"{"steps":3,"progress":{"phase":"frames","completed":2,"total":9}}"#;
        let four = r#"{"steps":4,"progress":{"phase":"audio"}}"#;
        let done = r#"{"frames":9}"#;
        // Far longer than the stall limit in all, but every step is short.
        let (result, lost, heard) = run(
            vec![(40, one), (40, two), (40, three), (40, four), (40, done)],
            0,
        );
        assert_eq!(result.unwrap(), json!({"frames":9}));
        assert_eq!(
            heard,
            ["replay", "frames, 1 of 9", "frames, 2 of 9", "audio"]
        );
        assert!(!lost);
        // Alive but stuck on one step, then silent, then gone.
        let (result, lost, _) = run(vec![(0, two), (60, two), (60, two), (0, done)], 0);
        assert!(result.unwrap_err().contains("no progress") && !lost);
        for ending in [vec![(0, two), (0, "")], vec![(0, two)]] {
            let (result, lost, _) = run(ending, 0);
            assert!(result.unwrap_err().contains("frames, 1 of 9") && lost);
        }
        let (result, lost, heard) = run(vec![(0, two), (0, three), (0, done)], 2);
        assert_eq!(
            (result.unwrap_err().as_str(), lost, heard.len()),
            ("cancelled", false, 2)
        );
        assert!(
            run(vec![(0, r#"{"error":"No WebGPU"}"#)], 0)
                .0
                .unwrap_err()
                .contains("No WebGPU")
        );
    }

    /// What a clip says that reads 128 points in every frame.
    fn long_answer() -> Value {
        let points: Vec<_> = (0..128)
            .map(|i| json!({"pixel":[i * 9, i * 5],"depth":12.345678 + i as f64,"entity":format!("wall-{i}"),
                "normal":[0.12345678, 0.98765432, -0.1],"color":[0.25, 0.5, 0.75],"material":"painted-plaster"}))
            .collect();
        let frames: Vec<_> = (0..60).map(|i| json!({"frame":i,"points":points})).collect();
        json!({"frames":frames})
    }

    #[test]
    fn a_long_answer_arrives_whole_and_an_endless_one_says_so() -> Result<()> {
        use crate::browser::ipc;
        let answer = long_answer();
        assert!(answer.to_string().len() > 1 << 20);
        // Over the connection of a real worker, after a line of progress.
        let key = store::token(&rusqlite::Connection::open_in_memory()?, "preview")?;
        let dir = ipc::directory(&key);
        store::private_dir(&dir)?;
        let _dir = Scratch(dir.clone());
        let listener = ipc::Listener::bind(dir.join("gpu"))?;
        let says = answer.to_string();
        let worker = thread::spawn(move || {
            let mut socket = listener.incoming().next().unwrap().unwrap();
            writeln!(socket, r#"{{"steps":1,"progress":{{"phase":"frames"}}}}"#).unwrap();
            writeln!(socket, "{says}").unwrap();
            let _ = socket.read(&mut [0]);
        });
        let socket = ipc::Stream::connect(dir.join("gpu"))?;
        socket.set_read_timeout(Some(PATIENCE.silence))?;
        let mut lost = false;
        assert_eq!(follow(socket, &PATIENCE, &mut lost, &mut |_| Ok(()))?, answer);
        assert!(!lost);
        worker.join().unwrap();

        // A line without an end, fast and slow.
        struct Endless(u64);
        impl Read for Endless {
            fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
                thread::sleep(Duration::from_millis(self.0));
                let n = if self.0 == 0 { out.len() } else { 1 };
                out[..n].fill(b' ');
                Ok(n)
            }
        }
        // A busy computer may need long for the fast one, so its time never runs out here.
        for (pause, stall, says, gone) in
            [(0, 600_000, "larger than 2 MB. Ask for fewer", false), (5, 500, "stopped responding", true)]
        {
            let patience = Patience {
                silence: Duration::from_secs(1),
                stall: Duration::from_millis(stall),
                line: 2 << 20,
            };
            let mut lost = false;
            let e = follow(Endless(pause), &patience, &mut lost, &mut |_| Ok(())).unwrap_err();
            assert!(e.to_string().contains(says) && lost == gone, "{e}");
        }
        Ok(())
    }

    struct TempProject(PathBuf);
    impl TempProject {
        fn new(tag: &str, p: &world::Project) -> Result<Self> {
            let id = store::token(&rusqlite::Connection::open_in_memory()?, tag)?;
            let dir = std::env::temp_dir().join(id);
            fs::create_dir(&dir)?;
            project::write(&dir, p)?;
            Ok(Self(dir))
        }
    }
    impl Drop for TempProject {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn open_session(db: &Db) -> Result<Session> {
        let grants = ["read", "stage", "commit", "execute"].map(String::from);
        let opened = db.new_session("ada", &json!({"branch":"main","key":"open/main"}), &grants)?;
        db.session("ada", opened.text("session")?)
    }

    fn collect_all_rel_paths(base: &Path, dir: &Path, out: &mut Vec<String>) -> Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.is_dir() {
                collect_all_rel_paths(base, &path, out)?;
            } else {
                let rel = path
                    .strip_prefix(base)?
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/");
                out.push(rel);
            }
        }
        Ok(())
    }

    #[test]
    fn an_older_player_is_named_as_the_reason() {
        let said = |backend, text: &'static str| format!("{:#}", older_player(anyhow::anyhow!(text), backend));
        for text in ["Preview failed: Unsupported game manifest", "Preview failed: invalid art header"] {
            let told = said(Backend::Native, text);
            assert!(told.contains("PSYCHOENGINE_PLAYER_BIN") && told.contains(text), "{told}");
        }
        assert_eq!(said(Backend::Native, "Preview failed: no camera"), "Preview failed: no camera");
        assert_eq!(said(Backend::Browser, "Preview failed: invalid art header"), "Preview failed: invalid art header");
    }

    #[test]
    fn a_player_older_than_its_source_is_named_however_it_ends() {
        let said = |backend, text: String, note: Option<&str>| format!("{:#}", explained(anyhow::anyhow!(text), backend, || note.map(str::to_owned)));
        let note = Some("It was built before the player's source last changed.");
        for text in [format!("{FAILED}no such field"), format!("{GONE}load). Retry the same request."), format!("{UNBORN}. Check it"), LATE.to_owned()] {
            let told = said(Backend::Native, text.clone(), note);
            assert!(told.starts_with(&text) && told.ends_with(". It was built before the player's source last changed."), "{told}");
            assert_eq!(said(Backend::Native, text.clone(), None), text);
            assert_eq!(said(Backend::Browser, text.clone(), note), text);
        }
        // A slow scene and a large answer say nothing about the player.
        for text in ["Preview worker stopped responding (load). Retry the same request.", "Preview made no progress for 60 seconds (load)."] {
            assert_eq!(said(Backend::Native, text.into(), note), text);
        }
    }

    /// A player that ends at once, as one does whose arguments or files have changed.
    #[test]
    fn a_preview_whose_player_ends_at_the_start_says_which_player_that_was() -> Result<()> {
        let tmp = TempProject::new("preview_unborn", &project::template("blank")?)?;
        let db = Db::open(&tmp.0, "ada")?;
        let s = open_session(&db)?;
        let player = std::env::current_exe()?;
        let resolved = ResolvedBackend { backend: Backend::Native, player_bin: Some(player.clone()), fallback: None };
        let told = send(&db, &s, &resolved, json!({}), &mut |_| Ok(())).unwrap_err().to_string();
        assert!(told.starts_with(UNBORN) && told.contains(&player.display().to_string()), "{told}");
        // This program is no player and says so.
        assert!(told.contains("It ended (") && told.contains("Unrecognized option"), "{told}");
        Ok(())
    }

    /// A worker that ends in the middle of a request, after a panic for example.
    #[test]
    fn a_worker_that_is_gone_is_quoted_and_its_folder_goes() -> Result<()> {
        let tmp = TempProject::new("preview_gone", &project::template("blank")?)?;
        let db = Db::open(&tmp.0, "ada")?;
        let s = open_session(&db)?;
        ensure_worker_tables(&db.sql)?;
        let player = std::env::current_exe()?;
        let resolved = ResolvedBackend { backend: Backend::Native, player_bin: Some(player.clone()), fallback: None };
        let said = "thread 'preview-gpu' panicked at a.rs:1:2:\nno such page\n\n== ended: exit code: 101\n";
        for (left, says) in [(Some(said), "It ended (exit code: 101) and last said: thread 'preview-gpu' panicked at a.rs:1:2: | no such page"), (None, "closed in order")] {
            let key = store::token(&db.sql, "preview")?;
            let dir = crate::browser::ipc::directory(&key);
            store::private_dir(&dir)?;
            let listener = crate::browser::ipc::Listener::bind(dir.join("gpu"))?;
            db.sql.execute("insert or replace into preview_workers(session, backend, channel) values(?,?,?)", params![s.id, "native", key])?;
            db.sql.execute("insert into preview_players(channel, player) values(?,?)", params![key, program(&player)])?;
            if let Some(said) = left {
                fs::write(dir.join(crate::last_words::FILE), said)?;
            }
            let worker = thread::spawn(move || {
                let client = listener.incoming().next().unwrap().unwrap();
                BufReader::new(client).read_line(&mut String::new()).unwrap();
            });
            let told = send(&db, &s, &resolved, json!({}), &mut |_| Ok(())).unwrap_err().to_string();
            worker.join().unwrap();
            assert!(told.starts_with(GONE) && told.contains(says), "{told}");
            assert!(!dir.exists(), "{}", dir.display());
        }
        Ok(())
    }

    /// Two engines may have the same version number and not the same script engine.
    #[test]
    fn a_stage_of_another_engine_is_made_again() -> Result<()> {
        let tmp = TempProject::new("preview_other_engine", &project::template("blank")?)?;
        let db = Db::open(&tmp.0, "ada")?;
        let s = open_session(&db)?;
        let first = stage::prepare(&db, &s, &s.head)?;
        let ours = fs::read(first.dir.join("orders.psbc"))?;
        let theirs = jobs::by_another_engine(&ours);
        // The name of a stage covers its scripts.
        let old = "stage-00000000000000000000";
        let dir = first.dir.with_file_name(old);
        fs::rename(&first.dir, &dir)?;
        fs::write(dir.join("orders.psbc"), &theirs)?;
        let mut manifest: Value = project::json_file(dir.join("manifest.json"))?;
        manifest["build"] = json!(old);
        manifest["files"]["orders.psbc"]["sha256"] = json!(pack::sha(&theirs));
        let manifest = serde_json::to_vec(&manifest)?;
        fs::write(dir.join("manifest.json"), &manifest)?;
        db.sql.execute("update preview_stages set id=?, manifest_sha256=?, orders_sha256=?", params![old, pack::sha(&manifest), pack::sha(&theirs)])?;
        db.sql.execute("update preview_stage_state set stage_id=?", [old])?;
        let told = stage::locate(&db, old, None).err().context("it was taken")?.to_string();
        assert!(told.contains("another version of the engine; omit build"), "{told}");
        let again = stage::prepare(&db, &s, &s.head)?;
        assert_eq!(fs::read(again.dir.join("orders.psbc"))?, ours);
        assert!(stage::prepare(&db, &s, &s.head)?.exact_hit);
        Ok(())
    }

    #[test]
    fn a_player_and_an_engine_of_different_versions_are_named() {
        let old = format!("{FAILED}gameplay module: DecodeError {{ message: \"Incompatible module bytes: produced by a different build of psychoscript.\" }}");
        for text in [old, format!("{FAILED}{}", world::OTHER_ENGINE)] {
            for (backend, build) in [(Backend::Native, "PSYCHOENGINE_PLAYER_BIN"), (Backend::Browser, "target/client")] {
                let told = format!("{:#}", explained(anyhow::anyhow!(text.clone()), backend, || Some("older".into())));
                assert!(told.contains("built from different versions") && told.contains(build) && told.contains("scripts/build.sh"), "{told}");
                assert!(!told.contains("module bytes") && !told.contains("DecodeError"), "{told}");
            }
        }
    }

    /// A worker goes on with the player that it was started with, also after that was built again.
    #[test]
    fn a_worker_of_another_player_is_not_asked_again() -> Result<()> {
        use crate::browser::ipc::Listener;
        let tmp = TempProject::new("preview_other_player", &project::template("blank")?)?;
        let db = Db::open(&tmp.0, "ada")?;
        let s = open_session(&db)?;
        ensure_worker_tables(&db.sql)?;
        // It ends at once, so a request that starts it fails.
        let player = std::env::current_exe()?;
        let resolved = ResolvedBackend { backend: Backend::Native, player_bin: Some(player.clone()), fallback: None };
        for (known, asked) in [(program(&player), true), (Some("built before".into()), false), (None, false)] {
            let key = store::token(&db.sql, "native")?;
            let dir = Scratch(crate::browser::ipc::directory(&key));
            store::private_dir(&dir.0)?;
            let listener = Listener::bind(dir.0.join("gpu"))?;
            let worker = thread::spawn(move || -> Value {
                let mut stream = listener.incoming().flatten().next().unwrap();
                let mut line = String::new();
                BufReader::new(stream.try_clone().unwrap()).read_line(&mut line).unwrap();
                let _ = writeln!(&mut stream, r#"{{"ok":true}}"#);
                serde_json::from_str(&line).unwrap()
            });
            db.sql.execute("insert or replace into preview_workers(session, backend, channel) values(?,'native',?)", params![s.id, key])?;
            if let Some(known) = known {
                db.sql.execute("insert into preview_players(channel, player) values(?,?)", params![key, known])?;
            }
            let answer = send(&db, &s, &resolved, json!({"ping": 1}), &mut |_| Ok(()));
            let heard = worker.join().unwrap();
            assert_eq!((answer.is_ok(), heard["ping"] == 1, heard["close"] == true), (asked, asked, !asked));
        }
        Ok(())
    }

    #[test]
    fn stage_prepares_native_preview_without_wasm_or_compression_and_reuses_cook_on_fast_edits()
    -> Result<()> {
        let template = project::template("blank")?;
        let tmp = TempProject::new("preview_stage_fast", &template)?;
        let db = Db::open(&tmp.0, "ada")?;
        let s = open_session(&db)?;

        // Initial cold stage: must succeed with zero web artifacts (no player_bg.wasm, no .gz/.br).
        let first = stage::prepare(&db, &s, &s.head)?;
        assert!(first.id.starts_with("stage-"));
        assert!(stage::is_stage_id(&first.id));
        assert!(first.cooked, "initial stage must cook scenery");
        assert!(!first.exact_hit);

        let manifest: Value = project::json_file(first.dir.join("manifest.json"))?;
        assert_eq!(manifest["schema"], stage::SCHEMA);
        assert_eq!(manifest["kind"], "native-preview");
        assert_eq!(manifest["build"], first.id);
        assert_eq!(manifest["project"], template.game.id);
        assert_eq!(manifest["version"], crate::VERSION);
        assert_eq!(manifest["renderer"], "spatial");
        assert!(manifest["audioLimits"].is_object());
        let files = manifest["files"].as_object().unwrap();
        for required in ["world.json", "orders.psbc", "scenery.json", "scenery/foundation.mesh"] {
            let entry = files.get(required).unwrap_or_else(|| panic!("missing {required}"));
            assert_eq!(entry["path"], required);
            let on_disk = fs::read(first.dir.join(required))?;
            assert_eq!(entry["bytes"].as_u64(), Some(on_disk.len() as u64));
            assert_eq!(entry["sha256"].as_str(), Some(pack::sha(&on_disk).as_str()));
        }
        let mut all_paths = Vec::new();
        collect_all_rel_paths(&first.dir, &first.dir, &mut all_paths)?;
        assert!(
            !all_paths.iter().any(|p| p.ends_with(".gz")
                || p.ends_with(".br")
                || p.ends_with(".wasm")
                || p.ends_with(".html")
                || p.ends_with(".mjs")),
            "native stage must not contain web/compressed artifacts: {all_paths:?}"
        );

        // Repeat stage on the exact same revision -> instant exact hit, no cook.
        let repeat = stage::prepare(&db, &s, &s.head)?;
        assert_eq!(repeat.id, first.id);
        assert!(!repeat.cooked);
        assert!(repeat.exact_hit);

        // Locate an explicit stage ID back via stage::locate.
        let (located_rev, located) = stage::locate(&db, &first.id, Some(&s.head))?;
        assert_eq!(located_rev, s.head);
        assert_eq!(located.seal, first.seal);
        assert!(stage::locate(&db, &first.id, Some("r_wrong")).is_err());

        // Script-only edit -> fast path skips levels::cook, updates orders.psbc, preserves scenery hashes.
        let script_edit = db.edit(
            &s,
            "script.set",
            &json!({"base": s.head, "key": "edit-script"}),
            |p| {
                let code = p.scripts.get_mut("game").unwrap();
                code.push_str("\n// preview fast path comment\n");
                Ok(json!({}))
            },
        )?;
        let rev_script = script_edit.text("revision")?.to_string();
        let s = db.session("ada", &s.id)?;
        let after_script = stage::prepare(&db, &s, &rev_script)?;
        assert!(!after_script.cooked, "script edit must skip levels::cook");
        assert!(!after_script.exact_hit);
        assert_eq!(after_script.hashes.fixed_scenery, first.hashes.fixed_scenery);
        assert_eq!(after_script.hashes.materials, first.hashes.materials);
        assert_eq!(after_script.hashes.visuals, first.hashes.visuals);
        assert_eq!(after_script.hashes.sky, first.hashes.sky);
        assert_eq!(after_script.world_sha, first.world_sha);

        // Lighting / environment / camera-only edit -> fast path skips levels::cook, updates world.json.
        let light_edit = db.edit(
            &s,
            "game.set",
            &json!({"base": rev_script, "key": "edit-light-cam"}),
            |p| {
                p.game.environment.exposure = 1.45;
                p.game.environment.sun_strength = 4.2;
                p.game.environment.fog = 0.25;
                if let Some(cam) = p.scene.entities.iter_mut().find(|e| e.components.camera.is_some())
                {
                    cam.components.transform.translation = [3.0, 9.0, 18.0];
                }
                Ok(json!({}))
            },
        )?;
        let rev_light = light_edit.text("revision")?.to_string();
        let s = db.session("ada", &s.id)?;
        let after_light = stage::prepare(&db, &s, &rev_light)?;
        assert!(!after_light.cooked, "lighting/environment/camera edit must skip levels::cook");
        assert_ne!(after_light.id, after_script.id);
        assert_ne!(after_light.world_sha, after_script.world_sha);
        assert_eq!(after_light.orders_sha, after_script.orders_sha);
        assert_eq!(after_light.hashes.fixed_scenery, first.hashes.fixed_scenery);
        assert_eq!(after_light.hashes.materials, first.hashes.materials);
        assert_eq!(after_light.hashes.visuals, first.hashes.visuals);
        assert_eq!(after_light.hashes.sky, first.hashes.sky);

        // Verify worker fingerprints JSON matches Frozen Contract 2.
        let fp = stage::fingerprints_json(
            &after_light.hashes,
            "standard",
            &after_light.world_sha,
            &after_light.orders_sha,
            640,
            360,
        );
        assert_eq!(fp["profile"], "standard");
        assert_eq!(fp["gpuGraph"], "");
        assert_eq!(fp["fixedScenery"], after_light.hashes.fixed_scenery);
        assert_eq!(fp["visuals"], after_light.hashes.visuals);
        assert_eq!(fp["materials"], after_light.hashes.materials);
        assert_eq!(fp["sky"], after_light.hashes.sky);
        assert_eq!(fp["world"], after_light.world_sha);
        assert_eq!(fp["orders"], after_light.orders_sha);
        assert_eq!(fp["width"], 640);
        assert_eq!(fp["height"], 360);

        // Actual static scenery change invalidates fixedScenery and runs levels::cook.
        let prop_edit = db.edit(
            &s,
            "scene.patch",
            &json!({"base": rev_light, "key": "add-prop"}),
            |p| {
                p.scene.entities.push(world::Entity {
                    id: "pillar_1".into(),
                    name: "Pillar".into(),
                    parent: None,
                    tags: vec![],
                    components: world::Components {
                        transform: world::Transform::at(2.0, 0.0, -4.0),
                        prop: Some(world::Prop::default()),
                        ..Default::default()
                    },
                });
                Ok(json!({}))
            },
        )?;
        let rev_prop = prop_edit.text("revision")?.to_string();
        let s = db.session("ada", &s.id)?;
        let after_prop = stage::prepare(&db, &s, &rev_prop)?;
        assert!(after_prop.cooked, "adding static scenery must run levels::cook");
        assert_ne!(after_prop.hashes.fixed_scenery, first.hashes.fixed_scenery);

        // Jumping back to rev_light hits the existing stage directly without re-cooking.
        let rollback = stage::prepare(&db, &s, &rev_light)?;
        assert!(!rollback.cooked);
        assert!(rollback.exact_hit);
        assert_eq!(rollback.id, after_light.id);

        Ok(())
    }

    #[test]
    fn trial_prepare_supports_both_native_stage_and_sealed_build() -> Result<()> {
        let template = project::template("blank")?;
        let tmp = TempProject::new("preview_trial_both", &template)?;
        let db = Db::open(&tmp.0, "ada")?;
        let s = open_session(&db)?;

        // 1. Native preview stage (ZERO rows in SQLite `builds` table).
        let build_count: i64 = db
            .sql
            .query_row("select count(*) from builds", [], |r| r.get(0))?;
        assert_eq!(build_count, 0);

        let staged = stage::prepare(&db, &s, &s.head)?;
        let work_stage = Scratch(project::local(&db.root, ".engine/work/trial-stage")?);
        store::private_dir(&work_stage.0)?;
        let args = json!({
            "candidate": {
                "exposure": 1.75,
                "scripts": { "game": "return { step(f) { return {} } }" }
            }
        });
        let cand_stage = trial::prepare(&db, &s.head, &staged.dir, &staged.id, &work_stage.0, &args)?;
        assert_eq!(cand_stage["parent"], staged.seal);
        assert_eq!(cand_stage["exposure"], 1.75);
        assert_eq!(cand_stage["committed"], false);
        assert_eq!(
            pack::sha(&fs::read(work_stage.0.join("world.json"))?),
            cand_stage["world"].as_str().unwrap()
        );
        assert_eq!(
            pack::sha(&fs::read(work_stage.0.join("orders.psbc"))?),
            cand_stage["code"].as_str().unwrap()
        );

        // 2. Sealed build (with builds + build_seals rows and app-<id>/ layout).
        let sealed_id = "0123456789abcdef0123";
        let sealed_dir = project::local(&db.root, &format!(".engine/builds/{sealed_id}"))?;
        let app_dir = sealed_dir.join(format!("app-{sealed_id}"));
        fs::create_dir_all(&app_dir)?;
        let world_bytes = fs::read(staged.dir.join("world.json"))?;
        let orders_bytes = fs::read(staged.dir.join("orders.psbc"))?;
        fs::write(app_dir.join("world.json"), &world_bytes)?;
        fs::write(app_dir.join("orders.psbc"), &orders_bytes)?;
        let sealed_manifest = json!({
            "schema": 1,
            "kind": "local-webgpu",
            "build": sealed_id,
            "files": {
                "world.json": { "path": format!("app-{sealed_id}/world.json"), "bytes": world_bytes.len(), "sha256": pack::sha(&world_bytes) },
                "orders.psbc": { "path": format!("app-{sealed_id}/orders.psbc"), "bytes": orders_bytes.len(), "sha256": pack::sha(&orders_bytes) }
            }
        });
        let manifest_bytes = serde_json::to_vec(&sealed_manifest)?;
        let sealed_sha = pack::sha(&manifest_bytes);
        fs::write(sealed_dir.join("manifest.json"), &manifest_bytes)?;
        fs::write(app_dir.join("manifest.json"), &manifest_bytes)?;
        db.sql.execute(
            "insert into build_seals values(?,?,?,?)",
            params![sealed_id, sealed_sha, "{}", "{}"],
        )?;
        db.sql.execute(
            "insert into builds values(?,?,?,?)",
            params![sealed_id, s.head, format!(".engine/builds/{sealed_id}"), store::now()],
        )?;

        let work_sealed = Scratch(project::local(&db.root, ".engine/work/trial-sealed")?);
        store::private_dir(&work_sealed.0)?;
        let cand_sealed =
            trial::prepare(&db, &s.head, &sealed_dir, sealed_id, &work_sealed.0, &args)?;
        assert_eq!(cand_sealed["parent"], sealed_sha);
        assert_eq!(cand_sealed["exposure"], 1.75);
        assert_eq!(cand_sealed["world"], cand_stage["world"]);
        assert_eq!(cand_sealed["code"], cand_stage["code"]);
        Ok(())
    }

    #[test]
    fn backend_resolution_and_routing_rules_work_cleanly() -> Result<()> {
        let player = PathBuf::from("/fake/psychoengine-player");
        let missing = || Err(anyhow::anyhow!("missing native player"));

        // Argument / env / default precedence.
        assert_eq!(parse_backend(&json!({}), None)?, BackendRequest::Auto);
        assert_eq!(parse_backend(&json!({}), Some("native"))?, BackendRequest::Native);
        assert_eq!(parse_backend(&json!({}), Some("browser"))?, BackendRequest::Browser);
        assert_eq!(
            parse_backend(&json!({"backend": "browser"}), Some("native"))?,
            BackendRequest::Browser
        );
        assert!(parse_backend(&json!({"backend": "vulkan"}), None).is_err());

        // Auto chooses native when player exists, else falls back cleanly to browser.
        let r_auto_native = resolve_backend_with(BackendRequest::Auto, Ok(player.clone()))?;
        assert_eq!(r_auto_native.backend, Backend::Native);
        assert_eq!(r_auto_native.player_bin, Some(player.clone()));
        assert_eq!(r_auto_native.fallback, None);

        let r_auto_fallback = resolve_backend_with(BackendRequest::Auto, missing())?;
        assert_eq!(r_auto_fallback.backend, Backend::Browser);
        assert_eq!(r_auto_fallback.player_bin, None);
        assert_eq!(r_auto_fallback.fallback, Some("native player binary not found"));

        // Native requires local player; errors cleanly when missing.
        let r_native = resolve_backend_with(BackendRequest::Native, Ok(player.clone()))?;
        assert_eq!(r_native.backend, Backend::Native);
        let err = resolve_backend_with(BackendRequest::Native, missing())
            .unwrap_err()
            .to_string();
        assert!(err.contains("psychoengine-player"), "{err}");

        // Browser always resolves to browser even when native player exists.
        let r_browser = resolve_backend_with(BackendRequest::Browser, Ok(player))?;
        assert_eq!(r_browser.backend, Backend::Browser);
        assert_eq!(r_browser.fallback, None);

        // Routing matrix checks: passes/source/run/previewStops go to frame::capture.
        assert!(is_frame_capture("render.capture", &json!({"passes": ["depth"]})));
        assert!(is_frame_capture("render.capture", &json!({"source": "live", "attachment": "a_1"})));
        assert!(is_frame_capture("render.capture", &json!({"previewStops": {"direct": 1.0}})));
        assert!(!is_frame_capture("render.capture", &json!({"pass": "normals"})));
        assert!(!is_frame_capture("render.sweep", &json!({"passes": ["depth"]})));

        // source: "live" rejects explicit backend: "native", accepts auto/browser,
        // and passes: [...] routes into frame::capture cleanly.
        let template = project::template("blank")?;
        let tmp = TempProject::new("preview_routing", &template)?;
        let db = Db::open(&tmp.0, "ada")?;
        let s = open_session(&db)?;

        let err = dispatch(
            &db,
            &s,
            "render.capture",
            &json!({"requestKey": "live-native", "source": "live", "attachment": "att_1", "backend": "native"}),
        )
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("backend \"native\" cannot be used with source \"live\""),
            "unexpected error: {err}"
        );

        let err = dispatch(
            &db,
            &s,
            "render.capture",
            &json!({"requestKey": "live-auto", "source": "live", "attachment": "att_missing", "backend": "auto"}),
        )
        .unwrap_err()
        .to_string();
        assert!(
            !err.contains("not a live capture option") && !err.contains("backend"),
            "live capture with backend:auto should reach live::dispatch, got: {err}"
        );

        // Multi-pass diagnostic capture routes to frame::capture (validates passes cleanly).
        let err = dispatch(
            &db,
            &s,
            "render.capture",
            &json!({"requestKey": "passes-bad", "passes": ["not_a_pass"], "backend": "browser"}),
        )
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("unsupported pass not_a_pass"),
            "passes:[...] should route into frame::capture, got: {err}"
        );
        // Reject invalid option combinations inside frame::capture even when backend is supplied.
        let err = dispatch(
            &db,
            &s,
            "render.capture",
            &json!({"requestKey": "passes-clip", "passes": ["depth"], "frames": 10, "backend": "auto"}),
        )
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("cannot be combined with multi-pass diagnostic buffers"),
            "unexpected error: {err}"
        );
        Ok(())
    }

    #[test]
    fn preview_workers_isolate_backends_and_render_close_closes_all() -> Result<()> {
        use crate::browser::ipc::Listener;
        use std::sync::{Arc, Mutex};

        let template = project::template("blank")?;
        let tmp = TempProject::new("preview_workers_iso", &template)?;
        let db = Db::open(&tmp.0, "ada")?;
        let s = open_session(&db)?;
        ensure_worker_tables(&db.sql)?;

        let spawn_mock_worker = |tag: &str| -> Result<(String, Scratch, Arc<Mutex<Vec<Value>>>, thread::JoinHandle<()>)> {
            let key = store::token(&db.sql, tag)?;
            let dir = crate::browser::ipc::directory(&key);
            store::private_dir(&dir)?;
            let listener = Listener::bind(dir.join("gpu"))?;
            let seen = Arc::new(Mutex::new(Vec::<Value>::new()));
            let seen_bg = Arc::clone(&seen);
            let handle = thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        continue;
                    }
                    let msg: Value = serde_json::from_str(&line).unwrap();
                    let is_close = msg["close"] == true;
                    seen_bg.lock().unwrap().push(msg);
                    let mut writer = stream;
                    if is_close {
                        let _ = writeln!(&mut writer, r#"{{"closed":true}}"#);
                        break;
                    } else {
                        let _ = writeln!(&mut writer, r#"{{"ok":true,"reloaded":true}}"#);
                    }
                }
            });
            Ok((key, Scratch(dir), seen, handle))
        };

        let (native_key, _native_dir, native_seen, native_handle) = spawn_mock_worker("native")?;
        let (browser_key, _browser_dir, browser_seen, browser_handle) = spawn_mock_worker("browser")?;
        let (legacy_key, _legacy_dir, legacy_seen, legacy_handle) = spawn_mock_worker("legacy")?;

        // Register isolated native & browser rows in preview_workers + one legacy preview_hosts row.
        db.sql.execute(
            "insert into preview_workers(session, backend, channel) values(?,?,?)",
            params![s.id, "native", native_key],
        )?;
        db.sql.execute(
            "insert into preview_workers(session, backend, channel) values(?,?,?)",
            params![s.id, "browser", browser_key],
        )?;
        db.sql.execute(
            "insert into preview_hosts(session, channel) values(?,?)",
            params![s.id, legacy_key],
        )?;

        // Send a request to native worker -> only native worker sees it.
        let native_resolved = ResolvedBackend {
            backend: Backend::Native,
            player_bin: Some(PathBuf::from("/unused")),
            fallback: None,
        };
        let reply = send(&db, &s, &native_resolved, json!({"ping": "native"}), &mut |_| Ok(()))?;
        assert_eq!(reply["reloaded"], true);
        assert_eq!(native_seen.lock().unwrap().len(), 1);
        assert_eq!(browser_seen.lock().unwrap().len(), 0);
        assert_eq!(native_seen.lock().unwrap()[0]["ping"], "native");

        // render.close closes BOTH preview_workers backends AND the legacy preview_hosts worker!
        let closed = dispatch(&db, &s, "render.close", &json!({}))?;
        assert_eq!(closed["closed"], true);
        native_handle.join().unwrap();
        browser_handle.join().unwrap();
        legacy_handle.join().unwrap();

        assert_eq!(native_seen.lock().unwrap().last().unwrap()["close"], true);
        assert_eq!(browser_seen.lock().unwrap().last().unwrap()["close"], true);
        assert_eq!(legacy_seen.lock().unwrap().last().unwrap()["close"], true);

        let workers_left: i64 = db.sql.query_row(
            "select count(*) from preview_workers where session=?",
            [&s.id],
            |r| r.get(0),
        )?;
        let legacy_left: i64 = db.sql.query_row(
            "select count(*) from preview_hosts where session=?",
            [&s.id],
            |r| r.get(0),
        )?;
        assert_eq!((workers_left, legacy_left), (0, 0));

        // Second render.close reports closed: false cleanly.
        let closed_again = dispatch(&db, &s, "render.close", &json!({}))?;
        assert_eq!(closed_again["closed"], false);
        Ok(())
    }

    #[test]
    fn stage_pruning_bounds_disk_usage_and_planar_sets_renderer() -> Result<()> {
        let mut p = project::template("blank")?;
        p.ui["plane"] = json!({"axis": "xy", "height": 12.0, "center": [0, 0]});
        let tmp = TempProject::new("preview_planar_prune", &p)?;
        let db = Db::open(&tmp.0, "ada")?;
        let s = open_session(&db)?;

        let staged = stage::prepare(&db, &s, &s.head)?;
        let manifest: Value = project::json_file(staged.dir.join("manifest.json"))?;
        assert_eq!(manifest["renderer"], "planar");
        assert!(manifest["files"].get("interface.pui").is_some());
        assert!(staged.dir.join("interface.pui").is_file());

        // Populate 20 dummy stage directories and ensure pruning retains at most 16.
        let stages_root = project::local(&db.root, ".engine/preview-stages")?;
        for i in 0..20 {
            let dummy = stages_root.join(format!("stage-{i:020x}"));
            fs::create_dir_all(&dummy)?;
            fs::write(dummy.join("manifest.json"), b"{}")?;
        }
        // Trigger a new stage (script edit) which runs pruning.
        let edited = db.edit(
            &s,
            "script.set",
            &json!({"base": s.head, "key": "prune-trigger"}),
            |proj| {
                proj.scripts
                    .get_mut("game")
                    .unwrap()
                    .push_str("\n// trigger prune\n");
                Ok(json!({}))
            },
        )?;
        let rev2 = edited.text("revision")?.to_string();
        let s = db.session("ada", &s.id)?;
        let newest = stage::prepare(&db, &s, &rev2)?;
        assert!(!newest.cooked);

        let kept: Vec<_> = fs::read_dir(&stages_root)?
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| !name.starts_with('.'))
            .collect();
        assert!(kept.len() <= 16, "expected at most 16 stage dirs, found {}: {kept:?}", kept.len());
        assert!(kept.contains(&newest.id), "active stage must not be pruned");
        Ok(())
    }

    #[test]
    fn produce_with_native_worker_sends_fingerprints_and_surfaces_metadata() -> Result<()> {
        use crate::browser::ipc::Listener;
        use std::sync::{Arc, Mutex};

        let template = project::template("blank")?;
        let tmp = TempProject::new("preview_native_e2e", &template)?;
        let db = Db::open(&tmp.0, "ada")?;
        let s = open_session(&db)?;
        ensure_worker_tables(&db.sql)?;

        let key = store::token(&db.sql, "native_e2e")?;
        let sock_dir = crate::browser::ipc::directory(&key);
        store::private_dir(&sock_dir)?;
        let _sock_guard = Scratch(sock_dir.clone());
        let listener = Listener::bind(sock_dir.join("gpu"))?;
        let requests = Arc::new(Mutex::new(Vec::<Value>::new()));
        let req_bg = Arc::clone(&requests);

        let worker = thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    continue;
                }
                let msg: Value = serde_json::from_str(&line).unwrap();
                let mut writer = stream;
                if msg["close"] == true {
                    let _ = writeln!(&mut writer, r#"{{"closed":true}}"#);
                    break;
                }
                let work = PathBuf::from(msg["work"].as_str().unwrap());
                // Minimal valid 1x1 PNG + tiny JPEG header bytes for thumb.
                let png = pack::png_bytes(&::image::RgbaImage::new(1, 1)).unwrap();
                fs::write(work.join("image.png"), &png).unwrap();
                fs::write(work.join("thumb.jpg"), b"\xff\xd8\xff\xd9").unwrap();
                let is_second = !req_bg.lock().unwrap().is_empty();
                req_bg.lock().unwrap().push(msg);
                let reply = json!({
                    "warm": is_second,
                    "loaded": !is_second,
                    "reloaded": is_second,
                    "frames": 1,
                    "fps": 24,
                    "tick": 0,
                    "digest": "0000",
                    "warmup": 16,
                    "lenses": [{"eye": [0, 8, 16], "target": [0, 1, 0], "fov": 52, "roll": 0}],
                    "resolution": [640, 360]
                });
                let _ = writeln!(&mut writer, "{reply}");
            }
        });

        db.sql.execute(
            "insert into preview_workers(session, backend, channel) values(?,?,?)",
            params![s.id, "native", key],
        )?;

        let resolved = ResolvedBackend {
            backend: Backend::Native,
            player_bin: Some(PathBuf::from("/unused")),
            fallback: None,
        };
        let out1 = produce_with(
            &db,
            &s,
            "render.capture",
            &json!({"requestKey": "cap-1", "resolution": [640, 360], "profile": "standard"}),
            resolved.clone(),
            &mut |_| Ok(()),
        )?;
        assert_eq!(out1["backend"], "native");
        assert_eq!(out1["reloaded"], false);
        assert!(out1["build"].as_str().unwrap().starts_with("stage-"));
        assert!(out1["image"]["id"].is_string());

        // Second capture reuses explicit returned stage ID with a candidate exposure override.
        let stage_id = out1["build"].as_str().unwrap().to_owned();
        let out2 = produce_with(
            &db,
            &s,
            "render.capture",
            &json!({
                "requestKey": "cap-2",
                "build": stage_id,
                "resolution": [640, 360],
                "profile": "standard",
                "candidate": { "exposure": 1.5 }
            }),
            resolved,
            &mut |_| Ok(()),
        )?;
        assert_eq!(out2["backend"], "native");
        assert_eq!(out2["reloaded"], true);
        assert_eq!(out2["build"], stage_id);
        assert_eq!(out2["candidate"]["exposure"], 1.5);

        let seen = requests.lock().unwrap().clone();
        assert_eq!(seen.len(), 2);
        let fp1 = &seen[0]["fingerprints"];
        let fp2 = &seen[1]["fingerprints"];
        assert_eq!(fp1["profile"], "standard");
        assert_eq!(fp1["width"], 640);
        assert_eq!(fp1["height"], 360);
        assert_eq!(fp1["fixedScenery"], fp2["fixedScenery"]);
        assert_eq!(fp1["visuals"], fp2["visuals"]);
        assert_eq!(fp1["materials"], fp2["materials"]);
        assert_eq!(fp1["sky"], fp2["sky"]);
        assert_eq!(fp1["gpuGraph"], fp2["gpuGraph"]);
        assert_ne!(fp1["world"], fp2["world"]);
        assert_eq!(fp2["world"], out2["candidate"]["world"]);
        assert_eq!(fp2["orders"], out2["candidate"]["code"]);

        let closed = dispatch(&db, &s, "render.close", &json!({}))?;
        assert_eq!(closed["closed"], true);
        worker.join().unwrap();
        Ok(())
    }

    #[test]
    fn produce_with_candidate_material_params_updates_materials_fingerprint_only() -> Result<()> {
        use crate::browser::ipc::Listener;
        use std::sync::{Arc, Mutex};

        let mut p = project::template("blank")?;
        crate::materials::edit(
            &mut p,
            "material.set",
            &json!({
                "id": "bronze",
                "material": {
                    "roughness": 0.4,
                    "params": {
                        "patina": {"kind": "scalar", "default": 0.3, "min": 0.0, "max": 1.0}
                    },
                    "surface": "var o = oe_surface(p);\no.roughness = params.patina;\nreturn o;"
                }
            }),
        )?;
        crate::materials::edit(
            &mut p,
            "material.instance",
            &json!({
                "id": "bronze_aged",
                "instance": {
                    "parent": "bronze",
                    "params": { "patina": 0.6 }
                }
            }),
        )?;
        let tmp = TempProject::new("preview_cand_mat_fp", &p)?;
        let db = Db::open(&tmp.0, "ada")?;
        let s = open_session(&db)?;
        ensure_worker_tables(&db.sql)?;

        let key = store::token(&db.sql, "mat_fp_worker")?;
        let sock_dir = crate::browser::ipc::directory(&key);
        store::private_dir(&sock_dir)?;
        let _sock_guard = Scratch(sock_dir.clone());
        let listener = Listener::bind(sock_dir.join("gpu"))?;
        let requests = Arc::new(Mutex::new(Vec::<Value>::new()));
        let req_bg = Arc::clone(&requests);

        let worker = thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    continue;
                }
                let msg: Value = serde_json::from_str(&line).unwrap();
                let mut writer = stream;
                if msg["close"] == true {
                    let _ = writeln!(&mut writer, r#"{{"closed":true}}"#);
                    break;
                }
                let work = PathBuf::from(msg["work"].as_str().unwrap());
                let png = pack::png_bytes(&::image::RgbaImage::new(1, 1)).unwrap();
                fs::write(work.join("image.png"), &png).unwrap();
                fs::write(work.join("thumb.jpg"), b"\xff\xd8\xff\xd9").unwrap();
                req_bg.lock().unwrap().push(msg);
                let reply = json!({
                    "warm": true,
                    "loaded": false,
                    "reloaded": true,
                    "frames": 1,
                    "fps": 24,
                    "tick": 0,
                    "digest": "0000",
                    "warmup": 16,
                    "lenses": [{"eye": [0, 8, 16], "target": [0, 1, 0], "fov": 52, "roll": 0}],
                    "resolution": [640, 360]
                });
                let _ = writeln!(&mut writer, "{reply}");
            }
        });

        db.sql.execute(
            "insert into preview_workers(session, backend, channel) values(?,?,?)",
            params![s.id, "native", key],
        )?;
        let resolved = ResolvedBackend {
            backend: Backend::Native,
            player_bin: Some(PathBuf::from("/unused")),
            fallback: None,
        };

        let out1 = produce_with(
            &db,
            &s,
            "render.capture",
            &json!({"requestKey": "mcap-1", "resolution": [640, 360]}),
            resolved.clone(),
            &mut |_| Ok(()),
        )?;
        let stage_id = out1["build"].as_str().unwrap().to_owned();
        let out2 = produce_with(
            &db,
            &s,
            "render.capture",
            &json!({
                "requestKey": "mcap-2",
                "build": stage_id,
                "resolution": [640, 360],
                "candidate": {
                    "materialParams": { "bronze_aged": { "patina": 0.9 } }
                }
            }),
            resolved,
            &mut |_| Ok(()),
        )?;
        assert_eq!(out2["candidate"]["materialParams"], json!(["bronze_aged"]));
        assert_eq!(out2["candidate"]["committed"], false);

        let seen = requests.lock().unwrap().clone();
        assert_eq!(seen.len(), 2);
        let fp1 = &seen[0]["fingerprints"];
        let fp2 = &seen[1]["fingerprints"];
        assert_ne!(
            fp1["materials"], fp2["materials"],
            "candidate materialParams must update fingerprints.materials for ReloadTier::Materials"
        );
        assert_eq!(fp1["fixedScenery"], fp2["fixedScenery"]);
        assert_eq!(fp1["visuals"], fp2["visuals"]);
        assert_eq!(fp1["sky"], fp2["sky"]);
        assert_eq!(fp1["gpuGraph"], fp2["gpuGraph"]);
        assert_ne!(fp1["world"], fp2["world"]);
        assert_eq!(fp1["orders"], fp2["orders"]);

        let closed = dispatch(&db, &s, "render.close", &json!({}))?;
        assert_eq!(closed["closed"], true);
        worker.join().unwrap();
        Ok(())
    }
}
