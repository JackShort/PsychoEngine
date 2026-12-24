//! Unified authoring and cooker plugin (`ClothPlugin: AuthorPlugin`).
//!
//! Ports all cooker tools from legacy `plugins/cloth/cook/` (`cloth.describe`,
//! `cloth.create`, `cloth.edit`, `cloth.validate`, `cloth.compile`, `cloth.load`)
//! plus project-level `cloth.configure`, `cloth.clear`, `cloth.inspect`,
//! `scene.patch` ops, and all 16 `PluginComponent` schema registrations.

use crate::ClothPlugin;
use crate::schema::{
    AnchorsComponent, ClothConfig, DEFAULT_MAX_GARMENTS, DEFAULT_MAX_PANELS, DEFAULT_MAX_SHEETS,
    DEFAULT_WORK_BUDGET, EdgeCurvesComponent, EmblemComponent, FabricComponent, GarmentComponent,
    GarmentSetComponent, PlaybackComponent, QualityRangeComponent, ReactionBodyComponent,
    RenderComponent, ScatterComponent, StitchesComponent, SupportStartComponent, SurfaceComponent,
    TextileComponent, WardrobeComponent, entity_has_cloth,
};
use anyhow::{Result, bail};
use engine::error::Args;
use engine::plugin::{
    AuthorCtx, AuthorPlugin, CommandDef, CommandRegistry, SchemaDef, SchemaRegistry,
};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::PI;
use std::sync::Arc;
use world::Project;
use world::budgets::{SAFE_MAX_COUNT, SAFE_MAX_U32};

const MAX_SOURCE: usize = 64 * 1024 * 1024;
const PRESETS_JSON: &str = include_str!("presets.json");
const CONTROLS_JSON: &str = include_str!("controls.json");
const TOOLS_JSON: &str = include_str!("tools.json");

const MATERIAL: [(&str, f64, f64); 9] = [
    ("density", 0.01, 20.0),
    ("thickness", 0.0001, 0.25),
    ("friction", 0.0, 1.0),
    ("damping", 0.0, 50.0),
    ("warp", 0.0, 25.0),
    ("weft", 0.0, 25.0),
    ("shear", 0.0, 25.0),
    ("bend", 0.0, 25.0),
    ("grain", -360.0, 360.0),
];

/// Companion JSON artifact produced by `cook_tool` (`source`, `records`, `ids`, `probe`).
#[derive(Clone, Debug, PartialEq)]
pub struct CookProduct {
    pub id: String,
    pub mime: &'static str,
    pub data: Vec<u8>,
}

impl CookProduct {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.data).unwrap_or(Value::Null)
    }
}

// ============================================================================
// `AuthorPlugin` Implementation
// ============================================================================

impl AuthorPlugin for ClothPlugin {
    fn id(&self) -> world::plugin::PluginId {
        "cloth"
    }

    fn register_commands(&self, reg: &mut CommandRegistry) -> Result<()> {
        register_cloth_cook_commands(reg)?;
        register_cloth_project_commands(reg)?;
        reg.in_patch(&["cloth.configure", "cloth.clear"])
    }

    fn register_schemas(&self, reg: &mut SchemaRegistry) -> Result<()> {
        macro_rules! reg_comp {
            ($ty:ty) => {
                reg.register(SchemaDef {
                    name: <$ty>::COMPONENT_NAME,
                    plugin: "cloth",
                    summary: <$ty>::COMPONENT_SUMMARY,
                    schema: <$ty>::component_schema(),
                })?;
            };
        }
        reg_comp!(FabricComponent);
        reg_comp!(ReactionBodyComponent);
        reg_comp!(SurfaceComponent);
        reg_comp!(TextileComponent);
        reg_comp!(AnchorsComponent);
        reg_comp!(StitchesComponent);
        reg_comp!(RenderComponent);
        reg_comp!(ScatterComponent);
        reg_comp!(PlaybackComponent);
        reg_comp!(GarmentComponent);
        reg_comp!(WardrobeComponent);
        reg_comp!(GarmentSetComponent);
        reg_comp!(SupportStartComponent);
        reg_comp!(QualityRangeComponent);
        reg_comp!(EdgeCurvesComponent);
        reg_comp!(EmblemComponent);
        Ok(())
    }

    fn validate_project(&self, project: &Project, issues: &mut Vec<Value>) {
        for issue in ClothConfig::validate_project_issues(project) {
            issues.push(json!({
                "rule": issue.rule,
                "path": issue.path,
                "message": issue.message,
            }));
        }
    }

    fn patch_op(&self, op: &str, step: &Value, project: &mut Project) -> Option<Result<()>> {
        match op {
            "cloth.configure" | "cloth.clear" => {
                Some(apply_cloth_edit(project, op, step).map(|_| ()))
            }
            _ => None,
        }
    }
}

fn cook_command(method: &str, args: &Value) -> Result<Value> {
    let (mut report, products) = cook_tool(method, args).map_err(anyhow::Error::msg)?;
    if let Some(obj) = report.as_object_mut() {
        for prod in products {
            if let Ok(val) = serde_json::from_slice::<Value>(&prod.data) {
                obj.insert(prod.id, val);
            }
        }
    }
    Ok(report)
}

/// Register the 6 `cloth.*` cooker commands (`describe`, `create`, `edit`, `validate`, `compile`, `load`).
pub fn register_cloth_cook_commands(reg: &mut CommandRegistry) -> Result<()> {
    reg.register(CommandDef {
        name: "cloth.describe",
        domain: "cloth",
        grant: "",
        effect: "read",
        signature: "",
        result: "version:integer document presets:array fields:object patternDefaults:object materials:object limits:object",
        summary: "Inspect supported Cloth patterns, indexed mesh fields, material presets, attachment modes, edit syntax, solver limits, and companion products.",
        handler: Arc::new(|_ctx, args| cook_command("describe", args)),
    })?;
    reg.register(CommandDef {
        name: "cloth.create",
        domain: "cloth",
        grant: "",
        effect: "read",
        signature: "preset? shape?:object material?:object fabric?:object solver?:object attachments?:array mesh?:object maps?:array compact?",
        result: "valid:boolean source:object records:object ids:object probe?:object assetSha256",
        summary: "Create a Cloth v1 recipe document (banner, sheet, cape, curtain, net, sail, or mesh) and compile typed component records.",
        handler: Arc::new(|_ctx, args| cook_command("create", args)),
    })?;
    reg.register(CommandDef {
        name: "cloth.edit",
        domain: "cloth",
        grant: "",
        effect: "read",
        signature: "source:object patch:object expected?",
        result: "valid:boolean source:object records:object ids:object probe?:object assetSha256",
        summary: "Apply a JSON merge patch to a Cloth source document, recalculate geometry, and refuse invalid changes.",
        handler: Arc::new(|_ctx, args| cook_command("edit", args)),
    })?;
    reg.register(CommandDef {
        name: "cloth.validate",
        domain: "cloth",
        grant: "",
        effect: "read",
        signature: "source:object",
        result: "valid:boolean counts:object material:object diagnostics:object cost:object",
        summary: "Validate an editable Cloth source against solver capacities and report physical mass, panel boundaries, seam counts, and work cost.",
        handler: Arc::new(|_ctx, args| cook_command("validate", args)),
    })?;
    reg.register(CommandDef {
        name: "cloth.compile",
        domain: "cloth",
        grant: "",
        effect: "read",
        signature: "source:object",
        result: "valid:boolean records:object ids:object probe?:object assetSha256",
        summary: "Derive typed Cloth component records, stable ID tables, and an optional standalone probe.",
        handler: Arc::new(|_ctx, args| cook_command("compile", args)),
    })?;
    reg.register(CommandDef {
        name: "cloth.load",
        domain: "cloth",
        grant: "",
        effect: "read",
        signature: "source:object wind:array",
        result: "valid:boolean load:object",
        summary: "Estimate steady aerodynamic pressure and tangential drag force (N) and torque (N m) on a rest cloth mesh under a world wind vector.",
        handler: Arc::new(|_ctx, args| cook_command("load", args)),
    })?;
    Ok(())
}

/// Register project-level `cloth.configure`, `cloth.clear`, and `cloth.inspect`.
pub fn register_cloth_project_commands(reg: &mut CommandRegistry) -> Result<()> {
    reg.register(CommandDef {
        name: "cloth.configure",
        domain: "cloth",
        grant: "stage",
        effect: "edit",
        signature: "base level? value:object",
        result: "revision details:object",
        summary: "Set game.pluginConfigs.cloth with {substeps?,iterations?,stiffness?,damping?,wind?,windCoupling?,maxPanels?,maxSheets?,maxGarments?,colliders?,panels?,garments?}.",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            ctx.edit("cloth.configure", args, |proj| {
                apply_cloth_edit(proj, "cloth.configure", args)
            })
        }),
    })?;
    reg.register(CommandDef {
        name: "cloth.clear",
        domain: "cloth",
        grant: "stage",
        effect: "edit",
        signature: "base level?",
        result: "revision details:object",
        summary: "Remove game.pluginConfigs.cloth so cloth becomes dormant unless entities declare cloth components.",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            ctx.edit("cloth.clear", args, |proj| {
                apply_cloth_edit(proj, "cloth.clear", args)
            })
        }),
    })?;
    reg.register(CommandDef {
        name: "cloth.inspect",
        domain: "cloth",
        grant: "read",
        effect: "read",
        signature: "revision? level?",
        result: "revision configured:boolean active:boolean config:object entities:array limits:object",
        summary: "Inspect authored game.pluginConfigs.cloth, active cloth entities in the scene, and runtime budget limits.",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            let (rev, proj) = ctx.read_project(args.opt("revision"))?;
            Ok(inspect_project(&proj, &rev))
        }),
    })?;
    Ok(())
}

