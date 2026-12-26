//! Authoring plugin (`ImportersPlugin: AuthorPlugin`) registering all 23
//! `fab.*` (10) and `models.*` (13) commands along with input/output schema
//! and example enrichments.

use crate::{ImportersPlugin, model::pipeline::prep};
use anyhow::Result;
use engine::{
    error::Args,
    plugin::{AuthorCtx, AuthorPlugin, CommandDef, CommandHandler, CommandRegistry},
};
use serde_json::{Value, json};
use std::sync::Arc;
use world::plugin::PluginId;

fn catalog_handler(op: &'static str) -> CommandHandler {
    Arc::new(move |ctx: &AuthorCtx<'_>, args: &Value| {
        let _ = ctx.active_session()?;
        crate::fab::catalog(op, args)
    })
}

fn fab_dispatch_handler(op: &'static str) -> CommandHandler {
    Arc::new(move |ctx: &AuthorCtx<'_>, args: &Value| {
        crate::fab::dispatch(ctx.db()?, ctx.session()?, op, args)
    })
}

fn fab_inventory_handler(op: &'static str) -> CommandHandler {
    Arc::new(move |ctx: &AuthorCtx<'_>, args: &Value| {
        crate::fab::inventory(&ctx.db()?.root, op, args)
    })
}

fn models_dispatch_handler(op: &'static str) -> CommandHandler {
    Arc::new(move |ctx: &AuthorCtx<'_>, args: &Value| {
        prep::dispatch(ctx.db()?, ctx.session()?, op, args)
    })
}

fn models_inspect_handler(op: &'static str) -> CommandHandler {
    Arc::new(move |ctx: &AuthorCtx<'_>, args: &Value| {
        let root = ctx.root()?;
        let (rev, p) = ctx.read_project(args.opt("revision"))?;
        prep::inspect(root, &p, &rev, op, args)
    })
}

