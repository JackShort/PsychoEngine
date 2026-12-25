//! Read every file back with an independent parser and compare it with the
//! model, never with the writer.
use super::*;
use crate::kernel::{
    check::fixtures::*,
    doc::{ColliderKind, JointKind, Material},
    model::{Bone, Key, Part, Skeleton, Socket, Track},
    solid::{Solid, Surface},
};
use glam::{DQuat, Mat4, Quat, Vec3};
use std::sync::Arc;

struct Back {
    doc: gltf::Document,
    bin: Vec<u8>,
}
fn read(bytes: &[u8]) -> Back {
    // Parses and validates.
    let gltf::Gltf { document, blob } = gltf::Gltf::from_slice(bytes).unwrap();
    Back { doc: document, bin: blob.unwrap() }
}
impl Back {
    fn node(&self, name: &str) -> gltf::Node<'_> {
        self.doc.nodes().find(|n| n.name() == Some(name)).unwrap()
    }
    fn world(&self) -> BTreeMap<usize, Mat4> {
        fn walk(n: gltf::Node, above: Mat4, out: &mut BTreeMap<usize, Mat4>) {
            let m = above * Mat4::from_cols_array_2d(&n.transform().matrix());
            assert!(out.insert(n.index(), m).is_none());
            n.children().for_each(|c| walk(c, m, out));
        }
        let mut out = BTreeMap::new();
        self.doc.default_scene().unwrap().nodes().for_each(|n| walk(n, Mat4::IDENTITY, &mut out));
        out
    }
    /// Triangles of a node in its own space, with their normals and material.
    fn triangles(&self, n: &gltf::Node) -> Vec<([Vec3; 3], [Vec3; 3], Option<String>)> {
        let mut out = vec![];
        for p in n.mesh().unwrap().primitives() {
            let r = p.reader(|_| Some(&self.bin));
            let points: Vec<Vec3> = r.read_positions().unwrap().map(Vec3::from).collect();
            let normals: Vec<Vec3> = r.read_normals().unwrap().map(Vec3::from).collect();
            let b = p.bounding_box();
            for q in &points {
                assert!(q.cmpge(b.min.into()).all() && q.cmple(b.max.into()).all());
            }
            let list: Vec<usize> = r.read_indices().unwrap().into_u32().map(|i| i as usize).collect();
            for t in list.chunks(3) {
                out.push(([0, 1, 2].map(|k| points[t[k]]), [0, 1, 2].map(|k| normals[t[k]]), p.material().name().map(Into::into)));
            }
        }
        out
    }
    fn volume(&self, n: &gltf::Node) -> f64 {
        self.triangles(n).iter().map(|([a, b, c], ..)| f64::from(a.dot(b.cross(*c)))).sum::<f64>() / 6.
    }
    fn extras(&self) -> Value {
        let raw: Value = serde_json::from_str(self.doc.as_json().extras.as_ref().unwrap().get()).unwrap();
        raw["modeler"].clone()
    }
}

/// A box with a hinged lid, a knob on the lid and two equal wheels.
fn chest() -> Model {
    let mut lid = jointed("lid", block([1., 0.1, 0.6], [0., 0.55, 0.]), JointKind::Hinge, DVec3::X, [0., 0.5, 0.3], [-110., 0.]);
    lid.sockets.push(Socket {
        name: "handle".into(),
        frame: DAffine3::from_rotation_translation(DQuat::from_rotation_x(-std::f64::consts::FRAC_PI_2), DVec3::new(0., 0.05, -0.6)),
        accepts: vec!["prop".into()],
    });
    lid.digest = "abc".into();
    let mut knob = part("knob", rod(0.03, 0.05, 16, [0., 0.125, -0.3]));
    knob.parent = Some(1);
    knob.material = Some(1);
    let wheel = |name: &str, x: f64| {
        let mut p = jointed(name, block([0.05, 0.2, 0.2], [x, 0.1, 0.]), JointKind::Spin, DVec3::X, [x, 0.1, 0.], [0., 0.]);
        p.joint.as_mut().unwrap().limits = None;
        p
    };
    let mut body = block([1., 0.4, 0.6], [0., 0.3, 0.]);
    body.surfaces[2].material = Some(1);
    let mut m = model(vec![part("body", body), lid, knob, wheel("wheel.l", -0.525), wheel("wheel.r", 0.525)]);
    let solid = |s: Solid| Arc::new(s);
    // Equal shapes that were built twice.
    m.parts[3].solid = solid(block([0.05, 0.2, 0.2], [0.; 3]));
    m.parts[4].solid = solid(block([0.05, 0.2, 0.2], [0.; 3]));
    m
}

