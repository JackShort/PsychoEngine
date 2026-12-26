//! A process that stays for a while after a slow call on a run, so that the next calls find
//! its world open (`runner::warm`). One of them serves all projects of a user.
//!
//! It answers with the same `handle` as the call itself would, with the caller's own actor,
//! grants, root and state folder. All it has for itself is open worlds. So it may end at any
//! moment: the caller then runs the call, and finds the receipt if that was already saved.
use super::{Client, protocol};
use crate::{error::{Args, Fault}, registry, runner::warm, service::Service};
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    env, io,
    path::{Path, PathBuf},
    sync::{Mutex, atomic::{AtomicUsize, Ordering}},
    thread,
    time::{Duration, Instant},
};

#[cfg(unix)]
#[path = "resident/unix.rs"]
mod system;
#[cfg(windows)]
#[path = "resident/windows.rs"]
mod system;
pub use system::Caller;

/// Calls that read one run and go on from it. Others replay it or wait.
const CALLS: &[&str] = &[
    "run.start", "run.input", "run.step", "run.until", "run.seek", "run.fork", "run.restore", "run.reload",
    "run.intervene", "run.stop", "run.snapshot", "run.subscribe", "run.inspect", "run.interventions", "run.events",
    "run.query", "play.inspect", "play.actors", "play.why", "physics.query", "trace.explain",
];

/// Run a call of the command line. With `ENGINE_RESIDENT=0` no process stays, and with 1 one
/// stays after a quick call too.
pub fn call(client: &Client, op: &str, args: Value) -> Result<Value> {
    let wish = env::var("ENGINE_RESIDENT").unwrap_or_default();
    let fits = client.socket.is_none() && CALLS.contains(&op) && wish != "0";
    let Some(at) = fits.then(address).flatten() else { return client.call(op, args) };
    if let Some(out) = ask(&at, &client.service, op, &args) {
        return out;
    }
    let (session, run) = (args["session"].clone(), args["run"].clone());
    let out = client.call(op, args)?;
    if warm::worth_it(wish == "1") {
        let run = out.get("run").unwrap_or(&run);
        let _ = stay(&at, &request(&client.service, "run.inspect", &json!({"session":session,"run":run})));
    }
    Ok(out)
}
/// For a program that makes many calls of any kind, such as the host of a live game: start the
/// process and say where it listens and what each request brings besides `op`, `args` and `actor`.
/// None where no process stays. Once it doesn't answer any more, the caller asks for it again.
pub fn offer(service: &Service) -> Option<Value> {
    if env::var("ENGINE_RESIDENT").is_ok_and(|v| v == "0") {
        return None;
    }
    let at = address()?;
    stay(&at, &request(service, "capabilities", &json!({}))).ok()?;
    let mut each = request(service, "", &json!({}));
    let fields = each.as_object_mut()?;
    ["op", "args", "actor"].iter().for_each(|k| drop(fields.remove(*k)));
    Some(json!({"address":at,"request":each}))
}
fn request(service: &Service, op: &str, args: &Value) -> Value {
    let whole = |p: &Path| std::path::absolute(p).unwrap_or_else(|_| p.into());
    json!({"api":world::ENGINE_API,"id":"run","schema":&*registry::DIGEST,"op":op,"args":args,"actor":service.actor,
        "grants":service.allowed,"root":service.scope.as_deref().map(whole),"state":whole(&service.state)})
}
fn answer(request: &Value) -> Value {
    let mut service = Service::local();
    service.actor = request.opt("actor").unwrap_or_default().into();
    service.allowed = request["grants"].as_array().into_iter().flatten().filter_map(|g| Some(g.as_str()?.into())).collect();
    service.scope = request.opt("root").map(Into::into);
    service.state = request.opt("state").unwrap_or_default().into();
    super::handle(&service, request)
}
/// None if no process stays, or if it went before it answered. Also for a general error: that may
/// come from what the process cannot do and the caller can, such as reading a folder.
fn ask(at: &Path, service: &Service, op: &str, args: &Value) -> Option<Result<Value>> {
    let mut stream = system::connect(at)?;
    let mut out = protocol::exchange(&mut stream, &request(service, op, args)).ok()?;
    match out["error"].take() {
        Value::Null => Some(Ok(out.get_mut("result")?.take())),
        error if error["code"] == "invalid_request" => None,
        error => error.is_object().then(|| Err(Fault(error).into())),
    }
}
/// Where the process of this user, program and environment listens.
fn address() -> Option<PathBuf> {
    let mut hash = blake3::Hasher::new();
    let ours = ["ENGINE_", "PSYCHOENGINE_", "PE_", "PHYSICS_", "VFX_"];
    let mut vars: Vec<_> = env::vars_os()
        // The state folder comes with each request, and the wish for a process is the caller's.
        .filter(|(k, _)| k != "ENGINE_STATE" && k != "ENGINE_RESIDENT" && k.to_str().is_some_and(|k| ours.iter().any(|o| k.to_ascii_uppercase().starts_with(o))))
        .collect();
    vars.sort();
    for text in vars.iter().flat_map(|(k, v)| [k, v]) {
        hash.update(&(text.len() as u64).to_le_bytes());
        hash.update(text.as_encoded_bytes());
    }
    system::address(hash)
}
/// Start the process and hand it the run to open.
fn stay(at: &Path, first: &Value) -> Result<()> {
    if system::connect(at).is_some() {
        return Ok(());
    }
    system::start(at, &first.to_string())?;
    let start = Instant::now();
    while system::connect(at).is_none() && start.elapsed() < Duration::from_millis(400) {
        thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

static BUSY: AtomicUsize = AtomicUsize::new(0);
static LAST: Mutex<Option<Instant>> = Mutex::new(None);
struct Busy;
impl Busy {
    fn new() -> Self {
        BUSY.fetch_add(1, Ordering::AcqRel);
        Self
    }
}
impl Drop for Busy {
    fn drop(&mut self) {
        *LAST.lock().unwrap() = Some(Instant::now());
        BUSY.fetch_sub(1, Ordering::AcqRel);
    }
}
/// The process that stays. Its first request comes on standard input. Others that come
/// meanwhile wait until that run is open.
pub fn serve(at: PathBuf) -> Result<()> {
    let Some(mut listener) = system::claim(&at)? else { return Ok(()) };
    let first = Busy::new();
    thread::spawn(move || {
        loop {
            thread::sleep(warm::STAY / 60);
            if BUSY.load(Ordering::Acquire) > 0 {
                continue;
            }
            let idle = LAST.lock().unwrap().is_some_and(|last| last.elapsed() > warm::STAY);
            if idle || !system::found(&at) {
                system::leave(&at);
                std::process::exit(0);
            }
        }
    });
    if let Ok(Some(request)) = protocol::frame(&mut io::stdin().lock()) {
        answer(&request);
    }
    drop(first);
    loop {
        let Some(mut stream) = listener.accept()? else { continue };
        let busy = Busy::new();
        protocol::worker(move || {
            let _busy = busy;
            system::limit(&mut stream, protocol::SERVER_TIMEOUT);
            super::CALLER.set(system::Caller::new(&stream));
            let _ = protocol::serve(&mut stream, answer);
        });
    }
}
