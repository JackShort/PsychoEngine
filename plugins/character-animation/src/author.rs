//! Native authoring and cooker plugin (`AnimationPlugin: AuthorPlugin`).
//!
//! Ports all 6 character-animation cooker tools (`animation.describe`, `animation.create`,
//! `animation.edit`, `animation.validate`, `animation.compile`, `animation.probe`), adds
//! project config commands (`animation.configure`, `animation.clear`, `animation.config` +
//! `scene.patch` ops), and registers all 25 `character-animation.*` component schemas.
//!
//! Note: Core `crates/engine/src/registry.rs` already owns `animation.set`,
//! `animation.remove`, and `animation.inspect` for entity visual clip clips/IK; none of
//! this plugin's commands collide with them.

use crate::AnimationPlugin;
use crate::cook;
use crate::schema::{
    ALL_COMPONENT_NAMES, AdaptationComponent, AnimationConfig, AttachmentsComponent,
    AttentionComponent, AttentionMemberComponent, AttentionPlanComponent, AttentionStyleComponent,
    ContactIndexComponent, DialogueComponent, DriveComponent, EnsembleComponent, FollowerComponent,
    LibraryComponent, MAX_ATTENTION_SLOTS, MAX_BANK_SAMPLES, MAX_ENSEMBLE_PARTICIPANTS,
    MAX_LIBRARY_PAGES, MAX_PUPPET_BODIES, MAX_RIG_CHAINS, MAX_RIG_JOINTS, MAX_UTTERANCE_FRAMES,
    MotionBankComponent, MotionDetailsComponent, MotionPageComponent, MoverComponent, PLUGIN_ID,
    PerformerComponent, PoseInputComponent, PostureComponent, PuppetComponent, RigComponent,
    RoleComponent, SpeechPageComponent, UtteranceComponent, WarpComponent,
    read_entity_component_raw,
};
use anyhow::{Context, Result, bail, ensure};
use engine::error::Args;
use engine::plugin::{
    AuthorCtx, AuthorPlugin, CommandDef, CommandRegistry, SchemaDef, SchemaRegistry,
};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;
use world::Project;

// ============================================================================
// AuthorPlugin Implementation
// ============================================================================

impl AuthorPlugin for AnimationPlugin {
    fn id(&self) -> world::plugin::PluginId {
        PLUGIN_ID
    }

    fn register_commands(&self, reg: &mut CommandRegistry) -> Result<()> {
        register_cook_commands(reg)?;
        register_config_commands(reg)?;
        reg.in_patch(&["animation.configure", "animation.clear"])
    }

    fn register_schemas(&self, reg: &mut SchemaRegistry) -> Result<()> {
        macro_rules! reg_comp {
            ($ty:ty) => {
                reg.register(SchemaDef {
                    name: <$ty>::COMPONENT_NAME,
                    plugin: PLUGIN_ID,
                    summary: <$ty>::COMPONENT_SUMMARY,
                    schema: <$ty>::component_schema(),
                })?;
            };
        }
        reg_comp!(MotionBankComponent);
        reg_comp!(PerformerComponent);
        reg_comp!(RigComponent);
        reg_comp!(PostureComponent);
        reg_comp!(ContactIndexComponent);
        reg_comp!(MotionPageComponent);
        reg_comp!(LibraryComponent);
        reg_comp!(MoverComponent);
        reg_comp!(MotionDetailsComponent);
        reg_comp!(WarpComponent);
        reg_comp!(AttentionPlanComponent);
        reg_comp!(AttentionComponent);
        reg_comp!(AttentionStyleComponent);
        reg_comp!(AttentionMemberComponent);
        reg_comp!(FollowerComponent);
        reg_comp!(EnsembleComponent);
        reg_comp!(RoleComponent);
        reg_comp!(PuppetComponent);
        reg_comp!(DriveComponent);
        reg_comp!(SpeechPageComponent);
        reg_comp!(UtteranceComponent);
        reg_comp!(DialogueComponent);
        reg_comp!(PoseInputComponent);
        reg_comp!(AttachmentsComponent);
        reg_comp!(AdaptationComponent);
        Ok(())
    }

    fn validate_project(&self, project: &Project, issues: &mut Vec<Value>) {
        for issue in AnimationConfig::validate_project_issues(project) {
            issues.push(json!({
                "rule": issue.rule,
                "path": issue.path,
                "message": issue.message,
            }));
        }
    }

    fn patch_op(&self, op: &str, step: &Value, project: &mut Project) -> Option<Result<()>> {
        match op {
            "animation.configure" | "animation.clear" => {
                Some(apply_animation_edit(project, op, step).map(|_| ()))
            }
            _ => None,
        }
    }
}