pub fn apply_cloth_edit(project: &mut Project, op: &str, args: &Value) -> Result<Value> {
    match op {
        "cloth.configure" => {
            let raw = args
                .get("value")
                .ok_or_else(|| anyhow::anyhow!("cloth.configure requires value: object"))?;
            let cfg = ClothConfig::from_value(raw).map_err(anyhow::Error::msg)?;
            cfg.validate().map_err(anyhow::Error::msg)?;
            let serialized = serde_json::to_value(&cfg)?;
            project
                .game
                .plugin_configs
                .insert("cloth".into(), serialized.clone());
            Ok(json!({
                "configured": true,
                "panels": cfg.panels.len(),
                "garments": cfg.garments.len(),
                "colliders": cfg.colliders.len(),
                "config": serialized,
            }))
        }
        "cloth.clear" => {
            let existed = project.game.plugin_configs.remove("cloth").is_some();
            Ok(json!({
                "cleared": existed,
                "active": ClothConfig::is_project_active(project),
            }))
        }
        other => bail!("unsupported cloth patch op: {other}"),
    }
}

pub fn inspect_project(project: &Project, revision: &str) -> Value {
    let configured = project.game.plugin_configs.contains_key("cloth");
    let active = ClothConfig::is_project_active(project);
    let config = ClothConfig::from_project(project)
        .ok()
        .flatten()
        .unwrap_or_default();
    let entities: Vec<&str> = project
        .scene
        .entities
        .iter()
        .filter(|e| entity_has_cloth(e))
        .map(|e| e.id.as_str())
        .collect();
    json!({
        "revision": revision,
        "configured": configured,
        "active": active,
        "config": config,
        "entities": entities,
        "limits": {
            "maxPanels": SAFE_MAX_COUNT,
            "maxSheets": SAFE_MAX_COUNT,
            "maxGarments": SAFE_MAX_COUNT,
            "workBudget": SAFE_MAX_U32,
            "defaultMaxPanels": DEFAULT_MAX_PANELS,
            "defaultMaxSheets": DEFAULT_MAX_SHEETS,
            "defaultMaxGarments": DEFAULT_MAX_GARMENTS,
            "defaultWorkBudget": DEFAULT_WORK_BUDGET,
        }
    })
}

// ============================================================================
// Pure Cloth Cooker (ported verbatim from `plugins/cloth/cook/`)
// ============================================================================

type ResultOf<T> = std::result::Result<T, String>;
type Object = Map<String, Value>;
type Point = [f64; 3];
type Face = [usize; 3];
type Pair = [usize; 2];
type Side = (usize, usize, usize);
type Weights = BTreeMap<usize, f64>;

fn problem<T>(field: &str, why: impl std::fmt::Display) -> ResultOf<T> {
    Err(format!("{field}: {why}"))
}
fn object<'a>(value: &'a Value, path: &str) -> ResultOf<&'a Object> {
    value
        .as_object()
        .ok_or_else(|| format!("{path}: expected an object"))
}
fn array<'a>(v: &'a Value, path: &str, lo: usize, hi: usize) -> ResultOf<&'a [Value]> {
    match v.as_array() {
        Some(a) if (lo..=hi).contains(&a.len()) => Ok(a),
        _ => problem(path, format!("expected {lo}..{hi} entries")),
    }
}
fn fields(v: &Value, path: &str, names: &[&str]) -> ResultOf<()> {
    for k in object(v, path)?.keys() {
        if !names.contains(&k.as_str()) {
            return problem(&format!("{path}.{k}"), "unknown field");
        }
    }
    Ok(())
}
fn name<'a>(v: &'a Value, path: &str) -> ResultOf<&'a str> {
    match v.as_str() {
        Some(s) if !s.trim().is_empty() && s.len() <= 128 && !s.chars().any(char::is_control) => {
            Ok(s)
        }
        _ => problem(path, "expected a nonempty label up to 128 UTF-8 bytes"),
    }
}
fn scalar(v: &Value, path: &str, lo: f64, hi: f64) -> ResultOf<f64> {
    match v.as_f64() {
        Some(n) if n.is_finite() && (lo..=hi).contains(&n) => Ok(n),
        _ => problem(path, format!("number outside {lo}..{hi}")),
    }
}
fn uint(v: &Value, path: &str, lo: usize, hi: usize) -> ResultOf<usize> {
    match v.as_u64() {
        Some(n) if n >= lo as u64 && n <= hi as u64 => Ok(n as usize),
        _ => problem(path, format!("integer outside {lo}..{hi}")),
    }
}
fn flag(v: &Value, path: &str) -> ResultOf<bool> {
    v.as_bool()
        .ok_or_else(|| format!("{path}: expected a boolean"))
}
fn numeric(v: &Value, key: &str, d: f64, lo: f64, hi: f64) -> ResultOf<f64> {
    v.get(key).map_or(Ok(d), |x| scalar(x, key, lo, hi))
}
fn integer(v: &Value, key: &str, d: usize, lo: usize, hi: usize) -> ResultOf<usize> {
    v.get(key).map_or(Ok(d), |x| uint(x, key, lo, hi))
}
fn option<'a>(v: &'a Value, key: &str, d: &'a str) -> ResultOf<&'a str> {
    v.get(key).map_or(Ok(d), |x| name(x, key))
}
fn vecn<const K: usize>(v: &Value, path: &str, lo: f64, hi: f64) -> ResultOf<[f64; K]> {
    let mut out = [0.0; K];
    for (i, e) in array(v, path, K, K)?.iter().enumerate() {
        out[i] = scalar(e, path, lo, hi)?;
    }
    Ok(out)
}
fn point(v: &Value, path: &str) -> ResultOf<Point> {
    vecn(v, path, -10_000.0, 10_000.0)
}
fn sub(a: Point, b: Point) -> Point {
    std::array::from_fn(|k| a[k] - b[k])
}
fn add(a: Point, b: Point) -> Point {
    std::array::from_fn(|k| a[k] + b[k])
}
fn mul(v: Point, n: f64) -> Point {
    v.map(|x| x * n)
}
fn dot(a: Point, b: Point) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn length(v: Point) -> f64 {
    dot(v, v).sqrt()
}
fn cross([a, b, c]: Point, [x, y, z]: Point) -> Point {
    [b * z - c * y, c * x - a * z, a * y - b * x]
}
fn rotation(v: Option<&Value>) -> ResultOf<[f64; 4]> {
    let Some(q) = v else {
        return Ok([0.0, 0.0, 0.0, 1.0]);
    };
    let q = vecn::<4>(q, "orientation", -1.0, 1.0)?;
    if (q.iter().map(|x| x * x).sum::<f64>().sqrt() - 1.0).abs() >= 0.0001 {
        return problem("orientation", "expected a unit XYZW quaternion");
    }
    Ok(q)
}
fn rotate(v: Point, [x, y, z, w]: [f64; 4]) -> Point {
    let u = [x, y, z];
    let c = mul(cross(u, v), 2.0);
    add(v, add(mul(c, w), cross(u, c)))
}
pub fn stable_token(label: &str) -> ResultOf<u32> {
    let id = crate::schema::fnv1a_32(label);
    if id == 0 {
        return problem(label, "name resolved to the reserved zero ID");
    }
    Ok(id)
}
fn allocate(ids: &mut BTreeMap<String, u32>, id: &str) -> ResultOf<u32> {
    let key = stable_token(id)?;
    if ids.values().any(|v| *v == key) {
        return problem(id, "repeated name or stable key collision");
    }
    ids.insert(id.into(), key);
    Ok(key)
}
fn encoded(value: &Value) -> ResultOf<Vec<u8>> {
    serde_json::to_vec(value).map_err(|e| e.to_string())
}
pub fn canonical_sha256(value: &Value) -> ResultOf<String> {
    Ok(format!("{:x}", Sha256::digest(encoded(value)?)))
}
fn product(id: &str, value: &Value) -> ResultOf<CookProduct> {
    Ok(CookProduct {
        id: id.into(),
        mime: "application/json",
        data: encoded(value)?,
    })
}
fn parse_json(s: &[u8], field: &str) -> ResultOf<Value> {
    if s.len() > MAX_SOURCE {
        return problem(field, "document exceeds maximum size");
    }
    serde_json::from_slice(s).map_err(|e| format!("{field}: {e}"))
}
fn merge(target: &mut Value, patch: &Value) {
    if let Value::Object(edits) = patch {
        if !target.is_object() {
            *target = json!({});
        }
        let map = target.as_object_mut().unwrap();
        for (k, v) in edits {
            if v.is_null() {
                map.remove(k);
            } else {
                merge(map.entry(k.clone()).or_insert(Value::Null), v);
            }
        }
    } else {
        *target = patch.clone();
    }
}

struct Pattern {
    mesh: Value,
    fabric: Value,
    solver: Value,
    material: Value,
    attachments: Value,
}

fn overlay(base: &mut Value, doc: &Value, key: &str) -> ResultOf<()> {
    if let Some(changes) = doc.get(key) {
        for (k, v) in object(changes, key)? {
            base[k] = v.clone();
        }
    }
    Ok(())
}

fn check_controls(data: &Value, schema: &Value, label: &str) -> ResultOf<()> {
    for (k, v) in object(data, label)? {
        let path = format!("{label}.{k}");
        let rule = schema
            .get(k)
            .ok_or_else(|| format!("{path}: unsupported control"))?;
        let lo = rule["min"].as_f64().unwrap_or(-10_000.0);
        let hi = rule["max"].as_f64().unwrap_or(10_000.0);
        match rule["type"].as_str().unwrap_or("") {
            "bool" => {
                flag(v, &path)?;
            }
            "vec3" => {
                vecn::<3>(v, &path, lo, hi)?;
            }
            "quat" => {
                rotation(Some(v))?;
            }
            "entity" => {
                let n = rule["count"].as_u64().unwrap_or(1) as usize;
                for target in array(v, &path, n, n)? {
                    if !target.is_null() {
                        name(target, &path)?;
                    }
                }
            }
            "u32" => {
                uint(v, &path, lo.max(0.0) as usize, hi as usize)?;
            }
            "f32" => {
                scalar(v, &path, lo, hi)?;
            }
            _ => return problem(&path, "unsupported field type"),
        }
    }
    Ok(())
}

