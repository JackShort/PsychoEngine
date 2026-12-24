//! Unified authoring and cooker plugin (`DestructionPlugin: AuthorPlugin`).
//!
//! Exposes ALL 12 native assembly/solid cooker commands (`destruction.describe`,
//! `destruction.material`, `destruction.create`, `destruction.edit`,
//! `destruction.fracture`, `destruction.connections`, `destruction.inspect`,
//! `destruction.validate`, `destruction.prepare`, `destruction.inspectSolid`,
//! `destruction.compileSolid`, `destruction.compile`), plus 4 project-level
//! authoring & live query commands (`destruction.configure`, `destruction.clear`,
//! `destruction.status`, `destruction.query`), all 9 component schemas,
//! project validation, and `scene.patch` operations.

use crate::cook;
use crate::schema::{
    BreakableComponent, COMPONENT_NAMES, CollectionComponent, ContactTailComponent, DebrisComponent, DestructionConfig,
    DispatchComponent, FragmentPolicyComponent, HistoryComponent, LinksComponent, NodeComponent,
    ScheduledComponent, read_entity_component_raw,
};
use crate::sets::Size;
use crate::sim::DestructionState;
use crate::{
    B, DEBRIS_PALETTE, DestructionPlugin, H, MAX_BONDS, MAX_DEBRIS_CHIPS, MAX_DEBRIS_PACKETS,
    MAX_DEBRIS_PALETTE, MAX_PARTS, MAX_POOL, MAX_SCHEDULED_FIELDS, N, P, S, T,
};
use anyhow::{Context, Result, bail, ensure};
use engine::error::Args;
use engine::plugin::{
    AuthorCtx, AuthorPlugin, CommandDef, CommandRegistry, SchemaDef, SchemaRegistry,
};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;
use world::{Project, Run};

/// Embedded built-in material response table (`glass`, `wood`, `stone`, `brick`,
/// `concrete`, `metal`, `ceramic`, `ice`, `crystal`).
pub const MATERIALS_JSON: &str = include_str!("../author/materials.json");

/// Embedded cooker tool metadata catalog.
pub const COOK_TOOLS_JSON: &str = include_str!("cook/tools.json");

// ============================================================================
// AuthorPlugin Implementation
// ============================================================================

impl AuthorPlugin for DestructionPlugin {
    fn id(&self) -> world::plugin::PluginId {
        "destruction"
    }

    fn register_commands(&self, reg: &mut CommandRegistry) -> Result<()> {
        register_cooker_commands(reg)?;
        register_project_commands(reg)?;
        reg.in_patch(&["destruction.configure", "destruction.clear"])
    }

    fn register_schemas(&self, reg: &mut SchemaRegistry) -> Result<()> {
        reg.register(SchemaDef {
            name: CollectionComponent::COMPONENT_NAME,
            plugin: "destruction",
            summary: CollectionComponent::COMPONENT_SUMMARY,
            schema: CollectionComponent::component_schema(),
        })?;
        reg.register(SchemaDef {
            name: LinksComponent::COMPONENT_NAME,
            plugin: "destruction",
            summary: LinksComponent::COMPONENT_SUMMARY,
            schema: LinksComponent::component_schema(),
        })?;
        reg.register(SchemaDef {
            name: DispatchComponent::COMPONENT_NAME,
            plugin: "destruction",
            summary: DispatchComponent::COMPONENT_SUMMARY,
            schema: DispatchComponent::component_schema(),
        })?;
        reg.register(SchemaDef {
            name: ScheduledComponent::COMPONENT_NAME,
            plugin: "destruction",
            summary: ScheduledComponent::COMPONENT_SUMMARY,
            schema: ScheduledComponent::component_schema(),
        })?;
        reg.register(SchemaDef {
            name: HistoryComponent::COMPONENT_NAME,
            plugin: "destruction",
            summary: HistoryComponent::COMPONENT_SUMMARY,
            schema: HistoryComponent::component_schema(),
        })?;
        reg.register(SchemaDef {
            name: ContactTailComponent::COMPONENT_NAME,
            plugin: "destruction",
            summary: ContactTailComponent::COMPONENT_SUMMARY,
            schema: ContactTailComponent::component_schema(),
        })?;
        reg.register(SchemaDef {
            name: NodeComponent::COMPONENT_NAME,
            plugin: "destruction",
            summary: NodeComponent::COMPONENT_SUMMARY,
            schema: NodeComponent::component_schema(),
        })?;
        reg.register(SchemaDef {
            name: FragmentPolicyComponent::COMPONENT_NAME,
            plugin: "destruction",
            summary: FragmentPolicyComponent::COMPONENT_SUMMARY,
            schema: FragmentPolicyComponent::component_schema(),
        })?;
        reg.register(SchemaDef {
            name: BreakableComponent::COMPONENT_NAME,
            plugin: "destruction",
            summary: BreakableComponent::COMPONENT_SUMMARY,
            schema: BreakableComponent::component_schema(),
        })?;
        reg.register(SchemaDef {
            name: DebrisComponent::COMPONENT_NAME,
            plugin: "destruction",
            summary: DebrisComponent::COMPONENT_SUMMARY,
            schema: DebrisComponent::component_schema(),
        })?;
        Ok(())
    }

