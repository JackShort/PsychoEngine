//! Unified authoring and cooker plugin (`CrowdsPlugin: AuthorPlugin`).
//!
//! Ports ALL 5 legacy cooker tools from `plugins/crowds/cook/` (`crowds.describe`,
//! `crowds.create`, `crowds.edit`, `crowds.validate`, `crowds.plan`) with embedded
//! `catalog.json`, and provides native project authoring & inspection commands
//! (`crowds.configure`, `crowds.clear`, `crowds.inspect`, `crowds.query`, plus
//! `scene.patch` ops for `crowds.configure` and `crowds.clear`).

use crate::CrowdsPlugin;
use crate::inspect;
use crate::schema::{
    CrowdsConfig, DEFAULT_MAX_AMBIENT, DEFAULT_MAX_EDGES, DEFAULT_MAX_FIELDS, DEFAULT_MAX_GROUPS,
    DEFAULT_MAX_LOGICAL, DEFAULT_MAX_MEMBERS, DEFAULT_MAX_NODES, DEFAULT_MAX_OBSTACLES,
    DEFAULT_MAX_POINTS, DEFAULT_MAX_STREAMS, MAX_CONFIGURABLE_AMBIENT, MAX_CONFIGURABLE_FIELDS,
    MAX_CONFIGURABLE_GROUPS, MAX_CONFIGURABLE_LOGICAL, MAX_CONFIGURABLE_MEMBERS,
    MAX_CONFIGURABLE_OBSTACLES, MAX_CONFIGURABLE_POINTS, MAX_CONFIGURABLE_STREAMS, MemberComponent,
    ObstacleComponent, read_entity_component_raw,
};
use crate::sim::CrowdsState;
use anyhow::{Context, Result, bail, ensure};
use engine::error::Args;
use engine::plugin::{
    AuthorCtx, AuthorPlugin, CommandDef, CommandRegistry, SchemaDef, SchemaRegistry,
};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::Arc;
use world::{Project, Run};

pub const CATALOG_JSON: &str = include_str!("catalog.json");

const DOC_LIMIT: usize = 16 * 1024 * 1024;
type CookResult<T> = std::result::Result<T, String>;
type Obj = Map<String, Value>;
type V64 = [f64; 3];

// ============================================================================
// AuthorPlugin Implementation
// ============================================================================

impl AuthorPlugin for CrowdsPlugin {
    fn id(&self) -> world::plugin::PluginId {
        "crowds"
    }

    fn register_commands(&self, reg: &mut CommandRegistry) -> Result<()> {
        register_cooker_commands(reg)?;
        register_project_commands(reg)?;
        reg.in_patch(&["crowds.configure", "crowds.clear"])
    }

    fn register_schemas(&self, reg: &mut SchemaRegistry) -> Result<()> {
        reg.register(SchemaDef {
            name: MemberComponent::COMPONENT_NAME,
            plugin: "crowds",
            summary: MemberComponent::COMPONENT_SUMMARY,
            schema: MemberComponent::component_schema(),
        })?;
        reg.register(SchemaDef {
            name: ObstacleComponent::COMPONENT_NAME,
            plugin: "crowds",
            summary: ObstacleComponent::COMPONENT_SUMMARY,
            schema: ObstacleComponent::component_schema(),
        })?;
        Ok(())
    }

    fn validate_project(&self, project: &Project, issues: &mut Vec<Value>) {
        for issue in CrowdsConfig::validate_project_issues(project) {
            issues.push(json!({
                "rule": issue.rule,
                "path": issue.path,
                "message": issue.message,
            }));
        }
    }

    fn patch_op(&self, op: &str, step: &Value, project: &mut Project) -> Option<Result<()>> {
        match op {
            "crowds.configure" | "crowds.clear" => {
                Some(apply_crowds_edit(project, op, step).map(|_| ()))
            }
            _ => None,
        }
    }
}

