#![deny(clippy::all)]
//! Daemon lifecycle, universal liveness (M-ALL-1), structured error (M-ALL-2),
//! and zero-leak shutdown/crash invariants (M-ALL-3).
use engine::{
    error,
    service::{GRANTS, Service},
    transport::Client,
};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicU32, Ordering},
    thread,
    time::{Duration, Instant},
};

fn engine_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_engine"))
}

struct TrialDir {
    root: PathBuf,
    sock_dir: PathBuf,
}

impl TrialDir {
    fn new(label: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let seq = NEXT.fetch_add(1, Ordering::Relaxed);
        let id = format!("pe-daemon-{label}-{}-{seq}", std::process::id());
        let root = std::env::temp_dir().join(&id);
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();

        // Keep AF_UNIX socket paths short (macOS sun_path is 104 bytes).
        let sock_base = if cfg!(unix) {
            PathBuf::from("/tmp")
        } else {
            std::env::temp_dir()
        };
        let sock_dir = sock_base.join(format!("pe-s-{}-{seq}", std::process::id()));
        let _ = fs::remove_dir_all(&sock_dir);
        fs::create_dir_all(&sock_dir).unwrap();
        Self { root, sock_dir }
    }

    fn state_dir(&self) -> PathBuf {
        self.root.join("state")
    }

    fn socket_path(&self, name: &str) -> PathBuf {
        if cfg!(windows) {
            let id = self.sock_dir.file_name().unwrap().to_str().unwrap();
            return PathBuf::from(format!(r"\\.\pipe\{id}-{name}"));
        }
        self.sock_dir.join(format!("{name}.sock"))
    }
}

impl Drop for TrialDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
        let _ = fs::remove_dir_all(&self.sock_dir);
    }
}

