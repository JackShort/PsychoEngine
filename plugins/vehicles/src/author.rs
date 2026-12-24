//! Unified authoring and recipe cooker plugin (`VehiclesPlugin: AuthorPlugin`).
//!
//! Ports all 6 legacy Wasm cooker commands (`vehicles.describe`, `vehicles.create`,
//! `vehicles.edit`, `vehicles.validate`, `vehicles.plan`, `vehicles.fleet`) into
//! native Rust alongside transactional project commands (`vehicles.configure`,
//! `vehicles.clear`, `vehicles.inspect`), `scene.patch` ops, project validation,
//! and all 6 `#[derive(PluginComponent)]` schemas.

use crate::VehiclesPlugin;
use crate::principal;
use crate::schema::{
    DEFAULT_SLOTS, DriveComponent, GroundComponent, MAX_AXLES, MAX_FLEET_BATCH, MAX_GEARS,
    MAX_PARTS, MAX_WHEELS, MassComponent, PartsComponent, RoadComponent, VehicleComponent,
    VehiclesConfig, read_entity_component_raw,
};
use anyhow::{Context, Result, bail, ensure};
use engine::error::Args;
use engine::plugin::{AuthorCtx, AuthorPlugin, CommandDef, CommandRegistry, SchemaDef, SchemaRegistry};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use world::Project;

// ============================================================================
// AuthorPlugin Implementation
// ============================================================================

impl AuthorPlugin for VehiclesPlugin {
    fn id(&self) -> world::plugin::PluginId {
        "vehicles"
    }

    fn register_commands(&self, reg: &mut CommandRegistry) -> Result<()> {
        register_cooker_commands(reg)?;
        register_project_commands(reg)?;
        reg.in_patch(&["vehicles.configure", "vehicles.clear"])
    }

    fn register_schemas(&self, reg: &mut SchemaRegistry) -> Result<()> {
        reg.register(SchemaDef {
            name: VehicleComponent::COMPONENT_NAME,
            plugin: "vehicles",
            summary: VehicleComponent::COMPONENT_SUMMARY,
            schema: VehicleComponent::component_schema(),
        })?;
        reg.register(SchemaDef {
            name: GroundComponent::COMPONENT_NAME,
            plugin: "vehicles",
            summary: GroundComponent::COMPONENT_SUMMARY,
            schema: GroundComponent::component_schema(),
        })?;
        reg.register(SchemaDef {
            name: DriveComponent::COMPONENT_NAME,
            plugin: "vehicles",
            summary: DriveComponent::COMPONENT_SUMMARY,
            schema: DriveComponent::component_schema(),
        })?;
        reg.register(SchemaDef {
            name: PartsComponent::COMPONENT_NAME,
            plugin: "vehicles",
            summary: PartsComponent::COMPONENT_SUMMARY,
            schema: PartsComponent::component_schema(),
        })?;
        reg.register(SchemaDef {
            name: RoadComponent::COMPONENT_NAME,
            plugin: "vehicles",
            summary: RoadComponent::COMPONENT_SUMMARY,
            schema: RoadComponent::component_schema(),
        })?;
        reg.register(SchemaDef {
            name: MassComponent::COMPONENT_NAME,
            plugin: "vehicles",
            summary: MassComponent::COMPONENT_SUMMARY,
            schema: MassComponent::component_schema(),
        })?;
        Ok(())
    }

    fn validate_project(&self, project: &Project, issues: &mut Vec<Value>) {
        for issue in VehiclesConfig::validate_project_issues(project) {
            issues.push(json!({
                "rule": issue.rule,
                "path": issue.path,
                "message": issue.message,
            }));
        }
    }

    fn patch_op(&self, op: &str, step: &Value, project: &mut Project) -> Option<Result<()>> {
        match op {
            "vehicles.configure" | "vehicles.clear" => {
                Some(apply_vehicles_edit(project, op, step).map(|_| ()))
            }
            _ => None,
        }
    }
}

/// Register the 6 recipe authoring & planning commands ported from `plugins/vehicles/cook/`.
pub fn register_cooker_commands(reg: &mut CommandRegistry) -> Result<()> {
    reg.register(CommandDef {
        name: "vehicles.describe",
        domain: "vehicles",
        grant: "",
        effect: "read",
        signature: "type?",
        result: "presets:array types:array capacity:object units:object assembly:object",
        summary: "List public vehicle presets, coordinate conventions, units, capacity, and supported part defaults.",
        handler: Arc::new(|_ctx, args| cook_handle("describe", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "vehicles.create",
        domain: "vehicles",
        grant: "",
        effect: "read",
        signature: "preset? recipe?:object source?:object",
        result: "ok:boolean valid:boolean source:object documentSha256 preview:object",
        summary: "Create and validate an editable Vehicles recipe document from a preset or inline recipe.",
        handler: Arc::new(|_ctx, args| cook_handle("create", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "vehicles.edit",
        domain: "vehicles",
        grant: "",
        effect: "read",
        signature: "preset? recipe?:object source?:object changes:array expected?",
        result: "ok:boolean valid:boolean source:object documentSha256 preview:object",
        summary: "Atomically apply 1-128 RFC 6902 JSON Pointer edits to a Vehicles recipe and revalidate the assembly.",
        handler: Arc::new(|_ctx, args| cook_handle("edit", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "vehicles.validate",
        domain: "vehicles",
        grant: "",
        effect: "read",
        signature: "preset? recipe?:object source?:object",
        result: "ok:boolean valid:boolean errors:array preview?:object",
        summary: "Validate a Vehicles recipe document against assembly rules, inertia invariants, and capacities.",
        handler: Arc::new(|_ctx, args| cook_handle("validate", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "vehicles.plan",
        domain: "vehicles",
        grant: "",
        effect: "read",
        signature: "preset? recipe?:object source?:object",
        result: "ok:boolean valid:boolean plan:object documentSha256",
        summary: "Resolve mount frames, mass/inertia tensors, power graph, channels, body records, and native pluginData.",
        handler: Arc::new(|_ctx, args| cook_handle("plan", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "vehicles.fleet",
        domain: "vehicles",
        grant: "",
        effect: "read",
        signature: "entries:array",
        result: "ok:boolean valid:boolean demand:object capacity:object remaining:object entries:array",
        summary: "Estimate combined vehicle, probe, fuel, byte, and record budgets across proposed assemblies.",
        handler: Arc::new(|_ctx, args| cook_handle("fleet", args).map_err(anyhow::Error::msg)),
    })?;
    Ok(())
}

/// Register transactional project configuration commands (`vehicles.configure`,
/// `vehicles.clear`, `vehicles.inspect`).
pub fn register_project_commands(reg: &mut CommandRegistry) -> Result<()> {
    reg.register(CommandDef {
        name: "vehicles.configure",
        domain: "vehicles",
        grant: "stage",
        effect: "edit",
        signature: "base level? value:object",
        result: "revision details:object",
        summary: "Configure game.pluginConfigs.vehicles (budgets, surface grip tables, water/wind coupling, inline rigs).",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            ctx.edit("vehicles.configure", args, |proj| {
                apply_vehicles_edit(proj, "vehicles.configure", args)
            })
        }),
    })?;
    reg.register(CommandDef {
        name: "vehicles.clear",
        domain: "vehicles",
        grant: "stage",
        effect: "edit",
        signature: "base level?",
        result: "revision details:object",
        summary: "Remove game.pluginConfigs.vehicles from the project.",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            ctx.edit("vehicles.clear", args, |proj| {
                apply_vehicles_edit(proj, "vehicles.clear", args)
            })
        }),
    })?;
    reg.register(CommandDef {
        name: "vehicles.inspect",
        domain: "vehicles",
        grant: "read",
        effect: "read",
        signature: "revision? level?",
        result: "revision configured:boolean config:any vehicles:array roads:array budgets:object",
        summary: "Inspect authored vehicles plugin configuration, bound vehicle/road entities, and active budgets.",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            let (rev, proj) = ctx.read_project(args.opt("revision"))?;
            inspect_authored(&proj, &rev, args)
        }),
    })?;
    Ok(())
}

/// Apply `vehicles.configure` or `vehicles.clear` directly to a `Project`.
pub fn apply_vehicles_edit(project: &mut Project, op: &str, args: &Value) -> Result<Value> {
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
        "vehicles.configure" => {
            let raw = args
                .get("value")
                .context("vehicles.configure requires value: object")?;
            let cfg: VehiclesConfig =
                serde_json::from_value(raw.clone()).context("invalid vehicles config")?;
            cfg.validate().map_err(anyhow::Error::msg)?;
            let serialized = serde_json::to_value(&cfg)?;
            project
                .game
                .plugin_configs
                .insert("vehicles".to_string(), serialized);
            Ok(json!({
                "op": op,
                "level": args["level"],
                "enabled": cfg.enabled,
                "surfaces": cfg.surfaces.len(),
                "vehicles": cfg.vehicles.len(),
                "roads": cfg.roads.len(),
                "maxVehicles": cfg.budgets.max_vehicles,
            }))
        }
        "vehicles.clear" => {
            ensure!(
                project.game.plugin_configs.remove("vehicles").is_some(),
                "no configured vehicles plugin to clear"
            );
            Ok(json!({
                "op": op,
                "level": args["level"],
                "configured": false,
            }))
        }
        _ => bail!("unknown vehicles edit {op}"),
    }
}

pub fn inspect_authored(project: &Project, rev: &str, args: &Value) -> Result<Value> {
    let scoped = engine::levels::scope(project, args)?;
    let cfg = VehiclesConfig::from_project(&scoped).map_err(anyhow::Error::msg)?;
    let mut vehicles = BTreeSet::new();
    let mut roads = BTreeSet::new();
    if let Some(c) = &cfg {
        for id in c.vehicles.keys() {
            vehicles.insert(id.clone());
        }
        for id in c.roads.keys() {
            roads.insert(id.clone());
        }
    }
    for entity in &scoped.scene.entities {
        if read_entity_component_raw(entity, "Vehicle").is_some() {
            vehicles.insert(entity.id.clone());
        }
        if read_entity_component_raw(entity, "Road").is_some() {
            roads.insert(entity.id.clone());
        }
    }
    let budgets = cfg.as_ref().map(|c| c.budgets).unwrap_or_default();
    Ok(json!({
        "revision": rev,
        "configured": cfg.is_some(),
        "config": cfg.as_ref().map(|c| serde_json::to_value(c).unwrap_or(Value::Null)),
        "vehicles": vehicles.into_iter().collect::<Vec<_>>(),
        "roads": roads.into_iter().collect::<Vec<_>>(),
        "budgets": serde_json::to_value(budgets)?,
        "clockHz": world::HZ,
    }))
}

// ============================================================================
// Native Recipe Cooker (Ported 1:1 from plugins/vehicles/cook/)
// ============================================================================

type R<T> = std::result::Result<T, String>;
type Obj = Map<String, Value>;
type V64 = [f64; 3];
type Q64 = [f64; 4];
type Poses = BTreeMap<String, Pose>;

const ZERO: V64 = [0.0; 3];
const IDENTITY: Q64 = [0.0, 0.0, 0.0, 1.0];
const XYZ: [V64; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
const COOK_LIMIT: usize = 16 * 1024 * 1024;
const COUNTS: [&str; 5] = ["vehicles", "casts", "fuel", "bytesPerStage", "records"];

#[derive(Copy, Clone)]
struct Pose {
    at: V64,
    q: Q64,
}

fn add64(a: V64, b: V64) -> V64 {
    std::array::from_fn(|i| a[i] + b[i])
}

fn dot64(a: V64, b: V64) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn mul_q64([x, y, z, w]: Q64, [u, v, r, s]: Q64) -> Q64 {
    [
        w * u + x * s + y * r - z * v,
        w * v - x * r + y * s + z * u,
        w * r + x * v - y * u + z * s,
        w * s - x * u - y * v - z * r,
    ]
}

fn rotate64(q: Q64, [a, b, c]: V64) -> V64 {
    let [x, y, z, w] = q;
    let [i, j, k, _] = mul_q64(mul_q64(q, [a, b, c, 0.0]), [-x, -y, -z, w]);
    [i, j, k]
}

fn hash_utf16(name: &str) -> u32 {
    name.encode_utf16()
        .fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619))
}

fn object<'a>(v: &'a Value, p: &str) -> R<&'a Obj> {
    v.as_object().ok_or_else(|| format!("{p} needs an object"))
}