/// Register the 5 `crowds.*` cooker commands (`describe`, `create`, `edit`, `validate`, `plan`).
pub fn register_cooker_commands(reg: &mut CommandRegistry) -> Result<()> {
    reg.register(CommandDef {
        name: "crowds.describe",
        domain: "crowds",
        grant: "",
        effect: "read",
        signature: "command?",
        result: "format units:object limits:object presets:array commands:array member:object",
        summary: "List editable crowd profiles, units, capacities, member fields, and optionally inspect a command signature.",
        handler: Arc::new(|_ctx, args| cook_handle("describe", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "crowds.create",
        domain: "crowds",
        grant: "",
        effect: "read",
        signature: "preset? recipe?:object source?:object",
        result: "valid:boolean source:object documentSha256 groups:object budget:object",
        summary: "Create and validate an editable crowd recipe source from a preset or inline recipe.",
        handler: Arc::new(|_ctx, args| cook_handle("create", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "crowds.edit",
        domain: "crowds",
        grant: "",
        effect: "read",
        signature: "preset? recipe?:object source?:object changes:array expected?",
        result: "valid:boolean source:object documentSha256 groups:object budget:object",
        summary: "Apply 1-128 atomic JSON Pointer changes (add/replace/remove/test) to a crowd recipe and revalidate the full plan.",
        handler: Arc::new(|_ctx, args| cook_handle("edit", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "crowds.validate",
        domain: "crowds",
        grant: "",
        effect: "read",
        signature: "preset? recipe?:object source?:object",
        result: "valid:boolean errors:array groups?:object budget?:object",
        summary: "Validate a crowd recipe or preset against footprint overlaps, controller ownership, crossings, command ranges, and budgets.",
        handler: Arc::new(|_ctx, args| cook_handle("validate", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "crowds.plan",
        domain: "crowds",
        grant: "",
        effect: "read",
        signature: "preset? recipe?:object source?:object",
        result: "valid:boolean plan:object pluginConfig:object documentSha256",
        summary: "Compile a crowd recipe into actors, native PluginData bindings, slot previews, command schedules, junction geometry, and pluginConfig.",
        handler: Arc::new(|_ctx, args| cook_handle("plan", args).map_err(anyhow::Error::msg)),
    })?;
    Ok(())
}

/// Register the 4 project-level `crowds.*` authoring & inspection commands.
pub fn register_project_commands(reg: &mut CommandRegistry) -> Result<()> {
    reg.register(CommandDef {
        name: "crowds.configure",
        domain: "crowds",
        grant: "stage",
        effect: "edit",
        signature: "base level? value:object",
        result: "revision details:object",
        summary: "Set game.pluginConfigs.crowds with groups, streams, audience, avoidance, flowField, lod, and budgets.",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            ctx.edit("crowds.configure", args, |proj| {
                apply_crowds_edit(proj, "crowds.configure", args)
            })
        }),
    })?;
    reg.register(CommandDef {
        name: "crowds.clear",
        domain: "crowds",
        grant: "stage",
        effect: "edit",
        signature: "base level?",
        result: "revision details:object",
        summary: "Clear game.pluginConfigs.crowds so the scene remains dormant when no crowds entity components are present.",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            ctx.edit("crowds.clear", args, |proj| {
                apply_crowds_edit(proj, "crowds.clear", args)
            })
        }),
    })?;
    reg.register(CommandDef {
        name: "crowds.inspect",
        domain: "crowds",
        grant: "read",
        effect: "read",
        signature: "revision? level?",
        result: "revision configured:boolean active:boolean limits:object",
        summary: "Inspect authored game.pluginConfigs.crowds, entity crowds.Member/crowds.Obstacle bindings, and capacity limits.",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            let (rev, proj) = ctx.read_project(args.opt("revision"))?;
            let scoped = engine::levels::scope(&proj, args)?;
            inspect_authored(&scoped, &rev)
        }),
    })?;
    reg.register(CommandDef {
        name: "crowds.query",
        domain: "crowds",
        grant: "execute",
        effect: "read",
        signature: "run group?:integer stream?:integer",
        result: "tick:integer active:boolean members:integer logical:integer ambient:integer",
        summary: "Inspect committed live crowds simulation state (group metrics, stream population, crossing, planner) on a run.",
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

pub fn apply_crowds_edit(project: &mut Project, op: &str, args: &Value) -> Result<Value> {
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
        "crowds.configure" => {
            let raw = args
                .get("value")
                .context("crowds.configure requires value: object")?;
            let cfg = CrowdsConfig::from_value(raw).map_err(anyhow::Error::msg)?;
            let serialized = serde_json::to_value(&cfg)?;
            project
                .game
                .plugin_configs
                .insert("crowds".to_string(), serialized);
            Ok(json!({
                "op": op,
                "level": args["level"],
                "active": cfg.active,
                "groups": cfg.groups.len(),
                "streams": cfg.streams.len(),
                "audience": cfg.audience.as_ref().map_or(0, |a| a.count),
                "maxMembers": cfg.budgets.max_members,
            }))
        }
        "crowds.clear" => {
            let removed = project.game.plugin_configs.remove("crowds").is_some();
            ensure!(removed, "no configured crowds plugin to clear");
            Ok(json!({
                "op": op,
                "level": args["level"],
                "cleared": true,
            }))
        }
        _ => bail!("unknown crowds edit {op}"),
    }
}

pub fn inspect_authored(project: &Project, rev: &str) -> Result<Value> {
    let cfg = CrowdsConfig::from_project(project).map_err(anyhow::Error::msg)?;
    let active = CrowdsConfig::is_project_active(project);
    let mut member_entities = Vec::new();
    let mut obstacle_entities = Vec::new();
    for entity in &project.scene.entities {
        if read_entity_component_raw(entity, "Member").is_some() {
            member_entities.push(entity.id.clone());
        }
        if read_entity_component_raw(entity, "Obstacle").is_some() {
            obstacle_entities.push(entity.id.clone());
        }
    }
    Ok(json!({
        "revision": rev,
        "configured": cfg.is_some(),
        "active": active,
        "config": cfg,
        "members": member_entities,
        "obstacles": obstacle_entities,
        "limits": {
            "members": DEFAULT_MAX_MEMBERS,
            "groups": DEFAULT_MAX_GROUPS,
            "points": DEFAULT_MAX_POINTS,
            "fields": DEFAULT_MAX_FIELDS,
            "nodes": DEFAULT_MAX_NODES,
            "edges": DEFAULT_MAX_EDGES,
            "logical": DEFAULT_MAX_LOGICAL,
            "ambient": DEFAULT_MAX_AMBIENT,
            "streams": DEFAULT_MAX_STREAMS,
            "obstacles": DEFAULT_MAX_OBSTACLES,
        },
        "clockHz": world::HZ,
    }))
}

pub fn query_live(run: &Run, args: &Value) -> Result<Value> {
    let tick = run.state.tick;
    let Some(state) = run
        .plugin_state("crowds")
        .and_then(|s| s.as_any().downcast_ref::<CrowdsState>())
    else {
        return Ok(json!({
            "tick": tick,
            "active": false,
            "members": 0,
            "logical": 0,
            "ambient": 0,
        }));
    };
    let group_id = args
        .get("group")
        .and_then(Value::as_u64)
        .map(|v| v as usize);
    let stream_id = args
        .get("stream")
        .and_then(Value::as_u64)
        .map(|v| v as usize);
    let group_report = group_id.map(|g| inspect::group(state, g));
    let stream_report = stream_id.map(|s| state.district.query_population(s, tick));
    let crossing_report = stream_id.map(|s| state.district.query_crossing(s, tick));
    Ok(json!({
        "tick": tick,
        "active": state.config.active,
        "members": state.ids.len(),
        "figures": state.figure_count(),
        "logical": state.district.n,
        "ambient": state.district.ambient,
        "events": state.sequence,
        "group": group_report,
        "population": stream_report,
        "crossing": crossing_report,
        "surface": state.planner.query_surface_info(),
    }))
}

// ============================================================================
// Native Crowds Cooker (Ported 1:1 from plugins/crowds/cook/)
// ============================================================================

fn catalog() -> Value {
    serde_json::from_str(CATALOG_JSON).expect("embedded crowds catalog.json")
}

fn limits() -> Value {
    json!({
        "members": MAX_CONFIGURABLE_MEMBERS,
        "groups": MAX_CONFIGURABLE_GROUPS,
        "fields": MAX_CONFIGURABLE_FIELDS,
        "points": MAX_CONFIGURABLE_POINTS,
        "obstacles": MAX_CONFIGURABLE_OBSTACLES,
        "perTick": MAX_CONFIGURABLE_MEMBERS,
        "logical": MAX_CONFIGURABLE_LOGICAL,
        "ambient": MAX_CONFIGURABLE_AMBIENT,
        "streams": MAX_CONFIGURABLE_STREAMS
    })
}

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
        _ => {}
    }
}

pub fn document_digest(v: &Value) -> String {
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(v).unwrap_or_default())
    )
}

