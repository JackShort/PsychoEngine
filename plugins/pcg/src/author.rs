//! Authoring plugin (`PcgPlugin: AuthorPlugin`) registering all 21 procedural
//! geometry, collision fitting, terrain layer, interior, and PCG commands
//! (excluding `geometry.residency`, which remains in `engine::evidence`).

use crate::PcgPlugin;
use anyhow::Result;
use engine::error::Args;
use engine::plugin::{AuthorCtx, AuthorPlugin, CommandDef, CommandHandler, CommandRegistry};
use serde_json::Value;
use std::sync::Arc;
use world::Project;
use world::plugin::PluginId;

fn fit_handler() -> CommandHandler {
    Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
        let root = ctx.root()?;
        ctx.edit("geometry.fit", args, |p| crate::fit(root, p, args))
    })
}

fn edit_handler(op: &'static str) -> CommandHandler {
    Arc::new(move |ctx: &AuthorCtx<'_>, args: &Value| {
        ctx.edit(op, args, |p| crate::edit(p, op, args))
    })
}

fn read_handler(op: &'static str) -> CommandHandler {
    Arc::new(move |ctx: &AuthorCtx<'_>, args: &Value| {
        let root = ctx.root()?;
        let (rev, p) = ctx.read_project(args.opt("revision"))?;
        crate::inspect_at(root, &p, &rev, op, args)
    })
}

fn scoped_read_handler(op: &'static str) -> CommandHandler {
    Arc::new(move |ctx: &AuthorCtx<'_>, args: &Value| {
        let root = ctx.root()?;
        let (rev, p) = ctx.read_project(args.opt("revision"))?;
        let scoped = engine::levels::scope(&p, args)?;
        crate::inspect_at(root, scoped.as_ref(), &rev, op, args)
    })
}

