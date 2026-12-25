//! Unified authoring and cooker plugin (`AtmospherePlugin: AuthorPlugin`).
//!
//! Unifies ALL 7 legacy cooker tools (`atmosphere.describe`, `atmosphere.create`,
//! `atmosphere.edit`, `atmosphere.validate`, `atmosphere.frames`, `atmosphere.compile`,
//! `atmosphere.timeline`), embeds the built-in `harbour`, `mountain`, and `thunder`
//! presets, and adds native project authoring & query commands (`atmosphere.configure`,
//! `atmosphere.clear`, `atmosphere.inspect`, `atmosphere.sample`, `atmosphere.query`,
//! plus `scene.patch` ops).

use crate::AtmospherePlugin;
use crate::schema::{
    AtmosphereConfig, CAP, CloudVolumeComponent, LightningAnchorComponent, MAX_GRID_AXIS,
    MAX_GRID_CELLS, STORM_GPU_BYTES, SurfaceReceiverComponent, TRAVEL_GPU_BYTES, U24,
    WeatherRegionComponent, read_entity_component_raw,
};
use crate::sim::AtmosphereState;
use anyhow::{Context, Result, ensure};
use engine::error::Args;
use engine::plugin::{AuthorCtx, AuthorPlugin, CommandDef, CommandRegistry, SchemaDef, SchemaRegistry};
use glam::Vec3;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use world::plugin::services::{AtmosphereField, LightFeed};
use world::{Project, Run};

pub const PRESET_HARBOUR: &str = include_str!("../presets/harbour.json");
pub const PRESET_MOUNTAIN: &str = include_str!("../presets/mountain.json");
pub const PRESET_THUNDER_AUDIO: &str = include_str!("../presets/thunder.json");

const LAST: u64 = U24 as u64;
const DOC: usize = 64 * 1024 * 1024;
type Check<T> = std::result::Result<T, String>;

const REGION_BITS: &str = "density extinction wind coverage rain snow direct ambient hail gust turbulence scale period center radii shape rotation priority fade";
const CLOUD_BITS: &str = "center extent shape seed coverage density anvil erosion softness deformation drift shadow procedural layer";
const SURFACE_BITS: &str = "center radii rotation wetness standing snowCover shelter";

// ============================================================================
// AuthorPlugin Implementation
// ============================================================================

impl AuthorPlugin for AtmospherePlugin {
    fn id(&self) -> world::plugin::PluginId {
        "atmosphere"
    }

    fn register_commands(&self, reg: &mut CommandRegistry) -> Result<()> {
        register_cooker_commands(reg)?;
        register_project_commands(reg)?;
        reg.in_patch(&["atmosphere.configure", "atmosphere.clear"])
    }

    fn register_schemas(&self, reg: &mut SchemaRegistry) -> Result<()> {
        reg.register(SchemaDef {
            name: WeatherRegionComponent::COMPONENT_NAME,
            plugin: "atmosphere",
            summary: WeatherRegionComponent::COMPONENT_SUMMARY,
            schema: WeatherRegionComponent::component_schema(),
        })?;
        reg.register(SchemaDef {
            name: CloudVolumeComponent::COMPONENT_NAME,
            plugin: "atmosphere",
            summary: CloudVolumeComponent::COMPONENT_SUMMARY,
            schema: CloudVolumeComponent::component_schema(),
        })?;
        reg.register(SchemaDef {
            name: SurfaceReceiverComponent::COMPONENT_NAME,
            plugin: "atmosphere",
            summary: SurfaceReceiverComponent::COMPONENT_SUMMARY,
            schema: SurfaceReceiverComponent::component_schema(),
        })?;
        reg.register(SchemaDef {
            name: LightningAnchorComponent::COMPONENT_NAME,
            plugin: "atmosphere",
            summary: LightningAnchorComponent::COMPONENT_SUMMARY,
            schema: LightningAnchorComponent::component_schema(),
        })?;
        Ok(())
    }

    fn validate_project(&self, project: &Project, issues: &mut Vec<Value>) {
        for issue in AtmosphereConfig::validate_project_issues(project) {
            issues.push(json!({
                "rule": issue.rule,
                "path": issue.path,
                "message": issue.message,
            }));
        }
    }

    fn patch_op(&self, op: &str, step: &Value, project: &mut Project) -> Option<Result<()>> {
        match op {
            "atmosphere.configure" | "atmosphere.clear" => {
                Some(apply_atmosphere_edit(project, op, step).map(|_| ()))
            }
            _ => None,
        }
    }
}

