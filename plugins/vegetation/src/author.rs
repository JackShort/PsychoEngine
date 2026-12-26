//! Unified authoring and cooker plugin (`VegetationPlugin: AuthorPlugin`).
//!
//! Ports ALL 6 legacy cooker tools (`vegetation.describe`, `vegetation.create`,
//! `vegetation.edit`, `vegetation.validate`, `vegetation.compile`, `vegetation.sample`)
//! with embedded `presets/species.json` and `presets/biomes.json`, and adds native
//! project authoring & query commands (`vegetation.configure`, `vegetation.clear`,
//! `vegetation.inspect`, `vegetation.site`, `vegetation.query`, plus `scene.patch` ops).

use crate::VegetationPlugin;
use crate::ecology::{Climate, SurfaceSample, WeatherSample, habitat};
use crate::schema::{
    MAX_BEND_CONTACTS, MAX_CANOPIES, MAX_DORMANT, MAX_GPU_INSTANCES, MAX_PLOTS, MAX_RETIRED,
    MAX_SPECIES, MAX_STANDS, PlotComponent, StandComponent, TramplerComponent, VegetationConfig,
    read_entity_component_raw,
};
use crate::sim::VegetationState;
use anyhow::{Context, Result, ensure};
use engine::error::Args;
use engine::plugin::{
    AuthorCtx, AuthorPlugin, CommandDef, CommandRegistry, SchemaDef, SchemaRegistry,
};
use glam::Vec3;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::sync::Arc;
use world::plugin::services::static_water_field;
use world::{Project, Run};

pub const PRESET_SPECIES: &str = include_str!("../presets/species.json");
pub const PRESET_BIOMES: &str = include_str!("../presets/biomes.json");

const DOC_MAX: usize = 16 * 1024 * 1024;
type ResultOf<T> = std::result::Result<T, String>;

// ============================================================================
// AuthorPlugin Implementation
// ============================================================================

impl AuthorPlugin for VegetationPlugin {
    fn id(&self) -> world::plugin::PluginId {
        "vegetation"
    }

    fn register_commands(&self, reg: &mut CommandRegistry) -> Result<()> {
        register_cooker_commands(reg)?;
        register_project_commands(reg)?;
        reg.in_patch(&["vegetation.configure", "vegetation.clear"])
    }

    fn register_schemas(&self, reg: &mut SchemaRegistry) -> Result<()> {
        reg.register(SchemaDef {
            name: PlotComponent::COMPONENT_NAME,
            plugin: "vegetation",
            summary: PlotComponent::COMPONENT_SUMMARY,
            schema: PlotComponent::component_schema(),
        })?;
        reg.register(SchemaDef {
            name: StandComponent::COMPONENT_NAME,
            plugin: "vegetation",
            summary: StandComponent::COMPONENT_SUMMARY,
            schema: StandComponent::component_schema(),
        })?;
        reg.register(SchemaDef {
            name: TramplerComponent::COMPONENT_NAME,
            plugin: "vegetation",
            summary: TramplerComponent::COMPONENT_SUMMARY,
            schema: TramplerComponent::component_schema(),
        })?;
        Ok(())
    }

    fn validate_project(&self, project: &Project, issues: &mut Vec<Value>) {
        for issue in VegetationConfig::validate_project_issues(project) {
            issues.push(json!({
                "rule": issue.rule,
                "path": issue.path,
                "message": issue.message,
            }));
        }
    }

    fn patch_op(&self, op: &str, step: &Value, project: &mut Project) -> Option<Result<()>> {
        match op {
            "vegetation.configure" | "vegetation.clear" => {
                Some(apply_vegetation_edit(project, op, step).map(|_| ()))
            }
            _ => None,
        }
    }
}

/// Register the 6 `vegetation.*` cooker commands (`describe`, `create`, `edit`,
/// `validate`, `compile`, `sample`).
pub fn register_cooker_commands(reg: &mut CommandRegistry) -> Result<()> {
    reg.register(CommandDef {
        name: "vegetation.describe",
        domain: "vegetation",
        grant: "",
        effect: "read",
        signature: "form? habitat? heightM?:array",
        result: "version tools:object species:array biomes:array limits:object",
        summary: "List built-in species and biomes, units, limits, source shapes, and tool examples.",
        handler: Arc::new(|_ctx, args| cook_handle("describe", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "vegetation.create",
        domain: "vegetation",
        grant: "",
        effect: "read",
        signature: "preset patch?:object layer?:object",
        result: "report:object source:object",
        summary: "Create a resolved species recipe or population configuration from a built-in preset with optional patch/layer.",
        handler: Arc::new(|_ctx, args| cook_handle("create", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "vegetation.edit",
        domain: "vegetation",
        grant: "",
        effect: "read",
        signature: "source:object patch?:object layer?:object",
        result: "report:object source:object",
        summary: "Edit a species recipe or population source by merging patches, replacing arrays, or editing a biome layer/overrides.",
        handler: Arc::new(|_ctx, args| cook_handle("edit", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "vegetation.validate",
        domain: "vegetation",
        grant: "",
        effect: "read",
        signature: "source:object",
        result: "kind canonicalSha256 sourceBytes",
        summary: "Validate a species recipe or population source against bounds, budgets, propagation, and override limits.",
        handler: Arc::new(|_ctx, args| cook_handle("validate", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "vegetation.compile",
        domain: "vegetation",
        grant: "",
        effect: "read",
        signature: "source:object slot?:integer species?:integer guild?:integer",
        result: "report:object pluginConfig:object",
        summary: "Compile a species recipe to a methods.species profile or a population to geometry.scatter batches and pluginConfig.",
        handler: Arc::new(|_ctx, args| cook_handle("compile", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "vegetation.sample",
        domain: "vegetation",
        grant: "",
        effect: "read",
        signature: "source:object variant?:integer ages?:array days?:array health?:number",
        result: "report:object samples:object",
        summary: "Sample seeded form dimensions and seasonal leaf/flowering curves for a species recipe.",
        handler: Arc::new(|_ctx, args| cook_handle("sample", args).map_err(anyhow::Error::msg)),
    })?;
    Ok(())
}

/// Register the 5 project-level `vegetation.*` authoring & query commands.
pub fn register_project_commands(reg: &mut CommandRegistry) -> Result<()> {
    reg.register(CommandDef {
        name: "vegetation.configure",
        domain: "vegetation",
        grant: "stage",
        effect: "edit",
        signature: "base level? value:object",
        result: "revision details:object",
        summary: "Set game.pluginConfigs.vegetation with climate, calendar, wind, trampling, groundcover, stands, canopies, species, and budgets.",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            ctx.edit("vegetation.configure", args, |proj| {
                apply_vegetation_edit(proj, "vegetation.configure", args)
            })
        }),
    })?;
    reg.register(CommandDef {
        name: "vegetation.clear",
        domain: "vegetation",
        grant: "stage",
        effect: "edit",
        signature: "base level?",
        result: "revision details:object",
        summary: "Clear game.pluginConfigs.vegetation so the scene remains dormant with zero vegetation plugin overhead.",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            ctx.edit("vegetation.clear", args, |proj| {
                apply_vegetation_edit(proj, "vegetation.clear", args)
            })
        }),
    })?;
    reg.register(CommandDef {
        name: "vegetation.inspect",
        domain: "vegetation",
        grant: "read",
        effect: "read",
        signature: "revision? level?",
        result: "revision configured:boolean active:boolean limits:object",
        summary: "Inspect authored game.pluginConfigs.vegetation, entity vegetation components, and engine limits.",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            let (rev, proj) = ctx.read_project(args.opt("revision"))?;
            inspect_authored(&proj, &rev)
        }),
    })?;
    reg.register(CommandDef {
        name: "vegetation.site",
        domain: "vegetation",
        grant: "read",
        effect: "read",
        signature: "revision? day?:integer points:array",
        result: "revision day:integer samples:array",
        summary: "Evaluate terrain habitat suitability, shoreline bank flood, soil moisture, and guild scores at XZ points.",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            let (rev, proj) = ctx.read_project(args.opt("revision"))?;
            site_authored(&proj, &rev, args)
        }),
    })?;
    reg.register(CommandDef {
        name: "vegetation.query",
        domain: "vegetation",
        grant: "execute",
        effect: "read",
        signature: "run",
        result: "tick:integer active:boolean status:object progress:object flow:object",
        summary: "Inspect committed live vegetation simulation state (status, progress, flow, wind, wetness, snow) on a run.",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            let run_id = args.text("run")?;
            let (_rev, run) = ctx.inspect_run(run_id)?;
            query_live(&run)
        }),
    })?;
    Ok(())
}

