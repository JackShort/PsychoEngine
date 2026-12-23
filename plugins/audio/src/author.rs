//! Unified authoring and cooker plugin (`AudioPlugin: AuthorPlugin`).
//!
//! Replaces the legacy 1.10 MiB Wasm cooker (`plugins/audio/bin/cook.wasm`) with
//! direct native Rust commands (`audio.describe`, `audio.validate`, `audio.edit`,
//! `audio.analyze`, `audio.arrange`), plus plugin configuration commands
//! (`audio.configure`, `audio.clear`, `audio.probe`), `scene.patch` ops, and all
//! five `PluginComponent` schemas (`audio.Emitter`, `audio.Zone`, `audio.Portal`,
//! `audio.Barrier`, `audio.Listener`).
//!
//! Note on built-in command coexistence: core `crates/engine/src/registry.rs`
//! currently owns `audio.set`, `audio.remove`, `audio.inspect`, and `audio.render`
//! for `play.audio.graphs`. None of the commands registered here collide with
//! those built-ins (either by command name or MCP underscore alias).

use crate::AudioPlugin;
use crate::acoustics::{detect_room_at, evaluate_zones};
use crate::cook::{self, Files, Product};
use crate::schema::{
    AudioPluginConfig, BarrierComponent, EmitterComponent, IR_PRESETS, ListenerComponent,
    MAX_BARRIERS, MAX_EMITTERS, MAX_LISTENERS, MAX_PORTALS, MAX_ROOMS, MAX_SECTIONS,
    MAX_SOUNDSCAPES, MAX_STEMS, MAX_ZONES, PortalComponent, ZoneComponent,
};
use crate::sim::AudioState;
use anyhow::{Context, Result, bail, ensure};
use engine::error::Args;
use engine::plugin::{
    AuthorCtx, AuthorPlugin, CommandDef, CommandRegistry, SchemaDef, SchemaRegistry,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;
use world::Project;

// ============================================================================
// AuthorPlugin Implementation
// ============================================================================

impl AuthorPlugin for AudioPlugin {
    fn id(&self) -> world::plugin::PluginId {
        "audio"
    }

    fn register_commands(&self, reg: &mut CommandRegistry) -> Result<()> {
        register_audio_commands(reg)
    }

    fn register_schemas(&self, reg: &mut SchemaRegistry) -> Result<()> {
        reg.register(SchemaDef {
            name: EmitterComponent::COMPONENT_NAME,
            plugin: "audio",
            summary: EmitterComponent::COMPONENT_SUMMARY,
            schema: EmitterComponent::component_schema(),
        })?;
        reg.register(SchemaDef {
            name: ZoneComponent::COMPONENT_NAME,
            plugin: "audio",
            summary: ZoneComponent::COMPONENT_SUMMARY,
            schema: ZoneComponent::component_schema(),
        })?;
        reg.register(SchemaDef {
            name: PortalComponent::COMPONENT_NAME,
            plugin: "audio",
            summary: PortalComponent::COMPONENT_SUMMARY,
            schema: PortalComponent::component_schema(),
        })?;
        reg.register(SchemaDef {
            name: BarrierComponent::COMPONENT_NAME,
            plugin: "audio",
            summary: BarrierComponent::COMPONENT_SUMMARY,
            schema: BarrierComponent::component_schema(),
        })?;
        reg.register(SchemaDef {
            name: ListenerComponent::COMPONENT_NAME,
            plugin: "audio",
            summary: ListenerComponent::COMPONENT_SUMMARY,
            schema: ListenerComponent::component_schema(),
        })?;
        Ok(())
    }

    fn validate_project(&self, project: &Project, issues: &mut Vec<Value>) {
        for issue in AudioPluginConfig::validate_project_issues(project) {
            issues.push(json!({
                "rule": issue.rule,
                "path": issue.path,
                "message": issue.message,
            }));
        }
    }

    fn patch_op(&self, op: &str, step: &Value, project: &mut Project) -> Option<Result<()>> {
        match op {
            "audio.configure" | "audio.clear" => {
                Some(apply_audio_edit(project, op, step).map(|_| ()))
            }
            _ => None,
        }
    }
}

/// Register all 8 non-colliding `audio.*` native cooker & authoring commands.
pub fn register_audio_commands(reg: &mut CommandRegistry) -> Result<()> {
    reg.register(CommandDef {
        name: "audio.describe",
        domain: "audio",
        grant: "",
        effect: "read",
        signature: "",
        result: "version:integer clock:object limits:object methods:object operators:array waves:array examples:object dsp:object",
        summary: "List audio recipe operators, DSP library nodes, clock units, limits, and runnable synthesis/editing/arrangement examples.",
        handler: Arc::new(|_ctx, args| {
            let (report, _) = cook::handler("describe", args, &Files::new())
                .map_err(anyhow::Error::msg)?;
            Ok(report)
        }),
    })?;

    reg.register(CommandDef {
        name: "audio.validate",
        domain: "audio",
        grant: "",
        effect: "read",
        signature: "session? args?:object files?:any revision? steps?:array",
        result: "version:integer stage recipeSha256 plan:object output sources:object rendered:boolean",
        summary: "Validate an audio edit/synthesis recipe, source hashes, WAV headers, frame budgets, and active order without rendering PCM.",
        handler: Arc::new(|ctx, args| dispatch_cook(ctx, "validate", args)),
    })?;

    reg.register(CommandDef {
        name: "audio.edit",
        domain: "audio",
        grant: "",
        effect: "read",
        signature: "session? args?:object files?:any revision? steps?:array includeBase64?:boolean",
        result: "report:object products:object",
        summary: "Synthesize, edit, loop-repair, or click-repair stereo 48 kHz WAV audio deterministically and compute loudness, spectrum, and charts.",
        handler: Arc::new(|ctx, args| dispatch_cook(ctx, "edit", args)),
    })?;

    reg.register(CommandDef {
        name: "audio.analyze",
        domain: "audio",
        grant: "",
        effect: "read",
        signature: "session? revision? args?:object files:any output? compare? scanClicks?:boolean includeBase64?:boolean",
        result: "report:object products:object",
        summary: "Measure one WAV or A/B compare two on the 48 kHz stereo clock: peak/RMS/LUFS, FFT spectrum, loop seam, optional click scan, and PNG charts.",
        handler: Arc::new(|ctx, args| dispatch_cook(ctx, "analyze", args)),
    })?;

    reg.register(CommandDef {
        name: "audio.arrange",
        domain: "audio",
        grant: "",
        effect: "read",
        signature: "session? args?:object files?:any name? revision? music?:object acoustics?:object",
        result: "report:object products:object",
        summary: "Compile a beat-synchronous adaptive music score and room/portal/IR/Doppler acoustics into play.audio graphs, parameters, and controller library.",
        handler: Arc::new(|ctx, args| dispatch_cook(ctx, "arrange", args)),
    })?;

    reg.register(CommandDef {
        name: "audio.configure",
        domain: "audio",
        grant: "stage",
        effect: "edit",
        signature: "base level? value:object",
        result: "revision details:object",
        summary: "Set and validate game.pluginConfigs.audio (mix rules, adaptive music, room/portal/emitter acoustics, zones, soundscapes, DSP presets, environment coupling).",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            ctx.edit("audio.configure", args, |proj| {
                apply_audio_edit(proj, "audio.configure", args)
            })
        }),
    })?;

    reg.register(CommandDef {
        name: "audio.clear",
        domain: "audio",
        grant: "stage",
        effect: "edit",
        signature: "base level?",
        result: "revision details:object",
        summary: "Remove game.pluginConfigs.audio and return the audio plugin to dormant state (unless audio entity components remain).",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            ctx.edit("audio.clear", args, |proj| {
                apply_audio_edit(proj, "audio.clear", args)
            })
        }),
    })?;

    reg.register(CommandDef {
        name: "audio.probe",
        domain: "audio",
        grant: "read",
        effect: "read",
        signature: "revision? level? points?:array",
        result: "revision configured:boolean config:any limits:object dspNodes:array playAudioSize:object zones?:array",
        summary: "Inspect authored game.pluginConfigs.audio, audio entity components, embedded DSP nodes, ER-85 play.audio budget status, and optional spatial zone samples.",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            let (rev, proj) = ctx.read_project(args.opt("revision"))?;
            probe_authored(&proj, &rev, args)
        }),
    })?;

    Ok(())
}