/// Build all 21 `geometry.*` command definitions owned by `pe-pcg`.
pub fn command_defs() -> Vec<CommandDef> {
    vec![
        CommandDef {
            name: "geometry.compound",
            domain: "geometry",
            grant: "read",
            effect: "read",
            signature: "revision? items:array limit?:integer cursor?",
            result: "revision rows:array total:integer",
            summary: "Validate each {shape,mass?,centerOfMass?} for one body containing 1–256 convex, cylinder or cone parts in a common frame. Inspect contact tolerance, part ranges, volumes, centroids, mass shares and aggregate inertia. Touching is allowed. Intersecting interiors fail.",
            handler: read_handler("geometry.compound"),
        },
        CommandDef {
            name: "geometry.convex",
            domain: "geometry",
            grant: "read",
            effect: "read",
            signature: "revision? items:array limit?:integer cursor?",
            result: "revision rows:array total:integer",
            summary: "Validate each {shape, mass?, centerOfMass?} for a solid convex, cylinder or cone Body. Read volume, centroid, tensor and principal frames at the selected pivot (default local origin) and centroid. A convex shape uses 4–64 local vertices and a closed outward-wound triangulation of at most 124 triangles. Default mass 1 kg.",
            handler: read_handler("geometry.convex"),
        },
        CommandDef {
            name: "geometry.ragdoll",
            domain: "geometry",
            grant: "read",
            effect: "read",
            signature: "revision? items:array limit?:integer cursor?",
            result: "revision rows:array total:integer",
            summary: "Assemble a ragdoll from each {bones, local?, options?, actor?}. Bones are {name, parent?, translation, rotation?} rest poses in model metres, or parent-relative with local true. Read parts with a capsule Body, model-space pose and bone offset, and joints with anatomical limits for game.play.physics.joints. Options set prefix, mass, regions, forward, layer, mask, group, friction and damping. With actor, a link for game.play.physics.ragdolls lets that actor's animation.ragdoll (and optional Ragdoll component) switch into active/powered motor-driven bodies with partial-body weights and deterministic impactTrigger thresholds.",
            handler: read_handler("geometry.ragdoll"),
        },
        CommandDef {
            name: "geometry.collision",
            domain: "geometry",
            grant: "read",
            effect: "read",
            signature: "revision? items:array buffers?:boolean slice?:object limit?:integer cursor?",
            result: "revision rows:array total:integer",
            summary: "Fit collision shapes to a Visual, asset, entity or indexed mesh. Select settings.kind box, capsule, sphere, convex (a filled solid), compound (one decomposed solid), hull, decompose or mesh. Inspect poses, sampled gap, volume and query cost. Use buffers or slice {shape} for collision vertices.",
            handler: read_handler("geometry.collision"),
        },
        CommandDef {
            name: "geometry.fit",
            domain: "geometry",
            grant: "stage",
            effect: "edit",
            signature: "base id recipe?:object restoreRemoved?:boolean",
            result: "revision details:object",
            summary: "Cook a geometry.collision item as Body roots. Use settings.kind convex or compound for a moving solid. Default roots are static. Supply recipe with one source, settings, optional body and tags. Authored source and attribution remain available for regeneration.",
            handler: fit_handler(),
        },
        CommandDef {
            name: "geometry.scatter",
            domain: "geometry",
            grant: "read",
            effect: "read",
            signature: "revision? items:array slice?:object limit?:integer cursor?",
            result: "revision rows:array total:integer",
            summary: "Preview seeded scatter in XZ bounds. Constrain spacing, slope, grade, water, terrain paths, polygon regions, body clearance or collision masks. Use slice {offset,limit} to read accepted placements.",
            handler: read_handler("geometry.scatter"),
        },
        CommandDef {
            name: "geometry.instance",
            domain: "geometry",
            grant: "stage",
            effect: "edit",
            signature: "base id recipe?:object restoreRemoved?:boolean",
            result: "revision details:object",
            summary: "Instance a Visual or prefab along a path, in seeded scatter or at explicit world transforms. Use an optional Body, stable numbered slots and preserved overrides.",
            handler: edit_handler("geometry.instance"),
        },
        CommandDef {
            name: "geometry.interior",
            domain: "geometry",
            grant: "stage",
            effect: "edit",
            signature: "base id prefab? blueprint?:object recipe?:object instantiate?:object",
            result: "revision details:object",
            summary: "Generate a 1:1 walkable multi-storey 3D interior (floors with stairwell cutouts, walls with doorway and window cutouts, connected walkable staircases, static colliders and fixtures) packaged as a reusable nested Scene Graph prefab.",
            handler: edit_handler("geometry.interior"),
        },
        CommandDef {
            name: "geometry.pcg",
            domain: "geometry",
            grant: "stage",
            effect: "edit",
            signature: "base id recipe?:object restoreRemoved?:boolean",
            result: "revision details:object",
            summary: "Run a flat declarative deterministic PCG graph (sample -> filter -> transform / merge -> spawnPrefab) emitting flat or nested Scene Graph prefab instances with 3-way override preservation and tombstones.",
            handler: edit_handler("geometry.pcg"),
        },
        CommandDef {
            name: "geometry.layer",
            domain: "geometry",
            grant: "stage",
            effect: "edit",
            signature: "base id action? input?:object enabled?:boolean index?:integer dependsOn?:array",
            result: "revision details:object",
            summary: "Set, reorder, disable, override or remove a terrain layer. Use input {type:brush|path|curvePath,value}, zero-based index, enabled and dependsOn. Action is set, remove, override or clearOverride. Rebuild only affected dependent geometry.",
            handler: edit_handler("geometry.layer"),
        },
        CommandDef {
            name: "geometry.layers",
            domain: "geometry",
            grant: "read",
            effect: "read",
            signature: "revision? id? source?:boolean limit?:integer cursor?",
            result: "revision rows:array orphans:array total:integer",
            summary: "Inspect active terrain layers, inputs, dependencies, bounds, operation counts, overrides and detached records. Use source to include authored data.",
            handler: read_handler("geometry.layers"),
        },
        CommandDef {
            name: "geometry.query",
            domain: "geometry",
            grant: "read",
            effect: "read",
            signature: "revision? level? items:array limit?:integer cursor?",
            result: "revision rows:array total:integer",
            summary: "Search authored world space. Items accept type ray, sweep, overlap (Body shapes), nearest with origin and maxDistance, or region with XYZ bounds or XZ polygon regions. Origin queries support tags, layers, sensors, bodiesOnly and limit. The result includes visited nodes and candidate counts.",
            handler: scoped_read_handler("geometry.query"),
        },
        CommandDef {
            name: "geometry.sample",
            domain: "geometry",
            grant: "read",
            effect: "read",
            signature: "revision? level? items:array limit?:integer cursor?",
            result: "revision rows:array total:integer",
            summary: "Sample terrain height, slope, normal, path, sand, surface, water depth, navigation clearance and optional overhead Body hit. Each item accepts points [[x,z],...], radius, tick, overhead and filter.",
            handler: scoped_read_handler("geometry.sample"),
        },
        CommandDef {
            name: "geometry.random",
            domain: "geometry",
            grant: "read",
            effect: "read",
            signature: "revision? items:array limit?:integer cursor?",
            result: "revision rows:array total:integer",
            summary: "Draw reproducible uniform, integer, normal, weighted or spatial noise values. Each item has state {seed,stream?,cursor?}, count and distribution {type,...}. Pass next as state to resume. Noise consumes no words.",
            handler: read_handler("geometry.random"),
        },
        CommandDef {
            name: "geometry.curve",
            domain: "geometry",
            grant: "read",
            effect: "read",
            signature: "revision? items:array limit?:integer cursor?",
            result: "revision rows:array total:integer",
            summary: "Evaluate Bezier, Catmull–Rom or linear curves in bulk. Each item has curve {kind,points,closed?,widths?,twist?,elevation?,conform?} and optional sampling {segments|distances|parameters|fractions}. Get length, positions, tangents, roll frames and camera quaternions.",
            handler: read_handler("geometry.curve"),
        },
        CommandDef {
            name: "geometry.sweep",
            domain: "geometry",
            grant: "read",
            effect: "read",
            signature: "revision? items:array buffers?:boolean slice?:object limit?:integer cursor?",
            result: "revision rows:array total:integer",
            summary: "Sweep a custom [x,y] profile over a curve. Items accept curve, profile, segments, lods, closedProfile, caps, uvMeters and start/end metres. Inspect mouths and levels. Use buffers or a paged slice {level,vertexOffset,triangleOffset,limit}.",
            handler: read_handler("geometry.sweep"),
        },
        CommandDef {
            name: "geometry.polygon",
            domain: "geometry",
            grant: "read",
            effect: "read",
            signature: "revision? items:array buffers?:boolean slice?:object limit?:integer cursor?",
            result: "revision rows:array total:integer",
            summary: "Planar XZ polygons with holes. Input regions [{outer,holes?}]. Choose op union, intersect, subtract, xor with other, clip with bounds, clipPath with path, split with line or path, offset with signed distance, or triangulate for a mesh.",
            handler: read_handler("geometry.polygon"),
        },
        CommandDef {
            name: "geometry.mesh",
            domain: "geometry",
            grant: "read",
            effect: "read",
            signature: "revision? items:array buffers?:boolean slice?:object limit?:integer cursor?",
            result: "revision rows:array total:integer",
            summary: "Build or transform indexed triangle meshes, generate normals and UVs, bend repeated meshes along curves or connect junction mouths. Per item choose mesh, sweep, repeat, polygon or junction, with optional transform.",
            handler: read_handler("geometry.mesh"),
        },
        CommandDef {
            name: "geometry.generate",
            domain: "geometry",
            grant: "stage",
            effect: "edit",
            signature: "base id recipe?:object restoreRemoved?:boolean",
            result: "revision details:object",
            summary: "Create or regenerate a stable Visual mesh with optional static collision. Recipe accepts one of sweep, repeat, junction, mesh plus appearance, transform, tags, lod, collision and collisionLod. Preserve local overrides and suppressed outputs.",
            handler: edit_handler("geometry.generate"),
        },
        CommandDef {
            name: "geometry.inspect",
            domain: "geometry",
            grant: "read",
            effect: "read",
            signature: "revision? id source?:boolean",
            result: "revision info:object overrides:array",
            summary: "Inspect generated mesh bounds, costs, LOD digests, local changes, suppressed outputs and optional source recipe.",
            handler: read_handler("geometry.inspect"),
        },
        CommandDef {
            name: "geometry.remove",
            domain: "geometry",
            grant: "stage",
            effect: "edit",
            signature: "base id",
            result: "revision details:object",
            summary: "Remove a geometry recipe and its unchanged output, preserving and reporting hand-edited orphans.",
            handler: edit_handler("geometry.remove"),
        },
    ]
}