/// Whether the endpoint exists. Looking a pipe up by path would connect to it.
fn bound(socket: &Path) -> bool {
    if cfg!(windows) {
        let name = socket.file_name().unwrap();
        return fs::read_dir(r"\\.\pipe\")
            .unwrap()
            .any(|e| e.is_ok_and(|e| e.file_name() == name));
    }
    fs::symlink_metadata(socket).is_ok()
}

struct DaemonGuard {
    child: Option<Child>,
    pid: u32,
    socket: PathBuf,
}

impl DaemonGuard {
    fn spawn(trial: &TrialDir, actor: &str, socket_name: &str) -> Self {
        let socket = trial.socket_path(socket_name);
        let _ = fs::remove_file(&socket);
        let mut child = Command::new(engine_bin())
            .args([
                "--root",
                trial.root.to_str().unwrap(),
                "--actor",
                actor,
                "daemon",
                "--socket",
                socket.to_str().unwrap(),
            ])
            .env("ENGINE_STATE", trial.state_dir())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn engine daemon");
        let pid = child.id();

        let deadline = Instant::now() + Duration::from_secs(10);
        while !bound(&socket) {
            if let Ok(Some(status)) = child.try_wait() {
                let out = child.wait_with_output().unwrap();
                panic!(
                    "daemon {pid} exited early ({status}) before binding {}: stdout={:?} stderr={:?}",
                    socket.display(),
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr),
                );
            }
            assert!(
                Instant::now() < deadline,
                "daemon {pid} did not bind socket {}",
                socket.display()
            );
            thread::sleep(Duration::from_millis(20));
        }
        Self {
            child: Some(child),
            pid,
            socket,
        }
    }

    fn client(&self, trial: &TrialDir, actor: &str) -> Client {
        let mut service = Service::local();
        service.actor = actor.into();
        service.allowed = GRANTS.iter().map(|g| (*g).to_string()).collect();
        service.scope = Some(trial.root.clone());
        service.state = trial.state_dir();
        Client {
            service,
            socket: Some(self.socket.clone()),
        }
    }

    fn kill_and_reap(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for DaemonGuard {
    fn drop(&mut self) {
        self.kill_and_reap();
        let _ = fs::remove_file(&self.socket);
    }
}

#[cfg(unix)]
fn process_gone(pid: u32) -> bool {
    let status = Command::new("/bin/kill")
        .args(["-0", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    matches!(status, Ok(s) if !s.success())
}

#[cfg(windows)]
fn process_gone(pid: u32) -> bool {
    let out = Command::new("tasklist")
        .args(["/NH", "/FO", "CSV", "/FI", &format!("PID eq {pid}")])
        .output()
        .unwrap();
    out.status.success() && !String::from_utf8_lossy(&out.stdout).contains(&format!("\"{pid}\""))
}

fn assert_alive(client: &Client, expected_actor: &str) {
    let cap = client
        .call("capabilities", json!({}))
        .expect("M-ALL-1: daemon stopped answering capabilities");
    assert_eq!(cap["actor"], json!(expected_actor));
}

fn assert_structured_fault(op: &str, err: &anyhow::Error) -> Value {
    let v = error::message(op, err);
    assert_eq!(v["ok"], json!(false), "M-ALL-2: ok must be false: {v}");
    assert!(
        v["code"].as_str().is_some_and(|s| !s.is_empty()),
        "M-ALL-2: missing code: {v}"
    );
    assert!(
        v["message"].as_str().is_some_and(|s| !s.is_empty()),
        "M-ALL-2: missing message: {v}"
    );
    v
}

fn register_all_plugins() {
    pe_atmosphere::register_all();
    pe_ocean::register_all();
    pe_vfx::register_all();
    pe_animation::register_all();
    pe_cloth::register_all();
    pe_fluids::register_all();
    pe_vegetation::register_all();
    pe_audio::register_all();
    pe_vehicles::register_all();
    pe_destruction::register_all();
    pe_crowds::register_all();
    pe_network::register_all();
    pe_cinema::register_all();
    pe_navigation::register_all();
    pe_npc::register_all();
    pe_pcg::register_all();
    pe_ui::register_all();
    pe_importers::register_all();
    pe_modeler::register_all();
    pe_fluid_studio::register_all();
    pe_light_baker::register_all();
    pe_terrain::register_all();
}

#[test]
fn daemon_survives_hostile_requests_and_recovers_after_kill() {
    register_all_plugins();
    let trial = TrialDir::new("life");
    let actor = "life";
    let mut daemon = DaemonGuard::spawn(&trial, actor, "d1");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&daemon.socket).unwrap().permissions().mode() & 0o777,
            0o600,
            "daemon socket must be owner-only 0600"
        );
    }

    let client = daemon.client(&trial, actor);
    assert_alive(&client, actor);

    // Create a project and open a session through the live daemon socket.
    let project = trial.root.join("game");
    let created = client
        .call(
            "project.create",
            json!({"path": project, "template": "blank", "requestKey": "k-create"}),
        )
        .unwrap();
    let head = created["revision"].as_str().unwrap().to_string();
    let opened = client
        .call(
            "session.open",
            json!({"project": project, "branch": "main", "requestKey": "k-open"}),
        )
        .unwrap();
    let sid = opened["session"].as_str().unwrap().to_string();

    // Feed a battery of invalid/hostile requests; daemon must stay healthy (M-ALL-1) and every
    // failure must carry structured code + message (M-ALL-2).
    let hostile: &[(&str, Value)] = &[
        ("no.such.command", json!({})),
        ("scene.query", json!({})),
        ("scene.query", json!({"session": "s_missing"})),
        ("scene.query", json!({"session": sid, "unknownArg": 1})),
        ("scene.query", json!({"session": sid, "limit": "not-an-int"})),
        (
            "scene.patch",
            json!({"session": sid, "base": "r_stale", "requestKey": "bad-base", "ops": []}),
        ),
        (
            "scene.patch",
            json!({
                "session": sid,
                "base": head,
                "requestKey": "bad-op",
                "ops": [{"op": "component.set", "entity": "nobody", "component": "Body", "value": {}}]
            }),
        ),
    ];
    for (op, args) in hostile {
        let err = client
            .call(op, args.clone())
            .expect_err(&format!("expected error for {op} {args}"));
        let msg = assert_structured_fault(op, &err);
        assert_ne!(msg["code"], json!("internal_error"));
        assert_alive(&client, actor);
    }

    // Wrong actor must be rejected while keeping the daemon healthy.
    let stranger = daemon.client(&trial, "stranger");
    let err = stranger.call("capabilities", json!({})).unwrap_err();
    assert_structured_fault("capabilities", &err);
    assert_alive(&client, actor);

    // Mutate scene, then kill daemon mid-session and prove a fresh daemon recovers committed
    // state and zero dead PIDs survive (M-ALL-3).
    let patched = client
        .call(
            "scene.patch",
            json!({
                "session": sid,
                "base": head,
                "requestKey": "k-patch-1",
                "ops": [{"op": "create", "id": "beacon", "at": [1, 2, 3]}]
            }),
        )
        .unwrap();
    let rev1 = patched["revision"].as_str().unwrap().to_string();
    assert_ne!(rev1, head);

    let dead_pid = daemon.pid;
    let old_socket = daemon.socket.clone();
    daemon.kill_and_reap();
    assert!(
        process_gone(dead_pid),
        "M-ALL-3: killed daemon PID {dead_pid} still alive"
    );
    let _ = fs::remove_file(&old_socket);
    assert!(
        !bound(&old_socket),
        "M-ALL-3: old socket file survived cleanup"
    );

    // Restart a new daemon against the same ENGINE_STATE and verify durable session recovery.
    let mut daemon2 = DaemonGuard::spawn(&trial, actor, "d2");
    let client2 = daemon2.client(&trial, actor);
    let attached = client2
        .call("session.attach", json!({"session": sid}))
        .unwrap();
    assert_eq!(attached["revision"], json!(rev1));

    let closed = client2
        .call("session.close", json!({"session": sid, "requestKey": "k-close"}))
        .unwrap();
    assert_eq!(closed["closed"], json!(true));

    let pid2 = daemon2.pid;
    daemon2.kill_and_reap();
    assert!(process_gone(pid2), "M-ALL-3: second daemon PID {pid2} leaked");
}

#[test]
fn mcp_stdio_process_handles_malformed_lines_and_exits_cleanly() {
    let trial = TrialDir::new("mcp");
    let mut child = Command::new(engine_bin())
        .args(["--root", trial.root.to_str().unwrap(), "mcp"])
        .env("ENGINE_STATE", trial.state_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn engine mcp");
    let pid = child.id();

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    let mut send = |line: &str| -> Value {
        writeln!(stdin, "{line}").unwrap();
        stdin.flush().unwrap();
        let mut resp = String::new();
        stdout.read_line(&mut resp).unwrap();
        serde_json::from_str(&resp).unwrap_or_else(|e| panic!("invalid JSON reply {resp:?}: {e}"))
    };

    let init = send(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"contract","version":"1"}}}"#,
    );
    assert_eq!(init["id"], json!(1));
    assert!(init["result"]["capabilities"]["tools"].is_object());

    // Malformed JSON must produce a JSON-RPC parse error without crashing the server.
    let bad_json = send("{this is not valid json");
    assert_eq!(bad_json["error"]["code"], json!(-32700));

    // Server must still answer ping after malformed input (M-ALL-1).
    let ping = send(r#"{"jsonrpc":"2.0","id":2,"method":"ping","params":{}}"#);
    assert_eq!(ping["id"], json!(2));
    assert_eq!(ping["result"], json!({}));

    // Closing stdin must cause clean exit with zero leaked process (M-ALL-3).
    drop(stdin);
    let status = child.wait().unwrap();
    assert!(status.success(), "mcp stdio exited with {status}");
    assert!(process_gone(pid), "mcp process {pid} still alive after exit");
}
