//! Exported files, read back by the engine's own importer.
use super::*;
use crate::tests::{Lab, code};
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
    let lamp = include_str!("../../recipes/lamp.psy");
    lab.build(json!({"id":"lamp","source":lamp,"quality":"draft","views":[]})).unwrap();
    let out = lab.put("model.export", json!({"id":"lamp","path":"dist/models/lamp.glb"})).unwrap();
    println!("{out:#}");
    let file = std::fs::read(lab.project_root().join("dist/models/lamp.glb")).unwrap();
    assert_eq!(out["bytes"], file.len());
    check(&file);
    let doc = json_of(&file);
    let record = crate::stored(&lab.project(), "lamp", "head").unwrap();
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
    let source = include_str!("../../recipes/ranger.psy");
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

fn lamp(lab: &Lab) -> Value {
    lab.build(json!({"id":"lamp","source":include_str!("../../recipes/lamp.psy"),"quality":"draft","views":[]})).unwrap()
}
fn file(lab: &Lab, path: &str) -> Vec<u8> {
    std::fs::read(lab.project_root().join(path)).unwrap()
}
/// What a game gets from a file.
fn game(bytes: &[u8]) -> art::visual::Imported {
    let (stored, _) = pe_importers::model::pipeline::import_local("m.glb", bytes, &json!({"mergeStatic":false,"clustered":false})).unwrap();
    pe_importers::model::pipeline::unpack(&stored).unwrap().0
}
/// Where all corners of the finest level are at a moment of a clip.
fn corners(m: &art::visual::Imported, clip: Option<&str>, time: f32) -> Vec<glam::Vec3> {
    let mut pose = art::visual::Pose::default();
    let clip = clip.map(|c| m.model.rig.clips.iter().position(|x| x.name == c).unwrap());
    m.model.rig.sample(&m.stream.keys, clip, time, false, &mut pose);
    let whole = m.model.correction.map_or(glam::Mat4::IDENTITY, |m| glam::Mat4::from_cols_array(&m));
    let mut out = vec![];
    for (i, p) in m.model.pieces.iter().enumerate() {
        let (stream, list) = crate::mesh::piece(m, 0, i);
        for &v in list {
            let at = p.deformed(stream, crate::mesh::count(m) > 1, v, &pose).0;
            let v = &stream.vertices[v as usize];
            let at = match p.skin {
                Some(s) => (0..4).map(|k| pose.joints[pose.starts[s] + v.joints[k] as usize].transform_point3(at) * (f32::from(v.weights[k]) / 255.)).sum(),
                None => p.node.map_or(at, |n| pose.world[n].transform_point3(at)),
            };
            out.push(whole.transform_point3(at));
        }
    }
    out
}
/// Every corner of one has one of the other this near, and the reverse.
#[track_caller]
fn alike(a: &[glam::Vec3], b: &[glam::Vec3], near: f32) {
    assert_eq!(a.len(), b.len());
    let cell = |p: glam::Vec3| (p / (near * 4.)).floor().as_ivec3();
    for (a, b) in [(a, b), (b, a)] {
        let mut grid: std::collections::HashMap<glam::IVec3, Vec<glam::Vec3>> = Default::default();
        b.iter().for_each(|p| grid.entry(cell(*p)).or_default().push(*p));
        for p in a {
            let mut found = false;
            for i in 0..27 {
                let by = glam::IVec3::new(i % 3 - 1, i / 3 % 3 - 1, i / 9 - 1);
                found |= grid.get(&(cell(*p) + by)).is_some_and(|l| l.iter().any(|q| q.distance(*p) <= near));
            }
            assert!(found, "{p} has nothing within {near}");
        }
    }
}