/// Register the 6 pure cooker commands (`animation.describe`, `animation.create`,
/// `animation.edit`, `animation.validate`, `animation.compile`, `animation.probe`).
pub fn register_cook_commands(reg: &mut CommandRegistry) -> Result<()> {
    reg.register(CommandDef {
        name: "animation.describe",
        domain: "animation",
        grant: "",
        effect: "read",
        signature: "",
        result: "ok:boolean id version:integer methods:object presets:object documents:object",
        summary: "Show editable rig, speech, motion and attention recipes, limits, units, presets and preview calls.",
        handler: Arc::new(|_ctx, args| run_cook_command("describe", args)),
    })?;
    reg.register(CommandDef {
        name: "animation.create",
        domain: "animation",
        grant: "",
        effect: "read",
        signature: "preset? source?:object id? patch?:object",
        result: "ok:boolean report:object files:object sourceSha256",
        summary: "Create and validate a rig, speech, motion, or attention source document from a preset (guide, limb, dialogue, cycles, attention) or custom source.",
        handler: Arc::new(|_ctx, args| run_cook_command("create", args)),
    })?;
    reg.register(CommandDef {
        name: "animation.edit",
        domain: "animation",
        grant: "",
        effect: "read",
        signature: "source?:object files?:object expectedSha256? patch?:object replace?:array",
        result: "ok:boolean report:object files:object sourceSha256",
        summary: "Merge an object patch or replace selected paths in a character-animation recipe and revalidate atomically.",
        handler: Arc::new(|_ctx, args| run_cook_command("edit", args)),
    })?;
    reg.register(CommandDef {
        name: "animation.validate",
        domain: "animation",
        grant: "",
        effect: "read",
        signature: "source?:object files?:object samples?:object",
        result: "ok:boolean report:object files:object sourceSha256",
        summary: "Validate a rig, speech, motion, or attention source document without emitting cooked entities.",
        handler: Arc::new(|_ctx, args| run_cook_command("validate", args)),
    })?;
    reg.register(CommandDef {
        name: "animation.compile",
        domain: "animation",
        grant: "",
        effect: "read",
        signature: "source?:object files?:object samples?:object",
        result: "ok:boolean report:object files:object sourceSha256",
        summary: "Compile a rig, speech, motion, or attention source into native Rig, Utterance/SpeechPage, Library/MotionPage/ContactIndex entities or preview request.",
        handler: Arc::new(|_ctx, args| run_cook_command("compile", args)),
    })?;
    reg.register(CommandDef {
        name: "animation.probe",
        domain: "animation",
        grant: "",
        effect: "read",
        signature: "source?:object files?:object effector? target?:array time?:number velocity?:array facing?:array",
        result: "ok:boolean report:object files:object sourceSha256",
        summary: "Build a deterministic smoke-probe test case for a rig effector, speech timestamp, motion intent, or attention budget.",
        handler: Arc::new(|_ctx, args| run_cook_command("probe", args)),
    })?;
    Ok(())
}

/// Register project-level `game.pluginConfigs["character-animation"]` authoring commands
/// (`animation.configure`, `animation.clear`, `animation.config`).
pub fn register_config_commands(reg: &mut CommandRegistry) -> Result<()> {
    reg.register(CommandDef {
        name: "animation.configure",
        domain: "animation",
        grant: "stage",
        effect: "edit",
        signature: "base level? value:object",
        result: "revision details:object",
        summary: "Set game.pluginConfigs['character-animation'] ({enabled?, publishPoses?, writePresentation?, maxActors?, sampleRateHz?, profiles?}).",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            ctx.edit("animation.configure", args, |proj| {
                apply_animation_edit(proj, "animation.configure", args)
            })
        }),
    })?;
    reg.register(CommandDef {
        name: "animation.clear",
        domain: "animation",
        grant: "stage",
        effect: "edit",
        signature: "base level?",
        result: "revision details:object",
        summary: "Remove game.pluginConfigs['character-animation'] so pe-animation becomes dormant for this project.",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            ctx.edit("animation.clear", args, |proj| {
                apply_animation_edit(proj, "animation.clear", args)
            })
        }),
    })?;
    reg.register(CommandDef {
        name: "animation.config",
        domain: "animation",
        grant: "read",
        effect: "read",
        signature: "revision? level?",
        result: "revision configured:boolean active:boolean config:object components:object limits:object",
        summary: "Inspect authored game.pluginConfigs['character-animation'], attached entity component counts, and plugin limits.",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            let (rev, proj) = ctx.read_project(args.opt("revision"))?;
            inspect_authored_config(&proj, &rev, args)
        }),
    })?;
    Ok(())
}

// ============================================================================
// Cooker Bridge & Project Config Helpers
// ============================================================================

