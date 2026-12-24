//! Exported files, read back by the engine's own importer.
use super::tests::{Lab, code};
use super::*;
use crate::kernel::glb::{Severity, validate};

fn json_of(file: &[u8]) -> Value {
    let n = u32::from_le_bytes(file[12..16].try_into().unwrap()) as usize;
    serde_json::from_slice(&file[20..20 + n]).unwrap()
}
fn check(file: &[u8]) {
    let bad: Vec<_> = validate(file).into_iter().filter(|i| i.severity != Severity::Information).collect();
    assert!(bad.is_empty(), "{bad:#?}");
}

#[test]
fn a_model_with_joints_textures_and_a_clip_opens_elsewhere() {
    let lab = Lab::new();
    let lamp = include_str!("../recipes/lamp.psy");
    lab.build(json!({"id":"lamp","source":lamp,"quality":"draft","views":[]})).unwrap();
    let out = lab.put("model.export", json!({"id":"lamp","path":"dist/models/lamp.glb"})).unwrap();
    println!("{out:#}");
    let file = std::fs::read(lab.project_root().join("dist/models/lamp.glb")).unwrap();
    assert_eq!(out["bytes"], file.len());
    check(&file);
    let doc = json_of(&file);
    let record = stored(&lab.project(), "lamp", "head").unwrap();
    let names: Vec<&str> = doc["nodes"].as_array().unwrap().iter().map(|n| n["name"].as_str().unwrap()).collect();
    for p in &record.parts {
        assert!(names.contains(&p.name.as_str()));
        let node = &doc["nodes"][names.iter().position(|n| *n == p.name).unwrap()];
        assert_eq!(node["extras"]["joint"].is_object(), p.joint.is_some(), "{node}");
    }
    assert!(doc["images"].as_array().unwrap().len() >= 3);
    assert!(!String::from_utf8_lossy(&file).contains("params("), "the recipe stays at home");
    // The engine reads it as it would read anybody's file.
    let (_, report) = pe_importers::model::pipeline::import_local("lamp.glb", &file, &json!({"mergeStatic":false})).unwrap();
    println!("{report}");

    // The same model again is the same file. Another one is not written over it.
    lab.put("model.export", json!({"id":"lamp","path":"dist/models/lamp.glb"})).unwrap();
    let old = lab.head();
    lab.build(json!({"id":"lamp","source":"part(\"cube\", box(1, 1, 1))","quality":"draft","views":[]})).unwrap();
    let e = lab.put("model.export", json!({"id":"lamp","path":"dist/models/lamp.glb"})).unwrap_err();
    assert_eq!(code(&e), "export_exists");
    // An old revision gives the old model, byte for byte.
    let again = lab.put("model.export", json!({"id":"lamp","path":"dist/old.glb","revision":old})).unwrap();
    assert_eq!(again["digest"], out["digest"]);
    lab.put("model.export", json!({"id":"lamp","path":"dist/models/lamp.glb","replace":true})).unwrap();
    for path in ["lamp.glb", "dist", "dist/lamp.obj", "../dist/x.glb"] {
        assert!(lab.put("model.export", json!({"id":"lamp","path":path})).is_err(), "{path}");
    }
}

#[test]
fn a_figure_keeps_its_skeleton_clips_and_sockets() {
    let lab = Lab::new();
    let source = include_str!("../recipes/ranger.psy");
    lab.build(json!({"id":"ranger","source":source,"quality":"draft","views":[]})).unwrap();
    let out = lab.put("model.export", json!({"id":"ranger","path":"dist/ranger.glb"})).unwrap();
    println!("{out:#}");
    let file = std::fs::read(lab.project_root().join("dist/ranger.glb")).unwrap();
    check(&file);
    let doc = json_of(&file);
    assert_eq!(doc["skins"].as_array().unwrap().len(), 1);
    assert_eq!(doc["animations"].as_array().map_or(0, Vec::len), out["nodes"]["clips"].as_array().unwrap().len());
    let (_, report) = pe_importers::model::pipeline::import_local("ranger.glb", &file, &json!({})).unwrap();
    println!("{report}");
}

/// A clip that moves a bound part as a whole reaches both the game and the
/// exported file, and the answer lists what is there.
#[test]
fn a_clip_carries_bound_parts() {
    let lab = Lab::new();
    let source = "part(\"body\", cylinder(0.1, 1).move([0, 0.5, 0]))
rig([{ name: \"low\", head: [0, 0, 0], tail: [0, 0.5, 0] }, { name: \"high\", parent: \"low\", tail: [0, 1, 0] }])
clip(\"only\", { seconds: 1, tracks: { body: [{ time: 0, move: [0, 0, 0] }, { time: 1, move: [0, 0.4, 0] }] } })
clip(\"nod\", { seconds: 1, tracks: { high: [{ time: 0, rotate: [0, 0, 0] }, { time: 1, rotate: [0, 0, 40] }] } })";
    lab.build(json!({"id":"hop","source":source,"quality":"draft","views":[]})).unwrap();
    let out = lab.put("model.export", json!({"id":"hop","path":"dist/hop.glb"})).unwrap();
    assert_eq!(out["nodes"]["clips"], json!(["only", "nod"]));
    let file = std::fs::read(lab.project_root().join("dist/hop.glb")).unwrap();
    check(&file);
    pe_importers::model::pipeline::import_local("hop.glb", &file, &json!({})).unwrap();
    // What the game draws, which is worse to get wrong.
    let p = lab.project();
    let asset = &p.assets["hop"];
    let bytes = engine::assets::bytes(&lab.project_root(), asset).unwrap();
    let game = pe_importers::model::pipeline::prep::imported(asset, &bytes).unwrap();
    let rig = &game.model.rig;
    let mut pose = art::visual::Pose::default();
    for (time, lift) in [(0., 0.), (0.5, 0.2), (0.999, 0.4)] {
        rig.sample(&game.stream.keys, rig.clip_index("only"), time, false, &mut pose);
        let skin = game.model.pieces[0].skin.unwrap();
        let from = pose.starts[skin];
        for m in &pose.joints[from..from + rig.skins[skin].joints.len()] {
            let at = m.transform_point3(art::vec3(0.1, 0.5, 0.));
            assert!(at.distance(art::vec3(0.1, 0.5 + lift, 0.)) < 1e-3, "at {time} s: {at}");
        }
    }
    assert!(rig.node_index("high").is_some(), "the bones keep their names");
}
