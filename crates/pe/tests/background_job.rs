#![deny(clippy::all)]
//! A captured command that starts a background worker ends without it.
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command, thread, time::Duration};

fn call(root: &Path, session: Option<&str>, op: &str, args: Value) -> Value {
    let mut command = Command::new(env!("CARGO_BIN_EXE_engine"));
    command.env("ENGINE_STATE", root.join("state")).env_remove("ENGINE_SOCKET").env_remove("ENGINE_SESSION");
    if let Some(id) = session {
        command.args(["--session", id]);
    }
    // `output` reads until every holder of the pipe has closed it.
    let out = command.arg(op).arg(args.to_string()).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{op}: {text}");
    serde_json::from_str(&text).unwrap()
}

#[test]
fn a_captured_build_request_returns_before_its_worker_ends() {
    let root = std::env::temp_dir().join(format!("pe-background-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let project = root.join("game");
    call(&root, None, "project.create", json!({"path":project,"template":"blank","requestKey":"new"}));
    let opened = call(&root, None, "session.open", json!({"project":project,"requestKey":"open"}));
    let session = opened["session"].as_str();
    let job = call(&root, session, "build.create", json!({"revision":opened["revision"],"requestKey":"build"}));
    let read = || call(&root, session, "job.status", json!({"job":job["id"]}))["state"].as_str().unwrap().to_owned();
    let first = read();
    if first == "running" {
        call(&root, session, "job.cancel", json!({"job":job["id"],"requestKey":"cancel"}));
    }
    for _ in 0..200 {
        if read() != "running" {
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }
    let _ = fs::remove_dir_all(&root);
    assert_eq!(first, "running", "the caller waited for the worker");
}