/// Every vertex of one has one of the other at its place with the same normal,
/// tangent and place in the image, as far as the game stores them.
#[track_caller]
fn lit_alike(a: &art::visual::Imported, b: &art::visual::Imported) {
    let all = |m: &art::visual::Imported| -> Vec<art::visual::ModelVertex> {
        (0..m.model.pieces.len()).flat_map(|i| { let (s, list) = crate::mesh::piece(m, 0, i); list.iter().map(|&v| s.vertices[v as usize]).collect::<Vec<_>>() }).collect()
    };
    let cell = |p: [f32; 3], by: [i32; 3]| [0, 1, 2].map(|k| (p[k] / 4e-4).floor() as i32 + by[k]);
    let mut grid: std::collections::HashMap<[i32; 3], Vec<art::visual::ModelVertex>> = Default::default();
    all(b).into_iter().for_each(|v| grid.entry(cell(v.pos, [0; 3])).or_default().push(v));
    let near = |a: [i8; 4], b: [i8; 4]| (0..3).all(|k| a[k].abs_diff(b[k]) <= 2);
    for v in all(a) {
        let same = |w: &art::visual::ModelVertex| {
            (0..3).all(|k| (v.pos[k] - w.pos[k]).abs() < 6e-5) && (0..2).all(|k| (v.uv[k] - w.uv[k]).abs() < 2e-5)
                && near(v.normal, w.normal) && near(v.tangent, w.tangent) && v.tangent[3] == w.tangent[3] && v.color == w.color
        };
        assert!((0..27).any(|i| grid.get(&cell(v.pos, [i % 3 - 1, i / 3 % 3 - 1, i / 9 - 1])).is_some_and(|l| l.iter().any(same))), "{v:?}");
    }
}

#[test]
fn an_answer_tells_what_is_in_the_file() {
    let lab = Lab::new();
    lamp(&lab);
    let out = lab.put("model.export", json!({"id":"lamp","path":"dist/lamp.glb"})).unwrap();
    let c = &out["contents"];
    println!("{c:#}");
    let doc = json_of(&file(&lab, "dist/lamp.glb"));
    let n = |v: &Value| v.as_u64().unwrap();
    assert_eq!((n(&c["triangles"]), n(&c["materials"])), (n(&out["triangles"]), doc["materials"].as_array().unwrap().len() as u64));
    let b = &c["bytes"];
    assert_eq!(b["all"], out["bytes"]);
    let sum: u64 = ["geometry", "levels", "textures", "animation", "other"].iter().map(|k| n(&b[*k])).sum();
    assert_eq!(sum, n(&out["bytes"]));
    let views = doc["bufferViews"].as_array().unwrap();
    let images: u64 = doc["images"].as_array().unwrap().iter().map(|i| n(&views[n(&i["bufferView"]) as usize]["byteLength"])).sum();
    assert_eq!((n(&b["textures"]), n(&b["animation"]) > 0), (images, true));
    assert!(c["texels"]["least"].as_f64().unwrap() <= c["texels"]["middle"].as_f64().unwrap());
    assert_eq!(c["uv"]["outside"], 0);
    // A finished recipe has closed parts.
    assert_eq!((n(&c["mesh"]["open"]), n(&c["mesh"]["flat"])), (0, 0));

    // Each part says what it weighs, and its maps of normals have tangents.
    let record = crate::stored(&lab.project(), "lamp", "head").unwrap();
    let mut heavy = 0;
    for p in &record.parts {
        let node = doc["nodes"].as_array().unwrap().iter().find(|n| n["name"] == p.name).unwrap();
        let (mass, at) = (node["extras"]["mass"].as_f64().unwrap(), &node["extras"]["centerOfMass"]);
        heavy += usize::from(mass > 0.);
        assert!((0..3).all(|k| at[k].as_f64().is_some_and(|x| x.abs() < 1.)), "{node}");
    }
    assert_eq!(heavy, record.parts.len());
    let prims = || doc["meshes"].as_array().unwrap().iter().flat_map(|m| m["primitives"].as_array().unwrap());
    let bumpy = |p: &&Value| !doc["materials"][n(&p["material"]) as usize]["normalTexture"].is_null();
    assert!(prims().filter(bumpy).count() > 0 && prims().filter(bumpy).all(|p| p["attributes"]["TANGENT"].is_u64()));
    let out = lab.put("model.export", json!({"id":"lamp","path":"dist/bare.glb","tangents":false})).unwrap();
    assert!(!json_of(&file(&lab, "dist/bare.glb"))["meshes"].to_string().contains("TANGENT") && n(&out["bytes"]) < sum);
}