fn fields(v: &Value, p: &str, names: &[&str]) -> R<()> {
    for key in object(v, p)?.keys() {
        if !names.contains(&key.as_str()) {
            return Err(format!("{p}/{key} is not a supported field"));
        }
    }
    Ok(())
}

fn number(v: &Value, p: &str, a: f64, b: f64) -> R<f64> {
    v.as_f64()
        .filter(|x| x.is_finite() && *x >= a && *x <= b)
        .ok_or_else(|| format!("{p} needs a number in [{a}, {b}]"))
}

fn integer(v: &Value, p: &str, a: u32, b: u32) -> R<u32> {
    let val = number(v, p, a as f64, b as f64)?;
    if val.fract() != 0.0 {
        return Err(format!("{p} needs an integer"));
    }
    Ok(val as u32)
}

fn vector<const K: usize>(v: &Value, p: &str, a: f64, b: f64) -> R<[f64; K]> {
    let xs = v
        .as_array()
        .filter(|x| x.len() == K)
        .ok_or_else(|| format!("{p} needs {K} coordinates"))?;
    let mut out = [0.0; K];
    for (i, x) in xs.iter().enumerate() {
        out[i] = number(x, &format!("{p}/{i}"), a, b)?;
    }
    Ok(out)
}

fn text<'a>(value: &'a Value, path: &str) -> R<&'a str> {
    value
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 256)
        .ok_or_else(|| format!("{path} needs a nonempty string up to 256 bytes"))
}

fn ident(s: &str, n: usize, p: &str) -> R<()> {
    if s.is_empty()
        || s.len() > n
        || !s.as_bytes()[0].is_ascii_alphabetic()
        || !s
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        || matches!(
            s,
            "prototype"
                | "constructor"
                | "toString"
                | "valueOf"
                | "hasOwnProperty"
                | "isPrototypeOf"
                | "toLocaleString"
                | "propertyIsEnumerable"
        )
    {
        return Err(format!(
            "{p} needs a name starting with a letter, with at most {n} letters, digits, dashes or underscores"
        ));
    }
    Ok(())
}

fn name<'a>(v: &'a Value, path: &str) -> R<&'a str> {
    let s = text(v, path)?;
    ident(s, 63, path)?;
    Ok(s)
}

fn unit<const K: usize>(v: &Value, p: &str) -> R<[f64; K]> {
    let a = vector::<K>(v, p, -1.001, 1.001)?;
    if (a.iter().map(|x| x * x).sum::<f64>().sqrt() - 1.0).abs() >= 0.0001 {
        return Err(format!("{p} must have unit length"));
    }
    Ok(a)
}

fn num_at(v: &Value, k: &str) -> f64 {
    v[k].as_f64().unwrap_or(0.0)
}

fn shown(v: &Value, keys: &[&str]) -> Value {
    let mut out = json!({});
    for &k in keys {
        out[k] = v[k].clone();
    }
    out
}

fn within(v: &Value, p: &str, k: &str, lower: f64, upper: f64) -> R<f64> {
    number(&v[k], &format!("{p}/{k}"), lower, upper)
}

fn kind(v: &Value) -> &str {
    v["type"].as_str().unwrap_or("")
}

fn selected(s: &str) -> bool {
    matches!(
        s,
        "thruster" | "propeller" | "aerofoil" | "rudder" | "hover"
    )
}

fn powers(s: &str) -> bool {
    matches!(
        s,
        "engine" | "motor" | "gearbox" | "clutch" | "differential"
    )
}

/// Embedded Vehicles recipe schema and preset catalog (`src/catalog.json`).
pub fn catalog() -> Value {
    serde_json::from_str(include_str!("catalog.json")).expect("embedded vehicles catalog.json")
}

/// Normalize integral floats and `-0.0` to canonical JSON tokens for stable SHA-256 identity.
pub fn normalize_document(value: &mut Value) {
    match value {
        Value::Array(a) => a.iter_mut().for_each(normalize_document),
        Value::Object(o) => o.values_mut().for_each(normalize_document),
        Value::Number(n) if n.is_f64() => {
            if let Some(x) = n.as_f64()
                && x.abs() <= 9_007_199_254_740_991.0
                && x.fract() == 0.0
            {
                *n = (x as i64).into();
            }
        }
        _ => {}
    }
}

pub fn document_digest(v: &Value) -> String {
    format!("{:x}", Sha256::digest(serde_json::to_vec(v).unwrap_or_default()))
}

fn shape(v: &Value, depth: usize) -> R<()> {
    if depth > 32 {
        return Err("Recipe exceeds depth 32".into());
    }
    if let Some(m) = v.as_object() {
        for (k, x) in m {
            if k.len() > 128 || matches!(k.as_str(), "__proto__" | "constructor" | "prototype") {
                return Err("Recipe has a reserved or oversized key".into());
            }
            shape(x, depth + 1)?;
        }
    } else if let Some(a) = v.as_array() {
        for x in a {
            shape(x, depth + 1)?;
        }
    }
    Ok(())
}

fn pointer_token(s: &str) -> R<String> {
    let mut buf = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '~' {
            buf.push(c);
            continue;
        }
        match it.next() {
            Some('0') => buf.push('~'),
            Some('1') => buf.push('/'),
            _ => return Err("Use ~0 for ~ or ~1 for /".into()),
        }
    }
    Ok(buf)
}

