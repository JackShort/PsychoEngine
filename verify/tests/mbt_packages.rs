//! M-PKG-1..4: stateful model-based test over real `packages` registry, dependency resolution,
//! project & global install/update/remove/rollback, and fail-closed tamper rejection.
#![deny(clippy::all)]

use engine::packages::test_hooks::pack_bundle;
use proptest::prelude::*;
use psychoengine_verify::{TrialWorkspace, fault_code, planted_bug};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::Path};

#[derive(Clone, Debug)]
enum PkgOp {
    InstallProject {
        pkg_idx: usize,
        version_idx: usize,
        bad_sha: bool,
        omit_allow: bool,
    },
    RemoveProject {
        pkg_idx: usize,
    },
    RollbackProject,
    InstallGlobal {
        pkg_idx: usize,
        version_idx: usize,
        bad_sha: bool,
    },
    RemoveGlobal {
        pkg_idx: usize,
    },
    RollbackGlobal,
}

fn pkg_op_strategy() -> impl Strategy<Value = PkgOp> {
    prop_oneof![
        4 => (0usize..2, 0usize..2, prop::bool::weighted(0.25), prop::bool::weighted(0.2))
            .prop_map(|(pkg_idx, version_idx, bad_sha, omit_allow)| PkgOp::InstallProject {
                pkg_idx,
                version_idx,
                bad_sha,
                omit_allow,
            }),
        2 => (0usize..2).prop_map(|pkg_idx| PkgOp::RemoveProject { pkg_idx }),
        2 => Just(PkgOp::RollbackProject),
        3 => (0usize..2, 0usize..2, prop::bool::weighted(0.25))
            .prop_map(|(pkg_idx, version_idx, bad_sha)| PkgOp::InstallGlobal {
                pkg_idx,
                version_idx,
                bad_sha,
            }),
        2 => (0usize..2).prop_map(|pkg_idx| PkgOp::RemoveGlobal { pkg_idx }),
        2 => Just(PkgOp::RollbackGlobal),
    ]
}

const PKGS: [&str; 2] = ["counter", "helper"];
const VERSIONS: [&str; 2] = ["1.0.0", "1.1.0"];

fn write_package_dir(
    dir: &Path,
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
        "description": "Verification fixture package",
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
    let wat =
        format!(r#"(module (func (export "run") (param i32) (result i32) i32.const {retval}))"#);
    let cases = format!(r#"[{{"name":"c","case":{{"args":[1]}},"expect":{{"value":{retval}}}}}]"#);
    let example = format!("return await call('plugin.run',{{id:'{id}',args:[1]}})");

    let files = BTreeMap::from([
        (
            "plugin.json".to_string(),
            serde_json::to_vec_pretty(&manifest).unwrap(),
        ),
        ("src.wat".to_string(), wat.into_bytes()),
        (
            "README.md".to_string(),
            format!("# {id} {version}\n").into_bytes(),
        ),
        ("example.psy".to_string(), example.into_bytes()),
        ("cases.json".to_string(), cases.into_bytes()),
    ]);
    let (release, archive) = pack_bundle(&files).expect("pack fixture bundle");
    fs::create_dir_all(dir).unwrap();
    for (name, bytes) in &files {
        fs::write(dir.join(name), bytes).unwrap();
    }
    (release, archive)
}

fn setup_local_registry(
    root: &Path,
    engine_ver: &str,
) -> BTreeMap<(&'static str, &'static str), String> {
    // Build a release-index registry with two versions of `helper` (leaf) and `counter` (depends on `helper`).
    let reg_dir = root.join("registry");
    let src_dir = root.join("pkg-src");
    fs::create_dir_all(&reg_dir).unwrap();

    let mut shas = BTreeMap::new();
    let mut packages_json: Vec<Value> = Vec::new();

    for (id, version, deps, retval) in [
        ("helper", "1.0.0", &[][..], 10),
        ("helper", "1.1.0", &[][..], 11),
        ("counter", "1.0.0", &[("helper", "^1.0.0")][..], 20),
        ("counter", "1.1.0", &[("helper", "^1.0.0")][..], 21),
    ] {
        let (release, archive) = write_package_dir(
            &src_dir.join(format!("{id}-{version}")),
            id,
            version,
            engine_ver,
            deps,
            retval,
        );
        let archive_rel = release["archive"].as_str().unwrap().to_string();
        let archive_path = reg_dir.join(&archive_rel);
        if let Some(parent) = archive_path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&archive_path, &archive).unwrap();
        let sha = release["sha256"].as_str().unwrap().to_string();
        shas.insert((id, version), sha);
        packages_json.push(release);
    }

    let index = json!({
        "schema": 1,
        "packages": packages_json
    });
    fs::write(
        reg_dir.join("index.json"),
        serde_json::to_vec_pretty(&index).unwrap(),
    )
    .unwrap();
    shas
}

type LockSnapshot = BTreeMap<String, (String, String, bool)>;

fn read_lock_versions(lock_val: &Value) -> LockSnapshot {
    lock_val
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| {
            (
                k.clone(),
                (
                    v["version"].as_str().unwrap().to_string(),
                    v["sha256"].as_str().unwrap().to_string(),
                    v.get("request").is_some_and(|r| !r.is_null()),
                ),
            )
        })
        .collect()
}

