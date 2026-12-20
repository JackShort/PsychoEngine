//! M-STORE-1..4: stateful model-based test over real `Service` + SQLite `store::Db`
//! covering multi-actor sessions, optimistic concurrency (`revision_conflict`), idempotent
//! `requestKey` receipts, `request_key_mismatch`, `tx.stage`/`tx.commit`, `branch.fork`/`merge`,
//! and `revision.revert`.
#![deny(clippy::all)]

use proptest::prelude::*;
use psychoengine_verify::{TrialWorkspace, fault_code, planted_bug};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug)]
enum StoreOp {
    PatchFog {
        actor: usize,
        use_feature: bool,
        fog_tenths: u8,
        use_stale_base: bool,
    },
    CreateEntity {
        actor: usize,
        use_feature: bool,
        slot: u8,
        use_stale_base: bool,
    },
    ReplayLastKey {
        mutate_payload: bool,
    },
    StageAndCommit {
        actor: usize,
        fog_tenths: u8,
        race_before_commit: bool,
    },
    ForkFeature,
    MergeFeature,
    RevertLatestOnMain,
}

fn store_op_strategy() -> impl Strategy<Value = StoreOp> {
    prop_oneof![
        4 => (0usize..2, any::<bool>(), 1u8..=40, prop::bool::weighted(0.25))
            .prop_map(|(actor, use_feature, fog_tenths, use_stale_base)| StoreOp::PatchFog {
                actor,
                use_feature,
                fog_tenths,
                use_stale_base,
            }),
        4 => (0usize..2, any::<bool>(), 0u8..6, prop::bool::weighted(0.25))
            .prop_map(|(actor, use_feature, slot, use_stale_base)| StoreOp::CreateEntity {
                actor,
                use_feature,
                slot,
                use_stale_base,
            }),
        3 => any::<bool>().prop_map(|mutate_payload| StoreOp::ReplayLastKey { mutate_payload }),
        2 => (0usize..2, 1u8..=40, any::<bool>())
            .prop_map(|(actor, fog_tenths, race_before_commit)| StoreOp::StageAndCommit {
                actor,
                fog_tenths,
                race_before_commit,
            }),
        1 => Just(StoreOp::ForkFeature),
        2 => Just(StoreOp::MergeFeature),
        2 => Just(StoreOp::RevertLatestOnMain),
    ]
}

#[derive(Clone, Debug, PartialEq)]
struct ProjectModel {
    fog_tenths: u8,
    entities: BTreeSet<String>,
}

struct LastCommit {
    actor: usize,
    branch_feature: bool,
    op: String,
    args: Value,
    receipt: Value,
}