// ============================================================================
// Project Authoring & Inspection Operations
// ============================================================================

pub fn apply_vegetation_edit(project: &mut Project, op: &str, args: &Value) -> Result<Value> {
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
        "vegetation.configure" => {
            let raw = args
                .get("value")
                .context("vegetation.configure requires value: object")?;
            let cfg = VegetationConfig::from_value(raw).map_err(anyhow::Error::msg)?;
            cfg.validate().map_err(anyhow::Error::msg)?;
            let serialized = serde_json::to_value(&cfg)?;
            project
                .game
                .plugin_configs
                .insert("vegetation".to_string(), serialized);
            let issues = VegetationConfig::validate_project_issues(project);
            ensure!(
                issues.is_empty(),
                "vegetation config invalid for project: {}",
                issues[0].message
            );
            Ok(json!({
                "op": op,
                "active": cfg.active,
                "stands": cfg.stands.len(),
                "canopies": cfg.canopies.len(),
                "species": cfg.species.len(),
                "groundcover": cfg.groundcover.enabled,
            }))
        }
        "vegetation.clear" => {
            let removed = project.game.plugin_configs.remove("vegetation").is_some();
            ensure!(removed, "game.pluginConfigs.vegetation is not configured");
            Ok(json!({ "op": op, "cleared": true }))
        }
        _ => anyhow::bail!("unsupported vegetation edit op {op}"),
    }
}

pub fn inspect_authored(project: &Project, revision: &str) -> Result<Value> {
    let config = VegetationConfig::from_project(project).map_err(anyhow::Error::msg)?;
    let mut plot_entities = Vec::new();
    let mut stand_entities = Vec::new();
    let mut trampler_entities = Vec::new();
    for entity in &project.scene.entities {
        if read_entity_component_raw(entity, "Plot").is_some() {
            plot_entities.push(entity.id.clone());
        }
        if read_entity_component_raw(entity, "Stand").is_some() {
            stand_entities.push(entity.id.clone());
        }
        if read_entity_component_raw(entity, "Trampler").is_some() {
            trampler_entities.push(entity.id.clone());
        }
    }
    Ok(json!({
        "revision": revision,
        "configured": config.is_some(),
        "active": VegetationConfig::is_project_active(project),
        "config": config,
        "entities": {
            "plots": plot_entities,
            "stands": stand_entities,
            "tramplers": trampler_entities,
        },
        "limits": {
            "maxPlots": MAX_PLOTS,
            "maxDormant": MAX_DORMANT,
            "maxRetired": MAX_RETIRED,
            "maxSpecies": MAX_SPECIES,
            "maxStands": MAX_STANDS,
            "maxCanopies": MAX_CANOPIES,
            "maxBendContacts": MAX_BEND_CONTACTS,
            "maxGpuInstances": MAX_GPU_INSTANCES,
        }
    }))
}

pub fn site_authored(project: &Project, revision: &str, args: &Value) -> Result<Value> {
    let arr = args
        .get("points")
        .and_then(Value::as_array)
        .context("points must be a non-empty array of [x, z] coordinates")?;
    ensure!(
        !arr.is_empty() && arr.len() <= world::budgets::SAFE_MAX_COUNT,
        "points expects at least 1 entry"
    );

    let cfg = VegetationConfig::from_project(project)
        .map_err(anyhow::Error::msg)?
        .unwrap_or_default();
    let day = args
        .get("day")
        .and_then(Value::as_u64)
        .unwrap_or(u64::from(cfg.calendar.day)) as u32;
    ensure!(day <= 364, "day must be within 0..=364");

    let climate = Climate::from_config(&cfg.climate);
    let terrain = project.game.terrain();
    let water = static_water_field(project, None);
    let water_y = project.game.environment.water_y;
    let stage_weather = world::Stage::from_project(project).weather;

    let mut samples = Vec::with_capacity(arr.len());
    for item in arr {
        let xz: [f32; 2] =
            serde_json::from_value(item.clone()).context("each point must be [x, z] metres")?;
        ensure!(
            xz.iter().all(|c| c.is_finite() && c.abs() <= 10_000.0),
            "point coordinates must be finite within ±10000 m"
        );
        let land = SurfaceSample::sample(terrain, Some(water.as_ref()), water_y, xz[0], xz[1], 0.0);
        let air = WeatherSample::sample(
            Vec3::new(xz[0], land.height + 1.0, xz[1]),
            0.0,
            &stage_weather,
            None,
        );
        let h = habitat(&land, &air, &climate, day);
        samples.push(json!({
            "point": xz,
            "ground": land.ground,
            "biome": h.biome,
            "height": h.height,
            "slope": h.slope,
            "temperature": h.temperature,
            "rain": h.rain,
            "sun": h.sun,
            "soil": h.soil,
            "flood": h.flood,
            "bank": land.bank,
            "scores": h.scores,
        }));
    }

    Ok(json!({
        "revision": revision,
        "day": day,
        "samples": samples,
    }))
}

pub fn query_live(run: &Run) -> Result<Value> {
    let tick = run.state.tick;
    if let Some(state) = run
        .plugin_state("vegetation")
        .and_then(|s| s.as_any().downcast_ref::<VegetationState>())
    {
        Ok(json!({
            "tick": tick,
            "active": state.config.active,
            "status": state.query_status(),
            "progress": state.query_progress(),
            "flow": state.query_flow(),
            "resolvedWind": state.resolved_wind,
            "resolvedWetness": state.resolved_wetness,
            "resolvedSnow": state.resolved_snow,
            "gpuInstances": state.gpu_instances.len(),
            "bendContacts": state.contacts.len(),
        }))
    } else {
        Ok(json!({
            "tick": tick,
            "active": false,
            "status": Value::Null,
            "progress": Value::Null,
            "flow": Value::Null,
        }))
    }
}

// ============================================================================
// Native Cooker Engine (1:1 Port of plugins/vegetation/cook/{tool,species,population}.rs)
// ============================================================================