fn build_pattern(doc: &Value, contract: &Value) -> ResultOf<Pattern> {
    fields(
        doc,
        "source",
        &[
            "schema",
            "preset",
            "shape",
            "material",
            "fabric",
            "solver",
            "attachments",
            "rig",
            "mesh",
            "maps",
            "compact",
        ],
    )?;
    if doc["schema"] != 1 {
        return problem("schema", "expected Cloth document version 1");
    }
    let kind = name(&doc["preset"], "preset")?;
    let mut shape = json!({});
    overlay(&mut shape, doc, "shape")?;
    let mut solver = json!({});
    let (columns, rows, width, height, mut material, mut fabric) = match kind {
        "sheet" => (
            5,
            5,
            1.0,
            1.0,
            json!({"preset":"cotton"}),
            json!({"terrain":false,"climate":[0,0,0]}),
        ),
        "banner" => (
            3,
            4,
            1.15,
            1.6,
            json!({"preset":"linen"}),
            json!({"motif":1,"tint":[0.75,0.012,0.037],"trim":[0.96,0.62,0.18],"climate":[0,0,0],"wind":[1.25,0,2.5],"terrain":false}),
        ),
        "curtain" => (
            7,
            3,
            1.7,
            2.45,
            json!({"preset":"silk"}),
            json!({"tint":[0.18,0.15,0.54],"climate":[0,0,0.5]}),
        ),
        "cape" => {
            solver["continuous"] = json!(true);
            (
                6,
                6,
                0.78,
                1.82,
                json!({"preset":"wool","density":0.34,"thickness":0.058,"bend":0.18}),
                json!({"kind":1,"motif":1,"offset":[0,0.598,0.38],"collideOwner":true,
                     "terrain":false,"tint":[0.48,0.022,0.036],"trim":[0.94,0.58,0.16],"climate":[0,0,1.5]}),
            )
        }
        "sail" => (
            2,
            8,
            3.15,
            2.5,
            json!({"preset":"canvas","density":0.66,"damping":2.4,"bend":0.22}),
            json!({"kind":2,"motif":2,"tint":[0.85,0.72,0.49],"trim":[0.032,0.12,0.16],"climate":[0,0,1.5],"terrain":false}),
        ),
        "net" => {
            solver["continuous"] = json!(true);
            (
                5,
                5,
                1.0,
                1.0,
                json!({"preset":"elastic"}),
                json!({"climate":[0,0,0],"terrain":false}),
            )
        }
        "mesh" => (0, 0, 1.0, 1.0, json!({"preset":"cotton"}), json!({})),
        _ => {
            return problem(
                "preset",
                "choose sheet, banner, cape, curtain, net, sail or mesh",
            );
        }
    };
    let mut allowed = if kind == "mesh" {
        vec![]
    } else {
        vec!["width", "height"]
    };
    if !matches!(kind, "mesh" | "net") {
        allowed.extend(["columns", "rows"]);
    }
    match kind {
        "sail" => allowed.extend(["breakLoad", "duration", "camber", "tension"]),
        "curtain" => allowed.extend(["folds", "depth"]),
        "cape" => allowed.extend(["flare", "trail"]),
        _ => (),
    }
    fields(&shape, "shape", &allowed)?;
    let (mesh, mut attachments) = if kind == "mesh" {
        let data = doc
            .get("mesh")
            .ok_or("mesh: expected an indexed rest surface")?;
        (data.clone(), json!([]))
    } else {
        if doc.get("mesh").is_some() {
            return problem("mesh", "use preset mesh for an indexed source");
        }
        let u = integer(&shape, "columns", columns, 1, SAFE_MAX_COUNT)?;
        let v = integer(&shape, "rows", rows, 1, SAFE_MAX_COUNT)?;
        let w = numeric(&shape, "width", width, 0.08, 10.0)?;
        let h = numeric(&shape, "height", height, 0.08, 10.0)?;
        fabric["width"] = json!(w);
        fabric["height"] = json!(h);
        generate_pattern(kind, &shape, u, v, w, h)?
    };
    if let Some(list) = doc.get("attachments") {
        attachments = list.clone();
    }
    if doc["material"].get("preset").is_some() && doc["material"]["preset"] != material["preset"] {
        material = json!({});
    }
    overlay(&mut material, doc, "material")?;
    overlay(&mut solver, doc, "solver")?;
    if kind != "mesh"
        && ["width", "height"]
            .iter()
            .any(|k| doc["fabric"].get(*k).is_some())
    {
        return problem(
            "fabric",
            "set pattern dimensions in shape.width and shape.height",
        );
    }
    overlay(&mut fabric, doc, "fabric")?;
    check_controls(&solver, &contract["Surface"], "solver")?;
    check_controls(&fabric, &contract["Fabric"], "fabric")?;
    Ok(Pattern {
        mesh,
        fabric,
        solver,
        material,
        attachments,
    })
}

fn generate_pattern(
    kind: &str,
    shape: &Value,
    u: usize,
    v: usize,
    width: f64,
    height: f64,
) -> ResultOf<(Value, Value)> {
    let halves = if kind == "sail" { 2 } else { 1 };
    let n = (u.saturating_add(1))
        .saturating_mul(v.saturating_add(1))
        .saturating_mul(halves);
    let tris = 2usize
        .saturating_mul(u)
        .saturating_mul(v)
        .saturating_mul(halves)
        .saturating_sub(usize::from(kind == "net") * 8);
    if n > SAFE_MAX_COUNT || tris > SAFE_MAX_COUNT {
        return problem(
            "shape",
            format!("requested {n} vertices and {tris} triangles exceed safe integer capacity"),
        );
    }
    let folds = integer(shape, "folds", 3, 1, 24)?;
    let depth = numeric(shape, "depth", 0.095, 0.0, 2.0)?;
    let flare = numeric(shape, "flare", 0.71, 0.0, 6.0)?;
    let trail = numeric(shape, "trail", 0.32, -2.0, 2.0)?;
    let camber = numeric(shape, "camber", 0.14, -2.0, 2.0)?;
    let mut positions = Vec::new();
    let mut ids = Vec::new();
    let mut uv = Vec::new();
    let mut faces = Vec::new();
    let mut panels = Vec::new();
    let mut top = Vec::new();
    let mut hem = Vec::new();
    for side in 0..halves {
        let prefix = if halves == 1 {
            ""
        } else if side == 0 {
            "p"
        } else {
            "s"
        };
        let panel = match (kind, side) {
            ("sail", 0) => "port",
            ("sail", _) => "starboard",
            ("net", _) => "net",
            _ => "panel",
        };
        for j in 0..=v {
            for i in 0..=u {
                let a = positions.len();
                let b = a + u + 1;
                let x = i as f64 / u as f64;
                let y = j as f64 / v as f64;
                let mut tex = [x, 1.0 - y];
                let p = match kind {
                    "sail" => {
                        let edge = 0.69 + 0.08 * (y * PI * 1.5).sin();
                        let sx = if side == 0 {
                            edge * x - 0.5
                        } else {
                            edge + (1.0 - edge) * x - 0.5
                        };
                        tex = [sx + 0.5, y];
                        [sx * width, -height * y, camber * (1.0 - 4.0 * sx * sx)]
                    }
                    "curtain" => [
                        (x - 0.5) * width,
                        -height * y,
                        depth * (x * 2.0 * folds as f64 * PI).sin(),
                    ],
                    "cape" => {
                        tex = [x, y];
                        [
                            (x - 0.5) * (width + flare * y),
                            -height * y + 0.057 * y * y * (3.0 * PI * x).sin(),
                            trail * y * y - 0.07 * (2.0 * x - 1.0).powi(2)
                                + 0.047 * (5.0 * PI * x).sin(),
                        ]
                    }
                    "net" => {
                        let ticks = [0.0, 0.05, 0.45, 0.55, 0.95, 1.0];
                        [width * (ticks[i] - 0.5), -height * ticks[j], 0.0]
                    }
                    _ => [(x - 0.5) * width, -height * y, 0.0],
                };
                let label = format!("{prefix}{i}_{j}");
                if j == 0 {
                    top.push(label.clone());
                }
                if j == v && i < u {
                    hem.push([label.clone(), format!("{prefix}{}_{j}", i + 1)]);
                }
                ids.push(label);
                positions.push(p);
                uv.push(tex);
                if i < u && j < v && !(kind == "net" && matches!(i, 1 | 3) && matches!(j, 1 | 3)) {
                    faces.extend([[a, b, a + 1], [a + 1, b, b + 1]]);
                    panels.extend([panel, panel]);
                }
            }
        }
    }
    let mut raw = json!({"positions":positions,"ids":ids,"uv":uv,"triangles":faces,
                       "panels":panels,"groups":{"rail":top},"edgeGroups":{"hem":hem}});
    let anchors = match kind {
        "sail" => {
            let chain = |p: &str| (0..=v).map(|i| format!("{p}_{i}")).collect::<Vec<_>>();
            let tension = numeric(shape, "tension", 0.018, 0.0, 1.0)?;
            let load = numeric(shape, "breakLoad", 72.0, 0.0, 50_000.0)?;
            let duration = integer(shape, "duration", 3, 1, 65535)?;
            raw["groups"] =
                json!({"port":chain("p0"),"starboard":chain(&format!("s{u}")),"yard":top});
            raw["edgeGroups"] = json!({});
            raw["seams"] = json!([{"id":"curved","left":chain(&format!("p{u}")),"right":chain("s0"),
                                 "breakLoad":load,"duration":duration}]);
            json!([{"id":"yard","group":"yard","transfer":"script"},
                   {"id":"clewPort","vertices":[format!("p0_{v}")],"local":[-width/2.0-tension,-height,0],"transfer":"script"},
                   {"id":"clewStarboard","vertices":[format!("s{u}_{v}")],"local":[width/2.0+tension,-height,0],"transfer":"script"}])
        }
        "cape" => json!([{"id":"collar","vertices":&top[1..]},{"id":"clasp","vertices":[&top[0]]}]),
        _ => {
            let label = match kind {
                "net" => "rope",
                "banner" => "head",
                _ => "rail",
            };
            json!([{"id":label,"group":"rail"}])
        }
    };
    Ok((raw, anchors))
}

struct CookedMesh {
    xyz: Vec<Point>,
    index: BTreeMap<String, usize>,
    faces: Vec<Face>,
    links: Vec<Pair>,
    hinges: Vec<[usize; 4]>,
    areas: Vec<f64>,
    groups: BTreeMap<String, Weights>,
    edge_groups: BTreeMap<String, Vec<usize>>,
    names: Value,
    surface: Value,
    render: Value,
    stitches: Value,
    diagnostics: Value,
}

