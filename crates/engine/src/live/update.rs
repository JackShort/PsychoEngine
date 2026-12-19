//! Unified multi-resource live editing. Decomposes a build pair into compatible
//! live swaps (plugins, models, UI, runtime params), rejects incompatible edits
//! before touching the running browser, and rolls back earlier consumers in
//! reverse order if a later step fails.
use super::*;
use std::collections::BTreeSet;
use world::{InputChange, InputReview, ParamSource};

#[derive(Clone, Debug)]
pub(super) enum PlannedStep {
    PluginSwap {
        id: String,
        review: InputReview,
    },
    SceneSwap {
        changed_entities: Vec<String>,
        environment_changed: bool,
        pose_mode: String,
    },
    MaterialSwap {
        changed: Vec<Value>,
    },
    ModelSwap {
        changed: Vec<Value>,
        keep_collider: bool,
    },
    ProgramSwap {
        from_sha: String,
        to_sha: String,
    },
    UiSwap {
        digest: String,
        path: String,
    },
    ParamSwap {
        values: serde_json::Map<String, Value>,
        preview: bool,
    },
}

impl PlannedStep {
    pub(super) fn kind(&self) -> &'static str {
        match self {
            Self::PluginSwap { .. } => "pluginSwap",
            Self::SceneSwap { .. } => "sceneSwap",
            Self::MaterialSwap { .. } => "materialSwap",
            Self::ModelSwap { .. } => "modelSwap",
            Self::ProgramSwap { .. } => "programSwap",
            Self::UiSwap { .. } => "uiSwap",
            Self::ParamSwap { .. } => "paramSwap",
        }
    }
    pub(super) fn summary(&self) -> Value {
        match self {
            Self::PluginSwap { id, review } => json!({
                "kind": "pluginSwap",
                "id": id,
                "module": review.module,
                "from": review.change.expected,
                "to": review.target,
            }),
            Self::SceneSwap {
                changed_entities,
                environment_changed,
                pose_mode,
            } => json!({
                "kind": "sceneSwap",
                "changedEntities": changed_entities,
                "environmentChanged": environment_changed,
                "poseMode": pose_mode,
            }),
            Self::MaterialSwap { changed } => json!({
                "kind": "materialSwap",
                "changed": changed,
            }),
            Self::ModelSwap {
                changed,
                keep_collider,
            } => json!({
                "kind": "modelSwap",
                "changed": changed,
                "keepCollider": keep_collider,
            }),
            Self::ProgramSwap { from_sha, to_sha } => json!({
                "kind": "programSwap",
                "from": from_sha,
                "to": to_sha,
            }),
            Self::UiSwap { digest, path } => json!({
                "kind": "uiSwap",
                "digest": digest,
                "path": path,
            }),
            Self::ParamSwap { values, preview } => json!({
                "kind": "paramSwap",
                "keys": values.keys().collect::<Vec<_>>(),
                "preview": preview,
            }),
        }
    }
}

pub(super) struct UpdatePlan {
    pub from_build: String,
    pub build: String,
    pub from_revision: String,
    pub revision: String,
    pub compatible: bool,
    pub restart_required: bool,
    pub steps: Vec<PlannedStep>,
    pub issues: Vec<Value>,
    pub warnings: Vec<Value>,
    pub reused_files: usize,
    pub reused_bytes: u64,
    pub rebuilt_files: usize,
    pub rebuilt_bytes: u64,
    pub elapsed_ms: u64,
}

impl UpdatePlan {
    pub(super) fn to_json(&self) -> Value {
        json!({
            "fromBuild": self.from_build,
            "build": self.build,
            "fromRevision": self.from_revision,
            "revision": self.revision,
            "compatible": self.compatible,
            "restartRequired": self.restart_required,
            "steps": self.steps.iter().map(PlannedStep::summary).collect::<Vec<_>>(),
            "reused": {"files": self.reused_files, "bytes": self.reused_bytes},
            "rebuilt": {"files": self.rebuilt_files, "bytes": self.rebuilt_bytes},
            "issues": self.issues,
            "warnings": self.warnings,
            "elapsedMs": self.elapsed_ms,
        })
    }
}

fn manifest_diff(old: &Value, next: &Value) -> (usize, u64, usize, u64) {
    let (mut reused_n, mut reused_b, mut rebuilt_n, mut rebuilt_b) = (0usize, 0u64, 0usize, 0u64);
    let old_files = old["files"].as_object();
    let Some(next_files) = next["files"].as_object() else {
        return (0, 0, 0, 0);
    };
    for (name, entry) in next_files {
        let bytes = entry["bytes"].as_u64().unwrap_or(0);
        let same = old_files
            .and_then(|m| m.get(name))
            .is_some_and(|prev| prev["sha256"] == entry["sha256"]);
        if same {
            reused_n += 1;
            reused_b += bytes;
        } else {
            rebuilt_n += 1;
            rebuilt_b += bytes;
        }
    }
    (reused_n, reused_b, rebuilt_n, rebuilt_b)
}