fn fail(p: &str, e: &str) -> String {
    format!("vegetation.{p} — {e}")
}
fn ensure_ok(yes: bool, p: &str, e: &str) -> ResultOf<()> {
    if yes { Ok(()) } else { Err(fail(p, e)) }
}
fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 80
        && !matches!(s, "constructor" | "prototype" | "__proto__")
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
}
fn object<'a>(v: &'a Value, p: &str) -> ResultOf<&'a serde_json::Map<String, Value>> {
    v.as_object().ok_or_else(|| fail(p, "expected an object"))
}
fn fields(v: &Value, p: &str, allowed: &str) -> ResultOf<()> {
    for k in object(v, p)?.keys() {
        ensure_ok(
            allowed.split_whitespace().any(|x| x == k),
            &format!("{p}.{k}"),
            "unknown field",
        )?;
    }
    Ok(())
}
fn key<'a>(v: &'a Value, p: &str) -> ResultOf<&'a str> {
    v.as_str()
        .filter(|s| identifier(s))
        .ok_or_else(|| fail(p, "expected a short identifier"))
}
fn array<'a>(v: &'a Value, p: &str, min: usize, max: usize) -> ResultOf<&'a [Value]> {
    v.as_array()
        .filter(|a| (min..=max).contains(&a.len()))
        .map(Vec::as_slice)
        .ok_or_else(|| fail(p, &format!("expected {min}..{max} entries")))
}
fn number(v: &Value, p: &str, lo: f64, hi: f64) -> ResultOf<f64> {
    v.as_f64()
        .filter(|n| (lo..=hi).contains(n))
        .ok_or_else(|| fail(p, &format!("expected {lo}..{hi}")))
}
fn integer(v: &Value, p: &str, lo: u64, hi: u64) -> ResultOf<u64> {
    v.as_u64()
        .filter(|n| (lo..=hi).contains(n))
        .ok_or_else(|| fail(p, &format!("expected integer {lo}..{hi}")))
}
fn vector(v: &Value, p: &str, n: usize, lo: f64, hi: f64) -> ResultOf<Vec<f64>> {
    array(v, p, n, n)?
        .iter()
        .map(|x| number(x, p, lo, hi))
        .collect()
}
fn pair(v: &Value, p: &str, lo: f64, hi: f64) -> ResultOf<[f64; 2]> {
    let w = vector(v, p, 2, lo, hi)?;
    ensure_ok(w[0] <= w[1], p, "range is reversed")?;
    Ok([w[0], w[1]])
}
fn merge(left: &mut Value, right: &Value, depth: usize) -> ResultOf<()> {
    ensure_ok(depth < 12, "patch", "nesting exceeds 12 levels")?;
    if let (Some(a), Some(b)) = (left.as_object_mut(), right.as_object()) {
        for (k, v) in b {
            ensure_ok(identifier(k), "patch", "invalid field name")?;
            merge(a.entry(k).or_insert(Value::Null), v, depth + 1)?;
        }
    } else {
        *left = right.clone();
    }
    Ok(())
}
fn hash_utf16(s: &str) -> u32 {
    s.encode_utf16().fold(2_166_136_261u32, |h, c| {
        (h ^ (c as u32)).wrapping_mul(16_777_619)
    })
}

struct Stream(u32);
impl Stream {
    fn new(s: &str) -> Self {
        Self(hash_utf16(s))
    }
    fn draw(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x6d2b_79f5);
        let mut x = self.0;
        x = (x ^ (x >> 15)).wrapping_mul(x | 1);
        x ^= x.wrapping_add((x ^ (x >> 7)).wrapping_mul(x | 61));
        ((x ^ (x >> 14)) as f64) / 4_294_967_296.0
    }
    fn between(&mut self, a: f64, b: f64) -> f64 {
        a + self.draw() * (b - a)
    }
}

fn book(species: bool) -> ResultOf<Value> {
    serde_json::from_str(if species {
        PRESET_SPECIES
    } else {
        PRESET_BIOMES
    })
    .map_err(|e| e.to_string())
}

fn tools_metadata() -> Value {
    json!({
        "describe": {
            "description": "List built-in species and biomes, units, limits, source shapes and tool examples. Filter species by habitat, form or mature height range in metres.",
            "example": {"habitat": "woodland", "heightM": [5, 22]}
        },
        "create": {
            "description": "Create a directly usable species recipe or population configuration from a preset. Optionally merge patch fields.",
            "example": {"preset": "valley-oak"}
        },
        "edit": {
            "description": "Supply one source document. Merge patch objects and replace arrays. A layer patch changes only the named layer in the active biome. Set a candidate ID under patch.overrides to a move, removal or null.",
            "example": {"patch": {"seed": 1710}}
        },
        "validate": {
            "description": "Check one source against the recipe, guest profile or population limits. Return the normalized document digest and dependency summary with exact propagated counts, site inputs and up to 32 unmatched IDs.",
            "example": {}
        },
        "compile": {
            "description": "Compile one species to a methods.species argument object, or one population to geometry.scatter batches and ordered metadata plus a pluginConfig. Slot is >= 1, species ID 5–4294967295, guild 1–4.",
            "example": {}
        },
        "sample": {
            "description": "Supply a species source. Sample the same seeded form inputs as vegetation.generate and the seasonal response at normalized ages, days of year and a fixed health.",
            "example": {"variant": 0, "ages": [0.2, 0.5, 1], "days": [15, 95, 180, 285]}
        }
    })
}

/// Public entry point for all 6 vegetation cooker operations (`describe`, `create`,
/// `edit`, `validate`, `compile`, `sample`).
pub fn cook_handle(method: &str, args: &Value) -> ResultOf<Value> {
    let catalog = book(true)?;
    let landscape = book(false)?;

    let allowed = match method {
        "describe" => "form habitat heightM",
        "create" => "preset patch layer",
        "edit" => "source patch layer",
        "validate" => "source",
        "compile" => "source slot species guild",
        "sample" => "source variant ages days health",
        _ => return Err(fail("method", "unknown operation")),
    };
    fields(args, "args", allowed)?;

    if method == "describe" {
        return Ok(json!({
            "version": 1,
            "tools": tools_metadata(),
            "species": species::search(&catalog, args)?,
            "biomes": landscape["biomes"].as_object().unwrap().keys().collect::<Vec<_>>(),
            "units": {
                "heightM": "metres",
                "densityHa": "candidates per hectare",
                "angles": "degrees",
                "days": "0..364",
                "ages": "0..1"
            },
            "source": {
                "species": "Resolved recipe for vegetation.compile, and for the function vegetation.generate of the library examples/lib/plants.psy",
                "population": "Configuration for vegetation.compile, with named biomes from presets/biomes.json"
            },
            "examples": {
                "biome": {"preset": "woodland", "patch": {"bounds": [-28, -34, 28, 20], "cellM": 28}, "layer": {"name": "cover", "fields": {"densityHa": 2250}}},
                "sites": {"patch": {"masks": [{"kind": "sunlight", "bounds": [0, 1, 8, 9], "value": 0.25}], "propagation": {"steps": 2, "radiusM": 6}}},
                "traits": {"slot": 1, "species": 101, "guild": 1}
            },
            "limits": {
                "documentBytes": DOC_MAX,
                "cells": 16_384,
                "candidates": world::budgets::SAFE_MAX_U32,
                "defaultCandidateLimit": 4200,
                "scatterCentresPerBatch": 2048,
                "samples": 32,
                "masks": world::budgets::SAFE_MAX_COUNT,
                "maskGridSide": 128,
                "holes": world::budgets::SAFE_MAX_COUNT,
                "exclusions": world::budgets::SAFE_MAX_COUNT,
                "propagationSteps": 3,
                "unmatchedPreview": 32
            },
            "guilds": ["1 deciduous", "2 conifer", "3 meadow", "4 marsh"],
            "runtimeBinding": false
        }));
    }

    let mut doc = if method == "create" {
        let preset = key(&args["preset"], "preset")?;
        if landscape["biomes"].get(preset).is_some() {
            population::create(preset)
        } else {
            species::resolve(&catalog, preset)?
        }
    } else {
        let src = args
            .get("source")
            .ok_or_else(|| fail("source", "supply a source JSON object"))?;
        let raw_bytes = serde_json::to_vec(src).map_err(|e| fail("source", &e.to_string()))?;
        ensure_ok(raw_bytes.len() <= DOC_MAX, "source", "maximum 16 MiB")?;
        object(src, "source")?;
        src.clone()
    };

    let scene = doc.get("biome").is_some();
    if method == "edit" {
        ensure_ok(
            args.get("patch").is_some() || args.get("layer").is_some(),
            "edit",
            "supply patch or layer",
        )?;
    }
    if let Some(patch) = args.get("patch") {
        ensure_ok(!object(patch, "patch")?.is_empty(), "patch", "empty edit")?;
        ensure_ok(
            patch.get("grant").is_none(),
            "grant",
            "source grants are not editable",
        )?;
        if scene {
            population::patch(&mut doc, patch)?;
        } else {
            merge(&mut doc, patch, 0)?;
        }
    }
    if let Some(layer) = args.get("layer") {
        ensure_ok(scene, "layer", "requires a population source")?;
        population::edit_layer(&mut doc, layer, &landscape)?;
    }

    let (mut report, product_key, product_val, plugin_cfg) = if scene {
        population::process(&doc, &landscape, method, args)?
    } else {
        species::process(&doc, &catalog, method, args)?
    };

    let bytes = serde_json::to_vec(&doc).map_err(|e| e.to_string())?;
    ensure_ok(bytes.len() <= DOC_MAX, "source", "output budget exceeded")?;
    report["canonicalSha256"] = json!(format!("{:x}", Sha256::digest(&bytes)));
    report["sourceBytes"] = json!(bytes.len());

    match method {
        "validate" => Ok(report),
        "create" | "edit" => Ok(json!({
            "report": report,
            "source": doc,
        })),
        "compile" => {
            let mut out = json!({
                "report": report,
                "pluginConfig": plugin_cfg.unwrap_or(Value::Null),
            });
            if let (Some(k), Some(v)) = (product_key, product_val) {
                out[k] = v;
            }
            Ok(out)
        }
        "sample" => {
            let mut out = json!({"report": report});
            if let (Some(k), Some(v)) = (product_key, product_val) {
                out[k] = v;
            }
            Ok(out)
        }
        _ => Err(fail("method", "unknown operation")),
    }
}

