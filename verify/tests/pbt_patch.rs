//! P-PATCH-1..3: property-based tests for `scene.patch` atomicity, `scene.plan` parity,
//! `rule.explain` coverage, and `change::diff` algebra.
#![deny(clippy::all)]

use engine::change;
use proptest::prelude::*;
use psychoengine_verify::{TrialWorkspace, fault_code};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug)]
enum ValidPatchOp {
    Create { slot: u8, x: i16, y: i16, z: i16 },
    Move { slot: u8, x: i16, y: i16, z: i16 },
    SetTag { slot: u8, tag_id: u8 },
    SetFog { tenths: u8 },
    Remove { slot: u8 },
}

#[derive(Clone, Debug)]
enum FaultKind {
    DuplicateExisting,
    MissingEntityMove,
    NegativeSphereRadius,
    SelfParentCycle,
}

fn valid_op_strategy() -> impl Strategy<Value = ValidPatchOp> {
    prop_oneof![
        4 => (0u8..8, -50i16..=50, -50i16..=50, -50i16..=50)
            .prop_map(|(slot, x, y, z)| ValidPatchOp::Create { slot, x, y, z }),
        3 => (0u8..8, -50i16..=50, -50i16..=50, -50i16..=50)
            .prop_map(|(slot, x, y, z)| ValidPatchOp::Move { slot, x, y, z }),
        2 => (0u8..8, 0u8..4).prop_map(|(slot, tag_id)| ValidPatchOp::SetTag { slot, tag_id }),
        2 => (1u8..40).prop_map(|tenths| ValidPatchOp::SetFog { tenths }),
        1 => (0u8..8).prop_map(|slot| ValidPatchOp::Remove { slot }),
    ]
}

fn fault_strategy() -> impl Strategy<Value = FaultKind> {
    prop_oneof![
        Just(FaultKind::DuplicateExisting),
        Just(FaultKind::MissingEntityMove),
        Just(FaultKind::NegativeSphereRadius),
        Just(FaultKind::SelfParentCycle),
    ]
}

