#![deny(clippy::all)]
//! End-to-end integration tests verifying all 7 compiled Tier 1 Group B plugins
//! (`pe-network`, `pe-cinema`, `pe-navigation`, `pe-npc`, `pe-pcg`, `pe-ui`, `pe-importers`)
//! registered alongside all 11 Group A plugins inside `pe` (18 plugins total).

use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU32, Ordering},
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let root = std::env::temp_dir().join(format!(
            "pe-group-b-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        Self(root.canonicalize().unwrap())
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn register_all_18_plugins() {
    pe_atmosphere::register_all();
    pe_ocean::register_all();
    pe_vfx::register_all();
    pe_animation::register_all();
    pe_cloth::register_all();
    pe_fluids::register_all();
    pe_vegetation::register_all();
    pe_audio::register_all();
    pe_vehicles::register_all();
    pe_destruction::register_all();
    pe_crowds::register_all();
    pe_network::register_all();
    pe_cinema::register_all();
    pe_navigation::register_all();
    pe_npc::register_all();
    pe_pcg::register_all();
    pe_ui::register_all();
    pe_importers::register_all();
    pe_modeler::register_all();
    pe_fluid_studio::register_all();
    pe_light_baker::register_all();
    pe_terrain::register_all();
}

fn call(root: &Path, session: Option<&str>, op: &str, args: Option<Value>) -> Value {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_engine"));
    cmd.env("ENGINE_STATE", root.join("state"))
        .env_remove("ENGINE_SOCKET")
        .env_remove("ENGINE_SESSION");
    if let Some(sid) = session {
        cmd.args(["--session", sid]);
    }
    cmd.arg(op);
    if let Some(payload) = args {
        cmd.arg(payload.to_string());
    }
    let out = cmd.output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "{op} failed (status {:?})\nstdout: {stdout}\nstderr: {stderr}",
        out.status.code()
    );
    serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("{op} returned non-JSON: {e}\nstdout: {stdout}"))
}

