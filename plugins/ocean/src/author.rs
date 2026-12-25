//! Unified authoring and cooker plugin (`OceanPlugin: AuthorPlugin`).
//!
//! Replaces both `crates/engine/src/water.rs` (`water.configure`, `water.clear`,
//! `water.inspect`, `water.sample`, `water.query`, plus `scene.patch` water ops)
//! and the legacy Wasm cooker `plugins/ocean/cook/` (`ocean.describe`, `ocean.create`,
//! `ocean.edit`, `ocean.validate`, `ocean.spectrum`, `ocean.trim`, `ocean.compile`).

use crate::OceanPlugin;
use crate::hydrology::validate_point;
use crate::schema::{
    HYDRO_GPU_BYTES, HullComponent, MAX_DRY, MAX_HULLS, MAX_IMPULSES, MAX_PIECES,
    MAX_RIPPLES_PER_PLAN, MAX_ROCKS, MAX_SPRAY_CAPACITY, MAX_TILES, MAX_WAKES, MAX_WAVES,
    MAX_WAVES_PER_BODY, OceanConfig, PieceComponent, PiecePartsComponent, RockComponent, WaterKind,
};
use crate::sim::OceanState;
use anyhow::{Context, Result, anyhow, bail, ensure};
use engine::error::Args;
use engine::plugin::{AuthorCtx, AuthorPlugin, CommandDef, CommandRegistry, SchemaDef, SchemaRegistry};
use glam::Vec3;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::f64::consts::TAU;
use std::sync::Arc;
use world::geometry::AuthoredSpace;
use world::plugin::services::WaterField;
use world::{Project, Run, Terrain};

pub const WATER_GUIDE: &str = "Use water.configure with value {bodies:[{id:'bay',kind:'lake',center:[0,0],radius:[8,6],height:1,flow:[0.7,0],waves:[{direction:[1,0],amplitude:0.1,wavelength:6}]}]} or {spectral:{level:0,wind:[-10,0],fetch:90000}}. Choose ocean, lake, river or waterfall. A dry box with follow uses local Body coordinates. Body.buoyancy of 2 floats half-submerged. Use water.sample with world XYZ points at an authored tick, water.query for live run data, or return {queries:{bay:{type:'water',point:[0,0,0]}}} and read f.hits.bay next tick. Use ocean.describe/create/edit/validate/spectrum/trim/compile for spectral ocean authoring.";

const COOK_LIMIT: usize = 64 * 1024 * 1024;

const SWITCHES: [&str; 9] = [
    "whitecaps",
    "surf",
    "hullWake",
    "ripples",
    "crestSpray",
    "rockSpray",
    "bowSpray",
    "sternSpray",
    "bathymetry",
];

// ============================================================================
// AuthorPlugin Implementation
// ============================================================================

impl AuthorPlugin for OceanPlugin {
    fn id(&self) -> world::plugin::PluginId {
        "ocean"
    }

    fn register_commands(&self, reg: &mut CommandRegistry) -> Result<()> {
        register_ocean_commands(reg)?;
        register_water_commands(reg)?;
        reg.in_patch(&["water.configure", "water.clear"])
    }

    fn register_schemas(&self, reg: &mut SchemaRegistry) -> Result<()> {
        reg.register(SchemaDef {
            name: HullComponent::COMPONENT_NAME,
            plugin: "ocean",
            summary: HullComponent::COMPONENT_SUMMARY,
            schema: HullComponent::component_schema(),
        })?;
        reg.register(SchemaDef {
            name: PieceComponent::COMPONENT_NAME,
            plugin: "ocean",
            summary: PieceComponent::COMPONENT_SUMMARY,
            schema: PieceComponent::component_schema(),
        })?;
        reg.register(SchemaDef {
            name: PiecePartsComponent::COMPONENT_NAME,
            plugin: "ocean",
            summary: PiecePartsComponent::COMPONENT_SUMMARY,
            schema: PiecePartsComponent::component_schema(),
        })?;
        reg.register(SchemaDef {
            name: RockComponent::COMPONENT_NAME,
            plugin: "ocean",
            summary: RockComponent::COMPONENT_SUMMARY,
            schema: RockComponent::component_schema(),
        })?;
        Ok(())
    }

    fn validate_project(&self, project: &Project, issues: &mut Vec<Value>) {
        for issue in OceanConfig::validate_project_issues(project) {
            issues.push(json!({
                "rule": issue.rule,
                "path": issue.path,
                "message": issue.message,
            }));
        }
    }

    fn patch_op(&self, op: &str, step: &Value, project: &mut Project) -> Option<Result<()>> {
        match op {
            "water.configure" | "water.clear" => {
                Some(apply_water_edit(project, op, step).map(|_| ()))
            }
            _ => None,
        }
    }

    fn enrich_example(&self, name: &str, example: &mut Value) {
        match name {
            "water.configure" => {
                example["value"] = json!({"bodies":[{"id":"bay","kind":"lake","center":[0,0],"radius":[8,6],"height":1,
                    "flow":[0.7,0],"waves":[{"direction":[1,0],"amplitude":0.1,"wavelength":6}]}]});
            }
            "water.sample" | "water.query" => example["points"] = json!([[0, 0.5, 0], [4, 1, 0]]),
            _ => {}
        }
    }
}