/// Build all 23 dynamic [`CommandDef`] entries owned by [`ImportersPlugin`]
/// (`10` `fab.*` + `13` `models.*`).
pub fn command_defs() -> Vec<CommandDef> {
    vec![
        // --- 10 fab.* commands ---
        CommandDef {
            name: "fab.search",
            domain: "fab",
            grant: "read",
            effect: "catalog",
            signature: "query formats? kinds? licenses? seller? excludeSeller? maxBytes?:integer sort? cursor? limit?:integer",
            result: "rows:array cursor:any api",
            summary: "Search Fab's public catalog for free non-mature art. Use comma-separated format codes. No sign-in.",
            handler: catalog_handler("fab.search"),
        },
        CommandDef {
            name: "fab.inspect",
            domain: "fab",
            grant: "read",
            effect: "catalog",
            signature: "uid",
            result: "uid title formats:array licenses:array seller eula",
            summary: "Read a Fab listing with author, formats, license tiers, restrictions and source URL.",
            handler: catalog_handler("fab.inspect"),
        },
        CommandDef {
            name: "fab.sellers",
            domain: "fab",
            grant: "read",
            effect: "catalog",
            signature: "query limit?:integer cursor?",
            result: "rows:array cursor:any",
            summary: "Look up a Fab publisher by name for a seller filter.",
            handler: catalog_handler("fab.sellers"),
        },
        CommandDef {
            name: "fab.policy",
            domain: "fab",
            grant: "read",
            effect: "read",
            signature: "",
            result: "agreement accepted:boolean prompt",
            summary: "Check this actor's local project agreement, required terms and acquisition limits.",
            handler: Arc::new(|ctx, _args| {
                Ok(crate::fab::policy(&ctx.db()?.root, &ctx.session()?.actor))
            }),
        },
        CommandDef {
            name: "fab.files",
            domain: "fab",
            grant: "acquire",
            effect: "catalog",
            signature: "uid format",
            result: "listing:object files:array",
            summary: "List file names and byte counts after license acceptance. No signed links are returned.",
            handler: fab_dispatch_handler("fab.files"),
        },
        CommandDef {
            name: "fab.acquire",
            domain: "fab",
            grant: "acquire",
            effect: "acquire",
            signature: "uid format index?:integer file? requestKey",
            result: "digest uid bytes:integer license url",
            summary: "Cache an eligible free Fab file privately. Requires human agreement. No purchases or paid tiers.",
            handler: fab_dispatch_handler("fab.acquire"),
        },
        CommandDef {
            name: "fab.sources",
            domain: "fab",
            grant: "read",
            effect: "read",
            signature: "search? limit?:integer cursor?",
            result: "rows:array total:integer",
            summary: "Find acquired sources, licenses and original checksums without downloading again.",
            handler: fab_inventory_handler("fab.sources"),
        },
        CommandDef {
            name: "fab.contents",
            domain: "fab",
            grant: "read",
            effect: "read",
            signature: "digest file? limit?:integer cursor?",
            result: "rows:array total:integer",
            summary: "Inspect safe archive members, dimensions, model nodes, materials and clips before import.",
            handler: fab_inventory_handler("fab.contents"),
        },
        CommandDef {
            name: "fab.import",
            domain: "fab",
            grant: "stage",
            effect: "edit",
            signature: "base id digest kind? slot?:integer settings?:object rebind?:boolean",
            result: "revision details:object",
            summary: "Cook a local Fab source as a PBR model with animations, a surface, prototype, HDR sky, audio cue, UI font, image or static mesh. Preserve listing and license on the revision. Omit slot for a visual-only surface or to retain an existing binding. Pass slot explicitly to assign a global role. A surface can select an embedded GLB texture set via settings.material (zero-based), settings.file in a ZIP and settings.textureEdge (512, 1024 or 2048). A sky from a 4096 by 2048 or larger panorama accepts settings.backgroundWidth 4096 for optional Standard and offline background detail. Lighting keeps the base levels. For kind=audio, settings.stream=true lifts the 90-second whole-sound trim cap and accepts settings.codec ('adpcm' or lossless 'flac'); >2ch audio folds deterministically to stereo or mono. rebind=true pins the new rig of a model in the same revision, as plugin.animation.bind does.",
            handler: Arc::new(|ctx, args| {
                let root = ctx.root()?;
                ctx.edit("fab.import", args, |p| {
                    if matches!(args.opt("kind"), Some("sky" | "audio" | "font" | "image")) {
                        engine::media::import(root, p, args)
                    } else {
                        engine::surfaces::import(root, p, args)
                    }
                })
            }),
        },
        CommandDef {
            name: "fab.credits",
            domain: "fab",
            grant: "read",
            effect: "read",
            signature: "revision?",
            result: "listings:array revision",
            summary: "List distinct Fab credits and all adapted assets used by the revision.",
            handler: Arc::new(|ctx, args| {
                let (rev, p) = ctx.read_project(args.opt("revision"))?;
                Ok(json!({"revision": rev, "listings": crate::fab::credits(&p)}))
            }),
        },
        // --- 13 models.* commands ---
        CommandDef {
            name: "models.preflight",
            domain: "models",
            grant: "read",
            effect: "read",
            signature: "fromBuild build keepCollider?:boolean",
            result: "fromBuild modelBuild compatible:boolean issues:array changed:array",
            summary: "Verify two sealed builds before live model replacement. Inspect rig, replay timing, collider and reference differences.",
            handler: models_dispatch_handler("models.preflight"),
        },
        CommandDef {
            name: "models.swap",
            domain: "models",
            grant: "execute",
            effect: "live",
            signature: "attachment fromBuild build expectedTick?:integer keepCollider?:boolean requestKey",
            result: "instance modelBuild modelRevision tick:integer modelGeneration:integer rollback:object audit:integer",
            summary: "Publish compatible meshes, animations and PBR textures to a control attachment at a safe tick. Swap the returned build IDs for rollback.",
            handler: models_dispatch_handler("models.swap"),
        },
        CommandDef {
            name: "models.compatibility",
            domain: "models",
            grant: "read",
            effect: "read",
            signature: "revision? id replacement mode? keepCollider?:boolean rebind?:boolean",
            result: "revision compatible:boolean issues:array models:array",
            summary: "Check a stable model or surface ID against a donor. Modes are all, mesh, materials, textures and animations. Check rigs, timing and collider fit before a change.",
            handler: Arc::new(|ctx, args| {
                let root = ctx.root()?;
                let (rev, p) = ctx.read_project(args.opt("revision"))?;
                prep::compatibility(root, &p, &rev, args)
            }),
        },
        CommandDef {
            name: "models.replace",
            domain: "models",
            grant: "stage",
            effect: "edit",
            signature: "base id replacement mode? keepCollider?:boolean rebind?:boolean",
            result: "revision details:object",
            summary: "Adopt compatible render data under the current ID and keep the donor. Mesh and material subsets map by piece index. rebind=true pins the rig of the result, as plugin.animation.bind does. Roll back with revision.revert.",
            handler: Arc::new(|ctx, args| {
                let root = ctx.root()?;
                ctx.edit("models.replace", args, |p| prep::replace(root, p, args))
            }),
        },
        CommandDef {
            name: "models.refinement",
            domain: "models",
            grant: "stage",
            effect: "edit",
            signature: "base id digest mode settings?:object",
            result: "revision details:object",
            summary: "Change streaming layout on a prepared model, static prototype or leaf cutout surface. Cutout sheets accept only nearSupportKiB. Preserve exact bytes, grants, mappings and users. Pin asset.digest from asset.inspect.",
            handler: Arc::new(|ctx, args| {
                let root = ctx.root()?;
                ctx.edit("models.refinement", args, |p| {
                    prep::refinement::configure(root, p, args)
                })
            }),
        },
        CommandDef {
            name: "models.prepare",
            domain: "models",
            grant: "stage",
            effect: "edit",
            signature: "base id source? geometry?:object derivedFrom?:array author? license? distribute?:boolean settings?:object",
            result: "revision details:object",
            summary: "Derive a new model from a local asset or Visual geometry. Pin cooker inputs in derivedFrom with asset ID and digest to inherit attribution and distribution grants. Fit a skeleton and weights, retarget animation, rebuild topology, unwrap UVs, bake maps and compare LODs. Keep inputs and rights intact.",
            handler: Arc::new(|ctx, args| {
                let root = ctx.root()?;
                ctx.edit("models.prepare", args, |p| prep::prepare(root, p, args))
            }),
        },
        CommandDef {
            name: "models.mesh",
            domain: "models",
            grant: "read",
            effect: "read",
            signature: "revision? id table? lod? piece?:integer pin? limit?:integer cursor?",
            result: "version:integer revision asset assetKey:integer digest meshId rigId pin table lod stream piece:integer summary:object rows:array start:integer total:integer truncated:boolean cursor?:any",
            summary: "Read a pinned cooked mesh, rig and bind pose. Page pieces, nodes, joints, vertices, triangles, targets or morphs. Match streamIndex to GPU vertices and poseKey to simulation bones.",
            handler: Arc::new(|ctx, args| {
                let root = ctx.root()?;
                let (rev, p) = ctx.read_project(args.opt("revision"))?;
                prep::mesh::read(root, &p, &rev, args)
            }),
        },
        CommandDef {
            name: "models.inspect",
            domain: "models",
            grant: "read",
            effect: "read",
            signature: "revision? id table? clip? lod? piece?:integer limit?:integer cursor?",
            result: "revision digest summary:object rows:array total:integer",
            summary: "Inspect a model in bind pose. Tables include pieces, nodes, bones, weights, morphs, vertices, triangles, clips, motion, materials, uv, charts, seams and overlaps. Select coarse or fine LOD.",
            handler: models_inspect_handler("models.inspect"),
        },
        CommandDef {
            name: "models.pose",
            domain: "models",
            grant: "read",
            effect: "read",
            signature: "revision? id clip? seconds?:number looping?:boolean animation?:object floor?:number table? lod? piece?:integer limit?:integer cursor?",
            result: "revision digest summary:object rows:array total:integer",
            summary: "Sample clip, layer, inertialize, morph, corrective expressions, look, IK, multi-effector FBIK, post-pose rig constraints and locomotion targets without changing a run. Read blend weights, matrices, joint positions and skinned vertices in model metres.",
            handler: models_inspect_handler("models.pose"),
        },
        CommandDef {
            name: "models.match",
            domain: "models",
            grant: "read",
            effect: "read",
            signature: "revision? id clip? seconds?:number rate?:number query?:object iterations?:integer",
            result: "revision digest database:object graph:object match:object iterations:integer",
            summary: "Compare an indexed pose and trajectory search with a clip graph. Inspect selected frames, contact changes, stride, transition cost, data sizes and warm search time.",
            handler: models_inspect_handler("models.match"),
        },
        CommandDef {
            name: "models.character",
            domain: "models",
            grant: "read",
            effect: "read",
            signature: "revision? id profile?:object parts?:object clip? action? seconds?:number looping?:boolean expressions?:object animation?:object floor?:number lod? table? limit?:integer cursor?",
            result: "revision digest preview:boolean compatible:boolean issues:array summary:object pose:object rows:array total:integer",
            summary: "Measure a modular character and preview outfit compatibility. Inspect body proportions, bind and animated sockets, facial controls, capsule, material regions and deformed clothing intersections.",
            handler: Arc::new(|ctx, args| {
                let root = ctx.root()?;
                let (rev, p) = ctx.read_project(args.opt("revision"))?;
                prep::character::character(root, &p, &rev, args)
            }),
        },
        CommandDef {
            name: "models.assemble",
            domain: "models",
            grant: "stage",
            effect: "edit",
            signature: "base id source profile?:object parts?:object",
            result: "revision details:object",
            summary: "Assemble a reusable character model from a body, rigid socket props and compatible skinned outfits. Preserve animation, quality levels, licenses and ordered part fallbacks.",
            handler: Arc::new(|ctx, args| {
                let root = ctx.root()?;
                ctx.edit("models.assemble", args, |p| {
                    prep::character::assemble(root, p, args)
                })
            }),
        },
        CommandDef {
            name: "models.cast",
            domain: "models",
            grant: "read",
            effect: "read",
            signature: "revision? requires?:object includeRejected?:boolean limit?:integer cursor?",
            result: "revision registered:integer matching:integer rows:array total:integer",
            summary: "Find assembled characters by supported actions, roles, expressions, sockets, accepted props, outfit slots, body measurements and distribution grants.",
            handler: Arc::new(|ctx, args| {
                let (rev, p) = ctx.read_project(args.opt("revision"))?;
                prep::character::cast(&p, &rev, args)
            }),
        },
    ]
}