// ============================================================================
// Native Cooker Dispatch + File Resolution (Inline Base64/JSON or Project Assets)
// ============================================================================

/// Direct native cooker entry point for Rust callers and tests (zero Wasm).
pub fn cook_handle(method: &str, args: &Value, files: &Files<'_>) -> Result<(Value, Vec<Product>)> {
    cook::handler(method, args, files).map_err(anyhow::Error::msg)
}

fn dispatch_cook(ctx: &AuthorCtx<'_>, method: &str, raw_args: &Value) -> Result<Value> {
    let include_base64 = raw_args
        .get("includeBase64")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let owned_files = resolve_input_files(ctx, raw_args)?;
    let files: Files<'_> = owned_files
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();

    // Support both `{args: {...}, files: ...}` wrapper and top-level recipe fields.
    let inner_args = if let Some(inner) = raw_args.get("args") {
        inner.clone()
    } else if let Some(obj) = raw_args.as_object() {
        let mut stripped = obj.clone();
        stripped.remove("files");
        stripped.remove("includeBase64");
        stripped.remove("revision");
        // Restore `revision` if it looks like a recipe revision (when no session asset lookup used it)
        if let Some(rev) = obj.get("revision")
            && obj.get("files").is_none_or(|f| !has_asset_refs(f))
        {
            stripped.insert("revision".into(), rev.clone());
        }
        Value::Object(stripped)
    } else {
        raw_args.clone()
    };

    let (mut report, products) =
        cook::handler(method, &inner_args, &files).map_err(anyhow::Error::msg)?;
    // play.audio does not know the DSP nodes of this plugin. Give the caller plain nodes.
    if let Some(audio) = report.pointer_mut("/install/audio") {
        let own = BTreeMap::from([("audio".to_string(), crate::dsp_library())]);
        *audio = world::audio::link_libraries(audio, &own).map_err(anyhow::Error::msg)?;
    }
    if method == "validate" {
        return Ok(report);
    }

    let mut out_products = serde_json::Map::new();
    for p in products {
        let sha256 = cook::hash(&p.data);
        let mut entry = json!({
            "mime": p.mime,
            "bytes": p.data.len(),
            "sha256": sha256,
        });
        if p.mime == "application/json" {
            if let Ok(parsed) = serde_json::from_slice::<Value>(&p.data) {
                entry["json"] = parsed;
            }
        } else if include_base64 {
            entry["base64"] = json!(base64_encode(&p.data));
        }
        out_products.insert(p.id, entry);
    }
    Ok(json!({
        "report": report,
        "products": out_products,
    }))
}