fn array_index(key: &str) -> R<usize> {
    if key.is_empty()
        || !key.bytes().all(|c| c.is_ascii_digit())
        || (key.len() > 1 && key.starts_with('0'))
    {
        return Err(format!("Invalid array index {key}"));
    }
    key.parse::<usize>()
        .map_err(|_| "Index outside document".into())
}

fn apply_change(root: &mut Value, op: &Value) -> R<()> {
    fields(op, "operation", &["op", "path", "value"])?;
    let path = text(&op["path"], "path")?;
    let verb = text(&op["op"], "op")?;
    if !matches!(verb, "add" | "replace" | "remove" | "test") {
        return Err("op must be add, replace, remove or test".into());
    }
    if op.get("value").is_some() == (verb == "remove") {
        return Err("Supply value for add, replace and test only".into());
    }
    let parts = path
        .strip_prefix('/')
        .ok_or("Use an absolute JSON Pointer path")?
        .split('/')
        .map(pointer_token)
        .collect::<R<Vec<_>>>()?;
    if parts.len() > 32 {
        return Err("Path exceeds 32 levels".into());
    }
    let (last, parents) = parts.split_last().ok_or("Missing property")?;
    let mut at = root;
    let missing = || format!("{path} does not exist");
    for key in parents {
        at = match at {
            Value::Object(m) => m.get_mut(key),
            Value::Array(a) => a.get_mut(array_index(key)?),
            _ => None,
        }
        .ok_or_else(missing)?;
    }
    let expected = &op["value"];
    match at {
        Value::Object(m) => {
            if verb != "add" && !m.contains_key(last) {
                return Err(missing());
            }
            match verb {
                "test" => {
                    if m.get(last) != Some(expected) {
                        return Err(format!("{path} has changed"));
                    }
                }
                "remove" => {
                    m.remove(last);
                }
                _ => {
                    m.insert(last.clone(), expected.clone());
                }
            }
        }
        Value::Array(a) => {
            let i = if last == "-" && verb == "add" {
                a.len()
            } else {
                array_index(last)?
            };
            if i > a.len() || (i == a.len() && verb != "add") {
                return Err(missing());
            }
            match verb {
                "add" => a.insert(i, expected.clone()),
                "remove" => {
                    a.remove(i);
                }
                "replace" => a[i] = expected.clone(),
                _ => {
                    if &a[i] != expected {
                        return Err(format!("{path} has changed"));
                    }
                }
            }
        }
        _ => return Err(missing()),
    }
    Ok(())
}

fn load_source(args: &Value, catalog: &Value, method: &str) -> R<Value> {
    let allowed = if method == "edit" {
        &["preset", "recipe", "source", "changes", "expected"][..]
    } else {
        &["preset", "recipe", "source"][..]
    };
    fields(args, "args", allowed)?;
    let has_preset = args.get("preset").is_some();
    let has_recipe = args.get("recipe").is_some();
    let has_source = args.get("source").is_some();
    if usize::from(has_preset) + usize::from(has_recipe) + usize::from(has_source) != 1 {
        return Err("Supply exactly one of args.preset, args.recipe, or args.source".into());
    }
    let mut doc = if has_source {
        args["source"].clone()
    } else if has_preset {
        let preset_name = text(&args["preset"], "args/preset")?;
        catalog["presets"]
            .get(preset_name)
            .ok_or_else(|| format!("Unknown preset {preset_name}"))?
            .clone()
    } else {
        args["recipe"].clone()
    };
    normalize_document(&mut doc);
    if method == "edit" {
        if let Some(expected) = args.get("expected") {
            let exp = text(expected, "args/expected")?;
            let actual = document_digest(&doc);
            if actual != exp {
                return Err(format!(
                    "expected documentSha256 {exp} does not match current {actual}"
                ));
            }
        }
        let mut steps = args["changes"].clone();
        normalize_document(&mut steps);
        let ops = steps
            .as_array()
            .filter(|ops| !ops.is_empty() && ops.len() <= 128)
            .ok_or("args/changes needs 1–128 ordered edits")?;
        for (i, op) in ops.iter().enumerate() {
            apply_change(&mut doc, op).map_err(|e| format!("changes/{i}: {e}"))?;
        }
        normalize_document(&mut doc);
    }
    shape(&doc, 0)?;
    object(&doc, "source")?;
    if serde_json::to_vec(&doc).map_err(|e| e.to_string())?.len() > COOK_LIMIT {
        return Err("source exceeds 16 MiB".into());
    }
    Ok(doc)
}

// --- Recipe expansion & mount transform hierarchy (cook/resolve.rs) ---

fn check_header(r: &Value, s: &Value) -> R<()> {
    if r["schema"].as_f64() != Some(1.0) {
        return Err("schema must be version 1".into());
    }
    name(&r["body"], "body")?;
    object(&r["nodes"], "nodes")?;
    if !r["sweep"].is_boolean() {
        return Err("sweep needs a boolean".into());
    }
    let available = s["capabilities"].as_array().ok_or("Missing capabilities")?;
    for (i, feature) in r["required"]
        .as_array()
        .ok_or("required needs a list of capabilities")?
        .iter()
        .enumerate()
    {
        if !available.contains(feature) {
            return Err(format!("required/{i} is unavailable on this release"));
        }
    }
    for (key, lo, hi) in [
        ("mass", 0.001, 1e6),
        ("gravityScale", -100.0, 100.0),
        ("rebound", 0.0, 5.0),
        ("bumpStop", 0.0, 10.0),
        ("steerLimit", 0.0, 1.25),
        ("speedFade", 0.0, 300.0),
        ("ackermann", 0.0, 1.0),
        ("wetLoss", 0.0, 1.0),
        ("brakeTorque", 0.0, 5e5),
        ("parkTorque", 0.0, 5e5),
        ("steerRate", 0.01, 40.0),
    ] {
        number(&r[key], key, lo, hi)?;
    }
    integer(&r["owner"], "owner", 1, 16_777_215)?;
    integer(&r["hold"], "hold", 0, 36_000)?;
    if r["handling"] != "simulation" && r["handling"] != "arcade" {
        return Err("handling must be simulation or arcade".into());
    }
    for k in ["lateralAid", "yawAid"] {
        within(&r["arcade"], "arcade", k, 0.0, 1.0)?;
    }
    within(&r["arcade"], "arcade", "topSpeed", 0.1, 500.0)?;
    for (key, lo, hi) in [
        ("halfExtents", 0.001, 500.0),
        ("centerOfMass", -1000.0, 1000.0),
        ("wind", -1000.0, 1000.0),
        ("aids", 0.0, 1.0),
        ("aeroPoint", -500.0, 500.0),
        ("normalArea", 0.0, 1000.0),
    ] {
        vector::<3>(&r[key], key, lo, hi)?;
    }
    if !r["inertiaOrientation"].is_null() {
        if r["inertia"].is_null() {
            return Err("inertiaOrientation needs explicit inertia".into());
        }
        unit::<4>(&r["inertiaOrientation"], "inertiaOrientation")?;
    }
    if !r["inertia"].is_null() {
        let p = vector::<3>(&r["inertia"], "inertia", 1e-12, 1e13)?;
        if p.iter().any(|&x| x * 2.0 > p.iter().sum::<f64>()) {
            return Err("inertia violates the triangle inequalities".into());
        }
    }
    let anti_roll = r["antiRoll"]
        .as_array()
        .filter(|a| !a.is_empty() && a.len() <= MAX_AXLES)
        .ok_or("antiRoll needs a non-empty array of stiffness values")?;
    for (i, x) in anti_roll.iter().enumerate() {
        number(x, &format!("antiRoll/{i}"), 0.0, 100_000.0)?;
    }
    vector::<2>(&r["aero"], "aero", 0.0, 25.0)?;
    Ok(())
}