fn pair(a: usize, b: usize) -> Pair {
    [a.min(b), a.max(b)]
}
fn label_str(v: &Value, path: &str) -> ResultOf<String> {
    if let Some(x) = v.as_u64() {
        return Ok(x.to_string());
    }
    Ok(name(v, path)?.to_owned())
}
fn parse_ids(raw: &Value, key: &str, n: usize, unique: bool) -> ResultOf<Vec<String>> {
    let Some(list) = raw.get(key) else {
        return Ok((0..n)
            .map(|i| {
                if key == "panels" {
                    "panel".to_owned()
                } else {
                    i.to_string()
                }
            })
            .collect());
    };
    let names = array(list, key, n, n)?
        .iter()
        .map(|e| label_str(e, key))
        .collect::<ResultOf<Vec<_>>>()?;
    if unique && names.iter().collect::<BTreeSet<_>>().len() != n {
        return problem(key, "duplicate ID");
    }
    Ok(names)
}
fn lookup_vertex(index: &BTreeMap<String, usize>, v: &Value) -> ResultOf<usize> {
    let id = label_str(v, "vertex")?;
    index
        .get(&id)
        .copied()
        .ok_or_else(|| format!("vertex: unknown ID {id}"))
}
fn parse_chain(index: &BTreeMap<String, usize>, data: &Value, path: &str) -> ResultOf<Vec<usize>> {
    array(data, path, 1, index.len())?
        .iter()
        .map(|x| lookup_vertex(index, x))
        .collect()
}
fn parse_weights(
    index: &BTreeMap<String, usize>,
    raw: &Value,
    path: &str,
) -> ResultOf<Weights> {
    let mut selected = BTreeMap::new();
    if let Some(values) = raw.as_object() {
        if values.len() > index.len() {
            return problem(path, "too many weights");
        }
        for (id, x) in values {
            let i = index
                .get(id)
                .ok_or_else(|| format!("{path}: missing vertex {id}"))?;
            let w = scalar(x, path, 0.0, 1.0)?;
            if w > 0.0 {
                selected.insert(*i, w);
            }
        }
    } else {
        for i in parse_chain(index, raw, path)? {
            if selected.insert(i, 1.0).is_some() {
                return problem(path, "duplicate selected vertex");
            }
        }
    }
    if selected.is_empty() {
        return problem(path, "empty selection");
    }
    Ok(selected)
}

fn parse_groups(
    raw: &Value,
    index: &BTreeMap<String, usize>,
    links: &[Pair],
    names: &mut Value,
) -> ResultOf<(BTreeMap<String, Weights>, BTreeMap<String, Vec<usize>>)> {
    let mut groups = BTreeMap::new();
    let mut edges = BTreeMap::new();
    let empty = json!({});
    for key in ["groups", "edgeGroups"] {
        let mut tokens = BTreeMap::new();
        let source = object(raw.get(key).unwrap_or(&empty), key)?;
        if source.len() > SAFE_MAX_COUNT {
            return problem(key, "selection count exceeds safe capacity");
        }
        for (id, items) in source {
            name(&json!(id), key)?;
            allocate(&mut tokens, id)?;
            if key == "groups" {
                groups.insert(id.clone(), parse_weights(index, items, id)?);
            } else {
                let mut selected = BTreeSet::new();
                for row in array(items, id, 1, links.len())? {
                    let r = array(row, id, 2, 2)?;
                    let edge = pair(lookup_vertex(index, &r[0])?, lookup_vertex(index, &r[1])?);
                    let position = links
                        .binary_search(&edge)
                        .map_err(|_| format!("{id}: pair is not an edge"))?;
                    if !selected.insert(position) {
                        return problem(id, "duplicate edge");
                    }
                }
                edges.insert(id.clone(), selected.into_iter().collect());
            }
        }
        names[key] = json!(tokens);
    }
    Ok((groups, edges))
}

fn parse_stitches(
    raw: &Value,
    index: &BTreeMap<String, usize>,
    sides: &BTreeMap<Pair, Vec<Side>>,
    names: &mut Value,
) -> ResultOf<(Value, BTreeSet<Pair>)> {
    let mut ids = BTreeMap::new();
    let mut twins = BTreeSet::new();
    let (mut keys, mut segments, mut pairs, mut compliance, mut load, mut duration) = (
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
    );
    let list = json!([]);
    for seam in array(raw.get("seams").unwrap_or(&list), "seams", 0, SAFE_MAX_COUNT)? {
        fields(
            seam,
            "seam",
            &["id", "left", "right", "compliance", "breakLoad", "duration"],
        )?;
        let id = name(&seam["id"], "seam.id")?;
        let token = allocate(&mut ids, id)?;
        let left = parse_chain(index, &seam["left"], id)?;
        let right = parse_chain(index, &seam["right"], id)?;
        if left.len() < 2
            || left.len() != right.len()
            || left
                .iter()
                .chain(right.iter())
                .collect::<BTreeSet<_>>()
                .len()
                != 2 * left.len()
        {
            return problem(id, "use equal, disjoint chains with at least two stitches");
        }
        if keys.len().saturating_add(left.len()) > SAFE_MAX_COUNT {
            return problem("stitches", "stitch segment count exceeds safe capacity");
        }
        for chain in [&left, &right] {
            for edge in chain.windows(2) {
                if sides.get(&pair(edge[0], edge[1])).map(Vec::len) != Some(1) {
                    return problem(id, "stitch consecutive boundary nodes");
                }
            }
        }
        let elastic = numeric(seam, "compliance", 0.0, 0.0, 25.0)?;
        let threshold = numeric(seam, "breakLoad", 0.0, 0.0, 50_000.0)?;
        let ticks = integer(seam, "duration", 1, 1, 65535)?;
        for (k, (&a, &b)) in left.iter().zip(&right).enumerate() {
            if sides.contains_key(&pair(a, b)) || !twins.insert(pair(a, b)) {
                return problem(
                    id,
                    "a stitch must connect separate unstretched boundaries exactly once",
                );
            }
            keys.push(token);
            segments.push(k);
            pairs.extend([a, b]);
            compliance.push(elastic);
            load.push(threshold);
            duration.push(ticks);
        }
    }
    names["seams"] = json!(ids);
    let result = json!({"count":keys.len(),"seam":keys,"segment":segments,
        "pairs":pairs,"compliance":compliance,"load":load,"duration":duration});
    Ok((result, twins))
}

fn check_fans(
    faces: &[Face],
    incident: &[Vec<usize>],
    sides: &BTreeMap<Pair, Vec<Side>>,
    names: &[String],
) -> ResultOf<()> {
    for (v, fan) in incident.iter().enumerate() {
        if fan.is_empty() {
            return problem(&names[v], "orphan vertex");
        }
        let mut remaining: BTreeSet<_> = fan.iter().copied().collect();
        let mut stack = vec![fan[0]];
        while let Some(f) = stack.pop() {
            if !remaining.remove(&f) {
                continue;
            }
            for u in faces[f] {
                if u != v {
                    stack.extend(sides[&pair(u, v)].iter().map(|side| side.2));
                }
            }
        }
        if !remaining.is_empty() {
            return problem(
                &names[v],
                "non-manifold vertex has disconnected triangle fans",
            );
        }
    }
    Ok(())
}

fn boundary_loops(
    boundary: &BTreeMap<usize, usize>,
    labels: &[String],
) -> ResultOf<Vec<Vec<String>>> {
    let mut visited = BTreeSet::new();
    let mut loops = Vec::new();
    for &start in boundary.keys() {
        if visited.contains(&start) {
            continue;
        }
        let mut at = start;
        let mut path = Vec::new();
        while visited.insert(at) {
            path.push(labels[at].clone());
            at = *boundary.get(&at).ok_or("mesh.boundary: open rim")?;
        }
        if at != start || path.len() < 3 {
            return problem("mesh.boundary", "inconsistent loop");
        }
        loops.push(path);
    }
    Ok(loops)
}