#[test]
fn a_file_over_its_budget_is_not_written() {
    let lab = Lab::new();
    lamp(&lab);
    let ask = |budget: Value, path: &str| lab.put("model.export", json!({"id":"lamp","path":path,"budget":budget}));
    let e = ask(json!({"triangles":3000,"bytes":200_000,"bones":0}), "dist/a.glb").unwrap_err();
    assert_eq!(code(&e), "over_budget");
    let told = engine::error::message("model.export", &e);
    println!("{told:#}");
    assert!(!lab.project_root().join("dist/a.glb").exists());
    let over = told["over"].as_array().unwrap();
    assert_eq!(over.iter().map(|o| o["what"].as_str().unwrap()).collect::<Vec<_>>(), ["triangles", "bytes"]);
    for o in over {
        assert_eq!(o["over"].as_u64().unwrap(), o["has"].as_u64().unwrap() - o["most"].as_u64().unwrap());
    }
    let parts: Vec<u64> = told["costs"]["parts"].as_array().unwrap().iter().map(|p| p["triangles"].as_u64().unwrap()).collect();
    assert!(parts.len() > 1 && parts.is_sorted_by(|a, b| a >= b), "{parts:?}");
    assert!(told["costs"]["images"][0]["bytes"].as_u64() >= told["costs"]["images"][1]["bytes"].as_u64());
    for (bad, word) in [(json!({"triangels":3}), "triangels"), (json!({"bytes":"2 MB"}), "bytes"), (json!({"maxTexture":0}), "maxTexture")] {
        let e = ask(bad, "dist/a.glb").unwrap_err();
        assert!(code(&e) == "bad_budget" && e.to_string().contains(word), "{e}");
    }

    // Smaller images are in the file only. The model keeps its own.
    let before = lab.project().assets["lamp"].digest.clone();
    let plain = ask(json!({}), "dist/plain.glb").unwrap();
    let small = ask(json!({"maxTexture":128,"bytes":plain["bytes"]}), "dist/small.glb").unwrap();
    assert!(small["bytes"].as_u64().unwrap() < plain["bytes"].as_u64().unwrap() * 3 / 4, "{}", small["bytes"]);
    let list = small["contents"]["bytes"]["images"].as_array().unwrap();
    assert!(list.iter().all(|i| i["size"][0].as_u64().unwrap() <= 128) && small["smaller"][0]["to"] == json!([128, 128]), "{list:?}");
    check(&file(&lab, "dist/small.glb"));
    assert_eq!(lab.project().assets["lamp"].digest, before);
}

#[test]
fn a_packed_file_shows_the_same_model() {
    let lab = Lab::new();
    lamp(&lab);
    lab.build(json!({"id":"ranger","source":include_str!("../../recipes/ranger.psy"),"quality":"draft","views":[]})).unwrap();
    for (id, clip, time) in [("lamp", "nod", 0.4), ("ranger", "wave", 0.7)] {
        let plain = lab.put("model.export", json!({"id":id,"path":format!("dist/{id}.glb"),"tangents":true})).unwrap();
        let small = lab.put("model.export", json!({"id":id,"path":format!("dist/{id}_small.glb"),"tangents":true,"compress":true})).unwrap();
        println!("{id} {} {:#}", plain["contents"]["bytes"], small["contents"]["bytes"]);
        let bytes = |v: &Value| ["geometry", "levels", "animation"].iter().map(|k| v["contents"]["bytes"][*k].as_u64().unwrap()).sum::<u64>();
        assert!(bytes(&small) * 2 < bytes(&plain), "{} {}", bytes(&small), bytes(&plain));
        let c = &small["compressed"];
        assert_eq!((&c["from"], &c["to"], &c["needs"]), (&plain["bytes"], &small["bytes"], &json!(["EXT_meshopt_compression", "KHR_mesh_quantization"])));
        assert_eq!(small["bytes"], file(&lab, &format!("dist/{id}_small.glb")).len());
        let moved = c["moved"].as_f64().unwrap();
        assert!(moved > 0. && moved <= 5e-5, "{moved}");
        let (a, b) = (game(&file(&lab, &format!("dist/{id}.glb"))), game(&file(&lab, &format!("dist/{id}_small.glb"))));
        alike(&corners(&a, None, 0.), &corners(&b, None, 0.), moved as f32 * 1.8 + 2e-6);
        // A thin long arm shows an angle well.
        assert!(corners(&a, Some(clip), time).iter().zip(corners(&a, None, 0.)).any(|(p, q)| p.distance(q) > 0.01));
        alike(&corners(&a, Some(clip), time), &corners(&b, Some(clip), time), 5e-4);
        let worn = |m: &art::visual::Imported| m.model.pieces.iter().enumerate().map(|(i, p)| (p.material_name.clone(), crate::mesh::piece(m, 0, i).1.len(), p.material.texture.is_some())).collect::<std::collections::BTreeSet<_>>();
        assert_eq!(worn(&a), worn(&b));
        lit_alike(&a, &b);
    }
}