/// Register the 7 `ocean.*` cooker commands (`describe`, `create`, `edit`, `validate`,
/// `spectrum`, `trim`, `compile`).
pub fn register_ocean_commands(reg: &mut CommandRegistry) -> Result<()> {
    reg.register(CommandDef {
        name: "ocean.describe",
        domain: "ocean",
        grant: "",
        effect: "read",
        signature: "",
        result: "id presets:object fields:object methods:object limits:object",
        summary: "Discover Ocean controls, field bounds, hull data, presets, source switches, units and authoring actions.",
        handler: Arc::new(|_ctx, args| cook_handle("describe", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "ocean.create",
        domain: "ocean",
        grant: "",
        effect: "read",
        signature: "preset? source?:object weatherWind?:number volumeVelocity?:array",
        result: "ok:boolean source:object plan:object documentSha256",
        summary: "Create an editable spectral sea and optional vessels, rocks and timed ripples. Returns source and project plan.",
        handler: Arc::new(|_ctx, args| cook_handle("create", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "ocean.edit",
        domain: "ocean",
        grant: "",
        effect: "read",
        signature: "preset? source?:object ops:array expected? weatherWind?:number volumeVelocity?:array",
        result: "ok:boolean source:object plan:object documentSha256",
        summary: "Edit an Ocean source atomically with JSON Pointer add, remove, replace or test operations and recheck all invariants.",
        handler: Arc::new(|_ctx, args| cook_handle("edit", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "ocean.validate",
        domain: "ocean",
        grant: "",
        effect: "read",
        signature: "preset? source?:object weatherWind?:number volumeVelocity?:array",
        result: "ok:boolean issues:array warnings:array",
        summary: "Validate an Ocean document, including registration caps, pressure geometry, and 20-tick ripple admission.",
        handler: Arc::new(|_ctx, args| cook_handle("validate", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "ocean.spectrum",
        domain: "ocean",
        grant: "",
        effect: "read",
        signature: "preset? source?:object weatherWind?:number volumeVelocity?:array",
        result: "ok:boolean spectrum:object documentSha256",
        summary: "Predict coupled wind and JONSWAP band energy, swell wavelengths, speeds, periods and significant wave height.",
        handler: Arc::new(|_ctx, args| cook_handle("spectrum", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "ocean.trim",
        domain: "ocean",
        grant: "",
        effect: "read",
        signature: "preset? source?:object weatherWind?:number volumeVelocity?:array",
        result: "ok:boolean hulls:array documentSha256",
        summary: "Compute sealed displacement, equilibrium height, draft, reserve mass, center of buoyancy and upright column forces per hull.",
        handler: Arc::new(|_ctx, args| cook_handle("trim", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "ocean.compile",
        domain: "ocean",
        grant: "",
        effect: "read",
        signature: "preset? source?:object weatherWind?:number volumeVelocity?:array",
        result: "ok:boolean plan:object pluginConfig:object documentSha256",
        summary: "Compile an authored Ocean document into game.pluginConfigs.ocean, native entity pluginData, Psychoscript calls and a smoke probe.",
        handler: Arc::new(|_ctx, args| cook_handle("compile", args).map_err(anyhow::Error::msg)),
    })?;
    Ok(())
}

/// Register the 5 `water.*` authoring & query commands migrated from `crates/engine/src/water.rs`.
pub fn register_water_commands(reg: &mut CommandRegistry) -> Result<()> {
    reg.register(CommandDef {
        name: "water.configure",
        domain: "water",
        grant: "stage",
        effect: "edit",
        signature: "base level? value:object",
        result: "revision details:object",
        summary: "Set game.pluginConfigs.ocean with {spectral?,bodies?,dry?,ripples?}. Configure spectral ocean, lakes, rivers, waterfalls, waves and attached dry decks.",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            ctx.edit("water.configure", args, |proj| {
                apply_water_edit(proj, "water.configure", args)
            })
        }),
    })?;
    reg.register(CommandDef {
        name: "water.clear",
        domain: "water",
        grant: "stage",
        effect: "edit",
        signature: "base level? keepSpectral?:boolean",
        result: "revision details:object",
        summary: "Clear game.pluginConfigs.ocean (or only bounded bodies/dry when keepSpectral is true) and restore fallback water.",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            ctx.edit("water.clear", args, |proj| {
                apply_water_edit(proj, "water.clear", args)
            })
        }),
    })?;
    reg.register(CommandDef {
        name: "water.inspect",
        domain: "water",
        grant: "read",
        effect: "read",
        signature: "revision? level?",
        result: "revision configured:boolean limits:object",
        summary: "Read the authored ocean/hydrology config, fallback terrain water mode, clock Hz, GPU limits and cosmetic channels.",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            let (rev, proj) = ctx.read_project(args.opt("revision"))?;
            inspect_authored(&proj, &rev, args)
        }),
    })?;
    reg.register(CommandDef {
        name: "water.sample",
        domain: "water",
        grant: "read",
        effect: "read",
        signature: "revision? level? tick?:integer points:array",
        result: "revision tick:integer samples:array",
        summary: "Read up to 256 world XYZ points at the specified wave tick and authored body poses. Returns height, normal, velocity, depth and wake or null.",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            let (rev, proj) = ctx.read_project(args.opt("revision"))?;
            sample_authored(&proj, &rev, args)
        }),
    })?;
    reg.register(CommandDef {
        name: "water.query",
        domain: "water",
        grant: "execute",
        effect: "read",
        signature: "run points:array",
        result: "tick:integer samples:array providers:object providerCost:object",
        summary: "Sample up to 256 world XYZ points at the committed run tick against live ocean and hydrology simulation state.",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            let run_id = args.text("run")?;
            let (_rev, run) = ctx.inspect_run(run_id)?;
            query_live(&run, args)
        }),
    })?;
    Ok(())
}

// ============================================================================
// Core Water Authoring & Query Logic (Migrated from crates/engine/src/water.rs)
// ============================================================================

/// Apply `water.configure` or `water.clear` directly to a `Project`.
pub fn apply_water_edit(project: &mut Project, op: &str, args: &Value) -> Result<Value> {
    // Validate optional level scope when levels are configured.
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
        "water.configure" => {
            let raw = args
                .get("value")
                .context("water.configure requires value: object")?;
            let cfg: OceanConfig =
                serde_json::from_value(raw.clone()).context("invalid ocean/hydrology config")?;
            cfg.validate_non_empty().map_err(anyhow::Error::msg)?;
            cfg.validate_owners(project).map_err(anyhow::Error::msg)?;
            let serialized = serde_json::to_value(&cfg)?;
            project
                .game
                .plugin_configs
                .insert("ocean".to_string(), serialized);
            Ok(json!({
                "op": op,
                "level": args["level"],
                "spectral": cfg.spectral.is_some(),
                "bodies": cfg.bodies.len(),
                "dry": cfg.dry.len(),
                "ripples": cfg.ripples.len(),
            }))
        }
        "water.clear" => {
            let keep_spectral = args
                .get("keepSpectral")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let existing = OceanConfig::from_project(project).map_err(anyhow::Error::msg)?;
            let Some(mut cfg) = existing else {
                bail!("no configured water to clear");
            };
            if keep_spectral && cfg.spectral.is_some() {
                ensure!(
                    !cfg.bodies.is_empty() || !cfg.dry.is_empty(),
                    "no bounded water bodies to clear"
                );
                cfg.bodies.clear();
                cfg.dry.clear();
                project
                    .game
                    .plugin_configs
                    .insert("ocean".to_string(), serde_json::to_value(&cfg)?);
                Ok(json!({
                    "op": op,
                    "level": args["level"],
                    "spectral": true,
                    "bodies": 0,
                    "dry": 0,
                }))
            } else {
                project.game.plugin_configs.remove("ocean");
                Ok(json!({
                    "op": op,
                    "level": args["level"],
                    "spectral": false,
                    "bodies": 0,
                    "dry": 0,
                }))
            }
        }
        _ => bail!("unknown water edit {op}"),
    }
}

pub fn parse_tick(args: &Value) -> Result<u32> {
    let tick = args.int("tick", 0)?;
    ensure!(
        tick <= world::MAX_TICKS,
        "tick must be within 0..={}",
        world::MAX_TICKS
    );
    Ok(tick)
}

pub fn inspect_authored(project: &Project, rev: &str, args: &Value) -> Result<Value> {
    let scoped = engine::levels::scope(project, args)?;
    let level = scoped.game.environment.water_y;
    let terrain = scoped.game.terrain();
    let cfg = OceanConfig::from_project(&scoped).map_err(anyhow::Error::msg)?;
    let cfg_val = cfg.as_ref().map(|c| serde_json::to_value(c).unwrap_or(Value::Null));
    Ok(json!({
        "revision": rev,
        "configured": cfg.is_some(),
        "spectral": cfg.as_ref().is_some_and(|c| c.spectral.is_some()),
        "fallback": terrain.water,
        "waterY": level,
        "config": cfg_val,
        "hydrology": cfg_val,
        "limits": {
            "patches": MAX_TILES,
            "waves": MAX_WAVES,
            "perBody": MAX_WAVES_PER_BODY,
            "dry": MAX_DRY,
            "wakes": MAX_WAKES,
            "hulls": MAX_HULLS,
            "pieces": MAX_PIECES,
            "rocks": MAX_ROCKS,
            "ripplesPer20Ticks": MAX_IMPULSES,
            "storageBytes": HYDRO_GPU_BYTES,
        },
        "clockHz": world::HZ,
        "cosmetic": ["foam", "wake", "microRipples"],
    }))
}

pub fn sample_authored(project: &Project, rev: &str, args: &Value) -> Result<Value> {
    let scoped = engine::levels::scope(project, args)?;
    let tick = parse_tick(args)?;
    let seconds = tick as f32 / world::HZ as f32;
    let cfg = OceanConfig::from_project(&scoped)
        .map_err(anyhow::Error::msg)?
        .unwrap_or_default();
    let configured = scoped.game.plugin_configs.contains_key("ocean");
    let space = AuthoredSpace::new(&scoped).map_err(anyhow::Error::msg)?;
    let mut state = OceanState::from_project(&scoped, cfg, 0, Some(&space.physics))
        .map_err(anyhow::Error::msg)?;
    state.tick = tick;
    state
        .compiled_hydrology
        .update_wakes(scoped.game.terrain(), Some(&space.physics), seconds);
    if state.spectral_active {
        state.rebuild_derived(Some(&space.physics));
    }
    let samples = sample_points_from_state(&state, scoped.game.terrain(), seconds, args)?;
    Ok(json!({
        "revision": rev,
        "tick": tick,
        "seconds": seconds,
        "units": "m",
        "poses": "authored",
        "configured": configured,
        "samples": samples,
    }))
}

pub fn query_live(run: &Run, args: &Value) -> Result<Value> {
    let stage = run.nav.stage.as_deref().context("missing game stage")?;
    let game = run.state.play.as_ref().context("missing game")?;
    let tick = run.state.tick;
    let seconds = tick as f32 / world::HZ as f32;

    if let Some(ocean) = run
        .plugin_state("ocean")
        .and_then(|s| s.as_any().downcast_ref::<OceanState>())
    {
        let samples = sample_points_from_state(ocean, &stage.terrain, seconds, args)?;
        return Ok(json!({
            "tick": tick,
            "seconds": seconds,
            "units": "m",
            "poses": "committed",
            "configured": ocean.spectral_active || ocean.compiled_hydrology.configured,
            "samples": samples,
            "providers": { "water": "ocean" },
            "providerCost": {},
        }));
    }

    // Fallback when a run has only legacy Terrain.water without active ocean state.
    let mut hydro = crate::hydrology::CompiledHydrology::from_physics(
        &[],
        &[],
        stage.water_y,
        Some(&game.physics),
    );
    hydro.update_wakes(&stage.terrain, Some(&game.physics), seconds);
    let points = parse_points(args)?;
    let mut samples = Vec::with_capacity(points.len());
    for pt in points {
        let s = hydro.sample(&stage.terrain, pt, seconds);
        samples.push(serde_json::to_value(s)?);
    }
    Ok(json!({
        "tick": tick,
        "seconds": seconds,
        "units": "m",
        "poses": "committed",
        "configured": false,
        "samples": samples,
        "providers": {},
        "providerCost": {},
    }))
}

fn parse_points(args: &Value) -> Result<Vec<[f32; 3]>> {
    let raw = args["points"]
        .as_array()
        .context("points must be a list of [x,y,z]")?;
    ensure!(
        (1..=world::budgets::SAFE_MAX_COUNT).contains(&raw.len()),
        "expected at least 1 XYZ point"
    );
    let mut out = Vec::with_capacity(raw.len());
    for (i, p) in raw.iter().enumerate() {
        let point: [f32; 3] = serde_json::from_value(p.clone())
            .with_context(|| format!("points[{i}] must be [x,y,z]"))?;
        validate_point(point).map_err(anyhow::Error::msg)?;
        out.push(point);
    }
    Ok(out)
}

fn sample_points_from_state(
    state: &OceanState,
    terrain: &Terrain,
    seconds: f32,
    args: &Value,
) -> Result<Vec<Value>> {
    let points = parse_points(args)?;
    let mut samples = Vec::with_capacity(points.len());
    for pt in points {
        let p = Vec3::from(pt);
        if state.compiled_hydrology.clipped(p, None) {
            samples.push(Value::Null);
            continue;
        }
        let bounded = if state.compiled_hydrology.configured {
            state.compiled_hydrology.sample(terrain, pt, seconds)
        } else {
            None
        };
        let spectral = if state.spectral_active {
            state.sample(p, seconds).map(|s| {
                let floor = state.terrain_snapshot.ground_at(p, 0.0);
                let depth = if s.is_waterfall {
                    0.0
                } else {
                    (s.height - pt[1]).max(0.0)
                };
                let water_depth = if s.is_waterfall {
                    None
                } else {
                    floor.map(|fh| (s.height - fh).max(0.0))
                };
                crate::hydrology::HydroSample {
                    id: "ocean".to_string(),
                    kind: match s.kind {
                        2 => WaterKind::Lake,
                        3 => WaterKind::River,
                        4 => WaterKind::Waterfall,
                        _ => WaterKind::Ocean,
                    },
                    height: s.height,
                    normal: s.normal.to_array(),
                    velocity: s.velocity.to_array(),
                    edge: s.edge,
                    depth,
                    water_depth,
                    submerged: depth > 0.0,
                    foam: s.foam,
                    wake: s.wake,
                }
            })
        } else {
            None
        };

        let chosen = match (bounded, spectral) {
            (Some(b), Some(s)) => {
                if b.kind == WaterKind::Waterfall {
                    Some(b)
                } else if b.height >= s.height {
                    Some(b)
                } else {
                    Some(s)
                }
            }
            (Some(b), None) => Some(b),
            (None, Some(s)) => Some(s),
            (None, None) => {
                if !state.spectral_active && !state.compiled_hydrology.configured {
                    state.compiled_hydrology.sample(terrain, pt, seconds)
                } else {
                    None
                }
            }
        };
        samples.push(serde_json::to_value(chosen)?);
    }
    Ok(samples)
}

// ============================================================================
// Native Ocean Cooker (Ported 1:1 from plugins/ocean/cook/{document,tool}.rs)
// ============================================================================

type CookResult<T> = std::result::Result<T, String>;

fn presets() -> Value {
    serde_json::from_str(include_str!("presets.json")).expect("embedded ocean presets.json")
}

fn fields_contract() -> Value {
    json!({
        "Hull": {
            "ballast":   { "default": -1, "min": -1, "max": 1000, "type": "f32" },
            "bowMinusZ": { "default": false, "type": "bool" },
            "columns":   { "count": 12, "min": -1000, "max": 1000, "type": "vec4" },
            "damping":   { "default": 0.6, "min": 0, "max": 3, "type": "f32" },
            "density":   { "default": 1025, "min": 1, "max": 2000, "type": "f32" },
            "drag":      { "default": [0.13, 1.1, 1.05], "min": 0, "max": 8, "type": "vec3" },
            "friction":  { "default": 0.04, "min": 0, "max": 8, "type": "f32" },
            "heights":   { "count": 12, "min": 0, "max": 1000, "type": "f32" },
            "lift":      { "default": [0.18, 0.52], "min": 0, "max": 4, "type": "vec2" },
            "spin":      { "default": 0.24, "min": 0, "max": 8, "type": "f32" },
            "wake":      { "default": 1, "min": 0, "max": 8, "type": "f32" }
        },
        "Rock": {
            "radius": { "default": 1, "min": 0.05, "max": 32, "type": "f32" },
            "top":    { "default": 1, "min": -100, "max": 100, "type": "f32" }
        },
        "configure": {
            "current":  { "min": -80, "max": 80, "type": "vec2" },
            "fetch":    { "min": 1, "max": 10000000, "type": "f32" },
            "foamLife": { "min": 0.05, "max": 10, "type": "f32" },
            "level":    { "min": -9000, "max": 9000, "type": "f32" },
            "seed":     { "min": 0, "max": 16777215, "type": "u32" },
            "sources":  { "min": 0, "max": 511, "type": "u32" },
            "swellA":   { "min": -192, "max": 192, "type": "vec4" },
            "swellB":   { "min": -192, "max": 192, "type": "vec4" },
            "weather":  { "min": 0, "max": 1, "type": "f32" },
            "wind":     { "min": -50, "max": 50, "type": "vec2" }
        },
        "ripple": {
            "amplitude": { "min": -3, "max": 3, "type": "f32" },
            "point":     { "min": -100000, "max": 100000, "type": "vec2" },
            "radius":    { "min": 0.1, "max": 16, "type": "f32" }
        },
        "sample": {
            "point": { "min": -100000, "max": 100000, "type": "vec3" }
        }
    })
}

fn methods_metadata() -> Value {
    json!({
        "describe": {
            "description": "Discover Ocean controls, field bounds, hull data, presets, source switches, units and authoring actions.",
            "example": {}
        },
        "create": {
            "description": "Create an editable sea and optional vessels, rocks and timed ripples. Returns source and a project plan.",
            "example": { "preset": "lagoon" }
        },
        "edit": {
            "description": "Edit an Ocean source atomically with JSON Pointer add, remove, replace or test operations. Recheck the full sea, hulls and event schedule.",
            "example": { "preset": "passage", "ops": [{ "op": "replace", "path": "/sea/wind", "value": [-11, 3] }] }
        },
        "validate": {
            "description": "Check one source document, including registration caps, pressure geometry and ripple admission. Read report.ok and report.issues.",
            "example": { "preset": "shore" }
        },
        "spectrum": {
            "description": "Predict the coupled wind and JONSWAP band energy, swell wavelengths, speeds, periods and resolution warnings.",
            "example": { "preset": "passage", "weatherWind": 1.7, "volumeVelocity": [0.4, -0.2] }
        },
        "trim": {
            "description": "Compute sealed displacement, equilibrium height, maximum draft, reserve mass, center of buoyancy and upright column forces for each upright hull.",
            "example": { "preset": "passage" }
        },
        "compile": {
            "description": "Emit game.pluginConfigs.ocean, native entity pluginData, Psychoscript calls and a smoke verification plan.",
            "example": { "preset": "passage" }
        }
    })
}

fn cook_notes() -> Value {
    json!({
        "version": 1,
        "source": "Supply preset or inline args.source (up to 64 MiB).",
        "edit": "Atomic JSON Pointer operations add, replace, remove and test. Supply ops[1..32]. Optional expected uses report.documentSha256 over canonical source.",
        "write": "Apply compiled pluginConfig via water.configure or plan.patchOps via scene.patch."
    })
}

fn object<'a>(v: &'a Value, path: &str) -> CookResult<&'a serde_json::Map<String, Value>> {
    v.as_object()
        .ok_or_else(|| format!("{path} expects an object"))
}