    fn validate_project(&self, project: &Project, issues: &mut Vec<Value>) {
        for issue in DestructionConfig::validate_project_issues(project) {
            issues.push(json!({
                "rule": issue.rule,
                "path": issue.path,
                "message": issue.message,
            }));
        }
    }

    fn patch_op(&self, op: &str, step: &Value, project: &mut Project) -> Option<Result<()>> {
        match op {
            "destruction.configure" | "destruction.clear" => {
                Some(apply_destruction_edit(project, op, step).map(|_| ()))
            }
            _ => None,
        }
    }
}

/// Execute any of the 12 native destruction cooker methods cleanly via JSON arguments.
pub fn cook_handle(method: &str, args: &Value) -> std::result::Result<Value, String> {
    // Strip optional session/request envelope keys injected by service transport.
    let clean = match args {
        Value::Object(map) => {
            let mut filtered = Map::new();
            for (k, v) in map {
                if !matches!(k.as_str(), "requestKey" | "session") {
                    filtered.insert(k.clone(), v.clone());
                }
            }
            Value::Object(filtered)
        }
        other => other.clone(),
    };
    let (report, products) = cook::handle(method, &clean, &cook::Files::new())?;
    let mut prod_map = BTreeMap::new();
    for p in products {
        let parsed: Value = serde_json::from_slice(&p.data)
            .map_err(|e| format!("failed to parse cooker product {}: {e}", p.id))?;
        prod_map.insert(p.id, parsed);
    }

    if method == "describe" || method == "material" {
        return Ok(report);
    }

    let mut out = match report {
        Value::Object(m) => m,
        other => {
            let mut m = Map::new();
            m.insert("report".into(), other);
            m
        }
    };
    for key in [
        "source", "binding", "probe", "recipe", "proxies", "geometry", "surfaces",
    ] {
        if let Some(val) = prod_map.get(key)
            && !out.contains_key(key)
        {
            out.insert(key.to_owned(), val.clone());
        }
    }
    out.insert("products".into(), serde_json::to_value(prod_map).unwrap());
    Ok(Value::Object(out))
}