fn cook_mesh(raw: &Value) -> ResultOf<CookedMesh> {
    fields(
        raw,
        "mesh",
        &[
            "positions",
            "triangles",
            "ids",
            "faceIds",
            "uv",
            "cornerUV",
            "groups",
            "edgeGroups",
            "seams",
            "panels",
        ],
    )?;
    let xyz = array(&raw["positions"], "mesh.positions", 3, SAFE_MAX_COUNT)?
        .iter()
        .map(|v| point(v, "mesh.positions"))
        .collect::<ResultOf<Vec<_>>>()?;
    let n = xyz.len();
    let triangles = array(&raw["triangles"], "mesh.triangles", 1, SAFE_MAX_COUNT)?;
    let labels = parse_ids(raw, "ids", n, true)?;
    let index: BTreeMap<_, _> = labels
        .iter()
        .cloned()
        .enumerate()
        .map(|(i, name)| (name, i))
        .collect();
    let panels = parse_ids(raw, "panels", triangles.len(), false)?;
    let face_ids = parse_ids(raw, "faceIds", triangles.len(), true)?;
    let mut names = json!({"nodes":index,"faces":face_ids});
    let mut panel_ids = BTreeMap::new();
    for panel in &panels {
        if !panel_ids.contains_key(panel) {
            allocate(&mut panel_ids, panel)?;
        }
    }
    names["panels"] = json!(panel_ids);
    let texture = raw
        .get("uv")
        .map(|v| array(v, "mesh.uv", n, n))
        .transpose()?;
    let corners = raw
        .get("cornerUV")
        .map(|v| array(v, "mesh.cornerUV", triangles.len(), triangles.len()))
        .transpose()?;
    let mut faces = Vec::new();
    let mut areas = Vec::new();
    let mut seen = BTreeSet::new();
    let mut sides: BTreeMap<Pair, Vec<Side>> = BTreeMap::new();
    let mut incident = vec![vec![]; n];
    let mut uv = vec![[0.0; 2]; n];
    let mut first = vec![None; n];
    let mut missing = BTreeSet::new();
    let mut split = BTreeSet::new();
    let mut views = BTreeMap::new();
    let mut mapping = Vec::new();
    let mut texcoords = Vec::new();
    let mut render_sources = Vec::new();
    let mut render_faces = Vec::new();
    let mut render_indices = Vec::new();
    let mut all_uv = Vec::new();
    for (i, data) in triangles.iter().enumerate() {
        let path = format!("mesh.triangles[{i}]");
        let mut t = [0; 3];
        for (k, id) in array(data, &path, 3, 3)?.iter().enumerate() {
            t[k] = uint(id, &path, 0, n - 1)?;
        }
        let mut key = t;
        key.sort();
        if !seen.insert(key) {
            return problem(&path, "duplicate face");
        }
        let [a, b, c] = t;
        let area = length(cross(sub(xyz[b], xyz[a]), sub(xyz[c], xyz[a]))) * 0.5;
        let packed = |v: usize| xyz[v].map(|x| x as f32 as f64);
        if area < 3e-10
            || length(cross(sub(packed(b), packed(a)), sub(packed(c), packed(a)))) < 6e-10
        {
            return problem(&path, "degenerate triangle at live precision");
        }
        areas.push(area);
        faces.push(t);
        let mut corner = [[0.0; 2]; 3];
        let mut packed_face = 0u32;
        let row = corners
            .map(|all| array(&all[i], "mesh.cornerUV", 3, 3))
            .transpose()?;
        for k in 0..3 {
            let v = t[k];
            let w = t[(k + 1) % 3];
            if length(sub(packed(v), packed(w))) < 1e-7 {
                return problem(&path, "collapsed edge at live precision");
            }
            let side = sides.entry(pair(v, w)).or_default();
            side.push((v, w, i));
            if side.len() > 2 {
                return problem(&path, "non-manifold edge");
            }
            let tex = row
                .map(|r| &r[k])
                .filter(|x| !x.is_null())
                .or_else(|| texture.map(|u| &u[v]));
            let coords = match tex {
                Some(value) if !value.is_null() => vecn::<2>(value, "mesh.uv", -10_000.0, 10_000.0)?,
                _ => {
                    missing.insert(v);
                    [0.0, 0.0]
                }
            };
            corner[k] = coords;
            if incident[v].is_empty() {
                first[v] = Some([
                    i as f64,
                    usize::from(k == 1) as f64,
                    usize::from(k == 2) as f64,
                    0.0,
                ]);
                uv[v] = coords;
            } else {
                if panels[incident[v][0]] != panels[i] {
                    return problem(&path, "a physical node spans different panels");
                }
                if uv[v] != coords {
                    split.insert(v);
                }
            }
            incident[v].push(i);
            let view = (v, coords.map(|x| if x == 0.0 { 0 } else { x.to_bits() }));
            let id = *views.entry(view).or_insert_with(|| {
                texcoords.push(coords);
                mapping.push(first[v].unwrap());
                render_sources.push(labels[v].clone());
                mapping.len() - 1
            });
            render_indices.push(id as u32);
            packed_face |= ((id as u32) & 1023) << (10 * k);
        }
        all_uv.push(corner);
        render_faces.push(packed_face);
    }
    if sides.len() > SAFE_MAX_COUNT {
        return problem("mesh.links", "physical edge count exceeds safe capacity");
    }
    if mapping.len() > SAFE_MAX_COUNT {
        return problem("mesh.render", "render vertex count exceeds safe capacity");
    }
    let mut links = Vec::new();
    let mut hinges = Vec::new();
    let mut rim = BTreeMap::new();
    let mut fallback = Vec::new();
    let mut directions = Vec::new();
    for (&[a, b], s) in &sides {
        let (p, q, face) = s[0];
        if s.len() == 1 {
            if rim.insert(p, q).is_some() {
                return problem(&labels[p], "branching non-manifold rim");
            }
        } else {
            let (u, v, other) = s[1];
            if p != v || q != u {
                return problem(
                    "mesh.winding",
                    format!("faces {face} and {other} have the same edge direction"),
                );
            }
            let opposite = |i: usize| {
                faces[i]
                    .iter()
                    .copied()
                    .find(|&x| x != p && x != q)
                    .unwrap()
            };
            hinges.push([p, q, opposite(face), opposite(other)]);
        }
        let at = |id| all_uv[face][faces[face].iter().position(|&x| x == id).unwrap()];
        let [x, y] = at(a);
        let [u, v] = at(b);
        let mag = (u - x).hypot(v - y);
        let direction = if mag <= 1e-10 || missing.contains(&a) || missing.contains(&b) {
            fallback.push([labels[a].clone(), labels[b].clone()]);
            [1.0, 0.0]
        } else {
            [(u - x) / mag, (v - y) / mag]
        };
        directions.push(direction);
        links.push([a, b]);
    }
    if hinges.len() > SAFE_MAX_COUNT {
        return problem("mesh.hinges", "bending hinge count exceeds safe capacity");
    }
    check_fans(&faces, &incident, &sides, &labels)?;
    names["boundaryLoops"] = json!(boundary_loops(&rim, &labels)?);
    names["renderSources"] = json!(render_sources);
    let (groups, edge_groups) = parse_groups(raw, &index, &links, &mut names)?;
    let (stitches, twins) = parse_stitches(raw, &index, &sides, &mut names)?;
    for i in 0..n {
        for j in 0..i {
            if panels[incident[i][0]] == panels[incident[j][0]]
                && !twins.contains(&[j, i])
                && xyz[i].map(|x| x as f32) == xyz[j].map(|x| x as f32)
            {
                return problem(
                    &labels[i],
                    format!("coincident with {} on the same panel", labels[j]),
                );
            }
        }
    }
    let packed = |v: &[Face]| v.iter().flatten().copied().collect::<Vec<_>>();
    let surface = json!({"version":1,"vertices":n,"triangles":faces.len(),"edges":links.len(),"bends":hinges.len(),
        "rest":xyz.clone(),"uv":uv,"faces":packed(&faces),
        "links":links.iter().flatten().copied().collect::<Vec<_>>(),
        "hinges":hinges.iter().flatten().copied().collect::<Vec<_>>(),
        "directions":directions});
    let r = mapping.len();
    let mut render = if r <= 1024 {
        json!({"vertices":r,"triangles":faces.len(),"uv":texcoords,
            "mapA":mapping,"faces":render_faces})
    } else {
        json!({"vertices":r,"triangles":faces.len(),"uv":texcoords,
            "mapA":mapping,"indices":render_indices})
    };
    if r > 256 && r <= 512 {
        let mut ma = render["mapA"].as_array().unwrap().clone();
        let mb = ma.split_off(256);
        render["mapA"] = Value::Array(ma);
        render["mapB"] = Value::Array(mb);
    }
    let diagnostics = json!({"boundaryLoops":names["boundaryLoops"].as_array().unwrap().len(),
        "boundaryEdges":rim.len(),"uvSplitVertices":split.len(),"missingUvVertices":missing.len(),
        "uvFallbackLinks":fallback,"mapping":{"vertices":r,"unmapped":0,"signedOffsetM":0,"maxRestErrorM":0}});
    Ok(CookedMesh {
        xyz,
        index,
        faces,
        links,
        hinges,
        areas,
        groups,
        edge_groups,
        names,
        surface,
        render,
        stitches,
        diagnostics,
    })
}

fn cook_material(p: &Pattern, m: &CookedMesh, doc: &Value) -> ResultOf<(Value, Value)> {
    let palette = parse_json(PRESETS_JSON.as_bytes(), "materials")?;
    let preset = name(&p.material["preset"], "material.preset")?;
    let mut chosen = palette
        .get(preset)
        .ok_or_else(|| format!("material.preset: unknown preset {preset}"))?
        .clone();
    for (k, v) in object(&p.material, "material")? {
        if k == "preset" {
            continue;
        }
        if !MATERIAL.iter().any(|(n, _, _)| k == n) {
            return problem(&format!("material.{k}"), "unknown property");
        }
        chosen[k] = v.clone();
    }
    let n = m.xyz.len();
    let e = m.links.len();
    let h = m.hinges.len();
    let mut data = BTreeMap::new();
    for (property, min, max) in MATERIAL {
        let value = scalar(&chosen[property], property, min, max)?;
        let size = match property {
            "weft" | "warp" | "shear" | "grain" => e,
            "bend" => h,
            _ => n,
        };
        data.insert(property, vec![value; size]);
    }
    let mut regions = vec![0; n];
    let mut group = vec![0; e];
    let mut overlap = 0;
    for (gname, selection) in &m.groups {
        let token = stable_token(gname)?;
        for &i in selection.keys() {
            if regions[i] == 0 {
                regions[i] = token;
            } else {
                overlap += 1;
            }
        }
    }
    for (gname, selected) in &m.edge_groups {
        let token = stable_token(gname)?;
        for &j in selected {
            if group[j] != 0 {
                return problem(gname, "an edge belongs to two material groups");
            }
            group[j] = token;
        }
    }
    let mut written = BTreeSet::new();
    let mut maps = Vec::new();
    let empty = json!([]);
    for entry in array(doc.get("maps").unwrap_or(&empty), "maps", 0, SAFE_MAX_COUNT)? {
        fields(
            entry,
            "maps",
            &["property", "value", "group", "edgeGroup", "overwrite"],
        )?;
        let property = name(&entry["property"], "maps.property")?;
        let &(_, min, max) = MATERIAL
            .iter()
            .find(|(k, _, _)| *k == property)
            .ok_or("maps.property: unsupported property")?;
        let value = scalar(&entry["value"], "maps.value", min, max)?;
        let replace = entry
            .get("overwrite")
            .map(|v| flag(v, "overwrite"))
            .transpose()?
            .unwrap_or(false);
        let line = matches!(property, "weft" | "warp" | "shear" | "grain");
        let mut affected = Vec::new();
        match (entry.get("group"), entry.get("edgeGroup")) {
            (Some(label), None) => {
                let g = name(label, "maps.group")?;
                let weights = m
                    .groups
                    .get(g)
                    .ok_or_else(|| format!("maps.group: missing {g}"))?;
                if line || property == "bend" {
                    for j in 0..if line { e } else { h } {
                        let (a, b) = if line {
                            (m.links[j][0], m.links[j][1])
                        } else {
                            (m.hinges[j][0], m.hinges[j][1])
                        };
                        if let (Some(&wa), Some(&wb)) = (weights.get(&a), weights.get(&b)) {
                            affected.push((j, wa.min(wb)));
                        }
                    }
                } else {
                    affected.extend(weights.iter().map(|(&i, &w)| (i, w)));
                }
            }
            (None, Some(label)) if line || property == "bend" => {
                let g = name(label, "maps.edgeGroup")?;
                let targets = m
                    .edge_groups
                    .get(g)
                    .ok_or_else(|| format!("maps.edgeGroup: missing {g}"))?;
                for &j in targets {
                    if line {
                        affected.push((j, 1.0));
                    } else if let Some(bend) = m
                        .hinges
                        .iter()
                        .position(|[a, b, _, _]| [(*a).min(*b), (*a).max(*b)] == m.links[j])
                    {
                        affected.push((bend, 1.0));
                    }
                }
            }
            _ => return problem("maps", "choose one compatible group or edgeGroup"),
        }
        if affected.is_empty() {
            return problem(property, "map selected no matching nodes or constraints");
        }
        let values = data.get_mut(property).unwrap();
        for &(i, w) in &affected {
            if !written.insert((property, i)) && !replace {
                return problem(property, "overlapping maps, set overwrite explicitly");
            }
            values[i] = values[i] * (1.0 - w) + value * w;
        }
        maps.push(json!({"property":property,"affected":affected.len()}));
    }
    let mut mass = vec![0.0; n];
    for (face, area) in m.faces.iter().zip(&m.areas) {
        for &i in face {
            mass[i] += area * data["density"][i] / 3.0;
        }
    }
    if mass.iter().any(|v| !(1e-10..=1e6).contains(v)) {
        return problem("material.mass", "per-node mass outside the guest range");
    }
    let total = mass.iter().sum::<f64>();
    let center = m
        .xyz
        .iter()
        .zip(&mass)
        .fold([0.0; 3], |c, (&v, &kg)| add(c, mul(v, kg / total)));
    let fabric: Vec<[f64; 4]> = (0..n)
        .map(|i| {
            [
                data["density"][i],
                data["thickness"][i],
                data["friction"][i],
                data["damping"][i],
            ]
        })
        .collect();
    let coefficients: Vec<[f64; 4]> = (0..e)
        .map(|i| [data["weft"][i], data["warp"][i], data["shear"][i], 0.0])
        .collect();
    let grain: Vec<[f64; 2]> = data["grain"]
        .iter()
        .map(|d| [d.to_radians().cos(), d.to_radians().sin()])
        .collect();
    let record = json!({"fabric":fabric,"mass":mass,
        "compliance":coefficients,"bend":data.remove("bend").unwrap(),
        "grain":grain,"region":regions,"edgeGroup":group});
    let facts = json!({"preset":preset,"properties":chosen,"massKg":total,"centreLocalM":center,
                    "maps":maps,"overlappingRegionSelections":overlap});
    Ok((record, facts))
}

