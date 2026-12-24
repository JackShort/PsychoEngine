//! Recipes that name a material of the project, through the real commands.
use super::tests::{Lab, code};
use super::*;
use engine::error::message;

const TANK: &str = r##"
const hull = material("hull", { shared: "painted_steel" })
part("tank", box(1, 1, 2), { material: hull })
part("cap", cylinder(0.2, 0.1).on([0, 1, 0]), { material: material("brass") })
part("foot", box(0.2, 0.2, 0.2).paint(hull, "top").on([2, 0, 0]), { material: "brass", parent: null })
"##;

fn paint(lab: &Lab, id: &str, color: &str) {
    let ops = json!([{"op":"material.set","id":id,"material":{"color":color,"roughness":0.3,"metallic":0.0}}]);
    lab.put("scene.patch", json!({"base":lab.head(),"ops":ops})).unwrap();
}
fn lab() -> Lab {
    let lab = Lab::new();
    paint(&lab, "painted_steel", "#2c5f8f");
    lab
}
fn told(out: &Value) -> String {
    format!("{} {}", out["notices"], out["report"]["findings"])
}
/// What each slot of the cooked model draws, and its texture coordinates.
fn slots(lab: &Lab, id: &str) -> Vec<(String, Option<String>, [f32; 4])> {
    // A game holds only the models that its scene shows.
    let mut p = lab.project();
    let ops = json!([{"op":"create","id":"seen","at":[0, 0, 0],"components":{"Visual":{"kind":"model","asset":id}}}]);
    engine::author::patch(&mut p, "scene.patch", &json!({"ops":ops})).unwrap();
    let package = pe_importers::model::pipeline::for_project(&lab.project_root(), &p).unwrap();
    let model = &package.models.get(id).unwrap().model;
    let of = |p: &art::visual::Piece| (p.material_name.clone().unwrap_or_default(), p.material.material_ref.clone(), p.material.color);
    model.pieces.iter().map(of).collect()
}

#[test]
fn a_model_uses_the_projects_material_and_follows_it() {
    let lab = lab();
    let out = lab.build(json!({"id":"tank","source":TANK,"quality":"draft","views":["hero"]})).unwrap();
    assert_eq!(out["shared"], json!({"hull":"painted_steel"}));
    assert!(told(&out).contains("stand-in"), "{out:#}");
    let all = slots(&lab, "tank");
    for (name, id, color) in &all {
        assert_eq!(id.as_deref(), (name == "hull").then_some("painted_steel"), "{all:?}");
        assert!(name != "hull" || *color == [1.; 4]);
    }
    assert!(all.iter().filter(|s| s.0 == "hull").count() >= 2, "{all:?}");
    assert_eq!(lab.look(json!({"id":"tank"}))["shared"]["hull"], "painted_steel");

    // Another colour changes no byte of the model, but its pictures.
    let picture = || std::fs::read(lab.look(json!({"id":"tank","views":["front"]}))["previews"][0].as_str().unwrap()).unwrap();
    let (blue, asset) = (picture(), lab.project().assets["tank"].clone());
    paint(&lab, "painted_steel", "#8f2c2c");
    assert_eq!(lab.project().assets["tank"].digest, asset.digest);
    assert_ne!(picture(), blue);
    // A new build keeps the binding, and an edit elsewhere too.
    lab.build(json!({"id":"tank","views":[]})).unwrap();
    assert_eq!((lab.project().assets["tank"].digest.clone(), slots(&lab, "tank")), (asset.digest, all));
    let source = TANK.replace("cylinder(0.2, 0.1)", "cylinder(0.3, 0.1)");
    lab.build(json!({"id":"tank","source":source,"views":[]})).unwrap();
    assert!(slots(&lab, "tank").iter().any(|s| s.1.as_deref() == Some("painted_steel")));
    // It can not be removed under a model that wears it.
    assert!(lab.put("scene.patch", json!({"base":lab.head(),"ops":[{"op":"material.remove","id":"painted_steel"}]})).is_err());
}