fn realize_valid_batch(ops: &[ValidPatchOp], live: &mut BTreeSet<String>) -> Vec<Value> {
    let mut out = Vec::new();
    for op in ops {
        match op {
            ValidPatchOp::Create { slot, x, y, z } => {
                let id = format!("prop_{slot}");
                if live.insert(id.clone()) {
                    out.push(json!({
                        "op": "create",
                        "id": id,
                        "at": [f64::from(*x) / 10.0, f64::from(*y) / 10.0, f64::from(*z) / 10.0]
                    }));
                }
            }
            ValidPatchOp::Move { slot, x, y, z } => {
                let id = format!("prop_{slot}");
                if live.contains(&id) {
                    out.push(json!({
                        "op": "set",
                        "entity": id,
                        "component": "Transform",
                        "field": "translation",
                        "value": [f64::from(*x) / 10.0, f64::from(*y) / 10.0, f64::from(*z) / 10.0]
                    }));
                }
            }
            ValidPatchOp::SetTag { slot, tag_id } => {
                let id = format!("prop_{slot}");
                if live.contains(&id) {
                    out.push(json!({
                        "op": "tags",
                        "entity": id,
                        "tags": [format!("tag_{tag_id}")]
                    }));
                }
            }
            ValidPatchOp::SetFog { tenths } => {
                out.push(json!({
                    "op": "game.set",
                    "field": "environment.fog",
                    "value": f64::from(*tenths) / 10.0
                }));
            }
            ValidPatchOp::Remove { slot } => {
                let id = format!("prop_{slot}");
                if live.remove(&id) {
                    out.push(json!({"op": "remove", "entity": id}));
                }
            }
        }
    }
    out
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]

    /// P-PATCH-1: `scene.plan` matches `scene.patch` diff and preserves `project.validate`.
    #[test]
    fn p_patch_1_plan_matches_commit_and_validates(
        ops in proptest::collection::vec(valid_op_strategy(), 1..12)
    ) {
        let trial = TrialWorkspace::new("pbt-patch-1");
        let (service, project, head) = trial.create_blank_project("patcher", "game");
        let sid = trial.open_session(&service, &project, "main", "open-1");

        let mut live = BTreeSet::new();
        let batch = realize_valid_batch(&ops, &mut live);
        prop_assume!(!batch.is_empty());

        let planned = service
            .call("scene.plan", json!({"session": sid, "base": head, "ops": batch}))
            .expect("P-PATCH-1: scene.plan failed on valid batch");

        // Planning must never advance the branch head.
        let attached = service
            .call("session.attach", json!({"session": sid}))
            .unwrap();
        prop_assert_eq!(attached["revision"].as_str(), Some(head.as_str()));

        let committed = service
            .call(
                "scene.patch",
                json!({
                    "session": sid,
                    "base": head,
                    "requestKey": "rk-plan-commit",
                    "ops": batch
                }),
            )
            .expect("P-PATCH-1: scene.patch failed after scene.plan succeeded");

        prop_assert_eq!(&planned["diff"], &committed["diff"]);

        let valid = service
            .call("project.validate", json!({"session": sid}))
            .unwrap();
        prop_assert_eq!(valid["verdict"].as_str(), Some("pass"));
    }

    /// P-PATCH-2: a single invalid op rejects the entire batch atomically without mutating state.
    #[test]
    fn p_patch_2_single_invalid_op_is_atomic_and_rules_resolve(
        prefix in proptest::collection::vec(valid_op_strategy(), 0..5),
        suffix in proptest::collection::vec(valid_op_strategy(), 0..5),
        fault in fault_strategy(),
    ) {
        let trial = TrialWorkspace::new("pbt-patch-2");
        let (service, project, head0) = trial.create_blank_project("patcher", "game");
        let sid = trial.open_session(&service, &project, "main", "open-2");

        // Seed one known anchor entity so duplicate/cycle/component faults always have a real target.
        let seeded = service
            .call(
                "scene.patch",
                json!({
                    "session": sid,
                    "base": head0,
                    "requestKey": "seed-anchor",
                    "ops": [{"op": "create", "id": "anchor", "at": [0.0, 0.0, 0.0]}]
                }),
            )
            .unwrap();
        let head = seeded["revision"].as_str().unwrap().to_string();
        let before_tree = service
            .call("project.inspect", json!({"session": sid}))
            .unwrap()["tree"]
            .clone();

        let mut live = BTreeSet::new();
        let mut batch = realize_valid_batch(&prefix, &mut live);
        let bad_op = match fault {
            FaultKind::DuplicateExisting => json!({"op": "create", "id": "anchor", "at": [1.0, 0.0, 0.0]}),
            FaultKind::MissingEntityMove => json!({
                "op": "set",
                "entity": "missing_entity_xyz",
                "field": "Transform.translation",
                "value": [1.0, 2.0, 3.0]
            }),
            FaultKind::NegativeSphereRadius => json!({
                "op": "component.set",
                "entity": "anchor",
                "component": "Body",
                "value": {"kind": "static", "sensor": true, "shape": {"type": "sphere", "radius": -2.0}}
            }),
            FaultKind::SelfParentCycle => json!({
                "op": "reparent",
                "entity": "anchor",
                "parent": "anchor"
            }),
        };
        batch.push(bad_op);
        batch.extend(realize_valid_batch(&suffix, &mut live));

        let err = service
            .call(
                "scene.patch",
                json!({
                    "session": sid,
                    "base": head,
                    "requestKey": "rk-atomic-fail",
                    "ops": batch
                }),
            )
            .expect_err("P-PATCH-2: invalid batch unexpectedly committed");

        let code = fault_code("scene.patch", &err);
        let msg = engine::error::message("scene.patch", &err);
        if code == "validation_failed"
            && let Some(issues) = msg["issues"].as_array()
        {
            for issue in issues {
                if let Some(rule) = issue["rule"].as_str() {
                    let explained = service
                        .call("rule.explain", json!({"rule": rule}))
                        .unwrap_or_else(|e| panic!("P-PATCH-2: rule.explain failed for {rule}: {e}"));
                    prop_assert!(
                        explained["explanation"]
                            .as_str()
                            .is_some_and(|s| !s.is_empty()),
                        "P-PATCH-2: empty explanation for rule {rule}"
                    );
                }
            }
        }

        // Branch head and full project tree fingerprint must be completely unchanged.
        let attached = service
            .call("session.attach", json!({"session": sid}))
            .unwrap();
        let after_tree = service
            .call("project.inspect", json!({"session": sid}))
            .unwrap()["tree"]
            .clone();
        prop_assert_eq!(attached["revision"].as_str(), Some(head.as_str()));
        prop_assert_eq!(after_tree, before_tree);
    }

    /// P-PATCH-3: `change::diff` is empty on identity and antisymmetric under reversal.
    #[test]
    fn p_patch_3_diff_algebra_identity_and_antisymmetry(
        fog_a in 1u8..40,
        fog_b in 1u8..40,
        add_a in proptest::bool::ANY,
        add_b in proptest::bool::ANY,
        x_a in -30i16..=30,
        x_b in -30i16..=30,
    ) {
        let mut a = world::fixtures::example();
        let mut b = a.clone();
        a.game.environment.fog = f32::from(fog_a) / 10.0;
        b.game.environment.fog = f32::from(fog_b) / 10.0;

        if add_a {
            let mut e = a.scene.entities[0].clone();
            e.id = "pbt_extra_a".into();
            e.name = "A".into();
            e.components.transform.translation = [f32::from(x_a) / 10.0, 0.0, 0.0];
            a.scene.entities.push(e);
        }
        if add_b {
            let mut e = b.scene.entities[0].clone();
            e.id = "pbt_extra_b".into();
            e.name = "B".into();
            e.components.transform.translation = [f32::from(x_b) / 10.0, 0.0, 0.0];
            b.scene.entities.push(e);
        }

        // Identity: diff(a, a) == [] and diff(b, b) == [].
        prop_assert!(change::diff(&a, &a).unwrap().is_empty());
        prop_assert!(change::diff(&b, &b).unwrap().is_empty());

        // Antisymmetry: diff(a, b) mirrors diff(b, a) path-by-path.
        let ab = change::diff(&a, &b).unwrap();
        let ba = change::diff(&b, &a).unwrap();
        prop_assert_eq!(ab.len(), ba.len());

        let by_path = |rows: &[Value]| -> BTreeMap<String, (String, Value, Value)> {
            rows.iter()
                .map(|r| {
                    (
                        r["path"].as_str().unwrap().to_string(),
                        (
                            r["kind"].as_str().unwrap().to_string(),
                            r["before"].clone(),
                            r["after"].clone(),
                        ),
                    )
                })
                .collect()
        };
        let map_ab = by_path(&ab);
        let map_ba = by_path(&ba);
        prop_assert_eq!(map_ab.len(), map_ba.len());
        for (path, (kind, before, after)) in &map_ab {
            let (rev_kind, rev_before, rev_after) = &map_ba[path];
            let expected_kind = match kind.as_str() {
                "add" => "remove",
                "remove" => "add",
                other => other,
            };
            prop_assert_eq!(rev_kind.as_str(), expected_kind);
            prop_assert_eq!(rev_before, after);
            prop_assert_eq!(rev_after, before);
        }
    }
}