// ============================================================================
// Species Cooker Submodule (Ported 1:1 from cook/species.rs)
// ============================================================================

mod species {
    use super::*;

    pub fn resolve(book: &Value, id: &str) -> ResultOf<Value> {
        let mut r = book["species"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["id"] == id)
            .ok_or_else(|| fail("preset", "unknown species or biome, see describe"))?
            .clone();
        let mut k = r["template"].as_str().map(str::to_owned);
        let mut seen = BTreeSet::new();
        while let Some(next) = k {
            ensure_ok(seen.insert(next.clone()), "template", "inheritance cycle")?;
            let mut base = book["templates"]
                .get(&next)
                .ok_or_else(|| fail("template", "unknown template"))?
                .clone();
            k = base["extends"].as_str().map(str::to_owned);
            merge(&mut base, &r, 0)?;
            r = base;
        }
        Ok(r)
    }

    fn is_color(v: &Value) -> bool {
        v.as_str().is_some_and(|s| {
            s.len() == 7 && s.starts_with('#') && s[1..].bytes().all(|b| b.is_ascii_hexdigit())
        })
    }

    fn validate(r: &Value, catalog: &Value) -> ResultOf<()> {
        fields(
            r,
            "source",
            "id version seed template extends form habitat trunk roots branches canopy leaves flowers bark wind growth motion collision budget grant variations ages",
        )?;
        key(&r["id"], "id")?;
        for k in ["template", "extends"] {
            if let Some(x) = r.get(k) {
                let name = key(x, k)?;
                ensure_ok(
                    catalog["templates"].get(name).is_some(),
                    k,
                    "unknown source template",
                )?;
            }
        }
        ensure_ok(r["version"] == 1, "version", "expected version 1")?;
        integer(&r["seed"], "seed", 0, u32::MAX as u64)?;
        ensure_ok(
            matches!(
                key(&r["form"], "form")?,
                "tree"
                    | "conifer"
                    | "palm"
                    | "shrub"
                    | "grass"
                    | "fern"
                    | "flower"
                    | "custom"
                    | "debris"
            ),
            "form",
            "unrecognized growth form",
        )?;
        for h in array(&r["habitat"], "habitat", 1, 32)? {
            key(h, "habitat")?;
        }
        if let Some(x) = r.get("variations") {
            integer(x, "variations", 1, 4096)?;
        }
        if let Some(x) = r.get("ages") {
            for a in array(x, "ages", 1, 32)? {
                number(a, "ages", 0.0, 1.0)?;
            }
        }
        ensure_ok(
            r["collision"].is_boolean() && r.get("motion").is_none_or(Value::is_boolean),
            "collision",
            "motion and collision must be boolean",
        )?;
        ensure_ok(
            r["grant"] == catalog["templates"]["broadleaf"]["grant"],
            "grant",
            "only the unchanged built-in geometry declaration is supported",
        )?;
        for (p, allowed) in [
            (
                "trunk",
                "count heightM radiusM taper curvature leanDeg forks youthHeight",
            ),
            ("roots", "count lengthM flare taper follow"),
            (
                "branches",
                "levels spacingM split angleDeg length width gravity light pruneBelow deflectDeg density",
            ),
            ("canopy", "radiusM shoulder top asymmetry"),
            (
                "leaves",
                "shape map sizeM density spread tiltDeg color variation emission",
            ),
            ("flowers", "density open sizeM color"),
            ("bark", "map scaleM color roughness"),
            ("wind", "stiffness damping phase degrees"),
            (
                "growth",
                "matureDays ageSize leafOn leafOff winterCover autumn",
            ),
            ("budget", "vertices branches cards joints coarse"),
        ] {
            fields(&r[p], p, allowed)?;
        }
        for (p, k, a, b) in [
            ("trunk", "count", 1, 128),
            ("trunk", "forks", 0, 128),
            ("roots", "count", 0, 64),
            ("branches", "levels", 0, 5),
            ("growth", "matureDays", 1, 365_000),
            ("budget", "vertices", 1, 240_000),
            ("budget", "branches", 0, 240_000),
            ("budget", "cards", 0, 240_000),
            ("budget", "joints", 3, 256),
            ("budget", "coarse", 1, 240_000),
        ] {
            integer(&r[p][k], &format!("{p}.{k}"), a, b)?;
        }
        for (p, k, lo, hi) in [
            ("trunk", "heightM", 0.02, 120.0),
            ("trunk", "radiusM", 0.001, 10.0),
            ("trunk", "taper", 0.0, 1.0),
            ("trunk", "curvature", 0.0, 2.0),
            ("trunk", "leanDeg", -90.0, 90.0),
            ("trunk", "youthHeight", 0.0, 1.0),
            ("roots", "lengthM", 0.0, 500.0),
            ("roots", "flare", 0.01, 10.0),
            ("roots", "taper", 0.0, 1.0),
            ("roots", "follow", 0.0, 1.0),
            ("branches", "spacingM", 0.03, 100.0),
            ("branches", "split", 0.0, 1.0),
            ("branches", "gravity", -10.0, 10.0),
            ("branches", "light", -10.0, 10.0),
            ("branches", "pruneBelow", 0.0, 1.0),
            ("branches", "deflectDeg", 0.0, 180.0),
            ("branches", "density", 0.0, 10.0),
            ("canopy", "radiusM", 0.01, 30.0),
            ("canopy", "shoulder", 0.0, 1.0),
            ("canopy", "top", 0.0, 2.0),
            ("canopy", "asymmetry", 0.0, 2.0),
            ("leaves", "density", 0.0, 80.0),
            ("leaves", "spread", 0.0, 10.0),
            ("leaves", "variation", 0.0, 1.0),
            ("flowers", "density", 0.0, 1.0),
            ("flowers", "sizeM", 0.0001, 10.0),
            ("bark", "scaleM", 0.0001, 100.0),
            ("bark", "roughness", 0.0, 1.0),
            ("wind", "damping", 0.0, 1.0),
            ("wind", "phase", -10.0, 10.0),
            ("growth", "winterCover", 0.0, 1.0),
        ] {
            number(&r[p][k], &format!("{p}.{k}"), lo, hi)?;
        }
        if let Some(x) = r["leaves"].get("emission") {
            number(x, "leaves.emission", 0.0, 100.0)?;
        }
        for p in ["leaves", "flowers", "bark"] {
            ensure_ok(
                is_color(&r[p]["color"]),
                &format!("{p}.color"),
                "expected #RRGGBB",
            )?;
        }
        for p in ["leaves", "bark"] {
            let Some(x) = r[p].get("map") else {
                return Err(fail(p, "missing material map or null"));
            };
            if !x.is_null() {
                key(x, &format!("{p}.map"))?;
            }
        }
        key(&r["leaves"]["shape"], "leaves.shape")?;
        pair(&r["leaves"]["sizeM"], "leaves.sizeM", 0.0001, 20.0)?;
        pair(&r["leaves"]["tiltDeg"], "leaves.tiltDeg", -180.0, 180.0)?;
        pair(&r["branches"]["angleDeg"], "branches.angleDeg", -180.0, 180.0)?;
        vector(&r["branches"]["length"], "branches.length", 5, 0.0, 8.0)?;
        vector(&r["branches"]["width"], "branches.width", 5, 0.0, 2.0)?;
        vector(&r["wind"]["stiffness"], "wind.stiffness", 3, 0.0, 1.0)?;
        vector(&r["wind"]["degrees"], "wind.degrees", 3, 0.0, 180.0)?;
        let g = &r["growth"];
        ensure_ok(is_color(&g["autumn"]), "growth.autumn", "expected #RRGGBB")?;
        let knots = vector(&g["ageSize"], "growth.ageSize", 5, 0.0, 1.0)?;
        ensure_ok(
            knots[1] >= 0.05 && knots.windows(2).all(|k| k[0] <= k[1]),
            "growth.ageSize",
            "expected five ascending growth knots, quarter size at least 0.05",
        )?;
        for (p, a) in [
            ("growth.leafOn", &g["leafOn"]),
            ("growth.leafOff", &g["leafOff"]),
            ("flowers.open", &r["flowers"]["open"]),
        ] {
            pair(a, p, 0.0, 364.0)?;
            for x in a.as_array().unwrap() {
                integer(x, p, 0, 364)?;
            }
        }
        let [a, b] = pair(&g["leafOn"], "growth.leafOn", 0.0, 364.0)?;
        let [c, d] = pair(&g["leafOff"], "growth.leafOff", 0.0, 364.0)?;
        ensure_ok(
            a < b && b <= c && c < d,
            "growth.leafOff",
            "leaf-on and leaf-off ramps must be nonempty and ordered",
        )
    }