#[test]
fn pe_api_exposes_all_group_b_commands_schemas_and_search_hits() {
    let tmp = TempDir::new("api");
    let api = call(&tmp.0, None, "api", None);
    let commands = api["commands"].as_array().expect("commands array");

    let mut seen = HashSet::new();
    for cmd in commands {
        let name = cmd["name"].as_str().expect("command name");
        assert!(
            seen.insert(name.to_string()),
            "duplicate command registered in pe api: {name}"
        );
    }

    // An engine without a plugin can still say whose command it doesn't know.
    register_all_18_plugins();
    let (all, none) = (engine::plugin::global_author_registry(), engine::plugin::AuthorPluginRegistry::new());
    for plugin in all.iter() {
        let mut own = engine::plugin::CommandRegistry::new();
        plugin.register_commands(&mut own).unwrap();
        for cmd in own.iter() {
            assert_eq!((none.left_out(cmd.name), all.left_out(cmd.name)), (Some(plugin.id()), None), "{}", cmd.name);
        }
    }
    let note = none.left_out_note("geometry.convex").unwrap();
    assert!(note.contains("without the pcg plugin"), "{note}");
    assert_eq!(none.left_out_note("scene.rename"), None);

    // Spot-check all 7 Group B plugin command families (109 commands total across Wave 5A+5B).
    for op in [
        // pe-network (25)
        "network.open",
        "network.services",
        "network.listen",
        "network.standby",
        "network.close",
        // pe-cinema (21)
        "sequence.create",
        "sequence.sample",
        "film.direct",
        "film.plan",
        "film.render",
        "view.arm",
        // pe-navigation (8)
        "navigation.configure",
        "navigation.clear",
        "navigation.inspect",
        "navigation.route",
        "navigation.check",
        "navigation.prove",
        "navigation.query",
        "navigation.path",
        // pe-npc (4)
        "npc.policy.set",
        "npc.policy.remove",
        "npc.policy.inspect",
        "npc.spots",
        // pe-pcg (21)
        "geometry.compound",
        "geometry.convex",
        "geometry.ragdoll",
        "geometry.collision",
        "geometry.fit",
        "geometry.scatter",
        "geometry.instance",
        "geometry.interior",
        "geometry.pcg",
        "geometry.layer",
        "geometry.layers",
        "geometry.query",
        "geometry.sample",
        "geometry.random",
        "geometry.curve",
        "geometry.sweep",
        "geometry.polygon",
        "geometry.mesh",
        "geometry.generate",
        "geometry.inspect",
        "geometry.remove",
        // pe-ui (7)
        "ui.set",
        "ui.read",
        "ui.bindings",
        "ui.schema",
        "ui.transform",
        "ui.test",
        "ui.reload",
        // pe-modeler
        "model.build",
        "model.inspect",
        "model.camera",
        "model.parts",
        "model.export",
        // pe-fluid-studio
        "fluid.build",
        "fluid.inspect",
        "model.levels",
        "model.bake",
        "model.compare",
        "model.mesh",
        // pe-light-baker
        "scene.bake",
        "scene.bakes",
        // pe-importers (10 fab + 13 models)
        "fab.search",
        "fab.inspect",
        "fab.sellers",
        "fab.policy",
        "fab.files",
        "fab.acquire",
        "fab.sources",
        "fab.contents",
        "fab.import",
        "fab.credits",
        "models.preflight",
        "models.swap",
        "models.compatibility",
        "models.replace",
        "models.refinement",
        "models.prepare",
        "models.mesh",
        "models.inspect",
        "models.pose",
        "models.match",
        "models.character",
        "models.assemble",
        "models.cast",
        // pe-terrain (5)
        "terrain.plan",
        "terrain.build",
        "terrain.inspect",
        "terrain.remove",
        "terrain.sample3d",
    ] {
        assert!(
            seen.contains(op),
            "pe api missing Group B compiled plugin command {op}"
        );
    }
    for retired in [
        "terrain.landscape",
        "terrain.paint",
        "terrain.hole",
        "terrain.brush",
        "terrain.path",
    ] {
        assert!(
            !seen.contains(retired),
            "retired legacy 2.5D terrain op {retired} must not appear in pe api"
        );
    }

    // Verify plugin-enriched schemas propagate through `pe describe`.
    let nav_cfg = call(
        &tmp.0,
        None,
        "describe",
        Some(json!({"name": "navigation.configure"})),
    );
    let nav_fields = &nav_cfg["inputSchema"]["properties"]["value"]["properties"];
    assert_eq!(nav_fields["cell"]["minimum"], json!(0.05));
    assert_eq!(nav_fields["cell"]["maximum"], json!(64));
    for (name, key) in [
        ("expansionsPerTick", "maximum"),
        ("rebakePerTick", "maximum"),
        ("profiles", "maxProperties"),
        ("blockers", "maxItems"),
        ("links", "maxItems"),
    ] {
        assert!(
            nav_fields[name].is_object() && nav_fields[name].get(key).is_none(),
            "navigation.configure schema field {name} unexpectedly bounded on {key}"
        );
    }

    let prep = call(
        &tmp.0,
        None,
        "describe",
        Some(json!({"name": "models.prepare"})),
    );
    let cloth = &prep["inputSchema"]["properties"]["settings"]["properties"]["liveCloth"]["oneOf"];
    assert_eq!(cloth[0]["type"], json!("boolean"));
    for key in [
        "gravity",
        "wind",
        "drag",
        "lift",
        "damping",
        "stretchCompliance",
        "shearCompliance",
        "bendCompliance",
        "friction",
        "thickness",
        "substeps",
        "iterations",
        "maxStretchRatio",
        "colliders",
    ] {
        assert!(cloth[1]["properties"][key].is_object(), "missing liveCloth.{key}");
    }
    // Hair can also keep still.
    let hair = &prep["inputSchema"]["properties"]["settings"]["properties"]["liveGroom"]["oneOf"];
    for key in [
        "gravity",
        "wind",
        "drag",
        "damping",
        "friction",
        "thickness",
        "ftlDamping",
        "inertia",
        "maxHeadStep",
        "substeps",
        "colliders",
    ] {
        assert!(hair[1]["properties"][key].is_object(), "missing liveGroom.{key}");
    }
    let limit = |name: &str| {
        prep["inputSchema"]["properties"]["settings"]["properties"][name]["properties"]
            ["maxStreamBytes"]["maximum"]
            .clone()
    };
    assert_eq!(
        (limit("lodAdvice"), limit("coarseAllocation")),
        (json!(1u64 << 30), json!(1u64 << 30))
    );

    let mesh_desc = call(&tmp.0, None, "describe", Some(json!({"name": "models.mesh"})));
    assert!(
        mesh_desc["outputSchema"]["properties"]["rows"].is_object(),
        "models.mesh outputSchema enrichment missing"
    );

    // Search surfaces all migrated Group B commands end-to-end.
    for (query, want) in [
        ("rollback", "models.swap"),
        ("reload", "models.swap"),
        ("reload", "ui.reload"),
        ("blender", "models.prepare"),
        ("crowd steering", "navigation.configure"),
        ("pathfinding", "navigation.route"),
        ("fbik", "models.pose"),
        ("timeline", "sequence.create"),
        ("projected prediction", "network.open"),
    ] {
        let res = call(&tmp.0, None, "search", Some(json!({"query": query, "limit": 20})));
        let names: Vec<&str> = res["matches"]
            .as_array()
            .expect("matches array")
            .iter()
            .filter_map(|m| m["name"].as_str())
            .collect();
        assert!(
            names.contains(&want),
            "pe search {query:?} missing {want:?}; got {names:?}"
        );
    }

    // Live session smoke for migrated read commands across pe-ui, pe-importers, pe-navigation, pe-npc, pe-pcg.
    let project_dir = tmp.0.join("game");
    call(
        &tmp.0,
        None,
        "project.create",
        Some(json!({"path": project_dir, "template": "blank", "requestKey": "k-create"})),
    );
    let sess = call(
        &tmp.0,
        None,
        "session.open",
        Some(json!({"project": project_dir, "requestKey": "k-open"})),
    );
    let sid = sess["session"].as_str().expect("session id");

    for (op, args) in [
        ("ui.read", json!({})),
        ("ui.schema", json!({})),
        ("ui.bindings", json!({})),
        ("fab.policy", json!({})),
        ("fab.credits", json!({})),
        ("navigation.inspect", json!({})),
        ("npc.policy.inspect", json!({})),
        ("geometry.layers", json!({})),
    ] {
        let resp = call(&tmp.0, Some(sid), op, Some(args));
        assert!(resp.is_object(), "{op} returned non-object: {resp}");
    }
}

