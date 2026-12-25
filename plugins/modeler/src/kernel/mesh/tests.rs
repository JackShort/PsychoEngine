use super::*;
use crate::kernel::{check::fixtures::block, finish, recipe};
use serde_json::{Value, json};

/// Eight positions and twelve triangles, a metre along each side.
pub(in crate::kernel) fn cube() -> Value {
    json!({
        "positions": [0,0,0, 1,0,0, 1,1,0, 0,1,0, 0,0,1, 1,0,1, 1,1,1, 0,1,1],
        "triangles": [[0,2,1],[0,3,2],[4,5,6],[4,6,7],[0,1,5],[0,5,4],[3,7,6],[3,6,2],[1,2,6],[1,6,5],[0,4,7],[0,7,3]],
    })
}
fn with(extra: Value) -> Value {
    let mut out = cube();
    extra.as_object().unwrap().iter().for_each(|(k, v)| out[k] = v.clone());
    out
}
/// One of the shipped recipes with its textures' UVs.
pub(in crate::kernel) fn example(name: &str) -> (crate::kernel::model::Model, Set) {
    built(name, recipe::EXAMPLES.iter().find(|e| e.name == name).unwrap().source)
}
pub(in crate::kernel) fn built(name: &str, source: &str) -> (crate::kernel::model::Model, Set) {
    let doc = recipe::program(source, &Default::default()).unwrap().doc;
    let mut model = crate::kernel::eval::evaluate(&doc, &mut Default::default()).unwrap().0;
    finish::finish(&mut model, &doc.finish, &finish::Options { limit: Some(256), ..Default::default() }, &mut Default::default()).unwrap();
    let set = Set::of(&model, &crate::kernel::glb::dressing(&model, name)).unwrap();
    (model, set)
}

#[test]
fn a_cube_of_eight_positions_has_twelve_hard_edges_and_becomes_a_solid() {
    let mesh = Raw::read(&cube()).unwrap().mesh;
    assert_eq!((mesh.positions.len(), mesh.triangles.len()), (24, 12));
    let top = mesh.topology();
    assert!(top.closed());
    assert_eq!((top.points.len(), top.edges.len(), top.edges.iter().filter(|e| e.hard).count()), (8, 18, 12));
    let solid = solid(&mesh, &["steel".into()]).unwrap();
    assert!((solid.volume() - 1.).abs() < 1e-9);
    assert_eq!(solid.surfaces.len(), 6);
    assert!(solid.surfaces.iter().all(|s| s.kind == crate::kernel::SurfaceKind::Flat && s.name.starts_with("steel")));
}

#[test]
fn an_angle_or_a_list_says_which_edges_are_hard() {
    let hard = |extra: Value| Raw::read(&with(extra)).unwrap().mesh.topology().edges.iter().filter(|e| e.hard).count();
    assert_eq!(hard(json!({"crease": 100})), 0);
    // The ring around the bottom.
    assert_eq!(hard(json!({"hard": [[0,1],[1,5],[5,4],[4,0]]})), 4);
}

#[test]
fn values_may_belong_to_vertices_or_to_corners() {
    let corner: Vec<f64> = (0..36).flat_map(|c| [[0., 0.], [1., 0.], [1., 1.]][c % 3]).collect();
    let mesh = Raw::read(&with(json!({"uvs": {"paint": corner, "light": vec![0.5; 16]}, "materials": [0,0,1,1,1,1,1,1,1,1,1,1]}))).unwrap().mesh;
    assert_eq!(mesh.uvs.iter().map(|u| u.name.as_str()).collect::<Vec<_>>(), ["paint", "light"], "the first set is the one textures use");
    let top = mesh.topology();
    assert!(top.edges.iter().any(|e| e.seam));
    assert_eq!(top.edges.iter().filter(|e| e.border).count(), 4, "around the face of material 0");
    assert_eq!(mesh.tangents.len(), mesh.positions.len());
}

#[test]
fn the_strongest_four_joints_stay_and_sum_to_one() {
    let joints: Vec<u32> = (0..8).flat_map(|_| [0, 1, 2, 3, 4, 5]).collect();
    let weights: Vec<f64> = (0..8).flat_map(|_| [0.1, 0.3, 0.05, 0.2, 0.2, 0.15]).collect();
    let mesh = Raw::read(&with(json!({"joints": joints, "weights": weights}))).unwrap().mesh;
    assert_eq!(mesh.joints[0], [1, 3, 4, 5]);
    assert!(mesh.weights.iter().all(|w| (w.iter().sum::<f32>() - 1.).abs() < 1e-6));
    assert!((mesh.weights[0][0] - 0.3 / 0.85).abs() < 1e-6);
}