/// Register all 23 `fab.*` and `models.*` commands into a [`CommandRegistry`].
pub fn register_importers_commands(reg: &mut CommandRegistry) -> Result<()> {
    for def in command_defs() {
        reg.register(def)?;
    }
    Ok(())
}

impl AuthorPlugin for ImportersPlugin {
    fn id(&self) -> PluginId {
        "importers"
    }

    fn register_commands(&self, reg: &mut CommandRegistry) -> Result<()> {
        register_importers_commands(reg)
    }

    fn enrich_input_schema(&self, name: &str, schema: &mut Value) {
        if name.starts_with("models.") {
            prep::guide::schema(name, schema);
        }
    }

    fn enrich_output_schema(&self, name: &str, schema: &mut Value) -> bool {
        if name == "models.mesh" {
            prep::mesh::schema::output(schema);
            true
        } else {
            false
        }
    }

    fn enrich_example(&self, name: &str, example: &mut Value) {
        if name.starts_with("models.") {
            prep::guide::example(name, example);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::service::{GRANTS, Service};
    use std::collections::{BTreeMap, BTreeSet};

    #[test]
    fn importers_plugin_exposes_all_23_commands_with_valid_metadata_and_parity() {
        assert_eq!(ImportersPlugin.id(), "importers");
        let defs = command_defs();
        assert_eq!(defs.len(), 23);

        let mut fab_count = 0usize;
        let mut models_count = 0usize;
        let mut names = BTreeSet::new();
        let mut mcp_names = BTreeSet::new();
        for def in &defs {
            if def.name.starts_with("fab.") {
                assert_eq!(def.domain, "fab");
                fab_count += 1;
            } else if def.name.starts_with("models.") {
                assert_eq!(def.domain, "models");
                models_count += 1;
            } else {
                panic!("unexpected command {}", def.name);
            }
            assert!(
                GRANTS.contains(&def.grant),
                "unknown grant {} on {}",
                def.grant,
                def.name
            );
            assert!(!def.effect.is_empty());
            assert!(!def.summary.trim().is_empty());
            assert!(names.insert(def.name), "duplicate command {}", def.name);
            assert!(
                mcp_names.insert(def.name.replace('.', "_")),
                "duplicate MCP tool name for {}",
                def.name
            );
        }
        assert_eq!(fab_count, 10);
        assert_eq!(models_count, 13);

        // Before Wave 5B wiring deletes the static rows from engine::registry::COMMANDS,
        // verify byte-for-byte parity with every static fab.* and models.* command in registry.rs.
        // After wiring removes them, verify CommandRegistry::register succeeds cleanly.
        let static_rows: BTreeMap<&str, &engine::registry::Command> = engine::registry::COMMANDS
            .iter()
            .filter(|c| c.name.starts_with("fab.") || c.name.starts_with("models."))
            .map(|c| (c.name, c))
            .collect();
        if static_rows.is_empty() {
            let mut reg = CommandRegistry::new();
            ImportersPlugin
                .register_commands(&mut reg)
                .expect("ImportersPlugin commands should register cleanly");
            assert_eq!(reg.len(), 23);
            assert_eq!(reg.domains(), vec!["fab", "models"]);
        } else {
            assert_eq!(static_rows.len(), defs.len());
            for def in &defs {
                let builtin = static_rows
                    .get(def.name)
                    .unwrap_or_else(|| panic!("missing static registry row for {}", def.name));
                assert_eq!(def.name, builtin.name);
                assert_eq!(def.domain, builtin.domain());
                assert_eq!(def.grant, builtin.grant);
                assert_eq!(def.effect, builtin.effect);
                assert_eq!(def.signature, builtin.signature);
                assert_eq!(def.result, builtin.result);
                assert_eq!(def.summary, builtin.summary);
            }
        }
    }

    #[test]
    fn importers_plugin_handlers_require_active_session() {
        let svc = Service::local();
        let ctx = AuthorCtx::new(&svc, None);
        for def in command_defs() {
            let err = (def.handler)(&ctx, &json!({}))
                .expect_err(&format!("sessionless call to {} must fail", def.name));
            let msg = engine::error::message(def.name, &err);
            assert_eq!(
                msg["code"], "session_required",
                "unexpected error for {}: {msg}",
                def.name
            );
        }
    }

    #[test]
    fn enrich_input_schema_populates_models_prepare_and_mesh_details() {
        let plugin = ImportersPlugin;

        let mut prepare_schema = json!({
            "type": "object",
            "properties": {
                "id": {"type": "string"},
                "source": {"type": "string"},
                "geometry": {"type": "object"},
                "derivedFrom": {"type": "array"},
                "settings": {"type": "object"}
            }
        });
        plugin.enrich_input_schema("models.prepare", &mut prepare_schema);
        assert!(prepare_schema["oneOf"].is_array());
        let settings_props = &prepare_schema["properties"]["settings"]["properties"];
        assert!(
            settings_props["liveGroom"]["oneOf"][1]["properties"]["ftlDamping"].is_object(),
            "models.prepare must expose liveGroom properties"
        );
        assert!(
            settings_props["liveCloth"]["oneOf"].is_array(),
            "models.prepare must expose liveCloth schema"
        );
        assert!(settings_props["clustered"]["oneOf"].is_array());
        assert!(prepare_schema["properties"]["derivedFrom"]["items"]["required"].is_array());

        let mut mesh_schema = json!({
            "type": "object",
            "properties": {
                "table": {"type": "string"},
                "piece": {"type": "integer"},
                "lod": {"type": "string"},
                "pin": {"type": "string"},
                "limit": {"type": "integer"},
                "cursor": {"type": "string"}
            }
        });
        plugin.enrich_input_schema("models.mesh", &mut mesh_schema);
        assert_eq!(
            mesh_schema["properties"]["table"]["default"],
            json!("pieces")
        );
        assert_eq!(
            mesh_schema["properties"]["lod"]["enum"],
            json!(["coarse", "fine"])
        );
        assert_eq!(
            mesh_schema["properties"]["pin"]["pattern"],
            json!("^[a-f0-9]{64}$")
        );

        let mut refinement_schema = json!({
            "type": "object",
            "properties": {
                "digest": {"type": "string"},
                "mode": {"type": "string"},
                "settings": {"type": "object"}
            }
        });
        plugin.enrich_input_schema("models.refinement", &mut refinement_schema);
        assert_eq!(
            refinement_schema["properties"]["mode"]["enum"],
            json!(["auto", "on", "off"])
        );

        let original_fab = json!({"type": "object", "properties": {"query": {"type": "string"}}});
        let mut fab_schema = original_fab.clone();
        plugin.enrich_input_schema("fab.search", &mut fab_schema);
        assert_eq!(fab_schema, original_fab);
    }

    #[test]
    fn enrich_output_schema_finalizes_models_mesh_only() {
        let plugin = ImportersPlugin;

        let mut mesh_output = json!({
            "type": "object",
            "properties": {
                "version": {"type": "integer"},
                "table": {"type": "string"},
                "meshId": {"type": "string"},
                "rigId": {"type": "string"},
                "pin": {"type": "string"},
                "digest": {"type": "string"},
                "assetKey": {"type": "integer"},
                "cursor": {},
                "summary": {"type": "object"},
                "rows": {"type": "array"}
            },
            "required": ["version", "meshId"]
        });
        assert!(plugin.enrich_output_schema("models.mesh", &mut mesh_output));
        assert_eq!(mesh_output["properties"]["version"]["const"], json!(1));
        assert!(mesh_output["properties"]["table"]["enum"].is_array());
        assert_eq!(
            mesh_output["properties"]["meshId"]["pattern"],
            json!("^[a-f0-9]{64}$")
        );
        assert_eq!(
            mesh_output["properties"]["rigId"]["pattern"],
            json!("^[a-f0-9]{64}$")
        );
        assert!(mesh_output["properties"]["summary"]["required"].is_array());
        assert_eq!(mesh_output["allOf"].as_array().map(Vec::len), Some(7));

        let base = json!({"type": "object", "properties": {}, "required": ["revision"]});
        for other in ["models.inspect", "models.prepare", "fab.search", "fab.credits"] {
            let mut copy = base.clone();
            assert!(!plugin.enrich_output_schema(other, &mut copy));
            assert_eq!(copy, base);
        }
    }

    #[test]
    fn enrich_example_populates_models_commands_and_leaves_fab_untouched() {
        let plugin = ImportersPlugin;

        let mut prepare = json!({"id": "hero", "base": "r_1"});
        plugin.enrich_example("models.prepare", &mut prepare);
        assert_eq!(prepare["id"], json!("marker"));
        assert!(prepare["geometry"].is_object());
        assert!(prepare["settings"]["rig"].is_object());

        let mut mesh = json!({"id": "hero"});
        plugin.enrich_example("models.mesh", &mut mesh);
        assert_eq!(mesh["id"], json!("marker"));
        assert_eq!(mesh["table"], json!("vertices"));
        assert_eq!(mesh["piece"], json!(0));
        assert_eq!(mesh["lod"], json!("fine"));
        assert_eq!(mesh["limit"], json!(32));

        let mut refinement = json!({"id": "hero"});
        plugin.enrich_example("models.refinement", &mut refinement);
        assert_eq!(refinement["mode"], json!("on"));
        assert_eq!(refinement["digest"], json!("<asset.inspect.asset.digest>"));

        let mut match_ex = json!({"id": "hero"});
        plugin.enrich_example("models.match", &mut match_ex);
        assert_eq!(match_ex["id"], json!("walker"));
        assert_eq!(match_ex["clip"], json!("walk"));

        let mut fab = json!({"query": "rock"});
        plugin.enrich_example("fab.search", &mut fab);
        assert_eq!(fab, json!({"query": "rock"}));
    }
}