fn fingerprint_mesh_id(raw: &Value) -> ResultOf<Vec<u32>> {
    let value = name(raw, "rig.meshId")?;
    if value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return problem(
            "rig.meshId",
            "expected a 64-digit hexadecimal mesh identity",
        );
    }
    let mut words = Vec::new();
    for k in 0..8 {
        let n = u32::from_str_radix(&value[8 * k..8 * k + 8], 16).map_err(|e| e.to_string())?;
        words.push(n.swap_bytes());
    }
    if !words.iter().any(|v| *v != 0) {
        return problem("rig.meshId", "zero is reserved");
    }
    Ok(words)
}

fn cook_anchors(p: &Pattern, m: &mut CookedMesh, doc: &Value) -> ResultOf<Value> {
    let entries = array(&p.attachments, "attachments", 0, SAFE_MAX_COUNT)?;
    let n = m.xyz.len();
    let count = entries.len();
    let mut ids = BTreeMap::new();
    let mut slots = vec![0usize; n];
    let mut targets = vec![Value::Null; count];
    let mut numbers = vec![0u32; count];
    let mut spaces = vec![0usize; count];
    let mut nodes = vec![0usize; count];
    let mut modes = vec![0usize; count];
    let mut automatic = vec![false; count];
    let mut params = vec![[0.0; 4]; count];
    let mut normal = vec![[0.0, 0.0, 1.0]; n];
    let mut local = vec![[0.0; 3]; n];
    let mut weights = vec![0.0; n];
    let mut parts = vec![0; count];
    let mut assets = vec![0; count];
    let mut words = vec![0u32; count.saturating_mul(8)];
    let mut animated = false;
    let rig = &doc["rig"];
    if doc.get("rig").is_some() {
        object(rig, "rig")?;
        for (key, expected) in [("stale", false), ("bound", true)] {
            if let Some(v) = rig.get(key)
                && flag(v, key)? != expected
            {
                return problem(
                    "rig",
                    "renew the stale or unbound placement before attaching",
                );
            }
        }
    }
    let mut labels = vec![""; m.xyz.len()];
    for (id, &i) in &m.index {
        labels[i] = id;
    }
    for (k, item) in entries.iter().enumerate() {
        fields(
            item,
            "attachment",
            &[
                "id",
                "vertices",
                "group",
                "target",
                "local",
                "world",
                "bone",
                "socket",
                "mode",
                "transform",
                "weight",
                "transfer",
                "compliance",
                "maxDistance",
                "radius",
                "offset",
                "normal",
                "partKey",
            ],
        )?;
        let id = name(&item["id"], "attachment.id")?;
        numbers[k] = allocate(&mut ids, id)?;
        if let Some(target) = item.get("target").filter(|v| !v.is_null()) {
            targets[k] = json!(name(target, id)?);
        }
        let spaces_set = ["world", "socket", "bone"]
            .iter()
            .filter(|&&label| item.get(label).is_some())
            .count();
        if spaces_set > 1 {
            return problem(id, "choose one attachment space");
        }
        let space = if item.get("world").is_some() {
            1
        } else if item.get("socket").is_some() {
            2
        } else if item.get("bone").is_some() {
            3
        } else {
            0
        };
        spaces[k] = space;
        if space == 1 && !targets[k].is_null() {
            return problem(id, "world attachment has no target");
        }
        let manual = item.get("local");
        let transform = item.get("transform");
        if let Some(t) = transform {
            fields(t, id, &["offset", "orientation"])?;
        }
        if (manual.is_some() && transform.is_some())
            || (space == 1 && (manual.is_some() || transform.is_some()))
        {
            return problem(id, "choose a single attachment coordinate source");
        }
        if space < 2 && item.get("partKey").is_some() {
            return problem(id, "partKey needs a joint");
        }
        if space >= 2 {
            let key = if space == 2 { "socket" } else { "bone" };
            let label = name(&item[key], id)?;
            if rig.is_null() || (manual.is_none() && transform.is_none()) {
                return problem(
                    id,
                    "skeletal anchors require an inspected rig and bind coordinates",
                );
            }
            if targets[k].is_null() || rig.get("entity").is_some_and(|v| v != &targets[k]) {
                return problem(id, "target must match the inspected actor");
            }
            if let (Some(pin), Some(actor)) = (item.get("partKey"), rig.get("partKey"))
                && pin != actor
            {
                return problem(id, "partKey differs from inspected placement");
            }
            nodes[k] = uint(
                &rig[key][label]["poseKey"],
                "rig.poseKey",
                0,
                u32::MAX as usize,
            )?;
            parts[k] = uint(
                item.get("partKey").unwrap_or(&rig["partKey"]),
                "rig.partKey",
                1,
                u32::MAX as usize,
            )?;
            assets[k] = uint(&rig["assetKey"], "rig.assetKey", 1, u32::MAX as usize)?;
            words[8 * k..8 * k + 8].copy_from_slice(&fingerprint_mesh_id(&rig["meshId"])?);
            animated = true;
        }
        let mode = option(item, "mode", "pin")?;
        modes[k] = ["pin", "tether", "drive", "backstop", "maxDistance"]
            .iter()
            .position(|&x| x == mode)
            .ok_or_else(|| format!("{id}: unsupported attachment mode"))?;
        automatic[k] = match option(item, "transfer", "none")? {
            "auto" if targets[k].is_null() && space == 0 && p.solver["authority"] != false => true,
            "script" | "none" => false,
            _ => return problem(id, "automatic transfer requires the authoritative owner"),
        };
        params[k] = [
            numeric(item, "compliance", 0.0, 0.0, 25.0)?,
            numeric(item, "maxDistance", 0.0, 0.0, 10_000.0)?,
            numeric(item, "radius", 0.0, 0.0, 10_000.0)?,
            numeric(item, "offset", 0.0, -10_000.0, 10_000.0)?,
        ];
        let mut direction = item
            .get("normal")
            .map(|v| point(v, id))
            .transpose()?
            .unwrap_or([0.0, 0.0, 1.0]);
        let len = length(direction);
        if len < 1e-9 {
            return problem(id, "zero-length attachment normal");
        }
        direction = mul(direction, 1.0 / len);
        let selected = match (item.get("group"), item.get("vertices")) {
            (Some(g), None) => m
                .groups
                .get(name(g, id)?)
                .ok_or_else(|| format!("{id}: missing group"))?
                .clone(),
            (None, Some(v)) => parse_weights(&m.index, v, id)?,
            _ => return problem(id, "select one group or a list of vertex IDs"),
        };
        let weight = numeric(item, "weight", 1.0, 0.0, 1.0)?;
        let t = transform
            .filter(|v| v.as_object().is_some_and(|obj| !obj.is_empty()))
            .unwrap_or(&p.fabric);
        let q = rotation(t.get("orientation"))?;
        let origin = t
            .get("offset")
            .map(|v| point(v, id))
            .transpose()?
            .unwrap_or([0.0; 3]);
        let supplied = manual.or_else(|| item.get("world"));
        for (i, w) in selected {
            if slots[i] != 0 {
                return problem(id, format!("node {} already has an attachment", labels[i]));
            }
            slots[i] = k + 1;
            weights[i] = weight * w;
            normal[i] = direction;
            local[i] = match supplied {
                Some(v) if v.is_object() => point(&v[labels[i]], id)?,
                Some(v) => point(v, id)?,
                None => add(rotate(m.xyz[i], q), origin),
            };
        }
    }
    if doc.get("rig").is_some() && !animated {
        return problem(
            "rig",
            "an inspected rig requires at least one matching bone or socket",
        );
    }
    m.names["attachments"] = json!(ids);
    let mut record = json!({"count":entries.len(),"ids":numbers,"targets":targets,"spaces":spaces,"nodes":nodes,
        "modes":modes,"auto":automatic,"params":params,"slots":slots,"local":local,"normal":normal,"weight":weights});
    if animated {
        record["parts"] = json!(parts);
        record["assets"] = json!(assets);
        record["meshWords"] = json!(words);
    }
    Ok(record)
}

