//! Unified authoring & cooker plugin (`FluidsPlugin: AuthorPlugin`).
//!
//! Ports all 7 legacy cooker commands (`fluids.describe`, `fluids.create`,
//! `fluids.edit`, `fluids.translate`, `fluids.validate`, `fluids.budget`,
//! `fluids.compile`) together with native project authoring commands
//! (`fluids.configure`, `fluids.clear`, `fluids.inspect`), `patch_op`,
//! project validation, and all 5 `PluginComponent` schemas.

use crate::FluidsPlugin;
use crate::detail;
use crate::edit::NATIVE_WORK_CEILING;
use crate::math::fnv1a_24;
use crate::schema::{
    DEFAULT_DETAIL_BRICKS, DEFAULT_DETAIL_PARTICLES, FluidColliderComponent, FluidDomainComponent,
    FluidEmitterComponent, FluidFieldComponent, FluidWatcherComponent, FluidsConfig, MAX_CELLS,
    MAX_COLLIDERS, MAX_CUSTOM_MATERIALS, MAX_DETAIL_BRICKS, MAX_DETAIL_PARTICLES,
    MAX_DETAIL_SLOTS, MAX_FIELDS,
    MAX_PARCELS, MAX_REGIONS, MAX_RESOLUTION_AXIS, MAX_SENSORS, MAX_SOURCES, MIN_DETAIL_BRICKS,
    MIN_DETAIL_PARTICLES, read_entity_component_raw, validate_project_issues,
};
use anyhow::{Context, Result, bail, ensure};
use engine::error::Args;
use engine::plugin::{AuthorCtx, AuthorPlugin, CommandDef, CommandRegistry, SchemaDef, SchemaRegistry};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use world::Project;

const COOK_LIMIT: usize = 512 * 1024 * 1024;
pub const PRESETS: [&str; 9] = [
    "fire", "flood", "fountain", "volcano", "vortex", "campfire", "blaze", "burst", "mud",
];
const SOLVERS: [&str; 5] = ["gas2d", "gas3d", "shallow", "flip2d", "flip3d"];
const MODES: [&str; 3] = ["visual", "gameplay", "combined"];
const INPUTS: [(&str, &str); 5] = [
    ("emitters", "emitter"),
    ("drains", "drain"),
    ("colliders", "collider"),
    ("fields", "field"),
    ("watchers", "watch"),
];
const WORK_LIMIT: u64 = NATIVE_WORK_CEILING;
const GPU_LIMITS: [(&str, u64); 4] = [
    ("bytes", 16 * 1024 * 1024 * 1024),
    ("passes", 4096),
    ("invocations", 1_073_741_824),
    ("vertices", 1_073_741_824),
];

type CookResult<T> = std::result::Result<T, String>;

// ============================================================================
// AuthorPlugin Implementation
// ============================================================================

impl AuthorPlugin for FluidsPlugin {
    fn id(&self) -> world::plugin::PluginId {
        "fluids"
    }

    fn register_commands(&self, reg: &mut CommandRegistry) -> Result<()> {
        register_fluids_commands(reg)?;
        reg.in_patch(&["fluids.configure", "fluids.clear"])
    }

    fn register_schemas(&self, reg: &mut SchemaRegistry) -> Result<()> {
        reg.register(SchemaDef {
            name: FluidDomainComponent::COMPONENT_NAME,
            plugin: "fluids",
            summary: FluidDomainComponent::COMPONENT_SUMMARY,
            schema: FluidDomainComponent::component_schema(),
        })?;
        reg.register(SchemaDef {
            name: FluidEmitterComponent::COMPONENT_NAME,
            plugin: "fluids",
            summary: FluidEmitterComponent::COMPONENT_SUMMARY,
            schema: FluidEmitterComponent::component_schema(),
        })?;
        reg.register(SchemaDef {
            name: FluidColliderComponent::COMPONENT_NAME,
            plugin: "fluids",
            summary: FluidColliderComponent::COMPONENT_SUMMARY,
            schema: FluidColliderComponent::component_schema(),
        })?;
        reg.register(SchemaDef {
            name: FluidFieldComponent::COMPONENT_NAME,
            plugin: "fluids",
            summary: FluidFieldComponent::COMPONENT_SUMMARY,
            schema: FluidFieldComponent::component_schema(),
        })?;
        reg.register(SchemaDef {
            name: FluidWatcherComponent::COMPONENT_NAME,
            plugin: "fluids",
            summary: FluidWatcherComponent::COMPONENT_SUMMARY,
            schema: FluidWatcherComponent::component_schema(),
        })?;
        Ok(())
    }

    fn validate_project(&self, project: &Project, issues: &mut Vec<Value>) {
        for issue in validate_project_issues(project) {
            issues.push(json!({
                "rule": issue.rule,
                "path": issue.path,
                "message": issue.message,
            }));
        }
    }

    fn patch_op(&self, op: &str, step: &Value, project: &mut Project) -> Option<Result<()>> {
        match op {
            "fluids.configure" | "fluids.clear" => {
                Some(apply_fluids_edit(project, op, step).map(|_| ()))
            }
            _ => None,
        }
    }

    fn enrich_example(&self, name: &str, example: &mut Value) {
        if name == "fluids.configure" {
            example["preset"] = json!("fountain");
        }
    }
}