#[test]
fn a_model_from_elsewhere_can_be_exported_too() {
    let lab = Lab::new();
    lab.build(json!({"id":"ranger","source":include_str!("../../recipes/ranger.psy"),"quality":"draft","views":[]})).unwrap();
    let own = lab.put("model.export", json!({"id":"ranger","path":"dist/ranger.glb"})).unwrap();
    crate::cheap_tests::import(&lab, "guest", &file(&lab, "dist/ranger.glb"));
    let out = lab.put("model.export", json!({"id":"guest","path":"dist/guest.glb"})).unwrap();
    println!("{out:#}");
    let bytes = file(&lab, "dist/guest.glb");
    check(&bytes);
    for key in ["triangles", "bones"] {
        assert_eq!(out["contents"][key], own["contents"][key], "{key}");
    }
    assert_eq!(out["nodes"]["clips"], own["nodes"]["clips"]);
    let (a, b) = (game(&file(&lab, "dist/ranger.glb")), game(&bytes));
    alike(&corners(&a, None, 0.), &corners(&b, None, 0.), 2e-5);
    alike(&corners(&a, Some("wave"), 0.7), &corners(&b, Some("wave"), 0.7), 2e-4);
    let color = |m: &art::visual::Imported| m.model.pieces.iter().map(|p| (p.material_name.clone().unwrap(), p.material.average.map(|x| (x * 50.).round() as i32))).collect::<std::collections::BTreeMap<_, _>>();
    let (x, y) = (color(&a), color(&b));
    assert!(x.keys().eq(y.keys()) && x.values().flatten().zip(y.values().flatten()).all(|(a, b)| a.abs_diff(*b) <= 1), "{x:?}\n{y:?}");
    // It goes out with what its import said about it.
    let from = &lab.project().assets["guest"];
    assert_eq!(out["rights"], json!({"license":from.license,"author":from.author,"distribute":from.distribute}));
    let warns = |v: &Value| v["notices"].to_string().contains("Do not pass the file on");
    assert!(from.distribute && !warns(&out));
    std::fs::write(lab.project_root().join("assets/kept.glb"), &bytes).unwrap();
    lab.put("asset.import", json!({"base":lab.head(),"id":"kept","path":"assets/kept.glb","author":"Test","license":"All rights reserved","distribute":false})).unwrap();
    let kept = lab.put("model.export", json!({"id":"kept","path":"dist/kept.glb"})).unwrap();
    assert!(warns(&kept) && kept["rights"]["distribute"] == false, "{}", kept["notices"]);
    // Levels, budgets and packing are the same for it.
    let e = lab.put("model.export", json!({"id":"guest","path":"dist/x.glb","budget":{"triangles":100}})).unwrap_err();
    assert_eq!(code(&e), "over_budget");
    assert_eq!(code(&lab.put("model.export", json!({"id":"guest","path":"dist/x.glb","level":9})).unwrap_err()), "no_such_level");
    lab.put("model.export", json!({"id":"guest","path":"dist/tight.glb","compress":true,"budget":{"maxTexture":64}})).unwrap();
    assert_eq!(corners(&game(&file(&lab, "dist/tight.glb")), None, 0.).len(), corners(&b, None, 0.).len());
    assert_eq!(code(&lab.put("model.export", json!({"id":"nobody","path":"dist/x.glb"})).unwrap_err()), "unknown_model");
}