/// Register the 7 `atmosphere.*` weather-deck cooker commands (`describe`, `create`,
/// `edit`, `validate`, `frames`, `compile`, `timeline`).
pub fn register_cooker_commands(reg: &mut CommandRegistry) -> Result<()> {
    reg.register(CommandDef {
        name: "atmosphere.describe",
        domain: "atmosphere",
        grant: "",
        effect: "read",
        signature: "section?",
        result: "schema presets:array tools:object limits:object",
        summary: "List weather decks, track semantics, units, thunder audio preset, and public field bounds.",
        handler: Arc::new(|_ctx, args| cook_handle("describe", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "atmosphere.create",
        domain: "atmosphere",
        grant: "",
        effect: "read",
        signature: "preset patch?:object",
        result: "report:object source:object",
        summary: "Create editable weather deck from harbour or mountain preset with optional JSON patch.",
        handler: Arc::new(|_ctx, args| cook_handle("create", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "atmosphere.edit",
        domain: "atmosphere",
        grant: "",
        effect: "read",
        signature: "source:object patch?:object appendTrack?:object appendStrike?:object",
        result: "report:object source:object",
        summary: "Edit an atmosphere weather deck with patch, appendTrack, or appendStrike and advance version.",
        handler: Arc::new(|_ctx, args| cook_handle("edit", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "atmosphere.validate",
        domain: "atmosphere",
        grant: "",
        effect: "read",
        signature: "source:object",
        result: "name version gridCells requestedFieldBytes tracks strikes sourceBytes canonicalSha256",
        summary: "Validate an atmosphere weather deck against wire ranges, grid limits, and track constraints.",
        handler: Arc::new(|_ctx, args| cook_handle("validate", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "atmosphere.frames",
        domain: "atmosphere",
        grant: "",
        effect: "read",
        signature: "source:object ticks:array",
        result: "report:object frames:object",
        summary: "Sample authored weather deck values at 1 to 16 explicit ticks with track interruption and switchTick semantics.",
        handler: Arc::new(|_ctx, args| cook_handle("frames", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "atmosphere.compile",
        domain: "atmosphere",
        grant: "",
        effect: "read",
        signature: "source:object start?:integer count?:integer listener?:array layers?:integer",
        result: "report:object commands:object pluginConfig:object",
        summary: "Compile 1 to 64 ticks of ordered atmosphere Psychoscript requests and a ready game.pluginConfigs.atmosphere config.",
        handler: Arc::new(|_ctx, args| cook_handle("compile", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "atmosphere.timeline",
        domain: "atmosphere",
        grant: "",
        effect: "read",
        signature: "source:object listener?:array",
        result: "report:object timeline:object",
        summary: "Forecast lightning onset, guest thunder tick, 48 kHz sample offsets, and range to a fixed listener.",
        handler: Arc::new(|_ctx, args| cook_handle("timeline", args).map_err(anyhow::Error::msg)),
    })?;
    Ok(())
}

/// Register the 5 project-level `atmosphere.*` authoring & query commands.
pub fn register_project_commands(reg: &mut CommandRegistry) -> Result<()> {
    reg.register(CommandDef {
        name: "atmosphere.configure",
        domain: "atmosphere",
        grant: "stage",
        effect: "edit",
        signature: "base level? value:object",
        result: "revision details:object",
        summary: "Set game.pluginConfigs.atmosphere with local regions, clouds, surfaces, strikes, preset, or optics/skyClouds.",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            ctx.edit("atmosphere.configure", args, |proj| {
                apply_atmosphere_edit(proj, "atmosphere.configure", args)
            })
        }),
    })?;
    reg.register(CommandDef {
        name: "atmosphere.clear",
        domain: "atmosphere",
        grant: "stage",
        effect: "edit",
        signature: "base level?",
        result: "revision details:object",
        summary: "Clear game.pluginConfigs.atmosphere so the scene uses core baseline weather with zero atmosphere plugin cost.",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            ctx.edit("atmosphere.clear", args, |proj| {
                apply_atmosphere_edit(proj, "atmosphere.clear", args)
            })
        }),
    })?;
    reg.register(CommandDef {
        name: "atmosphere.inspect",
        domain: "atmosphere",
        grant: "read",
        effect: "read",
        signature: "revision? level?",
        result: "revision configured:boolean active:boolean limits:object",
        summary: "Inspect authored game.pluginConfigs.atmosphere, entity atmosphere components, and engine limits.",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            let (rev, proj) = ctx.read_project(args.opt("revision"))?;
            inspect_authored(&proj, &rev)
        }),
    })?;
    reg.register(CommandDef {
        name: "atmosphere.sample",
        domain: "atmosphere",
        grant: "read",
        effect: "read",
        signature: "revision? tick?:integer points:array",
        result: "revision tick:integer samples:array",
        summary: "Sample world XYZ points against the authored atmosphere configuration at a fixed tick.",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            let (rev, proj) = ctx.read_project(args.opt("revision"))?;
            sample_authored(&proj, &rev, args)
        }),
    })?;
    reg.register(CommandDef {
        name: "atmosphere.query",
        domain: "atmosphere",
        grant: "execute",
        effect: "read",
        signature: "run points:array",
        result: "tick:integer samples:array lights:array status:object",
        summary: "Sample world XYZ points and active lightning lights against a live run's atmosphere state.",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            let run_id = args.text("run")?;
            let (_rev, run) = ctx.inspect_run(run_id)?;
            query_live(&run, args)
        }),
    })?;
    Ok(())
}

// ============================================================================
// Project Authoring & Query Operations
// ============================================================================

pub fn apply_atmosphere_edit(project: &mut Project, op: &str, args: &Value) -> Result<Value> {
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
        "atmosphere.configure" => {
            let raw = args
                .get("value")
                .context("atmosphere.configure requires value: object")?;
            let cfg = AtmosphereConfig::from_value(raw).map_err(anyhow::Error::msg)?;
            cfg.validate().map_err(anyhow::Error::msg)?;
            let serialized = serde_json::to_value(&cfg)?;
            project
                .game
                .plugin_configs
                .insert("atmosphere".to_string(), serialized);
            let issues = AtmosphereConfig::validate_project_issues(project);
            ensure!(
                issues.is_empty(),
                "atmosphere config invalid for project: {}",
                issues[0].message
            );
            Ok(json!({
                "op": op,
                "active": cfg.active,
                "preset": cfg.preset,
                "regions": cfg.regions.len(),
                "clouds": cfg.clouds.len(),
                "surfaces": cfg.surfaces.len(),
                "strikes": cfg.strikes.len(),
            }))
        }
        "atmosphere.clear" => {
            let removed = project.game.plugin_configs.remove("atmosphere").is_some();
            ensure!(removed, "game.pluginConfigs.atmosphere is not configured");
            Ok(json!({ "op": op, "cleared": true }))
        }
        _ => anyhow::bail!("unsupported atmosphere edit op {op}"),
    }
}

pub fn inspect_authored(project: &Project, revision: &str) -> Result<Value> {
    let config = AtmosphereConfig::from_project(project).map_err(anyhow::Error::msg)?;
    let mut region_entities = Vec::new();
    let mut cloud_entities = Vec::new();
    let mut surface_entities = Vec::new();
    let mut lightning_entities = Vec::new();
    for entity in &project.scene.entities {
        if read_entity_component_raw(entity, "WeatherRegion").is_some() {
            region_entities.push(entity.id.clone());
        }
        if read_entity_component_raw(entity, "CloudVolume").is_some() {
            cloud_entities.push(entity.id.clone());
        }
        if read_entity_component_raw(entity, "SurfaceReceiver").is_some() {
            surface_entities.push(entity.id.clone());
        }
        if read_entity_component_raw(entity, "LightningAnchor").is_some() {
            lightning_entities.push(entity.id.clone());
        }
    }
    Ok(json!({
        "revision": revision,
        "configured": config.is_some(),
        "active": AtmosphereConfig::is_project_active(project),
        "config": config,
        "entities": {
            "weatherRegions": region_entities,
            "cloudVolumes": cloud_entities,
            "surfaceReceivers": surface_entities,
            "lightningAnchors": lightning_entities,
        },
        "limits": {
            "maxRegions": CAP,
            "maxClouds": CAP,
            "maxSurfaces": CAP,
            "maxStrikes": CAP,
            "maxGridCells": MAX_GRID_CELLS,
            "stormGpuBytes": STORM_GPU_BYTES,
            "travelGpuBytes": TRAVEL_GPU_BYTES,
        }
    }))
}

fn parse_points(args: &Value) -> Result<Vec<[f32; 3]>> {
    let arr = args
        .get("points")
        .and_then(Value::as_array)
        .context("points must be a non-empty array of XYZ coordinates")?;
    ensure!(
        !arr.is_empty() && arr.len() <= world::budgets::SAFE_MAX_COUNT,
        "points expects at least 1 entry"
    );
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let p: [f32; 3] = serde_json::from_value(item.clone())
            .context("each point must be [x, y, z] metres")?;
        ensure!(
            p.iter().all(|c| c.is_finite() && c.abs() <= 100_000.0),
            "point coordinates must be finite within ±100000 m"
        );
        out.push(p);
    }
    Ok(out)
}

fn sample_to_json(state: &AtmosphereState, pt: [f32; 3], seconds: f32) -> Value {
    let s = state.sample(Vec3::from_array(pt), seconds);
    let r = state.evaluate_at(pt, seconds, false);
    json!({
        "point": pt,
        "wind": s.wind.to_array(),
        "mean": r.mean,
        "gust": r.gust,
        "flow": r.flow,
        "rain": s.rain,
        "snow": s.snow,
        "hail": r.hail,
        "clouds": s.clouds,
        "fog": s.fog,
        "density": r.density,
        "extinction": r.extinction,
        "direct": r.direct,
        "ambient": r.ambient,
        "cloudDensity": s.cloud_density,
        "shadow": r.shadow,
        "wetness": s.wetness,
        "standing": r.standing,
        "snowCover": s.snow_cover,
        "sheltered": r.sheltered != 0,
        "sun": s.sun.to_array(),
        "sunStrength": s.sun_strength,
    })
}

pub fn sample_authored(project: &Project, revision: &str, args: &Value) -> Result<Value> {
    let points = parse_points(args)?;
    let tick = args.get("tick").and_then(Value::as_u64).unwrap_or(0) as u32;
    let seconds = tick as f32 / 60.0;
    let cfg = AtmosphereConfig::from_project(project)
        .map_err(anyhow::Error::msg)?
        .unwrap_or_default();
    let mut state = AtmosphereState::from_project(project, &cfg).map_err(anyhow::Error::msg)?;
    state.tick = tick;
    state.sync_packet_header(tick);
    state.update_strikes(tick);
    state.update_bolts();

    let samples: Vec<Value> = points
        .into_iter()
        .map(|pt| sample_to_json(&state, pt, seconds))
        .collect();
    Ok(json!({
        "revision": revision,
        "tick": tick,
        "seconds": seconds,
        "active": state.active,
        "samples": samples,
    }))
}