fn host_mut(p: &mut world::Project) -> Option<&mut world::Play> {
    p.game.play.as_mut().or(p.game.passive.as_mut())
}

fn changed_entity_ids(old: &world::Project, next: &world::Project) -> Vec<String> {
    let mut ids = BTreeSet::new();
    for e in old.scene.entities.iter().chain(&next.scene.entities) {
        if old.by_id(&e.id) != next.by_id(&e.id) {
            ids.insert(e.id.clone());
        }
    }
    ids.into_iter().collect()
}

fn scene_swap_compatible(old: &Snapshot, next: &Snapshot) -> std::result::Result<(), String> {
    if old.manifest["renderer"] != next.manifest["renderer"] {
        return Err("Renderer mode changed (spatial vs planar); restart required".into());
    }
    if old.project.game.id != next.project.game.id
        || old.project.game.scene != next.project.game.scene
        || old.project.game.play.is_some() != next.project.game.play.is_some()
        || old.project.game.armies.len() != next.project.game.armies.len()
    {
        return Err("Game identity, scene ID or simulation mode changed; restart required".into());
    }
    if old.project.game.gpu != next.project.game.gpu {
        return Err("Custom GPU pipeline graph changed; restart required".into());
    }
    if old.project.game.package_lock != next.project.game.package_lock {
        return Err("Installed plugin package lock changed; restart required".into());
    }
    Ok(())
}