fn has_asset_refs(files_val: &Value) -> bool {
    files_val
        .as_array()
        .is_some_and(|arr| arr.iter().any(|item| item.get("asset").is_some()))
}

fn resolve_input_files(ctx: &AuthorCtx<'_>, args: &Value) -> Result<BTreeMap<String, Vec<u8>>> {
    let mut out = BTreeMap::new();
    let Some(files_val) = args.get("files") else {
        return Ok(out);
    };

    if let Some(map) = files_val.as_object() {
        for (id, val) in map {
            let bytes = decode_inline_file_value(val, id)?;
            out.insert(id.clone(), bytes);
        }
        return Ok(out);
    }

    let list = files_val
        .as_array()
        .context("files must be an object map or array of {id, base64|json|asset}")?;
    let mut cached_proj: Option<(String, Project)> = None;
    for entry in list {
        let id = entry
            .get("id")
            .and_then(Value::as_str)
            .context("files[] entry requires string id")?;
        let bytes = if let Some(b64) = entry.get("base64").and_then(Value::as_str) {
            base64_decode(b64).with_context(|| format!("files.{id}: invalid base64"))?
        } else if let Some(j) = entry.get("json") {
            serde_json::to_vec(j)?
        } else if let Some(asset_id) = entry.get("asset").and_then(Value::as_str) {
            let root = ctx.root()?;
            if cached_proj.is_none() {
                cached_proj = Some(ctx.read_project(args.opt("revision"))?);
            }
            let (_, proj) = cached_proj.as_ref().unwrap();
            let asset = proj
                .assets
                .get(asset_id)
                .with_context(|| format!("unknown project audio asset {asset_id}"))?;
            engine::assets::bytes(root, asset)?
        } else {
            bail!("files.{id} requires base64, json, or asset");
        };
        if let Some(expected) = entry.get("sha256").and_then(Value::as_str) {
            let actual = cook::hash(&bytes);
            ensure!(
                actual == expected,
                "files.{id} SHA-256 mismatch: expected {expected}, got {actual}"
            );
        }
        out.insert(id.to_owned(), bytes);
    }
    Ok(out)
}

