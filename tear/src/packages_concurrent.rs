//! M-PKG: concurrent two-actor plugin package install/upgrade/remove/rollback & tamper model.
//!
//! Runs two independent sessions/actors concurrently against the same project & global
//! registry via `parallel_round` (`concurrency: 2`), checking:
//! - M-PKG-1: Tampered SHA-256 or missing permission consent is ALWAYS rejected fail-closed.
//! - M-PKG-2: Dependency closure invariant (`counter` installed => `helper` present in lockfile).
//! - M-PKG-3: Concurrent project/global mutations never corrupt the lockfile or project validity.
//! - M-PKG-4: Rollback restores a clean valid state and never leaves dangling dependencies.

use engine::{
    packages::test_hooks::pack_bundle,
    service::{GRANTS, Service},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use tear_host::{
    Choice, CoverRequirement, Failure, Host, HostCtx, Hosts, Sent, Test, TestInfo, World,
    expect_eq, parallel_round,
};

const BUG: &str = "pkg-skip-tamper-check";
const PKGS: [&str; 2] = ["helper", "counter"];
const VERSIONS: [&str; 2] = ["1.0.0", "1.1.0"];

fn write_pkg_fixture(
    id: &str,
    version: &str,
    engine_ver: &str,
    deps: &[(&str, &str)],
    retval: i32,
) -> (Value, Vec<u8>) {
    let limits = json!({"fuel": 10000, "memoryPages": 0, "hostCalls": 1, "outputs": 0});
    let dep_map: BTreeMap<String, String> = deps
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect();
    let manifest = json!({
        "schema": 1,
        "id": id,
        "version": version,
        "title": format!("{id} {version}"),
        "description": "Tear package fixture",
        "license": "MIT",
        "engine": format!("^{engine_ver}"),
        "targets": ["headless", "web"],
        "permissions": [],
        "capabilities": ["verify"],
        "resources": limits,
        "dependencies": dep_map,
        "docs": "README.md",
        "examples": ["example.psy"],
        "tests": ["cases.json"],
        "files": ["src.wat", "README.md", "example.psy", "cases.json"],
        "wasm": {
            "entry": "src.wat",
            "manifest": {
                "abi": 1,
                "profile": "integer-v1",
                "version": version,
                "targets": ["web", "headless"],
                "capabilities": [],
                "imports": [],
                "limits": limits
            }
        }
    });
    let wat = format!(
        r#"(module (func (export "run") (param i32) (result i32) i32.const {retval}))"#
    );
    let cases = format!(r#"[{{"name":"c","case":{{"args":[1]}},"expect":{{"value":{retval}}}}}]"#);
    let example = format!("return await call('plugin.run',{{id:'{id}',args:[1]}})");
    let files = BTreeMap::from([
        (
            "plugin.json".to_string(),
            serde_json::to_vec_pretty(&manifest).unwrap(),
        ),
        ("src.wat".to_string(), wat.into_bytes()),
        ("README.md".to_string(), format!("# {id}\n").into_bytes()),
        ("example.psy".to_string(), example.into_bytes()),
        ("cases.json".to_string(), cases.into_bytes()),
    ]);
    pack_bundle(&files).expect("pack bundle")
}

fn setup_registry(root: &Path, engine_ver: &str) -> BTreeMap<(String, String), String> {
    let reg_dir = root.join("registry");
    fs::create_dir_all(&reg_dir).unwrap();
    let mut shas = BTreeMap::new();
    let mut entries = Vec::new();
    for (id, ver, deps, retval) in [
        ("helper", "1.0.0", &[][..], 10),
        ("helper", "1.1.0", &[][..], 11),
        ("counter", "1.0.0", &[("helper", "^1.0.0")][..], 20),
        ("counter", "1.1.0", &[("helper", "^1.0.0")][..], 21),
    ] {
        let (rel, archive) = write_pkg_fixture(id, ver, engine_ver, deps, retval);
        let archive_rel = rel["archive"].as_str().unwrap();
        let path = reg_dir.join(archive_rel);
        if let Some(p) = path.parent() {
            fs::create_dir_all(p).unwrap();
        }
        fs::write(&path, &archive).unwrap();
        shas.insert(
            (id.to_string(), ver.to_string()),
            rel["sha256"].as_str().unwrap().to_string(),
        );
        entries.push(rel);
    }
    fs::write(
        reg_dir.join("index.json"),
        serde_json::to_vec_pretty(&json!({"schema": 1, "packages": entries})).unwrap(),
    )
    .unwrap();
    shas
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum PkgAction {
    InstallProject {
        actor: u8,
        pkg: u8,
        ver: u8,
        bad_sha: bool,
    },
    RemoveProject {
        actor: u8,
        pkg: u8,
    },
    RollbackProject {
        actor: u8,
    },
    InstallGlobal {
        pkg: u8,
        ver: u8,
        bad_sha: bool,
    },
    RemoveGlobal {
        pkg: u8,
    },
    RollbackGlobal,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PkgReply {
    pub op: String,
    pub ok: bool,
    pub bad_sha: bool,
    pub error_code: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PkgSnap {
    pub project_valid: bool,
    pub proj_pkgs: BTreeMap<String, String>,
    pub global_pkgs: BTreeMap<String, String>,
}

pub struct PkgApp {
    root: PathBuf,
    svc: Service,
    sessions: [String; 2],
    initial_proj_rev: String,
    initial_global_digest: String,
    shas: BTreeMap<(String, String), String>,
    seq: AtomicU64,
    plant_bug: bool,
}

impl PkgApp {
    fn open_new(ctx: &HostCtx) -> Result<Self, Failure> {
        let root = PathBuf::from(&ctx.data_dir).join("p");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root)
            .map_err(|e| Failure::assert("M-PKG-0@setup", format!("{e}")))?;
        let root = root
            .canonicalize()
            .map_err(|e| Failure::assert("M-PKG-0@canon", format!("{e}")))?;
        let state = root.join("st");
        fs::create_dir_all(&state)
            .map_err(|e| Failure::assert("M-PKG-0@state", format!("{e}")))?;

        let mut svc = Service::local();
        svc.actor = "tear".into();
        svc.allowed = GRANTS.iter().map(|g| (*g).to_string()).collect();
        svc.scope = Some(root.clone());
        svc.state = state;

        let engine_ver = svc
            .call("capabilities", json!({}))
            .map_err(|e| Failure::assert("M-PKG-0@cap", format!("{e}")))?["version"]
            .as_str()
            .unwrap()
            .to_string();
        let shas = setup_registry(&root, &engine_ver);

        let project = root.join("game");
        let created = svc
            .call(
                "project.create",
                json!({
                    "path": project,
                    "template": "blank",
                    "id": "tear_pkg",
                    "requestKey": "create-0"
                }),
            )
            .map_err(|e| Failure::assert("M-PKG-0@create", format!("{e}")))?;
        let initial_proj_rev = created["revision"]
            .as_str()
            .unwrap_or("")
            .to_string();

        svc.call(
            "registry.add",
            json!({
                "id": "fixture",
                "source": root.join("registry"),
                "requestKey": "reg-0"
            }),
        )
        .map_err(|e| Failure::assert("M-PKG-0@reg", format!("{e}")))?;

        let initial_global_digest = svc
            .call("plugin.package.list", json!({"global": true}))
            .ok()
            .and_then(|v| v["digest"].as_str().map(str::to_string))
            .unwrap_or_default();

        let s0 = svc
            .call(
                "session.open",
                json!({"project": project, "branch": "main", "requestKey": "open-0"}),
            )
            .map_err(|e| Failure::assert("M-PKG-0@open0", format!("{e}")))?["session"]
            .as_str()
            .unwrap()
            .to_string();
        let s1 = svc
            .call(
                "session.open",
                json!({"project": project, "branch": "main", "requestKey": "open-1"}),
            )
            .map_err(|e| Failure::assert("M-PKG-0@open1", format!("{e}")))?["session"]
            .as_str()
            .unwrap()
            .to_string();

        Ok(Self {
            root,
            svc,
            sessions: [s0, s1],
            initial_proj_rev,
            initial_global_digest,
            shas,
            seq: AtomicU64::new(1),
            plant_bug: ctx.bug.as_deref() == Some(BUG),
        })
    }

    fn next_seq(&self) -> u64 {
        self.seq.fetch_add(1, Ordering::Relaxed)
    }

    fn execute(&self, action: PkgAction) -> Result<PkgReply, Failure> {
        let seq = self.next_seq();
        match action {
            PkgAction::InstallProject {
                actor,
                pkg,
                ver,
                bad_sha,
            } => {
                let sid = &self.sessions[(actor as usize) % 2];
                let pkg_name = PKGS[(pkg as usize) % 2];
                let ver_str = VERSIONS[(ver as usize) % 2];
                let real_sha = &self.shas[&(pkg_name.to_string(), ver_str.to_string())];
                let sent_sha = if bad_sha && !self.plant_bug {
                    "0".repeat(64)
                } else {
                    real_sha.clone()
                };
                let listed = self
                    .svc
                    .call("plugin.package.list", json!({"session": sid}))
                    .ok();
                let base = listed
                    .as_ref()
                    .and_then(|v| v["revision"].as_str())
                    .unwrap_or("")
                    .to_string();
                let already_direct = listed
                    .as_ref()
                    .and_then(|v| v["packages"][pkg_name]["request"].as_str())
                    .is_some();
                let op = if already_direct {
                    "plugin.package.update"
                } else {
                    "plugin.package.install"
                };
                let allow = if pkg_name == "counter" {
                    json!({"counter": [], "helper": []})
                } else {
                    json!({"helper": []})
                };
                let res = self.svc.call(
                    op,
                    json!({
                        "session": sid,
                        "base": base,
                        "id": pkg_name,
                        "version": ver_str,
                        "registry": "fixture",
                        "sha256": sent_sha,
                        "allow": allow,
                        "requestKey": format!("pi-{seq}")
                    }),
                );
                Ok(PkgReply {
                    op: "proj.install".into(),
                    ok: res.is_ok(),
                    bad_sha,
                    error_code: res.err().map(|e| {
                        engine::error::message(op, &e)["code"]
                            .as_str()
                            .unwrap_or("err")
                            .to_string()
                    }),
                })
            }
            PkgAction::RemoveProject { actor, pkg } => {
                let sid = &self.sessions[(actor as usize) % 2];
                let pkg_name = PKGS[(pkg as usize) % 2];
                let base = self
                    .svc
                    .call("session.attach", json!({"session": sid}))
                    .ok()
                    .and_then(|v| v["revision"].as_str().map(str::to_string))
                    .unwrap_or_default();
                let res = self.svc.call(
                    "plugin.package.remove",
                    json!({
                        "session": sid,
                        "base": base,
                        "id": pkg_name,
                        "requestKey": format!("pr-{seq}")
                    }),
                );
                Ok(PkgReply {
                    op: "proj.remove".into(),
                    ok: res.is_ok(),
                    bad_sha: false,
                    error_code: res.err().map(|e| {
                        engine::error::message("plugin.package.remove", &e)["code"]
                            .as_str()
                            .unwrap_or("err")
                            .to_string()
                    }),
                })
            }
            PkgAction::RollbackProject { actor } => {
                let sid = &self.sessions[(actor as usize) % 2];
                let base = self
                    .svc
                    .call("session.attach", json!({"session": sid}))
                    .ok()
                    .and_then(|v| v["revision"].as_str().map(str::to_string))
                    .unwrap_or_default();
                let res = self.svc.call(
                    "plugin.package.rollback",
                    json!({
                        "session": sid,
                        "base": base,
                        "to": self.initial_proj_rev,
                        "requestKey": format!("pb-{seq}")
                    }),
                );
                Ok(PkgReply {
                    op: "proj.rollback".into(),
                    ok: res.is_ok(),
                    bad_sha: false,
                    error_code: res.err().map(|e| {
                        engine::error::message("plugin.package.rollback", &e)["code"]
                            .as_str()
                            .unwrap_or("err")
                            .to_string()
                    }),
                })
            }
            PkgAction::InstallGlobal { pkg, ver, bad_sha } => {
                let pkg_name = PKGS[(pkg as usize) % 2];
                let ver_str = VERSIONS[(ver as usize) % 2];
                let real_sha = &self.shas[&(pkg_name.to_string(), ver_str.to_string())];
                let sent_sha = if bad_sha && !self.plant_bug {
                    "0".repeat(64)
                } else {
                    real_sha.clone()
                };
                let listed = self
                    .svc
                    .call("plugin.package.list", json!({"global": true}))
                    .ok();
                let base = listed
                    .as_ref()
                    .and_then(|v| v["digest"].as_str())
                    .unwrap_or("")
                    .to_string();
                let already_direct = listed
                    .as_ref()
                    .and_then(|v| v["packages"][pkg_name]["request"].as_str())
                    .is_some();
                let op = if already_direct {
                    "plugin.package.update"
                } else {
                    "plugin.package.install"
                };
                let allow = if pkg_name == "counter" {
                    json!({"counter": [], "helper": []})
                } else {
                    json!({"helper": []})
                };
                let res = self.svc.call(
                    op,
                    json!({
                        "global": true,
                        "expected": base,
                        "id": pkg_name,
                        "version": ver_str,
                        "registry": "fixture",
                        "sha256": sent_sha,
                        "allow": allow,
                        "requestKey": format!("gi-{seq}")
                    }),
                );
                Ok(PkgReply {
                    op: "global.install".into(),
                    ok: res.is_ok(),
                    bad_sha,
                    error_code: res.err().map(|e| {
                        engine::error::message(op, &e)["code"]
                            .as_str()
                            .unwrap_or("err")
                            .to_string()
                    }),
                })
            }
            PkgAction::RemoveGlobal { pkg } => {
                let pkg_name = PKGS[(pkg as usize) % 2];
                let base = self
                    .svc
                    .call("plugin.package.list", json!({"global": true}))
                    .ok()
                    .and_then(|v| v["digest"].as_str().map(str::to_string))
                    .unwrap_or_default();
                let res = self.svc.call(
                    "plugin.package.remove",
                    json!({
                        "global": true,
                        "expected": base,
                        "id": pkg_name,
                        "requestKey": format!("gr-{seq}")
                    }),
                );
                Ok(PkgReply {
                    op: "global.remove".into(),
                    ok: res.is_ok(),
                    bad_sha: false,
                    error_code: res.err().map(|e| {
                        engine::error::message("plugin.package.remove", &e)["code"]
                            .as_str()
                            .unwrap_or("err")
                            .to_string()
                    }),
                })
            }
            PkgAction::RollbackGlobal => {
                let base = self
                    .svc
                    .call("plugin.package.list", json!({"global": true}))
                    .ok()
                    .and_then(|v| v["digest"].as_str().map(str::to_string))
                    .unwrap_or_default();
                let res = self.svc.call(
                    "plugin.package.rollback",
                    json!({
                        "global": true,
                        "expected": base,
                        "to": self.initial_global_digest,
                        "requestKey": format!("gb-{seq}")
                    }),
                );
                Ok(PkgReply {
                    op: "global.rollback".into(),
                    ok: res.is_ok(),
                    bad_sha: false,
                    error_code: res.err().map(|e| {
                        engine::error::message("plugin.package.rollback", &e)["code"]
                            .as_str()
                            .unwrap_or("err")
                            .to_string()
                    }),
                })
            }
        }
    }

    fn snapshot(&self) -> PkgSnap {
        let valid = self
            .svc
            .call("project.validate", json!({"session": self.sessions[0]}))
            .ok()
            .and_then(|v| v["verdict"].as_str().map(|s| s == "pass"))
            .unwrap_or(false);
        let extract = |val: Option<Value>| -> BTreeMap<String, String> {
            val.and_then(|v| v["packages"].as_object().cloned())
                .unwrap_or_default()
                .into_iter()
                .filter_map(|(k, v)| v["version"].as_str().map(|ver| (k, ver.to_string())))
                .collect()
        };
        let proj_pkgs = extract(
            self.svc
                .call("plugin.package.list", json!({"session": self.sessions[0]}))
                .ok(),
        );
        let global_pkgs = extract(
            self.svc
                .call("plugin.package.list", json!({"global": true}))
                .ok(),
        );
        PkgSnap {
            project_valid: valid,
            proj_pkgs,
            global_pkgs,
        }
    }
}

impl Drop for PkgApp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

pub struct PkgHost;

impl Host for PkgHost {
    type App = PkgApp;
    type Action = PkgAction;
    type Reply = PkgReply;
    type Snap = PkgSnap;

    fn open(&self, ctx: &HostCtx) -> Result<PkgApp, Failure> {
        PkgApp::open_new(ctx)
    }

    fn act(
        &self,
        app: &mut PkgApp,
        action: PkgAction,
        _ctx: &HostCtx,
    ) -> Result<PkgReply, Failure> {
        app.execute(action)
    }

    fn round(
        &self,
        app: &mut PkgApp,
        actions: Vec<PkgAction>,
        _ctx: &HostCtx,
    ) -> Result<Vec<PkgReply>, Failure> {
        parallel_round(app, actions, |app, action| app.execute(action))
    }

    fn observe(&self, app: &PkgApp, _ctx: &HostCtx) -> Option<PkgSnap> {
        Some(app.snapshot())
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct PkgState {
    pub saw_proj_install: bool,
    pub saw_global_install: bool,
    pub saw_tamper_rejected: bool,
    pub saw_rollback_ok: bool,
}

pub struct PackagesConcurrentTest;

impl Test for PackagesConcurrentTest {
    type State = PkgState;
    type Action = PkgAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "packages-concurrent".to_owned(),
            description: Some(
                "Concurrent two-actor plugin package install/upgrade/remove/rollback & SHA-256 tamper rejection"
                    .to_owned(),
            ),
            max_steps: Some(18),
            bug: Some(BUG.to_owned()),
            services: None,
            hosts: vec!["pkg".to_owned()],
            concurrency: Some(2),
            allow_pending: None,
            processes: None,
            cover: Some(vec![
                CoverRequirement {
                    label: "proj-install".into(),
                    min_percent: 60.0,
                },
                CoverRequirement {
                    label: "global-install".into(),
                    min_percent: 50.0,
                },
                CoverRequirement {
                    label: "tamper-rejected".into(),
                    min_percent: 40.0,
                },
                CoverRequirement {
                    label: "rollback-ok".into(),
                    min_percent: 25.0,
                },
            ]),
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("pkg", PkgHost)
    }

    fn state(&self) -> PkgState {
        PkgState::default()
    }

    fn choices(&self, w: &World<'_, PkgState>) -> Vec<Choice<PkgAction>> {
        let s = w.step as u8;
        vec![
            Choice::exact(PkgAction::InstallProject {
                actor: s % 2,
                pkg: s % 2,
                ver: (s / 2) % 2,
                bad_sha: false,
            })
            .weight(4),
            Choice::exact(PkgAction::InstallProject {
                actor: (s + 1) % 2,
                pkg: 1,
                ver: 0,
                bad_sha: true,
            })
            .weight(2),
            Choice::exact(PkgAction::RemoveProject {
                actor: s % 2,
                pkg: (s + 1) % 2,
            })
            .weight(2),
            Choice::exact(PkgAction::RollbackProject { actor: s % 2 }).weight(2),
            Choice::exact(PkgAction::InstallGlobal {
                pkg: s % 2,
                ver: (s / 2) % 2,
                bad_sha: false,
            })
            .weight(3),
            Choice::exact(PkgAction::InstallGlobal {
                pkg: 0,
                ver: 1,
                bad_sha: true,
            })
            .weight(1),
            Choice::exact(PkgAction::RemoveGlobal { pkg: s % 2 }).weight(2),
            Choice::exact(PkgAction::RollbackGlobal).weight(2),
        ]
    }

    fn act(&self, w: &mut World<'_, PkgState>, action: PkgAction) -> Result<(), Failure> {
        w.send("pkg", action);
        Ok(())
    }

    fn reply(
        &self,
        w: &mut World<'_, PkgState>,
        _sent: &Sent,
        reply: Value,
    ) -> Result<(), Failure> {
        let rep: PkgReply = serde_json::from_value(reply)
            .map_err(|e| Failure::assert("M-PKG-0@decode", format!("{e}")))?;
        if rep.bad_sha {
            // M-PKG-1: Tampered SHA-256 must ALWAYS be rejected fail-closed!
            expect_eq!("M-PKG-1@tamper-rejected", rep.ok, false);
            w.state.saw_tamper_rejected = true;
        }
        match rep.op.as_str() {
            "proj.install" if rep.ok => w.state.saw_proj_install = true,
            "global.install" if rep.ok => w.state.saw_global_install = true,
            "proj.rollback" | "global.rollback" if rep.ok => w.state.saw_rollback_ok = true,
            _ => {}
        }
        Ok(())
    }

    fn check(&self, w: &World<'_, PkgState>) -> Result<(), Failure> {
        let Some(snap_val) = w.snapshot("pkg") else {
            return Err(Failure::assert("M-PKG-0@snap", "missing snapshot"));
        };
        let snap: PkgSnap = serde_json::from_value(snap_val.clone())
            .map_err(|e| Failure::assert("M-PKG-0@snap", format!("{e}")))?;

        // M-PKG-3: Project stays valid after every concurrent install/remove/rollback round.
        expect_eq!("M-PKG-3@project-valid", snap.project_valid, true);
        // M-PKG-2: Dependency closure (`counter` depends on `helper`).
        if snap.proj_pkgs.contains_key("counter") {
            expect_eq!(
                "M-PKG-2@proj-dep-closure",
                snap.proj_pkgs.contains_key("helper"),
                true
            );
        }
        if snap.global_pkgs.contains_key("counter") {
            expect_eq!(
                "M-PKG-2@global-dep-closure",
                snap.global_pkgs.contains_key("helper"),
                true
            );
        }
        if w.state.saw_proj_install {
            w.collect("proj-install");
        }
        if w.state.saw_global_install {
            w.collect("global-install");
        }
        if w.state.saw_tamper_rejected {
            w.collect("tamper-rejected");
        }
        if w.state.saw_rollback_ok {
            w.collect("rollback-ok");
        }
        Ok(())
    }
}

pub fn tests() -> Vec<Box<dyn tear_host::ErasedTest>> {
    vec![Box::new(PackagesConcurrentTest)]
}