#[cfg(test)]
pub(super) fn plan_between(
    root: &std::path::Path,
    from_build: &str,
    build: &str,
    old: &Snapshot,
    next: &Snapshot,
    keep_collider: bool,
    params_arg: Option<&Value>,
    preview_params: bool,
) -> Result<UpdatePlan> {
    plan_between_with_pose(
        root,
        from_build,
        build,
        old,
        next,
        keep_collider,
        params_arg,
        preview_params,
        "preserve",
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn plan_between_with_pose(
    root: &std::path::Path,
    from_build: &str,
    build: &str,
    old: &Snapshot,
    next: &Snapshot,
    keep_collider: bool,
    params_arg: Option<&Value>,
    preview_params: bool,
    pose_mode: &str,
) -> Result<UpdatePlan> {
    let started = Instant::now();
    let (reused_files, reused_bytes, rebuilt_files, rebuilt_bytes) =
        manifest_diff(&old.manifest, &next.manifest);
    let mut issues = Vec::new();
    let mut warnings = Vec::new();
    let mut steps = Vec::new();
    let mut restart_required = false;

    if let Err(why) = world::PoseMode::parse(pose_mode) {
        issues.push(json!({
            "domain": "scene",
            "code": "invalid_pose_mode",
            "message": why,
        }));
    }

    // 1. Player Wasm/JS engine runtime seal must match for any in-place live update.
    for filename in ["player_bg.wasm", "player.js", "runtime.mjs"] {
        let a = old.manifest["files"][filename]["sha256"].as_str();
        let b = next.manifest["files"][filename]["sha256"].as_str();
        if a.is_none() || a != b {
            restart_required = true;
            issues.push(json!({
                "domain": "program",
                "code": "program_changed",
                "id": filename,
                "message": format!("Player runtime changed ({filename}); restart required"),
            }));
        }
    }

    // 1b. Gameplay bytecode (`orders.psbc`) changes can hot-swap via ProgramSwap!
    let old_code_sha = old.manifest["files"]["orders.psbc"]["sha256"].as_str();
    let next_code_sha = next.manifest["files"]["orders.psbc"]["sha256"].as_str();
    let mut program_step = None;
    if old_code_sha != next_code_sha {
        match (old_code_sha, next_code_sha) {
            (Some(from_sha), Some(to_sha)) => {
                if old.project.game.id != next.project.game.id
                    || old.project.game.play.is_some() != next.project.game.play.is_some()
                {
                    restart_required = true;
                    issues.push(json!({
                        "domain": "program",
                        "code": "program_changed",
                        "id": "orders.psbc",
                        "message": "Gameplay mode changed alongside orders.psbc; restart required",
                    }));
                } else {
                    program_step = Some(PlannedStep::ProgramSwap {
                        from_sha: from_sha.to_string(),
                        to_sha: to_sha.to_string(),
                    });
                }
            }
            _ => {
                restart_required = true;
                issues.push(json!({
                    "domain": "program",
                    "code": "program_changed",
                    "id": "orders.psbc",
                    "message": "Missing orders.psbc seal; restart required",
                }));
            }
        }
    }

    // 2. Decompose compiled plugin input changes.
    let old_inputs = old
        .project
        .game
        .host()
        .map(|h| &h.plugin_inputs);
    let next_inputs = next
        .project
        .game
        .host()
        .map(|h| &h.plugin_inputs);
    let mut plugin_ids = BTreeSet::new();
    if let Some(m) = old_inputs {
        plugin_ids.extend(m.keys().cloned());
    }
    if let Some(m) = next_inputs {
        plugin_ids.extend(m.keys().cloned());
    }
    for id in plugin_ids {
        let before = old_inputs.and_then(|m| m.get(&id));
        let after = next_inputs.and_then(|m| m.get(&id));
        if before == after {
            continue;
        }
        let (Some(prev), Some(curr)) = (before, after) else {
            restart_required = true;
            issues.push(json!({
                "domain": "plugins",
                "code": "plugin_input_topology",
                "id": id,
                "message": format!("Plugin input {id} was added or removed; restart required"),
            }));
            continue;
        };
        // Isolate this plugin input edit from simultaneous UI or model asset edits.
        let mut isolated_next = old.project.clone();
        if let Some(h) = host_mut(&mut isolated_next) {
            h.plugin_inputs.insert(id.clone(), curr.clone());
        }
        match InputReview::between(
            &old.project,
            &isolated_next,
            &InputChange {
                id: id.clone(),
                expected: prev.digest.clone(),
            },
        ) {
            Ok(review) => steps.push(PlannedStep::PluginSwap { id, review }),
            Err(why) => {
                restart_required = true;
                issues.push(json!({
                    "domain": "plugins",
                    "code": "incompatible_plugin_input",
                    "id": id,
                    "message": why,
                }));
            }
        }
    }

    // 3. Decompose scene / material / model changes (normalizing out UI, scripts, and planned plugin inputs).
    let mut old_models = old.project.clone();
    let mut next_models = next.project.clone();
    next_models.ui = old_models.ui.clone();
    next_models.scripts = old_models.scripts.clone();
    if let (Some(oh), Some(nh)) = (host_mut(&mut old_models), host_mut(&mut next_models)) {
        nh.plugin_inputs = oh.plugin_inputs.clone();
    }
    let model_report =
        crate::model::pipeline::prep::compare_live(root, &old_models, &next_models, keep_collider)?;
    if let Some(w) = model_report["warnings"].as_array() {
        warnings.extend(w.iter().cloned());
    }
    if model_report.flag("compatible") {
        if let Some(changed) = model_report["changed"].as_array()
            && !changed.is_empty()
        {
            let surfaces_only = changed.iter().all(|row| {
                row.opt("id")
                    .and_then(|id| next.project.assets.get(id).or_else(|| old.project.assets.get(id)))
                    .is_some_and(|a| a.format == "surface")
            });
            let same_foundation = old.manifest["files"]["scenery/foundation.mesh"]["sha256"]
                == next.manifest["files"]["scenery/foundation.mesh"]["sha256"];
            if surfaces_only && same_foundation {
                steps.push(PlannedStep::MaterialSwap {
                    changed: changed.clone(),
                });
            } else {
                steps.push(PlannedStep::ModelSwap {
                    changed: changed.clone(),
                    keep_collider,
                });
            }
        }
    } else if old_models != next_models {
        match scene_swap_compatible(old, next) {
            Ok(()) => {
                let changed_entities = changed_entity_ids(&old.project, &next.project);
                let environment_changed =
                    old.project.game.environment != next.project.game.environment;
                steps.push(PlannedStep::SceneSwap {
                    changed_entities,
                    environment_changed,
                    pose_mode: pose_mode.to_string(),
                });
            }
            Err(why) => {
                restart_required = true;
                issues.push(json!({
                    "domain": "scene",
                    "code": "incompatible_scene_swap",
                    "message": why,
                }));
            }
        }
    }

    if let Some(step) = program_step {
        steps.push(step);
    }

    // 4. Decompose portable UI changes.
    let old_ui_sha = old.manifest["files"]["interface.pui"]["sha256"].as_str();
    let next_ui_sha = next.manifest["files"]["interface.pui"]["sha256"].as_str();
    if old.project.ui != next.project.ui || old_ui_sha != next_ui_sha {
        match (
            next.manifest["files"]["interface.pui"]["sha256"].as_str(),
            next.manifest["files"]["interface.pui"]["path"].as_str(),
        ) {
            (Some(digest), Some(rel)) => {
                steps.push(PlannedStep::UiSwap {
                    digest: digest.to_string(),
                    path: rel.to_string(),
                });
            }
            _ => {
                restart_required = true;
                issues.push(json!({
                    "domain": "ui",
                    "code": "ui_removed",
                    "id": "interface.pui",
                    "message": "Target build omits portable interface.pui; restart required",
                }));
            }
        }
    }

    // 5. Validate optional live runtime parameter writes up front.
    if let Some(raw) = params_arg {
        let Some(map) = raw.as_object() else {
            issues.push(json!({
                "domain": "params",
                "code": "invalid_params",
                "message": "params must be a JSON object",
            }));
            return Ok(UpdatePlan {
                from_build: from_build.into(),
                build: build.into(),
                from_revision: old.revision.clone(),
                revision: next.revision.clone(),
                compatible: false,
                restart_required,
                steps,
                issues,
                warnings,
                reused_files,
                rebuilt_files,
                reused_bytes,
                rebuilt_bytes,
                elapsed_ms: started.elapsed().as_millis() as u64,
            });
        };
        if !map.is_empty() {
            let specs = next.project.game.host().map(|h| &h.params);
            let mut validated = serde_json::Map::new();
            for (k, v) in map {
                match specs.and_then(|s| s.get(k)) {
                    None => issues.push(json!({
                        "domain": "params",
                        "code": "unknown_param",
                        "id": k,
                        "message": format!("unknown runtime parameter {k:?}"),
                    })),
                    Some(spec) if !spec.allows(ParamSource::Host) => issues.push(json!({
                        "domain": "params",
                        "code": "writer_denied",
                        "id": k,
                        "message": format!("host writer not allowed for parameter {k:?}"),
                    })),
                    Some(spec) => match spec.parse_value(k, v) {
                        Ok(parsed) => {
                            validated.insert(k.clone(), parsed.to_json());
                        }
                        Err(why) => issues.push(json!({
                            "domain": "params",
                            "code": "invalid_param_value",
                            "id": k,
                            "message": why,
                        })),
                    },
                }
            }
            if !validated.is_empty() && issues.iter().all(|i| i["domain"] != "params") {
                steps.push(PlannedStep::ParamSwap {
                    values: validated,
                    preview: preview_params,
                });
            }
        }
    }

    let compatible = issues.is_empty();
    Ok(UpdatePlan {
        from_build: from_build.into(),
        build: build.into(),
        from_revision: old.revision.clone(),
        revision: next.revision.clone(),
        compatible,
        restart_required,
        steps,
        issues,
        warnings,
        reused_files,
        rebuilt_files,
        reused_bytes,
        rebuilt_bytes,
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}

#[derive(Debug)]
pub(super) struct AppliedStep {
    pub index: usize,
    pub kind: &'static str,
    pub result: Value,
}

#[derive(Debug)]
pub(super) struct RollbackFailure {
    pub failed_index: usize,
    pub failed_kind: &'static str,
    pub error: String,
    pub applied_before_failure: Vec<Value>,
    pub recovery: Vec<Value>,
    pub recovered: bool,
}

/// Apply each planned step in order. If step `k` fails after steps `0..k`
/// succeeded, roll back steps `(0..k).rev()` in reverse order and return a
/// structured recovery report.
pub(super) fn execute_steps<A, R>(
    steps: &[PlannedStep],
    mut apply: A,
    mut rollback: R,
) -> std::result::Result<Vec<AppliedStep>, RollbackFailure>
where
    A: FnMut(usize, &PlannedStep) -> Result<Value>,
    R: FnMut(usize, &PlannedStep, &Value) -> Result<Value>,
{
    let mut done: Vec<(usize, &PlannedStep, Value)> = Vec::new();
    for (idx, step) in steps.iter().enumerate() {
        match apply(idx, step) {
            Ok(result) => done.push((idx, step, result)),
            Err(err) => {
                let mut recovery = Vec::new();
                let mut all_ok = true;
                for (prev_idx, prev_step, prev_res) in done.iter().rev() {
                    match rollback(*prev_idx, prev_step, prev_res) {
                        Ok(rb_res) => recovery.push(json!({
                            "index": prev_idx,
                            "kind": prev_step.kind(),
                            "rolledBack": true,
                            "result": rb_res,
                        })),
                        Err(rb_err) => {
                            all_ok = false;
                            recovery.push(json!({
                                "index": prev_idx,
                                "kind": prev_step.kind(),
                                "rolledBack": false,
                                "error": rb_err.to_string(),
                            }));
                        }
                    }
                }
                let applied_before_failure = done
                    .into_iter()
                    .map(|(i, s, r)| json!({"index": i, "kind": s.kind(), "result": r}))
                    .collect();
                return Err(RollbackFailure {
                    failed_index: idx,
                    failed_kind: step.kind(),
                    error: err.to_string(),
                    applied_before_failure,
                    recovery,
                    recovered: all_ok,
                });
            }
        }
    }
    Ok(done
        .into_iter()
        .map(|(index, step, result)| AppliedStep {
            index,
            kind: step.kind(),
            result,
        })
        .collect())
}

fn step_args(base: &Value, key: String) -> Value {
    let mut out = json!({
        "attachment": base["attachment"],
        "requestKey": key,
    });
    if let Some(t) = base.get("expectedTick") {
        out["expectedTick"] = t.clone();
    }
    out
}

fn ui_payload(snap: &Snapshot, build: &str) -> Result<Value> {
    let asset = &snap.manifest["files"]["interface.pui"];
    let path = project::local(&snap.path, asset.text("path")?)?;
    ensure!(
        pack::sha(&fs::read(&path)?) == asset["sha256"],
        "replacement UI differs from build manifest"
    );
    Ok(json!({"path": path, "digest": asset["sha256"], "sourceBuild": build}))
}

fn plugin_payload(
    id: &str,
    from: &Snapshot,
    from_build: &str,
    to: &Snapshot,
    to_build: &str,
    expected: Option<u32>,
    review: &InputReview,
) -> Result<Value> {
    let source = project::local(&to.path, &format!("app-{to_build}/world.json"))?;
    let digest = to.manifest["files"]["world.json"]["sha256"]
        .as_str()
        .context("missing world seal")?;
    Ok(json!({
        "id": id,
        "fromBuild": from_build,
        "inputBuild": to_build,
        "fromRevision": from.revision,
        "inputRevision": to.revision,
        "expectedTick": expected,
        "review": review,
        "world": source,
        "sha256": digest,
    }))
}

fn program_payload(
    from: &Snapshot,
    from_build: &str,
    to: &Snapshot,
    to_build: &str,
    expected: Option<u32>,
) -> Result<Value> {
    let world_path = project::local(&to.path, &format!("app-{to_build}/world.json"))?;
    let world_sha = to.manifest["files"]["world.json"]["sha256"]
        .as_str()
        .context("missing world seal")?;
    let code_path = project::local(&to.path, &format!("app-{to_build}/orders.psbc"))?;
    let code_sha = to.manifest["files"]["orders.psbc"]["sha256"]
        .as_str()
        .context("missing orders.psbc seal")?;
    Ok(json!({
        "fromBuild": from_build,
        "programBuild": to_build,
        "fromRevision": from.revision,
        "programRevision": to.revision,
        "expectedTick": expected,
        "world": world_path,
        "worldSha256": world_sha,
        "code": code_path,
        "codeSha256": code_sha,
    }))
}

pub(super) fn preflight(db: &Db, a: &Value) -> Result<Value> {
    let from = a.text("fromBuild")?;
    let build = a.text("build")?;
    let old = Snapshot::read(db, from, false)?;
    let next = Snapshot::read(db, build, true)?;
    let pose_mode = a.opt("poseMode").unwrap_or("preserve");
    let plan = plan_between_with_pose(
        &db.root,
        from,
        build,
        &old,
        &next,
        a.flag("keepCollider"),
        a.get("params"),
        a.flag("preview"),
        pose_mode,
    )?;
    Ok(plan.to_json())
}

pub(super) fn apply(db: &Db, s: &Session, a: &Value) -> Result<Value> {
    s.require("execute")?;
    let key = store::request(a)?;
    if let Some(existing) = store::receipt(&db.sql, &s.actor, "runtime.apply", key, a)? {
        return Ok(existing);
    }
    let attachment = a.text("attachment")?;
    let (host, access) = associated(db, s, attachment)?;
    if access != "control" || !host.controls {
        return fault(
            "runtime_read_only",
            "Updating a running development game requires an opted-in control attachment",
            json!({}),
        );
    }
    let from = a.text("fromBuild")?;
    let build = a.text("build")?;
    let old = Snapshot::read(db, from, false)?;
    let next = Snapshot::read(db, build, true)?;
    let keep = a.flag("keepCollider");
    let preview = a.flag("preview");
    let pose_mode = a.opt("poseMode").unwrap_or("preserve");
    let expected = a
        .get("expectedTick")
        .map(|_| a.int("expectedTick", 0))
        .transpose()?;
    let started = Instant::now();
    let plan = plan_between_with_pose(
        &db.root,
        from,
        build,
        &old,
        &next,
        keep,
        a.get("params"),
        preview,
        pose_mode,
    )?;
    if !plan.compatible {
        return fault(
            "incompatible_live_update",
            "The running development game was left unchanged. Inspect issues or restart with the new build",
            plan.to_json(),
        );
    }
    if plan.steps.is_empty() {
        return store::once(&db.sql, &s.actor, "runtime.apply", a, |sql| {
            let mut out = plan.to_json();
            out["instance"] = json!(host.instance);
            out["unchanged"] = json!(true);
            out["applied"] = json!([]);
            out["audit"] = json!(store::event(sql, "runtime.apply", &s.actor, &out)?);
            Ok(out)
        });
    }

    let outcome = execute_steps(
        &plan.steps,
        |idx, step| {
            let step_a = step_args(a, format!("{key}/step-{idx}"));
            match step {
                PlannedStep::PluginSwap { id, review } => {
                    let payload =
                        plugin_payload(id, &old, from, &next, build, expected, review)?;
                    intervene(db, s, "pluginSwap", &step_a, &payload)
                }
                PlannedStep::SceneSwap { pose_mode, .. } => {
                    let payload = json!({
                        "fromBuild": from,
                        "sceneBuild": build,
                        "fromRevision": old.revision,
                        "sceneRevision": next.revision,
                        "expectedTick": expected,
                        "poseMode": pose_mode,
                        "root": next.path,
                        "manifestSha256": next.seal,
                    });
                    intervene(db, s, "sceneSwap", &step_a, &payload)
                }
                PlannedStep::MaterialSwap { .. } => {
                    let payload = json!({
                        "fromBuild": from,
                        "materialBuild": build,
                        "fromRevision": old.revision,
                        "materialRevision": next.revision,
                        "expectedTick": expected,
                        "root": next.path,
                        "manifestSha256": next.seal,
                    });
                    intervene(db, s, "materialSwap", &step_a, &payload)
                }
                PlannedStep::ModelSwap { keep_collider, .. } => {
                    let payload = json!({
                        "fromBuild": from,
                        "modelBuild": build,
                        "modelRevision": next.revision,
                        "expectedTick": expected,
                        "keepCollider": keep_collider,
                        "root": next.path,
                        "manifestSha256": next.seal,
                    });
                    intervene(db, s, "modelSwap", &step_a, &payload)
                }
                PlannedStep::ProgramSwap { .. } => {
                    let payload = program_payload(&old, from, &next, build, expected)?;
                    intervene(db, s, "programSwap", &step_a, &payload)
                }
                PlannedStep::UiSwap { .. } => {
                    let payload = ui_payload(&next, build)?;
                    intervene(db, s, "uiSwap", &step_a, &payload)
                }
                PlannedStep::ParamSwap { values, preview } => {
                    let payload = json!({"values": values, "preview": preview});
                    intervene(db, s, "paramSwap", &step_a, &payload)
                }
            }
        },
        |idx, step, applied_res| {
            let rb_a = step_args(a, format!("{key}/rollback-{idx}"));
            match step {
                PlannedStep::PluginSwap { id, .. } => {
                    let rev_target = old
                        .project
                        .game
                        .host()
                        .and_then(|h| h.plugin_inputs.get(id))
                        .context("missing prior plugin input for rollback")?;
                    let cur_input = next
                        .project
                        .game
                        .host()
                        .and_then(|h| h.plugin_inputs.get(id))
                        .context("missing current plugin input for rollback")?;
                    let mut isolated_old = next.project.clone();
                    if let Some(h) = host_mut(&mut isolated_old) {
                        h.plugin_inputs.insert(id.clone(), rev_target.clone());
                    }
                    let rev_review = InputReview::between(
                        &next.project,
                        &isolated_old,
                        &InputChange {
                            id: id.clone(),
                            expected: cur_input.digest.clone(),
                        },
                    )
                    .map_err(anyhow::Error::msg)?;
                    let payload =
                        plugin_payload(id, &next, build, &old, from, None, &rev_review)?;
                    intervene(db, s, "pluginSwap", &rb_a, &payload)
                }
                PlannedStep::SceneSwap { .. } => {
                    let payload = json!({
                        "fromBuild": build,
                        "sceneBuild": from,
                        "fromRevision": next.revision,
                        "sceneRevision": old.revision,
                        "expectedTick": Value::Null,
                        "poseMode": "preserve",
                        "root": old.path,
                        "manifestSha256": old.seal,
                    });
                    intervene(db, s, "sceneSwap", &rb_a, &payload)
                }
                PlannedStep::MaterialSwap { .. } => {
                    let payload = json!({
                        "fromBuild": build,
                        "materialBuild": from,
                        "fromRevision": next.revision,
                        "materialRevision": old.revision,
                        "expectedTick": Value::Null,
                        "root": old.path,
                        "manifestSha256": old.seal,
                    });
                    intervene(db, s, "materialSwap", &rb_a, &payload)
                }
                PlannedStep::ModelSwap { keep_collider, .. } => {
                    let payload = json!({
                        "fromBuild": build,
                        "modelBuild": from,
                        "modelRevision": old.revision,
                        "expectedTick": Value::Null,
                        "keepCollider": keep_collider,
                        "root": old.path,
                        "manifestSha256": old.seal,
                    });
                    intervene(db, s, "modelSwap", &rb_a, &payload)
                }
                PlannedStep::ProgramSwap { .. } => {
                    let payload = program_payload(&next, build, &old, from, None)?;
                    intervene(db, s, "programSwap", &rb_a, &payload)
                }
                PlannedStep::UiSwap { .. } => {
                    let payload = ui_payload(&old, from)?;
                    intervene(db, s, "uiSwap", &rb_a, &payload)
                }
                PlannedStep::ParamSwap { preview, .. } => {
                    let prior = applied_res
                        .get("rollback")
                        .cloned()
                        .unwrap_or_else(|| json!({}));
                    let clear = applied_res
                        .get("clearPreview")
                        .cloned()
                        .unwrap_or_else(|| json!([]));
                    let payload = json!({"values": prior, "preview": preview, "clearPreview": clear});
                    intervene(db, s, "paramSwap", &rb_a, &payload)
                }
            }
        },
    );

    match outcome {
        Err(fail) => {
            let detail = json!({
                "instance": host.instance,
                "fromBuild": from,
                "build": build,
                "failedIndex": fail.failed_index,
                "failedStep": fail.failed_kind,
                "error": fail.error,
                "appliedBeforeFailure": fail.applied_before_failure,
                "recovery": fail.recovery,
                "recovered": fail.recovered,
                "elapsedMs": started.elapsed().as_millis() as u64,
            });
            store::event(&db.sql, "runtime.apply.rolled_back", &s.actor, &detail)?;
            fault(
                "live_update_rolled_back",
                if fail.recovered {
                    "Live update failed on a later consumer and rolled back all earlier swaps"
                } else {
                    "Live update failed and partial rollback encountered errors; inspect recovery or restart"
                },
                detail,
            )
        }
        Ok(applied) => {
            let applied_json: Vec<Value> = applied
                .iter()
                .map(|item| {
                    json!({
                        "index": item.index,
                        "kind": item.kind,
                        "result": item.result,
                    })
                })
                .collect();
            let rollback_params = applied
                .iter()
                .find(|item| item.kind == "paramSwap")
                .and_then(|item| item.result.get("rollback"))
                .cloned();
            let mut rollback = json!({
                "attachment": attachment,
                "fromBuild": build,
                "build": from,
                "keepCollider": keep,
            });
            if let Some(p) = rollback_params {
                rollback["params"] = p;
                rollback["preview"] = json!(preview);
            }
            let mut out = plan.to_json();
            out["instance"] = json!(host.instance);
            out["unchanged"] = json!(false);
            out["applied"] = json!(applied_json);
            out["rollback"] = rollback;
            out["elapsedMs"] = json!(started.elapsed().as_millis() as u64);
            store::once(&db.sql, &s.actor, "runtime.apply", a, |sql| {
                out["audit"] = json!(store::event(
                    sql,
                    "runtime.apply",
                    &s.actor,
                    &crate::error::small(&out),
                )?);
                Ok(out)
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot_for(p: world::Project, build: &str, rev: &str, ui_sha: &str, prog_sha: &str) -> Snapshot {
        Snapshot {
            path: PathBuf::from("/tmp/unused"),
            seal: format!("seal-{build}"),
            revision: rev.into(),
            project: p,
            manifest: json!({
                "build": build,
                "files": {
                    "player_bg.wasm": {"sha256": prog_sha, "bytes": 1000},
                    "player.js": {"sha256": prog_sha, "bytes": 200},
                    "runtime.mjs": {"sha256": prog_sha, "bytes": 300},
                    "orders.psbc": {"sha256": prog_sha, "bytes": 400},
                    "interface.pui": {"sha256": ui_sha, "path": format!("app-{build}/interface.pui"), "bytes": 500},
                }
            }),
        }
    }

    #[test]
    fn preflight_decomposes_ui_and_params_and_blocks_program_changes() {
        let mut p1 = project::template("blank").unwrap();
        p1.game.play.as_mut().unwrap().params.insert(
            "beacon.intensity".into(),
            serde_json::from_value(json!({"type":"number","default":1.0,"min":0.0,"max":10.0})).unwrap(),
        );
        let mut p2 = p1.clone();
        p2.ui = json!({"jsx": "function view(){return <screen/>}", "css": ""});

        let s1 = snapshot_for(p1, "b1", "r1", "ui-aaa", "prog-1");
        let s2 = snapshot_for(p2.clone(), "b2", "r2", "ui-bbb", "prog-1");
        let plan = plan_between(
            std::path::Path::new("."),
            "b1",
            "b2",
            &s1,
            &s2,
            false,
            Some(&json!({"beacon.intensity": 3.5})),
            true,
        )
        .unwrap();
        assert!(plan.compatible, "issues: {:?}", plan.issues);
        assert!(!plan.restart_required);
        assert_eq!(plan.steps.len(), 2);
        assert_eq!(plan.steps[0].kind(), "uiSwap");
        assert_eq!(plan.steps[1].kind(), "paramSwap");
        assert_eq!(plan.reused_files, 4);
        assert_eq!(plan.rebuilt_files, 1);

        // Out-of-range param fails preflight cleanly before any live write.
        let bad_param = plan_between(
            std::path::Path::new("."),
            "b1",
            "b2",
            &s1,
            &s2,
            false,
            Some(&json!({"beacon.intensity": 99.0})),
            false,
        )
        .unwrap();
        assert!(!bad_param.compatible);
        assert!(!bad_param.restart_required);

        // Program/orders.psbc change flags restartRequired.
        let s3 = snapshot_for(p2, "b3", "r3", "ui-bbb", "prog-2");
        let restart = plan_between(
            std::path::Path::new("."),
            "b1",
            "b3",
            &s1,
            &s3,
            false,
            None,
            false,
        )
        .unwrap();
        assert!(!restart.compatible);
        assert!(restart.restart_required);
    }

    #[test]
    fn execute_steps_rolls_back_prior_consumers_in_reverse_order_on_failure() {
        let steps = vec![
            PlannedStep::ModelSwap {
                changed: vec![json!({"id": "bunker"})],
                keep_collider: false,
            },
            PlannedStep::UiSwap {
                digest: "d2".into(),
                path: "app-b2/interface.pui".into(),
            },
            PlannedStep::ParamSwap {
                values: json!({"beacon.intensity": 2.0}).as_object().unwrap().clone(),
                preview: true,
            },
        ];

        // Force step 2 (paramSwap) to fail after modelSwap and uiSwap both succeeded.
        let live_state = std::cell::RefCell::new(vec![
            "model:v1".to_string(),
            "ui:v1".to_string(),
            "param:v1".to_string(),
        ]);
        let mut rollback_order = Vec::new();
        let err = execute_steps(
            &steps,
            |idx, step| match idx {
                0 => {
                    live_state.borrow_mut()[0] = "model:v2".into();
                    Ok(json!({"swapped": step.kind()}))
                }
                1 => {
                    live_state.borrow_mut()[1] = "ui:v2".into();
                    Ok(json!({"swapped": step.kind()}))
                }
                _ => bail!("simulated third consumer failure"),
            },
            |idx, step, _| {
                rollback_order.push((idx, step.kind()));
                live_state.borrow_mut()[idx] = match idx {
                    0 => "model:v1".into(),
                    1 => "ui:v1".into(),
                    _ => unreachable!(),
                };
                Ok(json!({"restored": step.kind()}))
            },
        )
        .unwrap_err();

        assert_eq!(err.failed_index, 2);
        assert_eq!(err.failed_kind, "paramSwap");
        assert!(err.recovered);
        assert_eq!(rollback_order, vec![(1, "uiSwap"), (0, "modelSwap")]);
        assert_eq!(
            *live_state.borrow(),
            vec!["model:v1", "ui:v1", "param:v1"]
        );
    }

    #[test]
    fn preflight_plans_scene_swap_and_program_swap_without_restart() {
        let p1 = project::template("blank").unwrap();
        let mut p2 = p1.clone();
        p2.scene.entities.push(serde_json::from_value(json!({
            "id": "cube_blue",
            "name": "Blue Cube",
            "components": {
                "Transform": {"translation": [1, 0, 0]},
                "Prop": {"kind": "box", "tint": "#2266ff", "size": [1, 1, 1]}
            }
        })).unwrap());
        let mut s1 = snapshot_for(p1, "b1", "r1", "ui-1", "prog-1");
        let mut s2 = snapshot_for(p2, "b2", "r2", "ui-1", "prog-1");
        s1.manifest["renderer"] = json!("spatial");
        s2.manifest["renderer"] = json!("spatial");
        // Only orders.psbc changed (same player_bg.wasm / player.js / runtime.mjs).
        s2.manifest["files"]["orders.psbc"]["sha256"] = json!("code-2");

        let plan = plan_between_with_pose(
            std::path::Path::new("."),
            "b1",
            "b2",
            &s1,
            &s2,
            false,
            None,
            false,
            "bakeSettled",
        )
        .unwrap();
        assert!(plan.compatible, "issues: {:?}", plan.issues);
        assert!(!plan.restart_required);
        let kinds: Vec<_> = plan.steps.iter().map(PlannedStep::kind).collect();
        assert_eq!(kinds, vec!["sceneSwap", "programSwap"]);
    }
}