fn decode_inline_file_value(val: &Value, id: &str) -> Result<Vec<u8>> {
    match val {
        Value::String(b64) => {
            base64_decode(b64).with_context(|| format!("files.{id}: invalid base64"))
        }
        Value::Object(_) | Value::Array(_) => Ok(serde_json::to_vec(val)?),
        _ => bail!("files.{id} must be a base64 string or JSON document"),
    }
}

// ============================================================================
// Project Configuration Authoring (`audio.configure`, `audio.clear`, `audio.probe`)
// ============================================================================

/// Apply `audio.configure` or `audio.clear` directly to a `Project`.
pub fn apply_audio_edit(project: &mut Project, op: &str, args: &Value) -> Result<Value> {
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
        "audio.configure" => {
            let raw = args
                .get("value")
                .context("audio.configure requires value: object")?;
            let cfg = AudioPluginConfig::from_value(raw).map_err(anyhow::Error::msg)?;
            cfg.validate().map_err(anyhow::Error::msg)?;
            let serialized = serde_json::to_value(&cfg)?;
            project
                .game
                .plugin_configs
                .insert("audio".to_string(), serialized);
            Ok(json!({
                "op": op,
                "level": args["level"],
                "enabled": cfg.enabled,
                "music": cfg.music.is_some(),
                "acoustics": cfg.acoustics.is_some(),
                "zones": cfg.zones.len(),
                "soundscapes": cfg.soundscapes.len(),
                "graphs": cfg.graphs.len(),
                "presets": cfg.presets.len(),
            }))
        }
        "audio.clear" => {
            ensure!(
                project.game.plugin_configs.remove("audio").is_some(),
                "no configured audio plugin config to clear"
            );
            Ok(json!({
                "op": op,
                "level": args["level"],
                "cleared": true,
            }))
        }
        _ => bail!("unknown audio edit {op}"),
    }
}