fn cook_references(fabric: &Value, anchors: &Value) -> BTreeSet<String> {
    [&fabric["supports"], &anchors["targets"]]
        .iter()
        .filter_map(|a| a.as_array())
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect()
}

fn cook_budget(m: &CookedMesh, p: &Pattern, anchors: &Value) -> ResultOf<Value> {
    let s = &p.solver;
    let f = &p.fabric;
    let authority = s["authority"] != false;
    let transfer = f["transfer"].as_f64().unwrap_or(0.0) > 0.0
        || s["returnImpulse"].as_f64().unwrap_or(0.0) > 0.0
        || anchors["auto"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x == true);
    if !authority && transfer {
        return problem(
            "solver.authority",
            "reaction forces require an authoritative surface",
        );
    }
    let reduced = !authority && s["quality"].as_u64().unwrap_or(0) > 0;
    let steps = if reduced {
        1
    } else {
        integer(s, "substeps", 2, 1, 64)?
    };
    let iterations = if reduced {
        1
    } else {
        integer(s, "iterations", 2, 1, 64)?
    };
    let n = m.xyz.len() as u64;
    let triangles = m.faces.len() as u64;
    let seams = m.stitches["count"].as_u64().unwrap();
    let obstacles = (usize::from(f["collideOwner"] == true)
        + f["supports"]
            .as_array()
            .map_or(0, |list| list.iter().filter(|x| !x.is_null()).count())) as u64;
    let scene = u64::from(s["sceneContact"] == true);
    let continuous = u64::from(s["continuous"] == true);
    let paired = u64::from(s["selfContact"] == true);
    let contacts = integer(s, "contactBudget", 64, 1, SAFE_MAX_COUNT)? as u64;
    let steps_u = steps as u64;
    let iterations_u = iterations as u64;
    let work = 68_000u64
        .saturating_add(contacts.saturating_sub(128).saturating_mul(3200))
        .saturating_add(n.saturating_mul(4800))
        .saturating_add(triangles.saturating_mul(1950))
        .saturating_add(
            steps_u.saturating_mul(iterations_u).saturating_mul(
                (m.links.len() as u64)
                    .saturating_mul(520)
                    .saturating_add((m.hinges.len() as u64).saturating_mul(770))
                    .saturating_add(seams.saturating_mul(500)),
            ),
        )
        .saturating_add(
            steps_u.saturating_mul(
                n.saturating_mul(
                    1300u64
                        .saturating_add(obstacles.saturating_mul(640 + continuous * 1400))
                        .saturating_add(scene * 850),
                )
                .saturating_add(
                    continuous
                        .saturating_mul(obstacles)
                        .saturating_mul(n * 170 + triangles * 1380),
                )
                .saturating_add(paired.saturating_mul(n).saturating_mul(triangles).saturating_mul(780)),
            ),
        );
    let casts = steps_u.saturating_mul(n).saturating_mul(scene);
    if work > SAFE_MAX_U32 as u64 {
        return problem(
            "solver",
            format!("work {work} exceeds safe integer budget {SAFE_MAX_U32}"),
        );
    }
    if casts > SAFE_MAX_U32 as u64 {
        return problem(
            "solver.sceneContact",
            format!("{casts} scene casts exceed safe integer budget {SAFE_MAX_U32}"),
        );
    }
    let active = s["active"] != false;
    Ok(
        json!({"active":active,"work":if active{work}else{0},"activeWork":work,
        "contactCapacity":if active{contacts}else{0},"activeContactCapacity":contacts,
        "sceneCasts":if active{casts}else{0},"activeSceneCasts":casts,
        "substeps":steps,"iterations":iterations,"obstacles":obstacles,"authority":authority,
        "transfer":transfer,"scope":"One surface. The running scene shares work, cast and vertex limits."}),
    )
}

fn cook_records(
    m: &CookedMesh,
    p: &Pattern,
    anchors: &Value,
    textile: &Value,
    controls: &Value,
    doc: &Value,
) -> ResultOf<(Value, &'static str)> {
    let fits = m.xyz.len() <= 16
        && m.faces.len() <= 24
        && m.links.len() <= 40
        && m.hinges.len() <= 36
        && anchors["count"].as_u64().unwrap() <= 4
        && m.stitches["count"].as_u64().unwrap() <= 8
        && m.render["vertices"].as_u64().unwrap() <= 64
        && m.render["triangles"].as_u64().unwrap() <= 64;
    let compact = match option(doc, "compact", "auto")? {
        "auto" => fits,
        "mini" if fits => true,
        "full" => false,
        "mini" => return problem("compact", "surface exceeds mini capacities"),
        _ => return problem("compact", "choose auto, mini or full"),
    };
    let mut records = json!({"Fabric":p.fabric});
    for (id, payload) in [
        ("Surface", &m.surface),
        ("Textile", textile),
        ("Render", &m.render),
        ("Anchors", anchors),
        ("Stitches", &m.stitches),
    ] {
        if payload.get("count").is_some_and(|count| count == 0) {
            continue;
        }
        if compact {
            let key = format!("Mini{id}");
            let mut value = payload.clone();
            let map = value.as_object_mut().unwrap();
            if id == "Render" {
                map.remove("mapB");
                map.remove("indices");
            }
            for (field, limit) in object(&controls[&key], &key)? {
                let target_len = limit.as_u64().unwrap() as usize;
                if let Some(list) = map.get_mut(field).and_then(Value::as_array_mut) {
                    let filler = match (id, field.as_str()) {
                        ("Surface", "rest") | ("Anchors", "local") => json!([0.0, 0.0, 0.0]),
                        ("Anchors", "normal") => json!([0.0, 0.0, 1.0]),
                        ("Surface", "uv") | ("Render", "uv") => json!([0.0, 0.0]),
                        ("Surface", "directions") | ("Textile", "grain") => json!([1.0, 0.0]),
                        ("Textile", "fabric")
                        | ("Textile", "compliance")
                        | ("Render", "mapA")
                        | ("Anchors", "params") => json!([0.0, 0.0, 0.0, 0.0]),
                        ("Anchors", "targets") => Value::Null,
                        ("Anchors", "auto") => json!(false),
                        ("Textile", "mass")
                        | ("Textile", "bend")
                        | ("Anchors", "weight")
                        | ("Stitches", "compliance")
                        | ("Stitches", "load") => json!(0.0),
                        _ => json!(0),
                    };
                    list.resize(target_len, filler);
                }
            }
            records[key] = value;
        } else {
            records[id] = payload.clone();
        }
    }
    Ok((records, if compact { "mini" } else { "full" }))
}

fn cook_probe(
    p: &Pattern,
    anchors: &Value,
    records: &Value,
    cost: &Value,
    report: &mut Value,
) -> Option<Value> {
    let targets = cook_references(&p.fabric, anchors);
    report["dependencies"] = json!(targets);
    if !targets.is_empty() || cost["transfer"] == true || cost["active"] == false {
        report["probeAvailable"] = json!(false);
        report["probeReason"] = json!(
            "Use a project scene for external dependencies, reaction forces or inactive panels."
        );
        return None;
    }
    let mut entity = json!({"id":"rig","at":[0,3,0],"components":records});
    if p.fabric["collideOwner"] == true {
        entity["body"] =
            json!({"kind":"static","shape":{"type":"capsule","radius":0.282,"halfHeight":0.365}});
    }
    report["probeAvailable"] = json!(true);
    Some(
        json!({"id":"cloth","case":{"ticks":3,"terrain":{"form":"flat","water":"dry"},
        "entities":[entity],"calls":[{"tick":3,"method":"budget","args":{"target":"rig"}}]}}),
    )
}

fn cook_load(p: &Pattern, m: &CookedMesh, textile: &Value, input: &Value) -> ResultOf<Value> {
    let wind = vecn::<3>(input, "wind", -340.0, 340.0)?;
    if length(wind) > 340.0 {
        return problem("wind", "magnitude exceeds 340 m/s");
    }
    let q = rotation(p.fabric.get("orientation"))?;
    let origin = p
        .fabric
        .get("offset")
        .map(|v| point(v, "fabric.offset"))
        .transpose()?
        .unwrap_or([0.0; 3]);
    let pressure = numeric(&p.fabric, "pressure", 1.18, 0.0, 3.0)?;
    let skin = numeric(&p.fabric, "skin", 0.03, 0.0, 0.45)?;
    let lift = numeric(&p.solver, "lift", 0.0, -3.0, 3.0)?;
    let mut force = [0.0; 3];
    let mut torque = [0.0; 3];
    let mut first = [0.0; 3];
    let mut area_normal = 0.0;
    for (&[i, j, k], &area) in m.faces.iter().zip(&m.areas) {
        let [a, b, c] = [i, j, k].map(|v| rotate(m.xyz[v], q));
        let normal = mul(cross(sub(b, a), sub(c, a)), 0.5 / area);
        let vn = dot(wind, normal);
        let tangent = sub(wind, mul(normal, vn));
        let vt = length(tangent);
        let k0 = 0.6125 * pressure * vn.abs();
        let k1 = 0.6125 * skin * vt;
        let lift_axis = sub(mul(normal, dot(wind, wind)), mul(wind, vn));
        let lift_load = mul(
            lift_axis,
            0.6125 * lift * vn * vt / length(lift_axis).max(1e-12),
        );
        let rho = [i, j, k]
            .iter()
            .map(|&v| textile["fabric"][v][0].as_f64().unwrap())
            .sum::<f64>()
            / 3.0;
        let resultant = |dt: f64| {
            let push = mul(normal, vn * k0 / (1.0 + dt * k0 / rho));
            let drag = mul(tangent, k1 / (1.0 + dt * k1 / rho));
            mul(add(add(push, drag), lift_load), area)
        };
        let f = resultant(0.0);
        let center = add(origin, mul(add(a, add(b, c)), 1.0 / 3.0));
        force = add(force, f);
        torque = add(torque, cross(center, f));
        first = add(first, resultant(1.0 / 60.0));
        area_normal += area * vn.abs() * k0;
    }
    Ok(json!({"windMps":wind,"forceN":force,"torqueNm":torque,
         "firstTick60HzN":first,"meanAbsPressurePa":area_normal/m.areas.iter().sum::<f64>(),
         "reference":"Fixed rest mesh, owner at origin with identity rotation. Uniform air. No shelter, gravity, motion, contact, or weather field."}))
}