    pub fn search(catalog: &Value, args: &Value) -> ResultOf<Vec<Value>> {
        let mut list = Vec::new();
        let [lo, hi] = if let Some(x) = args.get("heightM") {
            pair(x, "heightM", 0.0, 120.0)?
        } else {
            [0.0, 120.0]
        };
        for k in ["habitat", "form"] {
            if let Some(x) = args.get(k) {
                key(x, k)?;
            }
        }
        for entry in catalog["species"].as_array().unwrap() {
            let id = entry["id"].as_str().unwrap();
            let r = resolve(catalog, id)?;
            if args.get("form").is_some_and(|v| r["form"] != *v)
                || args
                    .get("habitat")
                    .is_some_and(|v| !r["habitat"].as_array().unwrap().contains(v))
                || !(lo..=hi).contains(&r["trunk"]["heightM"].as_f64().unwrap())
            {
                continue;
            }
            list.push(json!({
                "id": id,
                "form": r["form"],
                "heightM": r["trunk"]["heightM"],
                "habitat": r["habitat"]
            }));
        }
        Ok(list)
    }

    fn guild(r: &Value) -> u64 {
        if r["id"] == "reed" {
            4
        } else {
            match r["form"].as_str().unwrap() {
                "conifer" => 2,
                "flower" | "grass" | "fern" => 3,
                _ => 1,
            }
        }
    }

    fn traits(r: &Value, args: &Value) -> ResultOf<Value> {
        let slot = integer(
            args.get("slot").unwrap_or(&json!(1)),
            "slot",
            1,
            MAX_SPECIES as u64,
        )?;
        let id = integer(
            args.get("species").unwrap_or(&json!(100 + slot)),
            "species",
            5,
            u32::MAX as u64,
        )?;
        let class = integer(args.get("guild").unwrap_or(&json!(guild(r))), "guild", 1, 4)?;
        let g = &r["growth"];
        let color = g["autumn"].as_str().unwrap();
        let tint = (0..3)
            .map(|i| {
                let k = 1 + i * 2;
                (u8::from_str_radix(&color[k..k + 2], 16).unwrap() as f64 / 255.0)
                    * [3.4, 0.87, 0.6][i]
            })
            .collect::<Vec<_>>();
        let flowers = if r["flowers"]["density"].as_f64().unwrap() == 0.0 {
            json!([0, 0])
        } else {
            r["flowers"]["open"].clone()
        };
        Ok(json!({
            "slot": slot,
            "species": id,
            "guild": class,
            "matureDays": g["matureDays"],
            "heightM": r["trunk"]["heightM"],
            "radiusM": r["canopy"]["radiusM"],
            "winterCover": g["winterCover"],
            "leafOn": g["leafOn"],
            "leafOff": g["leafOff"],
            "flower": flowers,
            "sizeAtQuarters": &g["ageSize"].as_array().unwrap()[1..],
            "summerColor": [1, 1, 1],
            "fallColor": tint
        }))
    }

    fn ease(x: f64) -> f64 {
        let t = x.clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    fn samples(r: &Value, args: &Value) -> ResultOf<Value> {
        let variant = integer(
            args.get("variant").unwrap_or(&json!(0)),
            "variant",
            0,
            u32::MAX as u64,
        )?;
        let health = number(args.get("health").unwrap_or(&json!(1)), "health", 0.0, 1.0)?;
        let ages = args
            .get("ages")
            .cloned()
            .unwrap_or_else(|| json!([0.2, 0.5, 1]));
        let days = args
            .get("days")
            .cloned()
            .unwrap_or_else(|| json!([0, 91, 182, 273]));
        let ages = array(&ages, "ages", 1, 32)?;
        let days = array(&days, "days", 1, 32)?;
        let g = &r["growth"];
        let growth = vector(&g["ageSize"], "growth.ageSize", 5, 0.0, 1.0)?;
        let id = format!("{}/{}/{}", r["id"].as_str().unwrap(), r["seed"], variant);
        let [a, b] = pair(&g["leafOn"], "growth.leafOn", 0.0, 364.0)?;
        let [c, d] = pair(&g["leafOff"], "growth.leafOff", 0.0, 364.0)?;
        let [open, close] = pair(&r["flowers"]["open"], "flowers.open", 0.0, 364.0)?;
        let fade = ((close - open) * 0.16).max(1.0);
        let winter = g["winterCover"].as_f64().unwrap();
        let mut seasonal = Vec::new();
        for v in days {
            let day = integer(v, "day", 0, 364)? as f64;
            let leaves = (winter
                + (1.0 - winter) * ease((day - a) / (b - a)) * (1.0 - ease((day - c) / (d - c))))
                * (0.44 + 0.56 * health);
            let bloom = if r["flowers"]["density"].as_f64().unwrap() == 0.0 {
                0.0
            } else {
                leaves * ease((day - open) / fade) * ease((close - day) / fade)
            };
            seasonal.push(json!({"day": v, "leaves": leaves, "matureFlowering": bloom}));
        }
        let mut growth_rows = Vec::new();
        for v in ages {
            let age = number(v, "age", 0.0, 1.0)?;
            let t = age * 4.0;
            let k = (t.floor() as usize).min(3);
            let scale = growth[k] + (t - k as f64) * (growth[k + 1] - growth[k]);
            let mut stream = Stream::new(&format!("{id}/form"));
            let h = r["trunk"]["heightM"].as_f64().unwrap() * scale * stream.between(0.94, 1.06);
            let radius = r["trunk"]["radiusM"].as_f64().unwrap()
                * (0.035 + 0.965 * age.powf(1.23))
                * stream.between(0.93, 1.07);
            let crown =
                r["canopy"]["radiusM"].as_f64().unwrap() * scale * stream.between(0.93, 1.13);
            growth_rows.push(json!({
                "age": v,
                "scale": scale,
                "stemLengthM": h,
                "trunkRadiusM": radius,
                "crownRadiusM": crown,
                "floweringScale": (3.0 * age).min(1.0)
            }));
        }
        Ok(json!({
            "specimen": id,
            "growth": growth_rows,
            "health": health,
            "season": seasonal,
            "units": "Seeded dimensions in metres before bending, pruning or age-dependent branch placement. Seasonal values assume fixed health. The live sim uses 0.05 at birth, the authored curve uses growth.ageSize[0]."
        }))
    }

    pub fn process(
        r: &Value,
        catalog: &Value,
        method: &str,
        args: &Value,
    ) -> ResultOf<(Value, Option<&'static str>, Option<Value>, Option<Value>)> {
        validate(r, catalog)?;
        let maps: Vec<_> = ["bark", "leaves"]
            .iter()
            .filter_map(|k| r[*k]["map"].as_str())
            .collect();
        let mut report = json!({
            "kind": "species",
            "id": r["id"],
            "form": r["form"],
            "seed": r["seed"],
            "heightM": r["trunk"]["heightM"],
            "maps": maps,
            "recommendedGuild": guild(r),
            "budget": r["budget"],
            "readyFor": "vegetation.compile",
            "scope": "Recipe validity only. vegetation.compile makes the plugin's profile for living plots, vegetation.sample the size by age. A recipe has no model yet: the library examples/lib/plants.psy of this plugin builds one and checks its mesh budget. Its vegetation.generate is a function to call in a script.run program and no command. Any other model of a tree works too."
        });
        if method == "compile" {
            let command = traits(r, args)?;
            report["method"] = json!("species");
            report["plot"] = json!({"profile": command["slot"]});
            let cfg = json!({"species": [command.clone()]});
            return Ok((report, Some("profile"), Some(command), Some(cfg)));
        }
        if method == "sample" {
            let s = samples(r, args)?;
            report["specimen"] = s["specimen"].clone();
            return Ok((report, Some("samples"), Some(s), None));
        }
        Ok((report, None, None, None))
    }
}

// ============================================================================
// Population Cooker Submodule (Ported 1:1 from cook/population.rs)
// ============================================================================

mod population {
    use super::*;