/// Inspect authored `game.pluginConfigs["audio"]`, entity components, DSP library,
/// ER-85 `play.audio` size diagnostics, and optional spatial zone probe points.
pub fn probe_authored(project: &Project, rev: &str, args: &Value) -> Result<Value> {
    let scoped = engine::levels::scope(project, args)?;
    let cfg = AudioPluginConfig::from_project(&scoped).map_err(anyhow::Error::msg)?;
    let state = AudioState::from_project(&scoped, cfg.clone().unwrap_or_default(), scoped.game.seed)
        .map_err(anyhow::Error::msg)?;

    let lib = crate::dsp_library();
    let dsp_nodes: Vec<String> = lib["nodes"]
        .as_object()
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();

    let play_audio_size = match scoped.game.play.as_ref().map(|p| &p.audio) {
        Some(v) if v.is_object() => {
            let bytes = v.to_string().len();
            let has_graphs = v.get("graphs").is_some();
            let limit = if has_graphs { 128 * 1024 } else { 32 * 1024 };
            let check = world::state_size::check_audio(v);
            json!({
                "present": true,
                "bytes": bytes,
                "limit": limit,
                "ok": check.is_ok(),
                "error": check.err(),
            })
        }
        _ => json!({"present": false, "bytes": 0, "ok": true}),
    };

    let mut out = json!({
        "revision": rev,
        "configured": cfg.is_some(),
        "config": cfg,
        "rooms": state.rooms.len(),
        "portals": state.portals.len(),
        "barriers": state.barriers.len(),
        "emitters": state.emitters.len(),
        "zonesCount": state.zones.len(),
        "dspNodes": dsp_nodes,
        "irPresets": IR_PRESETS,
        "playAudioSize": play_audio_size,
        "limits": {
            "stems": MAX_STEMS,
            "sections": MAX_SECTIONS,
            "rooms": MAX_ROOMS,
            "portals": MAX_PORTALS,
            "barriers": MAX_BARRIERS,
            "emitters": MAX_EMITTERS,
            "zones": MAX_ZONES,
            "soundscapes": MAX_SOUNDSCAPES,
            "listeners": MAX_LISTENERS,
            "sampleRate": crate::RATE,
            "tickSamples": world::audio::TICK,
        },
    });

    if let Some(points) = args.get("points").and_then(Value::as_array) {
        ensure!(
            (1..=256).contains(&points.len()),
            "audio.probe.points expects 1..=256 XYZ points"
        );
        let mut samples = Vec::with_capacity(points.len());
        for (i, p) in points.iter().enumerate() {
            let pt: [f32; 3] = serde_json::from_value(p.clone())
                .with_context(|| format!("points[{i}] must be [x,y,z]"))?;
            ensure!(
                crate::schema::valid_point3(pt),
                "points[{i}] must be finite within ±100000 m"
            );
            let eval = evaluate_zones(&state.zones, pt);
            let room = detect_room_at(&state.rooms, &state.zones, pt);
            samples.push(json!({
                "point": pt,
                "room": room,
                "activeZone": eval.active_zone,
                "activeSoundscape": eval.active_soundscape,
                "peakSend": eval.peak_send,
                "sends": eval.sends,
            }));
        }
        out["zones"] = Value::Array(samples);
    }

    Ok(out)
}

// ============================================================================
// Zero-Dependency RFC 4648 Base64 Codec
// ============================================================================

const B64_ENC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 { u32::from(chunk[1]) } else { 0 };
        let b2 = if chunk.len() > 2 { u32::from(chunk[2]) } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_ENC[((n >> 18) & 63) as usize] as char);
        out.push(B64_ENC[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            B64_ENC[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            B64_ENC[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

pub fn base64_decode(input: &str) -> Result<Vec<u8>> {
    let cleaned: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    ensure!(
        cleaned.len().is_multiple_of(4),
        "base64 input length must be a multiple of 4"
    );
    let mut out = Vec::with_capacity((cleaned.len() / 4) * 3);
    for chunk in cleaned.chunks_exact(4) {
        let mut vals = [0u8; 4];
        let mut pad = 0usize;
        for (i, &b) in chunk.iter().enumerate() {
            if b == b'=' {
                ensure!(i >= 2, "invalid base64 padding position");
                pad += 1;
                vals[i] = 0;
            } else {
                ensure!(pad == 0, "non-padding byte after base64 '='");
                vals[i] = match b {
                    b'A'..=b'Z' => b - b'A',
                    b'a'..=b'z' => b - b'a' + 26,
                    b'0'..=b'9' => b - b'0' + 52,
                    b'+' => 62,
                    b'/' => 63,
                    _ => bail!("invalid base64 character"),
                };
            }
        }
        let n = (u32::from(vals[0]) << 18)
            | (u32::from(vals[1]) << 12)
            | (u32::from(vals[2]) << 6)
            | u32::from(vals[3]);
        out.push(((n >> 16) & 0xff) as u8);
        if pad < 2 {
            out.push(((n >> 8) & 0xff) as u8);
        }
        if pad == 0 {
            out.push((n & 0xff) as u8);
        }
    }
    Ok(out)
}