pub fn query_live(run: &Run, args: &Value) -> Result<Value> {
    let points = parse_points(args)?;
    let tick = run.state.tick;
    let seconds = tick as f32 / 60.0;
    if let Some(state) = run
        .plugin_state("atmosphere")
        .and_then(|s| s.as_any().downcast_ref::<AtmosphereState>())
    {
        let samples: Vec<Value> = points
            .into_iter()
            .map(|pt| sample_to_json(state, pt, seconds))
            .collect();
        let mut lights = Vec::new();
        state.collect_lights(&mut lights);
        let light_rows: Vec<Value> = lights
            .into_iter()
            .map(|l| {
                json!({
                    "id": l.id,
                    "priority": l.priority,
                    "position": l.position.to_array(),
                    "radius": l.radius,
                    "color": l.color.to_array(),
                    "lumens": l.lumens,
                    "previousLumens": l.previous_lumens,
                    "scattering": l.scattering,
                })
            })
            .collect();
        Ok(json!({
            "tick": tick,
            "active": state.active,
            "samples": samples,
            "lights": light_rows,
            "status": state.status_query(),
            "budget": state.budget_query(),
        }))
    } else {
        Ok(json!({
            "tick": tick,
            "active": false,
            "samples": points.into_iter().map(|pt| json!({"point": pt, "active": false})).collect::<Vec<_>>(),
            "lights": [],
            "status": Value::Null,
            "budget": Value::Null,
        }))
    }
}

// ============================================================================
// Cooker Tools (Ported from plugins/atmosphere/cook/{tool,direction,validate}.rs)
// ============================================================================

fn fail(path: &str, detail: &str) -> String {
    format!("atmosphere.{path} — {detail}")
}

fn check(pass: bool, path: &str, detail: &str) -> Check<()> {
    if pass {
        Ok(())
    } else {
        Err(fail(path, detail))
    }
}

fn obj<'a>(v: &'a Value, p: &str) -> Check<&'a serde_json::Map<String, Value>> {
    v.as_object().ok_or_else(|| fail(p, "expected an object"))
}

fn list<'a>(v: &'a Value, p: &str, min: usize, max: usize) -> Check<&'a [Value]> {
    v.as_array()
        .filter(|a| (min..=max).contains(&a.len()))
        .map(Vec::as_slice)
        .ok_or_else(|| fail(p, &format!("expected {min}..{max} entries")))
}

fn fields(v: &Value, p: &str, names: &str) -> Check<()> {
    for k in obj(v, p)?.keys() {
        check(
            names.split_whitespace().any(|s| s == k),
            &format!("{p}.{k}"),
            "unrecognized property",
        )?;
    }
    Ok(())
}

fn number(v: &Value, p: &str, lo: f64, hi: f64) -> Check<f64> {
    v.as_f64()
        .filter(|x| (lo..=hi).contains(x))
        .ok_or_else(|| fail(p, &format!("expected {lo}..{hi}")))
}

fn integer(v: &Value, p: &str, min: u64, max: u64) -> Check<u64> {
    v.as_u64()
        .filter(|n| (min..=max).contains(n))
        .ok_or_else(|| fail(p, &format!("expected integer {min}..{max}")))
}

fn xyz(v: &Value, p: &str, lo: f64, hi: f64) -> Check<[f64; 3]> {
    let a = list(v, p, 3, 3)?;
    Ok([
        number(&a[0], p, lo, hi)?,
        number(&a[1], p, lo, hi)?,
        number(&a[2], p, lo, hi)?,
    ])
}

fn short(v: &Value, p: &str) -> Check<()> {
    let s = v.as_str().ok_or_else(|| fail(p, "expected a string"))?;
    check(
        s.len() <= 40
            && s.as_bytes()
                .first()
                .is_some_and(|c| c.is_ascii_alphabetic())
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')),
        p,
        "use 1..40 letters, digits, hyphens or underscores, with a letter first",
    )
}

pub fn preset_deck(name: &str) -> Check<Value> {
    let raw = match name {
        "harbour" => PRESET_HARBOUR,
        "mountain" => PRESET_MOUNTAIN,
        _ => return Err(fail("preset", "expected harbour or mountain")),
    };
    serde_json::from_str(raw).map_err(|e| e.to_string())
}

pub fn thunder_audio_preset() -> Value {
    serde_json::from_str(PRESET_THUNDER_AUDIO).expect("valid embedded thunder.json")
}

fn tools_metadata() -> Value {
    json!({
        "describe": {
            "description": "List weather decks, track semantics, units and examples. Use section to inspect public field bounds.",
            "example": {"section": "region"}
        },
        "create": {
            "description": "Create editable weather from harbour or mountain. Optional patch merges objects and replaces arrays.",
            "example": {"preset": "harbour"}
        },
        "edit": {
            "description": "Supply source and one or more of patch, appendTrack or appendStrike. Merge nested fields, replace arrays and insert new tracks in stable tick order. Advance version once.",
            "example": {"patch": {"audio": {"timing": "sample"}, "region": {"rain": 0.48}}}
        },
        "validate": {
            "description": "Check source against public wire ranges and weather direction constraints. Report source digest, requested grid, track and strike counts.",
            "example": {}
        },
        "frames": {
            "description": "Sample authored values at 1 to 16 explicit ticks in any order before simulation, feedback or deposition. Tick 0 is allowed.",
            "example": {"ticks": [1, 601, 1201, 1202]}
        },
        "compile": {
            "description": "Return the ordered atmosphere commands for 1 to 64 fixed ticks with optional fixed listener and layers plus a compiled pluginConfig.",
            "example": {"start": 1, "count": 3, "listener": [0, 2, 0]}
        },
        "timeline": {
            "description": "Forecast lightning, onset and travel time to a fixed listener. Report likely late cues and 48 kHz offsets.",
            "example": {"listener": [12, 2, 0]}
        }
    })
}

