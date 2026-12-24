//! Authoring and inspection commands for declarative NPC policies and
//! composable scored-point spatial queries (`npc.policy.*`, `npc.spots`).

use crate::NpcPlugin;
use crate::runtime::policy::{Policy, PolicyBinding};
use anyhow::{Context, Result, bail, ensure};
use engine::error::{Args, id};
use engine::levels::scope;
use engine::plugin::{AuthorCtx, AuthorPlugin, CommandDef, CommandRegistry};
use engine::store;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use world::plugin::PluginId;
use world::{Project, Run, npc::Config};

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
            let encoded = serde_json::to_value(&policy).context("serialize NPC policy")?;
            let cfg = play.npc.get_or_insert_with(Config::default);
            let previous = cfg.policies.insert(name.to_string(), encoded);
            let previous_digest = previous.as_ref().map(|v| {
                serde_json::from_value::<Policy>(v.clone())
                    .map(|p| world::fingerprint(&p))
                    .unwrap_or_else(|_| world::fingerprint(v))
            });
            Ok(json!({
                "op": op,
                "id": name,
                "policies": cfg.policies.len(),
                "policy": summary,
                "previous": previous_digest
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
            let previous_digest = serde_json::from_value::<Policy>(previous.clone())
                .map(|p| world::fingerprint(&p))
                .unwrap_or_else(|_| world::fingerprint(&previous));
            let count = cfg.policies.len();
            Ok(json!({
                "op": op,
                "id": name,
                "policies": count,
                "previous": previous_digest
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
                bindings
                    .entry(pol.clone())
                    .or_default()
                    .push(agent_id.clone());
            }
        }
    }
    for e in &p.scene.entities {
        if let Some(raw) = &e.components.policy {
            let binding: PolicyBinding = serde_json::from_value(raw.0.clone())
                .with_context(|| format!("invalid Policy component on {}", e.id))?;
            if let Some(pol) = binding.policy {
                let list = bindings.entry(pol).or_default();
                if !list.contains(&e.id) {
                    list.push(e.id.clone());
                }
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
        for (key, raw_policy) in stored.into_iter().flatten() {
            if named.is_none_or(|want| want == key) {
                let policy: Policy = serde_json::from_value(raw_policy.clone())
                    .with_context(|| format!("invalid NPC policy {key}"))?;
                policy.validate().map_err(anyhow::Error::msg)?;
                let agents = bindings.get(key).map_or(&[][..], Vec::as_slice);
                rows.push(describe(key, &policy, &declared_facts, agents));
            }
        }
        if named.is_none() {
            for e in &p.scene.entities {
                if let Some(raw) = &e.components.policy {
                    let binding: PolicyBinding = serde_json::from_value(raw.0.clone())
                        .with_context(|| format!("invalid Policy component on {}", e.id))?;
                    if let Some(inline) = binding.inline {
                        inline.validate().map_err(anyhow::Error::msg)?;
                        let label = format!("entity:{}", e.id);
                        rows.push(describe(
                            &label,
                            &inline,
                            &declared_facts,
                            std::slice::from_ref(&e.id),
                        ));
                    }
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

/// Alias for [`policy_inspect`] for uniform plugin authoring entry points.
pub fn inspect(p: &Project, rev: &str, a: &Value) -> Result<Value> {
    policy_inspect(p, rev, a)
}

/// Evaluate a scored-point `spots` query offline against an authored revision or
/// live against a committed simulation run without advancing it.
pub fn spots(p: &Project, rev: &str, a: &Value, run: Option<Run>) -> Result<Value> {
    let query = a
        .get("query")
        .context("npc.spots requires a query object")?;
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
        let scoped = scope(p, a)?;
        let mut out = crate::runtime::spots::evaluate_project(&scoped, query)
            .map_err(anyhow::Error::msg)?;
        out["revision"] = json!(rev);
        out["tick"] = json!(0);
        out["level"] = json!(scoped.game.scene);
        out["source"] = json!("authored");
        Ok(out)
    }
}

/// Construct all 4 `npc.*` [`CommandDef`] rows matching `crates/engine/src/registry.rs` verbatim.
pub fn command_defs() -> Vec<CommandDef> {
    vec![
        CommandDef {
            name: "npc.policy.set",
            domain: "npc",
            grant: "stage",
            effect: "edit",
            signature: "base id value:object",
            result: "revision details:object",
            summary: "Create or replace a named play.npc.policies entry: a declarative state/utility policy with entry, modes (minTicks, timeout, cooldown, priority, interrupt, interruptible, utility score terms) and ordered transitions (from, to, when, onTimeout, interrupt). Evaluated deterministically on decideEvery ticks with automatic npc::Trace emission. See docs/npc.md.",
            handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
                ctx.edit("npc.policy.set", args, |p| edit(p, "npc.policy.set", args))
            }),
        },
        CommandDef {
            name: "npc.policy.remove",
            domain: "npc",
            grant: "stage",
            effect: "edit",
            signature: "base id",
            result: "revision details:object",
            summary: "Remove one named NPC policy from play.npc.policies.",
            handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
                ctx.edit("npc.policy.remove", args, |p| {
                    edit(p, "npc.policy.remove", args)
                })
            }),
        },
        CommandDef {
            name: "npc.policy.inspect",
            domain: "npc",
            grant: "read",
            effect: "read",
            signature: "revision? id? value?:object",
            result: "revision policies:array verdict",
            summary: "Inspect stored play.npc.policies and entity inline Policy components, or validate an inline value without storing it. Reports modes, transitions, bound agents and any undeclared fact keys.",
            handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
                let (rev, p) = ctx.read_project(args.opt("revision"))?;
                inspect(&p, &rev, args)
            }),
        },
        CommandDef {
            name: "npc.spots",
            domain: "npc",
            grant: "read",
            effect: "read",
            signature: "revision? run? level? query:object",
            result: "revision tick:integer type candidates:array evaluated:integer passed:integer returned:integer",
            summary: "Run a deterministic scored spatial query (type: spots) against an authored revision or a committed simulation run. Supports navRing, navGrid, spots and actors generators with reachable, pathCost, coverFrom, lineOfSight, exposure, distance, facing/dot and spacing criteria. See docs/npc.md and docs/scene-queries.md.",
            handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
                if args.opt("run").is_some() {
                    let (rev, run) = ctx.inspect_run(args.text("run")?)?;
                    ensure!(
                        args.opt("revision").is_none_or(|r| r == rev),
                        "requested revision does not match run"
                    );
                    let db = ctx.db()?;
                    let p = store::read(&db.sql, &rev)?;
                    spots(&p, &rev, args, Some(run))
                } else {
                    let (rev, p) = ctx.read_project(args.opt("revision"))?;
                    spots(&p, &rev, args, None)
                }
            }),
        },
    ]
}

