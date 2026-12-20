//! Authoring and inspection commands for declarative NPC policies and
//! composable scored-point spatial queries (`npc.policy.*`, `npc.spots`).
use crate::error::{Args, id};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use world::{
    Project, Run,
    npc::{Config, Policy},
};

pub const GUIDE: &str = "Configure shared senses in game.play.npc or attach Policy and Spot components directly to entities for self-contained NPC prefabs. Author named declarative state/utility policies with npc.policy.set {base,id,value:{entry,modes,transitions}} and verify them with npc.policy.inspect. On every decideEvery tick the engine evaluates the policy against frozen Observation + facts, updates f.npc.agents.<id>.policy (SDK c.npc.policy) and automatically emits npc::Trace records. Attach Spot components in local space (inheriting live or static entity world transforms, optional snapToNav) or declare play.npc.spots, then reserve them deterministically with npc.claims/npc.releases or SDK c.claimSpot/c.releaseSpot. Run composable scored-point queries via f.request/c.request/c.scene ({type:'spots',from,criteria}) or inspect offline/live with npc.spots. See docs/npc.md and docs/scene-queries.md.";

pub fn example(op: &str, a: &mut Value) {
    match op {
        "npc.policy.set" => {
            a["id"] = json!("sentry");
            a["value"] = json!({
                "entry": "patrol",
                "modes": {
                    "patrol": {},
                    "chase": {"minTicks": 30, "cooldown": 60},
                    "search": {"timeout": 180}
                },
                "transitions": [
                    {"from": "patrol", "to": "chase", "when": [{"sensor": "hasVisible"}], "reason": "spotted"},
                    {"from": "chase", "to": "search", "when": [{"sensor": "hasVisible", "value": false}]},
                    {"from": "search", "to": "patrol", "onTimeout": true}
                ]
            });
        }
        "npc.policy.remove" | "npc.policy.inspect" => {
            a["id"] = json!("sentry");
        }
        "npc.spots" => {
            a["query"] = json!({
                "type": "spots",
                "actor": "watcher",
                "from": {"kind": "spots", "tags": ["cover"], "unclaimed": true},
                "criteria": [
                    {"kind": "coverFrom", "from": "player", "filter": true, "weight": 2.0},
                    {"kind": "distance", "to": "player", "prefer": 8.0, "weight": 1.0}
                ],
                "limit": 4
            });
        }
        _ => {}
    }
}

fn parse_policy(value: &Value) -> Result<Policy> {
    ensure!(
        value.is_object(),
        "an NPC policy is an object with entry, modes and optional transitions"
    );
    let policy: Policy = serde_json::from_value(value.clone()).context("invalid NPC policy")?;
    policy.validate().map_err(anyhow::Error::msg)?;
    Ok(policy)
}

pub fn edit(p: &mut Project, op: &str, a: &Value) -> Result<Value> {
    let name = id(a.text("id")?)?;
    let play = p
        .game
        .play
        .as_mut()
        .context("set game.play before editing NPC policies")?;
    match op {
        "npc.policy.set" => {
            let policy = parse_policy(&a["value"])?;
            let declared_facts: BTreeSet<&str> = play
                .npc
                .as_ref()
                .map(|c| c.facts.keys().map(String::as_str).collect())
                .unwrap_or_default();
            let summary = describe(name, &policy, &declared_facts, &[]);
            let cfg = play.npc.get_or_insert_with(Config::default);
            let previous = cfg.policies.insert(name.to_string(), policy);
            Ok(json!({
                "op": op,
                "id": name,
                "policies": cfg.policies.len(),
                "policy": summary,
                "previous": previous.as_ref().map(world::fingerprint)
            }))
        }
        "npc.policy.remove" => {
            let cfg = play
                .npc
                .as_mut()
                .context("play.npc has no policies to remove")?;
            let previous = cfg
                .policies
                .remove(name)
                .with_context(|| format!("missing NPC policy {name}"))?;
            let count = cfg.policies.len();
            Ok(json!({
                "op": op,
                "id": name,
                "policies": count,
                "previous": world::fingerprint(&previous)
            }))
        }
        _ => bail!("unknown NPC edit {op}"),
    }
}

