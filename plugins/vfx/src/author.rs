//! Native Tier-1 VFX authoring, cooker, and flipbook PNG baker (`VfxPlugin: AuthorPlugin`).
//!
//! Replaces the legacy 1.33 MiB `cook.wasm` subprocess with zero-IPC compiled
//! Rust commands (`vfx.configure`, `vfx.clear`, and all 26 `vfx.*` authoring,
//! profiling, visibility, sheet, and flipbook baking commands), `scene.patch`
//! transactional operations, and `PluginComponent` JSON schemas.

use crate::VfxPlugin;
use crate::cook::{self, Files};
use crate::schema::{
    self, VfxConfig, VfxDecalComponent, VfxEmitterComponent, VfxSourceComponent,
};
use anyhow::{Result, bail};
use base64::{Engine, engine::general_purpose::STANDARD};
use engine::plugin::{
    AuthorCtx, AuthorPlugin, CommandDef, CommandRegistry, SchemaDef, SchemaRegistry,
};
use serde_json::{Value, json};
use std::sync::Arc;
use world::Project;

/// Extract optional inline binary/JSON files passed via `args.files` (either a map of
/// `id -> base64 | utf8 | json` or an array of `{id, base64?, text?, json?}`).
pub fn decode_files_arg(args: &Value) -> Result<Files> {
    let mut files = Files::new();
    let Some(raw) = args.get("files") else {
        return Ok(files);
    };
    if let Some(map) = raw.as_object() {
        for (id, val) in map {
            let bytes = decode_file_entry(val)?;
            files.insert(id.clone(), bytes);
        }
    } else if let Some(arr) = raw.as_array() {
        for item in arr {
            let id = item
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow::anyhow!("files[] entry missing string 'id'"))?;
            let bytes = if let Some(b64) = item.get("base64").and_then(Value::as_str) {
                STANDARD
                    .decode(b64)
                    .map_err(|e| anyhow::anyhow!("files[{id}] invalid base64: {e}"))?
            } else if let Some(text) = item.get("text").and_then(Value::as_str) {
                text.as_bytes().to_vec()
            } else if let Some(doc) = item.get("json") {
                serde_json::to_vec(doc)?
            } else {
                bail!("files[{id}] must provide 'base64', 'text', or 'json'");
            };
            files.insert(id.to_string(), bytes);
        }
    } else {
        bail!("args.files must be an object or array");
    }
    Ok(files)
}

fn decode_file_entry(val: &Value) -> Result<Vec<u8>> {
    if let Some(s) = val.as_str() {
        if let Ok(raw) = STANDARD.decode(s) {
            return Ok(raw);
        }
        return Ok(s.as_bytes().to_vec());
    }
    if let Some(obj) = val.as_object() {
        if let Some(b64) = obj.get("base64").and_then(Value::as_str) {
            return STANDARD
                .decode(b64)
                .map_err(|e| anyhow::anyhow!("invalid base64 file payload: {e}"));
        }
        if let Some(text) = obj.get("text").and_then(Value::as_str) {
            return Ok(text.as_bytes().to_vec());
        }
        if let Some(doc) = obj.get("json") {
            return Ok(serde_json::to_vec(doc)?);
        }
    }
    Ok(serde_json::to_vec(val)?)
}

/// Run any of the 26 native VFX cooker / flipbook baker methods directly in-process.
pub fn cook_handle(method: &str, args: &Value) -> Result<Value> {
    let files = decode_files_arg(args)?;
    let mut clean_args = args.clone();
    if let Some(obj) = clean_args.as_object_mut() {
        obj.remove("files");
    }
    let (report, products) =
        cook::execute(method, &clean_args, &files).map_err(anyhow::Error::msg)?;
    let encoded_products: Vec<Value> = products
        .into_iter()
        .map(|p| {
            let mut row = json!({
                "id": p.id,
                "mime": p.mime,
                "bytes": p.data.len(),
                "sha256": crate::sha256::hex(&p.data),
            });
            if p.mime == cook::JSON {
                if let Ok(parsed) = serde_json::from_slice::<Value>(&p.data) {
                    row["json"] = parsed;
                }
            } else {
                row["base64"] = json!(STANDARD.encode(&p.data));
            }
            row
        })
        .collect();
    Ok(json!({
        "ok": true,
        "method": method,
        "report": report,
        "products": encoded_products,
    }))
}