fn check_branch_sync(
    service: &engine::service::Service,
    session: &str,
    expected_head: &str,
    expected: &ProjectModel,
) {
    let attached = service
        .call("session.attach", json!({"session": session}))
        .expect("M-STORE: session.attach");
    assert_eq!(
        attached["revision"].as_str(),
        Some(expected_head),
        "M-STORE-1: branch head diverged from model"
    );
    let inspected = service
        .call("project.inspect", json!({"session": session}))
        .expect("M-STORE: project.inspect");
    let got_fog = (inspected["game"]["environment"]["fog"].as_f64().unwrap() * 10.0).round() as u8;
    assert_eq!(
        got_fog, expected.fog_tenths,
        "M-STORE-1: fog diverged from model"
    );

    let queried = service
        .call("scene.query", json!({"session": session, "limit": 100}))
        .expect("M-STORE: scene.query");
    let got_entities: BTreeSet<String> = queried["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["id"].as_str())
        .filter(|id| id.starts_with("mbt_"))
        .map(String::from)
        .collect();
    assert_eq!(
        got_entities, expected.entities,
        "M-STORE-1: entity set diverged from model"
    );
}

fn run_store_trace(ops: &[StoreOp]) {
    let trial = TrialWorkspace::new("mbt-store");
    let (svc_ada, project, root_rev) = trial.create_blank_project("ada", "game");
    let svc_bea = trial.service("bea");
    let services = [svc_ada, svc_bea];

    let main_sessions = [
        trial.open_session(&services[0], &project, "main", "open-ada-main"),
        trial.open_session(&services[1], &project, "main", "open-bea-main"),
    ];
    let mut feature_sessions: Option<[String; 2]> = None;

    let initial_fog = {
        let insp = services[0]
            .call("project.inspect", json!({"session": main_sessions[0]}))
            .unwrap();
        (insp["game"]["environment"]["fog"].as_f64().unwrap() * 10.0).round() as u8
    };
    let initial_model = ProjectModel {
        fog_tenths: initial_fog,
        entities: BTreeSet::new(),
    };

    let mut heads: BTreeMap<&'static str, String> = BTreeMap::from([("main", root_rev.clone())]);
    let mut snapshots: BTreeMap<String, ProjectModel> =
        BTreeMap::from([(root_rev.clone(), initial_model)]);
    let mut main_history: Vec<String> = vec![root_rev.clone()];
    let mut last_commit: Option<LastCommit> = None;
    let mut seq = 0u32;
    let drop_conflict = planted_bug("store-drop-conflict");

    for op in ops {
        seq += 1;
        match op {
            StoreOp::PatchFog {
                actor,
                use_feature,
                fog_tenths,
                use_stale_base,
            } => {
                let branch = if *use_feature && feature_sessions.is_some() {
                    "feature"
                } else {
                    "main"
                };
                let sid = if branch == "feature" {
                    &feature_sessions.as_ref().unwrap()[*actor]
                } else {
                    &main_sessions[*actor]
                };
                let cur_head = heads[branch].clone();
                let stale = *use_stale_base && main_history.len() > 1 && branch == "main";
                let base = if stale && !drop_conflict {
                    main_history[0].clone()
                } else {
                    cur_head.clone()
                };
                let key = format!("rk-fog-{seq}");
                let args = json!({
                    "session": sid,
                    "base": base,
                    "requestKey": key,
                    "ops": [{"op": "game.set", "field": "environment.fog", "value": f64::from(*fog_tenths) / 10.0}]
                });

                if stale {
                    let err = services[*actor]
                        .call("scene.patch", args)
                        .expect_err("M-STORE-1: stale PatchFog unexpectedly succeeded");
                    let code = fault_code("scene.patch", &err);
                    assert_eq!(code, "revision_conflict");
                } else {
                    let res = services[*actor]
                        .call("scene.patch", args.clone())
                        .expect("M-STORE-1: valid PatchFog failed");
                    let next_rev = res["revision"].as_str().unwrap().to_string();
                    let changed = snapshots[&cur_head].fog_tenths != *fog_tenths;
                    if changed {
                        assert_ne!(
                            next_rev, cur_head,
                            "M-STORE-1: changed fog must advance revision"
                        );
                        let mut next_model = snapshots[&cur_head].clone();
                        next_model.fog_tenths = *fog_tenths;
                        snapshots.insert(next_rev.clone(), next_model);
                        heads.insert(branch, next_rev.clone());
                        if branch == "main" {
                            main_history.push(next_rev);
                        }
                    } else {
                        assert_eq!(
                            next_rev, cur_head,
                            "M-STORE-1: no-op PatchFog must keep head revision"
                        );
                        assert_eq!(
                            res["unchanged"],
                            json!(true),
                            "M-STORE-1: no-op PatchFog must report unchanged=true"
                        );
                    }
                    last_commit = Some(LastCommit {
                        actor: *actor,
                        branch_feature: branch == "feature",
                        op: "scene.patch".into(),
                        args,
                        receipt: res,
                    });
                }
            }
            StoreOp::CreateEntity {
                actor,
                use_feature,
                slot,
                use_stale_base,
            } => {
                let branch = if *use_feature && feature_sessions.is_some() {
                    "feature"
                } else {
                    "main"
                };
                let sid = if branch == "feature" {
                    &feature_sessions.as_ref().unwrap()[*actor]
                } else {
                    &main_sessions[*actor]
                };
                let cur_head = heads[branch].clone();
                let entity_id = format!("mbt_e{slot}");
                let already_exists = snapshots[&cur_head].entities.contains(&entity_id);
                let stale = *use_stale_base && main_history.len() > 1 && branch == "main";
                let base = if stale {
                    main_history[0].clone()
                } else {
                    cur_head.clone()
                };
                let args = json!({
                    "session": sid,
                    "base": base,
                    "requestKey": format!("rk-ent-{seq}"),
                    "ops": [{"op": "create", "id": entity_id, "at": [f64::from(*slot), 0.0, 0.0]}]
                });

                if stale {
                    let err = services[*actor]
                        .call("scene.patch", args)
                        .expect_err("M-STORE-1: stale CreateEntity succeeded");
                    assert_eq!(fault_code("scene.patch", &err), "revision_conflict");
                } else if already_exists {
                    let err = services[*actor]
                        .call("scene.patch", args)
                        .expect_err("M-STORE-1: duplicate CreateEntity succeeded");
                    let _ = fault_code("scene.patch", &err);
                } else {
                    let res = services[*actor]
                        .call("scene.patch", args.clone())
                        .expect("M-STORE-1: valid CreateEntity failed");
                    let next_rev = res["revision"].as_str().unwrap().to_string();
                    let mut next_model = snapshots[&cur_head].clone();
                    next_model.entities.insert(entity_id);
                    snapshots.insert(next_rev.clone(), next_model);
                    heads.insert(branch, next_rev.clone());
                    if branch == "main" {
                        main_history.push(next_rev);
                    }
                    last_commit = Some(LastCommit {
                        actor: *actor,
                        branch_feature: branch == "feature",
                        op: "scene.patch".into(),
                        args,
                        receipt: res,
                    });
                }
            }
            StoreOp::ReplayLastKey { mutate_payload } => {
                if let Some(prev) = &last_commit {
                    if !*mutate_payload {
                        let replay = services[prev.actor]
                            .call(&prev.op, prev.args.clone())
                            .expect("M-STORE-2: idempotent requestKey replay failed");
                        assert_eq!(
                            replay, prev.receipt,
                            "M-STORE-2: replayed receipt differed from original"
                        );
                    } else {
                        let mut mutated = prev.args.clone();
                        mutated["ops"] = json!([
                            {"op": "game.set", "field": "environment.fog", "value": 3.7}
                        ]);
                        if mutated != prev.args {
                            let err = services[prev.actor].call(&prev.op, mutated).expect_err(
                                "M-STORE-2: conflicting requestKey unexpectedly succeeded",
                            );
                            assert_eq!(fault_code(&prev.op, &err), "request_key_mismatch");
                        }
                    }
                    let _ = prev.branch_feature;
                }
            }
            StoreOp::StageAndCommit {
                actor,
                fog_tenths,
                race_before_commit,
            } => {
                let cur_head = heads["main"].clone();
                let sid = &main_sessions[*actor];
                let staged = services[*actor]
                    .call(
                        "tx.stage",
                        json!({
                            "session": sid,
                            "base": cur_head,
                            "requestKey": format!("rk-stage-{seq}"),
                            "ops": [{"op": "game.set", "field": "environment.fog", "value": f64::from(*fog_tenths) / 10.0}]
                        }),
                    )
                    .expect("M-STORE-1: tx.stage failed");
                let stage_id = staged["stageId"].as_str().unwrap().to_string();

                if *race_before_commit {
                    let other = 1 - *actor;
                    let race_fog = (snapshots[&cur_head].fog_tenths % 39) + 1;
                    let raced = services[other]
                        .call(
                            "scene.patch",
                            json!({
                                "session": main_sessions[other],
                                "base": cur_head,
                                "requestKey": format!("rk-race-{seq}"),
                                "ops": [{"op": "game.set", "field": "environment.fog", "value": f64::from(race_fog) / 10.0}]
                            }),
                        )
                        .expect("M-STORE-1: racing commit failed");
                    let raced_rev = raced["revision"].as_str().unwrap().to_string();
                    assert_ne!(
                        raced_rev, cur_head,
                        "M-STORE-1: racing commit must advance head"
                    );
                    let mut next_model = snapshots[&cur_head].clone();
                    next_model.fog_tenths = race_fog;
                    snapshots.insert(raced_rev.clone(), next_model);
                    heads.insert("main", raced_rev.clone());
                    main_history.push(raced_rev);

                    let err = services[*actor]
                        .call(
                            "tx.commit",
                            json!({
                                "session": sid,
                                "base": cur_head,
                                "stageId": stage_id,
                                "requestKey": format!("rk-commit-stale-{seq}")
                            }),
                        )
                        .expect_err("M-STORE-1: stale tx.commit succeeded after race");
                    assert_eq!(fault_code("tx.commit", &err), "revision_conflict");
                } else {
                    let committed = services[*actor]
                        .call(
                            "tx.commit",
                            json!({
                                "session": sid,
                                "base": cur_head,
                                "stageId": stage_id,
                                "requestKey": format!("rk-commit-{seq}")
                            }),
                        )
                        .expect("M-STORE-1: valid tx.commit failed");
                    let next_rev = committed["revision"].as_str().unwrap().to_string();
                    let changed = snapshots[&cur_head].fog_tenths != *fog_tenths;
                    if changed {
                        assert_ne!(
                            next_rev, cur_head,
                            "M-STORE-1: changed tx.commit must advance head"
                        );
                        let mut next_model = snapshots[&cur_head].clone();
                        next_model.fog_tenths = *fog_tenths;
                        snapshots.insert(next_rev.clone(), next_model);
                        heads.insert("main", next_rev.clone());
                        main_history.push(next_rev);
                    } else {
                        assert_eq!(
                            next_rev, cur_head,
                            "M-STORE-1: no-op tx.commit must keep head"
                        );
                        assert_eq!(committed["unchanged"], json!(true));
                    }
                }
            }
            StoreOp::ForkFeature => {
                if feature_sessions.is_none() {
                    let forked = services[0]
                        .call(
                            "branch.fork",
                            json!({
                                "session": main_sessions[0],
                                "name": "feature",
                                "shared": true,
                                "requestKey": format!("rk-fork-{seq}")
                            }),
                        )
                        .expect("M-STORE-1: branch.fork failed");
                    let fhead = forked["revision"].as_str().unwrap().to_string();
                    assert_eq!(fhead, heads["main"]);
                    heads.insert("feature", fhead);
                    feature_sessions = Some([
                        trial.open_session(&services[0], &project, "feature", "open-ada-feat"),
                        trial.open_session(&services[1], &project, "feature", "open-bea-feat"),
                    ]);
                }
            }
            StoreOp::MergeFeature => {
                if feature_sessions.is_some() {
                    let cur_main = heads["main"].clone();
                    let cur_feat = heads["feature"].clone();
                    if cur_main != cur_feat {
                        match services[0].call(
                            "branch.merge",
                            json!({
                                "session": main_sessions[0],
                                "base": cur_main,
                                "from": "feature",
                                "requestKey": format!("rk-merge-{seq}")
                            }),
                        ) {
                            Ok(res) => {
                                let next_rev = res["revision"].as_str().unwrap().to_string();
                                // Read merged fog & entities from the committed revision to resync model.
                                let insp = services[0]
                                    .call("project.inspect", json!({"session": main_sessions[0]}))
                                    .unwrap();
                                let q = services[0]
                                    .call(
                                        "scene.query",
                                        json!({"session": main_sessions[0], "limit": 100}),
                                    )
                                    .unwrap();
                                let fog_t = (insp["game"]["environment"]["fog"].as_f64().unwrap()
                                    * 10.0)
                                    .round() as u8;
                                let ents: BTreeSet<String> = q["rows"]
                                    .as_array()
                                    .unwrap()
                                    .iter()
                                    .filter_map(|r| r["id"].as_str())
                                    .filter(|id| id.starts_with("mbt_"))
                                    .map(String::from)
                                    .collect();
                                snapshots.insert(
                                    next_rev.clone(),
                                    ProjectModel {
                                        fog_tenths: fog_t,
                                        entities: ents,
                                    },
                                );
                                heads.insert("main", next_rev.clone());
                                main_history.push(next_rev);
                            }
                            Err(err) => {
                                let code = fault_code("branch.merge", &err);
                                assert!(
                                    matches!(code.as_str(), "merge_conflict" | "invalid_request"),
                                    "M-STORE-1: unexpected branch.merge error code {code}: {err}"
                                );
                            }
                        }
                    }
                }
            }
            StoreOp::RevertLatestOnMain => {
                if main_history.len() >= 2 {
                    let cur = heads["main"].clone();
                    let prev = main_history[main_history.len() - 2].clone();
                    // Reverting the tip revision on main must always succeed cleanly and restore `prev`.
                    let res = services[0]
                        .call(
                            "revision.revert",
                            json!({
                                "session": main_sessions[0],
                                "base": cur,
                                "revision": cur,
                                "requestKey": format!("rk-revert-{seq}")
                            }),
                        )
                        .expect("M-STORE-3: reverting tip revision failed");
                    let next_rev = res["revision"].as_str().unwrap().to_string();
                    let restored = snapshots[&prev].clone();
                    if restored == snapshots[&cur] {
                        assert_eq!(
                            next_rev, cur,
                            "M-STORE-3: no-op revert must keep head revision"
                        );
                        assert_eq!(res["unchanged"], json!(true));
                    } else {
                        assert_ne!(
                            next_rev, cur,
                            "M-STORE-3: non-trivial revert must advance head revision"
                        );
                        snapshots.insert(next_rev.clone(), restored);
                        heads.insert("main", next_rev.clone());
                        main_history.push(next_rev);
                    }
                }
            }
        }

        // Universal post-step check: both actors agree on branch head & scene state.
        let main_head = heads["main"].clone();
        check_branch_sync(
            &services[0],
            &main_sessions[0],
            &main_head,
            &snapshots[&main_head],
        );
        check_branch_sync(
            &services[1],
            &main_sessions[1],
            &main_head,
            &snapshots[&main_head],
        );
        if let Some(fsids) = &feature_sessions {
            let fhead = heads["feature"].clone();
            check_branch_sync(&services[0], &fsids[0], &fhead, &snapshots[&fhead]);
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(16))]

    /// M-STORE-1..3: multi-actor store state machine preserves concurrency, idempotency, and revert invariants.
    #[test]
    fn m_store_state_machine(ops in proptest::collection::vec(store_op_strategy(), 3..14)) {
        run_store_trace(&ops);
    }
}

#[test]
fn m_store_deterministic_conflict_and_revert_trace() {
    run_store_trace(&[
        StoreOp::PatchFog {
            actor: 0,
            use_feature: false,
            fog_tenths: 15,
            use_stale_base: false,
        },
        StoreOp::ReplayLastKey {
            mutate_payload: false,
        },
        StoreOp::ReplayLastKey {
            mutate_payload: true,
        },
        StoreOp::PatchFog {
            actor: 1,
            use_feature: false,
            fog_tenths: 22,
            use_stale_base: true,
        },
        StoreOp::StageAndCommit {
            actor: 0,
            fog_tenths: 31,
            race_before_commit: true,
        },
        StoreOp::RevertLatestOnMain,
    ]);
}
