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
