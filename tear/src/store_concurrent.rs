//! M-STORE: concurrent multi-actor authoring store, optimistic concurrency, idempotent retries,
//! session close fencing, and workspace.sync/import state-machine invariants over real SQLite WAL.

use engine::service::{GRANTS, Service};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use tear_host::{
    Choice, CoverRequirement, Failure, Host, HostCtx, Hosts, Sent, Test, TestInfo, World,
    expect_eq, parallel_round,
};

const BUG: &str = "drop-conflict";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum StoreAction {
    PatchFog {
        actor: usize,
        fog: u8,
        stale_base: bool,
    },
    CreateEntity {
        actor: usize,
        slot: u8,
        stale_base: bool,
    },
    ReplayLast {
        actor: usize,
        mutate: bool,
    },
    WorkspaceSync {
        actor: usize,
    },
    CloseSession {
        actor: usize,
    },
    ReopenSession {
        actor: usize,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StoreReply {
    pub actor: usize,
    pub ok: bool,
    pub code: Option<String>,
    pub message: Option<String>,
    pub revision_tag: Option<u32>,
    pub base_tag: Option<u32>,
    pub receipt_matched: bool,
    pub unchanged: bool,
    pub stale_requested: bool,
    pub op: String,
    pub session_was_closed: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StoreSnap {
    pub head_tag: u32,
    pub fog: u8,
    pub entities: Vec<String>,
    pub pending_checkout: bool,
    pub active: [bool; 2],
    pub valid: bool,
}

#[derive(Clone, Debug)]
struct SavedCall {
    op: String,
    args: Value,
    revision: String,
    receipt_id: String,
}

struct SharedState {
    sessions: [String; 2],
    active: [bool; 2],
    known_head: String,
    stale_rev: String,
    last_call: [Option<SavedCall>; 2],
    rev_tags: std::collections::BTreeMap<String, u32>,
    next_tag: u32,
}

impl SharedState {
    fn tag_for(&mut self, rev: &str) -> u32 {
        if let Some(&t) = self.rev_tags.get(rev) {
            return t;
        }
        let t = self.next_tag;
        self.next_tag += 1;
        self.rev_tags.insert(rev.to_string(), t);
        t
    }
}

pub struct StoreApp {
    root: PathBuf,
    project: PathBuf,
    services: [Service; 2],
    admin: Service,
    admin_session: String,
    shared: Mutex<SharedState>,
    seq: AtomicU64,
    plant_drop_conflict: bool,
}

impl StoreApp {
    fn open_new(ctx: &HostCtx) -> Result<Self, Failure> {
        let root = PathBuf::from(&ctx.data_dir).join("store-trial");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root)
            .map_err(|e| Failure::assert("M-STORE-0@setup", format!("mkdir failed: {e}")))?;
        let root = root
            .canonicalize()
            .map_err(|e| Failure::assert("M-STORE-0@setup", format!("canonicalize failed: {e}")))?;
        let state = root.join("state");

        let make_svc = |actor: &str| {
            let mut s = Service::local();
            s.actor = actor.to_string();
            s.allowed = GRANTS.iter().map(|g| (*g).to_string()).collect();
            s.scope = Some(root.clone());
            s.state = state.clone();
            s
        };

        let admin = make_svc("admin");
        let ada = make_svc("ada");
        let bea = make_svc("bea");
        let project = root.join("game");

        let created = admin
            .call(
                "project.create",
                json!({
                    "path": project,
                    "template": "blank",
                    "id": "tear_store",
                    "requestKey": "create-0"
                }),
            )
            .map_err(|e| Failure::assert("M-STORE-0@create", format!("{e}")))?;
        let root_rev = created["revision"]
            .as_str()
            .ok_or_else(|| Failure::assert("M-STORE-0@create", "missing revision"))?
            .to_string();

        let open_sess = |svc: &Service, key: &str| -> Result<String, Failure> {
            let out = svc
                .call(
                    "session.open",
                    json!({
                        "project": project,
                        "branch": "main",
                        "requestKey": key
                    }),
                )
                .map_err(|e| Failure::assert("M-STORE-0@open", format!("{e}")))?;
            Ok(out["session"]
                .as_str()
                .ok_or_else(|| Failure::assert("M-STORE-0@open", "missing session"))?
                .to_string())
        };

        let admin_session = open_sess(&admin, "open-admin-0")?;
        let s_ada = open_sess(&ada, "open-ada-0")?;
        let s_bea = open_sess(&bea, "open-bea-0")?;

        let mut rev_tags = std::collections::BTreeMap::new();
        rev_tags.insert(root_rev.clone(), 0);

        Ok(Self {
            root,
            project,
            services: [ada, bea],
            admin,
            admin_session,
            shared: Mutex::new(SharedState {
                sessions: [s_ada, s_bea],
                active: [true, true],
                known_head: root_rev.clone(),
                stale_rev: root_rev,
                last_call: [None, None],
                rev_tags,
                next_tag: 1,
            }),
            seq: AtomicU64::new(1),
            plant_drop_conflict: ctx.bug.as_deref() == Some(BUG),
        })
    }

    fn next_key(&self, prefix: &str) -> String {
        let n = self.seq.fetch_add(1, Ordering::Relaxed);
        format!("{prefix}-{n}")
    }

    fn call_and_decode(svc: &Service, op: &str, args: Value) -> (bool, Value, Option<String>, Option<String>) {
        match svc.call(op, args) {
            Ok(v) => (true, v, None, None),
            Err(e) => {
                let msg = engine::error::message(op, &e);
                let code = msg["code"].as_str().map(str::to_string);
                let text = msg["message"].as_str().map(str::to_string);
                (false, msg, code, text)
            }
        }
    }

    fn execute(&self, action: StoreAction) -> Result<StoreReply, Failure> {
        match action {
            StoreAction::PatchFog {
                actor,
                fog,
                stale_base,
            } => {
                let (sid, base, base_tag, was_closed) = {
                    let mut st = self.shared.lock().unwrap();
                    let base = if stale_base {
                        st.stale_rev.clone()
                    } else {
                        st.known_head.clone()
                    };
                    let tag = st.tag_for(&base);
                    (st.sessions[actor].clone(), base, tag, !st.active[actor])
                };
                let key = self.next_key("fog");
                let args = json!({
                    "session": sid,
                    "base": base,
                    "requestKey": key,
                    "ops": [{"op": "game.set", "field": "environment.fog", "value": f64::from(fog) / 10.0}]
                });
                let (mut ok, mut val, mut code, mut msg) =
                    Self::call_and_decode(&self.services[actor], "scene.patch", args.clone());

                // Planted negative-control bug: silently retry a revision_conflict against fresh head.
                if self.plant_drop_conflict && !ok && code.as_deref() == Some("revision_conflict") {
                    if let Ok(att) = self
                        .admin
                        .call("session.attach", json!({"session": self.admin_session}))
                    {
                        if let Some(fresh) = att["revision"].as_str() {
                            let mut retry_args = args.clone();
                            retry_args["base"] = json!(fresh);
                            retry_args["requestKey"] = json!(self.next_key("fog-bug"));
                            let (ok2, val2, code2, msg2) = Self::call_and_decode(
                                &self.services[actor],
                                "scene.patch",
                                retry_args,
                            );
                            ok = ok2;
                            val = val2;
                            code = code2;
                            msg = msg2;
                        }
                    }
                }

                let rev = val["revision"].as_str().map(str::to_string);
                let receipt_id = val["receipt"]["id"].as_str().map(str::to_string);
                let unchanged = val["unchanged"].as_bool().unwrap_or(false);
                let mut rev_tag = None;
                if ok {
                    if let Some(r) = &rev {
                        let mut st = self.shared.lock().unwrap();
                        rev_tag = Some(st.tag_for(r));
                        if !unchanged && r != &st.known_head {
                            st.stale_rev = st.known_head.clone();
                            st.known_head = r.clone();
                        }
                        if let Some(rid) = &receipt_id {
                            st.last_call[actor] = Some(SavedCall {
                                op: "scene.patch".into(),
                                args,
                                revision: r.clone(),
                                receipt_id: rid.clone(),
                            });
                        }
                    }
                }
                Ok(StoreReply {
                    actor,
                    ok,
                    code,
                    message: msg,
                    revision_tag: rev_tag,
                    base_tag: Some(base_tag),
                    receipt_matched: false,
                    unchanged,
                    stale_requested: stale_base,
                    op: "scene.patch".into(),
                    session_was_closed: was_closed,
                })
            }
            StoreAction::CreateEntity {
                actor,
                slot,
                stale_base,
            } => {
                let (sid, base, base_tag, was_closed) = {
                    let mut st = self.shared.lock().unwrap();
                    let base = if stale_base {
                        st.stale_rev.clone()
                    } else {
                        st.known_head.clone()
                    };
                    let tag = st.tag_for(&base);
                    (st.sessions[actor].clone(), base, tag, !st.active[actor])
                };
                let key = self.next_key("ent");
                let eid = format!("tear_e{slot}");
                let args = json!({
                    "session": sid,
                    "base": base,
                    "requestKey": key,
                    "ops": [{"op": "create", "id": eid, "at": [f64::from(slot), 0.0, 0.0]}]
                });
                let (ok, val, code, msg) =
                    Self::call_and_decode(&self.services[actor], "scene.patch", args.clone());
                let rev = val["revision"].as_str().map(str::to_string);
                let receipt_id = val["receipt"]["id"].as_str().map(str::to_string);
                let unchanged = val["unchanged"].as_bool().unwrap_or(false);
                let mut rev_tag = None;
                if ok {
                    if let Some(r) = &rev {
                        let mut st = self.shared.lock().unwrap();
                        rev_tag = Some(st.tag_for(r));
                        if !unchanged && r != &st.known_head {
                            st.stale_rev = st.known_head.clone();
                            st.known_head = r.clone();
                        }
                        if let Some(rid) = &receipt_id {
                            st.last_call[actor] = Some(SavedCall {
                                op: "scene.patch".into(),
                                args,
                                revision: r.clone(),
                                receipt_id: rid.clone(),
                            });
                        }
                    }
                }
                Ok(StoreReply {
                    actor,
                    ok,
                    code,
                    message: msg,
                    revision_tag: rev_tag,
                    base_tag: Some(base_tag),
                    receipt_matched: false,
                    unchanged,
                    stale_requested: stale_base,
                    op: "scene.patch.entity".into(),
                    session_was_closed: was_closed,
                })
            }
            StoreAction::ReplayLast { actor, mutate } => {
                let (saved, was_closed) = {
                    let st = self.shared.lock().unwrap();
                    (st.last_call[actor].clone(), !st.active[actor])
                };
                let Some(saved) = saved else {
                    return Ok(StoreReply {
                        actor,
                        ok: true,
                        code: None,
                        message: None,
                        revision_tag: None,
                        base_tag: None,
                        receipt_matched: true,
                        unchanged: true,
                        stale_requested: false,
                        op: "replay.noop".into(),
                        session_was_closed: was_closed,
                    });
                };
                let mut args = saved.args.clone();
                if mutate {
                    args["message"] = json!("mutated-payload-for-mismatch");
                }
                let (ok, val, code, msg) =
                    Self::call_and_decode(&self.services[actor], &saved.op, args);
                let rev_ok = val["revision"].as_str() == Some(saved.revision.as_str());
                let rid_ok = val["receipt"]["id"].as_str() == Some(saved.receipt_id.as_str());
                let (rev_tag, base_tag) = {
                    let mut st = self.shared.lock().unwrap();
                    let bt = st.tag_for(&saved.revision);
                    let rt = val["revision"].as_str().map(|r| st.tag_for(r));
                    (rt, Some(bt))
                };
                Ok(StoreReply {
                    actor,
                    ok,
                    code,
                    message: msg,
                    revision_tag: rev_tag,
                    base_tag,
                    receipt_matched: ok && rev_ok && rid_ok,
                    unchanged: false,
                    stale_requested: mutate,
                    op: if mutate {
                        "replay.mutate".into()
                    } else {
                        "replay.same".into()
                    },
                    session_was_closed: was_closed,
                })
            }
            StoreAction::WorkspaceSync { actor } => {
                let (sid, base, base_tag, was_closed) = {
                    let mut st = self.shared.lock().unwrap();
                    let base = st.known_head.clone();
                    let tag = st.tag_for(&base);
                    (st.sessions[actor].clone(), base, tag, !st.active[actor])
                };
                let key = self.next_key("sync");
                let (ok, val, code, msg) = Self::call_and_decode(
                    &self.services[actor],
                    "workspace.sync",
                    json!({
                        "session": sid,
                        "base": base,
                        "requestKey": key
                    }),
                );
                let rev_tag = val["revision"]
                    .as_str()
                    .map(|r| self.shared.lock().unwrap().tag_for(r));
                Ok(StoreReply {
                    actor,
                    ok,
                    code,
                    message: msg,
                    revision_tag: rev_tag,
                    base_tag: Some(base_tag),
                    receipt_matched: false,
                    unchanged: false,
                    stale_requested: false,
                    op: "workspace.sync".into(),
                    session_was_closed: was_closed,
                })
            }
            StoreAction::CloseSession { actor } => {
                let (sid, was_closed) = {
                    let st = self.shared.lock().unwrap();
                    (st.sessions[actor].clone(), !st.active[actor])
                };
                let key = self.next_key("close");
                let (ok, val, code, msg) = Self::call_and_decode(
                    &self.services[actor],
                    "session.close",
                    json!({
                        "session": sid,
                        "requestKey": key
                    }),
                );
                if ok {
                    let mut st = self.shared.lock().unwrap();
                    st.active[actor] = false;
                }
                let rev_tag = val["revision"]
                    .as_str()
                    .map(|r| self.shared.lock().unwrap().tag_for(r));
                Ok(StoreReply {
                    actor,
                    ok,
                    code,
                    message: msg,
                    revision_tag: rev_tag,
                    base_tag: None,
                    receipt_matched: false,
                    unchanged: false,
                    stale_requested: false,
                    op: "session.close".into(),
                    session_was_closed: was_closed,
                })
            }
            StoreAction::ReopenSession { actor } => {
                let key = self.next_key("reopen");
                let (ok, val, code, msg) = Self::call_and_decode(
                    &self.services[actor],
                    "session.open",
                    json!({
                        "project": self.project,
                        "branch": "main",
                        "requestKey": key
                    }),
                );
                if ok {
                    if let Some(sid) = val["session"].as_str() {
                        let mut st = self.shared.lock().unwrap();
                        st.sessions[actor] = sid.to_string();
                        st.active[actor] = true;
                        st.last_call[actor] = None;
                    }
                }
                let rev_tag = val["revision"]
                    .as_str()
                    .map(|r| self.shared.lock().unwrap().tag_for(r));
                Ok(StoreReply {
                    actor,
                    ok,
                    code,
                    message: msg,
                    revision_tag: rev_tag,
                    base_tag: None,
                    receipt_matched: false,
                    unchanged: false,
                    stale_requested: false,
                    op: "session.open".into(),
                    session_was_closed: false,
                })
            }
        }
    }

    fn snapshot(&self) -> StoreSnap {
        let attached = self
            .admin
            .call("session.attach", json!({"session": self.admin_session}))
            .expect("admin session.attach");
        let head = attached["revision"].as_str().unwrap_or("").to_string();
        let inspected = self
            .admin
            .call("project.inspect", json!({"session": self.admin_session}))
            .expect("admin project.inspect");
        let fog = (inspected["game"]["environment"]["fog"]
            .as_f64()
            .unwrap_or(0.0)
            * 10.0)
            .round() as u8;
        let queried = self
            .admin
            .call(
                "scene.query",
                json!({"session": self.admin_session, "limit": 100}),
            )
            .expect("admin scene.query");
        let entities: Vec<String> = queried["rows"]
            .as_array()
            .map(|rows| {
                rows.iter()
                    .filter_map(|r| r["id"].as_str())
                    .filter(|id| id.starts_with("tear_"))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let status = self
            .admin
            .call("workspace.status", json!({"session": self.admin_session}))
            .expect("admin workspace.status");
        let pending_checkout = status["pending"].as_str().map(str::to_string);
        let validated = self
            .admin
            .call("project.validate", json!({"session": self.admin_session}))
            .expect("admin project.validate");
        let valid = validated["verdict"].as_str() == Some("pass");

        let mut st = self.shared.lock().unwrap();
        if !head.is_empty() && head != st.known_head {
            st.stale_rev = st.known_head.clone();
            st.known_head = head.clone();
        }
        let head_tag = st.tag_for(&head);
        StoreSnap {
            head_tag,
            fog,
            entities,
            pending_checkout: pending_checkout.is_some(),
            active: st.active,
            valid,
        }
    }
}

impl Drop for StoreApp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

pub struct StoreHost;

impl Host for StoreHost {
    type App = StoreApp;
    type Action = StoreAction;
    type Reply = StoreReply;
    type Snap = StoreSnap;

    fn open(&self, ctx: &HostCtx) -> Result<StoreApp, Failure> {
        StoreApp::open_new(ctx)
    }

    fn act(
        &self,
        app: &mut StoreApp,
        action: StoreAction,
        _ctx: &HostCtx,
    ) -> Result<StoreReply, Failure> {
        app.execute(action)
    }

    fn round(
        &self,
        app: &mut StoreApp,
        actions: Vec<StoreAction>,
        _ctx: &HostCtx,
    ) -> Result<Vec<StoreReply>, Failure> {
        parallel_round(app, actions, |app, action| app.execute(action))
    }

    fn observe(&self, app: &StoreApp, _ctx: &HostCtx) -> Option<StoreSnap> {
        Some(app.snapshot())
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct StoreState {
    pub step_replies: Vec<StoreReply>,
    pub last_step: usize,
    pub last_head: String,
    pub seen_revisions: BTreeSet<String>,
    pub saw_patch_ok: bool,
    pub saw_conflict: bool,
    pub saw_concurrent_race: bool,
    pub saw_sync_ok: bool,
    pub saw_replay_ok: bool,
    pub saw_replay_mismatch: bool,
    pub saw_closed_rejected: bool,
}

pub struct StoreConcurrentTest;

impl Test for StoreConcurrentTest {
    type State = StoreState;
    type Action = StoreAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "store-concurrent".to_owned(),
            description: Some(
                "Concurrent multi-actor SQLite store, CAS conflicts, replay idempotency, close fencing, and workspace sync"
                    .to_owned(),
            ),
            max_steps: Some(24),
            bug: Some(BUG.to_owned()),
            services: None,
            hosts: vec!["store".to_owned()],
            concurrency: Some(2),
            allow_pending: None,
            processes: None,
            cover: Some(vec![
                CoverRequirement {
                    label: "patch-ok".into(),
                    min_percent: 50.0,
                },
                CoverRequirement {
                    label: "conflict".into(),
                    min_percent: 20.0,
                },
                CoverRequirement {
                    label: "sync-ok".into(),
                    min_percent: 20.0,
                },
                CoverRequirement {
                    label: "replay-ok".into(),
                    min_percent: 10.0,
                },
                CoverRequirement {
                    label: "replay-mismatch".into(),
                    min_percent: 10.0,
                },
            ]),
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("store", StoreHost)
    }

    fn state(&self) -> StoreState {
        StoreState::default()
    }

    fn choices(&self, w: &World<'_, StoreState>) -> Vec<Choice<StoreAction>> {
        let app = w.app::<StoreApp>("store");
        let st = app.shared.lock().unwrap();
        let has_stale = st.stale_rev != st.known_head;
        let active = st.active;
        let has_last = [st.last_call[0].is_some(), st.last_call[1].is_some()];
        drop(st);

        let mut out = Vec::new();
        for actor in 0..2 {
            out.push(
                Choice::exact(StoreAction::PatchFog {
                    actor,
                    fog: ((w.step as u8).wrapping_mul(3).wrapping_add(actor as u8 + 1)) % 10 + 1,
                    stale_base: false,
                })
                .weight(4),
            );
            if has_stale {
                out.push(
                    Choice::exact(StoreAction::PatchFog {
                        actor,
                        fog: ((w.step as u8) % 9) + 1,
                        stale_base: true,
                    })
                    .weight(2),
                );
            }
            out.push(
                Choice::exact(StoreAction::CreateEntity {
                    actor,
                    slot: (w.step % 3) as u8,
                    stale_base: false,
                })
                .weight(2),
            );
            out.push(Choice::exact(StoreAction::WorkspaceSync { actor }).weight(2));
            if has_last[actor] {
                out.push(
                    Choice::exact(StoreAction::ReplayLast {
                        actor,
                        mutate: false,
                    })
                    .weight(2),
                );
                out.push(
                    Choice::exact(StoreAction::ReplayLast {
                        actor,
                        mutate: true,
                    })
                    .weight(2),
                );
            }
            if active[actor] {
                out.push(Choice::exact(StoreAction::CloseSession { actor }).weight(1));
            } else {
                out.push(Choice::exact(StoreAction::ReopenSession { actor }).weight(4));
            }
        }
        out
    }

    fn act(&self, w: &mut World<'_, StoreState>, action: StoreAction) -> Result<(), Failure> {
        if w.step != w.state.last_step {
            w.state.step_replies.clear();
            w.state.last_step = w.step;
        }
        w.send("store", action);
        Ok(())
    }

    fn reply(
        &self,
        w: &mut World<'_, StoreState>,
        _sent: &Sent,
        reply: Value,
    ) -> Result<(), Failure> {
        let rep: StoreReply = serde_json::from_value(reply)
            .map_err(|e| Failure::assert("M-STORE-0@decode", format!("bad reply: {e}")))?;

        // M-STORE-1: Explicit stale base must NEVER succeed on a live session.
        if (rep.op == "scene.patch" || rep.op == "scene.patch.entity") && rep.stale_requested {
            if rep.ok {
                return Err(Failure::assert(
                    "M-STORE-1@stale-base-accepted",
                    format!(
                        "stale base {:?} unexpectedly committed revision {:?}",
                        rep.base_tag, rep.revision_tag
                    ),
                ));
            }
            if rep.code.as_deref() == Some("revision_conflict") {
                w.state.saw_conflict = true;
            }
        }

        // M-STORE-4: A session already closed BEFORE the step began must not commit new writes.
        if rep.session_was_closed
            && matches!(
                rep.op.as_str(),
                "scene.patch" | "scene.patch.entity" | "workspace.sync"
            )
        {
            if rep.ok {
                return Err(Failure::assert(
                    "M-STORE-4@closed-session-wrote",
                    format!("closed session succeeded on {}", rep.op),
                ));
            }
            if rep.code.as_deref() == Some("session_closed") {
                w.state.saw_closed_rejected = true;
            }
        }

        // M-STORE-6: Replay idempotency & requestKey mismatch checks.
        if rep.op == "replay.same" && !rep.session_was_closed {
            if rep.ok {
                w.state.saw_replay_ok = true;
                expect_eq!("M-STORE-6@replay-receipt", rep.receipt_matched, true);
                expect_eq!(
                    "M-STORE-6@replay-revision",
                    rep.revision_tag,
                    rep.base_tag
                );
            }
        }
        if rep.op == "replay.mutate" && !rep.session_was_closed {
            if rep.ok {
                return Err(Failure::assert(
                    "M-STORE-6@mismatch-accepted",
                    "mutated requestKey replay unexpectedly succeeded",
                ));
            }
            if rep.code.as_deref() == Some("request_key_mismatch") {
                w.state.saw_replay_mismatch = true;
            }
        }

        // Unexpected SQLite / internal failure check: every error must carry a structured code.
        if !rep.ok && rep.code.as_deref().unwrap_or("").is_empty() {
            return Err(Failure::assert(
                "M-STORE-0@unstructured-error",
                format!("op {} failed without structured code: {:?}", rep.op, rep.message),
            ));
        }

        if rep.ok && (rep.op == "scene.patch" || rep.op == "scene.patch.entity") && !rep.unchanged {
            w.state.saw_patch_ok = true;
        }
        if rep.ok && rep.op == "workspace.sync" {
            w.state.saw_sync_ok = true;
        }
        if !rep.ok && rep.code.as_deref() == Some("revision_conflict") {
            w.state.saw_conflict = true;
        }

        w.state.step_replies.push(rep);
        Ok(())
    }

    fn check(&self, w: &World<'_, StoreState>) -> Result<(), Failure> {
        let Some(snap_val) = w.snapshot("store") else {
            return Err(Failure::assert("M-STORE-0@snapshot", "missing snapshot"));
        };
        let snap: StoreSnap = serde_json::from_value(snap_val.clone())
            .map_err(|e| Failure::assert("M-STORE-0@snapshot", format!("decode snap: {e}")))?;

        // M-STORE-2: Every committed head must remain valid.
        if !snap.valid {
            return Err(Failure::assert(
                "M-STORE-2@invalid-project",
                format!("head tag {} failed project.validate", snap.head_tag),
            ));
        }

        // M-STORE-3: Concurrent round CAS exclusivity — two writes from the SAME base cannot both advance.
        let mut winning_from_base: Vec<(u32, u32)> = Vec::new();
        for r in &w.state.step_replies {
            if r.ok
                && (r.op == "scene.patch" || r.op == "scene.patch.entity")
                && !r.unchanged
                && let (Some(b), Some(rev)) = (r.base_tag, r.revision_tag)
                && b != rev
            {
                winning_from_base.push((b, rev));
            }
        }
        if winning_from_base.len() >= 2 && winning_from_base[0].0 == winning_from_base[1].0 {
            return Err(Failure::assert(
                "M-STORE-3@double-cas-win",
                format!(
                    "two concurrent commits won from same base {}: {} vs {}",
                    winning_from_base[0].0, winning_from_base[0].1, winning_from_base[1].1
                ),
            ));
        }

        // M-STORE-5: No wedged pending checkout intent left behind at quiet!
        if snap.pending_checkout {
            return Err(Failure::assert(
                "M-STORE-5@pending-checkout-stuck",
                format!(
                    "workspace.status reports wedged pending checkout after step {} (replies: {:?})",
                    w.step, w.state.step_replies
                ),
            ));
        }

        // Record coverage labels.
        if w.state.saw_patch_ok {
            w.collect("patch-ok");
        }
        if w.state.saw_conflict {
            w.collect("conflict");
        }
        if w.state.saw_sync_ok {
            w.collect("sync-ok");
        }
        if w.state.saw_replay_ok {
            w.collect("replay-ok");
        }
        if w.state.saw_replay_mismatch {
            w.collect("replay-mismatch");
        }
        if w.state.saw_closed_rejected {
            w.collect("closed-rejected");
        }
        Ok(())
    }
}

pub fn tests() -> Vec<Box<dyn tear_host::ErasedTest>> {
    vec![Box::new(StoreConcurrentTest)]
}