fn object<'a>(v: &'a Value, p: &str) -> CookResult<&'a Obj> {
    v.as_object().ok_or_else(|| format!("{p} needs an object"))
}

fn fields(v: &Value, p: &str, names: &[&str]) -> CookResult<()> {
    for key in object(v, p)?.keys() {
        if !names.contains(&key.as_str()) {
            return Err(format!("{p}/{key} is not a supported field"));
        }
    }
    Ok(())
}

fn number(v: &Value, p: &str, a: f64, b: f64) -> CookResult<f64> {
    v.as_f64()
        .filter(|x| x.is_finite() && *x >= a && *x <= b)
        .ok_or_else(|| format!("{p} needs a number in [{a}, {b}]"))
}

fn integer(v: &Value, p: &str, a: u32, b: u32) -> CookResult<u32> {
    let n = number(v, p, a as f64, b as f64)?;
    if n.fract() != 0.0 {
        return Err(format!("{p} needs an integer"));
    }
    Ok(n as u32)
}

fn vector<const N: usize>(v: &Value, p: &str, a: f64, b: f64) -> CookResult<[f64; N]> {
    let xs = v
        .as_array()
        .filter(|x| x.len() == N)
        .ok_or_else(|| format!("{p} needs {N} coordinates"))?;
    let mut out = [0.0; N];
    for (i, x) in xs.iter().enumerate() {
        out[i] = number(x, &format!("{p}/{i}"), a, b)?;
    }
    Ok(out)
}

fn text<'a>(value: &'a Value, path: &str) -> CookResult<&'a str> {
    value
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 256)
        .ok_or_else(|| format!("{path} needs a nonempty string up to 256 bytes"))
}

fn nonzero(x: V64) -> bool {
    x.iter().map(|v| v * v).sum::<f64>() > 1e-12
}

fn delta(a: V64, b: V64) -> V64 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn vec3(v: &Value, p: &str) -> CookResult<V64> {
    vector(v, p, -100_000.0, 100_000.0)
}

fn flag(v: &Value, p: &str) -> CookResult<bool> {
    v.as_bool().ok_or_else(|| format!("{p} needs a boolean"))
}

fn array<'a>(v: &'a Value, k: &str, max: usize) -> CookResult<&'a [Value]> {
    match v.get(k) {
        None => Ok(&[]),
        Some(value) => value
            .as_array()
            .filter(|a| a.len() <= max)
            .map(Vec::as_slice)
            .ok_or_else(|| format!("{k} needs an array with at most {max} entries")),
    }
}

fn cook_id<'a>(v: &'a Value, p: &str) -> CookResult<&'a str> {
    let t = text(v, p)?;
    if t.len() > 64
        || matches!(
            t,
            "__proto__"
                | "prototype"
                | "constructor"
                | "valueOf"
                | "toString"
                | "hasOwnProperty"
                | "isPrototypeOf"
                | "propertyIsEnumerable"
                | "toLocaleString"
        )
        || t.chars().any(|c| c.is_control())
    {
        Err(format!("{p} needs an unambiguous name of up to 64 bytes"))
    } else {
        Ok(t)
    }
}