fn check_part_common(part: &Value, path: &str, recipe: &Value) -> R<()> {
    within(part, path, "mass", 0.0, 1e6)?;
    within(part, path, "gain", -100.0, 100.0)?;
    if num_at(part, "owner") != num_at(recipe, "owner") {
        return Err(format!("{path}/owner must equal assembly owner"));
    }
    for k in ["input", "vector"] {
        if let Some(v) = part.get(k) {
            name(v, &format!("{path}/{k}"))?;
        }
    }
    if let Some(a) = part.get("axis") {
        let direction = unit::<3>(a, &format!("{path}/axis"))?;
        if let Some(u) = part.get("up")
            && dot64(direction, unit(u, &format!("{path}/up"))?).abs() >= 0.999
        {
            return Err(format!("{path}/up is parallel to the part axis"));
        }
    }
    let vis = &part["visual"];
    if !vis.is_null() {
        let p = format!("{path}/visual");
        object(vis, &p)?;
        if let Some(at) = vis.get("at") {
            vector::<3>(at, &format!("{p}/at"), -5000.0, 5000.0)?;
        }
        if let Some(q) = vis.get("rotation") {
            unit::<4>(q, &format!("{p}/rotation"))?;
        }
        if let Some(component) = vis.get("id") {
            name(component, &format!("{p}/id"))?;
        }
        if let Some(n) = vis.get("node").or_else(|| vis.get("socket")) {
            let key = text(n, &p)?;
            if recipe["nodes"].get(key).is_none() {
                return Err(format!("{p} references unknown node {key}"));
            }
        } else if vis.get("id").is_none() && vis.get("at").is_none() {
            return Err(format!("{p} needs a node, socket, id or at"));
        }
        if let Some(a) = vis.get("axis") {
            let v = if kind(part) == "wheel" {
                XYZ[0]
            } else if let Some(x) = part.get("axis") {
                unit(x, path)?
            } else {
                [0.0, 0.0, -1.0]
            };
            if dot64(v, unit(a, &format!("{p}/axis"))?).abs() <= 0.999 {
                return Err(format!("{p}/axis must align with the part"));
            }
        }
    }
    for (k, lo, hi) in [
        ("bump", 0.0, 5e5),
        ("grip", 0.0, 300.0),
        ("longitudinal", 0.01, 300.0),
        ("lateral", 0.01, 300.0),
        ("brake", 0.0, 4.0),
        ("parking", 0.0, 4.0),
        ("powerScale", -1.0, 1.0),
        ("bias", 1.0, 20.0),
        ("capacity", 0.0, 50_000.0),
        ("engagement", 0.0, 1.0),
        ("maxTorque", 0.0, 50_000.0),
        ("powerKW", 0.0, 5000.0),
        ("rpmLimit", 100.0, 50_000.0),
        ("reduction", 0.1, 100.0),
        ("efficiency", 0.0, 1.0),
        ("idleRPM", 100.0, 10_000.0),
        ("redline", 200.0, 50_000.0),
        ("engineBrake", 0.0, 10_000.0),
        ("upRPM", 0.0, 50_000.0),
        ("downRPM", 0.0, 50_000.0),
        ("rise", 0.0, 1e5),
        ("rpm", 0.0, 1e5),
        ("freeSpeed", 0.0, 1e5),
        ("wash", 0.0, 1e5),
        ("stiffness", 0.0, 1e7),
        ("damping", 0.0, 1e7),
        ("cap", 0.001, 1e7),
        ("deflect", 0.0, 1.4),
        ("incidence", -1.4, 1.4),
        ("induced", 0.0, 10.0),
    ] {
        if part.get(k).is_some() {
            within(part, path, k, lo, hi)?;
        }
    }
    Ok(())
}

fn expand_recipe(c: &Value, doc: &Value) -> R<Value> {
    let s = &c["schema"];
    let nil = json!({});
    let seed = if let Some(k) = doc.get("preset") {
        let k = text(k, "preset")?;
        c["presets"]
            .get(k)
            .ok_or_else(|| format!("Unknown preset {k}"))?
    } else {
        &nil
    };
    let mut result = s["base"].clone();
    for source in [seed, doc] {
        for (k, v) in object(source, "recipe")? {
            if k == "preset" || k == "parts" {
                continue;
            }
            if s["base"].get(k).is_none() {
                return Err(format!("{k} is not an assembly property"));
            }
            result[k] = v.clone();
        }
    }
    let mut aids = s["base"]["arcade"].clone();
    for (k, v) in object(&result["arcade"], "arcade")? {
        if aids.get(k).is_none() {
            return Err(format!("arcade/{k} is not an aid"));
        }
        aids[k] = v.clone();
    }
    result["arcade"] = aids;
    check_header(&result, s)?;

    let seed_parts = object(seed.get("parts").unwrap_or(&nil), "parts")?;
    let changes = object(doc.get("parts").unwrap_or(&nil), "parts")?;
    let mut ids = BTreeMap::new();
    let mut wheels = 0;
    let mut modules = 0;
    let names = seed_parts
        .keys()
        .chain(changes.keys())
        .collect::<BTreeSet<_>>();
    for key in names {
        let path = format!("parts/{key}");
        ident(key, 40, &path)?;
        if key == "body" {
            return Err("parts/body conflicts with the root".into());
        }
        let prev = seed_parts.get(key).unwrap_or(&nil);
        let patch = changes.get(key).unwrap_or(&nil);
        if patch.is_null() {
            continue;
        }
        object(patch, &path)?;
        let class = patch.get("type").unwrap_or(&prev["type"]);
        let t = text(class, &format!("{path}/type"))?;
        let defaults = s["types"]
            .get(t)
            .ok_or_else(|| format!("{path}/type {t} is unknown"))?;
        if t == "wheel" {
            wheels += 1;
        }
        if selected(t) {
            modules += 1;
        }
        if wheels > MAX_WHEELS || modules > MAX_PARTS {
            return Err(format!(
                "parts permits up to {MAX_WHEELS} wheels and {MAX_PARTS} active modules"
            ));
        }
        let mut part = s["mount"].clone();
        part["owner"] = result["owner"].clone();
        part["type"] = json!(t);
        part["id"] = json!((hash_utf16(key) & 0xFF_FFFF).max(1));
        for (k, v) in object(defaults, t)? {
            part[k] = v.clone();
        }
        let previous = if prev["type"] == class.as_str().unwrap_or("") {
            prev
        } else {
            &nil
        };
        for src in [previous, patch] {
            for (k, v) in object(src, &path)? {
                if part.get(k).is_none() {
                    return Err(format!("{path}/{k} is not declared by {t}"));
                }
                part[k] = v.clone();
            }
        }
        let numeric = integer(&part["id"], &format!("{path}/id"), 1, 16_777_215)?;
        if let Some(other) = ids.insert(numeric, key) {
            return Err(format!("{path}/id collides with {other}"));
        }
        check_part_common(&part, &path, &result)?;
        result["parts"][key] = part;
    }
    Ok(result)
}

fn resolve_transforms(parts: &Obj) -> R<Poses> {
    let mut poses = Poses::new();
    for first in parts.keys() {
        if poses.contains_key(first) {
            continue;
        }
        let mut at = first.as_str();
        let mut stack = Vec::new();
        let mut seen = BTreeSet::new();
        while at != "body" && !poses.contains_key(at) {
            if !seen.insert(at) {
                return Err(format!("parts/{at}/parent creates a cycle"));
            }
            let row = parts
                .get(at)
                .ok_or_else(|| format!("Unknown mount parent {at}"))?;
            stack.push(at);
            at = text(&row["parent"], &format!("parts/{at}/parent"))?;
        }
        let mut frame = poses.get(at).copied().unwrap_or(Pose {
            at: ZERO,
            q: IDENTITY,
        });
        for k in stack.into_iter().rev() {
            let row = &parts[k];
            let offset: V64 = vector(&row["at"], &format!("parts/{k}/at"), -1e5, 1e5)?;
            let rotation: Q64 = unit(&row["rotation"], &format!("parts/{k}/rotation"))?;
            frame = Pose {
                at: add64(frame.at, rotate64(frame.q, offset)),
                q: mul_q64(frame.q, rotation),
            };
            poses.insert(k.to_string(), frame);
        }
    }
    Ok(poses)
}

fn resolve_provenance(c: &Value, doc: &Value, recipe: &Value) -> R<Value> {
    let empty = Value::Null;
    let seed = doc["preset"]
        .as_str()
        .and_then(|s| c["presets"].get(s))
        .unwrap_or(&empty);
    let mut result = json!({});
    let origin = |key: &str, local: &Value, prior: &Value| {
        if local.get(key).is_some() {
            "project"
        } else if prior.get(key).is_some() {
            "preset"
        } else {
            "default"
        }
    };
    for key in object(recipe, "recipe")?.keys() {
        result[key] = json!(origin(key, doc, seed));
    }
    for (key, part) in object(&recipe["parts"], "parts")? {
        for field in object(part, "part")?.keys() {
            let path = format!("parts.{key}.{field}");
            result[path] = json!(origin(field, &doc["parts"][key], &seed["parts"][key]));
        }
    }
    Ok(result)
}

// --- Powertrain routing (cook/dynamics.rs) ---

#[derive(Default)]
struct Distribution {
    driven: Vec<String>,
    shares: BTreeMap<String, f64>,
    motor: Value,
    drive: Value,
}

fn compatible(from: &str, to: &str) -> bool {
    match from {
        "engine" => matches!(to, "clutch" | "gearbox" | "differential" | "wheel"),
        "motor" => matches!(to, "gearbox" | "differential" | "wheel"),
        "clutch" => to == "gearbox",
        "gearbox" | "differential" => matches!(to, "differential" | "wheel"),
        _ => false,
    }
}