fn cook_document(method: &str, args: &Value) -> ResultOf<Value> {
    if method == "create" {
        let mut doc = args.clone();
        if doc.get("schema").is_none() {
            doc["schema"] = json!(1);
        }
        if doc.get("preset").is_none() {
            doc["preset"] = if doc.get("mesh").is_some() {
                json!("mesh")
            } else {
                json!("banner")
            };
        }
        return Ok(doc);
    }
    let names: &[&str] = match method {
        "edit" => &["source", "patch", "expected"],
        "load" => &["source", "wind"],
        _ => &["source"],
    };
    fields(args, "args", names)?;
    let mut doc = args
        .get("source")
        .ok_or("source: attach an editable Cloth document")?
        .clone();
    object(&doc, "source")?;
    if doc["schema"] != 1 {
        return problem("schema", "expected Cloth document version 1");
    }
    if method == "edit" {
        if let Some(expected) = args.get("expected")
            && expected.as_str() != Some(canonical_sha256(&doc)?.as_str())
        {
            return problem("expected", "source changed, inspect it again");
        }
        let changes = object(&args["patch"], "patch")?;
        if changes.is_empty() || changes.contains_key("schema") {
            return problem("patch", "edit at least one field and keep schema fixed");
        }
        merge(&mut doc, &args["patch"]);
    }
    Ok(doc)
}

pub fn describe_cloth() -> ResultOf<Value> {
    let controls = parse_json(CONTROLS_JSON.as_bytes(), "controls")?;
    let mut patterns = json!({});
    for preset in ["banner", "sheet", "cape", "curtain", "sail", "net"] {
        let schema = build_pattern(&json!({"schema":1,"preset":preset}), &controls)?;
        let nodes = schema.mesh["positions"].as_array().unwrap().len();
        let columns = if preset == "sail" {
            schema.mesh["groups"]["yard"].as_array().unwrap().len() / 2 - 1
        } else {
            schema.mesh["groups"]["rail"].as_array().unwrap().len() - 1
        };
        let rows = nodes / ((columns + 1) * if preset == "sail" { 2 } else { 1 }) - 1;
        patterns[preset] = json!({"width":schema.fabric["width"],"height":schema.fabric["height"],
             "columns":columns,"rows":rows,"nodes":nodes,"triangles":schema.mesh["triangles"].as_array().unwrap().len(),
             "groups":schema.mesh["groups"],"edgeGroups":schema.mesh["edgeGroups"],
             "seams":schema.mesh["seams"],"attachments":schema.attachments,
             "fabric":schema.fabric,"solver":schema.solver,"material":schema.material});
    }
    let limits = Value::Object(
        MATERIAL
            .iter()
            .map(|(key, lo, hi)| (key.to_string(), json!({"min":lo,"max":hi})))
            .collect(),
    );
    Ok(json!({
        "version":1,"document":"Cloth recipe","methods":parse_json(TOOLS_JSON.as_bytes(),"methods")?,
        "presets":["banner","sheet","cape","curtain","sail","net","mesh"],
        "fields":{
            "schema":"1","preset":"Select a named generator or use mesh for indexed input.",
            "shape":"width, height in metres and columns, rows in cells. The net has fixed holes. The sail counts columns per half and accepts camber, tension, breakLoad and duration.",
            "mesh":"positions, triangles, optional ids, uv, cornerUV, panels, faceIds, groups, edgeGroups and seams. Use zero-based triangle indices and named group members.",
            "attachments":"Replace defaults with an array selecting group or vertices. Each has id, optional target, weight, mode, compliance, maxDistance, radius, offset, normal and transfer. Choose local, transform, world or a bound socket or bone.",
            "material":"preset plus optional per-property overrides",
            "maps":"Bounded material overrides selecting a vertex group or edgeGroup by property and value.",
            "compact":"auto uses mini when possible. full and mini force that layout.",
            "rig":"entity, partKey, assetKey, meshId and a bone or socket dictionary of {poseKey}.",
            "fabric":controls["Fabric"],"solver":controls["Surface"]
        },
        "patternDefaults":patterns,
        "shapeControls":{
            "size":{"width":[0.08,10],"height":[0.08,10]},
            "grid":{"columns":[1,SAFE_MAX_COUNT],"rows":[1,SAFE_MAX_COUNT],"note":"The net keeps a fixed topology. The sail uses columns per side."},
            "sail":{"camber":[-2,2],"tension":[0,1],"breakLoad":[0,50000],"duration":[1,65535]},
            "curtain":{"folds":[1,24],"depth":[0,2]},
            "cape":{"flare":[0,6],"trail":[-2,2]}
        },
        "anchorModes":["pin","drive","tether","maxDistance","backstop"],
        "transferModes":["none","script","auto"],
        "meshExample":{"positions":[[0,0,0],[0,-1,0],[1,0,0]],"triangles":[[0,1,2]],"uv":[[0,1],[0,0],[1,1]],
             "ids":["port","hem","starboard"],"groups":{"rail":["port","starboard"]}},
        "materialRanges":limits,"materials":parse_json(PRESETS_JSON.as_bytes(),"materials")?,
        "units":{"distance":"m","density":"kg/m²","loads":"N","speed":"m/s","grain":"degrees","compliance":"m/N","tick":"1/60 s"},
        "limits":{"vertices":SAFE_MAX_COUNT,"triangles":SAFE_MAX_COUNT,"edges":SAFE_MAX_COUNT,"bends":SAFE_MAX_COUNT,"seamChains":SAFE_MAX_COUNT,"stitches":SAFE_MAX_COUNT,"attachments":SAFE_MAX_COUNT,"maps":SAFE_MAX_COUNT,
            "renderVertices":SAFE_MAX_COUNT,"renderTriangles":SAFE_MAX_COUNT,"work":SAFE_MAX_U32,"contactsPerPanel":SAFE_MAX_COUNT,"sceneCasts":SAFE_MAX_U32,"documentBytes":MAX_SOURCE,
            "mini":{"vertices":16,"triangles":24,"edges":40,"bends":36,"stitches":8,
              "attachments":4,"renderVertices":64,"renderTriangles":64}},
        "workflow":["Call cloth.create with a preset. Keep the source product as a project document.",
            "Inspect or edit using inline source. Merge patches replace arrays and null removes overrides.",
            "Compile, inspect records, and bind under PluginData cloth.* or Extensions.cloth after review."],
        "runtime":{"binding":"component records","render":"identity attachment with independently split UV corners","outputs":["source","records","ids","probe"],"config":true}
    }))
}

/// Pure native Cloth cooker entry point returning `(report, products)`.
pub fn cook_tool(method: &str, args: &Value) -> ResultOf<(Value, Vec<CookProduct>)> {
    object(args, "args")?;
    match method {
        "describe" => {
            fields(args, "args", &[])?;
            return Ok((describe_cloth()?, vec![]));
        }
        "create" | "edit" | "validate" | "compile" | "load" => {}
        _ => return problem("method", "unknown Cloth tool"),
    }
    let doc = cook_document(method, args)?;
    if encoded(&doc)?.len() > MAX_SOURCE {
        return problem("source", "document exceeds maximum size");
    }
    let controls = parse_json(CONTROLS_JSON.as_bytes(), "controls")?;
    let p = build_pattern(&doc, &controls)?;
    let mut m = cook_mesh(&p.mesh)?;
    if m.xyz
        .iter()
        .any(|&v| v.map(|x| x as f32).iter().map(|x| x * x).sum::<f32>() > 1e8)
    {
        return problem(
            "mesh.positions",
            "a vertex is more than 10000 m from the origin",
        );
    }
    let (textile, material) = cook_material(&p, &m, &doc)?;
    let anchors = cook_anchors(&p, &mut m, &doc)?;
    let cost = cook_budget(&m, &p, &anchors)?;
    let rest = canonical_sha256(
        &json!({"surface":m.surface,"ids":m.index,"panels":p.mesh["panels"],
        "faces":m.names["faces"],"pairs":m.stitches["pairs"],"seams":m.stitches["seam"]}),
    )?;
    let binding = canonical_sha256(&json!({"rest":rest,"render":m.render,"anchors":anchors}))?;
    m.surface["topology"] = json!(stable_token(&rest)?);
    m.surface["binding"] = json!(stable_token(&binding)?);
    merge(&mut m.surface, &p.solver);
    let (records, layout) = cook_records(&m, &p, &anchors, &textile, &controls, &doc)?;
    let mut report = json!({
        "valid":true,"schema":1,"preset":doc["preset"],"layout":layout,
        "sourceSha256":canonical_sha256(&doc)?,"restSha256":rest,"bindingSha256":binding,"assetSha256":canonical_sha256(&records)?,
        "topology":m.surface["topology"],"binding":m.surface["binding"],
        "counts":{"nodes":m.xyz.len(),"triangles":m.faces.len(),"links":m.links.len(),"hinges":m.hinges.len(),
            "stitches":m.stitches["count"],"mounts":anchors["count"],"renderVertices":m.render["vertices"],
            "renderFaces":m.render["triangles"]},
        "material":material,"massKg":material["massKg"],"areaM2":m.areas.iter().sum::<f64>(),
        "diagnostics":m.diagnostics,"cost":cost
    });
    let probe = cook_probe(&p, &anchors, &records, &cost, &mut report);
    let mut products = Vec::new();
    if method == "load" {
        report["load"] = cook_load(&p, &m, &textile, &args["wind"])?;
    }
    if matches!(method, "create" | "edit") {
        products.push(product("source", &doc)?);
    }
    if matches!(method, "create" | "edit" | "compile") {
        products.push(product("records", &records)?);
        products.push(product("ids", &m.names)?);
        if let Some(probe) = probe {
            products.push(product("probe", &probe)?);
        }
    }
    Ok((report, products))
}