fn wire_schema() -> Value {
    json!({
        "configure": {
            "center": {"default": [0, 40, 0], "max": 100000, "min": -100000, "type": "vec3"},
            "effects": {"default": 63, "max": 63, "min": 0, "type": "u32"},
            "fade": {"default": 0, "max": 100000, "min": 0, "type": "f32"},
            "flashGain": {"default": 1, "max": 1, "min": 0, "type": "f32"},
            "lanes": {"default": 251, "max": 255, "min": 1, "type": "u32"},
            "layers": {"default": 1, "max": 2, "min": 1, "type": "u32"},
            "resolution": {"default": [7, 5, 7], "max": MAX_GRID_AXIS, "min": 1, "type": "vec3"},
            "seed": {"default": 73, "max": 16777215, "min": 0, "type": "u32"},
            "span": {"default": [800, 240, 600], "max": 200000, "min": 0.01, "type": "vec3"},
            "windAxis": {"default": [0, 0, 0], "max": 1, "min": -1, "type": "vec3"}
        },
        "setCloud": {
            "anvil": {"default": 0, "max": 1, "min": 0, "type": "f32"},
            "center": {"default": [0, 0, 0], "max": 100000, "min": -100000, "type": "vec3"},
            "coverage": {"default": 0.85, "max": 1, "min": 0, "type": "f32"},
            "deformation": {"default": 0.1, "max": 1, "min": 0, "type": "f32"},
            "density": {"default": 1, "max": 4, "min": 0, "type": "f32"},
            "drift": {"default": [0, 0, 0], "max": 120, "min": -120, "type": "vec3"},
            "erosion": {"default": 0.25, "max": 1, "min": 0, "type": "f32"},
            "extent": {"default": [100, 40, 100], "max": 100000, "min": 0, "type": "vec3"},
            "id": {"max": 16777215, "min": 1, "type": "u32"},
            "layer": {"default": 1, "max": 2, "min": 1, "type": "u32"},
            "mask": {"default": 0, "max": 16383, "min": 0, "type": "u32"},
            "procedural": {"default": false, "type": "bool"},
            "seed": {"default": 9, "max": 16777215, "min": 0, "type": "u32"},
            "shadow": {"default": 0.55, "max": 1, "min": 0, "type": "f32"},
            "shape": {"default": 3, "max": 4, "min": 1, "type": "u32"},
            "softness": {"default": 0.2, "max": 1, "min": 0, "type": "f32"}
        },
        "setFlow": {
            "axis": {"default": [0, 1, 0], "max": 1, "min": -1, "type": "vec3"},
            "falloff": {"default": 1, "max": 20, "min": 0.05, "type": "f32"},
            "id": {"max": 16777215, "min": 1, "type": "u32"},
            "radial": {"default": 0, "max": 120, "min": -120, "type": "f32"},
            "radius": {"default": 50, "max": 100000, "min": 0, "type": "f32"},
            "swirl": {"default": 0, "max": 120, "min": -120, "type": "f32"}
        },
        "setPrecip": {
            "id": {"default": 0, "max": 16777215, "min": 0, "type": "u32"},
            "impact": {"default": 1, "max": 1, "min": 0, "type": "f32"},
            "response": {"default": [0.8, 1, 0.35], "max": 4, "min": 0, "type": "vec3"},
            "size": {"default": [0.025, 0.05, 0.04], "max": 2, "min": 0.0001, "type": "vec3"},
            "speed": {"default": [8, 2, 12], "max": 200, "min": 0.01, "type": "vec3"},
            "splash": {"default": 1, "max": 1, "min": 0, "type": "f32"}
        },
        "setRegion": {
            "ambient": {"default": 1, "max": 4, "min": 0, "type": "f32"},
            "center": {"default": [0, 0, 0], "max": 100000, "min": -100000, "type": "vec3"},
            "clear": {"default": 0, "max": 8191, "min": 0, "type": "u32"},
            "coverage": {"default": 0, "max": 1, "min": 0, "type": "f32"},
            "density": {"default": 1, "max": 4, "min": 0, "type": "f32"},
            "direct": {"default": 1, "max": 4, "min": 0, "type": "f32"},
            "extinction": {"default": 0, "max": 1, "min": 0, "type": "f32"},
            "fade": {"default": 0, "max": 100000, "min": 0, "type": "f32"},
            "gust": {"default": [0, 0, 0], "max": 120, "min": -120, "type": "vec3"},
            "hail": {"default": 0, "max": 1, "min": 0, "type": "f32"},
            "id": {"default": 0, "max": 16777215, "min": 0, "type": "u32"},
            "mask": {"default": 0, "max": 524287, "min": 0, "type": "u32"},
            "period": {"default": 6, "max": 3600, "min": 0.05, "type": "f32"},
            "priority": {"default": 0, "max": 32767, "min": -32768, "type": "i32"},
            "radii": {"default": [50, 50, 50], "max": 100000, "min": 0, "type": "vec3"},
            "rain": {"default": 0, "max": 1, "min": 0, "type": "f32"},
            "rotation": {"type": "quat"},
            "scale": {"default": 50, "max": 100000, "min": 0.1, "type": "f32"},
            "shape": {"default": 1, "max": 3, "min": 1, "type": "u32"},
            "snow": {"default": 0, "max": 1, "min": 0, "type": "f32"},
            "turbulence": {"default": 0, "max": 120, "min": 0, "type": "f32"},
            "wind": {"default": [0, 0, 0], "max": 120, "min": -120, "type": "vec3"}
        },
        "setSurface": {
            "center": {"default": [0, 0, 0], "max": 100000, "min": -100000, "type": "vec3"},
            "id": {"max": 16777215, "min": 1, "type": "u32"},
            "mask": {"default": 0, "max": 127, "min": 0, "type": "u32"},
            "radii": {"default": [50, 50, 50], "max": 100000, "min": 0, "type": "vec3"},
            "rotation": {"type": "quat"},
            "shelter": {"default": false, "type": "bool"},
            "snowCover": {"default": 0, "max": 1, "min": 0, "type": "f32"},
            "standing": {"default": 0, "max": 1, "min": 0, "type": "f32"},
            "wetness": {"default": 0, "max": 1, "min": 0, "type": "f32"}
        },
        "strike": {
            "attack": {"default": 1, "max": 3600, "min": 0, "type": "u32"},
            "cue": {"default": 0, "max": 16777215, "min": 0, "type": "u32"},
            "decay": {"default": 15, "max": 3600, "min": 1, "type": "u32"},
            "height": {"default": 80, "max": 100000, "min": 0.01, "type": "f32"},
            "id": {"max": 16777215, "min": 1, "type": "u32"},
            "intensity": {"default": 1, "max": 1, "min": 0, "type": "f32"},
            "lightLumens": {"default": 0, "max": 200000, "min": 0, "type": "f32"},
            "lightRadius": {"default": 32, "max": 100, "min": 0.1, "type": "f32"},
            "listener": {"default": [0, 0, 0], "max": 100000, "min": -100000, "type": "vec3"},
            "point": {"default": [0, 0, 0], "max": 100000, "min": -100000, "type": "vec3"},
            "seed": {"default": 9, "max": 16777215, "min": 0, "type": "u32"},
            "speed": {"default": 343, "max": 10000, "min": 1, "type": "f32"},
            "startTick": {"default": 0, "max": 16777215, "min": 0, "type": "u32"}
        }
    })
}

fn section_method(section: &str) -> Check<&'static str> {
    Ok(match section {
        "configure" => "configure",
        "region" => "setRegion",
        "precip" => "setPrecip",
        "flow" => "setFlow",
        "cloud" | "upper" => "setCloud",
        "open" | "shed" | "covered" => "setSurface",
        "strikes" => "strike",
        "audio" | "rates" => "",
        _ => return Err(fail(section, "unknown weather section")),
    })
}

fn section_description(section: &str, wire: &Value) -> Check<Value> {
    let m = section_method(section)?;
    let mut f = match section {
        "audio" => json!({
            "cue": {"type": "name"},
            "code": {"type": "u32", "min": 0, "max": LAST},
            "range": {"type": "f32", "min": 0.1, "max": 10000},
            "gain": {"type": "f32", "min": 0, "max": 4},
            "speed": wire["strike"]["speed"],
            "timing": {"enum": ["tick", "sample"]}
        }),
        "rates" => json!({
            "rain": "per second",
            "drying": "per second",
            "ponding": "per second",
            "runoff": "per second",
            "snow": "per second",
            "melt": "per second"
        }),
        _ => wire[m].clone(),
    };
    let row = f.as_object_mut().unwrap();
    for k in ["mask", "clear"] {
        row.remove(k);
    }
    if section == "strikes" {
        for k in ["listener", "speed", "cue"] {
            row.remove(k);
        }
        row.insert(
            "issue".to_string(),
            json!({"type": "u32", "min": 1, "max": LAST}),
        );
    }
    if matches!(section, "cloud" | "upper" | "region") {
        row.insert("active".to_string(), json!({"type": "bool"}));
    }
    if let Some(v) = row.get_mut("id") {
        v["min"] = json!(1);
    }
    for k in ["radius", "radii", "extent"] {
        if let Some(v) = row.get_mut(k) {
            v["min"] = json!(0.001);
        }
    }
    Ok(f)
}