fn check_keys(v: &Value, path: &str, keys: &[&str]) -> CookResult<()> {
    for key in object(v, path)?.keys() {
        if !keys.contains(&key.as_str()) {
            return Err(format!("{path}.{key} is unknown"));
        }
    }
    Ok(())
}

fn cook_id<'a>(v: &'a Value, path: &str) -> CookResult<&'a str> {
    let name = v.as_str().ok_or_else(|| format!("{path} expects a name"))?;
    if name.len() > 48
        || !name.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
    {
        return Err(format!(
            "{path} needs 1 to 48 ASCII letters, digits and underscores beginning with a letter"
        ));
    }
    Ok(name)
}

fn list<'a>(v: &'a Value, k: &str, path: &str, max: usize) -> CookResult<&'a [Value]> {
    match v.get(k) {
        None => Ok(&[]),
        Some(Value::Array(rows)) if rows.len() <= max => Ok(rows),
        _ => Err(format!(
            "{path}.{k} expects an array of at most {max} entries"
        )),
    }
}

fn number(v: &Value, path: &str, min: f64, max: f64) -> CookResult<f64> {
    v.as_f64()
        .filter(|x| x.is_finite() && *x >= min && *x <= max)
        .ok_or_else(|| format!("{path} expects a finite number within [{min}, {max}]"))
}