fn allow_for(pkg: &str) -> Value {
    if pkg == "counter" {
        json!({"counter": [], "helper": []})
    } else {
        json!({"helper": []})
    }
}

fn run_package_trace(ops: &[PkgOp]) {
    let trial = TrialWorkspace::new("mbt-pkg");
    let (service, project, root_rev) = trial.create_blank_project("pkgbot", "game");
    let engine_ver = service.call("capabilities", json!({})).unwrap()["version"]
        .as_str()
        .unwrap()
        .to_string();
    let shas = setup_local_registry(&trial.root, &engine_ver);
    let sid = trial.open_session(&service, &project, "main", "open-pkg");

    service
        .call(
            "registry.add",
            json!({
                "id": "fixture",
                "source": trial.root.join("registry"),
                "requestKey": "reg-add-fixture"
            }),
        )
        .expect("M-PKG-1: registry.add failed");

    let mut proj_head = root_rev.clone();
    let mut proj_lock: LockSnapshot = BTreeMap::new();
    let mut proj_history: Vec<(String, LockSnapshot)> =
        vec![(proj_head.clone(), proj_lock.clone())];

    let initial_global = service
        .call("plugin.package.list", json!({"global": true}))
        .unwrap();
    let mut global_digest = initial_global["digest"].as_str().unwrap().to_string();
    let mut global_lock: LockSnapshot = BTreeMap::new();
    let mut global_history: Vec<(String, LockSnapshot)> =
        vec![(global_digest.clone(), global_lock.clone())];

    let skip_tamper = planted_bug("pkg-skip-tamper");
    let mut seq = 0u32;

    for op in ops {
        seq += 1;
        match op {
            PkgOp::InstallProject {
                pkg_idx,
                version_idx,
                bad_sha,
                omit_allow,
            } => {
                let pkg = PKGS[*pkg_idx];
                let version = VERSIONS[*version_idx];
                let real_sha = shas[&(pkg, version)].clone();
                let sent_sha = if *bad_sha && !skip_tamper {
                    "0".repeat(64)
                } else {
                    real_sha.clone()
                };
                let already_direct = proj_lock.get(pkg).is_some_and(|(_, _, direct)| *direct);
                let op_name = if already_direct {
                    "plugin.package.update"
                } else {
                    "plugin.package.install"
                };
                let mut req = json!({
                    "session": sid,
                    "base": proj_head,
                    "id": pkg,
                    "version": version,
                    "registry": "fixture",
                    "sha256": sent_sha,
                    "requestKey": format!("proj-inst-{seq}")
                });
                if !*omit_allow {
                    req["allow"] = allow_for(pkg);
                }

                let is_downgrade = proj_lock.get(pkg).is_some_and(|(cur, _, direct)| {
                    *direct && cur == "1.1.0" && version == "1.0.0"
                });
                let res = service.call(op_name, req);
                if *bad_sha || is_downgrade {
                    let err =
                        res.expect_err("M-PKG-2: tampered sha256 or downgrade update succeeded");
                    let _ = fault_code(op_name, &err);
                } else if *omit_allow {
                    if let Ok(ok) = res {
                        proj_head = ok["revision"].as_str().unwrap().to_string();
                        proj_lock = read_lock_versions(&ok["details"]["lock"]);
                        proj_history.push((proj_head.clone(), proj_lock.clone()));
                    } else if let Err(err) = res {
                        let _ = fault_code(op_name, &err);
                    }
                } else if !already_direct && proj_lock.contains_key(pkg) {
                    // Transitive-only dependency already present: installing it directly fails or promotes cleanly.
                    match res {
                        Ok(ok) => {
                            proj_head = ok["revision"].as_str().unwrap().to_string();
                            proj_lock = read_lock_versions(&ok["details"]["lock"]);
                            proj_history.push((proj_head.clone(), proj_lock.clone()));
                        }
                        Err(err) => {
                            let _ = fault_code(op_name, &err);
                        }
                    }
                } else {
                    let ok = res.expect("M-PKG-1: valid project install/update failed");
                    proj_head = ok["revision"].as_str().unwrap().to_string();
                    proj_lock = read_lock_versions(&ok["details"]["lock"]);
                    assert_eq!(proj_lock[pkg].0, version);
                    assert_eq!(proj_lock[pkg].1, real_sha);
                    assert!(
                        proj_lock[pkg].2,
                        "M-PKG-1: installed root must be marked direct"
                    );
                    if pkg == "counter" {
                        assert!(
                            proj_lock.contains_key("helper"),
                            "M-PKG-1: transitive dependency helper missing from lock"
                        );
                    }
                    proj_history.push((proj_head.clone(), proj_lock.clone()));
                }
            }
            PkgOp::RemoveProject { pkg_idx } => {
                let pkg = PKGS[*pkg_idx];
                let res = service.call(
                    "plugin.package.remove",
                    json!({
                        "session": sid,
                        "base": proj_head,
                        "id": pkg,
                        "requestKey": format!("proj-rm-{seq}")
                    }),
                );
                let is_installed = proj_lock.contains_key(pkg);
                let needed_by_counter = pkg == "helper" && proj_lock.contains_key("counter");
                if !is_installed || needed_by_counter {
                    let err = res.expect_err("M-PKG-1: invalid project remove succeeded");
                    let _ = fault_code("plugin.package.remove", &err);
                } else {
                    let ok = res.expect("M-PKG-1: valid project remove failed");
                    proj_head = ok["revision"].as_str().unwrap().to_string();
                    proj_lock = read_lock_versions(&ok["details"]["lock"]);
                    assert!(!proj_lock.contains_key(pkg));
                    proj_history.push((proj_head.clone(), proj_lock.clone()));
                }
            }
            PkgOp::RollbackProject => {
                if proj_history.len() >= 2 {
                    let (target_rev, target_lock) = proj_history[proj_history.len() - 2].clone();
                    let ok = service
                        .call(
                            "plugin.package.rollback",
                            json!({
                                "session": sid,
                                "base": proj_head,
                                "to": target_rev,
                                "requestKey": format!("proj-rb-{seq}")
                            }),
                        )
                        .expect("M-PKG-3: valid project rollback failed");
                    proj_head = ok["revision"].as_str().unwrap().to_string();
                    proj_lock = read_lock_versions(&ok["details"]["lock"]);
                    assert_eq!(
                        proj_lock, target_lock,
                        "M-PKG-3: project rollback did not restore exact prior lock"
                    );
                    proj_history.push((proj_head.clone(), proj_lock.clone()));
                }
            }
            PkgOp::InstallGlobal {
                pkg_idx,
                version_idx,
                bad_sha,
            } => {
                let pkg = PKGS[*pkg_idx];
                let version = VERSIONS[*version_idx];
                let real_sha = shas[&(pkg, version)].clone();
                let sent_sha = if *bad_sha && !skip_tamper {
                    "f".repeat(64)
                } else {
                    real_sha.clone()
                };
                let already_direct = global_lock.get(pkg).is_some_and(|(_, _, direct)| *direct);
                let op_name = if already_direct {
                    "plugin.package.update"
                } else {
                    "plugin.package.install"
                };
                let is_downgrade = global_lock.get(pkg).is_some_and(|(cur, _, direct)| {
                    *direct && cur == "1.1.0" && version == "1.0.0"
                });
                let res = service.call(
                    op_name,
                    json!({
                        "global": true,
                        "id": pkg,
                        "version": version,
                        "registry": "fixture",
                        "sha256": sent_sha,
                        "allow": allow_for(pkg),
                        "requestKey": format!("glob-inst-{seq}")
                    }),
                );
                if *bad_sha || is_downgrade {
                    let err =
                        res.expect_err("M-PKG-2: tampered global sha256 or downgrade succeeded");
                    let _ = fault_code(op_name, &err);
                } else if !already_direct && global_lock.contains_key(pkg) {
                    match res {
                        Ok(ok) => {
                            global_digest = ok["details"]["digest"].as_str().unwrap().to_string();
                            global_lock = read_lock_versions(&ok["details"]["lock"]);
                            global_history.push((global_digest.clone(), global_lock.clone()));
                        }
                        Err(err) => {
                            let _ = fault_code(op_name, &err);
                        }
                    }
                } else {
                    let ok = res.expect("M-PKG-1: valid global install/update failed");
                    global_digest = ok["details"]["digest"].as_str().unwrap().to_string();
                    global_lock = read_lock_versions(&ok["details"]["lock"]);
                    assert_eq!(global_lock[pkg].0, version);
                    assert_eq!(global_lock[pkg].1, real_sha);
                    assert!(
                        global_lock[pkg].2,
                        "M-PKG-1: installed global root must be marked direct"
                    );
                    global_history.push((global_digest.clone(), global_lock.clone()));
                }
            }
            PkgOp::RemoveGlobal { pkg_idx } => {
                let pkg = PKGS[*pkg_idx];
                let res = service.call(
                    "plugin.package.remove",
                    json!({
                        "global": true,
                        "id": pkg,
                        "requestKey": format!("glob-rm-{seq}")
                    }),
                );
                let is_installed = global_lock.contains_key(pkg);
                let needed_by_counter = pkg == "helper" && global_lock.contains_key("counter");
                if !is_installed || needed_by_counter {
                    let err = res.expect_err("M-PKG-1: invalid global remove succeeded");
                    let _ = fault_code("plugin.package.remove", &err);
                } else {
                    let ok = res.expect("M-PKG-1: valid global remove failed");
                    global_digest = ok["details"]["digest"].as_str().unwrap().to_string();
                    global_lock = read_lock_versions(&ok["details"]["lock"]);
                    assert!(!global_lock.contains_key(pkg));
                    global_history.push((global_digest.clone(), global_lock.clone()));
                }
            }
            PkgOp::RollbackGlobal => {
                if global_history.len() >= 2 {
                    let (target_digest, target_lock) =
                        global_history[global_history.len() - 2].clone();
                    if target_digest != global_digest {
                        let ok = service
                            .call(
                                "plugin.package.rollback",
                                json!({
                                    "global": true,
                                    "to": target_digest,
                                    "requestKey": format!("glob-rb-{seq}")
                                }),
                            )
                            .expect("M-PKG-3: valid global rollback failed");
                        global_digest = ok["details"]["digest"].as_str().unwrap().to_string();
                        global_lock = read_lock_versions(&ok["details"]["lock"]);
                        assert_eq!(
                            global_lock, target_lock,
                            "M-PKG-3: global rollback did not restore exact prior lock"
                        );
                        global_history.push((global_digest.clone(), global_lock.clone()));
                    }
                }
            }
        }

        // Universal post-step check: live project and global locks match the reference model.
        let p_list = service
            .call("plugin.package.list", json!({"session": sid}))
            .unwrap();
        assert_eq!(p_list["revision"].as_str(), Some(proj_head.as_str()));
        assert_eq!(read_lock_versions(&p_list["lock"]), proj_lock);

        let g_list = service
            .call("plugin.package.list", json!({"global": true}))
            .unwrap();
        assert_eq!(g_list["digest"].as_str(), Some(global_digest.as_str()));
        assert_eq!(read_lock_versions(&g_list["lock"]), global_lock);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(10))]

    /// M-PKG-1..3: randomized project & global package install, tamper rejection, and rollback.
    #[test]
    fn m_pkg_lifecycle_state_machine(ops in proptest::collection::vec(pkg_op_strategy(), 3..10)) {
        run_package_trace(&ops);
    }
}

#[test]
fn m_pkg_deterministic_install_tamper_and_rollback_trace() {
    run_package_trace(&[
        PkgOp::InstallProject {
            pkg_idx: 0,
            version_idx: 0,
            bad_sha: true, // tampered sha256 fails closed
            omit_allow: false,
        },
        PkgOp::InstallProject {
            pkg_idx: 0,
            version_idx: 0,
            bad_sha: false,
            omit_allow: false,
        },
        PkgOp::RemoveProject { pkg_idx: 1 }, // helper required by counter
        PkgOp::InstallProject {
            pkg_idx: 0,
            version_idx: 1,
            bad_sha: false,
            omit_allow: false,
        },
        PkgOp::RollbackProject,
        PkgOp::InstallGlobal {
            pkg_idx: 1,
            version_idx: 0,
            bad_sha: false,
        },
        PkgOp::InstallGlobal {
            pkg_idx: 1,
            version_idx: 1,
            bad_sha: false,
        },
        PkgOp::RollbackGlobal,
    ]);
}