/// Register all 21 `geometry.*` commands owned by `pe-pcg`.
pub fn register_pcg_commands(reg: &mut CommandRegistry) -> Result<()> {
    for def in command_defs() {
        reg.register(def)?;
    }
    Ok(())
}

impl AuthorPlugin for PcgPlugin {
    fn id(&self) -> PluginId {
        "pcg"
    }

    fn register_commands(&self, reg: &mut CommandRegistry) -> Result<()> {
        register_pcg_commands(reg)?;
        reg.in_patch(&[
            "geometry.layer",
            "geometry.generate",
            "geometry.instance",
            "geometry.pcg",
            "geometry.interior",
            "geometry.remove",
        ])
    }

    fn patch_op_value(
        &self,
        op: &str,
        step: &Value,
        project: &mut Project,
    ) -> Option<Result<Value>> {
        match op {
            "geometry.layer"
            | "geometry.generate"
            | "geometry.instance"
            | "geometry.pcg"
            | "geometry.interior"
            | "geometry.remove" => Some(crate::edit(project, op, step)),
            _ => None,
        }
    }

    fn before_terrain_edit(
        &self,
        project: &Project,
        op: &str,
        step: &Value,
    ) -> Option<Value> {
        crate::terrain_before(project, op, step)
    }

    fn after_terrain_edit(
        &self,
        project: &mut Project,
        op: &str,
        step: &Value,
        before: Value,
    ) -> Option<Result<Value>> {
        Some(crate::terrain_after(project, op, step, before))
    }