/// Register all 4 `npc.*` commands into `reg`.
pub fn register_npc_commands(reg: &mut CommandRegistry) -> Result<()> {
    for def in command_defs() {
        reg.register(def)?;
    }
    Ok(())
}

impl AuthorPlugin for NpcPlugin {
    fn id(&self) -> PluginId {
        crate::sim::PLUGIN_ID
    }

    fn register_commands(&self, reg: &mut CommandRegistry) -> Result<()> {
        register_npc_commands(reg)?;
        reg.in_patch(&["npc.policy.set", "npc.policy.remove"])
    }

    fn patch_op_value(
        &self,
        op: &str,
        step: &Value,
        project: &mut Project,
    ) -> Option<Result<Value>> {
        match op {
            "npc.policy.set" | "npc.policy.remove" => Some(edit(project, op, step)),
            _ => None,
        }
    }

    fn enrich_example(&self, name: &str, example_val: &mut Value) {
        if name.starts_with("npc.") {
            example(name, example_val);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::plugin::AuthorPluginRegistry;
    use engine::{mcp::Bridge, service::Service, transport::Client};

    fn project_with_play() -> Project {
        let mut p = world::fixtures::example();
        p.kits.clear();
        p.game.requirements.clear();
        p.game.play = Some(world::Play::default());
        p
    }

    fn has_static_npc_commands() -> bool {
        engine::registry::COMMANDS
            .iter()
            .any(|c| c.name.starts_with("npc."))
    }

    fn ensure_npc_commands_available() {
        if !has_static_npc_commands() {
            crate::register_author();
        }
    }

    #[test]
    fn policies_are_set_inspected_and_removed() {
        crate::register_sim();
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
        assert_eq!(
            inspect(&p, "r1", &json!({"id": "sentry"})).unwrap(),
            report
        );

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
            p.game
                .play
                .as_ref()
                .unwrap()
                .npc
                .as_ref()
                .unwrap()
                .policies["sentry"]["entry"],
            "patrol"
        );

        let removed = edit(&mut p, "npc.policy.remove", &json!({"id": "sentry"})).unwrap();
        assert_eq!(removed["policies"], 0);
        assert!(edit(&mut p, "npc.policy.remove", &json!({"id": "sentry"})).is_err());
    }

    #[test]
    fn all_four_commands_metadata_uniqueness_and_registry_parity() {
        let defs = command_defs();
        assert_eq!(defs.len(), 4);

        let names: Vec<&str> = defs.iter().map(|d| d.name).collect();
        assert_eq!(
            names,
            vec![
                "npc.policy.set",
                "npc.policy.remove",
                "npc.policy.inspect",
                "npc.spots",
            ]
        );

        let mut seen_names = BTreeSet::new();
        let mut seen_mcp = BTreeSet::new();
        for def in &defs {
            assert_eq!(def.domain, "npc");
            assert!(
                engine::service::GRANTS.contains(&def.grant),
                "invalid grant {} on {}",
                def.grant,
                def.name
            );
            assert!(!def.effect.is_empty());
            assert!(!def.summary.trim().is_empty());
            assert!(seen_names.insert(def.name), "duplicate command {}", def.name);
            let mcp = def.name.replace('.', "_");
            assert!(seen_mcp.insert(mcp.clone()), "duplicate MCP tool {mcp}");
        }

        if has_static_npc_commands() {
            // Pre-wiring: every plugin CommandDef matches the static engine registry row verbatim!
            let static_npc: Vec<_> = engine::registry::COMMANDS
                .iter()
                .filter(|c| c.name.starts_with("npc."))
                .collect();
            assert_eq!(static_npc.len(), 4);
            for def in &defs {
                let builtin = static_npc
                    .iter()
                    .find(|c| c.name == def.name)
                    .unwrap_or_else(|| panic!("missing static row for {}", def.name));
                assert_eq!(def.domain, builtin.domain());
                assert_eq!(def.grant, builtin.grant);
                assert_eq!(def.effect, builtin.effect);
                assert_eq!(def.signature, builtin.signature);
                assert_eq!(def.result, builtin.result);
                assert_eq!(def.summary, builtin.summary);
            }
            // Registration rejects built-in collision while static rows still exist.
            let mut reg = CommandRegistry::new();
            let err = NpcPlugin.register_commands(&mut reg).unwrap_err();
            assert!(
                err.to_string().contains("collides with built-in command"),
                "unexpected error: {err:#}"
            );
        } else {
            // Post-wiring: NpcPlugin registers cleanly into AuthorPluginRegistry.
            let mut reg = AuthorPluginRegistry::new();
            reg.register(NpcPlugin).unwrap();
            assert!(reg.contains("npc"));
            assert_eq!(reg.commands().len(), 4);
            assert_eq!(reg.commands().domains(), vec!["npc"]);
            for def in &defs {
                let stored = reg.command(def.name).expect("registered command");
                assert_eq!(stored.grant, def.grant);
                assert_eq!(stored.effect, def.effect);
                assert_eq!(stored.signature, def.signature);
                assert_eq!(stored.result, def.result);
                assert_eq!(stored.summary, def.summary);
            }
        }
    }

    #[test]
    fn patch_op_value_and_example_enrichment_match_contract() {
        let mut p = project_with_play();

        // enrich_example populates all 4 npc.* commands and leaves non-npc untouched.
        let mut set_ex = json!({});
        NpcPlugin.enrich_example("npc.policy.set", &mut set_ex);
        assert_eq!(set_ex["id"], "sentry");
        assert_eq!(set_ex["value"]["entry"], "patrol");

        let mut rm_ex = json!({});
        NpcPlugin.enrich_example("npc.policy.remove", &mut rm_ex);
        assert_eq!(rm_ex["id"], "sentry");

        let mut insp_ex = json!({});
        NpcPlugin.enrich_example("npc.policy.inspect", &mut insp_ex);
        assert_eq!(insp_ex["id"], "sentry");

        let mut spots_ex = json!({});
        NpcPlugin.enrich_example("npc.spots", &mut spots_ex);
        assert_eq!(spots_ex["query"]["type"], "spots");
        assert_eq!(spots_ex["query"]["actor"], "watcher");

        let mut unrelated = json!({"keep": true});
        NpcPlugin.enrich_example("scene.query", &mut unrelated);
        assert_eq!(unrelated, json!({"keep": true}));

        // patch_op_value handles npc.policy.set & npc.policy.remove and returns None for others.
        assert!(
            NpcPlugin
                .patch_op_value("scene.query", &json!({}), &mut p)
                .is_none()
        );
        let set_res = NpcPlugin
            .patch_op_value("npc.policy.set", &set_ex, &mut p)
            .expect("owned op")
            .unwrap();
        assert_eq!(set_res["op"], "npc.policy.set");
        assert_eq!(set_res["id"], "sentry");
        assert_eq!(set_res["policies"], 1);

        let rm_res = NpcPlugin
            .patch_op_value("npc.policy.remove", &rm_ex, &mut p)
            .expect("owned op")
            .unwrap();
        assert_eq!(rm_res["op"], "npc.policy.remove");
        assert_eq!(rm_res["id"], "sentry");
        assert_eq!(rm_res["policies"], 0);
    }

    #[test]
    fn direct_command_handlers_cover_policy_crud_and_offline_live_spots() {
        crate::register_sim();
        pe_navigation::register_sim();
        let dir = std::env::temp_dir().join(format!(
            "pe-npc-handlers-test-{}-{}",
            std::process::id(),
            world::fingerprint(&"pe-npc-direct-handlers")
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let proj_dir = dir.join("arena");
        let mut svc = Service::local();
        svc.state = dir.join("state");
        let created = svc
            .call(
                "project.create",
                json!({"path": proj_dir, "template": "blank", "requestKey": "h-c1"}),
            )
            .unwrap();
        let rev0 = created["revision"].as_str().unwrap().to_string();
        let sid = svc
            .call(
                "session.open",
                json!({"project": proj_dir, "requestKey": "h-o1"}),
            )
            .unwrap()["session"]
            .as_str()
            .unwrap()
            .to_string();

        // Author base scene + NPC config + spots + script.
        let patched = svc
            .call(
                "scene.patch",
                json!({
                    "session": sid,
                    "base": rev0,
                    "requestKey": "h-p1",
                    "ops": [
                        {"op": "game.set", "field": "play", "value": {
                            "navigation": {"bounds": [-8, -8, 8, 8], "cell": 0.5},
                            "npc": {
                                "profiles": {"sentry": {"range": 15, "fov": 120}},
                                "agents": {},
                                "ambient": 0.1,
                                "lights": {"lamp": {"origin": [4, 2, 0], "radius": 4, "intensity": 4, "shadows": false}}
                            }
                        }},
                        {"op": "create", "id": "watcher", "at": [-2, 0.9, 0], "components": {
                            "Driver": {},
                            "Body": {"kind": "kinematic", "shape": {"type": "capsule", "radius": 0.3, "halfHeight": 0.6}}
                        }},
                        {"op": "create", "id": "enemy", "at": [0, 0.9, -4], "components": {
                            "Driver": {},
                            "Body": {"kind": "kinematic", "shape": {"type": "capsule", "radius": 0.3, "halfHeight": 0.6}}
                        }},
                        {"op": "create", "id": "wall", "at": [-3, 1.5, -2], "components": {
                            "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [1.5, 1.5, 0.3]}}
                        }},
                        {"op": "create", "id": "cover_dark", "at": [-3, 0, 1], "components": {
                            "Spot": {"tags": ["cover"], "snapToNav": true}
                        }},
                        {"op": "create", "id": "cover_lit", "at": [4, 0, 0], "components": {
                            "Spot": {"tags": ["cover"], "snapToNav": true}
                        }},
                        {"op": "script.set", "id": "game", "source": r#"
                            return { step(f) {
                                const npc = f.tick === 1 ? { claims: [{agent: "watcher", spot: "cover_dark"}] } : {}
                                return { npc }
                            }}
                        "#}
                    ]
                }),
            )
            .unwrap();
        let rev1 = patched["revision"].as_str().unwrap().to_string();

        let defs: BTreeMap<&str, CommandDef> =
            command_defs().into_iter().map(|d| (d.name, d)).collect();

        // 1. Direct npc.policy.set handler via AuthorCtx.
        let rev2 = {
            let (db, s) = svc.connect(&sid).unwrap();
            let ctx = AuthorCtx::new(&svc, Some((&db, &s)));
            let mut set_args = json!({"base": rev1, "requestKey": "h-set1"});
            example("npc.policy.set", &mut set_args);
            let out = (defs["npc.policy.set"].handler)(&ctx, &set_args).unwrap();
            assert_eq!(out["details"]["id"], "sentry");
            assert_eq!(out["details"]["policies"], 1);
            out["revision"].as_str().unwrap().to_string()
        };

        // 2. Direct npc.policy.inspect handler via AuthorCtx.
        {
            let (db, s) = svc.connect(&sid).unwrap();
            let ctx = AuthorCtx::new(&svc, Some((&db, &s)));
            let out = (defs["npc.policy.inspect"].handler)(&ctx, &json!({"id": "sentry"})).unwrap();
            assert_eq!(out["revision"], rev2);
            assert_eq!(out["verdict"], "ok");
            assert_eq!(out["policies"][0]["id"], "sentry");
        }

        // 3. Direct npc.spots offline handler via AuthorCtx.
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
        {
            let (db, s) = svc.connect(&sid).unwrap();
            let ctx = AuthorCtx::new(&svc, Some((&db, &s)));
            let offline = (defs["npc.spots"].handler)(&ctx, &json!({"query": query})).unwrap();
            assert_eq!(offline["source"], "authored");
            assert_eq!(offline["revision"], rev2);
            assert_eq!(offline["candidates"][0]["id"], "cover_dark");
        }

        // 4. Direct npc.spots live handler via AuthorCtx + revision mismatch + execute grant checks.
        let run_id = svc
            .call(
                "run.start",
                json!({"session": sid, "revision": rev2, "seat": 0, "requestKey": "h-run1"}),
            )
            .unwrap()["run"]
            .as_str()
            .unwrap()
            .to_string();
        svc.call(
            "run.step",
            json!({"session": sid, "run": run_id, "expectedTick": 0, "ticks": 1, "requestKey": "h-step1"}),
        )
        .unwrap();

        let mut live_q = query.clone();
        live_q["from"]["includeOwned"] = json!(false);
        {
            let (db, mut s) = svc.connect(&sid).unwrap();
            {
                let ctx = AuthorCtx::new(&svc, Some((&db, &s)));
                let live = (defs["npc.spots"].handler)(
                    &ctx,
                    &json!({"run": run_id, "query": live_q}),
                )
                .unwrap();
                assert_eq!(live["source"], "live");
                assert_eq!(live["tick"], 1);
                assert_eq!(live["returned"], 1);
                assert_eq!(live["candidates"][0]["id"], "cover_lit");

                // Mismatched revision must fail with exact error parity.
                let mismatch = (defs["npc.spots"].handler)(
                    &ctx,
                    &json!({"run": run_id, "revision": rev0, "query": live_q}),
                )
                .unwrap_err();
                assert!(
                    mismatch
                        .to_string()
                        .contains("requested revision does not match run"),
                    "unexpected mismatch error: {mismatch:#}"
                );
            }

            // Missing execute grant must be denied for live npc.spots!
            s.grants.retain(|g| g != "execute");
            let ro_ctx = AuthorCtx::new(&svc, Some((&db, &s)));
            assert!(
                (defs["npc.spots"].handler)(&ro_ctx, &json!({"run": run_id, "query": live_q}))
                    .is_err()
            );
        }

        // 5. Direct npc.policy.remove handler via AuthorCtx.
        {
            let (db, s) = svc.connect(&sid).unwrap();
            let ctx = AuthorCtx::new(&svc, Some((&db, &s)));
            let out = (defs["npc.policy.remove"].handler)(
                &ctx,
                &json!({"base": rev2, "id": "sentry", "requestKey": "h-rm1"}),
            )
            .unwrap();
            assert_eq!(out["details"]["policies"], 0);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cli_service_and_mcp_author_inspect_policy_and_query_spots_offline_and_live() {
        crate::register_sim();
        pe_navigation::register_sim();
        ensure_npc_commands_available();

        let dir = std::env::temp_dir().join(format!(
            "psycho-npc-test-{}-{}",
            std::process::id(),
            world::fingerprint(&"pe-npc-engine-test")
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let proj_dir = dir.join("arena");
        let mut svc = Service::local();
        svc.state = dir.join("state");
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
        let types = svc.call("sdk.types", json!({})).unwrap()["declarations"]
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
        for expected in [
            "npc_policy_set",
            "npc_policy_remove",
            "npc_policy_inspect",
            "npc_spots",
        ] {
            assert!(
                tool_names.contains(&expected),
                "missing MCP tool {expected} in {tool_names:?}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
