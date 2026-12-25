//! What agents are told, checked with every plugin loaded: each edit that
//! `scene.patch` lists runs as its example shows, and each command that a
//! guide names exists.
use engine::{
    error::message,
    ops, project,
    registry::{self, GUIDE_SECTIONS, OPS, guide_text},
    service::Service,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

fn register() {
    pe_ocean::register_all();
    pe_atmosphere::register_all();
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

#[test]
fn every_edit_a_plugin_adds_is_described_and_its_example_runs() {
    register();
    let root = std::env::temp_dir().join(format!("pe-edits-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let root = project::canonical(root).unwrap();
    let mut service = Service::local();
    service.state = root.join("state");
    let path = root.join("game");
    service.call("project.create", json!({"path":path,"template":"blank","id":"edits","key":"new"})).unwrap();
    let opened = service.call("session.open", json!({"project":path,"key":"open"})).unwrap();
    // What an example edits has to be there first.
    let before = BTreeMap::from([("geometry.remove", "geometry.generate"), ("npc.policy.remove", "npc.policy.set"), ("terrain.remove", "terrain.build")]);
    // What only a larger project has. The example has to get as far as
    // looking for it. The last policy leaves settings that need agents.
    let absent = BTreeMap::from([("geometry.pcg", "unknown prefab"), ("npc.policy.remove", "requires at least one profile")]);
    let described = service.call("describe", json!({"name":"scene.patch"})).unwrap();
    let mut failed = vec![];
    for row in described["operations"].as_array().unwrap() {
        let name = row["op"].as_str().unwrap();
        if OPS.contains(&name) {
            continue;
        }
        assert!(row["fields"].is_object() && row["example"]["op"] == name, "{row}");
        let first = before.get(name).map(|n| n.to_string()).or(name.strip_suffix(".clear").map(|n| format!("{n}.configure")));
        let mut list: Vec<Value> = first.iter().map(|n| ops::get(n).unwrap().example()).collect();
        list.push(row["example"].clone());
        let out = service.call("scene.plan", json!({"session":opened["session"],"base":opened["revision"],"ops":list}));
        match (out.map_err(|e| message("scene.plan", &e).to_string()), absent.get(name)) {
            (Ok(_), None) => {}
            (Err(e), Some(part)) if e.contains(part) => {}
            (out, _) => failed.push(format!("{name}: {out:?}")),
        }
    }
    std::fs::remove_dir_all(root).unwrap();
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// `scene.patch` offers what plugins declare, so a declaration that no handler
/// stands behind, or a handler that nobody hears of, is a mistake.
#[test]
fn plugins_handle_the_edits_they_declare_and_no_others() {
    register();
    let plugins = engine::plugin::global_author_registry();
    let mut wrong = vec![];
    let mut declared = 0;
    let blank = project::template("blank").unwrap();
    for def in plugins.commands().iter().filter(|c| c.effect == "edit") {
        let step = json!({"op":def.name});
        let handled = plugins.iter().any(|plugin| {
            let mut p = blank.clone();
            plugin.patch_op(def.name, &step, &mut p).is_some() || plugin.patch_op_value(def.name, &step, &mut p).is_some()
        });
        let told = plugins.commands().patches(def.name);
        declared += usize::from(told);
        if handled != told {
            wrong.push(format!("{} (declared {told}, handled {handled})", def.name));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert!(declared > 30, "only {declared}");
}

#[test]
fn every_command_a_guide_names_exists() {
    register();
    // Fields and script values that start like a command.
    const FIELDS: &[&str] = &[
        "animation.constraints", "animation.expressions", "animation.fbik", "animation.graph", "animation.ik",
        "animation.layers", "animation.locomotion", "animation.look", "animation.morphs", "animation.ragdoll",
        "animation.write", "component.Emitter", "fab.accept", "film.direct.shots", "geometry.visuals.clusterAdvice", "grade.stops",
        "grade.whiteBalance", "material.params", "material.vertex", "terrain.paths", "view.depthOfField.anchors.suggestion", "water.surface",
    ];
    // What a script calls on studio().
    let studio = include_str!("../../engine/src/preview.psy");
    let helper = |name: &str| {
        name.split_once('.').is_some_and(|(object, method)| {
            matches!(object, "film" | "scene" | "render")
                && [format!("{method}:"), format!("{method},"), format!("function {method}(")].iter().any(|s| studio.contains(s))
        })
    };
    let known: BTreeSet<&str> = registry::all_commands().iter().map(|c| c.name).chain(registry::all_ops()).collect();
    let domains: BTreeSet<&str> = known.iter().filter_map(|n| n.split('.').next()).collect();
    let mut wrong = BTreeSet::new();
    for topic in GUIDE_SECTIONS.iter().copied().chain(["psychoengine", "directing", "diagnostics", "preview", "model"]) {
        let text = guide_text(topic).unwrap_or_else(|| panic!("no guide {topic}"));
        for word in text.split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '.' | '_' | '/')) {
            let word = word.trim_matches('.');
            let Some((domain, _)) = word.split_once('.') else { continue };
            let file = word.contains('/') || word.ends_with(".md") || word.ends_with(".json");
            if file || ["game.", "play.", "ui.game."].iter().any(|s| word.starts_with(s)) || !domains.contains(domain) {
                continue;
            }
            if !known.contains(word) && !FIELDS.contains(&word) && !helper(word) {
                wrong.insert(format!("{topic}: {word}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn a_search_for_modeling_finds_the_modeler() {
    register();
    let search = |q: &str| -> Vec<String> {
        let found = registry::search(&json!({"query":q})).unwrap();
        found["matches"].as_array().unwrap().iter().map(|m| m["name"].as_str().unwrap().to_owned()).collect()
    };
    for q in ["make a 3d model", "model a chair", "model an owl", "modeling", "bevel", "create furniture"] {
        let names = search(q);
        for want in ["model.build", "model"] {
            assert!(names.iter().any(|n| n == want), "{q:?} misses {want}: {names:?}");
        }
    }
    assert_eq!(search("make a 3d model")[0], "model.build");
    for (q, want) in [("rollback", "models.swap"), ("reload", "ui.reload"), ("timeline", "sequence.create"), ("import a gltf", "models.prepare")] {
        assert!(search(q).iter().any(|n| n == want), "{q:?} misses {want}");
    }
}