fn required_keys(section: &str) -> &'static str {
    match section {
        "configure" => "center span resolution fade lanes windAxis effects flashGain layers seed",
        "region" => "id active center radii shape fade",
        "cloud" | "upper" => "id center extent layer",
        "flow" => "axis radius radial swirl falloff",
        "precip" => "size speed response impact splash",
        "rates" => "rain drying ponding runoff snow melt",
        "audio" => "cue code range gain speed timing",
        "strikes" => "id issue point",
        _ => "id center radii",
    }
}

fn wire_value(path: &str, v: &Value, spec: &Value) -> Check<()> {
    let kind = spec["type"].as_str().unwrap_or_default();
    let min = spec["min"].as_f64().unwrap_or(0.0);
    let max = spec["max"].as_f64().unwrap_or(0.0);
    match kind {
        "u32" => {
            integer(v, path, min as u64, max as u64)?;
        }
        "i32" => {
            check(
                v.as_i64()
                    .is_some_and(|n| (min as i64..=max as i64).contains(&n)),
                path,
                "integer out of range",
            )?;
        }
        "f32" => {
            number(v, path, min, max)?;
        }
        "vec3" => {
            xyz(v, path, min, max)?;
        }
        "bool" => check(v.is_boolean(), path, "expected a boolean")?,
        "quat" => {
            let mut n = 0.0;
            for a in list(v, path, 4, 4)? {
                n += number(a, path, -1.0, 1.0)?.powi(2);
            }
            check(
                (n - 1.0).abs() <= 1e-4,
                path,
                "use a normalized XYZW quaternion",
            )?;
        }
        _ => return Err(fail(path, "unknown field type")),
    }
    Ok(())
}

fn validate_value(section: &str, k: &str, v: &Value, wire: &Value) -> Check<()> {
    let path = format!("{section}.{k}");
    match (section, k) {
        ("audio", "timing") => check(
            matches!(v.as_str(), Some("tick" | "sample")),
            &path,
            "expected tick or sample",
        )?,
        ("audio", "cue") => short(v, &path)?,
        ("audio", "range") => {
            number(v, &path, 0.1, 10_000.0)?;
        }
        ("audio", "speed") => {
            number(v, &path, 1.0, 10_000.0)?;
        }
        ("audio", "gain") => {
            number(v, &path, 0.0, 4.0)?;
        }
        ("audio", "code") => {
            integer(v, &path, 0, LAST)?;
        }
        ("rates", "rain" | "drying" | "ponding" | "runoff" | "snow" | "melt") => {
            number(v, &path, 0.0, 1e4)?;
        }
        ("strikes", "issue") => {
            integer(v, &path, 1, LAST)?;
        }
        ("strikes", "speed" | "cue" | "listener") | (_, "mask" | "clear") => {
            return Err(fail(&path, "managed by the director"));
        }
        ("region" | "cloud" | "upper", "active") => {
            check(v.is_boolean(), &path, "expected a boolean")?;
        }
        _ => {
            let rule = wire[section_method(section)?]
                .get(k)
                .ok_or_else(|| fail(&path, "unknown field"))?;
            wire_value(&path, v, rule)?;
            if k == "id" {
                integer(v, &path, 1, LAST)?;
            }
            if matches!(k, "radii" | "extent") {
                xyz(v, &path, 0.001, 1e5)?;
            }
            if k == "radius" {
                number(v, &path, 0.001, 1e5)?;
            }
        }
    }
    Ok(())
}

fn validate_section(name: &str, data: &Value, wire: &Value) -> Check<()> {
    let object = obj(data, name)?;
    for k in required_keys(name).split_whitespace() {
        check(
            object.contains_key(k),
            &format!("{name}.{k}"),
            "missing required value",
        )?;
    }
    for (k, v) in object {
        validate_value(name, k, v, wire)?;
    }
    Ok(())
}

fn validate_axis(v: &Value, path: &str) -> Check<()> {
    let x = xyz(v, path, -1.0, 1.0)?;
    check(
        x.iter().map(|n| n * n).sum::<f64>() > 1e-10,
        path,
        "axis must be nonzero",
    )
}

fn validate_together(data: &Value) -> Check<()> {
    let region = &data["region"];
    let radii = xyz(&region["radii"], "region.radii", 0.001, 100_000.0)?;
    let limit = if region["shape"].as_u64() == Some(2) {
        radii[0]
    } else {
        radii.into_iter().fold(f64::INFINITY, f64::min)
    };
    check(
        region["fade"].as_f64().unwrap() <= limit,
        "region.fade",
        "fade exceeds the smallest active radius",
    )?;
    check(
        data["cloud"]["id"] != data["upper"]["id"],
        "upper.id",
        "cloud IDs must differ",
    )?;
    if let Some(v) = data.get("flow") {
        validate_axis(&v["axis"], "flow.axis")?;
    }
    Ok(())
}

fn validate_grid(cfg: &Value) -> Check<u64> {
    let span = xyz(&cfg["span"], "configure.span", 0.01, 2e5)?;
    let center = xyz(&cfg["center"], "configure.center", -1e5, 1e5)?;
    let mut total: u64 = 1;
    for i in 0..3 {
        let n = integer(
            &cfg["resolution"][i],
            "configure.resolution",
            1,
            MAX_GRID_AXIS as u64,
        )?;
        total = total.saturating_mul(n);
        let c = center[i] as f32;
        let h = span[i] as f32 * 0.5;
        let (lo, hi) = (c - h, c + h);
        check(
            lo >= -1e5 && hi <= 1e5 && hi - lo >= 0.01,
            "configure.span",
            "outside field limits or too narrow at guest precision",
        )?;
        let fade = cfg["fade"].as_f64().unwrap() as f32;
        check(
            fade <= h.min((hi - lo) * 0.5),
            "configure.fade",
            "must fit half the shortest span",
        )?;
    }
    check(
        total <= MAX_GRID_CELLS as u64,
        "configure.resolution",
        &format!("more than {MAX_GRID_CELLS} cells"),
    )?;
    if cfg["lanes"].as_u64().unwrap() & 4 != 0 {
        validate_axis(&cfg["windAxis"], "configure.windAxis")?;
    }
    Ok(total)
}