fn describe(
    name: &str,
    policy: &Policy,
    declared_facts: &BTreeSet<&str>,
    bound_agents: &[String],
) -> Value {
    let modes: Vec<Value> = policy
        .modes
        .iter()
        .map(|(key, mode)| {
            let leaving: Vec<&str> = policy
                .transitions
                .iter()
                .filter(|t| t.from == *key || (t.from == "*" && t.to != *key))
                .map(|t| t.to.as_str())
                .collect();
            json!({
                "mode": key,
                "entry": *key == policy.entry,
                "minTicks": mode.min_ticks,
                "timeout": mode.timeout,
                "cooldown": mode.cooldown,
                "priority": mode.priority,
                "interrupt": mode.interrupt,
                "interruptible": mode.interruptible,
                "scoreTerms": mode.score.len(),
                "baseScore": mode.base_score,
                "stayBonus": mode.stay_bonus,
                "to": leaving
            })
        })
        .collect();
    let facts: Vec<String> = policy.referenced_facts().into_iter().collect();
    let missing_facts: Vec<&str> = facts
        .iter()
        .filter(|k| !declared_facts.contains(k.as_str()))
        .map(String::as_str)
        .collect();
    json!({
        "id": name,
        "entry": policy.entry,
        "modes": modes,
        "transitions": policy.transitions.len(),
        "facts": facts,
        "missingFacts": missing_facts,
        "compatible": missing_facts.is_empty(),
        "boundAgents": bound_agents,
        "digest": world::fingerprint(policy)
    })
}

/// Inspect stored `play.npc.policies` (and entity inline `Policy` components)
/// or validate an inline `value` without modifying the project.
pub fn policy_inspect(p: &Project, rev: &str, a: &Value) -> Result<Value> {
    let cfg = p.game.play.as_ref().and_then(|v| v.npc.as_ref());
    let declared_facts: BTreeSet<&str> = cfg
        .map(|c| c.facts.keys().map(String::as_str).collect())
        .unwrap_or_default();
    let mut bindings: BTreeMap<String, Vec<String>> = BTreeMap::new();
    if let Some(c) = cfg {
        for (agent_id, agent) in &c.agents {
            if let Some(pol) = &agent.policy {
                bindings.entry(pol.clone()).or_default().push(agent_id.clone());
            }
        }
    }
    for e in &p.scene.entities {
        if let Some(pol) = e.components.policy.as_ref().and_then(|b| b.policy.as_ref()) {
            let list = bindings.entry(pol.clone()).or_default();
            if !list.contains(&e.id) {
                list.push(e.id.clone());
            }
        }
    }
    for list in bindings.values_mut() {
        list.sort();
    }

    let named = a.opt("id");
    let mut rows = vec![];
    if let Some(value) = a.get("value") {
        let policy = parse_policy(value)?;
        let key = named.unwrap_or("preview");
        rows.push(describe(key, &policy, &declared_facts, &[]));
    } else {
        let stored = cfg.map(|c| &c.policies);
        if let Some(key) = named {
            ensure!(
                stored.is_some_and(|m| m.contains_key(key)),
                "unknown NPC policy {key}"
            );
        }
        for (key, policy) in stored.into_iter().flatten() {
            if named.is_none_or(|want| want == key) {
                policy.validate().map_err(anyhow::Error::msg)?;
                let agents = bindings.get(key).map_or(&[][..], Vec::as_slice);
                rows.push(describe(key, policy, &declared_facts, agents));
            }
        }
        if named.is_none() {
            for e in &p.scene.entities {
                if let Some(inline) = e.components.policy.as_ref().and_then(|b| b.inline.as_ref()) {
                    inline.validate().map_err(anyhow::Error::msg)?;
                    let label = format!("entity:{}", e.id);
                    rows.push(describe(&label, inline, &declared_facts, std::slice::from_ref(&e.id)));
                }
            }
        }
    }
    let verdict = if rows.iter().any(|r| r["compatible"] == false) {
        "missing_facts"
    } else {
        "ok"
    };
    Ok(json!({
        "revision": rev,
        "policies": rows,
        "verdict": verdict,
        "preview": a.get("value").is_some()
    }))
}