#[test]
fn mistakes_in_the_lists_are_explained() {
    let says = |v: Value, code: &str, words: &[&str]| {
        let e = Raw::read(&v).unwrap_err();
        let text = e.to_string();
        assert!(e.code == code && words.iter().all(|w| text.contains(w)), "{text}");
    };
    says(json!({"position": [0,0,0]}), "mesh_lists", &["`position`", "use `positions`"]);
    says(json!({"positions": [0,0,0,1]}), "mesh_lists", &["4 numbers", "three for each vertex"]);
    says(json!({"positions": [0,0,0,1,0,0,0,1,0], "triangles": [1,2,3]}), "mesh_index", &["vertex 3", "0 to 2", "Subtract 1"]);
    says(json!({"positions": [0,0,"x"]}), "mesh_lists", &["positions[2]"]);
    says(with(json!({"uvs": [0,0,1]})), "mesh_lists", &["3 numbers", "16 for the 8 vertices", "72 for the 36 corners"]);
    says(with(json!({"joints": [0,0,0,0,0,0,0,0], "weights": [1,1,1,0,1,1,1,1]})), "mesh_lists", &["No joint moves vertex 3"]);
    says(with(json!({"materials": [0, 1]})), "mesh_lists", &["12 triangles"]);
    let mut open = cube();
    open["triangles"].as_array_mut().unwrap().pop();
    let e = solid(&Raw::read(&open).unwrap().mesh, &[]).unwrap_err();
    assert!(e.code == "mesh_open" && e.message.contains("3 open edges"), "{e}");
}

#[test]
fn a_mirror_keeps_the_outside_out() {
    let mesh = Raw::read(&cube()).unwrap().mesh;
    let back = mesh.moved(&DAffine3::from_scale(DVec3::new(-2., 1., 1.)));
    assert!((back.volume() - 2.).abs() < 1e-6);
    for t in 0..12 {
        assert!(back.cross(t).normalize().dot(back.normals[back.triangles[t][0] as usize].as_dvec3()) > 0.999);
    }
}

#[test]
fn a_model_becomes_meshes_and_comes_back_as_solids() {
    for name in ["crate", "duck"] {
        let (mut model, set) = example(name);
        assert_eq!(set.triangles(), model.triangles(), "{name}");
        // The pieces of a coat are open cards, so only the bodies come back.
        model.parts.iter_mut().for_each(|p| p.pelts.clear());
        let set = Set::of(&model, &crate::kernel::glb::dressing(&model, name)).unwrap();
        let whole = set.whole();
        assert_eq!(whole.uvs.len(), 1);
        assert!(whole.topology().edges.iter().any(|e| e.seam), "{name}");
        let volume: f64 = model.parts.iter().map(|p| p.solid.volume()).sum();
        assert!((whole.volume() / volume - 1.).abs() < 1e-4, "{name}");
        for (piece, part) in set.pieces.iter().zip(model.parts.iter().filter(|p| !p.solid.is_empty())) {
            let back = solid(&piece.mesh, &set.materials).map_err(|e| e.part(&part.name)).unwrap();
            assert!((back.volume() / part.solid.volume() - 1.).abs() < 1e-4, "{name} {}", part.name);
        }
        let again = set.model();
        assert!((again.bounds().unwrap().size() - model.bounds().unwrap().size()).length() < 1e-4);
    }
}

#[test]
fn two_meshes_in_one_keep_what_each_of_them_has() {
    let solid = block([1., 1., 1.], [0.; 3]);
    let mut a = Raw::read(&cube()).unwrap().mesh;
    let b = Raw::read(&with(json!({"uv": vec![0.; 16], "colors": vec![0.5; 24]}))).unwrap().mesh;
    a.append(&b);
    a.check().unwrap();
    assert_eq!((a.colors[0], a.colors[24]), ([1.; 4], [0.5, 0.5, 0.5, 1.]));
    assert!((a.volume() - 2. * solid.volume()).abs() < 1e-6);
}

#[test]
fn a_mesh_without_triangles_can_be_added_to() {
    // Its texture coordinates and colours are there and have no entry.
    let mut empty = Raw::read(&with(json!({"uv": [0,0, 1,0, 1,1, 0,1, 0,0, 1,0, 1,1, 0,1]}))).unwrap().mesh;
    empty.triangles.clear();
    empty.materials.clear();
    empty.compact();
    let plain = Raw::read(&cube()).unwrap().mesh;
    empty.append(&plain);
    empty.check().unwrap();
    assert_eq!((empty.positions.len(), empty.triangles.len()), (24, 12));
}