/// Register all 12 `destruction.*` cooker commands (`describe`, `material`, `create`,
/// `edit`, `fracture`, `connections`, `inspect`, `validate`, `prepare`, `inspectSolid`,
/// `compileSolid`, `compile`).
pub fn register_cooker_commands(reg: &mut CommandRegistry) -> Result<()> {
    reg.register(CommandDef {
        name: "destruction.describe",
        domain: "destruction",
        grant: "",
        effect: "read",
        signature: "",
        result: "version:integer methods:object presets:array materials:object limits:object",
        summary: "Describe the destruction assembly schema, editable motion and material fields, supported shapes and physical limits.",
        handler: Arc::new(|_ctx, args| cook_handle("describe", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "destruction.material",
        domain: "destruction",
        grant: "",
        effect: "read",
        signature: "name properties?:object",
        result: "preset values:object origin:object",
        summary: "Inspect one of nine physical material profiles with optional response overrides and provenance.",
        handler: Arc::new(|_ctx, args| cook_handle("material", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "destruction.create",
        domain: "destruction",
        grant: "",
        effect: "read",
        signature: "preset? source?:object expected?",
        result: "ok:boolean id revision:integer hash source:object products:object",
        summary: "Create an editable box assembly from a preset (lintel, wall, rail, free) or source document.",
        handler: Arc::new(|_ctx, args| cook_handle("create", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "destruction.edit",
        domain: "destruction",
        grant: "",
        effect: "read",
        signature: "preset? source?:object expected? ops:array",
        result: "ok:boolean id revision:integer hash source:object products:object",
        summary: "Apply atomic JSON Pointer test, replace, add, or remove operations to an assembly and revalidate.",
        handler: Arc::new(|_ctx, args| cook_handle("edit", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "destruction.fracture",
        domain: "destruction",
        grant: "",
        effect: "read",
        signature: "preset? source?:object expected? region axis?:integer weights:array gap?:number",
        result: "ok:boolean id revision:integer hash parts:integer source:object products:object",
        summary: "Split one region along an axis into weighted slabs while preserving groups, anchors, and total mass.",
        handler: Arc::new(|_ctx, args| cook_handle("fracture", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "destruction.connections",
        domain: "destruction",
        grant: "",
        effect: "read",
        signature: "preset? source?:object expected? failed?:array",
        result: "ok:boolean projection:object missingOwners:array joins:array",
        summary: "Remove named joins in a dry run and report connected groups, reachable anchors, and support paths.",
        handler: Arc::new(|_ctx, args| cook_handle("connections", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "destruction.inspect",
        domain: "destruction",
        grant: "",
        effect: "read",
        signature: "preset? source?:object expected? part",
        result: "ok:boolean part:object",
        summary: "Inspect a part's mass, material provenance, support path, and incident structural bond responses.",
        handler: Arc::new(|_ctx, args| cook_handle("inspect", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "destruction.validate",
        domain: "destruction",
        grant: "",
        effect: "read",
        signature: "preset? source?:object expected?",
        result: "ok:boolean issue?",
        summary: "Validate a submitted destructible assembly and return ok or a structured diagnostic issue.",
        handler: Arc::new(|_ctx, args| cook_handle("validate", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "destruction.prepare",
        domain: "destruction",
        grant: "",
        effect: "read",
        signature: "preset? source?:object expected?",
        result: "ok:boolean id revision:integer recipe:object proxies:object products:object",
        summary: "Prepare an assembly plan with material profiles, support paths, physical proxies, and geometry recipe.",
        handler: Arc::new(|_ctx, args| cook_handle("prepare", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "destruction.inspectSolid",
        domain: "destruction",
        grant: "",
        effect: "read",
        signature: "source?:object expected? ops?:array",
        result: "ok:boolean shape:object response:object geometry:object products:object",
        summary: "Validate a convex triangle shell, preview patterned cuts, measure paired faces, and inspect support paths.",
        handler: Arc::new(|_ctx, args| cook_handle("inspectSolid", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "destruction.compileSolid",
        domain: "destruction",
        grant: "",
        effect: "read",
        signature: "source?:object expected? ops?:array",
        result: "ok:boolean modelHash surfaces:object binding:object probe:object products:object",
        summary: "Cut a closed convex solid, preserve shading attributes, and compile per-piece surfaces, binding, and probe.",
        handler: Arc::new(|_ctx, args| cook_handle("compileSolid", args).map_err(anyhow::Error::msg)),
    })?;
    reg.register(CommandDef {
        name: "destruction.compile",
        domain: "destruction",
        grant: "",
        effect: "read",
        signature: "preset? source?:object expected?",
        result: "ok:boolean id revision:integer binding:object probe:object recipe:object products:object",
        summary: "Compile a box assembly into a playable binding with runtime component records, probe case, and recipe.",
        handler: Arc::new(|_ctx, args| cook_handle("compile", args).map_err(anyhow::Error::msg)),
    })?;
    Ok(())
}

/// Register the 4 project-level authoring & live query commands.
pub fn register_project_commands(reg: &mut CommandRegistry) -> Result<()> {
    reg.register(CommandDef {
        name: "destruction.configure",
        domain: "destruction",
        grant: "stage",
        effect: "edit",
        signature: "base level? value:object",
        result: "revision details:object",
        summary: "Set game.pluginConfigs.destruction transactionally with budgets, coupling rules, material overrides, or assemblies.",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            ctx.edit("destruction.configure", args, |proj| {
                apply_destruction_edit(proj, "destruction.configure", args)
            })
        }),
    })?;
    reg.register(CommandDef {
        name: "destruction.breakable",
        domain: "destruction",
        grant: "stage",
        effect: "edit",
        signature: "base level? asset into? recipe?:object health?:number attach?:boolean",
        result: "revision details:object",
        summary: "Cut a finished model into pieces that a hit can knock off, with closed breaks, supports, falling shapes and rubble, and give it to every entity that shows the model.",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            let root = ctx.root()?.to_path_buf();
            ctx.edit("destruction.breakable", args, |proj| breakable(&root, proj, args))
        }),
    })?;
    reg.register(CommandDef {
        name: "destruction.clear",
        domain: "destruction",
        grant: "stage",
        effect: "edit",
        signature: "base level?",
        result: "revision details:object",
        summary: "Remove game.pluginConfigs.destruction so scenes without destruction entities stay dormant with zero GPU cost.",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            ctx.edit("destruction.clear", args, |proj| {
                apply_destruction_edit(proj, "destruction.clear", args)
            })
        }),
    })?;
    reg.register(CommandDef {
        name: "destruction.status",
        domain: "destruction",
        grant: "read",
        effect: "read",
        signature: "revision?",
        result: "revision configured:boolean active:boolean entities:object limits:object",
        summary: "Inspect authored game.pluginConfigs.destruction, entity destruction.* components, and engine limits.",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            let (rev, proj) = ctx.read_project(args.opt("revision"))?;
            inspect_authored(&proj, &rev)
        }),
    })?;
    reg.register(CommandDef {
        name: "destruction.query",
        domain: "destruction",
        grant: "execute",
        effect: "read",
        signature: "run target?",
        result: "tick:integer active:boolean collections:object debrisPackets:integer",
        summary: "Inspect live destruction simulation state (topologies, support masks, bonds, and debris counters) in a committed run.",
        handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
            let run_id = args.text("run")?;
            let (_rev, run) = ctx.inspect_run(run_id)?;
            query_live(&run, args.opt("target"))
        }),
    })?;
    Ok(())
}

// ============================================================================
// Project Authoring & Live Query Helpers
// ============================================================================

pub fn apply_destruction_edit(project: &mut Project, op: &str, args: &Value) -> Result<Value> {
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
        "destruction.configure" => {
            let raw = args
                .get("value")
                .context("destruction.configure requires value: object")?;
            let cfg = DestructionConfig::from_value(raw).map_err(anyhow::Error::msg)?;
            cfg.validate().map_err(anyhow::Error::msg)?;
            let serialized = serde_json::to_value(&cfg)?;
            project
                .game
                .plugin_configs
                .insert("destruction".to_string(), serialized);
            let issues = DestructionConfig::validate_project_issues(project);
            ensure!(
                issues.is_empty(),
                "destruction config invalid for project: {}",
                issues[0].message
            );
            Ok(json!({
                "op": op,
                "enabled": cfg.enabled,
                "maxDebrisPackets": cfg.max_debris_packets,
                "maxDebrisFragments": cfg.max_debris_fragments,
                "assemblies": cfg.assemblies.len(),
                "materials": cfg.materials.len(),
            }))
        }
        "destruction.clear" => {
            let removed = project.game.plugin_configs.remove("destruction").is_some();
            ensure!(removed, "game.pluginConfigs.destruction is not configured");
            Ok(json!({ "op": op, "cleared": true }))
        }
        _ => bail!("unsupported destruction edit op {op}"),
    }
}

/// Make the pieces of a model as an asset of its own and put them on the entities that show it.
pub fn breakable(root: &std::path::Path, project: &mut Project, args: &Value) -> Result<Value> {
    let asset = args.text("asset")?;
    let source = project.assets.get(asset).cloned().with_context(|| format!("unknown asset {asset}"))?;
    ensure!(
        matches!(source.format.as_str(), "model" | "glb" | "gltf") && source.settings.get("breakable").is_none(),
        "asset {asset} must be a whole model"
    );
    let own = format!("{asset}.broken");
    let into = engine::error::id(args.opt("into").unwrap_or(&own))?.to_owned();
    ensure!(into != asset, "into must name another asset");
    let recipe: cook::wreck::Recipe = match args.get("recipe") {
        None | Some(Value::Null) => Default::default(),
        Some(v) => serde_json::from_value(v.clone()).context("recipe")?,
    };
    cook::author::resolve(&recipe.material, None).map_err(anyhow::Error::msg)?;
    let bytes = engine::assets::bytes(root, &source)?;
    let mut made = None;
    let packed = engine::importers::derive_model(&source, &bytes, &mut |data| {
        let wreck = cook::wreck::cut(&data, &recipe)?;
        made = Some((wreck.table, wreck.report));
        Ok(wreck.model)
    })?;
    let (table, report) = made.context("the importer made no model")?;
    let digest = world::digest(&packed);
    engine::assets::persist(root, &digest, &packed)?;
    let mut settings = json!({ "breakable": table, "recipe": recipe, "of": asset, "report": report });
    // It is drawn like its source: with clusters, near support and detail as chosen there.
    for key in ["clustered", "nearSupportKiB", "vertexColors"] {
        if let Some(v) = source.settings.get(key) {
            settings[key] = v.clone();
        }
    }
    project.assets.insert(
        into.clone(),
        world::Asset {
            source: engine::assets::source_name(&digest, "model"),
            digest,
            format: "model".into(),
            bytes: packed.len(),
            settings,
            ..source
        },
    );
    if !project.game.plugin_configs.contains_key("destruction") {
        project.game.plugin_configs.insert("destruction".into(), json!({}));
    }
    let mut entities = vec![];
    if args.get("attach") != Some(&Value::Bool(false)) {
        for e in &mut project.scene.entities {
            let Some(v) = e.components.visual.as_mut().filter(|v| v.asset.as_deref() == Some(asset)) else { continue };
            v.form = Some(world::visual::Form::Whole);
            v.parts.retain(|p| p.form != Some(world::visual::Form::Broken));
            v.parts.push(world::Visual {
                kind: "model".into(),
                form: Some(world::visual::Form::Broken),
                asset: Some(into.clone()),
                size: v.size,
                material: v.material.clone(),
                materials: v.materials.clone(),
                ..Default::default()
            });
            let mut component = json!({ "model": into });
            if let Some(h) = args.get("health").filter(|h| !h.is_null()) {
                component["health"] = h.clone();
            }
            BreakableComponent::read(&component).map_err(anyhow::Error::msg)?;
            e.components.plugin_data.insert(BreakableComponent::COMPONENT_NAME.into(), component);
            entities.push(e.id.clone());
        }
    }
    Ok(json!({ "op": "destruction.breakable", "asset": into, "bytes": packed.len(), "entities": entities, "report": report }))
}

pub fn inspect_authored(project: &Project, revision: &str) -> Result<Value> {
    let config = DestructionConfig::from_project(project).map_err(anyhow::Error::msg)?;
    let mut by_component: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for name in COMPONENT_NAMES {
        by_component.insert(name, Vec::new());
    }
    for entity in &project.scene.entities {
        for name in COMPONENT_NAMES {
            if read_entity_component_raw(entity, name).is_some() {
                by_component.get_mut(name).unwrap().push(entity.id.clone());
            }
        }
    }
    let largest = Size {
        parts: MAX_PARTS,
        bonds: MAX_BONDS,
    };
    Ok(json!({
        "revision": revision,
        "configured": config.is_some(),
        "active": DestructionConfig::is_project_active(project),
        "config": config,
        "entities": by_component,
        "limits": {
            "partsPerAssembly": MAX_PARTS,
            "bondsPerAssembly": MAX_BONDS,
            "poolSlots": MAX_POOL,
            "historySlots": largest.ring_rows(),
            "contactTailSlots": largest.tail_rows(),
            // Rows of every assembly that is no larger than this.
            "small": {"parts": N, "bonds": B, "poolSlots": P, "historySlots": H, "contactTailSlots": T, "scheduledFields": S, "debrisPalette": DEBRIS_PALETTE},
            "scheduledFields": MAX_SCHEDULED_FIELDS,
            "maxDebrisPalette": MAX_DEBRIS_PALETTE,
            "maxDebrisPackets": MAX_DEBRIS_PACKETS,
            "maxDebrisChips": MAX_DEBRIS_CHIPS,
        }
    }))
}

pub fn query_live(run: &Run, target: Option<&str>) -> Result<Value> {
    let tick = run.state.tick;
    let Some(state) = run
        .plugin_state("destruction")
        .and_then(|s| s.as_any().downcast_ref::<DestructionState>())
    else {
        return Ok(json!({
            "tick": tick,
            "active": false,
            "collections": {},
            "debrisPackets": 0,
        }));
    };

    let mut cols = Map::new();
    for (id, rt) in &state.collections {
        if let Some(filter) = target
            && id != filter
        {
            continue;
        }
        cols.insert(
            id.clone(),
            json!({
                "revision": rt.collection.revision,
                "parts": rt.collection.count,
                "bonds": rt.collection.bonds,
                "topology": rt.dispatch.topology,
                "supported": rt.dispatch.supported,
                "pins": rt.dispatch.pins,
                "pending": rt.dispatch.pending,
                "activeBodies": rt.dispatch.load,
                "sequence": rt.history.sequence,
                "contacts": rt.dispatch.contact_count,
                "impacts": rt.dispatch.impact_count,
                "loadedBonds": rt.dispatch.loaded_bonds,
                "debrisSources": rt.debris.as_ref().map_or(0, |d| d.sources),
                "debrisAllocated": rt.debris.as_ref().map_or(0, |d| d.allocated),
            }),
        );
    }
    Ok(json!({
        "tick": tick,
        "active": true,
        "collections": Value::Object(cols),
        "nodes": state.nodes.len(),
        "debrisPackets": state.debris_packets.len(),
    }))
}