fn uint(v: &Value, path: &str, min: u64, max: u64) -> CookResult<u64> {
    v.as_u64()
        .filter(|x| *x >= min && *x <= max)
        .ok_or_else(|| format!("{path} expects an integer within [{min}, {max}]"))
}

fn vector(v: &Value, path: &str, n: usize, min: f64, max: f64) -> CookResult<Vec<f64>> {
    let xs = v
        .as_array()
        .filter(|a| a.len() == n)
        .ok_or_else(|| format!("{path} needs {n} numbers"))?;
    xs.iter()
        .enumerate()
        .map(|(i, x)| number(x, &format!("{path}[{i}]"), min, max))
        .collect()
}

fn vec_len(xs: &[f64]) -> f64 {
    xs.iter().map(|x| x * x).sum::<f64>().sqrt()
}

fn check_field(v: &Value, desc: &Value, path: &str) -> CookResult<()> {
    let lo = desc["min"].as_f64().unwrap_or(-f32::MAX as f64);
    let hi = desc["max"].as_f64().unwrap_or(f32::MAX as f64);
    match desc["type"].as_str().unwrap_or("") {
        "bool" if v.is_boolean() => (),
        "entity" => {
            cook_id(v, path)?;
        }
        "u32" => {
            uint(v, path, lo.max(0.0) as u64, hi.min(u32::MAX as f64) as u64)?;
        }
        "f32" => {
            number(v, path, lo, hi)?;
        }
        q @ ("vec2" | "vec3" | "vec4" | "quat") => {
            let n = match q {
                "vec2" => 2,
                "vec3" => 3,
                _ => 4,
            };
            let xs = vector(v, path, n, lo, hi)?;
            if q == "quat" && (vec_len(&xs) - 1.0).abs() > 0.00004 {
                return Err(format!("{path} needs a unit quaternion"));
            }
        }
        _ => return Err(format!("{path} expects {}", desc["type"])),
    }
    Ok(())
}

