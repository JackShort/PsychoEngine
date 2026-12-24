use super::*;

fn fixture() -> (Workspace, Project) {
    let root = Workspace::new();
    let mut p = engine::project::template("blank").unwrap();
    for (name, color) in [("live", "#661122"), ("other", "#12aacc")] {
        let v = args(name, json!({"kind":"box","color":color}), json!({}));
        prepare(&root.0, &mut p, &v).unwrap();
    }
    (root, p)
}
fn derive(root: &Workspace, p: &mut Project, key: &str, parents: &[&str], color: &str) {
    let mut data = args(key, json!({"kind":"box","color":color}), json!({}));
    data["derivedFrom"] = Value::Array(
        parents
            .iter()
            .map(|k| json!({"id":k,"digest":p.assets[*k].digest}))
            .collect(),
    );
    prepare(&root.0, p, &data).unwrap();
}
fn refused(root: &Workspace, p: &mut Project, a: &Value) {
    let original = p.clone();
    let preview = compatibility(&root.0, p, "rev", a).unwrap();
    assert_eq!(preview["compatible"], false);
    assert!(
        preview["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["code"] == "invalid_source_chain"),
        "{preview}"
    );
    assert!(replace(&root.0, p, a).is_err());
    assert_eq!(*p, original);
}
fn apply(root: &Workspace, p: &mut Project, a: &Value) -> Value {
    let preview = compatibility(&root.0, p, "rev", a).unwrap();
    assert_eq!(preview["compatible"], true, "{preview}");
    let result = replace(&root.0, p, a).unwrap();
    assert_eq!(preview["preservedSources"], result["preservedSources"]);
    assert_eq!(preview["nextDigest"], result["nextDigest"]);
    result
}

#[test]
fn partial_replacement_preserves_grants_and_is_idempotent() {
    let (root, mut initial) = fixture();
    initial.assets.get_mut("other").unwrap().distribute = false;
    actor(&mut initial, "live");
    for mode in ["materials", "textures", "mesh", "animations"] {
        let mut p = initial.clone();
        let a = json!({"id":"live","replacement":"other","mode":mode});
        let report = apply(&root, &mut p, &a);
        let alias = report["preservedSources"]["live"].as_str().unwrap();
        assert_eq!(p.assets[alias], initial.assets["live"]);
        assert!(assets::users(&p, alias).is_empty());
        assert_eq!(p.assets["other"], initial.assets["other"]);
        assert!(!p.assets["live"].distribute);
        let pins = p.assets["live"].settings["inputs"].as_array().unwrap();
        assert!(pins.iter().any(|i| i["id"] == alias));
        assert!(pins.iter().all(|i| i["id"] != "live"));
        let once = p.clone();
        apply(&root, &mut p, &a);
        assert_eq!(p, once);
        refused(&root, &mut p, &json!({"id":alias,"replacement":"other"}));
    }
}

/// Two models with a skeleton, of which `live` is pinned.
fn rigged() -> (Workspace, Project) {
    let root = Workspace::new();
    let mut p = engine::project::template("blank").unwrap();
    for (name, color) in [("live", "#661122"), ("other", "#12aacc")] {
        let shape = json!({"kind":"capsule","size":[0.45,2,0.45],"color":color});
        prepare(&root.0, &mut p, &args(name, shape, json!({"rig":{"type":"chain","segments":4}}))).unwrap();
    }
    pin(&root, &mut p, "live");
    (root, p)
}
fn pin(root: &Workspace, p: &mut Project, key: &str) {
    pose_binding::bind(&root.0, p, &json!({"asset":key})).unwrap();
}
fn pinned(p: &Project, key: &str) -> bool {
    pose_binding::inspect(p, "rev", &json!({"asset":key})).unwrap()["binding"]["bound"] == true
}

#[test]
fn replacing_a_pinned_model_pins_the_result_or_reports_the_lost_pin() {
    let (root, initial) = rigged();
    for mode in ["all", "materials", "textures", "mesh", "animations"] {
        let mut a = json!({"id":"live","replacement":"other","mode":mode});
        let mut p = initial.clone();
        let report = apply(&root, &mut p, &a);
        assert_eq!(report["binding"]["dropped"], true, "{mode}: {report}");
        assert!(!pinned(&p, "live"));

        a["rebind"] = json!(true);
        let mut p = initial.clone();
        let report = apply(&root, &mut p, &a);
        assert_eq!(report["binding"]["stale"], false, "{mode}: {report}");
        assert_eq!(report["binding"]["lostNodes"], json!([]));
        assert_eq!(report["binding"]["sourceDigest"], report["nextDigest"]);
        assert!(pinned(&p, "live") && !pinned(&p, "other"));
        let once = p.clone();
        apply(&root, &mut p, &a);
        assert_eq!(p, once);
    }
    // A complete donor hands its own pin on.
    let mut p = initial.clone();
    pin(&root, &mut p, "other");
    let a = json!({"id":"live","replacement":"other"});
    let report = apply(&root, &mut p, &a);
    assert_eq!(report["binding"]["bound"], true, "{report}");
    assert!(pinned(&p, "live"));
    // Nothing to report where no pin was involved.
    let (root, mut p) = fixture();
    assert!(apply(&root, &mut p, &a).get("binding").is_none());
}

#[test]
fn a_fab_import_onto_a_pinned_model_pins_the_result_or_reports_the_lost_pin() {
    let (root, initial) = rigged();
    use crate::model::pipeline::tests::{animated_panel, glb};
    let raw = glb(animated_panel(false));
    let hash = world::digest(&raw);
    let file = engine::provenance::source(&root.0, &hash).unwrap();
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, &raw).unwrap();
    let meta = json!({"digest":hash,"provider":"Fab","free":true,"bytes":raw.len(),"file":"panel.glb",
        "uid":"test","license":"CC0","seller":"Test"});
    fs::write(file.with_file_name("source.json"), meta.to_string()).unwrap();
    let mut a = json!({"id":"live","digest":hash,"kind":"model"});
    let mut p = initial.clone();
    let result = engine::surfaces::import(&root.0, &mut p, &a).unwrap();
    assert_eq!(result["binding"]["dropped"], true, "{result}");
    assert!(!pinned(&p, "live"));
    a["rebind"] = json!(true);
    let mut p = initial.clone();
    let result = engine::surfaces::import(&root.0, &mut p, &a).unwrap();
    assert_eq!(result["binding"]["stale"], false, "{result}");
    assert!(result["binding"]["lostNodes"].as_array().is_some_and(|names| !names.is_empty()));
    assert!(result["asset"]["settings"].get("poseBinding").is_none());
    assert!(pinned(&p, "live"));
}