/// Apply `vfx.configure` or `vfx.clear` transactionally to a `Project`.
pub fn apply_vfx_edit(project: &mut Project, op: &str, args: &Value) -> Result<Value> {
    match op {
        "vfx.configure" => {
            let raw = args
                .get("value")
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("vfx.configure requires 'value' object"))?;
            let cfg: VfxConfig = serde_json::from_value(raw.clone())
                .map_err(|e| anyhow::anyhow!("vfx.configure invalid config: {e}"))?;
            cfg.validate().map_err(anyhow::Error::msg)?;
            project
                .game
                .plugin_configs
                .insert("vfx".into(), serde_json::to_value(&cfg)?);
            let bundle = schema::compile_project_vfx(project).map_err(anyhow::Error::msg)?;
            Ok(json!({
                "configured": true,
                "enabled": cfg.enabled,
                "preset": cfg.preset,
                "emitters": bundle.compiled.emitter_names,
                "planVersion": bundle.compiled.plan.version(),
                "configBytes": bundle.compiled.plan.encoded_len(),
                "instances": bundle.auto_instances.len(),
            }))
        }
        "vfx.clear" => {
            if project.game.plugin_configs.remove("vfx").is_none() {
                bail!("game.pluginConfigs.vfx is not configured");
            }
            Ok(json!({
                "configured": false,
                "cleared": true,
            }))
        }
        other => bail!("unsupported vfx patch op '{other}'"),
    }
}

impl AuthorPlugin for VfxPlugin {
    fn id(&self) -> world::plugin::PluginId {
        "vfx"
    }

    fn register_commands(&self, reg: &mut CommandRegistry) -> Result<()> {
        register_vfx_commands(reg)
    }

    fn register_schemas(&self, reg: &mut SchemaRegistry) -> Result<()> {
        reg.register(SchemaDef {
            name: VfxEmitterComponent::COMPONENT_NAME,
            plugin: "vfx",
            summary: VfxEmitterComponent::COMPONENT_SUMMARY,
            schema: VfxEmitterComponent::component_schema(),
        })?;
        reg.register(SchemaDef {
            name: VfxSourceComponent::COMPONENT_NAME,
            plugin: "vfx",
            summary: VfxSourceComponent::COMPONENT_SUMMARY,
            schema: VfxSourceComponent::component_schema(),
        })?;
        reg.register(SchemaDef {
            name: VfxDecalComponent::COMPONENT_NAME,
            plugin: "vfx",
            summary: VfxDecalComponent::COMPONENT_SUMMARY,
            schema: VfxDecalComponent::component_schema(),
        })?;
        Ok(())
    }

    fn validate_project(&self, project: &Project, issues: &mut Vec<Value>) {
        for issue in schema::validate_project_issues(project) {
            issues.push(json!({
                "rule": issue.rule,
                "path": issue.path,
                "message": issue.message,
            }));
        }
    }

    fn patch_op(&self, op: &str, step: &Value, project: &mut Project) -> Option<Result<()>> {
        match op {
            "vfx.configure" | "vfx.clear" => {
                Some(apply_vfx_edit(project, op, step).map(|_| ()))
            }
            _ => None,
        }
    }
}