#[test]
fn parts_come_back_with_names_places_and_shape() {
    let m = chest();
    let back = read(&write(&m).unwrap());
    assert_eq!(back.doc.nodes().map(|n| n.name().unwrap().to_owned()).collect::<Vec<_>>(), ["body", "lid", "knob", "wheel.l", "wheel.r"]);
    let world = back.world();
    let want = m.world(&BTreeMap::new());
    for (i, part) in m.parts.iter().enumerate() {
        let node = back.node(&part.name);
        assert_eq!(node.index(), i);
        assert!((world[&i].w_axis.truncate().as_dvec3() - want[i].translation).length() < 1e-6);
        assert!((back.volume(&node) - part.solid.volume()).abs() < 1e-6, "{}", part.name);
        assert_eq!(back.triangles(&node).len(), part.solid.triangles.len());
        // Normals agree with the side each triangle faces.
        for ([a, b, c], normals, _) in back.triangles(&node) {
            let n = (b - a).cross(c - a).normalize();
            assert!(normals.iter().all(|m| m.dot(n) > 0.7 && (m.length() - 1.).abs() < 1e-5));
        }
    }
    assert_eq!(back.node("lid").children().map(|c| c.index()).collect::<Vec<_>>(), [2]);
    // Whole bounds, through the hierarchy.
    let all: Vec<DVec3> = back.doc.nodes().flat_map(|n| {
        let m = world[&n.index()];
        back.triangles(&n).into_iter().flat_map(move |(t, ..)| t.map(|p| m.transform_point3(p).as_dvec3()))
    }).collect();
    let (got, want) = (crate::kernel::solid::Bounds::of(all).unwrap(), m.bounds().unwrap());
    assert!((got.min - want.min).length() < 1e-6 && (got.max - want.max).length() < 1e-6);
}
#[test]
fn equal_parts_share_a_mesh_and_materials_split_one() {
    let m = chest();
    let back = read(&write(&m).unwrap());
    let mesh = |n: &str| back.node(n).mesh().unwrap();
    assert_eq!(mesh("wheel.l").index(), mesh("wheel.r").index());
    assert_eq!(back.doc.meshes().count(), 4);
    let names: Vec<_> = mesh("body").primitives().map(|p| p.material().name().unwrap().to_owned()).collect();
    assert_eq!(names, ["wood", "metal"]);
    let top: Vec<_> = back.triangles(&back.node("body")).into_iter().filter(|t| t.2.as_deref() == Some("metal")).collect();
    assert!(top.len() == 2 && top.iter().all(|t| t.0.iter().all(|p| (p.y - 0.5).abs() < 1e-6)));
    // Another material is another mesh.
    let mut m = m;
    m.parts[4].material = Some(1);
    let back = read(&write(&m).unwrap());
    assert_ne!(back.node("wheel.l").mesh().unwrap().index(), back.node("wheel.r").mesh().unwrap().index());
}
#[test]
fn indices_are_small_and_vertices_shared() {
    use gltf::accessor::DataType;
    let kind = |s: Solid| {
        let back = read(&write(&model(vec![part("p", s)])).unwrap());
        let p = back.doc.meshes().next().unwrap().primitives().next().unwrap();
        (p.indices().unwrap().data_type(), p.get(&gltf::Semantic::Positions).unwrap().count())
    };
    assert_eq!(kind(block([1.; 3], [0.; 3])), (DataType::U8, 24));
    // Two rings for the side and one for each flat end.
    assert_eq!(kind(rod(1., 1., 100, [0.; 3])), (DataType::U16, 400));
    assert_eq!(kind(rod(1., 1., 20_000, [0.; 3])).0, DataType::U32);
}
#[test]
fn materials_keep_what_the_recipe_said() {
    let made = |name: &str, preset: Option<&str>, settings: Value| Material {
        name: name.into(),
        preset: preset.map(Into::into),
        settings: settings.as_object().unwrap().clone(),
        ..Material::default()
    };
    let mut parts = vec![];
    for i in 0..4 {
        let mut p = part(&format!("p{i}"), block([1.; 3], [i as f64 * 2., 0., 0.]));
        p.material = Some(i);
        parts.push(p);
    }
    let mut bare = part("bare", block([1.; 3], [0., 3., 0.]));
    bare.material = None;
    parts.push(bare);
    let mut m = model(parts);
    m.materials = vec![
        made("red", None, json!({"color":"#ff0000","roughness":0.3,"metallic":0.25,"wear":0.4})),
        made("lamp", None, json!({"glow":"#ffffff","strength":5.})),
        made("pane", Some("glass"), json!({})),
        made("film", None, json!({"color":"#ffffff","opacity":0.4})),
    ];
    let back = read(&write(&m).unwrap());
    let list: Vec<gltf::Material> = back.doc.materials().collect();
    let pbr = list[0].pbr_metallic_roughness();
    assert_eq!((pbr.base_color_factor(), pbr.metallic_factor(), pbr.roughness_factor()), ([1., 0., 0., 1.], 0.25, 0.3));
    let kept: Value = serde_json::from_str(list[0].extras().as_ref().unwrap().get()).unwrap();
    assert_eq!(kept["modeler"]["settings"]["wear"], 0.4);
    assert_eq!((list[1].emissive_factor(), list[1].emissive_strength()), ([1.; 3], Some(5.)));
    assert!(list[2].transmission().unwrap().transmission_factor() > 0.8);
    assert_eq!(list[3].alpha_mode(), gltf::material::AlphaMode::Blend);
    assert!((list[3].pbr_metallic_roughness().base_color_factor()[3] - 0.4).abs() < 1e-6);
    assert_eq!(list[4].name(), Some("default"));
    // What the engine reads beside glTF: whether metal scatters, and shadows.
    let own = |i: usize| -> Value {
        let extras = list[i].extras().as_ref().map_or("null", |e| e.get());
        serde_json::from_str::<Value>(extras).unwrap()["psychoengine"]["shading"].clone()
    };
    assert_eq!(own(0), json!({"family":"standard","conductor":true}));
    assert_eq!(own(1), Value::Null);
    assert_eq!((&own(2)["family"], &own(2)["castsShadow"]), (&json!("glass"), &Value::Null), "the engine shades glass by its colour");
    assert_eq!(own(3), json!({"family":"standard","castsShadow":false}));
}
#[test]
fn a_recipe_decides_on_a_shadow() {
    let mut m = model(vec![part("a", block([1.; 3], [0.; 3])), part("b", block([1.; 3], [2., 0., 0.]))]);
    m.materials.clear();
    for (i, (preset, shadow)) in [(Some("glass"), false), (None, false)].into_iter().enumerate() {
        m.parts[i].material = Some(i as u32);
        m.materials.push(Material { name: format!("m{i}"), preset: preset.map(Into::into), settings: json!({"shadow":shadow}).as_object().unwrap().clone(), ..Material::default() });
    }
    let back = read(&write(&m).unwrap());
    let own = |i: usize| serde_json::from_str::<Value>(back.doc.materials().nth(i).unwrap().extras().as_ref().unwrap().get()).unwrap();
    for i in 0..2 {
        assert_eq!(own(i)["psychoengine"]["shading"]["castsShadow"], false, "{i}");
    }
}
/// Wide faces repeat images of their own, each through a copy of the material.
#[test]
fn every_copy_of_a_material_keeps_what_the_recipe_asked_for() {
    let source = "part(\"wall\", box(14, 6, 0.4).on([0, 0, 0]), { material: material(\"wall\", \"steel\", { shadow: false }) })
part(\"knob\", sphere(0.02).at([0, 1, -0.21]), { material: \"wall\", parent: \"wall\" })
finish({ repeat: true, atlas: 512 })";
    let doc = crate::kernel::recipe::run(source, &Default::default()).unwrap();
    let mut m = crate::kernel::eval::evaluate(&doc, &mut Default::default()).unwrap().0;
    crate::kernel::finish::finish(&mut m, &doc.finish, &Default::default(), &mut Default::default()).unwrap();
    let back = read(&write(&m).unwrap());
    let list: Vec<Value> = back.doc.materials().map(|m| serde_json::from_str(m.extras().as_ref().unwrap().get()).unwrap()).collect();
    assert!(list.iter().any(|m| m["modeler"]["repeats"].is_array()) && list.iter().any(|m| m["modeler"]["repeats"].is_null()), "{list:?}");
    for m in &list {
        assert_eq!(m["psychoengine"]["shading"], json!({"family":"standard","conductor":true,"castsShadow":false}), "{m}");
    }
}
#[test]
fn a_material_carries_its_shading_and_keeps_its_name() {
    let of = |text: &str| {
        let doc = crate::kernel::recipe::run(text, &Default::default()).unwrap();
        crate::kernel::eval::evaluate(&doc, &mut Default::default()).unwrap().0
    };
    let file = |m: &Model| write(m).unwrap();
    let source = |first: &str, second: &str, extra: &str| format!("{first}\n{second}\n{extra}part(\"a\", box(1, 1, 1), {{ material: \"coat\" }})\npart(\"b\", box(1, 1, 1).at([2, 0, 0]), {{ material: \"plate\" }})\npart(\"c\", box(1, 1, 1).at([4, 0, 0]))");
    let coat = "material(\"coat\", { shading: { family: \"clearcoat\", weight: 0.6, ior: 1.49, sheen: { weight: 0.4 } } })";
    let plate = "material(\"plate\", \"steel\", { anisotropy: { strength: 0.8, rotation: 1.5 } })";
    let bytes = file(&of(&source(coat, plate, "")));
    assert_eq!(bytes, file(&of(&source(coat, plate, ""))));
    assert!(crate::kernel::glb::validate(&bytes).iter().all(|i| i.severity != crate::kernel::glb::Severity::Error));
    let json: Value = serde_json::from_slice(&gltf::Glb::from_slice(&bytes).unwrap().json).unwrap();
    let m = &json["materials"];
    assert_eq!(m[0]["extras"]["psychoengine"], json!({"version":1,"shading":{"family":"clearcoat","weight":0.6,"ior":1.49,"sheen":{"weight":0.4}}}));
    assert_eq!(m[0]["extensions"], json!({"KHR_materials_clearcoat":{"clearcoatFactor":0.6,"clearcoatRoughnessFactor":0.18},"KHR_materials_ior":{"ior":1.49}}));
    assert_eq!(m[1]["extensions"], json!({"KHR_materials_anisotropy":{"anisotropyStrength":0.8,"anisotropyRotation":1.5}}));
    assert_eq!(m[1]["extras"]["psychoengine"], json!({"version":1,"shading":{"family":"standard","conductor":true}}));
    assert!(m[2]["extras"].is_null());
    // Settings of a slot are found by its name. It must not depend on the
    // order of the recipe, on other materials or on what the slot looks like.
    let names = |bytes: &[u8]| {
        let back = read(bytes);
        let mesh = |n: gltf::Node| (n.name().unwrap().to_owned(), n.mesh().unwrap().primitives().next().unwrap().material().name().unwrap().to_owned());
        back.doc.nodes().filter(|n| n.mesh().is_some()).map(mesh).collect::<std::collections::BTreeMap<_, _>>()
    };
    let first = names(&bytes);
    assert_eq!(first.values().collect::<Vec<_>>(), ["coat", "plate", "default"]);
    let other = "material(\"coat\", \"leather\", { shading: { family: \"skin\" } })";
    let more = "part(\"d\", box(1, 1, 1).at([6, 0, 0]), { material: material(\"default\") })\n";
    assert_eq!(first, names(&file(&of(&source(plate, other, "")))));
    let mut last = names(&file(&of(&source(plate, coat, more))));
    assert_eq!(last.remove("d").as_deref(), Some("default"));
    assert_eq!(last.insert("c".into(), "default".into()).as_deref(), Some("default_"), "two slots never share a name");
    assert_eq!(last, first);
}
#[test]
fn a_clip_plays_back_the_same_poses() {
    let mut m = chest();
    let origin = m.parts[1].origin;
    let key = |time: f64, angle: f64| Key {
        time,
        translation: origin,
        rotation: DQuat::from_rotation_x(angle),
        scale: DVec3::ONE,
    };
    let slide = |time: f64, x: f64| Key { time, translation: m.parts[3].origin + DVec3::X * x, rotation: DQuat::IDENTITY, scale: DVec3::ONE };
    m.clips = vec![
        Clip {
            name: "open".into(),
            seconds: 2.,
            looping: true,
            tracks: vec![
                Track { target: Target::Part(1), keys: vec![key(0., 0.), key(0.5, -0.8), key(2., -1.6)] },
                // A step: two keys at one time. It ends before the clip does.
                Track { target: Target::Part(3), keys: vec![slide(0., 0.), slide(1., 0.), slide(1., 0.2)] },
            ],
        },
        Clip { name: "still".into(), seconds: 1., looping: false, tracks: vec![Track { target: Target::Part(1), keys: vec![key(0., 0.)] }] },
    ];
    let back = read(&write(&m).unwrap());
    let clips: Vec<_> = back.doc.animations().collect();
    assert_eq!(clips.iter().map(|c| c.name().unwrap()).collect::<Vec<_>>(), ["open", "still"]);
    let channels: Vec<_> = clips[0].channels().collect();
    assert_eq!(channels.len(), 2);
    let turn = &channels[0];
    assert_eq!((turn.target().node().name(), turn.target().property()), (Some("lid"), gltf::animation::Property::Rotation));
    let r = turn.reader(|_| Some(&back.bin));
    assert_eq!(r.read_inputs().unwrap().collect::<Vec<_>>(), [0., 0.5, 2.]);
    let Some(gltf::animation::util::ReadOutputs::Rotations(q)) = r.read_outputs() else { panic!() };
    let q: Vec<Quat> = q.into_f32().map(Quat::from_array).collect();
    for (q, angle) in q.iter().zip([0., -0.8f32, -1.6]) {
        assert!(q.angle_between(Quat::from_rotation_x(angle)) < 1e-3);
    }
    let r = channels[1].reader(|_| Some(&back.bin));
    let times: Vec<f32> = r.read_inputs().unwrap().collect();
    assert!(times.windows(2).all(|w| w[1] > w[0]) && times.last() == Some(&2.), "{times:?}");
}
#[test]
fn a_skin_holds_the_model_at_rest_and_follows_its_bones() {
    let mut trunk = part("trunk", rod(0.1, 1., 12, [0., 0.5, 0.]));
    trunk.origin = DVec3::new(0., 0.2, 0.);
    let mut m = model(vec![trunk]);
    let weights = m.parts[0].solid.points.iter().map(|p| {
        let t = p.y as f32;
        [(0, 1. - t), (1, t), (0, 0.), (0, 0.)]
    });
    let weights = weights.collect();
    let bone = |name: &str, parent, y: f64| Bone { name: name.into(), parent, head: DVec3::Y * y, tail: DVec3::Y * (y + 0.5) };
    m.skeleton = Some(Skeleton { bones: vec![bone("root", None, 0.2), bone("tip", Some(0), 0.7)], weights: [(0, weights)].into(), ..Skeleton::default() });
    let back = read(&write(&m).unwrap());
    let skin = back.doc.skins().next().unwrap();
    assert_eq!(skin.joints().map(|j| j.name().unwrap().to_owned()).collect::<Vec<_>>(), ["root", "tip"]);
    let world = back.world();
    let inverse: Vec<Mat4> = skin.reader(|_| Some(&back.bin)).read_inverse_bind_matrices().unwrap().map(|m| Mat4::from_cols_array_2d(&m)).collect();
    let joints: Vec<Mat4> = skin.joints().zip(&inverse).map(|(j, i)| world[&j.index()] * *i).collect();
    // At rest each joint matrix is the identity, so points are in model space.
    assert!(joints.iter().all(|m| m.abs_diff_eq(Mat4::IDENTITY, 1e-6)));
    let node = back.node("trunk");
    assert_eq!(node.skin().unwrap().index(), 0);
    for p in node.mesh().unwrap().primitives() {
        let r = p.reader(|_| Some(&back.bin));
        let y: Vec<f32> = r.read_positions().unwrap().map(|p| p[1]).collect();
        assert!(y.iter().all(|y| (0.2 - 1e-6..=1.2 + 1e-6).contains(y)));
        for ((j, w), y) in r.read_joints(0).unwrap().into_u16().zip(r.read_weights(0).unwrap().into_u8()).zip(y) {
            assert_eq!(w.iter().map(|&x| u32::from(x)).sum::<u32>(), 255);
            let tip: u32 = j.iter().zip(w).filter(|(j, _)| **j == 1).map(|(_, w)| u32::from(w)).sum();
            assert!((tip as f32 / 255. - (y - 0.2)).abs() < 0.01);
        }
    }
}
/// The box around each mesh as any player shows it: a skinned mesh follows its
/// joints alone, wherever its node is.
fn played(back: &Back, clip: &str, time: f32) -> std::collections::BTreeMap<String, [Vec3; 2]> {
    use gltf::animation::util::ReadOutputs;
    let mut local: Vec<(Vec3, Quat, Vec3)> = back.doc.nodes().map(|n| {
        let (t, r, s) = n.transform().decomposed();
        (t.into(), Quat::from_array(r), s.into())
    }).collect();
    for c in back.doc.animations().find(|a| a.name() == Some(clip)).unwrap().channels() {
        let r = c.reader(|_| Some(&back.bin));
        let times: Vec<f32> = r.read_inputs().unwrap().collect();
        let i = times.partition_point(|t| *t <= time).clamp(1, times.len().max(2) - 1);
        let x = ((time - times[i - 1]) / (times[i] - times[i - 1])).clamp(0., 1.);
        let node = &mut local[c.target().node().index()];
        match r.read_outputs().unwrap() {
            ReadOutputs::Translations(v) => { let v: Vec<Vec3> = v.map(Vec3::from).collect(); node.0 = v[i - 1].lerp(v[i], x) }
            ReadOutputs::Rotations(v) => { let v: Vec<Quat> = v.into_f32().map(Quat::from_array).collect(); node.1 = v[i - 1].slerp(v[i], x) }
            ReadOutputs::Scales(v) => { let v: Vec<Vec3> = v.map(Vec3::from).collect(); node.2 = v[i - 1].lerp(v[i], x) }
            _ => panic!(),
        }
    }
    let mut world = vec![Mat4::NAN; local.len()];
    let mut open: Vec<(gltf::Node, Mat4)> = back.doc.scenes().next().unwrap().nodes().map(|n| (n, Mat4::IDENTITY)).collect();
    while let Some((n, above)) = open.pop() {
        let (t, r, s) = local[n.index()];
        world[n.index()] = above * Mat4::from_scale_rotation_translation(s, r, t);
        open.extend(n.children().map(|c| (c, world[n.index()])));
    }
    back.doc.nodes().filter_map(|n| {
        let joints: Option<Vec<Mat4>> = n.skin().map(|s| {
            let inverse = s.reader(|_| Some(&back.bin)).read_inverse_bind_matrices().unwrap();
            s.joints().zip(inverse).map(|(j, m)| world[j.index()] * Mat4::from_cols_array_2d(&m)).collect()
        });
        let mut b = [Vec3::INFINITY, Vec3::NEG_INFINITY];
        for p in n.mesh()?.primitives() {
            let r = p.reader(|_| Some(&back.bin));
            let points: Vec<Vec3> = r.read_positions().unwrap().map(Vec3::from).collect();
            let at: Vec<Vec3> = match &joints {
                None => points.iter().map(|p| world[n.index()].transform_point3(*p)).collect(),
                Some(m) => r.read_joints(0).unwrap().into_u16().zip(r.read_weights(0).unwrap().into_f32()).zip(&points)
                    .map(|((j, w), p)| j.iter().zip(w).map(|(&j, w)| m[usize::from(j)].transform_point3(*p) * w).sum()).collect(),
            };
            for p in at {
                b = [b[0].min(p), b[1].max(p)];
            }
        }
        Some((n.name().unwrap().trim_end_matches(".skin").to_owned(), b))
    }).collect()
}
/// The pictures of the modeler show what `moment` gives. The files must too.
#[test]
fn a_clip_moves_parts_that_are_bound_to_bones() {
    let rig = "rig([{ name: \"low\", head: [0, 0, 0], tail: [0, 0.5, 0] }, { name: \"high\", parent: \"low\", tail: [0, 1, 0] }], { skin: [\"body\", \"coat\"] })";
    let hop = "[{ time: 0, move: [0, 0, 0] }, { time: 0.5, move: [0, 0.4, 0] }, { time: 1, move: [0, 0, 0] }]";
    let nod = "high: [{ time: 0, rotate: [0, 0, 0] }, { time: 0.5, rotate: [0, 0, 40] }, { time: 1, rotate: [0, 0, 0] }]";
    // What the tracks move, and how many skeletons that takes.
    let cases = [
        (format!("body: {hop}, coat: {hop}, {nod}"), 1),
        (format!("body: {hop}, {nod}"), 2),
        (format!("cart: {hop}, {nod}"), 2),
        (format!("cart: [{{ time: 0, rotate: [0, 0, 0] }}, {{ time: 1, rotate: [0, 50, 0] }}], body: {hop}"), 2),
        (format!("body: [{{ time: 0, rotate: [0, 0, 0] }}, {{ time: 1, rotate: [30, 0, 60] }}], coat: {hop}, {nod}"), 2),
        (nod.to_owned(), 1),
    ];
    for (tracks, skeletons) in cases {
        let source = format!("const cart = part(\"cart\", box(1, 0.1, 1).move([0.3, -0.05, 0]))
part(\"body\", cylinder(0.1, 1).move([0, 0.5, 0]), {{ parent: cart }})
part(\"coat\", tube(0.12, 0.01, 0.6).move([0, 0.5, 0]))
part(\"hat\", box(0.2, 0.1, 0.1).move([0, 1.05, 0]))
{rig}
clip(\"only\", {{ seconds: 1, tracks: {{ {tracks} }} }})");
        let (m, _) = crate::kernel::eval::evaluate(&crate::kernel::recipe::run(&source, &Map::new()).unwrap(), &mut Default::default()).unwrap();
        for portable in [false, true] {
            let file = write_with(&m, &Dressing { portable, ..Dressing::default() }).unwrap();
            // Our own reader takes a mesh and its part as one node.
            let most = if portable { Severity::Warning } else { Severity::Error };
            let bad: Vec<_> = validate(&file).into_iter().filter(|i| i.severity == Severity::Error || i.severity == most).collect();
            assert!(bad.is_empty(), "{tracks}: {bad:#?}");
            let back = read(&file);
            assert_eq!(back.doc.skins().count(), skeletons, "{tracks}");
            for time in [0., 0.25, 0.5, 0.8, 1.] {
                let want = crate::kernel::organic::skin::moment(&m, "only", time).unwrap();
                let world = want.world(&BTreeMap::new());
                let seen = played(&back, "only", time as f32);
                for (i, p) in want.parts.iter().enumerate() {
                    let mut b = [Vec3::INFINITY, Vec3::NEG_INFINITY];
                    for q in &p.solid.points {
                        let q = world[i].transform_point3(*q).as_vec3();
                        b = [b[0].min(q), b[1].max(q)];
                    }
                    let got = seen[&p.name];
                    assert!(got[0].distance(b[0]) < 0.004 && got[1].distance(b[1]) < 0.004, "{tracks}, portable {portable}: {} at {time}: {got:?}, not {b:?}", p.name);
                }
            }
        }
    }
}
#[test]
fn textures_and_uvs_have_their_place() {
    let m = model(vec![part("p", block([1.; 3], [0.; 3]))]);
    let picture = {
        let p = crate::kernel::preview::Picture { width: 2, height: 1, rgba: vec![255; 8] };
        p.png().unwrap()
    };
    let uvs = (0..12).map(|t| [[0., 0.], [1., 0.], [t as f32 / 16., 1.]]).collect();
    let dressing = Dressing {
        name: "crate".into(),
        uvs: [(0, uvs)].into(),
        textures: vec![picture.clone(), picture.clone()],
        maps: [(0, Maps { color: Some(1), orm: Some(0), ..Maps::default() })].into(),
        ..Dressing::default()
    };
    let back = read(&write_with(&m, &dressing).unwrap());
    let material = back.doc.materials().next().unwrap();
    let pbr = material.pbr_metallic_roughness();
    assert_eq!(pbr.base_color_factor(), [1.; 4]);
    let color = pbr.base_color_texture().unwrap().texture();
    let gltf::image::Source::View { view, mime_type } = color.source().source() else { panic!() };
    assert_eq!((mime_type, &back.bin[view.offset()..view.offset() + view.length()]), ("image/png", &picture[..]));
    assert_eq!(material.occlusion_texture().unwrap().texture().index(), pbr.metallic_roughness_texture().unwrap().texture().index());
    let p = back.doc.meshes().next().unwrap().primitives().next().unwrap();
    let uv: Vec<[f32; 2]> = p.reader(|_| Some(&back.bin)).read_tex_coords(0).unwrap().into_f32().collect();
    assert!(uv.contains(&[11. / 16., 1.]));
    assert_eq!(back.extras()["name"], "crate");
    let short = Dressing { uvs: [(0, vec![])].into(), ..Dressing::default() };
    assert_eq!(write_with(&m, &short).unwrap_err().code, "export_mismatch");
}
#[test]
fn the_engine_finds_joints_sockets_and_colliders() {
    let m = chest();
    let info = metadata(&m);
    assert_eq!(read(&write(&m).unwrap()).extras(), info);
    let lid = &info["parts"][1];
    assert_eq!((&lid["name"], &lid["node"], &lid["parent"], &lid["digest"]), (&json!("lid"), &json!(1), &json!("body"), &json!("abc")));
    assert_eq!(lid["joint"]["kind"], "hinge");
    let least = lid["joint"]["limits"][0].as_f64().unwrap();
    assert!((least + 110f64.to_radians()).abs() < 1e-6);
    // The socket's +Y points forward.
    let q: Vec<f64> = lid["sockets"][0]["rotation"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
    assert!((DQuat::from_slice(&q) * DVec3::Y - DVec3::NEG_Z).length() < 1e-6);
    let c = &lid["colliders"][0];
    assert_eq!(c["shape"], json!({"type":"box","halfExtents":[0.5,0.05,0.3]}));
    assert_eq!(c["translation"], json!([0.0, 0.05, -0.3]));
    assert!(info["parts"][3]["joint"].get("limits").is_none());
}
#[test]
fn the_same_model_gives_the_same_bytes() {
    assert_eq!(write(&chest()).unwrap(), write(&chest()).unwrap());
    assert_eq!(write(&model(vec![])).unwrap_err().code, "model_empty");
}

fn auto(s: &Solid) -> Vec<Fit> {
    let all = fit(s, ColliderKind::Auto);
    for f in &all {
        println!("{} error {}", f.json()["shape"]["type"], f.error);
    }
    all
}
fn turned(mut s: Solid) -> Solid {
    s.transform(DAffine3::from_rotation_translation(DQuat::from_euler(glam::EulerRot::XYZ, 0.4, 0.8, 0.3), DVec3::new(1., 2., 3.)));
    s
}
#[test]
fn auto_finds_the_plain_shape_even_when_turned() {
    let near = |a: f64, b: f64| (a - b).abs() < b * 0.02;
    let [Fit { form: Form::Box { half }, place, .. }] = &auto(&turned(block([1., 2., 3.], [0.; 3])))[..] else { panic!() };
    let mut sides = half.to_array();
    sides.sort_by(f64::total_cmp);
    assert!(near(sides[0], 0.5) && near(sides[1], 1.) && near(sides[2], 1.5));
    assert!((place.translation - DVec3::new(1., 2., 3.)).length() < 1e-6);
    let [Fit { form: Form::Cylinder { radius, half }, .. }] = auto(&turned(rod(0.5, 0.3, 32, [0.; 3])))[..] else { panic!() };
    assert!(near(radius, 0.5) && near(half, 0.15));
    let ball = crate::kernel::preview::sample::sphere(0.5, 32);
    let [Fit { form: Form::Sphere { radius }, .. }] = auto(&ball)[..] else { panic!() };
    assert!(near(radius, 0.5));
    let mut pill = ball;
    pill.points.iter_mut().for_each(|p| p.y += p.y.signum() * if p.y.abs() < 1e-9 { 0. } else { 0.5 });
    let [Fit { form: Form::Capsule { radius, half }, .. }] = auto(&pill)[..] else { panic!() };
    assert!(near(radius, 0.5) && near(half, 0.5), "{radius} {half}");
}
#[test]
fn hulls_enclose_within_their_stated_error_and_stay_small() {
    let cone = {
        let mut s = rod(0.5, 1., 200, [0.; 3]);
        s.points.iter_mut().filter(|p| p.y > 0.).for_each(|p| (p.x, p.z) = (p.x * 0.2, p.z * 0.2));
        s
    };
    let [Fit { form: Form::Convex(hull), error, .. }] = &auto(&cone)[..] else { panic!() };
    assert!(hull.points.len() <= collider::CORNERS && *error < 0.03, "{} {error}", hull.points.len());
    assert!((hull.volume() / cone.volume() - 1.).abs() < 0.06);
}
#[test]
fn openings_stay_open() {
    let mut frame;
    // One welded arch, as a cut would leave it.
    frame = Solid::default();
    let front = frame.surface(Surface::new("side", crate::kernel::SurfaceKind::Flat));
    let outline = [[-0.6, 0.], [-0.5, 0.], [-0.5, 2.], [0.5, 2.], [0.5, 0.], [0.6, 0.], [0.6, 2.1], [-0.6, 2.1]];
    for z in [0.05, -0.05] {
        outline.iter().for_each(|p| {
            frame.point(DVec3::new(p[0], p[1], z));
        });
    }
    for i in 0..8 {
        let j = (i + 1) % 8;
        frame.fan(&[i, i + 8, j + 8, j], front);
    }
    for q in [[0, 1, 2, 7], [2, 3, 6, 7], [3, 4, 5, 6]] {
        frame.fan(&q, front);
        frame.fan(&q.map(|i| i + 8).into_iter().rev().collect::<Vec<_>>(), front);
    }
    assert!(frame.closure().is_closed() && frame.volume() > 0.);
    let all = auto(&frame);
    assert_eq!(all.len(), 3);
    let volume: f64 = all.iter().map(|f| if let Form::Convex(h) = &f.form { h.volume() } else { 0. }).sum();
    assert!((volume - frame.volume()).abs() < 1e-6);
    // A mug holds water: the middle of its mouth is free.
    let cup = crate::kernel::preview::sample::turned(
        &[[0., 0.], [0.04, 0.], [0.04, 0.1], [0.035, 0.1], [0.035, 0.005], [0., 0.005]],
        &[("bottom", crate::kernel::SurfaceKind::Flat), ("side", crate::kernel::SurfaceKind::Curved), ("rim", crate::kernel::SurfaceKind::Flat), ("inside", crate::kernel::SurfaceKind::Curved), ("floor", crate::kernel::SurfaceKind::Flat)],
        24,
    );
    let all = auto(&cup);
    // The engine takes 16 shapes in one compound.
    assert!((4..=16).contains(&all.len()), "{}", all.len());
    let holds = |p: DVec3| {
        all.iter().any(|f| {
            let Form::Convex(h) = &f.form else { return false };
            h.triangles.iter().all(|t| {
                let [a, b, c] = t.map(|i| h.points[i as usize]);
                (b - a).cross(c - a).dot(p - a) < 0.
            })
        })
    };
    assert!(!holds(DVec3::new(0., 0.06, 0.)) && !holds(DVec3::new(0.02, 0.09, 0.)));
    assert!(holds(DVec3::new(0.0005, 0.003, 0.0003)));
}
/// Volume of the hulls together, as a share of the solid's own.
fn waste(fits: &[Fit], s: &Solid) -> f64 {
    let hull = |f: &Fit| if let Form::Convex(h) = &f.form { h.volume() } else { panic!("{:?} is not a hull", f.form) };
    fits.iter().map(hull).sum::<f64>() / s.volume()
}
#[test]
fn hollow_parts_get_close_pieces_and_no_more_than_the_engine_takes() {
    use crate::kernel::check::fixtures::{block, both, pipe};
    // A thin round shade in flat staves. Eight already keep within the slack.
    let shade = pipe(0.2, 0.185, 0.3, 48, [0., 0.15, 0.]);
    let fits = auto(&shade);
    assert!((8..=16).contains(&fits.len()), "{} pieces", fits.len());
    assert!(waste(&fits, &shade) < 1.6, "{}", waste(&fits, &shade));
    // A crate of slats, open at the top. The gaps are narrower than the slack,
    // so a wall of slats may be one piece, but the inside must stay empty.
    let mut slats = block([1., 0.04, 0.6], [0., 0.02, 0.]);
    for k in 0..4 {
        let y = 0.12 + 0.12 * f64::from(k);
        for z in [-0.28, 0.28] {
            slats = both(slats, &block([1., 0.08, 0.04], [0., y, z]));
        }
        for x in [-0.48, 0.48] {
            slats = both(slats, &block([0.04, 0.08, 0.52], [x, y, 0.]));
        }
    }
    let fits = auto(&slats);
    assert!(fits.len() <= 16, "{} pieces", fits.len());
    assert!(waste(&fits, &slats) < 1.8, "{}", waste(&fits, &slats));
    let covered = |p: DVec3| fits.iter().any(|f| matches!(&f.form, Form::Convex(h) if h.holds(p)));
    assert!(!covered(DVec3::new(0., 0.3, 0.)) && covered(DVec3::new(0., 0.02, 0.)));
}
/// The cab of a car: walls, a floor, a roof and windows on both sides. The
/// windows are narrow beside its length, yet somebody has to sit inside.
#[test]
fn a_hull_does_not_fill_a_cab() {
    let tools = [
        block([1.6, 1.3, 3.8], [0., 0.8, 0.]),
        block([3., 0.6, 0.8], [0., 1., -1.]),
        block([3., 0.6, 0.8], [0., 1., 1.]),
    ];
    let cab = crate::kernel::csg::cut(&block([1.8, 1.5, 4.], [0., 0.8, 0.]), &tools.iter().collect::<Vec<_>>(), None).unwrap();
    let whole = fit(&cab, ColliderKind::Hull);
    let share = whole[0].error / cab.bounds().unwrap().size().length();
    assert!(share < 0.12, "the hull strays little for its size: {share}");
    let all = auto(&cab);
    let holds = |p: DVec3| {
        all.iter().any(|f| {
            let Form::Convex(h) = &f.form else { return true };
            h.triangles.iter().all(|t| {
                let [a, b, c] = t.map(|i| h.points[i as usize]);
                (b - a).cross(c - a).dot(p - a) < 0.
            })
        })
    };
    assert!(all.len() > 1 && !holds(DVec3::new(0.3, 0.8, 0.2)) && holds(DVec3::new(0.013, 0.1, 0.017)), "{}", all.len());
}
#[test]
fn a_collider_can_be_refused_or_replaced() {
    let mut p: Part = part("p", rod(0.5, 1., 24, [0.; 3]));
    p.colliders = vec![crate::kernel::model::Collider { kind: ColliderKind::None, solid: None }];
    assert_eq!(metadata(&model(vec![p.clone()]))["parts"][0]["colliders"], json!([]));
    p.colliders = vec![crate::kernel::model::Collider { kind: ColliderKind::Box, solid: Some(Arc::new(block([2.; 3], [0.; 3]))) }];
    assert_eq!(metadata(&model(vec![p]))["parts"][0]["colliders"][0]["shape"]["halfExtents"], json!([1., 1., 1.]));
}

/// A figure on two loose bones, with a hat on it, a socket and a clip.
fn figure() -> Model {
    let mut body = part("body", block([0.2, 1., 0.2], [0., 0.5, 0.]));
    body.sockets.push(Socket { name: "hand".into(), frame: DAffine3::from_translation(DVec3::new(0.1, 0.6, 0.)), accepts: vec!["prop".into()] });
    body.origin = DVec3::new(0., 0.1, 0.);
    let mut hat = part("hat", block([0.3, 0.1, 0.3], [0., 1.05, 0.]));
    hat.parent = Some(0);
    let mut m = model(vec![body, hat, part("stand", block([0.5, 0.02, 0.5], [0., -0.01, 0.]))]);
    let weights = m.parts[0].solid.points.iter().map(|p| if p.y > 0.5 { [(1, 1.), (0, 0.), (0, 0.), (0, 0.)] } else { [(0, 1.), (0, 0.), (0, 0.), (0, 0.)] }).collect();
    let bone = |name: &str, y: f64| Bone { name: name.into(), parent: None, head: DVec3::new(0., y, 0.), tail: DVec3::new(0., y + 0.3, 0.) };
    m.skeleton = Some(Skeleton { bones: vec![bone("legs", 0.1), bone("chest", 0.6)], weights: [(0, weights)].into(), ..Skeleton::default() });
    let key = |time: f64, x: f64| Key { time, translation: DVec3::new(x, 0.6, 0.), rotation: DQuat::from_rotation_z(x), scale: DVec3::ONE };
    m.clips.push(Clip { name: "lean".into(), seconds: 1., looping: true, tracks: vec![Track { target: Target::Bone(1), keys: vec![key(0., 0.), key(0.5, 0.2), key(1., 0.)] }] });
    m
}
fn portable(m: &Model) -> Vec<u8> {
    write_with(m, &Dressing { portable: true, name: "thing".into(), ..Dressing::default() }).unwrap()
}
fn serious(file: &[u8]) -> Vec<&'static str> {
    validate(file).into_iter().filter(|i| i.severity != Severity::Information).map(|i| i.code).collect()
}
#[test]
fn a_file_for_other_programs_has_sockets_and_joints_as_nodes() {
    for m in [chest(), figure()] {
        assert_eq!(serious(&portable(&m)), [""; 0]);
    }
    let back = read(&portable(&chest()));
    let lid = back.node("lid");
    let extras: Value = serde_json::from_str(lid.extras().as_ref().unwrap().get()).unwrap();
    assert_eq!(extras["joint"]["kind"], "hinge");
    let socket = lid.children().find(|c| c.name() == Some("handle")).unwrap();
    assert!(socket.mesh().is_none());
    let at = back.world()[&socket.index()];
    assert!((at.w_axis.truncate() - Vec3::new(0., 0.55, -0.3)).length() < 1e-5 && (at.transform_vector3(Vec3::Y) - Vec3::NEG_Z).length() < 1e-5);
    // The engine's own list still points at the right nodes.
    assert_eq!(back.extras()["parts"][1]["node"], lid.index());

    let back = read(&portable(&figure()));
    let worn = back.doc.nodes().find(|n| n.skin().is_some()).unwrap();
    assert_eq!(worn.transform().matrix(), gltf::scene::Transform::Decomposed { translation: [0.; 3], rotation: [0., 0., 0., 1.], scale: [1.; 3] }.matrix());
    assert!(back.doc.default_scene().unwrap().nodes().any(|n| n.index() == worn.index()));
    let world = back.world();
    assert!((world[&back.node("hat").index()].w_axis.y - 0.1).abs() < 1e-6);
    assert!((world[&back.node("hand").index()].w_axis.y - 0.7).abs() < 1e-6);
    assert!((world[&back.node("chest").index()].w_axis.y - 0.6).abs() < 1e-6);
}
#[test]
fn the_validator_finds_what_is_broken() {
    // The ordinary file is fine for the engine and not for everybody.
    let found = serious(&write(&figure()).unwrap());
    assert!(found.contains(&"SKIN_NO_COMMON_ROOT") && found.contains(&"NODE_SKINNED_MESH_LOCAL_TRANSFORMS"), "{found:?}");
    let good = portable(&figure());
    let edit = |f: &dyn Fn(&mut Value)| {
        let n = u32::from_le_bytes(good[12..16].try_into().unwrap()) as usize;
        let mut doc: Value = serde_json::from_slice(&good[20..20 + n]).unwrap();
        f(&mut doc);
        let mut text = serde_json::to_vec(&doc).unwrap();
        text.resize(text.len().next_multiple_of(4), b' ');
        let mut out = good[..12].to_vec();
        out.extend((text.len() as u32).to_le_bytes());
        out.extend(b"JSON");
        out.extend(text);
        out.extend(&good[20 + n..]);
        let total = out.len() as u32;
        out[8..12].copy_from_slice(&total.to_le_bytes());
        serious(&out)
    };
    assert_eq!(edit(&|_| ()), [""; 0]);
    type Break = (&'static str, fn(&mut Value));
    let breaks: [Break; 9] = [
        ("ACCESSOR_MAX_MISMATCH", |d| d["accessors"][0]["max"][0] = json!(9)),
        ("ACCESSOR_TOO_LONG", |d| d["accessors"][0]["count"] = json!(100_000)),
        ("BUFFER_VIEW_TOO_LONG", |d| d["bufferViews"][0]["byteLength"] = json!(100_000_000)),
        ("NODE_PARENT_OVERRIDE", |d| d["nodes"][2]["children"] = json!([1])),
        ("SCENE_NON_ROOT_NODE", |d| d["scenes"][0]["nodes"] = json!([1])),
        ("ROTATION_NON_UNIT", |d| d["nodes"][0]["rotation"] = json!([0, 0, 0, 2])),
        ("ANIMATION_SAMPLER_OUTPUT_ACCESSOR_INVALID_FORMAT", |d| d["animations"][0]["channels"][0]["target"]["path"] = json!("rotation")),
        ("ACCESSOR_JOINTS_INDEX_OOB", |d| d["skins"][0]["joints"] = json!([3])),
        ("UNRESOLVED_REFERENCE", |d| d["meshes"][0]["primitives"][0]["material"] = json!(40)),
    ];
    for (code, f) in breaks {
        let found = edit(&f);
        assert!(found.contains(&code), "{code}: {found:?}");
    }
    assert_eq!(serious(&good[..good.len() - 4])[0], "GLB_LENGTH_MISMATCH");
}