fn typed(v: &Value, desc: &Value, path: &str, all: bool) -> CookResult<()> {
    let rules = object(desc, "field contract")?;
    for (k, val) in object(v, path)? {
        let p = format!("{path}.{k}");
        let d = rules.get(k).ok_or_else(|| format!("{p} is unknown"))?;
        if let Some(n) = d["count"].as_u64() {
            let xs = val
                .as_array()
                .filter(|xs| xs.len() == n as usize)
                .ok_or_else(|| format!("{p} needs exactly {n} entries"))?;
            for (i, x) in xs.iter().enumerate() {
                check_field(x, d, &format!("{p}[{i}]"))?;
            }
        } else {
            check_field(val, d, &p)?;
        }
    }
    if all {
        for k in rules.keys() {
            if v.get(k).is_none() {
                return Err(format!("{path}.{k} is required"));
            }
        }
    }
    Ok(())
}

/// Normalize integral floats and negative zero to integer JSON tokens for stable SHA-256 identity.
pub fn normalize_document(value: &mut Value) {
    match value {
        Value::Array(a) => a.iter_mut().for_each(normalize_document),
        Value::Object(o) => o.values_mut().for_each(normalize_document),
        Value::Number(n) if n.is_f64() => {
            if let Some(x) = n.as_f64() {
                if x.abs() <= 9_007_199_254_740_991.0 && x.fract() == 0.0 {
                    *n = (x as i64).into();
                }
            }
        }
        _ => (),
    }
}

pub fn document_digest(v: &Value) -> String {
    format!("{:x}", Sha256::digest(serde_json::to_vec(v).unwrap_or_default()))
}

/// Apply RFC 6902 JSON Pointer ops with optional SHA-256 `expected` precondition.
pub fn patch_document(mut source: Value, args: &Value) -> CookResult<Value> {
    normalize_document(&mut source);
    let mut canonical = args.clone();
    normalize_document(&mut canonical);
    let ops = list(&canonical, "ops", "args", world::budgets::SAFE_MAX_COUNT)?;
    if ops.is_empty() {
        return Err("edit expects at least 1 op".into());
    }
    if let Some(expected) = args.get("expected") {
        if expected.as_str() != Some(&document_digest(&source)) {
            return Err("expected differs from the source document fingerprint".into());
        }
    }
    for (i, op) in ops.iter().enumerate() {
        let tag = format!("ops[{i}]");
        check_keys(op, &tag, &["op", "path", "value"])?;
        let action = op["op"]
            .as_str()
            .ok_or_else(|| format!("{tag}.op is required"))?;
        let path = op["path"]
            .as_str()
            .filter(|s| s.starts_with('/') && s.len() <= 256 && s.matches('/').count() <= 12)
            .ok_or_else(|| {
                format!("{tag}.path needs an absolute JSON Pointer up to 12 levels")
            })?;
        let error = || format!("{tag} cannot {action} {path}");
        if !matches!(action, "add" | "replace" | "remove" | "test")
            || op.get("value").is_some() == (action == "remove")
        {
            return Err(error());
        }
        for token in path.split('~').skip(1) {
            if !token.starts_with(['0', '1']) {
                return Err(error());
            }
        }
        let (parent, key) = path.rsplit_once('/').unwrap();
        let key = key.replace("~1", "/").replace("~0", "~");
        let x = source.pointer_mut(parent).ok_or_else(error)?;
        if action == "test" {
            let actual = if x.is_object() {
                x.get(&key)
            } else {
                key.parse::<usize>()
                    .ok()
                    .filter(|j| j.to_string() == key)
                    .and_then(|j| x.get(j))
            };
            if actual != Some(&op["value"]) {
                return Err(error());
            }
            continue;
        }
        match x {
            Value::Object(o) => {
                if action != "add" && !o.contains_key(&key) {
                    return Err(error());
                }
                if action == "remove" {
                    o.remove(&key);
                } else {
                    o.insert(key, op["value"].clone());
                }
            }
            Value::Array(a) => {
                let j = if key == "-" && action == "add" {
                    a.len()
                } else {
                    let j = key.parse::<usize>().map_err(|_| error())?;
                    if j.to_string() != key {
                        return Err(error());
                    }
                    j
                };
                match action {
                    "add" if j <= a.len() => a.insert(j, op["value"].clone()),
                    "replace" if j < a.len() => a[j] = op["value"].clone(),
                    "remove" if j < a.len() => {
                        a.remove(j);
                    }
                    _ => return Err(error()),
                }
            }
            _ => return Err(error()),
        }
    }
    Ok(source)
}

pub fn preset_document(name: &str) -> CookResult<Value> {
    let sea = presets()
        .get(name)
        .cloned()
        .ok_or_else(|| format!("unknown Ocean preset {name:?}"))?;
    let mut v = json!({
        "schema": 1,
        "name": name,
        "sea": sea,
        "hulls": [],
        "rocks": [],
        "ripples": []
    });
    if matches!(name, "passage" | "crossing") {
        v["hulls"] = json!([{
            "id": "packet",
            "center": [0, 0, 0],
            "massKg": 138000,
            "halfExtents": [8, 3, 2.5],
            "velocity": [5, 0, 0],
            "hull": {}
        }]);
    }
    if name == "shore" {
        v["rocks"] = json!([{"id": "reef", "center": [-8, 0, 2], "radius": 1.9, "top": 1.25}]);
        v["ripples"] = json!([
            {"tick": 2, "point": [8, 4.25], "amplitude": 0.46, "radius": 0.56},
            {"tick": 2, "point": [11, 4.25], "amplitude": 0.46, "radius": 0.56}
        ]);
    }
    Ok(v)
}

fn val_f64(v: &Value) -> f64 {
    v.as_f64().unwrap_or_default()
}

fn opt_f64(v: &Value, k: &str, default: f64) -> f64 {
    v[k].as_f64().unwrap_or(default)
}

pub fn cook_swell(v: &Value) -> Value {
    let x = val_f64(&v[0]);
    let z = val_f64(&v[1]);
    let length = x.hypot(z);
    let requested = val_f64(&v[3]).clamp(4.0, 192.0);
    let amplitude = val_f64(&v[2]).clamp(0.0, 24.0);
    if length <= 1e-6 || amplitude == 0.0 {
        return json!({"active": false, "varianceM2": 0});
    }
    let patch = if requested < 12.8 { 48.0 } else { 192.0 };
    let r = (patch / requested).min(if patch == 48.0 { 11.25 } else { 15.0 });
    let i = (x / length * r).round();
    let j = (z / length * r).round();
    let wavelength = patch / i.hypot(j);
    let period = (TAU * wavelength / 9.81).sqrt();
    json!({
        "active": true,
        "tileM": patch,
        "bin": [i as i32, j as i32],
        "amplitudeM": amplitude,
        "wavelengthM": wavelength,
        "periodS": period,
        "phaseSpeedMps": wavelength / period,
        "steepness": TAU * amplitude / wavelength,
        "varianceM2": amplitude * amplitude / 2.0
    })
}