#[test]
fn navigation_npc_and_ui_sim_plugins_order_and_stay_dormant_on_blank_project() {
    register_all_18_plugins();

    let reg = world::plugin::global_sim_registry();
    let order: Vec<&'static str> = reg.iter().map(|p| p.id()).collect();
    let pos = |id: &str| {
        order
            .iter()
            .position(|&x| x == id)
            .unwrap_or_else(|| panic!("{id} missing from SimPlugin order {order:?}"))
    };
    assert!(
        pos("ocean") < pos("navigation") && pos("navigation") < pos("npc"),
        "expected ocean < navigation < npc in SimPlugin order: {order:?}"
    );
    let _ = pos("ui");

    // Dormancy check on blank project: none of the Group B sim plugins allocate state.
    let blank = engine::project::template("blank").unwrap();
    let module = engine::project::compile(&blank).unwrap();
    let mut run = engine::project::run(&blank, &module, 1, world::PLAYER_NONE).unwrap();
    run.advance(4).unwrap();
    for id in ["navigation", "npc", "ui"] {
        assert!(
            run.plugin_state(id).is_none(),
            "Group B SimPlugin {id} must stay dormant on a blank project"
        );
    }

    // Active co-execution check: ocean + navigation + npc + ui snapshot/restore deterministically.
    let mut active = engine::project::template("blank").unwrap();
    for id in ["ocean", "navigation", "npc", "ui"] {
        active.game.plugin_configs.insert(id.to_string(), json!({}));
    }
    let active_mod = engine::project::compile(&active).unwrap();
    let mut base = engine::project::run(&active, &active_mod, 7, world::PLAYER_NONE).unwrap();
    base.advance(10).unwrap();
    let base_digest = base.state.digest();

    let rec = base.recording();
    let mut replay = engine::project::run(&active, &active_mod, 7, world::PLAYER_NONE).unwrap();
    replay.restore(&rec).unwrap();
    assert_eq!(replay.state.digest(), base_digest);
}

#[test]
fn pcg_geometry_generate_and_interior_accept_material_instances() {
    register_all_18_plugins();

    let mut p = engine::project::template("blank").unwrap();
    let brick = engine::materials::presets(&json!({}))
        .unwrap()["materials"]["procedural_brick"]
        .clone();
    engine::materials::edit(
        &mut p,
        "material.set",
        &json!({"id": "brick_master", "material": brick}),
    )
    .unwrap();
    engine::materials::edit(
        &mut p,
        "material.instance",
        &json!({
            "id": "warm_brick",
            "instance": {
                "parent": "brick_master",
                "params": {"brick_color": "#b45238"}
            }
        }),
    )
    .unwrap();

    engine::author::patch(
        &mut p,
        "geometry.generate",
        &json!({
            "id": "wall_strip",
            "recipe": {
                "sweep": {
                    "curve": {"points": [[0, 0, 0], [4, 0, 0]]},
                    "profile": [[-0.2, 0], [0.2, 0], [0.2, 2], [-0.2, 2]],
                    "closedProfile": true,
                    "segments": 4
                },
                "appearance": { "material": "warm_brick" },
                "collision": false
            }
        }),
    )
    .unwrap();
    assert_eq!(
        p.by_id("wall_strip")
            .unwrap()
            .components
            .visual
            .as_ref()
            .unwrap()
            .material
            .as_deref(),
        Some("warm_brick")
    );

    engine::author::patch(
        &mut p,
        "geometry.interior",
        &json!({
            "id": "cottage",
            "blueprint": {
                "materials": {
                    "wall": { "material": "warm_brick", "roughness": 0.8 },
                    "floor": { "material": "brick_master" }
                },
                "floors": [{
                    "rooms": [{
                        "id": "hall",
                        "bounds": [0, 0, 6, 5],
                        "floorMaterial": "floor"
                    }]
                }]
            },
            "instantiate": { "id": "cottage_01", "at": [10, 0, 0] }
        }),
    )
    .unwrap();
    assert!(p.validate().is_ok(), "{:?}", p.issues());
    assert!(p.scene.entities.iter().any(|e| {
        e.id.starts_with("cottage_01")
            && e.components
                .visual
                .as_ref()
                .is_some_and(|v| v.uses("warm_brick") || v.uses("brick_master"))
    }));
}