    pub fn create(name: &str) -> Value {
        json!({
            "id": "survey",
            "biome": name,
            "seed": 171033,
            "bounds": [-28, -34, 28, 20],
            "cellM": 28,
            "density": 1,
            "rules": {"maxSlopeDeg": 36, "roadClearanceM": 0.55}
        })
    }

    pub fn edit_layer(doc: &mut Value, layer: &Value, book: &Value) -> ResultOf<()> {
        fields(layer, "layer", "name community fields")?;
        let name = key(&layer["name"], "layer.name")?;
        let community = key(
            layer.get("community").unwrap_or(&doc["biome"]),
            "layer.community",
        )?
        .to_owned();
        ensure_ok(
            community == doc["biome"] || community == doc["blend"]["neighbour"],
            "layer.community",
            "community is not selected",
        )?;
        let patch = object(&layer["fields"], "layer.fields")?;
        ensure_ok(
            !patch.is_empty() && !patch.contains_key("layer"),
            "layer.fields",
            "supply one or more layer properties",
        )?;
        if doc.get("book").is_none() {
            doc["book"] = book.clone();
        }
        let rows = doc
            .get_mut("book")
            .and_then(|v| v.get_mut("biomes"))
            .and_then(|v| v.get_mut(&community))
            .and_then(Value::as_array_mut)
            .ok_or_else(|| fail("book.biomes", "community is missing"))?;
        let row = rows
            .iter_mut()
            .find(|x| x["layer"] == name)
            .ok_or_else(|| fail("layer.name", "not present in selected biome"))?;
        if let Some(s) = patch.get("species") {
            row["species"] = s.clone();
        }
        merge(row, &layer["fields"], 0)
    }

    fn rules(r: &Value) -> ResultOf<()> {
        for (k, v) in object(r, "rules")? {
            let path = &format!("rules.{k}");
            match k.as_str() {
                "minSoil" | "minLight" => {
                    number(v, path, 0.0, 1.0)?;
                }
                "maxSlopeDeg" => {
                    number(v, path, 0.0, 90.0)?;
                }
                "maxWaterM" | "roadClearanceM" | "streamClearanceM" | "maxRoadM" | "maxShoreM" => {
                    number(v, path, 0.0, 1e6)?;
                }
                "elevationM" => {
                    pair(v, path, -1e5, 1e5)?;
                }
                _ => return Err(fail(path, "unknown placement constraint")),
            }
        }
        Ok(())
    }

    fn check_layer(row: &Value) -> ResultOf<()> {
        fields(
            row,
            "layer",
            "layer priority species densityHa spacingM age scale yawDeg leanDeg minLight cluster spreadM collider minSoil maxWaterM maxSlopeDeg roadClearanceM streamClearanceM maxRoadM maxShoreM",
        )?;
        number(&row["priority"], "layer.priority", -1000.0, 1000.0)?;
        number(&row["densityHa"], "layer.densityHa", 0.0, 1e6)?;
        number(&row["spacingM"], "layer.spacingM", 0.0, 1e5)?;
        number(&row["spreadM"], "layer.spreadM", 0.0, 1e5)?;
        number(&row["minLight"], "layer.minLight", 0.0, 1.0)?;
        pair(&row["age"], "layer.age", 0.0, 1.0)?;
        pair(&row["scale"], "layer.scale", 0.001, 1000.0)?;
        pair(&row["yawDeg"], "layer.yawDeg", -360.0, 360.0)?;
        pair(&row["leanDeg"], "layer.leanDeg", -90.0, 90.0)?;
        integer(&row["cluster"], "layer.cluster", 1, 8192)?;
        ensure_ok(
            row["collider"].is_boolean(),
            "layer.collider",
            "expected a boolean",
        )?;
        for field in [
            "minSoil",
            "maxWaterM",
            "maxSlopeDeg",
            "roadClearanceM",
            "streamClearanceM",
            "maxRoadM",
            "maxShoreM",
        ] {
            if let Some(x) = row.get(field) {
                rules(&json!({(field): x}))?;
            }
        }
        let weights = object(&row["species"], "layer.species")?;
        ensure_ok(
            (1..=64).contains(&weights.len()),
            "layer.species",
            "choose 1..64 weighted species",
        )?;
        for (id, w) in weights {
            ensure_ok(
                identifier(id),
                "layer.species",
                "invalid species identifier",
            )?;
            number(w, "layer.species.weight", 1e-8, 1e8)?;
        }
        Ok(())
    }

    fn paths(doc: &Value, name: &str) -> ResultOf<()> {
        if let Some(rows) = doc.get(name) {
            for row in array(rows, name, 0, 64)? {
                fields(row, name, "width points")?;
                number(&row["width"], "path.width", 0.0, 100_000.0)?;
                for p in array(&row["points"], "path.points", 2, 512)? {
                    vector(p, "path.point", 2, -1e5, 1e5)?;
                }
            }
        }
        Ok(())
    }

    fn rect(value: &Value, path: &str) -> ResultOf<()> {
        let b = vector(value, path, 4, -1e5, 1e5)?;
        ensure_ok(
            b[2] > b[0] && b[3] > b[1],
            path,
            "expected increasing [x0,z0,x1,z1]",
        )
    }

    fn ring(value: &Value, path: &str) -> ResultOf<()> {
        let points = array(value, path, 3, 512)?;
        let mut area = 0.0;
        let mut prev = vector(&points[points.len() - 1], path, 2, -1e5, 1e5)?;
        for v in points {
            let p = vector(v, path, 2, -1e5, 1e5)?;
            area += prev[0] * p[1] - p[0] * prev[1];
            prev = p;
        }
        ensure_ok(area.abs() > 1e-9, path, "polygon has zero signed area")
    }