/// Evaluate a scored-point `spots` query offline against an authored revision or
/// live against a committed simulation run without advancing it.
pub fn spots(p: &Project, rev: &str, a: &Value, run: Option<Run>) -> Result<Value> {
    let query = a.get("query").context("npc.spots requires a query object")?;
    ensure!(query.is_object(), "npc.spots query must be an object");
    if let Some(run) = run {
        ensure!(
            a.opt("level").is_none(),
            "level selection applies only to offline npc.spots; live runs query the loaded level"
        );
        let game = run
            .state
            .play
            .as_ref()
            .context("npc.spots live mode requires a scripted run")?;
        let stage = run
            .nav
            .stage
            .as_deref()
            .context("missing scripted stage in run")?;
        let mut out = game
            .evaluate_spots(stage, query)
            .map_err(anyhow::Error::msg)?;
        out["revision"] = json!(rev);
        out["tick"] = json!(run.state.tick);
        out["run"] = a["run"].clone();
        out["source"] = json!("live");
        Ok(out)
    } else {
        let scoped = crate::levels::scope(p, a)?;
        let mut out = world::npc::spots::evaluate_project(&scoped, query)
            .map_err(anyhow::Error::msg)?;
        out["revision"] = json!(rev);
        out["tick"] = json!(0);
        out["level"] = json!(scoped.game.scene);
        out["source"] = json!("authored");
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{mcp::Bridge, service::Service, transport::Client};

    fn project_with_play() -> Project {
        let mut p = world::fixtures::example();
        p.game.armies.clear();
        p.kits.clear();
        p.game.requirements.clear();
        p.game.play = Some(world::Play::default());
        p
    }

    #[test]
    fn policies_are_set_inspected_and_removed() {
        let mut p = project_with_play();
        let mut req = json!({});
        example("npc.policy.set", &mut req);
        let res = edit(&mut p, "npc.policy.set", &req).unwrap();
        assert_eq!(res["policies"], 1);
        assert_eq!(res["previous"], Value::Null);
        assert_eq!(res["policy"]["entry"], "patrol");
        p.game.play.as_ref().unwrap().validate().unwrap();

        let report = policy_inspect(&p, "r1", &json!({"id": "sentry"})).unwrap();
        assert_eq!(report["verdict"], "ok");
        assert_eq!(report["policies"][0]["transitions"], 3);

        // Inline preview detects missing facts in play.npc.facts.
        let preview = policy_inspect(
            &p,
            "r1",
            &json!({
                "value": {
                    "entry": "idle",
                    "modes": {"idle": {}, "flee": {}},
                    "transitions": [{"from": "idle", "to": "flee", "when": [{"fact": "panic"}]}]
                }
            }),
        )
        .unwrap();
        assert_eq!(preview["preview"], true);
        assert_eq!(preview["verdict"], "missing_facts");
        assert_eq!(preview["policies"][0]["missingFacts"], json!(["panic"]));

        // Invalid replacement leaves stored policy intact.
        let mut bad = req.clone();
        bad["value"]["entry"] = json!("nonexistent");
        assert!(edit(&mut p, "npc.policy.set", &bad).is_err());
        assert_eq!(
            p.game.play.as_ref().unwrap().npc.as_ref().unwrap().policies["sentry"].entry,
            "patrol"
        );

        let removed = edit(&mut p, "npc.policy.remove", &json!({"id": "sentry"})).unwrap();
        assert_eq!(removed["policies"], 0);
        assert!(edit(&mut p, "npc.policy.remove", &json!({"id": "sentry"})).is_err());
    }

    #[test]
    fn cli_service_and_mcp_author_inspect_policy_and_query_spots_offline_and_live() {
        let dir = std::env::temp_dir().join(format!(
            "psycho-npc-test-{}-{}",
            std::process::id(),
            world::fingerprint(&"npc-engine-test")
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let proj_dir = dir.join("arena");
        let svc = Service {
            state: dir.join("state"),
            ..Service::local()
        };
        let created = svc
            .call(
                "project.create",
                json!({"path": proj_dir, "template": "blank", "requestKey": "c1"}),
            )
            .unwrap();
        let mut rev = created["revision"].as_str().unwrap().to_string();
        let sid = svc
            .call(
                "session.open",
                json!({"project": proj_dir, "requestKey": "o1"}),
            )
            .unwrap()["session"]
            .as_str()
            .unwrap()
            .to_string();

        // 1. Author NPC config, Policy component, Spot components, and policy via scene.patch + npc.policy.set!
        let patched = svc
            .call(
                "scene.patch",
                json!({
                    "session": sid,
                    "base": rev,
                    "requestKey": "p1",
                    "ops": [
                        {"op": "game.set", "field": "play", "value": {
                            "navigation": {"bounds": [-8, -8, 8, 8], "cell": 0.5},
                            "npc": {
                                "profiles": {"sentry": {"range": 15, "fov": 120}},
                                "agents": {},
                                "facts": {"alert": {"type": "boolean"}},
                                "ambient": 0.1,
                                "lights": {"lamp": {"origin": [4, 2, 0], "radius": 4, "intensity": 4, "shadows": false}}
                            }
                        }},
                        {"op": "npc.policy.set", "id": "guard_ai", "value": {
                            "entry": "patrol",
                            "modes": {"patrol": {}, "engage": {"minTicks": 2}},
                            "transitions": [
                                {"from": "patrol", "to": "engage", "when": [{"sensor": "hasVisible"}], "reason": "spotted"}
                            ]
                        }},
                        {"op": "create", "id": "watcher", "at": [-2, 0.9, 0], "components": {
                            "Driver": {},
                            "Body": {"kind": "kinematic", "shape": {"type": "capsule", "radius": 0.3, "halfHeight": 0.6}},
                            "Policy": {"policy": "guard_ai", "profile": "sentry", "targets": ["enemy"], "team": "blue"}
                        }},
                        {"op": "create", "id": "enemy", "at": [0, 0.9, -4], "components": {
                            "Driver": {},
                            "Body": {"kind": "kinematic", "shape": {"type": "capsule", "radius": 0.3, "halfHeight": 0.6}}
                        }},
                        {"op": "create", "id": "wall", "at": [-3, 1.5, -2], "components": {
                            "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [1.5, 1.5, 0.3]}}
                        }},
                        {"op": "create", "id": "bunker", "at": [-3, 0, 0], "components": {}},
                        {"op": "create", "id": "cover_dark", "parent": "bunker", "at": [0, 0, 1], "components": {
                            "Spot": {"tags": ["cover"], "snapToNav": true}
                        }},
                        {"op": "create", "id": "cover_lit", "at": [4, 0, 0], "components": {
                            "Spot": {"tags": ["cover"], "snapToNav": true}
                        }},
                        {"op": "script.set", "id": "game", "source": r#"
                            return { step(f) {
                                const npc = f.tick === 1 ? { claims: [{agent: "watcher", spot: "cover_dark"}] } : {}
                                return { npc, state: { mode: f.npc.agents.watcher.policy.mode } }
                            }}
                        "#}
                    ]
                }),
            )
            .unwrap();
        rev = patched["revision"].as_str().unwrap().to_string();

        // Validate project & schema discovery
        let valid = svc.call("project.validate", json!({"session": sid})).unwrap();
        assert_eq!(valid["verdict"], "pass", "{valid}");
        assert!(svc.call("schema.describe", json!({"name": "Policy"})).is_ok());
        assert!(svc.call("schema.describe", json!({"name": "Spot"})).is_ok());
        let types = svc.call("sdk.types", json!({})) .unwrap()["declarations"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(types.contains("claimSpot"));
        assert!(types.contains("releaseSpot"));
        assert!(types.contains("SpotsQuery"));

        // 2. Inspect policy & query spots offline!
        let pol = svc
            .call("npc.policy.inspect", json!({"session": sid, "id": "guard_ai"}))
            .unwrap();
        assert_eq!(pol["verdict"], "ok");
        assert_eq!(pol["policies"][0]["boundAgents"], json!(["watcher"]));

        let query = json!({
            "type": "spots",
            "actor": "watcher",
            "from": {"kind": "spots", "tags": ["cover"], "unclaimed": true},
            "criteria": [
                {"kind": "reachable", "filter": true},
                {"kind": "coverFrom", "from": "enemy", "weight": 2.0},
                {"kind": "exposure", "max": 4.0, "weight": 1.0}
            ]
        });
        let offline = svc
            .call("npc.spots", json!({"session": sid, "query": query}))
            .unwrap();
        assert_eq!(offline["source"], "authored");
        assert_eq!(offline["candidates"][0]["id"], "cover_dark");

        // 3. Start run, step 1 tick (watcher spots enemy -> mode=engage, claims cover_dark), inspect live!
        let run_id = svc
            .call(
                "run.start",
                json!({"session": sid, "revision": rev, "seat": 0, "requestKey": "r1"}),
            )
            .unwrap()["run"]
            .as_str()
            .unwrap()
            .to_string();
        svc.call(
            "run.step",
            json!({"session": sid, "run": run_id, "expectedTick": 0, "ticks": 1, "requestKey": "s1"}),
        )
        .unwrap();
        let actor_npc = &svc
            .call(
                "play.actors",
                json!({"session": sid, "run": run_id, "id": "watcher", "fields": ["npc"]}),
            )
            .unwrap()["rows"][0]["npc"];
        assert_eq!(actor_npc["policy"]["mode"], "engage");
        assert_eq!(actor_npc["traces"][0]["selected"], "engage");
        assert_eq!(actor_npc["traces"][0]["reason"], "spotted");
        assert_eq!(actor_npc["claims"][0]["spot"], "cover_dark");

        // Live npc.spots with unclaimed:true + includeOwned:false now excludes cover_dark!
        let mut live_q = query.clone();
        live_q["from"]["includeOwned"] = json!(false);
        let live = svc
            .call("npc.spots", json!({"session": sid, "run": run_id, "query": live_q}))
            .unwrap();
        assert_eq!(live["source"], "live");
        assert_eq!(live["tick"], 1);
        assert_eq!(live["returned"], 1);
        assert_eq!(live["candidates"][0]["id"], "cover_lit");

        // 4. Verify MCP toolset exposes `npc` domain tools (`npc_policy_set`, `npc_policy_inspect`, `npc_policy_remove`, `npc_spots`)!
        let listed = svc.call("toolset.list", json!({"session": sid})).unwrap();
        assert!(
            listed["domains"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["domain"] == "npc" && d["count"] == 4)
        );
        let bridge = Bridge::new(
            Client {
                service: svc.clone(),
                socket: None,
            },
            vec!["npc".into()],
            true,
            Some(&sid),
        );
        let tools = bridge.list();
        let tool_names: Vec<&str> = tools
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        for expected in ["npc_policy_set", "npc_policy_remove", "npc_policy_inspect", "npc_spots"] {
            assert!(tool_names.contains(&expected), "missing MCP tool {expected} in {tool_names:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