#[test]
fn an_instance_binds_and_an_unknown_name_is_explained() {
    let lab = lab();
    let ops = json!([{"op":"material.instance","id":"rusty_steel","instance":{"parent":"painted_steel","roughness":0.9}}]);
    lab.put("scene.patch", json!({"base":lab.head(),"ops":ops})).unwrap();
    lab.build(json!({"id":"tank","source":TANK.replace("painted_steel", "rusty_steel"),"quality":"draft","views":[]})).unwrap();
    assert!(slots(&lab, "tank").iter().any(|s| s.1.as_deref() == Some("rusty_steel")));

    let e = lab.build(json!({"id":"other","source":TANK.replace("painted_steel", "painted_stel"),"views":[]})).unwrap_err();
    assert_eq!(code(&e), "unknown_shared_material");
    let e = message("model.build", &e);
    assert_eq!(e["known"], json!(["painted_steel", "rusty_steel"]));
    assert!(e["fix"].as_str().unwrap().contains("shared: \"painted_steel\""), "{e}");
    assert!(!lab.project().assets.contains_key("other"));
    // Before anything was made, the way to make one.
    let e = Lab::new().build(json!({"id":"tank","source":TANK,"views":[]})).unwrap_err();
    assert!(message("model.build", &e)["fix"].as_str().unwrap().contains("material.set"));
}

#[test]
fn a_material_that_is_gone_is_a_finding() {
    let ours = lab();
    // One branch builds the model while the other removes its material.
    let theirs = ours.peer();
    ours.build(json!({"id":"tank","source":TANK,"quality":"draft","views":[]})).unwrap();
    theirs.put("scene.patch", json!({"base":theirs.head(),"ops":[{"op":"material.remove","id":"painted_steel"}]})).unwrap();
    ours.put("branch.merge", json!({"base":ours.head(),"from":theirs.branch()})).unwrap();
    assert!(!ours.project().materials.contains_key("painted_steel"));

    let seen = ours.look(json!({"id":"tank","views":["hero"]}));
    assert_eq!(seen["findings"][0]["code"], "shared_material_missing", "{seen:#}");
    let out = ours.build(json!({"id":"tank","views":[]})).unwrap();
    assert!(told(&out).contains("shared_material_missing") && out["report"]["ok"] == false, "{out:#}");
    let out = ours.put("model.export", json!({"id":"tank","path":"dist/tank.glb"})).unwrap();
    assert_eq!(out["findings"][0]["code"], "shared_material_missing");
}

#[test]
fn a_merge_joins_it_like_any_other_setting() {
    let ours = lab();
    paint(&ours, "bare_steel", "#a0a0a0");
    ours.build(json!({"id":"tank","source":TANK,"quality":"draft","views":[]})).unwrap();
    let theirs = ours.peer();
    // One side changes the material, the other a part that wears it.
    ours.build(json!({"id":"tank","source":TANK.replace("painted_steel", "bare_steel"),"views":[]})).unwrap();
    theirs.build(json!({"id":"tank","source":TANK.replace("box(1, 1, 2)", "box(1, 1, 3)"),"views":[]})).unwrap();
    ours.put("branch.merge", json!({"base":ours.head(),"from":theirs.branch()})).unwrap();
    let record = stored(&ours.project(), "tank", "head").unwrap();
    assert_eq!(record.shared["hull"], "bare_steel");
    assert_eq!(record.find("tank").unwrap().size()[2], 3.);
    assert!(slots(&ours, "tank").iter().all(|s| s.1.is_none() || s.1.as_deref() == Some("bare_steel")));
    assert!(slots(&ours, "tank").iter().any(|s| s.1.is_some()));
}

#[test]
fn an_exported_file_has_a_plain_version() {
    let lab = lab();
    lab.build(json!({"id":"tank","source":TANK,"quality":"draft","views":[]})).unwrap();
    let out = lab.put("model.export", json!({"id":"tank","path":"dist/tank.glb"})).unwrap();
    assert!(out["notices"][0].as_str().unwrap().contains("plain version"), "{out:#}");
    let file = std::fs::read(lab.project_root().join("dist/tank.glb")).unwrap();
    let n = u32::from_le_bytes(file[12..16].try_into().unwrap()) as usize;
    let doc: Value = serde_json::from_slice(&file[20..20 + n]).unwrap();
    let hull = doc["materials"].as_array().unwrap().iter().find(|m| m["name"] == "hull").unwrap();
    let color = &hull["pbrMetallicRoughness"]["baseColorFactor"];
    assert!(color[2].as_f64().unwrap() > color[0].as_f64().unwrap() * 2., "{hull}");
    assert!((hull["pbrMetallicRoughness"]["roughnessFactor"].as_f64().unwrap() - 0.3).abs() < 1e-3, "{hull}");
}

#[test]
fn the_guide_shows_a_recipe_that_works() {
    let text = guide::read("model materials").unwrap();
    let start = text.find("const hull = material(\"hull\", { shared:").unwrap();
    let source = &text[start..start + text[start..].find("```").unwrap()];
    let out = lab().build(json!({"id":"tank","source":source,"quality":"draft","views":[]})).unwrap();
    assert_eq!((out["shared"]["hull"].as_str(), out["report"]["ok"].as_bool()), (Some("painted_steel"), Some(true)), "{out:#}");
}