fn cook_spectrum(sea: &Value, args: &Value) -> CookResult<Value> {
    let mut x = val_f64(&sea["wind"][0]);
    let mut z = val_f64(&sea["wind"][1]);
    let d = x.hypot(z);
    let direction = if d <= 1e-6 {
        [-1.0, 0.0]
    } else {
        [x / d, z / d]
    };
    let mix = val_f64(&sea["weather"]);
    let scaled = if let Some(a) = args.get("weatherWind") {
        number(a, "weatherWind", -10.0, 10.0)? * 5.0
    } else {
        d
    };
    let air = if let Some(a) = args.get("volumeVelocity") {
        vector(a, "volumeVelocity", 2, -256.0, 256.0)?
    } else {
        vec![0.0; 2]
    };
    x += mix * (scaled * direction[0] + air[0] - x);
    z += mix * (scaled * direction[1] + air[1] - z);
    let speed = x.hypot(z);
    let u = if speed <= 1e-6 { 0.0 } else { speed.min(50.0) };
    let scale = u / speed.max(1e-12);
    let fetch = val_f64(&sea["fetch"]);
    let mut variance = 0.0;
    let mut resolved = 0.0;
    let mut peak = 0.0;
    if u > 0.05 {
        let a = 0.076 * (u * u / (9.81 * fetch)).powf(0.22);
        peak = 22.0 * (9.81 * 9.81 / (u * fetch)).cbrt();
        let start = (9.81 * TAU * 0.65 / 192.0).sqrt();
        let end = (9.81 * TAU * 54.0 / 8.0).sqrt();
        let width = (end - start) / 4096.0;
        for i in 0..4096 {
            let w = start + (i as f64 + 0.5) * width;
            let sigma = if w < peak { 0.07 } else { 0.09 };
            let bell = (-0.5 * ((w - peak) / (sigma * peak)).powi(2)).exp();
            let e = a * 9.81 * 9.81 / w.powi(5)
                * (-1.25 * (peak / w).powi(4)).exp()
                * 3.3_f64.powf(bell)
                * width;
            variance += e;
            if w * w < 9.81 * TAU / 4.0 {
                resolved += e;
            }
        }
    }
    let waves = [cook_swell(&sea["swellA"]), cook_swell(&sea["swellB"])];
    let independent = variance + waves.iter().map(|v| val_f64(&v["varianceM2"])).sum::<f64>();
    Ok(json!({
        "effectiveWindMps": [x * scale, z * scale],
        "clipped": speed > 50.0,
        "windSpeedMps": u,
        "windVarianceM2": variance,
        "windLongVarianceM2": resolved,
        "peakPeriodS": if peak > 0.0 { Some(TAU / peak) } else { None },
        "swells": waves,
        "estimatedSignificantHeightM": 4.0 * independent.sqrt(),
        "assumption": "Finite-band JONSWAP plus independent swells. Missing weatherWind preserves authored wind. No Atmosphere sample or local depth correction."
    }))
}