/// Register `vfx.configure`, `vfx.clear`, and all 26 native VFX cooker & flipbook baker commands.
pub fn register_vfx_commands(reg: &mut CommandRegistry) -> Result<()> {
    reg.register(CommandDef {
        name: "vfx.configure",
        domain: "vfx",
        grant: "stage",
        effect: "edit",
        signature: "base level? value:object",
        result: "revision details:object",
        summary: "Set game.pluginConfigs.vfx with a preset, authored effect document, budgets, flipbook reference, or initial instances.",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            ctx.edit("vfx.configure", args, |proj| {
                apply_vfx_edit(proj, "vfx.configure", args)
            })
        }),
    })?;
    reg.register(CommandDef {
        name: "vfx.clear",
        domain: "vfx",
        grant: "stage",
        effect: "edit",
        signature: "base level?",
        result: "revision details:object",
        summary: "Remove game.pluginConfigs.vfx so the VFX plugin returns to zero-cost dormancy when no entity components are attached.",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            ctx.edit("vfx.clear", args, |proj| {
                apply_vfx_edit(proj, "vfx.clear", args)
            })
        }),
    })?;

    const COOK_METHODS: [(&str, &str, &str, &str); 26] = [
        ("vfx.describe", "describe", "topic?", "Topic documentation, schema units, module rules, and tested Psychoscript examples for VFX authoring."),
        ("vfx.list", "list", "", "List all stock VFX presets, shapes, built-in modules, resource kinds, and runtime budget limits."),
        ("vfx.create", "create", "preset? effect?:object files?:object expected? changes?:array", "Create and compile a VFX effect from a preset or JSON document into a binary Plan and GPU tables."),
        ("vfx.validate", "validate", "preset? effect?:object files?:object expected? changes?:array", "Validate a VFX effect document, module graphs, curves, events, budgets, and graphics inputs."),
        ("vfx.read", "read", "preset? effect?:object files?:object expected? changes?:array", "Read normalized editable source JSON alongside compiled diagnostics."),
        ("vfx.patch", "patch", "preset? effect?:object expected changes:array files?:object", "Apply atomic path-addressed changes with expected digest verification and recompile."),
        ("vfx.derive", "derive", "id preset? effect?:object expected changes?:array files?:object", "Derive a child effect variant inheriting from a parent effect with sparse overrides."),
        ("vfx.rebase", "rebase", "preset? effect?:object expected resolutions?:object files?:object", "Rebase a derived VFX variant onto an updated parent effect with conflict detection."),
        ("vfx.flatten", "flatten", "preset? effect?:object expected files?:object", "Flatten an inherited VFX variant into a standalone effect document."),
        ("vfx.compose", "compose", "id members:array files?:object", "Compose multiple VFX effects into a single linked multi-member VFX library Plan."),
        ("vfx.resource", "resource", "resource?:object target? files?:object", "Validate and canonicalize an external VFX resource (curve, gradient, spline, mesh, mask, vectorField, distanceField)."),
        ("vfx.sample", "sample", "preset? effect?:object files?:object emitter member? seed?:integer ordinal?:integer position?:array ages:array", "Evaluate closed-form analytic particle motion samples at given tick ages without stepping."),
        ("vfx.previewBirth", "previewBirth", "preset? effect?:object files?:object expected? emitter ordinal?:integer seed?:integer position?:array params?:object event?:object eventIndex?:integer", "Trace particleSpawn and particleEvent custom module execution on a single deterministic birth."),
        ("vfx.previewDisplay", "previewDisplay", "preset? effect?:object files?:object emitter particle:object params?:object instanceTick?:integer", "Evaluate a GPU presentation program on CPU reference particle inputs."),
        ("vfx.inspect", "inspect", "preset? effect?:object files?:object handle?:integer parameters?:array emitters?:array particles?:integer start?:integer events?:integer grid? surfaces?:boolean", "Build GPU readback and runtime inspection requests for a compiled VFX effect."),
        ("vfx.profile", "profile", "preset? effect?:object files?:object observation:object requestedTick?:integer", "Validate and analyze GPU counter, grid tile, surface filter, and guest query observations."),
        ("vfx.report", "report", "preset? effect?:object files?:object member? seed?:integer position?:array seconds?:number params?:object distancesM?:array every?:integer imageHeight?:integer vfov?:number", "Run deterministic headless 60 Hz reference simulation and emit per-emitter coverage/event metrics."),
        ("vfx.explain", "explain", "preset? effect?:object files?:object observation?:object requestedTick?:integer expectedInputDigest? member? seed?:integer position?:array seconds?:number params?:object distancesM?:array every?:integer imageHeight?:integer vfov?:number", "Diagnose VFX behavior or pixel/budget discrepancies from observed or reference runs."),
        ("vfx.baseline", "baseline", "preset? effect?:object files?:object member? seed?:integer position?:array seconds?:number params?:object distancesM?:array every?:integer imageHeight?:integer vfov?:number", "Record a canonical deterministic baseline report artifact for regression checking."),
        ("vfx.check", "check", "preset? effect?:object files:object thresholds:array member? seed?:integer position?:array seconds?:number params?:object distancesM?:array every?:integer imageHeight?:integer vfov?:number", "Compare a current VFX simulation measurement against a recorded baseline artifact."),
        ("vfx.diff", "diff", "preset? effect?:object files:object", "Compute structural diffs between two versions of a VFX effect document."),
        ("vfx.publish", "publish", "preset? effect?:object files?:object", "Package a verified vfx.asset/1 bundle with canonical SHA-256 lineage digests."),
        ("vfx.sheet", "sheet", "preset? effect?:object files?:object member? seed?:integer position?:array params?:object seconds?:array distancesM?:array sweep?:object target?:array direction?:array vfov?:number resolution?:array profile? exposure?:number warmup?:integer", "Compute deterministic multi-frame preview contact-sheet schedules for visual inspection."),
        ("vfx.visibility", "visibility", "preset? effect?:object files?:object probe:object member? seed?:integer position?:array params?:object seconds?:array distancesM?:array sweep?:object target?:array direction?:array vfov?:number resolution?:array profile? exposure?:number warmup?:integer", "Compile a visibility-meter plan isolating a target emitter or particle row for GPU pixel probes."),
        ("vfx.bake", "bake", "preset? effect?:object files?:object atlas?:object cache?:object member? seed?:integer position?:array params?:object seconds?:number dependencies?:object expectedBake?", "Bake deterministic extruded 8-bit sRGB PNG flipbook atlases and timed particle caches."),
        ("vfx.clip", "clip", "preset? effect?:object files?:object clip?:object member? seed?:integer position?:array params?:object seconds?:number dependencies?:object expectedBake?", "Generate deterministic camera-authored film clip plans and loop timing metadata for VFX takes."),
    ];

    for (cmd_name, method, signature, summary) in COOK_METHODS {
        let method_owned = method;
        reg.register(CommandDef {
            name: cmd_name,
            domain: "vfx",
            grant: "",
            effect: "read",
            signature,
            result: "ok:boolean method report:object products:array",
            summary,
            handler: Arc::new(move |_ctx, args| cook_handle(method_owned, args)),
        })?;
    }

    Ok(())
}