    fn stale_collision_fits(&self, project: &Project) -> Option<Value> {
        Some(crate::stale_fits(project))
    }

    fn enrich_example(&self, name: &str, example: &mut Value) {
        if name.starts_with("geometry.") && name != "geometry.residency" {
            crate::example(name, example);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::plugin::AuthorPluginRegistry;
    use serde_json::json;
    use std::collections::BTreeSet;

    #[test]
    fn command_defs_match_contract_and_exclude_residency() {
        let plugin = PcgPlugin;
        assert_eq!(plugin.id(), "pcg");

        let defs = command_defs();
        assert_eq!(defs.len(), 21);

        let mut names = BTreeSet::new();
        let mut mcp_names = BTreeSet::new();
        let mut edit_count = 0usize;
        let mut read_count = 0usize;
        for def in &defs {
            assert!(def.name.starts_with("geometry."), "{}", def.name);
            assert_ne!(def.name, "geometry.residency");
            assert_eq!(def.domain, "geometry");
            assert!(names.insert(def.name), "duplicate command {}", def.name);
            assert!(
                mcp_names.insert(def.name.replace('.', "_")),
                "duplicate MCP tool {}",
                def.name
            );
            assert!(!def.summary.trim().is_empty());
            match def.effect {
                "edit" => {
                    assert_eq!(def.grant, "stage");
                    edit_count += 1;
                }
                "read" => {
                    assert_eq!(def.grant, "read");
                    read_count += 1;
                }
                other => panic!("unexpected effect {other} on {}", def.name),
            }
        }
        assert_eq!(edit_count, 7);
        assert_eq!(read_count, 14);

        // Pre-wiring: assert verbatim parity against core COMMANDS.
        // Post-wiring: assert fresh AuthorPluginRegistry registration succeeds.
        let static_geom: Vec<_> = engine::registry::COMMANDS
            .iter()
            .filter(|c| c.name.starts_with("geometry.") && c.name != "geometry.residency")
            .collect();
        if !static_geom.is_empty() {
            assert_eq!(static_geom.len(), defs.len());
            for cmd in static_geom {
                let def = defs
                    .iter()
                    .find(|d| d.name == cmd.name)
                    .unwrap_or_else(|| panic!("missing CommandDef for {}", cmd.name));
                assert_eq!(def.domain, cmd.domain());
                assert_eq!(def.grant, cmd.grant);
                assert_eq!(def.effect, cmd.effect);
                assert_eq!(def.signature, cmd.signature);
                assert_eq!(def.result, cmd.result);
                assert_eq!(def.summary, cmd.summary);
            }
        } else {
            let mut reg = AuthorPluginRegistry::new();
            reg.register(PcgPlugin).unwrap();
            assert_eq!(reg.commands().len(), 21);
        }
    }

    #[test]
    fn author_plugin_hooks_dispatch_patch_terrain_stale_and_examples() -> Result<()> {
        let plugin = PcgPlugin;
        let mut p = engine::project::template("blank")?;

        // patch_op_value ignores non-owned ops and geometry.fit (which needs db.root).
        assert!(plugin.patch_op_value("geometry.fit", &json!({}), &mut p).is_none());
        assert!(plugin.patch_op_value("geometry.residency", &json!({}), &mut p).is_none());
        assert!(plugin.patch_op_value("create", &json!({}), &mut p).is_none());

        // before_terrain_edit returns None before any geometry recipes exist.
        let terrain_step = json!({"value": {"form": "flat", "elevation": 2.0}});
        assert!(plugin.before_terrain_edit(&p, "terrain.configure", &terrain_step).is_none());

        // Generate a conforming deck via patch_op_value.
        let deck_step = json!({
            "id": "deck",
            "recipe": {
                "sweep": {
                    "curve": {"points": [[0, 0.1, -2], [0, 0.1, 2]], "conform": true},
                    "segments": 8
                },
                "collision": true
            }
        });
        let generated = plugin
            .patch_op_value("geometry.generate", &deck_step, &mut p)
            .expect("handled")?;
        assert_eq!(generated["changed"], true);
        let raw = world::fingerprint(p.by_id("deck").unwrap());

        // before_terrain_edit + direct terrain mutation + after_terrain_edit rebuilds deck.
        let before = plugin
            .before_terrain_edit(&p, "terrain.configure", &terrain_step)
            .expect("captures terrain before edit");
        p.game.terrain = Some(serde_json::from_value(terrain_step["value"].clone())?);
        let after = plugin
            .after_terrain_edit(&mut p, "terrain.configure", &terrain_step, before)
            .expect("handled")?;
        assert_eq!(after["affectedOutputs"], 1);
        assert_ne!(world::fingerprint(p.by_id("deck").unwrap()), raw);

        // stale_collision_fits reports empty list when none are stale, and detects stale ones.
        assert_eq!(plugin.stale_collision_fits(&p), Some(json!([])));
        p.scene.recipes.insert(
            "geometry.output.sample".into(),
            json!({
                "kind": "collision",
                "version": 1,
                "info": {
                    "shapeCount": 1,
                    "source": {"assets": [{"id": "missing", "digest": "old", "license": "MIT", "author": "A", "distribute": true}]}
                }
            }),
        );
        let stale = plugin.stale_collision_fits(&p).expect("Some");
        assert_eq!(stale[0]["id"], "sample");

        // Remove deck via patch_op_value.
        let rem = plugin
            .patch_op_value("geometry.remove", &json!({"id": "deck"}), &mut p)
            .expect("handled")?;
        assert_eq!(rem["removed"], "deck");

        // enrich_example populates geometry.* commands and ignores geometry.residency / others.
        let mut pcg_ex = json!({"id": "hero"});
        plugin.enrich_example("geometry.pcg", &mut pcg_ex);
        assert_eq!(pcg_ex["id"], "village");
        assert!(pcg_ex["recipe"]["nodes"].is_array());

        let mut residency_ex = json!({"id": "hero"});
        plugin.enrich_example("geometry.residency", &mut residency_ex);
        assert_eq!(residency_ex, json!({"id": "hero"}));

        let mut other_ex = json!({"id": "hero"});
        plugin.enrich_example("scene.query", &mut other_ex);
        assert_eq!(other_ex, json!({"id": "hero"}));

        // Execute every command_defs() example through PcgPlugin::enrich_example directly.
        let mut p2 = engine::project::template("blank")?;
        let mut executed = 0usize;
        for def in command_defs() {
            let cmd = def.as_command();
            let input = cmd.input();
            let mut ex = json!({});
            for k in input["required"].as_array().unwrap().iter().filter_map(Value::as_str) {
                ex[k] = match k {
                    "id" => json!("hero"),
                    "requestKey" => json!("light-review-01"),
                    "base" => json!("r_0"),
                    "session" => json!("s_0"),
                    _ => match input["properties"][k].opt("type") {
                        Some("object") => json!({}),
                        Some("array") => json!([]),
                        Some("integer") | Some("number") => json!(0),
                        Some("boolean") => json!(false),
                        _ => json!(format!("<{k}>")),
                    },
                };
            }
            plugin.enrich_example(def.name, &mut ex);
            if def.effect == "edit" {
                ex["dryRun"] = json!(true);
            }
            cmd.validate(&ex)?;
            match def.name {
                "geometry.fit" => {
                    crate::fit(std::path::Path::new("."), &mut p2, &ex)?;
                }
                "geometry.remove" | "geometry.inspect" => continue,
                name if def.effect == "edit" => {
                    crate::edit(&mut p2, name, &ex)?;
                }
                name => {
                    crate::inspect_at(std::path::Path::new("."), &p2, "test", name, &ex)?;
                }
            }
            executed += 1;
        }
        assert_eq!(executed, 19);
        crate::checked(p2.validate())?;
        Ok(())
    }

    #[test]
    fn command_handlers_execute_against_live_session() -> Result<()> {
        use engine::service::Service;
        use std::sync::atomic::{AtomicU64, Ordering};

        static SEQ: AtomicU64 = AtomicU64::new(1);
        let tag = format!(
            "pe-pcg-handler-test-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        );
        let root = std::env::temp_dir().join(&tag);
        let state = std::env::temp_dir().join(format!("{tag}-state"));
        struct Cleanup(std::path::PathBuf, std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
                let _ = std::fs::remove_dir_all(&self.1);
            }
        }
        let _cleanup = Cleanup(root.clone(), state.clone());

        let mut service = Service::local();
        service.state = state;
        let created = service.call(
            "project.create",
            json!({"path": root, "requestKey": "k-create"}),
        )?;
        let opened = service.call(
            "session.open",
            json!({"project": created["project"], "requestKey": "k-open"}),
        )?;
        let sid = opened["session"].as_str().unwrap().to_string();
        let mut base = opened["revision"].as_str().unwrap().to_string();

        let defs = command_defs();
        let run_handler = |name: &str, args: &Value| -> Result<Value> {
            let def = defs.iter().find(|d| d.name == name).unwrap();
            let (db, session) = service.connect(&sid)?;
            let ctx = AuthorCtx::new(&service, Some((&db, &session)));
            (def.handler)(&ctx, args)
        };

        // 1. edit_handler (geometry.generate)
        let gen_res = run_handler(
            "geometry.generate",
            &json!({
                "session": sid,
                "base": base,
                "id": "deck",
                "recipe": {
                    "sweep": {
                        "curve": {"points": [[0, 0.1, -2], [0, 0.1, 2]], "conform": true},
                        "segments": 8
                    },
                    "collision": true
                },
                "requestKey": "k-gen"
            }),
        )?;
        base = gen_res["revision"].as_str().unwrap().to_string();
        assert_eq!(gen_res["details"]["changed"], true);

        // 2. fit_handler (geometry.fit)
        let fit_res = run_handler(
            "geometry.fit",
            &json!({
                "session": sid,
                "base": base,
                "id": "solid",
                "recipe": {
                    "visual": {"kind": "box", "size": [1, 2, 3], "translation": [0, 1, 0]},
                    "settings": {"kind": "hull"}
                },
                "requestKey": "k-fit"
            }),
        )?;
        assert!(fit_res["revision"].is_string());
        assert_eq!(fit_res["details"]["changed"], 1);

        // 3. read_handler (geometry.inspect)
        let insp = run_handler(
            "geometry.inspect",
            &json!({"session": sid, "id": "deck"}),
        )?;
        assert_eq!(insp["id"], "deck");
        assert_eq!(insp["suppressed"], false);

        // 4. scoped_read_handler (geometry.query & geometry.sample)
        let q = run_handler(
            "geometry.query",
            &json!({
                "session": sid,
                "items": [{"type": "nearest", "origin": [0, 0, 0], "filter": {"limit": 4}}]
            }),
        )?;
        assert_eq!(q["total"], 1);
        let s = run_handler(
            "geometry.sample",
            &json!({
                "session": sid,
                "items": [{"points": [[0, 0], [1, 1]], "radius": 0.4}]
            }),
        )?;
        assert_eq!(s["total"], 1);
        assert_eq!(s["rows"][0]["samples"].as_array().unwrap().len(), 2);
        Ok(())
    }
}