fn walk_power_graph(parts: &Obj, source: &str, dist: &mut Distribution) -> R<()> {
    let mut seen = BTreeSet::new();
    let mut stack = vec![(source.to_string(), 1.0)];
    while let Some((key, share)) = stack.pop() {
        let item = &parts[&key];
        let path = format!("parts/{key}");
        if !seen.insert(key.clone()) {
            return Err(format!(
                "{path} has duplicate inputs or a cycle in the power graph"
            ));
        }
        if kind(item) == "wheel" {
            dist.shares.insert(key.clone(), share);
            dist.driven.push(key);
            continue;
        }
        let outputs = item["outputs"]
            .as_array()
            .filter(|a| !a.is_empty() && a.len() <= parts.len())
            .ok_or_else(|| format!("{path}/outputs needs a list of distinct destinations"))?;
        let weights: &[Value] = match item.get("weights") {
            None => &[],
            Some(Value::Array(weights)) => weights,
            Some(_) => return Err(format!("{path}/weights needs an array")),
        };
        if !weights.is_empty() && weights.len() != outputs.len() {
            return Err(format!("{path}/weights needs one weight per output"));
        }
        let mut factors = Vec::new();
        for (i, x) in weights.iter().enumerate() {
            factors.push(number(
                x,
                &format!("{path}/weights/{i}"),
                f64::MIN_POSITIVE,
                f64::MAX,
            )?);
        }
        if factors.is_empty() {
            factors.resize(outputs.len(), 1.0);
        }
        let total: f64 = factors.iter().sum();
        if !total.is_finite() {
            return Err(format!(
                "{path}/weights exceeds the numeric range. Scale all weights by the same factor"
            ));
        }
        for (i, dest) in outputs.iter().enumerate().rev() {
            let edge_path = format!("{path}/outputs/{i}");
            let next = name(dest, &edge_path)?;
            let target = parts
                .get(next)
                .ok_or_else(|| format!("{edge_path} references missing part {next}"))?;
            if !compatible(kind(item), kind(target)) {
                return Err(format!(
                    "{edge_path} cannot connect {} to {}",
                    kind(item),
                    kind(target)
                ));
            }
            stack.push((next.to_owned(), share * factors[i] / total));
        }
    }
    for (key, p) in parts {
        if powers(kind(p)) && !seen.contains(key) {
            return Err(format!("parts/{key} is disconnected from the power source"));
        }
    }
    Ok(())
}

fn compile_gearing(d: &mut Value, g: &Value, path: &str) -> R<()> {
    let mut ratios = g["ratios"]
        .as_array()
        .filter(|a| !a.is_empty() && a.len() <= MAX_GEARS)
        .ok_or_else(|| format!("{path}/ratios requires at least one gear"))?
        .clone();
    for (i, x) in ratios.iter().enumerate() {
        number(x, &format!("{path}/ratios/{i}"), 0.01, 100.0)?;
    }
    within(g, path, "finalDrive", 0.01, 100.0)?;
    within(g, path, "reverse", 0.01, 100.0)?;
    let gear = within(g, path, "gear", -1.0, ratios.len() as f64)?;
    if gear.trunc() != gear {
        return Err(format!("{path}/gear needs an integer"));
    }
    for (k, high) in [("shiftTicks", 300), ("lockout", 600)] {
        integer(&g[k], &format!("{path}/{k}"), 0, high)?;
    }
    if !g["automatic"].is_boolean() || num_at(g, "upRPM") <= num_at(g, "downRPM") {
        return Err(format!(
            "{path} needs an automatic flag and upRPM above downRPM"
        ));
    }
    d["gearCount"] = json!(ratios.len());
    let pad = ratios.len().max(8);
    ratios.resize(pad, json!(1));
    d["ratios"] = Value::Array(ratios);
    for k in [
        "automatic",
        "gear",
        "reverse",
        "finalDrive",
        "upRPM",
        "downRPM",
        "shiftTicks",
        "lockout",
    ] {
        d[k] = g[k].clone();
    }
    d["pendingGear"] = g["gear"].clone();
    Ok(())
}

fn route_power(recipe: &Value, parts: &Obj) -> R<Distribution> {
    let mut result = Distribution::default();
    let sources: Vec<_> = parts
        .iter()
        .filter(|(_, p)| matches!(kind(p), "engine" | "motor"))
        .collect();
    if sources.is_empty() {
        if let Some((key, _)) = parts.iter().find(|(_, p)| powers(kind(p))) {
            return Err(format!("parts/{key} has no power source"));
        }
        return Ok(result);
    }
    if sources.len() > 1 {
        return Err("parts allows only one source per common shaft".into());
    }
    let (source, engine) = sources[0];
    walk_power_graph(parts, source, &mut result)?;
    for t in ["gearbox", "clutch"] {
        if parts.values().filter(|p| kind(p) == t).count() > 1 {
            return Err(format!("parts allows one {t} per common shaft"));
        }
    }
    let electric = kind(engine) == "motor";
    let arcade = recipe["handling"] == "arcade";
    let mut d = if arcade {
        recipe["arcade"].clone()
    } else {
        json!({})
    };
    d["model"] = json!(if arcade {
        3
    } else if electric {
        2
    } else {
        1
    });
    let gearbox = parts.iter().find(|(_, p)| kind(p) == "gearbox");
    if let Some((key, g)) = gearbox {
        compile_gearing(&mut d, g, &format!("parts/{key}"))?;
    } else if electric {
        d["gearCount"] = json!(1);
        d["gear"] = json!(1);
        d["pendingGear"] = json!(1);
        d["ratios"] = json!(vec![1; 8]);
        d["finalDrive"] = engine["reduction"].clone();
        d["automatic"] = json!(false);
        d["reverse"] = json!(1);
    }
    if let Some(clutch) = parts.values().find(|p| kind(p) == "clutch") {
        d["clutch"] = clutch["engagement"].clone();
        d["capacity"] = clutch["capacity"].clone();
    }
    if electric {
        result.motor = shown(engine, &["powerKW", "rpmLimit", "efficiency", "reduction"]);
        result.motor["motorTorque"] = engine["maxTorque"].clone();
    } else {
        let path = format!("parts/{source}");
        within(engine, &path, "inertia", 0.01, 500.0)?;
        let line = engine["curve"]
            .as_array()
            .filter(|a| a.len() >= 2 && a.len() <= MAX_GEARS)
            .ok_or_else(|| format!("{path}/curve needs at least two RPM and torque pairs"))?;
        let mut prev = -1.0;
        for (i, pair) in line.iter().enumerate() {
            let [rpm, _] = vector(pair, &format!("{path}/curve/{i}"), 0.0, 50_000.0)?;
            if rpm <= prev {
                return Err(format!("{path}/curve/{i} needs strictly increasing RPM"));
            }
            prev = rpm;
        }
        if num_at(engine, "redline") <= num_at(engine, "idleRPM") {
            return Err(format!("{path}/redline must exceed idleRPM"));
        }
        for k in ["curve", "idleRPM", "redline", "engineBrake", "inertia"] {
            d[k] = engine[k].clone();
        }
    }
    for (key, v) in parts.iter().filter(|(_, p)| kind(p) == "differential") {
        let mode = ["open", "locked", "limitedSlip"]
            .into_iter()
            .position(|m| v["mode"] == m)
            .ok_or_else(|| format!("parts/{key}/mode must be open, locked or limitedSlip"))?;
        if let Some(prev) = d.get("differential")
            && (prev != mode || num_at(&d, "bias") != num_at(v, "bias"))
        {
            return Err(format!(
                "parts/{key} must match differential bias and mode across axles"
            ));
        }
        d["differential"] = json!(mode);
        d["bias"] = v["bias"].clone();
    }
    if gearbox.is_some() || !electric || d.get("differential").is_some() || arcade {
        result.drive = d;
    }
    Ok(result)
}

// --- Rigid-body mass & inertia assembly (cook/rigid.rs) ---

struct Solid {
    kg: f64,
    at: V64,
    diag: V64,
    cross: V64,
}

fn box_inertia(m: f64, half: V64) -> V64 {
    std::array::from_fn(|i| m * (half[(i + 1) % 3].powi(2) + half[(i + 2) % 3].powi(2)) / 3.0)
}

impl Solid {
    fn new(kg: f64, p: Pose, moments: V64) -> Self {
        let axes = XYZ.map(|axis| rotate64(p.q, axis));
        let project = |i: usize, j: usize| {
            (0..3)
                .map(|k| moments[k] * axes[k][i] * axes[k][j])
                .sum::<f64>()
        };
        let diag = std::array::from_fn(|i| project(i, i));
        let cross = std::array::from_fn(|i| project((i + 1) % 3, (i + 2) % 3));
        Self {
            kg,
            at: p.at,
            diag,
            cross,
        }
    }

