//! Integration tests for `scene.audit`, `play.why`, and `qa.check` features
//! backed by Tier-1 compiled `pe-navigation` and `pe-npc` plugins.
use engine::service::Service;
use serde_json::json;

fn register_plugins() {
    pe_navigation::register_all();
    pe_npc::register_all();
}

#[test]
fn scene_audit_catches_floating_overlaps_clearance_sightlines_and_reachability() {
    register_plugins();
    let dir = std::env::temp_dir().join(format!(
        "psycho-audit-test-{}-{}",
        std::process::id(),
        world::fingerprint(&"scene-audit-test")
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let proj = dir.join("room");
    let mut svc = Service::local();
    svc.state = dir.join("state");
    let created = svc
        .call(
            "project.create",
            json!({"path": proj, "template": "blank", "requestKey": "c1"}),
        )
        .unwrap();
    let rev = created["revision"].as_str().unwrap().to_string();
    let sid = svc
        .call(
            "session.open",
            json!({"project": proj, "requestKey": "o1"}),
        )
        .unwrap()["session"]
        .as_str()
        .unwrap()
        .to_string();

    let patched = svc
        .call(
            "scene.patch",
            json!({
                "session": sid,
                "base": rev,
                "requestKey": "p1",
                "ops": [
                    {"op": "terrain.configure", "value": {"form": "void"}},
                    {"op": "game.set", "field": "play", "value": {
                        "physics": {"gravity": [0, -9.81, 0]},
                        "navigation": {"bounds": [-8, -8, 8, 8], "cell": 0.5}
                    }},
                    {"op": "create", "id": "floor", "at": [0, -0.25, 0], "components": {
                        "Visual": {"kind": "box", "size": [16, 0.5, 16]},
                        "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [8, 0.25, 8]}, "terrain": false}
                    }},
                    {"op": "create", "id": "floating_crate", "at": [-3, 1.0, 0], "components": {
                        "Visual": {"kind": "box", "size": [1, 1, 1]},
                        "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [0.5, 0.5, 0.5]}, "terrain": false}
                    }},
                    {"op": "create", "id": "wall_a", "at": [4, 1, 0], "components": {
                        "Visual": {"kind": "box", "size": [1, 2, 2]},
                        "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [0.5, 1, 1]}, "terrain": false}
                    }},
                    {"op": "create", "id": "wall_b", "at": [4.6, 1, 0], "components": {
                        "Visual": {"kind": "box", "size": [1, 2, 2]},
                        "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [0.5, 1, 1]}, "terrain": false}
                    }},
                    {"op": "create", "id": "pillar", "at": [0, 1.5, -3], "components": {
                        "Visual": {"kind": "box", "size": [1, 3, 1]},
                        "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [0.5, 1.5, 0.5]}, "terrain": false}
                    }},
                    {"op": "create", "id": "walker", "at": [-5, 0.9, -3], "components": {
                        "Visual": {"kind": "capsule", "size": [0.6, 1.8, 0.6]},
                        "Body": {"kind": "kinematic", "shape": {"type": "capsule", "radius": 0.3, "halfHeight": 0.6}, "terrain": false}
                    }}
                ]
            }),
        )
        .unwrap();
    let rev2 = patched["revision"].as_str().unwrap().to_string();

    let report = svc
        .call(
            "scene.audit",
            json!({
                "session": sid,
                "revision": rev2,
                "checks": ["floating", "overlaps", "clearance", "sightlines", "reachability"],
                "clearance": [
                    {"name": "corridor", "id": "walker", "to": [5, 0.9, -3]}
                ],
                "sightlines": [
                    {"name": "across_pillar", "from": "walker", "to": [5, 0.9, -3]},
                    {"name": "clear_open", "from": [-5, 1.5, 4], "to": [5, 1.5, 4]}
                ],
                "reachability": {
                    "from": "walker",
                    "targets": [[0, 0, 4], [4.3, 0, 0]]
                }
            }),
        )
        .unwrap();

    assert_eq!(report["ok"], false);
    assert_eq!(report["source"], "authored");
    assert_eq!(report["summary"]["floating"], 1);
    assert_eq!(report["checks"]["floating"][0]["id"], "floating_crate");
    let gap = report["checks"]["floating"][0]["gap"].as_f64().unwrap();
    assert!((gap - 0.5).abs() < 0.02, "expected 0.5m float gap, got {gap}");

    assert_eq!(report["summary"]["overlaps"], 1);
    assert_eq!(report["checks"]["overlaps"][0]["a"], "wall_a");
    assert_eq!(report["checks"]["overlaps"][0]["b"], "wall_b");
    let pen = report["checks"]["overlaps"][0]["penetration"].as_f64().unwrap();
    assert!((pen - 0.4).abs() < 0.02, "expected 0.4m overlap, got {pen}");

    assert_eq!(report["summary"]["clearanceBlocked"], 1);
    assert_eq!(report["checks"]["clearance"][0]["blocker"], "pillar");

    assert_eq!(report["summary"]["sightlinesBlocked"], 1);
    assert_eq!(report["checks"]["sightlines"][0]["visible"], false);
    assert_eq!(report["checks"]["sightlines"][0]["blocker"], "pillar");
    assert_eq!(report["checks"]["sightlines"][1]["visible"], true);

    assert_eq!(
        report["checks"]["reachability"]["targets"][0]["reachable"],
        true,
        "target 0 should be reachable: {}",
        report["checks"]["reachability"]
    );
    assert_eq!(
        report["checks"]["reachability"]["targets"][1]["reachable"],
        false,
        "target 1 should be unreachable: {}",
        report["checks"]["reachability"]
    );

    let fixed = svc
        .call(
            "scene.patch",
            json!({
                "session": sid,
                "base": rev2,
                "requestKey": "p2",
                "ops": [
                    {"op": "set", "entity": "floating_crate", "component": "Transform", "field": "translation", "value": [-3, 0.5, 0]},
                    {"op": "set", "entity": "wall_b", "component": "Transform", "field": "translation", "value": [5.2, 1, 0]}
                ]
            }),
        )
        .unwrap();
    let rev3 = fixed["revision"].as_str().unwrap().to_string();
    let clean = svc
        .call("scene.audit", json!({"session": sid, "revision": rev3}))
        .unwrap();
    assert_eq!(clean["ok"], true, "clean scene should pass: {clean}");
    assert_eq!(clean["summary"]["floating"], 0);
    assert_eq!(clean["summary"]["overlaps"], 0);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn play_why_explains_blocked_motion_contacts_and_occluded_npc_sight() {
    register_plugins();
    let dir = std::env::temp_dir().join(format!(
        "psycho-why-test-{}-{}",
        std::process::id(),
        world::fingerprint(&"play-why-test")
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let proj = dir.join("stealth");
    let mut svc = Service::local();
    svc.state = dir.join("state");
    let created = svc
        .call(
            "project.create",
            json!({"path": proj, "template": "blank", "requestKey": "c1"}),
        )
        .unwrap();
    let rev = created["revision"].as_str().unwrap().to_string();
    let sid = svc
        .call(
            "session.open",
            json!({"project": proj, "requestKey": "o1"}),
        )
        .unwrap()["session"]
        .as_str()
        .unwrap()
        .to_string();

    let patched = svc
        .call(
            "scene.patch",
            json!({
                "session": sid,
                "base": rev,
                "requestKey": "p1",
                "ops": [
                    {"op": "terrain.configure", "value": {"form": "void"}},
                    {"op": "game.set", "field": "play", "value": {
                        "physics": {"gravity": [0, -9.81, 0]},
                        "npc": {
                            "profiles": {"guard": {"range": 20, "fov": 160, "senseEvery": 1, "decideEvery": 1}},
                            "agents": {"guard": {"profile": "guard", "targets": ["player"]}},
                            "ambient": 1.0
                        }
                    }},
                    {"op": "create", "id": "floor", "at": [0, -0.25, 0], "components": {
                        "Visual": {"kind": "box", "size": [20, 0.5, 20]},
                        "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [10, 0.25, 10]}, "terrain": false}
                    }},
                    {"op": "create", "id": "wall", "at": [0, 1.5, -2.5], "components": {
                        "Visual": {"kind": "box", "size": [6, 3, 0.5]},
                        "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [3, 1.5, 0.25]}, "terrain": false}
                    }},
                    {"op": "create", "id": "guard", "at": [0, 0.9, -1.5], "components": {
                        "Visual": {"kind": "capsule", "size": [0.6, 1.8, 0.6]},
                        "Body": {"kind": "kinematic", "shape": {"type": "capsule", "radius": 0.3, "halfHeight": 0.6}, "terrain": false}
                    }},
                    {"op": "create", "id": "player", "at": [0, 0.9, -5.0], "components": {
                        "Visual": {"kind": "capsule", "size": [0.6, 1.8, 0.6]},
                        "Body": {"kind": "kinematic", "shape": {"type": "capsule", "radius": 0.3, "halfHeight": 0.6}, "terrain": false}
                    }},
                    {"op": "script.set", "id": "game", "source": r#"
                        return {
                            step(f) {
                                const obs = f.npc.agents.guard;
                                const saw = obs.visible.length > 0;
                                return {
                                    actors: {
                                        guard: {
                                            actions: [{
                                                type: "moveAndSlide",
                                                value: { displacement: [0, -0.02, -0.3] }
                                            }]
                                        }
                                    },
                                    npc: {
                                        decisions: [{
                                            agent: "guard",
                                            selected: saw ? "chase" : "hold",
                                            reason: saw ? "target visible" : "blocked by cover",
                                            rejected: saw ? ["hold"] : [{name: "chase", reason: "no line of sight"}]
                                        }]
                                    }
                                };
                            }
                        };
                    "#}
                ]
            }),
        )
        .unwrap();
    let rev2 = patched["revision"].as_str().unwrap().to_string();

    let started = svc
        .call(
            "run.start",
            json!({"session": sid, "revision": rev2, "seed": 1, "seat": 0, "requestKey": "r1"}),
        )
        .unwrap();
    let run_id = started["run"].as_str().unwrap().to_string();
    svc.call(
        "run.step",
        json!({"session": sid, "run": run_id, "expectedTick": 0, "ticks": 6, "requestKey": "s1"}),
    )
    .unwrap();

    let why = svc
        .call(
            "play.why",
            json!({"session": sid, "run": run_id, "id": "guard", "target": "player"}),
        )
        .unwrap();
    assert_eq!(why["id"], "guard");
    assert_eq!(why["physics"]["grounded"], true);
    assert_eq!(why["physics"]["support"], "floor");
    assert_eq!(why["physics"]["movement"]["blocked"], true);
    assert_eq!(why["npc"]["latestDecision"]["selected"], "hold");
    assert_eq!(why["targetProbes"][0]["visible"], false);
    assert_eq!(why["targetProbes"][0]["blocker"], "wall");

    let summary_text = why["summary"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        summary_text.contains("wall"),
        "summary should name the blocking wall: {summary_text}"
    );
    assert!(
        summary_text.contains("hold"),
        "summary should mention latest decision 'hold': {summary_text}"
    );

    let live_audit = svc
        .call(
            "scene.audit",
            json!({"session": sid, "run": run_id, "sightlines": [{"name": "g2p", "from": "guard", "to": "player"}]}),
        )
        .unwrap();
    assert_eq!(live_audit["source"], "live");
    assert_eq!(live_audit["checks"]["sightlines"][0]["blocker"], "wall");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn qa_check_catches_disconnected_nav_regions_and_unreachable_spawns() {
    register_plugins();
    let dir = std::env::temp_dir().join(format!(
        "psycho-qa-nav-test-{}-{}",
        std::process::id(),
        world::fingerprint(&"qa-nav-test")
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let proj = dir.join("islands");
    let mut svc = Service::local();
    svc.state = dir.join("state");
    let created = svc
        .call(
            "project.create",
            json!({"path": proj, "template": "blank", "requestKey": "c1"}),
        )
        .unwrap();
    let base = created["revision"].as_str().unwrap().to_string();
    let sid = svc
        .call(
            "session.open",
            json!({"project": proj, "requestKey": "o1"}),
        )
        .unwrap()["session"]
        .as_str()
        .unwrap()
        .to_string();

    svc.call(
        "scene.patch",
        json!({
            "session": sid,
            "base": base,
            "requestKey": "p1",
            "ops": [
                {"op": "terrain.configure", "value": {"form": "void", "water": "dry"}},
                {"op": "create", "id": "island_a", "at": [-5, 0, 0], "components": {
                    "Body": {"kind": "static", "terrain": false, "shape": {"type": "box", "halfExtents": [2.0, 0.25, 2.0]}}
                }},
                {"op": "create", "id": "island_b", "at": [5, 0, 0], "components": {
                    "Body": {"kind": "static", "terrain": false, "shape": {"type": "box", "halfExtents": [2.0, 0.25, 2.0]}}
                }},
                {"op": "create", "id": "walker_ok", "at": [-5, 1.15, 0], "components": {
                    "Driver": {},
                    "Body": {"kind": "kinematic", "terrain": false, "shape": {"type": "capsule", "radius": 0.3, "halfHeight": 0.6}}
                }},
                {"op": "create", "id": "walker_void", "at": [0, 1.15, 0], "components": {
                    "Driver": {},
                    "Body": {"kind": "kinematic", "terrain": false, "shape": {"type": "capsule", "radius": 0.3, "halfHeight": 0.6}}
                }},
                {"op": "game.set", "field": "play.navigation", "value": {
                    "bounds": [-8, -4, 8, 4],
                    "cell": 0.5,
                    "profiles": {"walk": {"terrain": false}}
                }}
            ]
        }),
    )
    .unwrap();

    let report = svc
        .call("qa.check", json!({"session": sid}))
        .unwrap();
    assert_eq!(report["verdict"], "fail", "{report}");
    let issues = report["issues"].as_array().unwrap();
    let has_disconnected = issues.iter().any(|i| i["kind"] == "disconnected_nav_region");
    let has_unreachable = issues
        .iter()
        .any(|i| i["kind"] == "unreachable_spawn" && i["target"] == "entity/walker_void");
    assert!(has_disconnected, "expected disconnected_nav_region: {issues:?}");
    assert!(has_unreachable, "expected unreachable_spawn for walker_void: {issues:?}");

    let _ = std::fs::remove_dir_all(&dir);
}