    fn sites(doc: &Value) -> ResultOf<Value> {
        let mut holes = 0;
        let mut masks = 0;
        let mut samples = 0;
        let mut exclusions = 0;
        if let Some(r) = doc.get("region") {
            fields(r, "region", "outer holes")?;
            if let Some(out) = r.get("outer") {
                ring(out, "region.outer")?;
            }
            if let Some(h) = r.get("holes") {
                for (i, v) in array(h, "region.holes", 0, world::budgets::SAFE_MAX_COUNT)?
                    .iter()
                    .enumerate()
                {
                    ring(v, &format!("region.holes[{i}]"))?;
                    holes += 1;
                }
            }
        }
        if let Some(es) = doc.get("exclusions") {
            for (i, e) in array(es, "exclusions", 0, world::budgets::SAFE_MAX_COUNT)?
                .iter()
                .enumerate()
            {
                let path = &format!("exclusions[{i}]");
                if let Some(c) = e.get("center") {
                    fields(e, path, "center radiusM")?;
                    vector(c, path, 2, -1e5, 1e5)?;
                    number(&e["radiusM"], &format!("{path}.radiusM"), 0.001, 1e5)?;
                } else if let Some(r) = e.get("ring") {
                    fields(e, path, "ring")?;
                    ring(r, path)?;
                } else {
                    fields(e, path, "bounds")?;
                    rect(&e["bounds"], path)?;
                }
                exclusions += 1;
            }
        }
        if let Some(ms) = doc.get("masks") {
            for (i, m) in array(ms, "masks", 0, world::budgets::SAFE_MAX_COUNT)?
                .iter()
                .enumerate()
            {
                let path = &format!("masks[{i}]");
                fields(m, path, "kind bounds value grid")?;
                ensure_ok(
                    matches!(m["kind"].as_str(), Some("density" | "sunlight" | "soil")),
                    path,
                    "expected density, sunlight or soil",
                )?;
                rect(&m["bounds"], &format!("{path}.bounds"))?;
                if let Some(g) = m.get("grid") {
                    ensure_ok(m.get("value").is_none(), path, "choose grid or value")?;
                    let rows = array(g, path, 1, 128)?;
                    let width = array(&rows[0], path, 1, 128)?.len();
                    for row in rows {
                        for v in array(row, path, width, width)? {
                            number(v, path, 0.0, 1.0)?;
                        }
                    }
                    samples += width * rows.len();
                } else {
                    number(&m["value"], &format!("{path}.value"), 0.0, 1.0)?;
                    samples += 1;
                }
                masks += 1;
            }
        }
        Ok(json!({
            "holes": holes,
            "masks": masks,
            "maskSamples": samples,
            "exclusions": exclusions
        }))
    }

    pub fn patch(doc: &mut Value, delta: &Value) -> ResultOf<()> {
        let mut rest = delta.clone();
        if let Some(changes) = rest.as_object_mut().and_then(|d| d.remove("overrides")) {
            if doc.get("overrides").is_none() {
                doc["overrides"] = json!({});
            }
            let table = doc["overrides"]
                .as_object_mut()
                .ok_or_else(|| fail("overrides", "expected an ID map"))?;
            for (k, v) in object(&changes, "overrides")? {
                ensure_ok(
                    k.split('/').count() == 5 && k.split('/').all(identifier),
                    "overrides",
                    "expected a population/cell/community/layer/slot ID",
                )?;
                if v.is_null() {
                    table.remove(k);
                } else {
                    table.insert(k.clone(), v.clone());
                }
            }
        }
        merge(doc, &rest, 0)
    }

    fn overrides(doc: &Value) -> ResultOf<BTreeSet<String>> {
        let mut all = BTreeSet::new();
        if let Some(v) = doc.get("overrides") {
            for (k, item) in object(v, "overrides")? {
                ensure_ok(
                    k.split('/').count() == 5 && k.split('/').all(identifier),
                    "overrides",
                    "expected a population/cell/community/layer/slot ID",
                )?;
                let path = &format!("overrides.{k}");
                fields(item, path, "at protect remove")?;
                if let Some(p) = item.get("at") {
                    vector(p, path, 2, -1e5, 1e5)?;
                }
                for flag in ["protect", "remove"] {
                    if let Some(b) = item.get(flag) {
                        ensure_ok(b.is_boolean(), path, "protect and remove are booleans")?;
                    }
                }
                let moved = item.get("at").is_some() || item["protect"] == true;
                ensure_ok(
                    moved != (item["remove"] == true),
                    path,
                    "choose move or protection, or a removal",
                )?;
                all.insert(k.clone());
            }
        }
        Ok(all)
    }

    fn propagation(doc: &Value) -> ResultOf<(u64, f64)> {
        let Some(spec) = doc.get("propagation") else {
            return Ok((0, 0.0));
        };
        fields(spec, "propagation", "steps chance radiusM")?;
        let steps = integer(&spec["steps"], "propagation.steps", 0, 3)?;
        let chance = number(
            spec.get("chance").unwrap_or(&json!(0.5)),
            "propagation.chance",
            0.0,
            1.0,
        )?;
        if steps > 0 || spec.get("radiusM").is_some() {
            number(&spec["radiusM"], "propagation.radiusM", 0.001, 1e5)?;
        }
        Ok((steps, chance))
    }

    fn descendants(mut uid: String, seed: u64, spread: (u64, f64)) -> usize {
        let mut n = 0;
        for _ in 0..spread.0 {
            if Stream::new(&format!("{uid}/propagate/{seed}")).draw() > spread.1 {
                break;
            }
            uid.push('s');
            n += 1;
        }
        n
    }

    fn count(candidates: f64, key: &str) -> usize {
        (candidates + Stream::new(&format!("{key}/count")).draw()).floor() as usize
    }