    fn aggregate(items: &[Self]) -> Self {
        let kg = items.iter().map(|b| b.kg).sum::<f64>();
        let at = std::array::from_fn(|i| items.iter().map(|b| b.kg * b.at[i]).sum::<f64>() / kg);
        let (mut diag, mut cross) = (ZERO, ZERO);
        for b in items {
            for i in 0..3 {
                let (j, k) = ((i + 1) % 3, (i + 2) % 3);
                let (x, y) = (b.at[j] - at[j], b.at[k] - at[k]);
                diag[i] += b.diag[i] + b.kg * (x * x + y * y);
                cross[i] += b.cross[i] - b.kg * x * y;
            }
        }
        Self {
            kg,
            at,
            diag,
            cross,
        }
    }
}

struct Rigid {
    body: Value,
    free: Vec<Value>,
    center: V64,
    inertia: V64,
    principal: V64,
    orientation: Q64,
    offdiag: V64,
    mass: f64,
}

fn assemble_rigid(
    recipe: &Value,
    parts: &Obj,
    poses: &Poses,
    capacity: &Value,
    module_count: usize,
    bindings: &mut Value,
    ext: &mut Value,
) -> R<Rigid> {
    let base = num_at(recipe, "mass");
    let half = vector(&recipe["halfExtents"], "halfExtents", 0.001, 500.0)?;
    let origin = vector(&recipe["centerOfMass"], "centerOfMass", -1000.0, 1000.0)?;
    let principal_in = if recipe["inertia"].is_null() {
        box_inertia(base, half)
    } else {
        vector(&recipe["inertia"], "inertia", 1e-12, 1e13)?
    };
    let mut fixed = vec![Solid::new(
        base,
        Pose {
            at: origin,
            q: if recipe["inertiaOrientation"].is_null() {
                IDENTITY
            } else {
                unit::<4>(&recipe["inertiaOrientation"], "inertiaOrientation")?
            },
        },
        principal_in,
    )];
    let mut moving = Vec::new();
    let mut free = Vec::new();
    let release_limit = capacity["releaseBodies"]
        .as_u64()
        .ok_or("Missing release capacity")? as usize;
    let mut targets = BTreeSet::from([text(&recipe["body"], "body")?.to_owned()]);
    let mut slots = Vec::new();
    let mut ids = Vec::new();
    let mut solids = Vec::new();
    let mut moments = Vec::new();
    let mut products = Vec::new();
    for (key, p) in parts {
        let pose = poses[key];
        let mass = num_at(p, "mass");
        let path = format!("parts/{key}");
        if !p["release"].is_null() && (mass < 0.001 || bindings.get(key).is_none()) {
            return Err(format!(
                "{path}/release needs a wheel or module with nonzero mass"
            ));
        }
        if mass == 0.0 {
            continue;
        }
        within(p, &path, "mass", 0.001, 1e6)?;
        let dim = vector(&p["solid"], &format!("{path}/solid"), 0.001, 500.0)?;
        let local = box_inertia(mass, dim);
        let item = Solid::new(mass, pose, local);
        let Some(link) = bindings.get_mut(key) else {
            fixed.push(item);
            continue;
        };
        if moving.len() >= release_limit {
            return Err(format!(
                "{path} exceeds the {release_limit} removable body limit"
            ));
        }
        let target = if p["release"].is_null() {
            let seed = format!("{}-{key}", text(&recipe["body"], "body")?);
            format!("free-{:x}", hash_utf16(&seed))
        } else {
            name(&p["release"], &format!("{path}/release"))?.to_owned()
        };
        if !targets.insert(target.clone()) {
            return Err(format!("{path}/release duplicates body {target}"));
        }
        if parts.values().any(|kid| kid["parent"] == key.as_str()) {
            return Err(format!(
                "{path} cannot have children when removable. Bind them to a permanent mount"
            ));
        }
        link["release"] =
            json!({"target": target, "at": pose.at, "rotation": pose.q, "visual": p["visual"]["id"]});
        let wheel_slot_offset = module_count.max(DEFAULT_SLOTS) as u64;
        let offset = if link["wheel"] == true {
            wheel_slot_offset
        } else {
            0
        };
        slots.push(json!(
            link["index"].as_u64().ok_or("Missing slot index")? + offset
        ));
        ids.push(json!(target));
        solids.push(json!([mass, pose.at[0], pose.at[1], pose.at[2]]));
        moments.push(json!(item.diag));
        products.push(json!(item.cross));
        moving.push(item);
        let child = json!({
            "kind": "dynamic",
            "enabled": false,
            "mass": mass,
            "gravityScale": recipe["gravityScale"],
            "canSleep": false,
            "shape": { "type": "box", "halfExtents": p["solid"] },
            "inertia": local,
            "ccd": true
        });
        free.push(json!({"id": target, "at": pose.at, "rotation": pose.q, "body": child, "name": key}));
    }
    if !moving.is_empty() {
        let nom = Solid::aggregate(&fixed);
        let pad_len = moving.len().max(DEFAULT_SLOTS);
        let wheel_slot_offset = module_count.max(DEFAULT_SLOTS);
        slots.resize(pad_len, json!(0));
        ids.resize(pad_len, Value::Null);
        solids.resize(pad_len, json!(vec![0; 4]));
        moments.resize(pad_len, json!(ZERO));
        products.resize(pad_len, json!(ZERO));
        ext["Mass"] = json!({
            "count": moving.len(),
            "base": [nom.kg, nom.at[0], nom.at[1], nom.at[2]],
            "inertia": nom.diag,
            "wheelSlotOffset": wheel_slot_offset,
            "slots": slots,
            "free": ids,
            "solids": solids,
            "moments": moments,
            "fixedProducts": nom.cross,
            "products": products
        });
    }
    fixed.extend(moving);
    let props = Solid::aggregate(&fixed);
    if !(0.001..=1e6).contains(&props.kg) {
        return Err("aggregate/mass must be 0.001 to 1000000 kg".into());
    }
    let mut body = json!({
        "kind": "dynamic",
        "shape": { "type": "box", "halfExtents": half },
        "mass": props.kg,
        "canSleep": false,
        "gravityScale": recipe["gravityScale"],
        "ccd": true
    });
    let (moments_p, orientation) = principal::axes(props.diag, props.cross)
        .ok_or("aggregate/inertia requires a positive definite mass tensor")?;
    if props.kg != base || !recipe["inertia"].is_null() || origin != ZERO {
        body["centerOfMass"] = json!(props.at);
        body["inertia"] = json!(moments_p);
        if orientation != IDENTITY {
            body["inertiaOrientation"] = json!(orientation);
        }
    }
    Ok(Rigid {
        body,
        free,
        center: props.at,
        inertia: props.diag,
        principal: moments_p,
        orientation,
        offdiag: props.cross,
        mass: props.kg,
    })
}

// --- Assembly planning (cook/assembly.rs) ---

fn register_channel(out: &mut Value, recipe: &Value, key: &str, mode: &str) -> R<()> {
    if key == "none" || key.is_empty() {
        return Ok(());
    }
    if let Some(prev) = out.get(key) {
        if prev["kind"] != mode {
            return Err(format!("channels/{key} has conflicting input ranges"));
        }
        return Ok(());
    }
    let range = if mode == "pedal" { [0, 1] } else { [-1, 1] };
    out[key] = json!({
        "owner": recipe["owner"],
        "neutral": 0,
        "range": range,
        "hold": recipe["hold"],
        "kind": mode
    });
    Ok(())
}

fn pack_columns(dst: &mut Value, rows: &[Value], defaults: Value, limit: usize) -> R<()> {
    if rows.len() > limit {
        return Err(format!("parts exceeds {limit} available slots"));
    }
    for (key, fill) in object(&defaults, "columns")? {
        let mut column: Vec<_> = rows.iter().map(|r| r[key].clone()).collect();
        column.resize(limit, fill.clone());
        dst[key] = Value::Array(column);
    }
    Ok(())
}

fn compile_wheel(p: &Value, path: &str, pose: Pose, frac: f64) -> R<Value> {
    for (k, lo, hi) in [
        ("radius", 0.03, 4.0),
        ("width", 0.01, 3.0),
        ("rest", 0.02, 4.0),
        ("travel", 0.0, num_at(p, "rest")),
        ("inertia", 0.01, 300.0),
        ("spring", 0.01, 500_000.0),
        ("steer", -4.0, 4.0),
    ] {
        within(p, path, k, lo, hi)?;
    }
    integer(&p["group"], &format!("{path}/group"), 0, 3)?;
    integer(&p["axle"], &format!("{path}/axle"), 0, MAX_AXLES as u32)?;
    let axis = rotate64(pose.q, unit(&p["axis"], path)?);
    if axis[1] >= -0.1 {
        return Err(format!("{path}/axis must face downward in body space"));
    }
    if pose.at.iter().any(|x| x.abs() > 500.0) {
        return Err(format!("{path}/at exceeds 500 m in body space"));
    }
    let curve = vector::<4>(&p["curve"], &format!("{path}/curve"), 0.0, 10.0)?;
    if curve[1] <= curve[0] || curve[2] > 1.0 {
        return Err(format!(
            "{path}/curve needs slide slip above peak and sliding grip at most 1"
        ));
    }
    Ok(json!({
        "mounts": [pose.at[0], pose.at[1], pose.at[2], p["radius"]],
        "struts": [p["rest"], p["travel"], p["spring"], p["bump"]],
        "rubber": [p["inertia"], p["grip"], p["longitudinal"], p["lateral"]],
        "roles": [p["steer"], frac, p["brake"], p["parking"]],
        "ids": p["id"],
        "widths": p["width"],
        "axes": axis,
        "groups": p["group"],
        "axle": p["axle"],
        "curve": curve,
        "driveScale": p["powerScale"]
    }))
}