fn validate_tracks(d: &Value, wire: &Value) -> Check<()> {
    let discrete = list(&d["discrete"], "discrete", 1, 32)?;
    for k in discrete {
        short(k, "discrete")?;
    }
    for name in [
        "id",
        "active",
        "shape",
        "seed",
        "procedural",
        "layer",
        "priority",
        "shelter",
        "cue",
        "code",
        "timing",
    ] {
        check(
            discrete.iter().any(|x| x == name),
            "discrete",
            &format!("missing field {name}"),
        )?;
    }
    let mut previous = 0;
    let mut count = 0usize;
    for (i, track) in list(&d["tracks"], "tracks", 0, world::budgets::SAFE_MAX_COUNT)?
        .iter()
        .enumerate()
    {
        let p = format!("tracks[{i}]");
        fields(track, &p, "section start ticks ease fields switchTick")?;
        let s = track["section"].as_str().unwrap_or_default();
        check(
            matches!(
                s,
                "cloud" | "upper" | "region" | "precip" | "flow" | "rates" | "audio"
            ) && d.get(s).is_some(),
            &p,
            "section cannot be tracked or is missing",
        )?;
        let start = integer(&track["start"], &format!("{p}.start"), previous, LAST)?;
        let duration = integer(&track["ticks"], &format!("{p}.ticks"), 0, LAST - start)?;
        let end = start + duration;
        check(
            if duration == 0 {
                track["ease"] == "cut"
            } else {
                matches!(track["ease"].as_str(), Some("linear" | "smoothstep"))
            },
            &p,
            "use a zero-duration cut or positive linear or smoothstep ramp",
        )?;
        previous = start;
        if let Some(t) = track.get("switchTick") {
            integer(t, &format!("{p}.switchTick"), start, end)?;
        }
        let values = obj(&track["fields"], &p)?;
        count = count.saturating_add(values.len());
        check(
            !values.is_empty() && count <= world::budgets::SAFE_MAX_COUNT,
            &p,
            "require at least one field",
        )?;
        for (k, target) in values {
            let original = d[s]
                .get(k)
                .ok_or_else(|| fail(&format!("{p}.{k}"), "missing base value"))?;
            validate_value(s, k, target, wire)?;
            if discrete.iter().any(|x| x == k) || k == "rotation" {
                check(
                    track.get("switchTick").is_some(),
                    &format!("{p}.switchTick"),
                    "required for a discrete field",
                )?;
            } else {
                check(
                    original.is_number() && target.is_number()
                        || original.is_array() && target.is_array(),
                    &p,
                    "continuous fields must be numeric",
                )?;
            }
        }
    }
    Ok(())
}

struct Curve<'a> {
    start: u64,
    end: u64,
    switch: Option<u64>,
    smooth: bool,
    a: Value,
    b: &'a Value,
}

impl Curve<'_> {
    fn at(&self, t: u64) -> Value {
        if let Some(tick) = self.switch {
            return if t < tick {
                self.a.clone()
            } else {
                self.b.clone()
            };
        }
        if t >= self.end {
            return self.b.clone();
        }
        if t <= self.start {
            return self.a.clone();
        }
        let x = (t - self.start) as f64 / (self.end - self.start) as f64;
        let u = if self.smooth {
            x * x * (3.0 - 2.0 * x)
        } else {
            x
        };
        let mix = |a: &Value, b: &Value| {
            let l = a.as_f64().unwrap();
            json!(l + (b.as_f64().unwrap() - l) * u)
        };
        if let (Some(a), Some(b)) = (self.a.as_array(), self.b.as_array()) {
            Value::Array(a.iter().zip(b).map(|(x, y)| mix(x, y)).collect())
        } else {
            mix(&self.a, self.b)
        }
    }
}

struct Director<'a> {
    data: &'a Value,
    keys: BTreeMap<(&'a str, &'a str), Vec<Curve<'a>>>,
}

impl<'a> Director<'a> {
    fn new(data: &'a Value) -> Self {
        let mut plan = Self {
            data,
            keys: BTreeMap::new(),
        };
        for track in data["tracks"].as_array().unwrap() {
            let section = track["section"].as_str().unwrap();
            let start = track["start"].as_u64().unwrap();
            let end = start + track["ticks"].as_u64().unwrap();
            for (k, target) in track["fields"].as_object().unwrap() {
                let discrete = k == "rotation"
                    || data["discrete"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|x| x == k);
                let stages = plan.keys.entry((section, k)).or_default();
                let from = stages
                    .last()
                    .map(|x| x.at(start))
                    .unwrap_or_else(|| data[section][k].clone());
                stages.push(Curve {
                    start,
                    end,
                    switch: if discrete {
                        track["switchTick"].as_u64()
                    } else {
                        None
                    },
                    smooth: track["ease"] == "smoothstep",
                    a: from,
                    b: target,
                });
            }
        }
        plan
    }

    fn apply(&self, values: &mut Value, t: u64) {
        for (&(section, k), stages) in &self.keys {
            if values.get(section).is_none() {
                continue;
            }
            let n = stages.partition_point(|v| v.start <= t);
            if n != 0 {
                values[section][k] = stages[n - 1].at(t);
            }
        }
    }

    fn frame(&self, t: u64) -> Check<Value> {
        let mut v = Value::Object(serde_json::Map::new());
        for (k, x) in self.data.as_object().unwrap() {
            if !matches!(k.as_str(), "tracks" | "discrete" | "strikes") {
                v[k] = x.clone();
            }
        }
        self.apply(&mut v, t);
        v["strikes"] = Value::Array(
            self.data["strikes"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["issue"] == t)
                .cloned()
                .collect(),
        );
        validate_together(&v)?;
        Ok(v)
    }
}

fn check_keyframes(data: &Value) -> Check<()> {
    let plan = Director::new(data);
    let mut times = BTreeSet::new();
    for (&(section, k), stages) in &plan.keys {
        if !matches!(
            (section, k),
            ("cloud" | "upper", "id") | ("region", "shape" | "fade" | "radii") | ("flow", "axis")
        ) {
            continue;
        }
        for s in stages {
            times.extend([s.start, s.end, (s.start + s.end) / 2]);
            if let Some(t) = s.switch {
                times.extend([t.saturating_sub(1), t]);
            }
        }
    }
    let mut base = json!({
        "region": data["region"],
        "cloud": data["cloud"],
        "upper": data["upper"]
    });
    if let Some(flow) = data.get("flow") {
        base["flow"] = flow.clone();
    }
    for t in times {
        let mut v = base.clone();
        plan.apply(&mut v, t);
        validate_together(&v).map_err(|e| format!("{e} at tick {t}"))?;
    }
    Ok(())
}

fn validate_source_deck(d: &Value, wire: &Value) -> Check<u64> {
    fields(
        d,
        "source",
        "schema version name point configure region cloud upper precip flow open shed covered rates audio strikes discrete tracks",
    )?;
    check(d["schema"] == 1, "schema", "expected 1")?;
    integer(&d["version"], "version", 1, LAST)?;
    short(&d["name"], "name")?;
    xyz(&d["point"], "point", -1e5, 1e5)?;
    for s in [
        "configure",
        "region",
        "cloud",
        "upper",
        "precip",
        "open",
        "shed",
        "covered",
        "rates",
        "audio",
    ] {
        validate_section(s, &d[s], wire)?;
    }
    if let Some(flow) = d.get("flow") {
        validate_section("flow", flow, wire)?;
    }
    let cells = validate_grid(&d["configure"])?;
    check(
        d["open"]["id"] != d["shed"]["id"]
            && d["open"]["id"] != d["covered"]["id"]
            && d["covered"]["id"] != d["shed"]["id"],
        "surface.id",
        "IDs must be distinct",
    )?;
    let mut seen = BTreeSet::new();
    for e in list(&d["strikes"], "strikes", 0, CAP)? {
        validate_section("strikes", e, wire)?;
        if e["lightLumens"].as_f64().unwrap_or(0.0) > 0.0 {
            xyz(&e["point"], "strikes.point", -10_000.0, 10_000.0)?;
        }
        check(
            seen.insert(e["id"].as_u64().unwrap()),
            "strikes.id",
            "duplicate strike",
        )?;
        let at = e["startTick"].as_u64().unwrap_or(0);
        check(
            at == 0 || at >= e["issue"].as_u64().unwrap(),
            "strikes.startTick",
            "strike starts before issue",
        )?;
    }
    validate_together(d)?;
    validate_tracks(d, wire)?;
    check_keyframes(d)?;
    Ok(cells)
}

