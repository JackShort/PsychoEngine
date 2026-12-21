//! M-DAEMON: real `engine daemon --socket` process + MCP Bridge + concurrent socket clients +
//! background job submit/cancel/wait lifecycle model.

use engine::{
    mcp::Bridge,
    service::{GRANTS, Service},
    transport::Client,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};
use tear_host::{
    Choice, CoverRequirement, Failure, Host, HostCtx, Hosts, Sent, Test, TestInfo, World,
    expect_eq, parallel_round,
};

const BUG: &str = "mcp-drop-tool-sync";

fn extract_error_code(resp: Option<&Value>) -> Option<String> {
    let msg = resp.and_then(|v| v["error"]["message"].as_str())?;
    if let Ok(parsed) = serde_json::from_str::<Value>(msg)
        && let Some(code) = parsed["code"].as_str()
    {
        return Some(code.to_string());
    }
    Some("rpc_error".to_string())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum DaemonAction {
    McpInit,
    McpListTools,
    McpListResources,
    McpLoadToolset { domain: String },
    McpUnloadToolset { domain: String },
    McpPatchFog { fog: u8 },
    DirectPatchFog { fog: u8 },
    DirectCloseActive,
    McpReopenMain,
    SubmitScriptJob { slow: bool },
    CancelLastJob,
    WaitLastJob,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DaemonReply {
    pub op: String,
    pub ok: bool,
    pub is_error: bool,
    pub rpc_code: Option<i64>,
    pub tool_count: Option<usize>,
    pub has_branch_fork: Option<bool>,
    pub job_state: Option<String>,
    pub error_text: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DaemonSnap {
    pub daemon_alive: bool,
    pub active_session_open: bool,
    pub tool_count: usize,
    pub has_branch_fork: bool,
    pub dynamic_domains: Vec<String>,
    pub has_job: bool,
    pub last_job_terminal: bool,
    pub head_valid: bool,
}

struct DaemonInner {
    bridge: Bridge,
    active_sid: String,
    active_open: bool,
    last_job: Option<String>,
    loaded_domains: BTreeSet<String>,
}

pub struct DaemonApp {
    root: PathBuf,
    sock: PathBuf,
    project: PathBuf,
    daemon: Child,
    direct: Client,
    admin_sid: String,
    inner: Mutex<DaemonInner>,
    seq: AtomicU64,
    plant_bug: bool,
}

impl DaemonApp {
    fn open_new(ctx: &HostCtx) -> Result<Self, Failure> {
        let bin = std::env::var("PE_TEAR_BIN").unwrap_or_else(|_| {
            std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|d| d.join("engine")))
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|| "engine".into())
        });

        // Unix socket paths on macOS must be <= 104 bytes; keep short path under /tmp.
        static TRIAL_SEQ: AtomicU64 = AtomicU64::new(1);
        let n = TRIAL_SEQ.fetch_add(1, Ordering::Relaxed);
        let sock = PathBuf::from(format!("/tmp/pe-td-{}-{n}.sock", std::process::id()));
        let _ = fs::remove_file(&sock);

        let root = PathBuf::from(&ctx.data_dir).join("d");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root)
            .map_err(|e| Failure::assert("M-DAEMON-0@setup", format!("mkdir: {e}")))?;
        let root = root
            .canonicalize()
            .map_err(|e| Failure::assert("M-DAEMON-0@setup", format!("canon: {e}")))?;
        let state = root.join("st");
        fs::create_dir_all(&state)
            .map_err(|e| Failure::assert("M-DAEMON-0@setup", format!("mkdir state: {e}")))?;

        let daemon = Command::new(&bin)
            .args([
                "daemon",
                "--socket",
                sock.to_str().unwrap(),
                "--root",
                root.to_str().unwrap(),
                "--actor",
                "tear",
            ])
            .env("ENGINE_STATE", &state)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| Failure::assert("M-DAEMON-0@spawn", format!("spawn {bin}: {e}")))?;

        let deadline = Instant::now() + Duration::from_secs(10);
        while !sock.exists() || UnixStream::connect(&sock).is_err() {
            if Instant::now() >= deadline {
                return Err(Failure::assert(
                    "M-DAEMON-0@ready",
                    format!("daemon socket {} never became ready", sock.display()),
                ));
            }
            thread::sleep(Duration::from_millis(20));
        }

        let make_client = || {
            let mut svc = Service::local();
            svc.actor = "tear".into();
            svc.allowed = GRANTS.iter().map(|g| (*g).to_string()).collect();
            svc.scope = Some(root.clone());
            svc.state = state.clone();
            Client {
                service: svc,
                socket: Some(sock.clone()),
            }
        };

        let direct = make_client();
        let project = root.join("game");
        direct
            .call(
                "project.create",
                json!({
                    "path": project,
                    "template": "blank",
                    "id": "tear_daemon",
                    "requestKey": "create-0"
                }),
            )
            .map_err(|e| Failure::assert("M-DAEMON-0@create", format!("{e}")))?;

        let admin_sid = direct
            .call(
                "session.open",
                json!({"project": project, "branch": "main", "requestKey": "open-admin"}),
            )
            .map_err(|e| Failure::assert("M-DAEMON-0@admin", format!("{e}")))?["session"]
            .as_str()
            .unwrap()
            .to_string();

        let active_sid = direct
            .call(
                "session.open",
                json!({"project": project, "branch": "main", "requestKey": "open-mcp-0"}),
            )
            .map_err(|e| Failure::assert("M-DAEMON-0@mcp-open", format!("{e}")))?["session"]
            .as_str()
            .unwrap()
            .to_string();

        let mut bridge = Bridge::new(make_client(), vec![], true, Some(&active_sid));
        let _ = bridge.reply(&json!({
            "jsonrpc": "2.0",
            "id": 0,
            "method": "initialize",
            "params": {"protocolVersion": "2025-11-25"}
        }));

        Ok(Self {
            root,
            sock,
            project,
            daemon,
            direct,
            admin_sid,
            inner: Mutex::new(DaemonInner {
                bridge,
                active_sid,
                active_open: true,
                last_job: None,
                loaded_domains: BTreeSet::new(),
            }),
            seq: AtomicU64::new(1),
            plant_bug: ctx.bug.as_deref() == Some(BUG),
        })
    }

    fn next_seq(&self) -> u64 {
        self.seq.fetch_add(1, Ordering::Relaxed)
    }

    fn execute(&self, action: DaemonAction) -> Result<DaemonReply, Failure> {
        let seq = self.next_seq();
        match action {
            DaemonAction::McpInit => {
                let mut g = self.inner.lock().unwrap();
                let resp = g.bridge.reply(&json!({
                    "jsonrpc": "2.0",
                    "id": seq,
                    "method": "initialize",
                    "params": {"protocolVersion": "2025-11-25"}
                }));
                let ok = resp.as_ref().is_some_and(|v| v.get("result").is_some());
                Ok(DaemonReply {
                    op: "mcp.init".into(),
                    ok,
                    is_error: !ok,
                    rpc_code: resp.as_ref().and_then(|v| v["error"]["code"].as_i64()),
                    tool_count: None,
                    has_branch_fork: None,
                    job_state: None,
                    error_text: extract_error_code(resp.as_ref()),
                })
            }
            DaemonAction::McpListTools => {
                let mut g = self.inner.lock().unwrap();
                let resp = g.bridge.reply(&json!({
                    "jsonrpc": "2.0",
                    "id": seq,
                    "method": "tools/list",
                    "params": {}
                }));
                let ok = resp.as_ref().is_some_and(|v| v.get("result").is_some());
                let tools = resp
                    .as_ref()
                    .and_then(|v| v["result"]["tools"].as_array());
                let tool_count = tools.map(Vec::len);
                let mut has_branch_fork = tools.map(|arr| {
                    arr.iter()
                        .any(|t| t["name"].as_str() == Some("branch_fork"))
                });
                if self.plant_bug {
                    has_branch_fork = Some(false);
                }
                Ok(DaemonReply {
                    op: "mcp.tools_list".into(),
                    ok,
                    is_error: !ok,
                    rpc_code: resp.as_ref().and_then(|v| v["error"]["code"].as_i64()),
                    tool_count,
                    has_branch_fork,
                    job_state: None,
                    error_text: extract_error_code(resp.as_ref()),
                })
            }
            DaemonAction::McpListResources => {
                let mut g = self.inner.lock().unwrap();
                let resp = g.bridge.reply(&json!({
                    "jsonrpc": "2.0",
                    "id": seq,
                    "method": "resources/list",
                    "params": {}
                }));
                let ok = resp.as_ref().is_some_and(|v| v.get("result").is_some());
                Ok(DaemonReply {
                    op: "mcp.resources_list".into(),
                    ok,
                    is_error: !ok,
                    rpc_code: resp.as_ref().and_then(|v| v["error"]["code"].as_i64()),
                    tool_count: None,
                    has_branch_fork: None,
                    job_state: None,
                    error_text: extract_error_code(resp.as_ref()),
                })
            }
            DaemonAction::McpLoadToolset { domain } => {
                let mut g = self.inner.lock().unwrap();
                let sid = g.active_sid.clone();
                let resp = g.bridge.reply(&json!({
                    "jsonrpc": "2.0",
                    "id": seq,
                    "method": "tools/call",
                    "params": {
                        "name": "call",
                        "arguments": {
                            "name": "toolset.load",
                            "session": sid,
                            "args": {"domains": [domain], "requestKey": format!("tl-{seq}")}
                        }
                    }
                }));
                let is_err = resp
                    .as_ref()
                    .and_then(|v| v["result"]["isError"].as_bool())
                    .unwrap_or(true);
                let ok = resp.as_ref().is_some_and(|v| v.get("result").is_some()) && !is_err;
                if ok {
                    g.loaded_domains.insert(domain);
                }
                Ok(DaemonReply {
                    op: "mcp.toolset_load".into(),
                    ok,
                    is_error: is_err,
                    rpc_code: resp.as_ref().and_then(|v| v["error"]["code"].as_i64()),
                    tool_count: None,
                    has_branch_fork: None,
                    job_state: None,
                    error_text: extract_error_code(resp.as_ref()),
                })
            }
            DaemonAction::McpUnloadToolset { domain } => {
                let mut g = self.inner.lock().unwrap();
                let sid = g.active_sid.clone();
                let resp = g.bridge.reply(&json!({
                    "jsonrpc": "2.0",
                    "id": seq,
                    "method": "tools/call",
                    "params": {
                        "name": "call",
                        "arguments": {
                            "name": "toolset.unload",
                            "session": sid,
                            "args": {"domains": [domain], "requestKey": format!("tu-{seq}")}
                        }
                    }
                }));
                let is_err = resp
                    .as_ref()
                    .and_then(|v| v["result"]["isError"].as_bool())
                    .unwrap_or(true);
                let ok = resp.as_ref().is_some_and(|v| v.get("result").is_some()) && !is_err;
                if ok {
                    g.loaded_domains.remove(&domain);
                }
                Ok(DaemonReply {
                    op: "mcp.toolset_unload".into(),
                    ok,
                    is_error: is_err,
                    rpc_code: resp.as_ref().and_then(|v| v["error"]["code"].as_i64()),
                    tool_count: None,
                    has_branch_fork: None,
                    job_state: None,
                    error_text: extract_error_code(resp.as_ref()),
                })
            }
            DaemonAction::McpPatchFog { fog } => {
                let base = self
                    .direct
                    .call("session.attach", json!({"session": self.admin_sid}))
                    .ok()
                    .and_then(|v| v["revision"].as_str().map(str::to_string))
                    .unwrap_or_default();
                let mut g = self.inner.lock().unwrap();
                let sid = g.active_sid.clone();
                let resp = g.bridge.reply(&json!({
                    "jsonrpc": "2.0",
                    "id": seq,
                    "method": "tools/call",
                    "params": {
                        "name": "scene_patch",
                        "arguments": {
                            "session": sid,
                            "base": base,
                            "requestKey": format!("mp-{seq}"),
                            "ops": [{"op": "game.set", "field": "environment.fog", "value": f64::from(fog) / 10.0}]
                        }
                    }
                }));
                let is_err = resp
                    .as_ref()
                    .and_then(|v| v["result"]["isError"].as_bool())
                    .unwrap_or(true);
                let ok = resp.as_ref().is_some_and(|v| v.get("result").is_some()) && !is_err;
                Ok(DaemonReply {
                    op: "mcp.patch".into(),
                    ok,
                    is_error: is_err,
                    rpc_code: resp.as_ref().and_then(|v| v["error"]["code"].as_i64()),
                    tool_count: None,
                    has_branch_fork: None,
                    job_state: None,
                    error_text: extract_error_code(resp.as_ref()),
                })
            }
            DaemonAction::DirectPatchFog { fog } => {
                let base = self
                    .direct
                    .call("session.attach", json!({"session": self.admin_sid}))
                    .ok()
                    .and_then(|v| v["revision"].as_str().map(str::to_string))
                    .unwrap_or_default();
                let res = self.direct.call(
                    "scene.patch",
                    json!({
                        "session": self.admin_sid,
                        "base": base,
                        "requestKey": format!("dp-{seq}"),
                        "ops": [{"op": "game.set", "field": "environment.fog", "value": f64::from(fog) / 10.0}]
                    }),
                );
                Ok(DaemonReply {
                    op: "direct.patch".into(),
                    ok: res.is_ok(),
                    is_error: res.is_err(),
                    rpc_code: None,
                    tool_count: None,
                    has_branch_fork: None,
                    job_state: None,
                    error_text: res.err().map(|_| "err".to_string()),
                })
            }
            DaemonAction::DirectCloseActive => {
                let sid = { self.inner.lock().unwrap().active_sid.clone() };
                let res = self.direct.call(
                    "session.close",
                    json!({"session": sid, "requestKey": format!("dc-{seq}")}),
                );
                if res.is_ok() {
                    let mut g = self.inner.lock().unwrap();
                    if g.active_sid == sid {
                        g.active_open = false;
                        g.loaded_domains.clear();
                    }
                }
                Ok(DaemonReply {
                    op: "direct.close".into(),
                    ok: res.is_ok(),
                    is_error: res.is_err(),
                    rpc_code: None,
                    tool_count: None,
                    has_branch_fork: None,
                    job_state: None,
                    error_text: res.err().map(|_| "err".to_string()),
                })
            }
            DaemonAction::McpReopenMain => {
                let mut g = self.inner.lock().unwrap();
                let resp = g.bridge.reply(&json!({
                    "jsonrpc": "2.0",
                    "id": seq,
                    "method": "tools/call",
                    "params": {
                        "name": "session_open",
                        "arguments": {
                            "project": self.project,
                            "branch": "main",
                            "requestKey": format!("mo-{seq}")
                        }
                    }
                }));
                let is_err = resp
                    .as_ref()
                    .and_then(|v| v["result"]["isError"].as_bool())
                    .unwrap_or(true);
                let ok = resp.as_ref().is_some_and(|v| v.get("result").is_some()) && !is_err;
                if ok
                    && let Some(sid) = resp
                        .as_ref()
                        .and_then(|v| v["result"]["structuredContent"]["session"].as_str())
                {
                    g.active_sid = sid.to_string();
                    g.active_open = true;
                    g.loaded_domains.clear();
                    g.last_job = None;
                }
                Ok(DaemonReply {
                    op: "mcp.reopen".into(),
                    ok,
                    is_error: is_err,
                    rpc_code: resp.as_ref().and_then(|v| v["error"]["code"].as_i64()),
                    tool_count: None,
                    has_branch_fork: None,
                    job_state: None,
                    error_text: extract_error_code(resp.as_ref()),
                })
            }
            DaemonAction::SubmitScriptJob { slow } => {
                let sid = { self.inner.lock().unwrap().active_sid.clone() };
                let src = if slow {
                    "let s = 0; for (let i = 0; i < 4000; i = i + 1) { s = s + i; } s"
                } else {
                    "1 + 2"
                };
                let res = self.direct.call(
                    "script.submit",
                    json!({
                        "session": sid,
                        "source": src,
                        "requestKey": format!("js-{seq}")
                    }),
                );
                let ok = res.is_ok();
                let state = res
                    .as_ref()
                    .ok()
                    .and_then(|v| v["state"].as_str())
                    .map(str::to_string);
                if let Ok(ref v) = res
                    && let Some(jid) = v["id"].as_str()
                {
                    self.inner.lock().unwrap().last_job = Some(jid.to_string());
                }
                Ok(DaemonReply {
                    op: "job.submit".into(),
                    ok,
                    is_error: !ok,
                    rpc_code: None,
                    tool_count: None,
                    has_branch_fork: None,
                    job_state: state,
                    error_text: res.err().map(|_| "err".to_string()),
                })
            }
            DaemonAction::CancelLastJob => {
                let (sid, jid) = {
                    let g = self.inner.lock().unwrap();
                    (g.active_sid.clone(), g.last_job.clone())
                };
                let Some(jid) = jid else {
                    return Ok(DaemonReply {
                        op: "job.cancel.noop".into(),
                        ok: true,
                        is_error: false,
                        rpc_code: None,
                        tool_count: None,
                        has_branch_fork: None,
                        job_state: None,
                        error_text: None,
                    });
                };
                let res = self.direct.call(
                    "job.cancel",
                    json!({
                        "session": sid,
                        "job": jid,
                        "requestKey": format!("jc-{seq}")
                    }),
                );
                let state = res
                    .as_ref()
                    .ok()
                    .and_then(|v| v["state"].as_str())
                    .map(str::to_string);
                Ok(DaemonReply {
                    op: "job.cancel".into(),
                    ok: res.is_ok(),
                    is_error: res.is_err(),
                    rpc_code: None,
                    tool_count: None,
                    has_branch_fork: None,
                    job_state: state,
                    error_text: res.err().map(|_| "err".to_string()),
                })
            }
            DaemonAction::WaitLastJob => {
                let (sid, jid) = {
                    let g = self.inner.lock().unwrap();
                    (g.active_sid.clone(), g.last_job.clone())
                };
                let Some(jid) = jid else {
                    return Ok(DaemonReply {
                        op: "job.wait.noop".into(),
                        ok: true,
                        is_error: false,
                        rpc_code: None,
                        tool_count: None,
                        has_branch_fork: None,
                        job_state: None,
                        error_text: None,
                    });
                };
                let res = self.direct.call(
                    "job.wait",
                    json!({
                        "session": sid,
                        "job": jid,
                        "timeoutMs": 5000
                    }),
                );
                let state = res
                    .as_ref()
                    .ok()
                    .and_then(|v| v["state"].as_str())
                    .map(str::to_string);
                Ok(DaemonReply {
                    op: "job.wait".into(),
                    ok: res.is_ok(),
                    is_error: res.is_err(),
                    rpc_code: None,
                    tool_count: None,
                    has_branch_fork: None,
                    job_state: state,
                    error_text: res.err().map(|_| "err".to_string()),
                })
            }
        }
    }

    fn snapshot(&self) -> DaemonSnap {
        let alive = self.direct.call("capabilities", json!({})).is_ok();
        let valid = self
            .direct
            .call("project.validate", json!({"session": self.admin_sid}))
            .ok()
            .and_then(|v| v["verdict"].as_str().map(|s| s == "pass"))
            .unwrap_or(false);
        let g = self.inner.lock().unwrap();
        let tools = g.bridge.list();
        let tool_count = tools.len();
        let has_branch_fork = !self.plant_bug
            && tools
                .iter()
                .any(|t| t["name"].as_str() == Some("branch_fork"));
        let last_job_terminal = g
            .last_job
            .as_deref()
            .and_then(|jid| {
                self.direct
                    .call("job.status", json!({"session": g.active_sid, "job": jid}))
                    .ok()
                    .and_then(|v| {
                        v["state"]
                            .as_str()
                            .map(|s| matches!(s, "succeeded" | "failed" | "cancelled"))
                    })
            })
            .unwrap_or(true);
        DaemonSnap {
            daemon_alive: alive,
            active_session_open: g.active_open,
            tool_count,
            has_branch_fork,
            dynamic_domains: g.loaded_domains.iter().cloned().collect(),
            has_job: g.last_job.is_some(),
            last_job_terminal,
            head_valid: valid,
        }
    }
}