fn compile_module(parts: &Obj, p: &Value, path: &str, pose: Pose) -> R<Value> {
    let wet = p["medium"] == "water";
    if p.get("medium").is_some() && !wet && p["medium"] != "air" {
        return Err(format!("{path}/medium must be air or water"));
    }
    let foil = matches!(kind(p), "aerofoil" | "rudder");
    let code = match kind(p) {
        "aerofoil" | "rudder" => if wet { 5 } else { 2 },
        "thruster" => 1,
        "hover" => 6,
        _ => if wet { 4 } else { 3 },
    };
    if pose.at.iter().any(|x| x.abs() > 5000.0) {
        return Err(format!("{path}/at exceeds 5000 m in body space"));
    }
    within(p, path, "radius", if wet { 0.001 } else { 0.0 }, 1e5)?;
    let mut row = json!({
        "kind": code,
        "ids": p["id"],
        "mounts": pose.at,
        "axes": rotate64(pose.q, unit(&p["axis"], path)?),
        "up": rotate64(pose.q, if p.get("up").is_some() { unit(&p["up"], path)? } else { XYZ[0] }),
        "lift": [0, 0, 0, 0],
        "drag": [0, 0, 0, 0]
    });
    if foil {
        within(p, path, "stall", 0.01, 0.78)?;
        within(p, path, "area", 0.001, 1e5)?;
        row["lift"] = json!(vector::<4>(&p["lift"], &format!("{path}/lift"), -8.0, 8.0)?);
        row["drag"] = json!(vector::<4>(&p["drag"], &format!("{path}/drag"), 0.0, 10.0)?);
        let mut wash = json!(0);
        if !p["washFrom"].is_null() && p["washFrom"] != "" {
            let other = text(&p["washFrom"], &format!("{path}/washFrom"))?;
            let prop = parts
                .get(other)
                .filter(|x| kind(x) == "propeller" && x["medium"] == p["medium"])
                .ok_or_else(|| format!("{path}/washFrom requires a propeller in the same medium"))?;
            wash = prop["id"].clone();
        }
        row["tuning"] = json!([p["area"], p["stall"], p["deflect"], p["incidence"]]);
        row["extra"] = json!([p["radius"], wash, p["induced"], p["rise"]]);
    } else if code == 6 {
        within(p, path, "clearance", 0.001, 1000.0)?;
        within(p, path, "range", 0.001, 1e5)?;
        if num_at(p, "range") <= num_at(p, "clearance") {
            return Err(format!("{path}/range must exceed clearance"));
        }
        row["tuning"] = json!([p["clearance"], p["stiffness"], p["damping"], p["cap"]]);
        row["extra"] = json!([p["range"], p["radius"], 0, 0]);
    } else {
        within(p, path, "maxForceN", 0.001, 1e7)?;
        within(p, path, "reverse", 0.0, 1.0)?;
        within(p, path, "steer", 0.0, 1.4)?;
        row["tuning"] = json!([p["maxForceN"], p["rise"], p["reverse"], p["steer"]]);
        row["extra"] = json!([p["freeSpeed"], p["rpm"], p["radius"], p["wash"]]);
    }
    Ok(row)
}

fn budget_report(cap: &Value, totals: [u64; 5]) -> Value {
    let mut errors = Vec::new();
    let mut demand = json!({});
    let mut left = json!({});
    for (key, q) in COUNTS.into_iter().zip(totals) {
        let hi = cap[key].as_u64().unwrap_or_default();
        demand[key] = json!(q);
        left[key] = json!(hi as i64 - q as i64);
        if q > hi {
            errors.push(json!({
                "path": format!("capacity.{key}"),
                "requested": q,
                "available": hi,
                "expected": format!("up to {hi}"),
                "fix": format!("Reduce active demand by {} or split the level", q - hi)
            }));
        }
    }
    json!({
        "ok": errors.is_empty(),
        "demand": demand,
        "capacity": cap,
        "errors": errors,
        "remaining": left
    })
}