fn json_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(x, y)| json_equal(x, y))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.get(k).is_some_and(|q| json_equal(v, q)))
        }
        _ => a == b,
    }
}

fn push_cmd(list: &mut Vec<Value>, name: &str, args: Value) {
    list.push(json!({"name": name, "args": args}));
}

fn emit_edit(list: &mut Vec<Value>, kind: &str, bits: &str, new: &Value, old: &Value) {
    let exists = !old.is_null() && old["active"] != false;
    if exists && (new["active"] == false || new["id"] != old["id"]) {
        push_cmd(list, &format!("remove{kind}"), json!({"id": old["id"]}));
    }
    if new["active"] == false {
        return;
    }
    let compare = exists && old["active"] == new["active"] && new["id"] == old["id"];
    let mut delta = json!({"id": new["id"]});
    let mut mask = 0u32;
    for (i, k) in bits.split_whitespace().enumerate() {
        if let Some(x) = new.get(k) {
            if compare && json_equal(&old[k], x) {
                continue;
            }
            mask |= 1 << i;
            delta[k] = x.clone();
        }
    }
    if mask != 0 {
        delta["mask"] = json!(mask);
        push_cmd(list, &format!("set{kind}"), delta);
    }
}

fn compile_requests(now: &Value, old: &Value, listener: &Value, layers: u64) -> Vec<Value> {
    let mut out = Vec::new();
    if old.is_null() {
        let mut cfg = now["configure"].clone();
        cfg["layers"] = json!(layers);
        push_cmd(&mut out, "configure", cfg);
    }
    let region = &now["region"];
    let prior = &old["region"];
    emit_edit(&mut out, "Region", REGION_BITS, region, prior);
    for (name, key) in [("setPrecip", "precip"), ("setFlow", "flow")] {
        if region["active"] == true
            && now.get(key).is_some()
            && (prior["active"] != true
                || prior["id"] != region["id"]
                || !json_equal(&now[key], &old[key]))
        {
            let mut patch = now[key].clone();
            patch["id"] = region["id"].clone();
            push_cmd(&mut out, name, patch);
        }
    }
    emit_edit(&mut out, "Cloud", CLOUD_BITS, &now["cloud"], &old["cloud"]);
    if layers == 2 {
        emit_edit(&mut out, "Cloud", CLOUD_BITS, &now["upper"], &old["upper"]);
    }
    if old.is_null() {
        for k in ["open", "shed", "covered"] {
            emit_edit(&mut out, "Surface", SURFACE_BITS, &now[k], &Value::Null);
        }
    }
    for event in now["strikes"].as_array().unwrap() {
        let mut payload = event.clone();
        payload.as_object_mut().unwrap().remove("issue");
        payload["listener"] = listener.clone();
        payload["speed"] = now["audio"]["speed"].clone();
        payload["cue"] = now["audio"]["code"].clone();
        push_cmd(&mut out, "strike", payload);
    }
    out
}

fn cue_timing(event: &Value, audio: &Value, listener: &Value) -> Check<Value> {
    let point = xyz(&event["point"], "strike.point", -1e5, 1e5)?;
    let ear = xyz(listener, "listener", -1e5, 1e5)?;
    let d: [f64; 3] = std::array::from_fn(|i| point[i] - ear[i]);
    let distance = d.iter().map(|n| n * n).sum::<f64>().sqrt();
    let guest: [f32; 3] = std::array::from_fn(|i| point[i] as f32 - ear[i] as f32);
    let distance32 = libm::sqrtf(guest.iter().map(|n| n * n).sum::<f32>());
    let speed = audio["speed"].as_f64().unwrap();
    let issue = event["issue"].as_u64().unwrap();
    let start = event["startTick"].as_u64().unwrap_or(0).max(issue);
    let scheduled = start + (distance32 * 60.0 / speed as f32 + 0.5).floor() as u64;
    check(
        scheduled <= LAST,
        "listener",
        "guest thunder tick is outside the supported range",
    )?;
    let delay = (48_000.0 * distance / speed).round() as u64;
    let precise = audio["timing"] == "sample";
    let due = if precise {
        start + delay / 800
    } else {
        scheduled
    };
    let offset = if precise { delay % 800 } else { 0 };
    check(
        due <= LAST,
        "audio",
        "sample delay is outside the supported range",
    )?;
    Ok(json!({
        "id": event["id"],
        "issue": issue,
        "startTick": start,
        "cue": audio["cue"],
        "timing": audio["timing"],
        "distanceM": distance,
        "speed": speed,
        "guestThunderTick": scheduled,
        "dueTick": due,
        "offsetSamples": offset,
        "lateIfConfirmedNextTick": due <= start,
        "inRange": distance <= audio["range"].as_f64().unwrap(),
    }))
}

fn deck_to_plugin_config(d: &Value, layers: u64) -> Value {
    let mut cfg = d["configure"].clone();
    cfg["layers"] = json!(layers);
    if let Some(obj) = cfg.as_object_mut() {
        obj.insert("active".into(), json!(true));
        let mut regions = Vec::new();
        if d["region"]["active"] == true {
            let mut r = d["region"].clone();
            if let Some(rm) = r.as_object_mut() {
                rm.remove("active");
                if let Some(p) = d.get("precip") {
                    let mut pp = p.clone();
                    if let Some(pm) = pp.as_object_mut() {
                        pm.remove("id");
                    }
                    rm.insert("precip".into(), pp);
                }
                if let Some(f) = d.get("flow") {
                    let mut ff = f.clone();
                    if let Some(fm) = ff.as_object_mut() {
                        fm.remove("id");
                    }
                    rm.insert("flow".into(), ff);
                }
            }
            regions.push(r);
        }
        if !regions.is_empty() {
            obj.insert("regions".into(), Value::Array(regions));
        }
        let mut clouds = Vec::new();
        for (ck, need_layer2) in [("cloud", false), ("upper", true)] {
            if need_layer2 && layers < 2 {
                continue;
            }
            if d[ck]["active"] != false {
                let mut c = d[ck].clone();
                if let Some(cm) = c.as_object_mut() {
                    cm.remove("active");
                }
                clouds.push(c);
            }
        }
        if !clouds.is_empty() {
            obj.insert("clouds".into(), Value::Array(clouds));
        }
        let surfaces: Vec<Value> = ["open", "shed", "covered"]
            .into_iter()
            .map(|k| d[k].clone())
            .collect();
        obj.insert("surfaces".into(), Value::Array(surfaces));
    }
    cfg
}

fn merge_json(target: &mut Value, patch: &Value, depth: usize) -> Check<()> {
    check(depth <= 8, "patch", "excessive nesting")?;
    if let (Some(dst), Some(src)) = (target.as_object_mut(), patch.as_object()) {
        for (k, v) in src {
            check(
                !matches!(k.as_str(), "__proto__" | "constructor" | "prototype"),
                "patch",
                "invalid property name",
            )?;
            merge_json(dst.entry(k).or_insert(Value::Null), v, depth + 1)?;
        }
    } else {
        *target = patch.clone();
    }
    Ok(())
}