impl Drop for DaemonApp {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
        let _ = fs::remove_file(&self.sock);
        let _ = fs::remove_dir_all(&self.root);
    }
}

pub struct DaemonHost;

impl Host for DaemonHost {
    type App = DaemonApp;
    type Action = DaemonAction;
    type Reply = DaemonReply;
    type Snap = DaemonSnap;

    fn open(&self, ctx: &HostCtx) -> Result<DaemonApp, Failure> {
        DaemonApp::open_new(ctx)
    }

    fn act(
        &self,
        app: &mut DaemonApp,
        action: DaemonAction,
        _ctx: &HostCtx,
    ) -> Result<DaemonReply, Failure> {
        app.execute(action)
    }

    fn round(
        &self,
        app: &mut DaemonApp,
        actions: Vec<DaemonAction>,
        _ctx: &HostCtx,
    ) -> Result<Vec<DaemonReply>, Failure> {
        parallel_round(app, actions, |app, action| app.execute(action))
    }

    fn observe(&self, app: &DaemonApp, _ctx: &HostCtx) -> Option<DaemonSnap> {
        Some(app.snapshot())
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct DaemonState {
    pub saw_tools_list: bool,
    pub saw_resources_list: bool,
    pub saw_toolset_load: bool,
    pub saw_direct_close_then_list: bool,
    pub saw_job_terminal: bool,
    pub branch_loaded: bool,
}

pub struct DaemonMcpTest;

impl Test for DaemonMcpTest {
    type State = DaemonState;
    type Action = DaemonAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "daemon-mcp".to_owned(),
            description: Some(
                "Real pe daemon Unix socket, MCP Bridge tool/resource sync, external session close, and job lifecycle"
                    .to_owned(),
            ),
            max_steps: Some(16),
            bug: Some(BUG.to_owned()),
            services: None,
            hosts: vec!["daemon".to_owned()],
            concurrency: Some(2),
            allow_pending: None,
            processes: None,
            cover: Some(vec![
                CoverRequirement {
                    label: "tools-list".into(),
                    min_percent: 40.0,
                },
                CoverRequirement {
                    label: "toolset-load".into(),
                    min_percent: 20.0,
                },
                CoverRequirement {
                    label: "resources-list".into(),
                    min_percent: 20.0,
                },
                CoverRequirement {
                    label: "job-terminal".into(),
                    min_percent: 15.0,
                },
            ]),
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("daemon", DaemonHost)
    }

    fn state(&self) -> DaemonState {
        DaemonState::default()
    }

    fn choices(&self, w: &World<'_, DaemonState>) -> Vec<Choice<DaemonAction>> {
        let app = w.app::<DaemonApp>("daemon");
        let (open, has_job) = {
            let g = app.inner.lock().unwrap();
            (g.active_open, g.last_job.is_some())
        };
        let mut out = vec![
            Choice::exact(DaemonAction::McpListTools).weight(3),
            Choice::exact(DaemonAction::McpListResources).weight(2),
            Choice::exact(DaemonAction::McpLoadToolset {
                domain: "branch".into(),
            })
            .weight(2),
            Choice::exact(DaemonAction::McpUnloadToolset {
                domain: "branch".into(),
            })
            .weight(1),
            Choice::exact(DaemonAction::McpPatchFog {
                fog: ((w.step as u8) % 9) + 1,
            })
            .weight(2),
            Choice::exact(DaemonAction::DirectPatchFog {
                fog: (((w.step as u8) + 3) % 9) + 1,
            })
            .weight(2),
            Choice::exact(DaemonAction::SubmitScriptJob {
                slow: w.step % 2 == 0,
            })
            .weight(2),
        ];
        if has_job {
            out.push(Choice::exact(DaemonAction::CancelLastJob).weight(2));
            out.push(Choice::exact(DaemonAction::WaitLastJob).weight(3));
        }
        if open {
            out.push(Choice::exact(DaemonAction::DirectCloseActive).weight(1));
        } else {
            out.push(Choice::exact(DaemonAction::McpReopenMain).weight(4));
        }
        out
    }

    fn act(&self, w: &mut World<'_, DaemonState>, action: DaemonAction) -> Result<(), Failure> {
        w.send("daemon", action);
        Ok(())
    }

    fn reply(
        &self,
        w: &mut World<'_, DaemonState>,
        _sent: &Sent,
        reply: Value,
    ) -> Result<(), Failure> {
        let rep: DaemonReply = serde_json::from_value(reply)
            .map_err(|e| Failure::assert("M-DAEMON-0@decode", format!("{e}")))?;

        match rep.op.as_str() {
            "mcp.tools_list" => {
                // M-DAEMON-1: tools/list must NEVER get permanently wedged with an RPC error
                // (even if the previously active session was closed externally!).
                if !rep.ok {
                    return Err(Failure::assert(
                        "M-DAEMON-1@tools-list-wedged",
                        format!(
                            "tools/list failed with rpc_code={:?} error={:?}",
                            rep.rpc_code, rep.error_text
                        ),
                    ));
                }
                w.state.saw_tools_list = true;
            }
            "mcp.resources_list" => {
                // M-DAEMON-3: resources/list must also survive external session close without wedging.
                if !rep.ok {
                    return Err(Failure::assert(
                        "M-DAEMON-3@resources-list-wedged",
                        format!(
                            "resources/list failed with rpc_code={:?} error={:?}",
                            rep.rpc_code, rep.error_text
                        ),
                    ));
                }
                w.state.saw_resources_list = true;
            }
            "mcp.toolset_load" if rep.ok => {
                w.state.saw_toolset_load = true;
                w.state.branch_loaded = true;
            }
            "mcp.toolset_unload" | "direct.close" | "mcp.reopen" if rep.ok => {
                w.state.branch_loaded = false;
            }
            "job.wait" | "job.cancel" if rep.ok => {
                if matches!(
                    rep.job_state.as_deref(),
                    Some("succeeded" | "failed" | "cancelled")
                ) {
                    w.state.saw_job_terminal = true;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn check(&self, w: &World<'_, DaemonState>) -> Result<(), Failure> {
        let Some(snap_val) = w.snapshot("daemon") else {
            return Err(Failure::assert("M-DAEMON-0@snap", "missing snapshot"));
        };
        let snap: DaemonSnap = serde_json::from_value(snap_val.clone())
            .map_err(|e| Failure::assert("M-DAEMON-0@snap", format!("{e}")))?;

        // M-DAEMON-2: When branch domain is loaded on the currently open active session,
        // `branch_fork` must be exposed in the MCP Bridge tool list.
        if snap.active_session_open && snap.dynamic_domains.iter().any(|d| d == "branch") {
            expect_eq!(
                "M-DAEMON-2@branch-tool-exposed",
                snap.has_branch_fork,
                true
            );
        }

        // M-DAEMON-4: Real daemon process must stay alive and keep the project valid across all concurrent traffic.
        expect_eq!("M-DAEMON-4@daemon-alive", snap.daemon_alive, true);
        expect_eq!("M-DAEMON-4@project-valid", snap.head_valid, true);

        if w.state.saw_tools_list {
            w.collect("tools-list");
        }
        if w.state.saw_toolset_load {
            w.collect("toolset-load");
        }
        if w.state.saw_resources_list {
            w.collect("resources-list");
        }
        if w.state.saw_job_terminal {
            w.collect("job-terminal");
        }
        Ok(())
    }
}

pub fn tests() -> Vec<Box<dyn tear_host::ErasedTest>> {
    vec![Box::new(DaemonMcpTest)]
}