#[test]
fn prepare_and_assemble_never_overwrite_a_pinned_model() {
    let (root, mut p) = rigged();
    let before = p.clone();
    let again = args("live", json!({"kind":"box"}), json!({}));
    let refused = prepare(&root.0, &mut p, &again).unwrap_err().to_string();
    assert!(refused.contains("models.replace"), "{refused}");
    let again = json!({"id":"live","source":"other"});
    let refused = character::assemble(&root.0, &mut p, &again).unwrap_err().to_string();
    assert!(refused.contains("models.replace"), "{refused}");
    assert_eq!(p, before);
}

#[test]
fn derivative_adoption_freezes_only_shared_branches_and_retains_donor_records() {
    let (root, mut p) = fixture();
    derive(&root, &mut p, "middle", &["live"], "#365992");
    derive(
        &root,
        &mut p,
        "donor",
        &["live", "middle", "other"],
        "#113355",
    );
    actor(&mut p, "live");
    let initial = p.clone();
    let a = json!({"id":"live","replacement":"donor"});
    let out = apply(&root, &mut p, &a);
    let aliases = &out["preservedSources"];
    assert_eq!(aliases.as_object().unwrap().len(), 2);
    let stable = aliases["live"].as_str().unwrap();
    let middle = aliases["middle"].as_str().unwrap();
    assert_eq!(p.assets[stable], initial.assets["live"]);
    assert!(
        p.assets[middle].settings["inputs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["id"] == stable)
    );
    assert_eq!(p.assets["live"].digest, initial.assets["donor"].digest);
    for source in ["donor", "middle", "other"] {
        assert_eq!(p.assets[source], initial.assets[source]);
    }
    assert_eq!(out["staleInactiveInputs"], json!(["donor", "middle"]));
    let once = p.clone();
    apply(&root, &mut p, &a);
    assert_eq!(p, once);
    // A distinct next generation retains only its direct prior version.
    derive(&root, &mut p, "next", &["live"], "#115599");
    let follow = apply(&root, &mut p, &json!({"id":"live","replacement":"next"}));
    assert_eq!(follow["preservedSources"].as_object().unwrap().len(), 1);
    let retained = follow["preservedSources"]["live"].as_str().unwrap();
    assert_eq!(p.assets[retained], once.assets["live"]);
    assert_eq!(p.assets.len(), initial.assets.len() + 4);
}

#[test]
fn rejects_cycles_missing_stale_tampered_grants_and_collisions_before_publication() {
    let (root, mut initial) = fixture();
    derive(&root, &mut initial, "middle", &["live"], "#456912");
    derive(&root, &mut initial, "donor", &["middle"], "#849633");
    let a = json!({"id":"live","replacement":"donor"});
    let mut cycle = initial.clone();
    let back = json!({"id":"donor","digest":cycle.assets["donor"].digest,"license":"Test fixture","author":"Test","distribute":true});
    cycle.assets.get_mut("middle").unwrap().settings["inputs"][1] = back;
    refused(&root, &mut cycle, &a);
    for field in ["digest", "author", "license", "distribute", "id"] {
        let mut p = initial.clone();
        p.assets.get_mut("donor").unwrap().settings["inputs"][1][field] = json!("bad");
        refused(&root, &mut p, &a);
    }
    let mut widened = initial.clone();
    widened.assets.get_mut("middle").unwrap().distribute = false;
    widened.assets.get_mut("donor").unwrap().settings["inputs"][1]["distribute"] = json!(false);
    refused(&root, &mut widened, &a);
    let mut collision = initial.clone();
    let proposed = compatibility(&root.0, &initial, "rev", &a).unwrap();
    let name = proposed["preservedSources"]["live"].as_str().unwrap();
    collision
        .assets
        .insert(name.into(), initial.assets["other"].clone());
    refused(&root, &mut collision, &a);
}

#[test]
fn rejects_self_and_indirect_cycles_even_with_identical_bytes_and_valid_grants() {
    let (root, initial) = fixture();
    for parent in ["donor", "middle"] {
        let mut p = initial.clone();
        for (name, target) in [("donor", parent), ("middle", "donor")] {
            let mut record = p.assets["other"].clone();
            record.settings["inputs"] = json!([{"id":target,"digest":record.digest,"author":record.author,"license":record.license,"distribute":true}]);
            p.assets.insert(name.into(), record);
        }
        let a = json!({"id":"live","replacement":"donor"});
        let out = compatibility(&root.0, &p, "rev", &a).unwrap();
        assert!(
            out["issues"][0]["message"]
                .as_str()
                .unwrap()
                .contains("cyclic source graph"),
            "{out}"
        );
        refused(&root, &mut p, &a);
    }
}

#[test]
fn verifies_inactive_source_bytes_before_adoption() {
    let (root, mut p) = fixture();
    derive(&root, &mut p, "donor", &["other"], "#dd3413");
    let missing = world::digest(b"not available");
    let upstream = p.assets.get_mut("other").unwrap();
    upstream.digest = missing.clone();
    upstream.source = assets::source_name(&missing, &upstream.format);
    p.assets.get_mut("donor").unwrap().settings["inputs"][1]["digest"] = json!(missing);
    assets::validate(&p).unwrap();
    let a = json!({"id":"live","replacement":"donor"});
    let out = compatibility(&root.0, &p, "rev", &a).unwrap();
    assert!(
        out["issues"][0]["message"]
            .as_str()
            .unwrap()
            .contains("verify model source"),
        "{out}"
    );
    refused(&root, &mut p, &a);
}

#[test]
fn refuses_to_strand_active_transitive_dependents() {
    let (root, mut p) = fixture();
    derive(&root, &mut p, "middle", &["live"], "#456912");
    derive(&root, &mut p, "visible", &["middle"], "#849633");
    actor(&mut p, "visible");
    refused(&root, &mut p, &json!({"id":"live","replacement":"other"}));
    refused(
        &root,
        &mut p,
        &json!({"id":"live","replacement":"middle","mode":"materials"}),
    );
}

#[test]
fn same_byte_derived_replacement_still_archives_its_source() {
    let (root, mut p) = fixture();
    let mut duplicate = p.assets["live"].clone();
    let mut sources = Inputs::default();
    sources.read(&p, "live").unwrap();
    sources.record(&p, &mut duplicate.settings).unwrap();
    p.assets.insert("identical".into(), duplicate);
    let a = json!({"id":"live","replacement":"identical"});
    let report = apply(&root, &mut p, &a);
    assert_eq!(report["nextDigest"], report["digest"]);
    assert!(report["preservedSources"]["live"].is_string());
    let saved = p.clone();
    apply(&root, &mut p, &a);
    assert_eq!(p, saved);
}

#[test]
fn shared_validator_guards_aliases_activation_cleanup_and_rollback() {
    let (root, mut p) = fixture();
    derive(&root, &mut p, "donor", &["live"], "#12b423");
    let before = p.clone();
    let out = apply(&root, &mut p, &json!({"id":"live","replacement":"donor"}));
    let source = out["preservedSources"]["live"].as_str().unwrap();
    let restored: Project = serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
    assets::validate(&restored).unwrap();
    let mut overwrite = p.clone();
    overwrite.assets.get_mut(source).unwrap().settings["report"]["remark"] = json!("changed");
    assert!(assets::validate(&overwrite).is_err());
    let mut missing = p.clone();
    missing.assets.remove(source);
    assert!(assets::validate(&missing).is_err());
    let mut stale = p.clone();
    actor(&mut stale, "donor");
    assert!(assets::validate(&stale).is_err());
    let mut cleanup = p;
    cleanup
        .assets
        .insert("live".into(), before.assets["other"].clone());
    cleanup.assets.remove(source);
    assets::validate(&cleanup).unwrap();
    assets::validate(&before).unwrap();
}

#[test]
fn preserves_indirect_pins_on_later_writes_and_reports_stale_descendants() {
    let (root, mut p) = fixture();
    derive(&root, &mut p, "middle", &["live"], "#446622");
    derive(&root, &mut p, "donor", &["middle"], "#226643");
    derive(&root, &mut p, "child", &["donor"], "#518924");
    let result = apply(&root, &mut p, &json!({"id":"middle","replacement":"donor"}));
    assert_eq!(result["staleInactiveInputs"], json!(["child", "donor"]));
    let alias = result["preservedSources"]["middle"].as_str().unwrap();
    assert_eq!(p.assets[alias].settings["inputs"][1]["id"], "live");
    p.assets.insert("live".into(), p.assets["other"].clone());
    assert!(assets::validate(&p).is_err());
}

#[test]
fn never_overcommits_archive_slots() {
    let (root, mut p) = fixture();
    p.game.budgets = Some(serde_json::from_value(json!({"profile": "web"})).unwrap());
    for n in p.assets.len()..1024 {
        p.assets
            .insert(format!("model.{n}"), p.assets["other"].clone());
    }
    assets::validate(&p).unwrap();
    let before = p.clone();
    let a = json!({"id":"live","replacement":"other","mode":"materials"});
    let out = compatibility(&root.0, &p, "rev", &a).unwrap();
    assert_eq!(out["compatible"], false);
    assert!(
        out["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["code"] == "asset_budget")
    );
    assert!(replace(&root.0, &mut p, &a).is_err());
    assert_eq!(p, before);
}

/// A pin from before clips were packed keeps its poses in the simulation and
/// in the picture when the project is opened and exported. Only binding again
/// changes them, and then both read the same packed clips.
#[test]
fn an_old_pin_stays_exact_until_it_is_bound_again() {
    use art::visual::{Pose, Stream};
    use world::visual::bones::{self, asset::FIELD};
    let root = Workspace::new();
    let mut p = engine::project::template("blank").unwrap();
    let times: Vec<f32> = (0..=60).map(|k| k as f32 / 30.).collect();
    let bend = |speed: f32| -> Vec<[f32; 4]> {
        times.iter().map(|t| art::Quat::from_rotation_x((t * speed).sin() * 0.4).to_array()).collect()
    };
    let channel = |node: &str, speed| json!({"node":node,"path":"rotation","times":times,"values":bend(speed)});
    let shape = json!({"kind":"capsule","size":[0.45,2,0.45],"color":"#661122"});
    let settings = json!({"rig":{"type":"chain","segments":4},
        "animations":[{"name":"sway","channels":[channel("#1", 3.), channel("#2", 5.)]}]});
    prepare(&root.0, &mut p, &args("live", shape, settings)).unwrap();
    actor(&mut p, "live");
    let source = engine::importers::imported_mesh(&root.0, &p.assets["live"]).unwrap();
    let (mesh, _) = source.mesh_ids();
    let (rig, keys) = (&source.model.rig, &source.stream.keys);
    let old = bones::asset::encode(&p.assets["live"], &mesh, rig, keys, source.model.correction).unwrap();
    assert_eq!(old["version"], 1);
    p.assets.get_mut("live").unwrap().settings[FIELD] = old.clone();

    let poses = |p: &Project| {
        let out = engine::project::strip_world(p, &root.0).unwrap();
        let (rig, tracks, _) = bones::binding(&out.assets["live"], &mut 0).unwrap();
        let models = crate::model::pipeline::bundle::for_project(&root.0, p).unwrap().models;
        let (mut catalog, mut base) = (Default::default(), Stream::default());
        art::visual::compile(p, &Default::default(), models, &mut catalog, &mut base).unwrap();
        let model = catalog.models.iter().find(|m| m.source == "live").unwrap();
        assert_eq!(model.mesh_id, mesh);
        let (mut simulated, mut drawn) = (Pose::default(), Pose::default());
        let mut all = vec![];
        for k in 0..40 {
            let t = k as f32 * 0.047;
            rig.sample(&tracks, Some(0), t, true, &mut simulated);
            model.rig.sample(base.tracks(), Some(0), t, true, &mut drawn);
            assert_eq!(simulated.world, drawn.world, "the picture shows what the simulation reads");
            all.push(simulated.world.clone());
        }
        (out.assets["live"].settings[FIELD].clone(), all)
    };
    let mut pose = Pose::default();
    let (kept, before) = poses(&p);
    assert_eq!(kept, old);
    for (k, world) in before.iter().enumerate() {
        rig.sample(keys, Some(0), k as f32 * 0.047, true, &mut pose);
        assert_eq!(&pose.world, world);
    }

    let row = pose_binding::bind(&root.0, &mut p, &json!({"asset":"live"})).unwrap();
    assert_eq!(row["packed"], json!(true), "{row}");
    let (fresh, after) = poses(&p);
    assert_eq!((&fresh["version"], &fresh["rigId"]), (&json!(2), &old["rigId"]));
    assert_ne!(before, after);
    for (x, y) in before.iter().flatten().zip(after.iter().flatten()) {
        assert!(x.abs_diff_eq(*y, 1e-3));
    }

    // The author can ask for exact keys, and then a pin holds them again.
    p.assets.get_mut("live").unwrap().settings["clipPrecision"] = json!("exact");
    let row = pose_binding::bind(&root.0, &mut p, &json!({"asset":"live"})).unwrap();
    assert_eq!(row["packed"], json!(false));
    assert_eq!(p.assets["live"].settings[FIELD], old);
    p.assets.get_mut("live").unwrap().settings["clipPrecision"] = json!("about right");
    assert!(assets::validate(&p).unwrap_err().to_string().contains("model live: clipPrecision expects"));
}