    pub fn process(
        doc: &Value,
        catalog: &Value,
        method: &str,
        args: &Value,
    ) -> ResultOf<(Value, Option<&'static str>, Option<Value>, Option<Value>)> {
        ensure_ok(method != "sample", "sample", "requires a species recipe")?;
        if method == "compile" {
            fields(args, "args", "source")?;
        }
        fields(
            doc,
            "source",
            "id biome seed bounds cellM density book rules blend roads streams landmarks reverseCells soil sunlight region exclusions masks overrides propagation candidateLimit",
        )?;
        let id = key(&doc["id"], "id")?;
        let seed = integer(&doc["seed"], "seed", 0, u32::MAX as u64)?;
        let bounds = vector(&doc["bounds"], "bounds", 4, -1e5, 1e5)?;
        let cell = number(doc.get("cellM").unwrap_or(&json!(40)), "cellM", 0.01, 1e5)?;
        let density = number(doc.get("density").unwrap_or(&json!(1)), "density", 0.0, 1e3)?;
        for k in ["soil", "sunlight"] {
            if let Some(v) = doc.get(k) {
                number(v, k, 0.0, 1.0)?;
            }
        }
        if let Some(r) = doc.get("rules") {
            rules(r)?;
        }
        for s in ["roads", "streams"] {
            paths(doc, s)?;
        }
        let nx = ((bounds[2] - bounds[0]) / cell).ceil() as usize;
        let nz = ((bounds[3] - bounds[1]) / cell).ceil() as usize;
        ensure_ok(
            (1..=16_384).contains(&nx.saturating_mul(nz)),
            "bounds",
            "expected ordered [x0,z0,x1,z1] spanning 1..16384 cells",
        )?;
        let mut communities = vec![key(&doc["biome"], "biome")?];
        if let Some(blend) = doc.get("blend") {
            fields(blend, "blend", "axis atM widthM neighbour")?;
            let name = key(&blend["neighbour"], "blend.neighbour")?;
            communities.push(name);
            ensure_ok(
                matches!(blend["axis"].as_str(), Some("x" | "z")),
                "blend.axis",
                "expected x or z",
            )?;
            number(&blend["atM"], "blend.atM", -1e5, 1e5)?;
            number(&blend["widthM"], "blend.widthM", 0.01, 1e5)?;
        }
        let book = doc.get("book").unwrap_or(catalog);
        fields(book, "book", "version layers biomes")?;
        ensure_ok(book["version"] == 1, "book.version", "expected biome book 1")?;

        let mut names = BTreeSet::<String>::new();
        let mut layers = Vec::new();
        let mut labels = BTreeSet::new();
        for (j, name) in communities.iter().enumerate() {
            let rows = array(&book["biomes"][name], "book.biomes", 1, 12)?;
            for spec in rows {
                let label = key(&spec["layer"], "layer")?;
                ensure_ok(
                    labels.insert((j, label.to_string())),
                    "layer",
                    "duplicate layer would reuse placement IDs",
                )?;
                let mut layer = book["layers"][label].clone();
                object(&layer, "book.layers")?;
                for (k, v) in object(spec, "layer")? {
                    layer[k] = v.clone();
                }
                check_layer(&layer)?;
                names.extend(layer["species"].as_object().unwrap().keys().cloned());
                layers.push((j, label, layer));
            }
        }
        let site = sites(doc)?;
        let mut unmatched = overrides(doc)?;
        let edits = unmatched.len();
        let limit = integer(
            doc.get("candidateLimit").unwrap_or(&json!(4200)),
            "candidateLimit",
            1,
            world::budgets::SAFE_MAX_U32 as u64,
        )? as usize;
        let spread = propagation(doc)?;
        let can_seed = |community: usize| {
            spread.0 > 0 && labels.contains(&(community, "understory".to_string()))
        };
        let mut propagated = 0usize;
        let mut landmarks = BTreeSet::new();
        if let Some(rows) = doc.get("landmarks") {
            for row in array(rows, "landmarks", 0, world::budgets::SAFE_MAX_COUNT)? {
                fields(row, "landmark", "at key species layer scale age yaw")?;
                ensure_ok(
                    landmarks.insert(key(&row["key"], "landmark.key")?),
                    "landmark.key",
                    "duplicate stable key",
                )?;
                let label = key(&row["layer"], "landmark.layer")?;
                ensure_ok(
                    layers.iter().any(|(_, x, _)| *x == label),
                    "landmark.layer",
                    "missing layer",
                )?;
                if label == "canopy" {
                    let entry = layers.iter().find(|(_, x, _)| *x == label).unwrap();
                    if can_seed(entry.0) {
                        propagated += descendants(
                            format!("{id}/landmark/{}", row["key"].as_str().unwrap()),
                            seed,
                            spread,
                        );
                    }
                }
                vector(&row["at"], "landmark.at", 2, -1e5, 1e5)?;
                for (k, a, b) in [
                    ("age", 0.0, 1.0),
                    ("scale", 0.001, 1e3),
                    ("yaw", -360.0, 360.0),
                ] {
                    if let Some(x) = row.get(k) {
                        number(x, &format!("landmark.{k}"), a, b)?;
                    }
                }
                names.insert(key(&row["species"], "landmark.species")?.to_owned());
            }
        }
        let mut cells = (0..nx)
            .flat_map(|x| (0..nz).map(move |z| (x, z)))
            .collect::<Vec<_>>();
        if let Some(v) = doc.get("reverseCells") {
            ensure_ok(v.is_boolean(), "reverseCells", "expected a boolean")?;
            if v == true {
                cells.reverse();
            }
        }
        let mut centres = 0usize;
        let mut candidates = landmarks.len();
        let mut work = Vec::new();
        let mut totals = vec![0usize; layers.len()];
        for (i, j) in &cells {
            let x = bounds[0] + (*i as f64) * cell;
            let z = bounds[1] + (*j as f64) * cell;
            let mx = (x + cell).min(bounds[2]);
            let mz = (z + cell).min(bounds[3]);
            for (li, (community, label, s)) in layers.iter().enumerate() {
                let cell_key = format!("{id}/{i}.{j}/{community}/{label}");
                let wanted = count(
                    (mx - x) * (mz - z) * s["densityHa"].as_f64().unwrap() * density / 1e4,
                    &cell_key,
                );
                if wanted == 0 {
                    continue;
                }
                ensure_ok(
                    wanted <= limit,
                    &cell_key,
                    &format!("placement count exceeds limit {limit} in this cell and layer"),
                )?;
                let cluster = s["cluster"].as_u64().unwrap() as usize;
                let n = wanted.div_ceil(cluster);
                candidates += wanted;
                ensure_ok(
                    candidates <= limit,
                    "candidates",
                    &format!("exceeds {limit} including landmarks, reduce density or bounds"),
                )?;
                let seeds = *label == "canopy" && can_seed(*community);
                if seeds || !unmatched.is_empty() {
                    for slot in 0..wanted {
                        let uid = format!("{cell_key}/{slot}");
                        let removed =
                            unmatched.remove(&uid) && doc["overrides"][&uid]["remove"] == true;
                        if seeds && !removed {
                            propagated += descendants(uid, seed, spread);
                        }
                    }
                }
                centres += n;
                totals[li] += wanted;
                let item = json!({
                    "state": {"seed": seed, "stream": format!("v{:x}", hash_utf16(&cell_key))},
                    "bounds": [x, z, mx, mz],
                    "count": n,
                    "attempts": 1
                });
                work.push((
                    item,
                    json!({"key": cell_key, "layerIndex": li, "cluster": cluster, "wanted": wanted}),
                    n,
                ));
            }
        }
        candidates += propagated;
        ensure_ok(
            candidates <= limit,
            "candidates",
            &format!(
                "{candidates} exceed limit {limit} including landmarks and {propagated} descendants"
            ),
        )?;
        let mut batches = Vec::new();
        let mut start = 0;
        while start < work.len() {
            let mut n = 0;
            let mut items = Vec::new();
            let mut records = Vec::new();
            while start < work.len()
                && items.len() < 64
                && (items.is_empty() || n + work[start].2 <= 2048)
            {
                let (item, info, c) = &work[start];
                items.push(item);
                records.push(info);
                n += c;
                start += 1;
            }
            batches.push(json!({
                "args": {"items": items, "slice": {"offset": 0, "limit": n}},
                "records": records
            }));
        }
        let report = json!({
            "kind": "population",
            "id": id,
            "communities": communities,
            "requiredSpecies": names,
            "cells": cells.len(),
            "layers": layers.len(),
            "candidates": candidates,
            "byLayer": totals,
            "landmarks": landmarks.len(),
            "propagated": propagated,
            "candidateLimit": limit,
            "siteInputs": site,
            "overrideEdits": edits,
            "unmatchedCount": unmatched.len(),
            "unmatched": unmatched.iter().take(32).collect::<Vec<_>>(),
            "scatterCentres": centres,
            "batches": batches.len(),
            "readyFor": if unmatched.is_empty() { "vegetation.compile" } else { "review unmatched overrides" },
            "scope": "Counts include landmarks and propagated children. byLayer counts base scatter only. Terrain, competition and exclusions run in the planner."
        });

        if method == "compile" {
            let scatter = json!({
                "operation": "geometry.scatter",
                "batches": batches,
                "layerOrder": layers.iter().map(|(j, label, _)| json!([j, label])).collect::<Vec<_>>()
            });
            let max_slope = doc
                .get("rules")
                .and_then(|r| r.get("maxSlopeDeg"))
                .and_then(Value::as_f64)
                .unwrap_or(36.0)
                .clamp(0.0, 89.0);
            let plugin_cfg = json!({
                "seed": seed,
                "stands": [{
                    "id": id,
                    "biome": communities[0],
                    "bounds": bounds,
                    "seed": seed,
                    "density": density.min(4.0),
                    "maxSlopeDeg": max_slope
                }]
            });
            return Ok((report, Some("scatter"), Some(scatter), Some(plugin_cfg)));
        }

        Ok((report, None, None, None))
    }
}