/// A sheet that a shape lifts, by a clip.
#[test]
fn blend_shapes_go_out_as_they_came_in() {
    let mut f = glb::File::default();
    let at = f.vertices(&[0., 0., 0., 1., 0., 0., 0., 0., 1.], "VEC3", true);
    let n = f.vertices(&[0., 1., 0., 0., 1., 0., 0., 1., 0.], "VEC3", false);
    let shift = [[0., 0.5, 0., 0., 0.5, 0., 0., 0.5, 0.], [0., 0., 0., 2., 0., 0., 0., 0., 0.]].map(|x| f.vertices(&x, "VEC3", true));
    let list = f.indices(&[0, 2, 1]);
    f.meshes.push(json!({"name":"sheet","weights":[0.25, 0.],"extras":{"targetNames":["lift","pull"]},
        "primitives":[{"attributes":{"POSITION":at,"NORMAL":n},"indices":list,"targets":[{"POSITION":shift[0]},{"POSITION":shift[1]}]}]}));
    f.nodes.push(json!({"name":"sheet","mesh":0}));
    let (time, keys) = (f.floats(&[0., 1.], "SCALAR", true), f.floats(&[0.25, 0., 1., 0.5], "SCALAR", false));
    f.animations.push(json!({"name":"rise","samplers":[{"input":time,"output":keys}],"channels":[{"sampler":0,"target":{"node":0,"path":"weights"}}]}));
    let lab = Lab::new();
    crate::cheap_tests::import(&lab, "sheet", &f.finish(&[0], "sheet", json!({})).unwrap());
    let out = lab.put("model.export", json!({"id":"sheet","path":"dist/sheet.glb"})).unwrap();
    let bytes = file(&lab, "dist/sheet.glb");
    check(&bytes);
    assert_eq!((&out["nodes"]["shapes"], &out["nodes"]["clips"]), (&json!(2), &json!(["rise"])));
    lab.put("model.export", json!({"id":"sheet","path":"dist/tight.glb","compress":true})).unwrap();
    for f in [&bytes, &file(&lab, "dist/tight.glb")] {
        let m = game(f);
        assert_eq!(m.model.rig.morphs.values().next().unwrap().iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["lift", "pull"]);
        let want = |up: f32, out: f32| [[0., up, 0.], [1. + 2. * out, up, 0.], [0., up, 1.]].map(glam::Vec3::from);
        alike(&corners(&m, None, 0.), &want(0.125, 0.), 2e-4);
        alike(&corners(&m, Some("rise"), 1.), &want(0.5, 0.5), 2e-4);
        alike(&corners(&m, Some("rise"), 0.5), &want(0.3125, 0.25), 2e-4);
    }
}

/// How much packing saves. `MEASURE=1` and `--nocapture` print it.
#[test]
#[ignore = "builds three large models"]
fn packing_measured() {
    let lab = Lab::new();
    for (id, source) in [
        ("cottage", include_str!("../../recipes/cottage.psy")),
        ("guard", include_str!("../../recipes/guard.psy")),
        ("digger", include_str!("../kernel/eval/samples/digger.psy")),
    ] {
        lab.build(json!({"id":id,"source":source,"views":[]})).unwrap();
        for (name, more) in [("plain", json!({})), ("packed", json!({"compress":true})), ("small", json!({"compress":true,"budget":{"maxTexture":512}}))] {
            let mut ask = json!({"id":id,"path":format!("dist/{id}_{name}.glb")});
            ask.as_object_mut().unwrap().append(&mut more.as_object().unwrap().clone());
            let start = std::time::Instant::now();
            let out = lab.put("model.export", ask).unwrap();
            let mut c = out["contents"].clone();
            let list = c["bytes"]["images"].take();
            println!("{id} {name} {} ms {c} {} {}", start.elapsed().as_millis(), out["compressed"], if name == "plain" { list } else { Value::Null });
        }
    }
}