/// Execute any of the 6 cooker methods (`describe`, `create`, `edit`, `validate`, `compile`, `probe`).
///
/// Accepts optional inline `args.files` (map of attachment name -> JSON value or JSON string)
/// as well as top-level `samples`, `samples2`..`samples7` keys for external motion inputs.
pub fn run_cook_command(method: &str, args: &Value) -> Result<Value> {
    let mut owned_files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut clean_obj = Map::new();

    if let Some(obj) = args.as_object() {
        for (k, v) in obj {
            if k == "files" {
                let fmap = v
                    .as_object()
                    .context("animation cooker args.files must be an object")?;
                for (fk, fv) in fmap {
                    owned_files.insert(fk.clone(), encode_file_arg(fv)?);
                }
            } else if cook::motion::INPUTS.contains(&k.as_str()) {
                owned_files.insert(k.clone(), encode_file_arg(v)?);
            } else {
                clean_obj.insert(k.clone(), v.clone());
            }
        }
    } else if !args.is_null() {
        bail!("animation.{method} expects a JSON object of arguments");
    }

    let file_refs: cook::Files<'_> = owned_files
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    let (mut report, products) =
        cook::handle(method, &Value::Object(clean_obj), &file_refs).map_err(anyhow::Error::msg)?;

    if method == "describe" {
        if let Some(obj) = report.as_object_mut() {
            obj.insert("ok".into(), Value::Bool(true));
        }
        return Ok(report);
    }

    let mut files_out = Map::new();
    for p in products {
        let parsed: Value = serde_json::from_slice(&p.data)
            .with_context(|| format!("failed to parse cooked JSON product {}", p.id))?;
        files_out.insert(p.id, parsed);
    }
    let sha = report
        .get("sourceSha256")
        .cloned()
        .unwrap_or(Value::Null);
    Ok(json!({
        "ok": true,
        "report": report,
        "files": files_out,
        "sourceSha256": sha,
    }))
}

fn encode_file_arg(v: &Value) -> Result<Vec<u8>> {
    if let Some(s) = v.as_str() {
        Ok(s.as_bytes().to_vec())
    } else {
        serde_json::to_vec(v).context("failed to serialize inline cooker file attachment")
    }
}

/// Apply `animation.configure` or `animation.clear` directly to a `Project`.
pub fn apply_animation_edit(project: &mut Project, op: &str, args: &Value) -> Result<Value> {
    if let Some(level_id) = args.opt("level") {
        let levels = project
            .game
            .play
            .as_ref()
            .and_then(|p| p.levels.as_ref())
            .context("set level.configure first")?;
        ensure!(
            levels.scenes.contains_key(level_id),
            "unknown level {level_id}"
        );
    }

    match op {
        "animation.configure" => {
            let raw = args
                .get("value")
                .context("animation.configure requires value: object")?;
            let cfg = AnimationConfig::from_value(raw).map_err(anyhow::Error::msg)?;
            cfg.validate().map_err(anyhow::Error::msg)?;
            let serialized = serde_json::to_value(&cfg)?;
            project
                .game
                .plugin_configs
                .insert(PLUGIN_ID.to_string(), serialized);
            Ok(json!({
                "op": op,
                "level": args["level"],
                "enabled": cfg.enabled,
                "publishPoses": cfg.publish_poses,
                "writePresentation": cfg.write_presentation,
                "maxActors": cfg.max_actors,
                "sampleRateHz": cfg.sample_rate_hz,
            }))
        }
        "animation.clear" => {
            let removed = project.game.plugin_configs.remove(PLUGIN_ID).is_some();
            ensure!(removed, "no configured character-animation plugin to clear");
            Ok(json!({
                "op": op,
                "level": args["level"],
                "cleared": true,
            }))
        }
        _ => bail!("unknown animation config edit {op}"),
    }
}

/// Inspect authored `game.pluginConfigs["character-animation"]`, component populations, and limits.
pub fn inspect_authored_config(project: &Project, rev: &str, args: &Value) -> Result<Value> {
    let scoped = engine::levels::scope(project, args)?;
    let configured = scoped.game.plugin_configs.contains_key(PLUGIN_ID);
    let cfg = AnimationConfig::from_project(&scoped).map_err(anyhow::Error::msg)?;
    let active = crate::sim::is_plugin_active(&scoped);

    let mut counts = Map::new();
    for &short in &ALL_COMPONENT_NAMES {
        let count = scoped
            .scene
            .entities
            .iter()
            .filter(|e| read_entity_component_raw(e, short).is_some())
            .count();
        if count > 0 {
            counts.insert(short.to_string(), json!(count));
        }
    }

    Ok(json!({
        "revision": rev,
        "plugin": PLUGIN_ID,
        "configured": configured,
        "active": active,
        "config": cfg.map(|c| serde_json::to_value(c).unwrap_or(Value::Null)),
        "components": counts,
        "limits": {
            "rigJoints": MAX_RIG_JOINTS,
            "rigChains": MAX_RIG_CHAINS,
            "libraryPages": MAX_LIBRARY_PAGES,
            "utteranceFrames": MAX_UTTERANCE_FRAMES,
            "attentionSlots": MAX_ATTENTION_SLOTS,
            "ensembleParticipants": MAX_ENSEMBLE_PARTICIPANTS,
            "puppetBodies": MAX_PUPPET_BODIES,
            "motionBankSamples": MAX_BANK_SAMPLES,
            "cookDocumentBytes": cook::MAX_DOC,
            "cookSamplesBytes": cook::MAX_SAMPLES,
        },
        "clockHz": world::HZ,
    }))
}