pub fn register_fluids_commands(reg: &mut CommandRegistry) -> Result<()> {
    reg.register(CommandDef {
        name: "fluids.describe",
        domain: "fluids",
        grant: "",
        effect: "read",
        signature: "",
        result: "id presets:array materials:object fields:object resources:object methods:object limits:object",
        summary: "Discover Fluids solver and input contracts, presets, stock materials, thermal radiator, detailed 3D GPU settings and limits.",
        handler: Arc::new(|_ctx, args| cook_handle("describe", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "fluids.create",
        domain: "fluids",
        grant: "",
        effect: "read",
        signature: "preset? source?:object entities?:array providers?:array active?:object",
        result: "ok:boolean source:object plan:object pluginConfig:object documentSha256",
        summary: "Create an editable fluid recipe from a preset or source and compile its typed setup calls and pluginConfig.",
        handler: Arc::new(|_ctx, args| cook_handle("create", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "fluids.edit",
        domain: "fluids",
        grant: "",
        effect: "read",
        signature: "preset? source?:object ops:array expected? entities?:array providers?:array active?:object",
        result: "ok:boolean source:object plan:object pluginConfig:object documentSha256",
        summary: "Apply atomic JSON Pointer operations to a fluid recipe, revalidate references and recompute spatial and solver limits.",
        handler: Arc::new(|_ctx, args| cook_handle("edit", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "fluids.translate",
        domain: "fluids",
        grant: "",
        effect: "read",
        signature: "preset? source?:object offset:array expected? entities?:array providers?:array active?:object",
        result: "ok:boolean source:object plan:object pluginConfig:object documentSha256",
        summary: "Shift every region, free source, nozzle, field, collider and watcher by a world-space vector in metres.",
        handler: Arc::new(|_ctx, args| cook_handle("translate", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "fluids.validate",
        domain: "fluids",
        grant: "",
        effect: "read",
        signature: "preset? source?:object entities?:array providers?:array active?:object",
        result: "ok:boolean issues:array warnings:array",
        summary: "Validate a fluid recipe, material library, bindings, CFL stability, detail share and capacities.",
        handler: Arc::new(|_ctx, args| cook_handle("validate", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "fluids.budget",
        domain: "fluids",
        grant: "",
        effect: "read",
        signature: "preset? source?:object entities?:array providers?:array active?:object",
        result: "ok:boolean allocation:object diagnostics:array warnings:array",
        summary: "Estimate per-region work, directional cell spacing, Courant substeps, detailed 3D GPU grid fit and memory budget.",
        handler: Arc::new(|_ctx, args| cook_handle("budget", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "fluids.compile",
        domain: "fluids",
        grant: "",
        effect: "read",
        signature: "preset? source?:object entities?:array providers?:array active?:object",
        result: "ok:boolean plan:object pluginConfig:object documentSha256",
        summary: "Emit stable 24-bit IDs, game.pluginConfigs.fluids, ordered Psychoscript setup calls and a smoke probe.",
        handler: Arc::new(|_ctx, args| cook_handle("compile", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "fluids.configure",
        domain: "fluids",
        grant: "stage",
        effect: "edit",
        signature: "base level? preset? value?:object",
        result: "revision details:object",
        summary: "Set game.pluginConfigs.fluids from a validated FluidsConfig object or built-in preset name.",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            ctx.edit("fluids.configure", args, |proj| {
                apply_fluids_edit(proj, "fluids.configure", args)
            })
        }),
    })?;
    reg.register(CommandDef {
        name: "fluids.clear",
        domain: "fluids",
        grant: "stage",
        effect: "edit",
        signature: "base level?",
        result: "revision details:object",
        summary: "Remove game.pluginConfigs.fluids from the project.",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            ctx.edit("fluids.clear", args, |proj| {
                apply_fluids_edit(proj, "fluids.clear", args)
            })
        }),
    })?;
    reg.register(CommandDef {
        name: "fluids.inspect",
        domain: "fluids",
        grant: "read",
        effect: "read",
        signature: "revision? level?",
        result: "revision configured:boolean regions:integer detailEnabled:boolean limits:object",
        summary: "Inspect the authored game.pluginConfigs.fluids config, entity fluid components and native limits.",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            let (rev, proj) = ctx.read_project(args.opt("revision"))?;
            inspect_authored(&proj, &rev)
        }),
    })?;
    Ok(())
}

// ============================================================================
// Project Authoring Helpers (`fluids.configure`, `fluids.clear`, `fluids.inspect`)
// ============================================================================

pub fn apply_fluids_edit(project: &mut Project, op: &str, args: &Value) -> Result<Value> {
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
        "fluids.configure" => {
            let raw = if let Some(preset_name) = args.get("preset").and_then(Value::as_str) {
                preset(preset_name).map_err(anyhow::Error::msg)?
            } else {
                args.get("value")
                    .cloned()
                    .context("fluids.configure requires value: object or preset: string")?
            };
            let cfg: FluidsConfig =
                serde_json::from_value(raw.clone()).context("invalid fluids plugin config")?;
            cfg.validate().map_err(anyhow::Error::msg)?;
            let serialized = serde_json::to_value(&cfg)?;
            project
                .game
                .plugin_configs
                .insert("fluids".to_string(), serialized);
            Ok(json!({
                "op": op,
                "level": args["level"],
                "regions": cfg.regions.len(),
                "detailEnabled": cfg.has_detail(),
                "materials": cfg.materials.len(),
                "sharedFields": cfg.shared_fields.len(),
            }))
        }
        "fluids.clear" => {
            if project.game.plugin_configs.remove("fluids").is_none() {
                bail!("no configured fluids plugin to clear");
            }
            Ok(json!({
                "op": op,
                "level": args["level"],
                "cleared": true,
            }))
        }
        _ => bail!("unknown fluids edit op {op}"),
    }
}

fn inspect_authored(project: &Project, rev: &str) -> Result<Value> {
    let cfg = FluidsConfig::from_project(project).map_err(anyhow::Error::msg)?;
    let mut domains = 0usize;
    let mut emitters = 0usize;
    let mut colliders = 0usize;
    let mut fields = 0usize;
    let mut watchers = 0usize;
    for e in &project.scene.entities {
        domains += usize::from(read_entity_component_raw(e, "Domain").is_some());
        emitters += usize::from(read_entity_component_raw(e, "Emitter").is_some());
        colliders += usize::from(read_entity_component_raw(e, "Collider").is_some());
        fields += usize::from(read_entity_component_raw(e, "Field").is_some());
        watchers += usize::from(read_entity_component_raw(e, "Watcher").is_some());
    }
    let issues: Vec<Value> = validate_project_issues(project)
        .into_iter()
        .map(|i| json!({"rule": i.rule, "path": i.path, "message": i.message}))
        .collect();
    Ok(json!({
        "revision": rev,
        "configured": cfg.is_some(),
        "regions": cfg.as_ref().map_or(0, |c| c.regions.len()),
        "detailEnabled": cfg.as_ref().is_some_and(FluidsConfig::has_detail),
        "config": cfg,
        "components": {
            "domains": domains,
            "emitters": emitters,
            "colliders": colliders,
            "fields": fields,
            "watchers": watchers,
        },
        "issues": issues,
        "limits": {
            "regions": MAX_REGIONS,
            "cells": MAX_CELLS,
            "particles": MAX_PARCELS,
            "resolutionAxis": MAX_RESOLUTION_AXIS,
            "sources": MAX_SOURCES,
            "colliders": MAX_COLLIDERS,
            "fields": MAX_FIELDS,
            "watchers": MAX_SENSORS,
            "work": WORK_LIMIT,
        },
    }))
}

// ============================================================================
// Embedded Presets, Material Library, and JSON Document Helpers
// ============================================================================

pub fn preset(name: &str) -> CookResult<Value> {
    let text = match name {
        "fire" => include_str!("data/presets/fire.json"),
        "flood" => include_str!("data/presets/flood.json"),
        "fountain" => include_str!("data/presets/fountain.json"),
        "volcano" => include_str!("data/presets/volcano.json"),
        "vortex" => include_str!("data/presets/vortex.json"),
        "campfire" => include_str!("data/presets/campfire.json"),
        "blaze" => include_str!("data/presets/blaze.json"),
        "burst" => include_str!("data/presets/burst.json"),
        "mud" => include_str!("data/presets/mud.json"),
        _ => return Err(format!("unknown Fluids preset {name:?}")),
    };
    Ok(serde_json::from_str(text).expect("packaged fluids preset"))
}

fn stock_raw() -> Value {
    serde_json::from_str(include_str!("data/materials.json")).expect("embedded materials.json")
}

fn field_schema() -> Value {
    let mut fields: Value =
        serde_json::from_str(include_str!("data/fields.json")).expect("embedded fields.json");
    fields["create"]["resolution"]["max"] = json!(MAX_RESOLUTION_AXIS);
    fields["create"]["particles"]["max"] = json!(MAX_PARCELS);
    fields["detail"]["bricks"] = json!({
        "default": DEFAULT_DETAIL_BRICKS,
        "min": MIN_DETAIL_BRICKS,
        "max": MAX_DETAIL_BRICKS,
        "type": "u32"
    });
    fields["detail"]["particles"] = json!({
        "default": DEFAULT_DETAIL_PARTICLES,
        "min": MIN_DETAIL_PARTICLES,
        "max": MAX_DETAIL_PARTICLES,
        "type": "u32"
    });
    fields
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

fn check_id<'a>(v: &'a Value, path: &str) -> CookResult<&'a str> {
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
            check_id(v, path)?;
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

pub fn normalize(value: &mut Value) {
    match value {
        Value::Array(a) => a.iter_mut().for_each(normalize),
        Value::Object(o) => o.values_mut().for_each(normalize),
        Value::Number(n) if n.is_f64() => {
            if let Some(x) = n.as_f64()
                && x.abs() <= 9_007_199_254_740_991.0
                && x.fract() == 0.0
            {
                *n = (x as i64).into();
            }
        }
        _ => (),
    }
}

pub fn digest(v: &Value) -> String {
    format!("{:x}", Sha256::digest(serde_json::to_vec(v).unwrap()))
}

pub fn patch_document(mut source: Value, args: &Value) -> CookResult<Value> {
    normalize(&mut source);
    let mut canonical = args.clone();
    normalize(&mut canonical);
    let ops = list(&canonical, "ops", "args", world::budgets::SAFE_MAX_COUNT)?;
    if ops.is_empty() {
        return Err("edit expects at least 1 op".into());
    }
    if let Some(expected) = args.get("expected")
        && expected.as_str() != Some(digest(&source).as_str())
    {
        return Err("expected differs from the source document fingerprint".into());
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
            .ok_or_else(|| format!("{tag}.path needs an absolute JSON Pointer up to 12 levels"))?;
        let err = || format!("{tag} cannot {action} {path}");
        if !matches!(action, "add" | "replace" | "remove" | "test")
            || op.get("value").is_some() == (action == "remove")
        {
            return Err(err());
        }
        for token in path.split('~').skip(1) {
            if !token.starts_with(['0', '1']) {
                return Err(err());
            }
        }
        let (parent, key) = path.rsplit_once('/').unwrap();
        let key = key.replace("~1", "/").replace("~0", "~");
        let x = source.pointer_mut(parent).ok_or_else(err)?;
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
                return Err(err());
            }
            continue;
        }
        match x {
            Value::Object(o) => {
                if action != "add" && !o.contains_key(&key) {
                    return Err(err());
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
                    let j = key.parse::<usize>().map_err(|_| err())?;
                    if j.to_string() != key {
                        return Err(err());
                    }
                    j
                };
                match action {
                    "add" if j <= a.len() => a.insert(j, op["value"].clone()),
                    "replace" if j < a.len() => a[j] = op["value"].clone(),
                    "remove" if j < a.len() => {
                        a.remove(j);
                    }
                    _ => return Err(err()),
                }
            }
            _ => return Err(err()),
        }
    }
    Ok(source)
}

fn doc_notes() -> Value {
    json!({
        "version": 1,
        "source": "Pass args.source or args.preset. Up to 512 MiB.",
        "edit": "Atomic JSON Pointer operations add, replace, remove and test. Supply ops[1..32]. Optional expected uses report.documentSha256 over canonical source.",
        "write": "Use fluids.configure with the returned pluginConfig (or preset name) to install into game.pluginConfigs.fluids."
    })
}

// ============================================================================
// Detailed Layer Planning (ported from cook/detail.rs)
// ============================================================================

fn detail_plan(
    size: [f64; 3],
    liquid: bool,
    share: u64,
    capacity: f64,
    initial: f64,
    pool_bricks: u32,
    pool_particles: u32,
) -> Value {
    let size = size.map(|x| x as f32);
    let volume = if liquid {
        (capacity as f32).max(1.15 * initial as f32)
    } else {
        0.0
    };
    let share = (share as u32).clamp(1, MAX_DETAIL_SLOTS as u32);
    let bricks = detail::normalize_bricks(pool_bricks);
    let particles_full = detail::normalize_particles(pool_particles);
    let atlas_h = detail::atlas_height_for_bricks_and_slots(bricks, share);
    let bricks_pair = [bricks, (bricks / 4).max(32)];
    let particles_pair = [particles_full, (particles_full / 4).max(256)];
    let rows = [0, 1].map(|q| {
        let bricks_slot = (bricks_pair[q] / share).max(1);
        let particles_slot = (particles_pair[q] / share).max(64);
        let n = detail::fit(
            size,
            bricks_slot,
            particles_slot,
            volume,
            (atlas_h / share).max(16),
        )
        .map(|k| 8 * k);
        let spacing: [f64; 3] = std::array::from_fn(|k| size[k] as f64 / n[k] as f64);
        let particles = if liquid { particles_slot } else { 0 };
        json!({
            "bricks": bricks_slot,
            "cells": n,
            "cellSize": spacing,
            "particles": particles,
            "capacityM3": spacing.iter().product::<f64>() / 8.0 * particles as f64
        })
    });
    json!({"standard": rows[0], "compact": rows[1]})
}

fn detail_check(
    config: &Value,
    rules: &Value,
    solver: u64,
    mode: u64,
    path: &str,
) -> CookResult<()> {
    typed(config, rules, path, false)?;
    if !matches!(solver, 2 | 3 | 5) || mode == 2 {
        return Err(format!(
            "{path} requires gas3d, shallow or flip3d in visual or combined mode"
        ));
    }
    if config.get("region").is_some() || !config["enabled"].is_boolean() {
        return Err(format!(
            "{path} requires explicit enabled. Its region comes from the owner"
        ));
    }
    Ok(())
}

fn detail_share(config: &Value, others: &mut Vec<u64>, path: &str) -> CookResult<u64> {
    let n = match config.get("share") {
        Some(v) => number(v, &format!("{path}.share"), 1.0, MAX_DETAIL_SLOTS as f64)? as u64,
        None => 1,
    };
    if others.len() >= MAX_DETAIL_SLOTS {
        return Err(format!(
            "{path} allows at most {MAX_DETAIL_SLOTS} detailed regions"
        ));
    }
    others.push(n);
    Ok(n)
}

fn detail_covered(region: &Value, row: &Value, solver: u64) -> Option<u64> {
    let shape = row["shape"].as_u64().unwrap_or(2);
    if solver > 3 || !matches!(shape, 2 | 3) || row.get("target").is_some() {
        return None;
    }
    let v = |o: &Value, k: &str, d: f64| -> [f64; 3] {
        std::array::from_fn(|i| o[k][i].as_f64().unwrap_or(d))
    };
    let quat = |o: &Value| -> [f64; 4] {
        std::array::from_fn(|i| o["rotation"][i].as_f64().unwrap_or([0.0, 0.0, 0.0, 1.0][i]))
    };
    let (size, n) = (v(region, "size", 1.0), v(region, "resolution", 1.0));
    let (origin, turn) = (v(region, "center", 0.0), quat(region));
    let (center, half, q) = (v(row, "center", 0.0), v(row, "half", 0.5), quat(row));
    let back = [-q[0], -q[1], -q[2], q[3]];
    let mut hits = 0u64;
    for z in 0..n[2] as u64 {
        for y in 0..n[1] as u64 {
            for x in 0..n[0] as u64 {
                let c = [x, y, z];
                let local = std::array::from_fn(|i| size[i] * ((c[i] as f64 + 0.5) / n[i] - 0.5));
                let p = rotate_f64(turn, local);
                let mut d: [f64; 3] = std::array::from_fn(|i| origin[i] + p[i] - center[i]);
                if solver == 3 || shape == 3 {
                    d[1] = 0.0;
                }
                let d = rotate_f64(back, d);
                hits += u64::from((0..3).all(|i| d[i].abs() <= half[i]));
            }
        }
    }
    Some(hits)
}

fn rotate_f64(q: [f64; 4], v: [f64; 3]) -> [f64; 3] {
    let cross = |a: [f64; 3], b: [f64; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let u = [q[0], q[1], q[2]];
    let t = cross(u, v).map(|x| 2.0 * x);
    let s = cross(u, t);
    std::array::from_fn(|i| v[i] + q[3] * t[i] + s[i])
}

// ============================================================================
// Cooker Logic (ported from cook/tool.rs)
// ============================================================================

fn handle_id(ids: &mut BTreeMap<String, u32>, s: &str, path: &str) -> CookResult<u32> {
    let h = fnv1a_24(s);
    if let Some((name, _)) = ids
        .iter()
        .find(|(name, k)| **k == h && name.as_str() != s)
    {
        return Err(format!(
            "{path} has a 24-bit ID collision with {name}. Rename one entry"
        ));
    }
    ids.insert(s.to_owned(), h);
    Ok(h)
}

fn whole(v: &Value, key: &str, d: u64) -> u64 {
    v[key].as_u64().unwrap_or(d)
}

fn real(v: &Value, key: &str, d: f64) -> f64 {
    v[key].as_f64().unwrap_or(d)
}

fn enumeration(x: &Value, opts: &[&str], path: &str) -> CookResult<u64> {
    opts.iter()
        .position(|s| x == *s)
        .map(|n| n as u64 + 1)
        .ok_or_else(|| format!("{path} expects one of {}", opts.join(", ")))
}

fn xyz(v: &Value, key: &str, default: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| v[key][i].as_f64().unwrap_or(default[i]))
}

fn name_set<'a>(args: &'a Value, key: &str) -> CookResult<BTreeSet<&'a str>> {
    let mut entries = BTreeSet::new();
    for (i, v) in list(args, key, "args", world::budgets::SAFE_MAX_COUNT)?
        .iter()
        .enumerate()
    {
        let label = format!("args.{key}[{i}]");
        let s = check_id(v, &label)?;
        if !entries.insert(s) {
            return Err(format!("{label} duplicates {s}"));
        }
    }
    Ok(entries)
}

fn translate_doc(source: &mut Value, offset: &Value) -> CookResult<()> {
    let shift = vector(offset, "offset", 3, -20_000.0, 20_000.0)?;
    let apply = |v: &mut Value| -> CookResult<()> {
        object(v, "entry")?;
        if v.get("target").is_some() {
            return Ok(());
        }
        let mut center = if let Some(p) = v.get("center") {
            vector(p, "center", 3, -10_000.0, 10_000.0)?
        } else {
            vec![0.0; 3]
        };
        for i in 0..3 {
            center[i] += shift[i];
        }
        v["center"] = json!(center);
        Ok(())
    };
    if let Some(fields) = source.get_mut("sharedFields").and_then(Value::as_array_mut) {
        for v in fields {
            apply(v)?;
        }
    }
    if let Some(rows) = source.get_mut("regions").and_then(Value::as_array_mut) {
        for row in rows {
            apply(row)?;
            for (k, _) in INPUTS {
                if let Some(entries) = row.get_mut(k).and_then(Value::as_array_mut) {
                    for v in entries {
                        apply(v)?;
                        if let Some(nozzle) = v.get_mut("nozzle") {
                            apply(nozzle)?;
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

fn allocations(args: &Value) -> CookResult<Value> {
    let empty = json!({});
    let active = args.get("active").unwrap_or(&empty);
    check_keys(
        active,
        "active",
        &["bytes", "passes", "invocations", "vertices"],
    )?;
    let mut data: Value =
        serde_json::from_str(include_str!("data/resources.json")).expect("embedded resources.json");
    let mut total = json!({});
    let mut headroom = json!({});
    for (key, limit) in GPU_LIMITS {
        let required = if key == "passes" {
            data[key].as_u64()
        } else {
            data["gpu"][key].as_u64()
        }
        .unwrap_or(0);
        let n = if let Some(x) = active.get(key) {
            uint(x, &format!("active.{key}"), 0, limit)?
        } else {
            0
        };
        if n + required > limit {
            return Err(format!(
                "active.{key} plus {required} exceeds the project limit {limit}"
            ));
        }
        total[key] = json!(n + required);
        headroom[key] = json!(limit - n - required);
    }
    data["project"] = total;
    data["remaining"] = headroom;
    Ok(data)
}

struct PlannedDomain {
    solver: u64,
    mode: u64,
    plane: usize,
    spacing: [f64; 3],
    size: [f64; 3],
    cells: u64,
    particles: u64,
    work: u64,
    substeps: u64,
    channels: u64,
    limit: f64,
    delay: u64,
    initial: f64,
    speed_at_limit: f64,
}

fn check_grid(v: &Value, path: &str, solver: u64, mode: u64) -> CookResult<PlannedDomain> {
    let size = xyz(v, "size", [0.0; 3]);
    let dims = xyz(v, "resolution", [0.0; 3]);
    let plane = match solver {
        1 | 4 => 2,
        3 => 1,
        _ => 3,
    };
    let mut spacing = [0.0; 3];
    let mut min_dx = f32::MAX;
    let mut cells = 1u64;
    for i in 0..3 {
        let n = dims[i];
        if n.fract() != 0.0
            || (if i == plane { n != 1.0 } else { n < 2.0 })
            || !(1.0..=MAX_RESOLUTION_AXIS as f64).contains(&n)
        {
            return Err(format!(
                "{path}.resolution[{i}] must match the solver plane. Use 1 on the collapsed axis and 2 to {MAX_RESOLUTION_AXIS} elsewhere"
            ));
        }
        spacing[i] = size[i] / n;
        cells *= n as u64;
        if i != plane {
            min_dx = min_dx.min(size[i] as f32 / n as f32);
        }
    }
    if cells > MAX_CELLS as u64 {
        return Err(format!(
            "{path}.resolution requests {cells} cells, limit {MAX_CELLS}"
        ));
    }
    let particles = whole(v, "particles", 0);
    if particles > MAX_PARCELS as u64 || (particles > 0) != (solver >= 4) {
        return Err(format!(
            "{path}.particles requires 1 to {MAX_PARCELS} for FLIP and 0 otherwise"
        ));
    }
    let channels = if mode == 1 {
        0
    } else {
        match solver {
            1 | 2 => 27,
            3 => 71,
            _ => 99,
        }
    };
    if whole(v, "required", 0) & !channels != 0 {
        return Err(format!("{path}.required exceeds channel mask {channels}"));
    }
    let interval = whole(v, "interval", 1);
    let iterations = whole(v, "iterations", 3);
    let max_steps = whole(v, "maxSubsteps", 1);
    let limit = real(v, "maxSpeed", 8.0);
    let substeps = ((limit as f32 * interval as f32 / (60.0 * min_dx * 0.8)).ceil() as u64).max(1);
    let speed_at_limit = 48.0 * min_dx as f64 * max_steps as f64 / interval as f64;
    if substeps > max_steps {
        return Err(format!(
            "{path}.maxSubsteps needs {substeps}, or reduce speed below {speed_at_limit:.5} m/s"
        ));
    }
    let unit = if solver == 3 {
        12_600
    } else {
        [0, 15_600, 18_600, 0, 12_200, 14_100][solver as usize] + 900 * iterations
    };
    let work = 88_000 + substeps * (unit * cells + 8_300 * particles);
    let open = whole(v, "openFaces", 0);
    if (plane == 1 && (open & 12) != 0) || (plane == 2 && (open & 48) != 0) {
        return Err(format!("{path}.openFaces opens a face outside this plane"));
    }
    let terrain = v["terrain"] == true;
    if terrain && solver != 3 {
        return Err(format!("{path}.terrain requires shallow water"));
    }
    let q = v.get("rotation");
    if q.is_some_and(|q| q[0].as_f64().unwrap().abs() + q[2].as_f64().unwrap().abs() > 1e-5) {
        return Err(format!("{path}.rotation must be yaw only"));
    }
    let initial = real(v, "initialVolume", 0.0);
    let delay = whole(v, "returnTicks", 0);
    if delay != 0 && (solver < 4 || interval != 1 || delay > particles) {
        return Err(format!(
            "{path}.returnTicks requires a full-rate FLIP region and one particle slot per tick"
        ));
    }
    let depth = initial as f32 / (size[0] as f32 * size[2] as f32);
    if initial > 0.0 && (solver < 3 || (solver >= 4 && delay == 0) || depth > size[1] as f32) {
        return Err(format!(
            "{path}.initialVolume needs sufficient capacity in a shallow region or a delayed reservoir"
        ));
    }
    if !terrain {
        let slope = xyz(v, "slope", [0.0; 3]);
        let axis = |i: usize| {
            let dx = size[i] as f32 / dims[i] as f32;
            let corner = if slope[i] < 0.0 {
                0.5
            } else {
                dims[i] as f32 - 0.5
            };
            (
                (corner * dx) * slope[i] as f32,
                size[i] as f32 * (slope[i] as f32).min(0.0),
            )
        };
        let (x, a) = axis(0);
        let (z, b) = axis(2);
        if x + z - a - b + depth > size[1] as f32 {
            return Err(format!(
                "{path}.slope plus initial fill exceeds the region height at a cell center"
            ));
        }
    }
    Ok(PlannedDomain {
        solver,
        mode,
        plane,
        spacing,
        size,
        cells,
        particles,
        work,
        substeps,
        channels,
        limit,
        delay,
        initial,
        speed_at_limit,
    })
}

fn load_materials(source: &Value, fields: &Value) -> CookResult<Value> {
    let mut library = stock_raw();
    if let Some(value) = source.get("materials") {
        let entries = object(value, "materials")?;
        if entries.len() > MAX_CUSTOM_MATERIALS {
            return Err(format!("materials limit {MAX_CUSTOM_MATERIALS} custom records"));
        }
        for (k, item) in entries {
            check_id(&json!(k), "material name")?;
            let path = format!("materials.{k}");
            typed(item, &fields["material"], &path, false)?;
            if item.get("region").is_some() {
                return Err(format!("{path}.region belongs to the solver"));
            }
            if library.get(k).is_none() {
                library[k] = json!({});
            }
            library[k]
                .as_object_mut()
                .unwrap()
                .extend(object(item, &path)?.clone());
        }
    }
    Ok(library)
}

fn check_source_input(row: &Value, method: &str, d: &PlannedDomain, path: &str) -> CookResult<()> {
    let speed = vec_len(&xyz(row, "velocity", [0.0; 3]));
    if speed > d.limit {
        return Err(format!("{path}.velocity exceeds maxSpeed {}", d.limit));
    }
    let draw = whole(row, "supply", 0) > 0;
    if (draw && (method == "drain" || d.delay == 0))
        || (!draw && method == "emitter" && d.delay != 0)
    {
        return Err(format!(
            "{path}.supply must match the delayed reservoir. Drains use supply 0"
        ));
    }
    if draw {
        let volume = real(row, "flowM3s", 0.0) * d.delay as f64 / 60.0;
        if volume > d.initial {
            return Err(format!(
                "{path}.supply needs at least {volume:.6} m3 before the first return"
            ));
        }
    }
    Ok(())
}

fn check_input(row: &Value, method: &str, d: &PlannedDomain, path: &str) -> CookResult<()> {
    let end = whole(row, "end", 0);
    if end != 0 && end < whole(row, "start", 0) {
        return Err(format!("{path}.end precedes start"));
    }
    if row["remove"] == true {
        return Err(format!("{path}.remove cannot remove an input during setup"));
    }
    match method {
        "emitter" | "drain" => check_source_input(row, method, d, path)?,
        "field" => {
            if vec_len(&xyz(row, "axis", [0.0, 1.0, 0.0])) < 1e-4 {
                return Err(format!("{path}.axis is too short"));
            }
            if matches!(whole(row, "kind", 1), 7 | 8) && d.solver >= 3 {
                return Err(format!("{path}.kind 7 and 8 apply to gas only"));
            }
        }
        "collider" => {
            if whole(row, "shape", 1) == 3 {
                if row.get("target").is_none() {
                    return Err(format!("{path}.target must name a box or sphere body"));
                }
            } else {
                for (i, extent) in xyz(row, "half", [0.5; 3]).into_iter().enumerate() {
                    if i != d.plane && extent * 2.0 < d.spacing[i] {
                        return Err(format!(
                            "{path}.half[{i}] is thinner than one cell. Use at least {} m",
                            d.spacing[i] * 0.5
                        ));
                    }
                }
            }
        }
        "watch" => {
            if d.solver < 3 {
                return Err(format!(
                    "{path} watches liquid contact. Use sample queries for gas"
                ));
            }
            if real(row, "enter", 0.6) <= real(row, "exit", 0.4) {
                return Err(format!("{path}.enter must exceed exit"));
            }
        }
        _ => unreachable!(),
    }
    Ok(())
}

pub fn prepare(source: &Value, args: &Value) -> CookResult<(Value, Value)> {
    check_keys(
        source,
        "source",
        &[
            "schema",
            "name",
            "regions",
            "sharedFields",
            "materials",
            "detailBricks",
            "detailParticles",
        ],
    )?;
    if source["schema"] != 1 {
        return Err("Fluids expects schema 1".into());
    }
    check_id(&source["name"], "name")?;
    let base_detail_bricks = match source.get("detailBricks") {
        Some(v) => uint(
            v,
            "detailBricks",
            u64::from(MIN_DETAIL_BRICKS),
            u64::from(MAX_DETAIL_BRICKS),
        )? as u32,
        None => DEFAULT_DETAIL_BRICKS,
    };
    let base_detail_particles = match source.get("detailParticles") {
        Some(v) => uint(
            v,
            "detailParticles",
            u64::from(MIN_DETAIL_PARTICLES),
            u64::from(MAX_DETAIL_PARTICLES),
        )? as u32,
        None => DEFAULT_DETAIL_PARTICLES,
    };
    let fields = field_schema();
    let library = load_materials(source, &fields)?;
    let entities = name_set(args, "entities")?;
    let providers = name_set(args, "providers")?;
    let mut allocation = allocations(args)?;
    let mut ids = BTreeMap::new();
    let mut targets = BTreeSet::new();
    let mut region_ids = BTreeSet::new();
    let mut work = 0u64;
    let mut cells = 0u64;
    let mut particles = 0u64;
    let mut regions = Vec::new();
    let mut diagnostics = Vec::new();
    let mut calls = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let rows = list(source, "regions", "source", MAX_REGIONS)?;
    if rows.is_empty() {
        return Err("regions needs at least one entry".into());
    }
    let shared = list(source, "sharedFields", "source", MAX_FIELDS)?;
    let mut ground = false;
    let mut shares = Vec::new();
    let mut detailed = Vec::new();

    for (i, r) in rows.iter().enumerate() {
        let path = format!("regions[{i}]");
        object(r, &path)?;
        let label = check_id(&r["id"], &format!("{path}.id"))?;
        if !region_ids.insert(label) {
            return Err(format!("{path}.id duplicates {label}"));
        }
        let region = handle_id(&mut ids, label, &path)?;
        let name = check_id(&r["material"], &format!("{path}.material"))?;
        let material = handle_id(&mut ids, name, &path)?;
        let mut response = library
            .get(name)
            .cloned()
            .ok_or_else(|| format!("{path}.material {name} is undefined"))?;
        if let Some(extra) = r.get("response") {
            let p = format!("{path}.response");
            typed(extra, &fields["material"], &p, false)?;
            if extra.get("region").is_some() {
                return Err(format!("{p}.region belongs to the solver"));
            }
            response
                .as_object_mut()
                .unwrap()
                .extend(object(extra, &p)?.clone());
        }
        response["region"] = json!(region);
        typed(
            &response,
            &fields["material"],
            &format!("{path}.material"),
            false,
        )?;
        let solver = enumeration(&r["solver"], &SOLVERS, &format!("{path}.solver"))?;
        let mode = if let Some(m) = r.get("mode") {
            enumeration(m, &MODES, &format!("{path}.mode"))?
        } else {
            3
        };
        for item in list(r, "requires", &path, 32)? {
            let provider = check_id(item, &format!("{path}.requires"))?;
            if !providers.contains(provider) {
                return Err(format!(
                    "{path}.requires {provider}. Supply a provider or an explicit boundary"
                ));
            }
        }
        if r.get("region").is_some() {
            return Err(format!("{path}.region is generated from id"));
        }
        let mut create = r.clone();
        let map = create.as_object_mut().unwrap();
        for key in [
            "id",
            "response",
            "radiator",
            "detail",
            "requires",
            "emitters",
            "drains",
            "colliders",
            "fields",
            "watchers",
        ] {
            map.remove(key);
        }
        create["region"] = json!(region);
        create["solver"] = json!(solver);
        create["mode"] = json!(mode);
        create["material"] = json!(material);
        typed(&create, &fields["create"], &path, false)?;
        if r.get("size").is_none() || r.get("resolution").is_none() {
            return Err(format!("{path} requires explicit size and resolution"));
        }
        let d = check_grid(r, &path, solver, mode)?;
        cells += d.cells;
        particles += d.particles;
        work += d.work;
        if work > WORK_LIMIT {
            return Err(format!(
                "{path} raises estimated work to {work}, limit {WORK_LIMIT}. Reduce resolution, particles or iterations"
            ));
        }
        if r["terrain"] == true {
            ground = true;
            warnings.push(format!(
                "{path}.terrain requires ground coverage and sufficient freeboard at every cell in the actual project"
            ));
        }
        regions.push(json!({
            "region": region,
            "material": material,
            "mode": d.mode,
            "solver": d.solver,
            "cells": d.cells,
            "spacing": d.spacing,
            "substeps": d.substeps,
            "work": d.work,
            "channels": d.channels,
        }));
        calls.push(json!({"method": "create", "args": create}));
        calls.push(json!({"method": "material", "args": response}));
        if let Some(config) = r.get("radiator") {
            let label = format!("{path}.radiator");
            typed(config, &fields["radiator"], &label, false)?;
            if mode != 3 || solver > 2 {
                return Err(format!("{label} requires gas2d or gas3d in combined mode"));
            }
            if config.get("region").is_some() || !config["enabled"].is_boolean() {
                return Err(format!(
                    "{label} requires explicit enabled. Its region comes from the owner"
                ));
            }
            let mut params = config.clone();
            params["region"] = json!(region);
            calls.push(json!({"method": "radiator", "args": params}));
        }
        let mut fine = Value::Null;
        if let Some(config) = r.get("detail") {
            let label = format!("{path}.detail");
            detail_check(config, &fields["detail"], solver, mode, &label)?;
            if config["enabled"] == true {
                let share = detail_share(config, &mut shares, &label)?;
                let capacity = real(config, "capacity", 0.0);
                let bricks = config
                    .get("bricks")
                    .and_then(Value::as_u64)
                    .map_or(base_detail_bricks, |b| (b as u32).max(base_detail_bricks));
                let particles = config
                    .get("particles")
                    .and_then(Value::as_u64)
                    .map_or(base_detail_particles, |p| {
                        (p as u32).max(base_detail_particles)
                    });
                fine = detail_plan(
                    d.size,
                    solver >= 3,
                    share,
                    capacity,
                    d.initial,
                    bricks,
                    particles,
                );
                fine["region"] = json!(region);
                detailed.push(fine.clone());
            }
            let mut params = config.clone();
            params["region"] = json!(region);
            calls.push(json!({"method": "detail", "args": params}));
        }
        let streams = list(r, "emitters", &path, MAX_SOURCES)?.len();
        if streams + list(r, "drains", &path, MAX_SOURCES)?.len() > MAX_SOURCES {
            return Err(format!(
                "{path}.emitters and drains share {MAX_SOURCES} slots"
            ));
        }
        if d.delay != 0 && streams > 1 {
            return Err(format!(
                "{path}.emitters allows one delayed reservoir supply"
            ));
        }
        let mut custom = false;
        let mut seen = BTreeSet::new();
        let mut inlet = 0.0;
        let mut outlet = 0.0;
        for (group, method) in INPUTS {
            let cap = match group {
                "emitters" | "drains" => MAX_SOURCES,
                "colliders" => MAX_COLLIDERS,
                "fields" => MAX_FIELDS,
                "watchers" => MAX_SENSORS,
                _ => 16,
            };
            let local = list(r, group, &path, cap)?;
            let common = if method == "field" { shared } else { &[] };
            if local.len() + common.len() > cap {
                return Err(format!(
                    "{path}.{group} exceeds {cap} entries"
                ));
            }
            for (j, raw) in common.iter().chain(local).enumerate() {
                let key = if j < common.len() {
                    format!("sharedFields[{j}]")
                } else {
                    format!("{path}.{group}[{}]", j - common.len())
                };
                let name = check_id(&raw["id"], &format!("{key}.id"))?;
                let handle = handle_id(&mut ids, name, &key)?;
                if !seen.insert((if group == "drains" { "emitters" } else { group }, handle)) {
                    return Err(format!("{key}.id duplicates {name} in this input group"));
                }
                if raw.get("region").is_some() {
                    return Err(format!("{key}.region is set by the parent region"));
                }
                let mut row = raw.clone();
                let nozzle = row.as_object_mut().and_then(|o| o.remove("nozzle"));
                if nozzle.is_some() && (method != "emitter" || r.get("detail").is_none()) {
                    return Err(format!(
                        "{key}.nozzle shapes the detailed stream of an emitter. Set detail on its region"
                    ));
                }
                row["id"] = json!(handle);
                row["region"] = json!(region);
                typed(&row, &fields[method], &key, false)?;
                check_input(&row, method, &d, &key)?;
                if let Some(target) = raw.get("target") {
                    let entity = check_id(target, &format!("{key}.target"))?;
                    if args.get("entities").is_some() && !entities.contains(entity) {
                        return Err(format!("{key}.target {entity} missing from entities"));
                    }
                    targets.insert(entity);
                    if method == "collider" && whole(raw, "shape", 1) == 3 {
                        warnings.push(format!(
                            "{key}.target {entity} must have a box or sphere body at least one cell thick"
                        ));
                    }
                }
                if method == "field" && row["kind"] == 9 {
                    if custom {
                        return Err(format!(
                            "{key}.kind allows only one custom field per region"
                        ));
                    }
                    custom = true;
                }
                if method == "emitter" {
                    inlet += real(&row, "flowM3s", 0.0);
                }
                if method == "drain" {
                    outlet += real(&row, "flowM3s", 0.0);
                }
                if method == "emitter" && detail_covered(r, &row, d.solver) == Some(0) {
                    warnings.push(format!(
                        "{key} covers no cell center, so its whole flow becomes overflow. Raise half to at least half a cell or use shape 1. A nozzle can keep the detailed stream small"
                    ));
                }
                calls.push(json!({"method": method, "args": row}));
                if let Some(mut nozzle) = nozzle {
                    let label = format!("{key}.nozzle");
                    if nozzle.get("region").is_some() || nozzle.get("source").is_some() {
                        return Err(format!(
                            "{label} takes its region and source from the emitter"
                        ));
                    }
                    if nozzle["remove"] == true {
                        return Err(format!(
                            "{label}.remove cannot remove a nozzle during setup"
                        ));
                    }
                    typed(&nozzle, &fields["nozzle"], &label, false)?;
                    nozzle["region"] = json!(region);
                    nozzle["source"] = json!(handle);
                    calls.push(json!({"method": "nozzle", "args": nozzle}));
                }
            }
        }
        let volume = d.size.iter().product::<f64>();
        let fill = (d.solver == 3 && inlet > outlet && (volume - d.initial) > 0.0)
            .then(|| (volume - d.initial) / (inlet - outlet));
        if !fine.is_null() && d.solver >= 3 && inlet > outlet {
            let room = real(&fine["standard"], "capacityM3", 0.0);
            let compact = real(&fine["compact"], "capacityM3", 0.0);
            let seconds = (room.min(compact) - d.initial).max(0.0) / (inlet - outlet);
            fine["secondsToCapacity"] = json!(seconds);
            if seconds < 5.0 {
                warnings.push(format!(
                    "{path}.detail draws all of the liquid for {seconds:.1} s at full rate. Raise capacity for coarser particles that hold more"
                ));
            }
        }
        let interval = whole(r, "interval", 1);
        let density = real(&response, "density", 1000.0);
        diagnostics.push(json!({
            "name": label,
            "solver": r["solver"],
            "boxVolumeM3": volume,
            "initialLiquidM3": d.initial,
            "initialLiquidKg": density * d.initial,
            "flatInitialDepthM": (d.solver == 3).then(|| d.initial / (d.size[0] * d.size[2])),
            "requestedInM3s": inlet,
            "requestedDrainM3s": outlet,
            "flatFillSecondsAtFullRate": fill,
            "firstReturnSupplyM3": inlet * (d.delay as f64 / 60.0),
            "courantSpeedLimitMps": d.speed_at_limit,
            "stepSeconds": interval as f64 / (60.0 * d.substeps as f64),
            "resolvedHz": 60.0 / interval as f64,
        }));
        if !fine.is_null() {
            diagnostics.last_mut().unwrap()["detail"] = fine;
        }
    }
    if !targets.is_empty() && args.get("entities").is_none() {
        warnings.push("Supply entities to verify target names before installation".into());
    }
    allocation["cells"] = json!(cells);
    allocation["particles"] = json!(particles);
    allocation["work"] = json!(work);
    allocation["remaining"]["work"] = json!(WORK_LIMIT.saturating_sub(work));
    if !detailed.is_empty() {
        allocation["detail"] = json!(detailed);
    }
    let fingerprint = digest(source);
    let mut plan = json!({
        "version": 1,
        "ok": true,
        "issues": [],
        "ids": ids,
        "regions": regions,
        "calls": calls,
        "allocation": allocation,
        "documentSha256": fingerprint,
        "requiredEntities": targets,
        "requiresTerrain": ground,
    });
    if !ground && targets.is_empty() {
        let setup: Vec<_> = calls
            .iter()
            .map(|row| json!({"tick": 1, "method": row["method"], "args": row["args"]}))
            .collect();
        plan["probe"] = json!({"id": "fluids", "case": {"ticks": 3, "seed": 41, "calls": setup}});
    }
    let report = json!({
        "ok": true,
        "issues": [],
        "warnings": warnings,
        "documentSha256": fingerprint,
        "ids": ids,
        "allocation": allocation,
        "regions": regions,
        "diagnostics": diagnostics,
        "requiredEntities": targets,
        "requiresTerrain": ground,
        "standaloneProbe": plan.get("probe").is_some(),
        "forecast": "Full-rate requests before ramp, pulses, blocked cells, loss, overflow or supply limits. Fill time assumes an empty flat bed without obstacles. Actual transfer requires a running solver.",
    });
    Ok((report, plan))
}

/// Entrypoint for all 7 cooker methods (`describe`, `create`, `edit`, `translate`,
/// `validate`, `budget`, `compile`).
pub fn cook_handle(method: &str, args: &Value) -> CookResult<Value> {
    if method == "describe" {
        check_keys(args, "args", &[])?;
        return Ok(json!({
            "id": "fluids",
            "documents": doc_notes(),
            "presets": PRESETS,
            "example": preset("flood")?,
            "materials": stock_raw(),
            "fields": field_schema(),
            "resources": allocations(&json!({}))?,
            "solvers": SOLVERS,
            "modes": MODES,
            "thermal": "Optional region.radiator requires explicit enabled and a combined gas region. Exposes live blackbody point lights via LightFeed.",
            "detail": "Optional region.detail requires explicit enabled and gas3d, shallow or flip3d. Adds a presentation-only detailed 3D GPU simulation lazily allocated only when enabled.",
            "units": "SI world XYZ in metres. A linked center is local to its target. Solver interval and return delay use 60 Hz ticks.",
            "limits": {
                "regions": MAX_REGIONS,
                "perRegion": {
                    "particles": MAX_PARCELS,
                    "cells": MAX_CELLS,
                    "resolutionAxis": MAX_RESOLUTION_AXIS,
                    "emittersPlusDrains": MAX_SOURCES,
                    "colliders": MAX_COLLIDERS,
                    "fields": MAX_FIELDS,
                    "watchers": MAX_SENSORS,
                },
                "work": WORK_LIMIT,
            },
            "context": "entities optionally verifies target names. Supply providers for declared requirements and active for existing GPU allocations.",
            "execution": "Apply pluginConfig via fluids.configure or issue plan.calls through Psychoscript at tick 1.",
            "methods": serde_json::from_str::<Value>(include_str!("data/tools.json")).expect("embedded tools.json"),
        }));
    }
    if !matches!(
        method,
        "create" | "edit" | "translate" | "validate" | "budget" | "compile"
    ) {
        return Err(format!("unknown method {method}"));
    }
    let mut keys = vec!["preset", "source", "entities", "providers", "active"];
    if method == "edit" {
        keys.extend(["ops", "expected"]);
    }
    if method == "translate" {
        keys.extend(["offset", "expected"]);
    }
    check_keys(args, "args", &keys)?;

    let mut source = if let Some(value) = args.get("preset") {
        if args.get("source").is_some() {
            return Err("choose one preset or source".into());
        }
        preset(value.as_str().ok_or("preset expects a string")?)?
    } else if method == "create" && args.get("source").is_none() {
        preset("flood")?
    } else {
        let s = args
            .get("source")
            .ok_or("supply source object or preset name")?
            .clone();
        object(&s, "source")?;
        if serde_json::to_vec(&s).unwrap().len() > COOK_LIMIT {
            return Err("source exceeds document size limit".into());
        }
        s
    };
    normalize(&mut source);

    if method == "edit" {
        source = patch_document(source, args)?;
    }
    if method == "translate" {
        if let Some(expected) = args.get("expected")
            && expected.as_str() != Some(digest(&source).as_str())
        {
            return Err("expected differs from source fingerprint".into());
        }
        translate_doc(&mut source, &args["offset"])?;
        normalize(&mut source);
    }

    let (mut report, plan) = match prepare(&source, args) {
        Ok(pair) => pair,
        Err(issue) if method == "validate" => {
            return Ok(json!({"ok": false, "issues": [issue]}));
        }
        Err(issue) => return Err(issue),
    };

    if let Some(obj) = report.as_object_mut() {
        if matches!(method, "create" | "edit" | "translate") {
            obj.insert("source".into(), source.clone());
        }
        if matches!(method, "create" | "edit" | "translate" | "compile") {
            obj.insert("plan".into(), plan);
            obj.insert("pluginConfig".into(), source);
        }
    }
    Ok(report)
}