/// Plan one validated Vehicles recipe document into full body, component, and native
/// `pluginData` outputs.
pub fn plan_recipe(c: &Value, doc: &Value) -> R<Value> {
    let recipe = expand_recipe(c, doc)?;
    let parts = object(&recipe["parts"], "parts")?;
    let poses = resolve_transforms(parts)?;
    let power = route_power(&recipe, parts)?;
    let mut mounts = json!({});
    let mut wheels = Vec::new();
    let mut modules = Vec::new();
    for (key, p) in parts {
        let pose = poses[key];
        mounts[key] = json!({"at": pose.at, "rotation": pose.q, "id": p["id"], "visual": p["visual"]});
        if kind(p) == "wheel" {
            wheels.push(key.as_str());
        }
        if selected(kind(p)) {
            modules.push(key.as_str());
        }
    }
    wheels.sort_by(|a, b| {
        num_at(&parts[*a], "axle")
            .total_cmp(&num_at(&parts[*b], "axle"))
            .then_with(|| poses[*a].at[0].total_cmp(&poses[*b].at[0]))
    });
    let (count, slots) = (wheels.len(), modules.len());
    let probes = count + parts.values().filter(|v| kind(v) == "hover").count();
    let schema = &c["schema"];
    let cap = &schema["capacity"];
    let mut channels = json!({});
    let mut bindings = json!({});
    let mut ext = json!({});
    let mut rig = shown(
        &recipe,
        &[
            "owner",
            "hold",
            "sweep",
            "aero",
            "antiRoll",
            "rebound",
            "bumpStop",
            "steerLimit",
            "steerRate",
            "speedFade",
            "ackermann",
            "wetLoss",
            "brakeTorque",
            "parkTorque",
        ],
    );
    rig["count"] = json!(count);
    for (i, key) in ["abs", "traction", "stability"].iter().enumerate() {
        rig[*key] = recipe["aids"][i].clone();
    }
    if count > 0 {
        let mut rows = Vec::new();
        let mut seen: BTreeMap<usize, u32> = BTreeMap::new();
        for (i, &id) in wheels.iter().enumerate() {
            let path = format!("parts/{id}");
            let p = &parts[id];
            rows.push(compile_wheel(
                p,
                &path,
                poses[id],
                power.shares.get(id).copied().unwrap_or(0.0),
            )?);
            let axle = num_at(p, "axle") as usize;
            let entry = seen.entry(axle).or_insert(0);
            *entry += 1;
            if axle > 0 && *entry > 2 {
                return Err(format!("{path}/axle may carry only two wheels"));
            }
            bindings[id] = json!({"id": p["id"], "wheel": true, "index": i, "owner": recipe["owner"]});
        }
        let wheel_pad = rows.len().max(DEFAULT_SLOTS);
        pack_columns(
            &mut rig,
            &rows,
            json!({
                "mounts": [0, 0, 0, 0.3],
                "struts": [0.3, 0.2, 10000, 1000],
                "rubber": [1, 1, 10, 10],
                "roles": [0, 0, 0, 0]
            }),
            wheel_pad,
        )?;
        ext["Ground"] = json!({});
        pack_columns(
            &mut ext["Ground"],
            &rows,
            json!({
                "ids": 0,
                "widths": 0.2,
                "axes": [0, -1, 0],
                "groups": 0,
                "axle": 0,
                "curve": [0.11, 0.7, 0.9, 0.1],
                "driveScale": 1
            }),
            wheel_pad,
        )?;
        for (k, mode) in [("steer", "signed"), ("brake", "pedal"), ("park", "pedal")] {
            register_channel(&mut channels, &recipe, k, mode)?;
        }
        if power.driven.is_empty() {
            rig["motorTorque"] = json!(0);
            rig["powerKW"] = json!(0);
        }
    }
    if count > 0
        || ["normalArea", "aeroPoint", "wind"].iter().any(|&k| {
            recipe[k]
                .as_array()
                .is_some_and(|a| a.iter().any(|v| v.as_f64() != Some(0.0)))
        })
    {
        if !ext["Ground"].is_object() {
            ext["Ground"] = json!({});
        }
        ext["Ground"]["aeroPoint"] = recipe["aeroPoint"].clone();
        ext["Ground"]["normalArea"] = recipe["normalArea"].clone();
        ext["Ground"]["ambient"] = recipe["wind"].clone();
    }
    if let Some(motor) = power.motor.as_object() {
        for (k, x) in motor {
            rig[k] = x.clone();
        }
    }
    ext["Vehicle"] = rig;
    let explicit = !power.drive.is_null();
    if explicit {
        ext["Drive"] = power.drive;
    }
    if !power.driven.is_empty() {
        register_channel(
            &mut channels,
            &recipe,
            "throttle",
            if explicit { "pedal" } else { "signed" },
        )?;
    }
    if slots > 0 {
        let mut rows = Vec::new();
        for (i, &id) in modules.iter().enumerate() {
            let p = &parts[id];
            let row = compile_module(parts, p, &format!("parts/{id}"), poses[id])?;
            let input = p["input"].as_str().unwrap_or("");
            let mode = if channels[input]["kind"] == "pedal" {
                "pedal"
            } else {
                "signed"
            };
            register_channel(&mut channels, &recipe, input, mode)?;
            register_channel(
                &mut channels,
                &recipe,
                p["vector"].as_str().unwrap_or(""),
                "signed",
            )?;
            bindings[id] = json!({
                "id": p["id"],
                "wheel": false,
                "index": i,
                "owner": p["owner"],
                "input": p["input"],
                "vector": p["vector"],
                "gain": p["gain"],
                "kind": row["kind"]
            });
            rows.push(row);
        }
        ext["Parts"] = shown(&recipe, &["hold", "owner", "wind"]);
        ext["Parts"]["count"] = json!(slots);
        let part_pad = rows.len().max(DEFAULT_SLOTS);
        pack_columns(
            &mut ext["Parts"],
            &rows,
            json!({
                "kind": 0,
                "ids": 0,
                "mounts": ZERO,
                "axes": [0, 0, -1],
                "up": [0, 1, 0],
                "tuning": [0, 0, 0, 0],
                "extra": [0, 0, 0, 0],
                "lift": [0, 0, 0, 0],
                "drag": [0, 0, 0, 0]
            }),
            part_pad,
        )?;
    }
    let props = assemble_rigid(&recipe, parts, &poses, cap, slots, &mut bindings, &mut ext)?;
    let keys = object(&ext, "components")?;
    let fuel = 22_500 + count * 12_500 + slots * 4_200;
    let bytes = keys
        .keys()
        .map(|k| cap["bytes"][k].as_u64().unwrap_or(0))
        .sum::<u64>();
    let mut totals = budget_report(
        cap,
        [1, probes as u64, fuel as u64, bytes, keys.len() as u64],
    );
    let remaining = totals
        .as_object_mut()
        .and_then(|o| o.remove("remaining"))
        .ok_or("Budget lacks remaining fields")?;

    // Build native Tier-1 `PluginData` mapping (`vehicles.<Component>`).
    let mut plugin_data = Map::new();
    for (k, v) in keys {
        plugin_data.insert(format!("vehicles.{k}"), v.clone());
    }

    let preview = json!({
        "mass": props.mass,
        "center": props.center,
        "inertia": props.inertia,
        "offDiagonal": props.offdiag,
        "principal": props.principal,
        "inertiaOrientation": props.orientation,
        "releases": props.free.len(),
        "driven": power.driven,
        "probes": probes,
        "parts": slots,
        "wheels": count,
        "estimatedFuel": fuel,
        "capacity": cap,
        "units": schema["units"],
        "forward": [0, 0, -1],
        "right": [1, 0, 0],
        "inputs": channels,
        "bytes": bytes,
        "mutable": schema["mutable"],
        "handling": recipe["handling"],
        "plan": totals
    });
    let actor = json!({
        "target": recipe["body"],
        "owner": recipe["owner"],
        "wheels": count,
        "parts": slots,
        "bindings": bindings,
        "explicit": explicit
    });
    Ok(json!({
        "ok": true,
        "recipe": recipe,
        "provenance": resolve_provenance(c, doc, &recipe)?,
        "preview": preview,
        "mounts": mounts,
        "actor": actor,
        "bindings": bindings,
        "body": props.body,
        "freeBodies": props.free,
        "components": ext,
        "pluginData": Value::Object(plugin_data),
        "channels": channels,
        "wheelOrder": wheels,
        "moduleOrder": modules,
        "remaining": remaining
    }))
}

fn cook_describe(c: &Value, args: &Value) -> R<Value> {
    fields(args, "args", &["type"])?;
    let schema = &c["schema"];
    let mut report = shown(
        schema,
        &[
            "schema",
            "version",
            "capacity",
            "mutable",
            "capabilities",
            "units",
        ],
    );
    report["presets"] = json!(object(&c["presets"], "presets")?.keys().collect::<Vec<_>>());
    report["types"] = json!(
        object(&schema["types"], "types")?
            .keys()
            .collect::<Vec<_>>()
    );
    report["assembly"] = schema["base"].clone();
    report["workflow"] = json!(
        "Create or edit a source, inspect its plan, and attach plan.pluginData + plan.body to scene entities."
    );
    if let Some(key) = args.get("type") {
        let t = text(key, "type")?;
        let defaults = schema["types"].get(t).ok_or("Unknown part type")?;
        let mut part = object(&schema["mount"], "mount")?.clone();
        part.extend(object(defaults, t)?.clone());
        part.insert("type".into(), key.clone());
        report["part"] = Value::Object(part);
    }
    Ok(report)
}

fn cook_fleet(c: &Value, args: &Value) -> R<Value> {
    fields(args, "args", &["entries"])?;
    let entries = args["entries"]
        .as_array()
        .filter(|a| !a.is_empty() && a.len() <= MAX_FLEET_BATCH)
        .ok_or("entries needs at least one proposed assembly")?;
    let mut totals = [0u64; 5];
    let mut rows = Vec::new();
    for (i, entry) in entries.iter().enumerate() {
        let path = format!("entries/{i}");
        fields(entry, &path, &["count", "preset", "recipe", "source"])?;
        let quantity = if let Some(x) = entry.get("count") {
            integer(x, &path, 1, 65_535)? as u64
        } else {
            1
        };
        let mut input = object(entry, &path)?.clone();
        input.remove("count");
        let doc = load_source(&Value::Object(input), c, "plan")
            .map_err(|e| format!("{path} {e}"))?;
        let planned = plan_recipe(c, &doc).map_err(|e| format!("{path} {e}"))?;
        let per = &planned["preview"]["plan"]["demand"];
        for (idx, k) in COUNTS.iter().enumerate() {
            totals[idx] += per[k].as_u64().ok_or("Bad budget field")? * quantity;
        }
        rows.push(json!({
            "entry": i,
            "count": quantity,
            "each": per,
            "name": planned["recipe"]["name"]
        }));
    }
    let mut report = budget_report(&c["schema"]["capacity"], totals);
    report["valid"] = report["ok"].clone();
    report["entries"] = json!(rows);
    report["scope"] = json!(
        "Vehicle component estimates at full update rate. Budget other plugins separately."
    );
    Ok(report)
}

/// Dispatch any of the 6 native Vehicles cooker methods (`describe`, `create`,
/// `edit`, `validate`, `plan`, `fleet`).
pub fn cook_handle(method: &str, args: &Value) -> R<Value> {
    let c = catalog();
    match method {
        "describe" => return cook_describe(&c, args),
        "fleet" => return cook_fleet(&c, args),
        "create" | "edit" | "validate" | "plan" => {}
        _ => return Err(format!("Unknown Vehicles cooker method {method}")),
    }
    let doc = load_source(args, &c, method)?;
    let digest = document_digest(&doc);
    match plan_recipe(&c, &doc) {
        Err(e) if method == "validate" => Ok(json!({
            "ok": false,
            "valid": false,
            "errors": [e],
            "documentSha256": digest
        })),
        Err(e) => Err(e),
        Ok(q) => match method {
            "create" | "edit" => Ok(json!({
                "ok": true,
                "valid": true,
                "errors": [],
                "source": doc,
                "documentSha256": digest,
                "body": q["actor"]["target"],
                "preview": q["preview"],
                "remaining": q["remaining"],
                "wheelOrder": q["wheelOrder"],
                "moduleOrder": q["moduleOrder"]
            })),
            "plan" => Ok(json!({
                "ok": true,
                "valid": true,
                "errors": [],
                "documentSha256": digest,
                "plan": q
            })),
            _ => Ok(json!({
                "ok": true,
                "valid": true,
                "errors": [],
                "documentSha256": digest,
                "body": q["actor"]["target"],
                "preview": q["preview"],
                "remaining": q["remaining"],
                "wheelOrder": q["wheelOrder"],
                "moduleOrder": q["moduleOrder"]
            })),
        },
    }
}
