//! Shared harness utilities for PsychoEngine's isolated PBT/MBT workspace (`verify/`).
#![deny(clippy::all)]

use engine::service::{GRANTS, Service};
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU32, Ordering},
};

/// Returns true when the caller explicitly requested a negative-control planted bug via
/// `VERIFY_PLANT_BUG=<id>` to prove a model catches regressions.
pub fn planted_bug(id: &str) -> bool {
    std::env::var("VERIFY_PLANT_BUG")
        .ok()
        .is_some_and(|v| v == id)
}

/// Isolated temporary workspace with its own `ENGINE_STATE` and optional blank project.
pub struct TrialWorkspace {
    pub root: PathBuf,
    pub state: PathBuf,
}

impl TrialWorkspace {
    pub fn new(prefix: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let seq = NEXT.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("pe-verify-{prefix}-{}-{seq}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("create verify temp root");
        let root = root.canonicalize().expect("canonicalize verify temp root");
        let state = root.join("state");
        Self { root, state }
    }

    pub fn service(&self, actor: &str) -> Service {
        let mut s = Service::local();
        s.actor = actor.to_string();
        s.allowed = GRANTS.iter().map(|g| (*g).to_string()).collect();
        s.scope = Some(self.root.clone());
        s.state = self.state.clone();
        s
    }

    pub fn create_blank_project(&self, actor: &str, name: &str) -> (Service, PathBuf, String) {
        let service = self.service(actor);
        let project = self.root.join(name);
        let created = service
            .call(
                "project.create",
                json!({
                    "path": project,
                    "template": "blank",
                    "id": name,
                    "requestKey": format!("create-{name}")
                }),
            )
            .expect("create blank project");
        let head = created["revision"].as_str().expect("revision").to_string();
        (service, project, head)
    }

    pub fn open_session(
        &self,
        service: &Service,
        project: &PathBuf,
        branch: &str,
        key: &str,
    ) -> String {
        let opened = service
            .call(
                "session.open",
                json!({
                    "project": project,
                    "branch": branch,
                    "requestKey": key
                }),
            )
            .expect("open session");
        opened["session"].as_str().expect("session id").to_string()
    }
}

impl Drop for TrialWorkspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// Assert every returned error carries a structured code and non-empty message.
pub fn fault_code(op: &str, err: &anyhow::Error) -> String {
    let msg: Value = engine::error::message(op, err);
    assert_eq!(msg["ok"], json!(false), "{op}: expected ok=false: {msg}");
    let code = msg["code"].as_str().unwrap_or("").to_string();
    let text = msg["message"].as_str().unwrap_or("");
    assert!(!code.is_empty(), "{op}: missing error code: {msg}");
    assert!(!text.is_empty(), "{op}: missing error message: {msg}");
    code
}