fn cook_trim(row: &Value, hull: &Value, path: &str) -> CookResult<Value> {
    let ext = vector(
        &row["halfExtents"],
        &format!("{path}.halfExtents"),
        3,
        0.01,
        1000.0,
    )?;
    let [l, h, b] = if hull["bowMinusZ"] == true {
        [ext[2], ext[1], ext[0]]
    } else {
        [ext[0], ext[1], ext[2]]
    };
    let rho = opt_f64(hull, "density", 1025.0);
    let mass = number(&row["massKg"], &format!("{path}.massKg"), 0.001, 1e8)?;
    let mut columns = Vec::new();
    if let Some(raw) = hull["columns"].as_array() {
        for (i, q) in raw.iter().enumerate() {
            let x = val_f64(&q[0]);
            let y = val_f64(&q[1]);
            let z = val_f64(&q[2]);
            let area = val_f64(&q[3]);
            if area < 0.0 {
                return Err(format!("{path}.hull.columns[{i}] area must be nonnegative"));
            }
            if area < 1e-8 {
                continue;
            }
            let cap = val_f64(&hull["heights"][i]);
            columns.push([x, y, z, area, if cap > 0.0 { cap } else { 2.0 * h }]);
        }
        if columns.is_empty() {
            return Err(format!(
                "{path}.hull.columns needs a positive area or omit the array for the default hull"
            ));
        }
    } else {
        if hull.get("heights").is_some() {
            return Err(format!("{path}.hull.heights needs custom columns"));
        }
        for (i, s) in [0.66, 0.80, 0.91, 0.83, 0.64, 0.34].into_iter().enumerate() {
            let x = (i as f64 / 3.0 - 5.0 / 6.0 + 0.088545226) * l;
            let keel = -h * [0.60, 0.84, 0.95, 0.94, 0.76, 0.49][i];
            for side in [-1.0, 1.0] {
                columns.push([
                    x,
                    keel,
                    side * b * s * 0.57735026,
                    l * b * s / 3.0,
                    h - keel,
                ]);
            }
        }
    }
    let capacity: f64 = columns.iter().map(|q| q[3] * q[4]).sum();
    let required = mass / rho;
    let min = columns.iter().map(|q| q[1]).fold(f64::INFINITY, f64::min);
    let mut lo = min;
    let mut hi = columns
        .iter()
        .map(|q| q[1] + q[4])
        .fold(f64::NEG_INFINITY, f64::max);
    let volume = |level: f64| -> f64 {
        columns
            .iter()
            .map(|q| q[3] * (level - q[1]).clamp(0.0, q[4]))
            .sum()
    };
    for _ in 0..55 {
        let mid = (lo + hi) * 0.5;
        if volume(mid) < required {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let mut center = [0.0; 3];
    let mut origin_center = [0.0; 3];
    let mut origin_forces = Vec::new();
    let at_origin = volume(0.0);
    let mut plane = 0.0;
    let mut loads = Vec::new();
    let actual = volume(hi);
    for &[x, y, z, area, height] in &columns {
        let depth = (hi - y).clamp(0.0, height);
        let displaced = area * depth;
        if depth > 0.0 && depth < height {
            plane += area;
        }
        for (a, b) in center.iter_mut().zip([x, y + 0.5 * depth, z]) {
            *a += b * displaced / actual.max(1e-10);
        }
        loads.push(displaced * rho * 9.81);
        let base_depth = (-y).clamp(0.0, height);
        let base_area = base_depth * area;
        origin_forces.push(base_area * rho * 9.81);
        for (a, b) in origin_center
            .iter_mut()
            .zip([x, y + base_depth * 0.5, z])
        {
            *a += b * base_area / at_origin.max(1e-10);
        }
    }
    let afloat = required < capacity;
    Ok(json!({
        "id": row["id"],
        "canFloat": afloat,
        "densityKgM3": rho,
        "massKg": mass,
        "capacityM3": capacity,
        "displacementAtOriginM3": at_origin,
        "centerAtOriginM": (at_origin > 0.0).then_some(origin_center),
        "forcesAtOriginN": origin_forces,
        "requiredM3": required,
        "reserveM3": capacity - required,
        "maxMassKg": capacity * rho,
        "reserveKg": capacity * rho - mass,
        "waterplaneM2": plane,
        "centerLocalM": center,
        "originAboveWaterM": afloat.then_some(-hi),
        "draftM": afloat.then_some(hi - min),
        "columnForcesN": loads,
        "heaveStiffnessNPerM": plane * rho * 9.81
    }))
}

pub fn analyse_document(v: &Value, args: &Value) -> CookResult<Value> {
    check_keys(
        v,
        "source",
        &[
            "schema", "name", "sea", "hulls", "rocks", "ripples", "bodies", "dry",
        ],
    )?;
    if v["schema"] != 1 {
        return Err("Ocean expects schema 1".into());
    }
    cook_id(&v["name"], "name")?;
    let fields = fields_contract();
    let sea = &v["sea"];
    let mut sea_for_typed = sea.clone();
    if let Some(obj) = sea_for_typed.as_object_mut() {
        if let Some(cap) = obj.remove("sprayCapacity") {
            uint(&cap, "sea.sprayCapacity", 64, u64::from(MAX_SPRAY_CAPACITY))?;
        }
    }
    typed(&sea_for_typed, &fields["configure"], "sea", true)?;
    let spectrum = cook_spectrum(sea, args)?;
    let mut alerts = Vec::new();
    let flags = sea["sources"].as_u64().unwrap_or(0);
    let active: Vec<_> = SWITCHES
        .iter()
        .enumerate()
        .filter_map(|(i, n)| (flags & (1 << i) != 0).then_some(*n))
        .collect();
    if spectrum["clipped"] == true {
        alerts.push("Wind speed is limited to 50 m/s".to_string());
    }
    for (i, key) in ["swellA", "swellB"].into_iter().enumerate() {
        if !(0.0..=24.0).contains(&val_f64(&sea[key][2]))
            || !(4.0..=192.0).contains(&val_f64(&sea[key][3]))
        {
            alerts.push(format!(
                "sea.{key} amplitude clips to [0,24] and wavelength to [4,192] m"
            ));
        }
        if val_f64(&spectrum["swells"][i]["steepness"]) > 0.44 {
            alerts.push(format!(
                "sea.{key} exceeds the usual deep-water breaking steepness"
            ));
        }
    }

    // Validate optional bounded bodies & dry decks when present alongside spectral sea.
    let mut compiled_bodies = Vec::new();
    let mut compiled_dry = Vec::new();
    if let Some(bodies_val) = v.get("bodies") {
        compiled_bodies = serde_json::from_value(bodies_val.clone())
            .map_err(|e| format!("source.bodies: {e}"))?;
    }
    if let Some(dry_val) = v.get("dry") {
        compiled_dry =
            serde_json::from_value(dry_val.clone()).map_err(|e| format!("source.dry: {e}"))?;
    }

    let mut seen = BTreeSet::new();
    let mut entities = Vec::new();
    let mut actors = Vec::new();
    let mut patch_ops = Vec::new();
    let mut hydro = Vec::new();
    let level = val_f64(&sea["level"]);
    let bottom = level - 12.0;

    for (group, limit) in [("hulls", MAX_HULLS), ("rocks", MAX_ROCKS)] {
        for (i, entry) in list(v, group, "source", limit)?.iter().enumerate() {
            let path = format!("{group}[{i}]");
            let name = cook_id(&entry["id"], &format!("{path}.id"))?;
            if !seen.insert(name) {
                return Err(format!("{path}.id duplicates {name}"));
            }
            let xyz = vector(
                &entry["center"],
                &format!("{path}.center"),
                3,
                -100_000.0,
                100_000.0,
            )?;
            if xyz[0].abs().max(xyz[2].abs()) > 57.5 {
                alerts.push(format!(
                    "{name} is near or outside the local interaction patch"
                ));
            }
            let at = [xyz[0], xyz[1] - bottom, xyz[2]];
            if group == "rocks" {
                check_keys(entry, &path, &["id", "center", "radius", "top"])?;
                let rock = json!({"radius": entry["radius"], "top": entry["top"]});
                typed(&rock, &fields["Rock"], &path, true)?;
                entities.push(json!({"id": name, "at": at, "components": {"Rock": rock}}));
                actors.push(json!({
                    "id": name,
                    "center": xyz,
                    "PluginData": {"ocean.Rock": rock},
                }));
                patch_ops.push(json!({
                    "op": "create",
                    "id": name,
                    "at": xyz,
                    "components": {"PluginData": {"ocean.Rock": rock}}
                }));
            } else {
                check_keys(
                    entry,
                    &path,
                    &["id", "center", "velocity", "halfExtents", "massKg", "hull"],
                )?;
                let velocity = if let Some(q) = entry.get("velocity") {
                    vector(q, &format!("{path}.velocity"), 3, -120.0, 120.0)?
                } else {
                    vec![0.0; 3]
                };
                let hull = entry.get("hull").cloned().unwrap_or_else(|| json!({}));
                typed(&hull, &fields["Hull"], &format!("{path}.hull"), false)?;
                let mut info = cook_trim(entry, &hull, &path)?;
                if let Some(height) = info["originAboveWaterM"].as_f64() {
                    info["equilibriumWorldY"] = json!(level + height);
                    info["initialOffsetM"] = json!(xyz[1] - level - height);
                }
                if info["canFloat"] == false {
                    alerts.push(format!("{name} exceeds sealed capacity and will submerge"));
                }
                hydro.push(info);
                let body = json!({
                    "kind": "dynamic",
                    "mass": entry["massKg"],
                    "canSleep": false,
                    "buoyancy": 0,
                    "velocity": velocity,
                    "terrain": false,
                    "shape": {"type": "box", "halfExtents": entry["halfExtents"]}
                });
                entities.push(json!({
                    "id": name,
                    "at": at,
                    "body": body,
                    "components": {"Hull": hull}
                }));
                actors.push(json!({
                    "id": name,
                    "center": xyz,
                    "Body": body,
                    "PluginData": {"ocean.Hull": hull},
                }));
                patch_ops.push(json!({
                    "op": "create",
                    "id": name,
                    "at": xyz,
                    "components": {"Body": body, "PluginData": {"ocean.Hull": hull}}
                }));
            }
        }
    }

    let mut calls = vec![json!({"tick": 1, "method": "configure", "args": sea})];
    let mut prev_tick: Option<u64> = None;
    let mut scheduled_ripples = Vec::new();
    for (i, event) in list(v, "ripples", "source", MAX_RIPPLES_PER_PLAN)?
        .iter()
        .enumerate()
    {
        let path = format!("ripples[{i}]");
        let tick = uint(&event["tick"], &format!("{path}.tick"), 1, u32::MAX as u64)?;
        if prev_tick.is_some_and(|j| tick < j) {
            return Err(format!("{path} precedes an earlier entry. Sort by tick"));
        }
        prev_tick = Some(tick);
        let mut data = event.clone();
        data.as_object_mut().unwrap().remove("tick");
        typed(&data, &fields["ripple"], &path, true)?;
        calls.push(json!({"tick": tick, "method": "ripple", "args": data}));
        scheduled_ripples.push(crate::schema::ScheduledRipple {
            tick: tick as u32,
            point: [val_f64(&event["point"][0]) as f32, val_f64(&event["point"][1]) as f32],
            amplitude: val_f64(&event["amplitude"]) as f32,
            radius: val_f64(&event["radius"]) as f32,
        });
    }
    if calls.len() > 1 && flags & 8 == 0 {
        alerts.push("Ripple events are muted by the source mask".into());
    }
    if !list(v, "rocks", "source", MAX_ROCKS)?.is_empty() && flags & 256 == 0 {
        alerts.push("The source mask disables rock bathymetry".into());
    }

    let spectral_cfg: crate::schema::SpectralConfig =
        serde_json::from_value(sea.clone()).map_err(|e| format!("source.sea: {e}"))?;
    let plugin_cfg = OceanConfig {
        spectral: Some(spectral_cfg),
        bodies: compiled_bodies,
        dry: compiled_dry,
        ripples: scheduled_ripples,
    };
    plugin_cfg.validate()?;
    let plugin_cfg_val = serde_json::to_value(&plugin_cfg).map_err(|e| e.to_string())?;
    patch_ops.insert(
        0,
        json!({
            "op": "water.configure",
            "value": plugin_cfg_val,
        }),
    );

    let mut sample: Vec<_> = calls
        .iter()
        .filter(|c| c["tick"].as_u64().unwrap_or(0) <= 5)
        .cloned()
        .collect();
    sample.push(json!({"tick": 5, "method": "sample", "args": {"point": [0, level, 0]}}));
    let plan = json!({
        "version": 1,
        "pluginConfig": plugin_cfg_val,
        "patchOps": patch_ops,
        "calls": calls,
        "actors": actors,
        "probe": {
            "id": "ocean",
            "case": {
                "ticks": 5,
                "seed": sea["seed"],
                "terrain": {"form": "flat", "elevation": bottom, "water": "dry"},
                "calls": sample,
                "entities": entities
            }
        }
    });
    Ok(json!({
        "ok": true,
        "issues": [],
        "warnings": alerts,
        "enabled": active,
        "spectrum": spectrum,
        "hulls": hydro,
        "plan": plan,
        "pluginConfig": plugin_cfg_val,
    }))
}

/// Pure entry point for all 7 Ocean cooker methods (`describe`, `create`, `edit`, `validate`,
/// `spectrum`, `trim`, `compile`).
pub fn cook_handle(method: &str, args: &Value) -> CookResult<Value> {
    if method == "describe" {
        check_keys(args, "args", &["requestKey", "session"])?;
        return Ok(json!({
            "id": "ocean",
            "documents": cook_notes(),
            "presets": presets(),
            "methods": methods_metadata(),
            "fields": fields_contract(),
            "example": preset_document("passage")?,
            "switchesByBitIndex": SWITCHES,
            "units": "SI metres, kilograms and seconds. Directions travel in XZ. Hull centers are world XYZ. Upright trim assumes no waves or acceleration. Distances in trim use local +X toward the bow. Per-column forces are reported for active columns in authored order.",
            "limits": {
                "hulls": MAX_HULLS,
                "rocks": MAX_ROCKS,
                "pieces": MAX_PIECES,
                "ripplesPer20Ticks": MAX_IMPULSES,
                "ripplesPerPlan": MAX_RIPPLES_PER_PLAN,
                "patchMetres": 128,
                "spacingM": 0.5
            },
            "wind": "Optional weatherWind is the signed scene control in [-10, 10]. volumeVelocity is the local horizontal air sample. The effective wind includes the configured blend.",
            "execution": "Apply compiled pluginConfig via water.configure or plan.patchOps via scene.patch, and invoke Psychoscript ocean.* methods at runtime."
        }));
    }
    if !matches!(
        method,
        "create" | "edit" | "validate" | "spectrum" | "trim" | "compile"
    ) {
        return Err(format!("unknown ocean cooker method {method}"));
    }

    let mut keys = vec![
        "preset",
        "source",
        "weatherWind",
        "volumeVelocity",
        "requestKey",
        "session",
    ];
    if method == "edit" {
        keys.extend(["ops", "expected"]);
    }
    check_keys(args, "args", &keys)?;

    let mut doc = if let Some(q) = args.get("preset") {
        if args.get("source").is_some() {
            return Err("choose one preset or source".into());
        }
        preset_document(q.as_str().ok_or("preset needs a string")?)?
    } else if method == "create" && args.get("source").is_none() {
        preset_document("lagoon")?
    } else if let Some(src) = args.get("source") {
        object(src, "source")?;
        if serde_json::to_vec(src).map_err(|e| e.to_string())?.len() > COOK_LIMIT {
            return Err(format!("source exceeds {} MiB", COOK_LIMIT / (1024 * 1024)));
        }
        src.clone()
    } else {
        return Err(format!(
            "Supply one preset or inline source document at most {} MiB",
            COOK_LIMIT / (1024 * 1024)
        ));
    };

    normalize_document(&mut doc);
    if method == "edit" {
        doc = patch_document(doc, args)?;
    }

    let mut report = match analyse_document(&doc, args) {
        Ok(r) => r,
        Err(issue) if method == "validate" => {
            return Ok(json!({"ok": false, "issues": [issue], "warnings": []}));
        }
        Err(issue) => return Err(issue),
    };

    let plan = report.as_object_mut().unwrap().remove("plan").unwrap();
    let plugin_config = report
        .as_object_mut()
        .unwrap()
        .remove("pluginConfig")
        .unwrap();
    let sha = document_digest(&doc);
    report["documentSha256"] = json!(sha);

    if matches!(method, "create" | "edit") {
        if serde_json::to_vec(&doc).map_err(|e| e.to_string())?.len() > COOK_LIMIT {
            return Err(format!("source exceeds {} MiB", COOK_LIMIT / (1024 * 1024)));
        }
        report["source"] = doc;
    }
    if matches!(method, "create" | "edit" | "compile") {
        if serde_json::to_vec(&plan).map_err(|e| e.to_string())?.len() > COOK_LIMIT {
            return Err(format!("plan exceeds {} MiB", COOK_LIMIT / (1024 * 1024)));
        }
        report["plan"] = plan;
        report["pluginConfig"] = plugin_config;
    }

    Ok(report)
}

#[allow(dead_code)]
fn _ensure_anyhow_used(_: &anyhow::Error) -> anyhow::Error {
    anyhow!("ocean error")
}