fn shape(v: &Value, depth: usize) -> CookResult<()> {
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

fn pointer_token(s: &str) -> CookResult<String> {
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

fn pointer_index(key: &str) -> CookResult<usize> {
    if key.is_empty()
        || !key.bytes().all(|c| c.is_ascii_digit())
        || (key.len() > 1 && key.starts_with('0'))
    {
        return Err(format!("Invalid array index {key}"));
    }
    key.parse::<usize>()
        .map_err(|_| "Index outside document".into())
}

fn apply_change(root: &mut Value, op: &Value) -> CookResult<()> {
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
        .collect::<CookResult<Vec<_>>>()?;
    if parts.len() > 32 {
        return Err("Path exceeds 32 levels".into());
    }
    let (last, parents) = parts.split_last().ok_or("Missing property")?;
    let mut at = root;
    let missing = || format!("{path} does not exist");
    for key in parents {
        at = match at {
            Value::Object(m) => m.get_mut(key),
            Value::Array(a) => a.get_mut(pointer_index(key)?),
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
                pointer_index(last)?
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

fn resolve_source(args: &Value, cat: &Value, method: &str) -> CookResult<Value> {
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
        return Err("Supply one of args.preset, args.recipe or args.source".into());
    }
    let mut doc = if has_source {
        args["source"].clone()
    } else if has_preset {
        let name = text(&args["preset"], "args/preset")?;
        cat["presets"]
            .get(name)
            .ok_or_else(|| format!("Unknown preset {name}"))?
            .clone()
    } else {
        args["recipe"].clone()
    };
    normalize_document(&mut doc);
    if method == "edit" {
        if let Some(exp) = args.get("expected") {
            let exp_str = text(exp, "args/expected")?;
            let actual = document_digest(&doc);
            if actual != exp_str {
                return Err(format!(
                    "expected documentSha256 {exp_str} does not match current {actual}"
                ));
            }
        }
        let steps = args["changes"]
            .as_array()
            .filter(|ops| !ops.is_empty() && ops.len() <= 4096)
            .ok_or("args/changes needs 1–4096 ordered edits")?;
        for (i, op) in steps.iter().enumerate() {
            let mut norm_op = op.clone();
            normalize_document(&mut norm_op);
            apply_change(&mut doc, &norm_op).map_err(|e| format!("changes/{i}: {e}"))?;
        }
        normalize_document(&mut doc);
    }
    shape(&doc, 0)?;
    object(&doc, "source")?;
    if serde_json::to_vec(&doc).map_err(|e| e.to_string())?.len() > DOC_LIMIT {
        return Err(format!("source exceeds {DOC_LIMIT} bytes"));
    }
    Ok(doc)
}

fn scalar(spec: &Value, x: &Value, path: &str) -> CookResult<()> {
    let lo = spec["min"].as_f64().unwrap_or(-(f32::MAX as f64));
    let hi = spec["max"].as_f64().unwrap_or(f32::MAX as f64);
    match spec["type"].as_str() {
        Some("u32") => {
            integer(
                x,
                path,
                lo.max(0.0) as u32,
                hi.min(u32::MAX as f64) as u32,
            )?;
        }
        Some("f32") => {
            number(x, path, lo, hi)?;
        }
        Some("bool") => {
            flag(x, path)?;
        }
        Some("entity") => {
            if !x.is_null() {
                cook_id(x, path)?;
            }
        }
        Some("vec2") => {
            vector::<2>(x, path, lo, hi)?;
        }
        Some("vec3") => {
            vector::<3>(x, path, lo, hi)?;
        }
        Some("vec4") => {
            vector::<4>(x, path, lo, hi)?;
        }
        _ => return Err(format!("{path} has no known guest type")),
    }
    Ok(())
}

fn typed(schema: &Value, args: &Value, p: &str, required: bool) -> CookResult<()> {
    let specs = object(schema, p)?;
    let flds = object(args, p)?;
    for (k, x) in flds {
        let path = format!("{p}/{k}");
        let spec = specs
            .get(k)
            .ok_or_else(|| format!("{path} is not declared by Crowds"))?;
        if let Some(n) = spec["count"].as_u64() {
            let a = x
                .as_array()
                .filter(|a| a.len() == n as usize)
                .ok_or_else(|| format!("{path} needs exactly {n} entries"))?;
            for (i, v) in a.iter().enumerate() {
                scalar(spec, v, &format!("{path}/{i}"))?;
            }
        } else {
            scalar(spec, x, &path)?;
        }
    }
    if required {
        for (k, s) in specs {
            if s.get("default").is_none() && s["type"] != "entity" && !flds.contains_key(k) {
                return Err(format!("{p}/{k} is required"));
            }
        }
    }
    Ok(())
}

#[derive(Default)]
struct Schedule {
    calls: BTreeMap<u32, usize>,
    fuel: BTreeMap<u32, u64>,
    commands: Vec<Value>,
    all: Vec<Value>,
    logical: u32,
    ambient: u32,
    streams: BTreeMap<u32, Value>,
}

impl Schedule {
    fn push(
        &mut self,
        c: &Value,
        tick: u32,
        method: &str,
        args: Value,
        path: &str,
        generated: bool,
    ) -> CookResult<()> {
        let schema = c["commands"]
            .get(method)
            .ok_or_else(|| format!("{path}/method needs a public command"))?;
        typed(schema, &args, &format!("{path}/args"), true)?;
        let val = |key: &str| args.get(key).unwrap_or(&schema[key]["default"]);
        let num = |k: &str| val(k).as_f64().unwrap_or(0.0);
        match method {
            "stream" => {
                let stream = num("stream") as u32;
                let count = num("count") as u32;
                if self.streams.contains_key(&stream) {
                    return Err(format!("{path}/args/stream repeats stream {stream}"));
                }
                if num("columns") > count as f64 {
                    return Err(format!("{path}/args/columns exceeds the stream population"));
                }
                if !nonzero(vec3(val("direction"), "direction")?) {
                    return Err(format!("{path}/args/direction must be nonzero"));
                }
                let gap = 2.0 * num("radius") + 0.04;
                if vector::<2>(val("spacing"), "spacing", 0.0, 80.0)?
                    .iter()
                    .any(|x| *x < gap)
                {
                    return Err(format!(
                        "{path}/args/spacing overlaps lane footprints. Minimum {gap} m"
                    ));
                }
                let speed = vector::<2>(val("speed"), "speed", 0.0, 12.0)?;
                if speed[0] > speed[1] {
                    return Err(format!("{path}/args/speed needs increasing limits"));
                }
                let next_logical = u64::from(self.logical) + u64::from(count);
                if next_logical > MAX_CONFIGURABLE_LOGICAL as u64 {
                    return Err(format!(
                        "Streams exceed {MAX_CONFIGURABLE_LOGICAL} logical members"
                    ));
                }
                self.logical = next_logical as u32;
                self.streams.insert(
                    stream,
                    json!({"count": count, "stride": num("stride") as u32}),
                );
            }
            "audience" => self.ambient = self.ambient.max(num("count") as u32),
            "configure" => {
                let b = vector::<2>(val("bounds"), "bounds", -100_000.0, 100_000.0)?;
                if b[0] > b[1] {
                    return Err(format!("{path}/args/bounds needs increasing limits"));
                }
            }
            _ => {}
        }
        let m = self.calls.entry(tick).or_default();
        *m += 1;
        let f = self.fuel.entry(tick).or_default();
        *f = f.saturating_add(c["fuel"][method].as_u64().ok_or("Missing method budget")?);
        let row = json!({"tick": tick, "method": method, "args": args});
        if generated {
            self.commands.push(row.clone());
        }
        self.all.push(row);
        Ok(())
    }

    fn extra(&mut self, c: &Value, d: &Value, label: &str) -> CookResult<()> {
        for (i, row) in array(d, label, MAX_CONFIGURABLE_MEMBERS)?.iter().enumerate() {
            let p = format!("{label}/{i}");
            fields(row, &p, &["tick", "method", "args"])?;
            self.push(
                c,
                integer(&row["tick"], &format!("{p}/tick"), 1, u32::MAX)?,
                text(&row["method"], &format!("{p}/method"))?,
                row["args"].clone(),
                &p,
                false,
            )?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Strip {
    id: u32,
    origin: V64,
    forward: V64,
    radius: f64,
    half: f64,
    travel: f64,
    last: f64,
    allowance: f64,
    stride: u32,
    first_id: u32,
    count: u32,
    barrier: Option<f64>,
    nearest_edit: Option<f64>,
    occupied: Option<[f64; 2]>,
}

fn determinant(u: V64, v: V64) -> f64 {
    u[0] * v[2] - u[2] * v[0]
}

fn row_field<'a>(c: &'a Value, row: &'a Value, key: &str) -> &'a Value {
    let method = row["method"].as_str().unwrap_or_default();
    row["args"]
        .get(key)
        .unwrap_or(&c["commands"][method][key]["default"])
}

fn check_crossing(
    a: Strip,
    b: Strip,
    clearance: f64,
    quantum: u32,
    lanes: &mut BTreeMap<u32, Strip>,
) -> CookResult<Value> {
    let desc = format!("Crossing {} and {}", a.id, b.id);
    if a.id == b.id || a.occupied.is_some() || b.occupied.is_some() {
        return Err(format!("{desc} needs two unassigned streams"));
    }
    let diff = delta(b.origin, a.origin);
    let sine = determinant(a.forward, b.forward);
    let cos = (a.forward[0] * b.forward[0] + a.forward[2] * b.forward[2]).abs();
    if a.stride != 1 || b.stride != 1 || diff[1].abs() > 0.02 || sine.abs() < 0.1 {
        return Err(format!(
            "{desc} needs stride 1, coplanar paths and a transverse angle"
        ));
    }
    let margin = a.radius + b.radius + clearance + 0.05;
    let mut strips = Vec::new();
    for (lane, other) in [(a, b), (b, a)] {
        let center = determinant(diff, other.forward) / sine;
        let half = (other.half + cos * lane.half + margin) / sine.abs();
        let entry = center - half;
        let exit = center + half;
        if entry <= 0.01 || exit >= lane.travel || exit + 0.02 >= lane.last + lane.allowance {
            return Err(format!(
                "{desc} lacks entry or exit clearance in stream {}",
                lane.id
            ));
        }
        if lane.barrier.is_some_and(|d| d >= entry)
            || lane.nearest_edit.is_some_and(|d| d <= exit + 0.02)
        {
            return Err(format!(
                "{desc} cannot drain stream {} at its current barrier or destination",
                lane.id
            ));
        }
        strips.push(json!({
            "stream": lane.id,
            "entry": entry,
            "exit": exit,
            "checkIndividualDestinations": exit + 0.02 >= lane.last
        }));
        lanes.insert(
            lane.id,
            Strip {
                occupied: Some([entry, exit]),
                ..lane
            },
        );
    }
    Ok(json!({"streams": [a.id, b.id], "strips": strips, "quantum": quantum}))
}

fn check_crossings(
    c: &Value,
    d: &Value,
    rows: &[Value],
    count: usize,
    budget: &mut Value,
) -> CookResult<()> {
    let mut lanes = BTreeMap::<u32, Strip>::new();
    let mut zones = Vec::new();
    let mut first_id = (count.max(DEFAULT_MAX_MEMBERS) + 1) as u32;
    let mut point = false;
    for row in rows {
        let method = row["method"].as_str().unwrap_or_default();
        let val = |key: &str| row_field(c, row, key);
        let num = |key: &str| val(key).as_f64().unwrap_or_default();
        let id = num("stream") as u32;
        let missing = || format!("{method} needs an existing stream {id}");
        match method {
            "stream" => {
                let dir = vec3(val("direction"), "stream direction")?;
                let len = dir[0].hypot(dir[2]);
                if len < 1e-7 {
                    return Err(format!("Stream {id} needs a horizontal direction"));
                }
                let step = vector::<2>(val("spacing"), "spacing", 0.0, 80.0)?;
                let n = num("count") as u32;
                let cols = num("columns") as u32;
                let radius = num("radius");
                let travel = num("distance");
                lanes.insert(
                    id,
                    Strip {
                        id,
                        origin: vec3(val("origin"), "origin")?,
                        forward: [dir[0] / len, 0.0, dir[2] / len],
                        radius,
                        half: 0.5 * ((cols - 1) as f64) * step[0],
                        travel,
                        last: travel - ((n - 1) / cols) as f64 * step[1],
                        allowance: (step[1] - 2.0 * radius - 0.04).max(0.0) * 0.62,
                        stride: num("stride") as u32,
                        first_id,
                        count: n,
                        barrier: None,
                        nearest_edit: None,
                        occupied: None,
                    },
                );
                first_id += n;
            }
            "junction" => {
                let other = num("other") as u32;
                let a = *lanes.get(&id.min(other)).ok_or_else(missing)?;
                let b = *lanes
                    .get(&id.max(other))
                    .ok_or_else(|| format!("Unknown junction arm {other}"))?;
                zones.push(check_crossing(
                    a,
                    b,
                    num("clearance"),
                    num("quantum") as u32,
                    &mut lanes,
                )?);
            }
            "admission" => {
                if lanes.get(&id).ok_or_else(missing)?.occupied.is_none() {
                    return Err(format!("Admission needs a junction on stream {id}"));
                }
            }
            "barrier" => {
                let lane = lanes.get_mut(&id).ok_or_else(missing)?;
                let at = num("distance");
                let closed = val("closed") == true;
                if at < lane.radius
                    || at > lane.travel
                    || (closed && lane.occupied.is_some_and(|zone| at >= zone[0]))
                {
                    return Err(format!("Barrier outside the approach to stream {id}"));
                }
                lane.barrier = closed.then_some(at);
            }
            "redirect" => {
                let lane = lanes.get_mut(&id).ok_or_else(missing)?;
                let target = num("id") as u32;
                let to = num("distance");
                if !(lane.first_id..lane.first_id + lane.count).contains(&target) {
                    return Err(format!("Traveller {target} is not in stream {id}"));
                }
                if lane.occupied.is_some_and(|zone| to <= zone[1] + 0.02) {
                    return Err(format!(
                        "Traveller {target} needs a destination beyond the junction"
                    ));
                }
                lane.nearest_edit = Some(lane.nearest_edit.unwrap_or(f64::INFINITY).min(to));
            }
            "interactionPoint" if num("point") == 1.0 => point = true,
            _ => (),
        }
    }
    if !zones.is_empty() {
        budget["junctions"] = Value::Array(zones);
    }
    if let Some(counter) = d.get("counter") {
        fields(counter, "counter", &["point", "dwell", "exit"])?;
        integer(&counter["point"], "counter/point", 1, 1)?;
        if d["scene"] != "junction" || !point {
            return Err("counter requires a junction project with point 1".into());
        }
        if integer(&counter["dwell"], "counter/dwell", 6, 36_000)? % 6 != 0 {
            return Err("counter/dwell must be a multiple of six ticks".into());
        }
        let goals = array(counter, "exit", MAX_CONFIGURABLE_MEMBERS)?;
        if goals.len() != count {
            return Err("counter/exit needs a destination per physical member".into());
        }
        for (i, p) in goals.iter().enumerate() {
            vec3(p, &format!("counter/exit/{i}"))?;
        }
    }
    Ok(())
}

type Foot = (V64, f64);

fn foot_gap((a, ra): Foot, (b, rb): Foot) -> f64 {
    let d = delta(a, b);
    (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() - ra - rb
}

fn check_camera(c: &Value, p: &str) -> CookResult<()> {
    let eye = vec3(&c["eye"], &format!("{p}/eye"))?;
    let target = vec3(&c["target"], &format!("{p}/target"))?;
    if !nonzero(delta(eye, target)) {
        return Err(format!("{p} needs distinct eye and target"));
    }
    if let Some(f) = c.get("fov") {
        number(f, &format!("{p}/fov"), 1.0, 179.0)?;
    }
    Ok(())
}

fn scalar_value(
    doc: &Value,
    k: &str,
    fallback: f64,
    min: f64,
    max: f64,
    path: &str,
) -> CookResult<f64> {
    if let Some(x) = doc.get(k) {
        number(x, &format!("{path}/{k}"), min, max)
    } else {
        Ok(fallback)
    }
}

fn local_pos(origin: V64, forward: [f64; 2], offset: V64) -> V64 {
    let [x, y, z] = offset;
    let [a, b] = forward;
    [
        origin[0] + b * x + a * z,
        origin[1] + y,
        origin[2] - a * x + b * z,
    ]
}

fn group_arg(group: u32, v: &Value, p: &str) -> CookResult<Value> {
    let mut obj = object(v, p)?.clone();
    if obj.contains_key("group") {
        return Err(format!("{p}/group is assigned from group order"));
    }
    obj.insert("group".into(), json!(group));
    Ok(Value::Object(obj))
}

fn build_plan(c: &Value, d: &Value) -> CookResult<Value> {
    fields(
        d,
        "source",
        &[
            "scene",
            "title",
            "description",
            "ticks",
            "seed",
            "captures",
            "view",
            "angles",
            "terrain",
            "groups",
            "prepare",
            "events",
            "logical",
            "ambient",
            "counter",
        ],
    )?;
    if let Some(q) = d.get("view") {
        check_camera(q, "view")?;
    }
    for (i, q) in array(d, "angles", 128)?.iter().enumerate() {
        check_camera(q, &format!("angles/{i}"))?;
    }
    if let Some(v) = d.get("ticks") {
        integer(v, "ticks", 1, u32::MAX)?;
    }
    if let Some(v) = d.get("seed") {
        integer(v, "seed", 0, u32::MAX)?;
    }
    if let Some(v) = d.get("title") {
        text(v, "title")?;
    }
    if let Some(v) = d.get("scene") {
        cook_id(v, "scene")?;
    }
    for x in array(d, "captures", 1024)? {
        integer(x, "captures", 0, u32::MAX)?;
    }
    let mut schedule = Schedule::default();
    schedule.extra(c, d, "prepare")?;

    let mut groups = Obj::new();
    let mut names = Obj::new();
    let mut bindings = Obj::new();
    let mut actors = Vec::new();
    let mut slots = Vec::new();
    let mut spawn: Vec<Foot> = Vec::new();
    let mut low = [f64::INFINITY; 3];
    let mut high = [f64::NEG_INFINITY; 3];
    let mut distance = f64::INFINITY;
    let mut links = BTreeMap::new();
    let mut controllers = 0usize;
    let mut custom = 0usize;
    let mut group_configs = Vec::new();

    let definitions = array(d, "groups", MAX_CONFIGURABLE_GROUPS)?;
    for (n, p) in definitions.iter().enumerate() {
        let group = (n + 1) as u32;
        let path = format!("groups/{n}");
        fields(
            p,
            &path,
            &[
                "name",
                "count",
                "members",
                "formation",
                "from",
                "to",
                "start",
                "field",
                "profile",
                "gate",
                "offsets",
                "steering",
                "radius",
                "halfHeight",
                "controller",
                "mass",
            ],
        )?;
        let name = cook_id(&p["name"], &format!("{path}/name"))?;
        if groups.insert(name.into(), json!(group)).is_some() {
            return Err(format!("{path}/name repeats group {name}"));
        }
        let members = array(p, "members", MAX_CONFIGURABLE_MEMBERS)?;
        let count = if let Some(v) = p.get("count") {
            integer(v, &format!("{path}/count"), 0, MAX_CONFIGURABLE_MEMBERS as u32)? as usize
        } else {
            members.len()
        };
        if members.len() > count {
            return Err(format!("{path}/members has more entries than count"));
        }
        if actors.len() + count > MAX_CONFIGURABLE_MEMBERS {
            return Err(format!(
                "{path}/count exceeds {MAX_CONFIGURABLE_MEMBERS} members across groups"
            ));
        }
        let controller = match p.get("controller") {
            None | Some(Value::Bool(false)) => false,
            Some(Value::Bool(true)) => true,
            Some(x) if x == "project" => true,
            _ => return Err(format!("{path}/controller needs a boolean or project")),
        };
        if controller {
            controllers += count;
        }
        let mass = scalar_value(p, "mass", 70.0, 0.001, 1e6, &path)?;
        let radius = scalar_value(p, "radius", 0.27, 0.01, 100.0, &path)?;
        let half = scalar_value(p, "halfHeight", 0.0, 0.0, 100.0, &path)?;
        let formation = &p["formation"];
        let columns = if let Some(v) = formation.get("columns") {
            integer(
                v,
                &format!("{path}/formation/columns"),
                1,
                MAX_CONFIGURABLE_MEMBERS as u32,
            )? as usize
        } else {
            1
        };
        let [dx, dz] = if let Some(v) = formation.get("spacing") {
            vector(v, &format!("{path}/formation/spacing"), 0.001, 100_000.0)?
        } else {
            [1.2, 1.5]
        };
        let [fx, fz] = if let Some(v) = formation.get("facing") {
            vector(v, &format!("{path}/formation/facing"), -100_000.0, 100_000.0)?
        } else {
            [0.0, 1.0]
        };
        let norm = (fx * fx + fz * fz).sqrt();
        if norm < 1e-4 {
            return Err(format!("{path}/formation/facing needs a nonzero direction"));
        }
        let forward = [fx / norm, fz / norm];
        let profile = p
            .get("profile")
            .map(|v| group_arg(group, v, &format!("{path}/profile")))
            .transpose()?
            .unwrap_or_else(|| json!({"group": group}));
        group_configs.push(profile.clone());
        schedule.push(c, 1, "configure", profile, &format!("{path}/profile"), true)?;
        if let Some(v) = p.get("gate") {
            schedule.push(
                c,
                1,
                "gate",
                group_arg(group, v, &path)?,
                &format!("{path}/gate"),
                true,
            )?;
        }
        let offsets = array(p, "offsets", MAX_CONFIGURABLE_MEMBERS)?;
        custom += offsets.len();
        if custom > MAX_CONFIGURABLE_MEMBERS {
            return Err(format!(
                "{path}/offsets exceeds the shared {MAX_CONFIGURABLE_MEMBERS}-slot table"
            ));
        }
        if !offsets.is_empty() && offsets.len() < count {
            return Err(format!("{path}/offsets leaves unassigned slots"));
        }
        for (i, batch) in offsets.chunks(16).enumerate() {
            let mut rows = batch.to_vec();
            rows.resize(16, json!([0, 0, 0]));
            schedule.push(
                c,
                1,
                "offsets",
                json!({"group": group, "first": 1 + i * 16, "count": batch.len(), "points": rows}),
                &format!("{path}/offsets"),
                true,
            )?;
        }
        for k in ["formation", "steering"] {
            if let Some(v) = p.get(k) {
                schedule.push(
                    c,
                    1,
                    k,
                    group_arg(group, v, &path)?,
                    &format!("{path}/{k}"),
                    true,
                )?;
            }
        }
        let goal = p
            .get("to")
            .map(|v| vec3(v, &format!("{path}/to")))
            .transpose()?;
        let origin = p
            .get("from")
            .map(|v| vec3(v, &format!("{path}/from")))
            .transpose()?;
        let start = if let Some(x) = p.get("start") {
            integer(x, &format!("{path}/start"), 1, u32::MAX)?
        } else {
            1
        };
        let field = if let Some(x) = p.get("field") {
            integer(x, &format!("{path}/field"), 0, MAX_CONFIGURABLE_FIELDS as u32)?
        } else {
            0
        };
        if let Some(to) = goal {
            schedule.push(
                c,
                start,
                "move",
                json!({"group": group, "destination": to, "field": field}),
                &path,
                true,
            )?;
        }
        let mut targets = Vec::new();
        for k in 0..count {
            let member_path = format!("{path}/members/{k}");
            let blank = json!({});
            let a = members.get(k).unwrap_or(&blank);
            fields(
                a,
                &member_path,
                &[
                    "at",
                    "to",
                    "name",
                    "radius",
                    "halfHeight",
                    "existing",
                    "binding",
                ],
            )?;
            let serial = actors.len() + 1;
            let label = if let Some(v) = a.get("name") {
                cook_id(v, &format!("{member_path}/name"))?.to_owned()
            } else {
                format!("walker{serial:03}")
            };
            if names.insert(label.clone(), json!(serial)).is_some() {
                return Err(format!("{member_path}/name duplicates {label}"));
            }
            let offset = [
                (k % columns) as f64 * dx - (columns - 1) as f64 * dx / 2.0,
                0.0,
                -((k / columns) as f64) * dz,
            ];
            let at = if let Some(v) = a.get("at") {
                vec3(v, &format!("{member_path}/at"))?
            } else {
                local_pos(
                    origin.ok_or_else(|| format!("{path}/from required when members omit at"))?,
                    forward,
                    offset,
                )
            };
            let r = scalar_value(a, "radius", radius, 0.01, 100.0, &member_path)?;
            let h = scalar_value(a, "halfHeight", half, 0.0, 100.0, &member_path)?;
            let existing = a
                .get("existing")
                .map(|v| flag(v, &format!("{member_path}/existing")))
                .transpose()?
                .unwrap_or(false);
            let mut binding = json!({"owner": if p["controller"] == "project" { 1 } else { 0 }});
            if let Some(spec) = a.get("binding") {
                fields(
                    spec,
                    &format!("{member_path}/binding"),
                    &[
                        "priority",
                        "generation",
                        "role",
                        "tags",
                        "owner",
                        "monitor",
                        "partner",
                        "footprint",
                    ],
                )?;
                typed(&c["member"], spec, &format!("{member_path}/binding"), false)?;
                for (key, x) in object(spec, &member_path)? {
                    binding[key] = x.clone();
                }
            }
            if binding["owner"] == 2 && !existing {
                return Err(format!(
                    "{member_path} needs an existing actor for passive monitoring"
                ));
            }
            if binding["owner"] == 1 && !controller {
                return Err(format!("{member_path} requires a project controller"));
            }
            if let Some(other) = binding.get("partner") {
                let other = integer(other, "partner", 0, MAX_CONFIGURABLE_MEMBERS as u32)? as usize;
                if other != 0 {
                    links.insert(serial, other);
                }
            }
            binding["id"] = json!(serial);
            binding["group"] = json!(group);
            binding["slot"] = json!(k + 1);
            let shape = if h > 0.0 {
                json!({"type": "capsule", "radius": r, "halfHeight": h})
            } else {
                json!({"type": "sphere", "radius": r})
            };
            let body = json!({
                "kind": if controller { "kinematic" } else { "dynamic" },
                "shape": shape,
                "gravityScale": 0,
                "friction": 0,
                "mass": mass,
                "terrain": controller
            });
            if existing {
                bindings.insert(label.clone(), json!({"crowds.Member": binding}));
            }
            for (j, f) in spawn.iter().enumerate() {
                let g = foot_gap((at, r), *f);
                distance = distance.min(g);
                if g < -0.0001 {
                    return Err(format!("{member_path}/at overlaps member {}", j + 1));
                }
            }
            spawn.push((at, r));
            for i in 0..3 {
                let size = r + if i == 1 { h } else { 0.0 };
                low[i] = low[i].min(at[i] - size);
                high[i] = high[i].max(at[i] + size);
            }
            actors.push(json!({
                "label": label,
                "id": serial,
                "at": at,
                "radius": r,
                "components": {
                    "Body": body,
                    "PluginData": { "crowds.Member": binding }
                },
                "existing": existing
            }));
            if let Some(to) = a.get("to") {
                schedule.push(
                    c,
                    2,
                    "goal",
                    json!({"id": serial, "destination": to}),
                    &member_path,
                    true,
                )?;
            }
            if let Some(target) = goal {
                let target_offset = if offsets.is_empty() {
                    offset
                } else {
                    vec3(&offsets[k], &format!("{path}/offsets/{k}"))?
                };
                let point = local_pos(target, forward, target_offset);
                if !offsets.is_empty()
                    && targets
                        .iter()
                        .any(|v| foot_gap((point, r), *v) < -0.0001)
                {
                    return Err(format!("{path}/offsets/{k} overlaps another destination"));
                }
                targets.push((point, r));
                slots.push(json!({"group": group, "slot": k + 1, "point": point, "radius": r}));
            }
        }
    }
    for (serial, peer) in &links {
        if *serial == *peer || links.get(peer) != Some(serial) {
            return Err(format!(
                "Member {serial} needs a distinct, reciprocal partner"
            ));
        }
    }
    schedule.extra(c, d, "events")?;
    for (k, v) in [("logical", schedule.logical), ("ambient", schedule.ambient)] {
        if let Some(x) = d.get(k) {
            if integer(x, k, 0, MAX_CONFIGURABLE_AMBIENT as u32)? != v {
                return Err(format!("{k} must agree with scheduled count {v}"));
            }
        }
    }
    schedule
        .all
        .sort_by_key(|r| r["tick"].as_u64().unwrap_or(0));
    let n = actors.len();
    let mut budget = json!({
        "controllers": controllers,
        "groups": definitions.len(),
        "records": n,
        "commands": schedule.all.len(),
        "tickCalls": schedule.calls,
        "logical": schedule.logical,
        "ambient": schedule.ambient,
        "streams": schedule.streams,
        "samples": n * 30,
        "neighbours": n * 8
    });
    check_crossings(c, d, &schedule.all, n, &mut budget)?;
    let preview = json!({
        "accepted": true,
        "groups": groups,
        "names": names,
        "limits": limits(),
        "issues": [],
        "slots": slots,
        "budget": budget
    });
    let bounds = if n > 0 {
        json!({"min": low, "max": high})
    } else {
        Value::Null
    };
    let seed = d.get("seed").and_then(Value::as_u64).unwrap_or(0) as u32;
    let plugin_config = json!({
        "active": true,
        "seed": seed,
        "groups": group_configs,
    });
    Ok(json!({
        "actors": actors,
        "commands": schedule.commands,
        "bindings": bindings,
        "preview": preview,
        "schedule": schedule.all,
        "reservedByTick": schedule.fuel,
        "peakMethodFuel": schedule.fuel.values().max().copied().unwrap_or(0),
        "spawnBounds": bounds,
        "nearestSurfaceGapM": if distance.is_finite() { Some(distance) } else { None },
        "pluginConfig": plugin_config,
    }))
}

fn describe(c: &Value, args: &Value) -> CookResult<Value> {
    fields(args, "args", &["command"])?;
    let mut report = json!({
        "format": "crowdPlan",
        "units": {
            "distance": "m",
            "position": "XYZ, +Y up",
            "speed": "m/s",
            "time": "60 Hz ticks"
        },
        "limits": limits(),
        "methodFuelPerTick": 16_000_000,
        "member": c["member"],
        "presets": object(&c["presets"], "presets")?.keys().collect::<Vec<_>>(),
        "commands": object(&c["commands"], "commands")?.keys().collect::<Vec<_>>(),
        "usage": "Use crowds.create or crowds.edit to obtain source. Review with crowds.plan. Apply pluginConfig via crowds.configure."
    });
    if let Some(v) = args.get("command") {
        let method = text(v, "command")?;
        let params = c["commands"].get(method).ok_or("Unknown command")?;
        report["selected"] = json!({
            "method": method,
            "params": params,
            "fuel": c["fuel"][method]
        });
    }
    Ok(report)
}

/// Pure native entry point for all 5 crowds cooker methods (`describe`, `create`, `edit`, `validate`, `plan`).
pub fn cook_handle(method: &str, args: &Value) -> CookResult<Value> {
    let c = catalog();
    if method == "describe" {
        return describe(&c, args);
    }
    if !matches!(method, "create" | "edit" | "plan" | "validate") {
        return Err(format!("Unknown Crowds tool {method}"));
    }
    let doc = resolve_source(args, &c, method)?;
    let sha = document_digest(&doc);
    match build_plan(&c, &doc) {
        Err(e) if method == "validate" => Ok(json!({
            "valid": false,
            "errors": [e],
            "documentSha256": sha,
        })),
        Err(e) => Err(e),
        Ok(plan) => {
            let mut summary = json!({
                "valid": true,
                "errors": [],
                "groups": plan["preview"]["groups"],
                "budget": plan["preview"]["budget"],
                "peakMethodFuel": plan["peakMethodFuel"],
                "spawnBounds": plan["spawnBounds"],
                "nearestSurfaceGapM": plan["nearestSurfaceGapM"],
                "documentSha256": sha,
                "scope": "Authored spawn footprints and initial schedule. Live collision tests and subsequent dynamic commands remain project checks."
            });
            match method {
                "create" | "edit" => {
                    summary["source"] = doc;
                }
                "plan" => {
                    summary["pluginConfig"] = plan["pluginConfig"].clone();
                    summary["plan"] = plan;
                }
                _ => {}
            }
            Ok(summary)
        }
    }
}