fn modify_deck(data: &mut Value, args: &Value, editing: bool) -> Check<()> {
    if let Some(patch) = args.get("patch") {
        check(!obj(patch, "patch")?.is_empty(), "patch", "empty patch")?;
        for k in ["schema", "version", "discrete"] {
            check(
                patch.get(k).is_none(),
                k,
                "managed by the weather source format",
            )?;
        }
        merge_json(data, patch, 0)?;
    }
    for (k, section) in [("appendTrack", "tracks"), ("appendStrike", "strikes")] {
        if let Some(item) = args.get(k) {
            obj(item, k)?;
            let rows = data[section]
                .as_array_mut()
                .ok_or_else(|| fail(section, "expected array"))?;
            rows.push(item.clone());
            if section == "tracks" {
                rows.sort_by_key(|v| v["start"].as_u64().unwrap_or(0));
            }
        }
    }
    if editing {
        let has_mutation = args.get("patch").is_some()
            || args.get("appendTrack").is_some()
            || args.get("appendStrike").is_some();
        check(has_mutation, "args", "supply patch, appendTrack or appendStrike")?;
        data["version"] = json!(integer(&data["version"], "version", 1, LAST - 1)? + 1);
    }
    Ok(())
}

/// Pure native entry point for all 7 atmosphere cooker commands.
pub fn cook_handle(method: &str, args: &Value) -> Check<Value> {
    let allowed = match method {
        "describe" => "section",
        "create" => "preset patch",
        "edit" => "source preset patch appendTrack appendStrike",
        "validate" => "source preset",
        "frames" => "source preset ticks",
        "compile" => "source preset start count listener layers",
        "timeline" => "source preset listener",
        _ => return Err(fail("method", "unrecognized tool")),
    };
    fields(args, "args", allowed)?;
    let wire = wire_schema();
    if method == "describe" {
        let mut r = json!({
            "schema": 1,
            "presets": ["harbour", "mountain"],
            "audioPresets": {"thunder": thunder_audio_preset()},
            "tools": tools_metadata(),
            "pointLight": {
                "grant": "lights.write",
                "defaultLumens": 0,
                "peakLumens": 200000,
                "radiusMetres": [0.1, 100],
                "coordinateLimitMetres": 10000,
                "priority": 20,
                "capacity": 8,
                "sharedSlots": 16,
                "tileSlots": 8
            },
            "sections": ["configure", "region", "precip", "flow", "cloud", "upper", "open", "shed", "covered", "rates", "audio", "strikes"],
            "trackSections": ["region", "precip", "flow", "cloud", "upper", "rates", "audio"],
            "track": {
                "section": "region",
                "start": 21,
                "ticks": 40,
                "ease": "smoothstep",
                "fields": {"wind": [3, 0, 2], "rain": 0.25}
            },
            "limits": {
                "sourceBytes": DOC,
                "tracks": world::budgets::SAFE_MAX_COUNT,
                "strikes": CAP,
                "keys": world::budgets::SAFE_MAX_COUNT,
                "lastTick": LAST,
                "cells": MAX_GRID_CELLS,
                "maxGridAxis": MAX_GRID_AXIS,
                "commandTicks": world::budgets::SAFE_MAX_COUNT,
                "sampleTicks": world::budgets::SAFE_MAX_COUNT
            },
            "units": {
                "space": "XYZ metres, Y up",
                "wind": "m/s",
                "precip": "rain, snow, hail",
                "rateHz": 60,
                "audioHz": 48000,
                "sampleFramesPerTick": 800
            },
            "clock": "Later tracks interrupt only their named fields. Use linear, smoothstep, or a zero-tick cut. Discrete fields and rotations need switchTick inside the track.",
            "runtimeBinding": true
        });
        if let Some(section) = args.get("section") {
            r["fields"] = section_description(section.as_str().unwrap_or(""), &wire)?;
        }
        return Ok(r);
    }

    let mut data = if method == "create" {
        preset_deck(args["preset"].as_str().unwrap_or(""))?
    } else if let Some(src) = args.get("source") {
        obj(src, "source")?;
        src.clone()
    } else if let Some(p) = args.get("preset").and_then(Value::as_str) {
        preset_deck(p)?
    } else {
        return Err(fail("source", "supply a source JSON object or preset name"));
    };

    if matches!(method, "edit" | "create") {
        modify_deck(&mut data, args, method == "edit")?;
    }
    let grid = validate_source_deck(&data, &wire)?;
    let bytes = serde_json::to_vec(&data).map_err(|e| e.to_string())?;
    check(bytes.len() <= DOC, "source", "exceeds source document limit")?;
    let mut report = json!({
        "name": data["name"],
        "version": data["version"],
        "gridCells": grid,
        "requestedFieldBytes": 48 + 32 * grid,
        "tracks": data["tracks"].as_array().unwrap().len(),
        "strikes": data["strikes"].as_array().unwrap().len(),
        "sourceBytes": bytes.len(),
        "canonicalSha256": format!("{:x}", Sha256::digest(&bytes)),
        "scope": "Directed values. Project assets, feedback, weather samples, audio cues, guest receipts and rendering are checked when playing."
    });

    match method {
        "validate" => Ok(report),
        "create" | "edit" => Ok(json!({
            "report": report,
            "source": data,
        })),
        "frames" => {
            let director = Director::new(&data);
            let mut items = Vec::new();
            for x in list(&args["ticks"], "ticks", 1, world::budgets::SAFE_MAX_COUNT)? {
                let t = integer(x, "tick", 0, LAST)?;
                items.push(json!({"tick": t, "frame": director.frame(t)?}));
            }
            report["samples"] = json!(items.len());
            Ok(json!({
                "report": report,
                "frames": {"rows": items},
            }))
        }
        "timeline" => {
            let director = Director::new(&data);
            let listener = args.get("listener").unwrap_or(&data["point"]);
            xyz(listener, "listener", -1e5, 1e5)?;
            let mut events = Vec::new();
            for event in data["strikes"].as_array().unwrap() {
                let issue = event["issue"].as_u64().unwrap();
                events.push(cue_timing(event, &director.frame(issue)?["audio"], listener)?);
            }
            events.sort_by_key(|x| x["startTick"].as_u64().unwrap());
            report["advisory"] = json!(true);
            Ok(json!({
                "report": report,
                "timeline": {
                    "events": events,
                    "listener": listener,
                    "audioHz": 48_000,
                    "tickHz": 60,
                    "confirmation": "Wait for confirmed events before emitting audio. A past dueTick is late and uses offset 0."
                }
            }))
        }
        "compile" => {
            let director = Director::new(&data);
            let listener = args.get("listener").unwrap_or(&data["point"]);
            xyz(listener, "listener", -1e5, 1e5)?;
            let start = integer(args.get("start").unwrap_or(&json!(1)), "start", 1, LAST)?;
            let count = integer(
                args.get("count").unwrap_or(&json!(1)),
                "count",
                1,
                (world::budgets::SAFE_MAX_COUNT as u64).min(LAST + 1 - start),
            )?;
            let layers = integer(
                args.get("layers").unwrap_or(&data["configure"]["layers"]),
                "layers",
                1,
                2,
            )?;
            let mut old = if start == 1 {
                Value::Null
            } else {
                director.frame(start - 1)?
            };
            let mut rows = Vec::new();
            let mut total = 0usize;
            for t in start..start + count {
                let now = director.frame(t)?;
                for event in now["strikes"].as_array().unwrap() {
                    cue_timing(event, &now["audio"], listener)?;
                }
                let commands = compile_requests(&now, &old, listener, layers);
                total += commands.len();
                rows.push(json!({"tick": t, "commands": commands}));
                old = now;
            }
            report["requests"] = json!(total);
            report["requiresPriorTick"] = json!(start > 1);
            report["feedbackIncluded"] = json!(false);
            let plugin_config = deck_to_plugin_config(&data, layers);
            Ok(json!({
                "report": report,
                "commands": {
                    "start": start,
                    "count": count,
                    "listener": listener,
                    "layers": layers,
                    "rows": rows,
                },
                "pluginConfig": plugin_config,
            }))
        }
        _ => Err(fail("method", "unrecognized tool")),
    }
}
